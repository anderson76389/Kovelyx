//! The Trakt snapshot engine (upstream PR #2961, `features/trakt/TraktSync*.kt`,
//! `TraktHistoryService.kt`, `TraktRatings.kt`): one stored snapshot per profile, read again
//! only where `/sync/last_activities` moved, projected into Continue Watching, the watched
//! history and the ratings, and patched by the receipt of every confirmed write.
//!
//! - `models`, `TraktSyncModels.kt`.
//! - `http`, the requests the module sends, behind a trait so tests run without a network.
//! - `remote`, `TraktSyncRemote.kt`, the reads.
//! - `engine`, `TraktSyncEngine.kt` and `TraktRefreshPolicy.kt`.
//! - `receipt`, `TraktMutationReceipt.kt`.
//! - `projection`, `TraktSnapshotProjection.kt`.
//! - `repository`, `TraktSyncRepository.kt`.
//! - `history`, `TraktHistoryService.kt`, the history and playback writes.
//! - `ratings`, `TraktRatings.kt`, the rating writes.
//! - `episodes`, `TraktAddonEpisodeCache.kt` and `TraktWatchedEpisodeMappings.kt`.

pub mod engine;
pub mod episodes;
pub mod history;
pub mod http;
pub mod models;
pub mod projection;
pub mod ratings;
pub mod receipt;
pub mod remote;
pub mod repository;
#[cfg(test)]
pub(crate) mod test_support;
