//! MDBList as a tracking provider (`MdbListTrackingProgressProvider.kt`,
//! `MdbListWatchedSyncAdapter.kt`, `MdbListTrackingWrites.kt`, `MdbListScrobbleService.kt`,
//! `MdbListHistoryService.kt`, `MdbListEpisodeMappingService.kt` and `MdbListRemapCache.kt` at
//! `upstream/Dev` @ `3bc13a527`).

use crate::api::ApiState;
use crate::auth::Shell;
use crate::mdblist::{Bound, MdbListTracker};
use futures::StreamExt;
use nuvio_trackers::WatchProgressEntry;
use nuvio_trackers::mdblist::projection::{
    MdbListEpisodeMapping, MdbListProgressProjection, TRACKING_PROVIDER_ID,
};
use nuvio_trackers::mdblist::services::{self, MdbListWriteError};
use nuvio_trackers::mdblist::sync::MdbListSyncBucket;
use nuvio_trackers::mdblist::writes::mutation_target;
use nuvio_trackers::mdblist::{MdbListAuthScope, MdbListError, sync::instant_string};
use nuvio_trackers::progress::build_playback_video_id;
use nuvio_trackers::tracking::{TrackingProviderId, WatchProgressSource, effective_watch_progress_source};
use nuvio_trackers::tracking_media::{
    TrackingHistoryItem, TrackingMediaKind, TrackingMediaReference, TrackingMutationResult,
    TrackingRefreshIntent, TrackingScrobbleAction, TrackingScrobbleEvent, build_tracking_media_reference,
    parse_tracking_external_ids,
};
use nuvio_trackers::trakt_episode_mapping::EpisodeMappingEntry;
use nuvio_trackers::watched::WatchedItem;
use serde::Deserialize;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use tauri::{AppHandle, Manager};

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

type Mappings = Arc<HashMap<String, Arc<MdbListEpisodeMapping>>>;

/// `MdbListRemapCache`: the last value built from the same projection and mappings.
struct RemapCache<T> {
    last: Mutex<Option<(Arc<MdbListProgressProjection>, Mappings, T)>>,
}

impl<T> Default for RemapCache<T> {
    fn default() -> Self {
        Self {
            last: Mutex::new(None),
        }
    }
}

impl<T: Clone> RemapCache<T> {
    fn get(
        &self,
        projection: &Arc<MdbListProgressProjection>,
        mappings: &Mappings,
        build: impl FnOnce() -> T,
    ) -> T {
        let mut last = lock(&self.last);
        if let Some((cached_projection, cached_mappings, value)) = last.as_ref()
            && Arc::ptr_eq(cached_projection, projection)
            && Arc::ptr_eq(cached_mappings, mappings)
        {
            return value.clone();
        }
        let value = build();
        *last = Some((Arc::clone(projection), Arc::clone(mappings), value.clone()));
        value
    }
}

/// The MDBList provider state of the process.
#[derive(Default)]
pub struct MdbListTracking {
    resolved: Mutex<HashMap<String, Arc<MdbListEpisodeMapping>>>,
    remapped: Mutex<Mappings>,
    prefetched: Mutex<HashSet<String>>,
    in_flight: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    snapshot_entries: RemapCache<Vec<WatchProgressEntry>>,
    watched_items: RemapCache<Vec<WatchedItem>>,
    scrobbles: services::MdbListScrobbleGate,
}

impl MdbListTracking {
    pub(crate) fn memory_stats(&self) -> Vec<(&'static str, usize, usize)> {
        let mut stats = Vec::new();
        let resolved = lock(&self.resolved);
        let mut entries = 0usize;
        let mut bytes = 0usize;
        for (key, mapping) in resolved.iter() {
            let (mapping_entries, mapping_bytes) = mapping.memory_stats();
            entries += mapping_entries;
            bytes += key.len() + mapping_bytes + 48;
        }
        stats.push(("mdblist.tracking.resolved", entries, bytes));
        let remapped = lock(&self.remapped);
        let mut resolved_entries = 0usize;
        let mut resolved_bytes = 0usize;
        for (key, mapping) in remapped.iter() {
            let (mapping_entries, mapping_bytes) = mapping.memory_stats();
            resolved_entries += mapping_entries;
            resolved_bytes += key.len() + mapping_bytes + 48;
        }
        stats.push(("mdblist.tracking.remapped", resolved_entries, resolved_bytes));
        let prefetched = lock(&self.prefetched);
        stats.push((
            "mdblist.tracking.prefetched",
            prefetched.len(),
            prefetched.iter().map(|key| key.len() + 24).sum(),
        ));
        let in_flight = lock(&self.in_flight);
        stats.push((
            "mdblist.tracking.in_flight",
            in_flight.len(),
            in_flight.len() * 64,
        ));
        if let Some((_, _, value)) = lock(&self.snapshot_entries.last).as_ref() {
            stats.push((
                "mdblist.tracking.snapshot_entries",
                value.len(),
                serde_json::to_vec(value).map(|bytes| bytes.len()).unwrap_or(0),
            ));
        }
        if let Some((_, _, value)) = lock(&self.watched_items.last).as_ref() {
            stats.push((
                "mdblist.tracking.watched_items",
                value.len(),
                serde_json::to_vec(value).map(|bytes| bytes.len()).unwrap_or(0),
            ));
        }
        stats
    }
}

