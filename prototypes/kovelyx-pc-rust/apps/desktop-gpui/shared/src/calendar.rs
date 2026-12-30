//! Calendar repository shell (`CalendarRepository.kt`, `CalendarStorage.desktop.kt`,
//! `CalendarSync.kt`): profile snapshot storage, cloud pull/push, target computation and batched
//! episode schedule fetches.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};

use nuvio_core::release_date::{SystemZone, parse_episode_release_epoch_ms_in};
use nuvio_trackers::calendar::{
    CalendarArtwork, CalendarSnapshot, CalendarTarget, CalendarUiState, CalendarViewMode, CalendarWatched,
    EpisodeScheduleResult, build_calendar_ui_state, calendar_premiere_candidates, calendar_pull_since,
    calendar_snapshot_pruned, calendar_snapshot_with_remote, calendar_snapshot_with_results,
    calendar_targets, calendar_today, completed_calendar_episodes, current_year, encode_calendar_push,
    is_calendar_due, meta_to_episode_schedule, needs_premiere_check, normalize_series_type,
    valid_sibling_ids, video_series_id,
};
use serde_json::{Value, json};
use tauri::{AppHandle, Emitter, Listener, Manager};

use crate::api::ApiState;
use crate::auth::ActiveApi;

const PAYLOAD_KEY: &str = "calendar_payload";
const VIEW_MODE_KEY: &str = "calendar_view_mode";
pub(crate) const EVENT_CALENDAR: &str = "calendar-changed";
const FETCH_CONCURRENCY: usize = 3;
const FETCH_BATCH_SIZE: usize = 6;
/// `REFRESH_DEBOUNCE_MS` of `refreshOnTargetChanges`.
const REFRESH_DEBOUNCE_MS: u64 = 500;
/// How often the release-alert refresh rechecks the active profile, its session and the alerts
/// preference, which change without an event.
const RELEASE_ALERT_RECHECK_SECS: u64 = 30;
/// The events after which the calendar targets may have changed (library, progress, watched,
/// snapshot, cloud pulls).
const TARGET_EVENTS: [&str; 5] = [
    "library-changed",
    "watch-progress",
    "watched",
    EVENT_CALENDAR,
    "cloud-sync",
];

struct Runtime {
    profile: Option<i32>,
    snapshot: CalendarSnapshot,
    completed_refreshes: u32,
    is_refreshing: bool,
}

fn runtime() -> &'static Mutex<Runtime> {
    static RUNTIME: OnceLock<Mutex<Runtime>> = OnceLock::new();
    RUNTIME.get_or_init(|| {
        Mutex::new(Runtime {
            profile: None,
            snapshot: CalendarSnapshot::default(),
            completed_refreshes: 0,
            is_refreshing: false,
        })
    })
}

fn refresh_lock() -> &'static tokio::sync::Mutex<()> {
    static LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
}

fn payload_key(profile: i32) -> String {
    nuvio_storage::profile_setting_key(PAYLOAD_KEY, profile)
}

fn load_snapshot(api: &ApiState, profile: i32) -> CalendarSnapshot {
    api.store_get(&payload_key(profile))
        .ok()
        .flatten()
        .and_then(|raw| serde_json::from_str::<CalendarSnapshot>(&raw).ok())
        .unwrap_or_default()
}

fn save_snapshot(api: &ApiState, profile: i32, snapshot: &CalendarSnapshot) {
    let changed = {
        let mut guard = runtime().lock().unwrap_or_else(|e| e.into_inner());
        if guard.profile != Some(profile) {
            return;
        }
        if guard.snapshot != *snapshot {
            guard.snapshot = snapshot.clone();
            true
        } else {
            false
        }
    };
    if changed && let Ok(payload) = serde_json::to_string(snapshot) {
        let _ = api.store_set(&payload_key(profile), &payload);
    }
}

fn ensure_loaded(api: &ApiState, profile: i32) -> CalendarSnapshot {
    let cached = {
        let mut guard = runtime().lock().unwrap_or_else(|e| e.into_inner());
        if guard.profile == Some(profile) {
            Some(guard.snapshot.clone())
        } else {
            let snapshot = load_snapshot(api, profile);
            guard.profile = Some(profile);
            guard.snapshot = snapshot.clone();
            Some(snapshot)
        }
    };
    cached.unwrap_or_default()
}

pub(crate) fn clear_local_state(api: &ApiState) {
    for profile in 1..=nuvio_sync::MAX_PROFILES {
        let _ = api.store_remove(&payload_key(profile));
        let _ = api.store_remove(&nuvio_storage::profile_setting_key(VIEW_MODE_KEY, profile));
    }
    clear_runtime();
}

