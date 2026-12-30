//! `UsenetSidecar.kt`: opens Usenet streams in the engine and owns its sessions. All media remains
//! in the engine. Provider secrets only cross an authenticated loopback control request.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::{Duration, Instant};

use nuvio_core::streams::{StreamItem, StreamSubtitle};
use nuvio_net::log_releases::{release_label, remember_release};
use serde_json::{Map, Value, json};
use tokio::task::JoinHandle;

use super::engine_host::{EngineStartError, UsenetEngineHost};
use super::engine_urls;
use super::error::{PreparationScope, UsenetPreparationError};
use super::model::{USER_AGENT, UsenetConfiguration};
use super::newznab::client::usenet_http_client;
use super::stats_models::{ContentKind, UsenetStatsRecorder};
use super::text::LruMap;
use super::unplayable::{UnplayableReleases, is_failure_kind};
use super::urls::redact_urls;
use super::video_ids::engine_episode;

/// A prepared session waits this long for its Play.
const PREPARED_LIFETIME: Duration = Duration::from_millis(120_000);
/// After a session ends the warm engine stays this long, unless prewarming keeps it.
const IDLE_STOP: Duration = Duration::from_millis(30_000);
/// After results made Usenet relevant, the warm engine stays this long.
const SOURCES_IDLE_STOP: Duration = Duration::from_millis(120_000);

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `Trace`: open timings by engine URL, logged once the first frame shows.
pub struct Trace {
    fast: bool,
    fast_nzb: bool,
    start: Instant,
    recorded_at: i64,
    marks: Mutex<Vec<(String, i64)>>,
    engine: Mutex<Value>,
}

impl Trace {
    fn new(fast: bool, fast_nzb: bool, recorded_at: i64) -> Self {
        Self {
            fast,
            fast_nzb,
            start: Instant::now(),
            recorded_at,
            marks: Mutex::new(Vec::new()),
            engine: Mutex::new(Value::Object(Map::new())),
        }
    }

    pub fn mark(&self, name: &str) {
        let elapsed = self.start.elapsed().as_millis() as i64;
        self.value(name, elapsed);
    }

    pub fn value(&self, name: &str, value: i64) {
        let mut marks = lock(&self.marks);
        if !marks.iter().any(|(known, _)| known == name) {
            marks.push((name.to_owned(), value));
        }
    }

    fn marks_json(&self) -> Value {
        let mut map = Map::new();
        for (name, value) in lock(&self.marks).iter() {
            map.insert(name.clone(), json!(value));
        }
        Value::Object(map)
    }
}

/// What makes a prepared session the one a later Play asks for.
#[derive(Debug, Clone, PartialEq)]
struct PreparationKey {
    nzb: Option<String>,
    servers: Vec<String>,
    headers: BTreeMap<String, String>,
    file_idx: Option<i32>,
    selector: Option<String>,
    season: Option<i32>,
    episode: Option<i32>,
    configuration: UsenetConfiguration,
    profile_id: Option<i32>,
}

/// A live session's servers, in the order its open sent them, and what it plays.
struct SessionStats {
    servers: Vec<String>,
    kind: ContentKind,
}

#[derive(Default)]
struct State {
    process_profile: Option<String>,
    endpoint: Option<String>,
    token: Option<String>,
    session_id: Option<String>,
    idle_stop: Option<JoinHandle<()>>,
    retired: HashSet<String>,
    session_stats: HashMap<String, SessionStats>,
    retirement_job: Option<JoinHandle<()>>,
    prepared_stream: Option<StreamItem>,
    prepared_key: Option<PreparationKey>,
    prepared_generation: Option<u64>,
    prepared_expiry: Option<JoinHandle<()>>,
}

#[derive(Default)]
struct Preparation {
    job: Option<futures::future::Shared<futures::future::BoxFuture<'static, ()>>>,
    abort: Option<tokio::task::AbortHandle>,
    owner: Option<String>,
    key: Option<PreparationKey>,
    generation: Option<u64>,
}

/// `UsenetSidecar`.
pub struct UsenetSidecar {
    host: Arc<dyn UsenetEngineHost>,
    settings: Arc<dyn Fn() -> UsenetConfiguration + Send + Sync>,
    unplayable: Arc<UnplayableReleases>,
    stats: Arc<dyn UsenetStatsRecorder>,
    /// `UsenetStartupReports.save`: the last startup's report, for the diagnostics page.
    startup_report: Arc<dyn Fn(String) + Send + Sync>,
    now: Arc<dyn Fn() -> i64 + Send + Sync>,
    http: reqwest::Client,
    state: tokio::sync::Mutex<State>,
    /// The engine URL the current session plays (`@Volatile playbackUrl`).
    playback_url: Mutex<Option<String>>,
    preparation: Mutex<Preparation>,
    /// The release each recent engine URL plays, so playback outcomes reach its entry.
    playing: Mutex<LruMap<String, StreamItem>>,
    traces: Mutex<LruMap<String, Arc<Trace>>>,
    /// `appForeground`.
    app_foreground: AtomicBool,
    generations: AtomicU64,
    /// Every task of the sidecar runs here. Its sync methods are called from window events on the
    /// GUI thread, which is not inside a Tokio runtime, where spawning on the ambient runtime panics.
    runtime: tokio::runtime::Handle,
    me: Weak<UsenetSidecar>,
}

