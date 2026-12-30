//! `MdbListTrackingLibraryProvider` (`features/mdblist` at `upstream/Dev` @ `3bc13a527`): the
//! MDBList watchlist and lists as the library source of the active account and profile. The
//! rules live in `nuvio_trackers::mdblist::library`; this module routes the library commands to
//! the bound `MdbListLibraryService` and tells the library screens when it changes.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use indexmap::IndexMap;
use nuvio_core::library::LibraryItem;
use nuvio_trackers::mdblist::library::{MdbListLibraryListOption, MdbListLibraryUiSnapshot};
use nuvio_trackers::mdblist::library_models::MDBLIST_WATCHLIST_KEY;
use nuvio_trackers::tracking::{LibrarySourceMode, TrackingProviderId, effective_library_source_mode};
use nuvio_trackers::tracking_media::TrackingRefreshIntent;
use tauri::{AppHandle, Emitter, Manager};

use crate::api::ApiState;
use crate::auth::Shell;
use crate::mdblist::{Bound, MdbListTracker};

/// `activeLibraryProvider()` is MDBList: the effective library source with the MDBList session.
pub(crate) fn is_active(api: &ApiState) -> bool {
    let settings = crate::tracking::load_settings(api);
    effective_library_source_mode(settings.library_source_mode, |provider| {
        provider == TrackingProviderId::MdbList && crate::mdblist::is_connected(api)
    }) == LibrarySourceMode::MdbList
}

fn bound(app: &AppHandle, api: &Arc<ApiState>) -> Bound {
    app.state::<MdbListTracker>().bound(app, api)
}

/// The library screens reload on the same signal a cloud library pull sends.
pub(crate) fn notify(app: &AppHandle, profile: i32) {
    let _ = app.emit(
        "cloud-sync",
        serde_json::json!({ "profile": profile, "addons": false, "library": true, "home": false, "settings": false }),
    );
    crate::api::emit_library_changed(app);
}

/// `refresh(intent)`; a changed load status (loaded, failed) reaches the screens.
pub(crate) async fn refresh(app: &AppHandle, api: &Arc<ApiState>, intent: TrackingRefreshIntent) {
    let bound = bound(app, api);
    let before = bound.library.status();
    if let Err(error) = bound.library.refresh(intent).await
        && !error.is_cancelled()
    {
        log::warn!("MDBList library refresh failed: {error}");
    }
    if bound.library.status() != before {
        notify(app, api.profile());
    }
}

/// `prepare` / `connectionRefreshIntent` (`AUTOMATIC`): refreshes the active source in the
/// background.
pub(crate) fn spawn_refresh(app: &AppHandle, force: bool) {
    let Some(api) = app.state::<Shell>().active() else {
        return;
    };
    if !is_active(&api) {
        return;
    }
    let intent = if force {
        TrackingRefreshIntent::UserInitiated
    } else {
        TrackingRefreshIntent::Automatic
    };
    if !force && !bound(app, &api).library.needs_refresh(intent) {
        return;
    }
    if REFRESH_IN_FLIGHT.swap(true, Ordering::SeqCst) {
        return;
    }
    let shared = Arc::clone(&api);
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        refresh(&app, &shared, intent).await;
        REFRESH_IN_FLIGHT.store(false, Ordering::SeqCst);
    });
}

/// `snapshot()` from the cached projection; refresh is started by `prepare`/explicit refreshes,
/// not by every read/poll.
pub(crate) fn snapshot(app: &AppHandle, api: &Arc<ApiState>) -> MdbListLibraryUiSnapshot {
    bound(app, api).library.snapshot()
}

/// `contains`: the item is in a visible list.
pub(crate) fn contains(
    app: &AppHandle,
    api: &Arc<ApiState>,
    content_id: &str,
    content_type: Option<&str>,
) -> bool {
    bound(app, api).library.find(content_id, content_type).is_some()
}

/// `find`.
pub(crate) fn find(
    app: &AppHandle,
    api: &Arc<ApiState>,
    content_id: &str,
    content_type: Option<&str>,
) -> Option<LibraryItem> {
    bound(app, api).library.find(content_id, content_type)
}