/// The in-memory half of `CalendarRepository.clearLocalState`, for a session whose tables are
/// already gone.
pub(crate) fn clear_runtime() {
    *runtime().lock().unwrap_or_else(|e| e.into_inner()) = Runtime {
        profile: None,
        snapshot: CalendarSnapshot::default(),
        completed_refreshes: 0,
        is_refreshing: false,
    };
}

pub(crate) fn remove_profile(api: &ApiState, profile: i32) {
    let _ = api.store_remove(&payload_key(profile));
    let _ = api.store_remove(&nuvio_storage::profile_setting_key(VIEW_MODE_KEY, profile));
    let mut guard = runtime().lock().unwrap_or_else(|e| e.into_inner());
    if guard.profile == Some(profile) {
        guard.profile = None;
        guard.snapshot = CalendarSnapshot::default();
    }
}

pub(crate) fn view_mode(api: &ApiState) -> CalendarViewMode {
    CalendarViewMode::parse(&api.get_setting(VIEW_MODE_KEY).ok().flatten().unwrap_or_default())
}

pub(crate) fn set_view_mode(api: &ApiState, mode: CalendarViewMode) -> bool {
    api.set_setting(VIEW_MODE_KEY, mode.as_str()).is_ok()
}

/// The calendar's target lists for the active profile.
struct TargetSources {
    /// `calendarTargets`: the followed series.
    followed: Vec<CalendarTarget>,
    /// The premiere candidates no followed series covers, which `CalendarRepository.targets`
    /// appends to the followed ones.
    unfollowed_premieres: Vec<CalendarTarget>,
    /// `CalendarRepository.premiereTargets`: every premiere candidate, unfiltered. Home's
    /// `premieres` and `premiereRefreshIds` read these.
    premiere_candidates: Vec<CalendarTarget>,
}

fn calendar_target_sources(
    app: &AppHandle,
    api: &Arc<ApiState>,
    profile: i32,
    snapshot: &CalendarSnapshot,
) -> TargetSources {
    let state = ActiveApi::from_shared(Arc::clone(api));
    let library = crate::api::library_items(app, &state).unwrap_or_default();
    let progress = crate::watch_progress::current_entries(app, api);
    let watched = crate::watched::load(api, profile).items();
    let now = nuvio_core::release_date::now_epoch_ms();
    let mut upcoming = HashSet::new();
    for series in &snapshot.series {
        if series.episodes.iter().any(|episode| {
            parse_episode_release_epoch_ms_in(Some(&episode.released), &SystemZone).is_some_and(|at| at > now)
        }) {
            upcoming.insert(series.content_id.clone());
        }
    }
    upcoming.extend(crate::watch_progress::next_up_upcoming_ids(app, api));
    let (siblings, hidden): (HashMap<String, HashSet<String>>, HashSet<String>) =
        if crate::trakt_progress::is_active(api) {
            // `TraktTrackingProgressProvider.showIdSiblings` / `isHiddenFromProgress`.
            let trakt = app.state::<crate::trakt_progress::TraktProgress>();
            let view = trakt.view(app, api);
            (trakt.show_id_siblings(app, api), view.hidden)
        } else if crate::mdblist_tracking::is_active(api) {
            crate::mdblist_tracking::calendar_tracking_inputs(app, api)
        } else if crate::simkl_tracking::is_active(api) {
            crate::simkl_tracking::calendar_tracking_inputs(app, api)
        } else {
            (HashMap::new(), HashSet::new())
        };
    let is_dropped = |id: &str| hidden.contains(id);
    let followed = calendar_targets(
        &library,
        &progress,
        now,
        is_dropped,
        &watched,
        &siblings,
        &upcoming,
        nuvio_trackers::calendar::CALENDAR_MAX_TARGETS,
    );
    let followed_ids: HashSet<String> = followed
        .iter()
        .flat_map(|target| valid_sibling_ids(&siblings, &target.content_id))
        .collect();
    let progress_content_ids: HashSet<String> = progress
        .iter()
        .map(|entry| entry.parent_meta_id.clone())
        .collect();
    let progress_series_ids: HashSet<String> = progress
        .iter()
        .filter_map(|entry| video_series_id(&entry.video_id))
        .collect();
    let watched_content_ids: HashSet<String> = watched
        .iter()
        .filter(|item| item.season.is_some())
        .map(|item| item.id.clone())
        .collect();
    let premiere_candidates = calendar_premiere_candidates(
        &library,
        &progress_content_ids,
        &progress_series_ids,
        &watched_content_ids,
        &siblings,
        is_dropped,
        current_year(),
        nuvio_trackers::calendar::CALENDAR_MAX_PREMIERE_CANDIDATES,
    );
    let unfollowed_premieres = unfollowed_premieres(&premiere_candidates, &followed_ids, &siblings);
    TargetSources {
        followed,
        unfollowed_premieres,
        premiere_candidates,
    }
}

