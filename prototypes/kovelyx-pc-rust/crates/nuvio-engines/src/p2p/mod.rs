//! P2P torrent streaming engine integration (`nuvio_engine` dynamic C ABI loader).

pub mod engine;
pub mod ffi;
pub mod models;
pub mod playback;

pub use engine::{
    AggregateStats, EngineEvent, EngineEventType, EngineSetup, P2pEngineHandle, P2pStreamMode,
    PreparedStream, StreamRouteStats, desktop_p2p_memory_storage_capacity_bytes,
};
pub use ffi::EngineApi;
pub use models::{
    DEFAULT_P2P_TRACKERS, P2pCacheClearResult, P2pCacheSize, P2pCacheState, P2pError, P2pSettings,
    P2pStreamRequest, P2pStreamingState, P2pTorrentProfile, build_p2p_magnet_uri, canonical_p2p_info_hash,
    format_p2p_megabytes, format_p2p_speed, is_loopback_playback_route,
};