/// `toggleSaved` routed to MDBList: the current membership with the watchlist flipped
/// (`toggledDefaultMembership`), applied for the current profile (`applyMembership`).
pub(crate) async fn toggle_saved(
    app: &AppHandle,
    api: &Arc<ApiState>,
    item: &LibraryItem,
) -> Result<(), String> {
    let bound = bound(app, api);
    let mut membership: IndexMap<String, bool> = bound.library.membership(item).await.map_err(failure)?;
    let watchlist = membership.get(MDBLIST_WATCHLIST_KEY).copied() != Some(true);
    membership.insert(MDBLIST_WATCHLIST_KEY.to_string(), watchlist);
    if bound.sync.current_scope().map_err(failure)?.profile_id != api.profile() {
        return Err("MDBList profile changed".into());
    }
    bound
        .library
        .apply_membership_changes(item, &membership)
        .await
        .map_err(failure)
}

fn failure(error: nuvio_trackers::mdblist::MdbListError) -> String {
    error.message().to_string()
}

/// `LibraryListManagementButton`'s `errorMessage`: the `mdbListMessageResource` i18n key, which
/// the Manage Lists dialog shows with `t()` (`LibraryListManagementButton.kt:47-48`). The
/// `CancellationException` of a changed account is [`LIST_CONTEXT_CHANGED`] instead: upstream
/// restores the draft without an error and dismisses (`LibraryListManagementController.kt:78-85`).
fn list_failure(error: nuvio_trackers::mdblist::MdbListError) -> String {
    if error.is_cancelled() {
        return LIST_CONTEXT_CHANGED.to_string();
    }
    error.message_resource().to_string()
}

/// Rejection of a list write whose `LibraryManagementContext` is no longer the current one; the
/// Manage Lists dialog dismisses itself (`LibraryListManagementController.submit`).
pub(crate) const LIST_CONTEXT_CHANGED: &str = "library_list_context_changed";

/// `LibraryRepository.listManagementContext`: `profileId` and the MDBList account generation
/// while MDBList is the effective library source, else `None` (no list manager).
pub(crate) fn management_context(app: &AppHandle, api: &Arc<ApiState>) -> Option<String> {
    if !is_active(api) {
        return None;
    }
    let scope = bound(app, api).sync.current_scope().ok()?;
    (scope.profile_id == api.profile()).then(|| format!("{}:{}", scope.profile_id, scope.generation))
}

/// `LibraryRepository.listManager(context)`: `check(context == listManagementContext())`.
fn check_context(app: &AppHandle, api: &Arc<ApiState>, context: &str) -> Result<(), String> {
    match management_context(app, api) {
        Some(current) if current == context => Ok(()),
        _ => Err(LIST_CONTEXT_CHANGED.to_string()),
    }
}

/// True while a `prepare` refresh is in flight, so the picker reports `isRefreshing`.
static PREPARING: AtomicBool = AtomicBool::new(false);
static REFRESH_IN_FLIGHT: AtomicBool = AtomicBool::new(false);

/// `MdbListLibraryService.listOptions` + `isRefreshing` for the Library lists picker.
pub(crate) fn list_options(app: &AppHandle, api: &Arc<ApiState>) -> (Vec<MdbListLibraryListOption>, bool) {
    let bound = bound(app, api);
    let (_, is_loading, _) = bound.library.status();
    (
        bound.library.list_options(),
        is_loading || PREPARING.load(Ordering::SeqCst),
    )
}

/// `MdbListLibraryService.prepare`: every click on the Library lists row starts an automatic
/// refresh, even when MDBList is not the Library source; the screens reload when it finishes.
pub(crate) fn prepare(app: &AppHandle, api: &Arc<ApiState>) {
    if PREPARING.swap(true, Ordering::SeqCst) {
        return;
    }
    let app = app.clone();
    let api = Arc::clone(api);
    tauri::async_runtime::spawn(async move {
        refresh(&app, &api, TrackingRefreshIntent::Automatic).await;
        PREPARING.store(false, Ordering::SeqCst);
        // The refresh only notifies on a load status change; the picker also needs the new
        // options and the end of the loading state.
        notify(&app, api.profile());
    });
}

/// `MdbListLibraryService.setListVisibleAsync`: hides or shows a list in the Library and notifies
/// the library screens.
pub(crate) async fn set_list_visible(
    app: &AppHandle,
    api: &Arc<ApiState>,
    key: &str,
    visible: bool,
) -> Result<(), String> {
    let bound = bound(app, api);
    bound
        .library
        .set_list_visible(key, visible)
        .await
        .map_err(failure)?;
    if is_active(api) {
        notify(app, api.profile());
    }
    Ok(())
}

/// `MdbListTrackingLibraryProvider.membership` (`getMembershipSnapshot`): the visible tabs'
/// membership for an item.
pub(crate) async fn membership(
    app: &AppHandle,
    api: &Arc<ApiState>,
    item: &LibraryItem,
) -> Result<IndexMap<String, bool>, String> {
    if !crate::mdblist::is_connected(api) {
        return Ok(IndexMap::new());
    }
    bound(app, api).library.membership(item).await.map_err(failure)
}

