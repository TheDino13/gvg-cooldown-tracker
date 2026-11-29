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

pub use client::ClientConfig;
pub use layout::{Layout, LayoutMeta, Roi, Zone};
pub use pack::{Action, Pack, PackMeta, TriggerDef, TriggerKind};
pub use profile::{Profile, ResolvedTrigger};
