//! `TraktLibraryRepository` + `TraktTrackingLibraryProvider`: the Trakt watchlist and personal
//! lists as the library source. The state is per profile, restored from `trakt_library` and
//! refreshed from Trakt (60 s snapshot window, 10 s for forced refreshes, list tabs cached
//! 60 s); membership changes are applied optimistically and rolled back on failure. The rules
//! live in `nuvio_trackers::trakt_library`.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use futures::StreamExt;
use indexmap::IndexMap;
use nuvio_core::library::LibraryItem;
use nuvio_trackers::tracking::{LibrarySourceMode, TrackingProviderId, effective_library_source_mode};
use nuvio_trackers::trakt::TraktClient;
use nuvio_trackers::trakt_library::{
    FORCE_REFRESH_DEDUP_MS, LIST_FETCH_CONCURRENCY, LIST_TABS_CACHE_TTL_MS, PERSONAL_LIST_PREFIX,
    SNAPSHOT_CACHE_TTL_MS, StoredTraktLibraryPayload, TRAKT_ERROR_ADD_LIST_FAILED,
    TRAKT_ERROR_ADD_WATCHLIST_FAILED, TRAKT_ERROR_EMPTY_RESPONSE, TRAKT_ERROR_REQUEST_FAILED,
    TRAKT_LIBRARY_STORAGE_KEY, TraktLibraryUiState, TraktListItemDto, TraktListTab, TraktListType,
    WATCHLIST_KEY, apply_optimistic_membership_changes, build_mutation_body, build_sort_query,
    error_message_for_status, is_last_page, is_successful_add_response, load_error_message, parse_list_items,
    parse_personal_lists, personal_list_items, personal_list_path, rebuild_ui_state,
    toggled_watchlist_membership, watchlist_items, watchlist_path, watchlist_tab,
};
use nuvio_trackers::trakt_progress::TraktRawResponse as RawResponse;
use tauri::{AppHandle, Emitter, Manager};

use crate::api::ApiState;

const MAX_RESPONSE_BYTES: usize = nuvio_trackers::trakt_progress::TRAKT_WATCHED_MAX_RESPONSE_BODY_BYTES;

#[derive(Default)]
struct Inner {
    owner: Weak<ApiState>,
    profile: i32,
    /// `profileGeneration`: a request started before a profile change, a sign-in or a sign-out
    /// never publishes or stores its answer.
    generation: u64,
    /// `storedContent`.
    stored: Option<StoredTraktLibraryPayload>,
    loaded: bool,
    state: TraktLibraryUiState,
    last_refresh_at_ms: i64,
    last_list_tabs_refresh_at_ms: i64,
    /// The last automatic attempt: the screen reloads on every publish, so a failing source
    /// is not retried by its own error notification (port guard).
    last_attempt_at_ms: i64,
}

/// The profile and generation a request belongs to.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Scope {
    profile: i32,
    generation: u64,
}

impl Inner {
    fn scope(&self) -> Scope {
        Scope {
            profile: self.profile,
            generation: self.generation,
        }
    }
}

#[derive(Default)]
pub struct TraktLibrary {
    inner: Mutex<Inner>,
    /// `refreshMutex`: one refresh at a time.
    refresh: tokio::sync::Mutex<()>,
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as i64)
}

/// `activeLibraryProvider()` is Trakt: the effective library source with the Trakt session.
pub fn is_active(api: &ApiState) -> bool {
    let settings = crate::tracking::load_settings(api);
    effective_library_source_mode(settings.library_source_mode, |provider| {
        provider == TrackingProviderId::Trakt && crate::trakt::is_connected(api)
    }) == LibrarySourceMode::Trakt
}

/// The library screens reload on the same signal a cloud library pull sends.
fn notify(app: &AppHandle, profile: i32) {
    let _ = app.emit(
        "cloud-sync",
        serde_json::json!({ "profile": profile, "addons": false, "library": true, "home": false, "settings": false }),
    );
    crate::api::emit_library_changed(app);
}

