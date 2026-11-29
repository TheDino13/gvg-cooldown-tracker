//! `client.toml` рядом с exe: адрес сервера и токен.
//!
//! Допущение: токен роли `tracker` (owner → Tokens) хранится локально в этом файле.
//! В URL он не пишется, а уходит первым сообщением `{"type":"auth"}`.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClientConfig {
    /// Например `wss://frostbloom.duckdns.org`.
    pub server_url: String,
    pub guild_id: String,
    pub token: String,
    /// Имя ПК в событиях (`client_id`), например `pc-arseniy`.
    pub client_id: String,
    /// Папка профиля с `pack.toml` и `layout.toml`.
    #[serde(default = "default_profile_dir")]
    pub profile_dir: PathBuf,
    /// Период захвата кадра, мс (по архитектуре 100–200).
    #[serde(default = "default_frame_ms")]
    pub frame_interval_ms: u64,
}

impl ClientConfig {
    pub fn load(path: &Path) -> anyhow::Result<Self> {
        Ok(toml::from_str(&std::fs::read_to_string(path)?)?)
    }

    pub fn ws_url(&self) -> String {
        format!("{}/ws/tracker/{}", self.server_url.trim_end_matches('/'), self.guild_id)
    }
}

fn default_profile_dir() -> PathBuf {
    PathBuf::from("profiles/default")
}
fn default_frame_ms() -> u64 {
    150
}
