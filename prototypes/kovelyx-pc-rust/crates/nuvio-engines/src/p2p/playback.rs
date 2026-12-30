//! Framework-neutral playback lease for clients without a persistent P2P shell. The legacy
//! shell keeps its existing cache/reuse policy and shares settings and route validation.
use super::{
    DEFAULT_P2P_TRACKERS, EngineApi, EngineEvent, EngineEventType, EngineSetup, P2pCacheState,
    P2pEngineHandle, P2pSettings, P2pStreamMode, P2pStreamRequest, P2pStreamingState, PreparedStream,
    build_p2p_magnet_uri, canonical_p2p_info_hash, is_loopback_playback_route,
};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex, MutexGuard, OnceLock, PoisonError, TryLockError,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::thread::JoinHandle;
use std::time::Duration;
use tokio::sync::{Semaphore, oneshot, watch};

const PLAYBACK_PREPARATION_LIMIT: Duration = Duration::from_secs(60);
const MEMORY_ONLY_CAPACITY: u64 = 256 * 1024 * 1024;
// Native clients use one movie route at a time. The permit is held until worker teardown.
static MOVIE_ROUTE: Semaphore = Semaphore::const_new(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Disabled,
    InvalidRequest,
    EngineUnavailable,
    PreparationFailed,
    TimedOut,
    /// A torrent is open.
    InUse,
}

impl std::fmt::Display for Error {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str(match self {
            Self::Disabled => "Torrent playback is disabled for this profile.",
            Self::InvalidRequest => "This torrent does not have a supported source.",
            Self::EngineUnavailable => "The installed torrent engine is not available.",
            Self::PreparationFailed => "The torrent source could not be prepared.",
            Self::TimedOut => "The torrent source did not become ready in one minute.",
            Self::InUse => "The torrent cache cannot be cleared while a torrent is open.",
        })
    }
}
impl std::error::Error for Error {}

/// What the engine does, and what its cache holds.
#[derive(Clone, Debug, PartialEq)]
pub struct Activity {
    pub state: P2pStreamingState,
    pub cache: P2pCacheState,
}
impl Default for Activity {
    fn default() -> Self {
        Self {
            state: P2pStreamingState::Idle,
            cache: P2pCacheState::default(),
        }
    }
}
/// Who shows it is told here.
pub type Told = Arc<watch::Sender<Activity>>;

struct Stop {
    cancelled: Arc<AtomicBool>,
    _close: oneshot::Sender<()>,
}
impl Drop for Stop {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release)
    }
}

/// Owns the loopback route. Closing/dropping the lease stops the engine worker even off-runtime.
pub struct PlaybackLease {
    url: String,
    _stop: Stop,
}
impl PlaybackLease {
    pub fn url(&self) -> &str {
        &self.url
    }
}

#[derive(PartialEq)]
pub struct Paths {
    /// Client-selected installed engine library, never an addon field or stream URL.
    pub library: PathBuf,
    /// App-owned state/cache roots for this account and profile.
    pub state: PathBuf,
    pub cache: PathBuf,
}

async fn start_worker<E: Send + 'static>(
    prepare: impl FnOnce(&AtomicBool) -> Result<(String, E), Error> + Send + 'static,
    timeout: Duration,
) -> Result<PlaybackLease, Error> {
    let cancelled = Arc::new(AtomicBool::new(false));
    let worker_flag = cancelled.clone();
    let (closing, closed) = oneshot::channel();
    // Created before awaiting readiness: aborting the caller cancels even a blocking prepare.
    let stop = Stop {
        cancelled,
        _close: closing,
    };
    let (ready, route) = oneshot::channel();
    tokio::task::spawn_blocking(move || {
        match prepare(&worker_flag) {
            Ok((url, engine)) if !worker_flag.load(Ordering::Acquire) && is_loopback_playback_route(&url) => {
                if ready.send(Ok(url)).is_ok() {
                    let _ = closed.blocking_recv();
                }
                // Drop on a worker, never the UI thread; the engine's Drop releases the route
                // and joins its event thread.
                drop(engine);
            }
            Ok(_) => {
                let _ = ready.send(Err(Error::PreparationFailed));
            }
            Err(error) => {
                let _ = ready.send(Err(error));
            }
        }
    });
    let url = tokio::time::timeout(timeout, route)
        .await
        .map_err(|_| Error::TimedOut)?
        .map_err(|_| Error::PreparationFailed)??;
    Ok(PlaybackLease { url, _stop: stop })
}

