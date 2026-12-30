//! The Trakt snapshot in the shell (`TraktSyncRepository.kt`, `TraktSyncStorage.desktop.kt`,
//! `TraktHistoryService`, `TraktRatings`, `TraktAddonEpisodeCache` and
//! `TraktWatchedEpisodeMappings` at `upstream/Dev` @ `7ecfd69ec`): the repositories of the active
//! account database and profile, their signed requests and stored payloads, and the five minute
//! refresh. The rules live in `nuvio_trackers::trakt_sync`.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use nuvio_net::DEFAULT_RAW_RESPONSE_MAX_BYTES;
use nuvio_trackers::mdblist::http::{system_now, tokio_sleep};
use nuvio_trackers::tracking_media::{TrackingMediaReference, TrackingRefreshIntent};
use nuvio_trackers::trakt_episode_mapping::{AddonEpisodeResolution, TraktEpisodeResolution};
use nuvio_trackers::trakt_progress::{TRAKT_WATCHED_MAX_RESPONSE_BODY_BYTES, TraktRawResponse};
use nuvio_trackers::trakt_sync::engine::AUTOMATIC_REFRESH_INTERVAL_MS;
use nuvio_trackers::trakt_sync::episodes::{
    EPISODE_MAPPINGS_KEY, SAVE_DELAY_MS, TraktAddonEpisodeCache, TraktEpisodeMappingStorage,
    TraktWatchedEpisodeMappings,
};
use nuvio_trackers::trakt_sync::history::{TraktHistoryHost, TraktHistoryService};
use nuvio_trackers::trakt_sync::http::{TraktHttp, TraktHttpError};
use nuvio_trackers::trakt_sync::projection::TraktSnapshotProjection;
use nuvio_trackers::trakt_sync::ratings::{StoredRating, TraktRatingEpisodes};
use nuvio_trackers::trakt_sync::receipt::TraktMutationReceipt;
use nuvio_trackers::trakt_sync::remote::TraktApiSyncRemote;
use nuvio_trackers::trakt_sync::repository::{
    PLAYBACK_KEY, SNAPSHOT_KEY, TraktSyncRepository, TraktSyncStorage,
};
use nuvio_trackers::watched::WatchedItem;
use tauri::{AppHandle, Emitter, Manager};

use crate::api::ApiState;
use crate::auth::Shell;
use crate::trakt_episode_mapping::TraktEpisodeMapping;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `TraktWatchedHttpEngine` and `TraktWriteHttp` with `TraktAuthRepository.authorizedHeaders`.
#[derive(Clone)]
pub(crate) struct ShellTraktHttp {
    app: AppHandle,
    owner: Weak<ApiState>,
}

impl TraktHttp for ShellTraktHttp {
    async fn send(&self, method: &str, path: &str, body: &str) -> Result<TraktRawResponse, TraktHttpError> {
        let api = self.owner.upgrade().ok_or(TraktHttpError::NotConnected)?;
        let (client, token) = crate::trakt::authorized_client_with_app(&self.app, &api)
            .await
            .ok_or(TraktHttpError::NotConnected)?;
        let max_bytes = if method == "GET" {
            TRAKT_WATCHED_MAX_RESPONSE_BODY_BYTES
        } else {
            DEFAULT_RAW_RESPONSE_MAX_BYTES
        };
        client
            .send_raw_body(api.addon_client().http(), &token, method, path, body, max_bytes)
            .await
            .map_err(TraktHttpError::Transport)
    }
}

/// `TraktSyncStorage` on the account database (profile-scoped keys).
struct DatabaseStorage {
    database: Arc<nuvio_storage::Database>,
}

impl DatabaseStorage {
    fn read(&self, key: &str, profile_id: i32) -> Option<String> {
        self.database
            .get_setting(&nuvio_storage::profile_setting_key(key, profile_id))
            .ok()
            .flatten()
    }

    fn write(&self, key: &str, profile_id: i32, payload: &str) {
        let key = nuvio_storage::profile_setting_key(key, profile_id);
        if let Err(error) = self.database.set_setting(&key, payload) {
            log::warn!("Trakt sync storage failed: {error}");
        }
    }
}