impl TraktLibrary {
    pub(crate) fn memory_stats(&self) -> Vec<(&'static str, usize, usize)> {
        let inner = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (entries, bytes) = inner.state.memory_stats();
        vec![("trakt.library.snapshot", entries, bytes)]
    }

    /// `ensureLoaded` / `onProfileChanged`: a new profile or account starts from its stored
    /// snapshot.
    fn state(&self, api: &Arc<ApiState>) -> MutexGuard<'_, Inner> {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let owner = Arc::downgrade(api);
        let profile = api.profile();
        if !inner.loaded || inner.profile != profile || !inner.owner.ptr_eq(&owner) {
            *inner = Inner {
                owner,
                profile,
                generation: inner.generation + 1,
                loaded: true,
                ..Inner::default()
            };
            // `loadSnapshotFromDisk`.
            inner.stored = api
                .get_setting(TRAKT_LIBRARY_STORAGE_KEY)
                .ok()
                .flatten()
                .and_then(|raw| StoredTraktLibraryPayload::decode(&raw));
            if let Some(payload) = &inner.stored {
                inner.state = rebuild_ui_state(payload.list_tabs.clone(), &payload.entries_by_list);
            }
        }
        inner
    }

    pub fn snapshot(&self, api: &Arc<ApiState>) -> TraktLibraryUiState {
        self.state(api).state.clone()
    }

    fn publish(&self, app: &AppHandle, api: &Arc<ApiState>, scope: Scope, state: TraktLibraryUiState) {
        let mut inner = self.state(api);
        if inner.scope() != scope {
            return;
        }
        inner.state = state;
        drop(inner);
        notify(app, scope.profile);
    }

    /// `persistSnapshot`: the library of `scope`, when it is not what is stored already.
    fn persist(&self, api: &Arc<ApiState>, scope: Scope, state: &TraktLibraryUiState) {
        let mut inner = self.state(api);
        let content = StoredTraktLibraryPayload::from_state(state);
        if inner.scope() != scope || inner.stored.as_ref() == Some(&content) {
            return;
        }
        if let Ok(raw) = serde_json::to_string(&content)
            && api.set_setting(TRAKT_LIBRARY_STORAGE_KEY, &raw).is_ok()
        {
            inner.stored = Some(content);
        }
    }

    /// `clearCurrentProfile`: a sign-in or sign-out of `profile` drops its stored library.
    pub fn clear_profile(&self, api: &Arc<ApiState>, profile: i32) {
        let key = nuvio_storage::profile_setting_key(TRAKT_LIBRARY_STORAGE_KEY, profile);
        let mut inner = self.state(api);
        let _ = api.database().set_setting(&key, "");
        if inner.profile == profile {
            *inner = Inner {
                owner: inner.owner.clone(),
                profile,
                generation: inner.generation + 1,
                loaded: true,
                ..Inner::default()
            };
        }
    }

    /// `refreshNow` (`force`) / `ensureFresh`. An automatic refresh does not wait behind a
    /// running one.
    pub async fn refresh(&self, app: &AppHandle, api: &Arc<ApiState>, force: bool) {
        let _guard = if force {
            self.refresh.lock().await
        } else {
            match self.refresh.try_lock() {
                Ok(guard) => guard,
                Err(_) => return,
            }
        };
        self.refresh_once(app, api, force).await;
    }

    async fn refresh_once(&self, app: &AppHandle, api: &Arc<ApiState>, force: bool) {
        let now = now_ms();
        let window = if force {
            FORCE_REFRESH_DEDUP_MS
        } else {
            SNAPSHOT_CACHE_TTL_MS
        };
        let (scope, current) = {
            let mut inner = self.state(api);
            if inner.state.has_loaded
                && inner.state.error_message.is_none()
                && now - inner.last_refresh_at_ms <= window
            {
                return;
            }
            if !force
                && inner.state.error_message.is_some()
                && now - inner.last_attempt_at_ms <= FORCE_REFRESH_DEDUP_MS
            {
                return;
            }
            inner.last_attempt_at_ms = now;
            (inner.scope(), inner.state.clone())
        };
        let Some((client, token)) = crate::trakt::authorized_client_with_app(app, api).await else {
            let mut inner = self.state(api);
            inner.state = TraktLibraryUiState::default();
            inner.last_refresh_at_ms = 0;
            inner.last_list_tabs_refresh_at_ms = 0;
            return;
        };
        self.publish(
            app,
            api,
            scope,
            TraktLibraryUiState {
                is_loading: true,
                error_message: None,
                ..current
            },
        );
        let fetched = self.fetch_snapshot(app, api, scope, &client, &token).await;
        if self.state(api).scope() != scope {
            return;
        }
        match fetched {
            Ok(snapshot) => {
                self.publish(app, api, scope, snapshot.clone());
                self.persist(api, scope, &snapshot);
                self.state(api).last_refresh_at_ms = now;
            }
            Err(error) => {
                log::warn!("Failed to refresh Trakt library: {error}");
                let mut state = self.snapshot(api);
                state.is_loading = false;
                state.has_loaded = true;
                state.error_message = Some(load_error_message(&error));
                self.publish(app, api, scope, state);
            }
        }
    }

    /// `fetchSnapshot`: the tabs (cached 60 s), then the watchlist and the personal lists,
    /// publishing each list as it arrives.
    async fn fetch_snapshot(
        &self,
        app: &AppHandle,
        api: &Arc<ApiState>,
        scope: Scope,
        client: &TraktClient,
        token: &str,
    ) -> Result<TraktLibraryUiState, String> {
        let now = now_ms();
        let cached_tabs = {
            let inner = self.state(api);
            (!inner.state.list_tabs.is_empty()
                && now - inner.last_list_tabs_refresh_at_ms <= LIST_TABS_CACHE_TTL_MS)
                .then(|| inner.state.list_tabs.clone())
        };
        let tabs = match cached_tabs {
            Some(tabs) => tabs,
            None => {
                let tabs = fetch_list_tabs(api, client, token).await?;
                self.state(api).last_list_tabs_refresh_at_ms = now;
                tabs
            }
        };
        let mut entries: IndexMap<String, Vec<LibraryItem>> =
            tabs.iter().map(|tab| (tab.key.clone(), Vec::new())).collect();
        let personal: Vec<TraktListTab> = tabs
            .iter()
            .filter(|tab| tab.kind == TraktListType::Personal)
            .cloned()
            .collect();
        let mut jobs =
            futures::stream::iter(std::iter::once(None).chain(personal.into_iter().map(Some)).map(
                |tab| async move {
                    match tab {
                        None => (
                            WATCHLIST_KEY.to_owned(),
                            fetch_watchlist_items(api, client, token).await,
                        ),
                        Some(tab) => {
                            let items = if tab.list_id().trim().is_empty() {
                                Ok(Vec::new())
                            } else {
                                fetch_personal_list_items(api, client, token, &tab).await
                            };
                            (tab.key, items)
                        }
                    }
                },
            ))
            .buffer_unordered(LIST_FETCH_CONCURRENCY);
        while let Some((key, items)) = jobs.next().await {
            entries.insert(key, items?);
            let mut partial = rebuild_ui_state(tabs.clone(), &entries);
            partial.is_loading = true;
            self.publish(app, api, scope, partial);
        }
        Ok(rebuild_ui_state(tabs, &entries))
    }

    /// `getMembershipSnapshot`.
    pub async fn membership(
        &self,
        app: &AppHandle,
        api: &Arc<ApiState>,
        item: &LibraryItem,
    ) -> IndexMap<String, bool> {
        if crate::trakt::is_connected(api) {
            self.refresh(app, api, false).await;
        }
        self.state(api).state.membership(item)
    }

    /// `toggleSaved` with the Trakt source: `toggledDefaultMembership` flips the watchlist.
    pub async fn toggle_saved(
        &self,
        app: &AppHandle,
        api: &Arc<ApiState>,
        item: &LibraryItem,
    ) -> Result<(), String> {
        let current = self.membership(app, api, item).await;
        let has_watchlist = self
            .state(api)
            .state
            .list_tabs
            .iter()
            .any(|tab| tab.kind == TraktListType::Watchlist && tab.key == WATCHLIST_KEY);
        if !has_watchlist {
            return Ok(());
        }
        let desired = toggled_watchlist_membership(&current, WATCHLIST_KEY);
        self.apply_membership_changes(app, api, item, &desired).await
    }

    /// `applyMembershipChanges`: optimistic, rolled back when a request fails.
    pub async fn apply_membership_changes(
        &self,
        app: &AppHandle,
        api: &Arc<ApiState>,
        item: &LibraryItem,
        desired: &IndexMap<String, bool>,
    ) -> Result<(), String> {
        let Some((client, token)) = crate::trakt::authorized_client_with_app(app, api).await else {
            return Ok(());
        };
        self.refresh(app, api, false).await;
        let current = self.membership(app, api, item).await;
        let mut keys: Vec<String> = current.keys().cloned().collect();
        for key in desired.keys() {
            if !keys.contains(key) {
                keys.push(key.clone());
            }
        }
        let (scope, previous) = {
            let inner = self.state(api);
            (inner.scope(), inner.state.clone())
        };
        self.publish(
            app,
            api,
            scope,
            apply_optimistic_membership_changes(&previous, item, desired, now_ms()),
        );
        let result = async {
            for key in keys {
                let before = current.get(&key) == Some(&true);
                let after = desired.get(&key) == Some(&true);
                if before == after {
                    continue;
                }
                if key == WATCHLIST_KEY {
                    let path = if after {
                        "/sync/watchlist"
                    } else {
                        "/sync/watchlist/remove"
                    };
                    mutate(
                        api,
                        &client,
                        &token,
                        path,
                        item,
                        after.then_some(TRAKT_ERROR_ADD_WATCHLIST_FAILED),
                    )
                    .await?;
                } else {
                    let list_id = key.strip_prefix(PERSONAL_LIST_PREFIX).unwrap_or_default();
                    if list_id.trim().is_empty() {
                        continue;
                    }
                    let path = if after {
                        format!("/users/me/lists/{list_id}/items")
                    } else {
                        format!("/users/me/lists/{list_id}/items/remove")
                    };
                    mutate(
                        api,
                        &client,
                        &token,
                        &path,
                        item,
                        after.then_some(TRAKT_ERROR_ADD_LIST_FAILED),
                    )
                    .await?;
                }
            }
            Ok::<_, String>(())
        }
        .await;
        if result.is_err() {
            self.publish(app, api, scope, previous);
        } else if previous.has_loaded {
            let state = self.snapshot(api);
            self.persist(api, scope, &state);
        }
        result
    }
}

