//! Watch progress of the active account (`WatchProgressRepository` for the Nuvio source).
//!
//! Each profile's rows live in the account database as the upstream payload. The player
//! stores a row every 60 s while playing (locally) and on pause, end, seek and close (and
//! pushes it then); a registered account pulls a snapshot on profile select and the delta on
//! activity. Guests keep their progress local.

use crate::api::ApiState;
use crate::auth::Shell;
use futures::StreamExt;
use nuvio_core::PlayerPlaybackSnapshot;
use nuvio_sync::Accounts;
use nuvio_trackers::continue_watching::{
    HOME_MAX_RECENT_PROGRESS_ITEMS, METADATA_ENRICHMENT_MAX_ATTEMPTS, METADATA_FETCH_ATTEMPTS,
    METADATA_RESOLUTION_CONCURRENCY, METADATA_RETRY_BASE_DELAY_MS, MetadataResolutionRetryCoordinator,
    ProviderMetadataOverlay, merge_home_items_with_cache, metadata_resolution_groups,
};
use nuvio_trackers::next_up::{
    NextUpCache, Seed, cards_awaiting_next_up, has_usable_next_up_metadata, is_seed_source_loaded,
    next_up_watched_items, retry_delay_ms, seeds,
};
use nuvio_trackers::preferences::{self, ContinueWatchingPreferences};
use nuvio_trackers::progress::{PlaybackCompletion, resolve_stream_resume_state};
use nuvio_trackers::rewatch::{
    OptimisticRewatchRuns, RewatchRunPosition, apply_rewatch_run_positions, is_dismissal_overridden,
    is_rewatch_run_card, run_of,
};
use nuvio_trackers::state::{DELTA_PAGE_SIZE, entry_to_record};
use nuvio_trackers::tracking::WatchProgressSource;
use nuvio_trackers::trakt_episode_mapping::AddonEpisodeResolution;
use nuvio_trackers::{
    ContinueWatchingItem, MetadataEnrichment, PlaybackUpsert, RemoteProgressWriteDeduplicator,
    StreamResumeState, WatchProgressEntry, WatchProgressPlaybackSession, WatchProgressState,
};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, Manager};

/// `ServerItemRef.PREFIX`: media server items are never pushed.
const SERVER_ID_PREFIX: &str = "srv1:";
/// The event the UI listens to when a profile's progress changed.
pub const EVENT_WATCH_PROGRESS: &str = "watch-progress";

/// Process-wide progress sync state, reset with the account (`clearLocalState`).
#[derive(Default)]
pub struct ProgressSync {
    next_up: Mutex<Option<NextUpRow>>,
    dedupe: Mutex<RemoteProgressWriteDeduplicator>,
    /// `nuvioPullMutex`: one pull at a time.
    pull: tokio::sync::Mutex<()>,
    /// `metadataEnrichmentAttempts`: failed metadata fetches per playback id.
    enrichment_attempts: Mutex<HashMap<String, u32>>,
    /// Profiles whose rows were enriched once since the account loaded (`ensureLoaded`).
    enriched_profiles: Mutex<HashSet<i32>>,
    /// `metadataResolutionJob`: one resolution at a time.
    resolution: tokio::sync::Mutex<()>,
    /// `metadataResolutionRetryCoordinator`: the running resolution (a newer one replaces it) and
    /// the add-on metadata providers it ran with.
    retry: Mutex<MetadataResolutionRetryCoordinator>,
    /// `hasLoadedNuvioRemoteProgress`: profiles pulled since the account loaded.
    remote_loaded: Mutex<HashSet<i32>>,
    /// `providerMetadataOverlay` and the profile and progress source it belongs to.
    overlay: Mutex<ActiveOverlay>,
    /// `ContinueWatchingRewatchMarks`: the runs a mark of their card advanced here.
    rewatch_marks: Mutex<OptimisticRewatchRuns>,
}

/// The [`ProviderMetadataOverlay`] of the profile and progress source last read
/// (`activateSource` and `loadFromDisk` start it empty).
#[derive(Default)]
struct ActiveOverlay {
    target: Option<(i32, WatchProgressSource)>,
    overlay: ProviderMetadataOverlay,
}

impl ProgressSync {
    pub fn clear(&self) {
        self.next_up.lock().expect("next up").take();
        self.dedupe.lock().expect("progress dedupe").clear();
        self.enrichment_attempts
            .lock()
            .expect("enrichment attempts")
            .clear();
        self.enriched_profiles.lock().expect("enriched profiles").clear();
        self.remote_loaded.lock().expect("remote progress").clear();
        // `clearLocalState` → `providerMetadataOverlay.clear()` (`WatchProgressRepository.kt:357`).
        *self.overlay.lock().expect("metadata overlay") = ActiveOverlay::default();
        // `cancelMetadataResolution(resetProviderHistory = true)`.
        self.retry.lock().expect("metadata retry").reset();
        *self.rewatch_marks.lock().expect("rewatch marks") = OptimisticRewatchRuns::default();
    }

    /// The profile of the overlay last activated.
    fn active_overlay_profile(&self) -> Option<i32> {
        self.overlay
            .lock()
            .expect("metadata overlay")
            .target
            .map(|(profile, _)| profile)
    }

    /// `activateSource` / `loadFromDisk` (`WatchProgressRepository.kt:379, 471`): another profile
    /// or progress source starts with an empty overlay; whether it changed.
    fn activate_overlay(&self, profile: i32, source: WatchProgressSource) -> bool {
        let mut active = self.overlay.lock().expect("metadata overlay");
        if active.target == Some((profile, source)) {
            return false;
        }
        active.target = Some((profile, source));
        active.overlay.clear();
        true
    }

    /// `providerMetadataOverlay.project` for the active profile and source.
    fn project_overlay(
        &self,
        profile: i32,
        source: WatchProgressSource,
        entries: Vec<WatchProgressEntry>,
    ) -> Vec<WatchProgressEntry> {
        let active = self.overlay.lock().expect("metadata overlay");
        if active.target != Some((profile, source)) {
            return entries;
        }
        active.overlay.project(source, entries)
    }

    /// `providerMetadataOverlay.put` while the profile and source are still the active ones.
    fn put_overlay(
        &self,
        profile: i32,
        source: WatchProgressSource,
        key: (String, String),
        meta: MetadataEnrichment,
    ) -> bool {
        let mut active = self.overlay.lock().expect("metadata overlay");
        active.target == Some((profile, source)) && active.overlay.put(source, key, meta)
    }

    /// Whether this profile's progress was pulled since the account loaded.
    pub fn has_loaded_remote(&self, profile: i32) -> bool {
        self.remote_loaded
            .lock()
            .expect("remote progress")
            .contains(&profile)
    }

    fn backed_off(&self, entry: &WatchProgressEntry) -> bool {
        self.enrichment_attempts
            .lock()
            .expect("enrichment attempts")
            .get(&entry.video_id)
            .is_some_and(|attempts| *attempts >= METADATA_ENRICHMENT_MAX_ATTEMPTS)
    }

    fn record_enrichment(&self, entries: &[WatchProgressEntry], succeeded: bool) {
        let mut attempts = self.enrichment_attempts.lock().expect("enrichment attempts");
        for entry in entries {
            if succeeded {
                attempts.remove(&entry.video_id);
            } else {
                *attempts.entry(entry.video_id.clone()).or_default() += 1;
            }
        }
    }
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
struct Changed {
    profile: i32,
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as i64)
        .unwrap_or_default()
}

/// The stored rows of a profile.
pub fn load(api: &ApiState, profile: i32) -> WatchProgressState {
    match api.database().watch_progress_payload(profile) {
        Ok(payload) => WatchProgressState::decode(payload.as_deref()),
        Err(error) => {
            log::warn!("watch progress not readable: {error}");
            WatchProgressState::default()
        }
    }
}

/// Changes a profile's rows in one transaction; writes only when the payload changed.
fn update<T>(
    api: &ApiState,
    profile: i32,
    change: impl FnMut(&mut WatchProgressState) -> T,
) -> Result<T, String> {
    let mut change = change;
    api.database()
        .update_watch_progress(profile, |previous| {
            let mut state = WatchProgressState::decode(previous);
            let before = state.encode();
            let value = change(&mut state);
            let after = state.encode();
            ((after != before).then_some(after), value)
        })
        .map_err(|error| error.to_string())
}

pub(crate) fn notify(app: &AppHandle, profile: i32) {
    let _ = app.emit(EVENT_WATCH_PROGRESS, Changed { profile });
}

/// `WatchProgressRepository.applyExternalProgress`: imports server rows without uploading them.
pub(crate) fn apply_external_progress(
    api: &ApiState,
    profile: i32,
    app: Option<&AppHandle>,
    entries: Vec<WatchProgressEntry>,
) -> bool {
    if entries.is_empty() {
        return false;
    }
    match update(api, profile, |state| {
        state.apply_external_progress(entries.clone())
    }) {
        Ok(changed) => {
            if changed && let Some(app) = app {
                notify(app, profile);
            }
            changed
        }
        Err(error) => {
            log::warn!("external progress not stored: {error}");
            false
        }
    }
}

/// The registered account that may push, with its signed-in user id.
async fn registered(app: &AppHandle) -> Option<Arc<Accounts>> {
    let accounts = app.state::<Shell>().accounts().ok()?;
    accounts.cloud_database().await?;
    Some(accounts)
}

/// The row of a snapshot. A stream that breaks also "ends" for the engine (REV-01), and a seek onto a
/// dead link never gets there (REV-05): the row keeps what was played.
fn playback_entry(
    session: &WatchProgressPlaybackSession,
    snapshot: &PlayerPlaybackSnapshot,
    now: i64,
    completion: PlaybackCompletion,
) -> Option<WatchProgressEntry> {
    let ended = nuvio_trackers::completion::is_finished(snapshot, completion.source_threshold_percent);
    session.entry_with(
        snapshot.reached_ms(),
        snapshot.duration_ms,
        ended,
        now,
        completion,
    )
}

/// `upsertPlaybackProgress` / `flushPlaybackProgress`: stores the row the snapshot gives and,
/// with `sync_remote`, pushes it (`pushScrobbleToServer`). Blocking; never call it on the
/// player's UI thread.
pub fn record_playback(
    app: &AppHandle,
    session: &WatchProgressPlaybackSession,
    snapshot: &PlayerPlaybackSnapshot,
    sync_remote: bool,
    content_end_percent: Option<f64>,
) {
    // REV-05: a resume whose source gave nothing leaves its row as it was.
    if !snapshot.has_played {
        return;
    }
    let Some(api) = app.state::<Shell>().active() else {
        return;
    };
    let now = now_ms();
    let source = crate::tracking::progress_source(&api);
    let source_threshold_percent = source_completion_threshold(&api, source, content_end_percent);
    let completion = PlaybackCompletion {
        content_end_percent,
        source_threshold_percent,
    };
    let Some(mut candidate) = playback_entry(session, snapshot, now, completion) else {
        return;
    };
    // `progressProvider?.normalizeParentContentId`.
    if crate::trakt_progress::is_active(&api) {
        let video_id = (!session.video_id.trim().is_empty()).then_some(session.video_id.as_str());
        candidate.parent_meta_id =
            nuvio_trackers::trakt_ids::resolve_effective_content_id(&session.parent_meta_id, video_id);
    }
    if crate::mdblist_tracking::is_active(&api) {
        candidate.parent_meta_id =
            crate::mdblist_tracking::normalize_parent_content_id(app, &api, &session.parent_meta_id);
    }
    if crate::simkl_tracking::is_active(&api) {
        candidate.parent_meta_id =
            crate::simkl_tracking::normalize_parent_content_id(app, &api, &session.parent_meta_id);
    }
    let profile = session.profile_id;
    let provider_source = source != WatchProgressSource::NuvioSync;
    // `shouldCascadeCompletedProgressToWatchedHistory` (`WatchProgressRules.kt:172-175`): a provider
    // that owns completed history (Trakt, MDBList) records the watched mark itself.
    let cascade_to_watched = !source.owns_completed_history_projection();
    // `targetProfileId != currentProfileId` (`WatchProgressRepository.kt:1375-1398`): the row of a
    // profile that is no longer the active one (the player stayed open across a profile switch) is
    // only stored and pushed.
    let other_profile = profile != api.profile();
    let sync = app.state::<ProgressSync>();
    let result = update(&api, profile, |state| {
        let entry = state.resolve_identity(candidate.clone());
        if sync_remote
            && !sync
                .dedupe
                .lock()
                .expect("progress dedupe")
                .should_send(profile, &entry, now)
        {
            return None;
        }
        // `syncRemote && progressProvider == null`: only Nuvio Sync records a completion without
        // a duration by clearing the row (`WatchProgressRepository.kt:1415-1420`).
        Some((
            entry.clone(),
            state.apply_playback(entry, sync_remote && !provider_source && !other_profile),
        ))
    });
    let (entry, outcome) = match result {
        Ok(Some(outcome)) => outcome,
        Ok(None) => return,
        Err(error) => {
            log::warn!("watch progress not stored: {error}");
            return;
        }
    };
    if other_profile {
        if sync_remote && let PlaybackUpsert::Stored(stored) = outcome {
            push(app, Arc::clone(&api), profile, *stored);
        }
        return;
    }
    // `removeDismissedNextUpKeysForContent` once de-duplication passed, before the stored or
    // cleared outcome is published (`WatchProgressRepository.kt:1413-1415`).
    if entry.clears_next_up_dismissals() {
        clear_dismissed(app, &api, profile, &entry.parent_meta_id);
    }
    notify(app, profile);
    if let PlaybackUpsert::Stored(entry) = &outcome
        && entry.needs_remote_metadata_enrichment()
        && !app.state::<ProgressSync>().backed_off(entry)
    {
        spawn_metadata_resolution(app, profile);
    }
    if !sync_remote {
        if cascade_to_watched {
            crate::watched::on_progress_entry_updated(app, &api, profile, &entry, false);
        }
        return;
    }
    match outcome {
        PlaybackUpsert::Stored(stored) => push(app, Arc::clone(&api), profile, *stored),
        PlaybackUpsert::Cleared(removed) => push_delete(app, profile, removed),
    }
    if cascade_to_watched {
        crate::watched::on_progress_entry_updated(app, &api, profile, &entry, true);
    }
}

