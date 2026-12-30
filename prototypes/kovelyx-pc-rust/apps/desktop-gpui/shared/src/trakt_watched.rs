//! `TraktWatchedSyncAdapter`: the Trakt watched history provider. `pull` reads the snapshot of
//! `trakt_sync`, in the addon numbering where it is known; `push` and `delete` write the Trakt
//! history through `TraktHistoryService`.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, PoisonError};

use nuvio_trackers::WatchedItem;
use nuvio_trackers::tracking_media::TrackingRefreshIntent;
use nuvio_trackers::trakt_sync::history::should_sync_to_trakt_history;
use nuvio_trackers::trakt_sync::projection::{RemappedShows, TraktSnapshotProjection};
use nuvio_trackers::trakt_watched::TraktWatchedProjection;
use tauri::AppHandle;

use crate::api::ApiState;

/// The projection and mappings `lastWatched` was built from, and the result.
type LastWatched = (
    Arc<TraktSnapshotProjection>,
    Arc<RemappedShows>,
    Arc<TraktWatchedProjection>,
);

static LAST_WATCHED: Mutex<Option<LastWatched>> = Mutex::new(None);

/// `watched`: the watched items and keys of the current snapshot, built once per snapshot and
/// mappings.
fn watched(app: &AppHandle, api: &Arc<ApiState>) -> Arc<TraktWatchedProjection> {
    let bound = crate::trakt_sync::bound(app, api);
    let projection = bound.sync.projection();
    let mappings = bound.watched_mappings.remapped();
    let mut last = LAST_WATCHED.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((cached_projection, cached_mappings, value)) = last.as_ref()
        && Arc::ptr_eq(cached_projection, &projection)
        && Arc::ptr_eq(cached_mappings, &mappings)
    {
        return Arc::clone(value);
    }
    let value = Arc::new(projection.watched_in_addon_numbering(&mappings));
    *last = Some((projection, mappings, Arc::clone(&value)));
    value
}

/// `pull` and `pullExtraWatchedKeys`: an automatic refresh, then the watched movies and episodes
/// with the keys of their other ids. Without any snapshot, the error of the refresh.
pub async fn pull(app: &AppHandle, api: &Arc<ApiState>) -> Result<Arc<TraktWatchedProjection>, String> {
    let sync = crate::trakt_sync::bound(app, api).sync;
    sync.refresh(TrackingRefreshIntent::Automatic).await;
    let state = sync.state();
    if !state.snapshot.is_initialized
        && let Some(error) = state.error_message
    {
        return Err(error);
    }
    Ok(watched(app, api))
}

/// `observeExtraWatchedKeys`: the keys of the current snapshot.
pub(crate) fn current_extra_watched_keys(app: &AppHandle, api: &Arc<ApiState>) -> BTreeSet<String> {
    watched(app, api).extra_watched_keys.clone()
}

fn history_items(items: &[WatchedItem]) -> Vec<WatchedItem> {
    items
        .iter()
        .filter(|item| should_sync_to_trakt_history(item))
        .cloned()
        .collect()
}

/// `push`: the films and episodes go to the Trakt history.
pub async fn push(app: &AppHandle, api: &Arc<ApiState>, items: &[WatchedItem]) {
    crate::trakt_sync::add_to_history(app, api, &history_items(items)).await;
}

/// `delete`: the films and episodes leave the Trakt history.
pub async fn delete(app: &AppHandle, api: &Arc<ApiState>, items: &[WatchedItem]) {
    crate::trakt_sync::remove_from_history(app, api, &history_items(items)).await;
}