/// `premieres.filter { siblings.validSiblingIds(it.contentId).none { it in followedIds } }`
/// (`CalendarRepository.targets`). Only the fetch target list uses it: every premiere candidate
/// is a library series, so it is usually already followed.
fn unfollowed_premieres(
    candidates: &[CalendarTarget],
    followed_ids: &HashSet<String>,
    siblings: &HashMap<String, HashSet<String>>,
) -> Vec<CalendarTarget> {
    candidates
        .iter()
        .filter(|premiere| {
            valid_sibling_ids(siblings, &premiere.content_id)
                .iter()
                .all(|id| !followed_ids.contains(id))
        })
        .cloned()
        .collect()
}

fn tracked_series(
    snapshot: &CalendarSnapshot,
    followed: &[CalendarTarget],
    premieres: &[CalendarTarget],
) -> Vec<nuvio_trackers::calendar::CalendarSeries> {
    let by_id: HashMap<&str, &nuvio_trackers::calendar::CalendarSeries> = snapshot
        .series
        .iter()
        .map(|series| (series.content_id.as_str(), series))
        .collect();
    followed
        .iter()
        .chain(premieres.iter())
        .filter_map(|target| by_id.get(target.content_id.as_str()).copied().cloned())
        .collect()
}

fn calendar_ui_state(app: &AppHandle, api: &Arc<ApiState>, profile: i32) -> (CalendarUiState, String) {
    let snapshot = ensure_loaded(api, profile);
    let TargetSources {
        followed,
        unfollowed_premieres: premieres,
        ..
    } = calendar_target_sources(app, api, profile, &snapshot);
    let signature = target_signature(&followed, &premieres);
    let series = tracked_series(&snapshot, &followed, &premieres);
    let prefs = crate::watch_progress::load_preferences(api, profile);
    let artwork = CalendarArtwork {
        blur_unwatched_episodes: prefs.blur_next_up,
        use_episode_thumbnails: prefs.use_episode_thumbnails,
    };
    let watched_state = crate::watched::load(api, profile);
    let watched = CalendarWatched {
        watched_keys: watched_state.watched_keys().into_iter().collect(),
        completed_episodes: completed_calendar_episodes(&crate::watch_progress::current_entries(app, api)),
    };
    let anime_fallback = crate::simkl_tracking::anime_watched_fallback(app, api);
    let (is_refreshing, completed) = {
        let guard = runtime().lock().unwrap_or_else(|e| e.into_inner());
        (guard.is_refreshing, guard.completed_refreshes)
    };
    let state = build_calendar_ui_state(
        &series,
        calendar_today(nuvio_core::release_date::now_epoch_ms()),
        is_refreshing,
        completed > 0,
        &artwork,
        |entry| {
            watched.contains_with_anime(entry, |video_id, episode| {
                anime_fallback
                    .as_ref()
                    .is_some_and(|fallback| fallback.is_watched(video_id, episode))
            })
        },
    );
    (state, signature)
}

/// `targets.map { it.contentId }` as a stable key: the sorted, distinct target ids.
fn target_signature(followed: &[CalendarTarget], premieres: &[CalendarTarget]) -> String {
    let mut ids: Vec<&str> = followed
        .iter()
        .chain(premieres.iter())
        .map(|target| target.content_id.as_str())
        .collect();
    ids.sort_unstable();
    ids.dedup();
    ids.join("\n")
}

/// The premiere series for Home: premiere candidates whose schedules are cached.
pub(crate) fn premiere_series(
    app: &AppHandle,
    api: &Arc<ApiState>,
    profile: i32,
) -> Vec<nuvio_trackers::calendar::CalendarSeries> {
    let snapshot = ensure_loaded(api, profile);
    let premieres = calendar_target_sources(app, api, profile, &snapshot).premiere_candidates;
    premiere_series_from(&snapshot, &premieres)
}

/// `CalendarRepository.premieres`: the cached series of every premiere candidate, in candidate
/// order.
fn premiere_series_from(
    snapshot: &CalendarSnapshot,
    candidates: &[CalendarTarget],
) -> Vec<nuvio_trackers::calendar::CalendarSeries> {
    let by_id: HashMap<&str, &nuvio_trackers::calendar::CalendarSeries> = snapshot
        .series
        .iter()
        .map(|series| (series.content_id.as_str(), series))
        .collect();
    candidates
        .iter()
        .filter_map(|target| by_id.get(target.content_id.as_str()).copied().cloned())
        .collect()
}

