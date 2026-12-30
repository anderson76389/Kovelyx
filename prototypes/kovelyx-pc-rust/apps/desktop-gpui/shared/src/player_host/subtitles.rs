use super::{PlayerHost, lock, track_id_for_index};
use futures::{StreamExt, stream};
use nuvio_addons::subtitles::{download_with_headers, requests};
use nuvio_core::MpvTrack;
use nuvio_core::streams::{AddonSubtitle, StreamBehaviorHints, StreamSubtitle};
use nuvio_player::audiosync::spot::BoxFuture;
use nuvio_player::autosync::{
    AnalysisOutcome, AutoSyncMpvAudioFallback, AutoSyncSubtitleCandidate, AutoSyncSyncedRun,
    AutoSyncSyncedSubtitle, CancelToken, CandidateProvider, MpvSpotAudioSyncFallback, MpvSpotAudioSyncHost,
    Scope, Status, TimelineRequest, create_desktop_audio_sync_fallback, download_subtitle_body,
    find_timeline_retime, retime_resolved, retimed_extension,
};
use nuvio_player::languages::{
    audio_option, normalize_language_code, preferred_audio_targets, preferred_subtitle_targets,
    subtitle_option,
};
use nuvio_player::subtitle_cues::{Cue, nearest};
use nuvio_player::subtitle_selection::{LanguagePreferences, SubtitleSelection, SubtitleSelectionLabels};
use nuvio_player::track_selection::persisted::{
    PersistedSubtitleType, PersistedTrackPreference, find_persisted_addon_subtitle,
    find_persisted_audio_track, find_persisted_subtitle_track, infer_forced_subtitle_track,
    persisted_addon_subtitle_url_for_item, subtitle_preference_item_id,
};
use nuvio_player::track_selection::{self, startup};
use nuvio_player::NativePlayer;
use nuvio_trackers::WatchProgressPlaybackSession;
use serde_json::json;
use std::collections::HashSet;
use std::io::Write;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use tauri::{AppHandle, Manager};
use tempfile::NamedTempFile;

const TRACK_PREFERENCE_KEY_PREFIX: &str = "player_track_preference|";

#[derive(Default)]
pub(super) struct State {
    items: Vec<AddonSubtitle>,
    loading: bool,
    generation: u64,
    selected_index: Option<usize>,
    selected_file: Option<NamedTempFile>,
    /// Original subtitle temp files kept alive while the audio fallback may still restore or
    /// replace the mpv subtitle pointing at their path.
    retired_files: Vec<NamedTempFile>,
    sync: Capture,
    source: String,
    headers: Vec<(String, String)>,
    list_preferences: LanguagePreferences,
    preferred_audio_targets: Vec<String>,
    startup_targets: Vec<String>,
    preferred_language: String,
    use_forced_subtitles: bool,
    autosync_enabled: bool,
    preferences_loaded: bool,
    applied: bool,
    user_explicit: bool,
    user_explicit_audio: bool,
    preferred_audio_applied: bool,
    alang_sent: bool,
    scanned: bool,
    startup_autosync_claimed: bool,
    last_audio_index: Option<i32>,
    last_playback_loading: Option<bool>,
    content_id: Option<String>,
    item_id: Option<String>,
    content_type: Option<String>,
    video_id: Option<String>,
    persisted: Option<PersistedTrackPreference>,
    restore_applied: bool,
    audio_restored: bool,
    server_subtitle_selected: bool,
    audio_fallback: Option<MpvSpotAudioSyncFallback>,
    autosync_cancel: RunCancel,
}

/// The token of the AutoSync search running for the current generation. Replacing it (a new
/// generation, a new source or a new `State` when the player opens or closes) cancels the search
/// at its next check, like `AutoSyncMpvCoordinator.cancel` (`AutoSyncMpvCoordinator.kt:87-92`).
#[derive(Default)]
struct RunCancel(Option<CancelToken>);

impl Drop for RunCancel {
    fn drop(&mut self) {
        if let Some(token) = self.0.take() {
            token.cancel();
        }
    }
}

impl State {
    pub(super) fn memory_stats(&self) -> (usize, usize) {
        let mut bytes = 0usize;
        for item in &self.items {
            bytes += item.id.len()
                + item.url.len()
                + item.language.len()
                + item.display.len()
                + item.source.len()
                + item.label.as_ref().map_or(0, String::len)
                + item.title.as_ref().map_or(0, String::len)
                + 96;
        }
        bytes += self.sync.cues.len() * std::mem::size_of::<Cue>();
        if let Some(file) = &self.selected_file
            && let Ok(metadata) = file.as_file().metadata()
        {
            bytes += metadata.len() as usize;
        }
        for file in &self.retired_files {
            if let Ok(metadata) = file.as_file().metadata() {
                bytes += metadata.len() as usize;
            }
        }
        (self.items.len(), bytes)
    }
}

#[derive(Default)]
struct Capture {
    position: Option<i64>,
    cues: Vec<Cue>,
    pending: Option<std::sync::Arc<()>>,
    error: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AttachMode {
    Manual,
    StartupAutoSync,
    RestoredAutoSync,
    NoAutoSync,
}

enum PendingAction {
    Disable {
        had_external: bool,
    },
    SelectTrack {
        id: i32,
        had_external: bool,
    },
    AttachAddon {
        index: usize,
        mode: AttachMode,
    },
    AttachRestoredUrl {
        url: String,
        language: String,
        auto_sync: bool,
    },
}

struct LoadedPreferences {
    list_preferences: LanguagePreferences,
    preferred_audio_targets: Vec<String>,
    startup_targets: Vec<String>,
    preferred_language: String,
    use_forced_subtitles: bool,
    autosync_enabled: bool,
}

impl LoadedPreferences {
    fn from_settings(
        settings: &crate::api::SubtitleSettings,
        audio: &crate::api::AudioSettings,
        autosync_enabled: bool,
        device_languages: &[String],
    ) -> Self {
        let preferred_language = normalize_language_code(&settings.preferred_language)
            .unwrap_or_else(|| subtitle_option::NONE.into());
        let list_targets = preferred_subtitle_targets(
            &settings.preferred_language,
            settings.secondary_language.as_deref(),
            device_languages,
        );
        let startup_targets =
            if preferred_language == subtitle_option::NONE || preferred_language == subtitle_option::FORCED {
                Vec::new()
            } else {
                list_targets.clone()
            };
        let audio_targets = preferred_audio_targets(
            &audio.preferred_language,
            audio.secondary_language.as_deref(),
            device_languages,
            None,
        );
        Self {
            list_preferences: LanguagePreferences {
                targets: list_targets,
                show_only: settings.show_only_preferred_languages,
            },
            preferred_audio_targets: audio_targets,
            startup_targets,
            preferred_language,
            use_forced_subtitles: settings.use_forced_subtitles,
            autosync_enabled,
        }
    }
}

impl State {
    /// A new subtitle generation: results of older runs are dropped (`autosync_run_is_current`)
    /// and the running search is cancelled.
    fn next_generation(&mut self) -> u64 {
        self.autosync_cancel = RunCancel::default();
        self.generation += 1;
        self.generation
    }

    fn apply_preferences(&mut self, loaded: LoadedPreferences) {
        self.list_preferences = loaded.list_preferences;
        self.preferred_audio_targets = loaded.preferred_audio_targets;
        self.startup_targets = loaded.startup_targets;
        self.preferred_language = loaded.preferred_language;
        self.use_forced_subtitles = loaded.use_forced_subtitles;
        self.autosync_enabled = loaded.autosync_enabled;
        self.preferences_loaded = true;
    }

    /// Port of `maybeAutoSyncPreferredSubtitleAtStart` gate (`claimStartupRun`).
    fn claim_startup_autosync(&mut self) -> bool {
        if self.user_explicit || self.startup_autosync_claimed {
            return false;
        }
        if self.preferred_language.is_empty()
            || self.preferred_language == subtitle_option::NONE
            || self.preferred_language == subtitle_option::FORCED
        {
            return false;
        }
        self.startup_autosync_claimed = true;
        true
    }