/// `TrackingProgressSnapshot`.
pub(crate) struct ProgressSnapshot {
    pub entries: Vec<WatchProgressEntry>,
    pub hidden: HashSet<String>,
    pub has_loaded_remote_progress: bool,
}

/// MDBList is the effective watch progress source (selected and connected).
pub(crate) fn is_active(api: &ApiState) -> bool {
    let settings = crate::tracking::load_settings(api);
    effective_watch_progress_source(settings.watch_progress_source, |provider| {
        provider == TrackingProviderId::MdbList && crate::mdblist::is_connected(api)
    }) == WatchProgressSource::MdbList
}

fn bound(app: &AppHandle, api: &Arc<ApiState>) -> Bound {
    app.state::<MdbListTracker>().bound(app, api)
}

fn tracking(app: &AppHandle) -> tauri::State<'_, MdbListTracking> {
    app.state::<MdbListTracking>()
}

/// `TraktEpisodeMappingService`-style addon episode remap (`inAddonNumbering`).
fn in_addon_numbering(entry: &WatchProgressEntry, mapping: &MdbListEpisodeMapping) -> WatchProgressEntry {
    if !mapping.remaps() {
        return entry.clone();
    }
    let (Some(season), Some(episode)) = (entry.season_number, entry.episode_number) else {
        return entry.clone();
    };
    let Some(addon) = mapping.to_addon(season, episode) else {
        return entry.clone();
    };
    let mut mapped = entry.clone();
    mapped.season_number = Some(addon.season);
    mapped.episode_number = Some(addon.episode);
    mapped.video_id = build_playback_video_id(
        &entry.parent_meta_id,
        Some(addon.season),
        Some(addon.episode),
        Some(&entry.video_id),
    );
    mapped.episode_title = addon.title.clone().or_else(|| entry.episode_title.clone());
    mapped
}

impl MdbListTracking {
    fn remapped(&self) -> Mappings {
        Arc::clone(&lock(&self.remapped))
    }

    /// `cached`.
    fn cached(&self, content_id: &str) -> Option<Arc<MdbListEpisodeMapping>> {
        lock(&self.resolved).get(content_id.trim()).cloned()
    }

    /// `clear` (profile change: profiles can use different addons).
    pub fn clear(&self) {
        lock(&self.resolved).clear();
        *lock(&self.remapped) = Arc::default();
        lock(&self.prefetched).clear();
    }

    /// `remember`: the mapping under every id MDBList knows the show by.
    fn remember(
        &self,
        content_id: &str,
        mapping: Arc<MdbListEpisodeMapping>,
        projection: &MdbListProgressProjection,
    ) -> (Arc<MdbListEpisodeMapping>, bool) {
        let mut ids: Vec<String> = projection
            .show_id_siblings
            .get(content_id)
            .map(|siblings| siblings.iter().cloned().collect())
            .unwrap_or_default();
        ids.push(content_id.to_string());
        let mut resolved = lock(&self.resolved);
        if ids
            .iter()
            .all(|id| resolved.get(id).is_some_and(|known| Arc::ptr_eq(known, &mapping)))
        {
            return (mapping, false);
        }
        for id in &ids {
            resolved.insert(id.clone(), Arc::clone(&mapping));
        }
        let mut changed = false;
        if mapping.remaps() {
            let mut remapped = lock(&self.remapped);
            let mut next = (**remapped).clone();
            for id in &ids {
                next.insert(id.clone(), Arc::clone(&mapping));
            }
            *remapped = Arc::new(next);
            changed = true;
        }
        (mapping, changed)
    }
}