fn state_json(app: &AppHandle, api: &Arc<ApiState>, profile: i32) -> Value {
    let (state, signature) = calendar_ui_state(app, api, profile);
    let is_refreshing = runtime().lock().unwrap_or_else(|e| e.into_inner()).is_refreshing;
    let days: Vec<Value> = state
        .days
        .iter()
        .map(|day| {
            json!({
                "epochDay": day.epoch_day,
                "entries": day.entries.iter().map(|entry| json!({
                    "key": entry.key,
                    "contentId": entry.content_id,
                    "contentType": entry.content_type,
                    "name": entry.name,
                    "poster": entry.poster,
                    "background": entry.background,
                    "episode": entry.episode,
                    "releasedAt": entry.released_at,
                })).collect::<Vec<_>>(),
            })
        })
        .collect();
    let days_by_date: serde_json::Map<String, Value> = state
        .days_by_date
        .iter()
        .map(|(day, value)| {
            (
                day.to_string(),
                json!({
                    "epochDay": value.epoch_day,
                    "entries": value.entries.iter().map(|entry| json!({
                        "key": entry.key,
                        "contentId": entry.content_id,
                        "contentType": entry.content_type,
                        "name": entry.name,
                        "poster": entry.poster,
                        "background": entry.background,
                        "episode": entry.episode,
                        "releasedAt": entry.released_at,
                    })).collect::<Vec<_>>(),
                }),
            )
        })
        .collect();
    let completed = runtime()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .completed_refreshes;
    json!({
        "days": days,
        "daysByDate": days_by_date,
        "today": state.today,
        "firstMonth": { "year": state.first_month.year, "month": state.first_month.month },
        "lastMonth": { "year": state.last_month.year, "month": state.last_month.month },
        "focusDayIndex": state.focus_day_index,
        "hasRefreshed": completed > 0,
        "isRefreshing": is_refreshing,
        "isLoading": state.is_loading(),
        "blurUnwatchedEpisodes": state.blur_unwatched_episodes,
        "useEpisodeThumbnails": state.use_episode_thumbnails,
        "watchedKeys": state.watched_keys.into_iter().collect::<Vec<_>>(),
        "completedRefreshes": completed,
        "targetsSignature": signature,
    })
}
fn scope_matches(app: &AppHandle, api: &Arc<ApiState>, profile: i32) -> bool {
    api.profile() == profile
        && app
            .state::<crate::auth::Shell>()
            .active()
            .is_some_and(|active| Arc::ptr_eq(&active, api))
}

/// Pushes the refresh state to the UI: `CalendarRepository.uiState` follows `isRefreshing` and
/// every snapshot the refresh saves, so the calendar fills batch by batch.
fn emit_calendar_state(app: &AppHandle, profile: i32) {
    let (completed, is_refreshing) = {
        let guard = runtime().lock().unwrap_or_else(|e| e.into_inner());
        (guard.completed_refreshes, guard.is_refreshing)
    };
    let _ = app.emit(
        EVENT_CALENDAR,
        json!({
            "profile": profile,
            "completedRefreshes": completed,
            "isRefreshing": is_refreshing,
        }),
    );
}

/// `runRefresh`'s `finally` (`CalendarRepository.kt:236-239`): every refresh that started, early
/// returns included, stops refreshing and counts as completed.
fn finish_refresh(app: &AppHandle, profile: i32) {
    {
        let mut guard = runtime().lock().unwrap_or_else(|e| e.into_inner());
        if guard.profile == Some(profile) {
            guard.is_refreshing = false;
        }
        guard.completed_refreshes = guard.completed_refreshes.wrapping_add(1);
    }
    emit_calendar_state(app, profile);
}

