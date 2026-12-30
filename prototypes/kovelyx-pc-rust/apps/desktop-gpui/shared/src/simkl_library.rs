//! `SimklTrackingLibraryProvider` / `SimklLibraryRepository` (`SimklLibraryAdapter.kt` at
//! `upstream/Dev` @ `3bc13a527`): the Simkl list statuses as the library source of the active
//! account and profile. The rules live in `nuvio_trackers::simkl::library`.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use nuvio_core::library::LibraryItem;
use nuvio_trackers::simkl::library::{
    SIMKL_LIBRARY_STATUS_DEFINITIONS, SimklLibraryProjection, SimklStatusChange, status_change,
    toggled_default_membership,
};
use nuvio_trackers::simkl::models::SimklSyncState;
use nuvio_trackers::simkl::mutations::{SimklMutationService, receipt_result};
use nuvio_trackers::simkl::sync_repository::SimklRefreshOrigin;
use nuvio_trackers::tracking::{LibrarySourceMode, TrackingProviderId, effective_library_source_mode};
use nuvio_trackers::tracking_media::{TrackingMutationResult, TrackingRefreshIntent};
use tauri::{AppHandle, Manager};

use crate::api::ApiState;
use crate::auth::Shell;
use crate::library_membership::MembershipResolution;
use crate::simkl::{Bound, SimklShell};

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A projection with the sync revision and projection version it was built from.
type CachedProjection = ((u64, i64), Arc<SimklLibraryProjection>);

/// `SimklSnapshotProjectionCache` of the library projection.
#[derive(Default)]
pub struct SimklLibrary {
    cache: Mutex<Option<CachedProjection>>,
}

impl SimklLibrary {
    pub(crate) fn memory_stats(&self) -> Vec<(&'static str, usize, usize)> {
        let cache = lock(&self.cache);
        let Some((_, projection)) = cache.as_ref() else {
            return vec![("simkl.library.projection", 0, 0)];
        };
        let (entries, bytes) = projection.memory_stats();
        vec![("simkl.library.projection", entries, bytes)]
    }
}

/// `SimklLibraryUiState`.
pub(crate) struct LibrarySnapshot {
    pub projection: Arc<SimklLibraryProjection>,
    pub is_loading: bool,
    pub has_loaded: bool,
    pub error_message: Option<String>,
}

/// `activeLibraryProvider()` is Simkl: the effective library source with the Simkl session.
pub(crate) fn is_active(api: &ApiState) -> bool {
    let settings = crate::tracking::load_settings(api);
    effective_library_source_mode(settings.library_source_mode, |provider| {
        provider == TrackingProviderId::Simkl && crate::simkl::is_connected(api)
    }) == LibrarySourceMode::Simkl
}

fn bound(app: &AppHandle, api: &Arc<ApiState>) -> Bound {
    app.state::<SimklShell>().bound(app, api)
}

/// The library screens update with every sync state change while Simkl is the source.
pub(crate) fn on_sync_changed(app: &AppHandle) {
    let Some(api) = app.state::<Shell>().active() else {
        return;
    };
    if is_active(&api) {
        crate::mdblist_library::notify(app, api.profile());
        crate::api::emit_library_changed(app);
    }
}

/// `refresh(intent)`.
pub(crate) async fn refresh(app: &AppHandle, api: &Arc<ApiState>, intent: TrackingRefreshIntent) {
    bound(app, api)
        .sync
        .refresh(intent, SimklRefreshOrigin::Library)
        .await;
}

/// `connectionRefreshIntent` / `prepare`: refreshes the active source in the background (the
/// 15-minute cadence decides for an automatic refresh).
pub(crate) fn spawn_refresh(app: &AppHandle, force: bool) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let Some(api) = app.state::<Shell>().active() else {
            return;
        };
        if is_active(&api) {
            let intent = if force {
                TrackingRefreshIntent::UserInitiated
            } else {
                TrackingRefreshIntent::Automatic
            };
            refresh(&app, &api, intent).await;
        }
    });
}

fn projection(app: &AppHandle, api: &Arc<ApiState>, state: &SimklSyncState) -> Arc<SimklLibraryProjection> {
    let library = app.state::<SimklLibrary>();
    let mut cache = lock(&library.cache);
    let key = (state.revision, state.projection_version);
    if let Some((cached_key, projection)) = cache.as_ref()
        && *cached_key == key
    {
        return Arc::clone(projection);
    }
    let preference = crate::tracking::load_settings(api).simkl_anime_id_preference;
    let projection = Arc::new(state.snapshot.library_projection(preference));
    *cache = Some((key, Arc::clone(&projection)));
    projection
}

