//! `client.toml` рядом с exe: адрес сервера, токен и настройки захвата.
//!
//! Допущение: токен роли `tracker` (owner → Tokens) хранится локально в этом файле.
//! В URL он не пишется, а уходит первым сообщением `{"type":"auth"}` или в заголовке
//! `Authorization: Bearer` при загрузке пака.

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::{Path, PathBuf};

#[derive(Clone, Serialize, Deserialize)]
pub struct ClientConfig {
    /// Например `wss://frostbloom.duckdns.org`.
    pub server_url: String,
    pub guild_id: String,
    pub token: String,
    /// Имя ПК в событиях (`client_id`), например `pc-name`.
    pub client_id: String,
    /// Папка профиля с `pack.toml` и `layout.toml`.
    #[serde(default = "default_profile_dir")]
    pub profile_dir: PathBuf,
    /// Период захвата кадра, мс (по архитектуре 100–200).
    #[serde(default = "default_frame_ms")]
    pub frame_interval_ms: u64,
    /// Цель захвата экрана: не задано — основной монитор; `monitor:2` — монитор по индексу (1-based);
    /// `window:Название` — окно, заголовок которого содержит подстроку.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capture_target: Option<String>,
    /// Explicitly allow unencrypted `ws://` for non-localhost servers (not recommended).
    #[serde(default)]
    pub allow_insecure_ws: bool,
    /// GitHub `owner/repo` checked for new app releases (default: `TheDino13/gvg-cooldown-tracker`).
    #[serde(default = "default_update_repo")]
    pub update_repo: String,
    /// Automatically check GitHub Releases on startup.
    #[serde(default = "default_auto_check_updates")]
    pub auto_check_updates: bool,
}

/// Never leak the secret token into Debug logs or error messages.
impl fmt::Debug for ClientConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ClientConfig")
            .field("server_url", &self.server_url)
            .field("guild_id", &self.guild_id)
            .field("token", &"[REDACTED]")
            .field("client_id", &self.client_id)
            .field("profile_dir", &self.profile_dir)
            .field("frame_interval_ms", &self.frame_interval_ms)
            .field("capture_target", &self.capture_target)
            .field("allow_insecure_ws", &self.allow_insecure_ws)
            .field("update_repo", &self.update_repo)
            .field("auto_check_updates", &self.auto_check_updates)
            .finish()
    }
}

pub fn is_valid_guild_id(guild_id: &str) -> bool {
    !guild_id.is_empty()
        && guild_id.len() <= 64
        && guild_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn host_is_loopback(authority: &str) -> bool {
    // authority может быть `localhost:8765`, `127.0.0.1:8765`, `[::1]:8765`, `::1`.
    let host = if let Some(rest) = authority.strip_prefix('[') {
        rest.split(']').next().unwrap_or("")
    } else {
        authority.split(':').next().unwrap_or("")
    };
    matches!(host, "localhost" | "127.0.0.1" | "::1")
}

fn validate_server_url(raw: &str, allow_insecure: bool) -> Result<(&str, &str)> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() || trimmed.bytes().any(|b| b.is_ascii_control() || b == b' ') {
        bail!("invalid server_url");
    }
    let (scheme, rest) = trimmed
        .split_once("://")
        .ok_or_else(|| anyhow::anyhow!("server_url must start with wss:// or ws://"))?;
    let authority = rest.split('/').next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
        bail!("server_url contains an invalid host or embedded credentials");
    }
    match scheme {
        "wss" | "https" => Ok((scheme, rest)),
        "ws" | "http" => {
            if allow_insecure || host_is_loopback(authority) {
                Ok((scheme, rest))
            } else {
                bail!(
                    "unencrypted {scheme}:// is disabled for remote servers; use wss:// (or set allow_insecure_ws = true for local debugging)"
                )
            }
        }
        other => bail!("unsupported server_url scheme: {other}"),
    }
}

impl ClientConfig {
    pub fn load(path: &Path) -> Result<Self> {
        let cfg: Self = toml::from_str(&std::fs::read_to_string(path)?)?;
        cfg.validate()?;
        Ok(cfg)
    }