/// `MdbListEpisodeMappingService.resolve`.
async fn resolve_mapping(
    app: &AppHandle,
    api: &Arc<ApiState>,
    content_id: &str,
    projection: &MdbListProgressProjection,
) -> Option<Arc<MdbListEpisodeMapping>> {
    let key = content_id.trim();
    if key.is_empty() {
        return None;
    }
    let state = tracking(app);
    if let Some(mapping) = state.cached(key) {
        return Some(remember_and_notify(app, api, key, mapping, projection));
    }
    let gate = Arc::clone(lock(&state.in_flight).entry(key.to_string()).or_default());
    let _guard = gate.lock().await;
    if let Some(mapping) = state.cached(key) {
        return Some(remember_and_notify(app, api, key, mapping, projection));
    }
    let loaded = load_mapping(app, api, key, projection.tmdb_show_id(key)).await;
    lock(&state.in_flight).remove(key);
    loaded.map(|mapping| remember_and_notify(app, api, key, Arc::new(mapping), projection))
}

fn remember_and_notify(
    app: &AppHandle,
    api: &Arc<ApiState>,
    key: &str,
    mapping: Arc<MdbListEpisodeMapping>,
    projection: &MdbListProgressProjection,
) -> Arc<MdbListEpisodeMapping> {
    let (mapping, changed) = tracking(app).remember(key, mapping, projection);
    if changed {
        // `changes` includes `episodeMappings.remapped`.
        notify_changed(app, api);
    }
    mapping
}

/// `prefetch`: resolves in the background the shows not tried yet.
fn prefetch(
    app: &AppHandle,
    api: &Arc<ApiState>,
    content_ids: Vec<String>,
    projection: Arc<MdbListProgressProjection>,
) {
    let state = tracking(app);
    let pending: Vec<String> = {
        let resolved = lock(&state.resolved);
        let mut prefetched = lock(&state.prefetched);
        let mut pending = Vec::new();
        for id in content_ids {
            if !resolved.contains_key(&id) && prefetched.insert(id.clone()) {
                pending.push(id);
            }
        }
        pending
    };
    if pending.is_empty() {
        return;
    }
    let app = app.clone();
    let api = Arc::clone(api);
    tauri::async_runtime::spawn(async move {
        for id in pending {
            resolve_mapping(&app, &api, &id, &projection).await;
        }
    });
}

#[derive(Deserialize)]
struct TmdbFindDto {
    #[serde(default)]
    tv_results: Vec<TmdbIdDto>,
}

#[derive(Deserialize)]
struct TmdbIdDto {
    id: i64,
}

#[derive(Deserialize)]
struct TmdbShowDto {
    #[serde(default)]
    seasons: Vec<TmdbSeasonSummaryDto>,
}

#[derive(Deserialize)]
struct TmdbSeasonSummaryDto {
    season_number: Option<i32>,
    episode_count: Option<i32>,
}

#[derive(Deserialize)]
struct TmdbSeasonDto {
    #[serde(default)]
    episodes: Vec<TmdbEpisodeDto>,
}

#[derive(Deserialize)]
struct TmdbEpisodeDto {
    name: Option<String>,
    episode_number: Option<i32>,
}

/// `TMDB_SEASON_REQUEST_CONCURRENCY`.
const TMDB_SEASON_REQUEST_CONCURRENCY: usize = 4;
const TMDB_LANGUAGE: &str = "en-US";

