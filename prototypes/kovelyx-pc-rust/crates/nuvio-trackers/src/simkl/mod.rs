//! Simkl (`features/simkl` at `upstream/Dev` @ `3bc13a527`).
//!
//! - [`api`]: the request model, pacing, retries and errors (`SimklApiClient`,
//!   `SimklApiMetadata`).
//! - [`auth`]: the desktop PIN sign-in, the per-profile credentials and the user settings
//!   (`SimklAuthModels`, `SimklPinAuthorization`, `SimklAuthRepository`, `SimklAuthStorage`).
//! - [`library`]: the list statuses as library sections and the membership rules
//!   (`SimklLibraryProjection`, `SimklLibraryAdapter`).
//! - [`models`]: the sync payloads and the stored snapshot (`SimklSyncModels`,
//!   `SimklAnimeIdPreference`).
//! - [`projections`]: watched items, playback progress, alternate keys, siblings, media
//!   references and the Continue Watching exclusions (`SimklProjections`,
//!   `SimklPlaybackReconciliation`, `SimklAnimeWatchedFallback`).
//! - [`sync`]: the remote and the incremental sync (`SimklSyncRemote`, `SimklSyncEngine`,
//!   `SimklPlaybackMerge`).
//! - [`sync_repository`]: the stored snapshot of the current profile and its refresh policy
//!   (`SimklSyncRepository`, `SimklRefreshPolicy`, `SimklSyncStorage`).
//! - [`rewatch`]: when a write asks for a rewatch and the question before a playback
//!   (`SimklRewatchMode`, `SimklRewatchConsentRepository`).
//! - [`rewatch_runs`]: the runs of the account's rewatch sessions (`SimklRewatchRuns`).
//! - [`mutations`]: the history, list and scrobble writes, their receipts and how they change
//!   the snapshot (`SimklMutationRepository`, `SimklMutationReceipt`,
//!   `SimklMutationReconciliation`, `SimklScrobbleResult`, `SimklScrobbleReconciliation`).
//! - [`tracker`]: the marks, rewatch writes and scrobbles of the connected account
//!   (`SimklMutationRepository`).

pub mod api;
pub mod auth;
pub mod library;
pub mod models;
pub mod mutations;
pub mod projections;
pub mod ratings;
pub mod rewatch;
pub mod rewatch_runs;
pub mod sync;
pub mod sync_repository;
pub mod tracker;

pub use api::{
    SimklApiClient, SimklApiError, SimklApiRequest, SimklApiResponse, SimklConfig, SimklCredentialSource,
    SimklHttpEngine, SimklHttpMethod, SimklNetworkEngine, SimklRetryPolicy,
};
pub use auth::{
    SimklAuthError, SimklAuthPersistence, SimklAuthRepository, SimklAuthUiState, SimklConnectStart,
    SimklConnectionMode, SimklPinOutcome, SimklPinPlan,
};
