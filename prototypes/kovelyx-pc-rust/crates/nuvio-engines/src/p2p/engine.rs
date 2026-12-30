//! Safe wrapper around a `nuvio_engine` native handle, following the JVM binding the upstream
//! desktop app uses (`nuvio-engine-jvm-0.1.9.jar`, `com.nuvio.engine.NuvioEngine`):
//!
//! - one event loop polls the engine every 20 ms; every event is published to the listener and
//!   events carrying a request id complete the pending command (`TorrentError` fails it, the
//!   expected type completes it), with no command timeout;
//! - aggregate stats are sampled once a second (`STATS_SAMPLE_INTERVAL_NANOSECONDS`);
//! - dropped events fail every pending command.

use std::collections::HashMap;
use std::ffi::CString;
use std::mem::{size_of, zeroed};
use std::path::Path;
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::ffi::{
    EngineApi, NUVIO_ENGINE_EVENT_DISK_CACHE_RECLAIMED, NUVIO_ENGINE_EVENT_STREAM_PREPARED,
    NUVIO_ENGINE_EVENT_STREAM_STOPPED, NUVIO_ENGINE_EVENT_TORRENT_ADDED, NUVIO_ENGINE_EVENT_TORRENT_ERROR,
    NUVIO_ENGINE_EVENT_TORRENT_METADATA_READY, NUVIO_ENGINE_EVENT_TORRENT_REMOVED,
    NUVIO_ENGINE_STATUS_NO_EVENT, NUVIO_ENGINE_STATUS_OK, NUVIO_ENGINE_STORAGE_DISK,
    NUVIO_ENGINE_STORAGE_MEMORY, NUVIO_ENGINE_STREAM_FLAG_VERIFIED_ONLY,
    NUVIO_ENGINE_TORRENT_PROFILE_BALANCED, NUVIO_ENGINE_TORRENT_PROFILE_FAST,
    NUVIO_ENGINE_TORRENT_PROFILE_SOFT, NUVIO_ENGINE_TORRENT_SOURCE_MAGNET, NUVIO_ENGINE_UPLOAD_DISABLED,
    NUVIO_ENGINE_UPLOAD_UNLIMITED, NuvioEngineConfigC, NuvioEngineEventC, NuvioEnginePtr, NuvioEngineStatsC,
    NuvioEngineStreamRequestC, NuvioEngineStreamStatsC, NuvioEngineTorrentRequestC, c_char_buf_to_string,
};
use super::models::{P2pCacheSize, P2pError, P2pSettings, P2pTorrentProfile};

/// `NuvioEngineConfig` defaults of the JVM binding.
const MEMORY_CACHE_CAPACITY_BYTES: u64 = 64 * 1024 * 1024;
const WARM_TORRENT_TIMEOUT_MS: u32 = 60_000;
/// `NuvioEngine.EVENT_POLL_INTERVAL_MILLISECONDS`.
const EVENT_POLL_INTERVAL: Duration = Duration::from_millis(20);
/// `NuvioEngine.STATS_SAMPLE_INTERVAL_NANOSECONDS`.
const STATS_SAMPLE_INTERVAL: Duration = Duration::from_secs(1);
/// How often a waiting command checks whether its caller gave up (coroutine cancellation).
const CANCEL_CHECK_INTERVAL: Duration = Duration::from_millis(50);

/// `MinP2pMemoryStorageBytes` / `MaxDesktopP2pMemoryStorageBytes`.
pub const MIN_P2P_MEMORY_STORAGE_BYTES: u64 = 128 * 1024 * 1024;
pub const MAX_DESKTOP_P2P_MEMORY_STORAGE_BYTES: u64 = 2 * 1024 * 1024 * 1024;

/// `desktopP2pMemoryStorageCapacityBytes`: an eighth of the machine's memory, within limits.
pub fn desktop_p2p_memory_storage_capacity_bytes(total_memory_bytes: u64) -> u64 {
    (total_memory_bytes / 8).clamp(MIN_P2P_MEMORY_STORAGE_BYTES, MAX_DESKTOP_P2P_MEMORY_STORAGE_BYTES)
}