async fn run_refresh(app: &AppHandle, api: &Arc<ApiState>, only: Option<Vec<String>>) -> Value {
    let profile = api.profile();
    let _guard = refresh_lock().lock().await;
    if only.as_ref().is_some_and(Vec::is_empty) {
        return state_json(app, api, profile);
    }
    let mut snapshot = {
        let mut guard = runtime().lock().unwrap_or_else(|e| e.into_inner());
        if guard.profile == Some(profile) {
            guard.snapshot.clone()
        } else {
            let snapshot = load_snapshot(api, profile);
            guard.profile = Some(profile);
            guard.snapshot = snapshot.clone();
            snapshot
        }
    };
    let TargetSources {
        followed,
        unfollowed_premieres: premieres,
        ..
    } = calendar_target_sources(app, api, profile, &snapshot);
    let mut targets: Vec<CalendarTarget> = followed.clone();
    for premiere in &premieres {
        if !targets
            .iter()
            .any(|target| target.content_id == premiere.content_id)
        {
            targets.push(premiere.clone());
        }
    }
    let precheck_at = nuvio_core::release_date::now_epoch_ms();
    let due_for = |snapshot: &CalendarSnapshot, targets: &[CalendarTarget], at: i64| -> Vec<CalendarTarget> {
        targets
            .iter()
            .filter(|target| only.as_ref().is_none_or(|only| only.contains(&target.content_id)))
            .filter(|target| {
                let existing = snapshot
                    .series
                    .iter()
                    .find(|series| series.content_id == target.content_id);
                is_calendar_due(
                    existing,
                    snapshot
                        .retries
                        .get(&target.content_id)
                        .map(|retry| retry.retry_at),
                    at,
                )
            })
            .cloned()
            .collect()
    };
    if only.is_some() && due_for(&snapshot, &targets, precheck_at).is_empty() {
        finish_refresh(app, profile);
        return state_json(app, api, profile);
    }
    runtime().lock().unwrap_or_else(|e| e.into_inner()).is_refreshing = true;
    emit_calendar_state(app, profile);
    let accounts = app.state::<crate::auth::Shell>().accounts().ok();
    let account = if let Some(accounts) = &accounts {
        accounts.cloud_database().await.is_some()
            && accounts
                .current_user()
                .await
                .is_some_and(|user| !user.is_anonymous)
    } else {
        false
    };
    if account && let Some(accounts) = &accounts {
        let since = calendar_pull_since(snapshot.cursor);
        match accounts.pull_calendar_series(profile, since.as_deref()).await {
            Ok(rows) => {
                let remote: Vec<nuvio_trackers::calendar::CalendarRemoteSeries> = rows
                    .into_iter()
                    .filter_map(|row| serde_json::from_value(row).ok())
                    .collect();
                snapshot = calendar_snapshot_with_remote(&snapshot, &remote);
                save_snapshot(api, profile, &snapshot);
            }
            Err(error) => {
                crate::auth::sign_out_if_session_invalid(app, &error).await;
                log::warn!("Calendar pull failed: {error}");
            }
        }
    }
    if !scope_matches(app, api, profile) {
        finish_refresh(app, profile);
        return state_json(app, api, profile);
    }
    let TargetSources {
        followed,
        unfollowed_premieres: premieres,
        ..
    } = calendar_target_sources(app, api, profile, &snapshot);
    let mut targets: Vec<CalendarTarget> = followed.clone();
    for premiere in &premieres {
        if !targets
            .iter()
            .any(|target| target.content_id == premiere.content_id)
        {
            targets.push(premiere.clone());
        }
    }
    let started_at = nuvio_core::release_date::now_epoch_ms();
    let due = due_for(&snapshot, &targets, started_at);
    use futures::StreamExt;
    for batch in due.chunks(FETCH_BATCH_SIZE) {
        if !scope_matches(app, api, profile) {
            finish_refresh(app, profile);
            return state_json(app, api, profile);
        }
        let results: Vec<(CalendarTarget, EpisodeScheduleResult)> =
            futures::stream::iter(batch.iter().cloned().map(|target| {
                let api = Arc::clone(api);
                async move {
                    let kind = normalize_series_type(&target.content_type);
                    let result = match crate::api::fetch_meta_uncached(&api, &kind, &target.content_id).await
                    {
                        Ok(meta) => EpisodeScheduleResult::Found(meta_to_episode_schedule(&meta)),
                        Err(_) => EpisodeScheduleResult::Failed,
                    };
                    (target, result)
                }
            }))
            .buffer_unordered(FETCH_CONCURRENCY)
            .collect()
            .await;
        if !scope_matches(app, api, profile) {
            finish_refresh(app, profile);
            return state_json(app, api, profile);
        }
        snapshot =
            calendar_snapshot_with_results(&snapshot, &results, nuvio_core::release_date::now_epoch_ms());
        save_snapshot(api, profile, &snapshot);
        emit_calendar_state(app, profile);
    }
    if account
        && !snapshot.pending.is_empty()
        && let Some(accounts) = &accounts
    {
        let rows: Vec<nuvio_trackers::calendar::CalendarSeries> = snapshot
            .series
            .iter()
            .filter(|series| snapshot.pending.contains(&series.content_id))
            .cloned()
            .collect();
        let mut all_pushed = true;
        for chunk in rows.chunks(nuvio_trackers::calendar::CALENDAR_PUSH_BATCH_SIZE) {
            let payload = encode_calendar_push(chunk);
            if let Err(error) = accounts.push_calendar_series(profile, &payload).await {
                crate::auth::sign_out_if_session_invalid(app, &error).await;
                log::warn!("Calendar push failed: {error}");
                all_pushed = false;
                break;
            }
        }
        if all_pushed && scope_matches(app, api, profile) {
            snapshot.pending.clear();
            save_snapshot(api, profile, &snapshot);
        }
    }
    if !scope_matches(app, api, profile) {
        finish_refresh(app, profile);
        return state_json(app, api, profile);
    }
    let tracked_ids: HashSet<String> = targets.iter().map(|target| target.content_id.clone()).collect();
    snapshot = calendar_snapshot_pruned(&snapshot, &tracked_ids, nuvio_core::release_date::now_epoch_ms());
    save_snapshot(api, profile, &snapshot);
    finish_refresh(app, profile);
    state_json(app, api, profile)
}

