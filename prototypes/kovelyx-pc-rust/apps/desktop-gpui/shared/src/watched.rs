//! Watched history of the active account (`WatchedRepository` for the Nuvio source, and the
//! `WatchingActions` that change it).
//!
//! Each profile's history lives in the account database as the upstream payload. A registered
//! account pulls a snapshot on profile select and the delta on activity, next to the watch
//! progress; marks and unmarks are pushed at once. Guests keep their history local.

use crate::api::ApiState;
use crate::auth::Shell;
use nuvio_core::meta::{MetaDetails, MetaVideo};
use nuvio_core::release_date::now_epoch_ms;
use nuvio_sync::Accounts;
use nuvio_trackers::identity::freshness_cmp;
use nuvio_trackers::progress::is_series_like;
use nuvio_trackers::series::{
    episode_playback_id, episode_watched_item, has_watched_all_main_season_episodes,
    previous_released_episodes_before, released_episodes_before_season, released_episodes_for_season,
    released_main_season_episodes, series_watched_item,
};
use nuvio_trackers::tracking::TrackingProviderId;
use nuvio_trackers::watched::{
    WATCHED_DELTA_PAGE_SIZE, WATCHED_PAGE_SIZE, can_mark_continue_watching_watched,
    continue_watching_watched_item, watched_item_from_progress,
};
use nuvio_trackers::{WatchProgressEntry, WatchedItem, WatchedState};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, Manager};

/// `ServerItemRef.PREFIX`: media server items are never pushed.
const SERVER_ID_PREFIX: &str = "srv1:";
/// The event the UI listens to when a profile's watched history changed.
pub const EVENT_WATCHED: &str = "watched";

/// Process-wide watched sync state.
#[derive(Default)]
pub struct WatchedSync {
    /// One pull at a time.
    pull: tokio::sync::Mutex<()>,
    /// `nuvioHasLoadedRemote`: profiles pulled since the account loaded.
    remote_loaded: Mutex<HashSet<i32>>,
}