async fn send(
    api: &ApiState,
    client: &TraktClient,
    token: &str,
    method: &str,
    path: &str,
    body: &str,
) -> Result<RawResponse, String> {
    client
        .send_raw_body(
            api.addon_client().http(),
            token,
            method,
            path,
            body,
            MAX_RESPONSE_BYTES,
        )
        .await
}

/// `getJsonResponse`.
async fn get_json(
    api: &ApiState,
    client: &TraktClient,
    token: &str,
    path: &str,
) -> Result<RawResponse, String> {
    let response = send(api, client, token, "GET", path, "").await?;
    if !(200..=299).contains(&response.status) {
        return Err(error_message_for_status(
            response.status,
            TRAKT_ERROR_REQUEST_FAILED,
        ));
    }
    if response.body.trim().is_empty() {
        return Err(TRAKT_ERROR_EMPTY_RESPONSE.into());
    }
    Ok(response)
}

/// `postJson` with the mutation body; an add must report an added or existing item.
async fn mutate(
    api: &ApiState,
    client: &TraktClient,
    token: &str,
    path: &str,
    item: &LibraryItem,
    add_error: Option<&str>,
) -> Result<(), String> {
    let body = build_mutation_body(item)?;
    let response = send(api, client, token, "POST", path, &body).await?;
    if !(200..=299).contains(&response.status) {
        return Err(error_message_for_status(
            response.status,
            TRAKT_ERROR_REQUEST_FAILED,
        ));
    }
    if let Some(add_error) = add_error
        && !is_successful_add_response(&response.body)
    {
        return Err(error_message_for_status(response.status, add_error));
    }
    Ok(())
}