impl TraktSyncStorage for DatabaseStorage {
    fn load(&self, profile_id: i32) -> Option<String> {
        self.read(SNAPSHOT_KEY, profile_id)
    }

    fn save(&self, profile_id: i32, payload: &str) {
        self.write(SNAPSHOT_KEY, profile_id, payload);
        let _ = self
            .database
            .remove_setting(&nuvio_storage::profile_setting_key(PLAYBACK_KEY, profile_id));
    }

    fn load_playback(&self, profile_id: i32) -> Option<String> {
        self.read(PLAYBACK_KEY, profile_id)
    }

    fn save_playback(&self, profile_id: i32, payload: &str) {
        self.write(PLAYBACK_KEY, profile_id, payload);
    }
}

impl TraktEpisodeMappingStorage for DatabaseStorage {
    fn load(&self, profile_id: i32) -> Option<String> {
        self.read(EPISODE_MAPPINGS_KEY, profile_id)
    }

    fn save(&self, profile_id: i32, payload: &str) {
        self.write(EPISODE_MAPPINGS_KEY, profile_id, payload);
    }
}

pub(crate) type TraktSync = TraktSyncRepository<TraktApiSyncRemote<ShellTraktHttp>>;

/// The Trakt objects of one account database.
#[derive(Clone)]
pub(crate) struct Bound {
    owner: Weak<ApiState>,
    pub http: ShellTraktHttp,
    pub sync: Arc<TraktSync>,
    pub addon_episodes: Arc<TraktAddonEpisodeCache>,
    pub watched_mappings: Arc<TraktWatchedEpisodeMappings>,
    pub ratings: Arc<TraktRatingEpisodes>,
}

#[derive(Default)]
pub struct TraktSyncShell {
    bound: Mutex<Option<Bound>>,
}

impl TraktSyncShell {
    pub(crate) fn memory_stats(&self) -> Vec<(&'static str, usize, usize)> {
        let Some(bound) = lock(&self.bound).clone() else {
            return Vec::new();
        };
        let published = bound.sync.published();
        let snapshot = &published.state.snapshot;
        let entries = snapshot.watched_movies.len()
            + snapshot
                .watched_shows
                .iter()
                .map(|show| 1 + show.episodes.len())
                .sum::<usize>()
            + snapshot.playback.len()
            + snapshot.ratings.as_ref().map_or(0, |ratings| ratings.len());
        let bytes = serde_json::to_vec(snapshot).map_or(0, |value| value.len());
        vec![
            ("trakt.sync.snapshot", entries, bytes),
            ("trakt.sync.projection", published.projection.entry_count(), 0),
            ("trakt.addon_episodes", bound.addon_episodes.len(), 0),
        ]
    }

    /// The objects of `api`'s account on its active profile (`onProfileChanged`); the stored
    /// snapshot is read in the background (`ensureLoaded`).
    pub(crate) fn bound(&self, app: &AppHandle, api: &Arc<ApiState>) -> Bound {
        let owner = Arc::downgrade(api);
        let mut bound = lock(&self.bound);
        if let Some(current) = bound.as_ref()
            && current.owner.ptr_eq(&owner)
        {
            if current.sync.profile_id() != api.profile() {
                current.sync.on_profile_changed(api.profile());
                current.watched_mappings.clear();
                current.addon_episodes.clear();
                spawn_load(&current.sync);
            }
            return current.clone();
        }
        let http = ShellTraktHttp {
            app: app.clone(),
            owner: owner.clone(),
        };
        let storage = Arc::new(DatabaseStorage {
            database: Arc::clone(api.database()),
        });
        let is_authenticated = {
            let owner = owner.clone();
            Arc::new(move || {
                owner
                    .upgrade()
                    .is_some_and(|api| crate::trakt::is_connected(&api))
            })
        };
        let sync = Arc::new(TraktSyncRepository::new(
            TraktApiSyncRemote::new(http.clone(), tokio_sleep()),
            Arc::clone(&storage) as Arc<dyn TraktSyncStorage>,
            is_authenticated,
            api.profile(),
            system_now(),
        ));
        spawn_load(&sync);
        watch_sync(app, &sync);
        let next = Bound {
            owner,
            http,
            sync,
            addon_episodes: Arc::new(TraktAddonEpisodeCache::new(storage, system_now())),
            watched_mappings: Arc::default(),
            ratings: Arc::default(),
        };
        *bound = Some(next.clone());
        next
    }
}