impl WatchedSync {
    pub fn clear(&self) {
        self.remote_loaded.lock().expect("remote watched").clear();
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

/// `effectiveWatchedSource`: the storage id of the watched provider in use, `None` for Nuvio
/// Sync (the provider must be connected; Trakt, MDBList and Simkl are registered as watched
/// providers).
pub(crate) fn active_source(api: &ApiState) -> Option<&'static str> {
    if crate::trakt_progress::is_active(api) {
        Some(TrackingProviderId::Trakt.storage_id())
    } else if crate::mdblist_tracking::is_active(api) {
        Some(TrackingProviderId::MdbList.storage_id())
    } else if crate::simkl_tracking::is_active(api) {
        Some(TrackingProviderId::Simkl.storage_id())
    } else {
        None
    }
}

/// `connectedWatchedProviders`.
fn connected_providers(api: &ApiState) -> Vec<TrackingProviderId> {
    let mut providers = Vec::new();
    if crate::trakt::is_connected(api) {
        providers.push(TrackingProviderId::Trakt);
    }
    if crate::simkl::is_connected(api) {
        providers.push(TrackingProviderId::Simkl);
    }
    if crate::mdblist::is_connected(api) {
        providers.push(TrackingProviderId::MdbList);
    }
    providers
}

/// The stored history of a profile, read through the active source.
pub fn load(api: &ApiState, profile: i32) -> WatchedState {
    let mut state = match api.database().watched_payload(profile) {
        Ok(payload) => WatchedState::decode(payload.as_deref()),
        Err(error) => {
            log::warn!("watched history not readable: {error}");
            WatchedState::default()
        }
    };
    state.set_active_source(active_source(api));
    state
}

/// Changes a profile's history in one transaction; writes only when the payload changed.
fn update<T>(api: &ApiState, profile: i32, change: impl FnMut(&mut WatchedState) -> T) -> Result<T, String> {
    update_in(api, profile, active_source(api), change)
}

/// `update` for the given source.
fn update_in<T>(
    api: &ApiState,
    profile: i32,
    source: Option<&str>,
    change: impl FnMut(&mut WatchedState) -> T,
) -> Result<T, String> {
    let mut change = change;
    api.database()
        .update_watched(profile, |previous| {
            let mut state = WatchedState::decode(previous);
            state.set_active_source(source);
            let before = state.encode();
            let value = change(&mut state);
            let after = state.encode();
            ((after != before).then_some(after), value)
        })
        .map_err(|error| error.to_string())
}

pub(crate) fn notify(app: &AppHandle, profile: i32) {
    let _ = app.emit(EVENT_WATCHED, Changed { profile });
}

/// Records that this profile's watched history was pulled. The first time it tells the UI:
/// `hasLoadedRemoteItems` gates the Home next-up resolution (`HomeScreen.kt:410-422`).
fn mark_remote_loaded(app: &AppHandle, profile: i32) {
    let newly_loaded = app
        .state::<WatchedSync>()
        .remote_loaded
        .lock()
        .expect("remote watched")
        .insert(profile);
    if newly_loaded {
        notify(app, profile);
    }
}

/// `WatchedUiState.hasLoadedRemoteItems` (`WatchedRepository.kt:1171-1173`): a provider source
/// once its history was pulled; Nuvio Sync once pulled, or at once without a registered account
/// (local state is authoritative, `:403-408`).
pub(crate) fn has_loaded_remote_items(
    app: &AppHandle,
    api: &ApiState,
    profile: i32,
    registered: bool,
) -> bool {
    let loaded = app
        .state::<WatchedSync>()
        .remote_loaded
        .lock()
        .expect("remote watched")
        .contains(&profile);
    if active_source(api).is_some() {
        loaded
    } else {
        !registered || loaded
    }
}

pub(crate) fn is_watched(
    api: &ApiState,
    profile: i32,
    id: &str,
    kind: &str,
    season: Option<i32>,
    episode: Option<i32>,
) -> bool {
    load(api, profile).is_watched(id, kind, season, episode)
}

pub(crate) fn mark_watched_locally(
    api: &ApiState,
    profile: i32,
    app: Option<&AppHandle>,
    items: &[WatchedItem],
) {
    if items.is_empty() {
        return;
    }
    if let Err(error) = update(api, profile, |state| state.mark(items, now_ms())) {
        log::warn!("watched items not stored locally: {error}");
        return;
    }
    if let Some(app) = app {
        notify(app, profile);
    }
}

pub(crate) fn unmark_watched_locally(
    api: &ApiState,
    profile: i32,
    app: Option<&AppHandle>,
    items: &[WatchedItem],
) {
    if items.is_empty() {
        return;
    }
    if let Err(error) = update(api, profile, |state| state.unmark(items)) {
        log::warn!("watched items not removed locally: {error}");
        return;
    }
    if let Some(app) = app {
        notify(app, profile);
    }
}

pub(crate) fn set_fully_watched_local(
    api: &ApiState,
    profile: i32,
    app: Option<&AppHandle>,
    kind: &str,
    id: &str,
    fully_watched: bool,
) {
    if let Err(error) = update(api, profile, |state| {
        state.set_fully_watched_series(kind, id, fully_watched)
    }) {
        log::warn!("fully watched series state not stored: {error}");
        return;
    }
    if let Some(app) = app {
        notify(app, profile);
    }
}

fn dispatch_watched_addon_events(
    app: &AppHandle,
    items: &[WatchedItem],
    action: nuvio_addons::events::AddonLibraryAction,
) {
    let mut grouped: std::collections::BTreeMap<(String, String), Vec<String>> =
        std::collections::BTreeMap::new();
    for item in items {
        if item.id.starts_with(SERVER_ID_PREFIX) {
            continue;
        }
        if item.is_episode() {
            if let Some(video_id) = item.video_id.clone() {
                grouped
                    .entry((item.kind.clone(), item.id.clone()))
                    .or_default()
                    .push(video_id);
            }
        } else {
            crate::addon_events::dispatch_library(app, &item.kind, &item.id, action);
        }
    }
    for ((kind, id), video_ids) in grouped {
        crate::addon_events::dispatch_library_videos(app, &kind, &id, action, &video_ids);
    }
}

/// The registered account that may push.
async fn registered(app: &AppHandle) -> Option<Arc<Accounts>> {
    let accounts = app.state::<Shell>().accounts().ok()?;
    accounts.cloud_database().await?;
    Some(accounts)
}

/// `WatchedTrackerHistorySync`: whether a mark is mirrored to the connected trackers.
#[derive(Clone, Copy, PartialEq, Eq)]
enum TrackerHistorySync {
    Mirror,
    Skip,
}

/// The public `markWatched(items)`: clears the series' next-up dismissals, marks with the
/// trackers mirrored and sends the addon events of what was not watched yet.
pub fn mark(app: &AppHandle, api: &Arc<ApiState>, profile: i32, items: &[WatchedItem]) {
    let mut series: Vec<&str> = items
        .iter()
        .filter(|item| item.is_episode())
        .map(|item| item.id.as_str())
        .collect();
    series.dedup();
    for id in series {
        crate::watch_progress::clear_dismissed(app, api, profile, id);
    }
    let before = load(api, profile);
    let changed: Vec<WatchedItem> = items
        .iter()
        .filter(|item| !before.is_watched(&item.id, &item.kind, item.season, item.episode))
        .cloned()
        .collect();
    mark_with(app, api, profile, items, TrackerHistorySync::Mirror, true);
    dispatch_watched_addon_events(app, &changed, nuvio_addons::events::AddonLibraryAction::Watched);
}

/// `markWatchedFromPlaybackCompletion`: no tracker mirror (the scrobble covers it).
fn mark_from_playback_completion(
    app: &AppHandle,
    api: &Arc<ApiState>,
    profile: i32,
    item: WatchedItem,
    sync_remote: bool,
) {
    mark_with(app, api, profile, &[item], TrackerHistorySync::Skip, sync_remote);
}

/// The private `markWatched`: stores the items stamped now in the active source and, with
/// `sync_remote`, pushes them (`pushMarksToServer`).
fn mark_with(
    app: &AppHandle,
    api: &Arc<ApiState>,
    profile: i32,
    items: &[WatchedItem],
    tracker_sync: TrackerHistorySync,
    sync_remote: bool,
) {
    if items.is_empty() {
        return;
    }
    let source = active_source(api);
    let stamped = match update_in(api, profile, source, |state| state.mark(items, now_ms())) {
        Ok(stamped) => stamped,
        Err(error) => {
            log::warn!("watched items not stored: {error}");
            return;
        }
    };
    notify(app, profile);
    if !sync_remote {
        return;
    }
    if tracker_sync == TrackerHistorySync::Mirror {
        let runtime = tauri::async_runtime::handle().inner().clone();
        if let Err(error) = crate::servers_watched::mirror(api, Some(app), &runtime, profile, items, true) {
            log::warn!("server watched mirror not started: {error}");
        }
        let server_items: Vec<WatchedItem> = items
            .iter()
            .filter(|item| crate::servers_watched::is_server_item(item))
            .cloned()
            .collect();
        if !server_items.is_empty() {
            let api = Arc::clone(api);
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                crate::servers_watched::apply(&api, Some(&app), profile, &server_items, true).await;
            });
        }
    }
    let pushed: Vec<WatchedItem> = stamped
        .into_iter()
        .filter(|item| !item.id.starts_with(SERVER_ID_PREFIX))
        .collect();
    if pushed.is_empty() {
        return;
    }
    let app = app.clone();
    let api = Arc::clone(api);
    tauri::async_runtime::spawn(async move {
        push_to_targets(&app, &api, profile, &pushed, tracker_sync, source).await;
    });
}

