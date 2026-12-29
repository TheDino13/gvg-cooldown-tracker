//! Secure self-updater backed by GitHub Releases (HTTPS + SHA-256 + atomic replace).
//!
//! Uses the existing `tokio-rustls` + `webpki-roots` stack so no extra TLS/HTTP crates
//! are needed. Every release download is restricted to GitHub release hosts over HTTPS,
//! verified against `SHA256SUMS.txt` before touching disk, and installed via atomic
//! NTFS rename (`exe -> exe.old`, `exe.new -> exe`) with automatic rollback on failure.

use anyhow::{anyhow, bail, Context, Result};
use rustls::pki_types::ServerName;
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const DEFAULT_UPDATE_REPO: &str = "TheDino13/gvg-cooldown-tracker";
pub const ASSET_EXE_NAME: &str = "gvg-tracker.exe";
pub const CHECKSUMS_ASSET_NAME: &str = "SHA256SUMS.txt";

const API_TIMEOUT: Duration = Duration::from_secs(15);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(90);
const MAX_JSON_BYTES: usize = 512 * 1024;
const MAX_EXE_BYTES: usize = 64 * 1024 * 1024;
const MAX_REDIRECTS: usize = 5;

const ALLOWED_UPDATE_HOSTS: &[&str] = &[
    "api.github.com",
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub version: String,
    pub tag: String,
    pub html_url: String,
    pub download_url: String,
    pub checksums_url: Option<String>,
    pub notes: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateCheck {
    UpToDate { current: String },
    Available(ReleaseInfo),
}

#[derive(Debug, Deserialize)]
struct GithubRelease {
    tag_name: String,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<GithubAsset>,
}

#[derive(Debug, Deserialize)]
struct GithubAsset {
    name: String,
    browser_download_url: String,
}

/// Validates a GitHub `owner/repo` slug against path/URL injection.
pub fn validate_repo_slug(repo: &str) -> Result<String> {
    let trimmed = repo.trim().trim_matches('/');
    let Some((owner, name)) = trimmed.split_once('/') else {
        bail!("invalid update_repo '{repo}': expected 'owner/repo'");
    };
    let valid_part = |s: &str| {
        !s.is_empty()
            && s.len() <= 100
            && s != "."
            && s != ".."
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    };
    if !valid_part(owner) || !valid_part(name) || name.contains('/') {
        bail!("invalid update_repo '{repo}'");
    }
    Ok(format!("{owner}/{name}"))
}

/// Compares semantic versions (`0.1.0` vs `v0.2.0`). Returns `true` if `latest > current`.
pub fn is_newer_version(current: &str, latest: &str) -> bool {
    let Some(cur) = parse_semver(current) else {
        return false;
    };
    let Some(lat) = parse_semver(latest) else {
        return false;
    };
    lat > cur
}

fn parse_semver(raw: &str) -> Option<(u64, u64, u64)> {
    let stripped = raw.trim().trim_start_matches(['v', 'V']);
    let core = stripped.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

/// Parses a standard `SHA256SUMS.txt` file and extracts the 64-char hex digest for `filename`.
pub fn parse_sha256sum(contents: &str, filename: &str) -> Option<String> {
    for line in contents.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let hash = parts.next()?;
        let name = parts.next()?.trim_start_matches('*');
        let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
        if base.eq_ignore_ascii_case(filename)
            && hash.len() == 64
            && hash.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

/// Pure-Rust FIPS 180-4 SHA-256 returning lowercase 64-char hex.
pub fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = data.to_vec();
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    let mut w = [0u32; 64];
    for chunk in msg.as_chunks::<64>().0 {
        for (i, word) in chunk.as_chunks::<4>().0.iter().enumerate() {
            w[i] = u32::from_be_bytes(*word);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    let mut out = String::with_capacity(64);
    for word in h {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{word:08x}");
    }
    out
}

/// Validates an update URL: HTTPS-only, no credentials/whitespace, and strictly allowlisted GitHub host.
pub fn validate_update_url(url: &str) -> Result<(String, u16, String)> {
    let trimmed = url.trim();
    if trimmed.is_empty() || trimmed.bytes().any(|b| b.is_ascii_control() || b == b' ') {
        bail!("invalid update URL");
    }
    let Some(rest) = trimmed.strip_prefix("https://") else {
        bail!("update URL must use https://");
    };
    let (authority, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    if authority.is_empty() || authority.contains('@') {
        bail!("update URL contains invalid host or credentials");
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) => (h, p.parse::<u16>().context("invalid port in update URL")?),
        None => (authority, 443),
    };
    let host_lower = host.to_ascii_lowercase();
    if !ALLOWED_UPDATE_HOSTS.contains(&host_lower.as_str()) {
        bail!("refusing update download from untrusted host '{host_lower}'");
    }
    Ok((host_lower, port, path.to_string()))
}

/// Checks GitHub Releases (`releases/latest`) for a newer version of `gvg-tracker`.
pub async fn check_for_updates(repo: &str) -> Result<UpdateCheck> {
    let slug = validate_repo_slug(repo)?;
    let url = format!("https://api.github.com/repos/{slug}/releases/latest");
    let body = https_get_bytes(&url, MAX_JSON_BYTES, API_TIMEOUT, true).await?;
    let release: GithubRelease =
        serde_json::from_slice(&body).context("failed to parse GitHub release metadata")?;
    if release.draft || release.prerelease {
        return Ok(UpdateCheck::UpToDate {
            current: CURRENT_VERSION.to_string(),
        });
    }
    if !is_newer_version(CURRENT_VERSION, &release.tag_name) {
        return Ok(UpdateCheck::UpToDate {
            current: CURRENT_VERSION.to_string(),
        });
    }
    let exe_asset = release
        .assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case(ASSET_EXE_NAME))
        .ok_or_else(|| {
            anyhow!(
                "release {} does not include asset '{ASSET_EXE_NAME}'",
                release.tag_name
            )
        })?;
    let checksums_url = release
        .assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case(CHECKSUMS_ASSET_NAME))
        .map(|a| a.browser_download_url.clone());

    let version = release
        .tag_name
        .trim_start_matches(['v', 'V'])
        .to_string();
    Ok(UpdateCheck::Available(ReleaseInfo {
        version,
        tag: release.tag_name,
        html_url: release.html_url,
        download_url: exe_asset.browser_download_url.clone(),
        checksums_url,
        notes: release.body.unwrap_or_default(),
    }))
}

/// Downloads the release binary, verifies its SHA-256 against `SHA256SUMS.txt`,
/// and atomically replaces the running executable.
pub async fn download_and_install(release: &ReleaseInfo) -> Result<PathBuf> {
    let checksums_url = release.checksums_url.as_deref().ok_or_else(|| {
        anyhow!(
            "release {} is missing {CHECKSUMS_ASSET_NAME}; refusing unverified binary",
            release.tag
        )
    })?;
    let sums_bytes = https_get_bytes(checksums_url, MAX_JSON_BYTES, API_TIMEOUT, false).await?;
    let sums_text =
        std::str::from_utf8(&sums_bytes).context("SHA256SUMS.txt is not valid UTF-8")?;
    let expected_sha = parse_sha256sum(sums_text, ASSET_EXE_NAME).ok_or_else(|| {
        anyhow!("{CHECKSUMS_ASSET_NAME} has no SHA-256 entry for {ASSET_EXE_NAME}")
    })?;

    let exe_bytes =
        https_get_bytes(&release.download_url, MAX_EXE_BYTES, DOWNLOAD_TIMEOUT, false).await?;
    let current_exe = std::env::current_exe().context("cannot determine current executable path")?;
    replace_binary_atomically(&current_exe, &exe_bytes, &expected_sha)?;
    Ok(current_exe)
}

/// Verifies `new_bytes` (SHA-256 + PE header on Windows) and atomically replaces `target_exe`
/// using `target.old` backup with rollback if the final rename fails.
pub fn replace_binary_atomically(
    target_exe: &Path,
    new_bytes: &[u8],
    expected_sha256: &str,
) -> Result<()> {
    if new_bytes.is_empty() || new_bytes.len() > MAX_EXE_BYTES {
        bail!("invalid update binary size ({} bytes)", new_bytes.len());
    }
    let actual_sha = sha256_hex(new_bytes);
    if !actual_sha.eq_ignore_ascii_case(expected_sha256) {
        bail!(
            "SHA-256 mismatch for update binary (expected {expected_sha256}, got {actual_sha})"
        );
    }
    #[cfg(windows)]
    if !new_bytes.starts_with(b"MZ") {
        bail!("downloaded update is not a valid Windows PE executable");
    }

    let parent = target_exe
        .parent()
        .ok_or_else(|| anyhow!("executable has no parent directory"))?;
    let file_name = target_exe
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| anyhow!("executable has non-UTF8 filename"))?;
    let staged = parent.join(format!("{file_name}.new"));
    let backup = parent.join(format!("{file_name}.old"));

    std::fs::write(&staged, new_bytes)
        .with_context(|| format!("failed to write staged update {}", staged.display()))?;
    if backup.exists() {
        let _ = std::fs::remove_file(&backup);
    }
    if let Err(err) = std::fs::rename(target_exe, &backup) {
        let _ = std::fs::remove_file(&staged);
        return Err(err)
            .with_context(|| format!("failed to stage backup {}", backup.display()));
    }
    if let Err(err) = std::fs::rename(&staged, target_exe) {
        let _ = std::fs::rename(&backup, target_exe);
        let _ = std::fs::remove_file(&staged);
        return Err(err).with_context(|| {
            format!("failed to move staged update into {}", target_exe.display())
        });
    }
    Ok(())
}

/// Deletes a leftover `.old` executable left behind by a previous self-update.
pub fn cleanup_old_binary() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let Some(parent) = exe.parent() else {
        return;
    };
    let Some(name) = exe.file_name().and_then(|s| s.to_str()) else {
        return;
    };
    let backup = parent.join(format!("{name}.old"));
    if backup.is_file() {
        let _ = std::fs::remove_file(backup);
    }
}

