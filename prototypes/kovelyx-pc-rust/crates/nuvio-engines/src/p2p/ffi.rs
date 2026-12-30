//! Dynamic FFI loader for `nuvio_engine.dll` / `libnuvio_engine.dylib` / `libnuvio_engine.so`
//! matching `nuvio_engine.h` v0.1.9 (`NUVIO_ENGINE_API_VERSION == 3`).

use std::ffi::{CStr, c_char, c_void};
use std::path::Path;
use std::sync::Arc;

use libloading::Library;

use super::models::P2pError;

pub const NUVIO_ENGINE_API_VERSION: u32 = 3;

pub const NUVIO_ENGINE_STATUS_OK: u32 = 0;
pub const NUVIO_ENGINE_STATUS_NO_EVENT: u32 = 7;

pub const NUVIO_ENGINE_UPLOAD_DISABLED: u32 = 0;
pub const NUVIO_ENGINE_UPLOAD_UNLIMITED: u32 = 1;

pub const NUVIO_ENGINE_TORRENT_PROFILE_SOFT: u32 = 0;
pub const NUVIO_ENGINE_TORRENT_PROFILE_BALANCED: u32 = 1;
pub const NUVIO_ENGINE_TORRENT_PROFILE_FAST: u32 = 2;

pub const NUVIO_ENGINE_STORAGE_DISK: u32 = 0;
pub const NUVIO_ENGINE_STORAGE_MEMORY: u32 = 1;

pub const NUVIO_ENGINE_EVENT_TORRENT_ADDED: u32 = 1;
pub const NUVIO_ENGINE_EVENT_TORRENT_METADATA_READY: u32 = 2;
pub const NUVIO_ENGINE_EVENT_TORRENT_ERROR: u32 = 3;
pub const NUVIO_ENGINE_EVENT_STREAM_PREPARED: u32 = 4;
pub const NUVIO_ENGINE_EVENT_TORRENT_REMOVED: u32 = 5;
pub const NUVIO_ENGINE_EVENT_STREAM_STOPPED: u32 = 6;
pub const NUVIO_ENGINE_EVENT_DISK_CACHE_RECLAIMED: u32 = 7;

pub const NUVIO_ENGINE_TORRENT_SOURCE_MAGNET: u32 = 0;
pub const NUVIO_ENGINE_STREAM_FLAG_VERIFIED_ONLY: u32 = 1;

