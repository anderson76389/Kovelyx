//! Desktop audio-based AutoSync fallback (`MpvSpotAudioSyncFallback.kt`,
//! `DesktopAudioSyncFallback.kt`).

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak};
use std::time::Duration;

use regex::Regex;
use tokio::sync::watch;
use tokio::task::AbortHandle;

use crate::audiosync::models::{AudioSamplingMode, AudioSyncSettings};
use crate::audiosync::spot::{
    AudioSyncRecognizers, AudioSyncReference, AudioSyncSpotReader, BoxFuture, SpotAudioSyncEngine,
    SubtitleDownloader, dialogue_of,
};
use crate::audiosync::status::AudioSyncStatus;
use crate::audiosync::tracker::SubtitleSyncModel;
use crate::autosync::Status;
use crate::autosync::text_retimer::{SubtitleTimeMapping, retime};

pub const LIBMPV_AUTOSYNC_FILE_PREFIX: &str = "autosync_";
const TICK_MS: u64 = 250;
const UNMATCHED_REPORT_MS: i64 = 5 * 60_000;

/// Port of `SyncModelTimeMapping` (`MpvSpotAudioSyncFallback.kt:40-50`): every timestamp goes
/// through the audio model, so ASS signs and other non-dialogue events move with the dialogue.
pub(crate) struct SyncModelTimeMapping {
    model: SubtitleSyncModel,
}

impl SyncModelTimeMapping {
    const CUT_LINE_MS: i64 = 0;

    pub(crate) fn new(model: SubtitleSyncModel) -> Self {
        Self { model }
    }
}

impl SubtitleTimeMapping for SyncModelTimeMapping {
    fn map_start_ms(&self, original_ms: i64) -> i64 {
        self.model
            .media_time_us(original_ms * 1_000)
            .map_or(Self::CUT_LINE_MS, |us| (us / 1_000).max(0))
    }

