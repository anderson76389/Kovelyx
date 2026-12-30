//! Spot-based AudioSync engine (`SpotAudioSyncEngine.kt`): coordinates speech sampling,
//! recognition, candidate switching and the tracker, reporting status to the UI.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};
use std::time::{Duration, Instant};

use crate::audiosync::analyzer::{ChunkListener, SpeechAnalyzer};
use crate::audiosync::asr::{
    AsrLock, AsrSyncEngine, ReferenceSubtitle, SpeechSegmenter, SpeechToText, SubtitleBridge,
    WordAnchorMatcher,
};
use crate::audiosync::models::AudioSamplingMode;
use crate::audiosync::planner::DialogueSpotPlanner;
use crate::audiosync::pool::SubtitleCandidatePool;
use crate::audiosync::status::AudioSyncStatus;
use crate::audiosync::status::SubtitleSyncStatus;
use crate::audiosync::timeline::{DEFAULT_JOIN_GAP_FRAMES, SpeechTimeline, frame_for_time_us};
use crate::audiosync::track::SubtitleSpeechTrack;
use crate::audiosync::tracker::{AudioSyncTracker, Outcome, SubtitleSyncModel};
use crate::autosync::parse_subtitle_cues;
use tokio_util::sync::CancellationToken;

const MIN_TRACK_CUES: usize = 20;
const ALIGN_INTERVAL_MS: i64 = 8_000;
const SEARCH_INTERVAL_MS: i64 = 3_000;
const RECOGNIZER_REFRESH_MS: i64 = 1_000;
const MAX_REFERENCES: usize = 4;
const MAX_ALTERNATIVES: usize = 12;
const REFERENCE_WAIT_MS: i64 = 30_000;
const MAX_FALLBACK_REFERENCES: usize = 6;
const SPOT_COUNT: usize = 4;
const LOW_SPOT_COUNT: usize = 3;
const SPOT_MS: i64 = 30_000;
const TARGET_SPOT_BYTES: i64 = 150_000_000;
const MAX_SPOT_BYTES: i64 = 400_000_000;
const LOW_SPOT_BYTES: i64 = 75_000_000;
const MIN_RESUMED_SPOT_BYTES: i64 = 10_000_000;
const MAX_SPOT_RESTARTS: i32 = 2;
const MIN_SPOT_AUDIO_MS: i64 = 8_000;
const MIN_SAMPLED_FILM_MS: i64 = 20 * 60_000;
const RESUME_THRESHOLD_MS: i64 = 10 * 60_000;
const NOTIFY_CHANGE_MS: i64 = 1_000;
const FALLBACK_SUBTITLES_BASE_URL: &str = "https://opensubtitles-v3.strem.io";
const DOWNLOAD_RETRIES: i32 = 3;
const DOWNLOAD_RETRY_DELAY_MS: u64 = 1_500;
const UNKNOWN_LANGUAGES: &[&str] = &["und", "mul", "zxx", "mis", "unknown"];
const ENGLISH_STOP_WORDS: &[&str] = &[
    "the", "and", "you", "to", "is", "it", "that", "of", "what", "this", "don't", "we", "your", "are", "have",
];

type Cue = (i64, i64, String);
type ReferenceCallback = Arc<dyn Fn(Vec<Cue>) + Send + Sync>;

fn monotonic_ms() -> i64 {
    static ORIGIN: OnceLock<Instant> = OnceLock::new();
    ORIGIN.get_or_init(Instant::now).elapsed().as_millis() as i64
}

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;
pub type SubtitleDownloader =
    Arc<dyn Fn(AudioSyncReference) -> BoxFuture<'static, Result<String, String>> + Send + Sync>;

#[derive(Debug, Clone)]
pub struct AudioSyncReference {
    pub url: String,
    pub language: String,
    pub headers: Vec<(String, String)>,
}

#[derive(Debug, Clone)]
pub struct AudioSyncSpotRequest {
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub spots_ms: Vec<i64>,
    pub spot_ms: i64,
    pub target_bytes: i64,
    pub max_bytes: i64,
    pub min_spot_ms: i64,
    pub audio_language: Option<String>,
}

#[derive(Debug, Clone)]
pub struct AudioSyncSpotResult {
    pub sampled: i32,
    pub bytes: i64,
    pub failure: Option<String>,
}

pub trait AudioSyncSpotSink: Send + Sync {
    fn is_cancelled(&self) -> bool;
    fn on_pcm(&self, samples: &[f32], count: usize, sample_rate: i32, time_us: i64);
    fn on_spot_end(&self);
}

pub trait AudioSyncSpotReader: Send + Sync {
    fn is_unmetered(&self) -> bool;
    fn read(&self, request: &AudioSyncSpotRequest, sink: &dyn AudioSyncSpotSink) -> AudioSyncSpotResult;
}

pub trait AudioSyncRecognizers: Send + Sync {
    fn is_model_ready(&self) -> bool;
    fn acquire(&self) -> Result<Option<SpeechToText>, String>;
    fn release(&self);
}

struct Session {
    key: String,
    track: SubtitleSpeechTrack,
    dialogue: Vec<Cue>,
    tracker: Mutex<AudioSyncTracker>,
    maintained_by_recognition: AtomicBool,
}

struct Handover {
    key: String,
    model: SubtitleSyncModel,
    method: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FallbackState {
    Idle,
    Loading,
    Done,
}

struct State {
    enabled: bool,
    sampling_mode: AudioSamplingMode,
    audio_language: Option<String>,
    source_url: Option<String>,
    source_headers: Vec<(String, String)>,
    media_duration_ms: i64,
    playback_position_ms: i64,
    spot_bytes_used: i64,
    spot_declined: bool,
    spot_unavailable_reason: Option<String>,
    candidates: Vec<AudioSyncReference>,
    fallback_candidates: Vec<AudioSyncReference>,
    fallback_state: FallbackState,
    content_key: Option<String>,
    session: Option<Arc<Session>>,
    handover: Option<Handover>,
    model: Option<SubtitleSyncModel>,
    estimated: bool,
    released: bool,
    recognizer: Option<SpeechToText>,
    recognizer_unavailable: bool,
    recognizer_failed: bool,
    recognizer_loading: bool,
    no_usable_reference: bool,
    last_aligned_session: Option<Arc<Session>>,
    last_align_version: u64,
    last_pool_version: i64,
    last_align_at_ms: i64,
    last_recognizer_refresh_at_ms: i64,
    session_request: u64,
    align_running: bool,
    spot_sampling_started: bool,
    spot_restarts: i32,
    pool_version: i64,
    pool: Option<Arc<SubtitleCandidatePool>>,
    pool_session: Option<Arc<Session>>,
    pool_candidates_requested: HashSet<String>,
    pool_references_requested: HashSet<String>,
    switched_away: HashSet<String>,
    fallback_listeners: Vec<Arc<dyn Fn() + Send + Sync>>,
}

struct ReferenceCache {
    parsed: HashMap<String, Vec<Cue>>,
    pending: HashMap<String, Vec<ReferenceCallback>>,
}

type LogFn = dyn Fn(&str) + Send + Sync;
type StatusFn = dyn Fn(AudioSyncStatus) + Send + Sync;
type SwitchFn = dyn Fn(&str) + Send + Sync;
struct Inner {
    reader: Arc<dyn AudioSyncSpotReader>,
    recognizers: Option<Arc<dyn AudioSyncRecognizers>>,
    log: Box<LogFn>,
    on_status: Box<StatusFn>,
    request_switch: Box<SwitchFn>,
    download_subtitle: SubtitleDownloader,
    timeline: Arc<SpeechTimeline>,
    asr: AsrSyncEngine,
    runtime: tokio::runtime::Handle,
    cancel: CancellationToken,
    state: Mutex<State>,
    refs: Mutex<ReferenceCache>,
    serial: tokio::sync::Mutex<()>,
}

#[derive(Clone)]
pub struct SpotAudioSyncEngine {
    inner: Arc<Inner>,
}

fn lock_state(inner: &Inner) -> MutexGuard<'_, State> {
    inner.state.lock().unwrap_or_else(|e| e.into_inner())
}

impl SpotAudioSyncEngine {
    #[allow(clippy::too_many_arguments)]
    pub fn with_download(
        runtime: tokio::runtime::Handle,
        reader: Arc<dyn AudioSyncSpotReader>,
        recognizers: Option<Arc<dyn AudioSyncRecognizers>>,
        log: impl Fn(&str) + Send + Sync + 'static,
        on_status: impl Fn(AudioSyncStatus) + Send + Sync + 'static,
        request_switch: impl Fn(&str) + Send + Sync + 'static,
        download_subtitle: SubtitleDownloader,
    ) -> Self {
        let timeline = Arc::new(SpeechTimeline::new());
        let inner = Arc::new_cyclic(|weak: &Weak<Inner>| {
            let weak_for_lock = weak.clone();
            let weak_for_log = weak.clone();
            let timeline_for_asr = timeline.clone();
            let asr = AsrSyncEngine::new(
                timeline_for_asr,
                move |lock| {
                    if let Some(inner) = weak_for_lock.upgrade() {
                        SpotAudioSyncEngine { inner }.on_asr_lock(lock);
                    }
                },
                move |message| {
                    if let Some(inner) = weak_for_log.upgrade() {
                        (inner.log)(message);
                    }
                },
                || {},
            );
            Inner {
                reader,
                recognizers,
                log: Box::new(log),
                on_status: Box::new(on_status),
                request_switch: Box::new(request_switch),
                download_subtitle,
                timeline,
                asr,
                runtime,
                cancel: CancellationToken::new(),
                state: Mutex::new(State {
                    enabled: true,
                    sampling_mode: AudioSamplingMode::Low,
                    audio_language: None,
                    source_url: None,
                    source_headers: Vec::new(),
                    media_duration_ms: 0,
                    playback_position_ms: 0,
                    spot_bytes_used: 0,
                    spot_declined: false,
                    spot_unavailable_reason: None,
                    candidates: Vec::new(),
                    fallback_candidates: Vec::new(),
                    fallback_state: FallbackState::Idle,
                    content_key: None,
                    session: None,
                    handover: None,
                    model: None,
                    estimated: false,
                    released: false,
                    recognizer: None,
                    recognizer_unavailable: false,
                    recognizer_failed: false,
                    recognizer_loading: false,
                    no_usable_reference: false,
                    last_aligned_session: None,
                    last_align_version: 0,
                    last_pool_version: 0,
                    last_align_at_ms: 0,
                    last_recognizer_refresh_at_ms: 0,
                    session_request: 0,
                    align_running: false,
                    spot_sampling_started: false,
                    spot_restarts: 0,
                    pool_version: 0,
                    pool: None,
                    pool_session: None,
                    pool_candidates_requested: HashSet::new(),
                    pool_references_requested: HashSet::new(),
                    switched_away: HashSet::new(),
                    fallback_listeners: Vec::new(),
                }),
                refs: Mutex::new(ReferenceCache {
                    parsed: HashMap::new(),
                    pending: HashMap::new(),
                }),
                serial: tokio::sync::Mutex::new(()),
            }
        });
        Self { inner }
    }