#[derive(Debug, Clone)]
pub struct PreparedStream {
    pub stream_id: String,
    pub local_url: String,
    pub torrent_id: String,
    pub file_index: u32,
    pub file_size: u64,
}

#[derive(Debug, Clone, Default)]
pub struct AggregateStats {
    pub peers: u32,
    pub seeds: u32,
    pub download_speed: u64,
    pub upload_speed: u64,
    pub payload_downloaded: u64,
    pub disk_used: u64,
    pub disk_protected: u64,
    pub disk_reclaimed: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum P2pStreamMode {
    #[default]
    Playback,
    Download,
}

impl P2pStreamMode {
    fn flags(self) -> u32 {
        match self {
            P2pStreamMode::Playback => 0,
            P2pStreamMode::Download => NUVIO_ENGINE_STREAM_FLAG_VERIFIED_ONLY,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct StreamRouteStats {
    pub file_size: u64,
    pub contiguous_ready: u64,
    pub verified: u64,
    pub delivered: u64,
    pub connected_peers: u32,
    pub connected_seeds: u32,
    pub download_rate_bytes_per_second: u64,
}

impl StreamRouteStats {
    /// `NuvioStreamStats.bufferProgress`.
    pub fn buffer_progress(&self) -> f32 {
        ratio(self.contiguous_ready, self.file_size)
    }

    /// `NuvioStreamStats.fileProgress`.
    pub fn file_progress(&self) -> f32 {
        ratio(self.verified, self.file_size)
    }
}

fn ratio(part: u64, whole: u64) -> f32 {
    if whole == 0 {
        0.0
    } else {
        (part as f64 / whole as f64).clamp(0.0, 1.0) as f32
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EngineEventType {
    TorrentAdded,
    TorrentMetadataReady,
    TorrentError,
    StreamPrepared,
    TorrentRemoved,
    StreamStopped,
    DiskCacheReclaimed,
    Other(u32),
}

impl From<u32> for EngineEventType {
    fn from(value: u32) -> Self {
        match value {
            NUVIO_ENGINE_EVENT_TORRENT_ADDED => Self::TorrentAdded,
            NUVIO_ENGINE_EVENT_TORRENT_METADATA_READY => Self::TorrentMetadataReady,
            NUVIO_ENGINE_EVENT_TORRENT_ERROR => Self::TorrentError,
            NUVIO_ENGINE_EVENT_STREAM_PREPARED => Self::StreamPrepared,
            NUVIO_ENGINE_EVENT_TORRENT_REMOVED => Self::TorrentRemoved,
            NUVIO_ENGINE_EVENT_STREAM_STOPPED => Self::StreamStopped,
            NUVIO_ENGINE_EVENT_DISK_CACHE_RECLAIMED => Self::DiskCacheReclaimed,
            other => Self::Other(other),
        }
    }
}

/// `NuvioEvent`.
#[derive(Debug, Clone)]
pub struct EngineEvent {
    pub event_type: EngineEventType,
    pub request_id: u64,
    pub dropped_events: u64,
    pub torrent_id: Option<String>,
    pub stream_id: Option<String>,
    pub message: Option<String>,
    pub file_index: u32,
    pub file_size: u64,
    pub stream_url: Option<String>,
}

fn non_empty(value: String) -> Option<String> {
    (!value.is_empty()).then_some(value)
}

impl From<&NuvioEngineEventC> for EngineEvent {
    fn from(raw: &NuvioEngineEventC) -> Self {
        Self {
            event_type: EngineEventType::from(raw.r#type),
            request_id: raw.request_id,
            dropped_events: raw.dropped_events,
            torrent_id: non_empty(c_char_buf_to_string(&raw.torrent_id)),
            stream_id: non_empty(c_char_buf_to_string(&raw.stream_id)),
            message: non_empty(c_char_buf_to_string(&raw.message)),
            file_index: raw.file_index,
            file_size: raw.file_size,
            stream_url: non_empty(c_char_buf_to_string(&raw.stream_url)),
        }
    }
}

struct PendingCommand {
    expected: EngineEventType,
    completion: Sender<Result<EngineEvent, P2pError>>,
}

/// Everything the event loop shares with the handle.
struct Shared {
    api: Arc<EngineApi>,
    /// The native handle; null once shut down. Calls into the engine hold this lock.
    native: Mutex<NuvioEnginePtr>,
    pending: Mutex<HashMap<u64, PendingCommand>>,
    stats: Mutex<AggregateStats>,
    listener: Mutex<Option<Sender<EngineEvent>>>,
    stopping: AtomicBool,
}

// SAFETY: the native handle is only used under `Shared::native`.
unsafe impl Send for Shared {}
unsafe impl Sync for Shared {}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shared {
    fn fail_pending(&self, message: &str) {
        let pending: Vec<PendingCommand> = lock(&self.pending).drain().map(|(_, p)| p).collect();
        for command in pending {
            let _ = command.completion.send(Err(P2pError::Engine {
                code: u32::MAX,
                message: message.to_string(),
            }));
        }
    }

    fn read_stats(&self) -> Option<AggregateStats> {
        let native = lock(&self.native);
        if native.is_null() {
            return None;
        }
        let mut raw: NuvioEngineStatsC = unsafe { zeroed() };
        unsafe { (self.api.stats_init_sized)(&mut raw, size_of::<NuvioEngineStatsC>() as u32) };
        let status = unsafe { (self.api.get_stats)(*native, &mut raw) };
        if status != NUVIO_ENGINE_STATUS_OK {
            return None;
        }
        Some(AggregateStats {
            peers: raw.connected_peers,
            seeds: raw.connected_seeds,
            download_speed: raw.download_rate_bytes_per_second,
            upload_speed: raw.upload_rate_bytes_per_second,
            payload_downloaded: raw.total_payload_download_bytes,
            disk_used: raw.disk_cache_used_bytes,
            disk_protected: raw.disk_cache_protected_bytes,
            disk_reclaimed: raw.disk_cache_reclaimed_bytes,
        })
    }

    /// `eventLoop` + `processEvent` + `sampleStats`.
    fn run_event_loop(self: Arc<Self>) {
        let mut last_dropped = 0u64;
        let mut next_sample = Instant::now();
        while !self.stopping.load(Ordering::SeqCst) {
            loop {
                let polled = {
                    let native = lock(&self.native);
                    if native.is_null() {
                        return;
                    }
                    let mut raw: NuvioEngineEventC = unsafe { zeroed() };
                    unsafe { (self.api.event_init_sized)(&mut raw, size_of::<NuvioEngineEventC>() as u32) };
                    let status = unsafe { (self.api.poll_event)(*native, &mut raw) };
                    (status, raw)
                };
                let (status, raw) = polled;
                if status == NUVIO_ENGINE_STATUS_NO_EVENT {
                    break;
                }
                if status != NUVIO_ENGINE_STATUS_OK {
                    let message = self
                        .api
                        .check_status(status)
                        .err()
                        .map(|e| e.to_string())
                        .unwrap_or_else(|| "event polling failed".into());
                    self.fail_pending(&message);
                    return;
                }
                let event = EngineEvent::from(&raw);
                if event.dropped_events > last_dropped {
                    let dropped = event.dropped_events - last_dropped;
                    last_dropped = event.dropped_events;
                    self.fail_pending(&format!("{dropped} engine events were dropped"));
                }
                if let Some(listener) = lock(&self.listener).as_ref() {
                    let _ = listener.send(event.clone());
                }
                if event.request_id == 0 {
                    continue;
                }
                let mut pending = lock(&self.pending);
                let Some(command) = pending.get(&event.request_id) else {
                    continue;
                };
                if event.event_type == EngineEventType::TorrentError {
                    let message = event
                        .message
                        .clone()
                        .unwrap_or_else(|| "torrent operation failed".into());
                    let _ = command.completion.send(Err(P2pError::Engine {
                        code: u32::MAX,
                        message,
                    }));
                    pending.remove(&event.request_id);
                } else if event.event_type == command.expected {
                    let _ = command.completion.send(Ok(event.clone()));
                    pending.remove(&event.request_id);
                }
            }
            if Instant::now() >= next_sample {
                next_sample = Instant::now() + STATS_SAMPLE_INTERVAL;
                if let Some(stats) = self.read_stats() {
                    *lock(&self.stats) = stats;
                }
            }
            std::thread::sleep(EVENT_POLL_INTERVAL);
        }
    }
}

/// `NuvioEngineConfig` built by `buildNuvioEngineConfig` (`DesktopEngineConfig.kt`).
pub struct EngineSetup<'a> {
    pub state_directory: &'a Path,
    pub cache_directory: &'a Path,
    pub settings: &'a P2pSettings,
    pub memory_storage_capacity_bytes: u64,
}

pub struct P2pEngineHandle {
    shared: Arc<Shared>,
    event_loop: Mutex<Option<JoinHandle<()>>>,
}

impl Drop for P2pEngineHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn directory_argument(path: &Path) -> Result<CString, P2pError> {
    // On Linux the C ABI takes filesystem bytes. Lossy conversion would give the
    // engine a different directory from the one prepared by the shell.
    #[cfg(target_os = "linux")]
    let path = CString::new(path.as_os_str().as_encoded_bytes());
    #[cfg(not(target_os = "linux"))]
    let path = CString::new(path.to_string_lossy().as_ref());
    path.map_err(|e| P2pError::InvalidArgument(e.to_string()))
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn linux_engine_directories_preserve_native_bytes() {
    use std::os::unix::ffi::OsStrExt;
    let bytes = b"/tmp/nuvio-\xff";
    let path = Path::new(std::ffi::OsStr::from_bytes(bytes));
    assert_eq!(directory_argument(path).unwrap().as_bytes(), bytes);
    assert!(directory_argument(Path::new("/tmp/bad\0path")).is_err());
}

impl P2pEngineHandle {
    pub fn create(api: Arc<EngineApi>, setup: EngineSetup<'_>) -> Result<Self, P2pError> {
        let data_c = directory_argument(setup.state_directory)?;
        let cache_c = directory_argument(setup.cache_directory)?;
        let settings = setup.settings;

        let mut cfg: NuvioEngineConfigC = unsafe { zeroed() };
        unsafe { (api.config_init_sized)(&mut cfg, size_of::<NuvioEngineConfigC>() as u32) };
        cfg.data_directory = data_c.as_ptr();
        cfg.cache_directory = cache_c.as_ptr();
        cfg.memory_cache_capacity_bytes = MEMORY_CACHE_CAPACITY_BYTES;
        cfg.disk_cache_capacity_bytes = settings.cache_size.bytes();
        cfg.storage_mode = if settings.cache_size == P2pCacheSize::MemoryOnly {
            NUVIO_ENGINE_STORAGE_MEMORY
        } else {
            NUVIO_ENGINE_STORAGE_DISK
        };
        cfg.memory_storage_capacity_bytes = setup.memory_storage_capacity_bytes;
        cfg.upload_mode = if settings.enable_upload {
            NUVIO_ENGINE_UPLOAD_UNLIMITED
        } else {
            NUVIO_ENGINE_UPLOAD_DISABLED
        };
        cfg.upload_limit_bytes_per_second = 0;
        cfg.stream_inactivity_timeout_milliseconds = 0;
        cfg.warm_torrent_timeout_milliseconds = WARM_TORRENT_TIMEOUT_MS;
        cfg.tls_ca_bundle_path = ptr::null();
        cfg.torrent_profile = match settings.torrent_profile {
            P2pTorrentProfile::Soft => NUVIO_ENGINE_TORRENT_PROFILE_SOFT,
            P2pTorrentProfile::Balanced => NUVIO_ENGINE_TORRENT_PROFILE_BALANCED,
            P2pTorrentProfile::Fast => NUVIO_ENGINE_TORRENT_PROFILE_FAST,
        };

        let mut out: NuvioEnginePtr = ptr::null_mut();
        let status = unsafe { (api.create)(&cfg, &mut out) };
        api.check_status(status)?;
        if out.is_null() {
            return Err(P2pError::Engine {
                code: 4,
                message: "Nuvio Engine returned a null handle".into(),
            });
        }
        let shared = Arc::new(Shared {
            api,
            native: Mutex::new(out),
            pending: Mutex::new(HashMap::new()),
            stats: Mutex::new(AggregateStats::default()),
            listener: Mutex::new(None),
            stopping: AtomicBool::new(false),
        });
        if let Some(stats) = shared.read_stats() {
            *lock(&shared.stats) = stats;
        }
        let looping = shared.clone();
        let event_loop = std::thread::Builder::new()
            .name("nuvio-engine-events".into())
            .spawn(move || looping.run_event_loop())
            .map_err(|e| P2pError::InvalidArgument(e.to_string()))?;
        Ok(Self {
            shared,
            event_loop: Mutex::new(Some(event_loop)),
        })
    }

    pub fn version(&self) -> String {
        self.shared.api.version()
    }

    /// `NuvioEngine.events`: every event, as the event loop reads it.
    pub fn set_event_listener(&self, listener: Option<Sender<EngineEvent>>) {
        *lock(&self.shared.listener) = listener;
    }

    /// `NuvioEngine.stats.value`: the latest one-second sample.
    pub fn stats(&self) -> AggregateStats {
        lock(&self.shared.stats).clone()
    }

    /// `awaitCommand`: issue the command under the engine lock and register it before the event
    /// loop can see its reply, then wait until it completes, fails, or `cancelled` says so.
    fn await_command(
        &self,
        expected: EngineEventType,
        issue: impl FnOnce(NuvioEnginePtr, &mut u64) -> u32,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<EngineEvent, P2pError> {
        let (sender, receiver): (Sender<_>, Receiver<_>) = mpsc::channel();
        let request_id = {
            let native = lock(&self.shared.native);
            if native.is_null() {
                return Err(P2pError::Engine {
                    code: 4,
                    message: "Nuvio Engine is shut down".into(),
                });
            }
            let mut pending = lock(&self.shared.pending);
            let mut request_id = 0u64;
            let status = issue(*native, &mut request_id);
            self.shared.api.check_status(status)?;
            pending.insert(
                request_id,
                PendingCommand {
                    expected,
                    completion: sender,
                },
            );
            request_id
        };
        loop {
            match receiver.recv_timeout(CANCEL_CHECK_INTERVAL) {
                Ok(result) => return result,
                Err(RecvTimeoutError::Timeout) => {
                    if cancelled() {
                        lock(&self.shared.pending).remove(&request_id);
                        return Err(P2pError::Cancelled);
                    }
                }
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(P2pError::Engine {
                        code: 4,
                        message: "Nuvio Engine is shut down".into(),
                    });
                }
            }
        }
    }

    /// `addMagnet`: the torrent id once its metadata is ready.
    pub fn add_magnet(&self, magnet_uri: &str, cancelled: &dyn Fn() -> bool) -> Result<String, P2pError> {
        let magnet_c = CString::new(magnet_uri).map_err(|e| P2pError::InvalidArgument(e.to_string()))?;
        let api = self.shared.api.clone();
        let event = self.await_command(
            EngineEventType::TorrentMetadataReady,
            |native, request_id| {
                let mut req: NuvioEngineTorrentRequestC = unsafe { zeroed() };
                unsafe {
                    (api.torrent_request_init_sized)(
                        &mut req,
                        size_of::<NuvioEngineTorrentRequestC>() as u32,
                    );
                }
                req.magnet_uri = magnet_c.as_ptr();
                req.source_type = NUVIO_ENGINE_TORRENT_SOURCE_MAGNET;
                unsafe { (api.add_torrent)(native, &req, request_id) }
            },
            cancelled,
        )?;
        event.torrent_id.ok_or_else(|| P2pError::Engine {
            code: 4,
            message: "Torrent metadata event omitted torrent_id".into(),
        })
    }

    /// `prepareStream`.
    pub fn prepare_stream(
        &self,
        torrent_id: &str,
        file_index: Option<u32>,
        filename_hint: Option<&str>,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<PreparedStream, P2pError> {
        self.prepare_stream_mode(
            torrent_id,
            file_index,
            filename_hint,
            P2pStreamMode::Playback,
            cancelled,
        )
    }

    pub fn prepare_stream_mode(
        &self,
        torrent_id: &str,
        file_index: Option<u32>,
        filename_hint: Option<&str>,
        mode: P2pStreamMode,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<PreparedStream, P2pError> {
        let tid_c = CString::new(torrent_id).map_err(|e| P2pError::InvalidArgument(e.to_string()))?;
        let hint_c = filename_hint
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(CString::new)
            .transpose()
            .map_err(|e| P2pError::InvalidArgument(e.to_string()))?;
        let api = self.shared.api.clone();
        let event = self.await_command(
            EngineEventType::StreamPrepared,
            |native, request_id| {
                let mut req: NuvioEngineStreamRequestC = unsafe { zeroed() };
                unsafe {
                    (api.stream_request_init_sized)(&mut req, size_of::<NuvioEngineStreamRequestC>() as u32);
                }
                req.torrent_id = tid_c.as_ptr();
                req.file_index = file_index.unwrap_or(u32::MAX);
                req.flags = mode.flags();
                req.filename_hint = hint_c.as_ref().map_or(ptr::null(), |c| c.as_ptr());
                unsafe { (api.prepare_stream)(native, &req, request_id) }
            },
            cancelled,
        )?;
        match (event.stream_id, event.stream_url) {
            (Some(stream_id), Some(local_url)) => Ok(PreparedStream {
                stream_id,
                local_url,
                torrent_id: torrent_id.to_string(),
                file_index: event.file_index,
                file_size: event.file_size,
            }),
            _ => Err(P2pError::Engine {
                code: 4,
                message: "Stream prepared event omitted stream_id or stream_url".into(),
            }),
        }
    }

    /// `stopStream`: waits for `StreamStopped`.
    pub fn stop_stream(&self, stream_id: &str) -> Result<(), P2pError> {
        let sid_c = CString::new(stream_id).map_err(|e| P2pError::InvalidArgument(e.to_string()))?;
        let api = self.shared.api.clone();
        self.await_command(
            EngineEventType::StreamStopped,
            |native, request_id| unsafe { (api.stop_stream)(native, sid_c.as_ptr(), request_id) },
            &|| false,
        )
        .map(|_| ())
    }

    /// `reclaimDiskCache`: waits for `DiskCacheReclaimed`.
    pub fn reclaim_disk_cache(&self, target_bytes: u64) -> Result<(), P2pError> {
        let api = self.shared.api.clone();
        self.await_command(
            EngineEventType::DiskCacheReclaimed,
            |native, request_id| unsafe { (api.reclaim_disk_cache)(native, target_bytes, request_id) },
            &|| false,
        )
        .map(|_| ())
    }

    /// `currentStreamStats`.
    pub fn stream_stats(&self, stream_id: &str) -> Result<StreamRouteStats, P2pError> {
        let sid_c = CString::new(stream_id).map_err(|e| P2pError::InvalidArgument(e.to_string()))?;
        let native = lock(&self.shared.native);
        if native.is_null() {
            return Err(P2pError::Engine {
                code: 4,
                message: "Nuvio Engine is shut down".into(),
            });
        }
        let api = &self.shared.api;
        let mut raw: NuvioEngineStreamStatsC = unsafe { zeroed() };
        unsafe {
            (api.stream_stats_init_sized)(&mut raw, size_of::<NuvioEngineStreamStatsC>() as u32);
        }
        let status = unsafe { (api.get_stream_stats)(*native, sid_c.as_ptr(), &mut raw) };
        api.check_status(status)?;
        Ok(StreamRouteStats {
            file_size: raw.file_size,
            contiguous_ready: raw.contiguous_ready_bytes,
            verified: raw.verified_file_bytes,
            delivered: raw.delivered_bytes,
            connected_peers: raw.connected_peers,
            connected_seeds: raw.connected_seeds,
            download_rate_bytes_per_second: raw.download_rate_bytes_per_second,
        })
    }

    /// `shutdown` / `close`: stops the event loop, fails pending commands and destroys the engine.
    pub fn shutdown(&self) {
        self.shared.stopping.store(true, Ordering::SeqCst);
        if let Some(handle) = lock(&self.event_loop).take() {
            let _ = handle.join();
        }
        self.shared.fail_pending("Nuvio Engine is shut down");
        let mut native = lock(&self.shared.native);
        if !native.is_null() {
            unsafe { (self.shared.api.destroy)(*native) };
            *native = ptr::null_mut();
        }
    }
}