    fn map_end_ms(&self, original_ms: i64) -> i64 {
        self.model
            .media_time_us(original_ms * 1_000)
            .map_or(Self::CUT_LINE_MS + 1, |us| (us / 1_000).max(0))
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AutoSyncSubtitleCandidate {
    pub url: String,
    pub language: String,
    pub name: Option<String>,
    pub headers: Vec<(String, String)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AutoSyncSyncedRun {
    pub id: u64,
    pub url: String,
    pub state: Status,
}

static NEXT_RUN: AtomicU64 = AtomicU64::new(1);

fn status_sender() -> &'static watch::Sender<Option<AutoSyncSyncedRun>> {
    static SENDER: OnceLock<watch::Sender<Option<AutoSyncSyncedRun>>> = OnceLock::new();
    SENDER.get_or_init(|| watch::channel(None).0)
}

pub struct AutoSyncSyncedSubtitle;

impl AutoSyncSyncedSubtitle {
    pub fn subscribe() -> watch::Receiver<Option<AutoSyncSyncedRun>> {
        status_sender().subscribe()
    }

    pub fn start(subtitle_url: &str) -> AutoSyncSyncedRun {
        let status = AutoSyncSyncedRun {
            id: NEXT_RUN.fetch_add(1, Ordering::Relaxed),
            url: subtitle_url.to_string(),
            state: Status::InProgress,
        };
        status_sender().send_replace(Some(status.clone()));
        status
    }

    pub fn mark(subtitle_url: &str, state: Status) {
        status_sender().send_replace(Some(AutoSyncSyncedRun {
            id: NEXT_RUN.fetch_add(1, Ordering::Relaxed),
            url: subtitle_url.to_string(),
            state,
        }));
    }

    pub fn mark_synced(subtitle_url: &str) {
        Self::mark(subtitle_url, Status::Synced);
    }

    pub fn fail(run: Option<&AutoSyncSyncedRun>) {
        let Some(run) = run else {
            return;
        };
        status_sender().send_if_modified(|current| {
            if current.as_ref() == Some(run) {
                *current = Some(AutoSyncSyncedRun {
                    id: NEXT_RUN.fetch_add(1, Ordering::Relaxed),
                    url: run.url.clone(),
                    state: Status::Failed,
                });
                true
            } else {
                false
            }
        });
    }

    pub fn end(run: Option<&AutoSyncSyncedRun>) {
        let Some(run) = run else {
            return;
        };
        status_sender().send_if_modified(|current| {
            if current.as_ref() == Some(run) {
                *current = None;
                true
            } else {
                false
            }
        });
    }

    pub fn clear() {
        status_sender().send_if_modified(|current| {
            if current.is_some() {
                *current = None;
                true
            } else {
                false
            }
        });
    }

    pub fn status() -> Option<AutoSyncSyncedRun> {
        status_sender().borrow().clone()
    }
}

pub type AppliedListener = Arc<dyn Fn(&str, i32) + Send + Sync>;
pub type SubtitleFetcher = Arc<
    dyn Fn(String, Vec<(String, String)>, Option<String>) -> BoxFuture<'static, Result<String, String>>
        + Send
        + Sync,
>;
pub type SubtitleHeadersFn = Arc<dyn Fn(&str) -> Vec<(String, String)> + Send + Sync>;
pub type SettingsFn = Arc<dyn Fn() -> AudioSyncSettings + Send + Sync>;
pub type LogFn = Arc<dyn Fn(&str) + Send + Sync>;

pub trait MpvSpotAudioSyncHost: Send + Sync {
    fn position_ms(&self) -> i64;
    fn duration_ms(&self) -> i64;
    fn is_playing(&self) -> bool;
    fn selected_audio_language(&self) -> Option<String>;
    fn replace_subtitle(&self, replaced_url: &str, path: &str);
    fn set_subtitle_delay_ms(&self, _delay_ms: i32) {}
    fn write_subtitle_file(
        &self,
        file_name: String,
        stale_prefix: String,
        content: String,
    ) -> BoxFuture<'static, Option<String>>;
}

pub trait AutoSyncMpvAudioFallback: Send + Sync {
    fn set_content(&self, content_type: Option<&str>, video_id: Option<&str>);
    fn set_candidates(&self, candidates: Vec<AutoSyncSubtitleCandidate>);
    fn set_applied_listener(&self, listener: Option<AppliedListener>);
    fn arm(&self);
    fn disarm(&self);
    fn take_over(&self, url: &str) -> bool;
    fn stop(&self, restore_original_on_mpv: bool);
    fn release(&self);
}

struct Target {
    url: String,
    body: String,
    replaced_source: Mutex<String>,
    shown_path: Mutex<Option<String>>,
}

impl Target {
    fn new(url: &str, body: &str, replaced_source: &str) -> Self {
        Self {
            url: url.to_string(),
            body: body.to_string(),
            replaced_source: Mutex::new(replaced_source.to_string()),
            shown_path: Mutex::new(None),
        }
    }
    fn replaced_source(&self) -> String {
        lock(&self.replaced_source).clone()
    }
    fn set_replaced_source(&self, value: &str) {
        *lock(&self.replaced_source) = value.to_string();
    }
    fn shown_path(&self) -> Option<String> {
        lock(&self.shown_path).clone()
    }
    fn set_shown_path(&self, value: Option<String>) {
        *lock(&self.shown_path) = value;
    }
}

struct FallbackState {
    target: Option<Arc<Target>>,
    active_url: Option<String>,
    candidates: Vec<AutoSyncSubtitleCandidate>,
    content_type: Option<String>,
    video_id: Option<String>,
    applied_listener: Option<AppliedListener>,
    armed: bool,
    applied_model: Option<SubtitleSyncModel>,
    status_run: Option<AutoSyncSyncedRun>,
    pending_status: Option<AudioSyncStatus>,
    unmatched_played_ms: i64,
    unmatched_reported: bool,
    lock_confirmed: bool,
}

struct Inner {
    runtime: tokio::runtime::Handle,
    engine: SpotAudioSyncEngine,
    host: Arc<dyn MpvSpotAudioSyncHost>,
    fetcher: SubtitleFetcher,
    get_subtitle_headers: SubtitleHeadersFn,
    get_settings: SettingsFn,
    log: LogFn,
    state: Mutex<FallbackState>,
    ticker: Mutex<Option<AbortHandle>>,
    ticker_active: Arc<AtomicBool>,
    take_over_job: Mutex<Option<AbortHandle>>,
    switch_job: Mutex<Option<AbortHandle>>,
    settings_job: Mutex<Option<AbortHandle>>,
}

#[derive(Clone)]
pub struct MpvSpotAudioSyncFallback {
    inner: Arc<Inner>,
}

impl MpvSpotAudioSyncFallback {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        runtime: tokio::runtime::Handle,
        host: Arc<dyn MpvSpotAudioSyncHost>,
        reader: Arc<dyn AudioSyncSpotReader>,
        recognizers: Option<Arc<dyn AudioSyncRecognizers>>,
        download_subtitle: SubtitleDownloader,
        source_url: &str,
        source_headers: Vec<(String, String)>,
        get_subtitle_headers: SubtitleHeadersFn,
        fetcher: SubtitleFetcher,
        get_settings: SettingsFn,
        mut settings_rx: tokio::sync::watch::Receiver<(bool, bool)>,
        log: LogFn,
    ) -> Self {
        let inner = Arc::new_cyclic(|weak: &Weak<Inner>| {
            let weak_status = weak.clone();
            let weak_switch = weak.clone();
            let log_for_engine = log.clone();
            let engine = SpotAudioSyncEngine::with_download(
                runtime.clone(),
                reader,
                recognizers,
                move |line| log_for_engine(line),
                move |status| {
                    if let Some(inner) = weak_status.upgrade() {
                        MpvSpotAudioSyncFallback { inner }.on_status(status);
                    }
                },
                move |url| {
                    if let Some(inner) = weak_switch.upgrade() {
                        MpvSpotAudioSyncFallback { inner }.replace_subtitle(url);
                    }
                },
                download_subtitle,
            );
            Inner {
                runtime,
                engine,
                host,
                fetcher,
                get_subtitle_headers,
                get_settings,
                log,
                state: Mutex::new(FallbackState {
                    target: None,
                    active_url: None,
                    candidates: Vec::new(),
                    content_type: None,
                    video_id: None,
                    applied_listener: None,
                    armed: false,
                    applied_model: None,
                    status_run: None,
                    pending_status: None,
                    unmatched_played_ms: 0,
                    unmatched_reported: false,
                    lock_confirmed: false,
                }),
                ticker: Mutex::new(None),
                ticker_active: Arc::new(AtomicBool::new(false)),
                take_over_job: Mutex::new(None),
                switch_job: Mutex::new(None),
                settings_job: Mutex::new(None),
            }
        });
        let fallback = Self {
            inner: Arc::clone(&inner),
        };
        let settings = (fallback.inner.get_settings)();
        fallback.inner.engine.set_enabled(settings.fallback_enabled);
        fallback
            .inner
            .engine
            .set_sampling_mode(spot_sampling_mode(&settings));
        fallback
            .inner
            .engine
            .set_audio_language(fallback.inner.host.selected_audio_language());
        fallback.inner.engine.set_source(source_url, source_headers);
        let (audio_enabled, auto_enabled) = *settings_rx.borrow();
        let this = fallback.clone();
        let handle = fallback.inner.runtime.spawn(async move {
            if !(audio_enabled && auto_enabled) {
                this.stop(true);
                this.inner.engine.set_enabled(false);
            }
            while settings_rx.changed().await.is_ok() {
                let (audio, auto) = *settings_rx.borrow_and_update();
                if !(audio && auto) {
                    this.stop(true);
                    this.inner.engine.set_enabled(false);
                }
            }
        });
        *lock(&fallback.inner.settings_job) = Some(handle.abort_handle());
        fallback
    }

    fn spot_sampling_mode(&self) -> AudioSamplingMode {
        spot_sampling_mode(&(self.inner.get_settings)())
    }

    fn references(&self, list: &[AutoSyncSubtitleCandidate]) -> Vec<AudioSyncReference> {
        let mut seen = std::collections::HashSet::new();
        list.iter()
            .filter(|candidate| seen.insert(candidate.url.clone()))
            .map(|subtitle| AudioSyncReference {
                url: subtitle.url.clone(),
                language: subtitle.language.clone(),
                headers: if subtitle.headers.is_empty() {
                    (self.inner.get_subtitle_headers)(&subtitle.url)
                } else {
                    subtitle.headers.clone()
                },
            })
            .collect()
    }

    fn start_ticker(&self) {
        if self.inner.ticker_active.swap(true, Ordering::SeqCst) {
            return;
        }
        let this = self.clone();
        let active = self.inner.ticker_active.clone();
        let handle = self.inner.runtime.spawn(async move {
            let _guard = TickerGuard(active);
            this.ticker_loop().await;
        });
        *lock(&self.inner.ticker) = Some(handle.abort_handle());
    }

    fn stop_ticker(&self) {
        if let Some(handle) = lock(&self.inner.ticker).take() {
            handle.abort();
        }
        self.inner.ticker_active.store(false, Ordering::SeqCst);
    }

    async fn ticker_loop(&self) {
        loop {
            let (current, active_url) = {
                let state = lock(&self.inner.state);
                (state.target.clone(), state.active_url.clone())
            };
            if let Some(current) = &current
                && active_url.as_deref() != Some(current.url.as_str())
            {
                self.stop(false);
                return;
            }
            self.inner
                .engine
                .set_audio_language(self.inner.host.selected_audio_language());
            let position = self.inner.host.position_ms().max(0);
            let duration = self.inner.host.duration_ms().max(0);
            self.inner.engine.on_playback_position(position, duration);
            let model = self.inner.engine.current_model();
            if let Some(current) = &current {
                let changed = {
                    let state = lock(&self.inner.state);
                    state.applied_model != model
                };
                if changed {
                    lock(&self.inner.state).applied_model = model.clone();
                    self.apply(current, model).await;
                }
            }
            let status = lock(&self.inner.state).pending_status.take();
            if let (Some(current), Some(status)) = (&current, status) {
                let same_target = {
                    let state = lock(&self.inner.state);
                    state
                        .target
                        .as_ref()
                        .is_some_and(|target| Arc::ptr_eq(target, current))
                };
                if same_target {
                    match status {
                        AudioSyncStatus::Synced { .. } | AudioSyncStatus::Adjusted { .. } => {
                            let applied = lock(&self.inner.state).applied_model.clone();
                            if applied.is_some() && applied == self.inner.engine.current_model() {
                                lock(&self.inner.state).lock_confirmed = true;
                                AutoSyncSyncedSubtitle::mark_synced(&current.url);
                                (self.inner.log)("AutoSync chip marked synced");
                            } else if self.inner.engine.current_model().is_some() {
                                lock(&self.inner.state).pending_status = Some(status);
                            }
                        }
                        AudioSyncStatus::Withdrawn => {
                            if self.inner.engine.current_model().is_none()
                                && lock(&self.inner.state).lock_confirmed
                            {
                                let mut state = lock(&self.inner.state);
                                state.lock_confirmed = false;
                                let run = AutoSyncSyncedSubtitle::start(&current.url);
                                state.status_run = Some(run);
                                state.unmatched_played_ms = 0;
                                state.unmatched_reported = false;
                                drop(state);
                                (self.inner.log)("AutoSync chip restarted after withdrawal");
                            }
                        }
                        AudioSyncStatus::Failed if self.inner.engine.current_model().is_none() => {
                            AutoSyncSyncedSubtitle::mark(&current.url, Status::Failed);
                            (self.inner.log)("AutoSync chip marked failed");
                        }
                        _ => {}
                    }
                }
            }
            let mut unmatched_due = false;
            let mut unmatched_ms = 0i64;
            if let Some(current) = &current {
                let same_target = {
                    let state = lock(&self.inner.state);
                    state
                        .target
                        .as_ref()
                        .is_some_and(|target| Arc::ptr_eq(target, current))
                };
                if same_target {
                    let confirmed = self.inner.engine.is_model_confirmed();
                    let mut state = lock(&self.inner.state);
                    if !state.unmatched_reported && !confirmed {
                        if self.inner.host.is_playing() {
                            state.unmatched_played_ms += TICK_MS as i64;
                        }
                        if state.unmatched_played_ms >= UNMATCHED_REPORT_MS {
                            state.unmatched_reported = true;
                            unmatched_due = true;
                            unmatched_ms = state.unmatched_played_ms;
                        }
                    }
                }
            }
            if unmatched_due {
                (self.inner.log)(&format!(
                    "no audio match after {}s of playback; still searching",
                    unmatched_ms / 1_000
                ));
                let run = lock(&self.inner.state).status_run.clone();
                AutoSyncSyncedSubtitle::fail(run.as_ref());
            }
            tokio::time::sleep(Duration::from_millis(TICK_MS)).await;
        }
    }

    async fn take_over_subtitle(&self, url: &str) {
        let (candidate, headers) = {
            let state = lock(&self.inner.state);
            let candidate = state
                .candidates
                .iter()
                .find(|candidate| candidate.url == url)
                .cloned();
            let headers = candidate
                .as_ref()
                .map(|candidate| {
                    if candidate.headers.is_empty() {
                        (self.inner.get_subtitle_headers)(url)
                    } else {
                        candidate.headers.clone()
                    }
                })
                .unwrap_or_else(|| (self.inner.get_subtitle_headers)(url));
            (candidate, headers)
        };
        let language = candidate.as_ref().map(|candidate| candidate.language.clone());
        // Upstream treats a download error as `body = null`, so it fails the run and disarms
        // below instead of leaving the chip in progress.
        let body = match (self.inner.fetcher)(url.to_string(), headers, language).await {
            Ok(body) => Some(body),
            Err(message) => {
                (self.inner.log)(&format!("could not download {url} for audio sync: {message}"));
                None
            }
        };
        if lock(&self.inner.state).active_url.as_deref() != Some(url) {
            self.disarm();
            return;
        }
        let dialogue = match &body {
            Some(text) => {
                let body_for_parse = text.clone();
                let url_for_parse = url.to_string();
                tokio::task::spawn_blocking(move || dialogue_of(&body_for_parse, &url_for_parse))
                    .await
                    .unwrap_or_default()
            }
            None => Vec::new(),
        };
        let Some(body) = body.filter(|_| !dialogue.is_empty()) else {
            let run = lock(&self.inner.state).status_run.clone();
            AutoSyncSyncedSubtitle::fail(run.as_ref());
            self.disarm();
            return;
        };
        {
            let mut state = lock(&self.inner.state);
            state.target = Some(Arc::new(Target::new(url, &body, url)));
            state.applied_model = None;
            state.unmatched_played_ms = 0;
            state.unmatched_reported = false;
            state.lock_confirmed = false;
        }
        self.start_ticker();
        (self.inner.log)(&format!(
            "AutoSync kept the original timing of {url}; syncing it to sampled audio"
        ));
        self.inner.engine.start_session(url, dialogue);
    }

    async fn apply(&self, current: &Arc<Target>, model: Option<SubtitleSyncModel>) {
        let Some(model) = model else {
            if current.shown_path().is_some() {
                self.show_original(current).await;
            }
            return;
        };
        let body = current.body.clone();
        let retimed = tokio::task::spawn_blocking(move || retime(&body, &SyncModelTimeMapping::new(model)))
            .await
            .unwrap_or(None);
        let Some(retimed) = retimed else {
            (self.inner.log)("this subtitle format cannot be retimed for mpv");
            self.stop(false);
            return;
        };
        let path = self.write_copy(&current.url, &retimed, false).await;
        let valid = {
            let state = lock(&self.inner.state);
            state
                .target
                .as_ref()
                .is_some_and(|target| Arc::ptr_eq(target, current))
                && state.active_url.as_deref() == Some(current.url.as_str())
        };
        if !valid {
            return;
        }
        let Some(path) = path else {
            (self.inner.log)("could not write the synced subtitle copy");
            self.stop(false);
            return;
        };
        let replaced = current.replaced_source();
        self.inner.host.replace_subtitle(&replaced, &path);
        current.set_replaced_source(&path);
        current.set_shown_path(Some(path));
    }

    async fn show_original(&self, current: &Arc<Target>) {
        let Some(shown) = current.shown_path() else {
            return;
        };
        let Some(path) = self.write_copy(&current.url, &current.body, true).await else {
            return;
        };
        if lock(&self.inner.state).active_url.as_deref() != Some(current.url.as_str()) {
            return;
        }
        self.inner.host.replace_subtitle(&shown, &path);
        current.set_replaced_source(&path);
        current.set_shown_path(Some(path));
    }

    fn replace_subtitle(&self, url: &str) {
        if let Some(handle) = lock(&self.inner.switch_job).take() {
            handle.abort();
        }
        let this = self.clone();
        let url = url.to_string();
        let handle = self.inner.runtime.spawn(async move {
            this.switch_subtitle(&url).await;
        });
        *lock(&self.inner.switch_job) = Some(handle.abort_handle());
    }

    async fn switch_subtitle(&self, url: &str) {
        let (current, candidate, headers) = {
            let state = lock(&self.inner.state);
            let Some(current) = state.target.clone() else {
                return;
            };
            let candidate = state
                .candidates
                .iter()
                .find(|candidate| candidate.url == url)
                .cloned();
            let headers = candidate
                .as_ref()
                .map(|candidate| {
                    if candidate.headers.is_empty() {
                        (self.inner.get_subtitle_headers)(url)
                    } else {
                        candidate.headers.clone()
                    }
                })
                .unwrap_or_else(|| (self.inner.get_subtitle_headers)(url));
            (current, candidate, headers)
        };
        let language = candidate.as_ref().map(|candidate| candidate.language.clone());
        let body = match (self.inner.fetcher)(url.to_string(), headers, language).await {
            Ok(body) => body,
            Err(message) => {
                (self.inner.log)(&format!(
                    "could not download {url} for audio sync switch: {message}"
                ));
                return;
            }
        };
        let still_valid = {
            let state = lock(&self.inner.state);
            state
                .target
                .as_ref()
                .is_some_and(|target| Arc::ptr_eq(target, &current))
                && state.active_url.as_deref() == Some(current.url.as_str())
        };
        if !still_valid {
            return;
        }
        let body_for_parse = body.clone();
        let url_for_parse = url.to_string();
        let dialogue = tokio::task::spawn_blocking(move || dialogue_of(&body_for_parse, &url_for_parse))
            .await
            .unwrap_or_default();
        let valid_after = {
            let state = lock(&self.inner.state);
            state
                .target
                .as_ref()
                .is_some_and(|target| Arc::ptr_eq(target, &current))
                && state.active_url.as_deref() == Some(current.url.as_str())
        };
        if dialogue.is_empty() || !valid_after {
            return;
        }
        let replaced = current.shown_path().unwrap_or_else(|| current.url.clone());
        let listener = {
            let mut state = lock(&self.inner.state);
            let run = AutoSyncSyncedSubtitle::start(url);
            state.status_run = Some(run);
            state.active_url = Some(url.to_string());
            state.target = Some(Arc::new(Target::new(url, &body, &replaced)));
            state.applied_model = None;
            state.unmatched_played_ms = 0;
            state.unmatched_reported = false;
            state.lock_confirmed = false;
            state.applied_listener.clone()
        };
        self.inner.host.set_subtitle_delay_ms(0);
        if let Some(listener) = listener {
            listener(url, 0);
        }
        self.inner.engine.start_session(url, dialogue);
    }

    async fn write_copy(&self, url: &str, text: &str, original: bool) -> Option<String> {
        let prefix = format!("{LIBMPV_AUTOSYNC_FILE_PREFIX}audio_{:x}_", java_hash(url));
        let trimmed = text.trim_start();
        let extension = if trimmed.starts_with("WEBVTT") {
            "vtt"
        } else if text.to_ascii_lowercase().contains("[events]") {
            "ass"
        } else {
            "srt"
        };
        let name = if original {
            "orig".to_string()
        } else {
            format!("{:x}", java_hash(text))
        };
        (self.inner.host)
            .write_subtitle_file(format!("{prefix}{name}.{extension}"), prefix, text.to_string())
            .await
    }

    fn on_status(&self, status: AudioSyncStatus) {
        if !matches!(
            status,
            AudioSyncStatus::Synced { .. }
                | AudioSyncStatus::Adjusted { .. }
                | AudioSyncStatus::Withdrawn
                | AudioSyncStatus::Failed
        ) {
            return;
        }
        let this = self.clone();
        // Statuses can come from the ASR worker thread, where `try_current` has no runtime.
        self.inner.runtime.spawn(async move {
            let current = {
                let state = lock(&this.inner.state);
                state.target.clone()
            };
            let Some(current) = current else {
                return;
            };
            let mut state = lock(&this.inner.state);
            if state
                .target
                .as_ref()
                .is_some_and(|target| Arc::ptr_eq(target, &current))
            {
                state.pending_status = Some(status);
            }
        });
    }
}

fn spot_sampling_mode(settings: &AudioSyncSettings) -> AudioSamplingMode {
    if settings.sampling_mode == AudioSamplingMode::Off {
        AudioSamplingMode::Low
    } else {
        settings.sampling_mode
    }
}

fn java_hash(text: &str) -> u32 {
    let mut hash = 0i32;
    for unit in text.encode_utf16() {
        hash = hash.wrapping_mul(31).wrapping_add(unit as i32);
    }
    hash as u32
}

struct TickerGuard(Arc<AtomicBool>);
impl Drop for TickerGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

impl AutoSyncMpvAudioFallback for MpvSpotAudioSyncFallback {
    fn set_content(&self, content_type: Option<&str>, video_id: Option<&str>) {
        let armed = {
            let mut state = lock(&self.inner.state);
            state.content_type = content_type.map(str::to_string);
            state.video_id = video_id.map(str::to_string);
            state.armed
        };
        if armed {
            self.inner
                .engine
                .set_content(content_type.map(str::to_string), video_id.map(str::to_string));
        }
    }