    pub fn set_enabled(&self, value: bool) {
        let mut state = lock_state(&self.inner);
        state.enabled = value;
        if !value {
            state.model = None;
        }
    }
    pub fn enabled(&self) -> bool {
        lock_state(&self.inner).enabled
    }
    pub fn set_sampling_mode(&self, value: AudioSamplingMode) {
        let mut state = lock_state(&self.inner);
        state.sampling_mode = value;
        if value != AudioSamplingMode::Off && state.spot_declined {
            state.spot_declined = false;
            state.spot_sampling_started = false;
        }
    }
    pub fn sampling_mode(&self) -> AudioSamplingMode {
        lock_state(&self.inner).sampling_mode
    }
    pub fn set_audio_language(&self, value: Option<String>) {
        let changed = {
            let mut state = lock_state(&self.inner);
            let changed = language_key(value.as_deref()) != language_key(state.audio_language.as_deref());
            state.audio_language = value;
            changed
        };
        if changed {
            self.update_listening();
        }
    }
    pub fn set_source(&self, url: &str, headers: Vec<(String, String)>) {
        {
            let mut state = lock_state(&self.inner);
            if state.source_url.as_deref() == Some(url) {
                return;
            }
            state.source_url = Some(url.to_string());
            state.source_headers = headers;
            state.spot_unavailable_reason = if is_playlist_url(url) {
                Some("not available for playlist streams".to_string())
            } else {
                None
            };
            state.switched_away.clear();
            state.handover = None;
            state.spot_sampling_started = false;
            state.spot_bytes_used = 0;
            state.spot_restarts = 0;
            state.spot_declined = false;
            state.model = None;
            state.estimated = false;
        }
        self.inner.timeline.clear();
        self.inner.asr.clear();
        self.stop_pool();
    }
    pub fn current_model(&self) -> Option<SubtitleSyncModel> {
        let state = lock_state(&self.inner);
        if state.enabled && state.session.is_some() {
            state.model.clone()
        } else {
            None
        }
    }

