//! `LibraryRepository.libraryListTabs` / `getMembershipSnapshot` / `applyMembershipChanges`
//! (`LibraryRepository.kt`, `TrackingListPickerDialog.kt` @ `3bc13a527`): the library lists picker
//! across the local library and the connected Trakt, Simkl and MDBList providers.

use std::collections::HashSet;
use std::sync::Arc;

use indexmap::IndexMap;
use nuvio_core::library::{LibraryItem, LibraryStatusChange, TrackingListStatus, is_server_item_id};
use nuvio_trackers::library_status::LIBRARY_SERIES_TYPES;
use nuvio_trackers::simkl::library::{SIMKL_LIBRARY_STATUS_DEFINITIONS, SIMKL_STATUS_SELECTION_GROUP};
use nuvio_trackers::simkl::models::SimklListStatus;
use nuvio_trackers::tracking::TrackingProviderId;
use nuvio_trackers::tracking_media::{LibraryListPrivacy, TrackingLibraryTab, TrackingLibraryTabKind};
use nuvio_trackers::trakt_library::TraktListType;
use tauri::{AppHandle, Manager};

use crate::api::ApiState;
use crate::auth::ActiveApi;

/// `LOCAL_LIBRARY_STATUS_GROUP`: the Nuvio library is one list per status (upstream PR #3021).
const LOCAL_STATUS_GROUP: &str = "local:status";
/// `library_server_title_unsupported`: media-server titles can only live in the local library.
pub(crate) const LIBRARY_SERVER_TITLE_UNSUPPORTED: &str = "library_server_title_unsupported";

/// `TrackingLibraryTab` with the provider fields the picker needs (`providerId`, `selectionGroup`).
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryListTab {
    pub key: String,
    pub title: String,
    pub provider_id: Option<&'static str>,
    pub provider_name: Option<&'static str>,
    pub kind: TrackingLibraryTabKind,
    pub selection_group: Option<&'static str>,
    pub supported_content_types: Option<Vec<String>>,
    pub is_membership_destination: bool,
    pub description: Option<String>,
    pub privacy: Option<LibraryListPrivacy>,
}

/// `TrackingMembershipResolution` that `wasRewritten`: the provider placed the title in
/// `resolved_list_key` instead of `requested_list_key` (`TrackingLibraryMembership.kt:3-10`). The
/// UI shows `tracking_list_status_rewritten` for the first one (`TrackingMembershipFeedback.kt`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MembershipResolution {
    pub provider_id: &'static str,
    pub requested_list_key: String,
    pub resolved_list_key: String,
}

fn from_tab(
    tab: TrackingLibraryTab,
    provider_id: Option<&'static str>,
    provider_name: Option<&'static str>,
    selection_group: Option<&'static str>,
) -> LibraryListTab {
    LibraryListTab {
        key: tab.key,
        title: tab.title,
        provider_id,
        provider_name,
        kind: tab.kind,
        selection_group,
        supported_content_types: tab.supported_content_types,
        is_membership_destination: tab.is_membership_destination,
        description: tab.description,
        privacy: tab.privacy,
    }
}

/// `localLibraryStatusKey`.
pub(crate) fn local_status_key(status: TrackingListStatus) -> String {
    format!("{LOCAL_STATUS_GROUP}:{}", status.wire_value())
}

/// `isLocalLibraryStatusKey`.
fn is_local_status_key(key: &str) -> bool {
    TrackingListStatus::ALL
        .into_iter()
        .any(|status| local_status_key(status) == key)
}

/// `selectedLocalLibraryStatus`.
fn selected_local_status(desired: &IndexMap<String, bool>) -> Option<TrackingListStatus> {
    TrackingListStatus::ALL
        .into_iter()
        .find(|status| desired.get(&local_status_key(*status)) == Some(&true))
}

/// `localLibraryMembership`.
fn local_membership(current: Option<TrackingListStatus>) -> IndexMap<String, bool> {
    TrackingListStatus::ALL
        .into_iter()
        .map(|status| (local_status_key(status), current == Some(status)))
        .collect()
}