    fn set_candidates(&self, candidates: Vec<AutoSyncSubtitleCandidate>) {
        let armed = {
            let mut state = lock(&self.inner.state);
            state.candidates = candidates.clone();
            state.armed
        };
        if armed {
            self.inner
                .engine
                .set_reference_subtitles(self.references(&candidates));
        }
    }

    fn set_applied_listener(&self, listener: Option<AppliedListener>) {
        lock(&self.inner.state).applied_listener = listener;
    }

    fn arm(&self) {
        self.stop(false);
        if !(self.inner.get_settings)().fallback_enabled {
            return;
        }
        self.inner.engine.set_enabled(true);
        self.inner.engine.set_sampling_mode(self.spot_sampling_mode());
        self.inner.engine.prepare_recognizer();
        let candidates = {
            let mut state = lock(&self.inner.state);
            if !state.armed {
                state.armed = true;
                self.inner
                    .engine
                    .set_content(state.content_type.clone(), state.video_id.clone());
            }
            state.candidates.clone()
        };
        self.inner
            .engine
            .set_reference_subtitles(self.references(&candidates));
        self.start_ticker();
    }

    fn disarm(&self) {
        self.stop(false);
    }

    fn take_over(&self, url: &str) -> bool {
        let settings = (self.inner.get_settings)();
        if !settings.fallback_enabled || !self.inner.engine.enabled() {
            self.disarm();
            return false;
        }
        if let Some(handle) = lock(&self.inner.take_over_job).take() {
            handle.abort();
        }
        if let Some(handle) = lock(&self.inner.switch_job).take() {
            handle.abort();
        }
        {
            let mut state = lock(&self.inner.state);
            let run = AutoSyncSyncedSubtitle::start(url);
            state.status_run = Some(run);
            state.active_url = Some(url.to_string());
        }
        let this = self.clone();
        let url = url.to_string();
        let handle = self.inner.runtime.spawn(async move {
            this.take_over_subtitle(&url).await;
        });
        *lock(&self.inner.take_over_job) = Some(handle.abort_handle());
        true
    }

