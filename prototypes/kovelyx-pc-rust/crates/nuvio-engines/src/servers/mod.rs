//! Media Servers integration (Jellyfin, Emby, Plex, Silo).

pub mod matcher;
pub mod mediabrowser;
pub mod messages;
pub mod models;
pub mod plex;
pub mod plex_account;
pub mod provider;
pub mod relay;
pub mod result_values;
pub mod silo;
pub mod silo_account;
pub mod sync;

pub use models::{
    ALL_SERVER_PROVIDERS, EMBY_ID, JELLYFIN_ID, PLEX_ID, PlexDiscoveredServer, SILO_ID, ServerConnection,
    ServerConnectionView, ServerError, ServerFailure, ServerLibrary, ServerMediaKind, ServerProviderInfo,
    ServerSession, ServerSignInInput, normalize_server_address, profile_scoped_device_id,
    server_provider_by_id,
};