/// `MdbListTrackingLibraryProvider.applyMembership` (`applyMembershipChanges`).
pub(crate) async fn apply_membership_changes(
    app: &AppHandle,
    api: &Arc<ApiState>,
    item: &LibraryItem,
    changes: &IndexMap<String, bool>,
) -> Result<(), String> {
    if changes.is_empty() {
        return Ok(());
    }
    bound(app, api)
        .library
        .apply_membership_changes(item, changes)
        .await
        .map_err(failure)?;
    if is_active(api) {
        notify(app, api.profile());
    }
    Ok(())
}

/// `LibraryListManagementButton` / `LibraryListManagementDialog`: the provider's visible tabs.
pub(crate) fn tabs(
    app: &AppHandle,
    api: &Arc<ApiState>,
) -> Vec<nuvio_trackers::tracking_media::TrackingLibraryTab> {
    bound(app, api).library.visible_tabs()
}

fn list_privacy(value: &str) -> Result<nuvio_trackers::tracking_media::LibraryListPrivacy, String> {
    use nuvio_trackers::tracking_media::LibraryListPrivacy;
    match value {
        "PRIVATE" => Ok(LibraryListPrivacy::Private),
        "PUBLIC" => Ok(LibraryListPrivacy::Public),
        "LINK" => Ok(LibraryListPrivacy::Link),
        "FRIENDS" => Ok(LibraryListPrivacy::Friends),
        _ => Err("MDBList supports private and public lists".into()),
    }
}

/// `MdbListLibraryWriter.createList`: creates a static list and notifies the library screens.
pub(crate) async fn create_list(
    app: &AppHandle,
    api: &Arc<ApiState>,
    context: &str,
    name: &str,
    privacy: &str,
) -> Result<(), String> {
    check_context(app, api, context)?;
    let privacy = list_privacy(privacy)?;
    let bound = bound(app, api);
    bound
        .library
        .create_list(name, privacy)
        .await
        .map_err(list_failure)?;
    if is_active(api) {
        notify(app, api.profile());
    }
    Ok(())
}

/// `MdbListLibraryWriter.updateList`: edits a static list's name and privacy.
pub(crate) async fn update_list(
    app: &AppHandle,
    api: &Arc<ApiState>,
    context: &str,
    key: &str,
    name: &str,
    privacy: &str,
) -> Result<(), String> {
    check_context(app, api, context)?;
    let privacy = list_privacy(privacy)?;
    let bound = bound(app, api);
    bound
        .library
        .update_list(key, name, privacy)
        .await
        .map_err(list_failure)?;
    if is_active(api) {
        notify(app, api.profile());
    }
    Ok(())
}

/// `MdbListLibraryWriter.deleteList`: deletes a static list and notifies the library screens.
pub(crate) async fn delete_list(
    app: &AppHandle,
    api: &Arc<ApiState>,
    context: &str,
    key: &str,
) -> Result<(), String> {
    check_context(app, api, context)?;
    let bound = bound(app, api);
    bound.library.delete_list(key).await.map_err(list_failure)?;
    if is_active(api) {
        notify(app, api.profile());
    }
    Ok(())
}

/// `MdbListTrackingLibraryProvider.listSorter` (`observeAddedOrder`/`observeReleaseOrder`): the
/// provider order keys of `list_key` for the library sort option. `Ok(None)` when the option is
/// not a provider order or the list is gone; errors reach the toast in the library screen.
pub(crate) async fn order_keys(
    app: &AppHandle,
    api: &Arc<ApiState>,
    list_key: &str,
    sort_option: &str,
) -> Result<Option<Vec<String>>, String> {
    use nuvio_trackers::mdblist::library::MdbListLibraryOrder;
    if !is_active(api) {
        return Ok(None);
    }
    let (order, descending) = match sort_option {
        "ADDED_DESC" => (MdbListLibraryOrder::Added, true),
        "ADDED_ASC" => (MdbListLibraryOrder::Added, false),
        "RELEASED_DESC" => (MdbListLibraryOrder::Released, true),
        "RELEASED_ASC" => (MdbListLibraryOrder::Released, false),
        _ => return Ok(None),
    };
    let bound = bound(app, api);
    match bound
        .library
        .library_order_keys(list_key, order, descending)
        .await
    {
        Ok(keys) => Ok(keys),
        Err(error) if error.is_cancelled() => Ok(None),
        Err(error) => Err(failure(error)),
    }
}
