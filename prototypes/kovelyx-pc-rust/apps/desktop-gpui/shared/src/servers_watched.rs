//! `ServerWatched.kt` and `ServerUserStateProjection.kt`: mirroring watched history to media
//! servers, resyncing failed writes and importing server progress/watch state.

use std::sync::Arc;

use nuvio_core::meta::MetaDetails;
use nuvio_engines::servers::models::{
    ServerCapability, ServerError, ServerFailure, ServerItemDetails, ServerItemRef,
};
use nuvio_trackers::{WatchProgressEntry, WatchedItem};

use crate::api::ApiState;
use crate::servers::{call, connection, load_connections, source_label};
use crate::servers_matcher::ServerMatcher;

const WRITE_BATCH: usize = 6;

pub(crate) fn is_server_item(item: &WatchedItem) -> bool {
    ServerItemRef::is_server_id(Some(&item.id))
}

fn server_ref(item: &WatchedItem) -> Option<ServerItemRef> {
    if item.episode.is_some() {
        return ServerItemRef::parse(item.video_id.as_deref());
    }
    if item.kind == "movie" {
        return ServerItemRef::parse(Some(&item.id));
    }
    None
}

pub(crate) fn targets(items: &[WatchedItem]) -> Vec<(ServerItemRef, WatchedItem)> {
    let mut out: Vec<(ServerItemRef, WatchedItem)> = Vec::new();
    for item in items {
        let Some(reference) = server_ref(item) else {
            continue;
        };
        if out.iter().any(|(existing, _)| existing == &reference) {
            continue;
        }
        out.push((reference, item.clone()));
    }
    out
}

async fn set_played_ref(
    api: &Arc<ApiState>,
    reference: &ServerItemRef,
    played: bool,
) -> Result<bool, ServerError> {
    let item_id = reference.item_id.clone();
    let result = call(api, &reference.connection_id, |provider, session| {
        let item_id = item_id.clone();
        async move {
            if !provider.supports(ServerCapability::UserStateWrite) {
                return Err(ServerError::Failure(ServerFailure::Unsupported));
            }
            provider.set_played(&session, &item_id, played).await
        }
    })
    .await;
    match result {
        Ok(()) => Ok(true),
        Err(error) if matches!(error, ServerError::Cancelled) => Err(error),
        Err(error) => {
            log::warn!(
                "Setting played={played} on {} item {} failed: {}",
                reference.connection_id,
                reference.item_id,
                error.failure()
            );
            Ok(false)
        }
    }
}

pub(crate) async fn write(
    api: &Arc<ApiState>,
    targets: &[(ServerItemRef, WatchedItem)],
    played: bool,
) -> Result<Vec<WatchedItem>, ServerError> {
    let mut failed = Vec::new();
    for batch in targets.chunks(WRITE_BATCH) {
        if !failed.is_empty() {
            failed.extend(batch.iter().map(|(_, item)| item.clone()));
            continue;
        }
        let writes = batch.iter().map(|(reference, item)| {
            let reference = reference.clone();
            let item = item.clone();
            async move {
                match set_played_ref(api, &reference, played).await {
                    Ok(true) => Ok(None),
                    Ok(false) => Ok(Some(item)),
                    Err(error) => Err(error),
                }
            }
        });
        let results = futures::future::join_all(writes).await;
        for result in results {
            match result {
                Ok(None) => {}
                Ok(Some(item)) => failed.push(item),
                Err(error) => return Err(error),
            }
        }
    }
    Ok(failed)
}

pub(crate) async fn apply(
    api: &Arc<ApiState>,
    app: Option<&tauri::AppHandle>,
    profile: i32,
    items: &[WatchedItem],
    played: bool,
) {
    let targets = targets(items);
    if targets.is_empty() {
        return;
    }
    let failed = match write(api, &targets, played).await {
        Ok(failed) => failed,
        Err(ServerError::Cancelled) => return,
        Err(error) => {
            log::warn!("Server watched write cancelled/failed: {}", error.failure());
            return;
        }
    };
    if failed.is_empty() {
        log::info!("Marked {} server items played={played}", targets.len());
        return;
    }
    log::warn!(
        "Could not mark {} of {} server items played={played}",
        failed.len(),
        targets.len()
    );
    if let Some(app) = app {
        crate::servers::emit_server_toast(app, "servers_watched_failed");
    }
    if played {
        let series_ids: Vec<String> = failed
            .iter()
            .filter(|item| item.episode.is_some())
            .map(|item| item.id.clone())
            .collect();
        let mut local_failed = failed.clone();
        for item in items {
            if item.episode.is_none() && series_ids.contains(&item.id) {
                local_failed.push(item.clone());
            }
        }
        crate::watched::unmark_watched_locally(api, profile, app, &local_failed);
        for item in failed.iter().filter(|item| item.episode.is_some()) {
            crate::watched::set_fully_watched_local(api, profile, app, &item.kind, &item.id, false);
        }
    } else {
        crate::watched::mark_watched_locally(api, profile, app, &failed);
    }
    for reference in resync_references(&failed) {
        resync(api, app, profile, &reference).await;
    }
}