/// `pushToTargetsForSource` + `recordSuccessfulPush`: Nuvio Sync only while it is the source;
/// mirrored marks go to every connected watched provider.
async fn push_to_targets(
    app: &AppHandle,
    api: &Arc<ApiState>,
    profile: i32,
    items: &[WatchedItem],
    tracker_sync: TrackerHistorySync,
    source: Option<&str>,
) {
    if source.is_none()
        && let Some(accounts) = registered(app).await
    {
        let records: Vec<_> = items.iter().map(WatchedItem::to_sync_record).collect();
        match accounts.push_watched(profile, &records).await {
            Ok(()) => {
                if let Err(error) = update_in(api, profile, None, |state| state.acknowledge_push(items)) {
                    log::warn!("watched push not acknowledged: {error}");
                }
            }
            Err(error) => log::warn!("watched push failed: {error}"),
        }
    }
    if tracker_sync == TrackerHistorySync::Mirror {
        for provider in connected_providers(api) {
            match provider {
                TrackingProviderId::Trakt => crate::trakt_watched::push(app, api, items).await,
                TrackingProviderId::MdbList => crate::mdblist_tracking::push_watched(app, api, items).await,
                TrackingProviderId::Simkl => crate::simkl_tracking::push_watched(app, api, items).await,
            }
        }
    }
}

/// `deleteFromTargetsForSource`: Nuvio Sync only while it is the source; every connected
/// watched provider.
async fn delete_from_targets(
    app: &AppHandle,
    api: &Arc<ApiState>,
    profile: i32,
    items: &[WatchedItem],
    source: Option<&str>,
) {
    if source.is_none()
        && let Some(accounts) = registered(app).await
    {
        let keys: Vec<_> = items.iter().map(WatchedItem::to_delete_key).collect();
        if let Err(error) = accounts.delete_watched(profile, &keys).await {
            log::warn!("watched delete failed: {error}");
        }
    }
    for provider in connected_providers(api) {
        match provider {
            TrackingProviderId::Trakt => crate::trakt_watched::delete(app, api, items).await,
            TrackingProviderId::MdbList => crate::mdblist_tracking::delete_watched(app, api, items).await,
            TrackingProviderId::Simkl => crate::simkl_tracking::delete_watched(app, api, items).await,
        }
    }
}

/// The public `unmarkWatched(items)`: sends the addon events of what was watched, then removes
/// the items from the active source and pushes the delete (`pushDeleteToServer`). A provider
/// source pushes the requested items when nothing was stored under them.
pub fn unmark(app: &AppHandle, api: &Arc<ApiState>, profile: i32, items: &[WatchedItem]) {
    unmark_with(app, api, profile, items, true);
}

fn unmark_with(
    app: &AppHandle,
    api: &Arc<ApiState>,
    profile: i32,
    items: &[WatchedItem],
    addon_events: bool,
) {
    if items.is_empty() {
        return;
    }
    let source = active_source(api);
    let changed: Vec<WatchedItem> = if addon_events {
        let before = load(api, profile);
        items
            .iter()
            .filter(|item| before.is_watched(&item.id, &item.kind, item.season, item.episode))
            .cloned()
            .collect()
    } else {
        Vec::new()
    };
    let (removed, extra_changed) = match update_in(api, profile, source, |state| state.unmark(items)) {
        Ok(result) => result,
        Err(error) => {
            log::warn!("watched items not removed: {error}");
            return;
        }
    };
    let deleted = if !removed.is_empty() {
        notify(app, profile);
        removed
    } else if source.is_some() {
        if extra_changed {
            notify(app, profile);
        }
        items.to_vec()
    } else {
        Vec::new()
    };
    dispatch_watched_addon_events(app, &changed, nuvio_addons::events::AddonLibraryAction::Unwatched);
    if !deleted.is_empty() {
        let runtime = tauri::async_runtime::handle().inner().clone();
        if let Err(error) = crate::servers_watched::mirror(api, Some(app), &runtime, profile, &deleted, false)
        {
            log::warn!("server watched mirror not started: {error}");
        }
        let server_items: Vec<WatchedItem> = deleted
            .iter()
            .filter(|item| crate::servers_watched::is_server_item(item))
            .cloned()
            .collect();
        if !server_items.is_empty() {
            let api = Arc::clone(api);
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                crate::servers_watched::apply(&api, Some(&app), profile, &server_items, false).await;
            });
        }
    }
    let deleted: Vec<WatchedItem> = deleted
        .into_iter()
        .filter(|item| !item.id.starts_with(SERVER_ID_PREFIX))
        .collect();
    if deleted.is_empty() {
        return;
    }
    let app = app.clone();
    let api = Arc::clone(api);
    tauri::async_runtime::spawn(async move {
        delete_from_targets(&app, &api, profile, &deleted, source).await;
    });
}

/// `WatchingActions.onProgressEntryUpdated` (`shouldCascadeCompletedProgressToWatchedHistory`):
/// a completed progress row marks its title or episode watched
/// (`markWatchedFromPlaybackCompletion`).
pub fn on_progress_entry_updated(
    app: &AppHandle,
    api: &Arc<ApiState>,
    profile: i32,
    entry: &WatchProgressEntry,
    sync_remote: bool,
) {
    if let Some(item) = watched_item_from_progress(&entry.normalized_completion()) {
        mark_from_playback_completion(app, api, profile, item, sync_remote);
    }
}

/// `refreshForSource` (Nuvio): a snapshot after reading the cursor on a full pull or before
/// the delta has started, the delta pages otherwise. Returns whether the history changed.
pub async fn pull(
    app: &AppHandle,
    accounts: &Accounts,
    api: &ApiState,
    profile: i32,
    force: bool,
) -> Result<bool, String> {
    let sync = app.state::<WatchedSync>();
    let _guard = sync.pull.lock().await;
    if let Some(provider) = active_source(api) {
        let changed = pull_provider(app, api, profile, provider).await?;
        mark_remote_loaded(app, profile);
        return Ok(changed);
    }
    let changed = if force || !load(api, profile).delta_initialized {
        let cursor = accounts.watched_delta_cursor(profile).await.ok();
        pull_snapshot(accounts, api, profile, cursor).await?
    } else {
        pull_delta(accounts, api, profile).await?
    };
    mark_remote_loaded(app, profile);
    if changed {
        notify(app, profile);
    }
    Ok(changed)
}