/// `load`: the addon's and TMDB's episode lists; the same seasons keep their numbers.
async fn load_mapping(
    app: &AppHandle,
    api: &Arc<ApiState>,
    content_id: &str,
    tmdb_show_id: Option<i64>,
) -> Option<MdbListEpisodeMapping> {
    let addon = app
        .state::<crate::trakt_episode_mapping::TraktEpisodeMapping>()
        .addon_episodes(api, content_id, "series")
        .await;
    if addon.is_empty() {
        return None;
    }
    let api_key = crate::tmdb::load(api)
        .effective_api_key(crate::tmdb::bundled_api_key())
        .to_owned();
    if api_key.trim().is_empty() {
        return None;
    }
    let tmdb = api.tmdb.ids();
    let tmdb_id = match tmdb_show_id {
        Some(id) => id,
        None => tmdb_show_id_for(tmdb, &api_key, content_id).await?,
    };
    let show: TmdbShowDto = tmdb
        .fetch(&format!("tv/{tmdb_id}"), &api_key, &[("language", TMDB_LANGUAGE)])
        .await?;
    let seasons: HashMap<i32, i32> = show
        .seasons
        .into_iter()
        .filter_map(|season| {
            let number = season.season_number.filter(|number| *number > 0)?;
            let count = season.episode_count.filter(|count| *count > 0)?;
            Some((number, count))
        })
        .collect();
    if seasons.is_empty() {
        return None;
    }
    let addon_seasons: HashSet<i32> = addon.iter().map(|entry| entry.season).collect();
    if seasons.keys().copied().collect::<HashSet<_>>() == addon_seasons {
        return Some(MdbListEpisodeMapping::unchanged());
    }
    let mut numbers: Vec<i32> = seasons.keys().copied().collect();
    numbers.sort_unstable();
    let api_key = api_key.as_str();
    let batches: Vec<Vec<EpisodeMappingEntry>> = futures::stream::iter(numbers)
        .map(|season| async move {
            tmdb.fetch::<TmdbSeasonDto>(
                &format!("tv/{tmdb_id}/season/{season}"),
                api_key,
                &[("language", TMDB_LANGUAGE)],
            )
            .await
            .map(|dto| {
                dto.episodes
                    .into_iter()
                    .filter_map(|episode| {
                        let number = episode.episode_number.filter(|number| *number > 0)?;
                        Some(EpisodeMappingEntry {
                            season,
                            episode: number,
                            title: episode.name,
                            video_id: None,
                            aired_at_ms: None,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default()
        })
        .buffered(TMDB_SEASON_REQUEST_CONCURRENCY)
        .collect()
        .await;
    let tmdb_episodes: Vec<EpisodeMappingEntry> = batches.into_iter().flatten().collect();
    if tmdb_episodes.is_empty() {
        return None;
    }
    Some(MdbListEpisodeMapping::between(&addon, &tmdb_episodes))
}

/// `TmdbMdbListEpisodes.showId`.
async fn tmdb_show_id_for(
    tmdb: &nuvio_metadata::tmdb::TmdbService,
    api_key: &str,
    content_id: &str,
) -> Option<i64> {
    let ids = parse_tracking_external_ids(Some(content_id));
    if let Some(tmdb_id) = ids.tmdb.filter(|id| *id > 0) {
        return Some(tmdb_id);
    }
    if let Some(imdb) = &ids.imdb {
        return tmdb
            .ensure_tmdb_id(api_key, imdb, "tv", None)
            .await
            .and_then(|id| id.parse().ok());
    }
    if let Some(tvdb) = &ids.tvdb {
        let found: TmdbFindDto = tmdb
            .fetch(
                &format!("find/{tvdb}"),
                api_key,
                &[("external_source", "tvdb_id")],
            )
            .await?;
        return found.tv_results.first().map(|result| result.id);
    }
    None
}

/// `toMdbListNumbering`: an episode in the addon's numbering moved to TMDB's.
async fn to_mdblist_numbering(
    app: &AppHandle,
    api: &Arc<ApiState>,
    reference: TrackingMediaReference,
    projection: &MdbListProgressProjection,
) -> TrackingMediaReference {
    if reference.kind == TrackingMediaKind::Movie {
        return reference;
    }
    let (Some(episode), Some(catalog)) = (reference.episode.as_ref(), reference.catalog.as_ref()) else {
        return reference;
    };
    let Some(season) = episode.season else {
        return reference;
    };
    let Some(mapping) = resolve_mapping(app, api, &catalog.content_id, projection).await else {
        return reference;
    };
    let Some(tmdb) = mapping.to_tmdb(season, episode.number, catalog.video_id.as_deref()) else {
        return reference;
    };
    if tmdb.season == season && tmdb.episode == episode.number {
        return reference;
    }
    let mut moved = reference.clone();
    if let Some(episode) = moved.episode.as_mut() {
        episode.season = Some(tmdb.season);
        episode.number = tmdb.episode;
    }
    moved
}

/// The provider's `changes`: the views that read it update.
pub(crate) fn notify_changed(app: &AppHandle, api: &Arc<ApiState>) {
    let _ = tauri::Emitter::emit(app, crate::tracking_ratings::EVENT_TRACKING_RATINGS, ());
    if is_active(api) {
        crate::watch_progress::on_provider_changed(app, api);
        crate::watched::notify(app, api.profile());
        crate::watched::spawn_extra_keys_check(app);
    }
}

/// Calendar target inputs: show-id siblings and dropped ("hidden") content ids from the
/// active projection.
pub(crate) fn calendar_tracking_inputs(
    app: &AppHandle,
    api: &Arc<ApiState>,
) -> (HashMap<String, HashSet<String>>, HashSet<String>) {
    let bound = bound(app, api);
    let projection = bound.sync.current_projection();
    let siblings = projection
        .show_id_siblings
        .iter()
        .map(|(id, values)| (id.clone(), values.iter().cloned().collect()))
        .collect();
    let hidden = projection.hidden_content_ids.iter().cloned().collect();
    (siblings, hidden)
}

// ---- `MdbListTrackingProgressProvider` ----

/// `snapshot`: episodes of shows with a known mapping come in the addon's numbering; in-progress
/// episodes of other shows have their mapping loaded in the background.
pub(crate) fn snapshot(app: &AppHandle, api: &Arc<ApiState>) -> ProgressSnapshot {
    let bound = bound(app, api);
    let projection = bound.sync.current_projection();
    let state = bound.sync.state();
    let current = Some(state).filter(|state| state.scope.is_some_and(|scope| bound.store.is_current(scope)));
    prefetch(
        app,
        api,
        projection
            .progress
            .iter()
            .filter(|entry| entry.season_number.is_some())
            .map(|entry| entry.parent_meta_id.clone())
            .collect(),
        Arc::clone(&projection),
    );
    let state_tracking = tracking(app);
    let mappings = state_tracking.remapped();
    let entries = state_tracking.snapshot_entries.get(&projection, &mappings, || {
        projection
            .progress
            .iter()
            .chain(projection.next_up_seeds.iter())
            .map(|entry| match mappings.get(&entry.parent_meta_id) {
                Some(mapping) => in_addon_numbering(entry, mapping),
                None => entry.clone(),
            })
            .collect()
    });
    ProgressSnapshot {
        entries,
        hidden: projection.hidden_content_ids.iter().cloned().collect(),
        has_loaded_remote_progress: current.as_ref().is_some_and(|state| state.has_loaded()),
    }
}

/// `refresh(force)`.
pub(crate) async fn refresh(app: &AppHandle, api: &Arc<ApiState>, force: bool) {
    let bound = bound(app, api);
    let intent = if force {
        TrackingRefreshIntent::UserInitiated
    } else {
        TrackingRefreshIntent::Automatic
    };
    if let Err(error) = bound.sync.refresh(intent).await
        && !error.is_cancelled()
    {
        log::warn!("MDBList progress refresh failed: {error}");
    }
}

pub(crate) fn spawn_refresh(app: &AppHandle, force: bool) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let Some(api) = app.state::<Shell>().active() else {
            return;
        };
        if is_active(&api) {
            refresh(&app, &api, force).await;
        }
    });
}

/// `prepareNextUpProgressEntries` for one seed: an entry of a show whose mapping was not known
/// moves to the addon's numbering.
pub(crate) async fn prepare_next_up_seed(
    app: &AppHandle,
    api: &Arc<ApiState>,
    seed: &nuvio_trackers::next_up::Seed,
    entries: &[WatchProgressEntry],
) -> nuvio_trackers::next_up::Seed {
    if tracking(app).cached(&seed.id).is_some() {
        return seed.clone();
    }
    let projection = bound(app, api).sync.current_projection();
    let Some(mapping) = resolve_mapping(app, api, &seed.id, &projection).await else {
        return seed.clone();
    };
    let entry = entries.iter().find(|entry| {
        entry.parent_meta_id == seed.id
            && entry.season_number == Some(seed.season)
            && entry.episode_number == Some(seed.episode)
            && entry.tracking_provider_id.as_deref() == Some(TRACKING_PROVIDER_ID)
    });
    let mut prepared = seed.clone();
    if let Some(entry) = entry {
        let mapped = in_addon_numbering(entry, &mapping);
        if let (Some(season), Some(episode)) = (mapped.season_number, mapped.episode_number) {
            prepared.season = season;
            prepared.episode = episode;
        }
    }
    prepared
}

/// `removeProgress`: clears the playback sessions of `entries` on MDBList.
pub(crate) async fn remove_progress(app: &AppHandle, api: &Arc<ApiState>, entries: &[WatchProgressEntry]) {
    let bound = bound(app, api);
    let Ok(scope) = bound.sync.current_scope() else {
        return;
    };
    let mut seen = HashSet::new();
    for entry in entries {
        if !seen.insert((
            entry.parent_meta_id.clone(),
            entry.season_number,
            entry.episode_number,
        )) {
            continue;
        }
        let tmdb = match (entry.season_number, entry.episode_number) {
            (Some(season), Some(episode)) => tracking(app)
                .cached(&entry.parent_meta_id)
                .filter(|mapping| mapping.remaps())
                .and_then(|mapping| mapping.to_tmdb(season, episode, Some(&entry.video_id)).cloned()),
            _ => None,
        };
        let season = tmdb.as_ref().map(|tmdb| tmdb.season).or(entry.season_number);
        let episode = tmdb.as_ref().map(|tmdb| tmdb.episode).or(entry.episode_number);
        let cleared =
            services::clear_playback(&bound.sync, scope, &entry.parent_meta_id, season, episode).await;
        if let Err(error) = refresh_failed_write(app, &bound, cleared)
            && !error.is_cancelled()
        {
            log::warn!("MDBList progress not removed: {error}");
        }
    }
}

/// `normalizeParentContentId`.
pub(crate) fn normalize_parent_content_id(
    app: &AppHandle,
    api: &Arc<ApiState>,
    parent_content_id: &str,
) -> String {
    bound(app, api)
        .sync
        .current_projection()
        .canonical_content_id(parent_content_id)
        .unwrap_or_else(|| parent_content_id.to_string())
}

/// `isHiddenFromProgress`.
pub(crate) fn is_hidden_from_progress(app: &AppHandle, api: &Arc<ApiState>, content_id: &str) -> bool {
    bound(app, api)
        .sync
        .current_projection()
        .is_hidden(content_id, None)
}

/// `refreshEpisodeProgress`: the details screen needs the mapping whenever MDBList has any of the
/// show's episodes.
pub(crate) fn spawn_episode_progress_refresh(app: &AppHandle, content_id: String) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let Some(api) = app.state::<Shell>().active() else {
            return;
        };
        let bound = bound(&app, &api);
        if let Err(error) = bound.sync.refresh(TrackingRefreshIntent::Automatic).await
            && !error.is_cancelled()
        {
            log::warn!("MDBList refresh failed: {error}");
        }
        let projection = bound.sync.current_projection();
        if projection.show_id_siblings.contains_key(&content_id) {
            resolve_mapping(&app, &api, &content_id, &projection).await;
        }
    });
}