impl UsenetSidecar {
    /// `runtime` runs the sidecar's tasks, whichever thread calls its methods.
    pub fn new(
        host: Arc<dyn UsenetEngineHost>,
        settings: Arc<dyn Fn() -> UsenetConfiguration + Send + Sync>,
        unplayable: Arc<UnplayableReleases>,
        stats: Arc<dyn UsenetStatsRecorder>,
        startup_report: Arc<dyn Fn(String) + Send + Sync>,
        now: Arc<dyn Fn() -> i64 + Send + Sync>,
        runtime: tokio::runtime::Handle,
    ) -> Arc<Self> {
        Arc::new_cyclic(|me| Self {
            host,
            settings,
            unplayable,
            stats,
            startup_report,
            now,
            http: usenet_http_client(Duration::from_millis(120_000), Duration::from_millis(150_000)),
            state: tokio::sync::Mutex::new(State::default()),
            playback_url: Mutex::new(None),
            preparation: Mutex::new(Preparation::default()),
            playing: Mutex::new(LruMap::new(8)),
            traces: Mutex::new(LruMap::new(4)),
            app_foreground: AtomicBool::new(true),
            generations: AtomicU64::new(1),
            runtime,
            me: me.clone(),
        })
    }

    fn me(&self) -> Arc<Self> {
        self.me.upgrade().expect("the sidecar outlives its tasks")
    }

    /// Spawns `task` on the sidecar's runtime; works on any thread, with or without a runtime.
    fn spawn<F>(&self, task: F) -> JoinHandle<F::Output>
    where
        F: std::future::Future + Send + 'static,
        F::Output: Send + 'static,
    {
        self.runtime.spawn(task)
    }

    pub fn set_app_foreground(&self, foreground: bool) {
        self.app_foreground.store(foreground, Ordering::Release);
    }

    fn app_foreground(&self) -> bool {
        self.app_foreground.load(Ordering::Acquire)
    }

    fn preparation_key(
        &self,
        stream: &StreamItem,
        season: Option<i32>,
        episode: Option<i32>,
        profile_id: Option<i32>,
    ) -> PreparationKey {
        let configuration = (self.settings)();
        let (engine_season, engine_episode) = engine_episode(stream, season, episode);
        PreparationKey {
            nzb: stream.nzb_url.clone(),
            servers: stream.nzb_servers.clone(),
            headers: nzb_headers(stream, &configuration),
            file_idx: stream.file_idx,
            selector: stream.file_must_include.clone(),
            season: engine_season,
            episode: engine_episode,
            configuration,
            profile_id,
        }
    }

    /// The player reached step `name` with the engine URL `url`; only its first time counts.
    pub fn mark_startup(&self, url: &str, name: &str) {
        if let Some(trace) = lock(&self.traces).get(&url.to_owned()).cloned() {
            trace.mark(name);
        }
    }

    /// A measured `value` for the startup of `url`.
    pub fn mark_startup_value(&self, url: &str, name: &str, value: i64) {
        if let Some(trace) = lock(&self.traces).get(&url.to_owned()).cloned() {
            trace.value(name, value);
        }
    }

    /// `prewarm`: shares the session lock so launch and Play cannot start duplicate engines.
    pub fn prewarm(&self) -> JoinHandle<()> {
        let me = self.me();
        self.spawn(async move {
            let mut state = me.state.lock().await;
            if state.session_id.is_some() {
                return;
            }
            if !me.app_foreground() || !(me.settings)().prewarm_on_launch {
                me.stop_locked(&mut state);
                return;
            }
            // Optional startup must not crash browsing; Play retries and reports the error.
            if me.start(&mut state, None).await.is_err() || !me.app_foreground() {
                me.stop_locked(&mut state);
            }
        })
    }

    /// `prewarmForSources`: results made Usenet relevant; warm only Go and its trust roots.
    pub fn prewarm_for_sources(&self) -> JoinHandle<()> {
        let me = self.me();
        self.spawn(async move {
            let mut state = me.state.lock().await;
            if !me.app_foreground() || state.session_id.is_some() {
                return;
            }
            match me.start(&mut state, None).await {
                Ok(()) if !me.app_foreground() => me.stop_locked(&mut state),
                Ok(()) => {
                    if !(me.settings)().prewarm_on_launch {
                        let idle = me.clone();
                        state.idle_stop = Some(me.spawn(async move {
                            tokio::time::sleep(SOURCES_IDLE_STOP).await;
                            let mut state = idle.state.lock().await;
                            if state.session_id.is_none() {
                                idle.stop_locked(&mut state);
                            }
                        }));
                    }
                }
                Err(_) => me.stop_locked(&mut state),
            }
        })
    }

