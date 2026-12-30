//! TMDB (`features/tmdb`).

pub mod age_ratings;
pub mod collection_source;
pub mod images;
pub mod metadata;
pub mod service;
pub mod settings;

pub use metadata::{TmdbMetadataService, apply_enrichment, tmdb_numeric_id};
pub use service::{TMDB_API_BASE, TmdbService, build_tmdb_url, normalize_media_type};
pub use settings::{TmdbSettings, TmdbSettingsPatch, normalize_language, normalize_tmdb_language};