pub(crate) fn bound(app: &AppHandle, api: &Arc<ApiState>) -> Bound {
    app.state::<TraktSyncShell>().bound(app, api)
}

/// `ensureLoaded`: the stored snapshot, off the caller's thread.
fn spawn_load(sync: &Arc<TraktSync>) {
    let sync = Arc::clone(sync);
    tauri::async_runtime::spawn(async move { sync.await_loaded().await });
}

/// `refreshAsync`.
pub(crate) fn spawn_refresh(sync: &Arc<TraktSync>, intent: TrackingRefreshIntent) {
    let sync = Arc::clone(sync);
    tauri::async_runtime::spawn(async move { sync.refresh(intent).await });
}

/// Publishes the snapshot changes to what reads them: the progress and watched providers, the
/// ratings, the library (its list markers) and the card. Ends with the account's repository.
fn watch_sync(app: &AppHandle, sync: &Arc<TraktSync>) {
    let app = app.clone();
    let mut changes = sync.subscribe();
    tauri::async_runtime::spawn(async move {
        let mut shown: Option<(Arc<TraktSnapshotProjection>, bool, Option<String>)> = None;
        let mut marker: Option<(i32, String)> = None;
        while changes.changed().await.is_ok() {
            let published = changes.borrow_and_update().clone();
            let state = &published.state;
            let next = (
                Arc::clone(&published.projection),
                state.has_loaded && state.snapshot.is_initialized,
                state.error_message.clone(),
            );
            let changed = shown.as_ref().is_none_or(|(projection, loaded, error)| {
                !Arc::ptr_eq(projection, &next.0) || (*loaded, error) != (next.1, &next.2)
            });
            if changed {
                shown = Some(next);
                crate::trakt_progress::on_sync_changed(&app);
                let _ = app.emit(crate::tracking_ratings::EVENT_TRACKING_RATINGS, ());
            }
            if let Some(api) = app.state::<Shell>().active() {
                crate::trakt::emit_ui(&app, &api);
                // `TraktLibraryRepository.init`: Trakt says the lists changed since the last sync
                // of this profile.
                if let Some(activities) = &state.snapshot.activities {
                    let profile = api.profile();
                    let next = activities.library_marker();
                    let moved = marker
                        .as_ref()
                        .is_some_and(|(owner, marker)| *owner == profile && *marker != next);
                    marker = Some((profile, next));
                    if moved {
                        crate::trakt_library::spawn_forced_refresh(&app);
                    }
                }
            }
        }
    });
}

/// The `init` loop of the repository: an automatic refresh every five minutes while connected.
pub fn start_periodic(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_millis(AUTOMATIC_REFRESH_INTERVAL_MS as u64)).await;
            let Some(api) = app.state::<Shell>().active() else {
                continue;
            };
            if crate::trakt::is_connected(&api) {
                bound(&app, &api)
                    .sync
                    .refresh(TrackingRefreshIntent::Automatic)
                    .await;
            }
        }
    });
}

/// `clearCurrentProfile` after a sign-in or sign-out of `profile`, whichever is active now.
pub(crate) async fn clear_profile(app: &AppHandle, api: &Arc<ApiState>, profile: i32) {
    let bound = lock(&app.state::<TraktSyncShell>().bound)
        .clone()
        .filter(|bound| bound.owner.ptr_eq(&Arc::downgrade(api)) && bound.sync.profile_id() == profile);
    match bound {
        Some(bound) => bound.sync.clear_current_profile().await,
        None => {
            let database = Arc::clone(api.database());
            TraktSyncStorage::save(&DatabaseStorage { database }, profile, "");
        }
    }
}

/// `clearLocalState` (the account wipe).
pub(crate) fn clear_local_state(app: &AppHandle) {
    let bound = lock(&app.state::<TraktSyncShell>().bound).take();
    if let Some(bound) = bound {
        bound.sync.clear_local_state();
    }
}