// ---- `MdbListScrobbleService` and `MdbListHistoryService` ----

/// `MdbListSyncRepository.write` with the `refreshAsync(INVALIDATED)` of a failed write.
async fn write<T, F, Fut>(
    app: &AppHandle,
    bound: &Bound,
    scope: MdbListAuthScope,
    buckets: &[MdbListSyncBucket],
    block: F,
) -> Result<T, MdbListError>
where
    F: FnOnce(Arc<nuvio_trackers::mdblist::sync::MdbListSyncSnapshot>) -> Fut,
    Fut: std::future::Future<
            Output = Result<(nuvio_trackers::mdblist::sync::MdbListSyncSnapshot, T), MdbListError>,
        >,
{
    let buckets: BTreeSet<MdbListSyncBucket> = buckets.iter().copied().collect();
    refresh_failed_write(app, bound, bound.sync.write(scope, &buckets, block).await)
}

/// The `refreshAsync(INVALIDATED)` of a failed write.
fn refresh_failed_write<T>(
    app: &AppHandle,
    bound: &Bound,
    result: Result<T, MdbListWriteError>,
) -> Result<T, MdbListError> {
    result.map_err(|(error, refresh)| {
        if refresh {
            spawn_sync_refresh(app, bound, TrackingRefreshIntent::Invalidated);
        }
        error
    })
}