/// `refreshForSource` for a provider (`pullSnapshotFromAdapter` with
/// `acknowledgeDirtyByPresence`).
async fn pull_provider(
    app: &AppHandle,
    api: &ApiState,
    profile: i32,
    provider: &str,
) -> Result<bool, String> {
    let (items, extra_watched_keys) = match provider {
        "trakt" => {
            let Some(shared) = app
                .state::<Shell>()
                .active()
                .filter(|active| std::ptr::eq(active.as_ref(), api))
            else {
                return Ok(false);
            };
            let projection = crate::trakt_watched::pull(app, &shared).await?;
            (projection.items.clone(), projection.extra_watched_keys.clone())
        }
        "mdblist" => {
            let Some(shared) = app
                .state::<Shell>()
                .active()
                .filter(|active| std::ptr::eq(active.as_ref(), api))
            else {
                return Ok(false);
            };
            let projection = crate::mdblist_tracking::pull_watched(app, &shared).await?;
            (projection.items, projection.extra_watched_keys)
        }
        "simkl" => {
            let Some(shared) = app
                .state::<Shell>()
                .active()
                .filter(|active| std::ptr::eq(active.as_ref(), api))
            else {
                return Ok(false);
            };
            let projection = crate::simkl_tracking::pull_watched(app, &shared).await;
            (projection.items, projection.extra_watched_keys)
        }
        _ => return Ok(false),
    };
    if api.profile() != profile || active_source(api) != Some(provider) {
        return Ok(false);
    }
    let changed = update_in(api, profile, Some(provider), |state| {
        state.apply_provider_snapshot(provider, &items, None, extra_watched_keys.clone())
    })?;
    if changed {
        notify(app, profile);
    }
    Ok(changed)
}

/// `refreshForSource` outside the account sync (a guest or a provider source): refreshes the
/// active provider's history.
pub fn spawn_provider_refresh(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        refresh_provider_source(&app).await;
    });
}

/// `WatchedRepository.startExtraKeysObserverIfNeeded`: when the active provider's extra watched
/// keys change (sync state or episode mappings), re-pull the provider snapshot and
/// update the stored extra keys so watched keys and items stay reactive.
pub(crate) fn spawn_extra_keys_check(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let Some(api) = app.state::<Shell>().active() else {
            return;
        };
        let Some(provider) = active_source(&api) else {
            return;
        };
        let profile = api.profile();
        let current_keys = |api: &ApiState| -> Option<BTreeSet<String>> {
            match provider {
                "trakt" => {
                    let shared = app
                        .state::<Shell>()
                        .active()
                        .filter(|active| std::ptr::eq(active.as_ref(), api))?;
                    Some(crate::trakt_watched::current_extra_watched_keys(&app, &shared))
                }
                "mdblist" => {
                    let shared = app
                        .state::<Shell>()
                        .active()
                        .filter(|active| std::ptr::eq(active.as_ref(), api))?;
                    Some(crate::mdblist_tracking::current_extra_watched_keys(&app, &shared))
                }
                "simkl" => {
                    let shared = app
                        .state::<Shell>()
                        .active()
                        .filter(|active| std::ptr::eq(active.as_ref(), api))?;
                    Some(crate::simkl_tracking::current_extra_watched_keys(&app, &shared))
                }
                _ => None,
            }
        };
        let Some(keys) = current_keys(&api) else {
            return;
        };
        let previous = load(&api, profile).provider_extra_watched_keys(provider);
        if previous == keys {
            return;
        }
        let sync = app.state::<WatchedSync>();
        let _guard = sync.pull.lock().await;
        let Some(api) = app.state::<Shell>().active() else {
            return;
        };
        if api.profile() != profile || active_source(&api) != Some(provider) {
            return;
        }
        let Some(latest) = current_keys(&api) else {
            return;
        };
        let previous = load(&api, profile).provider_extra_watched_keys(provider);
        if previous == latest {
            return;
        }
        match pull_provider(&app, &api, profile, provider).await {
            Ok(_) => {
                mark_remote_loaded(&app, profile);
            }
            Err(error) => {
                log::warn!("Failed to refresh watched items from {provider}: {error}");
            }
        }
    });
}

/// The active provider's history, awaited. Returns `false` when Nuvio Sync is the source or the
/// refresh failed.
pub(crate) async fn refresh_provider_source(app: &AppHandle) -> bool {
    let Some(api) = app.state::<Shell>().active() else {
        return false;
    };
    let Some(provider) = active_source(&api) else {
        return false;
    };
    let profile = api.profile();
    let sync = app.state::<WatchedSync>();
    let _guard = sync.pull.lock().await;
    match pull_provider(app, &api, profile, provider).await {
        Ok(_) => {
            mark_remote_loaded(app, profile);
            true
        }
        Err(error) => {
            log::warn!("watched history of {provider} not refreshed: {error}");
            false
        }
    }
}