/// `completionThresholdPercent` of the active progress source: what it counts as watched is what the
/// app shows, so the local completion follows it. `None` for a source without a bar of its own.
fn source_completion_threshold(
    api: &ApiState,
    source: WatchProgressSource,
    content_end_percent: Option<f64>,
) -> Option<f64> {
    match source {
        WatchProgressSource::MdbList => Some(crate::mdblist_tracking::completion_threshold(
            api,
            content_end_percent,
        )),
        WatchProgressSource::Simkl => Some(crate::simkl_tracking::completion_threshold(
            api,
            content_end_percent,
        )),
        WatchProgressSource::Trakt | WatchProgressSource::NuvioSync => None,
    }
}

/// `pushScrobbleToServer`, then `recordSuccessfulPush`.
fn push(app: &AppHandle, api: Arc<ApiState>, profile: i32, entry: WatchProgressEntry) {
    if entry.parent_meta_id.starts_with(SERVER_ID_PREFIX) {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let Some(accounts) = registered(&app).await else {
            return;
        };
        if let Err(error) = accounts
            .push_watch_progress(profile, &[entry_to_record(&entry)])
            .await
        {
            log::warn!("watch progress push failed: {error}");
            return;
        }
        if let Err(error) = update(&api, profile, |state| {
            state.acknowledge_push(std::slice::from_ref(&entry))
        }) {
            log::warn!("watch progress push not acknowledged: {error}");
        }
    });
}

/// `clearProgress`: removes the rows of these playback ids (of one title, when given) and
/// pushes their delete.
pub fn clear_progress(
    app: &AppHandle,
    api: &Arc<ApiState>,
    profile: i32,
    video_ids: &[String],
    parent_meta_id: Option<&str>,
) {
    if video_ids.is_empty() {
        return;
    }
    // `clearProgress` with an active provider (`WatchProgressRepository.kt:1214-1229`): the
    // provider's rows of these playback ids go from the local store and from the provider;
    // nothing is deleted from Nuvio Sync.
    let source = crate::tracking::progress_source(api);
    if source != WatchProgressSource::NuvioSync {
        let entries = entries_to_clear(current_entries(app, api), video_ids, parent_meta_id);
        if let Err(error) = update(api, profile, |state| state.remove_stored_entries(&entries)) {
            log::warn!("watch progress not cleared: {error}");
        }
        // `provider.applyOptimisticRemoval(entriesToRemove)` before `publish()`
        // (`WatchProgressRepository.kt:1219-1222`): every listed row leaves the provider's snapshot
        // at once, before the background removal. Only Trakt overrides it
        // (`TraktTrackingProgressProvider.kt:116-126`; the default is a no-op, `TrackingReads.kt:163`).
        if source == WatchProgressSource::Trakt {
            app.state::<crate::trakt_progress::TraktProgress>()
                .apply_optimistic_removal_of(profile, &entries);
        }
        notify(app, profile);
        if !entries.is_empty() {
            remove_provider_progress(app, Arc::clone(api), source, entries);
        }
        return;
    }
    let removed = match update(api, profile, |state| {
        state.clear_progress(video_ids, parent_meta_id)
    }) {
        Ok(removed) => removed,
        Err(error) => {
            log::warn!("watch progress not cleared: {error}");
            return;
        }
    };
    if removed.is_empty() {
        return;
    }
    notify(app, profile);
    push_delete(app, profile, removed);
}

fn premiere_series_id(video_id: &str) -> Option<String> {
    nuvio_trackers::calendar::video_series_id(video_id)
}

fn normalize_premiere_name(name: &str) -> String {
    let mut out = String::new();
    let mut pending_space = false;
    for ch in name.to_lowercase().chars() {
        if ch.is_alphanumeric() {
            if pending_space && !out.is_empty() {
                out.push(' ');
            }
            pending_space = false;
            out.push(ch);
        } else {
            pending_space = true;
        }
    }
    out
}

fn premiere_namespace(id: &str) -> Option<String> {
    if id.starts_with("tt") {
        Some("imdb".into())
    } else {
        id.split_once(':').map(|(namespace, _)| namespace.to_lowercase())
    }
}

/// Library premiere rows as next-up inputs: `(sortTimestamp, item)`.
fn library_premiere_entries(
    app: &AppHandle,
    api: &Arc<ApiState>,
    profile: i32,
    prefs: &ContinueWatchingPreferences,
) -> Vec<(i64, ContinueWatchingItem)> {
    if !prefs.show_premieres_in_cw {
        return Vec::new();
    }
    let series = crate::calendar::premiere_series(app, api, profile);
    let now = now_ms();
    let mut result = Vec::new();
    for entry in series {
        let Some(premiere) = nuvio_trackers::calendar::premiere_episode(&entry) else {
            continue;
        };
        let Some(released_at) = nuvio_core::release_date::parse_episode_release_epoch_ms_in(
            Some(&premiere.released),
            &nuvio_core::release_date::SystemZone,
        ) else {
            continue;
        };
        let has_aired = released_at <= now;
        let in_window = if has_aired {
            now - released_at <= nuvio_trackers::calendar::PREMIERE_WINDOW_MS
        } else {
            prefs.show_unaired_next_up && released_at - now <= nuvio_trackers::calendar::PREMIERE_LEAD_MS
        };
        if !in_window || prefs.is_dismissed(&entry.content_id) {
            continue;
        }
        let mut progress_entry = WatchProgressEntry::new(
            &entry.content_type,
            &entry.content_id,
            &entry.content_type,
            &premiere.video_id,
            &entry.name,
        );
        progress_entry.logo.clone_from(&entry.logo);
        progress_entry.poster.clone_from(&entry.poster);
        progress_entry.background.clone_from(&entry.background);
        progress_entry.season_number = Some(1);
        progress_entry.episode_number = Some(1);
        progress_entry.episode_title = premiere.title.clone();
        progress_entry.episode_thumbnail.clone_from(&premiere.thumbnail);
        let mut item = progress_entry.to_continue_watching_item();
        item.is_next_up = true;
        item.is_release_alert = has_aired;
        item.is_premiere = true;
        item.released = Some(premiere.released.clone());
        result.push((if has_aired { released_at } else { 0 }, item));
    }
    result
}

/// `withLibraryPremieres`: adds premieres only for series without a next-up entry.
fn merge_library_premieres(
    next_up: &mut Vec<(i64, ContinueWatchingItem)>,
    premieres: Vec<(i64, ContinueWatchingItem)>,
) {
    let existing: HashSet<String> = next_up
        .iter()
        .map(|(_, item)| item.parent_meta_id.clone())
        .collect();
    next_up.extend(
        premieres
            .into_iter()
            .filter(|(_, item)| !existing.contains(&item.parent_meta_id)),
    );
}

/// `withoutShownPremieres`: drops premiere cards already represented by a normal row.
fn without_shown_premieres(items: Vec<ContinueWatchingItem>) -> Vec<ContinueWatchingItem> {
    if !items.iter().any(|item| item.is_premiere) {
        return items;
    }
    let shown: Vec<&ContinueWatchingItem> = items.iter().filter(|item| !item.is_premiere).collect();
    let shown_ids: HashSet<String> = shown
        .iter()
        .flat_map(|item| {
            let mut ids = vec![item.parent_meta_id.clone()];
            if let Some(id) = premiere_series_id(&item.video_id) {
                ids.push(id);
            }
            ids
        })
        .collect();
    let shown_by_name: HashMap<String, Vec<(String, std::collections::BTreeSet<String>)>> = {
        let mut map = HashMap::new();
        for item in shown {
            let mut ids = std::collections::BTreeSet::new();
            ids.insert(item.parent_meta_id.clone());
            if let Some(id) = premiere_series_id(&item.video_id) {
                ids.insert(id);
            }
            map.entry(normalize_premiere_name(&item.title))
                .or_insert_with(Vec::new)
                .push((item.parent_meta_id.clone(), ids));
        }
        map
    };
    items
        .into_iter()
        .filter(|item| {
            if !item.is_premiere {
                return true;
            }
            let id = &item.parent_meta_id;
            if shown_ids.contains(id) {
                return false;
            }
            let name = normalize_premiere_name(&item.title);
            let namespace = premiere_namespace(id);
            if name.is_empty() {
                return true;
            }
            !shown_by_name.get(&name).is_some_and(|others| {
                others.iter().any(|(_, ids)| {
                    namespace.as_ref().is_none_or(|ns| {
                        ids.iter()
                            .all(|other| premiere_namespace(other).as_ref() != Some(ns))
                    })
                })
            })
        })
        .collect()
}

/// Content ids of the cached next-up rows whose next episode has not aired yet.
pub(crate) fn next_up_upcoming_ids(app: &AppHandle, api: &Arc<ApiState>) -> HashSet<String> {
    let profile = api.profile();
    let source = crate::tracking::progress_source(api);
    let now = now_ms();
    let sync = app.state::<ProgressSync>();
    let guard = sync.next_up.lock().expect("next up");
    let Some(row) = guard.as_ref() else {
        return HashSet::new();
    };
    if row.scope.profile != profile || row.scope.source != source {
        return HashSet::new();
    }
    row.items
        .iter()
        .filter(|(_, item)| {
            !nuvio_core::release_date::is_episode_release_aired(item.released.as_deref(), now).unwrap_or(true)
        })
        .map(|(_, item)| item.parent_meta_id.clone())
        .collect()
}

/// The Home Continue Watching item of this playback id, as the row shows it.
pub async fn continue_watching_item(
    app: &AppHandle,
    api: &Arc<ApiState>,
    profile: i32,
    parent_meta_id: &str,
    video_id: &str,
) -> Option<ContinueWatchingItem> {
    let prefs = load_preferences(api, profile);
    let seeds_loaded = next_up_seed_source_loaded(app, api, profile);
    let data = home_items(app, api, profile, &prefs, false, None, seeds_loaded);
    let visit = crate::shuffle::home_visit(profile, None);
    let entries = current_entries(app, api);
    crate::shuffle::apply_home_shuffle_items(
        api,
        profile,
        data.items,
        &data.candidates,
        &data.entries,
        &entries,
        visit,
    )
    .into_iter()
    .find(|item| item.parent_meta_id == parent_meta_id && item.video_id == video_id)
}

/// `pushDeleteToServer`.
/// The rows `clearProgress` removes: these playback ids, of one title when given.
fn entries_to_clear(
    entries: Vec<WatchProgressEntry>,
    video_ids: &[String],
    parent_meta_id: Option<&str>,
) -> Vec<WatchProgressEntry> {
    entries
        .into_iter()
        .filter(|entry| {
            video_ids.contains(&entry.video_id)
                && parent_meta_id.is_none_or(|parent| entry.parent_meta_id == parent)
        })
        .collect()
}

/// `removeProviderProgress`: the active provider removes its own playback rows of these
/// entries (`provider.applyOptimisticRemoval` happens inside each provider's removal).
fn remove_provider_progress(
    app: &AppHandle,
    api: Arc<ApiState>,
    source: WatchProgressSource,
    entries: Vec<WatchProgressEntry>,
) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        match source {
            WatchProgressSource::MdbList => {
                crate::mdblist_tracking::remove_progress(&app, &api, &entries).await
            }
            WatchProgressSource::Simkl => crate::simkl_tracking::remove_progress(&app, &api, &entries).await,
            WatchProgressSource::Trakt => {
                for (parent_meta_id, season, episode) in trakt_removal_targets(&entries) {
                    crate::trakt_progress::remove_progress(&app, &api, &parent_meta_id, season, episode)
                        .await;
                }
            }
            WatchProgressSource::NuvioSync => {}
        }
    });
}

/// `pushDeleteToServer`: never while a provider is the progress source
/// (`WatchProgressRepository.kt:1502-1503`).
fn push_delete(app: &AppHandle, profile: i32, entries: Vec<WatchProgressEntry>) {
    if app
        .state::<Shell>()
        .active()
        .is_some_and(|api| crate::tracking::progress_source(&api) != WatchProgressSource::NuvioSync)
    {
        return;
    }
    let keys: Vec<String> = entries
        .iter()
        .filter(|entry| !entry.parent_meta_id.starts_with(SERVER_ID_PREFIX))
        .map(WatchProgressEntry::resolved_progress_key)
        .collect();
    if keys.is_empty() {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let Some(accounts) = registered(&app).await else {
            return;
        };
        if let Err(error) = accounts.delete_watch_progress(profile, &keys).await {
            log::warn!("watch progress delete failed: {error}");
        }
    });
}