    fn stop(&self, restore_original_on_mpv: bool) {
        if let Some(handle) = lock(&self.inner.take_over_job).take() {
            handle.abort();
        }
        if let Some(handle) = lock(&self.inner.switch_job).take() {
            handle.abort();
        }
        let status_run = {
            let mut state = lock(&self.inner.state);
            let run = state.status_run.take();
            state.applied_model = None;
            state.pending_status = None;
            state.lock_confirmed = false;
            run
        };
        AutoSyncSyncedSubtitle::end(status_run.as_ref());
        self.stop_ticker();
        let (previous_url, previous) = {
            let mut state = lock(&self.inner.state);
            let previous_url = state.active_url.clone();
            if !restore_original_on_mpv {
                state.active_url = None;
            }
            let previous = state.target.take();
            (previous_url, previous)
        };
        if let Some(previous) = previous {
            AutoSyncSyncedSubtitle::clear();
            if restore_original_on_mpv
                && previous_url.as_deref() == Some(previous.url.as_str())
                && previous.shown_path().is_some()
            {
                let this = self.clone();
                self.inner.runtime.spawn(async move {
                    this.show_original(&previous).await;
                });
            }
        }
        self.inner.engine.stop_session();
    }

    fn release(&self) {
        self.stop(false);
        if let Some(handle) = lock(&self.inner.settings_job).take() {
            handle.abort();
        }
        self.inner.engine.release();
    }
}

/// The AudioSync log hides every http(s) URL, whatever the scheme's case (fix review RSEC-02).
fn redact_audio_sync_log(message: &str) -> String {
    static URL: OnceLock<Regex> = OnceLock::new();
    URL.get_or_init(|| Regex::new(r"(?i)https?://[^\s]+").expect("url regex"))
        .replace_all(message, "<url>")
        .into_owned()
}

#[allow(clippy::too_many_arguments)]
pub fn create_desktop_audio_sync_fallback(
    runtime: tokio::runtime::Handle,
    host: Arc<dyn MpvSpotAudioSyncHost>,
    reader: Arc<dyn AudioSyncSpotReader>,
    recognizers: Option<Arc<dyn AudioSyncRecognizers>>,
    download_subtitle: SubtitleDownloader,
    source_url: &str,
    source_headers: Vec<(String, String)>,
    get_subtitle_headers: SubtitleHeadersFn,
    fetcher: SubtitleFetcher,
    get_settings: SettingsFn,
    settings_rx: tokio::sync::watch::Receiver<(bool, bool)>,
    log: LogFn,
) -> Option<MpvSpotAudioSyncFallback> {
    if !(get_settings)().fallback_enabled {
        return None;
    }
    let redacted_log: Arc<dyn Fn(&str) + Send + Sync> =
        Arc::new(move |message: &str| log(&redact_audio_sync_log(message)));
    Some(MpvSpotAudioSyncFallback::new(
        runtime,
        host,
        reader,
        recognizers,
        download_subtitle,
        source_url,
        source_headers,
        get_subtitle_headers,
        fetcher,
        get_settings,
        settings_rx,
        redacted_log,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    static HOLDER_TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    /// Fix review RSEC-02: the AudioSync log hides URLs whatever the scheme's case.
    #[test]
    fn audio_sync_log_hides_urls_in_any_case() {
        for line in [
            "sampling https://cdn.example.com/secret/movie.mkv",
            "sampling HTTPS://cdn.example.com/secret/movie.mkv",
            "subtitle Http://subs.example.com/secret.srt failed",
        ] {
            let redacted = redact_audio_sync_log(line);
            assert!(!redacted.contains("secret"), "{redacted}");
            assert!(redacted.contains("<url>"), "{redacted}");
        }
        assert_eq!(redact_audio_sync_log("speech model ready"), "speech model ready");
    }

    #[test]
    fn java_hash_hex_matches_kotlin_unsigned_format() {
        assert_eq!(format!("{:x}", java_hash("")), "0");
        assert_eq!(format!("{:x}", java_hash("abc")), "17862");
    }

    #[tokio::test]
    async fn synced_status_compare_and_set_matches_upstream() {
        let _guard = HOLDER_TEST_LOCK.lock().await;
        AutoSyncSyncedSubtitle::clear();
        let run = AutoSyncSyncedSubtitle::start("u1");
        assert_eq!(
            AutoSyncSyncedSubtitle::status().unwrap().state,
            Status::InProgress
        );
        AutoSyncSyncedSubtitle::mark("u1", Status::Synced);
        AutoSyncSyncedSubtitle::end(Some(&run));
        assert_eq!(AutoSyncSyncedSubtitle::status().unwrap().state, Status::Synced,);
        let run2 = AutoSyncSyncedSubtitle::start("u2");
        AutoSyncSyncedSubtitle::fail(Some(&run2));
        assert_eq!(AutoSyncSyncedSubtitle::status().unwrap().state, Status::Failed);
        AutoSyncSyncedSubtitle::clear();
        assert!(AutoSyncSyncedSubtitle::status().is_none());
    }

    #[tokio::test]
    async fn synced_status_notifies_subscribers_and_stale_end_is_silent() {
        let _guard = HOLDER_TEST_LOCK.lock().await;
        AutoSyncSyncedSubtitle::clear();
        let mut rx = AutoSyncSyncedSubtitle::subscribe();
        let run = AutoSyncSyncedSubtitle::start("u1");
        rx.changed().await.unwrap();
        let started = rx.borrow_and_update().clone().unwrap();
        assert_eq!(started.state, Status::InProgress);
        assert_eq!(started.url, "u1");
        AutoSyncSyncedSubtitle::mark_synced("u1");
        rx.changed().await.unwrap();
        assert_eq!(rx.borrow_and_update().clone().unwrap().state, Status::Synced);
        AutoSyncSyncedSubtitle::end(Some(&run));
        assert!(
            tokio::time::timeout(Duration::from_millis(50), rx.changed())
                .await
                .is_err(),
            "stale end must not notify"
        );
        AutoSyncSyncedSubtitle::clear();
        rx.changed().await.unwrap();
        assert!(rx.borrow_and_update().is_none());
    }

    struct DummyHost;
    impl MpvSpotAudioSyncHost for DummyHost {
        fn position_ms(&self) -> i64 {
            1_000
        }
        fn duration_ms(&self) -> i64 {
            60_000
        }
        fn is_playing(&self) -> bool {
            true
        }
        fn selected_audio_language(&self) -> Option<String> {
            None
        }
        fn replace_subtitle(&self, _replaced_url: &str, _path: &str) {}
        fn write_subtitle_file(
            &self,
            _file_name: String,
            _stale_prefix: String,
            _content: String,
        ) -> BoxFuture<'static, Option<String>> {
            Box::pin(async { Some("copy.srt".to_string()) })
        }
    }
    struct DummyReader;
    impl AudioSyncSpotReader for DummyReader {
        fn is_unmetered(&self) -> bool {
            true
        }
        fn read(
            &self,
            _request: &crate::audiosync::spot::AudioSyncSpotRequest,
            _sink: &dyn crate::audiosync::spot::AudioSyncSpotSink,
        ) -> crate::audiosync::spot::AudioSyncSpotResult {
            crate::audiosync::spot::AudioSyncSpotResult {
                sampled: 0,
                bytes: 0,
                failure: None,
            }
        }
    }

    struct FileHost {
        dir: std::path::PathBuf,
        replaced: Arc<Mutex<Vec<String>>>,
    }

    impl MpvSpotAudioSyncHost for FileHost {
        fn position_ms(&self) -> i64 {
            1_000
        }
        fn duration_ms(&self) -> i64 {
            60_000
        }
        fn is_playing(&self) -> bool {
            true
        }
        fn selected_audio_language(&self) -> Option<String> {
            None
        }
        fn replace_subtitle(&self, _replaced_url: &str, path: &str) {
            self.replaced.lock().unwrap().push(path.to_string());
        }
        fn write_subtitle_file(
            &self,
            file_name: String,
            _stale_prefix: String,
            content: String,
        ) -> BoxFuture<'static, Option<String>> {
            let path = self.dir.join(file_name);
            let result = std::fs::write(&path, content)
                .ok()
                .map(|()| path.to_string_lossy().into_owned());
            Box::pin(async move { result })
        }
    }

    #[test]
    fn settings_watch_disables_once_and_keeps_disable_only_semantics() {
        let _guard = HOLDER_TEST_LOCK.blocking_lock();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let (tx, rx) = tokio::sync::watch::channel((true, true));
        let fallback = MpvSpotAudioSyncFallback::new(
            runtime.handle().clone(),
            Arc::new(DummyHost),
            Arc::new(DummyReader),
            None,
            Arc::new(|_| Box::pin(async { Err("unused".to_string()) })),
            "https://example.com/film.mkv",
            Vec::new(),
            Arc::new(|_| Vec::new()),
            Arc::new(|_, _, _| Box::pin(async { Err("unused".to_string()) })),
            Arc::new(|| AudioSyncSettings {
                fallback_enabled: true,
                ..AudioSyncSettings::default()
            }),
            rx,
            Arc::new(|_| {}),
        );
        assert!(fallback.inner.engine.enabled());
        tx.send((true, false)).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while fallback.inner.engine.enabled() && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!fallback.inner.engine.enabled());
        // Re-enabling does not re-enable the engine until a new fallback is created.
        tx.send((true, true)).unwrap();
        std::thread::sleep(Duration::from_millis(50));
        assert!(!fallback.inner.engine.enabled());
        fallback.release();
    }
    #[test]
    fn status_from_asr_worker_thread_reaches_ticker_state() {
        let _guard = HOLDER_TEST_LOCK.blocking_lock();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let (_tx, rx) = tokio::sync::watch::channel((true, true));
        let fallback = MpvSpotAudioSyncFallback::new(
            runtime.handle().clone(),
            Arc::new(DummyHost),
            Arc::new(DummyReader),
            None,
            Arc::new(|_| Box::pin(async { Err("unused".to_string()) })),
            "https://example.com/film.mkv",
            Vec::new(),
            Arc::new(|_| Vec::new()),
            Arc::new(|_, _, _| Box::pin(async { Err("unused".to_string()) })),
            Arc::new(|| AudioSyncSettings {
                fallback_enabled: true,
                ..AudioSyncSettings::default()
            }),
            rx,
            Arc::new(|_| {}),
        );
        {
            let mut state = lock(&fallback.inner.state);
            state.target = Some(Arc::new(Target::new("u1", "body", "u1")));
            state.active_url = Some("u1".to_string());
        }
        let worker = fallback.clone();
        std::thread::spawn(move || {
            worker.on_status(AudioSyncStatus::Synced {
                offset_ms: 120,
                rate_corrected: false,
            });
        })
        .join()
        .unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        let mut received = None;
        while std::time::Instant::now() < deadline {
            received = lock(&fallback.inner.state).pending_status.take();
            if received.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(matches!(received, Some(AudioSyncStatus::Synced { .. })));
        fallback.release();
    }

    #[test]
    fn status_from_plain_thread_marks_chip_synced_after_next_tick() {
        let _guard = HOLDER_TEST_LOCK.blocking_lock();
        AutoSyncSyncedSubtitle::clear();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let (_tx, rx) = tokio::sync::watch::channel((true, true));
        let logs = Arc::new(Mutex::new(Vec::<String>::new()));
        let logs_for_fallback = logs.clone();
        let fallback = MpvSpotAudioSyncFallback::new(
            runtime.handle().clone(),
            Arc::new(DummyHost),
            Arc::new(DummyReader),
            None,
            Arc::new(|_| Box::pin(async { Err("unused".to_string()) })),
            "https://example.com/film.mkv",
            Vec::new(),
            Arc::new(|_| Vec::new()),
            Arc::new(|_, _, _| Box::pin(async { Err("unused".to_string()) })),
            Arc::new(|| AudioSyncSettings {
                fallback_enabled: true,
                ..AudioSyncSettings::default()
            }),
            rx,
            Arc::new(move |line| logs_for_fallback.lock().unwrap().push(line.to_string())),
        );
        {
            let mut state = lock(&fallback.inner.state);
            let subtitle_body = (1..=20)
                .map(|index| {
                    let start = index * 2;
                    let end = start + 1;
                    format!("{index}\n00:00:{start:02},000 --> 00:00:{end:02},000\nLine {index}\n")
                })
                .collect::<Vec<_>>()
                .join("\n");
            state.target = Some(Arc::new(Target::new("u1", &subtitle_body, "u1")));
            state.active_url = Some("u1".to_string());
        }
        fallback.inner.engine.start_session(
            "u1",
            (1..=20)
                .map(|index| (index * 2_000, index * 2_000 + 1_000, format!("Line {index}")))
                .collect(),
        );
        fallback.inner.engine.test_set_model(SubtitleSyncModel::new(vec![
            crate::audiosync::tracker::SubtitleSyncSegment::new(0, 1.0, 1_000.0),
        ]));
        fallback.start_ticker();
        let run = AutoSyncSyncedSubtitle::start("u1");
        let worker = fallback.clone();
        std::thread::spawn(move || {
            worker.on_status(AudioSyncStatus::Synced {
                offset_ms: 1_000,
                rate_corrected: false,
            });
        })
        .join()
        .unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while AutoSyncSyncedSubtitle::status().is_none_or(|status| status.state != Status::Synced)
            && std::time::Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(
            AutoSyncSyncedSubtitle::status().unwrap().state,
            Status::Synced,
            "status={:?} logs={:?}",
            AutoSyncSyncedSubtitle::status(),
            *logs.lock().unwrap()
        );
        assert_ne!(AutoSyncSyncedSubtitle::status().unwrap(), run);
        assert!(lock(&fallback.inner.state).lock_confirmed);
        assert!(
            logs.lock()
                .unwrap()
                .iter()
                .any(|line| line == "AutoSync chip marked synced"),
            "{:?}",
            *logs.lock().unwrap()
        );
        fallback.release();
        AutoSyncSyncedSubtitle::clear();
    }

    #[test]
    fn context_updates_are_forwarded_to_the_cached_fallback() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let (_tx, rx) = tokio::sync::watch::channel((true, true));
        let fallback = MpvSpotAudioSyncFallback::new(
            runtime.handle().clone(),
            Arc::new(DummyHost),
            Arc::new(DummyReader),
            None,
            Arc::new(|_| Box::pin(async { Err("unused".to_string()) })),
            "https://example.com/film.mkv",
            Vec::new(),
            Arc::new(|_| Vec::new()),
            Arc::new(|_, _, _| Box::pin(async { Err("unused".to_string()) })),
            Arc::new(|| AudioSyncSettings {
                fallback_enabled: true,
                ..AudioSyncSettings::default()
            }),
            rx,
            Arc::new(|_| {}),
        );
        fallback.set_content(Some("tv"), Some("episode-1"));
        fallback.set_candidates(vec![AutoSyncSubtitleCandidate {
            url: "https://example.com/sub.srt".into(),
            language: "pt".into(),
            name: Some("Portuguese".into()),
            headers: Vec::new(),
        }]);
        fallback.set_applied_listener(Some(Arc::new(|_, _| {})));
        let state = lock(&fallback.inner.state);
        assert_eq!(state.content_type.as_deref(), Some("tv"));
        assert_eq!(state.video_id.as_deref(), Some("episode-1"));
        assert_eq!(state.candidates.len(), 1);
        assert_eq!(state.candidates[0].url, "https://example.com/sub.srt");
        assert!(state.applied_listener.is_some());
        drop(state);
        fallback.release();
    }