/// `pullSnapshotFromAdapter`: with the cursor read before it the delta starts there,
/// otherwise the delta state resets.
async fn pull_snapshot(
    accounts: &Accounts,
    api: &ApiState,
    profile: i32,
    cursor: Option<i64>,
) -> Result<bool, String> {
    let records = accounts
        .pull_watched(profile, WATCHED_PAGE_SIZE)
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

/// `pullSupabaseDeltaFromServer`: the delta pages from the stored cursor.
async fn pull_delta(accounts: &Accounts, api: &ApiState, profile: i32) -> Result<bool, String> {
    let mut changed = false;
    loop {
        let cursor = load(api, profile).delta_cursor_event_id;
        let events = accounts
            .pull_watched_delta(profile, cursor, WATCHED_DELTA_PAGE_SIZE)
            .await
            .map_err(|error| error.to_string())?;
        if events.is_empty() {
            break;
        }
        let full = events.len() >= WATCHED_DELTA_PAGE_SIZE;
        changed |= update(api, profile, |state| {
            let changed = state.apply_delta(&events);
            let last = events.iter().map(|event| event.event_id).max().unwrap_or(cursor);
            state.delta_cursor_event_id = state.delta_cursor_event_id.max(last);
            state.delta_initialized = true;
            changed
        })?;
        if !full {
            break;
        }
    }
    Ok(changed)
}

/// `WatchingActions.markContinueWatchingWatched`: marks the Continue Watching item of this
/// playback id watched and clears its progress.
#[tauri::command]
pub async fn continue_watching_mark_watched(
    app: AppHandle,
    api: crate::auth::ActiveApi,
    parent_meta_id: String,
    video_id: String,
) -> Result<(), String> {
    let profile = api.profile();
    let Some(item) = crate::watch_progress::continue_watching_item(
        &app,
        &api.shared(),
        profile,
        &parent_meta_id,
        &video_id,
    )
    .await
    else {
        return Ok(());
    };
    if !can_mark_continue_watching_watched(&item, |date| {
        nuvio_trackers::series::is_released_by(date, true, now_epoch_ms())
    }) {
        return Ok(());
    }
    let api = api.shared();
    crate::watch_progress::record_rewatch_mark(&app, &api, profile, &item);
    mark(&app, &api, profile, &[continue_watching_watched_item(&item)]);
    crate::watch_progress::clear_progress(
        &app,
        &api,
        profile,
        std::slice::from_ref(&item.video_id),
        Some(&item.parent_meta_id),
    );
    // `markContinueWatchingWatched` (`WatchingActions.kt:188-200`): an episodic title (anime
    // included) fetches its metadata and reconciles the series watched state.
    if !is_series_like(&item.parent_meta_type, true) {
        return Ok(());
    }
    tauri::async_runtime::spawn(async move {
        let Ok(meta) = crate::api::fetch_meta(&api, &item.parent_meta_type, &item.parent_meta_id).await
        else {
            return;
        };
        if app
            .state::<Shell>()
            .active()
            .is_some_and(|active| Arc::ptr_eq(&active, &api))
        {
            reconcile_series(&app, &api, profile, &meta);
        }
    });
    Ok(())
}

/// `WatchProgressUiState.byVideoIdForContent`: the freshest row per playback id of a title.
fn progress_by_video_id(
    entries: Vec<WatchProgressEntry>,
    parent_meta_id: &str,
) -> HashMap<String, WatchProgressEntry> {
    let mut by_video: HashMap<String, WatchProgressEntry> = HashMap::new();
    for entry in entries {
        if entry.parent_meta_id != parent_meta_id {
            continue;
        }
        match by_video.get(&entry.video_id) {
            Some(current) if freshness_cmp(current, &entry).is_ge() => {}
            _ => {
                by_video.insert(entry.video_id.clone(), entry);
            }
        }
    }
    by_video
}

/// What the details screen reads to decide whether an episode is watched: its completed progress
/// or its watched mark (`isEpisodeWatchedForActions`, `EpisodeHorizontalRow`).
pub(crate) struct EpisodeWatchContext {
    watched: WatchedState,
    progress: HashMap<String, WatchProgressEntry>,
    anime_fallback: Option<crate::simkl_tracking::AnimeWatchedFallback>,
}

impl EpisodeWatchContext {
    /// `entries` are the active progress source's rows (`WatchProgressRepository.uiState`).
    pub(crate) fn load(
        app: &AppHandle,
        api: &Arc<ApiState>,
        profile: i32,
        meta: &MetaDetails,
        entries: Vec<WatchProgressEntry>,
    ) -> Self {
        Self {
            watched: load(api, profile),
            progress: progress_by_video_id(entries, &meta.id),
            anime_fallback: crate::simkl_tracking::anime_watched_fallback(app, api),
        }
    }

    fn progress(&self, meta: &MetaDetails, episode: &MetaVideo) -> Option<&WatchProgressEntry> {
        self.progress.get(&episode_playback_id(meta, episode))
    }

    /// `isEpisodeWatchedForActions` (`WatchingState.isEpisodeWatched` with the Simkl anime
    /// fallback for franchise-parent pages).
    pub(crate) fn is_episode_watched(&self, meta: &MetaDetails, episode: &MetaVideo) -> bool {
        self.progress(meta, episode)
            .is_some_and(WatchProgressEntry::is_effectively_completed)
            || self
                .watched
                .is_watched(&meta.id, &meta.kind, episode.season, episode.episode)
            || episode.episode.is_some_and(|number| {
                self.anime_fallback
                    .as_ref()
                    .is_some_and(|fallback| fallback.is_watched(&episode.id, number))
            })
    }

    /// `areEpisodesWatchedForActions`.
    fn are_watched(&self, meta: &MetaDetails, episodes: &[&MetaVideo]) -> bool {
        !episodes.is_empty()
            && episodes
                .iter()
                .all(|episode| self.is_episode_watched(meta, episode))
    }
}

/// Whether the series rules may run: the history and the progress of a registered account must
/// have been pulled once (`watchedUiState.isLoaded && hasLoadedRemoteProgress`); a guest's local
/// state is authoritative.
pub(crate) async fn remote_ready(app: &AppHandle, profile: i32) -> bool {
    if registered(app).await.is_none() {
        return true;
    }
    app.state::<WatchedSync>()
        .remote_loaded
        .lock()
        .expect("remote watched")
        .contains(&profile)
        && app
            .state::<crate::watch_progress::ProgressSync>()
            .has_loaded_remote(profile)
}

/// `WatchingActions.reconcileSeriesWatchedState` / `WatchedRepository.reconcileSeriesWatchedState`:
/// records whether every released main-season episode is watched (or completed) and keeps the
/// series mark in step.
pub(crate) fn reconcile_series(app: &AppHandle, api: &Arc<ApiState>, profile: i32, meta: &MetaDetails) {
    if !is_series_like(&meta.kind, true) {
        return;
    }
    let watched = load(api, profile);
    // `isEpisodeCompleted` asks `WatchProgressRepository.progressForVideo`, which reads
    // `currentEntries()`: the active provider's rows while one is active, else the profile's own
    // (`WatchingActions.kt:141-158`, `WatchProgressRepository.kt:1282-1295, 1660-1675`). A profile
    // that is no longer the active one only has its stored rows.
    let progress = if profile == api.profile() {
        crate::watch_progress::current_entries(app, api)
    } else {
        crate::watch_progress::load(api, profile).entries()
    };
    // `reconcileFullyWatchedSeriesState`'s default check includes the Simkl anime fallback.
    let anime_fallback = crate::simkl_tracking::anime_watched_fallback(app, api);
    let fully_watched = has_watched_all_main_season_episodes(meta, now_epoch_ms(), |episode| {
        watched.is_watched(&meta.id, &meta.kind, episode.season, episode.episode)
            || episode.episode.is_some_and(|number| {
                anime_fallback
                    .as_ref()
                    .is_some_and(|fallback| fallback.is_watched(&episode.id, number))
            })
            || nuvio_trackers::progress::progress_for_video(
                &progress,
                &episode_playback_id(meta, episode),
                Some(&meta.id),
                episode.season,
                episode.episode,
            )
            .is_some_and(|entry| entry.is_completed)
    });
    match update(api, profile, |state| {
        state.set_fully_watched_series(&meta.kind, &meta.id, fully_watched)
    }) {
        Ok(true) => notify(app, profile),
        Ok(false) => {}
        Err(error) => log::warn!("fully watched series not stored: {error}"),
    }
    let series_item = series_watched_item(meta);
    let has_marker = load(api, profile).is_watched(&meta.id, &meta.kind, None, None);
    // The private `markWatched` / `unmarkWatched`: no dismissal clearing, no addon events.
    if fully_watched && !has_marker {
        mark_with(
            app,
            api,
            profile,
            &[series_item],
            TrackerHistorySync::Mirror,
            true,
        );
    } else if !fully_watched && has_marker {
        unmark_with(app, api, profile, &[series_item], false);
    }
}

/// The ones of a group that are not watched yet. Marking the others again would put today's date on
/// them, and a service would count one more play of each. Upstream marks them all
/// (`WatchingActions.kt:202-223`).
fn unwatched(api: &ApiState, profile: i32, items: Vec<WatchedItem>) -> Vec<WatchedItem> {
    let state = load(api, profile);
    let mut items = items;
    items.retain(|item| !state.is_watched(&item.id, &item.kind, item.season, item.episode));
    items
}

/// `WatchingActions.toggleEpisodeWatched` / `togglePreviousEpisodesWatched` /
/// `toggleSeasonWatched`: marks or unmarks the episodes, clears their progress and reconciles
/// the series.
fn toggle_episodes(
    app: &AppHandle,
    api: &Arc<ApiState>,
    profile: i32,
    meta: &MetaDetails,
    episodes: &[&MetaVideo],
    currently_watched: bool,
) {
    if episodes.is_empty() {
        return;
    }
    let items: Vec<WatchedItem> = episodes
        .iter()
        .map(|episode| episode_watched_item(meta, episode))
        .collect();
    if currently_watched {
        unmark(app, api, profile, &items);
    } else {
        mark(app, api, profile, &unwatched(api, profile, items));
    }
    let video_ids: Vec<String> = episodes
        .iter()
        .map(|episode| episode_playback_id(meta, episode))
        .collect();
    crate::watch_progress::clear_progress(app, api, profile, &video_ids, Some(&meta.id));
    reconcile_series(app, api, profile, meta);
}

/// One episode card's watched state.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EpisodeWatchState {
    watched: bool,
    /// The progress bar (`progressEntry.takeIf { durationMs > 0 && !isCompleted }`).
    progress_fraction: Option<f32>,
    /// The running rewatch has covered this episode (`rememberRewatchedEpisodes`).
    rewatched: bool,
}