/// `TraktHistoryService` for one account: its questions to the app and its requests.
struct History {
    app: AppHandle,
    api: Arc<ApiState>,
    http: ShellTraktHttp,
    sync: Arc<TraktSync>,
}

impl TraktHistoryHost for History {
    async fn trakt_episode(&self, item: &WatchedItem) -> TraktEpisodeResolution {
        self.app
            .state::<TraktEpisodeMapping>()
            .resolve_trakt_episode(
                &self.api,
                Some(&item.id),
                Some(&item.kind),
                item.video_id.as_deref(),
                item.season,
                item.episode,
                None,
            )
            .await
    }

    async fn imdb_for_tmdb(&self, tmdb: i64, media_type: &str) -> Option<String> {
        let settings = crate::tmdb::load(&self.api);
        let api_key = settings
            .effective_api_key(crate::tmdb::bundled_api_key())
            .to_owned();
        self.api.tmdb.ids().tmdb_to_imdb(&api_key, tmdb, media_type).await
    }

    fn refresh_async(&self) {
        spawn_refresh(&self.sync, TrackingRefreshIntent::Invalidated);
    }
}

impl History {
    fn new(app: &AppHandle, api: &Arc<ApiState>) -> Self {
        let Bound { http, sync, .. } = bound(app, api);
        Self {
            app: app.clone(),
            api: Arc::clone(api),
            http,
            sync,
        }
    }

    fn service(&self) -> TraktHistoryService<'_, TraktApiSyncRemote<ShellTraktHttp>, ShellTraktHttp, Self> {
        TraktHistoryService {
            sync: &self.sync,
            http: &self.http,
            host: self,
        }
    }
}

/// `TraktHistoryService.addToHistory`.
pub(crate) async fn add_to_history(app: &AppHandle, api: &Arc<ApiState>, items: &[WatchedItem]) {
    History::new(app, api).service().add_to_history(items).await;
}

/// `TraktHistoryService.removeFromHistory`.
pub(crate) async fn remove_from_history(app: &AppHandle, api: &Arc<ApiState>, items: &[WatchedItem]) {
    History::new(app, api).service().remove_from_history(items).await;
}

/// `TraktHistoryService.removePlayback`.
pub(crate) async fn remove_playback(
    app: &AppHandle,
    api: &Arc<ApiState>,
    content_id: &str,
    season: Option<i32>,
    episode: Option<i32>,
) {
    History::new(app, api)
        .service()
        .remove_playback(content_id, season, episode)
        .await;
}

/// `TraktScrobbleRepository.commitStop`: what Trakt did with a stop goes into the snapshot, and a
/// sync follows.
pub(crate) async fn commit_stop(app: &AppHandle, api: &Arc<ApiState>, receipt: Option<TraktMutationReceipt>) {
    let bound = bound(app, api);
    if let Some(receipt) = receipt {
        bound.sync.commit(&receipt).await;
    }
    spawn_refresh(&bound.sync, TrackingRefreshIntent::Invalidated);
}

/// `TraktAddonEpisodeCache.resolve`: the addon number of a Trakt episode, looked up once.
pub(crate) async fn resolve_addon_episode(
    app: &AppHandle,
    api: &Arc<ApiState>,
    content_id: &str,
    season: i32,
    episode: i32,
    title: Option<&str>,
) -> AddonEpisodeResolution {
    let cache = bound(app, api).addon_episodes;
    let profile = api.profile();
    let mapping = app.state::<TraktEpisodeMapping>();
    let (resolution, save) = cache
        .resolve(profile, content_id, season, episode, || {
            mapping.resolve_addon_episode(api, content_id, "series", Some(season), Some(episode), title)
        })
        .await;
    if save {
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(Duration::from_millis(SAVE_DELAY_MS)).await;
            cache.save_pending(profile);
        });
    }
    resolution
}

