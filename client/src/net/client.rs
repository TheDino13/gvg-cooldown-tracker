//! WebSocket-клиент: постоянное соединение, авторизация первым сообщением,
//! переподключение с нарастающей паузой, выброс событий старше 10 секунд.

use super::protocol::{ClientMsg, ServerMsg};
use crate::config::ClientConfig;
use crate::event::{Bus, BusMsg, Event, Origin};
use anyhow::{bail, Context, Result};
use futures_util::{SinkExt, StreamExt};
use std::time::Duration;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

/// Поздний голос хуже, чем никакого.
pub const MAX_EVENT_AGE_S: f64 = 10.0;

pub fn is_stale(e: &Event, now: f64) -> bool {
    now - e.observed_at > MAX_EVENT_AGE_S
}

/// Нарастающая пауза: 0,5 → 1 → 2 → … → 30 с.
#[derive(Debug, Clone)]
pub struct Backoff {
    cur: Duration,
    min: Duration,
    max: Duration,
}

impl Default for Backoff {
    fn default() -> Self {
        Self { cur: Duration::from_millis(500), min: Duration::from_millis(500), max: Duration::from_secs(30) }
    }
}

impl Backoff {
    pub fn next_delay(&mut self) -> Duration {
        let d = self.cur;
        self.cur = (self.cur * 2).min(self.max);
        d
    }
    pub fn reset(&mut self) {
        self.cur = self.min;
    }
}

/// Главный цикл связи. `outbox` — события этого ПК с `voice`/`gui`, которые надо отправить.
/// Входящие события других офицеров уходят в шину с `Origin::Remote`.
pub async fn run(cfg: ClientConfig, pack_version: u32, mut outbox: mpsc::Receiver<Event>, bus: Bus) {
    let mut backoff = Backoff::default();
    let mut session_active = false;
    loop {
        match session(&cfg, pack_version, &mut outbox, &bus, &mut session_active, &mut backoff).await {
            Ok(()) => tracing::info!("соединение с сервером закрыто"),
            Err(e) => tracing::warn!("связь с сервером: {e:#}"),
        }
        let _ = bus.send(BusMsg::Server { connected: false, session_active });
        let delay = backoff.next_delay();
        tokio::time::sleep(delay).await;
        // События, накопленные офлайн, проверяются на возраст при отправке (is_stale).
    }
}

async fn session(
    cfg: &ClientConfig,
    pack_version: u32,
    outbox: &mut mpsc::Receiver<Event>,
    bus: &Bus,
    session_active_out: &mut bool,
    backoff: &mut Backoff,
) -> Result<()> {
    let ws_url = cfg.ws_url().context("проверка адреса сервера")?;
    let (ws, _) = tokio_tungstenite::connect_async(ws_url).await.context("подключение")?;
    let (mut tx, mut rx) = ws.split();

    let auth = ClientMsg::Auth {
        token: cfg.token.clone(),
        client_id: cfg.client_id.clone(),
        client_version: env!("CARGO_PKG_VERSION").into(),
        pack_version,
    };
    tx.send(Message::text(serde_json::to_string(&auth)?)).await?;

    match next_server_msg(&mut rx).await? {
        ServerMsg::AuthOk { session_active, .. } => {
            backoff.reset();
            *session_active_out = session_active;
            let _ = bus.send(BusMsg::Server { connected: true, session_active });
        }
        ServerMsg::AuthError { reason } => bail!("сервер отклонил токен: {reason}"),
        other => bail!("ожидал auth_ok, пришло {other:?}"),
    }

    let mut ping = tokio::time::interval(Duration::from_secs(20));
    loop {
        tokio::select! {
            Some(e) = outbox.recv() => {
                if is_stale(&e, crate::now_s()) {
                    tracing::debug!("выбрасываю устаревшее событие {}", e.trigger);
                    continue;
                }
                tx.send(Message::text(serde_json::to_string(&ClientMsg::Event { event: e })?)).await?;
            }
            msg = next_server_msg(&mut rx) => match msg? {
                ServerMsg::Event { event, .. } => {
                    if event.client_id != cfg.client_id {
                        let _ = bus.send(BusMsg::Event { event, origin: Origin::Remote });
                    }
                }
                ServerMsg::Session { active } => {
                    *session_active_out = active;
                    let _ = bus.send(BusMsg::Server { connected: true, session_active: active });
                }
                ServerMsg::PackUpdated { version } => { let _ = bus.send(BusMsg::PackUpdated { version }); }
                ServerMsg::Rejected { event_id, reason } => {
                    if reason == "duplicate" {
                        tracing::debug!("событие {event_id} отклонено: {reason}");
                    } else {
                        tracing::warn!("событие {event_id} отклонено сервером: {reason}");
                    }
                }
                ServerMsg::Error { reason } => tracing::warn!("сервер не принял сообщение: {reason}"),
                ServerMsg::Pong | ServerMsg::AuthOk { .. } | ServerMsg::AuthError { .. } | ServerMsg::Unknown => {}
            },
            _ = ping.tick() => {
                tx.send(Message::text(serde_json::to_string(&ClientMsg::Ping)?)).await?;
                // Повтор статуса: окно/консоль подписываются на шину после старта и могли
                // пропустить первое «подключено» (сквозной прогон это поймал).
                let _ = bus.send(BusMsg::Server { connected: true, session_active: *session_active_out });
            }
        }
    }
}

async fn next_server_msg<S>(rx: &mut S) -> Result<ServerMsg>
where
    S: futures_util::Stream<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
{
    loop {
        match rx.next().await {
            None => bail!("сервер закрыл соединение"),
            Some(Err(e)) => return Err(e.into()),
            Some(Ok(Message::Text(t))) => return Ok(serde_json::from_str(&t)?),
            Some(Ok(Message::Close(_))) => bail!("сервер закрыл соединение"),
            Some(Ok(_)) => continue,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::Source;

    #[test]
    fn backoff_grows_and_caps() {
        let mut b = Backoff::default();
        let d: Vec<_> = (0..9).map(|_| b.next_delay().as_millis()).collect();
        assert_eq!(d, vec![500, 1000, 2000, 4000, 8000, 16000, 30000, 30000, 30000]);
        b.reset();
        assert_eq!(b.next_delay().as_millis(), 500);
    }

    #[test]
    fn stale_after_10s() {
        let e = Event::new("boss_spawn", Source::Auto, 0.9, 100.0, "pc");
        assert!(!is_stale(&e, 109.9));
        assert!(is_stale(&e, 110.1));
    }
}