/// `TrackingListStatus.localizedTitle`'s English fallback; the UI translates the key.
fn local_status_title(status: TrackingListStatus) -> &'static str {
    match status {
        TrackingListStatus::Watching => "Watching",
        TrackingListStatus::PlanToWatch => "Plan to Watch",
        TrackingListStatus::OnHold => "On Hold",
        TrackingListStatus::Completed => "Completed",
        TrackingListStatus::Dropped => "Dropped",
    }
}

/// `localLibraryStatusTabs`: Watching and On Hold are for series only.
fn local_tabs() -> Vec<LibraryListTab> {
    TrackingListStatus::ALL
        .into_iter()
        .map(|status| LibraryListTab {
            key: local_status_key(status),
            title: local_status_title(status).into(),
            provider_id: None,
            provider_name: None,
            kind: if status == TrackingListStatus::PlanToWatch {
                TrackingLibraryTabKind::Watchlist
            } else {
                TrackingLibraryTabKind::Status
            },
            selection_group: Some(LOCAL_STATUS_GROUP),
            supported_content_types: matches!(
                status,
                TrackingListStatus::Watching | TrackingListStatus::OnHold
            )
            .then(|| {
                LIBRARY_SERIES_TYPES
                    .iter()
                    .map(|kind| (*kind).to_string())
                    .collect()
            }),
            is_membership_destination: true,
            description: None,
            privacy: None,
        })
        .collect()
}

/// The saved item of this title in the active profile's Nuvio library.
pub(crate) fn local_item(api: &ApiState, kind: &str, id: &str) -> Result<Option<LibraryItem>, String> {
    let key = format!("{kind}:{id}");
    Ok(api
        .database()
        .load_library(api.profile())
        .map_err(|error| error.to_string())?
        .into_iter()
        .find(|item| item.key() == key))
}

async fn trakt_tabs(app: &AppHandle, api: &Arc<ApiState>) -> Vec<LibraryListTab> {
    if !crate::trakt::is_connected(api) {
        return Vec::new();
    }
    let library = app.state::<crate::trakt_library::TraktLibrary>();
    library
        .snapshot(api)
        .list_tabs
        .into_iter()
        .map(|tab| LibraryListTab {
            key: tab.key,
            title: tab.title,
            provider_id: Some(TrackingProviderId::Trakt.storage_id()),
            provider_name: Some("Trakt"),
            kind: match tab.kind {
                TraktListType::Watchlist => TrackingLibraryTabKind::Watchlist,
                TraktListType::Personal => TrackingLibraryTabKind::Personal,
            },
            selection_group: None,
            supported_content_types: None,
            is_membership_destination: true,
            description: None,
            privacy: None,
        })
        .collect()
}

fn simkl_tabs(api: &ApiState) -> Vec<LibraryListTab> {
    if !crate::simkl::is_connected(api) {
        return Vec::new();
    }
    SIMKL_LIBRARY_STATUS_DEFINITIONS
        .iter()
        .map(|definition| LibraryListTab {
            key: definition.key.into(),
            title: definition.title.into(),
            provider_id: Some(TrackingProviderId::Simkl.storage_id()),
            provider_name: Some("Simkl"),
            kind: if definition.status == SimklListStatus::PlanToWatch {
                TrackingLibraryTabKind::Watchlist
            } else {
                TrackingLibraryTabKind::Status
            },
            selection_group: Some(SIMKL_STATUS_SELECTION_GROUP),
            supported_content_types: Some(
                definition
                    .supported_content_types
                    .iter()
                    .map(|value| (*value).to_string())
                    .collect(),
            ),
            is_membership_destination: definition.is_membership_destination,
            description: None,
            privacy: None,
        })
        .collect()
}