    /// `prefetch`: opens `stream` now and keeps it ready for two minutes, so its Play starts from an
    /// open session. Only one candidate may own a prepared session; `owner` is the screen asking.
    pub fn prefetch(
        &self,
        owner: &str,
        stream: StreamItem,
        season: Option<i32>,
        episode: Option<i32>,
        profile_id: Option<i32>,
    ) {
        let key = self.preparation_key(&stream, season, episode, profile_id);
        if !key.configuration.prefetch_results {
            return;
        }
        let mut preparation = lock(&self.preparation);
        if preparation.owner.as_deref() == Some(owner) && preparation.key.as_ref() == Some(&key) {
            return;
        }
        if let Some(abort) = preparation.abort.take() {
            abort.abort();
        }
        let generation = self.generations.fetch_add(1, Ordering::AcqRel);
        preparation.owner = Some(owner.to_owned());
        preparation.key = Some(key.clone());
        preparation.generation = Some(generation);
        let me = self.me();
        let task = self.spawn(async move {
            let mut state = me.state.lock().await;
            // A session that plays is never replaced by a guess.
            if !me.app_foreground()
                || !(me.settings)().prefetch_results
                || (state.session_id.is_some() && state.prepared_stream.is_none())
            {
                return;
            }
            if state.prepared_stream.is_some() {
                me.release_session_locked(&mut state).await;
            }
            // Optional preparation is silent; Play retries it and reports the error.
            if let Ok(resolved) = me
                .open_locked(&mut state, &stream, season, episode, profile_id)
                .await
            {
                state.prepared_stream = Some(resolved);
                state.prepared_key = Some(key);
                state.prepared_generation = Some(generation);
                let expiry = me.clone();
                state.prepared_expiry = Some(me.spawn(async move {
                    tokio::time::sleep(PREPARED_LIFETIME).await;
                    let mut state = expiry.state.lock().await;
                    if state.prepared_generation == Some(generation) {
                        state.prepared_expiry = None;
                        expiry.release_session_locked(&mut state).await;
                    }
                }));
            }
        });
        preparation.abort = Some(task.abort_handle());
        let shared: futures::future::BoxFuture<'static, ()> = Box::pin(async move {
            let _ = task.await;
        });
        preparation.job = Some(futures::FutureExt::shared(shared));
    }

    /// `cancelPrefetch`: drops the prepared session of `owner`, or of anyone when `None`; a session
    /// that plays stays.
    pub fn cancel_prefetch(&self, owner: Option<&str>) -> JoinHandle<()> {
        let generation = {
            let mut preparation = lock(&self.preparation);
            if owner.is_some() && preparation.owner.as_deref() != owner {
                return self.spawn(async {});
            }
            if let Some(abort) = preparation.abort.take() {
                abort.abort();
            }
            preparation.job = None;
            preparation.owner = None;
            preparation.key = None;
            preparation.generation.take()
        };
        let me = self.me();
        self.spawn(async move {
            let mut state = me.state.lock().await;
            if generation.is_some() && state.prepared_generation == generation {
                me.release_session_locked(&mut state).await;
            }
        })
    }

    /// `resolve`: opens `stream`, or takes the session a prefetch opened for it.
    pub async fn resolve(
        &self,
        stream: &StreamItem,
        season: Option<i32>,
        episode: Option<i32>,
        profile_id: Option<i32>,
    ) -> Result<StreamItem, UsenetPreparationError> {
        let key = self.preparation_key(stream, season, episode, profile_id);
        let (pending, pending_generation) = {
            let mut preparation = lock(&self.preparation);
            if preparation.key.as_ref() != Some(&key)
                && let Some(abort) = preparation.abort.take()
            {
                abort.abort();
            }
            (preparation.job.clone(), preparation.generation)
        };
        // Joined outside the session lock, so Play shares an open that is already running.
        if let Some(pending) = pending.clone() {
            pending.await;
        }
        let mut state = self.state.lock().await;
        if pending.is_some() {
            let mut preparation = lock(&self.preparation);
            if preparation.generation == pending_generation {
                *preparation = Preparation::default();
            }
        }
        if let Some(cached) = state.prepared_stream.clone()
            && state.prepared_key.as_ref() == Some(&key)
            && self.host.is_running()
        {
            Self::clear_prepared_locked(&mut state);
            if let Some(url) = &cached.url
                && let Some(trace) = lock(&self.traces).get(url).cloned()
            {
                trace.mark("prepared_session_reused");
            }
            return Ok(cached);
        }
        if state.prepared_stream.is_some() {
            self.release_session_locked(&mut state).await;
        }
        self.open_locked(&mut state, stream, season, episode, profile_id)
            .await
    }

    async fn open_locked(
        &self,
        state: &mut State,
        stream: &StreamItem,
        season: Option<i32>,
        episode: Option<i32>,
        profile_id: Option<i32>,
    ) -> Result<StreamItem, UsenetPreparationError> {
        // A release may bring its addon's servers: the engine's errors name them (LOG-07).
        stream
            .nzb_servers
            .iter()
            .for_each(|server| nuvio_net::log_privacy::protect_server_url(server));
        // Before anything names one of its files (LOG-09).
        remember_release(Some(stream), None, None);
        let configuration = (self.settings)();
        let trace = Arc::new(Trace::new(
            configuration.fast_mkv_startup,
            configuration.fast_nzb_fetch,
            (self.now)(),
        ));
        let previous_id = state.session_id.clone();
        let mut opened_id: Option<String> = None;
        let result = self
            .open_session(
                state,
                stream,
                season,
                episode,
                profile_id,
                &configuration,
                &trace,
                &mut opened_id,
            )
            .await;
        match result {
            Ok(resolved) => Ok(resolved),
            Err(error) => {
                // Prefetches open here too, so a release found unplayable before it was chosen counts.
                if let Some(failure) = &error.failure {
                    self.unplayable.record_stream(stream, Some(failure));
                    if is_failure_kind(Some(failure)) {
                        self.stats.unavailable(stream.nzb_url.as_deref());
                    }
                }
                // An open the engine refused never becomes a session to close: what its providers
                // did came with the refusal.
                if let Some(report) = &error.providers {
                    let kind = if episode.is_some() {
                        ContentKind::Show
                    } else {
                        ContentKind::Movie
                    };
                    self.stats.provider_session(
                        &stream.nzb_servers,
                        Some(kind),
                        report,
                        true,
                        error.failure.as_deref(),
                    );
                }
                log::info!(
                    target: "UsenetPrepare",
                    "open failed {} kind={} error={}",
                    release_label(stream),
                    error.failure.as_deref().unwrap_or("-"),
                    redact_urls(&error.message)
                );
                if previous_id.is_some() && state.session_id == previous_id && self.host.is_running() {
                    if let Some(opened) = opened_id {
                        self.retire_session_locked(state, opened);
                    }
                } else {
                    self.stop_locked(state);
                }
                Err(error)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn open_session(
        &self,
        state: &mut State,
        stream: &StreamItem,
        season: Option<i32>,
        episode: Option<i32>,
        profile_id: Option<i32>,
        configuration: &UsenetConfiguration,
        trace: &Arc<Trace>,
        opened_id: &mut Option<String>,
    ) -> Result<StreamItem, UsenetPreparationError> {
        trace.mark("resolve_lock_acquired");
        self.start(state, Some(trace)).await?;
        let previous_id = state.session_id.clone();
        trace.mark("engine_ready");
        let (engine_season, engine_episode) = engine_episode(stream, season, episode);
        let headers = nzb_headers(stream, configuration);
        let mut request = json!({
            "keepSessionId": previous_id.clone().unwrap_or_default(),
            // The NZB URL carries the indexer key, so profiles of one account share its cache entry
            // and a profile switch does not download it again.
            "cacheScope": "unscoped",
            "legacyCacheScope": profile_id.map_or_else(|| "unscoped".to_owned(), |id| id.to_string()),
            "nzbUrl": stream.nzb_url,
            "servers": stream.nzb_servers,
        });
        let object = request.as_object_mut().expect("object");
        if let Some(file_idx) = stream.file_idx {
            object.insert("fileIdx".into(), json!(file_idx));
        }
        if let Some(selector) = &stream.file_must_include {
            object.insert("fileMustInclude".into(), json!(selector));
        }
        // A pack's file is picked by the numbering the release was searched by.
        if let Some(season) = engine_season {
            object.insert("season".into(), json!(season));
        }
        if let Some(episode) = engine_episode {
            object.insert("episode".into(), json!(episode));
        }
        object.insert("headers".into(), json!(headers));
        object.insert(
            "config".into(),
            json!({
                "profile": configuration.profile,
                "readAhead": configuration.read_ahead,
                "maxConnections": configuration.max_connections,
                "fastMkvStartup": configuration.fast_mkv_startup,
                "fastNzbFetch": configuration.fast_nzb_fetch,
                "cacheNzb": configuration.cache_nzb,
                "allowPrivateNetwork": configuration.allow_private_network,
                "holeFilling": configuration.hole_filling,
                "maxMissingArticles": configuration.max_missing_articles,
                "maxConsecutiveMissing": configuration.max_consecutive_missing,
            }),
        );
        trace.mark("session_request");
        let answer = self.control(state, "/sessions", Some(&request), false).await?;
        trace.mark("session_response");
        let invalid = || {
            UsenetPreparationError::new(
                "The Usenet engine answered an invalid session.",
                PreparationScope::Source,
            )
        };
        let result: Map<String, Value> = serde_json::from_str(&answer).map_err(|_| invalid())?;
        let new_id = result
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(invalid)?
            .to_owned();
        let new_path = result
            .get("path")
            .and_then(Value::as_str)
            .ok_or_else(invalid)?
            .to_owned();
        let valid_id = new_id.len() == 48
            && new_id
                .chars()
                .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c));
        if !valid_id || !new_path.starts_with(&format!("/stream/{new_id}/")) {
            return Err(invalid());
        }
        *opened_id = Some(new_id.clone());
        // The engine reconciled abandoned sessions before this open.
        state.retired.clear();
        let engine_url = state.endpoint.clone().ok_or_else(invalid)?;
        let url = engine_urls::stream(&engine_url, &new_id, &new_path);
        let mut native_subtitles = Vec::new();
        if let Some(subtitles) = result.get("subtitles").and_then(Value::as_array) {
            for item in subtitles {
                let subtitle_id = json_text(item.get("id"));
                if subtitle_id.parse::<i64>().is_err() {
                    return Err(invalid());
                }
                let filename = json_text(item.get("filename"));
                native_subtitles.push(StreamSubtitle {
                    url: format!(
                        "{engine_url}/subtitle/{new_id}/{subtitle_id}/{}",
                        url_parameter(&filename)
                    ),
                    language: item
                        .get("lang")
                        .map_or_else(|| "und".to_owned(), |lang| json_text(Some(lang))),
                    name: Some(filename).filter(|name| !name.trim().is_empty()),
                    headers: None,
                });
            }
        }
        trace.mark("resolved");
        let filename = result
            .get("filename")
            .and_then(Value::as_str)
            .ok_or_else(invalid)?
            .to_owned();
        let size = result.get("size").and_then(Value::as_i64).ok_or_else(invalid)?;
        // The NZB stays as the stream's identity; with a URL it is no longer prepared again. The
        // servers carry credentials and are not needed any more.
        let mut resolved = stream.clone();
        resolved.url = Some(url.clone());
        resolved.nzb_servers = Vec::new();
        resolved.external_url = None;
        resolved.info_hash = None;
        resolved.external_subtitles.extend(native_subtitles);
        resolved.behavior_hints.proxy_headers = None;
        resolved.behavior_hints.filename = Some(filename);
        resolved.behavior_hints.video_size = Some(size);
        state.session_id = Some(new_id.clone());
        *lock(&self.playback_url) = Some(url.clone());
        state.session_stats.insert(
            new_id,
            SessionStats {
                servers: stream.nzb_servers.clone(),
                kind: if episode.is_some() {
                    ContentKind::Show
                } else {
                    ContentKind::Movie
                },
            },
        );
        lock(&self.playing).set(url.clone(), stream.clone());
        let startup = result
            .get("startup")
            .cloned()
            .unwrap_or_else(|| Value::Object(Map::new()));
        // Only an NZB the engine says it fetched counts as a download from the indexer.
        let lookup = startup
            .get("nzbCache")
            .and_then(|cache| cache.get("lookup"))
            .map(|lookup| json_text(Some(lookup)));
        if matches!(lookup.as_deref(), Some("miss" | "disabled")) {
            self.stats.grabbed(stream.nzb_url.as_deref());
        }
        *lock(&trace.engine) = startup;
        lock(&self.traces).set(url, trace.clone());
        if let Some(previous) = previous_id {
            self.retire_session_locked(state, previous);
        }
        Ok(resolved)
    }

    /// `retireSessionLocked`: retries bounded cleanup without delaying playback.
    fn retire_session_locked(&self, state: &mut State, id: String) {
        state.retired.insert(id);
        if state
            .retirement_job
            .as_ref()
            .is_some_and(|job| !job.is_finished())
        {
            return;
        }
        let me = self.me();
        state.retirement_job = Some(self.spawn(async move {
            for attempt in 0..3u64 {
                if attempt > 0 {
                    tokio::time::sleep(Duration::from_millis(1_000 * attempt)).await;
                }
                let mut state = me.state.lock().await;
                let retired: Vec<String> = state.retired.iter().cloned().collect();
                for id in retired {
                    let answer = tokio::time::timeout(
                        Duration::from_millis(2_000),
                        me.control(&state, &format!("/sessions/{id}"), None, true),
                    )
                    .await;
                    if let Ok(Ok(answer)) = answer {
                        state.retired.remove(&id);
                        me.report_session_locked(&mut state, &id, &answer);
                    }
                }
            }
        }));
    }

    /// `firstFrame`: the release behind `url` showed its first frame; remember it, and log how the
    /// open went.
    pub fn first_frame(&self, url: &str) {
        if let Some(stream) = lock(&self.playing).get(&url.to_owned()).cloned() {
            self.unplayable.record_played_stream(&stream);
            self.stats.played(stream.nzb_url.as_deref());
        }
        let Some(trace) = lock(&self.traces).remove(&url.to_owned()) else {
            return;
        };
        trace.mark("first_frame");
        let me = self.me();
        let url = url.to_owned();
        self.spawn(async move {
            let engine = {
                let state = me.state.lock().await;
                let playing = lock(&me.playback_url).clone();
                match (
                    state.session_id.clone(),
                    state.endpoint.clone(),
                    state.token.clone(),
                ) {
                    (Some(id), Some(endpoint), Some(token)) if playing.as_deref() == Some(url.as_str()) => {
                        // Diagnostics are optional and this holds the session lock: never wait long.
                        let response = me
                            .http
                            .get(format!("{endpoint}/sessions/{id}/diagnostics"))
                            .bearer_auth(token)
                            .timeout(Duration::from_millis(5_000))
                            .send()
                            .await
                            .ok()
                            .filter(|response| response.status().is_success());
                        match response {
                            Some(response) => response
                                .text()
                                .await
                                .ok()
                                .and_then(|text| serde_json::from_str::<Value>(&text).ok())
                                .filter(Value::is_object),
                            None => None,
                        }
                    }
                    _ => None,
                }
            }
            .unwrap_or_else(|| lock(&trace.engine).clone());
            let marks = trace.marks_json();
            let mut startup = json!({ "marksMs": marks });
            if let Some(engine_marks) = engine.get("marksMs") {
                startup["engineMarksMs"] = engine_marks.clone();
            }
            log::info!(target: "UsenetStartup", "{startup}");
            (me.startup_report)(
                json!({
                    "fastMkvStartup": trace.fast,
                    "fastNzbFetch": trace.fast_nzb,
                    "recordedAtMs": trace.recorded_at,
                    "marksMs": trace.marks_json(),
                    "engine": engine,
                })
                .to_string(),
            );
        });
    }

    /// `playbackFailed`: playback of `url` failed with the engine's `failure` kind; repeatable kinds
    /// are remembered.
    pub fn playback_failed(&self, url: &str, failure: Option<&str>) {
        if let Some(stream) = lock(&self.playing).get(&url.to_owned()).cloned() {
            self.unplayable.record_stream(&stream, failure);
            if is_failure_kind(failure) {
                self.stats.unavailable(stream.nzb_url.as_deref());
            }
        }
    }

    /// `release`: only the session owned by the exiting player goes; an older screen must not tear
    /// down a newer playback session during navigation.
    pub fn release(&self, url: Option<&str>) -> JoinHandle<()> {
        let me = self.me();
        let url = url.map(str::to_owned);
        self.spawn(async move {
            let mut state = me.state.lock().await;
            let playing = lock(&me.playback_url).clone();
            if url.is_some() && url == playing {
                me.release_session_locked(&mut state).await;
            }
        })
    }

    async fn release_session_locked(&self, state: &mut State) {
        Self::clear_prepared_locked(state);
        let id = state.session_id.take();
        *lock(&self.playback_url) = None;
        if let Some(id) = id {
            let answer = tokio::time::timeout(
                Duration::from_millis(2_000),
                self.control(state, &format!("/sessions/{id}"), None, true),
            )
            .await;
            match answer {
                Ok(Ok(answer)) => self.report_session_locked(state, &id, &answer),
                _ => {
                    self.stop_locked(state);
                    return;
                }
            }
        }
        if !self.app_foreground() {
            self.stop_locked(state);
            return;
        }
        if let Some(idle) = state.idle_stop.take() {
            idle.abort();
        }
        if (self.settings)().prewarm_on_launch {
            return;
        }
        // Keep the initialized Go runtime and trust roots across episode changes, while dropping
        // all provider sockets, credentials and article buffers.
        let me = self.me();
        state.idle_stop = Some(self.spawn(async move {
            tokio::time::sleep(IDLE_STOP).await;
            let mut state = me.state.lock().await;
            if state.session_id.is_none() {
                me.stop_locked(&mut state);
            }
        }));
    }

    /// Adds what a closed session's providers did to their statistics.
    fn report_session_locked(&self, state: &mut State, id: &str, answer: &str) {
        if let Some(session) = state.session_stats.remove(id) {
            self.stats
                .provider_session(&session.servers, Some(session.kind), answer, false, None);
        }
    }

    /// `onAppBackgrounded`.
    pub fn on_app_backgrounded(&self) {
        drop(self.cancel_prefetch(None));
        let me = self.me();
        self.spawn(async move {
            let mut state = me.state.lock().await;
            if state.session_id.is_none() {
                me.stop_locked(&mut state);
            }
        });
    }

    fn clear_prepared_locked(state: &mut State) {
        if let Some(expiry) = state.prepared_expiry.take() {
            expiry.abort();
        }
        state.prepared_stream = None;
        state.prepared_key = None;
        state.prepared_generation = None;
    }

    /// `settingsChanged`: an unused prepared session was opened with the old settings; playback
    /// keeps its own.
    pub fn settings_changed(&self) -> JoinHandle<()> {
        let invalidation = self.cancel_prefetch(None);
        let me = self.me();
        self.spawn(async move {
            let _ = invalidation.await;
            {
                let _state = me.state.lock().await;
                if !(me.settings)().cache_nzb {
                    me.host.clear_nzb_cache();
                }
            }
            let _ = me.prewarm().await;
        })
    }

    async fn start(
        &self,
        state: &mut State,
        trace: Option<&Arc<Trace>>,
    ) -> Result<(), UsenetPreparationError> {
        if let Some(idle) = state.idle_stop.take() {
            idle.abort();
        }
        let configuration = (self.settings)();
        // A settings change must not restart the engine underneath the playing source while its
        // replacement is still being prepared.
        if self.host.is_running()
            && state.endpoint.is_some()
            && (state.process_profile.as_deref() == Some(configuration.profile.as_str())
                || state.session_id.is_some())
        {
            if let Some(trace) = trace {
                trace.mark("sidecar_reused");
            }
            return Ok(());
        }
        if let Some(trace) = trace {
            trace.mark("sidecar_starting");
        }
        self.stop_locked(state);
        // From the platform's secure random generator.
        let secret = format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        let bootstrap = json!({
            "token": secret,
            "nzbCacheDir": self.host.nzb_cache_dir(),
            "memoryMiB": configuration.memory_mib(),
            "certificates": self.host.certificates(),
        })
        .to_string();
        state.process_profile = Some(configuration.profile.clone());
        let host = self.host.clone();
        let marks = trace.cloned();
        let started = self
            .runtime
            .spawn_blocking(move || {
                host.start(&bootstrap, &mut |name| {
                    if let Some(trace) = &marks {
                        trace.mark(name);
                    }
                })
            })
            .await;
        let failed =
            || UsenetPreparationError::new("The Usenet engine could not start.", PreparationScope::Engine);
        let record = match started {
            Ok(Ok(record)) => record,
            Ok(Err(EngineStartError::Preparation(error))) => {
                self.stop_locked(state);
                return Err(error);
            }
            _ => {
                self.stop_locked(state);
                return Err(failed());
            }
        };
        let ready: Value = serde_json::from_str(&record).unwrap_or(Value::Null);
        let port = ready
            .get("port")
            .and_then(Value::as_i64)
            .filter(|port| (1..=65535).contains(port));
        if ready.get("protocol").and_then(Value::as_i64) != Some(1) || port.is_none() {
            self.stop_locked(state);
            return Err(failed());
        }
        let port = port.expect("checked above") as u16;
        state.endpoint = Some(format!("http://127.0.0.1:{port}"));
        state.token = Some(secret);
        engine_urls::remember(port);
        if let Some(trace) = trace {
            trace.mark("sidecar_ready");
        }
        Ok(())
    }

    async fn control(
        &self,
        state: &State,
        path: &str,
        payload: Option<&Value>,
        delete: bool,
    ) -> Result<String, UsenetPreparationError> {
        let unreachable =
            || UsenetPreparationError::new("Could not reach the Usenet engine.", PreparationScope::Engine);
        let (Some(endpoint), Some(token)) = (&state.endpoint, &state.token) else {
            return Err(unreachable());
        };
        let url = format!("{endpoint}{path}");
        let request = if delete {
            self.http.delete(url)
        } else {
            self.http.post(url)
        };
        let request = request.bearer_auth(token);
        let request = match payload {
            Some(payload) if !delete => request
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .body(payload.to_string()),
            _ => request,
        };
        let response = request.send().await.map_err(|_| unreachable())?;
        let status = response.status();
        let header = |name: &str| {
            response
                .headers()
                .get(name)
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned)
        };
        let failure = header("X-Usenet-Failure");
        let providers = header("X-Usenet-Providers");
        let text = response.text().await.map_err(|_| {
            UsenetPreparationError::new("The Usenet engine stopped answering.", PreparationScope::Source)
        })?;
        if status.is_success() {
            return Ok(text);
        }
        let scope = match failure.as_deref() {
            Some("configuration") => PreparationScope::Engine,
            Some("provider") => PreparationScope::Provider,
            // Busy can be the previous cancelled open still unwinding.
            _ => PreparationScope::Source,
        };
        let message: String = text.chars().take(240).collect();
        Err(UsenetPreparationError {
            message: if message.trim().is_empty() {
                format!("The Usenet engine answered HTTP {}.", status.as_u16())
            } else {
                message
            },
            scope,
            failure,
            providers,
        })
    }

    fn stop_locked(&self, state: &mut State) {
        Self::clear_prepared_locked(state);
        if let Some(job) = state.retirement_job.take() {
            job.abort();
        }
        state.retired.clear();
        // A stopped engine reports nothing more for its sessions.
        state.session_stats.clear();
        if let Some(idle) = state.idle_stop.take() {
            idle.abort();
        }
        state.process_profile = None;
        state.endpoint = None;
        state.token = None;
        state.session_id = None;
        *lock(&self.playback_url) = None;
        self.host.stop();
    }

    /// Stops the engine now, for the app's exit.
    pub async fn shutdown(&self) {
        let mut state = self.state.lock().await;
        self.stop_locked(&mut state);
    }
}

