//! Ядро GvG Cooldown Tracker.
//!
//! Принципы (из архитектуры, без исключений):
//! - читаем только пиксели экрана: ни памяти процесса, ни трафика игры, ничего не внедряем;
//! - ничего не нажимаем за игрока: хоткеи только сигналят боту;
//! - основное окно выводится на второй монитор; опциональный overlay — отдельный UI-процесс
//!   того же exe, без инжекта, хуков в игру и чтения её памяти;
//! - у человека всегда есть ручная кнопка.
//!
//! Модули:
//! - [`config`]   — пак гильдии (`pack.toml`), личная раскладка (`layout.toml`), `client.toml`;
//! - [`capture`]  — источники кадров: Windows Graphics Capture и папка кадров для `--replay`;
//! - [`detect`]   — детекторы: NCC для оповещений и баффов, шторка баффа, яркость своих скиллов;
//! - [`pipeline`] — дебаунс (`min_frames`) и локаут (`lockout_s`), превращает наблюдения в события;
//! - [`event`]    — формат события и внутренняя шина;
//! - [`net`]      — WebSocket-клиент к FrostBloom (`/ws/tracker/{guild_id}`);
//! - [`replay`]   — прогон записи GvG через тот же конвейер и подсчёт пропусков/ложных;
//! - [`runtime`]  — склейка: поток захвата → конвейер → шина → GUI и сервер.

pub mod capture;
pub mod config;
pub mod detect;
pub mod event;
pub mod net;
pub mod pipeline;
pub mod replay;
pub mod runtime;
pub mod updater;

#[cfg(feature = "gui")]
pub mod gui;
#[cfg(feature = "gui")]
pub mod hotkeys;

/// Текущее время в секундах Unix (как `observed_at` в событии).
pub fn now_s() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}