    #[cfg(test)]
    pub(crate) fn test_set_model(&self, model: SubtitleSyncModel) {
        let mut state = lock_state(&self.inner);
        state.model = Some(model);
        state.estimated = false;
    }
    pub fn is_model_confirmed(&self) -> bool {
        let state = lock_state(&self.inner);
        state.enabled && state.session.is_some() && state.model.is_some() && !state.estimated
    }
    pub fn set_reference_subtitles(&self, list: Vec<AudioSyncReference>) {
        {
            let mut state = lock_state(&self.inner);
            state.candidates = list.clone();
        }
        if !list.is_empty() {
            self.prepare_recognizer();
        }
        self.prefetch_references();
        let current = lock_state(&self.inner).session.clone();
        if let Some(current) = current {
            let state = lock_state(&self.inner);
            if state.model.is_none() || state.estimated {
                drop(state);
                self.start_pool(&current);
            }
        }
    }
    pub fn set_content(&self, content_type: Option<String>, video_id: Option<String>) {
        let key = match (content_type, video_id) {
            (Some(t), Some(v)) if !t.trim().is_empty() && !v.trim().is_empty() => Some(format!("{t}|{v}")),
            _ => None,
        };
        let load = {
            let mut state = lock_state(&self.inner);
            if state.content_key == key {
                return;
            }
            state.content_key = key.clone();
            state.fallback_candidates.clear();
            state.fallback_state = FallbackState::Idle;
            state.fallback_listeners.clear();
            key.is_some() && state.enabled
        };
        if load {
            let key = key.expect("key");
            let (kind, video) = key.split_once('|').expect("content key");
            let engine = self.clone();
            let kind = kind.to_string();
            let video = video.to_string();
            self.inner.runtime.spawn(async move {
                engine.load_fallback_candidates(&key, &kind, &video).await;
            });
        }
    }
    pub fn prepare_recognizer(&self) {
        let (enabled, released, ready) = {
            let state = lock_state(&self.inner);
            (
                state.enabled,
                state.released,
                self.inner
                    .recognizers
                    .as_ref()
                    .is_some_and(|source| source.is_model_ready()),
            )
        };
        if enabled && !released && !self.audio_is_foreign() && ready {
            self.ensure_recognizer();
        }
    }
    pub fn start_session(&self, key: &str, dialogue: Vec<Cue>) {
        self.prepare_recognizer();
        let (request, handed_over) = {
            let mut state = lock_state(&self.inner);
            state.session_request += 1;
            state.session = None;
            let handed_over = state.handover.take().filter(|handover| handover.key == key);
            state.model = None;
            state.estimated = false;
            (state.session_request, handed_over)
        };
        self.stop_pool();
        let engine = self.clone();
        let inner = engine.inner.clone();
        let key = key.to_string();
        self.inner.runtime.spawn(async move {
            let _serial = tokio::select! {
                _ = inner.cancel.cancelled() => return,
                guard = inner.serial.lock() => guard,
            };
            if inner.cancel.is_cancelled() {
                return;
            }
            {
                let state = lock_state(&inner);
                if state.session_request != request || state.released {
                    return;
                }
            }
            let track = SubtitleSpeechTrack::from_cues(&dialogue);
            if track.size() < MIN_TRACK_CUES {
                (inner.log)(&format!(
                    "subtitle {key} has only {} dialogue cues; audio sync skipped",
                    track.size()
                ));
                engine.notify(AudioSyncStatus::Failed);
                return;
            }
            let started = Arc::new(Session {
                key: key.clone(),
                tracker: Mutex::new(AudioSyncTracker::new(track.clone())),
                track,
                dialogue,
                maintained_by_recognition: AtomicBool::new(false),
            });
            let enabled = {
                let mut state = lock_state(&inner);
                state.session = Some(started.clone());
                (inner.log)(&format!(
                    "sync session started for {key} with {} dialogue cues",
                    started.track.size()
                ));
                state.enabled
            };
            if !enabled {
                return;
            }
            if let Some(handed_over) = handed_over {
                engine.adopt_handover(&started, handed_over);
                return;
            }
            engine.notify(AudioSyncStatus::Listening);
            engine.start_recognition(&started);
            engine.start_pool(&started);
        });
    }
    pub fn stop_session(&self) {
        {
            let mut state = lock_state(&self.inner);
            state.session_request += 1;
            state.session = None;
            state.model = None;
        }
        self.stop_pool();
        self.inner.asr.stop_session();
    }
    pub fn on_playback_position(&self, position_ms: i64, duration_ms: i64) {
        let (refresh, should_check) = {
            let mut state = lock_state(&self.inner);
            state.playback_position_ms = position_ms.max(0);
            if duration_ms > 0 {
                state.media_duration_ms = duration_ms;
                if let Some(pool) = state.pool.as_ref() {
                    pool.set_media_duration_ms(duration_ms);
                }
            }
            self.inner.asr.on_playhead(state.playback_position_ms);
            let now = monotonic_ms();
            let refresh = now - state.last_recognizer_refresh_at_ms >= RECOGNIZER_REFRESH_MS;
            if refresh {
                state.last_recognizer_refresh_at_ms = now;
            }
            let foreign = is_foreign_language(state.audio_language.as_deref());
            let should_check = refresh
                && state.session.is_some()
                && state.enabled
                && !state.released
                && state.recognizer.is_none()
                && {
                    let model = SubtitleSyncStatus::speech_model();
                    model.supported && model.downloaded
                }
                && !foreign;
            (refresh, should_check)
        };
        let _ = refresh;
        self.schedule_alignment();
        self.maybe_sample_spots();
        if should_check {
            self.ensure_recognizer();
        }
    }
    #[allow(clippy::collapsible_if)]
    pub fn release(&self) {
        let had = {
            let mut state = lock_state(&self.inner);
            state.released = true;
            state.session = None;
            state.model = None;
            state.recognizer.take().is_some()
        };
        self.inner.cancel.cancel();
        self.stop_pool();
        self.inner.asr.release();
        if had && let Some(recognizers) = self.inner.recognizers.as_ref() {
            recognizers.release();
        }
    }
    fn audio_is_foreign(&self) -> bool {
        let language = lock_state(&self.inner)
            .audio_language
            .clone()
            .map(|value| value.trim().to_ascii_lowercase());
        is_foreign_language(language.as_deref())
    }
    fn update_listening(&self) {
        let state = lock_state(&self.inner);
        let listening = !state.recognizer_unavailable && !state.no_usable_reference;
        let foreign = is_foreign_language(state.audio_language.as_deref());
        drop(state);
        self.inner.asr.set_listening(listening && !foreign);
    }
    fn ensure_recognizer(&self) {
        let Some(source) = self.inner.recognizers.as_ref() else {
            return;
        };
        let source = Arc::clone(source);
        {
            let mut state = lock_state(&self.inner);
            if state.recognizer.is_some() || state.released || state.recognizer_failed {
                return;
            }
            if state.recognizer_loading {
                return;
            }
            state.recognizer_loading = true;
        }
        let engine = self.clone();
        let inner = engine.inner.clone();
        self.inner.runtime.spawn(async move {
            let source_for_task = Arc::clone(&source);
            let inner_for_task = inner.clone();
            let engine_for_task = engine.clone();
            let task = tokio::task::spawn_blocking(move || {
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let source = &source_for_task;
                    {
                        let state = lock_state(&inner_for_task);
                        if state.released || !state.enabled {
                            return;
                        }
                    }
                    lock_state(&inner_for_task).recognizer_unavailable = false;
                    engine_for_task.update_listening();
                    if !source.is_model_ready() {
                        (inner_for_task.log)("speech model unavailable; using speech detection only");
                        lock_state(&inner_for_task).recognizer_unavailable = true;
                        engine_for_task.update_listening();
                        return;
                    }
                    let loaded = match source.acquire() {
                        Ok(Some(loaded)) => loaded,
                        Ok(None) => {
                            (inner_for_task.log)("speech recognizer unavailable");
                            {
                                let mut state = lock_state(&inner_for_task);
                                state.recognizer_failed = true;
                                state.recognizer_unavailable = true;
                            }
                            engine_for_task.update_listening();
                            return;
                        }
                        Err(message) => {
                            (inner_for_task.log)(&format!("speech recognizer unavailable: {message}"));
                            {
                                let mut state = lock_state(&inner_for_task);
                                state.recognizer_failed = true;
                                state.recognizer_unavailable = true;
                            }
                            engine_for_task.update_listening();
                            return;
                        }
                    };
                    {
                        let state = lock_state(&inner_for_task);
                        if state.released || !state.enabled {
                            source.release();
                            return;
                        }
                    }
                    lock_state(&inner_for_task).recognizer = Some(loaded.clone());
                    engine_for_task.inner.asr.set_recognizer(Some(loaded));
                    (inner_for_task.log)("speech recognizer ready");
                }))
            });
            tokio::select! {
                _ = inner.cancel.cancelled() => {
                    lock_state(&inner).recognizer_loading = false;
                }
                outcome = task => {
                    let panicked = match outcome {
                        Ok(Ok(())) => false,
                        Ok(Err(_)) | Err(_) => true,
                    };
                    if panicked {
                        (inner.log)("speech recognizer unavailable");
                        let mut state = lock_state(&inner);
                        state.recognizer_failed = true;
                        state.recognizer_unavailable = true;
                        state.recognizer_loading = false;
                        drop(state);
                        engine.update_listening();
                    } else {
                        lock_state(&inner).recognizer_loading = false;
                    }
                }
            }
        });
    }
    fn start_recognition(&self, current: &Arc<Session>) {
        {
            let mut state = lock_state(&self.inner);
            state.no_usable_reference = false;
        }
        self.update_listening();
        if !self.audio_is_foreign() {
            self.ensure_recognizer();
        }
        let (english_candidate, candidates, fallback_state) = {
            let state = lock_state(&self.inner);
            (
                state
                    .candidates
                    .iter()
                    .find(|candidate| candidate.url == current.key)
                    .is_some_and(|candidate| is_english(Some(&candidate.language))),
                state.candidates.clone(),
                state.fallback_state,
            )
        };
        let english = english_candidate || looks_english(&current.dialogue);
        if english {
            self.inner.asr.start_session(
                current.track.clone(),
                vec![ReferenceSubtitle::new(&current.key, &current.dialogue, None)],
            );
            return;
        }
        self.inner.asr.start_session(current.track.clone(), Vec::new());
        let refs: Vec<AudioSyncReference> = english_candidates(&candidates, &[])
            .into_iter()
            .take(MAX_REFERENCES)
            .collect();
        if refs.is_empty() {
            if fallback_state == FallbackState::Loading {
                self.inner.asr.expect_references(REFERENCE_WAIT_MS);
                let current = current.clone();
                let engine = self.clone();
                let inner = engine.inner.clone();
                lock_state(&self.inner).fallback_listeners.push(Arc::new(move || {
                    let same = lock_state(&inner)
                        .session
                        .as_ref()
                        .is_some_and(|session| Arc::ptr_eq(session, &current));
                    if same {
                        engine.bridge_references(&current);
                    }
                }));
                return;
            }
            self.log("no English reference subtitle available; recognition idle");
            lock_state(&self.inner).no_usable_reference = true;
            self.update_listening();
            return;
        }
        self.bridge_references(current);
    }
    fn bridge_references(&self, current: &Arc<Session>) {
        let (candidates, fallback) = {
            let state = lock_state(&self.inner);
            (state.candidates.clone(), state.fallback_candidates.clone())
        };
        let references: Vec<AudioSyncReference> = english_candidates(&candidates, &fallback)
            .into_iter()
            .take(MAX_REFERENCES)
            .collect();
        if references.is_empty() {
            self.inner.asr.expect_references(0);
            lock_state(&self.inner).no_usable_reference = true;
            self.update_listening();
            return;
        }
        let matched = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let finished = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        self.inner.asr.expect_references(REFERENCE_WAIT_MS);
        let total = references.len();
        for candidate in references {
            let current = current.clone();
            let engine = self.clone();
            let candidate_url = candidate.url.clone();
            let inner = engine.inner.clone();
            let matched = matched.clone();
            let finished = finished.clone();
            let callback: ReferenceCallback = Arc::new(move |dialogue| {
                {
                    let state = lock_state(&inner);
                    if !state
                        .session
                        .as_ref()
                        .is_some_and(|session| Arc::ptr_eq(session, &current))
                    {
                        return;
                    }
                }
                let bridge =
                    SubtitleBridge::align(&current.track, &SubtitleSpeechTrack::from_cues(&dialogue));
                (inner.log)(&format!("reference {}: bridge={:?}", candidate_url, bridge));
                if !dialogue.is_empty() {
                    let pool = lock_state(&inner).pool.clone();
                    if let Some(pool) = pool {
                        pool.add_reference(&candidate_url, &dialogue);
                        lock_state(&inner).pool_version += 1;
                    }
                }
                if let Some(bridge) = bridge {
                    matched.fetch_add(1, Ordering::Relaxed);
                    inner
                        .asr
                        .add_reference(ReferenceSubtitle::new(&candidate_url, &dialogue, Some(bridge)));
                    let mut state = lock_state(&inner);
                    if state.no_usable_reference {
                        state.no_usable_reference = false;
                        drop(state);
                        engine.update_listening();
                    }
                }
                if finished.fetch_add(1, Ordering::Relaxed) + 1 == total
                    && matched.load(Ordering::Relaxed) == 0
                {
                    engine.inner.asr.expect_references(0);
                    lock_state(&inner).no_usable_reference = true;
                    engine.update_listening();
                }
            });
            self.fetch_reference(candidate, Some(callback));
        }
    }
    fn prefetch_references(&self) {
        if !self
            .inner
            .recognizers
            .as_ref()
            .is_some_and(|source| source.is_model_ready())
        {
            return;
        }
        let (candidates, fallback) = {
            let state = lock_state(&self.inner);
            (state.candidates.clone(), state.fallback_candidates.clone())
        };
        for candidate in english_candidates(&candidates, &fallback)
            .into_iter()
            .take(MAX_REFERENCES)
        {
            self.fetch_reference(candidate, None);
        }
    }
    fn fetch_reference(&self, candidate: AudioSyncReference, on_ready: Option<ReferenceCallback>) {
        let ready = {
            let mut cache = self.inner.refs.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(dialogue) = cache.parsed.get(&candidate.url).cloned() {
                Some(dialogue)
            } else if let Some(waiting) = cache.pending.get_mut(&candidate.url) {
                if let Some(callback) = on_ready.clone() {
                    waiting.push(callback);
                }
                return;
            } else {
                let mut list = Vec::new();
                if let Some(callback) = on_ready.clone() {
                    list.push(callback);
                }
                cache.pending.insert(candidate.url.clone(), list);
                None
            }
        };
        if let Some(dialogue) = ready {
            if let Some(callback) = on_ready {
                callback(dialogue);
            }
            return;
        }
        let engine = self.clone();
        let inner = engine.inner.clone();
        self.inner.runtime.spawn(async move {
            let Some(dialogue) = engine.download_dialogue(&candidate).await else {
                return;
            };
            let listeners = {
                let mut cache = inner.refs.lock().unwrap_or_else(|e| e.into_inner());
                cache.parsed.insert(candidate.url.clone(), dialogue.clone());
                cache.pending.remove(&candidate.url).unwrap_or_default()
            };
            for listener in listeners {
                let dialogue = dialogue.clone();
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| listener(dialogue)));
            }
        });
    }
    async fn download_dialogue(&self, candidate: &AudioSyncReference) -> Option<Vec<Cue>> {
        let mut attempt = 0;
        loop {
            if self.inner.cancel.is_cancelled() {
                return None;
            }
            let future = (self.inner.download_subtitle)(candidate.clone());
            let result = tokio::select! {
                _ = self.inner.cancel.cancelled() => return None,
                result = future => result,
            };
            match result {
                Ok(body) => return Some(dialogue_of(&body, &candidate.url)),
                Err(message) => {
                    let throttled = message.contains("429");
                    if !throttled || attempt >= DOWNLOAD_RETRIES || self.inner.cancel.is_cancelled() {
                        (self.inner.log)(&format!(
                            "reference download failed for {}: {}",
                            candidate.url, message
                        ));
                        return Some(Vec::new());
                    }
                    attempt += 1;
                    tokio::select! {
                        _ = self.inner.cancel.cancelled() => return None,
                        _ = tokio::time::sleep(Duration::from_millis(
                            DOWNLOAD_RETRY_DELAY_MS * attempt as u64,
                        )) => {}
                    }
                }
            }
        }
    }
    #[allow(clippy::collapsible_if)]
    async fn load_fallback_candidates(&self, key: &str, content_type: &str, video_id: &str) {
        lock_state(&self.inner).fallback_state = FallbackState::Loading;
        let canonical = if content_type.eq_ignore_ascii_case("tv") {
            "series"
        } else {
            &content_type.to_ascii_lowercase()
        };
        let url = format!("{FALLBACK_SUBTITLES_BASE_URL}/subtitles/{canonical}/{video_id}.json");
        let future = (self.inner.download_subtitle)(AudioSyncReference {
            url: url.clone(),
            language: String::new(),
            headers: Vec::new(),
        });
        let response = tokio::select! {
            _ = self.inner.cancel.cancelled() => return,
            response = future => response,
        };
        let found = match response {
            Ok(body) => match serde_json::from_str::<serde_json::Value>(&body) {
                Ok(value) => {
                    let mut result = Vec::new();
                    if let Some(array) = value.get("subtitles").and_then(|v| v.as_array()) {
                        for item in array {
                            let Some(subtitle_url) = item
                                .get("url")
                                .and_then(|v| v.as_str())
                                .filter(|v| !v.trim().is_empty())
                            else {
                                continue;
                            };
                            let language = item
                                .get("lang")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string();
                            if !is_english(Some(&language)) {
                                continue;
                            }
                            result.push(AudioSyncReference {
                                url: subtitle_url.to_string(),
                                language,
                                headers: Vec::new(),
                            });
                            if result.len() >= MAX_FALLBACK_REFERENCES {
                                break;
                            }
                        }
                    }
                    result
                }
                Err(error) => {
                    (self.inner.log)(&format!(
                        "English reference lookup failed for {video_id}: {error}"
                    ));
                    return;
                }
            },
            Err(message) => {
                (self.inner.log)(&format!(
                    "English reference lookup failed for {video_id}: {message}"
                ));
                return;
            }
        };
        let same_key = lock_state(&self.inner)
            .content_key
            .as_deref()
            .is_some_and(|current| current == key);
        if !same_key {
            return;
        }
        (self.inner.log)(&format!(
            "English reference lookup for {video_id} found {}",
            found.len()
        ));
        let (current, listeners) = {
            let mut state = lock_state(&self.inner);
            state.fallback_candidates = found;
            state.fallback_state = FallbackState::Done;
            let listeners = std::mem::take(&mut state.fallback_listeners);
            let current = state
                .session
                .clone()
                .filter(|_| state.model.is_none() || state.estimated);
            (current, listeners)
        };
        self.prefetch_references();
        if let Some(current) = current {
            self.start_pool(&current);
        }
        for listener in listeners {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| listener()));
        }
    }
    fn start_pool(&self, current: &Arc<Session>) {
        let (enabled, released, same_session, switched) = {
            let state = lock_state(&self.inner);
            (
                state.enabled,
                state.released,
                state
                    .session
                    .as_ref()
                    .is_some_and(|session| Arc::ptr_eq(session, current)),
                state.switched_away.contains(&current.key),
            )
        };
        if !enabled || released || !same_session || switched {
            return;
        }
        let candidates = lock_state(&self.inner).candidates.clone();
        let Some(language) = candidates
            .iter()
            .find(|candidate| candidate.url == current.key)
            .and_then(|candidate| {
                crate::audiosync::pool::SubtitleCandidatePool::language_key(Some(&candidate.language))
            })
        else {
            return;
        };
        let mut seen = HashSet::new();
        let alternatives: Vec<AudioSyncReference> = candidates
            .iter()
            .filter(|candidate| {
                candidate.url != current.key
                    && crate::audiosync::pool::SubtitleCandidatePool::language_key(Some(&candidate.language))
                        .as_deref()
                        == Some(language.as_str())
                    && seen.insert(candidate.url.clone())
            })
            .take(MAX_ALTERNATIVES)
            .cloned()
            .collect();
        if alternatives.is_empty() {
            return;
        }
        let (active, created) = {
            let mut state = lock_state(&self.inner);
            let same_pool_session = state
                .pool_session
                .as_ref()
                .is_some_and(|session| Arc::ptr_eq(session, current));
            let mut created = false;
            if !same_pool_session {
                state.pool_candidates_requested.clear();
                state.pool_references_requested.clear();
                state.pool_session = Some(current.clone());
                let engine = self.clone();
                let inner = engine.inner.clone();
                let pool = Arc::new(SubtitleCandidatePool::with_log(
                    current.track.clone(),
                    move |line| (inner.log)(line),
                ));
                pool.set_media_duration_ms(state.media_duration_ms);
                state.pool = Some(pool);
                created = true;
                (self.inner.log)(&format!(
                    "testing {} other {} subtitles against the audio",
                    alternatives.len(),
                    language
                ));
            }
            (state.pool.clone(), created)
        };
        let _ = created;
        let Some(active) = active else {
            return;
        };
        for alternative in alternatives {
            let should_fetch = self
                .inner
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .pool_candidates_requested
                .insert(alternative.url.clone());
            if !should_fetch {
                continue;
            }
            let engine = self.clone();
            let inner = engine.inner.clone();
            let pool = active.clone();
            let alternative_url = alternative.url.clone();
            let callback: ReferenceCallback = Arc::new(move |dialogue| {
                let is_same_pool = {
                    let state = lock_state(&inner);
                    state
                        .pool
                        .as_ref()
                        .is_some_and(|current_pool| Arc::ptr_eq(current_pool, &pool))
                };
                if is_same_pool && pool.add_candidate(&alternative_url, &dialogue) {
                    lock_state(&inner).pool_version += 1;
                }
            });
            self.fetch_reference(alternative, Some(callback));
        }
        let ready = self
            .inner
            .recognizers
            .as_ref()
            .is_some_and(|source| source.is_model_ready());
        if !ready {
            return;
        }
        let (candidates, fallback) = {
            let state = lock_state(&self.inner);
            (state.candidates.clone(), state.fallback_candidates.clone())
        };
        for reference in english_candidates(&candidates, &fallback)
            .into_iter()
            .take(MAX_REFERENCES)
        {
            if reference.url == current.key {
                continue;
            }
            let should_fetch = self
                .inner
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .pool_references_requested
                .insert(reference.url.clone());
            if !should_fetch {
                continue;
            }
            let engine = self.clone();
            let inner = engine.inner.clone();
            let pool = active.clone();
            let url = reference.url.clone();
            let callback: ReferenceCallback = Arc::new(move |dialogue| {
                let is_same_pool = {
                    let state = lock_state(&inner);
                    state
                        .pool
                        .as_ref()
                        .is_some_and(|current_pool| Arc::ptr_eq(current_pool, &pool))
                };
                if is_same_pool && !dialogue.is_empty() {
                    pool.add_reference(&url, &dialogue);
                    lock_state(&inner).pool_version += 1;
                }
            });
            self.fetch_reference(reference, Some(callback));
        }
    }
    fn stop_pool(&self) {
        let mut state = lock_state(&self.inner);
        state.pool = None;
        state.pool_session = None;
        state.pool_candidates_requested.clear();
        state.pool_references_requested.clear();
    }
    fn update_pool(&self, current: &Arc<Session>) {
        let pool = lock_state(&self.inner).pool.clone();
        let Some(pool) = pool else {
            return;
        };
        let (same, blocked) = {
            let state = lock_state(&self.inner);
            (
                state
                    .session
                    .as_ref()
                    .is_some_and(|session| Arc::ptr_eq(session, current)),
                state.model.is_some() && !state.estimated,
            )
        };
        if !same || blocked {
            return;
        }
        let words = self.inner.asr.heard_words();
        let Some(winner) = pool.update(&self.inner.timeline, Some(&words), monotonic_ms()) else {
            return;
        };
        let (same, enabled, released) = {
            let state = lock_state(&self.inner);
            (
                state
                    .session
                    .as_ref()
                    .is_some_and(|session| Arc::ptr_eq(session, current)),
                state.enabled,
                state.released,
            )
        };
        if !same || !enabled || released {
            return;
        }
        if winner.chosen {
            self.stop_pool();
            current.tracker.lock().unwrap().adopt(winner.model.clone());
            let (offset, position) = {
                let mut state = lock_state(&self.inner);
                state.model = Some(winner.model.clone());
                state.estimated = false;
                (state.playback_position_ms, state.playback_position_ms)
            };
            let offset_ms = winner.model.delay_us_at(position * 1_000) / 1_000;
            let rate_corrected = winner
                .model
                .segments
                .first()
                .is_some_and(|segment| segment.scale != 1.0);
            (self.inner.log)(&format!(
                "LOCK of the chosen subtitle via {}: {:?}",
                winner.method, winner.model
            ));
            let _ = offset;
            self.notify(AudioSyncStatus::Synced {
                offset_ms,
                rate_corrected,
            });
            return;
        }
        (self.inner.log)(&format!(
            "SWITCHING subtitle {} -> {} via {}: {:?}",
            current.key, winner.key, winner.method, winner.model
        ));
        lock_state(&self.inner).switched_away.insert(current.key.clone());
        self.stop_pool();
        lock_state(&self.inner).handover = Some(Handover {
            key: winner.key.clone(),
            model: winner.model,
            method: winner.method,
        });
        (self.inner.request_switch)(&winner.key);
    }
    fn adopt_handover(&self, current: &Arc<Session>, handover: Handover) {
        current.tracker.lock().unwrap().adopt(handover.model.clone());
        let (position, rate_corrected) = {
            let mut state = lock_state(&self.inner);
            state.model = Some(handover.model.clone());
            state.estimated = false;
            (
                state.playback_position_ms,
                handover
                    .model
                    .segments
                    .first()
                    .is_some_and(|segment| segment.scale != 1.0),
            )
        };
        (self.inner.log)(&format!(
            "adopted mapping of switched-to subtitle {}: {:?}",
            current.key, handover.model
        ));
        let _ = handover.method;
        self.notify(AudioSyncStatus::Synced {
            offset_ms: handover.model.delay_us_at(position * 1_000) / 1_000,
            rate_corrected,
        });
    }
    fn schedule_alignment(&self) {
        let due = {
            let mut state = lock_state(&self.inner);
            let Some(current) = state.session.clone() else {
                return;
            };
            if !state.enabled || state.released {
                return;
            }
            let now = monotonic_ms();
            let version = self.inner.timeline.version();
            let word_count = self.inner.asr.heard_words().len();
            let current_pool_version = state.pool_version;
            let pool_pending = state
                .pool
                .as_ref()
                .is_some_and(|pool| pool.has_pending_work(version, word_count));
            let interval = if current.tracker.lock().unwrap().model.is_none() {
                SEARCH_INTERVAL_MS
            } else {
                ALIGN_INTERVAL_MS
            };
            let timeline_due = state
                .last_aligned_session
                .as_ref()
                .is_none_or(|session| !Arc::ptr_eq(session, &current))
                || (version != state.last_align_version && now - state.last_align_at_ms >= interval);
            let pool_due = pool_pending
                && ((current_pool_version != state.last_pool_version
                    && now - state.last_align_at_ms >= SEARCH_INTERVAL_MS)
                    || now - state.last_align_at_ms >= ALIGN_INTERVAL_MS);
            if !timeline_due && !pool_due {
                return;
            }
            if state.align_running {
                return;
            }
            state.align_running = true;
            state.last_aligned_session = Some(current.clone());
            if timeline_due {
                state.last_align_version = version;
            }
            state.last_pool_version = current_pool_version;
            state.last_align_at_ms = now;
            Some((current, state.playback_position_ms, timeline_due))
        };
        let Some((current, position, run_tracker)) = due else {
            return;
        };
        let engine = self.clone();
        let inner = engine.inner.clone();
        self.inner.runtime.spawn(async move {
            let _serial = tokio::select! {
                _ = inner.cancel.cancelled() => {
                    lock_state(&inner).align_running = false;
                    return;
                }
                guard = inner.serial.lock() => guard,
            };
            if inner.cancel.is_cancelled() {
                lock_state(&inner).align_running = false;
                return;
            }
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                engine.align(&current, position, run_tracker);
            }));
            if result.is_err() {
                (inner.log)("alignment failed");
            }
            lock_state(&inner).align_running = false;
        });
    }
    fn align(&self, current: &Arc<Session>, position_ms: i64, run_tracker: bool) {
        if run_tracker && !current.maintained_by_recognition.load(Ordering::Relaxed) {
            let outcome = current
                .tracker
                .lock()
                .unwrap()
                .update(&self.inner.timeline, position_ms);
            let same = lock_state(&self.inner)
                .session
                .as_ref()
                .is_some_and(|session| Arc::ptr_eq(session, current));
            if !same {
                return;
            }
            match outcome {
                Outcome::Provisional(model, _) => {
                    let first = lock_state(&self.inner).model.is_none();
                    {
                        let mut state = lock_state(&self.inner);
                        state.model = Some(model.clone());
                        state.estimated = true;
                    }
                    (self.inner.log)(&format!("provisional {:?}", model));
                    if first {
                        self.notify(AudioSyncStatus::Estimated {
                            offset_ms: model.delay_us_at(position_ms * 1_000) / 1_000,
                        });
                    }
                }
                Outcome::Retracted(_) => {
                    {
                        let mut state = lock_state(&self.inner);
                        state.model = None;
                        state.estimated = false;
                    }
                    (self.inner.log)("early estimate withdrawn");
                    self.notify(AudioSyncStatus::Withdrawn);
                }
                Outcome::Locked(model, estimate) => {
                    self.stop_pool();
                    {
                        let mut state = lock_state(&self.inner);
                        state.model = Some(model.clone());
                        state.estimated = false;
                    }
                    (self.inner.log)(&format!("LOCKED {:?}", model));
                    self.notify(AudioSyncStatus::Synced {
                        offset_ms: model.delay_us_at(position_ms * 1_000) / 1_000,
                        rate_corrected: estimate.scale != 1.0,
                    });
                }
                Outcome::Refined(model, _) => {
                    lock_state(&self.inner).model = Some(model.clone());
                    (self.inner.log)(&format!("refined {:?}", model));
                }
                Outcome::Jumped(model, _) => {
                    lock_state(&self.inner).model = Some(model.clone());
                    (self.inner.log)(&format!("jump detected {:?}", model));
                    self.notify(AudioSyncStatus::Adjusted {
                        offset_ms: model.delay_us_at(position_ms * 1_000) / 1_000,
                    });
                }
                _ => {}
            }
        }
        let same = lock_state(&self.inner)
            .session
            .as_ref()
            .is_some_and(|session| Arc::ptr_eq(session, current));
        if !same {
            return;
        }
        let (model_none, estimated) = {
            let state = lock_state(&self.inner);
            (state.model.is_none(), state.estimated)
        };
        if model_none || estimated {
            self.update_pool(current);
        }
    }
    fn on_asr_lock(&self, result: AsrLock) {
        let Some(current) = lock_state(&self.inner).session.clone() else {
            return;
        };
        let (enabled, released, block) = {
            let state = lock_state(&self.inner);
            (
                state.enabled,
                state.released,
                !result.is_final && state.model.is_some() && !state.estimated,
            )
        };
        if !enabled || released || block {
            return;
        }
        let adopted = SubtitleSyncModel::new(result.segments.clone());
        let (previous, was_final, position) = {
            let state = lock_state(&self.inner);
            (
                state.model.clone(),
                current.maintained_by_recognition.load(Ordering::Relaxed),
                state.playback_position_ms,
            )
        };
        current.tracker.lock().unwrap().adopt(adopted.clone());
        if result.is_final {
            self.stop_pool();
            current.maintained_by_recognition.store(true, Ordering::Relaxed);
        }
        lock_state(&self.inner).model = Some(adopted.clone());
        lock_state(&self.inner).estimated = !result.is_final;
        let offset_ms = adopted.delay_us_at(position * 1_000) / 1_000;
        (self.inner.log)(&format!(
            "RECOGNITION LOCK {:?} via {} final={}",
            adopted, result.reference_key, result.is_final
        ));
        let previous_offset = previous
            .as_ref()
            .map(|model| model.delay_us_at(position * 1_000) / 1_000);
        let moved = previous_offset.is_none_or(|offset| (offset - offset_ms).abs() >= NOTIFY_CHANGE_MS);
        if result.is_final && was_final {
            if moved {
                self.notify(AudioSyncStatus::Adjusted { offset_ms });
            }
        } else if result.is_final {
            self.notify(AudioSyncStatus::Synced {
                offset_ms,
                rate_corrected: result.scale != 1.0,
            });
        } else if moved {
            self.notify(AudioSyncStatus::Estimated { offset_ms });
        }
    }
    fn maybe_sample_spots(&self) {
        let (url, current) = {
            let mut state = lock_state(&self.inner);
            if state.spot_sampling_started {
                return;
            }
            let Some(url) = state.source_url.clone() else {
                return;
            };
            let Some(current) = state.session.clone() else {
                return;
            };
            if !state.enabled
                || state.released
                || (state.model.is_some() && !state.estimated)
                || state.media_duration_ms < MIN_SAMPLED_FILM_MS
            {
                return;
            }
            state.spot_sampling_started = true;
            let reason = state.spot_unavailable_reason.clone();
            if let Some(reason) = reason {
                (self.inner.log)(&format!("audio sampling skipped: {reason}"));
                return;
            }
            if state.sampling_mode == AudioSamplingMode::Off {
                (self.inner.log)("audio sampling across the film is off");
                state.spot_declined = true;
                return;
            }
            (url, current)
        };
        let headers = lock_state(&self.inner).source_headers.clone();
        let engine = self.clone();
        self.inner.runtime.spawn(async move {
            engine.sample_spots(&url, &headers, &current).await;
        });
    }
    async fn sample_spots(&self, url: &str, headers: &[(String, String)], current: &Arc<Session>) {
        let (sampling_mode, spot_bytes_used, audio_language, media_duration, playback, released, enabled) = {
            let state = lock_state(&self.inner);
            (
                state.sampling_mode,
                state.spot_bytes_used,
                state.audio_language.clone(),
                state.media_duration_ms,
                state.playback_position_ms,
                state.released,
                state.enabled,
            )
        };
        if released || !enabled || self.inner.cancel.is_cancelled() {
            return;
        }
        let high = sampling_mode == AudioSamplingMode::High && self.inner.reader.is_unmetered();
        let spot_count = if high { SPOT_COUNT } else { LOW_SPOT_COUNT };
        let target_bytes = (if high { TARGET_SPOT_BYTES } else { LOW_SPOT_BYTES }) - spot_bytes_used;
        let max_bytes = (if high { MAX_SPOT_BYTES } else { LOW_SPOT_BYTES }) - spot_bytes_used;
        if target_bytes < MIN_RESUMED_SPOT_BYTES {
            self.log("audio sampling budget for this stream is spent");
            return;
        }
        let reference_tracks = {
            let (candidates, fallback) = {
                let state = lock_state(&self.inner);
                (state.candidates.clone(), state.fallback_candidates.clone())
            };
            let cache = self.inner.refs.lock().unwrap_or_else(|e| e.into_inner());
            english_candidates(&candidates, &fallback)
                .into_iter()
                .filter_map(|candidate| {
                    cache
                        .parsed
                        .get(&candidate.url)
                        .filter(|cues| !cues.is_empty())
                        .cloned()
                })
                .map(|cues| SubtitleSpeechTrack::from_cues(&cues))
                .collect::<Vec<_>>()
        };
        let mut tracks = vec![current.track.clone()];
        tracks.extend(reference_tracks);
        let from_frame = frame_for_time_us(playback * 1_000).max(0) as usize;
        let covered_ms = self
            .inner
            .timeline
            .segments(from_frame, None, DEFAULT_JOIN_GAP_FRAMES, None)
            .first()
            .map(|segment| segment.to_frame() as i64 * 32)
            .unwrap_or(0);
        let not_before_ms = if playback < RESUME_THRESHOLD_MS {
            covered_ms + SPOT_MS
        } else {
            0
        };
        let spots: Vec<i64> =
            DialogueSpotPlanner::plan(&tracks, media_duration, spot_count, SPOT_MS, not_before_ms)
                .into_iter()
                .filter(|spot_ms| {
                    let from = frame_for_time_us(spot_ms * 1_000).max(0) as usize;
                    let to = frame_for_time_us((spot_ms + SPOT_MS) * 1_000).max(0) as usize;
                    let known = self.inner.timeline.known_frames_in(from, to) as i64;
                    known * 2 < (to as i64 - from as i64)
                })
                .collect();
        if spots.is_empty() {
            self.log("audio sampling skipped: no suitable dialogue spots");
            return;
        }
        let planned = spots.len();
        self.log(&format!(
            "sampling audio at {:?}s",
            spots.iter().map(|spot| spot / 1_000).collect::<Vec<_>>()
        ));
        let request = AudioSyncSpotRequest {
            url: url.to_string(),
            headers: headers.to_vec(),
            spots_ms: spots,
            spot_ms: SPOT_MS,
            target_bytes,
            max_bytes,
            min_spot_ms: MIN_SPOT_AUDIO_MS,
            audio_language,
        };
        struct Sink {
            inner: Arc<Inner>,
            url: String,
            analyzer: Arc<Mutex<SpeechAnalyzer>>,
            segmenter: Arc<SpeechSegmenter>,
        }
        impl AudioSyncSpotSink for Sink {
            fn is_cancelled(&self) -> bool {
                if self.inner.cancel.is_cancelled() {
                    return true;
                }
                let state = lock_state(&self.inner);
                state.released
                    || !state.enabled
                    || state.source_url.as_deref() != Some(self.url.as_str())
                    || state.session.is_none()
                    || (state.model.is_some() && !state.estimated)
            }
            fn on_pcm(&self, samples: &[f32], count: usize, sample_rate: i32, time_us: i64) {
                self.analyzer
                    .lock()
                    .unwrap()
                    .accept(samples, count, sample_rate, time_us);
            }
            fn on_spot_end(&self) {
                self.segmenter.flush();
            }
        }
        let reader = self.inner.reader.clone();
        let inner = self.inner.clone();
        let url_owned = url.to_string();
        let task = tokio::task::spawn_blocking(move || {
            let analyzer = Arc::new(Mutex::new(SpeechAnalyzer::new(inner.timeline.clone())));
            let asr = inner.asr.clone();
            let segmenter = Arc::new(SpeechSegmenter::new(move |start_frame, samples| {
                asr.offer_segment(start_frame, samples.to_vec(), true);
            }));
            analyzer
                .lock()
                .unwrap()
                .set_chunk_listener(Some(segmenter.clone() as Arc<dyn ChunkListener>));
            let sink = Sink {
                inner: inner.clone(),
                url: url_owned,
                analyzer,
                segmenter: segmenter.clone(),
            };
            let result = reader.read(&request, &sink);
            segmenter.flush();
            result
        });
        let result = tokio::select! {
            _ = self.inner.cancel.cancelled() => {
                return;
            }
            result = task => result,
        };
        let mut sampled = 0i32;
        match result {
            Ok(spot_result) => {
                sampled = spot_result.sampled;
                if !self.inner.cancel.is_cancelled() {
                    lock_state(&self.inner).spot_bytes_used += spot_result.bytes;
                    self.log(&format!(
                        "sampled {} spots, {} MB, failure={:?}",
                        spot_result.sampled,
                        spot_result.bytes / 1_000_000,
                        spot_result.failure
                    ));
                }
            }
            Err(_) => {
                self.log("audio sampling failed");
            }
        }
        let (state_session_same, state_source_same, state_released, state_enabled, state_model_active) = {
            let state = lock_state(&self.inner);
            (
                state
                    .session
                    .as_ref()
                    .is_some_and(|session| Arc::ptr_eq(session, current)),
                state.source_url.as_deref() == Some(url),
                state.released,
                state.enabled,
                state.model.is_some() && !state.estimated,
            )
        };
        let cut_short = sampled < planned as i32
            && !state_session_same
            && state_source_same
            && !state_released
            && state_enabled
            && !state_model_active;
        if cut_short {
            let mut state = lock_state(&self.inner);
            state.spot_restarts += 1;
            if state.spot_restarts <= MAX_SPOT_RESTARTS {
                state.spot_sampling_started = false;
            }
        }
    }
    fn notify(&self, status: AudioSyncStatus) {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            (self.inner.on_status)(status);
        }));
    }
    fn log(&self, message: &str) {
        (self.inner.log)(message);
    }
}

