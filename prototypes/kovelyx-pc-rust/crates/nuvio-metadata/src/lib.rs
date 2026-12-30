//! Metadata providers for NuvioDesktop-rs.
//!
//! - [`tmdb`]: TMDB settings (`TmdbSettingsRepository`), id resolution (`TmdbService`) and the
//!   image and age-rating helpers the enrichment uses.
//! - [`trailer`]: in-app trailer sources (`InAppYouTubeExtractor`, `TrailerPlaybackResolver`).

pub mod episode_ratings;
pub mod parental_guide;
pub mod tmdb;
pub mod trailer;