fn mdblist_tabs(app: &AppHandle, api: &Arc<ApiState>) -> Vec<LibraryListTab> {
    if !crate::mdblist::is_connected(api) {
        return Vec::new();
    }
    crate::mdblist_library::tabs(app, api)
        .into_iter()
        .map(|tab| {
            from_tab(
                tab,
                Some(TrackingProviderId::MdbList.storage_id()),
                Some("MDBList"),
                None,
            )
        })
        .collect()
}

/// `LibraryRepository.libraryListTabs(item)`: the local status lists plus the connected
/// providers' tabs that support the item's type.
pub(crate) async fn list_tabs(
    app: &AppHandle,
    api: &Arc<ApiState>,
    item: Option<&LibraryItem>,
    kind: Option<&str>,
) -> Vec<LibraryListTab> {
    let mut tabs = local_tabs();
    if is_server_item(item) {
        return filter_tabs_for_item(tabs, item, kind);
    }
    tabs.extend(trakt_tabs(app, api).await);
    tabs.extend(simkl_tabs(api));
    tabs.extend(mdblist_tabs(app, api));
    filter_tabs_for_item(tabs, item, kind)
}

fn is_server_item(item: Option<&LibraryItem>) -> bool {
    item.is_some_and(|item| is_server_item_id(Some(&item.id)))
}

fn filter_tabs_for_item(
    mut tabs: Vec<LibraryListTab>,
    item: Option<&LibraryItem>,
    kind: Option<&str>,
) -> Vec<LibraryListTab> {
    if is_server_item(item) {
        tabs.retain(|tab| tab.provider_id.is_none());
    }
    let kind = kind.or_else(|| item.map(|item| item.kind.as_str()));
    if let Some(kind) = kind {
        tabs.retain(|tab| {
            tab.supported_content_types
                .as_ref()
                .is_none_or(|types| types.iter().any(|supported| supported.eq_ignore_ascii_case(kind)))
        });
    }
    tabs
}

/// `LibraryRepository.getMembershipSnapshot(item)`: the local membership followed by each
/// connected provider's membership.
pub(crate) async fn membership_snapshot(
    app: &AppHandle,
    api: &Arc<ApiState>,
    item: &LibraryItem,
) -> Result<IndexMap<String, bool>, String> {
    let local = local_item(api, &item.kind, &item.id)?.map(|item| item.effective_status());
    let mut memberships = local_membership(local);
    if is_server_item_id(Some(&item.id)) {
        return Ok(memberships);
    }
    if crate::trakt::is_connected(api) {
        let library = app.state::<crate::trakt_library::TraktLibrary>();
        for (key, value) in library.membership(app, api, item).await {
            memberships.insert(key, value);
        }
    }
    if crate::simkl::is_connected(api) {
        for (key, value) in crate::simkl_library::membership(app, api, item) {
            memberships.insert(key, value);
        }
    }
    if crate::mdblist::is_connected(api) {
        for (key, value) in crate::mdblist_library::membership(app, api, item).await? {
            memberships.insert(key, value);
        }
    }
    Ok(memberships)
}

/// `LibraryRepository.isSaved` for the active library source.
fn saved_state(app: &AppHandle, api: &Arc<ApiState>, item: &LibraryItem) -> Result<bool, String> {
    if crate::trakt_library::is_active(api) {
        return Ok(app
            .state::<crate::trakt_library::TraktLibrary>()
            .snapshot(api)
            .contains(&item.id, Some(&item.kind)));
    }
    if crate::mdblist_library::is_active(api) {
        return Ok(crate::mdblist_library::contains(
            app,
            api,
            &item.id,
            Some(&item.kind),
        ));
    }
    if crate::simkl_library::is_active(api) {
        return Ok(crate::simkl_library::contains(
            app,
            api,
            &item.id,
            Some(&item.kind),
        ));
    }
    api.database()
        .is_in_library(api.profile(), &item.kind, &item.id)
        .map_err(|error| error.to_string())
}