/// `ServerWatched.apply` refreshes `ServerItemRef.parse(it.id)` for each failed item (the
/// series id for episodes), not the episode `videoId` target.
fn resync_references(failed: &[WatchedItem]) -> Vec<ServerItemRef> {
    let mut refs = Vec::new();
    for item in failed {
        if let Some(reference) = ServerItemRef::parse(Some(&item.id))
            && !refs.contains(&reference)
        {
            refs.push(reference);
        }
    }
    refs
}

async fn resync(
    api: &Arc<ApiState>,
    app: Option<&tauri::AppHandle>,
    profile: i32,
    reference: &ServerItemRef,
) {
    let item_id = reference.item_id.clone();
    let details = match call(api, &reference.connection_id, |provider, session| {
        let item_id = item_id.clone();
        async move { provider.details(&session, &item_id).await }
    })
    .await
    {
        Ok(details) => details,
        Err(ServerError::Cancelled) => return,
        Err(error) => {
            log::warn!(
                "Refreshing {} item {} failed: {}",
                reference.connection_id,
                reference.item_id,
                error.failure()
            );
            return;
        }
    };
    apply_user_state_projection(api, app, profile, &details);
    if let Some(app) = app {
        crate::watched::reconcile_series(app, api, profile, &details.meta);
    }
}

pub(crate) fn mirror(
    api: &Arc<ApiState>,
    app: Option<&tauri::AppHandle>,
    runtime: &tokio::runtime::Handle,
    profile: i32,
    items: &[WatchedItem],
    played: bool,
) -> Result<Option<tokio::task::JoinHandle<()>>, String> {
    let has_connections = load_connections(api)
        .into_iter()
        .any(|connection| connection.enabled && connection.use_catalog_metadata);
    if !has_connections || items.iter().all(is_server_item) {
        return Ok(None);
    }
    let handle = runtime.clone();
    let api = Arc::clone(api);
    let app = app.cloned();
    let items = items.to_vec();
    Ok(Some(handle.spawn(async move {
        mirror_task(&api, app.as_ref(), profile, &items, played).await;
    })))
}

pub(crate) async fn mirror_task(
    api: &Arc<ApiState>,
    app: Option<&tauri::AppHandle>,
    profile: i32,
    items: &[WatchedItem],
    played: bool,
) {
    let connections: Vec<_> = load_connections(api)
        .into_iter()
        .filter(|connection| connection.enabled && connection.use_catalog_metadata)
        .collect();
    if connections.is_empty() || items.iter().all(is_server_item) {
        return;
    }
    let matcher = ServerMatcher::shared();
    let mut lookup_failures = 0;
    let mut targets_items: Vec<(ServerItemRef, WatchedItem)> = Vec::new();
    for item in items.iter().filter(|item| !is_server_item(item)) {
        let video_id = item.video_id.as_deref().unwrap_or(&item.id);
        let Some(request) = matcher.request(api, &item.kind, video_id, item.season, item.episode) else {
            continue;
        };
        for connection in connections
            .iter()
            .filter(|connection| matcher.supports(api, connection, request.kind))
        {
            match matcher.match_title(api, connection, request.clone(), false).await {
                Ok(references) => {
                    for reference in references {
                        if !targets_items.iter().any(|(existing, _)| existing == &reference) {
                            targets_items.push((reference, item.clone()));
                        }
                    }
                }
                Err(ServerError::Cancelled) => {
                    log::info!("Skipped server watched mirror after cancellation");
                    return;
                }
                Err(error) => {
                    lookup_failures += 1;
                    log::warn!(
                        "Looking up {} {} on {} failed: {}",
                        item.kind,
                        video_id,
                        connection.provider_id,
                        error.failure()
                    );
                }
            }
        }
    }
    if lookup_failures > 0 {
        log::warn!("Skipped mirroring played={played} after {lookup_failures} failed lookups");
        if let Some(app) = app {
            crate::servers::emit_server_toast(app, "servers_watched_failed");
        }
        return;
    }
    match write(api, &targets_items, played).await {
        Ok(failed) if failed.is_empty() => {
            log::info!("Mirrored played={played} to {} server items", targets_items.len());
        }
        Ok(failed) => {
            log::warn!(
                "Could not mirror played={played} to {} of {} server items",
                failed.len(),
                targets_items.len()
            );
            if let Some(app) = app {
                crate::servers::emit_server_toast(app, "servers_watched_failed");
            }
            let _ = profile;
        }
        Err(ServerError::Cancelled) => {}
        Err(error) => {
            log::warn!("Mirroring played={played} failed: {}", error.failure());
            if let Some(app) = app {
                crate::servers::emit_server_toast(app, "servers_watched_failed");
            }
        }
    }
}

