//! Глобальные хоткеи (`global-hotkey`): работают, когда фокус в игре.
//! Хоткеи только сигналят боту и ничего не отправляют в игру.
//! Брать сочетания, которых нет в игровых биндах (Ctrl+Alt+…).

use crate::config::Profile;
use anyhow::{Context, Result};
use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use std::collections::HashMap;
use std::str::FromStr;

pub struct Hotkeys {
    _manager: GlobalHotKeyManager,
    by_id: HashMap<u32, String>,
}

/// "ctrl+alt+b" → формат global-hotkey ("ctrl+alt+KeyB").
pub fn normalize(s: &str) -> String {
    s.split('+')
        .map(|p| {
            let p = p.trim();
            if p.len() == 1 && p.chars().all(|c| c.is_ascii_alphabetic()) {
                format!("Key{}", p.to_ascii_uppercase())
            } else if p.len() == 1 && p.chars().all(|c| c.is_ascii_digit()) {
                format!("Digit{p}")
            } else {
                p.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("+")
}

impl Hotkeys {
    /// Регистрирует хоткеи всех триггеров профиля. Должно вызываться на главном потоке
    /// (на Windows хоткеи привязаны к циклу сообщений потока, где создан менеджер).
    pub fn register(profile: &Profile) -> Result<Self> {
        let manager = GlobalHotKeyManager::new().context("менеджер хоткеев")?;
        let mut by_id = HashMap::new();
        for t in &profile.pack.triggers {
            let Some(spec) = &t.hotkey else { continue };
            let hk = HotKey::from_str(&normalize(spec)).with_context(|| format!("хоткей {spec} у {}", t.id))?;
            manager.register(hk).with_context(|| format!("хоткей {spec} занят"))?;
            by_id.insert(hk.id(), t.id.clone());
        }
        Ok(Self { _manager: manager, by_id })
    }

    /// Нажатые с прошлого опроса хоткеи → id триггеров. Вызывается из кадра GUI.
    pub fn poll(&self) -> Vec<String> {
        let mut out = Vec::new();
        while let Ok(ev) = GlobalHotKeyEvent::receiver().try_recv() {
            if ev.state == HotKeyState::Pressed {
                if let Some(t) = self.by_id.get(&ev.id) {
                    out.push(t.clone());
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_doc_style() {
        assert_eq!(normalize("ctrl+alt+b"), "ctrl+alt+KeyB");
        assert_eq!(normalize("Ctrl+Alt+1"), "Ctrl+Alt+Digit1");
        assert!(HotKey::from_str(&normalize("ctrl+alt+b")).is_ok());
    }
}