/// `LibraryRepository.applyMembershipChanges`: updates the local library and every connected
/// provider that owns a changed list. The Simkl removal confirmation is checked before anything
/// is written, like the upstream `requiredRemovalConfirmations` step.
pub(crate) async fn apply_membership(
    app: &AppHandle,
    api: &Arc<ApiState>,
    item: &LibraryItem,
    desired: &IndexMap<String, bool>,
    confirmed_removal_providers: &[String],
) -> Result<Vec<MembershipResolution>, String> {
    apply_membership_inner(app, api, item, desired, confirmed_removal_providers, true, true).await
}

/// `LibraryRepository.removeFromList`: clears only `list_key` (the Nuvio library for a status
/// key, otherwise the provider owning the list), without touching the other providers.
pub(crate) async fn remove_from_list(
    app: &AppHandle,
    api: &Arc<ApiState>,
    item: &LibraryItem,
    list_key: &str,
    confirmed_removal_providers: &[String],
) -> Result<(), String> {
    if is_local_status_key(list_key) {
        let current = local_item(api, &item.kind, &item.id)?.map(|item| item.effective_status());
        let mut desired = local_membership(current);
        desired.insert(list_key.to_string(), false);
        return apply_membership_inner(app, api, item, &desired, confirmed_removal_providers, true, true)
            .await
            .map(drop);
    }
    let tabs = list_tabs(app, api, Some(item), None).await;
    let Some(provider_id) = tabs
        .iter()
        .find(|tab| tab.key == list_key)
        .and_then(|tab| tab.provider_id)
    else {
        // `targetProvider == null`: no provider owns the list and the local library is untouched.
        return Ok(());
    };
    let mut desired = provider_membership(app, api, item, provider_id).await?;
    desired.insert(list_key.to_string(), false);
    apply_membership_inner(app, api, item, &desired, confirmed_removal_providers, false, true)
        .await
        .map(drop)
}

async fn provider_membership(
    app: &AppHandle,
    api: &Arc<ApiState>,
    item: &LibraryItem,
    provider_id: &str,
) -> Result<IndexMap<String, bool>, String> {
    if provider_id == TrackingProviderId::Trakt.storage_id() {
        let library = app.state::<crate::trakt_library::TraktLibrary>();
        return Ok(library.membership(app, api, item).await);
    }
    if provider_id == TrackingProviderId::Simkl.storage_id() {
        return Ok(crate::simkl_library::membership(app, api, item));
    }
    if provider_id == TrackingProviderId::MdbList.storage_id() {
        return crate::mdblist_library::membership(app, api, item).await;
    }
    Ok(IndexMap::new())
}