/// `refreshForSource` for a provider source: with MDBList or Simkl active, refreshes the
/// provider instead of Nuvio and reports `true`. The caller holds the pull lock.
async fn refresh_provider_locked(app: &AppHandle, api: &ApiState, profile: i32, force: bool) -> bool {
    let Some(shared) = app
        .state::<Shell>()
        .active()
        .filter(|active| std::ptr::eq(active.as_ref(), api))
    else {
        return false;
    };
    let loaded = if crate::mdblist_tracking::is_active(api) {
        crate::mdblist_tracking::refresh(app, &shared, force).await;
        crate::mdblist_tracking::snapshot(app, &shared).has_loaded_remote_progress
    } else if crate::simkl_tracking::is_active(api) {
        crate::simkl_tracking::refresh(app, &shared).await;
        crate::simkl_tracking::snapshot(app, &shared).has_loaded_remote_progress
    } else {
        return false;
    };
    if loaded {
        app.state::<ProgressSync>()
            .remote_loaded
            .lock()
            .expect("remote progress")
            .insert(profile);
    }
    log::info!(
        "progress provider refreshed: loaded {loaded} [{} ms since start]",
        crate::logging::uptime_ms()
    );
    notify(app, profile);
    true
}

/// `refreshForSource` outside the account sync (a guest, or the coordinator): refreshes the
/// active provider's progress. Returns `false` when Nuvio Sync is the source.
pub(crate) async fn refresh_provider_source(app: &AppHandle, api: &Arc<ApiState>, force: bool) -> bool {
    if crate::trakt_progress::is_active(api) {
        crate::trakt_progress::refresh(app, api, force).await;
        return true;
    }
    let sync = app.state::<ProgressSync>();
    let _guard = sync.pull.lock().await;
    refresh_provider_locked(app, api, api.profile(), force).await
}

/// `pullNuvioSnapshotFromServer` (`force`) or `pullSupabaseDeltaFromServer`. Returns whether
/// the rows changed.
pub async fn pull(
    app: &AppHandle,
    accounts: &Accounts,
    api: &ApiState,
    profile: i32,
    force: bool,
) -> Result<bool, String> {
    // `refreshForSource` with Trakt as the source: the provider refreshes instead of Nuvio
    // (`WatchProgressRepository.kt:495-503`), as `refresh_provider_source` does.
    if crate::trakt_progress::is_active(api) {
        if let Some(shared) = app
            .state::<Shell>()
            .active()
            .filter(|active| std::ptr::eq(active.as_ref(), api))
        {
            // `TraktTrackingProgressProvider.refresh(force)`: a forced refresh (the full pull,
            // Clear Continue Watching cache) is `USER_INITIATED`, the others wait five minutes.
            crate::trakt_progress::refresh(app, &shared, force).await;
        }
        return Ok(false);
    }
    let sync = app.state::<ProgressSync>();
    let _guard = sync.pull.lock().await;
    if refresh_provider_locked(app, api, profile, force).await {
        return Ok(false);
    }
    // A forced refresh and the first delta both take a snapshot after reading the cursor.
    let changed = if force || !load(api, profile).delta_initialized {
        let cursor = accounts.watch_progress_delta_cursor(profile).await.ok();
        pull_snapshot(accounts, api, profile, cursor).await?
    } else {
        pull_delta(accounts, api, profile).await?
    };
    let newly_loaded = sync
        .remote_loaded
        .lock()
        .expect("remote progress")
        .insert(profile);
    log::info!(
        "watch progress pulled: changed {changed}, first {newly_loaded} [{} ms since start]",
        crate::logging::uptime_ms()
    );
    if changed {
        notify(app, profile);
        spawn_metadata_resolution(app, profile);
    } else if newly_loaded {
        // `hasLoadedRemoteProgress` gates the Home next-up resolution.
        notify(app, profile);
    }
    Ok(changed)
}

/// `pullFullFromAdapter`: the snapshot over the local rows; with the cursor read before it,
/// the delta starts there, otherwise the delta state resets.
async fn pull_snapshot(
    accounts: &Accounts,
    api: &ApiState,
    profile: i32,
    cursor: Option<i64>,
) -> Result<bool, String> {
    let records = accounts
        .pull_watch_progress(profile)
        .await
        .map_err(|error| error.to_string())?;
    update(api, profile, |state| {
        let changed = state.apply_snapshot(&records, cursor.is_none());
        if let Some(cursor) = cursor {
            state.delta_cursor_event_id = cursor;
            state.delta_initialized = true;
        }
        changed
    })
}

/// The delta pages from the stored cursor; a failed page falls back to a snapshot.
async fn pull_delta(accounts: &Accounts, api: &ApiState, profile: i32) -> Result<bool, String> {
    let mut changed = false;
    loop {
        let cursor = load(api, profile).delta_cursor_event_id;
        let events = match accounts
            .pull_watch_progress_delta(profile, cursor, DELTA_PAGE_SIZE)
            .await
        {
            Ok(events) => events,
            Err(error) => {
                log::warn!("watch progress delta unavailable, using the snapshot: {error}");
                return Ok(pull_snapshot(accounts, api, profile, None).await? || changed);
            }
        };
        if events.is_empty() {
            break;
        }
        let full = events.len() >= DELTA_PAGE_SIZE;
        changed |= update(api, profile, |state| {
            let result = state.apply_delta(&events);
            let last = events.iter().map(|event| event.event_id).max().unwrap_or(cursor);
            state.delta_cursor_event_id = state.delta_cursor_event_id.max(last);
            state.delta_initialized = true;
            result.changed
        })?;
        if !full {
            break;
        }
    }
    Ok(changed)
}

/// What the streams screen resumes from (`resolveStreamResumeState` over the stored row) and
/// the addon the row was played from.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamResume {
    #[serde(flatten)]
    state: StreamResumeState,
    provider_addon_id: Option<String>,
    last_updated_epoch_ms: Option<i64>,
}

#[tauri::command]
pub async fn watch_progress_resume(
    app: AppHandle,
    api: crate::auth::ActiveApi,
    video_id: String,
    parent_meta_id: Option<String>,
    season: Option<i32>,
    episode: Option<i32>,
    initial_position_ms: Option<i64>,
) -> StreamResume {
    let progress = nuvio_trackers::progress::progress_for_video(
        &current_entries(&app, &api.shared()),
        &video_id,
        parent_meta_id.as_deref(),
        season,
        episode,
    );
    StreamResume {
        state: resolve_stream_resume_state(progress.as_ref(), initial_position_ms, None, false),
        last_updated_epoch_ms: progress.as_ref().map(|entry| entry.last_updated_epoch_ms),
        provider_addon_id: progress.and_then(|entry| entry.provider_addon_id),
    }
}

/// `currentEntries` (`WatchProgressRepository.kt:1660-1675`): the active provider's rows with the
/// metadata resolved for their sparse rows, else the profile's own.
pub fn current_entries(app: &AppHandle, api: &Arc<ApiState>) -> Vec<WatchProgressEntry> {
    let profile = api.profile();
    let source = crate::tracking::progress_source(api);
    let entries = match source {
        WatchProgressSource::MdbList => crate::mdblist_tracking::snapshot(app, api).entries,
        WatchProgressSource::Simkl => crate::simkl_tracking::snapshot(app, api).entries,
        WatchProgressSource::Trakt => {
            // `activateSource` before the read: a newly active Trakt source starts empty.
            activate_source(app, profile, source);
            app.state::<crate::trakt_progress::TraktProgress>()
                .view(app, api)
                .entries
        }
        WatchProgressSource::NuvioSync => {
            activate_source(app, profile, source);
            return load(api, profile).entries();
        }
    };
    with_provider_metadata(app, profile, source, entries)
}

/// `activateSource` (`WatchProgressRepository.kt:466-476`) and the overlay reset of
/// `loadFromDisk` (`:379`), on the first read for another profile or progress source: the
/// overlay starts empty and the new rows are resolved.
fn activate_source(app: &AppHandle, profile: i32, source: WatchProgressSource) {
    let sync = app.state::<ProgressSync>();
    let previous_profile = sync.active_overlay_profile();
    if !sync.activate_overlay(profile, source) {
        return;
    }
    // `cancelMetadataResolution`: another profile (`loadFromDisk`) forgets the providers the last
    // resolutions ran with, another source (`activateSource`) only stops the running one
    // (`WatchProgressRepository.kt:375, 470, 1007-1015`).
    {
        let mut retry = sync.retry.lock().expect("metadata retry");
        if previous_profile == Some(profile) {
            retry.invalidate_active_resolution();
        } else {
            retry.reset();
        }
    }
    // `activeProgressProvider()?.onActivated()` (`:472`): for Trakt, the stored snapshot shows at
    // once and a sync follows.
    if source == WatchProgressSource::Trakt {
        crate::trakt_progress::on_activated(app);
    }
    spawn_metadata_resolution(app, profile);
}

/// `providerMetadataOverlay.project`: a provider's rows with the metadata resolved for them.
fn with_provider_metadata(
    app: &AppHandle,
    profile: i32,
    source: WatchProgressSource,
    entries: Vec<WatchProgressEntry>,
) -> Vec<WatchProgressEntry> {
    activate_source(app, profile, source);
    app.state::<ProgressSync>()
        .project_overlay(profile, source, entries)
}

/// The provider's `changes` while it is the active source (`WatchProgressRepository.kt:285-297`):
/// the views that read it update and its sparse rows are resolved.
pub(crate) fn on_provider_changed(app: &AppHandle, api: &Arc<ApiState>) {
    let profile = api.profile();
    notify(app, profile);
    spawn_metadata_resolution(app, profile);
}

/// `resolveRemoteMetadata` for the active profile, in the background.
fn spawn_metadata_resolution(app: &AppHandle, profile: i32) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move { resolve_remote_metadata(&app, profile).await });
}

/// `resolveRemoteMetadata` (`WatchProgressRepository.kt:1044-1140`): fetches the metadata of the
/// newest sparse rows of the active source (64 at most, four titles at a time, three attempts
/// each). The profile's own rows store what it adds to them; a provider's rows keep it in the
/// provider metadata overlay.
async fn resolve_remote_metadata(app: &AppHandle, profile: i32) {
    let sync = app.state::<ProgressSync>();
    let Some(api) = app.state::<Shell>().active() else {
        return;
    };
    if api.profile() != profile {
        return;
    }
    // `needsResolution.isEmpty() -> return`: with nothing to resolve the running resolution goes on.
    if metadata_resolution_groups(&current_entries(app, &api), |entry| sync.backed_off(entry)).is_empty() {
        return;
    }
    // `beginResolution` + `metadataResolutionJob?.cancel()`: this resolution replaces the running
    // one, which stops at its next result and frees the lock.
    let generation = sync
        .retry
        .lock()
        .expect("metadata retry")
        .begin_resolution(metadata_provider_fingerprint(&api).as_deref());
    {
        let _guard = sync.resolution.lock().await;
        run_metadata_resolution(app, &sync, &api, profile, generation).await;
    }
    // `finishResolution` (the `finally` block): add-on metadata providers that became ready while
    // it ran call for another resolution (`WatchProgressRepository.kt:1129-1138`).
    let retry = sync
        .retry
        .lock()
        .expect("metadata retry")
        .finish_resolution(generation, metadata_provider_fingerprint(&api).as_deref());
    if retry
        && app
            .state::<Shell>()
            .active()
            .is_some_and(|active| Arc::ptr_eq(&active, &api))
    {
        spawn_metadata_resolution(app, api.profile());
    }
}

/// `AddonsUiState.metadataProviderReadiness().fingerprint` of the active add-on profile.
fn metadata_provider_fingerprint(api: &ApiState) -> Option<String> {
    api.addon_list()
        .ok()
        .and_then(|addons| nuvio_trackers::continue_watching::metadata_provider_fingerprint(&addons))
}

/// `retryMetadataResolutionWhenAddonMetaProvidersReady` (`WatchProgressRepository.kt:996-1005`): an
/// add-on change whose ready metadata providers the last resolution did not run with resolves the
/// sparse rows again, once the Continue Watching rows were read (`hasLoaded`).
pub(crate) fn on_addons_changed(app: &AppHandle) {
    let Some(api) = app.state::<Shell>().active() else {
        return;
    };
    let profile = api.profile();
    let sync = app.state::<ProgressSync>();
    if !sync
        .enriched_profiles
        .lock()
        .expect("enriched profiles")
        .contains(&profile)
    {
        return;
    }
    let Some(fingerprint) = metadata_provider_fingerprint(&api) else {
        return;
    };
    if sync
        .retry
        .lock()
        .expect("metadata retry")
        .request_for_providers(&fingerprint)
    {
        spawn_metadata_resolution(app, profile);
    }
}

/// The body of the `metadataResolutionJob`: stops as soon as a newer resolution replaced it.
async fn run_metadata_resolution(
    app: &AppHandle,
    sync: &ProgressSync,
    api: &Arc<ApiState>,
    profile: i32,
    generation: u64,
) {
    let is_current = || sync.retry.lock().expect("metadata retry").is_active(generation);
    if !is_current() || api.profile() != profile {
        return;
    }
    // `providersObservedBeforeFetch`.
    if let Some(fingerprint) = metadata_provider_fingerprint(api) {
        sync.retry
            .lock()
            .expect("metadata retry")
            .providers_observed_before_fetch(generation, &fingerprint);
    }
    let source = crate::tracking::progress_source(api);
    let groups = metadata_resolution_groups(&current_entries(app, api), |entry| sync.backed_off(entry));
    if groups.is_empty() {
        return;
    }
    let mut results = futures::stream::iter(groups)
        .map(|((id, kind), entries)| {
            let api = Arc::clone(api);
            async move { (fetch_metadata(&api, &kind, &id).await, (id, kind), entries) }
        })
        .buffer_unordered(METADATA_RESOLUTION_CONCURRENCY);
    while let Some((meta, key, entries)) = results.next().await {
        // `ensureActive()` (a newer resolution replaced this one) and `isActiveMetadataTarget`: the
        // same account, profile and source.
        if !is_current()
            || app
                .state::<Shell>()
                .active()
                .is_none_or(|active| !Arc::ptr_eq(&active, api))
            || api.profile() != profile
            || crate::tracking::progress_source(api) != source
        {
            return;
        }
        let Some(meta) = meta else {
            sync.record_enrichment(&entries, false);
            continue;
        };
        sync.record_enrichment(&entries, true);
        let applied = if source == WatchProgressSource::NuvioSync {
            let keys: Vec<String> = entries
                .iter()
                .map(WatchProgressEntry::resolved_progress_key)
                .collect();
            match update(api, profile, |state| state.apply_metadata(&keys, &meta)) {
                Ok(count) => count > 0,
                Err(error) => {
                    log::warn!("watch progress metadata not stored: {error}");
                    false
                }
            }
        } else {
            sync.put_overlay(profile, source, key, meta)
        };
        if applied {
            notify(app, profile);
        }
    }
}

