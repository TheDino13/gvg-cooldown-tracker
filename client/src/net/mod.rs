//! Связь с FrostBloom: `wss://frostbloom.duckdns.org/ws/tracker/{guild_id}`.
//!
//! Клиент отправляет только небольшой JSON с событием, никаких кадров.

pub mod client;
pub mod pack_sync;
pub mod protocol;