/// The details screen's watched state: the hero toggle and each video of `meta.videos`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DetailsWatchedState {
    poster_watched: bool,
    episodes: Vec<EpisodeWatchState>,
    /// The title has a rewatch run with episodes, so its watched episodes offer the rewatch action.
    has_active_rewatch: bool,
}

#[tauri::command]
pub async fn details_watched_state(
    app: AppHandle,
    api: crate::auth::ActiveApi,
    meta: MetaDetails,
) -> DetailsWatchedState {
    // `refreshEpisodeProgress` when a series opens with a progress provider active.
    if is_series_like(&meta.kind, true) {
        if crate::trakt_progress::is_active(&api) {
            crate::trakt_progress::spawn_episode_progress_refresh(&app, meta.id.clone());
        } else if crate::mdblist_tracking::is_active(&api) {
            crate::mdblist_tracking::spawn_episode_progress_refresh(&app, meta.id.clone());
        }
    }
    let entries = crate::watch_progress::current_entries(&app, &api.shared());
    let context = EpisodeWatchContext::load(&app, &api.shared(), api.profile(), &meta, entries);
    let rewatched = crate::simkl_tracking::rewatch_of(&app, &api.shared(), &meta.id)
        .map(|(_, episodes)| episodes)
        .unwrap_or_default();
    DetailsWatchedState {
        has_active_rewatch: !rewatched.is_empty(),
        poster_watched: context.watched.is_poster_watched(&meta.kind, &meta.id),
        episodes: meta
            .videos
            .iter()
            .map(|episode| EpisodeWatchState {
                watched: context.is_episode_watched(&meta, episode),
                progress_fraction: context
                    .progress(&meta, episode)
                    .filter(|entry| entry.duration_ms > 0 && !entry.is_completed)
                    .map(WatchProgressEntry::progress_fraction),
                rewatched: episode
                    .season
                    .zip(episode.episode)
                    .is_some_and(|number| rewatched.contains(&number)),
            })
            .collect(),
    }
}