/// `fetchRemoteMetadataGroup`: up to three attempts, 750 ms then 1.5 s apart.
async fn fetch_metadata(api: &ApiState, kind: &str, id: &str) -> Option<MetadataEnrichment> {
    for attempt in 1..=METADATA_FETCH_ATTEMPTS {
        if attempt > 1 {
            let delay = METADATA_RETRY_BASE_DELAY_MS << (attempt - 2);
            tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
        }
        match crate::api::fetch_meta(api, kind, id).await {
            Ok(meta) => return Some(MetadataEnrichment::from(&meta)),
            Err(error) => log::debug!("watch progress metadata for {kind}/{id} failed: {error}"),
        }
    }
    None
}

/// The `isHomeNextUpSeedSourceLoaded` inputs of the active progress source
/// (`HomeScreen.kt:410-422`): its remote progress (without a registered account the local Nuvio
/// state is authoritative, `refreshNuvioSource`) and the watched history (the stored payload is
/// always read, so `isLoaded` holds; `hasLoadedRemoteItems` per source).
fn next_up_seed_source_loaded(app: &AppHandle, api: &Arc<ApiState>, profile: i32) -> bool {
    let source = crate::tracking::progress_source(api);
    // `activateSource` runs `onActivated()` before Home reads `hasLoadedRemoteProgress`
    // (`WatchProgressRepository.kt:466-476`): a source that becomes active again is cleared before
    // its loaded state is read, so the gate never sees the earlier session's state (review RTRR-01).
    activate_source(app, profile, source);
    // TST-31: whether a registered account owns the progress, without the account's session lock
    // (a token refresh holds it across the network); `HomeScreen` reads the auth state flow.
    let registered = app
        .state::<Shell>()
        .accounts()
        .is_ok_and(|accounts| accounts.has_registered_session());
    let remote_progress = match source {
        WatchProgressSource::Trakt => {
            app.state::<crate::trakt_progress::TraktProgress>()
                .view(app, api)
                .has_loaded_remote
        }
        WatchProgressSource::MdbList => {
            crate::mdblist_tracking::snapshot(app, api).has_loaded_remote_progress
        }
        WatchProgressSource::Simkl => crate::simkl_tracking::snapshot(app, api).has_loaded_remote_progress,
        WatchProgressSource::NuvioSync => {
            !registered || app.state::<ProgressSync>().has_loaded_remote(profile)
        }
    };
    is_seed_source_loaded(
        source.owns_completed_history_projection(),
        remote_progress,
        true,
        crate::watched::has_loaded_remote_items(app, api, profile, registered),
    )
}

/// The Home Continue Watching rows of the active profile and the preferences that shape them.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContinueWatchingRows {
    items: Vec<ContinueWatchingItem>,
    /// `splitUpcomingItems`: the Upcoming row (only with `SPLIT_UPCOMING`).
    upcoming: Vec<ContinueWatchingItem>,
    preferences: ContinueWatchingPreferences,
    premiere_next_change_ms: Option<i64>,
}

/// The Home Continue Watching rows of the active profile (in-progress and next-up items). The
/// first call for a profile also starts the metadata enrichment of its sparse rows.
#[tauri::command]
pub async fn continue_watching_items(
    app: AppHandle,
    api: crate::auth::ActiveApi,
    refresh: bool,
    online: bool,
    visit: Option<i64>,
) -> ContinueWatchingRows {
    let started = std::time::Instant::now();
    let profile = api.profile();
    let first = app
        .state::<ProgressSync>()
        .enriched_profiles
        .lock()
        .expect("enriched profiles")
        .insert(profile);
    if first {
        spawn_metadata_resolution(&app, profile);
    }
    let prefs = load_preferences(&api, profile);
    let shared = api.shared();
    let seeds_loaded = next_up_seed_source_loaded(&app, &shared, profile);
    let gate_ms = started.elapsed().as_millis();
    let data = home_items(
        &app,
        &shared,
        profile,
        &prefs,
        refresh,
        Some(online),
        seeds_loaded,
    );
    // `HomeEpisodeShuffle`: shuffle metadata resolves asynchronously; never block the local
    // progress + cw_enrichment_cache rows on network fetches. When new metadata lands, emit the
    // progress refresh event so Home recomputes the rows.
    let prefetch_app = app.clone();
    let prefetch_api = Arc::clone(&shared);
    let prefetch_items = data.items.clone();
    let prefetch_candidates = data.candidates.clone();
    tauri::async_runtime::spawn(async move {
        if !crate::shuffle::prefetch_home_shuffle_meta(
            &prefetch_api,
            profile,
            &prefetch_items,
            &prefetch_candidates,
        )
        .await
        {
            return;
        }
        if prefetch_api.profile() != profile
            || prefetch_app
                .state::<Shell>()
                .active()
                .is_none_or(|active| !Arc::ptr_eq(&active, &prefetch_api))
        {
            return;
        }
        notify(&prefetch_app, profile);
    });
    let visit = crate::shuffle::home_visit(profile, visit);
    let entries = current_entries(&app, &shared);
    let items = crate::shuffle::apply_home_shuffle_items(
        &shared,
        profile,
        data.items,
        &data.candidates,
        &data.entries,
        &entries,
        visit,
    );
    let now = now_ms();
    let (items, upcoming) = preferences::split_upcoming(items, prefs.sort_mode, now);
    let premiere_next_change_ms = crate::calendar::premiere_series(&app, &shared, profile)
        .into_iter()
        .filter_map(|entry| {
            let premiere = nuvio_trackers::calendar::premiere_episode(&entry)?;
            nuvio_core::release_date::parse_episode_release_epoch_ms_in(
                Some(&premiere.released),
                &nuvio_core::release_date::SystemZone,
            )
        })
        .flat_map(|released_at| {
            [
                released_at - nuvio_trackers::calendar::PREMIERE_LEAD_MS,
                released_at,
                released_at + nuvio_trackers::calendar::PREMIERE_WINDOW_MS,
            ]
        })
        .filter(|at| *at > now)
        .min();
    // TST-31: when the Continue Watching rows were ready and what they waited on.
    let level = if first || gate_ms >= 250 {
        log::Level::Info
    } else {
        log::Level::Debug
    };
    log::log!(
        level,
        "continue watching rows: {} + {} upcoming in {} ms (seed gate {} ms, seeds loaded {}){} [{} ms since start]",
        items.len(),
        upcoming.len(),
        started.elapsed().as_millis(),
        gate_ms,
        seeds_loaded,
        if first { ", first for this profile" } else { "" },
        crate::logging::uptime_ms()
    );
    ContinueWatchingRows {
        items,
        upcoming,
        preferences: prefs,
        premiere_next_change_ms,
    }
}

/// `ContinueWatchingPreferencesRepository.ensureLoaded` for a profile. Dismissals stored by
/// earlier builds under `continue_watching.dismissed` move into the payload once.
pub fn load_preferences(api: &ApiState, profile: i32) -> ContinueWatchingPreferences {
    let database = api.database();
    let key = nuvio_storage::profile_setting_key(preferences::STORAGE_KEY, profile);
    let stored = database.get_setting(&key).ok().flatten();
    let mut prefs = ContinueWatchingPreferences::from_payload(stored.as_deref());
    let legacy = nuvio_storage::profile_setting_key("continue_watching.dismissed", profile);
    if let Ok(Some(raw)) = database.get_setting(&legacy) {
        let ids: Vec<String> = serde_json::from_str(&raw).unwrap_or_default();
        let added = ids.iter().filter(|id| prefs.add_dismissed(id)).count();
        let payload = prefs.to_payload_over(stored.as_deref());
        if added == 0 || database.set_setting(&key, &payload).is_ok() {
            let _ = database.remove_setting(&legacy);
        }
    }
    prefs
}

/// `persist`: writes the payload; the caller notifies after releasing the next-up lock.
fn write_preferences(
    api: &ApiState,
    profile: i32,
    prefs: &ContinueWatchingPreferences,
) -> Result<(), String> {
    let key = nuvio_storage::profile_setting_key(preferences::STORAGE_KEY, profile);
    let stored = api
        .database()
        .get_setting(&key)
        .map_err(|error| error.to_string())?;
    api.database()
        .set_setting(&key, &prefs.to_payload_over(stored.as_deref()))
        .map_err(|error| error.to_string())
}

/// Changes a profile's preferences under the next-up lock; writes only on a change.
fn update_preferences(
    app: &AppHandle,
    api: &ApiState,
    profile: i32,
    change: impl FnOnce(&mut ContinueWatchingPreferences) -> bool,
) -> Result<bool, String> {
    let sync = app.state::<ProgressSync>();
    {
        let _guard = sync.next_up.lock().expect("next up");
        let mut prefs = load_preferences(api, profile);
        if !change(&mut prefs) {
            return Ok(false);
        }
        write_preferences(api, profile, &prefs)?;
    }
    if profile == api.profile() {
        api.notify(crate::api::Change::ProfileSettings);
    }
    Ok(true)
}

/// `removeDismissedNextUpKeysForContent`.
pub fn clear_dismissed(app: &AppHandle, api: &ApiState, profile: i32, content_id: &str) {
    if let Err(error) = update_preferences(app, api, profile, |prefs| {
        prefs.remove_dismissed_for_content(content_id)
    }) {
        log::warn!("next-up dismissal not cleared: {error}");
    }
}

#[tauri::command]
pub async fn continue_watching_preferences_get(api: crate::auth::ActiveApi) -> ContinueWatchingPreferences {
    load_preferences(&api, api.profile())
}

/// The setters of `ContinueWatchingPreferencesRepository`: stores the edited fields (the
/// dismissed keys stay as stored) and refreshes the Home rows.
#[tauri::command]
pub async fn continue_watching_preferences_set(
    app: AppHandle,
    api: crate::auth::ActiveApi,
    preferences: ContinueWatchingPreferences,
) -> Result<ContinueWatchingPreferences, String> {
    let profile = api.profile();
    let mut stored = None;
    update_preferences(&app, &api, profile, |prefs| {
        let next = prefs.with_settings(&preferences);
        let changed = next != *prefs;
        *prefs = next.clone();
        stored = Some(next);
        changed
    })?;
    notify(&app, profile);
    Ok(stored.unwrap_or(preferences))
}

/// The profile and effective progress source a Continue Watching cache belongs to
/// (`ContinueWatchingEnrichmentCache` keys per source).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CacheScope {
    profile: i32,
    source: WatchProgressSource,
}

impl CacheScope {
    fn key(self) -> String {
        let suffix = self
            .source
            .provider_id()
            .map_or("nuvio_sync", |provider| provider.storage_id());
        nuvio_storage::profile_setting_key(&format!("cw_enrichment_cache_{suffix}"), self.profile)
    }

    fn active(self, api: &ApiState) -> bool {
        api.profile() == self.profile && crate::tracking::progress_source(api) == self.source
    }
}

struct NextUpRow {
    owner: std::sync::Weak<ApiState>,
    scope: CacheScope,
    candidates: Arc<Vec<Seed>>,
    items: Vec<(i64, ContinueWatchingItem)>,
    online: bool,
    /// `showUnairedNextUp` the items were resolved with.
    show_unaired: bool,
    /// `isHomeNextUpSeedSourceLoaded` when the row was built: nothing resolves or is cached
    /// before the seed sources are loaded.
    seeds_loaded: bool,
    snapshot: NextUpCache,
    /// The titles whose next up has not resolved (`settledNextUpSeeds` has the others).
    unsettled: HashSet<String>,
    /// `ShownContinueWatchingItems`: the cards last shown.
    shown: Vec<ContinueWatchingItem>,
}

/// `ContinueWatchingEnrichmentCache.clearAll`: drops a profile's stored enrichment caches (the
/// next-up and in-progress sections of every progress source) and the row in memory.
pub fn clear_enrichment_cache(app: &AppHandle, api: &ApiState, profile: i32) {
    let sync = app.state::<ProgressSync>();
    let mut row = sync.next_up.lock().expect("next up");
    if row
        .as_ref()
        .is_some_and(|row| row.scope.profile == profile && std::ptr::eq(row.owner.as_ptr(), api))
    {
        row.take();
    }
    for source in [
        WatchProgressSource::NuvioSync,
        WatchProgressSource::Trakt,
        WatchProgressSource::Simkl,
        WatchProgressSource::MdbList,
    ] {
        if let Err(error) = api
            .database()
            .remove_setting(&CacheScope { profile, source }.key())
        {
            log::warn!("cannot clear next-up cache: {error}");
        }
    }
}