async fn apply_membership_inner(
    app: &AppHandle,
    api: &Arc<ApiState>,
    item: &LibraryItem,
    desired: &IndexMap<String, bool>,
    confirmed_removal_providers: &[String],
    update_local: bool,
    dispatch_addon_event: bool,
) -> Result<Vec<MembershipResolution>, String> {
    let tabs = list_tabs(app, api, None, None).await;
    let keys_of = |provider: TrackingProviderId| -> HashSet<String> {
        tabs.iter()
            .filter(|tab| tab.provider_id == Some(provider.storage_id()))
            .map(|tab| tab.key.clone())
            .collect()
    };
    let filtered = |keys: &HashSet<String>| -> IndexMap<String, bool> {
        desired
            .iter()
            .filter(|(key, _)| keys.contains(*key))
            .map(|(key, value)| (key.clone(), *value))
            .collect()
    };
    let trakt_desired = filtered(&keys_of(TrackingProviderId::Trakt));
    let simkl_desired = filtered(&keys_of(TrackingProviderId::Simkl));
    let mdblist_desired = filtered(&keys_of(TrackingProviderId::MdbList));

    validate_server_item_membership(item, [&trakt_desired, &simkl_desired, &mdblist_desired])?;
    let (trakt_desired, simkl_desired, mdblist_desired) = if is_server_item_id(Some(&item.id)) {
        (IndexMap::new(), IndexMap::new(), IndexMap::new())
    } else {
        (trakt_desired, simkl_desired, mdblist_desired)
    };

    // `provider.membershipRemovalConfirmation(item, providerMembership)`: only Simkl asks today.
    if !simkl_desired.is_empty() && crate::simkl::is_connected(api) {
        let removes_status = simkl_desired.values().all(|desired| !*desired)
            && crate::simkl_library::membership(app, api, item)
                .iter()
                .any(|(key, selected)| *selected && key.starts_with(SIMKL_STATUS_KEY_PREFIX));
        if removes_status
            && !confirmed_removal_providers
                .iter()
                .any(|provider| provider == TrackingProviderId::Simkl.storage_id())
            && crate::simkl_library::removal_needs_confirmation(app, api, item)
        {
            return Err(format!(
                "{}{}",
                crate::api::REMOVAL_CONFIRMATION_REQUIRED,
                TrackingProviderId::Simkl.storage_id()
            ));
        }
    }

    let saved_before = saved_state(app, api, item)?;
    if update_local && desired.keys().any(|key| is_local_status_key(key)) {
        apply_local_status(api, item, selected_local_status(desired))?;
    }

    let mut first_failure: Option<String> = None;
    let mut rewrites: Vec<MembershipResolution> = Vec::new();
    if !trakt_desired.is_empty() && crate::trakt::is_connected(api) {
        let library = app.state::<crate::trakt_library::TraktLibrary>();
        if let Err(error) = library
            .apply_membership_changes(app, api, item, &trakt_desired)
            .await
        {
            first_failure = first_failure.or(Some(error));
        }
    }
    if !simkl_desired.is_empty() && crate::simkl::is_connected(api) {
        let confirmed = confirmed_removal_providers
            .iter()
            .any(|provider| provider == TrackingProviderId::Simkl.storage_id());
        match crate::simkl_library::apply_membership(app, api, item, &simkl_desired, confirmed).await {
            Ok(resolution) => rewrites.extend(resolution),
            Err(error) => first_failure = first_failure.or(Some(error)),
        }
    }
    if !mdblist_desired.is_empty()
        && crate::mdblist::is_connected(api)
        && let Err(error) =
            crate::mdblist_library::apply_membership_changes(app, api, item, &mdblist_desired).await
    {
        first_failure = first_failure.or(Some(error));
    }

    // `withAddonLibraryEvent`: `applyMembershipChanges` and `removeFromList` both wrap their
    // internal call with the addon library event.
    let saved_after = saved_state(app, api, item)?;
    if dispatch_addon_event && saved_before != saved_after {
        crate::addon_events::dispatch_library(
            app,
            &item.kind,
            &item.id,
            if saved_after {
                nuvio_addons::events::AddonLibraryAction::LibraryAdd
            } else {
                nuvio_addons::events::AddonLibraryAction::LibraryRemove
            },
        );
    }
    match first_failure {
        Some(error) => Err(error),
        None => Ok(rewrites),
    }
}

/// `applyLocalStatus`: no status removes the title, a new one is saved with it, a saved one
/// moves to it.
fn apply_local_status(
    api: &Arc<ApiState>,
    item: &LibraryItem,
    status: Option<TrackingListStatus>,
) -> Result<(), String> {
    let existing = local_item(api, &item.kind, &item.id)?;
    if existing.as_ref().map(LibraryItem::effective_status) == status {
        return Ok(());
    }
    match (status, existing) {
        (None, _) => {
            api.database()
                .remove_library_item(api.profile(), &item.kind, &item.id)
                .map_err(|error| error.to_string())?;
        }
        (Some(status), None) => {
            let mut item = item.clone();
            item.saved_at_epoch_ms = nuvio_core::release_date::now_epoch_ms();
            item.status = Some(status);
            item.status_updated_at = 0;
            api.database()
                .upsert_library_item(api.profile(), &item)
                .map_err(|error| error.to_string())?;
        }
        (Some(status), Some(existing)) => {
            let change = LibraryStatusChange {
                content_id: existing.id,
                content_type: existing.kind,
                status,
                status_updated_at: nuvio_core::release_date::now_epoch_ms()
                    .max(existing.status_updated_at + 1),
            };
            api.database()
                .set_library_statuses(api.profile(), &[change])
                .map_err(|error| error.to_string())?;
        }
    }
    api.notify(crate::api::Change::Library);
    Ok(())
}