/// `nzbHeaders`: the engine downloads the NZB with these. An addon's User-Agent takes precedence
/// over the download setting; searches have their own independent setting.
fn nzb_headers(stream: &StreamItem, configuration: &UsenetConfiguration) -> BTreeMap<String, String> {
    let mut headers = stream
        .behavior_hints
        .proxy_headers
        .as_ref()
        .and_then(|headers| headers.request.clone())
        .unwrap_or_default();
    if !headers.keys().any(|key| key.eq_ignore_ascii_case(USER_AGENT)) {
        headers.insert(USER_AGENT.to_owned(), configuration.download_agent());
    }
    headers
}

/// `optString`: the value as text, or "" when it is absent.
fn json_text(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

/// Ktor's `encodeURLParameter`: everything but unreserved characters percent-encoded, space as %20.
fn url_parameter(value: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        let c = byte as char;
        if c.is_ascii_alphanumeric() || "-._~".contains(c) {
            out.push(c);
        } else {
            out.push('%');
            out.push(HEX[(byte >> 4) as usize] as char);
            out.push(HEX[(byte & 15) as usize] as char);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;

    use super::super::stats_models::NoStats;
    use super::super::unplayable::UnplayableReleaseStorage;
    use super::*;

    /// A host whose engine "starts" at once on a loopback port nothing listens on, so every control
    /// request is refused locally.
    #[derive(Default)]
    struct QuietHost {
        running: AtomicBool,
        stops: AtomicUsize,
    }

    impl UsenetEngineHost for QuietHost {
        fn nzb_cache_dir(&self) -> String {
            String::new()
        }
        fn certificates(&self) -> Vec<String> {
            Vec::new()
        }
        fn start(&self, _bootstrap: &str, _mark: &mut dyn FnMut(&str)) -> Result<String, EngineStartError> {
            let port = std::net::TcpListener::bind("127.0.0.1:0")
                .and_then(|listener| listener.local_addr())
                .map(|address| address.port())
                .unwrap_or(9);
            self.running.store(true, Ordering::Release);
            Ok(format!("{{\"protocol\":1,\"port\":{port}}}"))
        }
        fn is_running(&self) -> bool {
            self.running.load(Ordering::Acquire)
        }
        fn stop(&self) {
            self.running.store(false, Ordering::Release);
            self.stops.fetch_add(1, Ordering::AcqRel);
        }
        fn clear_nzb_cache(&self) {}
    }

    #[derive(Default)]
    struct Memory(Mutex<Option<String>>);

    impl UnplayableReleaseStorage for Memory {
        fn load(&self) -> Option<String> {
            lock(&self.0).clone()
        }
        fn save(&self, value: &str) {
            *lock(&self.0) = Some(value.to_owned());
        }
    }

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("runtime")
    }

    fn sidecar(
        runtime: &tokio::runtime::Runtime,
        host: Arc<QuietHost>,
        settings: UsenetConfiguration,
    ) -> Arc<UsenetSidecar> {
        UsenetSidecar::new(
            host,
            Arc::new(move || settings.clone()),
            Arc::new(UnplayableReleases::new(
                Arc::new(Memory::default()),
                Arc::new(|| 1_000),
            )),
            Arc::new(NoStats),
            Arc::new(|_| {}),
            Arc::new(|| 1_000),
            runtime.handle().clone(),
        )
    }

    /// Runs `calls` on a plain thread outside any Tokio runtime, as the GUI thread that delivers
    /// window events is, and fails the test if they panic there.
    fn off_runtime<T: Send + 'static>(calls: impl FnOnce() -> T + Send + 'static) -> T {
        std::thread::spawn(move || {
            assert!(
                tokio::runtime::Handle::try_current().is_err(),
                "the calling thread must have no runtime"
            );
            calls()
        })
        .join()
        .expect("the sidecar's sync methods must not panic outside a runtime")
    }

    fn release(nzb: &str) -> StreamItem {
        StreamItem {
            addon_name: "Built-in Usenet".into(),
            addon_id: "builtin:usenet".into(),
            nzb_url: Some(nzb.into()),
            nzb_servers: vec!["nntps://news.invalid:563/20?priority=1".into()],
            ..Default::default()
        }
    }

    /// The release build of 975d3076 closed about a second after start: the window's focus loss
    /// called `on_app_backgrounded` on the GUI thread, whose bare spawn found no reactor.
    #[test]
    fn window_events_reach_the_sidecar_outside_a_runtime() {
        let runtime = runtime();
        let host = Arc::new(QuietHost::default());
        let settings = UsenetConfiguration {
            prefetch_results: true,
            ..Default::default()
        };
        let sidecar = sidecar(&runtime, host.clone(), settings);
        let tasks = off_runtime({
            let sidecar = sidecar.clone();
            move || {
                // Focus lost, then gained again, as alt-tab does.
                sidecar.set_app_foreground(false);
                sidecar.on_app_backgrounded();
                sidecar.set_app_foreground(true);
                let mut tasks = vec![sidecar.prewarm(), sidecar.prewarm_for_sources()];
                sidecar.prefetch(
                    "details",
                    release("https://indexer.invalid/get?id=1"),
                    None,
                    None,
                    Some(1),
                );
                tasks.push(sidecar.cancel_prefetch(Some("another screen")));
                tasks.push(sidecar.cancel_prefetch(None));
                tasks.push(sidecar.release(Some("http://127.0.0.1:9/stream/a/b.mkv")));
                tasks.push(sidecar.settings_changed());
                sidecar.first_frame("http://127.0.0.1:9/stream/a/b.mkv");
                tasks
            }
        });
        runtime.block_on(async {
            for task in tasks {
                task.await.expect("the sidecar's task finished without a panic");
            }
        });
        // The exit path, outside any runtime too.
        off_runtime(move || futures::executor::block_on(sidecar.shutdown()));
        assert!(!host.is_running());
    }

    /// LOG-07: a release's own servers, which the engine's errors name, never reach the log.
    #[test]
    fn the_servers_of_a_release_are_hidden_from_the_log() {
        let runtime = runtime();
        let sidecar = sidecar(
            &runtime,
            Arc::new(QuietHost::default()),
            UsenetConfiguration::default(),
        );
        let stream = StreamItem {
            nzb_servers: vec!["nntps://jane-addon:p4ss-addon@news-addon.example:563/20?priority=1".into()],
            ..release("https://indexer.invalid/get?id=1")
        };
        runtime.block_on(async {
            assert!(sidecar.resolve(&stream, None, None, Some(1)).await.is_err());
            sidecar.shutdown().await;
        });
        assert_eq!(
            nuvio_net::log_privacy::redact_line(
                "server-1: dial tcp: lookup news-addon.example: no such host (jane-addon, p4ss-addon)"
            ),
            "server-1: dial tcp: lookup <server>: no such host (<user>, <secret>)"
        );
    }

    /// LOG-09: every line about a release shows its code and what is known of it, not its name.
    #[test]
    fn the_log_names_a_release_by_its_code() {
        use crate::usenet::fallback::UsenetFallbackSession;

        static LINES: Mutex<Vec<String>> = Mutex::new(Vec::new());
        struct Capture;
        impl log::Log for Capture {
            fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
                metadata.level() <= log::Level::Info
            }
            fn log(&self, record: &log::Record<'_>) {
                if self.enabled(record.metadata()) {
                    lock(&LINES).push(record.args().to_string());
                }
            }
            fn flush(&self) {}
        }
        log::set_logger(&Capture).expect("no other test sets a logger");
        log::set_max_level(log::LevelFilter::Info);

        let runtime = runtime();
        let sidecar = sidecar(
            &runtime,
            Arc::new(QuietHost::default()),
            UsenetConfiguration::default(),
        );
        let stream = StreamItem {
            name: Some("Glass Meadow 1080p".into()),
            title: Some("Glass.Meadow.2022.1080p.WEB-DL.x264-GRP".into()),
            behavior_hints: nuvio_core::streams::StreamBehaviorHints {
                video_size: Some(5_000_000_000),
                ..Default::default()
            },
            ..release("https://indexer.invalid/get?id=2")
        };
        let mut fallback = UsenetFallbackSession::new(
            stream.clone(),
            std::slice::from_ref(&stream),
            5,
            Arc::new(|| 0),
            Arc::new(|| true),
            Arc::new(|_| false),
        );
        runtime.block_on(async {
            let resolve = async { sidecar.resolve(&stream, None, None, Some(1)).await };
            let _ = fallback
                .prepare_candidate(&stream, async { resolve.await.map_err(Into::into) })
                .await;
            sidecar.shutdown().await;
        });
        sidecar.unplayable.record_stream(&stream, Some("missing-article"));

        let label = release_label(&stream);
        assert!(
            label.ends_with(" resolution=1080p size=5000000000 from=\"Built-in Usenet\""),
            "{label}"
        );
        let lines = lock(&LINES).clone();
        for (start, end) in [
            ("start attempt=0 ", " allowanceMs="),
            ("open failed ", " kind="),
            ("failed attempt=0 ", " ms="),
            ("remembered kind=missing-article ", ""),
        ] {
            let expected = format!("{start}{label}{end}");
            assert!(
                lines.iter().any(|line| line.starts_with(&expected)),
                "{expected:?} in {lines:#?}"
            );
        }
        assert!(!lines.iter().any(|line| line.contains("Meadow")), "{lines:#?}");
    }

    /// The idle stop and the retirement of an old session are scheduled from a sync method and
    /// from the release path; neither may need the caller's runtime.
    #[test]
    fn idle_stop_and_retirement_are_scheduled_outside_a_runtime() {
        let runtime = runtime();
        let host = Arc::new(QuietHost::default());
        let sidecar = sidecar(&runtime, host.clone(), UsenetConfiguration::default());
        let actor = sidecar.clone();
        off_runtime(move || {
            let sidecar = actor;
            {
                let mut state = sidecar.state.try_lock().expect("nothing else holds the state");
                sidecar.retire_session_locked(&mut state, "0".repeat(48));
                assert!(state.retirement_job.is_some(), "the retirement was scheduled");
                // No session is open, so releasing only keeps the engine warm for a while.
                futures::executor::block_on(sidecar.release_session_locked(&mut state));
                assert!(state.idle_stop.is_some(), "the idle stop was scheduled");
            }
            futures::executor::block_on(sidecar.shutdown());
        });
        // Aborting a Tokio task is asynchronous. A retiring worker queued on the
        // mutex can briefly acquire it while its cancellation is delivered. The
        // contract is an available stopped state, not uncontended try_lock at
        // the exact instruction after shutdown returns.
        runtime.block_on(async {
            let state = tokio::time::timeout(Duration::from_secs(2), sidecar.state.lock())
                .await
                .expect("shutdown must not leave the sidecar state locked");
            assert!(state.idle_stop.is_none() && state.retirement_job.is_none());
            assert!(state.retired.is_empty());
        });
        assert!(host.stops.load(Ordering::Acquire) > 0, "the engine was stopped");
    }
}