    /// Port of `maybeAutoSyncRestoredSubtitleAtStart` gate (`claimStartupRun`).
    fn claim_restored_autosync(&mut self) -> bool {
        if self.startup_autosync_claimed {
            return false;
        }
        self.startup_autosync_claimed = true;
        true
    }
}

fn track_preference_key(content_id: &str) -> Option<String> {
    let trimmed = content_id.trim();
    (!trimmed.is_empty()).then(|| format!("{TRACK_PREFERENCE_KEY_PREFIX}{trimmed}"))
}

fn load_track_preference(api: &crate::api::ApiState, content_id: &str) -> Option<PersistedTrackPreference> {
    let key = track_preference_key(content_id)?;
    let raw = api.get_setting(&key).ok()??;
    let pref: PersistedTrackPreference = serde_json::from_str(&raw).ok()?;
    (!pref.is_empty()).then_some(pref)
}

fn update_track_preference(
    api: &crate::api::ApiState,
    content_id: &str,
    update: impl FnOnce(&mut PersistedTrackPreference),
) {
    let Some(key) = track_preference_key(content_id) else {
        return;
    };
    let mut current = load_track_preference(api, content_id).unwrap_or_default();
    update(&mut current);
    if let Ok(json) = serde_json::to_string(&current) {
        let _ = api.set_setting(&key, &json);
    }
}

/// The persisted title audio preference and the preferred-language targets used by
/// `applyPreferredServerAudioTrack`.
pub(super) fn server_audio_preferences(
    api: &crate::api::ApiState,
    progress: &nuvio_trackers::WatchProgressPlaybackSession,
) -> (Option<PersistedTrackPreference>, Vec<String>) {
    let loaded = load_preferences(api);
    let content_id = non_blank(&progress.parent_meta_id).or_else(|| non_blank(&progress.video_id));
    let preference = content_id
        .as_deref()
        .and_then(|id| load_track_preference(api, id));
    (preference, loaded.preferred_audio_targets)
}

fn load_preferences(api: &crate::api::ApiState) -> LoadedPreferences {
    let settings = crate::api::load_subtitle_settings(api).unwrap_or_else(|_| crate::api::SubtitleSettings {
        preferred_language: subtitle_option::NONE.into(),
        secondary_language: None,
        strip_sdh: false,
        use_forced_subtitles: true,
        show_only_preferred_languages: false,
        has_preferred_language: false,
    });
    let audio = crate::api::load_audio_settings(api)
        .unwrap_or_else(|_| crate::api::AudioSettings::with_languages(audio_option::DEVICE.into(), None));
    let autosync = crate::api::load_autosync_preferences(api).unwrap_or_default();
    let device_languages = nuvio_platform::device_language_tags();
    LoadedPreferences::from_settings(&settings, &audio, autosync.enabled, &device_languages)
}

fn to_selection_track(track: &MpvTrack) -> track_selection::Track {
    let label = (!track.label.trim().is_empty()).then(|| track.label.clone());
    let language = (!track.language.trim().is_empty()).then(|| track.language.clone());
    let forced = infer_forced_subtitle_track(
        label.as_deref(),
        language.as_deref(),
        Some(track.id.as_str()),
        track.forced,
    );
    track_selection::Track {
        id: track.id.clone(),
        label,
        language,
        forced,
    }
}

fn addon_display(item: &AddonSubtitle) -> String {
    let display = item.display.trim();
    if !display.is_empty() {
        return display.to_owned();
    }
    item.title
        .as_deref()
        .or(item.label.as_deref())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(item.id.as_str())
        .to_string()
}

fn to_selection_addon(item: &AddonSubtitle) -> track_selection::AddonSubtitle {
    track_selection::AddonSubtitle {
        id: item.id.clone(),
        url: item.url.clone(),
        language: item.language.clone(),
        display: addon_display(item),
        addon_name: item.source.clone(),
    }
}

fn is_http_source(source: &str) -> bool {
    let lower = source.to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

fn should_start_autosync(preferences_enabled: bool, source: &str) -> bool {
    preferences_enabled && is_http_source(source)
}

/// The `torrent://` sentinel of a P2P stream whose local HTTP URL is not known yet
/// (`p2pResolvedSourceUrl == null`).
fn is_unresolved_p2p_source(source: &str) -> bool {
    source.starts_with("torrent://")
}

/// `p2pResolvedSourceUrl = localUrl` with `activeSourceHeaders = emptyMap()`
/// (`PlayerScreenRuntimeEffects.kt:219-225`): AutoSync and the audio fallback use the local HTTP
/// URL from now on. Returns the fallback built for the previous source, which the caller
/// releases like the disposed surface's coordinator.
fn resolve_p2p_source(state: &mut State, url: &str) -> Option<MpvSpotAudioSyncFallback> {
    state.source = url.to_string();
    state.headers = Vec::new();
    state.scanned = false;
    state.last_playback_loading = None;
    state.autosync_cancel = RunCancel::default();
    state.audio_fallback.take()
}

fn begin_audio_sync(fallback: Option<&dyn AutoSyncMpvAudioFallback>, url: &str) -> AutoSyncSyncedRun {
    if let Some(fallback) = fallback {
        fallback.arm();
    }
    AutoSyncSyncedSubtitle::start(url)
}

/// `activeJob.invokeOnCompletion { AutoSyncSyncedSubtitle.end(statusRun) }`.
struct AutoSyncRunGuard(Option<AutoSyncSyncedRun>);

impl Drop for AutoSyncRunGuard {
    fn drop(&mut self) {
        AutoSyncSyncedSubtitle::end(self.0.as_ref());
    }
}

fn should_audio_take_over(
    fallback: Option<&dyn AutoSyncMpvAudioFallback>,
    url: &str,
    status: Status,
    replacement_present: bool,
    subtitle_available: bool,
) -> bool {
    if replacement_present || matches!(status, Status::NotNeeded | Status::Synced) || !subtitle_available {
        return false;
    }
    fallback.is_some_and(|fallback| fallback.take_over(url))
}

/// The AutoSync state shown for the selected add-on subtitle: only a status for that subtitle's URL
/// counts (`PlayerScreenRuntimeUi.kt:1863-1865`, `AutoSyncSyncedLabel.kt:135-137`).
fn autosync_chip_state(
    status: Option<&AutoSyncSyncedRun>,
    selected_addon_url: Option<&str>,
) -> Option<Status> {
    let selected_addon_url = selected_addon_url?;
    status
        .filter(|run| run.url == selected_addon_url)
        .map(|run| run.state)
}

/// `isAutoSynced = option.id == selectedOptionId && syncState == SYNCED` for add-on options only
/// (`PlayerScreenRuntimeUi.kt:1943`, `AutoSyncSyncedLabel.kt:100-103`): embedded tracks never get
/// the chip.
fn mark_auto_synced(
    options: &mut [nuvio_player::subtitle_selection::SubtitleOptionItem],
    state: Option<Status>,
) {
    for option in options {
        option.is_auto_synced = option.kind == "addon" && option.is_selected && state == Some(Status::Synced);
    }
}

fn status_resets_subtitle_delay(status: Status) -> bool {
    matches!(status, Status::Synced | Status::NotNeeded)
}

fn autosync_run_is_current(session_matches: bool, generation_matches: bool, status: Option<Status>) -> bool {
    session_matches && generation_matches && status == Some(Status::InProgress)
}

/// Manual delay changes (and applying a cue, which calls `setSubtitleDelay`) cancel AutoSync; the
/// AutoSync capture itself does not.
pub(super) fn control_cancels_alignment(name: &str) -> bool {
    matches!(
        name,
        "subtitleDelayDelta" | "subtitleDelayReset" | "subtitleAutoSyncCue"
    )
}

fn audio_sync_selected_index(items: &[AddonSubtitle], url: &str) -> Option<usize> {
    items.iter().position(|item| item.url == url)
}

/// Updates the shell selection for a different audio candidate without dropping the original
/// temp file of the currently selected subtitle. Same-URL applies keep `selected_file` intact.
fn apply_audio_sync_candidate_selection(state: &mut State, url: &str) -> bool {
    let Some(index) = audio_sync_selected_index(&state.items, url) else {
        return false;
    };
    if state.selected_index == Some(index) {
        return false;
    }
    if let Some(file) = state.selected_file.take() {
        state.retired_files.push(file);
    }
    state.selected_index = Some(index);
    state.sync = Capture::default();
    true
}

fn audio_sync_candidates(app: &AppHandle, items: &[AddonSubtitle]) -> Vec<AutoSyncSubtitleCandidate> {
    let host = app.state::<PlayerHost>();
    items
        .iter()
        .map(|item| AutoSyncSubtitleCandidate {
            url: item.url.clone(),
            language: item.language.clone(),
            name: item
                .label
                .clone()
                .or_else(|| item.title.clone())
                .or_else(|| Some(item.display.clone())),
            headers: host.subtitle_headers(&item.url),
        })
        .collect()
}

fn audio_sync_applied_listener(app: AppHandle) -> nuvio_player::autosync::AppliedListener {
    Arc::new(move |url, delay_ms| {
        let host = app.state::<PlayerHost>();
        let session = host.session.load(Ordering::SeqCst);
        if let Some(sender) = lock(&host.styling).as_ref() {
            let _ = sender.send(super::styling::Event::Delay(delay_ms));
        }
        let (changed, persist) = {
            let mut state = lock(&host.subtitles);
            let Some(_index) = audio_sync_selected_index(&state.items, url) else {
                return;
            };
            let changed = apply_audio_sync_candidate_selection(&mut state, url);
            let persist = state.user_explicit.then(|| {
                audio_sync_selected_index(&state.items, url).and_then(|index| {
                    state
                        .items
                        .get(index)
                        .cloned()
                        .map(|item| (state.content_id.clone(), state.item_id.clone(), item))
                })
            });
            (changed, persist.flatten())
        };
        if changed {
            host.rebuild_controls_only(session);
        }
        if let Some((content_id, item_id, item)) = persist {
            host.persist_addon_subtitle(&app, content_id.as_deref(), item_id.as_deref(), &item);
        }
    })
}

fn bind_audio_fallback(
    fallback: &MpvSpotAudioSyncFallback,
    app: &AppHandle,
    content_type: Option<&str>,
    video_id: Option<&str>,
    items: &[AddonSubtitle],
) {
    fallback.set_content(content_type, video_id);
    fallback.set_candidates(audio_sync_candidates(app, items));
    fallback.set_applied_listener(Some(audio_sync_applied_listener(app.clone())));
}

/// The live add-on subtitle list as AutoSync candidates (`alternativeSubtitlesProvider =
/// { candidates }`, kept current by `BindAutoSyncRuntimeEffects`).
fn autosync_candidate_provider(app: AppHandle) -> CandidateProvider {
    Arc::new(move || {
        let items = lock(&app.state::<PlayerHost>().subtitles).items.clone();
        audio_sync_candidates(&app, &items)
    })
}

/// Port of `searchAfterSelectedFailed` (`AutoSyncRunPolicy.kt:15-22`).
fn search_after_selected_failed(scope: Scope, outcome: Option<AnalysisOutcome>) -> bool {
    scope == Scope::SelectedThenSearch
        && outcome != Some(AnalysisOutcome::NoSubtitleTracks)
        && outcome != Some(AnalysisOutcome::NoUsableReference)
}

/// What one `AutoSyncMpvCoordinator.start` run needs once the original subtitle is shown.
struct AutoSyncJob {
    session: u64,
    generation: u64,
    url: String,
    language: String,
    scope: Scope,
    source: String,
    source_headers: Vec<(String, String)>,
    preferences: nuvio_player::autosync::Preferences,
    root: std::path::PathBuf,
    http: nuvio_net::HttpClient,
}

/// The `AutoSyncMpvCoordinator.start` job (`AutoSyncMpvCoordinator.kt:130-209`): the audio
/// fallback is armed, `findTimelineRetime` runs (the restored subtitle first, then a search when
/// it does not fit), and the result replaces the original, keeps it within the tolerance, or
/// hands it to the audio fallback.
async fn run_autosync_job(app: AppHandle, job: AutoSyncJob) {
    let host = app.state::<PlayerHost>();
    // `EmbeddedSubtitleTimelineLoader.prefetch` (`AutoSyncMpvCoordinator.kt:133`).
    nuvio_player::autosync::prefetch_embedded_index(
        tauri::async_runtime::handle().inner(),
        &job.source,
        &job.source_headers,
    );
    let fallback = host.ensure_audio_fallback(&app, &job.http);
    let fallback_ref = fallback
        .as_ref()
        .map(|fallback| fallback as &dyn AutoSyncMpvAudioFallback);
    let _run_guard = AutoSyncRunGuard(Some(begin_audio_sync(fallback_ref, &job.url)));
    let token = CancelToken::new();
    {
        let mut state = lock(&host.subtitles);
        if host.session.load(Ordering::SeqCst) != job.session || state.generation != job.generation {
            return;
        }
        state.autosync_cancel = RunCancel(Some(token.clone()));
    }
    let runtime = tauri::async_runtime::handle().inner().clone();
    let still_current = || {
        let state = lock(&host.subtitles);
        autosync_run_is_current(
            host.session.load(Ordering::SeqCst) == job.session,
            state.generation == job.generation,
            AutoSyncSyncedSubtitle::status().map(|run| run.state),
        )
    };
    let selected_headers = host.subtitle_headers(&job.url);
    let provider = autosync_candidate_provider(app.clone());
    let stages: &[Scope] = match job.scope {
        Scope::StartupSearch => &[Scope::StartupSearch],
        Scope::SelectedOnly => &[Scope::SelectedOnly],
        Scope::SelectedThenSearch => &[Scope::SelectedOnly, Scope::StartupSearch],
    };
    let mut resolved = None;
    let mut outcome = None;
    let mut failed = false;
    for (position, stage) in stages.iter().enumerate() {
        // The restored subtitle does not fit: look for another one that does.
        if position > 0 && !search_after_selected_failed(job.scope, outcome) {
            break;
        }
        if !still_current() {
            return;
        }
        let search = *stage == Scope::StartupSearch;
        let request = TimelineRequest {
            source: job.source.clone(),
            source_headers: job.source_headers.clone(),
            selected_url: job.url.clone(),
            selected_headers: selected_headers.clone(),
            preferred_language: Some(job.language.clone()).filter(|it| !it.trim().is_empty()),
            // `alternativeCandidates` / `usesAlternativeProvider`.
            alternatives: if search { provider() } else { Vec::new() },
            provider: search.then(|| provider.clone()),
            aggressive: job.preferences.aggressive,
        };
        let http = job.http.clone();
        let handle = runtime.clone();
        let search_token = token.clone();
        match tokio::task::spawn_blocking(move || {
            find_timeline_retime(&http, &handle, &request, &search_token)
        })
        .await
        {
            Ok(Ok(found)) => {
                resolved = Some(found);
                break;
            }
            Ok(Err(analysis)) => outcome = Some(analysis),
            Err(_) => {
                failed = true;
                break;
            }
        }
    }
    if !still_current() {
        return;
    }
    let mut replacement: Option<(String, NamedTempFile)> = None;
    let mut audio_took_over = false;
    let (status, marked_url) = match resolved {
        None if failed => (Status::Failed, job.url.clone()),
        None => {
            let status = AnalysisOutcome::failure_state(outcome);
            audio_took_over = should_audio_take_over(
                fallback_ref,
                &job.url,
                status,
                false,
                outcome != Some(AnalysisOutcome::SubtitleUnavailable),
            );
            (status, job.url.clone())
        }
        Some(resolved) => {
            let chosen_url = resolved.subtitle_url.clone();
            let tolerance = app
                .state::<crate::auth::Shell>()
                .active()
                .and_then(|api| crate::api::load_autosync_preferences(&api).ok())
                .map_or(job.preferences.tolerance_ms, |current| current.tolerance_ms);
            let within_tolerance = tolerance > 0
                && chosen_url == job.url
                && resolved.max_alignment_shift_ms() <= f64::from(tolerance);
            if within_tolerance {
                (Status::NotNeeded, chosen_url)
            } else {
                let root = job.root.clone();
                let written = tokio::task::spawn_blocking(move || {
                    let text = retime_resolved(&resolved)?;
                    let mut file = tempfile::Builder::new()
                        .suffix(&format!(".{}", retimed_extension(&text)))
                        .tempfile_in(root)
                        .ok()?;
                    file.write_all(text.as_bytes()).ok()?;
                    Some(file)
                })
                .await
                .ok()
                .flatten();
                match written {
                    Some(file) => {
                        replacement = Some((chosen_url.clone(), file));
                        (Status::Synced, chosen_url)
                    }
                    None => (Status::Failed, job.url.clone()),
                }
            }
        }
    };
    if !audio_took_over && let Some(fallback) = &fallback {
        fallback.disarm();
    }
    let persist_applied = {
        let mut state = lock(&host.subtitles);
        if host.session.load(Ordering::SeqCst) != job.session
            || state.generation != job.generation
            || AutoSyncSyncedSubtitle::status().is_none_or(|run| run.state != Status::InProgress)
        {
            return;
        }
        let Some(player) = host.current() else { return };
        let mut applied_index = None;
        if let Some((chosen_url, file)) = replacement {
            player.clear_external_subtitles(None);
            player.add_subtitle_url(&file.path().to_string_lossy());
            applied_index = state.items.iter().position(|item| item.url == chosen_url);
            state.selected_index = applied_index;
            state.selected_file = Some(file);
            state.sync = Capture::default();
        }
        if status_resets_subtitle_delay(status) {
            player.set_subtitle_delay_ms(0);
            if let Some(sender) = lock(&host.styling).as_ref() {
                let _ = sender.send(super::styling::Event::Delay(0));
            }
        }
        if !audio_took_over {
            AutoSyncSyncedSubtitle::mark(&marked_url, status);
        }
        // `configureAutoSyncController`: when AutoSync replaces a user-explicit choice, persist
        // the applied subtitle as the new preference.
        if state.user_explicit
            && let Some(chosen_index) = applied_index
            && let Some(item) = state.items.get(chosen_index).cloned()
        {
            Some((state.content_id.clone(), state.item_id.clone(), item))
        } else {
            None
        }
    };
    if let Some((content_id, item_id, item)) = persist_applied {
        host.persist_addon_subtitle(&app, content_id.as_deref(), item_id.as_deref(), &item);
    }
    host.rebuild_controls_only(job.session);
}

fn non_blank(value: &str) -> Option<String> {
    let trimmed = value.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

impl PlayerHost {
    pub(super) fn persist_audio_selection(&self, app: &AppHandle, track: Option<&MpvTrack>) {
        let content_id = {
            let mut state = lock(&self.subtitles);
            state.user_explicit_audio = true;
            state.preferred_audio_applied = true;
            state.content_id.clone()
        };
        let Some(content_id) = content_id else { return };
        let Some(api) = app.state::<crate::auth::Shell>().active() else {
            return;
        };
        update_track_preference(&api, &content_id, |pref| {
            pref.audio_language = track.and_then(|t| non_blank(&t.language));
            pref.audio_name = track.and_then(|t| non_blank(&t.label));
            pref.audio_track_id = track.and_then(|t| non_blank(&t.id));
        });
    }

    fn persist_internal_subtitle(&self, app: &AppHandle, content_id: Option<&str>, track: Option<&MpvTrack>) {
        let Some(content_id) = content_id else { return };
        let Some(api) = app.state::<crate::auth::Shell>().active() else {
            return;
        };
        update_track_preference(&api, content_id, |pref| {
            pref.subtitle_type = Some(if track.is_some() {
                PersistedSubtitleType::Internal
            } else {
                PersistedSubtitleType::Disabled
            });
            pref.subtitle_language = track.and_then(|t| non_blank(&t.language));
            pref.subtitle_name = track.and_then(|t| non_blank(&t.label));
            pref.subtitle_track_id = track.and_then(|t| non_blank(&t.id));
            pref.subtitle_is_forced = track.map(|t| {
                infer_forced_subtitle_track(
                    non_blank(&t.label).as_deref(),
                    non_blank(&t.language).as_deref(),
                    non_blank(&t.id).as_deref(),
                    t.forced,
                )
            });
            pref.addon_subtitle_id = None;
            pref.addon_subtitle_url = None;
            pref.addon_subtitle_item_id = None;
            pref.addon_subtitle_addon_name = None;
        });
    }

    fn persist_addon_subtitle(
        &self,
        app: &AppHandle,
        content_id: Option<&str>,
        item_id: Option<&str>,
        item: &AddonSubtitle,
    ) {
        let Some(content_id) = content_id else { return };
        let Some(api) = app.state::<crate::auth::Shell>().active() else {
            return;
        };
        update_track_preference(&api, content_id, |pref| {
            pref.subtitle_type = Some(PersistedSubtitleType::Addon);
            pref.subtitle_language = non_blank(&item.language);
            pref.subtitle_name = non_blank(&addon_display(item));
            pref.subtitle_track_id = None;
            pref.subtitle_is_forced = None;
            pref.addon_subtitle_id = non_blank(&item.id);
            pref.addon_subtitle_url = non_blank(&item.url);
            pref.addon_subtitle_item_id = item_id.and_then(non_blank);
            pref.addon_subtitle_addon_name = non_blank(&item.source);
        });
    }

    pub(super) fn init_subtitle_preferences(
        &self,
        app: &AppHandle,
        session: u64,
        source: &str,
        headers: Vec<(String, String)>,
    ) {
        let Some(api) = app.state::<crate::auth::Shell>().active() else {
            return;
        };
        let loaded = load_preferences(&api);
        {
            let mut state = lock(&self.subtitles);
            if self.session.load(Ordering::SeqCst) != session {
                return;
            }
            *state = State {
                source: source.into(),
                headers,
                restore_applied: true,
                ..State::default()
            };
            state.apply_preferences(loaded);
        }
        self.refresh_subtitles(app, session);
    }

    /// P2P resolved: the surface is rebuilt on the local HTTP URL (`PlayerScreenRuntimeUi.kt:196,
    /// 655`), so a new `AutoSyncMpvCoordinator` and audio fallback take that URL
    /// (`PlayerEngine.desktop.kt:147-171`, `AutoSyncMpvCoordinator.kt:123-128`) and the initial
    /// track selection runs once the new controller is ready.
    pub(super) fn on_p2p_source_resolved(&self, app: &AppHandle, session: u64, url: &str) {
        let previous = {
            let mut state = lock(&self.subtitles);
            if self.session.load(Ordering::SeqCst) != session {
                return;
            }
            resolve_p2p_source(&mut state, url)
        };
        // `AutoSyncMpvCoordinator.dispose()` of the sentinel surface.
        if let Some(previous) = previous {
            previous.release();
        }
        AutoSyncSyncedSubtitle::clear();
        self.refresh_subtitles(app, session);
    }

    pub(super) fn refresh_subtitles(&self, app: &AppHandle, session: u64) {
        let Some(player) = self.current() else { return };
        let snapshot = player.snapshot();
        self.update_subtitles(
            app,
            session,
            &snapshot.audio_tracks,
            &snapshot.subtitle_tracks,
            Some(snapshot.loading),
        );
    }

    pub(super) fn on_playback_loading_changed(&self, app: &AppHandle, session: u64, loading: bool) {
        let changed = {
            let mut state = lock(&self.subtitles);
            if self.session.load(Ordering::SeqCst) != session {
                return;
            }
            let previous = state.last_playback_loading.replace(loading);
            previous != Some(loading)
        };
        if changed && !loading {
            self.refresh_subtitles(app, session);
        }
    }

    pub(super) fn mark_native_subtitle_selected(
        &self,
        app: &AppHandle,
        player: &NativePlayer,
        track_id: i32,
    ) {
        self.stop_audio_fallback(false);
        let session = self.session.load(Ordering::SeqCst);
        let selected_track = if track_id < 0 {
            None
        } else {
            let id_str = track_id.to_string();
            player
                .snapshot()
                .subtitle_tracks
                .into_iter()
                .find(|track| !track.external && track.id == id_str)
        };
        let content_id = {
            let mut state = lock(&self.subtitles);
            state.user_explicit = true;
            state.applied = true;
            state.next_generation();
            AutoSyncSyncedSubtitle::clear();
            state.selected_index = None;
            state.selected_file = None;
            state.sync = Capture::default();
            state.content_id.clone()
        };
        self.persist_internal_subtitle(app, content_id.as_deref(), selected_track.as_ref());
        self.rebuild_controls_only(session);
    }

    pub(super) fn rebuild_controls_only(&self, session: u64) {
        let Some(player) = self.current() else { return };
        let tracks = player.snapshot().subtitle_tracks;
        let state = lock(&self.subtitles);
        if self.session.load(Ordering::SeqCst) != session {
            return;
        }
        self.store_controls_fields(&state, &tracks);
        drop(state);
        self.push_controls(false);
    }

    fn store_controls_fields(&self, state: &State, tracks: &[MpvTrack]) {
        let mut selection = SubtitleSelection::with_addons(
            tracks,
            &SubtitleSelectionLabels::default(),
            &state.items,
            state.selected_index,
            &state.list_preferences,
        );
        let selected_url = state
            .selected_index
            .and_then(|index| state.items.get(index))
            .map(|item| item.url.as_str());
        let current_status = autosync_chip_state(AutoSyncSyncedSubtitle::status().as_ref(), selected_url);
        mark_auto_synced(&mut selection.options, current_status);
        let mut fields = selection.to_controls_fields();
        // `autoSyncStatusLabel` / `syncState.name.lowercase()` (`PlayerScreenRuntimeUi.kt:1852-1866,
        // 1955`): the state key names the `autosync_status_*` string.
        let (key, fallback) = current_status.map(Status::fields).unwrap_or_default();
        let label = if key.is_empty() {
            String::new()
        } else {
            self.stream_info_label(&format!("autosync_status_{key}"), fallback)
        };
        fields.insert("subtitleSyncState".into(), key.into());
        fields.insert("subtitleSyncStateLabel".into(), label.into());
        fields.insert(
            "subtitleSyncStatusTitle".into(),
            self.stream_info_label("autosync_status_title", "Auto Sync Status")
                .into(),
        );
        fields.insert(
            "autoSyncedLabel".into(),
            self.stream_info_label("autosync_label_synced", "Auto synced")
                .into(),
        );
        fields.insert("isLoadingAddonSubtitles".into(), state.loading.into());
        fields.insert(
            "hasSelectedAddonSubtitle".into(),
            (state.selected_index.is_some() || state.selected_file.is_some()).into(),
        );
        fields.insert(
            "subtitleAutoSyncCapturedPositionMs".into(),
            state.sync.position.unwrap_or(-1).into(),
        );
        fields.insert("subtitleAutoSyncCues".into(), json!(state.sync.cues));
        fields.insert(
            "subtitleAutoSyncIsLoading".into(),
            state.sync.pending.is_some().into(),
        );
        fields.insert("subtitleAutoSyncErrorMessage".into(), state.sync.error.into());
        lock(&self.controls).subtitle_fields = fields;
    }

    pub(super) fn update_subtitles(
        &self,
        app: &AppHandle,
        session: u64,
        audio_tracks: &[MpvTrack],
        subtitle_tracks: &[MpvTrack],
        playback_loading: Option<bool>,
    ) {
        let Some(player) = self.current() else { return };
        let playback_loading = playback_loading.unwrap_or_else(|| player.snapshot().loading);
        let (pending_alang, pending_audio, pending_subtitle) = {
            let mut state = lock(&self.subtitles);
            if self.session.load(Ordering::SeqCst) != session {
                return;
            }
            // A torrent has no player controller until P2P resolves (`playerController = null`,
            // `PlayerScreenRuntimeEffects.kt:205-208`), so no track selection runs against the
            // sentinel; it runs once the local HTTP URL is loaded (`on_p2p_source_resolved`).
            if is_unresolved_p2p_source(&state.source) {
                self.store_controls_fields(&state, subtitle_tracks);
                drop(state);
                self.push_controls(false);
                return;
            }
            if !playback_loading {
                state.scanned = true;
            }
            let selected_audio_mpv = audio_tracks.iter().find(|track| track.selected);
            if let Some(audio) = selected_audio_mpv {
                if state
                    .last_audio_index
                    .is_some_and(|previous| previous != audio.index)
                    && !state.user_explicit
                {
                    state.applied = false;
                }
                state.last_audio_index = Some(audio.index);
            }

            let builtin_tracks: Vec<&MpvTrack> =
                subtitle_tracks.iter().filter(|track| !track.external).collect();
            let selection_tracks: Vec<track_selection::Track> = builtin_tracks
                .iter()
                .map(|track| to_selection_track(track))
                .collect();
            let selection_addons: Vec<track_selection::AddonSubtitle> =
                state.items.iter().map(to_selection_addon).collect();

            let mut pending_alang: Option<String> = None;
            let mut pending_audio: Option<i32> = None;
            let mut pending_subtitle: Option<PendingAction> = None;
            let mut subtitle_preference_ready = true;
            let selection_audio: Vec<track_selection::Track> =
                audio_tracks.iter().map(to_selection_track).collect();

            // Port of `restorePersistedTrackPreferenceIfNeeded`: runs before startup auto-selection.
            if state.preferences_loaded && !state.restore_applied && !state.server_subtitle_selected {
                if let Some(pref) = state.persisted.clone() {
                    if !state.audio_restored
                        && !audio_tracks.is_empty()
                        && let Some(pos) = find_persisted_audio_track(&selection_audio, &pref)
                        && let Some(id) = audio_tracks.get(pos).and_then(|t| t.id.parse::<i32>().ok())
                    {
                        if !audio_tracks[pos].selected {
                            pending_audio = Some(id);
                        }
                        state.audio_restored = true;
                        state.user_explicit_audio = true;
                        state.preferred_audio_applied = true;
                    }

                    match pref.subtitle_type {
                        Some(PersistedSubtitleType::Disabled) => {
                            let any_selected = subtitle_tracks.iter().any(|track| track.selected);
                            let had_external =
                                state.selected_index.is_some() || state.selected_file.is_some();
                            if any_selected || had_external {
                                state.next_generation();
                                AutoSyncSyncedSubtitle::clear();
                                state.selected_index = None;
                                state.selected_file = None;
                                state.sync = Capture::default();
                            }
                            // libmpv may not have chosen a track yet. It is told all the same, or it
                            // turns its default one on a moment later.
                            pending_subtitle = Some(PendingAction::Disable { had_external });
                            state.applied = true;
                            state.user_explicit = true;
                        }
                        Some(PersistedSubtitleType::Internal) => {
                            if !builtin_tracks.is_empty()
                                && let Some(pos) = find_persisted_subtitle_track(&selection_tracks, &pref)
                                && let Some(id) = builtin_tracks[pos].id.parse::<i32>().ok()
                            {
                                let had_external =
                                    state.selected_index.is_some() || state.selected_file.is_some();
                                if !builtin_tracks[pos].selected || had_external {
                                    state.next_generation();
                                    AutoSyncSyncedSubtitle::clear();
                                    state.selected_index = None;
                                    state.selected_file = None;
                                    state.sync = Capture::default();
                                    pending_subtitle = Some(PendingAction::SelectTrack { id, had_external });
                                }
                                state.applied = true;
                                state.user_explicit = true;
                            }
                        }
                        Some(PersistedSubtitleType::Addon) if !state.user_explicit => {
                            let stored_item_id = pref
                                .addon_subtitle_item_id
                                .as_deref()
                                .map(str::trim)
                                .filter(|s| !s.is_empty());
                            let belongs_to_current =
                                stored_item_id.is_none() || state.item_id.as_deref() == stored_item_id;
                            let persisted_url = state
                                .item_id
                                .as_deref()
                                .and_then(|id| persisted_addon_subtitle_url_for_item(&pref, id));

                            if belongs_to_current && let Some(url) = persisted_url {
                                let matching_index = state.items.iter().position(|item| item.url == url);
                                if state.loading && matching_index.is_none() {
                                    // Wait for add-ons so `SelectedThenSearch` has same-language
                                    // alternatives ready if the restored subtitle does not fit.
                                    subtitle_preference_ready = false;
                                } else {
                                    let auto_sync = state.claim_restored_autosync();
                                    pending_subtitle = Some(match matching_index {
                                        Some(index) => PendingAction::AttachAddon {
                                            index,
                                            mode: if auto_sync {
                                                AttachMode::RestoredAutoSync
                                            } else {
                                                AttachMode::NoAutoSync
                                            },
                                        },
                                        None => PendingAction::AttachRestoredUrl {
                                            url: url.to_string(),
                                            language: pref.subtitle_language.clone().unwrap_or_default(),
                                            auto_sync,
                                        },
                                    });
                                    state.applied = true;
                                    state.user_explicit = true;
                                }
                            } else if belongs_to_current {
                                let found = find_persisted_addon_subtitle(&selection_addons, &pref);
                                let can_restore_while_loading = found.is_some_and(|idx| {
                                    let item = &state.items[idx];
                                    pref.addon_subtitle_url.as_deref() == Some(item.url.as_str())
                                        || pref
                                            .addon_subtitle_addon_name
                                            .as_deref()
                                            .is_none_or(|name| name.trim().is_empty())
                                        || pref
                                            .addon_subtitle_addon_name
                                            .as_deref()
                                            .is_some_and(|name| item.source.eq_ignore_ascii_case(name))
                                });
                                if state.loading && !can_restore_while_loading {
                                    subtitle_preference_ready = false;
                                } else if let Some(index) = found {
                                    pending_subtitle = Some(PendingAction::AttachAddon {
                                        index,
                                        mode: AttachMode::NoAutoSync,
                                    });
                                    state.applied = true;
                                    state.user_explicit = true;
                                } else {
                                    state.selected_index = None;
                                }
                            } else {
                                state.selected_index = None;
                            }
                        }
                        Some(PersistedSubtitleType::Addon) | None => {}
                    }

                    if subtitle_preference_ready {
                        state.restore_applied = !audio_tracks.is_empty() || !pref.has_audio_preference();
                    }
                } else {
                    state.restore_applied = true;
                }
            }

            // Port of `applyPreferredAudioTrack`: apply `alang` and pick preferred audio track once.
            if state.preferences_loaded && !state.user_explicit_audio && !state.preferred_audio_applied {
                if !state.alang_sent {
                    pending_alang = Some(state.preferred_audio_targets.join(","));
                    state.alang_sent = true;
                }
                if !audio_tracks.is_empty() {
                    if pending_audio.is_none()
                        && let Some(pos) = track_selection::find_preferred_audio_track(
                            &selection_audio,
                            &state.preferred_audio_targets,
                        )
                        && let Some(id) = audio_tracks[pos].id.parse::<i32>().ok()
                        && !audio_tracks[pos].selected
                    {
                        pending_audio = Some(id);
                    }
                    state.preferred_audio_applied = true;
                }
            }

            if subtitle_preference_ready
                && (state.preferred_audio_applied || audio_tracks.is_empty())
                && pending_subtitle.is_none()
                && !state.user_explicit
                && state.preferences_loaded
            {
                let selected_builtin_pos = if state.selected_index.is_some() {
                    None
                } else {
                    builtin_tracks.iter().position(|track| track.selected)
                };
                // Port of `BindAutoSyncRuntimeEffects` retry: add-ons can finish after the first
                // track scan settled with no subtitle; retry only for AutoSync while the user
                // still has no selection.
                if !playback_loading
                    && state.autosync_enabled
                    && !state.loading
                    && !state.items.is_empty()
                    && state.applied
                    && selected_builtin_pos.is_none()
                    && state.selected_index.is_none()
                {
                    state.applied = false;
                }

                let selected_audio = selected_audio_mpv.map(to_selection_track);

                let (action, next_applied) = startup::decide(startup::Input {
                    tracks: &selection_tracks,
                    selected_track: selected_builtin_pos,
                    addons: &selection_addons,
                    selected_addon: state.selected_index,
                    selected_audio: selected_audio.as_ref(),
                    preferred_audio_targets: &state.preferred_audio_targets,
                    preferred_subtitle_targets: &state.startup_targets,
                    use_forced_subtitles: state.use_forced_subtitles,
                    applied: state.applied,
                    loading_addons: state.loading,
                    scanned: state.scanned,
                    playback_loading,
                });
                state.applied = next_applied;

                pending_subtitle = match action {
                    startup::Action::Nothing => None,
                    startup::Action::Disable => {
                        let any_selected = subtitle_tracks.iter().any(|track| track.selected);
                        let had_external = state.selected_index.is_some() || state.selected_file.is_some();
                        if any_selected || had_external {
                            state.next_generation();
                            AutoSyncSyncedSubtitle::clear();
                            state.selected_index = None;
                            state.selected_file = None;
                            state.sync = Capture::default();
                            Some(PendingAction::Disable { had_external })
                        } else {
                            None
                        }
                    }
                    startup::Action::SelectTrack(pos) => builtin_tracks
                        .get(pos)
                        .and_then(|track| track.id.parse::<i32>().ok())
                        .map(|id| {
                            let had_external =
                                state.selected_index.is_some() || state.selected_file.is_some();
                            state.next_generation();
                            AutoSyncSyncedSubtitle::clear();
                            state.selected_index = None;
                            state.selected_file = None;
                            state.sync = Capture::default();
                            PendingAction::SelectTrack { id, had_external }
                        }),
                    startup::Action::AttachAddon { index, auto_sync } => {
                        let mode = if auto_sync && state.claim_startup_autosync() {
                            AttachMode::StartupAutoSync
                        } else {
                            AttachMode::NoAutoSync
                        };
                        Some(PendingAction::AttachAddon { index, mode })
                    }
                    startup::Action::AutoSyncAttached(index) => {
                        state
                            .claim_startup_autosync()
                            .then_some(PendingAction::AttachAddon {
                                index,
                                mode: AttachMode::StartupAutoSync,
                            })
                    }
                };
            }

            self.store_controls_fields(&state, subtitle_tracks);
            (pending_alang, pending_audio, pending_subtitle)
        };
        self.push_controls(false);

        if let Some(alang) = pending_alang {
            player.set_audio_languages(&alang);
        }

        if let Some(audio_id) = pending_audio {
            player.select_audio_track(audio_id);
        }

        if let Some(action) = pending_subtitle {
            match action {
                PendingAction::Disable { had_external } => {
                    if had_external {
                        player.clear_external_subtitles(None);
                    } else {
                        player.select_subtitle_track(-1);
                    }
                }
                PendingAction::SelectTrack { id, had_external } => {
                    if had_external {
                        player.clear_external_subtitles(Some(id));
                    } else {
                        player.select_subtitle_track(id);
                    }
                }
                PendingAction::AttachAddon { index, mode } => {
                    self.attach_addon(app, session, index, mode);
                }
                PendingAction::AttachRestoredUrl {
                    url,
                    language,
                    auto_sync,
                } => {
                    self.attach_restored_url(app, session, url, language, auto_sync);
                }
            }
        }
    }

    pub(super) fn load_subtitles(
        &self,
        app: &AppHandle,
        session: u64,
        progress: &WatchProgressPlaybackSession,
        hints: &StreamBehaviorHints,
        embedded: Vec<StreamSubtitle>,
        playback: (&str, Vec<(String, String)>),
    ) {
        let (source, headers) = playback;
        let Some(api) = app.state::<crate::auth::Shell>().active() else {
            return;
        };
        let loaded = load_preferences(&api);
        let content_id = non_blank(&progress.parent_meta_id).or_else(|| non_blank(&progress.video_id));
        let content_type = non_blank(&progress.content_type);
        let video_id = non_blank(&progress.video_id);
        let item_id = Some(subtitle_preference_item_id(
            &progress.video_id,
            progress.season_number,
            progress.episode_number,
        ));
        let persisted = content_id
            .as_deref()
            .and_then(|id| load_track_preference(&api, id));
        let installed = api.repository().load().unwrap_or_default();
        let pending = requests(
            &installed,
            &progress.content_type,
            &progress.video_id,
            hints,
            source,
        );
        let items = embedded
            .into_iter()
            .enumerate()
            .map(|(index, item)| {
                let display = item
                    .name
                    .as_deref()
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .unwrap_or(item.language.as_str())
                    .to_owned();
                AddonSubtitle {
                    id: format!("stream_{index}"),
                    url: item.url,
                    language: item.language,
                    display,
                    source: progress.provider_name.clone().unwrap_or_else(|| "Stream".into()),
                    label: None,
                    title: item.name,
                }
            })
            .collect();
        {
            let mut state = lock(&self.subtitles);
            if self.session.load(Ordering::SeqCst) != session {
                return;
            }
            let restore_applied = persisted.is_none();
            let server_subtitle_selected = crate::servers_playback::burn_in_subtitles(Some(source))
                .iter()
                .any(|track| track.selected);
            *state = State {
                source: source.into(),
                headers,
                items,
                loading: !pending.is_empty(),
                content_id,
                item_id,
                content_type,
                video_id,
                persisted,
                restore_applied,
                server_subtitle_selected,
                user_explicit: server_subtitle_selected,
                applied: server_subtitle_selected,
                ..State::default()
            };
            state.apply_preferences(loaded);
        }
        self.refresh_subtitles(app, session);
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            let mut remaining = pending.len();
            let client = api.addon_client();
            let mut results = stream::iter(pending)
                .map(|request| async move { request.fetch(client).await })
                .buffer_unordered(8);
            let mut seen = HashSet::new();
            while let Some(items) = results.next().await {
                let host = app.state::<PlayerHost>();
                {
                    let mut state = lock(&host.subtitles);
                    if host.session.load(Ordering::SeqCst) != session || !host.is_active() {
                        return;
                    }
                    remaining -= 1;
                    state.loading = remaining != 0;
                    for item in items {
                        if seen.insert((item.source.clone(), item.id.clone(), item.url.clone())) {
                            state.items.push(item);
                        }
                    }
                }
                host.sync_audio_fallback(&app);
                host.refresh_subtitles(&app, session);
            }
        });
    }

    /// `selectServerSubtitleTrack` side effects: explicit subtitle selection, clear add-on /
    /// internal selection and disable libmpv subtitles before restarting the burn-in session.
    pub(super) fn clear_subtitles_for_server_track(&self, player: &NativePlayer, session: u64) {
        self.stop_audio_fallback(false);
        let had_external = {
            let mut state = lock(&self.subtitles);
            state.user_explicit = true;
            state.applied = true;
            state.next_generation();
            AutoSyncSyncedSubtitle::clear();
            let had_external = state.selected_index.is_some() || state.selected_file.is_some();
            state.selected_index = None;
            state.selected_file = None;
            state.sync = Capture::default();
            had_external
        };
        if had_external {
            player.clear_external_subtitles(None);
        } else {
            player.select_subtitle_track(-1);
        }
        self.rebuild_controls_only(session);
    }

    /// Selected add-on subtitle input for forwarding to an external player.
    /// `openInExternalPlayer` (`PlayerScreenRuntimeUi.kt:1655-1671`): the selected addon
    /// subtitle, else the loaded addon subtitles in the preferred languages
    /// (`preferredSubtitleTargetsForSettings`).
    pub(super) fn external_subtitle_inputs(&self) -> Vec<crate::external_player::SubtitleInput> {
        let state = lock(&self.subtitles);
        let input = |item: &AddonSubtitle| crate::external_player::SubtitleInput {
            url: item.url.clone(),
            name: item.display.clone(),
            lang: item.language.clone(),
        };
        if let Some(item) = state.selected_index.and_then(|index| state.items.get(index)) {
            return vec![input(item)];
        }
        state
            .items
            .iter()
            .filter(|item| {
                state
                    .list_preferences
                    .targets
                    .iter()
                    .filter(|target| target.as_str() != subtitle_option::FORCED)
                    .any(|target| {
                        nuvio_player::subtitle_matching::matches_language_code(Some(&item.language), target)
                    })
            })
            .map(input)
            .collect()
    }

    /// Selected add-on subtitle metadata for the Stream info overlay.
    pub(super) fn selected_addon_subtitle(&self) -> Option<(String, String)> {
        let state = lock(&self.subtitles);
        let index = state.selected_index?;
        let item = state.items.get(index)?;
        Some((item.display.clone(), item.language.clone()))
    }

    pub(super) fn select_builtin(&self, app: &AppHandle, player: &NativePlayer, index: i32) {
        self.stop_audio_fallback(false);
        let tracks = player.snapshot().subtitle_tracks;
        let (target, selected_track) = if index < 0 {
            (None, None)
        } else {
            let Some(id) = track_id_for_index(&tracks, index) else {
                return;
            };
            let id_str = id.to_string();
            let track = tracks
                .into_iter()
                .find(|track| !track.external && track.id == id_str);
            (Some(id), track)
        };
        let session = self.session.load(Ordering::SeqCst);
        let (had_external, content_id) = {
            let mut state = lock(&self.subtitles);
            state.user_explicit = true;
            state.applied = true;
            state.next_generation();
            AutoSyncSyncedSubtitle::clear();
            let had_external = state.selected_index.is_some() || state.selected_file.is_some();
            state.selected_index = None;
            state.selected_file = None;
            state.sync = Capture::default();
            (had_external, state.content_id.clone())
        };
        if had_external {
            player.clear_external_subtitles(target);
        } else {
            player.select_subtitle_track(target.unwrap_or(-1));
        }
        self.persist_internal_subtitle(app, content_id.as_deref(), selected_track.as_ref());
        self.rebuild_controls_only(session);
    }

    pub(super) fn select_addon(&self, app: &AppHandle, index: usize) {
        let session = self.session.load(Ordering::SeqCst);
        self.attach_addon(app, session, index, AttachMode::Manual);
    }

    fn attach_addon(&self, app: &AppHandle, session: u64, index: usize, mode: AttachMode) {
        self.stop_audio_fallback(false);
        let progress = super::progress_session(self, session);
        let Some(api) = app.state::<crate::auth::Shell>().active() else {
            return;
        };
        let Some(root) = crate::local_data_subdir(app, "Subtitles") else {
            return;
        };
        let (url, generation, persist_info, subtitle_language) = {
            let mut state = lock(&self.subtitles);
            if self.session.load(Ordering::SeqCst) != session {
                return;
            }
            let Some(item) = state.items.get(index).cloned() else {
                return;
            };
            let url = item.url.clone();
            // `subtitleLanguage`: the candidate's language, else the preferred one.
            let subtitle_language = Some(item.language.trim().to_owned())
                .filter(|language| !language.is_empty())
                .unwrap_or_else(|| state.preferred_language.clone());
            if mode == AttachMode::Manual {
                state.user_explicit = true;
                state.applied = true;
            }
            // `AutoSyncSyncedSubtitle.clear()`: a new pick drops the previous subtitle's status
            // (and its "Auto synced" chip) right away; the bumped generation cancels its run.
            AutoSyncSyncedSubtitle::clear();
            state.selected_index = Some(index);
            state.next_generation();
            let persist_info =
                (mode == AttachMode::Manual).then(|| (state.content_id.clone(), state.item_id.clone(), item));
            (url, state.generation, persist_info, subtitle_language)
        };
        if let Some((content_id, item_id, item)) = persist_info {
            self.persist_addon_subtitle(app, content_id.as_deref(), item_id.as_deref(), &item);
        }
        self.rebuild_controls_only(session);
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            let episode = progress
                .as_ref()
                .and_then(|session| session.season_number.zip(session.episode_number));
            let headers = app.state::<PlayerHost>().subtitle_headers(&url);
            let Some(body) = download_with_headers(api.addon_client(), &url, episode, &headers).await else {
                log::warn!("subtitle download or episode selection failed");
                return;
            };
            let original_root = root.clone();
            let file = tokio::task::spawn_blocking(move || -> std::io::Result<_> {
                std::fs::create_dir_all(&original_root)?;
                let mut file = tempfile::Builder::new()
                    .suffix(&format!(".{}", body.extension))
                    .tempfile_in(original_root)?;
                file.write_all(&body.bytes)?;
                Ok(file)
            })
            .await;
            let Ok(Ok(file)) = file else {
                log::warn!("subtitle file could not be written");
                return;
            };
            let host = app.state::<PlayerHost>();
            let autosync_job = {
                let mut state = lock(&host.subtitles);
                if host.session.load(Ordering::SeqCst) != session || state.generation != generation {
                    return;
                }
                let Some(player) = host.current() else { return };
                player.clear_external_subtitles(None);
                player.add_subtitle_url(&file.path().to_string_lossy());
                state.selected_index = Some(index);
                state.selected_file = Some(file);
                state.sync = Capture::default();

                if mode == AttachMode::NoAutoSync {
                    AutoSyncSyncedSubtitle::clear();
                    None
                } else {
                    // `decideAutoSyncStart`: with Auto Sync Subtitle off the original is attached as is.
                    let preferences = app
                        .state::<crate::auth::Shell>()
                        .active()
                        .and_then(|api| crate::api::load_autosync_preferences(&api).ok())
                        .unwrap_or_default();
                    let scope = match mode {
                        AttachMode::StartupAutoSync => Scope::StartupSearch,
                        AttachMode::RestoredAutoSync => Scope::SelectedThenSearch,
                        AttachMode::Manual => Scope::SelectedOnly,
                        AttachMode::NoAutoSync => unreachable!(),
                    };
                    if !should_start_autosync(preferences.enabled, &state.source) {
                        AutoSyncSyncedSubtitle::clear();
                        None
                    } else {
                        Some((state.source.clone(), state.headers.clone(), preferences, scope))
                    }
                }
            };
            host.rebuild_controls_only(session);
            let Some((source, source_headers, preferences, scope)) = autosync_job else {
                return;
            };
            let job = AutoSyncJob {
                session,
                generation,
                url,
                language: subtitle_language,
                scope,
                source,
                source_headers,
                preferences,
                root,
                http: api.addon_client().http().clone(),
            };
            run_autosync_job(app.clone(), job).await;
        });
    }

    fn attach_restored_url(
        &self,
        app: &AppHandle,
        session: u64,
        url: String,
        language: String,
        auto_sync: bool,
    ) {
        self.stop_audio_fallback(false);
        let progress = super::progress_session(self, session);
        let Some(api) = app.state::<crate::auth::Shell>().active() else {
            return;
        };
        let Some(root) = crate::local_data_subdir(app, "Subtitles") else {
            return;
        };
        let generation = {
            let mut state = lock(&self.subtitles);
            if self.session.load(Ordering::SeqCst) != session {
                return;
            }
            AutoSyncSyncedSubtitle::clear();
            state.selected_index = None;
            state.next_generation();
            state.generation
        };
        self.rebuild_controls_only(session);
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            let episode = progress
                .as_ref()
                .and_then(|session| session.season_number.zip(session.episode_number));
            let headers = app.state::<PlayerHost>().subtitle_headers(&url);
            let Some(body) = download_with_headers(api.addon_client(), &url, episode, &headers).await else {
                log::warn!("restored subtitle download failed");
                return;
            };
            let original_root = root.clone();
            let file = tokio::task::spawn_blocking(move || -> std::io::Result<_> {
                std::fs::create_dir_all(&original_root)?;
                let mut file = tempfile::Builder::new()
                    .suffix(&format!(".{}", body.extension))
                    .tempfile_in(original_root)?;
                file.write_all(&body.bytes)?;
                Ok(file)
            })
            .await;
            let Ok(Ok(file)) = file else {
                log::warn!("restored subtitle file could not be written");
                return;
            };
            let host = app.state::<PlayerHost>();
            let autosync_job = {
                let mut state = lock(&host.subtitles);
                if host.session.load(Ordering::SeqCst) != session || state.generation != generation {
                    return;
                }
                let Some(player) = host.current() else { return };
                player.clear_external_subtitles(None);
                player.add_subtitle_url(&file.path().to_string_lossy());
                state.selected_file = Some(file);
                state.sync = Capture::default();
                if !auto_sync {
                    AutoSyncSyncedSubtitle::clear();
                    None
                } else {
                    let preferences = app
                        .state::<crate::auth::Shell>()
                        .active()
                        .and_then(|api| crate::api::load_autosync_preferences(&api).ok())
                        .unwrap_or_default();
                    if !should_start_autosync(preferences.enabled, &state.source) {
                        AutoSyncSyncedSubtitle::clear();
                        None
                    } else {
                        Some((state.source.clone(), state.headers.clone(), preferences))
                    }
                }
            };
            host.rebuild_controls_only(session);
            let Some((source, source_headers, preferences)) = autosync_job else {
                return;
            };
            let job = AutoSyncJob {
                session,
                generation,
                url,
                language,
                scope: Scope::SelectedThenSearch,
                source,
                source_headers,
                preferences,
                root,
                http: api.addon_client().http().clone(),
            };
            run_autosync_job(app.clone(), job).await;
        });
    }

    pub(super) fn cancel_alignment(&self) {
        {
            let mut state = lock(&self.subtitles);
            state.next_generation();
        }
        AutoSyncSyncedSubtitle::clear();
        self.stop_audio_fallback(true);
    }

    pub(super) fn capture_lines(&self, app: &AppHandle, position: Option<i64>) {
        let session = self.session.load(Ordering::SeqCst);
        let token = std::sync::Arc::new(());
        let (path, captured) = {
            let mut state = lock(&self.subtitles);
            let Some(file) = &state.selected_file else { return };
            let path = file.path().to_owned();
            let captured = position.or(state.sync.position);
            state.sync = Capture {
                position: captured,
                pending: Some(token.clone()),
                ..Default::default()
            };
            (path, captured)
        };
        self.rebuild_controls_only(session);
        let app = app.clone();
        tauri::async_runtime::spawn_blocking(move || {
            let result = std::fs::read(path)
                .map(|bytes| nearest(&String::from_utf8_lossy(&bytes), captured.unwrap_or_default()));
            let host = app.state::<PlayerHost>();
            let mut state = lock(&host.subtitles);
            if host.session.load(Ordering::SeqCst) != session
                || !state
                    .sync
                    .pending
                    .as_ref()
                    .is_some_and(|current| std::sync::Arc::ptr_eq(current, &token))
            {
                return;
            }
            state.sync.pending = None;
            match result {
                Err(_) => state.sync.error = "Could not load subtitle lines",
                Ok(cues) if cues.is_empty() => state.sync.error = "No subtitle lines found",
                Ok(cues) if captured.is_some() => state.sync.cues = cues,
                Ok(_) => {}
            }
            drop(state);
            host.rebuild_controls_only(session);
        });
    }

    pub(super) fn apply_line(&self, index: usize) {
        let state = lock(&self.subtitles);
        if let Some(position) = state.sync.position
            && let Some(cue) = state.sync.cues.get(index)
            && let Some(sender) = lock(&self.styling).as_ref()
        {
            let _ = sender.send(super::styling::Event::Delay(cue.delay(position)));
        }
    }
}