/// Settings → Advanced → Clear Continue Watching cache (`AdvancedSettingsPage.kt:249-256`):
/// enrichment cache, calendar expiry and a forced watch-progress refresh from the server
/// (`clearLocalAndForceSnapshotRefreshFromServer`). The local rows stay: the snapshot keeps the
/// rows not pushed yet (`pullFullFromAdapter(preserveLocalEntries = true)`) and a guest has no
/// server snapshot at all.
#[tauri::command]
pub async fn watch_progress_clear_cache(app: AppHandle, api: crate::auth::ActiveApi) -> Result<(), String> {
    let profile = api.profile();
    clear_enrichment_cache(&app, &api.shared(), profile);
    crate::calendar::expire_all(&api).await;
    if let Ok(accounts) = app.state::<crate::auth::Shell>().accounts() {
        let _ = pull(&app, &accounts, &api.shared(), profile, true).await;
    }
    notify(&app, profile);
    Ok(())
}

fn read_snapshot(api: &ApiState, scope: CacheScope) -> NextUpCache {
    let key = scope.key();
    match api.database().get_setting(&key) {
        Ok(Some(raw)) => match serde_json::from_str(&raw) {
            Ok(snapshot) => snapshot,
            Err(_) => {
                let _ = api.database().remove_setting(&key);
                NextUpCache::default()
            }
        },
        Ok(None) => NextUpCache::default(),
        Err(error) => {
            log::warn!("cannot load next-up cache: {error}");
            NextUpCache::default()
        }
    }
}

impl NextUpRow {
    /// `allContinueWatchingItems`: the progress rows, the next-up cards, the cards that wait for
    /// theirs and the premieres.
    fn cards(
        &mut self,
        entries: &[WatchProgressEntry],
        library_premieres: Vec<(i64, ContinueWatchingItem)>,
        is_dismissed: impl Fn(&str) -> bool,
        is_hidden: impl Fn(&str) -> bool,
    ) -> Vec<ContinueWatchingItem> {
        let in_progress = self.snapshot.in_progress_by_key();
        let mut next_up = self.items.clone();
        if !self.unsettled.is_empty() && !self.shown.is_empty() {
            let placed: HashSet<String> = merge_home_items_with_cache(entries, &in_progress, &next_up)
                .into_iter()
                .map(|item| item.parent_meta_id)
                .collect();
            let pending: Vec<Seed> = self
                .candidates
                .iter()
                .filter(|seed| self.unsettled.contains(&seed.id))
                .cloned()
                .collect();
            next_up.extend(cards_awaiting_next_up(
                &self.shown,
                &placed,
                &pending,
                is_dismissed,
                is_hidden,
            ));
        }
        merge_library_premieres(&mut next_up, library_premieres);
        self.shown = without_shown_premieres(merge_home_items_with_cache(entries, &in_progress, &next_up));
        self.shown.clone()
    }

    /// `saveContinueWatchingSnapshots`: the next-up cards and the visible progress rows.
    fn save(&mut self, api: &ApiState, entries: Option<&[WatchProgressEntry]>) {
        let next_up = self.snapshot.replace(&self.candidates, &self.items, now_ms());
        let in_progress = entries.is_some_and(|entries| self.snapshot.replace_in_progress(entries));
        if !next_up && !in_progress {
            return;
        }
        let key = self.scope.key();
        if let Ok(raw) = serde_json::to_string(&self.snapshot)
            && let Err(error) = api.database().set_setting(&key, &raw)
        {
            log::warn!("cannot save next-up cache: {error}");
        }
    }
}

/// The runs the row shows: the account's, with the ones a mark advanced here.
fn row_runs(app: &AppHandle, api: &Arc<ApiState>, profile: i32) -> Vec<RewatchRunPosition> {
    let account_runs = crate::simkl_tracking::rewatch_runs(app, api);
    app.state::<ProgressSync>()
        .rewatch_marks
        .lock()
        .expect("rewatch marks")
        .row_runs(profile, &account_runs)
}

/// `ContinueWatchingRewatchMarks.recordMark`: the card of a run moves on at once; the account's run
/// takes over when it reports the same episode or a later one, or after 30 s.
pub(crate) fn record_rewatch_mark(
    app: &AppHandle,
    api: &Arc<ApiState>,
    profile: i32,
    item: &ContinueWatchingItem,
) {
    let account_runs = crate::simkl_tracking::rewatch_runs(app, api);
    let Some(run) = app
        .state::<ProgressSync>()
        .rewatch_marks
        .lock()
        .expect("rewatch marks")
        .record_mark(profile, item, &account_runs, now_ms())
    else {
        return;
    };
    let app = app.clone();
    let api = Arc::clone(api);
    tauri::async_runtime::spawn(async move {
        crate::simkl_tracking::wait_for_run(&app, &api, &run).await;
        let released = app
            .state::<ProgressSync>()
            .rewatch_marks
            .lock()
            .expect("rewatch marks")
            .release(profile, &run);
        if released {
            notify(&app, profile);
        }
    });
}

struct HomeItemsData {
    items: Vec<ContinueWatchingItem>,
    entries: Vec<WatchProgressEntry>,
    candidates: Vec<Seed>,
}

/// Resolves library premieres before taking the next-up lock: the calendar target path reads
/// the cached row through `next_up_upcoming_ids`, which locks the same non-reentrant mutex.
fn with_home_premieres<R>(
    sync: &ProgressSync,
    prefs: &ContinueWatchingPreferences,
    resolve_premieres: impl FnOnce() -> Vec<(i64, ContinueWatchingItem)>,
    body: impl FnOnce(&mut Option<NextUpRow>, Vec<(i64, ContinueWatchingItem)>) -> R,
) -> R {
    let library_premieres = if prefs.show_premieres_in_cw {
        resolve_premieres()
    } else {
        Vec::new()
    };
    let mut cache = sync.next_up.lock().expect("next up");
    body(&mut cache, library_premieres)
}

fn home_items(
    app: &AppHandle,
    api: &Arc<ApiState>,
    profile: i32,
    prefs: &ContinueWatchingPreferences,
    refresh: bool,
    online: Option<bool>,
    seeds_loaded: bool,
) -> HomeItemsData {
    // `HomeScreen` with the active progress provider: its rows, hidden (dropped) shows, the
    // days window and next-up seed policy; the provider owns completed history.
    let now = now_ms();
    let scope = CacheScope {
        profile,
        source: crate::tracking::progress_source(api),
    };
    // A series the user is watching again follows its run, whatever the progress source is.
    let runs = row_runs(app, api, profile);
    let with_runs = |seeds: Vec<Seed>| apply_rewatch_run_positions(seeds, &runs);
    let (entries, mut candidates, hidden) = if scope.source == WatchProgressSource::Trakt {
        activate_source(app, profile, scope.source);
        let view = app.state::<crate::trakt_progress::TraktProgress>().view(app, api);
        let progress = app.state::<crate::trakt_progress::TraktProgress>();
        let visible: Vec<WatchProgressEntry> =
            with_provider_metadata(app, profile, scope.source, view.entries)
                .into_iter()
                .filter(|entry| {
                    !view.hidden.contains(&entry.parent_meta_id)
                        && !progress.is_hidden(app, api, &entry.parent_meta_id)
                })
                .collect();
        let seed_entries: Vec<WatchProgressEntry> = visible
            .iter()
            .filter(|entry| {
                !entry.is_effectively_completed()
                    || nuvio_trackers::trakt_progress::should_use_as_next_up_seed(entry, now)
            })
            .cloned()
            .collect();
        let mut candidates = with_runs(seeds(&seed_entries, &[], prefs.up_next_from_furthest_episode));
        if let Some(cutoff) = view.cutoff_epoch_ms {
            candidates.retain(|seed| seed.timestamp >= cutoff);
        }
        let windowed = match view.cutoff_epoch_ms {
            Some(cutoff) => visible
                .into_iter()
                .filter(|entry| entry.last_updated_epoch_ms >= cutoff)
                .collect(),
            None => visible,
        };
        (windowed, candidates, view.hidden)
    } else if scope.source == WatchProgressSource::Simkl {
        // The default provider policies, as for MDBList; Simkl's On Hold and Dropped shows are
        // hidden.
        let view = crate::simkl_tracking::snapshot(app, api);
        let visible: Vec<WatchProgressEntry> =
            with_provider_metadata(app, profile, scope.source, view.entries)
                .into_iter()
                .filter(|entry| {
                    !view.hidden.contains(&entry.parent_meta_id)
                        && !crate::simkl_tracking::is_hidden_from_progress(app, api, &entry.parent_meta_id)
                })
                .collect();
        let seed_entries: Vec<WatchProgressEntry> = visible
            .iter()
            .filter(|entry| {
                !entry.is_effectively_completed()
                    || entry.should_use_as_completed_seed_for_continue_watching()
            })
            .cloned()
            .collect();
        // Simkl does not own completed history: its watched history seeds next up, without the
        // hidden and dropped titles (`HomeScreen.kt:266-268, 302-305`).
        let watched = next_up_watched_items(scope.source, crate::watched::load(api, profile).items(), |id| {
            view.hidden.contains(id) || crate::simkl_tracking::is_hidden_from_progress(app, api, id)
        });
        let candidates = with_runs(seeds(
            &seed_entries,
            &watched,
            prefs.up_next_from_furthest_episode,
        ));
        (visible, candidates, view.hidden)
    } else if scope.source == WatchProgressSource::MdbList {
        // The default provider policies: no age window, completed seeds as
        // `shouldUseAsCompletedSeedForContinueWatching`, dropped shows hidden.
        let view = crate::mdblist_tracking::snapshot(app, api);
        let visible: Vec<WatchProgressEntry> =
            with_provider_metadata(app, profile, scope.source, view.entries)
                .into_iter()
                .filter(|entry| {
                    !view.hidden.contains(&entry.parent_meta_id)
                        && !crate::mdblist_tracking::is_hidden_from_progress(app, api, &entry.parent_meta_id)
                })
                .collect();
        let seed_entries: Vec<WatchProgressEntry> = visible
            .iter()
            .filter(|entry| {
                !entry.is_effectively_completed()
                    || entry.should_use_as_completed_seed_for_continue_watching()
            })
            .cloned()
            .collect();
        let candidates = with_runs(seeds(&seed_entries, &[], prefs.up_next_from_furthest_episode));
        (visible, candidates, view.hidden)
    } else {
        let entries = load(api, profile).entries();
        let watched = next_up_watched_items(scope.source, crate::watched::load(api, profile).items(), |_| {
            false
        });
        let candidates = with_runs(seeds(&entries, &watched, prefs.up_next_from_furthest_episode));
        (entries, candidates, HashSet::new())
    };
    // The cached in-progress cards only fill the metadata of live rows
    // (`cachedInProgressByProgressKey`, `HomeScreen.kt:494-508, 1747-1762`); they never become
    // rows of their own, so an offline Trakt start shows the cached next-up cards only.
    let show_unaired = prefs.show_unaired_next_up;
    let sync = app.state::<ProgressSync>();
    let mut data = with_home_premieres(
        &sync,
        prefs,
        || library_premiere_entries(app, api, profile, prefs),
        |cache, library_premieres| {
            if !scope.active(api) {
                return HomeItemsData {
                    items: Vec::new(),
                    entries,
                    candidates,
                };
            }
            // `withoutLiveRewatchDismissals`: a run on screen outranks the dismissal of its title.
            let leading = candidates.clone();
            let is_dismissed =
                |id: &str| prefs.is_dismissed(id) && !is_dismissal_overridden(&leading, &runs, id);
            candidates.retain(|seed| !is_dismissed(&seed.id));
            let is_waiting_hidden = |id: &str| hidden.contains(id);
            let owner = Arc::downgrade(api);
            let previous = cache
                .as_mut()
                .filter(|row| row.scope == scope && row.owner.ptr_eq(&owner));
            let online = online.unwrap_or_else(|| previous.as_ref().is_some_and(|row| row.online));
            if let Some(row) = previous
                && *row.candidates == candidates
                && row.online == online
                && row.show_unaired == show_unaired
                && row.seeds_loaded == seeds_loaded
                && !refresh
            {
                let now = now_ms();
                let by_id: HashMap<_, _> = candidates.iter().map(|seed| (seed.id.as_str(), seed)).collect();
                for (timestamp, item) in &mut row.items {
                    if let Some(seed) = by_id.get(item.parent_meta_id.as_str()) {
                        *timestamp = seed.update_alert(item, now);
                    }
                }
                let result = row.cards(&entries, library_premieres, is_dismissed, is_waiting_hidden);
                let seed_list = row.candidates.as_ref().clone();
                if seeds_loaded {
                    row.save(api, Some(&entries));
                }
                return HomeItemsData {
                    items: result,
                    entries,
                    candidates: seed_list,
                };
            }
            let (snapshot, shown) = cache
                .take()
                .filter(|row| row.scope == scope && row.owner.ptr_eq(&owner))
                .map(|mut row| {
                    if row.seeds_loaded {
                        row.save(api, Some(&entries));
                    }
                    (row.snapshot, row.shown)
                })
                .unwrap_or_else(|| (read_snapshot(api, scope), Vec::new()));
            // `cachedNextUpItems` (`HomeScreen.kt:423-491`): until the seed sources load, the
            // cached cards whose title has no seed yet stay, unless hidden, dropped or dismissed.
            let items = snapshot.restore(&candidates, now_ms(), show_unaired, seeds_loaded, |id| {
                is_dismissed(id)
                    || hidden.contains(id)
                    || match scope.source {
                        WatchProgressSource::Trakt => app
                            .state::<crate::trakt_progress::TraktProgress>()
                            .is_hidden(app, api, id),
                        WatchProgressSource::Simkl => {
                            crate::simkl_tracking::is_hidden_from_progress(app, api, id)
                        }
                        WatchProgressSource::MdbList => {
                            crate::mdblist_tracking::is_hidden_from_progress(app, api, id)
                        }
                        WatchProgressSource::NuvioSync => false,
                    }
            });
            // `cachedResolvedNextUpItems` (`HomeScreen.kt:700-712`): only a cached card with usable
            // metadata skips the resolution; the others are shown while they resolve (RCW-04).
            let resolved: HashSet<_> = items
                .iter()
                .filter(|(_, item)| has_usable_next_up_metadata(item))
                .map(|(_, item)| item.parent_meta_id.as_str())
                .collect();
            let pending: Vec<_> = candidates
                .iter()
                .filter(|seed| !resolved.contains(seed.id.as_str()))
                .cloned()
                .collect();
            let candidates = Arc::new(candidates);
            let seed_list = candidates.as_ref().clone();
            let mut row = NextUpRow {
                unsettled: pending.iter().map(|seed| seed.id.clone()).collect(),
                shown,
                owner,
                scope,
                candidates: candidates.clone(),
                items,
                online,
                show_unaired,
                seeds_loaded,
                snapshot,
            };
            let result = row.cards(&entries, library_premieres, is_dismissed, is_waiting_hidden);
            // `isHomeNextUpSeedSourceLoaded`: before the seed sources load, the cached cards show
            // but nothing resolves and the cache is not replaced (`HomeScreen.kt:670-680`).
            if seeds_loaded {
                row.save(api, Some(&entries));
            }
            *cache = Some(row);
            if seeds_loaded && !pending.is_empty() {
                tauri::async_runtime::spawn(resolve_next_up(
                    app.clone(),
                    api.clone(),
                    scope,
                    candidates,
                    pending,
                    online,
                    show_unaired,
                ));
            }
            HomeItemsData {
                items: result,
                entries,
                candidates: seed_list,
            }
        },
    );
    // `buildHomeContinueWatchingItems` orders the row by the sort mode (Streaming Style) before
    // the episode shuffle replaces episodes (`HomeScreen.kt:587-620, 1788-1793`); only the
    // Upcoming split follows the shuffle.
    data.items = preferences::sort_items(data.items, prefs.sort_mode, now_ms());
    data
}