fn is_english(language: Option<&str>) -> bool {
    let Some(language) = language else {
        return false;
    };
    let value = language.trim().to_ascii_lowercase();
    value == "en"
        || value == "eng"
        || value.starts_with("en-")
        || value.starts_with("en_")
        || value.contains("english")
}
fn is_foreign_language(language: Option<&str>) -> bool {
    let Some(language) = language else {
        return false;
    };
    let value = language.trim().to_ascii_lowercase();
    if value.is_empty() || UNKNOWN_LANGUAGES.contains(&value.as_str()) {
        return false;
    }
    !is_english(Some(&value))
}
fn language_key(language: Option<&str>) -> Option<String> {
    let value = language?.trim().to_ascii_lowercase();
    if value.is_empty() || UNKNOWN_LANGUAGES.contains(&value.as_str()) {
        return None;
    }
    Some(value.split(['-', '_']).next().unwrap_or("").to_string())
}
fn english_candidates(
    candidates: &[AudioSyncReference],
    fallback: &[AudioSyncReference],
) -> Vec<AudioSyncReference> {
    let mut seen = HashSet::new();
    candidates
        .iter()
        .filter(|candidate| is_english(Some(&candidate.language)))
        .chain(fallback.iter())
        .filter(|candidate| seen.insert(candidate.url.clone()))
        .cloned()
        .collect()
}
pub(crate) fn dialogue_of(body: &str, url: &str) -> Vec<Cue> {
    parse_subtitle_cues(body, Some(url))
        .into_iter()
        .map(|cue| (cue.start_time_ms, cue.end_time_ms, cue.text))
        .collect()
}
fn looks_english(dialogue: &[Cue]) -> bool {
    let words: Vec<String> = dialogue
        .iter()
        .flat_map(|(_, _, text)| WordAnchorMatcher::tokenize(text))
        .take(2_000)
        .collect();
    if words.len() < 50 {
        return false;
    }
    let stop = words
        .iter()
        .filter(|word| ENGLISH_STOP_WORDS.contains(&word.as_str()))
        .count();
    stop as f64 >= words.len() as f64 * 0.15
}
fn url_path(url: &str) -> String {
    let after_scheme = url.split_once("://").map_or(url, |(_, rest)| rest);
    let Some(path_start) = after_scheme.find('/') else {
        return String::new();
    };
    let path_with_query = &after_scheme[path_start..];
    let end = path_with_query.find(['?', '#']).unwrap_or(path_with_query.len());
    path_with_query[..end].to_ascii_lowercase()
}
fn is_playlist_url(url: &str) -> bool {
    let path = url_path(url);
    path.ends_with(".m3u8") || path.ends_with(".mpd")
}