/// Whether the release-alert refresh must look at the targets again: after an event, or when the
/// active session or profile changed since the last look.
fn release_alert_needs_check(last: Option<(u64, i32)>, current: (u64, i32), by_event: bool) -> bool {
    by_event || last != Some(current)
}

/// `EpisodeReleaseNotificationsRepository.init` (`:51-60`): while the active profile's episode
/// release alerts are on, `CalendarRepository.refreshOnTargetChanges` runs app-wide, so the
/// calendar (and its cloud copy) is refreshed whenever the target id set changes, 500 ms after
/// the change, with the Calendar screen closed too. Desktop cannot grant the notification
/// permission, so only a value synced from another device turns the alerts on; the scheduling
/// itself is a no-op there and is not ported.
pub(crate) fn start_release_alert_refresh(app: &AppHandle) {
    let wake = Arc::new(tokio::sync::Notify::new());
    for event in TARGET_EVENTS {
        let wake = Arc::clone(&wake);
        app.listen_any(event, move |_| wake.notify_one());
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        // (session, profile, target signature) of the last refresh this loop asked for.
        let mut last: Option<(u64, i32, String)> = None;
        let mut by_event = true;
        loop {
            if by_event {
                tokio::time::sleep(std::time::Duration::from_millis(REFRESH_DEBOUNCE_MS)).await;
            }
            let api = app.state::<crate::auth::Shell>().active();
            match api {
                Some(api) if crate::notifications::alerts_enabled(&api) => {
                    let scope = (api.session_id(), api.profile());
                    let last_scope = last.as_ref().map(|(session, profile, _)| (*session, *profile));
                    if release_alert_needs_check(last_scope, scope, by_event) {
                        let snapshot = ensure_loaded(&api, scope.1);
                        let sources = calendar_target_sources(&app, &api, scope.1, &snapshot);
                        let signature = target_signature(&sources.followed, &sources.unfollowed_premieres);
                        let current = (scope.0, scope.1, signature);
                        if last.as_ref() != Some(&current) {
                            last = Some(current);
                            request_refresh(&app, &api, None);
                        }
                    }
                }
                _ => last = None,
            }
            by_event = tokio::time::timeout(
                std::time::Duration::from_secs(RELEASE_ALERT_RECHECK_SECS),
                wake.notified(),
            )
            .await
            .is_ok();
        }
    });
}

#[tauri::command]
pub async fn calendar_state_get(app: AppHandle, api: ActiveApi) -> Value {
    let shared = api.shared();
    state_json(&app, &shared, api.profile())
}

#[derive(Default)]
struct PendingRequests {
    all: bool,
    ids: HashSet<String>,
    running: bool,
}

fn pending_requests() -> &'static Mutex<PendingRequests> {
    static PENDING: OnceLock<Mutex<PendingRequests>> = OnceLock::new();
    PENDING.get_or_init(|| Mutex::new(PendingRequests::default()))
}

fn enqueue_refresh(only: Option<Vec<String>>) -> bool {
    let mut pending = pending_requests().lock().unwrap_or_else(|e| e.into_inner());
    match only {
        None => pending.all = true,
        Some(ids) => pending.ids.extend(ids),
    }
    if pending.running {
        false
    } else {
        pending.running = true;
        true
    }
}

fn take_pending() -> Option<Option<Vec<String>>> {
    let mut pending = pending_requests().lock().unwrap_or_else(|e| e.into_inner());
    if !pending.all && pending.ids.is_empty() {
        pending.running = false;
        return None;
    }
    let all = pending.all;
    pending.all = false;
    let ids: Vec<String> = pending.ids.drain().collect();
    Some(if all { None } else { Some(ids) })
}

/// One month grid from the core build_month_grid with the locale's first day of week.
#[tauri::command]
pub async fn calendar_month_grid(
    app: AppHandle,
    api: ActiveApi,
    year: i32,
    month: i32,
    first_day_of_week: i32,
) -> Value {
    let shared = api.shared();
    let profile = api.profile();
    let (state, _) = calendar_ui_state(&app, &shared, profile);
    let month_value = nuvio_trackers::calendar::CalendarMonth::new(year, month);
    let cells = nuvio_trackers::calendar::build_month_grid(
        month_value,
        first_day_of_week.clamp(1, 7),
        state.today,
        &state.days_by_date,
    );
    json!({
        "cells": cells.iter().map(|cell| json!({
            "epochDay": cell.epoch_day,
            "dayOfMonth": cell.day_of_month,
            "inMonth": cell.in_month,
            "isToday": cell.is_today,
            "poster": cell.poster,
            "background": cell.background,
            "overflow": cell.overflow,
        })).collect::<Vec<_>>(),
    })
}