    /// Creates a safe local default config when launching the portable desktop app for the first time.
    pub fn default_portable(profile_dir: PathBuf) -> Self {
        let host_id = std::env::var("COMPUTERNAME")
            .or_else(|_| std::env::var("HOSTNAME"))
            .ok()
            .map(|s| {
                s.chars()
                    .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
                    .take(32)
                    .collect::<String>()
            })
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "officer-pc".into());
        Self {
            server_url: "wss://frostbloom.duckdns.org".into(),
            guild_id: "000000000".into(),
            token: String::new(),
            client_id: host_id,
            profile_dir,
            frame_interval_ms: default_frame_ms(),
            capture_target: None,
            allow_insecure_ws: false,
            update_repo: default_update_repo(),
            auto_check_updates: default_auto_check_updates(),
        }
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        self.validate()?;
        std::fs::write(path, toml::to_string_pretty(self)?)?;
        Ok(())
    }

    pub fn validate(&self) -> Result<()> {
        if !is_valid_guild_id(&self.guild_id) {
            bail!(
                "invalid guild_id '{}': only ASCII letters, digits, '_' and '-' are allowed (1..=64)",
                self.guild_id
            );
        }
        if self.client_id.trim().is_empty() || self.client_id.len() > 64 {
            bail!("client_id must be non-empty and at most 64 characters");
        }
        if self.frame_interval_ms < 50 || self.frame_interval_ms > 5000 {
            bail!("frame_interval_ms must be between 50 and 5000");
        }
        validate_server_url(&self.server_url, self.allow_insecure_ws)?;
        if !self.update_repo.trim().is_empty() {
            crate::updater::validate_repo_slug(&self.update_repo)?;
        }
        Ok(())
    }

    /// Безопасный WebSocket URL (`/ws/tracker/{guild_id}`).
    pub fn ws_url(&self) -> Result<String> {
        self.validate()?;
        let (scheme, rest) = validate_server_url(&self.server_url, self.allow_insecure_ws)?;
        let ws_scheme = match scheme {
            "https" => "wss",
            "http" => "ws",
            other => other,
        };
        Ok(format!("{ws_scheme}://{rest}/ws/tracker/{}", self.guild_id))
    }

    /// Безопасный HTTP/HTTPS URL для загрузки пака гильдии (`/api/tracker/{guild_id}/pack`).
    pub fn pack_http_url(&self) -> Result<String> {
        self.validate()?;
        let (scheme, rest) = validate_server_url(&self.server_url, self.allow_insecure_ws)?;
        let http_scheme = match scheme {
            "wss" => "https",
            "ws" => "http",
            other => other,
        };
        Ok(format!(
            "{http_scheme}://{rest}/api/tracker/{}/pack",
            self.guild_id
        ))
    }
}

fn default_profile_dir() -> PathBuf {
    PathBuf::from("profiles/example")
}
fn default_frame_ms() -> u64 {
    150
}
fn default_update_repo() -> String {
    crate::updater::DEFAULT_UPDATE_REPO.to_string()
}
fn default_auto_check_updates() -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(server_url: &str, guild_id: &str) -> ClientConfig {
        ClientConfig {
            server_url: server_url.into(),
            guild_id: guild_id.into(),
            token: "super-secret-token".into(),
            client_id: "pc-test".into(),
            profile_dir: PathBuf::from("profiles/example"),
            frame_interval_ms: 150,
            capture_target: None,
            allow_insecure_ws: false,
            update_repo: default_update_repo(),
            auto_check_updates: true,
        }
    }

    #[test]
    fn debug_redacts_token() {
        let cfg = sample("wss://frostbloom.duckdns.org", "123456");
        let rendered = format!("{cfg:?}");
        assert!(!rendered.contains("super-secret-token"));
        assert!(rendered.contains("[REDACTED]"));
    }

    #[test]
    fn rejects_guild_id_path_traversal_and_remote_plaintext_ws() {
        assert!(sample("wss://frostbloom.duckdns.org", "123/../admin")
            .ws_url()
            .is_err());
        assert!(sample("ws://frostbloom.duckdns.org", "123")
            .ws_url()
            .is_err());
        assert!(sample("wss://user:pass@frostbloom.duckdns.org", "123")
            .ws_url()
            .is_err());
        // Localhost ws:// разрешён для локальных тестов.
        assert_eq!(
            sample("ws://127.0.0.1:8765/", "123").ws_url().unwrap(),
            "ws://127.0.0.1:8765/ws/tracker/123"
        );
        assert_eq!(
            sample("wss://frostbloom.duckdns.org/", "123")
                .pack_http_url()
                .unwrap(),
            "https://frostbloom.duckdns.org/api/tracker/123/pack"
        );
    }
}