struct ShellAudioSyncHost {
    app: AppHandle,
}

impl ShellAudioSyncHost {
    fn snapshot(&self) -> nuvio_core::PlayerPlaybackSnapshot {
        self.app
            .state::<PlayerHost>()
            .current()
            .map(|player| player.snapshot())
            .unwrap_or_default()
    }
}

impl MpvSpotAudioSyncHost for ShellAudioSyncHost {
    fn position_ms(&self) -> i64 {
        self.snapshot().position_ms
    }
    fn duration_ms(&self) -> i64 {
        self.snapshot().duration_ms
    }
    fn is_playing(&self) -> bool {
        let snapshot = self.snapshot();
        !snapshot.paused && !snapshot.ended && !snapshot.loading
    }
    fn selected_audio_language(&self) -> Option<String> {
        self.snapshot()
            .audio_tracks
            .into_iter()
            .find(|track| track.selected)
            .map(|track| track.language.trim().to_owned())
            .filter(|language| !language.is_empty())
    }
    fn replace_subtitle(&self, _replaced_url: &str, path: &str) {
        let host = self.app.state::<PlayerHost>();
        let Some(player) = host.current() else {
            return;
        };
        player.clear_external_subtitles(None);
        player.add_subtitle_url(path);
        let session = host.session.load(Ordering::SeqCst);
        host.rebuild_controls_only(session);
    }
    fn set_subtitle_delay_ms(&self, delay_ms: i32) {
        if let Some(player) = self.app.state::<PlayerHost>().current() {
            player.set_subtitle_delay_ms(delay_ms);
        }
    }
    fn write_subtitle_file(
        &self,
        file_name: String,
        stale_prefix: String,
        content: String,
    ) -> BoxFuture<'static, Option<String>> {
        let app = self.app.clone();
        Box::pin(async move {
            tokio::task::spawn_blocking(move || -> Option<String> {
                let root = crate::local_data_subdir(&app, "Subtitles")?;
                std::fs::create_dir_all(&root).ok()?;
                let target = root.join(&file_name);
                std::fs::write(&target, content).ok()?;
                if let Ok(entries) = std::fs::read_dir(&root) {
                    for entry in entries.flatten() {
                        let name = entry.file_name();
                        let name = name.to_string_lossy();
                        if name.starts_with(&stale_prefix) && name != file_name {
                            let _ = std::fs::remove_file(entry.path());
                        }
                    }
                }
                Some(target.to_string_lossy().into_owned())
            })
            .await
            .ok()
            .flatten()
        })
    }
}