fn spawn_sync_refresh(app: &AppHandle, bound: &Bound, intent: TrackingRefreshIntent) {
    let sync = Arc::clone(&bound.sync);
    let _ = app;
    tauri::async_runtime::spawn(async move {
        let _ = sync.refresh(intent).await;
    });
}

/// `MdbListHistoryService.add` / `remove`, with the refresh of the buckets it left stale.
async fn change_history(
    app: &AppHandle,
    bound: &Bound,
    scope: MdbListAuthScope,
    items: Vec<TrackingHistoryItem>,
    remove: bool,
) -> Result<TrackingMutationResult, MdbListError> {
    let result = refresh_failed_write(
        app,
        bound,
        services::change_history(
            &bound.sync,
            scope,
            items,
            remove,
            &nuvio_core::release_date::now_epoch_ms,
        )
        .await,
    )?;
    if bound
        .sync
        .current_snapshot()
        .is_some_and(|snapshot| !snapshot.invalidated_buckets.is_empty())
    {
        spawn_sync_refresh(app, bound, TrackingRefreshIntent::Invalidated);
    }
    Ok(result)
}

// ---- `MdbListTrackingWrites` ----

fn writes_scope(bound: &Bound, profile: i32) -> Result<MdbListAuthScope, MdbListError> {
    let scope = bound.sync.current_scope()?;
    if scope.profile_id != profile {
        return Err(MdbListError::Cancelled);
    }
    Ok(scope)
}

/// `MdbListTrackingWrites.scrobble`: the profile's watched threshold (or the credits marker) decides
/// what a stop is, and the episode goes in MDBList's (TMDB) numbering.
pub(crate) async fn scrobble(
    app: &AppHandle,
    api: &Arc<ApiState>,
    action: TrackingScrobbleAction,
    event: &TrackingScrobbleEvent,
) -> Result<(), MdbListError> {
    let user_threshold = crate::tracking::load_settings(api).mdblist_watched_threshold_percent;
    let Some(threshold) = tracking(app).scrobbles.threshold(action, event, user_threshold) else {
        return Ok(());
    };
    let bound = bound(app, api);
    let scope = writes_scope(&bound, api.profile())?;
    let projection = bound.sync.current_projection();
    let media = to_mdblist_numbering(app, api, event.media.clone(), &projection).await;
    let sent = TrackingScrobbleEvent {
        media,
        ..event.clone()
    };
    refresh_failed_write(
        app,
        &bound,
        services::scrobble(
            &bound.sync,
            scope,
            action,
            &sent,
            threshold,
            env!("CARGO_PKG_VERSION"),
            nuvio_core::release_date::now_epoch_ms(),
        )
        .await,
    )?;
    tracking(app).scrobbles.sent(action, event, threshold);
    Ok(())
}

