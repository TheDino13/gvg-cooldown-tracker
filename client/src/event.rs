//! Формат события и внутренняя шина.
//!
//! Ручные триггеры кладут в шину такое же событие с `source: manual`: для остальной системы
//! они неотличимы от автоматических.

use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Auto,
    Manual,
    /// Будущий модуль распознавания речи («босс пошёл» в микрофон).
    Voice,
}

/// `{"event_id": "uuid4", "trigger": "boss_spawn", "source": "auto", "confidence": 0.93,
///   "observed_at": 1764380000.123, "client_id": "pc-name"}`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Event {
    pub event_id: Uuid,
    pub trigger: String,
    pub source: Source,
    pub confidence: f32,
    /// Время кадра (или нажатия) в секундах Unix.
    pub observed_at: f64,
    pub client_id: String,
    /// Допущение: для `buff` клиент передаёт прошедшую долю отката, прочитанную со шторки,
    /// чтобы таймер у других офицеров стартовал не с нуля. Необязательное поле.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elapsed_frac: Option<f32>,
}

impl Event {
    pub fn new(trigger: impl Into<String>, source: Source, confidence: f32, observed_at: f64, client_id: impl Into<String>) -> Self {
        Self {
            event_id: Uuid::new_v4(),
            trigger: trigger.into(),
            source,
            confidence,
            observed_at,
            client_id: client_id.into(),
            elapsed_frac: None,
        }
    }

    pub fn manual(trigger: impl Into<String>, client_id: impl Into<String>) -> Self {
        Self::new(trigger, Source::Manual, 1.0, crate::now_s(), client_id)
    }
}

/// Откуда событие попало в шину.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// Заметил этот ПК (детектор или ручная кнопка).
    Local,
    /// Пришло с сервера от другого офицера.
    Remote,
}

/// Состояние строки статуса GUI (собирается из `BusMsg::Capture` и `BusMsg::Server`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Status {
    pub capture_running: bool,
    pub detection_fps: f32,
    pub black_frame_warning: bool,
    pub server_connected: bool,
    pub jungle_session_active: bool,
}

#[derive(Debug, Clone)]
pub enum BusMsg {
    Event { event: Event, origin: Origin },
    /// Кнопка «сбросить таймер» в GUI.
    ResetTimer { trigger: String },
    /// Поток захвата: идёт ли захват, FPS детекции и предупреждение о чёрных кадрах.
    Capture { running: bool, fps: f32, black_frame: bool },
    /// Связь с сервером и джангл-сессия гильдии.
    Server { connected: bool, session_active: bool },
    /// Сервер раздал новую версию пака.
    PackUpdated { version: u32 },
}

pub type Bus = broadcast::Sender<BusMsg>;

pub fn new_bus() -> Bus {
    broadcast::channel(256).0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serializes_like_architecture_doc() {
        let mut e = Event::new("boss_spawn", Source::Auto, 0.93, 1764380000.123, "pc-name");
        e.event_id = Uuid::nil();
        let v: serde_json::Value = serde_json::to_value(&e).unwrap();
        assert_eq!(v["source"], "auto");
        assert_eq!(v["trigger"], "boss_spawn");
        assert!(v.get("elapsed_frac").is_none());
        let back: Event = serde_json::from_value(v).unwrap();
        assert_eq!(back, e);
    }
}