#[tauri::command]
pub async fn calendar_refresh(app: AppHandle, api: ActiveApi, only: Option<Vec<String>>) -> Value {
    let shared = api.shared();
    let profile = api.profile();
    request_refresh(&app, &shared, only);
    state_json(&app, &shared, profile)
}

/// `CalendarRepository.refresh()` / `refresh(only)`: queues the request for the single worker.
/// A full refresh always runs, and the worker turns `isRefreshing` on first, so the state the
/// caller gets back already says so (the UI shows the loader, not the empty state).
fn request_refresh(app: &AppHandle, api: &Arc<ApiState>, only: Option<Vec<String>>) {
    let all = only.is_none();
    // Set before the worker can start: a worker that finished first would otherwise leave the
    // flag on until the next refresh (review note, 2026-12-18).
    if all {
        runtime().lock().unwrap_or_else(|e| e.into_inner()).is_refreshing = true;
    }
    if enqueue_refresh(only) {
        let worker_app = app.clone();
        let worker_api = Arc::clone(api);
        tauri::async_runtime::spawn(async move {
            while let Some(only) = take_pending() {
                run_refresh(&worker_app, &worker_api, only).await;
            }
        });
    }
}

#[tauri::command]
pub fn calendar_view_mode_get(api: ActiveApi) -> String {
    view_mode(&api).as_str().to_string()
}

#[tauri::command]
pub fn calendar_view_mode_set(api: ActiveApi, mode: String) -> String {
    let parsed = CalendarViewMode::parse(&mode);
    let _ = set_view_mode(&api, parsed);
    parsed.as_str().to_string()
}

#[tauri::command]
pub fn calendar_view_mode_toggle(api: ActiveApi) -> String {
    let next = if view_mode(&api) == CalendarViewMode::Month {
        CalendarViewMode::Agenda
    } else {
        CalendarViewMode::Month
    };
    let _ = set_view_mode(&api, next);
    next.as_str().to_string()
}

#[tauri::command]
pub async fn calendar_expire_all(api: ActiveApi) -> Value {
    expire_all(&api).await
}

/// `CalendarRepository.expireAll` for callers inside the shell.
pub(crate) async fn expire_all(api: &ActiveApi) -> Value {
    let profile = api.profile();
    let mut snapshot = ensure_loaded(api, profile);
    for series in &mut snapshot.series {
        series.next_refresh_at = 0;
    }
    snapshot.retries.clear();
    save_snapshot(api, profile, &snapshot);
    json!({ "series": snapshot.series.len() })
}