    #[test]
    fn stop_restoring_original_writes_a_file_that_exists() {
        let _guard = HOLDER_TEST_LOCK.blocking_lock();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let dir = std::env::temp_dir().join(format!("nuvio-autosync-restore-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let replaced = Arc::new(Mutex::new(Vec::new()));
        let host = Arc::new(FileHost {
            dir: dir.clone(),
            replaced: replaced.clone(),
        });
        let (_tx, rx) = tokio::sync::watch::channel((true, true));
        let fallback = MpvSpotAudioSyncFallback::new(
            runtime.handle().clone(),
            host,
            Arc::new(DummyReader),
            None,
            Arc::new(|_| Box::pin(async { Err("unused".to_string()) })),
            "https://example.com/film.mkv",
            Vec::new(),
            Arc::new(|_| Vec::new()),
            Arc::new(|_, _, _| Box::pin(async { Err("unused".to_string()) })),
            Arc::new(|| AudioSyncSettings {
                fallback_enabled: true,
                ..AudioSyncSettings::default()
            }),
            rx,
            Arc::new(|_| {}),
        );
        let old = dir.join("old.srt");
        std::fs::write(&old, "old").unwrap();
        {
            let mut state = lock(&fallback.inner.state);
            let target = Arc::new(Target::new(
                "https://example.com/sub.srt",
                "1\n00:00:01,000 --> 00:00:02,000\nHello\n",
                "https://example.com/sub.srt",
            ));
            target.set_shown_path(Some(old.to_string_lossy().into_owned()));
            state.target = Some(target);
            state.active_url = Some("https://example.com/sub.srt".to_string());
        }
        fallback.stop(true);
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while replaced.lock().unwrap().is_empty() && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        let paths = replaced.lock().unwrap().clone();
        assert_eq!(paths.len(), 1);
        assert!(std::path::Path::new(&paths[0]).is_file());
        fallback.release();
        AutoSyncSyncedSubtitle::clear();
        let _ = std::fs::remove_dir_all(dir);
    }

    fn file_fallback(
        runtime: &tokio::runtime::Runtime,
        dir: std::path::PathBuf,
        replaced: Arc<Mutex<Vec<String>>>,
        body: Option<String>,
    ) -> MpvSpotAudioSyncFallback {
        let (tx, rx) = tokio::sync::watch::channel((true, true));
        std::mem::forget(tx);
        MpvSpotAudioSyncFallback::new(
            runtime.handle().clone(),
            Arc::new(FileHost { dir, replaced }),
            Arc::new(DummyReader),
            None,
            Arc::new(|_| Box::pin(async { Err("unused".to_string()) })),
            "https://example.com/film.mkv",
            Vec::new(),
            Arc::new(|_| Vec::new()),
            Arc::new(move |_, _, _| {
                let body = body.clone();
                Box::pin(async move { body.ok_or_else(|| "subtitle HTTP 503".to_string()) })
            }),
            Arc::new(|| AudioSyncSettings {
                fallback_enabled: true,
                ..AudioSyncSettings::default()
            }),
            rx,
            Arc::new(|_| {}),
        )
    }

    /// Upstream `takeOverSubtitle` (`MpvSpotAudioSyncFallback.kt:221-238`): a failed download is
    /// `body = null`, so the run is marked failed and the fallback disarms.
    #[test]
    fn takeover_download_failure_marks_failed_and_disarms() {
        let _guard = HOLDER_TEST_LOCK.blocking_lock();
        AutoSyncSyncedSubtitle::clear();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let dir = std::env::temp_dir().join(format!("nuvio-takeover-fail-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let fallback = file_fallback(&runtime, dir.clone(), Arc::new(Mutex::new(Vec::new())), None);
        fallback.arm();
        assert!(fallback.take_over("https://example.com/sub.srt"));
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while AutoSyncSyncedSubtitle::status().is_some_and(|run| run.state == Status::InProgress)
            && std::time::Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(10));
        }
        std::thread::sleep(Duration::from_millis(50));
        let status = AutoSyncSyncedSubtitle::status().map(|run| run.state);
        let ticker_running = fallback.inner.ticker_active.load(Ordering::SeqCst);
        let active = lock(&fallback.inner.state).active_url.clone();
        fallback.release();
        AutoSyncSyncedSubtitle::clear();
        let _ = std::fs::remove_dir_all(dir);
        assert_eq!(
            (status, ticker_running, active),
            (Some(Status::Failed), false, None)
        );
    }

    /// Port of `SyncModelTimeMappingTest.syncModelMappingRetimesSrtAndHidesCutLines`.
    #[test]
    fn sync_model_mapping_retimes_srt_and_hides_cut_lines() {
        use crate::audiosync::tracker::SubtitleSyncSegment;
        let body = "1\n00:00:10,000 --> 00:00:12,000\nBefore the cut\n\n2\n00:00:20,000 --> 00:00:22,500\nAfter the cut";
        let model = SubtitleSyncModel::new(vec![
            SubtitleSyncSegment::new(0, 1.0, 2_000.0),
            SubtitleSyncSegment::new(15_000, 1.0, 5_000.0),
        ]);
        let retimed = retime(body, &SyncModelTimeMapping::new(model)).expect("retimed");
        assert!(retimed.contains("00:00:12,000 --> 00:00:14,000"), "{retimed}");
        assert!(retimed.contains("00:00:25,000 --> 00:00:27,500"), "{retimed}");
        assert!(retimed.contains("Before the cut") && retimed.contains("After the cut"));

        let cut = SubtitleSyncModel::new(vec![
            SubtitleSyncSegment::new(0, 1.0, 0.0),
            SubtitleSyncSegment::new(15_000, 1.0, -10_000.0),
        ]);
        let mapping = SyncModelTimeMapping::new(cut);
        assert_eq!(mapping.map_start_ms(20_000), 0);
        assert_eq!(mapping.map_end_ms(21_000), 1);
        assert_eq!(mapping.map_start_ms(30_000), 20_000);
    }

    /// Upstream `apply` (`MpvSpotAudioSyncFallback.kt:308-315`) retimes every timestamp through
    /// `SyncModelTimeMapping(model)`, so ASS signs move with the dialogue.
    #[test]
    fn audio_apply_moves_ass_signs_with_the_model() {
        use crate::audiosync::tracker::SubtitleSyncSegment;
        let _guard = HOLDER_TEST_LOCK.blocking_lock();
        AutoSyncSyncedSubtitle::clear();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let dir = std::env::temp_dir().join(format!("nuvio-apply-signs-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let replaced = Arc::new(Mutex::new(Vec::new()));
        let fallback = file_fallback(&runtime, dir.clone(), replaced.clone(), None);
        let mut body = String::from(
            "[Script Info]\nScriptType: v4.00+\n\n[V4+ Styles]\nFormat: Name, Fontname, Alignment\nStyle: Default,Arial,2\nStyle: Signs,Arial,8\n\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n",
        );
        for index in 0..30 {
            let start = 10 + index * 10;
            body += &format!(
                "Dialogue: 0,0:{:02}:{:02}.00,0:{:02}:{:02}.00,Default,,0,0,0,,Line {index}\n",
                start / 60,
                start % 60,
                (start + 2) / 60,
                (start + 2) % 60
            );
        }
        // A sign 5 s away from any dialogue boundary.
        body += "Dialogue: 0,0:00:15.00,0:00:17.00,Signs,,0,0,0,,{\\pos(10,10)}SIGN\n";
        let url = "https://example.com/sub.ass";
        let target = Arc::new(Target::new(url, &body, url));
        {
            let mut state = lock(&fallback.inner.state);
            state.target = Some(target.clone());
            state.active_url = Some(url.to_string());
        }
        let model = SubtitleSyncModel::new(vec![SubtitleSyncSegment::new(0, 1.0, 2_000.0)]);
        runtime.block_on(fallback.apply(&target, Some(model)));
        let written = replaced.lock().unwrap().last().cloned().expect("copy written");
        let text = std::fs::read_to_string(&written).unwrap();
        fallback.release();
        let _ = std::fs::remove_dir_all(dir);
        let sign = text
            .lines()
            .find(|line| line.contains("SIGN"))
            .unwrap()
            .to_string();
        let first = text
            .lines()
            .find(|line| line.contains("Line 0"))
            .unwrap()
            .to_string();
        assert!(
            first.contains("0:00:12.00,0:00:14.00"),
            "dialogue moved +2 s: {first}"
        );
        assert!(
            sign.contains("0:00:17.00,0:00:19.00"),
            "the sign moves +2 s too: {sign}"
        );
    }
}