/// Spawns the newly updated executable with the original CLI arguments.
pub fn relaunch_exe(exe_path: &Path) -> Result<()> {
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    std::process::Command::new(exe_path)
        .args(args)
        .spawn()
        .with_context(|| format!("failed to relaunch {}", exe_path.display()))?;
    Ok(())
}

async fn https_get_bytes(
    initial_url: &str,
    max_bytes: usize,
    timeout: Duration,
    json_accept: bool,
) -> Result<Vec<u8>> {
    tokio::time::timeout(timeout, async {
        let mut current = initial_url.to_string();
        for _ in 0..=MAX_REDIRECTS {
            let (host, port, path) = validate_update_url(&current)?;
            let resp = https_get_once(&host, port, &path, max_bytes, json_accept).await?;
            match resp.status {
                200 => return Ok(resp.body),
                301 | 302 | 303 | 307 | 308 => {
                    let loc = resp
                        .location
                        .ok_or_else(|| anyhow!("redirect {} missing Location header", resp.status))?;
                    current = if loc.starts_with('/') {
                        format!("https://{host}{loc}")
                    } else {
                        loc
                    };
                }
                404 => bail!("no published release found (HTTP 404)"),
                code => bail!("update server returned HTTP {code}"),
            }
        }
        bail!("too many redirects while downloading update")
    })
    .await
    .map_err(|_| anyhow!("update request timed out"))?
}