fn private_dir(path: &Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)?;
    if !std::fs::symlink_metadata(path)?.is_dir() {
        return Err(std::io::Error::other(
            "Torrent cache path is not a private directory",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// The engine that is open. What plays and what downloads share it: two of them would race for the
/// same cache. It closes with the last who uses it.
struct Session {
    paths: Paths,
    settings: P2pSettings,
    engine: Arc<P2pEngineHandle>,
    /// The engine answers only the last who asks for a torrent, so they ask one after the other.
    turns: Mutex<HashMap<String, Arc<Mutex<()>>>>,
}
struct Open {
    session: Option<Arc<Session>>,
    users: usize,
    /// The torrent that plays.
    playing: Option<String>,
}
static OPEN: Mutex<Open> = Mutex::new(Open {
    session: None,
    users: 0,
    playing: None,
});
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

struct User(Arc<Session>);
impl Drop for User {
    fn drop(&mut self) {
        let mut open = lock(&OPEN);
        // One that was opened with other settings has taken its place.
        if !open.session.as_ref().is_some_and(|now| Arc::ptr_eq(now, &self.0)) {
            return;
        }
        open.users -= 1;
        if open.users == 0 {
            open.session = None;
            // Whoever comes next waits until the cache is let go of.
            self.0.engine.shutdown();
        }
    }
}

/// `ensureEngine`: the open engine, or a new one when the settings are not the same anymore.
fn enter(paths: Paths, settings: P2pSettings) -> Result<User, Error> {
    let mut open = lock(&OPEN);
    if let Some(session) = open.session.clone() {
        if session.serves(&paths, &settings) {
            open.users += 1;
            return Ok(User(session));
        }
        (open.session, open.users) = (None, 0);
        session.engine.shutdown();
    }
    let engine = Arc::new(open_engine(&paths, &settings)?);
    let session = Arc::new(Session {
        paths,
        settings,
        engine,
        turns: Mutex::default(),
    });
    (open.session, open.users) = (Some(session.clone()), 1);
    Ok(User(session))
}

impl Session {
    fn serves(&self, paths: &Paths, settings: &P2pSettings) -> bool {
        let of = |settings: &P2pSettings| {
            (
                settings.enable_upload,
                settings.torrent_profile,
                settings.cache_size,
            )
        };
        self.paths == *paths && of(&self.settings) == of(settings)
    }

    fn prepare(
        &self,
        torrent: &Torrent,
        mode: P2pStreamMode,
        cancelled: &dyn Fn() -> bool,
        phase: &dyn Fn(&'static str),
    ) -> Result<PreparedStream, Error> {
        phase("add_magnet");
        let turn = lock(&self.turns).entry(torrent.hash.clone()).or_default().clone();
        let _turn = loop {
            match turn.try_lock() {
                Ok(turn) => break turn,
                Err(TryLockError::Poisoned(turn)) => break turn.into_inner(),
                Err(TryLockError::WouldBlock) if cancelled() => return Err(Error::PreparationFailed),
                Err(TryLockError::WouldBlock) => std::thread::sleep(TURN),
            }
        };
        let id = self
            .engine
            .add_magnet(&torrent.magnet, cancelled)
            .map_err(|_| Error::PreparationFailed)?;
        phase("prepare_stream");
        self.engine
            .prepare_stream_mode(&id, torrent.file, torrent.name.as_deref(), mode, cancelled)
            .map_err(|_| Error::PreparationFailed)
    }
    /// Others go on with the engine. When nobody does, it closes with everything that is open in it.
    fn leave(&self, stream: &str) {
        if lock(&OPEN).users > 1 {
            let _ = self.engine.stop_stream(stream);
        }
    }
}
/// How often it is seen whether it is one's turn.
const TURN: Duration = Duration::from_millis(50);

/// What is asked of the engine.
struct Torrent {
    hash: String,
    magnet: String,
    file: Option<u32>,
    name: Option<String>,
}
fn torrent(paths: &Paths, settings: &P2pSettings, request: P2pStreamRequest) -> Result<Torrent, Error> {
    if !settings.p2p_enabled {
        return Err(Error::Disabled);
    }
    if !paths.library.is_absolute() || !paths.library.is_file() {
        return Err(Error::EngineUnavailable);
    }
    let mut trackers: Vec<String> = DEFAULT_P2P_TRACKERS.iter().map(|s| s.to_string()).collect();
    trackers.extend(request.trackers.into_iter().take(32).filter(|s| {
        s.len() <= 1024
            && url::Url::parse(s).is_ok_and(|u| {
                matches!(u.scheme(), "http" | "https" | "udp")
                    && u.has_host()
                    && u.username().is_empty()
                    && u.password().is_none()
                    && u.fragment().is_none()
            })
    }));
    Ok(Torrent {
        hash: canonical_p2p_info_hash(&request.info_hash).map_err(|_| Error::InvalidRequest)?,
        magnet: build_p2p_magnet_uri(&request.info_hash, &trackers).map_err(|_| Error::InvalidRequest)?,
        file: request.file_idx,
        name: request.filename,
    })
}

/// What plays, until it is let go of.
struct Playing {
    user: User,
    stream: Option<String>,
}
impl Drop for Playing {
    fn drop(&mut self) {
        if let Some(stream) = &self.stream {
            self.user.0.leave(stream);
        }
        lock(&OPEN).playing = None;
    }
}

pub async fn start(
    paths: Paths,
    settings: P2pSettings,
    request: P2pStreamRequest,
    told: Told,
) -> Result<PlaybackLease, Error> {
    let torrent = torrent(&paths, &settings, request)?;
    let begun = std::time::Instant::now();
    let permit = tokio::time::timeout(PLAYBACK_PREPARATION_LIMIT, MOVIE_ROUTE.acquire())
        .await
        .map_err(|_| Error::TimedOut)?
        .map_err(|_| Error::EngineUnavailable)?;
    start_worker(
        move |cancelled| {
            let cancelled = || cancelled.load(Ordering::Acquire);
            if cancelled() {
                return Err(Error::PreparationFailed);
            }
            told.send_modify(|told| told.state = connecting("starting_engine", 0, 0, 0, 0));
            let user = enter(paths, settings).inspect_err(|_| {
                told.send_modify(|told| told.state = P2pStreamingState::Idle);
            })?;
            let session = user.0.clone();
            lock(&OPEN).playing = Some(torrent.hash.clone());
            let mut playing = Playing { user, stream: None };
            let watching = Watching::start(session.engine.clone(), told);
            let stream = session.prepare(&torrent, P2pStreamMode::Playback, &cancelled, &|phase| {
                watching.phase(phase)
            })?;
            playing.stream = Some(stream.stream_id.clone());
            watching.opened(Route {
                torrent: stream.torrent_id,
                stream: stream.stream_id,
                url: stream.local_url.clone(),
            });
            // The last look at the engine comes before it closes.
            Ok((stream.local_url, (watching, playing, permit)))
        },
        PLAYBACK_PREPARATION_LIMIT.saturating_sub(begun.elapsed()),
    )
    .await
}

/// Who a torrent is downloaded from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Peers {
    pub peers: u32,
    pub seeds: u32,
}
struct Reading {
    user: User,
    stream: String,
}
impl Drop for Reading {
    fn drop(&mut self) {
        self.user.0.leave(&self.stream);
    }
}
/// A file of a torrent that is read from its start to its end, for as long as this is there.
pub struct Download {
    lease: PlaybackLease,
    reads: Arc<OnceLock<(Arc<Session>, String)>>,
    hash: String,
}
/// Whether this torrent is being watched. Its downloads wait until it is closed.
pub fn plays(info_hash: &str) -> bool {
    let hash = canonical_p2p_info_hash(info_hash).ok();
    hash.is_some() && lock(&OPEN).playing == hash
}
impl Download {
    pub fn url(&self) -> &str {
        self.lease.url()
    }
    /// Asks the engine, so not on the thread of an interface.
    pub fn peers(&self) -> Option<Peers> {
        let (session, stream) = self.reads.get()?;
        let stats = session.engine.stream_stats(stream).ok()?;
        Some(Peers {
            peers: stats.connected_peers,
            seeds: stats.connected_seeds,
        })
    }
    /// Another engine takes its place when the settings change, and this file ends there.
    pub fn is_open(&self) -> bool {
        let open = lock(&OPEN);
        let now = open.session.as_ref();
        self.reads
            .get()
            .zip(now)
            .is_some_and(|((session, _), now)| Arc::ptr_eq(session, now))
    }
    pub fn plays(&self) -> bool {
        lock(&OPEN).playing.as_ref() == Some(&self.hash)
    }
}

/// `openDownloadStream`. A torrent that plays is not downloaded until it is closed.
pub async fn download(
    paths: Paths,
    settings: P2pSettings,
    request: P2pStreamRequest,
) -> Result<Download, Error> {
    let torrent = torrent(&paths, &settings, request)?;
    while lock(&OPEN).playing.as_ref() == Some(&torrent.hash) {
        tokio::time::sleep(TURN).await;
    }
    let (reads, hash) = (Arc::new(OnceLock::new()), torrent.hash.clone());
    let reading = reads.clone();
    let prepare = move |cancelled: &AtomicBool| {
        let cancelled = || cancelled.load(Ordering::Acquire);
        if cancelled() {
            return Err(Error::PreparationFailed);
        }
        let user = enter(paths, settings)?;
        let session = user.0.clone();
        let stream = session.prepare(&torrent, P2pStreamMode::Download, &cancelled, &|_| ())?;
        let _ = reading.set((session, stream.stream_id.clone()));
        let stream_id = stream.stream_id;
        Ok((
            stream.local_url,
            Reading {
                user,
                stream: stream_id,
            },
        ))
    };
    let lease = start_worker(prepare, PLAYBACK_PREPARATION_LIMIT).await?;
    Ok(Download { lease, reads, hash })
}

fn open_engine(paths: &Paths, settings: &P2pSettings) -> Result<P2pEngineHandle, Error> {
    private_dir(&paths.state).map_err(|_| Error::EngineUnavailable)?;
    private_dir(&paths.cache).map_err(|_| Error::EngineUnavailable)?;
    let api = EngineApi::load(&paths.library).map_err(|_| Error::EngineUnavailable)?;
    P2pEngineHandle::create(
        api,
        EngineSetup {
            state_directory: &paths.state,
            cache_directory: &paths.cache,
            settings,
            memory_storage_capacity_bytes: MEMORY_ONLY_CAPACITY,
        },
    )
    .map_err(|_| Error::EngineUnavailable)
}

/// Lets go of everything the cache holds, and returns how much that was. Not while a torrent plays.
pub async fn clear_cache(paths: Paths, settings: P2pSettings, told: Told) -> Result<u64, Error> {
    if !settings.p2p_enabled && cfg!(target_os = "linux") {
        return Err(Error::Disabled);
    }
    if !paths.library.is_absolute() || !paths.library.is_file() {
        return Err(Error::EngineUnavailable);
    }
    let permit = MOVIE_ROUTE.try_acquire().map_err(|_| Error::InUse)?;
    if lock(&OPEN).session.is_some() {
        return Err(Error::InUse);
    }
    told.send_modify(|told| told.cache.is_clearing = true);
    let telling = told.clone();
    let cleared = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let user = enter(paths, settings)?;
        let engine = &user.0.engine;
        let before = engine.stats();
        engine
            .reclaim_disk_cache(0)
            .map_err(|_| Error::PreparationFailed)?;
        // The engine counts once a second.
        std::thread::sleep(CONNECTING + Duration::from_millis(100));
        let after = engine.stats();
        telling.send_modify(|told| measured(&mut told.cache, after.disk_used, after.disk_protected));
        Ok(after.disk_reclaimed.saturating_sub(before.disk_reclaimed))
    })
    .await;
    told.send_modify(|told| told.cache.is_clearing = false);
    cleared.unwrap_or(Err(Error::PreparationFailed))
}

/// `SAMPLE_INTERVAL` and `STATS_INTERVAL`: how often the engine is asked before and after its route
/// is there.
const CONNECTING: Duration = Duration::from_secs(1);
const STREAMING: Duration = Duration::from_millis(250);

fn connecting(phase: &str, down: u64, up: u64, peers: u32, seeds: u32) -> P2pStreamingState {
    P2pStreamingState::Connecting {
        phase: phase.into(),
        download_speed: down,
        upload_speed: up,
        peers,
        seeds,
    }
}
fn measured(cache: &mut P2pCacheState, used: u64, protected: u64) {
    cache.used_bytes = used;
    cache.protected_bytes = protected;
    cache.has_measurement = true;
}

/// What is being played.
struct Route {
    torrent: String,
    stream: String,
    url: String,
}
#[derive(Default)]
struct Shared {
    phase: Mutex<&'static str>,
    route: OnceLock<Route>,
    over: AtomicBool,
}
/// Tells what the engine does for as long as it is there.
struct Watching {
    shared: Arc<Shared>,
    told: Told,
    thread: Option<JoinHandle<()>>,
}
impl Watching {
    fn start(engine: Arc<P2pEngineHandle>, told: Told) -> Self {
        let shared = Arc::new(Shared::default());
        let (sender, events) = mpsc::channel();
        engine.set_event_listener(Some(sender));
        let (watched, telling) = (shared.clone(), told.clone());
        let thread = std::thread::Builder::new().name("nuvio-p2p-state".into());
        let thread = thread.spawn(move || watch(&engine, &watched, &events, &telling));
        Self {
            shared,
            told,
            thread: thread.ok(),
        }
    }
    fn phase(&self, phase: &'static str) {
        *lock(&self.shared.phase) = phase;
        self.wake();
    }
    fn opened(&self, route: Route) {
        let _ = self.shared.route.set(route);
        self.wake();
    }
    fn wake(&self) {
        if let Some(thread) = &self.thread {
            thread.thread().unpark();
        }
    }
}
impl Drop for Watching {
    fn drop(&mut self) {
        self.shared.over.store(true, Ordering::Release);
        self.wake();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        self.told.send_modify(|told| told.state = P2pStreamingState::Idle);
    }
}

fn watch(engine: &P2pEngineHandle, shared: &Shared, events: &mpsc::Receiver<EngineEvent>, told: &Told) {
    let baseline = engine.stats().payload_downloaded;
    while !shared.over.load(Ordering::Acquire) {
        let route = shared.route.get();
        if let Some(error) = route.and_then(|route| events.try_iter().find_map(|event| broke(&event, route)))
        {
            told.send_modify(|told| told.state = P2pStreamingState::Error { message: error });
            return;
        }
        let all = engine.stats();
        let state = match route {
            None => {
                let phase = *lock(&shared.phase);
                connecting(phase, all.download_speed, all.upload_speed, all.peers, all.seeds)
            }
            Some(route) => {
                let file = engine.stream_stats(&route.stream).unwrap_or_default();
                P2pStreamingState::Streaming {
                    local_url: route.url.clone(),
                    download_speed: all.download_speed,
                    upload_speed: all.upload_speed,
                    peers: all.peers,
                    seeds: all.seeds,
                    buffer_progress: file.buffer_progress(),
                    total_progress: file.file_progress(),
                    downloaded_bytes: all.payload_downloaded.saturating_sub(baseline),
                    verified_bytes: file.verified,
                    delivered_bytes: file.delivered,
                }
            }
        };
        told.send_modify(|told| {
            told.state = state;
            if route.is_some() {
                measured(&mut told.cache, all.disk_used, all.disk_protected);
            }
        });
        std::thread::park_timeout(if route.is_some() { STREAMING } else { CONNECTING });
    }
}

/// `unexpectedTorrentError` and `unexpectedStreamStopError`: what ends the route without anybody
/// asking for it.
fn broke(event: &EngineEvent, route: &Route) -> Option<String> {
    let ours = match event.event_type {
        EngineEventType::TorrentError => event.torrent_id.as_ref() == Some(&route.torrent),
        EngineEventType::StreamStopped => event.stream_id.as_ref() == Some(&route.stream),
        _ => false,
    };
    let why = event.message.as_deref().unwrap_or_default();
    (ours && event.request_id == 0).then(|| why.trim().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn playback_lease_accepts_only_an_engine_route_and_releases_worker_on_drop() {
        struct DropNotice(Option<oneshot::Sender<()>>);
        impl Drop for DropNotice {
            fn drop(&mut self) {
                let _ = self.0.take().unwrap().send(());
            }
        }
        let (notice, finished) = oneshot::channel();
        let lease = start_worker(
            move |_| {
                Ok((
                    format!("http://127.0.0.1:4567/stream/{}", "a".repeat(64)),
                    DropNotice(Some(notice)),
                ))
            },
            Duration::from_secs(1),
        )
        .await
        .unwrap();
        assert!(is_loopback_playback_route(lease.url()));
        drop(lease);
        tokio::time::timeout(Duration::from_secs(1), finished)
            .await
            .unwrap()
            .unwrap();
        for url in [
            "https://127.0.0.1:4567/stream/",
            "http://localhost:4567/stream/",
            "file:///local/private.mp4",
            "http://127.0.0.1:1/other",
        ] {
            let invalid = format!("{url}{}", "a".repeat(64));
            let result = start_worker(move |_| Ok((invalid, ())), Duration::from_secs(1)).await;
            assert!(matches!(result, Err(Error::PreparationFailed)));
        }
    }

    #[tokio::test]
    async fn readiness_timeout_notifies_the_blocking_worker_to_cancel() {
        let (seen, cancelled) = oneshot::channel();
        let error = start_worker(
            move |flag| {
                while !flag.load(Ordering::Acquire) {
                    std::thread::sleep(Duration::from_millis(1));
                }
                let _ = seen.send(());
                Err::<(String, ()), _>(Error::PreparationFailed)
            },
            Duration::from_millis(10),
        )
        .await;
        assert!(matches!(error, Err(Error::TimedOut)));
        tokio::time::timeout(Duration::from_secs(1), cancelled)
            .await
            .unwrap()
            .unwrap();
    }

    #[test]
    fn only_an_end_nobody_asked_for_breaks_the_route() {
        let route = Route {
            torrent: "t".into(),
            stream: "s".into(),
            url: String::new(),
        };
        let event = |event_type, request_id, torrent: &str, stream: &str| EngineEvent {
            event_type,
            request_id,
            dropped_events: 0,
            torrent_id: Some(torrent.into()),
            stream_id: Some(stream.into()),
            message: Some(" gone ".into()),
            file_index: 0,
            file_size: 0,
            stream_url: None,
        };
        let why = |event: EngineEvent| broke(&event, &route);
        assert_eq!(
            why(event(EngineEventType::StreamStopped, 0, "", "s")).as_deref(),
            Some("gone")
        );
        assert_eq!(
            why(event(EngineEventType::TorrentError, 0, "t", "")).as_deref(),
            Some("gone")
        );
        assert_eq!(why(event(EngineEventType::StreamStopped, 7, "", "s")), None);
        assert_eq!(why(event(EngineEventType::StreamStopped, 0, "", "other")), None);
        assert_eq!(why(event(EngineEventType::StreamPrepared, 0, "t", "s")), None);
    }

    #[test]
    fn p2p_profile_keys_keep_opt_in_and_the_historical_aliases() {
        let settings = P2pSettings::from_storage(|k| match k {
            "p2p_enabled" => Some("true".into()),
            "enable_upload" => Some("false".into()),
            "p2p_enable_upload" => Some("true".into()),
            "p2p_torrent_profile" => Some("FAST".into()),
            "p2p_cache_size" => Some("MEMORY_ONLY".into()),
            _ => None,
        });
        assert!(settings.p2p_enabled);
        assert!(!settings.enable_upload);
        assert_eq!(settings.torrent_profile, super::super::P2pTorrentProfile::Fast);
        assert_eq!(settings.cache_size, super::super::P2pCacheSize::MemoryOnly);
        assert!(!P2pSettings::from_storage(|_| None).p2p_enabled);
    }
}
