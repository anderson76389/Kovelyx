//! Stremio addon protocol for NuvioDesktop-rs.
//!
//! Ports the desktop addon layer of NuvioDesktop (`upstream/Dev` @ `3bc13a527`):
//! `AddonTransportUrls.kt` ([`transport`]), `AddonManifestParser.kt` ([`manifest`]),
//! `HomeCatalogParser.kt` ([`catalog`]), `MetaDetailsParser.kt` ([`meta`]),
//! `StreamParser.kt` ([`streams`]), the fetching side of `AddonRepository.kt` ([`client`]) and its
//! installed-addon list ([`repository`]).
//!
//! Parsing is deliberately lenient, like the upstream `ignoreUnknownKeys` serializers: unknown
//! fields are ignored, missing optional fields take their defaults, and one malformed entry never
//! fails a whole catalog.

mod json;

pub mod catalog;
pub mod client;
pub mod events;
pub mod manifest;
pub mod meta;
pub mod repository;
pub mod streams;
pub mod subtitles;
pub mod transport;

pub use catalog::{CatalogPage, parse_catalog};
pub use client::{AddonClient, CatalogRequest};
pub use manifest::parse_manifest;
pub use meta::parse_meta;
pub use repository::AddonRepository;
pub use streams::parse_streams;
pub use transport::{
    ManifestUrlError, catalog_url, ensure_manifest_suffix, normalize_manifest_url, resolve_against_manifest,
    resource_url, transport_base_url,
};

/// Anything that can go wrong while talking to an addon.
#[derive(Debug, thiserror::Error)]
pub enum AddonError {
    #[error(transparent)]
    Url(#[from] ManifestUrlError),
    #[error(transparent)]
    Net(#[from] nuvio_net::NetError),
    #[error(transparent)]
    Storage(#[from] nuvio_storage::StorageError),
    #[error("addon not installed: {0}")]
    NotFound(String),
    /// `AddonRepository.addAddon`: the URL is already in the list. The message is the i18n key
    /// `addon_already_installed`, which the UI translates.
    #[error("addon_already_installed")]
    AlreadyInstalled,
    #[error("invalid JSON: {0}")]
    Json(String),
    #[error("invalid manifest: {0}")]
    Manifest(String),
    #[error("invalid catalog: {0}")]
    Catalog(String),
    #[error("invalid meta: {0}")]
    Meta(String),
    #[error("invalid streams: {0}")]
    Streams(String),
    #[error("request cancelled")]
    Cancelled,
}