fn to_entry(
    meta: &MetaDetails,
    state: &nuvio_engines::servers::models::ServerUserState,
    is_series: bool,
    label: &str,
    connection_id: &str,
) -> WatchProgressEntry {
    let mut entry = WatchProgressEntry::new(&meta.kind, &meta.id, &meta.kind, &state.video_id, &meta.name);
    entry.logo = meta.logo.clone();
    entry.poster = meta.poster.clone();
    entry.background = meta.background.clone();
    entry.season_number = is_series.then_some(state.season).flatten();
    entry.episode_number = is_series.then_some(state.episode).flatten();
    entry.episode_title = is_series.then(|| state.title.clone()).flatten();
    entry.last_position_ms = state.position_ms;
    entry.duration_ms = state.duration_ms;
    entry.last_updated_epoch_ms = state.last_played_epoch_ms.unwrap_or(0);
    entry.provider_name = Some(label.to_string());
    entry.provider_addon_id = Some(format!("server:{connection_id}"));
    entry
}

fn to_watched_item(
    meta: &MetaDetails,
    state: &nuvio_engines::servers::models::ServerUserState,
    is_series: bool,
) -> WatchedItem {
    let season = is_series.then_some(state.season).flatten();
    let episode = is_series.then_some(state.episode).flatten();
    let mut item = WatchedItem::new(&meta.id, &meta.kind, &meta.name, season, episode);
    item.poster = meta.poster.clone();
    item.video_id = is_series.then(|| state.video_id.clone());
    item.marked_at_epoch_ms = state.last_played_epoch_ms.unwrap_or(0);
    item
}

/// `ServerUserStateProjection.apply`: imports progress and local watched state from server
/// details when the connection has `importWatchState` enabled.
pub(crate) fn apply_user_state_projection(
    api: &ApiState,
    app: Option<&tauri::AppHandle>,
    profile: i32,
    details: &ServerItemDetails,
) {
    let meta = &details.meta;
    let Some(reference) = ServerItemRef::parse(Some(&meta.id)) else {
        return;
    };
    let Some(connection) = connection(api, &reference.connection_id) else {
        return;
    };
    if !connection.import_watch_state {
        return;
    }
    let label = source_label(api, &connection);
    let is_series = meta.kind == "series";
    let entries: Vec<WatchProgressEntry> = details
        .user_states
        .iter()
        .filter(|state| {
            !state.played
                && state.position_ms > 0
                && state.duration_ms > 0
                && state.last_played_epoch_ms.is_some()
        })
        .map(|state| to_entry(meta, state, is_series, &label, &connection.id))
        .collect();
    crate::watch_progress::apply_external_progress(api, profile, app, entries);

    let mut played_items = Vec::new();
    let mut unplayed_items = Vec::new();
    let state_ids: Vec<&nuvio_engines::servers::models::ServerUserState> = details
        .user_states
        .iter()
        .filter(|state| !is_series || (state.season.is_some() && state.episode.is_some()))
        .collect();
    for state in state_ids {
        let season = is_series.then_some(state.season).flatten();
        let episode = is_series.then_some(state.episode).flatten();
        let watched = crate::watched::is_watched(api, profile, &meta.id, &meta.kind, season, episode);
        if state.played && !watched {
            played_items.push(to_watched_item(meta, state, is_series));
        } else if !state.played && watched {
            unplayed_items.push(to_watched_item(meta, state, is_series));
        }
    }
    crate::watched::mark_watched_locally(api, profile, app, &played_items);
    crate::watched::unmark_watched_locally(api, profile, app, &unplayed_items);
}