async fn resolve_next_up(
    app: AppHandle,
    api: Arc<ApiState>,
    scope: CacheScope,
    candidates: Arc<Vec<Seed>>,
    mut pending: Vec<Seed>,
    online: bool,
    show_unaired: bool,
) {
    for attempt in 0.. {
        if !scope.active(&api)
            || app
                .state::<Shell>()
                .active()
                .is_none_or(|active| !Arc::ptr_eq(&active, &api))
            || !app
                .state::<ProgressSync>()
                .next_up
                .lock()
                .expect("next up")
                .as_ref()
                .is_some_and(|row| Arc::ptr_eq(&row.candidates, &candidates))
        {
            return;
        }
        pending = resolve_next_up_batch(&app, &api, scope, &candidates, pending, show_unaired).await;
        if pending.is_empty() {
            return;
        }
        let Some(delay) = retry_delay_ms(attempt, online) else {
            return;
        };
        tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
    }
}

async fn resolve_next_up_batch(
    app: &AppHandle,
    api: &Arc<ApiState>,
    scope: CacheScope,
    candidates: &Arc<Vec<Seed>>,
    mut pending: Vec<Seed>,
    show_unaired: bool,
) -> Vec<Seed> {
    let sync = app.state::<ProgressSync>();
    let mut transient = Vec::new();
    // `activeProviderOwnsCompletedHistoryProjection` and the provider entries that
    // `prepareNextUpProgressEntries` maps.
    let profile = scope.profile;
    let mdblist = scope.source == WatchProgressSource::MdbList;
    let provider_entries = match scope.source {
        WatchProgressSource::MdbList => Some(crate::mdblist_tracking::snapshot(app, api).entries),
        WatchProgressSource::Trakt => Some(
            app.state::<crate::trakt_progress::TraktProgress>()
                .view(app, api)
                .entries,
        ),
        WatchProgressSource::Simkl | WatchProgressSource::NuvioSync => None,
    }
    .map(|entries| sync.project_overlay(profile, scope.source, entries));
    let deferred = pending.split_off(pending.len().min(32));
    let batch = |seeds: Vec<Seed>| {
        futures::stream::iter(seeds)
            .map(|seed| {
                let api = api.clone();
                async move {
                    let result = crate::api::fetch_meta(&api, &seed.kind, &seed.id).await;
                    (seed, result)
                }
            })
            .buffer_unordered(4)
    };
    let mut results = batch(pending).chain(batch(deferred));
    let mut dirty = false;
    let interval = std::time::Duration::from_millis(400);
    let mut deadline = tokio::time::Instant::now() + interval;
    loop {
        let next = if dirty {
            match tokio::time::timeout_at(deadline, results.next()).await {
                Ok(result) => result,
                Err(_) => {
                    notify(app, profile);
                    dirty = false;
                    deadline = tokio::time::Instant::now() + interval;
                    continue;
                }
            }
        } else {
            results.next().await
        };
        let Some((seed, result)) = next else { break };
        let prepared = match &provider_entries {
            // A run is in the catalogue's own numbering.
            Some(_) if seed.is_rewatch_run => seed.clone(),
            Some(entries) if mdblist => {
                crate::mdblist_tracking::prepare_next_up_seed(app, api, &seed, entries).await
            }
            Some(entries) => prepare_next_up_seed(app, api, &seed, entries).await,
            None => seed.clone(),
        };
        let ready = crate::watched::remote_ready(app, profile).await;
        if !scope.active(api)
            || app
                .state::<Shell>()
                .active()
                .is_none_or(|active| !Arc::ptr_eq(&active, api))
        {
            let mut cache = sync.next_up.lock().expect("next up");
            if cache
                .as_ref()
                .is_some_and(|row| Arc::ptr_eq(&row.candidates, candidates))
            {
                cache.take();
            }
            return Vec::new();
        }
        let mut cache = sync.next_up.lock().expect("next up");
        let Some(row) = cache
            .as_mut()
            .filter(|row| Arc::ptr_eq(&row.candidates, candidates))
        else {
            return Vec::new();
        };
        let Ok(meta) = result else {
            transient.push(seed);
            continue;
        };
        let now = now_ms();
        let cached_fallback = row.snapshot.fallback_item(&seed, now, show_unaired);
        let Ok(mut item) = prepared.resolve_candidate(
            &meta,
            &nuvio_core::release_date::today_iso_date(),
            now,
            show_unaired,
            cached_fallback.as_ref(),
        ) else {
            transient.push(seed);
            continue;
        };
        if let Some((_, item)) = &mut item {
            seed.mark(item);
        }
        // A card that waited for this seed leaves when there is no next episode.
        let leaves = row.unsettled.remove(&seed.id)
            && item.is_none()
            && row.shown.iter().any(|shown| shown.parent_meta_id == seed.id);
        let old = row
            .items
            .iter()
            .position(|(_, item)| item.parent_meta_id == seed.id);
        // `HomeContinueWatchingMaxRecentProgressItems`: a resolved card is kept only below 300
        // cards (`HomeScreen.kt:794-797`).
        let full = item.is_some() && row.items.len() >= HOME_MAX_RECENT_PROGRESS_ITEMS;
        let changed = !full && old.map(|index| &row.items[index]) != item.as_ref();
        if changed {
            if let Some(index) = old {
                row.items.remove(index);
            }
            if let Some(item) = item {
                row.items.push(item);
            }
        }
        drop(cache);
        // `if (!providerOwnsCompletedHistory) reconcileFullyWatchedSeriesState`.
        if ready && provider_entries.is_none() && meta.id == seed.id {
            crate::watched::reconcile_series(app, api, profile, &meta);
        }
        dirty |= changed || leaves;
    }
    if let Some(row) = sync
        .next_up
        .lock()
        .expect("next up")
        .as_mut()
        .filter(|row| Arc::ptr_eq(&row.candidates, candidates))
    {
        row.save(api, None);
    }
    if dirty {
        notify(app, profile);
    }
    transient
}

/// `TraktTrackingProgressProvider.prepareNextUpProgressEntries`: the seed episode in the
/// addon numbering (`TraktAddonEpisodeCache.resolve`) when Trakt numbers it differently.
async fn prepare_next_up_seed(
    app: &AppHandle,
    api: &Arc<ApiState>,
    seed: &Seed,
    entries: &[WatchProgressEntry],
) -> Seed {
    let entry = entries.iter().find(|entry| {
        entry.parent_meta_id == seed.id
            && entry.season_number == Some(seed.season)
            && entry.episode_number == Some(seed.episode)
    });
    let resolution = crate::trakt_sync::resolve_addon_episode(
        app,
        api,
        &seed.id,
        seed.season,
        seed.episode,
        entry.and_then(|entry| entry.episode_title.as_deref()),
    )
    .await;
    let mut prepared = seed.clone();
    if let AddonEpisodeResolution::Mapped(mapping) = resolution {
        prepared.season = mapping.season;
        prepared.episode = mapping.episode;
    }
    prepared
}

/// The run whose own card this next-up card is, `None` for a canonical card.
fn run_of_card(
    app: &AppHandle,
    api: &Arc<ApiState>,
    content_id: &str,
    seed_season: Option<i32>,
    seed_episode: Option<i32>,
) -> Option<RewatchRunPosition> {
    let runs = row_runs(app, api, api.profile());
    if !is_rewatch_run_card(&runs, content_id, seed_season, seed_episode) {
        return None;
    }
    run_of(&crate::simkl_tracking::rewatch_runs(app, api), content_id).cloned()
}

/// `onContinueWatchingRemove` for the card of a run: its session closes, which takes the card out of
/// the row on every device and keeps the watch history. Nothing is dismissed, so a later run of the
/// title shows again; the dismissals saved for it go.
async fn close_run_card(
    app: &AppHandle,
    api: &Arc<ApiState>,
    run: &RewatchRunPosition,
    content_id: &str,
) -> Result<(), String> {
    let profile = api.profile();
    if !crate::simkl_tracking::close_run(app, api, run).await {
        return Err("the rewatch session was not closed".into());
    }
    if api.profile() != profile {
        return Ok(());
    }
    let ids: HashSet<&str> = run
        .match_keys
        .iter()
        .map(String::as_str)
        .chain([content_id])
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .collect();
    for id in ids {
        clear_dismissed(app, api, profile, id);
    }
    notify(app, profile);
    Ok(())
}

/// `removeProgress(contentId)`: the Continue Watching "Remove" action. The seed of a next-up card
/// tells the card of a rewatch run.
#[tauri::command]
pub async fn watch_progress_remove(
    app: AppHandle,
    api: crate::auth::ActiveApi,
    content_id: String,
    next_up: bool,
    seed_season: Option<i32>,
    seed_episode: Option<i32>,
) -> Result<(), String> {
    let profile = api.profile();
    if next_up {
        let shared = api.shared();
        if let Some(run) = run_of_card(&app, &shared, &content_id, seed_season, seed_episode) {
            return close_run_card(&app, &shared, &run, &content_id).await;
        }
        update_preferences(&app, &api, profile, |prefs| prefs.add_dismissed(&content_id))?;
        notify(&app, profile);
        return Ok(());
    }
    if crate::mdblist_tracking::is_active(&api) {
        // `removeProgress` with an active provider: the provider's rows of the title; the local
        // rows go and the provider clears its own playback sessions.
        let shared = api.shared();
        let entries: Vec<WatchProgressEntry> = current_entries(&app, &shared)
            .into_iter()
            .filter(|entry| entry.parent_meta_id == content_id.trim())
            .collect();
        if entries.is_empty() {
            return Ok(());
        }
        let _ = update(&api, profile, |state| {
            state.remove_progress(&content_id, None, None)
        })?;
        notify(&app, profile);
        let api = shared;
        tauri::async_runtime::spawn(async move {
            crate::mdblist_tracking::remove_progress(&app, &api, &entries).await;
        });
        return Ok(());
    }
    if crate::simkl_tracking::is_active(&api) {
        // `removeProgress` with an active provider: the provider's rows of the title; the local
        // rows go and Simkl removes its playback sessions.
        let shared = api.shared();
        let entries: Vec<WatchProgressEntry> = current_entries(&app, &shared)
            .into_iter()
            .filter(|entry| entry.parent_meta_id == content_id.trim())
            .collect();
        if entries.is_empty() {
            return Ok(());
        }
        let _ = update(&api, profile, |state| {
            state.remove_progress(&content_id, None, None)
        })?;
        notify(&app, profile);
        let api = shared;
        tauri::async_runtime::spawn(async move {
            crate::simkl_tracking::remove_progress(&app, &api, &entries).await;
        });
        return Ok(());
    }
    if crate::trakt_progress::is_active(&api) {
        // `removeProgress` with Trakt active: the provider removes its playback rows
        // season/episode by season/episode (distinct), as `TraktTrackingProgressProvider`.
        let shared = api.shared();
        let entries: Vec<WatchProgressEntry> = app
            .state::<crate::trakt_progress::TraktProgress>()
            .view(&app, &shared)
            .entries
            .into_iter()
            .filter(|entry| entry.parent_meta_id == content_id.trim())
            .collect();
        if entries.is_empty() {
            return Ok(());
        }
        // `removeStoredLocalEntries` + `provider.applyOptimisticRemoval(entriesToRemove)` for every
        // listed row first, then `removeProviderProgress` in the background
        // (`WatchProgressRepository.kt:1262-1268`); rows that are not Trakt-compatible leave
        // locally and send nothing (`TraktTrackingProgressProvider.kt:98-114`).
        let _ = update(&api, profile, |state| {
            state.remove_progress(&content_id, None, None)
        })?;
        app.state::<crate::trakt_progress::TraktProgress>()
            .apply_optimistic_removal_of(profile, &entries);
        notify(&app, profile);
        let targets = trakt_removal_targets(&entries);
        if !targets.is_empty() {
            tauri::async_runtime::spawn(async move {
                for (parent_meta_id, season, episode) in targets {
                    crate::trakt_progress::remove_progress(&app, &shared, &parent_meta_id, season, episode)
                        .await;
                }
            });
        }
        return Ok(());
    }
    let removed = update(&api, profile, |state| {
        state.remove_progress(&content_id, None, None)
    })?;
    if removed.is_empty() {
        return Ok(());
    }
    notify(&app, profile);
    push_delete(&app, profile, removed);
    Ok(())
}

