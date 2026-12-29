//! Глобальные хоткеи (`global-hotkey`): работают, когда фокус в игре.
//! Хоткеи только сигналят боту и управляют собственным GUI; ничего не отправляют в игру.
//! Брать сочетания, которых нет в игровых биндах (Ctrl+Alt+…).

use crate::config::Profile;
use anyhow::{Context, Result};
use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use std::collections::HashMap;
use std::str::FromStr;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HotkeyAction {
    Fire(String),
    ToggleOverlayEdit,
}

pub struct Hotkeys {
    _manager: GlobalHotKeyManager,
    by_id: HashMap<u32, String>,
    overlay_edit_id: Option<u32>,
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
    /// Прежний вариант без хоткея overlay.
    pub fn register(profile: &Profile) -> Result<Self> {
        Self::register_with_overlay(profile, "")
    }

    /// Регистрирует хоткеи триггеров и отдельный хоткей режима позиции overlay.
    /// Должно вызываться на главном потоке (на Windows хоткеи привязаны к циклу сообщений
    /// потока, где создан менеджер). Пустой `overlay_edit_hotkey` отключает эту регистрацию.
    pub fn register_with_overlay(profile: &Profile, overlay_edit_hotkey: &str) -> Result<Self> {
        let manager = GlobalHotKeyManager::new().context("менеджер хоткеев")?;
        let mut by_id = HashMap::new();

        // Overlay регистрируем первым и независимо: конфликт одного игрового триггера
        // не должен отключать ни позиционирование, ни остальные рабочие хоткеи.
        let overlay_edit_id = if overlay_edit_hotkey.trim().is_empty() {
            None
        } else {
            let result: Result<HotKey> = (|| {
                let hk = HotKey::from_str(&normalize(overlay_edit_hotkey))
                    .with_context(|| format!("хоткей overlay {overlay_edit_hotkey}"))?;
                manager
                    .register(hk)
                    .with_context(|| format!("хоткей overlay {overlay_edit_hotkey} занят"))?;
                Ok(hk)
            })();
            match result {
                Ok(hk) => Some(hk.id()),
                Err(e) => {
                    tracing::warn!("хоткей overlay не зарегистрирован: {e:#}");
                    None
                }
            }
        };

        for t in &profile.pack.triggers {
            let Some(spec) = &t.hotkey else { continue };
            let result: Result<HotKey> = (|| {
                let hk = HotKey::from_str(&normalize(spec))
                    .with_context(|| format!("хоткей {spec} у {}", t.id))?;
                manager
                    .register(hk)
                    .with_context(|| format!("хоткей {spec} занят"))?;
                Ok(hk)
            })();
            match result {
                Ok(hk) => {
                    by_id.insert(hk.id(), t.id.clone());
                }
                Err(e) => tracing::warn!("хоткей триггера {} не зарегистрирован: {e:#}", t.id),
            }
        }
        Ok(Self {
            _manager: manager,
            by_id,
            overlay_edit_id,
        })
    }

    /// Нажатые с прошлого опроса хоткеи → действия. Вызывается из кадра GUI.
    pub fn poll(&self) -> Vec<HotkeyAction> {
        let mut out = Vec::new();
        while let Ok(ev) = GlobalHotKeyEvent::receiver().try_recv() {
            if ev.state != HotKeyState::Pressed {
                continue;
            }
            if self.overlay_edit_id == Some(ev.id) {
                out.push(HotkeyAction::ToggleOverlayEdit);
            } else if let Some(t) = self.by_id.get(&ev.id) {
                out.push(HotkeyAction::Fire(t.clone()));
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
        assert_eq!(normalize("ctrl+alt+w"), "ctrl+alt+KeyW");
        assert!(HotKey::from_str(&normalize("ctrl+alt+b")).is_ok());
    }
}
