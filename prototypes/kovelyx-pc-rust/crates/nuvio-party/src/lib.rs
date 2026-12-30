//! Pure watch-party core (`features/party` in NuvioDesktop).
//!
//! Models, wire schemas, code helpers, source matching, shareable-stream conversion,
//! playback-sync rules, clock anchoring and chat merge/rows. No OS, network, disk or UI.

mod api;
mod chat;
mod chat_service;
mod clock;
mod code;
mod companion;
mod models;
mod player_sync;
mod realtime;
mod repository;
mod source;
mod stream;
mod sync;

pub use api::*;
pub use chat::*;
pub use chat_service::*;
pub use clock::{PartyClock, PartyTimeMark};
pub use code::*;
pub use companion::*;
pub use models::*;
pub use player_sync::*;
pub use realtime::*;
pub use repository::*;
pub use stream::*;
pub use sync::*;