/// `TraktWatchedEpisodeMappings.resolve`: a show's watched episodes in the addon numbering.
pub(crate) async fn resolve_watched_episodes(app: &AppHandle, api: &Arc<ApiState>, content_id: &str) {
    let bound = bound(app, api);
    let projection = bound.sync.projection();
    let changed = bound
        .watched_mappings
        .resolve(content_id, &projection, &|| api.profile(), |season, episode| {
            resolve_addon_episode(app, api, content_id, season, episode, None)
        })
        .await;
    if changed {
        crate::trakt_progress::on_sync_changed(app);
    }
}

// ---- `TraktRatings` (`TrackingRatingProvider`) ----

/// `TraktRatings.traktEpisode`.
async fn trakt_episode_of(
    app: &AppHandle,
    api: &Arc<ApiState>,
    media: &TrackingMediaReference,
) -> TraktEpisodeResolution {
    let catalog = media.catalog.as_ref();
    let content_id = catalog
        .map(|catalog| catalog.content_id.clone())
        .or_else(|| media.ids.imdb.clone());
    let (Some(episode), Some(content_id)) = (&media.episode, content_id) else {
        return TraktEpisodeResolution::Unchanged;
    };
    if episode.season.is_none() {
        return TraktEpisodeResolution::Unchanged;
    }
    app.state::<TraktEpisodeMapping>()
        .resolve_trakt_episode(
            api,
            Some(&content_id),
            Some(catalog.map_or("series", |catalog| catalog.content_type.as_str())),
            catalog.and_then(|catalog| catalog.video_id.as_deref()),
            episode.season,
            Some(episode.number),
            episode.title.as_deref(),
        )
        .await
}

/// `rating`: the stored one; an episode whose Trakt number is not known yet is looked up and
/// announced through the `tracking-ratings` event.
pub(crate) fn rating(app: &AppHandle, api: &Arc<ApiState>, media: &TrackingMediaReference) -> Option<f64> {
    let bound = bound(app, api);
    match bound.ratings.rating(&bound.sync, media) {
        StoredRating::Known(rating) => rating,
        StoredRating::EpisodeUnknown => {
            let (app, api, media) = (app.clone(), Arc::clone(api), media.clone());
            tauri::async_runtime::spawn(async move {
                let known = bound
                    .ratings
                    .resolve(api.profile(), &media, || trakt_episode_of(&app, &api, &media))
                    .await;
                if known {
                    let _ = app.emit(crate::tracking_ratings::EVENT_TRACKING_RATINGS, ());
                }
            });
            None
        }
    }
}

/// `rate`.
pub(crate) async fn rate(
    app: &AppHandle,
    api: &Arc<ApiState>,
    media: &TrackingMediaReference,
    rating: Option<i32>,
) -> bool {
    let bound = bound(app, api);
    let saved = bound
        .ratings
        .rate(&bound.sync, &bound.http, media, rating, || {
            trakt_episode_of(app, api, media)
        })
        .await;
    if saved {
        spawn_refresh(&bound.sync, TrackingRefreshIntent::Invalidated);
    }
    saved
}

/// The card's Sync now (`refreshProviderAndActiveSource` with `USER_INITIATED`).
#[tauri::command]
pub async fn trakt_sync_now(
    app: AppHandle,
    state: crate::auth::ActiveApi,
) -> Result<nuvio_trackers::trakt::TraktAuthUiState, String> {
    let api = state.shared();
    let sync = bound(&app, &api).sync;
    sync.refresh(TrackingRefreshIntent::UserInitiated).await;
    let synced = sync.state();
    if synced.has_loaded && synced.error_message.is_none() && crate::trakt_progress::is_active(&api) {
        crate::watch_progress::notify(&app, api.profile());
        crate::watched::spawn_provider_refresh(&app);
    }
    Ok(crate::trakt::snapshot_ui(&app, &api))
}

/// The card's `isSyncing` and `syncErrorMessage`, without starting anything for a profile that is
/// not connected.
pub(crate) fn card_sync_state(app: &AppHandle, api: &ApiState) -> (bool, Option<String>) {
    let bound = lock(&app.state::<TraktSyncShell>().bound).clone();
    bound
        .filter(|bound| std::ptr::eq(bound.owner.as_ptr(), api) && bound.sync.profile_id() == api.profile())
        .map(|bound| {
            let state = bound.sync.state();
            (state.is_loading, state.error_message)
        })
        .unwrap_or_default()
}