/// Premieres for the active profile: the target list plus each cached series when a premiere
/// check is due.
#[tauri::command]
pub async fn calendar_premieres_get(app: AppHandle, api: ActiveApi) -> Value {
    let shared = api.shared();
    let profile = api.profile();
    let snapshot = ensure_loaded(&shared, profile);
    let now = nuvio_core::release_date::now_epoch_ms();
    let premieres = calendar_target_sources(&app, &shared, profile, &snapshot).premiere_candidates;
    let by_id: HashMap<&str, &nuvio_trackers::calendar::CalendarSeries> = snapshot
        .series
        .iter()
        .map(|series| (series.content_id.as_str(), series))
        .collect();
    let refresh_ids: Vec<String> = premieres
        .iter()
        .filter(|target| {
            let existing = by_id.get(target.content_id.as_str()).copied();
            needs_premiere_check(existing, now)
                && is_calendar_due(
                    existing,
                    snapshot
                        .retries
                        .get(&target.content_id)
                        .map(|retry| retry.retry_at),
                    now,
                )
        })
        .map(|target| target.content_id.clone())
        .collect();
    json!({
        "premieres": premieres.iter().map(|target| json!({
            "contentId": target.content_id,
            "contentType": target.content_type,
            "name": target.name,
            "poster": target.poster,
            "background": target.background,
            "logo": target.logo,
        })).collect::<Vec<_>>(),
        "refreshIds": refresh_ids,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use nuvio_core::library::LibraryItem;
    use nuvio_trackers::calendar::{CalendarEpisode, CalendarSeries};
    use std::collections::BTreeSet;

    fn section<'a>(source: &'a str, start: &str, end: &str) -> &'a str {
        let from = source.find(start).unwrap_or_else(|| panic!("{start} not found"));
        let rest = &source[from + start.len()..];
        let to = rest.find(end).unwrap_or(rest.len());
        &source[from..from + start.len() + to]
    }

    // CNT-03 (2026-12-18 audit): the refresh pushes `isRefreshing` and every saved batch, and
    // each return after it started runs the `finally` (stop + count as completed + push).
    #[test]
    fn refresh_pushes_its_state_batch_by_batch() {
        let source = include_str!("calendar.rs");
        let refresh = section(source, "async fn run_refresh(", "\n}\n");
        let started = refresh.find("is_refreshing = true;").expect("refresh starts");
        assert!(
            refresh[started..].starts_with("is_refreshing = true;\n    emit_calendar_state(app, profile);")
        );
        let batch = section(refresh, "for batch in due.chunks", "\n    }\n");
        assert!(
            batch.contains(
                "save_snapshot(api, profile, &snapshot);\n        emit_calendar_state(app, profile);"
            )
        );
        let returns = refresh.matches("return state_json(app, api, profile);").count();
        // The empty `only` set returns before the refresh starts, as upstream's `continue`.
        assert_eq!(refresh.matches("finish_refresh(app, profile);").count(), returns);
        assert!(
            refresh
                .trim_end()
                .ends_with("finish_refresh(app, profile);\n    state_json(app, api, profile)")
        );
        let request = section(source, "fn request_refresh(", "\n}\n");
        let flag = request.find("is_refreshing = true;").expect("refresh flag");
        let worker = request.find("enqueue_refresh(only)").expect("worker");
        assert!(flag < worker, "isRefreshing is on before the worker can finish");
    }

    // CNT-04 (2026-12-18 audit): the release-alert refresh looks at the targets after each event
    // and when the session or profile changes, and refreshes only when the id set changed.
    #[test]
    fn release_alert_refresh_follows_target_changes() {
        assert!(release_alert_needs_check(None, (1, 1), false));
        assert!(release_alert_needs_check(Some((1, 1)), (1, 1), true));
        assert!(!release_alert_needs_check(Some((1, 1)), (1, 1), false));
        assert!(release_alert_needs_check(Some((1, 1)), (1, 2), false));
        assert!(release_alert_needs_check(Some((1, 1)), (2, 1), false));
        let target = |id: &str| CalendarTarget {
            content_id: id.into(),
            content_type: "series".into(),
            name: id.into(),
            poster: None,
            background: None,
            logo: None,
        };
        assert_eq!(
            target_signature(&[target("b"), target("a")], &[target("a"), target("c")]),
            "a\nb\nc"
        );
        let source = include_str!("calendar.rs");
        let watcher = section(source, "pub(crate) fn start_release_alert_refresh(", "\n}\n");
        assert!(watcher.contains("crate::notifications::alerts_enabled(&api)"));
        assert!(watcher.contains("request_refresh(&app, &api, None)"));
    }

    // CNT-01 (2026-12-18 audit): a library series with no progress is both a followed target and
    // a premiere candidate. Home's premieres (`CalendarRepository.premieres`) must still carry it;
    // only the fetch target list drops the followed ones.
    #[test]
    fn followed_library_series_still_reach_home_premieres() {
        let now = nuvio_core::release_date::now_epoch_ms();
        let library = vec![LibraryItem {
            id: "tt-new-show".into(),
            kind: "series".into(),
            name: "New show".into(),
            release_info: Some(current_year().to_string()),
            list_keys: BTreeSet::new(),
            saved_at_epoch_ms: now - 1_000,
            ..Default::default()
        }];
        let siblings: HashMap<String, HashSet<String>> = HashMap::new();
        let followed = calendar_targets(
            &library,
            &[],
            now,
            |_| false,
            &[],
            &siblings,
            &HashSet::new(),
            nuvio_trackers::calendar::CALENDAR_MAX_TARGETS,
        );
        let candidates = calendar_premiere_candidates(
            &library,
            &HashSet::new(),
            &HashSet::new(),
            &HashSet::new(),
            &siblings,
            |_| false,
            current_year(),
            nuvio_trackers::calendar::CALENDAR_MAX_PREMIERE_CANDIDATES,
        );
        let followed_ids: HashSet<String> = followed
            .iter()
            .flat_map(|target| valid_sibling_ids(&siblings, &target.content_id))
            .collect();
        assert_eq!(followed.len(), 1);
        assert!(unfollowed_premieres(&candidates, &followed_ids, &siblings).is_empty());

        let snapshot = CalendarSnapshot {
            series: vec![CalendarSeries {
                content_id: "tt-new-show".into(),
                content_type: "series".into(),
                name: "New show".into(),
                episodes: vec![CalendarEpisode {
                    video_id: "tt-new-show:1:1".into(),
                    season: 1,
                    episode: 1,
                    title: None,
                    released: "2099-01-01".into(),
                    thumbnail: None,
                }],
                ..Default::default()
            }],
            ..Default::default()
        };
        let premieres = premiere_series_from(&snapshot, &candidates);
        assert_eq!(premieres.len(), 1);
        assert_eq!(premieres[0].content_id, "tt-new-show");
    }
}