pub type NuvioEnginePtr = *mut c_void;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NuvioEngineConfigC {
    pub struct_size: u32,
    pub data_directory: *const c_char,
    pub cache_directory: *const c_char,
    pub memory_cache_capacity_bytes: u64,
    pub disk_cache_capacity_bytes: u64,
    pub listen_port: u16,
    pub reserved_0: u16,
    pub upload_mode: u32,
    pub upload_limit_bytes_per_second: u64,
    pub stream_inactivity_timeout_milliseconds: u32,
    pub reserved_1: u32,
    pub warm_torrent_timeout_milliseconds: u32,
    pub reserved_2: u32,
    pub tls_ca_bundle_path: *const c_char,
    pub torrent_profile: u32,
    pub storage_mode: u32,
    pub memory_storage_capacity_bytes: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NuvioEngineTorrentRequestC {
    pub struct_size: u32,
    pub magnet_uri: *const c_char,
    pub source_type: u32,
    pub reserved_0: u32,
    pub torrent_data: *const u8,
    pub torrent_data_size: usize,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NuvioEngineEventC {
    pub struct_size: u32,
    pub r#type: u32,
    pub sequence: u64,
    pub request_id: u64,
    pub dropped_events: u64,
    pub torrent_id: [c_char; 65],
    pub message: [c_char; 256],
    pub file_index: u32,
    pub reserved_0: u32,
    pub file_size: u64,
    pub stream_id: [c_char; 65],
    pub stream_url: [c_char; 512],
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NuvioEngineStreamRequestC {
    pub struct_size: u32,
    pub torrent_id: *const c_char,
    pub file_index: u32,
    pub flags: u32,
    pub filename_hint: *const c_char,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NuvioEngineStatsC {
    pub struct_size: u32,
    pub active_torrents: u32,
    pub active_streams: u32,
    pub active_http_requests: u32,
    pub connected_peers: u32,
    pub connected_seeds: u32,
    pub pending_piece_reads: u32,
    pub reserved_0: u32,
    pub download_rate_bytes_per_second: u64,
    pub upload_rate_bytes_per_second: u64,
    pub total_payload_download_bytes: u64,
    pub total_payload_upload_bytes: u64,
    pub memory_cache_capacity_bytes: u64,
    pub memory_cache_used_bytes: u64,
    pub memory_cache_hits: u64,
    pub memory_cache_misses: u64,
    pub memory_cache_evictions: u64,
    pub memory_cache_entries: u64,
    pub warm_torrents: u32,
    pub quiesced_torrents: u32,
    pub disk_cache_capacity_bytes: u64,
    pub disk_cache_used_bytes: u64,
    pub disk_cache_protected_bytes: u64,
    pub disk_cache_evictions: u64,
    pub disk_cache_reclaimed_bytes: u64,
    pub disk_cache_over_budget: u8,
    pub reserved_1: [u8; 7],
    pub known_peers: u32,
    pub connect_candidates: u32,
    pub interested_peers: u32,
    pub unchoked_peers: u32,
    pub downloading_peers: u32,
    pub snubbed_peers: u32,
    pub pending_block_requests: u32,
    pub target_block_requests: u32,
    pub timed_out_block_requests: u32,
    pub connecting_peers: u32,
    pub handshaking_peers: u32,
    pub target_piece_peers: u32,
    pub target_piece_unchoked_peers: u32,
    pub target_piece_downloading_peers: u32,
    pub off_target_downloading_peers: u32,
    pub tracker_reply_events: u32,
    pub tracker_error_events: u32,
    pub dht_reply_events: u32,
    pub reserved_2: u32,
    pub tracker_peers_returned: u64,
    pub dht_peers_returned: u64,
    pub peer_connect_events: u64,
    pub peer_disconnect_events: u64,
    pub peer_disconnect_timeouts: u64,
    pub peer_disconnect_connect_failures: u64,
    pub peer_disconnect_redundant: u64,
    pub peer_disconnect_turnover: u64,
    pub peer_disconnect_other: u64,
    pub torrent_finished_events: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NuvioEngineStreamStatsC {
    pub struct_size: u32,
    pub file_index: u32,
    pub file_size: u64,
    pub contiguous_ready_bytes: u64,
    pub verified_file_bytes: u64,
    pub delivered_bytes: u64,
    pub active_demands: u32,
    pub scheduled_pieces: u32,
    pub blocking_pieces: u32,
    pub primary_blocking_piece: u32,
    pub secondary_blocking_piece: u32,
    pub last_ready_piece: u32,
    pub primary_demand_start: u64,
    pub primary_demand_end: u64,
    pub secondary_demand_start: u64,
    pub secondary_demand_end: u64,
    pub schedule_revision: u64,
    pub connected_peers: u32,
    pub connected_seeds: u32,
    pub download_rate_bytes_per_second: u64,
}

pub struct EngineApi {
    pub api_version: unsafe extern "C" fn() -> u32,
    pub version_string: unsafe extern "C" fn() -> *const c_char,
    pub status_message: unsafe extern "C" fn(u32) -> *const c_char,
    pub config_init_sized: unsafe extern "C" fn(*mut NuvioEngineConfigC, u32),
    pub torrent_request_init_sized: unsafe extern "C" fn(*mut NuvioEngineTorrentRequestC, u32),
    pub event_init_sized: unsafe extern "C" fn(*mut NuvioEngineEventC, u32),
    pub stream_request_init_sized: unsafe extern "C" fn(*mut NuvioEngineStreamRequestC, u32),
    pub stats_init_sized: unsafe extern "C" fn(*mut NuvioEngineStatsC, u32),
    pub stream_stats_init_sized: unsafe extern "C" fn(*mut NuvioEngineStreamStatsC, u32),
    pub create: unsafe extern "C" fn(*const NuvioEngineConfigC, *mut NuvioEnginePtr) -> u32,
    pub destroy: unsafe extern "C" fn(NuvioEnginePtr),
    pub add_torrent: unsafe extern "C" fn(NuvioEnginePtr, *const NuvioEngineTorrentRequestC, *mut u64) -> u32,
    pub poll_event: unsafe extern "C" fn(NuvioEnginePtr, *mut NuvioEngineEventC) -> u32,
    pub prepare_stream:
        unsafe extern "C" fn(NuvioEnginePtr, *const NuvioEngineStreamRequestC, *mut u64) -> u32,
    pub stop_stream: unsafe extern "C" fn(NuvioEnginePtr, *const c_char, *mut u64) -> u32,
    pub get_stats: unsafe extern "C" fn(NuvioEnginePtr, *mut NuvioEngineStatsC) -> u32,
    pub get_stream_stats:
        unsafe extern "C" fn(NuvioEnginePtr, *const c_char, *mut NuvioEngineStreamStatsC) -> u32,
    pub reclaim_disk_cache: unsafe extern "C" fn(NuvioEnginePtr, u64, *mut u64) -> u32,
}

impl EngineApi {
    pub fn load(path: &Path) -> Result<Arc<Self>, P2pError> {
        // A bare filename passed to dlopen can pick an unrelated library from the
        // system search path. The Linux locator must identify one specific file.
        #[cfg(target_os = "linux")]
        if !path.is_absolute() {
            return Err(P2pError::LibraryUnavailable(
                "NUVIO_ENGINE_PATH must be an absolute path".into(),
            ));
        }
        let lib = unsafe { Library::new(path) }
            .map_err(|e| P2pError::LibraryUnavailable(format!("{}: {e}", path.display())))?;

        macro_rules! sym {
            ($name:literal, $ty:ty) => {{
                let s: libloading::Symbol<'_, $ty> = unsafe { lib.get($name) }.map_err(|e| {
                    P2pError::LibraryUnavailable(format!(
                        "missing symbol {}: {e}",
                        String::from_utf8_lossy($name)
                    ))
                })?;
                *s
            }};
        }

        let api_version = sym!(b"nuvio_engine_api_version\0", unsafe extern "C" fn() -> u32);
        let ver = unsafe { api_version() };
        if ver != NUVIO_ENGINE_API_VERSION {
            return Err(P2pError::AbiMismatch(ver));
        }

        let api = Self {
            api_version,
            version_string: sym!(
                b"nuvio_engine_version_string\0",
                unsafe extern "C" fn() -> *const c_char
            ),
            status_message: sym!(
                b"nuvio_engine_status_message\0",
                unsafe extern "C" fn(u32) -> *const c_char
            ),
            config_init_sized: sym!(
                b"nuvio_engine_config_init_sized\0",
                unsafe extern "C" fn(*mut NuvioEngineConfigC, u32)
            ),
            torrent_request_init_sized: sym!(
                b"nuvio_engine_torrent_request_init_sized\0",
                unsafe extern "C" fn(*mut NuvioEngineTorrentRequestC, u32)
            ),
            event_init_sized: sym!(
                b"nuvio_engine_event_init_sized\0",
                unsafe extern "C" fn(*mut NuvioEngineEventC, u32)
            ),
            stream_request_init_sized: sym!(
                b"nuvio_engine_stream_request_init_sized\0",
                unsafe extern "C" fn(*mut NuvioEngineStreamRequestC, u32)
            ),
            stats_init_sized: sym!(
                b"nuvio_engine_stats_init_sized\0",
                unsafe extern "C" fn(*mut NuvioEngineStatsC, u32)
            ),
            stream_stats_init_sized: sym!(
                b"nuvio_engine_stream_stats_init_sized\0",
                unsafe extern "C" fn(*mut NuvioEngineStreamStatsC, u32)
            ),
            create: sym!(
                b"nuvio_engine_create\0",
                unsafe extern "C" fn(*const NuvioEngineConfigC, *mut NuvioEnginePtr) -> u32
            ),
            destroy: sym!(b"nuvio_engine_destroy\0", unsafe extern "C" fn(NuvioEnginePtr)),
            add_torrent: sym!(
                b"nuvio_engine_add_torrent\0",
                unsafe extern "C" fn(NuvioEnginePtr, *const NuvioEngineTorrentRequestC, *mut u64) -> u32
            ),
            poll_event: sym!(
                b"nuvio_engine_poll_event\0",
                unsafe extern "C" fn(NuvioEnginePtr, *mut NuvioEngineEventC) -> u32
            ),
            prepare_stream: sym!(
                b"nuvio_engine_prepare_stream\0",
                unsafe extern "C" fn(NuvioEnginePtr, *const NuvioEngineStreamRequestC, *mut u64) -> u32
            ),
            stop_stream: sym!(
                b"nuvio_engine_stop_stream\0",
                unsafe extern "C" fn(NuvioEnginePtr, *const c_char, *mut u64) -> u32
            ),
            get_stats: sym!(
                b"nuvio_engine_get_stats\0",
                unsafe extern "C" fn(NuvioEnginePtr, *mut NuvioEngineStatsC) -> u32
            ),
            get_stream_stats: sym!(
                b"nuvio_engine_get_stream_stats\0",
                unsafe extern "C" fn(NuvioEnginePtr, *const c_char, *mut NuvioEngineStreamStatsC) -> u32
            ),
            reclaim_disk_cache: sym!(
                b"nuvio_engine_reclaim_disk_cache\0",
                unsafe extern "C" fn(NuvioEnginePtr, u64, *mut u64) -> u32
            ),
        };
        // Keep the native engine library loaded for the lifetime of the process:
        // unloading `nuvio_engine.dll` via `FreeLibrary` on Windows can deadlock in DllMain.
        std::mem::forget(lib);
        Ok(Arc::new(api))
    }

    pub fn version(&self) -> String {
        let ptr = unsafe { (self.version_string)() };
        if ptr.is_null() {
            return String::new();
        }
        unsafe { CStr::from_ptr(ptr) }.to_string_lossy().into_owned()
    }

    pub fn check_status(&self, code: u32) -> Result<(), P2pError> {
        if code == NUVIO_ENGINE_STATUS_OK {
            return Ok(());
        }
        let ptr = unsafe { (self.status_message)(code) };
        let message = if ptr.is_null() {
            format!("status {code}")
        } else {
            unsafe { CStr::from_ptr(ptr) }.to_string_lossy().into_owned()
        };
        Err(P2pError::Engine { code, message })
    }
}

pub fn c_char_buf_to_string(buf: &[c_char]) -> String {
    let bytes: Vec<u8> = buf.iter().take_while(|&&c| c != 0).map(|&c| c as u8).collect();
    String::from_utf8_lossy(&bytes).into_owned()
}