struct HttpResponse {
    status: u16,
    location: Option<String>,
    body: Vec<u8>,
}

async fn https_get_once(
    host: &str,
    port: u16,
    path: &str,
    max_bytes: usize,
    json_accept: bool,
) -> Result<HttpResponse> {
    let accept = if json_accept {
        "application/vnd.github+json"
    } else {
        "application/octet-stream, text/plain, */*"
    };
    let req = format!(
        "GET {path} HTTP/1.1\r\nHost: {host}\r\nUser-Agent: gvg-tracker/{CURRENT_VERSION}\r\nAccept: {accept}\r\nConnection: close\r\n\r\n"
    );

    let tcp = TcpStream::connect((host, port))
        .await
        .with_context(|| format!("TCP connect to {host}:{port}"))?;
    let roots = rustls::RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    let tls_cfg = rustls::ClientConfig::builder()
        .with_root_certificates(roots)
        .with_no_client_auth();
    let connector = TlsConnector::from(Arc::new(tls_cfg));
    let server_name =
        ServerName::try_from(host.to_string()).map_err(|_| anyhow!("invalid TLS host {host}"))?;
    let mut stream = connector
        .connect(server_name, tcp)
        .await
        .with_context(|| format!("TLS handshake with {host}"))?;

    stream.write_all(req.as_bytes()).await?;
    stream.flush().await?;

    let mut raw = Vec::new();
    let mut buf = [0u8; 8192];
    let hard_limit = max_bytes.saturating_add(64 * 1024);
    loop {
        let n = stream.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        if raw.len().saturating_add(n) > hard_limit {
            bail!("update response exceeded maximum allowed size ({max_bytes} bytes)");
        }
        raw.extend_from_slice(&buf[..n]);
    }

    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| anyhow!("malformed HTTP response from {host}"))?;
    let header_str = std::str::from_utf8(&raw[..split]).context("non-UTF8 HTTP headers")?;
    let body_raw = &raw[split + 4..];

    let mut lines = header_str.lines();
    let status_line = lines.next().unwrap_or("");
    let status = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(|| anyhow!("invalid HTTP status line: {status_line}"))?;

    let mut location = None;
    let mut chunked = false;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            if k.eq_ignore_ascii_case("location") {
                location = Some(v.trim().to_string());
            } else if k.eq_ignore_ascii_case("transfer-encoding")
                && v.to_ascii_lowercase().contains("chunked")
            {
                chunked = true;
            }
        }
    }

    let body = if chunked {
        decode_chunked(body_raw, max_bytes)?
    } else {
        if body_raw.len() > max_bytes {
            bail!("update body exceeded maximum allowed size ({max_bytes} bytes)");
        }
        body_raw.to_vec()
    };

    Ok(HttpResponse {
        status,
        location,
        body,
    })
}