/// Upstream refuses any provider membership change for a media-server title
/// (`LibraryRepository.kt:513-516`); provider lists are not offered and provider writes are
/// skipped.
fn validate_server_item_membership(
    item: &LibraryItem,
    provider_desired: [&IndexMap<String, bool>; 3],
) -> Result<(), String> {
    if is_server_item_id(Some(&item.id))
        && provider_desired
            .iter()
            .any(|membership| membership.values().any(|desired| *desired))
    {
        return Err(LIBRARY_SERVER_TITLE_UNSUPPORTED.into());
    }
    Ok(())
}

const SIMKL_STATUS_KEY_PREFIX: &str = "simkl:status:";

/// `LibraryMembershipLookup` per active library source: keys `type|contentId` and aliases.
#[tauri::command]
pub async fn library_membership_lookup(
    app: tauri::AppHandle,
    state: ActiveApi,
) -> Result<Vec<String>, String> {
    let shared = state.shared();
    let items = crate::api::library_items(&app, &state)?;
    let mut keys = std::collections::HashSet::new();
    for item in items {
        let kind = item.kind.to_lowercase();
        keys.insert(format!("{kind}|{}", item.id.to_lowercase()));
        if let Some(imdb) = item.imdb_id.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
            keys.insert(format!("{kind}|{}", imdb.to_lowercase()));
        }
        if let Some(tmdb) = item.tmdb_id {
            keys.insert(format!("{kind}|{tmdb}"));
        }
        if let Some(provider_id) = item
            .tracking_provider_item_id
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            keys.insert(format!("{kind}|{}", provider_id.to_lowercase()));
        }
    }
    if crate::simkl_library::is_active(&shared) {
        keys.extend(crate::simkl_library::membership_lookup(&app, &shared));
    }
    let mut out: Vec<String> = keys.into_iter().collect();
    out.sort();
    Ok(out)
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct LibraryMembershipQuery {
    pub id: String,
    pub kind: String,
}