/// `TraktTrackingProgressProvider.removeProgress`: Trakt-compatible rows of the title,
/// distinct by `(parentMetaId, seasonNumber, episodeNumber)`.
fn trakt_removal_targets(entries: &[WatchProgressEntry]) -> Vec<(String, Option<i32>, Option<i32>)> {
    let mut targets = Vec::new();
    for entry in entries {
        if !nuvio_trackers::trakt_ids::is_trakt_compatible_id(Some(&entry.parent_meta_id)) {
            continue;
        }
        let target = (
            entry.parent_meta_id.clone(),
            entry.season_number,
            entry.episode_number,
        );
        if !targets.contains(&target) {
            targets.push(target);
        }
    }
    targets
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Weak;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn provider_metadata_overlay_follows_the_active_profile_and_source() {
        let sync = ProgressSync::default();
        let mut row = WatchProgressEntry::new("movie", "tt1", "movie", "tt1", "tt1");
        row.source = "simkl".into();
        let meta = MetadataEnrichment {
            name: "Film".into(),
            poster: Some("poster".into()),
            background: Some("backdrop".into()),
            ..MetadataEnrichment::default()
        };
        let simkl = WatchProgressSource::Simkl;
        // Nothing is stored before the source is read (activated).
        assert!(!sync.put_overlay(1, simkl, row.metadata_key(), meta.clone()));
        assert!(sync.activate_overlay(1, simkl));
        assert!(!sync.activate_overlay(1, simkl));
        assert!(sync.put_overlay(1, simkl, row.metadata_key(), meta.clone()));
        assert_eq!(sync.project_overlay(1, simkl, vec![row.clone()])[0].title, "Film");
        // Another profile or source does not see it, and activating one starts it empty.
        assert_eq!(sync.project_overlay(2, simkl, vec![row.clone()])[0].title, "tt1");
        assert!(sync.activate_overlay(2, simkl));
        assert!(sync.activate_overlay(1, simkl));
        assert_eq!(sync.project_overlay(1, simkl, vec![row.clone()])[0].title, "tt1");
        // `clearLocalState`.
        assert!(sync.put_overlay(1, simkl, row.metadata_key(), meta));
        sync.clear();
        assert_eq!(sync.project_overlay(1, simkl, vec![row])[0].title, "tt1");
    }

    /// REV-05: a seek onto a link that sends nothing is no watch, and the row keeps what was played. A
    /// seek that shows its frame is.
    #[test]
    fn a_row_takes_a_seek_only_once_it_lands() {
        let session = WatchProgressPlaybackSession {
            profile_id: 1,
            content_type: "series".into(),
            parent_meta_id: "show".into(),
            parent_meta_type: "series".into(),
            video_id: "show:1:1".into(),
            season_number: Some(1),
            episode_number: Some(1),
            ..WatchProgressPlaybackSession::default()
        };
        let row = |unlanded_seek_from_ms| {
            let snapshot = PlayerPlaybackSnapshot {
                position_ms: 142_000,
                duration_ms: 150_000,
                has_played: true,
                unlanded_seek_from_ms,
                ..PlayerPlaybackSnapshot::default()
            };
            let entry = playback_entry(&session, &snapshot, 1, PlaybackCompletion::default()).unwrap();
            (entry.last_position_ms, entry.is_completed)
        };
        assert_eq!(row(Some(10_400)), (10_400, false));
        assert!(row(None).1);
    }

    /// The card of a title stays while the next up of its new seed resolves, and leaves when it turns
    /// out to have none.
    #[test]
    fn a_shown_card_waits_until_its_new_seed_settles() {
        let watched = |episode: i32| {
            let mut item = nuvio_trackers::WatchedItem::new("show", "series", "Show", Some(1), Some(episode));
            item.marked_at_epoch_ms = i64::from(episode);
            seeds(&[], &[item], true)
        };
        let card = {
            let mut entry = WatchProgressEntry::new("series", "show", "series", "show:1:3", "Show");
            entry.season_number = Some(1);
            entry.episode_number = Some(3);
            let mut item = entry.to_continue_watching_item();
            watched(2)[0].mark(&mut item);
            item
        };
        let mut row = NextUpRow {
            unsettled: HashSet::from(["show".to_owned()]),
            shown: vec![card.clone()],
            owner: Weak::new(),
            scope: CacheScope {
                profile: 1,
                source: WatchProgressSource::Simkl,
            },
            candidates: Arc::new(watched(3)),
            items: Vec::new(),
            online: true,
            show_unaired: false,
            seeds_loaded: true,
            snapshot: NextUpCache::default(),
        };
        assert_eq!(
            row.cards(&[], Vec::new(), |_| false, |_| false),
            vec![card.clone()]
        );
        // Dismissed or hidden, it does not.
        assert!(row.cards(&[], Vec::new(), |_| true, |_| false).is_empty());
        row.shown = vec![card.clone()];
        assert!(row.cards(&[], Vec::new(), |_| false, |_| true).is_empty());
        row.shown = vec![card];
        row.unsettled.clear();
        assert!(row.cards(&[], Vec::new(), |_| false, |_| false).is_empty());
    }

    #[test]
    fn cached_next_up_with_premieres_does_not_deadlock() {
        let sync = Arc::new(ProgressSync::default());
        {
            let mut cache = sync.next_up.lock().expect("next up");
            *cache = Some(NextUpRow {
                unsettled: HashSet::new(),
                shown: Vec::new(),
                owner: Weak::new(),
                scope: CacheScope {
                    profile: 1,
                    source: WatchProgressSource::NuvioSync,
                },
                candidates: Arc::new(Vec::new()),
                items: Vec::new(),
                online: true,
                show_unaired: true,
                seeds_loaded: true,
                snapshot: NextUpCache::default(),
            });
        }
        let prefs = ContinueWatchingPreferences {
            show_premieres_in_cw: true,
            ..Default::default()
        };
        let (tx, rx) = mpsc::channel();
        let worker = Arc::clone(&sync);
        std::thread::spawn(move || {
            let result = with_home_premieres(
                &worker,
                &prefs,
                || {
                    // The calendar target path locks the same mutex in next_up_upcoming_ids.
                    let guard = worker.next_up.lock().expect("next up");
                    assert!(guard.is_some());
                    Vec::new()
                },
                |cache, _premieres| cache.is_some(),
            );
            let _ = tx.send(result);
        });
        assert!(
            rx.recv_timeout(Duration::from_secs(2))
                .expect("home_items deadlocked while resolving premieres")
        );
    }
}

#[cfg(test)]
mod trakt_removal_tests {
    use super::*;

    fn entry(parent: &str, video: &str, season: Option<i32>, episode: Option<i32>) -> WatchProgressEntry {
        let mut entry = WatchProgressEntry::new("series", parent, "series", video, "Show");
        entry.season_number = season;
        entry.episode_number = episode;
        entry
    }

    #[test]
    fn trakt_removal_uses_distinct_compatible_episode_rows() {
        let entries = vec![
            entry("tt1234567", "tt1234567:1:1", Some(1), Some(1)),
            entry("tt1234567", "tt1234567:1:1:alt", Some(1), Some(1)),
            entry("tt1234567", "tt1234567:1:2", Some(1), Some(2)),
            entry("addon-only", "addon-only:1:1", Some(1), Some(1)),
        ];
        assert_eq!(
            trakt_removal_targets(&entries),
            vec![
                ("tt1234567".to_string(), Some(1), Some(1)),
                ("tt1234567".to_string(), Some(1), Some(2)),
            ]
        );
    }
}

#[cfg(test)]
mod clear_progress_tests {
    use super::*;

    fn entry(parent: &str, video: &str) -> WatchProgressEntry {
        WatchProgressEntry::new("series", parent, "series", video, "Show")
    }

    /// Cloud sync audit CS-05: `clearProgress` with a provider takes the provider's rows of
    /// these playback ids, of one title when given.
    #[test]
    fn provider_clear_takes_the_rows_of_these_playback_ids() {
        let entries = vec![
            entry("tt1", "tt1:1:1"),
            entry("tt1", "tt1:1:2"),
            entry("tt2", "tt1:1:1"),
        ];
        let ids = vec!["tt1:1:1".to_owned()];
        let picked = entries_to_clear(entries.clone(), &ids, Some("tt1"));
        assert_eq!(picked.len(), 1);
        assert_eq!(picked[0].parent_meta_id, "tt1");
        assert_eq!(entries_to_clear(entries, &ids, None).len(), 2);
    }

    /// Review finding RCS-02: with Trakt as the source, `clear_progress` (mark watched) removes
    /// every listed row from the Trakt snapshot before it notifies and before the background
    /// removal (`WatchProgressRepository.kt:1219-1225`). The removal itself is tested in
    /// `nuvio_trackers::trakt_progress::tests::removed_playbacks_are_hidden_for_three_minutes`; this checks the
    /// order in the shell, which needs an `AppHandle` to run.
    #[test]
    fn provider_clear_removes_trakt_rows_optimistically_first() {
        let source = include_str!("watch_progress.rs");
        let production = &source[..source.find("\n#[cfg(test)]").unwrap_or(source.len())];
        let body = &production[production.find("pub fn clear_progress(").expect("clear_progress")..];
        let branch = &body[..body
            .find("let removed = match update(")
            .expect("Nuvio Sync branch")];
        let gate = branch
            .find("if source == WatchProgressSource::Trakt {")
            .expect("Trakt gate");
        let optimistic = branch
            .find(".apply_optimistic_removal_of(profile, &entries)")
            .expect("optimistic removal");
        let notified = branch.find("notify(app, profile);").expect("notify");
        let removal = branch
            .find("remove_provider_progress(")
            .expect("provider removal");
        assert!(
            gate < optimistic && optimistic < notified && notified < removal,
            "{branch}"
        );
    }
}

/// Regression tests of the 2026-12-18 review of the Trakt sign-in, Trakt progress and Continue
/// Watching fixes (RTRR-01 and RCW-01..RCW-05).
#[cfg(test)]
mod review_trakt_cw_tests {
    use super::*;
    use nuvio_net::{HttpClient, ImageCache, NetConfig};
    use nuvio_storage::Database;

    fn api(root: &std::path::Path) -> Arc<ApiState> {
        let database = Arc::new(Database::open(&root.join("nuvio.db")).unwrap());
        let http = HttpClient::new(NetConfig::default()).unwrap();
        let images = ImageCache::new(http.clone(), root.join("images"), 1024).unwrap();
        Arc::new(ApiState::new(database, http, images))
    }

