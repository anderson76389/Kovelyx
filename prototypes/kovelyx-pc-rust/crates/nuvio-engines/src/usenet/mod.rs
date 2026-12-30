//! Built-in Usenet (`features/usenet` of NuvioDesktop): indexer searches, the engine sidecar that
//! opens releases, and what the app remembers about them.
//!
//! The engine is the Go `NuvioMedia/nuvio-usenet-engine`, run as a child process on the desktop.
//! Configuration is strictly generic: no indexer or provider presets of any kind.

pub mod engine_host;
pub mod engine_urls;
pub mod error;
pub mod fallback;
pub mod kept_links;
pub mod labels;
pub mod metadata;
pub mod model;
pub mod newznab;
pub mod nntp;
pub mod order;
mod patterns;
pub mod ranking;
pub mod release_values;
pub mod result_values;
pub mod service;
pub mod sidecar;
pub mod source_stats;
pub mod startup_report;
pub mod stats_models;
pub mod streams;
pub mod text;
pub mod tuning;
pub mod unplayable;
pub mod urls;
pub mod validation;
pub mod video_ids;
pub mod xml;