/// The details screen's primary play action: `seriesPrimaryAction` for a series (with
/// `allowRewatch` and the furthest-episode preference), and for a movie whether its progress
/// can resume (`movieProgress`).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DetailsPrimaryAction {
    series: Option<nuvio_trackers::primary_action::SeriesPrimaryAction>,
    movie_resume: bool,
}

#[tauri::command]
pub async fn details_primary_action(
    app: AppHandle,
    api: crate::auth::ActiveApi,
    meta: MetaDetails,
    shuffle_visit: Option<i64>,
) -> DetailsPrimaryAction {
    let profile = api.profile();
    let entries = crate::watch_progress::current_entries(&app, &api.shared());
    let context = EpisodeWatchContext::load(&app, &api.shared(), profile, &meta, entries.clone());
    let prefs = crate::watch_progress::load_preferences(&api, profile);
    let shuffle_profile = crate::shuffle::load_profile(&api);
    let shuffle_settings = shuffle_profile.settings(&meta.id, &meta.kind);
    let series = if nuvio_trackers::progress::is_series_like(&meta.kind, true) && shuffle_settings.enabled {
        crate::shuffle::with_shuffle(|shuffle| {
            nuvio_trackers::shuffle::shuffle_primary_action(
                &meta,
                profile,
                shuffle_settings,
                &entries,
                |video| {
                    context
                        .watched
                        .is_watched(&meta.id, &meta.kind, video.season, video.episode)
                },
                shuffle_visit.unwrap_or(0),
                shuffle,
            )
        })
    } else {
        if nuvio_trackers::progress::is_series_like(&meta.kind, true) {
            crate::shuffle::with_shuffle(|shuffle| {
                shuffle.clear_selection(profile, &meta.id, nuvio_trackers::shuffle::ShuffleSurface::Detail)
            });
        }
        nuvio_trackers::primary_action::series_primary_action(
            &meta,
            &entries,
            &context.watched.items(),
            |video| {
                context
                    .watched
                    .is_watched(&meta.id, &meta.kind, video.season, video.episode)
            },
            &nuvio_core::release_date::today_iso_date(),
            now_epoch_ms(),
            prefs.up_next_from_furthest_episode,
            false,
            true,
            crate::simkl_tracking::rewatch_of(&app, &api.shared(), &meta.id)
                .map(|(run, _)| run)
                .as_ref(),
        )
    };
    DetailsPrimaryAction {
        series,
        movie_resume: context
            .progress
            .get(&meta.id)
            .is_some_and(|entry| !entry.is_completed),
    }
}

/// The keys the poster rails test (`WatchedUiState.watchedKeys` and
/// `WatchedRepository.fullyWatchedSeriesKeys`) for the active profile.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PosterWatchedKeys {
    watched_keys: Vec<String>,
    fully_watched_series_keys: Vec<String>,
}

#[tauri::command]
pub async fn watched_poster_keys(api: crate::auth::ActiveApi) -> PosterWatchedKeys {
    let (watched_keys, fully_watched_series_keys) = load(&api, api.profile()).poster_keys();
    PosterWatchedKeys {
        watched_keys,
        fully_watched_series_keys,
    }
}

/// `EpisodeWatchedActionSheet`'s labels and visibility.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EpisodeActions {
    episode_watched: bool,
    can_mark_previous: bool,
    previous_watched: bool,
    season_watched: bool,
}

#[tauri::command]
pub async fn details_episode_actions(
    app: AppHandle,
    api: crate::auth::ActiveApi,
    meta: MetaDetails,
    video_index: usize,
) -> Result<EpisodeActions, String> {
    let episode = meta.videos.get(video_index).ok_or("unknown episode")?;
    let entries = crate::watch_progress::current_entries(&app, &api.shared());
    let context = EpisodeWatchContext::load(&app, &api.shared(), api.profile(), &meta, entries);
    let now = now_epoch_ms();
    let previous = previous_released_episodes_before(&meta, episode, now);
    let season = released_episodes_for_season(&meta, episode.season, now);
    Ok(EpisodeActions {
        episode_watched: context.is_episode_watched(&meta, episode),
        can_mark_previous: !previous.is_empty(),
        previous_watched: context.are_watched(&meta, &previous),
        season_watched: context.are_watched(&meta, &season),
    })
}

/// `SeasonWatchedActionSheet`'s labels and visibility.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SeasonActions {
    season_watched: bool,
    can_mark_previous_seasons: bool,
}

#[tauri::command]
pub async fn details_season_actions(
    app: AppHandle,
    api: crate::auth::ActiveApi,
    meta: MetaDetails,
    season: i32,
) -> SeasonActions {
    let entries = crate::watch_progress::current_entries(&app, &api.shared());
    let context = EpisodeWatchContext::load(&app, &api.shared(), api.profile(), &meta, entries);
    let now = now_epoch_ms();
    let episodes = released_episodes_for_season(&meta, Some(season), now);
    let previous = released_episodes_before_season(&meta, season, now);
    SeasonActions {
        season_watched: context.are_watched(&meta, &episodes),
        can_mark_previous_seasons: previous
            .iter()
            .any(|episode| !context.is_episode_watched(&meta, episode)),
    }
}

/// Which episodes a details toggle covers.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "kind")]
pub enum EpisodeScope {
    /// One episode (`toggleEpisodeWatched`).
    Episode { video_index: usize },
    /// The released episodes before it (`togglePreviousEpisodesWatched`).
    Previous { video_index: usize },
    /// The released episodes of a season (`toggleSeasonWatched`).
    Season { season: i32 },
    /// The released episodes of the main seasons before it ("Mark previous seasons as watched").
    PreviousSeasons { season: i32 },
}