/// `snapshot()`, refreshed in the background when stale.
pub(crate) fn snapshot(app: &AppHandle, api: &Arc<ApiState>) -> LibrarySnapshot {
    spawn_refresh(app, false);
    let bound = bound(app, api);
    bound.sync.ensure_loaded();
    let state = bound.sync.state();
    LibrarySnapshot {
        projection: projection(app, api, &state),
        is_loading: state.is_loading,
        has_loaded: state.has_loaded,
        error_message: state.error_message,
    }
}

/// `contains` (`isTracked`).
pub(crate) fn contains(
    app: &AppHandle,
    api: &Arc<ApiState>,
    content_id: &str,
    content_type: Option<&str>,
) -> bool {
    let bound = bound(app, api);
    bound.sync.ensure_loaded();
    bound
        .sync
        .state()
        .snapshot
        .library_contains(content_id, content_type)
}

/// `find`.
pub(crate) fn find(
    app: &AppHandle,
    api: &Arc<ApiState>,
    content_id: &str,
    content_type: Option<&str>,
) -> Option<LibraryItem> {
    let bound = bound(app, api);
    bound.sync.ensure_loaded();
    projection(app, api, &bound.sync.state())
        .find(content_id, content_type)
        .cloned()
}

/// `SimklTrackingLibraryProvider.membership` (`statusMembership`): the status membership of an
/// item.
pub(crate) fn membership(
    app: &AppHandle,
    api: &Arc<ApiState>,
    item: &LibraryItem,
) -> indexmap::IndexMap<String, bool> {
    let bound = bound(app, api);
    bound.sync.ensure_loaded();
    projection(app, api, &bound.sync.state()).status_membership(&item.id, Some(&item.kind))
}

/// `SimklTrackingLibraryProvider.membershipLookup`.
pub(crate) fn membership_lookup(app: &AppHandle, api: &Arc<ApiState>) -> std::collections::HashSet<String> {
    let bound = bound(app, api);
    bound.sync.ensure_loaded();
    bound.sync.state().snapshot.library_membership_lookup()
}

/// `SimklSyncRepository` `membershipRemovalConfirmation` for the picker's pre-check.
pub(crate) fn removal_needs_confirmation(app: &AppHandle, api: &Arc<ApiState>, item: &LibraryItem) -> bool {
    let bound = bound(app, api);
    bound.sync.ensure_loaded();
    let state = bound.sync.state();
    let preference = crate::tracking::load_settings(api).simkl_anime_id_preference;
    state
        .snapshot
        .membership_removal_needs_confirmation(&item.id, preference)
}

/// `toggleSaved` routed to Simkl: the current status membership toggled
/// (`toggledDefaultMembership`: Plan to Watch when the title has no status, else out of every
/// status) and applied (`applyStatusMembership`). Leaving Simkl's lists also clears the watched
/// history and rating of a title, so that removal waits for `destructive_removal_confirmed`
/// (`membershipRemovalConfirmation`): without it the error is
/// [`crate::api::REMOVAL_CONFIRMATION_REQUIRED`] for the Simkl provider.
pub(crate) async fn toggle_saved(
    app: &AppHandle,
    api: &Arc<ApiState>,
    item: &LibraryItem,
    destructive_removal_confirmed: bool,
) -> Result<Option<MembershipResolution>, String> {
    let bound = bound(app, api);
    bound.sync.ensure_loaded();
    let state = bound.sync.state();
    let projection = projection(app, api, &state);
    let current = projection.status_membership(&item.id, Some(&item.kind));
    let desired = toggled_default_membership(&current);
    apply_desired_membership(app, api, item, &desired, destructive_removal_confirmed).await
}

/// `applyStatusMembership`: moves the title to the desired status (or removes it). Returns the
/// `TrackingMembershipResolution` when Simkl placed the title in another status than requested
/// (`SimklLibraryAdapter.kt:128-140`, kept only when `wasRewritten`).
pub(crate) async fn apply_membership(
    app: &AppHandle,
    api: &Arc<ApiState>,
    item: &LibraryItem,
    desired: &indexmap::IndexMap<String, bool>,
    destructive_removal_confirmed: bool,
) -> Result<Option<MembershipResolution>, String> {
    apply_desired_membership(app, api, item, desired, destructive_removal_confirmed).await
}