/// `MdbListTrackingProgressProvider.completionThresholdPercent`.
pub(crate) fn completion_threshold(api: &ApiState, content_end_percent: Option<f64>) -> f64 {
    f64::from(nuvio_trackers::completion::completion_threshold_percent(
        crate::tracking::load_settings(api).mdblist_watched_threshold_percent,
        content_end_percent,
    ))
}

fn watched_reference(item: &WatchedItem) -> TrackingMediaReference {
    build_tracking_media_reference(
        &item.kind,
        &item.id,
        item.video_id.as_deref(),
        Some(&item.name),
        item.release_info.as_deref(),
        item.season,
        item.episode,
        None,
    )
}

// ---- `MdbListWatchedSyncAdapter` ----

/// The watched items and extra keys of the MDBList projection.
pub(crate) struct WatchedProjection {
    pub items: Vec<WatchedItem>,
    pub extra_watched_keys: BTreeSet<String>,
}

fn watched_keys_for(projection: &MdbListProgressProjection, mappings: &Mappings) -> BTreeSet<String> {
    if mappings.is_empty() {
        projection.watched_keys.iter().cloned().collect()
    } else {
        projection
            .watched_keys_with(&|id| mappings.get(id).map(|mapping| mapping.as_ref()))
            .into_iter()
            .collect()
    }
}

/// `MdbListWatchedSyncAdapter.observeExtraWatchedKeys`: the current extra keys without a
/// network refresh (sync state + episode mappings).
pub(crate) fn current_extra_watched_keys(app: &AppHandle, api: &Arc<ApiState>) -> BTreeSet<String> {
    let bound = bound(app, api);
    let projection = bound.sync.current_projection();
    let tracking = tracking(app);
    let mappings = tracking.remapped();
    watched_keys_for(&projection, &mappings)
}

/// `pull` + `pullExtraWatchedKeys`.
pub(crate) async fn pull_watched(app: &AppHandle, api: &Arc<ApiState>) -> Result<WatchedProjection, String> {
    let bound = bound(app, api);
    let scope = bound.sync.current_scope().map_err(|error| error.to_string())?;
    if let Err(error) = bound.sync.refresh(TrackingRefreshIntent::Automatic).await
        && !error.is_cancelled()
    {
        log::warn!("MDBList refresh failed: {error}");
    }
    if bound.store.scope() != scope {
        return Err("MDBList account changed".into());
    }
    let state = bound.sync.state();
    if !state.has_loaded() && state.error.is_some() {
        return Err("sync_unavailable".into());
    }
    let projection = bound.sync.current_projection();
    let tracking = tracking(app);
    let mappings = tracking.remapped();
    let items = if mappings.is_empty() {
        projection.watched_items.clone()
    } else {
        tracking.watched_items.get(&projection, &mappings, || {
            projection
                .watched_items_with(&|id| mappings.get(id).map(|mapping| mapping.as_ref()))
                .unwrap_or_default()
        })
    };
    let extra_watched_keys = watched_keys_for(&projection, &mappings);
    Ok(WatchedProjection {
        items,
        extra_watched_keys,
    })
}

/// `push`: adds the items to the MDBList history (mirrored marks).
pub(crate) async fn push_watched(app: &AppHandle, api: &Arc<ApiState>, items: &[WatchedItem]) {
    history_write(app, api, items, false).await;
}

/// `delete`: removes the items from the MDBList history.
pub(crate) async fn delete_watched(app: &AppHandle, api: &Arc<ApiState>, items: &[WatchedItem]) {
    history_write(app, api, items, true).await;
}

