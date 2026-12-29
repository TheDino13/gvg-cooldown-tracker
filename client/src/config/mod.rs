//! Конфигурация трекера.
//!
//! Допущение: на диске профиль игрока — это папка с двумя файлами, как в разделе
//! «Профили и эталоны»: общий `pack.toml` (триггеры + эталоны, один на гильдию, раздаётся
//! с сервера) и личный `layout.toml` (зоны и настройки overlay). Слитый `profile.toml` из раздела
//! «Модель событий» — иллюстрация, его можно импортировать через [`Profile::from_merged`].

pub mod bundle;
mod client;
pub mod embedded;
mod layout;
mod pack;
mod profile;
mod widget;

pub use client::ClientConfig;
pub use layout::{
    Layout, LayoutMeta, OverlayLayout, OverlayRect, Roi, Zone, DEFAULT_OVERLAY_OPACITY,
    MAX_OVERLAY_OPACITY, MAX_OVERLAY_SCALE, MIN_OVERLAY_OPACITY, MIN_OVERLAY_SCALE,
};
pub use pack::{
    Action, BannerTint, Pack, PackMeta, TriggerCategory, TriggerDef, TriggerKind, TriggerSide,
};
pub use profile::{validate_relative_asset_path, Profile, ResolvedTrigger};
pub use widget::{RendererKind, WidgetConfig};
