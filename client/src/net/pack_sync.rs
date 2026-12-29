//! Синхронизация пака гильдии с сервера FrostBloom (`GET /api/tracker/{guild_id}/pack`, этап M3).
//!
//! Использует `Authorization: Bearer <token>` (токен роли `tracker`), проверяет схему
//! через `ClientConfig::pack_http_url()`, ограничивает размер ответа и таймаут,
//! сохраняет личные зоны `layout.toml` при обновлении `pack.toml`.

use crate::config::{
    Action, BannerTint, ClientConfig, Profile, TriggerCategory, TriggerDef, TriggerKind,
    TriggerSide,
};
use anyhow::{anyhow, bail, Context, Result};
use serde::Deserialize;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const MAX_PACK_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Deserialize)]
pub struct RemotePackResponse {
    pub version: u32,
    #[serde(default)]
    pub triggers: Vec<RemoteTrigger>,
}

#[derive(Debug, Deserialize)]
pub struct RemoteTrigger {
    pub id: String,
    #[serde(default = "default_kind")]
    pub kind: TriggerKind,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub template: Option<PathBuf>,
    #[serde(default = "default_threshold")]
    pub threshold: f32,
    #[serde(default = "default_min_frames")]
    pub min_frames: u32,
    pub lockout_s: f32,
    #[serde(default)]
    pub timer_s: Option<f32>,
    #[serde(default)]
    pub cooldown_s: Option<f32>,
    #[serde(default = "default_actions")]
    pub actions: Vec<Action>,
    #[serde(default)]
    pub voice_line: Option<String>,
    #[serde(default)]
    pub hotkey: Option<String>,
    #[serde(default)]
    pub short_label: Option<String>,
    #[serde(default)]
    pub icon: Option<PathBuf>,
    #[serde(default)]
    pub category: TriggerCategory,
    #[serde(default)]
    pub side: TriggerSide,
    #[serde(default)]
    pub long_cooldown: bool,
    #[serde(default)]
    pub show_last_s: Option<f32>,
    #[serde(default)]
    pub ocr_patterns: Vec<String>,
    #[serde(default)]
    pub ocr_exclude: Vec<String>,
    #[serde(default)]
    pub banner_tint: Option<BannerTint>,
    #[serde(default)]
    pub toast: Option<bool>,
}

fn default_kind() -> TriggerKind {
    TriggerKind::Manual
}
fn default_threshold() -> f32 {
    0.85
}
fn default_min_frames() -> u32 {
    2
}
fn default_actions() -> Vec<Action> {
    vec![Action::Gui]
}

impl From<RemoteTrigger> for TriggerDef {
    fn from(t: RemoteTrigger) -> Self {
        Self {
            id: t.id,
            kind: t.kind,
            label: t.label.filter(|s| !s.trim().is_empty()),
            description: t.description,
            template: t.template,
            threshold: t.threshold,
            min_frames: t.min_frames,
            lockout_s: t.lockout_s,
            timer_s: t.timer_s,
            cooldown_s: t.cooldown_s,
            actions: t.actions,
            voice_line: t.voice_line,
            hotkey: t.hotkey,
            short_label: t.short_label,
            icon: t.icon,
            category: t.category,
            side: t.side,
            long_cooldown: t.long_cooldown,
            show_last_s: t.show_last_s,
            ocr_patterns: t.ocr_patterns,
            ocr_exclude: t.ocr_exclude,
            banner_tint: t.banner_tint,
            toast: t.toast,
        }
    }
}

/// Скачивает актуальный пак гильдии с сервера (HTTP/HTTPS GET с `Authorization: Bearer`).
pub async fn fetch_remote_pack(cfg: &ClientConfig) -> Result<RemotePackResponse> {
    let url = cfg.pack_http_url()?;
    let body = tokio::time::timeout(REQUEST_TIMEOUT, http_get_json(&url, &cfg.token))
        .await
        .map_err(|_| anyhow!("таймаут загрузки пака с сервера"))??;
    let parsed: RemotePackResponse =
        serde_json::from_slice(&body).context("разбор JSON ответа /api/tracker/*/pack")?;
    Ok(parsed)
}

/// Применяет загруженный пак к локальному профилю, сохраняя личные зоны и overlay.
pub fn apply_remote_pack(profile: &Profile, remote: RemotePackResponse) -> Result<Profile> {
    if remote.triggers.is_empty() {
        bail!("сервер вернул пустой список триггеров");
    }
    let mut updated = profile.clone();
    updated.pack.pack.version = remote.version;
    updated.pack.triggers = remote.triggers.into_iter().map(TriggerDef::from).collect();
    let valid_ids: std::collections::HashSet<&str> = updated
        .pack
        .triggers
        .iter()
        .map(|t| t.id.as_str())
        .collect();
    updated
        .layout
        .zones
        .retain(|z| valid_ids.contains(z.trigger.as_str()));
    updated.validate()?;
    updated.save_pack()?;
    updated.save_layout()?;
    Ok(updated)
}