/// `fetchListTabs`: the watchlist, then the personal lists.
async fn fetch_list_tabs(
    api: &ApiState,
    client: &TraktClient,
    token: &str,
) -> Result<Vec<TraktListTab>, String> {
    let response = get_json(api, client, token, "/users/me/lists").await?;
    let mut tabs = vec![watchlist_tab()];
    tabs.extend(parse_personal_lists(&response.body)?);
    Ok(tabs)
}

/// `fetchPagedListItems`.
async fn fetch_paged(
    api: &ApiState,
    client: &TraktClient,
    token: &str,
    path: impl Fn(i32) -> String,
) -> Result<Vec<TraktListItemDto>, String> {
    let mut items = Vec::new();
    let mut page = 1;
    loop {
        let response = get_json(api, client, token, &path(page)).await?;
        let page_items = parse_list_items(&response.body)?;
        let count = page_items.len();
        items.extend(page_items);
        if is_last_page(page, response.header_int("x-pagination-page-count"), count) {
            break;
        }
        page += 1;
    }
    Ok(items)
}

async fn fetch_watchlist_items(
    api: &ApiState,
    client: &TraktClient,
    token: &str,
) -> Result<Vec<LibraryItem>, String> {
    let (movies, shows) = futures::join!(
        fetch_paged(api, client, token, |page| watchlist_path("movies", page)),
        fetch_paged(api, client, token, |page| watchlist_path("shows", page)),
    );
    let mut all = movies?;
    all.extend(shows?);
    Ok(watchlist_items(&all, now_ms()))
}

