//! Конфигурация трекера.
//!
//! Допущение: на диске профиль игрока — это папка с двумя файлами, как в разделе
//! «Профили и эталоны»: общий `pack.toml` (триггеры + эталоны, один на гильдию, раздаётся
//! с сервера) и личный `layout.toml` (только зоны). Слитый `profile.toml` из раздела
//! «Модель событий» — иллюстрация, его можно импортировать через [`Profile::from_merged`].

mod client;
mod layout;
mod pack;
mod profile;
mod widget;

pub use client::ClientConfig;
pub use layout::{Layout, LayoutMeta, OverlayLayout, OverlayRect, Roi, Zone};
pub use pack::{Action, Pack, PackMeta, TriggerCategory, TriggerDef, TriggerKind};
pub use profile::{Profile, ResolvedTrigger};
pub use widget::{
    clamp_widget_size, RendererKind, WidgetConfig, DEFAULT_WIDGET_HEIGHT, DEFAULT_WIDGET_WIDTH,
    MAX_WIDGET_HEIGHT, MAX_WIDGET_WIDTH, MIN_WIDGET_HEIGHT, MIN_WIDGET_WIDTH,
};