fn parse_http_url(url: &str) -> Result<(bool, String, u16, String)> {
    let (tls, rest) = if let Some(r) = url.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = url.strip_prefix("http://") {
        (false, r)
    } else {
        bail!("ожидался http:// или https:// URL");
    };
    let (authority, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    let default_port = if tls { 443 } else { 80 };
    let (host, port) = if let Some(r) = authority.strip_prefix('[') {
        let end = r.find(']').ok_or_else(|| anyhow!("некорректный IPv6 хост"))?;
        let host = r[..end].to_string();
        let after = &r[end + 1..];
        let port = if let Some(p) = after.strip_prefix(':') {
            p.parse()?
        } else {
            default_port
        };
        (host, port)
    } else if let Some((h, p)) = authority.rsplit_once(':') {
        (h.to_string(), p.parse()?)
    } else {
        (authority.to_string(), default_port)
    };
    if host.is_empty() {
        bail!("пустой хост");
    }
    Ok((tls, host, port, path.to_string()))
}

async fn http_get_json(url: &str, token: &str) -> Result<Vec<u8>> {
    let (tls, host, port, path) = parse_http_url(url)?;
    let req = format!(
        "GET {path} HTTP/1.1\r\nHost: {host}:{port}\r\nAuthorization: Bearer {token}\r\nAccept: application/json\r\nConnection: close\r\n\r\n"
    );
    let tcp = TcpStream::connect((host.as_str(), port))
        .await
        .with_context(|| format!("подключение к {host}:{port}"))?;

    let raw_response = if tls {
        let mut root_store = rustls::RootCertStore::empty();
        root_store.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let tls_cfg = rustls::ClientConfig::builder()
            .with_root_certificates(root_store)
            .with_no_client_auth();
        let connector = tokio_rustls::TlsConnector::from(Arc::new(tls_cfg));
        let server_name = rustls_pki_types::ServerName::try_from(host.clone())
            .map_err(|_| anyhow!("некорректное DNS/IP имя сервера: {host}"))?;
        let mut stream = connector.connect(server_name, tcp).await?;
        stream.write_all(req.as_bytes()).await?;
        stream.flush().await?;
        read_bounded(&mut stream, MAX_PACK_RESPONSE_BYTES).await?
    } else {
        let mut stream = tcp;
        stream.write_all(req.as_bytes()).await?;
        stream.flush().await?;
        read_bounded(&mut stream, MAX_PACK_RESPONSE_BYTES).await?
    };

    let sep = raw_response
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| anyhow!("некорректный HTTP-ответ сервера"))?;
    let header_text = std::str::from_utf8(&raw_response[..sep])?;
    let status_line = header_text.lines().next().unwrap_or("");
    let status_code: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    if status_code != 200 {
        bail!("сервер вернул HTTP {status_code} при загрузке пака");
    }
    let body = &raw_response[sep + 4..];
    let is_chunked = header_text
        .lines()
        .any(|l| l.to_ascii_lowercase().contains("transfer-encoding:") && l.to_ascii_lowercase().contains("chunked"));
    if is_chunked {
        decode_chunked(body)
    } else {
        Ok(body.to_vec())
    }
}

async fn read_bounded<R: AsyncReadExt + Unpin>(reader: &mut R, limit: usize) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut limited = reader.take((limit + 1) as u64);
    limited.read_to_end(&mut out).await?;
    if out.len() > limit {
        bail!("ответ сервера превышает лимит {limit} байт");
    }
    Ok(out)
}

fn decode_chunked(mut data: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let pos = data
            .windows(2)
            .position(|w| w == b"\r\n")
            .ok_or_else(|| anyhow!("обрыв chunked-ответа"))?;
        let size_str = std::str::from_utf8(&data[..pos])?.split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(size_str, 16)?;
        data = &data[pos + 2..];
        if size == 0 {
            break;
        }
        if data.len() < size + 2 {
            bail!("неполный чанк HTTP-ответа");
        }
        out.extend_from_slice(&data[..size]);
        data = &data[size + 2..];
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn fetches_pack_from_local_http_endpoint_with_bearer_token() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 2048];
            let n = sock.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..n]);
            assert!(req.contains("GET /api/tracker/123/pack HTTP/1.1"));
            assert!(req.contains("Authorization: Bearer secret-tok"));
            let body = r#"{"version":5,"triggers":[{"id":"zeal","kind":"manual","lockout_s":30,"actions":["gui"],"side":"ally"}]}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            sock.write_all(resp.as_bytes()).await.unwrap();
        });

        let cfg = ClientConfig {
            server_url: format!("ws://127.0.0.1:{port}"),
            guild_id: "123".into(),
            token: "secret-tok".into(),
            client_id: "pc-test".into(),
            profile_dir: PathBuf::from("profiles/example"),
            frame_interval_ms: 150,
            capture_target: None,
            allow_insecure_ws: false,
            update_repo: crate::updater::DEFAULT_UPDATE_REPO.into(),
            auto_check_updates: false,
        };
        let pack = fetch_remote_pack(&cfg).await.unwrap();
        server.await.unwrap();
        assert_eq!(pack.version, 5);
        assert_eq!(pack.triggers.len(), 1);
        assert_eq!(pack.triggers[0].id, "zeal");
        assert_eq!(pack.triggers[0].side, TriggerSide::Ally);
    }
}