fn active_contains(
    app: &tauri::AppHandle,
    api: &Arc<ApiState>,
    id: &str,
    kind: &str,
) -> Result<bool, String> {
    if crate::trakt_library::is_active(api) {
        return Ok(app
            .state::<crate::trakt_library::TraktLibrary>()
            .snapshot(api)
            .contains(id, Some(kind)));
    }
    if crate::mdblist_library::is_active(api) {
        return Ok(crate::mdblist_library::contains(app, api, id, Some(kind)));
    }
    if crate::simkl_library::is_active(api) {
        return Ok(crate::simkl_library::contains(app, api, id, Some(kind)));
    }
    api.database()
        .is_in_library(api.profile(), kind, id)
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn library_membership_contains_many(
    app: tauri::AppHandle,
    state: ActiveApi,
    items: Vec<LibraryMembershipQuery>,
) -> Result<std::collections::HashMap<String, bool>, String> {
    let api = state.shared();
    let mut out = std::collections::HashMap::new();
    for item in items {
        let saved = active_contains(&app, &api, &item.id, &item.kind)?;
        out.insert(
            format!("{}|{}", item.kind.to_lowercase(), item.id.to_lowercase()),
            saved,
        );
    }
    Ok(out)
}

/// Provider `membershipLookup`: ask the ACTIVE library source's own contains implementation.
#[tauri::command]
pub async fn library_membership_contains(
    app: tauri::AppHandle,
    state: ActiveApi,
    id: String,
    kind: String,
) -> Result<bool, String> {
    active_contains(&app, &state.shared(), &id, &kind)
}

/// `LibraryRepository.libraryListTabs(item)`.
#[tauri::command]
pub async fn library_list_tabs(
    app: tauri::AppHandle,
    state: ActiveApi,
    kind: Option<String>,
    item: Option<LibraryItem>,
) -> Result<Vec<LibraryListTab>, String> {
    Ok(list_tabs(&app, &state.shared(), item.as_ref(), kind.as_deref()).await)
}

/// `LibraryRepository.getMembershipSnapshot(item)`.
#[tauri::command]
pub async fn library_membership_snapshot(
    app: tauri::AppHandle,
    state: ActiveApi,
    item: LibraryItem,
) -> Result<IndexMap<String, bool>, String> {
    membership_snapshot(&app, &state.shared(), &item).await
}

/// `LibraryRepository.applyMembershipChanges` for the library lists picker.
#[tauri::command]
pub async fn library_apply_membership(
    app: tauri::AppHandle,
    state: ActiveApi,
    item: LibraryItem,
    desired_membership: IndexMap<String, bool>,
    confirmed_removal_providers: Option<Vec<String>>,
) -> Result<Vec<MembershipResolution>, String> {
    let confirmed = confirmed_removal_providers.unwrap_or_default();
    let rewrites = apply_membership(&app, &state.shared(), &item, &desired_membership, &confirmed).await?;
    crate::api::emit_library_changed(&app);
    Ok(rewrites)
}

/// `LibraryRepository.removeFromList` for a poster on a Library shelf or grid.
#[tauri::command]
pub async fn library_remove_from_list(
    app: tauri::AppHandle,
    state: ActiveApi,
    item: LibraryItem,
    list_key: String,
    confirmed_removal_providers: Option<Vec<String>>,
) -> Result<(), String> {
    let confirmed = confirmed_removal_providers.unwrap_or_default();
    remove_from_list(&app, &state.shared(), &item, &list_key, &confirmed).await?;
    crate::api::emit_library_changed(&app);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn provider_tab() -> LibraryListTab {
        LibraryListTab {
            key: "simkl:status:plantowatch".into(),
            title: "Plan to Watch".into(),
            provider_id: Some(TrackingProviderId::Simkl.storage_id()),
            provider_name: Some("Simkl"),
            kind: TrackingLibraryTabKind::Watchlist,
            selection_group: Some(SIMKL_STATUS_SELECTION_GROUP),
            supported_content_types: Some(vec!["movie".into(), "series".into()]),
            is_membership_destination: true,
            description: None,
            privacy: None,
        }
    }

    #[test]
    fn server_item_membership_is_local_only() {
        let item = LibraryItem {
            id: "srv1:c2VydmVyOml0ZW0".into(),
            kind: "movie".into(),
            name: "Example Movie".into(),
            ..LibraryItem::default()
        };
        let mut all = local_tabs();
        all.push(provider_tab());
        let tabs = filter_tabs_for_item(all, Some(&item), None);
        // A movie: the three status lists that are not for series only, all local.
        assert_eq!(
            tabs.iter().map(|tab| tab.key.as_str()).collect::<Vec<_>>(),
            [
                "local:status:plantowatch",
                "local:status:completed",
                "local:status:dropped"
            ]
        );
        assert!(tabs.iter().all(|tab| tab.provider_id.is_none()));

        let mut provider_desired = IndexMap::new();
        provider_desired.insert("simkl:status:plantowatch".to_string(), true);
        let empty = IndexMap::new();
        assert_eq!(
            validate_server_item_membership(&item, [&empty, &provider_desired, &empty]),
            Err(LIBRARY_SERVER_TITLE_UNSUPPORTED.to_string())
        );
        let mut provider_false = IndexMap::new();
        provider_false.insert("simkl:status:plantowatch".to_string(), false);
        assert!(validate_server_item_membership(&item, [&empty, &provider_false, &empty]).is_ok());

        let normal = LibraryItem {
            id: "tt0000001".into(),
            kind: "movie".into(),
            name: "Example Movie".into(),
            ..LibraryItem::default()
        };
        assert!(validate_server_item_membership(&normal, [&empty, &provider_desired, &empty]).is_ok());
    }
}