async fn history_write(app: &AppHandle, api: &Arc<ApiState>, items: &[WatchedItem], remove: bool) {
    let items = nuvio_trackers::mdblist::services::history_items(items);
    if items.is_empty() {
        return;
    }
    let bound = bound(app, api);
    let Ok(scope) = writes_scope(&bound, api.profile()) else {
        return;
    };
    let projection = bound.sync.current_projection();
    let mut history = Vec::with_capacity(items.len());
    for item in &items {
        let media = to_mdblist_numbering(app, api, watched_reference(item), &projection).await;
        history.push(TrackingHistoryItem::new(
            media,
            (!remove).then_some(item.marked_at_epoch_ms),
        ));
    }
    match change_history(app, &bound, scope, history, remove).await {
        Ok(result) if !result.is_complete() => {
            log::warn!("MDBList could not match {} watched items", result.not_found_count);
        }
        Ok(_) => {}
        Err(error) if error.is_cancelled() => {}
        Err(error) => log::warn!("MDBList watched history not updated: {error}"),
    }
}

/// Removes the MDBList state of the process on a profile change (`onProfileChanged`).
pub(crate) fn on_profile_changed(app: &AppHandle) {
    tracking(app).clear();
}

/// `buildTrackingMediaReference` of a playback session (`currentTrackingMedia`).
pub(crate) fn playback_reference(
    progress: &nuvio_trackers::WatchProgressPlaybackSession,
) -> TrackingMediaReference {
    // `snapshotTrackingScrobbleItemInputs`: a media-server item takes the meta's IMDb id (and
    // drops the server videoId), or loses its title so no provider gets a title-only scrobble.
    let is_server = nuvio_core::library::is_server_item_id(Some(&progress.parent_meta_id));
    let meta_imdb = progress
        .imdb_id
        .as_deref()
        .map(str::trim)
        .filter(|imdb| imdb.starts_with("tt"));
    let (parent_meta_id, video_id, title): (&str, Option<&str>, &str) = if is_server {
        match meta_imdb {
            Some(imdb) => (imdb, None, progress.title.as_str()),
            None => (
                progress.parent_meta_id.as_str(),
                Some(progress.video_id.as_str()),
                "",
            ),
        }
    } else {
        (
            progress.parent_meta_id.as_str(),
            Some(progress.video_id.as_str()),
            progress.title.as_str(),
        )
    };
    build_tracking_media_reference(
        &progress.content_type,
        parent_meta_id,
        video_id,
        Some(title),
        None,
        progress.season_number,
        progress.episode_number,
        progress.episode_title.as_deref(),
    )
}

// ---- `MdbListUserRatings` (`TrackingRatingProvider`) ----

/// `rating`.
pub(crate) fn user_rating(
    app: &AppHandle,
    api: &Arc<ApiState>,
    media: &TrackingMediaReference,
) -> Option<f64> {
    let snapshot = bound(app, api).sync.current_snapshot()?;
    nuvio_trackers::mdblist::user_ratings::user_rating(&snapshot, media)
}

/// `rate`: `/sync/ratings` (or `/remove`) inside a ratings write; a failed answer invalidates
/// the ratings bucket, a successful one replaces the stored rating.
pub(crate) async fn rate(
    app: &AppHandle,
    api: &Arc<ApiState>,
    media: &TrackingMediaReference,
    rating: Option<i32>,
) -> Result<bool, String> {
    let bound = bound(app, api);
    let scope = bound.sync.current_scope().map_err(|error| error.to_string())?;
    if scope.profile_id != api.profile() {
        return Ok(false);
    }
    let client = Arc::clone(&bound.api);
    let media = media.clone();
    write(
        app,
        &bound,
        scope,
        &[MdbListSyncBucket::Ratings],
        |snapshot| async move {
            let Some(target) = mutation_target(&snapshot, &media) else {
                return Ok(((*snapshot).clone(), false));
            };
            let response = client
                .post(
                    if rating.is_none() {
                        "/sync/ratings/remove"
                    } else {
                        "/sync/ratings"
                    },
                    nuvio_trackers::mdblist::user_ratings::rating_payload(&target, rating),
                    scope,
                    Default::default(),
                )
                .await?;
            let failed = nuvio_trackers::mdblist::sync::rating_failures(&response.body)? > 0;
            let mut next = (*snapshot).clone();
            if failed {
                next.invalidated_buckets.insert(MdbListSyncBucket::Ratings);
            } else if let Some(ratings) = nuvio_trackers::mdblist::user_ratings::with_rating(
                snapshot.ratings.as_deref(),
                &target,
                rating,
                &instant_string(nuvio_core::release_date::now_epoch_ms()),
            ) {
                next.ratings = Some(ratings);
            }
            Ok((next, !failed))
        },
    )
    .await
    .map_err(|error| error.to_string())
}

/// `onEnabled`: choosing MDBList as the rating source refreshes its ratings.
pub(crate) fn spawn_ratings_refresh(app: &AppHandle, api: &Arc<ApiState>) {
    let bound = bound(app, api);
    spawn_sync_refresh(app, &bound, TrackingRefreshIntent::Invalidated);
}
