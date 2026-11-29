//! Общий пак гильдии: эталоны и настройки триггеров.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Pack {
    pub pack: PackMeta,
    #[serde(rename = "trigger", default)]
    pub triggers: Vec<TriggerDef>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackMeta {
    /// Версия пака. Сервер поднимает её, когда кто-то переснял эталон после патча.
    pub version: u32,
    #[serde(default)]
    pub name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TriggerKind {
    /// Фраза в ленте оповещений («> spawn», «использовал X»).
    Alert,
    /// Иконка баффа/дебаффа в ряду (heal cut, double damage, защита города).
    Buff,
    /// Своя способность на панели.
    Skill,
    /// Только ручная кнопка/хоткей, детектора нет.
    Manual,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    Voice,
    Gui,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TriggerDef {
    pub id: String,
    pub kind: TriggerKind,
    /// Подпись на карточке в GUI; по умолчанию id.
    #[serde(default)]
    pub label: Option<String>,
    /// PNG-эталон относительно папки профиля. Для `manual` не нужен.
    #[serde(default)]
    pub template: Option<PathBuf>,
    #[serde(default = "default_threshold")]
    pub threshold: f32,
    #[serde(default = "default_min_frames")]
    pub min_frames: u32,
    pub lockout_s: f32,
    /// Откат способности: длина таймера в GUI и перевод доли шторки в секунды.
    #[serde(default)]
    pub timer_s: Option<f32>,
    #[serde(default = "default_actions")]
    pub actions: Vec<Action>,
    /// id строки из Custom Voice Lines (Jungle-таб FrostBloom).
    #[serde(default)]
    pub voice_line: Option<String>,
    /// Ручной запуск того же события, например "ctrl+alt+b".
    #[serde(default)]
    pub hotkey: Option<String>,
}

impl TriggerDef {
    pub fn label(&self) -> &str {
        self.label.as_deref().unwrap_or(&self.id)
    }
    pub fn has(&self, a: Action) -> bool {
        self.actions.contains(&a)
    }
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
