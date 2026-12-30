//! MDBList (`features/mdblist` at `upstream/Dev` @ `3bc13a527`).
//!
//! - [`http`]: request/response models, error kinds, the rate-limited HTTP client and the
//!   network engine (`MdbListHttpModels`, `MdbListHttpClient`, `MdbListNetworkEngine`).
//! - [`auth`]: per-profile credentials and the OAuth device flow (`MdbListAuthModels`,
//!   `MdbListAuthStore`, `MdbListAuthRepository`).
//! - [`api`]: authorized requests and the `/user` identity (`MdbListApiClient`).
//! - [`sync`]: the stored snapshot, the response decoders and the incremental synchronization
//!   (`MdbListSyncModels`, `MdbListSyncDecoders`, `MdbListWatchedDecoder`, `MdbListSyncEngine`,
//!   `MdbListSyncRemote`, `MdbListMediaIndex`).
//! - [`sync_repository`]: the published state of the current account (`MdbListSyncRepository`).
//! - [`projection`]: progress, next-up seeds and watched items of a snapshot
//!   (`MdbListProgressProjection`) and the addon/TMDB episode numbering (`MdbListEpisodeMapping`).
//! - [`library_models`]: the stored library data.
//! - [`library`]: tabs, list decoders, the library remote, projection, membership writes and the
//!   library service (`MdbListLibraryDecoder`, `MdbListLibraryRemote`, `MdbListLibraryProjection`,
//!   `MdbListLibraryWriter`, `MdbListLibraryService`).
//! - [`ratings`]: the ratings settings, client, decoder, batching repository and metadata
//!   service (`MdbListSettings`, `MdbListRatingsClient`, `MdbListRatingsDecoder`,
//!   `MdbListRatingsRepository`, `MdbListMetadataService`, `RottenTomatoesRating`).
//! - [`services`]: the scrobble, playback clear and watched-history writes
//!   (`MdbListScrobbleService`, `MdbListHistoryService`).
//! - [`writes`]: mutation targets, the scrobble receipt and the watched-history payload and
//!   receipt (`MdbListMutationTarget`, `MdbListScrobbleReceipt`, `MdbListHistoryPayload`).

pub mod api;
pub mod auth;
pub mod http;
pub mod library;
pub mod library_models;
pub mod projection;
pub mod ratings;
pub mod services;
pub mod sync;
pub mod sync_repository;
pub mod user_ratings;
pub mod writes;

pub use api::MdbListApiClient;
pub use auth::{
    MdbListAuthPersistence, MdbListAuthRepository, MdbListAuthScope, MdbListAuthState, MdbListAuthStore,
    MdbListAuthorization, MdbListDevicePollResult, MdbListDeviceSession, MdbListTokens, MdbListUser,
};
pub use http::{
    MdbListAuthError, MdbListConfiguration, MdbListError, MdbListHttpClient, MdbListHttpEngine,
    MdbListHttpMethod, MdbListHttpRequest, MdbListHttpResponse, MdbListNetworkEngine, MdbListSyncError,
};