async fn fetch_personal_list_items(
    api: &ApiState,
    client: &TraktClient,
    token: &str,
    tab: &TraktListTab,
) -> Result<Vec<LibraryItem>, String> {
    let list_id = tab.list_id();
    let sort = build_sort_query(tab.sort_by.as_deref(), tab.sort_how.as_deref());
    let (movies, shows) = futures::join!(
        fetch_paged(api, client, token, |page| personal_list_path(
            &list_id, "movie", page, &sort
        )),
        fetch_paged(api, client, token, |page| personal_list_path(
            &list_id, "show", page, &sort
        )),
    );
    let mut all = movies?;
    all.extend(shows?);
    Ok(personal_list_items(&all, now_ms()))
}

/// `refreshLibraryProviderAsync` for the active source.
pub fn spawn_refresh(app: &AppHandle, force: bool) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let Some(api) = app.state::<crate::auth::Shell>().active() else {
            return;
        };
        if !is_active(&api) {
            return;
        }
        app.state::<TraktLibrary>().refresh(&app, &api, force).await;
    });
}

/// `refresh(force = true)` after a sync saw the watchlist or the lists change, whichever library
/// source is active.
pub(crate) fn spawn_forced_refresh(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Some(api) = app.state::<crate::auth::Shell>().active() {
            app.state::<TraktLibrary>().refresh(&app, &api, true).await;
        }
    });
}