/// The details toggles of episodes, previous episodes and seasons. `currently_watched` is the
/// state the label showed.
#[tauri::command]
pub async fn details_toggle_episodes(
    app: AppHandle,
    api: crate::auth::ActiveApi,
    meta: MetaDetails,
    scope: EpisodeScope,
    currently_watched: bool,
) -> Result<(), String> {
    let profile = api.profile();
    let api = api.shared();
    let now = now_epoch_ms();
    let episode = |index: usize| meta.videos.get(index).ok_or("unknown episode");
    let episodes: Vec<&MetaVideo> = match scope {
        EpisodeScope::Episode { video_index } => vec![episode(video_index)?],
        EpisodeScope::Previous { video_index } => {
            previous_released_episodes_before(&meta, episode(video_index)?, now)
        }
        EpisodeScope::Season { season } => released_episodes_for_season(&meta, Some(season), now),
        EpisodeScope::PreviousSeasons { season } => released_episodes_before_season(&meta, season, now),
    };
    toggle_episodes(&app, &api, profile, &meta, &episodes, currently_watched);
    Ok(())
}

/// `WatchingActions.togglePosterWatched` for the details hero: a film or other title toggles its
/// own mark; a series marks or unmarks its mark and every released main-season episode, clears
/// their progress and records the fully watched state.
#[tauri::command]
pub async fn details_toggle_watched(app: AppHandle, api: crate::auth::ActiveApi, meta: MetaDetails) {
    let profile = api.profile();
    let api = api.shared();
    let state = load(&api, profile);
    let series_item = series_watched_item(&meta);
    if !is_series_like(&meta.kind, true) {
        if state.is_watched(&meta.id, &meta.kind, None, None) {
            unmark(&app, &api, profile, &[series_item]);
        } else {
            mark(&app, &api, profile, &[series_item]);
        }
        return;
    }
    let currently_watched = state.is_watched(&meta.id, &meta.kind, None, None)
        || state.is_fully_watched_series(&meta.id, &meta.kind);
    toggle_series(&app, &api, profile, &meta, currently_watched);
}

/// The poster a rail's action menu toggles (`MetaPreview` fields `toWatchedItem` reads).
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PosterPreview {
    id: String,
    #[serde(rename = "type")]
    kind: String,
    name: String,
    #[serde(default)]
    poster: Option<String>,
    #[serde(default)]
    release_info: Option<String>,
}

/// `MetaPreview.toWatchedItem`.
fn preview_watched_item(preview: &PosterPreview) -> WatchedItem {
    WatchedItem {
        poster: preview.poster.clone(),
        release_info: preview.release_info.clone(),
        ..WatchedItem::new(&preview.id, &preview.kind, &preview.name, None, None)
    }
}

/// `WatchingActions.togglePosterWatched`: a film toggles its own mark; a series fetches its
/// metadata and toggles the series with its released main-season episodes (without metadata a
/// watched series is only unmarked).
#[tauri::command]
pub async fn poster_toggle_watched(app: AppHandle, api: crate::auth::ActiveApi, preview: PosterPreview) {
    let profile = api.profile();
    let api = api.shared();
    let item = preview_watched_item(&preview);
    if !is_series_like(&preview.kind, true) {
        if load(&api, profile).is_watched(&preview.id, &preview.kind, None, None) {
            unmark(&app, &api, profile, &[item]);
        } else {
            mark(&app, &api, profile, &[item]);
        }
        return;
    }
    let state = load(&api, profile);
    let currently_watched = state.is_watched(&preview.id, &preview.kind, None, None)
        || state.is_fully_watched_series(&preview.id, &preview.kind);
    match crate::api::fetch_meta(&api, &preview.kind, &preview.id).await {
        Ok(meta) => toggle_series(&app, &api, profile, &meta, currently_watched),
        Err(error) => {
            log::warn!("poster watched toggle without metadata: {error}");
            if currently_watched {
                unmark(&app, &api, profile, &[item]);
                if let Err(error) = update(&api, profile, |state| {
                    state.set_fully_watched_series(&preview.kind, &preview.id, false)
                }) {
                    log::warn!("fully watched series not stored: {error}");
                }
                notify(&app, profile);
            }
        }
    }
}

/// The series branch of `WatchingActions.toggleSeriesWatched` / `togglePosterWatched`: the series
/// item and every released main-season episode are marked or unmarked together, their progress
/// is cleared and the fully-watched flag follows.
fn toggle_series(
    app: &AppHandle,
    api: &Arc<ApiState>,
    profile: i32,
    meta: &MetaDetails,
    currently_watched: bool,
) {
    let series_item = series_watched_item(meta);
    let released = released_main_season_episodes(meta, now_epoch_ms());
    let set_fully_watched = |fully_watched: bool| {
        if let Err(error) = update(api, profile, |state| {
            state.set_fully_watched_series(&meta.kind, &meta.id, fully_watched)
        }) {
            log::warn!("fully watched series not stored: {error}");
        }
    };
    if released.is_empty() {
        if currently_watched {
            unmark(app, api, profile, &[series_item]);
            set_fully_watched(false);
            notify(app, profile);
        }
        return;
    }
    let mut items = vec![series_item];
    items.extend(released.iter().map(|episode| episode_watched_item(meta, episode)));
    let video_ids: Vec<String> = released
        .iter()
        .map(|episode| episode_playback_id(meta, episode))
        .collect();
    if currently_watched {
        unmark(app, api, profile, &items);
        crate::watch_progress::clear_progress(app, api, profile, &video_ids, Some(&meta.id));
        set_fully_watched(false);
    } else {
        mark(app, api, profile, &unwatched(api, profile, items));
        set_fully_watched(true);
        crate::watch_progress::clear_progress(app, api, profile, &video_ids, Some(&meta.id));
    }
    notify(app, profile);
}

/// The details screen's `LaunchedEffect` around `reconcileSeriesWatchedState`, once the history
/// and the progress are loaded.
#[tauri::command]
pub async fn details_reconcile_series(
    app: AppHandle,
    api: crate::auth::ActiveApi,
    meta: MetaDetails,
) -> Result<(), String> {
    let profile = api.profile();
    if !remote_ready(&app, profile).await {
        return Ok(());
    }
    reconcile_series(&app, &api.shared(), profile, &meta);
    Ok(())
}
