//! Сообщения WebSocket. Полное описание — `docs/protocol.md` в корне каркаса.

use crate::event::Event;
use serde::{Deserialize, Serialize};

/// Клиент → сервер.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientMsg {
    /// Первое сообщение после подключения. Токен роли `tracker`, в URL не пишется.
    Auth { token: String, client_id: String, client_version: String, pack_version: u32 },
    Event { event: Event },
    Ping,
}

impl std::fmt::Debug for ClientMsg {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Auth { client_id, client_version, pack_version, .. } => f
                .debug_struct("Auth")
                .field("token", &"[REDACTED]")
                .field("client_id", client_id)
                .field("client_version", client_version)
                .field("pack_version", pack_version)
                .finish(),
            Self::Event { event } => f.debug_struct("Event").field("event", event).finish(),
            Self::Ping => f.write_str("Ping"),
        }
    }
}

/// Сервер → клиент.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerMsg {
    AuthOk { guild_id: String, session_active: bool, pack_version: u32 },
    AuthError { reason: String },
    /// Событие, принятое сервером (после дедупа), рассылается всем трекерам гильдии,
    /// включая отправителя: это подтверждение.
    Event { event: Event, voiced: bool },
    /// Событие отброшено: дубликат в пределах локаута, неизвестный триггер, устарело.
    Rejected { event_id: uuid::Uuid, reason: String },
    /// Джангл-сессия гильдии началась/закончилась.
    Session { active: bool },
    /// В паке гильдии новая версия (кто-то переснял эталон после патча).
    PackUpdated { version: u32 },
    Pong,
    /// Сервер не разобрал наше сообщение (FrostBloom шлёт `{"type":"error","reason":...}`).
    Error { reason: String },
    /// Любой тип, которого этот клиент ещё не знает: игнорируем, а не рвём соединение.
    #[serde(other)]
    Unknown,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_and_error_messages_parse() {
        let e: ServerMsg = serde_json::from_str(r#"{"type":"error","reason":"bad"}"#).unwrap();
        assert_eq!(e, ServerMsg::Error { reason: "bad".into() });
        let u: ServerMsg = serde_json::from_str(r#"{"type":"something_new","x":1}"#).unwrap();
        assert_eq!(u, ServerMsg::Unknown);
    }

    #[test]
    fn auth_is_tagged() {
        let m = ClientMsg::Auth { token: "t".into(), client_id: "pc".into(), client_version: "0.1.0".into(), pack_version: 1 };
        let v = serde_json::to_value(&m).unwrap();
        assert_eq!(v["type"], "auth");
        assert_eq!(v["token"], "t");
    }

    #[test]
    fn parses_server_messages() {
        let m: ServerMsg = serde_json::from_str(r#"{"type":"session","active":true}"#).unwrap();
        assert_eq!(m, ServerMsg::Session { active: true });
    }
}