    fn production() -> &'static str {
        let source = include_str!("watch_progress.rs");
        &source[..source.find("\n#[cfg(test)]").unwrap_or(source.len())]
    }

    fn section<'a>(source: &'a str, start: &str, end: &str) -> &'a str {
        let from = source.find(start).unwrap_or_else(|| panic!("{start} not found"));
        let rest = &source[from + start.len()..];
        let to = rest.find(end).unwrap_or(rest.len());
        &source[from..from + start.len() + to]
    }

    const NOW: i64 = 1_765_000_000_000;

    /// A finished S1E1 of `tt-show` (the next-up seed), its next-up card and an in-progress movie.
    fn seed_and_rows() -> (Seed, ContinueWatchingItem, WatchProgressEntry) {
        let mut finished = WatchProgressEntry::new("series", "tt-show", "series", "tt-show:1:1", "Show");
        finished.season_number = Some(1);
        finished.episode_number = Some(1);
        finished.last_updated_epoch_ms = NOW - 60_000;
        let seed = Seed::from_entry(&finished).unwrap();
        let mut next = WatchProgressEntry::new("series", "tt-show", "series", "tt-show:1:2", "Show");
        next.season_number = Some(1);
        next.episode_number = Some(2);
        next.poster = Some("https://img.invalid/show.jpg".into());
        next.background = Some("https://img.invalid/show-bg.jpg".into());
        let mut card = next.to_continue_watching_item();
        card.is_next_up = true;
        card.released = Some("2024-01-01".into());
        let mut movie = WatchProgressEntry::new("movie", "tt-movie", "movie", "tt-movie", "Film");
        movie.poster = Some("https://img.invalid/film.jpg".into());
        movie.last_position_ms = 600_000;
        movie.duration_ms = 3_600_000;
        movie.last_updated_epoch_ms = NOW - 30_000;
        (seed, card, movie)
    }

    /// The new-row path of `home_items` (`snapshot.restore` -> `NextUpRow` -> `save` only with
    /// `seeds_loaded`), as it runs on the first Home read after Trakt became the source again.
    fn home_items_new_row(
        api: &Arc<ApiState>,
        scope: CacheScope,
        candidates: Vec<Seed>,
        entries: &[WatchProgressEntry],
        seeds_loaded: bool,
    ) {
        let snapshot = read_snapshot(api, scope);
        let items = snapshot.restore(&candidates, NOW, true, seeds_loaded, |_| false);
        let mut row = NextUpRow {
            unsettled: HashSet::new(),
            shown: Vec::new(),
            owner: Arc::downgrade(api),
            scope,
            candidates: Arc::new(candidates),
            items,
            online: true,
            show_unaired: true,
            seeds_loaded,
            snapshot,
        };
        if seeds_loaded {
            row.save(api, Some(entries));
        }
    }

    fn stored_cards(api: &Arc<ApiState>, scope: CacheScope, seed: &Seed) -> (usize, usize) {
        let snapshot = read_snapshot(api, scope);
        (
            snapshot
                .restore(std::slice::from_ref(seed), NOW, true, true, |_| false)
                .len(),
            snapshot.in_progress_by_key().len(),
        )
    }

    fn cached_trakt_row(api: &Arc<ApiState>, scope: CacheScope) -> Seed {
        let (seed, card, movie) = seed_and_rows();
        let mut row = NextUpRow {
            unsettled: HashSet::new(),
            shown: Vec::new(),
            owner: Arc::downgrade(api),
            scope,
            candidates: Arc::new(vec![seed.clone()]),
            items: vec![(seed.timestamp, card)],
            online: true,
            show_unaired: true,
            seeds_loaded: true,
            snapshot: NextUpCache::default(),
        };
        row.save(api, Some(std::slice::from_ref(&movie)));
        assert_eq!(
            stored_cards(api, scope, &seed),
            (1, 1),
            "fixture: the Trakt cache holds 1 + 1 cards"
        );
        seed
    }

    fn trakt_scope() -> CacheScope {
        CacheScope {
            profile: 1,
            source: WatchProgressSource::Trakt,
        }
    }

    /// RTRR-01: Trakt -> Nuvio -> Trakt on one profile. The seed gate must read the Trakt progress
    /// after `activate_source` emptied it (`onActivated()` runs inside `activateSource` before Home
    /// reads `hasLoadedRemoteProgress`, `WatchProgressRepository.kt:466-476`); a gate read before
    /// the clear still says `has_loaded_remote = true`, and the row built with no rows and no seeds
    /// would replace the stored Trakt Continue Watching cache with an empty one
    /// (`HomeScreen.kt:670-680`).
    #[test]
    fn trakt_reactivation_keeps_the_continue_watching_cache() {
        let dir = tempfile::tempdir().unwrap();
        let api = api(dir.path());
        let scope = trakt_scope();
        let seed = cached_trakt_row(&api, scope);
        let gate_activates_first = section(production(), "fn next_up_seed_source_loaded(", "\n}\n")
            .contains("activate_source(app, profile, source)");
        let gate = nuvio_trackers::next_up::is_seed_source_loaded(
            WatchProgressSource::Trakt.owns_completed_history_projection(),
            !gate_activates_first,
            true,
            true,
        );
        home_items_new_row(&api, scope, Vec::new(), &[], gate);
        assert_eq!(
            stored_cards(&api, scope, &seed),
            (1, 1),
            "the Trakt Continue Watching cache was replaced by an empty one"
        );
    }

    /// RTRR-01: with the gate upstream computes after `onActivated()`, the same read keeps the
    /// cache.
    #[test]
    fn seed_gate_after_the_activation_keeps_the_cache() {
        let dir = tempfile::tempdir().unwrap();
        let api = api(dir.path());
        let scope = trakt_scope();
        let seed = cached_trakt_row(&api, scope);
        let gate = nuvio_trackers::next_up::is_seed_source_loaded(true, false, true, true);
        home_items_new_row(&api, scope, Vec::new(), &[], gate);
        assert_eq!(stored_cards(&api, scope, &seed), (1, 1));
    }

    /// RTRR-01: the seed gate activates the source it reads, before it reads the provider.
    /// TST-31: the Home rows come from what this device stores without waiting on the account,
    /// the cloud database or the network (upstream's first Home composition reads the warmed
    /// cache, `AppGate.kt:82-101`, `HomeScreen.kt:374-510`). The seed gate reads the registered
    /// session without the account's session lock (`Accounts::has_registered_session`, tested
    /// with the lock held in `nuvio-sync`); it used to await `registered()` →
    /// `cloud_database()`, which waits for a token refresh. Nothing in the command awaits before
    /// it answers; only the shuffle prefetch it spawns does.
    #[test]
    fn home_rows_do_not_wait_on_the_account() {
        let gate = section(production(), "fn next_up_seed_source_loaded(", "\n}\n");
        assert!(!gate.contains(".await"), "{gate}");
        assert!(!gate.contains("registered(app)"));
        assert!(gate.contains("accounts.has_registered_session()"));
        let command = section(production(), "pub async fn continue_watching_items(", "\n}\n");
        let spawn = command
            .find("tauri::async_runtime::spawn(async move {")
            .expect("shuffle prefetch");
        let spawned_end = spawn + command[spawn..].find("\n    });\n").expect("end of the spawn");
        assert!(!command[..spawn].contains(".await"));
        assert!(!command[spawned_end..].contains(".await"));
    }

    #[test]
    fn seed_gate_reads_the_activated_source() {
        let gate = section(production(), "fn next_up_seed_source_loaded(", "\n}\n");
        let activation = gate
            .find("activate_source(app, profile, source)")
            .expect("next_up_seed_source_loaded reads the provider before activating the source");
        let trakt_read = gate.find(".view(app, api)").expect("Trakt view");
        assert!(activation < trakt_read, "{gate}");
    }

    /// CW-01, the guest half through the real leaf: `pull_snapshot` of a guest session (no token)
    /// fails before touching the rows, so "Clear Continue Watching cache" keeps a guest's rows
    /// (upstream: a guest never pulls, `WatchProgressRepository.kt:575-580`).
    #[tokio::test]
    async fn guest_clear_cache_pull_keeps_local_rows() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("data")).unwrap();
        let api = api(&dir.path().join("data"));
        let accounts =
            nuvio_sync::Accounts::open(&dir.path().join("account"), "https://example.invalid", "fixture")
                .unwrap();
        accounts.sign_in_anonymously().await.unwrap();
        let (_, _, movie) = seed_and_rows();
        update(&api, 1, |state| state.apply_playback(movie.clone(), true)).unwrap();
        assert!(accounts.watch_progress_delta_cursor(1).await.is_err());
        assert!(pull_snapshot(&accounts, &api, 1, None).await.is_err());
        let state = load(&api, 1);
        assert_eq!(state.entries().len(), 1);
        assert!(state.is_dirty(&movie.resolved_progress_key()));
    }

    /// CW-01, the registered half on a real database: the forced snapshot's local merge keeps an
    /// unpushed (dirty) row across the stored payload, also when the server has nothing, and drops
    /// a pushed row the server no longer has (`mergeWatchProgressEntriesPreservingUnsynced`,
    /// `WatchProgressRepository.kt:962-994`). The command itself never edits the rows.
    #[test]
    fn forced_snapshot_keeps_unpushed_rows_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let api = api(dir.path());
        let (_, _, movie) = seed_and_rows();
        let mut pushed = WatchProgressEntry::new("movie", "tt-pushed", "movie", "tt-pushed", "Old");
        pushed.last_position_ms = 60_000;
        pushed.duration_ms = 3_600_000;
        pushed.last_updated_epoch_ms = NOW - 90_000;
        update(&api, 1, |state| {
            state.apply_playback(movie.clone(), true);
            state.apply_external_progress(vec![pushed.clone()])
        })
        .unwrap();
        update(&api, 1, |state| state.apply_snapshot(&[], true)).unwrap();
        let state = load(&api, 1);
        let ids: Vec<String> = state.entries().into_iter().map(|row| row.video_id).collect();
        assert_eq!(ids, ["tt-movie"]);
        assert!(state.is_dirty(&movie.resolved_progress_key()));
        let clear = section(production(), "pub async fn watch_progress_clear_cache", "\n}\n");
        assert!(!clear.contains("update("), "{clear}");
        assert!(!clear.contains("remove"), "{clear}");
    }

    /// RCW-01: a forced pull with Trakt as the source (the full pull, Clear Continue Watching cache)
    /// syncs at once (`refreshActiveSource(force = true)` -> `TraktTrackingProgressProvider.refresh(force)`
    /// with `USER_INITIATED`); an unforced pull waits for the five minute interval.
    #[test]
    fn a_forced_pull_syncs_trakt_at_once() {
        let pull = section(production(), "pub async fn pull(", "\n}\n");
        let trakt = section(
            pull,
            "if crate::trakt_progress::is_active(api) {",
            "return Ok(false);",
        );
        assert!(trakt.contains("refresh(app, &shared, force)"), "{trakt}");
        let refresh = section(
            include_str!("trakt_progress.rs"),
            "pub async fn refresh(",
            "\n}\n",
        );
        let forced = section(refresh, "if force {", "} else {");
        assert!(forced.contains("UserInitiated"), "{refresh}");
        let unforced = section(refresh, "} else {", "}");
        assert!(unforced.contains("Automatic"), "{refresh}");
    }

    /// RCW-02: the series reconciliation (after Continue Watching's "Mark as watched", CW-09)
    /// counts an episode as completed from the active source's rows for the active profile
    /// (`progressForVideo` -> `currentEntries()`, `WatchProgressRepository.kt:1282-1295, 1660-1675`,
    /// `WatchProgressSourceProjection.kt:5-13`), and from the stored rows for another profile.
    #[test]
    fn series_reconciliation_reads_the_active_source_rows() {
        let watched = include_str!("watched.rs");
        let reconcile = section(watched, "pub(crate) fn reconcile_series(", "\n}\n");
        let rows = section(reconcile, "let progress = if profile == api.profile() {", "};");
        assert!(
            rows.contains("crate::watch_progress::current_entries(app, api)"),
            "{rows}"
        );
        assert!(
            rows.contains("crate::watch_progress::load(api, profile).entries()"),
            "{rows}"
        );
        assert!(
            reconcile.contains("nuvio_trackers::progress::progress_for_video(\n                &progress,"),
            "{reconcile}"
        );
    }

    /// RCW-04: a cached next-up card of the current seed without usable metadata is shown
    /// (`cachedNextUpItems`, `HomeScreen.kt:437-491`) and still resolved: only usable cards skip
    /// the resolution (`cachedResolvedNextUpItems`, `:700-712`).
    #[test]
    fn unusable_cached_next_up_cards_show_and_still_resolve() {
        let dir = tempfile::tempdir().unwrap();
        let api = api(dir.path());
        let scope = trakt_scope();
        let (seed, mut card, _) = seed_and_rows();
        card.poster = None;
        card.background = None;
        card.image_url = None;
        let mut row = NextUpRow {
            unsettled: HashSet::new(),
            shown: Vec::new(),
            owner: Arc::downgrade(&api),
            scope,
            candidates: Arc::new(vec![seed.clone()]),
            items: vec![(seed.timestamp, card)],
            online: true,
            show_unaired: true,
            seeds_loaded: true,
            snapshot: NextUpCache::default(),
        };
        row.save(&api, None);
        let shown =
            read_snapshot(&api, scope).restore(std::slice::from_ref(&seed), NOW, true, true, |_| false);
        assert_eq!(shown.len(), 1, "the cached card is shown while it resolves");
        assert!(!has_usable_next_up_metadata(&shown[0].1));
        let home = section(production(), "fn home_items(", "\n}\n");
        let resolved = section(home, "let resolved: HashSet<_> = items", ".collect();");
        assert!(
            resolved.contains(".filter(|(_, item)| has_usable_next_up_metadata(item))"),
            "{resolved}"
        );
    }

    /// RCW-03: a new metadata resolution replaces the running one (`beginResolution` before it
    /// waits, `metadataResolutionJob?.cancel()`); the running one stops at its next result; the
    /// end of a resolution asks `finishResolution` for a follow-up, and add-on changes ask
    /// `requestForProviders` (`WatchProgressRepository.kt:91-170, 996-1015, 1044-1140`).
    #[test]
    fn metadata_resolution_is_replaced_and_retried_for_new_providers() {
        let resolve = section(production(), "async fn resolve_remote_metadata(", "\n}\n");
        let begin = resolve.find(".begin_resolution(").expect("beginResolution");
        let wait = resolve
            .find("sync.resolution.lock().await")
            .expect("resolution lock");
        let finish = resolve.find(".finish_resolution(").expect("finishResolution");
        assert!(begin < wait && wait < finish, "{resolve}");
        let run = section(production(), "async fn run_metadata_resolution(", "\n}\n");
        let each_result = section(
            run,
            "while let Some((meta, key, entries)) = results.next().await {",
            "return;",
        );
        assert!(each_result.contains("!is_current()"), "{each_result}");
        assert!(run.contains(".providers_observed_before_fetch(generation, &fingerprint)"));
        let changed = section(production(), "pub(crate) fn on_addons_changed(", "\n}\n");
        assert!(
            changed.contains(".request_for_providers(&fingerprint)"),
            "{changed}"
        );
        let activate = section(production(), "fn activate_source(", "\n}\n");
        assert!(
            activate.contains("retry.invalidate_active_resolution()") && activate.contains("retry.reset()")
        );
    }

    /// RCW-03: the account wipe forgets the providers the last resolutions ran with, so the same
    /// providers resolve again in the next session (`cancelMetadataResolution(true)`).
    #[test]
    fn account_wipe_resets_the_metadata_retry_history() {
        let sync = ProgressSync::default();
        let generation = sync
            .retry
            .lock()
            .unwrap()
            .begin_resolution(Some("https://a.invalid"));
        assert!(
            !sync
                .retry
                .lock()
                .unwrap()
                .finish_resolution(generation, Some("https://a.invalid"))
        );
        assert!(
            !sync
                .retry
                .lock()
                .unwrap()
                .request_for_providers("https://a.invalid")
        );
        sync.clear();
        assert!(
            sync.retry
                .lock()
                .unwrap()
                .request_for_providers("https://a.invalid")
        );
    }
}