fn decode_chunked(mut input: &[u8], max_bytes: usize) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let pos = input
            .windows(2)
            .position(|w| w == b"\r\n")
            .ok_or_else(|| anyhow!("malformed chunked HTTP body"))?;
        let size_line = std::str::from_utf8(&input[..pos])
            .context("invalid chunk size line")?
            .split(';')
            .next()
            .unwrap_or("")
            .trim();
        let size = usize::from_str_radix(size_line, 16).context("invalid hex chunk size")?;
        input = &input[pos + 2..];
        if size == 0 {
            break;
        }
        if input.len() < size + 2 {
            bail!("truncated chunked HTTP body");
        }
        if out.len().saturating_add(size) > max_bytes {
            bail!("chunked response exceeded maximum allowed size ({max_bytes} bytes)");
        }
        out.extend_from_slice(&input[..size]);
        if &input[size..size + 2] != b"\r\n" {
            bail!("missing CRLF after HTTP chunk");
        }
        input = &input[size + 2..];
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_matches_nist_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
    }

    #[test]
    fn semver_comparison_handles_prefixes_and_equal_versions() {
        assert!(is_newer_version("0.1.0", "v0.1.1"));
        assert!(is_newer_version("0.1.0", "0.2.0"));
        assert!(is_newer_version("0.9.9", "v1.0.0"));
        assert!(!is_newer_version("0.2.0", "v0.2.0"));
        assert!(!is_newer_version("0.2.0", "v0.1.9"));
        assert!(!is_newer_version("0.1.0", "not-a-version"));
    }

    #[test]
    fn parses_sha256sums_lines_cleanly() {
        let sample = "\
# comment
0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef  gvg-tracker-windows-x86_64.zip
ABCDEF0123456789abcdef0123456789abcdef0123456789abcdef0123456789 *dist/gvg-tracker.exe
";
        assert_eq!(
            parse_sha256sum(sample, "gvg-tracker.exe").as_deref(),
            Some("abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789")
        );
        assert_eq!(parse_sha256sum(sample, "missing.exe"), None);
    }

    #[test]
    fn update_url_validation_blocks_http_and_untrusted_hosts() {
        assert!(validate_update_url("https://api.github.com/repos/a/b/releases/latest").is_ok());
        assert!(
            validate_update_url("https://objects.githubusercontent.com/github-production-release-asset/123")
                .is_ok()
        );
        assert!(validate_update_url("http://api.github.com/repos/a/b").is_err());
        assert!(validate_update_url("https://evil.example.com/gvg-tracker.exe").is_err());
        assert!(validate_update_url("https://github.com.evil.com/gvg-tracker.exe").is_err());
        assert!(validate_update_url("https://user:pass@github.com/a/b").is_err());
    }

    #[test]
    fn chunked_decoder_reassembles_chunks() {
        let raw = b"4\r\nWiki\r\n5\r\npedia\r\n0\r\n\r\n";
        assert_eq!(decode_chunked(raw, 1024).unwrap(), b"Wikipedia");
        assert!(decode_chunked(raw, 5).is_err());
    }

    #[test]
    fn atomic_replace_verifies_sha256_and_creates_backup() {
        let dir = std::env::temp_dir().join(format!("gvg-updater-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("gvg-tracker.exe");
        std::fs::write(&exe, b"MZ-old-binary").unwrap();

        let new_bin = b"MZ-new-binary-v2";
        let good_sha = sha256_hex(new_bin);
        let bad_sha = "0".repeat(64);

        // Wrong checksum must be rejected without modifying the original binary.
        assert!(replace_binary_atomically(&exe, new_bin, &bad_sha).is_err());
        assert_eq!(std::fs::read(&exe).unwrap(), b"MZ-old-binary");

        // Valid checksum replaces target and preserves .old backup.
        replace_binary_atomically(&exe, new_bin, &good_sha).unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), new_bin);
        assert_eq!(
            std::fs::read(dir.join("gvg-tracker.exe.old")).unwrap(),
            b"MZ-old-binary"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