impl PlayerHost {
    pub(super) fn subtitle_headers(&self, url: &str) -> Vec<(String, String)> {
        lock(&self.external_subtitles)
            .iter()
            .find(|subtitle| subtitle.url == url)
            .and_then(|subtitle| subtitle.headers.as_ref())
            .map(|headers| {
                headers
                    .iter()
                    .map(|(name, value)| (name.clone(), value.clone()))
                    .collect()
            })
            .unwrap_or_default()
    }

    fn ensure_audio_fallback(
        &self,
        app: &AppHandle,
        client: &nuvio_net::HttpClient,
    ) -> Option<MpvSpotAudioSyncFallback> {
        if !app
            .state::<crate::audiosync::AudioSyncShell>()
            .settings()
            .fallback_enabled
        {
            return None;
        }
        {
            let state = lock(&self.subtitles);
            if let Some(fallback) = state.audio_fallback.as_ref() {
                let fallback = fallback.clone();
                let content_type = state.content_type.clone();
                let video_id = state.video_id.clone();
                let items = state.items.clone();
                drop(state);
                bind_audio_fallback(
                    &fallback,
                    app,
                    content_type.as_deref(),
                    video_id.as_deref(),
                    &items,
                );
                return Some(fallback);
            }
        }
        let (source, headers, items, content_type, video_id) = {
            let state = lock(&self.subtitles);
            (
                state.source.clone(),
                state.headers.clone(),
                state.items.clone(),
                state.content_type.clone(),
                state.video_id.clone(),
            )
        };
        let shell = app.state::<crate::audiosync::AudioSyncShell>();
        let runtime = tauri::async_runtime::handle().inner().clone();
        let download_http = client.clone();
        let downloader: nuvio_player::audiosync::spot::SubtitleDownloader = Arc::new(move |reference| {
            let http = download_http.clone();
            Box::pin(
                async move { download_subtitle_body(&http, &reference.url, &reference.headers, None).await },
            )
        });
        let fetch_http = client.clone();
        let fetcher: nuvio_player::autosync::SubtitleFetcher = Arc::new(move |url, headers, hint| {
            let http = fetch_http.clone();
            Box::pin(async move { download_subtitle_body(&http, &url, &headers, hint.as_deref()).await })
        });
        let settings_app = app.clone();
        let settings: nuvio_player::autosync::SettingsFn = Arc::new(move || {
            settings_app
                .state::<crate::audiosync::AudioSyncShell>()
                .settings()
        });
        let headers_app = app.clone();
        let get_subtitle_headers: nuvio_player::autosync::SubtitleHeadersFn =
            Arc::new(move |url| headers_app.state::<PlayerHost>().subtitle_headers(url));
        let log: nuvio_player::autosync::LogFn =
            Arc::new(|message| log::debug!(target: "NuvioAudioSync", "{message}"));
        let host = Arc::new(ShellAudioSyncHost { app: app.clone() });
        let fallback = create_desktop_audio_sync_fallback(
            runtime,
            host,
            shell.reader(),
            Some(shell.recognizers()),
            downloader,
            &source,
            headers,
            get_subtitle_headers,
            fetcher,
            settings,
            shell.subscribe_fallback_settings(),
            log,
        )?;
        bind_audio_fallback(
            &fallback,
            app,
            content_type.as_deref(),
            video_id.as_deref(),
            &items,
        );
        let previous = {
            let mut state = lock(&self.subtitles);
            state.audio_fallback.replace(fallback.clone())
        };
        if let Some(previous) = previous {
            previous.release();
        }
        Some(fallback)
    }