#[cfg(test)]
mod spot_tests {
    use super::*;
    use crate::audiosync::aligner::SubtitleAudioAligner;
    use crate::audiosync::models::AudioSamplingMode;
    use crate::audiosync::silero::CHUNK_SAMPLES;
    use crate::audiosync::status::AudioSyncStatus;
    use crate::audiosync::test_support::{KotlinRandom, pool_cues, pool_speech_for, spot_cues};
    use std::sync::atomic::AtomicUsize;
    use std::thread;

    #[derive(Clone)]
    struct SharedRequests(Arc<Mutex<Vec<AudioSyncSpotRequest>>>);
    struct RecordingReader {
        unmetered: bool,
        requests: SharedRequests,
    }
    impl RecordingReader {
        fn new(unmetered: bool) -> (Self, SharedRequests) {
            let requests = SharedRequests(Arc::new(Mutex::new(Vec::new())));
            (
                Self {
                    unmetered,
                    requests: requests.clone(),
                },
                requests,
            )
        }
    }
    impl AudioSyncSpotReader for RecordingReader {
        fn is_unmetered(&self) -> bool {
            self.unmetered
        }
        fn read(&self, request: &AudioSyncSpotRequest, sink: &dyn AudioSyncSpotSink) -> AudioSyncSpotResult {
            self.requests.0.lock().unwrap().push(request.clone());
            let silence = vec![0.0f32; 1_600];
            for spot_ms in &request.spots_ms {
                if sink.is_cancelled() {
                    break;
                }
                sink.on_pcm(&silence, silence.len(), 16_000, spot_ms * 1_000);
                sink.on_spot_end();
            }
            AudioSyncSpotResult {
                sampled: request.spots_ms.len() as i32,
                bytes: 1_000,
                failure: None,
            }
        }
    }
    struct NoRecognizers;
    impl AudioSyncRecognizers for NoRecognizers {
        fn is_model_ready(&self) -> bool {
            false
        }
        fn acquire(&self) -> Result<Option<SpeechToText>, String> {
            Ok(None)
        }
        fn release(&self) {}
    }
    fn dialogue() -> Vec<Cue> {
        (0..300)
            .map(|index| {
                let start = 60_000 + index * 7_000;
                (
                    start,
                    start + 2_500,
                    format!("Line number {index} of the dialogue"),
                )
            })
            .collect()
    }
    fn drive(engine: &SpotAudioSyncEngine, timeout_ms: u64, mut until: impl FnMut() -> bool) -> bool {
        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
        while Instant::now() < deadline {
            if until() {
                return true;
            }
            engine.on_playback_position(5_000, 45 * 60_000);
            thread::sleep(Duration::from_millis(50));
        }
        false
    }
    fn test_runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap()
    }
    fn no_downloader() -> SubtitleDownloader {
        Arc::new(|_| Box::pin(async { Err("no downloader".to_string()) }))
    }
    fn engine(
        handle: tokio::runtime::Handle,
        reader: RecordingReader,
        mode: AudioSamplingMode,
    ) -> SpotAudioSyncEngine {
        let engine = SpotAudioSyncEngine::with_download(
            handle,
            Arc::new(reader),
            Some(Arc::new(NoRecognizers)),
            |_| {},
            |_| {},
            |_| {},
            no_downloader(),
        );
        engine.set_sampling_mode(mode);
        engine.set_source(
            "https://example.com/film.mkv",
            vec![("Referer".to_string(), "https://example.com".to_string())],
        );
        engine
    }
    #[test]
    fn samples_planned_dialogue_spots_once_a_session_starts() {
        let runtime = test_runtime();
        let (reader, requests) = RecordingReader::new(false);
        let engine = engine(runtime.handle().clone(), reader, AudioSamplingMode::Low);
        engine.start_session("https://example.com/subtitle.srt", dialogue());
        let logs = Arc::new(Mutex::new(Vec::<String>::new()));
        let _ = logs;
        assert!(
            drive(&engine, 10_000, || !requests.0.lock().unwrap().is_empty()),
            "no spot request"
        );
        let request = requests.0.lock().unwrap()[0].clone();
        assert_eq!(request.url, "https://example.com/film.mkv");
        assert_eq!(
            request.headers,
            vec![("Referer".to_string(), "https://example.com".to_string())]
        );
        assert_eq!(request.spot_ms, 30_000);
        assert_eq!(request.target_bytes, 75_000_000);
        assert!(!request.spots_ms.is_empty() && request.spots_ms.len() <= 3);
        assert!(
            request
                .spots_ms
                .iter()
                .all(|spot| (0..45 * 60_000).contains(spot))
        );
        engine.release();
    }
    #[test]
    fn high_sampling_on_unmetered_networks_uses_the_larger_budget() {
        let runtime = test_runtime();
        let (reader, requests) = RecordingReader::new(true);
        let engine = engine(runtime.handle().clone(), reader, AudioSamplingMode::High);
        engine.start_session("https://example.com/subtitle.srt", dialogue());
        assert!(drive(&engine, 10_000, || !requests.0.lock().unwrap().is_empty()));
        assert_eq!(requests.0.lock().unwrap()[0].target_bytes, 150_000_000);
        engine.release();
    }
    #[test]
    fn short_subtitles_do_not_start_a_session() {
        let runtime = test_runtime();
        let (reader, requests) = RecordingReader::new(false);
        let failed = Arc::new(AtomicBool::new(false));
        let failed_out = failed.clone();
        let engine = SpotAudioSyncEngine::with_download(
            runtime.handle().clone(),
            Arc::new(reader),
            Some(Arc::new(NoRecognizers)),
            |_| {},
            move |status| {
                if status == AudioSyncStatus::Failed {
                    failed_out.store(true, Ordering::Relaxed);
                }
            },
            |_| {},
            no_downloader(),
        );
        engine.set_source("https://example.com/film.mkv", Vec::new());
        engine.start_session(
            "https://example.com/subtitle.srt",
            dialogue().into_iter().take(5).collect(),
        );
        assert!(drive(&engine, 10_000, || failed.load(Ordering::Relaxed)));
        assert!(requests.0.lock().unwrap().is_empty());
        assert!(engine.current_model().is_none());
        engine.release();
    }
    #[test]
    fn playlist_streams_skip_spot_sampling_while_direct_mp4_samples() {
        let runtime = test_runtime();
        let (reader, requests) = RecordingReader::new(true);
        let logs = Arc::new(Mutex::new(Vec::<String>::new()));
        let logs_out = logs.clone();
        let engine = SpotAudioSyncEngine::with_download(
            runtime.handle().clone(),
            Arc::new(reader),
            Some(Arc::new(NoRecognizers)),
            move |line| logs_out.lock().unwrap().push(line.to_string()),
            |_| {},
            |_| {},
            no_downloader(),
        );
        engine.set_sampling_mode(AudioSamplingMode::Low);
        engine.set_source("https://example.com/live/master.m3u8?token=abc", Vec::new());
        engine.start_session("https://example.com/subtitle.srt", dialogue());
        assert!(drive(&engine, 10_000, || logs
            .lock()
            .unwrap()
            .iter()
            .any(|line| line.contains("playlist streams"))));
        assert!(requests.0.lock().unwrap().is_empty());
        engine.release();
    }
    struct SpeechGeneratingReader {
        spoken: Arc<Vec<Cue>>,
        voice: Vec<f32>,
    }
    impl SpeechGeneratingReader {
        fn new(spoken: Vec<Cue>) -> Self {
            let mut voice = vec![0.0f32; 16_000];
            let mut state = 12_345i64;
            for (n, sample) in voice.iter_mut().enumerate() {
                state = (state * 1_103_515_245 + 12_345) % (1i64 << 31);
                let noise = state as f64 / (1i64 << 31) as f64 - 0.5;
                let envelope = 0.5 + 0.5 * (2.0 * std::f64::consts::PI * 3.0 * n as f64 / 16_000.0).sin();
                let t = 2.0 * std::f64::consts::PI * n as f64 / 16_000.0;
                *sample = (0.25
                    * envelope
                    * ((180.0 * t).sin() + 0.5 * (360.0 * t).sin() + 0.25 * (540.0 * t).sin())
                    + 0.02 * noise) as f32;
            }
            Self {
                spoken: Arc::new(spoken),
                voice,
            }
        }
    }
    impl AudioSyncSpotReader for SpeechGeneratingReader {
        fn is_unmetered(&self) -> bool {
            true
        }
        fn read(&self, request: &AudioSyncSpotRequest, sink: &dyn AudioSyncSpotSink) -> AudioSyncSpotResult {
            let sample_rate = 16_000i64;
            let chunk_samples = 1_600usize;
            let mut chunk = vec![0.0f32; chunk_samples];
            let mut sampled = 0;
            for spot_ms in &request.spots_ms {
                if sink.is_cancelled() {
                    break;
                }
                let spot_end = spot_ms + request.spot_ms;
                let overlapping: Vec<&Cue> = self
                    .spoken
                    .iter()
                    .filter(|cue| cue.1 > *spot_ms && cue.0 < spot_end)
                    .collect();
                let mut offset_ms = 0i64;
                while offset_ms < request.spot_ms && !sink.is_cancelled() {
                    let chunk_start = spot_ms + offset_ms;
                    chunk.fill(0.0);
                    for cue in &overlapping {
                        let from_ms = cue.0.max(chunk_start);
                        let to_ms = cue.1.min(chunk_start + 100);
                        if to_ms > from_ms {
                            let from_idx =
                                ((from_ms - chunk_start) * 16).clamp(0, chunk_samples as i64) as usize;
                            let to_idx = ((to_ms - chunk_start) * 16)
                                .clamp(from_idx as i64, chunk_samples as i64)
                                as usize;
                            for (offset, slot) in chunk[from_idx..to_idx].iter_mut().enumerate() {
                                let i = from_idx + offset;
                                let index =
                                    ((chunk_start * 16 + i as i64) % self.voice.len() as i64) as usize;
                                *slot = self.voice[index];
                            }
                        }
                    }
                    sink.on_pcm(&chunk, chunk_samples, sample_rate as i32, chunk_start * 1_000);
                    offset_ms += 100;
                }
                sink.on_spot_end();
                sampled += 1;
            }
            AudioSyncSpotResult {
                sampled,
                bytes: 4_000_000,
                failure: None,
            }
        }
    }
    fn to_srt(cues: &[Cue]) -> String {
        let mut out = String::new();
        for (index, (start, end, text)) in cues.iter().enumerate() {
            let format = |ms: i64| {
                let ms = ms.max(0);
                format!(
                    "{:02}:{:02}:{:02},{:03}",
                    ms / 3_600_000,
                    ms / 60_000 % 60,
                    ms / 1_000 % 60,
                    ms % 1_000
                )
            };
            out.push_str(&format!(
                "{}\n{} --> {}\n{}\n\n",
                index + 1,
                format(*start),
                format(*end),
                text
            ));
        }
        out
    }
    #[test]
    fn switches_to_matching_same_language_candidate_on_sampled_spots_and_adopts_handover() {
        let duration_ms = 45 * 60_000;
        let spoken = pool_cues(&mut KotlinRandom::new(202), duration_ms);
        let chosen = pool_cues(&mut KotlinRandom::new(101), duration_ms);
        let winner: Vec<Cue> = spoken
            .iter()
            .map(|(start, end, text)| (start - 2_500, end - 2_500, text.clone()))
            .collect();
        let chosen_url = "https://example.com/chosen.srt";
        let decoy_url = "https://example.com/decoy.srt";
        let winner_url = "https://example.com/winner.srt";
        let decoy = pool_cues(&mut KotlinRandom::new(303), duration_ms);
        let runtime = test_runtime();
        let mut bodies = HashMap::new();
        bodies.insert(decoy_url.to_string(), to_srt(&decoy));
        bodies.insert(winner_url.to_string(), to_srt(&winner));
        let bodies = Arc::new(bodies);
        let switched = Arc::new(Mutex::new(None::<String>));
        let switched_out = switched.clone();
        let synced = Arc::new(Mutex::new(None::<(i64, bool)>));
        let synced_out = synced.clone();
        let engine = SpotAudioSyncEngine::with_download(
            runtime.handle().clone(),
            Arc::new(SpeechGeneratingReader::new(spoken)),
            Some(Arc::new(NoRecognizers)),
            |_| {},
            move |status| {
                if let AudioSyncStatus::Synced {
                    offset_ms,
                    rate_corrected,
                } = status
                {
                    *synced_out.lock().unwrap() = Some((offset_ms, rate_corrected));
                }
            },
            move |url| {
                *switched_out.lock().unwrap() = Some(url.to_string());
            },
            Arc::new(move |reference| {
                let bodies = bodies.clone();
                Box::pin(async move {
                    bodies
                        .get(&reference.url)
                        .cloned()
                        .ok_or_else(|| "missing body".to_string())
                })
            }),
        );
        engine.set_sampling_mode(AudioSamplingMode::High);
        engine.set_source("https://example.com/film.mkv", Vec::new());
        engine.set_reference_subtitles(vec![
            AudioSyncReference {
                url: chosen_url.to_string(),
                language: "ro".to_string(),
                headers: Vec::new(),
            },
            AudioSyncReference {
                url: decoy_url.to_string(),
                language: "Romanian".to_string(),
                headers: Vec::new(),
            },
            AudioSyncReference {
                url: winner_url.to_string(),
                language: "rum".to_string(),
                headers: Vec::new(),
            },
        ]);
        engine.start_session(chosen_url, chosen.clone());
        assert!(
            drive(&engine, 30_000, || switched.lock().unwrap().as_deref()
                == Some(winner_url)),
            "did not switch: {:?}",
            *switched.lock().unwrap()
        );
        engine.start_session(winner_url, winner.clone());
        assert!(
            drive(&engine, 10_000, || synced.lock().unwrap().is_some()
                && engine.is_model_confirmed()),
            "not synced"
        );
        let adopted = engine.current_model().expect("model");
        let delay_ms = adopted.delay_us_at(600_000_000) / 1_000;
        assert!((delay_ms - 2_500).abs() < 250, "delay {delay_ms}");
        engine.release();
    }
    fn overlap_ms(a: i64, b: i64, from: i64, to: i64) -> i64 {
        (b.min(to) - a.max(from)).max(0)
    }
    #[test]
    fn short_playback_buffers_build_evidence_when_capture_has_none() {
        for (rate, frames) in [(48_000i64, 960usize), (16_000, 320), (48_000, 320)] {
            let timeline = Arc::new(SpeechTimeline::new());
            let mut analyzer = crate::audiosync::analyzer::SpeechAnalyzer::new(timeline.clone());
            let samples = vec![0.0f32; frames];
            let duration_us = frames as i64 * 1_000_000 / rate;
            let blocks = 6 * rate / frames as i64;
            for index in 0..blocks {
                let time_us = 240_000_000 + index * frames as i64 * 1_000_000 / rate;
                if timeline.needs_analysis(time_us, duration_us) {
                    analyzer.accept(&samples, frames, rate as i32, time_us);
                }
            }
            assert_eq!(
                analyzer.starts(),
                1,
                "continuous {frames}-frame buffers at {rate} Hz"
            );
            assert!(timeline.diagnostics().analysed_seconds > 5.7);
            let (first, last) = timeline.known_range().unwrap();
            assert!(!timeline.needs_analysis(first as i64 * 32_000, 20_000));
            assert!(timeline.needs_analysis(last as i64 * 32_000, 40_000));
        }
    }
    #[test]
    fn sampled_pcm_still_builds_speech_activity_with_recognition_disabled() {
        let timeline = Arc::new(SpeechTimeline::new());
        let engine = AsrSyncEngine::new(
            timeline.clone(),
            |_| panic!("Recognition must remain idle"),
            |_| {},
            || {},
        );
        engine.set_listening(false);
        engine.set_recognizer(Some(Arc::new(|_| {
            panic!("Sampled speech must not invoke recognition")
        })));
        let segmenter = Arc::new(SpeechSegmenter::new({
            let engine = engine.clone();
            move |frame, samples| engine.offer_segment(frame, samples.to_vec(), true)
        }));
        let mut analyzer = crate::audiosync::analyzer::SpeechAnalyzer::new(timeline.clone());
        analyzer.set_chunk_listener(Some(segmenter.clone() as Arc<dyn ChunkListener>));
        let mut random = KotlinRandom::new(721);
        for start_us in [60_000_000i64, 420_000_000] {
            for index in 0..100i64 {
                let samples: Vec<f32> = (0..CHUNK_SAMPLES)
                    .map(|_| random.next_float() * 0.4 - 0.2)
                    .collect();
                analyzer.accept(&samples, samples.len(), 16_000, start_us + index * 32_000);
            }
            segmenter.flush();
        }
        assert_eq!(analyzer.starts(), 2);
        assert_eq!(timeline.known_frame_count(), 192);
        assert_eq!(timeline.segments(0, None, DEFAULT_JOIN_GAP_FRAMES, None).len(), 2);
        assert!((timeline.diagnostics().analysed_seconds - 6.144).abs() < 1e-9);
        assert!(timeline.diagnostics().speech_seconds > 0.0);
        assert_eq!(engine.heard_word_count(), 0);
        engine.release();
    }
    #[test]
    fn spots_land_on_dialogue_even_with_off_timing() {
        let film_ms = 100 * 60_000i64;
        let scenes: Vec<i64> = [12, 31, 47, 66, 83].iter().map(|it| it * 60_000).collect();
        let spoken: Vec<Cue> = scenes
            .iter()
            .flat_map(|scene| spot_cues(&mut KotlinRandom::new(*scene), *scene, *scene + 90_000))
            .collect();
        let late: Vec<Cue> = spoken
            .iter()
            .map(|(a, b, t)| (a + 8_000, b + 8_000, t.clone()))
            .collect();
        let spots =
            DialogueSpotPlanner::plan(&[SubtitleSpeechTrack::from_cues(&late)], film_ms, 4, 30_000, 0);
        assert_eq!(spots.len(), 4);
        for spot in &spots {
            let speech: i64 = spoken
                .iter()
                .map(|(a, b, _)| overlap_ms(*a, *b, *spot, *spot + 30_000))
                .sum();
            assert!(
                speech > 10_000,
                "spot at {}s has {}s",
                spot / 1_000,
                speech / 1_000
            );
        }
        assert!((spots[0] - spots[1]).abs() > 20 * 60_000);
    }
    #[test]
    fn spot_openings_find_speech_when_the_subtitle_is_off() {
        let film_ms = 100 * 60_000i64;
        let mut spoken = Vec::new();
        for part in 0..4i64 {
            let base = (8 + part * 22) * 60_000;
            spoken.extend(spot_cues(&mut KotlinRandom::new(70 + part), base, base + 25_000));
            spoken.extend(spot_cues(
                &mut KotlinRandom::new(80 + part),
                base + 9 * 60_000,
                base + 12 * 60_000,
            ));
        }
        let early: Vec<Cue> = spoken
            .iter()
            .map(|(a, b, t)| (a - 15_000, b - 15_000, t.clone()))
            .collect();
        let spots =
            DialogueSpotPlanner::plan(&[SubtitleSpeechTrack::from_cues(&early)], film_ms, 4, 30_000, 0);
        assert_eq!(spots.len(), 4);
        for spot in &spots {
            let speech: i64 = spoken
                .iter()
                .map(|(a, b, _)| overlap_ms(*a, *b, *spot, *spot + 8_000))
                .sum();
            assert!(
                speech > 4_000,
                "spot at {}s opens with {}s",
                spot / 1_000,
                speech / 1_000
            );
        }
    }
    #[test]
    fn spots_are_evenly_spread_without_subtitles() {
        let film_ms = 100 * 60_000i64;
        let spots = DialogueSpotPlanner::plan(&[], film_ms, 4, 30_000, 5 * 60_000);
        assert_eq!(spots.len(), 4);
        assert!(
            spots
                .iter()
                .all(|spot| *spot >= 5 * 60_000 && *spot <= film_ms - 6 * 60_000)
        );
        let mut sorted = spots.clone();
        sorted.sort();
        for index in 1..sorted.len() {
            assert!(sorted[index] - sorted[index - 1] > 15 * 60_000);
        }
    }
    #[test]
    fn scattered_spots_lock_quickly_and_catch_frame_rate() {
        let film_ms = 100 * 60_000i64;
        let spoken = spot_cues(&mut KotlinRandom::new(40), 20_000, film_ms - 5 * 60_000);
        let truth_scale = 25.0 / 23.976;
        let truth_shift = -1_200.0;
        let subtitle: Vec<Cue> = spoken
            .iter()
            .map(|(a, b, t)| {
                (
                    ((*a as f64 - truth_shift) / truth_scale) as i64,
                    ((*b as f64 - truth_shift) / truth_scale) as i64,
                    t.clone(),
                )
            })
            .collect();
        let track = SubtitleSpeechTrack::from_cues(&subtitle);
        let full = pool_speech_for(&spoken, 0.0, &mut KotlinRandom::new(41));
        let live = SpeechTimeline::new();
        let spots = DialogueSpotPlanner::plan(std::slice::from_ref(&track), film_ms, 4, 30_000, 90_000);
        let known: Vec<(i64, i64)> = std::iter::once((0i64, 90_000i64))
            .chain(spots.iter().map(|spot| (*spot, *spot + 30_000)))
            .collect();
        let all = full.snapshot(0, (film_ms as f64 / 32.0) as usize);
        for (from, to) in known {
            let from = (from as f64 / 32.0) as usize;
            let to = (to as f64 / 32.0) as usize;
            for (offset, value) in all[from..to].iter().enumerate() {
                if !value.is_nan() {
                    live.record((from + offset) as i64, *value);
                }
            }
        }
        let mut tracker = AudioSyncTracker::new(track);
        tracker.update(&live, 10_000);
        let model = tracker.model.expect("no lock");
        let segment = &model.segments[0];
        assert!((segment.scale - truth_scale).abs() < 1e-9);
        let delay_ms = model.delay_us_at(3_000_000_000) as f64 / 1_000.0;
        let expected = SubtitleSyncModel::new(vec![crate::audiosync::tracker::SubtitleSyncSegment::new(
            0,
            truth_scale,
            truth_shift,
        )])
        .delay_us_at(3_000_000_000) as f64
            / 1_000.0;
        assert!(
            (delay_ms - expected).abs() < 80.0,
            "delay {delay_ms} vs {expected}"
        );
    }
    #[test]
    fn stretches_match_one_array_exactly() {
        let spoken = spot_cues(&mut KotlinRandom::new(50), 20_000, 30 * 60_000);
        let shifted: Vec<Cue> = spoken
            .iter()
            .map(|(a, b, t)| (a - 2_000, b - 2_000, t.clone()))
            .collect();
        let track = SubtitleSpeechTrack::from_cues(&shifted);
        let timeline = pool_speech_for(&spoken, 0.0, &mut KotlinRandom::new(51));
        let frames = (25.0 * 60_000.0 / 32.0) as usize;
        let whole = timeline.snapshot(0, frames);
        let holed = SpeechTimeline::new();
        let hole_from = frames / 3;
        let hole_to = hole_from + (5.0 * 60_000.0 / 32.0) as usize;
        for (frame, value) in whole.iter().enumerate() {
            if !(hole_from..hole_to).contains(&frame) {
                holed.record(frame as i64, *value);
            }
        }
        let segments = holed.segments(0, None, DEFAULT_JOIN_GAP_FRAMES, None);
        assert_eq!(segments.len(), 2);
        let single = SubtitleAudioAligner::estimate_probabilities(
            &holed.snapshot(0, frames),
            0,
            &track,
            &SubtitleAudioAligner::CANDIDATE_SCALES,
            -60_000.0,
            60_000.0,
            SubtitleAudioAligner::DETECTOR_BIAS_MS,
        )
        .unwrap();
        let split = SubtitleAudioAligner::estimate(
            &segments,
            &track,
            &SubtitleAudioAligner::CANDIDATE_SCALES,
            -60_000.0,
            60_000.0,
            SubtitleAudioAligner::DETECTOR_BIAS_MS,
        )
        .unwrap();
        assert_eq!(single.scale, split.scale);
        assert!((single.shift_ms - split.shift_ms).abs() < 1e-6);
        assert!((single.peak - split.peak).abs() < 1e-9);
        assert!(split.cue_count < single.cue_count);
    }
    #[test]
    fn correlation_matches_direct_computation_with_and_without_gaps() {
        let spoken = spot_cues(&mut KotlinRandom::new(60), 5_000, 90_000);
        let shifted: Vec<Cue> = spoken
            .iter()
            .map(|(a, b, t)| (a - 1_300, b - 1_300, t.clone()))
            .collect();
        let track = SubtitleSpeechTrack::from_cues(&shifted);
        let base = pool_speech_for(&spoken, 0.0, &mut KotlinRandom::new(61)).snapshot(0, 2_500);
        let mut with_gaps = base.clone();
        for value in &mut with_gaps[900..960] {
            *value = f32::NAN;
        }
        for probabilities in [base, with_gaps] {
            let from_frame = 40usize;
            let slice = &probabilities[from_frame..];
            let estimate = SubtitleAudioAligner::estimate_probabilities(
                slice,
                from_frame as i64,
                &track,
                &[1.0],
                -10_000.0,
                10_000.0,
                SubtitleAudioAligner::DETECTOR_BIAS_MS,
            )
            .unwrap();
            let frame_ms = 32.0f64;
            let bias = SubtitleAudioAligner::DETECTOR_BIAS_MS;
            let min_lag = (((-10_000.0 + bias) + 0.5).floor() as i32).div_euclid(frame_ms as i32);
            let max_lag = (((10_000.0 + bias) + 0.5).floor() as i32).div_euclid(frame_ms as i32) + 1;
            let known: Vec<usize> = (0..slice.len()).filter(|i| !slice[*i].is_nan()).collect();
            let mean = known.iter().map(|i| slice[*i] as f64).sum::<f64>() / known.len() as f64;
            let norm = known
                .iter()
                .map(|i| (slice[*i] as f64 - mean).powi(2))
                .sum::<f64>()
                .sqrt();
            let mut best_peak = f64::NEG_INFINITY;
            for lag in min_lag..=max_lag {
                let g = track.render(
                    from_frame as i64 - lag as i64,
                    from_frame as i64 - lag as i64 + slice.len() as i64,
                    1.0,
                );
                let mut c1 = 0.0;
                let mut cm = 0.0;
                let mut cm2 = 0.0;
                for &i in &known {
                    let centered = slice[i] as f64 - mean;
                    c1 += centered * g[i];
                    cm += g[i];
                    cm2 += g[i] * g[i];
                }
                let variance = cm2 - cm * cm / known.len() as f64;
                if variance > 1e-6 * known.len() as f64 && cm > 0.5 {
                    best_peak = best_peak.max(c1 / (norm * variance.sqrt()));
                }
            }
            assert!(
                (best_peak - estimate.peak).abs() < 1e-9,
                "direct {best_peak} estimate {} diff {}",
                estimate.peak,
                (best_peak - estimate.peak).abs()
            );
            assert!(
                (estimate.shift_ms - 1_300.0).abs() < 64.0,
                "shift {}",
                estimate.shift_ms
            );
        }
    }
    #[test]
    fn release_during_slow_download_stops_work() {
        let runtime = test_runtime();
        let started = Arc::new(AtomicBool::new(false));
        let started_out = started.clone();
        let logs = Arc::new(Mutex::new(Vec::<String>::new()));
        let logs_out = logs.clone();
        let statuses = Arc::new(AtomicUsize::new(0));
        let statuses_out = statuses.clone();
        let engine = SpotAudioSyncEngine::with_download(
            runtime.handle().clone(),
            Arc::new(RecordingReader::new(false).0),
            Some(Arc::new(NoRecognizers)),
            move |line| logs_out.lock().unwrap().push(line.to_string()),
            move |_| {
                statuses_out.fetch_add(1, Ordering::Relaxed);
            },
            |_| {},
            Arc::new(move |_reference| {
                started_out.store(true, Ordering::Relaxed);
                Box::pin(async {
                    tokio::time::sleep(Duration::from_millis(300)).await;
                    Ok("1\n00:00:01,000 --> 00:00:02,000\nHello\n".to_string())
                })
            }),
        );
        engine.set_source("https://example.com/film.mkv", Vec::new());
        engine.set_reference_subtitles(vec![
            AudioSyncReference {
                url: "https://example.com/chosen.srt".to_string(),
                language: "ro".to_string(),
                headers: Vec::new(),
            },
            AudioSyncReference {
                url: "https://example.com/en.srt".to_string(),
                language: "en".to_string(),
                headers: Vec::new(),
            },
        ]);
        let dialogue: Vec<Cue> = (0..300)
            .map(|index| {
                let start = 60_000 + index * 7_000;
                (start, start + 2_500, format!("linha numero {index}"))
            })
            .collect();
        engine.start_session("https://example.com/chosen.srt", dialogue);
        let deadline = Instant::now() + Duration::from_secs(3);
        while !started.load(Ordering::Relaxed) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        assert!(started.load(Ordering::Relaxed), "download never started");
        engine.release();
        let after = statuses.load(Ordering::Relaxed);
        thread::sleep(Duration::from_millis(450));
        assert_eq!(statuses.load(Ordering::Relaxed), after, "callback after release");
        assert!(
            logs.lock()
                .unwrap()
                .iter()
                .all(|line| !line.starts_with("reference ")),
            "download callback ran after release: {:?}",
            *logs.lock().unwrap()
        );
    }
    struct SlowReader {
        started: Arc<AtomicBool>,
        stopped: Arc<AtomicBool>,
    }
    impl AudioSyncSpotReader for SlowReader {
        fn is_unmetered(&self) -> bool {
            true
        }
        fn read(&self, _request: &AudioSyncSpotRequest, sink: &dyn AudioSyncSpotSink) -> AudioSyncSpotResult {
            while !sink.is_cancelled() {
                self.started.store(true, Ordering::Relaxed);
                thread::sleep(Duration::from_millis(20));
            }
            self.stopped.store(true, Ordering::Relaxed);
            AudioSyncSpotResult {
                sampled: 0,
                bytes: 0,
                failure: None,
            }
        }
    }
    #[test]
    fn release_during_sampling_stops_reader_and_callbacks() {
        let runtime = test_runtime();
        let started = Arc::new(AtomicBool::new(false));
        let stopped = Arc::new(AtomicBool::new(false));
        let statuses = Arc::new(AtomicUsize::new(0));
        let statuses_out = statuses.clone();
        let switches = Arc::new(AtomicUsize::new(0));
        let switches_out = switches.clone();
        let engine = SpotAudioSyncEngine::with_download(
            runtime.handle().clone(),
            Arc::new(SlowReader {
                started: started.clone(),
                stopped: stopped.clone(),
            }),
            Some(Arc::new(NoRecognizers)),
            |_| {},
            move |_| {
                statuses_out.fetch_add(1, Ordering::Relaxed);
            },
            move |_| {
                switches_out.fetch_add(1, Ordering::Relaxed);
            },
            no_downloader(),
        );
        engine.set_source("https://example.com/film.mkv", Vec::new());
        let dialogue: Vec<Cue> = (0..300)
            .map(|index| {
                let start = 60_000 + index * 7_000;
                (start, start + 2_500, format!("linha numero {index}"))
            })
            .collect();
        engine.start_session("https://example.com/chosen.srt", dialogue);
        let deadline = Instant::now() + Duration::from_secs(3);
        while !started.load(Ordering::Relaxed) && Instant::now() < deadline {
            engine.on_playback_position(5_000, 45 * 60_000);
            thread::sleep(Duration::from_millis(20));
        }
        assert!(started.load(Ordering::Relaxed), "sampling never started");
        engine.release();
        let deadline = Instant::now() + Duration::from_secs(2);
        while !stopped.load(Ordering::Relaxed) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
        }
        assert!(
            stopped.load(Ordering::Relaxed),
            "reader kept sampling after release"
        );
        let status_after = statuses.load(Ordering::Relaxed);
        let switch_after = switches.load(Ordering::Relaxed);
        thread::sleep(Duration::from_millis(200));
        assert_eq!(statuses.load(Ordering::Relaxed), status_after);
        assert_eq!(switches.load(Ordering::Relaxed), switch_after);
    }
}