async fn apply_desired_membership(
    app: &AppHandle,
    api: &Arc<ApiState>,
    item: &LibraryItem,
    desired: &indexmap::IndexMap<String, bool>,
    destructive_removal_confirmed: bool,
) -> Result<Option<MembershipResolution>, String> {
    let bound = bound(app, api);
    bound.sync.ensure_loaded();
    let state = bound.sync.state();
    let projection = projection(app, api, &state);
    let Some(change) = status_change(&projection, item, desired)? else {
        return Ok(None);
    };
    let preference = crate::tracking::load_settings(api).simkl_anime_id_preference;
    let media = state.snapshot.media_reference(
        preference,
        &item.id,
        &item.kind,
        Some(&item.name),
        item.release_info.as_deref(),
        None,
        None,
        None,
        None,
        item.poster.as_deref(),
    );
    let service = SimklMutationService::new(Arc::clone(&bound.api));
    let receipt = match change {
        SimklStatusChange::MoveTo(status) => service
            .move_to_list(std::slice::from_ref(&media), status.tracking_status)
            .await
            .map_err(|error| error.to_string())?,
        SimklStatusChange::Remove => {
            if !destructive_removal_confirmed
                && state
                    .snapshot
                    .membership_removal_needs_confirmation(&item.id, preference)
            {
                return Err(format!(
                    "{}{}",
                    crate::api::REMOVAL_CONFIRMATION_REQUIRED,
                    TrackingProviderId::Simkl.storage_id()
                ));
            }
            service
                .remove_from_history(std::slice::from_ref(&media))
                .await
                .map_err(|error| error.to_string())?
        }
    };
    let result: TrackingMutationResult = receipt_result(receipt.as_ref());
    if let Some(receipt) = receipt {
        bound.sync.commit_mutation(&receipt).await;
        if receipt.requires_reconciliation {
            let sync = Arc::clone(&bound.sync);
            tauri::async_runtime::spawn(async move {
                sync.refresh(TrackingRefreshIntent::Invalidated, SimklRefreshOrigin::Mutation)
                    .await;
            });
        }
    }
    if !result.is_complete() {
        return Err(format!(
            "Simkl could not match {} of {} library items",
            result.not_found_count, result.attempted_count
        ));
    }
    let SimklStatusChange::MoveTo(requested) = change else {
        return Ok(None);
    };
    Ok(rewritten_resolution(requested.key, &result))
}

/// `TrackingMembershipResolution(SIMKL, requested.key, resolved.key)` from the single resolved
/// list status, when it differs from the requested one (`TrackingMembershipApplyResult.rewrites`).
fn rewritten_resolution(
    requested_key: &str,
    result: &TrackingMutationResult,
) -> Option<MembershipResolution> {
    let statuses = result.resolved_list_statuses();
    let [resolved] = statuses.as_slice() else {
        return None;
    };
    let resolved = SIMKL_LIBRARY_STATUS_DEFINITIONS
        .iter()
        .find(|definition| definition.tracking_status == *resolved)?;
    (resolved.key != requested_key).then(|| MembershipResolution {
        provider_id: TrackingProviderId::Simkl.storage_id(),
        requested_list_key: requested_key.to_string(),
        resolved_list_key: resolved.key.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use nuvio_trackers::tracking_media::{
        TrackingListStatus, TrackingMutationResolution, TrackingMutationResult,
    };

    use super::rewritten_resolution;

    fn result(statuses: &[TrackingListStatus]) -> TrackingMutationResult {
        TrackingMutationResult {
            attempted_count: 1,
            not_found_count: 0,
            resolutions: statuses
                .iter()
                .map(|status| TrackingMutationResolution {
                    list_status: Some(*status),
                    ..TrackingMutationResolution::default()
                })
                .collect(),
            added_count: 0,
        }
    }

    /// LST-09: `SimklLibraryAdapter.kt:128-140` keeps a resolution only from a single resolved
    /// status, and `TrackingMembershipApplyResult.rewrites` only when it differs.
    #[test]
    fn rewritten_resolution_follows_single_resolved_status() {
        let rewrite = rewritten_resolution(
            "simkl:status:plantowatch",
            &result(&[TrackingListStatus::Watching]),
        )
        .expect("rewrite");
        assert_eq!(rewrite.provider_id, "simkl");
        assert_eq!(rewrite.requested_list_key, "simkl:status:plantowatch");
        assert_eq!(rewrite.resolved_list_key, "simkl:status:watching");
        assert_eq!(
            rewritten_resolution("simkl:status:watching", &result(&[TrackingListStatus::Watching])),
            None
        );
        assert_eq!(rewritten_resolution("simkl:status:watching", &result(&[])), None);
        assert_eq!(
            rewritten_resolution(
                "simkl:status:watching",
                &result(&[TrackingListStatus::Completed, TrackingListStatus::Dropped])
            ),
            None
        );
    }
}