    pub(super) fn sync_audio_fallback(&self, app: &AppHandle) {
        let Some((fallback, content_type, video_id, items)) = ({
            let state = lock(&self.subtitles);
            state.audio_fallback.clone().map(|fallback| {
                (
                    fallback,
                    state.content_type.clone(),
                    state.video_id.clone(),
                    state.items.clone(),
                )
            })
        }) else {
            return;
        };
        bind_audio_fallback(
            &fallback,
            app,
            content_type.as_deref(),
            video_id.as_deref(),
            &items,
        );
    }

    pub(super) fn audio_fallback(&self) -> Option<MpvSpotAudioSyncFallback> {
        lock(&self.subtitles).audio_fallback.clone()
    }

    pub(super) fn stop_audio_fallback(&self, restore_original: bool) {
        if let Some(fallback) = self.audio_fallback() {
            fallback.stop(restore_original);
        }
    }

    pub(super) fn release_audio_fallback(&self) {
        if let Some(fallback) = lock(&self.subtitles).audio_fallback.take() {
            fallback.release();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    static HOLDER_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn addon(id: &str, url: &str, language: &str) -> AddonSubtitle {
        AddonSubtitle {
            id: id.into(),
            url: url.into(),
            language: language.into(),
            display: format!("{language} (Addon)"),
            source: "Addon".into(),
            label: None,
            title: None,
        }
    }

    #[test]
    fn loaded_preferences_clears_startup_targets_for_none_and_forced() {
        let device = vec!["pt-PT".to_string()];
        let default_audio = crate::api::AudioSettings::with_languages("device".into(), None);
        let none = LoadedPreferences::from_settings(
            &crate::api::SubtitleSettings {
                preferred_language: "none".into(),
                secondary_language: Some("en".into()),
                strip_sdh: false,
                use_forced_subtitles: true,
                show_only_preferred_languages: true,
                has_preferred_language: true,
            },
            &default_audio,
            true,
            &device,
        );
        assert!(none.startup_targets.is_empty());
        assert_eq!(none.list_preferences.targets, vec!["en"]);
        assert!(none.list_preferences.show_only);
        assert_eq!(none.preferred_audio_targets, vec!["pt"]);

        let forced = LoadedPreferences::from_settings(
            &crate::api::SubtitleSettings {
                preferred_language: "forced".into(),
                secondary_language: Some("en".into()),
                strip_sdh: false,
                use_forced_subtitles: true,
                show_only_preferred_languages: false,
                has_preferred_language: true,
            },
            &default_audio,
            true,
            &device,
        );
        assert!(forced.startup_targets.is_empty());
        assert_eq!(forced.preferred_language, "forced");

        let pt = LoadedPreferences::from_settings(
            &crate::api::SubtitleSettings {
                preferred_language: "device".into(),
                secondary_language: Some("en".into()),
                strip_sdh: false,
                use_forced_subtitles: false,
                show_only_preferred_languages: true,
                has_preferred_language: true,
            },
            &crate::api::AudioSettings::with_languages("ja".into(), Some("en".into())),
            true,
            &device,
        );
        assert_eq!(pt.startup_targets, vec!["pt", "en"]);
        assert_eq!(pt.list_preferences.targets, vec!["pt", "en"]);
        assert_eq!(pt.preferred_audio_targets, vec!["ja", "en"]);
    }

    #[test]
    fn resolved_p2p_source_enables_autosync_on_the_local_http_url() {
        let sentinel = super::super::p2p_sentinel_url("abcdef", Some(2));
        let mut state = State {
            source: sentinel.clone(),
            headers: vec![("Referer".into(), "x".into())],
            scanned: true,
            last_playback_loading: Some(false),
            ..State::default()
        };
        assert!(is_unresolved_p2p_source(&state.source));
        assert!(!should_start_autosync(true, &state.source));
        assert!(resolve_p2p_source(&mut state, "http://127.0.0.1:11470/abcdef/2").is_none());
        assert_eq!(state.source, "http://127.0.0.1:11470/abcdef/2");
        assert!(state.headers.is_empty());
        assert!(!state.scanned);
        assert_eq!(state.last_playback_loading, None);
        assert!(!is_unresolved_p2p_source(&state.source));
        assert!(should_start_autosync(true, &state.source));
    }

    #[test]
    fn claim_startup_and_restored_autosync_gates() {
        let mut state = State {
            preferred_language: "pt".into(),
            ..State::default()
        };
        assert!(state.claim_startup_autosync());
        assert!(!state.claim_startup_autosync());
        assert!(!state.claim_restored_autosync());

        let mut explicit = State {
            preferred_language: "pt".into(),
            user_explicit: true,
            ..State::default()
        };
        assert!(!explicit.claim_startup_autosync());
        // Restored subtitles can still claim AutoSync even when preferred language is "none".
        let mut restored_none = State {
            preferred_language: "none".into(),
            ..State::default()
        };
        assert!(!restored_none.claim_startup_autosync());
        assert!(restored_none.claim_restored_autosync());
        assert!(!restored_none.claim_restored_autosync());
    }

    #[derive(Default)]
    struct FakeAudioFallback {
        armed: std::sync::atomic::AtomicBool,
        take_over_calls: std::sync::atomic::AtomicUsize,
    }

    impl AutoSyncMpvAudioFallback for FakeAudioFallback {
        fn set_content(&self, _content_type: Option<&str>, _video_id: Option<&str>) {}
        fn set_candidates(&self, _candidates: Vec<AutoSyncSubtitleCandidate>) {}
        fn set_applied_listener(&self, _listener: Option<nuvio_player::autosync::AppliedListener>) {}
        fn arm(&self) {
            self.armed.store(true, Ordering::SeqCst);
        }
        fn disarm(&self) {
            self.armed.store(false, Ordering::SeqCst);
        }
        fn take_over(&self, _url: &str) -> bool {
            self.take_over_calls.fetch_add(1, Ordering::SeqCst);
            true
        }
        fn stop(&self, _restore_original_on_mpv: bool) {}
        fn release(&self) {}
    }

    #[test]
    fn audio_sync_starts_without_embedded_subtitles_and_takes_over() {
        let _guard = HOLDER_TEST_LOCK.lock().unwrap();
        let fallback = FakeAudioFallback::default();
        AutoSyncSyncedSubtitle::clear();
        assert!(should_start_autosync(true, "https://example.com/film.mkv"));
        begin_audio_sync(Some(&fallback), "https://example.com/sub.srt");
        assert!(fallback.armed.load(Ordering::SeqCst));
        assert_eq!(
            AutoSyncSyncedSubtitle::status().unwrap().state,
            Status::InProgress
        );
        assert!(should_audio_take_over(
            Some(&fallback),
            "https://example.com/sub.srt",
            Status::NoReference,
            false,
            true,
        ));
        assert_eq!(fallback.take_over_calls.load(Ordering::SeqCst), 1);
        assert_ne!(
            AutoSyncSyncedSubtitle::status().unwrap().state,
            Status::NoReference
        );
        AutoSyncSyncedSubtitle::clear();
    }

    #[test]
    fn subtitle_unavailable_does_not_take_over() {
        let fallback = FakeAudioFallback::default();
        assert!(!nuvio_player::autosync::has_usable_subtitle(&[b""], None));
        assert!(!should_audio_take_over(
            Some(&fallback),
            "https://example.com/sub.srt",
            Status::Failed,
            false,
            false,
        ));
        assert_eq!(fallback.take_over_calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn attach_original_or_non_http_does_not_arm_audio_fallback() {
        let _guard = HOLDER_TEST_LOCK.lock().unwrap();
        let fallback = FakeAudioFallback::default();
        assert!(!should_start_autosync(false, "https://example.com/film.mkv"));
        assert!(!should_start_autosync(true, "file:///C:/film.mkv"));
        assert!(!should_start_autosync(true, r"C:\film.mkv"));
        assert!(should_start_autosync(true, "HTTP://example.com/film.mkv"));
        if should_start_autosync(false, "https://example.com/film.mkv") {
            begin_audio_sync(Some(&fallback), "https://example.com/sub.srt");
        }
        assert!(!fallback.armed.load(Ordering::SeqCst));
        assert!(AutoSyncSyncedSubtitle::status().is_none());
    }

    #[test]
    fn cancelled_or_non_in_progress_autosync_run_is_not_current() {
        assert!(autosync_run_is_current(true, true, Some(Status::InProgress)));
        assert!(!autosync_run_is_current(false, true, Some(Status::InProgress)));
        assert!(!autosync_run_is_current(true, false, Some(Status::InProgress)));
        assert!(!autosync_run_is_current(true, true, Some(Status::Synced)));
        assert!(!autosync_run_is_current(true, true, None));
    }

    #[test]
    fn autosync_chip_follows_the_selected_addon_subtitle_only() {
        use nuvio_player::subtitle_selection::SubtitleOptionItem;
        let run = |url: &str, state| AutoSyncSyncedRun {
            id: 1,
            url: url.into(),
            state,
        };
        let synced_other = run("https://example.invalid/other.srt", Status::Synced);
        let synced = run("https://example.invalid/sub.srt", Status::Synced);
        assert_eq!(
            autosync_chip_state(Some(&synced_other), Some("https://example.invalid/sub.srt")),
            None
        );
        assert_eq!(autosync_chip_state(Some(&synced), None), None);
        assert_eq!(
            autosync_chip_state(Some(&synced), Some("https://example.invalid/sub.srt")),
            Some(Status::Synced)
        );
        let option = |kind: &str, selected: bool| SubtitleOptionItem {
            id: format!("{kind}-{selected}"),
            language_key: "en".into(),
            kind: kind.into(),
            index: 0,
            source_label: String::new(),
            title: String::new(),
            metadata: String::new(),
            format_badge: String::new(),
            is_selected: selected,
            is_auto_synced: false,
        };
        let mut options = vec![
            option("builtIn", true),
            option("addon", true),
            option("addon", false),
        ];
        mark_auto_synced(&mut options, Some(Status::Synced));
        assert_eq!(
            options.iter().map(|it| it.is_auto_synced).collect::<Vec<_>>(),
            vec![false, true, false]
        );
        mark_auto_synced(&mut options, Some(Status::NotNeeded));
        assert!(options.iter().all(|it| !it.is_auto_synced));
    }

    #[test]
    fn stale_generations_and_state_resets_cancel_the_autosync_search() {
        let first = CancelToken::new();
        let mut state = State {
            autosync_cancel: RunCancel(Some(first.clone())),
            ..State::default()
        };
        state.next_generation();
        assert!(
            first.is_cancelled(),
            "a new subtitle generation cancels the search"
        );
        let second = CancelToken::new();
        state.autosync_cancel = RunCancel(Some(second.clone()));
        assert!(resolve_p2p_source(&mut state, "http://127.0.0.1:1/x").is_none());
        assert!(second.is_cancelled(), "a new source cancels the search");
        let third = CancelToken::new();
        state.autosync_cancel = RunCancel(Some(third.clone()));
        state = State::default();
        assert!(
            third.is_cancelled(),
            "closing or reopening the player cancels the search"
        );
        drop(state);
    }

    #[test]
    fn autosync_run_guard_ends_its_own_in_progress_run() {
        let _guard = HOLDER_TEST_LOCK.lock().unwrap();
        AutoSyncSyncedSubtitle::clear();
        let run = AutoSyncSyncedSubtitle::start("https://sub.example/a.srt");
        assert_eq!(
            AutoSyncSyncedSubtitle::status().map(|run| run.state),
            Some(Status::InProgress)
        );
        drop(AutoSyncRunGuard(Some(run)));
        assert!(AutoSyncSyncedSubtitle::status().is_none());
    }

    #[test]
    fn autosync_cancels_on_delay_and_cue_but_not_capture() {
        assert!(control_cancels_alignment("subtitleDelayDelta"));
        assert!(control_cancels_alignment("subtitleDelayReset"));
        assert!(control_cancels_alignment("subtitleAutoSyncCue"));
        assert!(!control_cancels_alignment("subtitleAutoSyncCapture"));
        assert!(!control_cancels_alignment("subtitleFont"));
    }

    #[test]
    fn autosync_applied_url_maps_to_the_shell_candidate() {
        let items = [
            addon("1", "https://one.example/a.srt", "pt"),
            addon("2", "https://two.example/b.srt", "pt"),
        ];
        assert_eq!(
            audio_sync_selected_index(&items, "https://two.example/b.srt"),
            Some(1)
        );
        assert_eq!(
            audio_sync_selected_index(&items, "https://missing.example/c.srt"),
            None
        );
    }

    #[test]
    fn autosync_resolved_statuses_reset_the_subtitle_delay() {
        assert!(status_resets_subtitle_delay(Status::Synced));
        assert!(status_resets_subtitle_delay(Status::NotNeeded));
        assert!(!status_resets_subtitle_delay(Status::Failed));
        assert!(!status_resets_subtitle_delay(Status::NoFit));
        assert!(!status_resets_subtitle_delay(Status::NoReference));
        assert!(!status_resets_subtitle_delay(Status::InProgress));
    }

    #[test]
    fn audio_sync_same_url_apply_keeps_original_temp_file_alive() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let path = file.path().to_path_buf();
        let mut state = State {
            items: vec![
                addon("1", "https://one.example/a.srt", "pt"),
                addon("2", "https://two.example/b.srt", "pt"),
            ],
            selected_index: Some(0),
            selected_file: Some(file),
            ..State::default()
        };
        assert!(path.exists());
        assert!(!apply_audio_sync_candidate_selection(
            &mut state,
            "https://one.example/a.srt"
        ));
        assert!(path.exists());
        assert!(state.selected_file.is_some());
        assert!(apply_audio_sync_candidate_selection(
            &mut state,
            "https://two.example/b.srt"
        ));
        assert_eq!(state.selected_index, Some(1));
        assert!(state.selected_file.is_none());
        assert_eq!(state.retired_files.len(), 1);
        assert!(path.exists());
    }
}
