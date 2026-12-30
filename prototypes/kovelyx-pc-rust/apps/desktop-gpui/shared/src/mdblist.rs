//! MDBList in the shell (`MdbListTracker.kt`, `MdbListAccountController.kt`,
//! `MdbListAuthPersistence.desktop.kt` and `MdbListProviderCard.kt` at `upstream/Dev` @
//! `3bc13a527`): one HTTP client for the process (its rate limits are per account), the auth
//! store and sync repository of the active account database and profile
//! (`MdbListAuthPersistence.desktop.kt`, `MdbListSyncStorage.desktop.kt`), the device sign-in,
//! and the card state.

use crate::api::ApiState;
use crate::auth::{ActiveApi, Shell};
use nuvio_core::ui_text;
use nuvio_trackers::mdblist::http::{system_now, tokio_sleep};
use nuvio_trackers::mdblist::library::MdbListLibraryService;
use nuvio_trackers::mdblist::ratings::{MdbListRatingsClient, MdbListRatingsRepository};
use nuvio_trackers::mdblist::sync_repository::{MdbListSyncRepository, MdbListSyncStorage};
use nuvio_trackers::mdblist::{
    MdbListApiClient, MdbListAuthError, MdbListAuthPersistence, MdbListAuthRepository, MdbListAuthScope,
    MdbListAuthStore, MdbListConfiguration, MdbListDevicePollResult, MdbListError, MdbListHttpClient,
    MdbListNetworkEngine, MdbListSyncError,
};
use nuvio_trackers::tracking::TrackingProviderId;
use nuvio_trackers::tracking_media::{TrackingRefreshIntent, TrackingScrobbleAction, TrackingScrobbleEvent};
use serde::Serialize;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};

pub const EVENT_MDBLIST_AUTH: &str = "mdblist-auth-changed";
/// `PlatformMdbListAuthPersistence.payloadKey` (profile scoped).
const AUTH_PAYLOAD_KEY: &str = "mdblist_auth_payload";
/// `PlatformMdbListSyncStorage.payloadKey` (profile scoped).
const SYNC_PAYLOAD_KEY: &str = "mdblist_sync_snapshot";

type Engine = MdbListNetworkEngine;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `MdbListConfig.CLIENT_ID`: the public client id of this build.
fn client_id() -> String {
    crate::build_env::runtime_override("MDBLIST_CLIENT_ID")
        .or_else(|| option_env!("MDBLIST_CLIENT_ID").map(ToString::to_string))
        .map(|value| value.trim().to_string())
        .unwrap_or_default()
}

/// `PlatformMdbListAuthPersistence` on the account database.
struct DatabasePersistence {
    database: Arc<nuvio_storage::Database>,
}

impl MdbListAuthPersistence for DatabasePersistence {
    fn read(&self, profile_id: i32) -> Option<String> {
        self.database
            .get_setting(&nuvio_storage::profile_setting_key(AUTH_PAYLOAD_KEY, profile_id))
            .ok()
            .flatten()
    }

    fn write(&self, profile_id: i32, value: Option<&str>) -> Result<(), String> {
        let key = nuvio_storage::profile_setting_key(AUTH_PAYLOAD_KEY, profile_id);
        match value {
            Some(value) => self.database.set_setting(&key, value),
            None => self.database.remove_setting(&key),
        }
        .map_err(|error| error.to_string())
    }

    fn clear(&self) {
        for profile_id in 1..=nuvio_sync::MAX_PROFILES {
            let _ = self
                .database
                .remove_setting(&nuvio_storage::profile_setting_key(AUTH_PAYLOAD_KEY, profile_id));
        }
    }
}

/// `PlatformMdbListSyncStorage` on the account database.
struct DatabaseSyncStorage {
    database: Arc<nuvio_storage::Database>,
}

impl MdbListSyncStorage for DatabaseSyncStorage {
    fn load(&self, profile_id: i32) -> Result<Option<String>, MdbListError> {
        self.database
            .get_setting(&nuvio_storage::profile_setting_key(SYNC_PAYLOAD_KEY, profile_id))
            .map_err(|error| MdbListError::Storage(error.to_string()))
    }

    fn save(&self, profile_id: i32, payload: &str) -> Result<(), MdbListError> {
        self.database
            .set_setting(
                &nuvio_storage::profile_setting_key(SYNC_PAYLOAD_KEY, profile_id),
                payload,
            )
            .map_err(|error| MdbListError::Storage(error.to_string()))
    }

    fn remove(&self, profile_id: i32) -> Result<(), MdbListError> {
        self.database
            .remove_setting(&nuvio_storage::profile_setting_key(SYNC_PAYLOAD_KEY, profile_id))
            .map_err(|error| MdbListError::Storage(error.to_string()))
    }
}

/// The MDBList objects of one account database.
#[derive(Clone)]
pub(crate) struct Bound {
    owner: Weak<ApiState>,
    pub store: Arc<MdbListAuthStore>,
    pub auth: Arc<MdbListAuthRepository<Engine>>,
    pub api: Arc<MdbListApiClient<Engine>>,
    pub sync: Arc<MdbListSyncRepository<Engine>>,
    pub library: Arc<MdbListLibraryService<Engine>>,
    pub ratings: Arc<MdbListRatingsRepository<Engine>>,
}

/// `MdbListAccountStatus`.
#[derive(Debug, Clone, Default)]
struct AccountStatus {
    scope: Option<MdbListAuthScope>,
    is_busy: bool,
    error: Option<MdbListSyncError>,
    auth_error: Option<MdbListAuthError>,
    revoke_failed: bool,
}

impl AccountStatus {
    fn of(scope: MdbListAuthScope) -> Self {
        Self {
            scope: Some(scope),
            ..Self::default()
        }
    }

    fn failed(scope: MdbListAuthScope, error: &MdbListError) -> Self {
        Self {
            scope: Some(scope),
            error: Some(error.to_sync_error()),
            auth_error: match error {
                MdbListError::Auth(error) => Some(*error),
                _ => None,
            },
            ..Self::default()
        }
    }
}

/// `MdbListTracker` + `MdbListAccountController`.
pub struct MdbListTracker {
    configuration: MdbListConfiguration,
    http: Arc<MdbListHttpClient<Engine>>,
    bound: Mutex<Option<Bound>>,
    status: Mutex<AccountStatus>,
    poll: Mutex<Option<tauri::async_runtime::JoinHandle<()>>>,
    actions: tokio::sync::Mutex<()>,
}

impl Default for MdbListTracker {
    fn default() -> Self {
        let configuration = MdbListConfiguration::new(client_id(), env!("CARGO_PKG_VERSION"));
        let engine = MdbListNetworkEngine::new(configuration.clone(), crate::servers::api_http());
        Self {
            http: Arc::new(MdbListHttpClient::new(engine, system_now(), tokio_sleep())),
            configuration,
            bound: Mutex::new(None),
            status: Mutex::new(AccountStatus::default()),
            poll: Mutex::new(None),
            actions: tokio::sync::Mutex::new(()),
        }
    }
}

impl MdbListTracker {
    /// The objects of `api`'s account, on its active profile (`ensureLoaded` -> `onProfileChanged`).
    pub(crate) fn memory_stats(&self) -> Vec<(&'static str, usize, usize)> {
        let bound = lock(&self.bound);
        let Some(bound) = bound.as_ref() else {
            return Vec::new();
        };
        let ratings = bound.ratings.memory_stats();
        let mut stats = vec![("mdblist.ratings", ratings.0, ratings.1)];
        stats.extend(bound.library.memory_stats());
        stats.extend(bound.sync.memory_stats());
        stats
    }

    pub(crate) fn bound(&self, app: &AppHandle, api: &Arc<ApiState>) -> Bound {
        let owner = Arc::downgrade(api);
        let mut bound = lock(&self.bound);
        if let Some(current) = bound.as_ref()
            && current.owner.ptr_eq(&owner)
        {
            if current.store.scope().profile_id != api.profile() {
                self.stop_polling();
                // Profiles can use different addons, which number episodes their own way.
                crate::mdblist_tracking::on_profile_changed(app);
                current.store.select_profile(api.profile());
            }
            return current.clone();
        }
        self.stop_polling();
        crate::mdblist_tracking::on_profile_changed(app);
        let store = Arc::new(MdbListAuthStore::new(
            Arc::new(DatabasePersistence {
                database: Arc::clone(api.database()),
            }),
            api.profile(),
        ));
        let auth = Arc::new(MdbListAuthRepository::new(
            Arc::clone(&self.http),
            self.configuration.clone(),
            Arc::clone(&store),
            system_now(),
        ));
        let client = Arc::new(MdbListApiClient::new(
            Arc::clone(&self.http),
            Arc::clone(&auth),
            Arc::clone(&store),
        ));
        let settings_owner = owner.clone();
        // `ratingsEnabled`: ratings sync only while MDBList is the rating source.
        let ratings_enabled = Arc::new(move || {
            settings_owner.upgrade().is_some_and(|api| {
                crate::tracking::load_settings(&api).rating_source == Some(TrackingProviderId::MdbList)
            })
        });
        let sync = Arc::new(MdbListSyncRepository::new(
            Arc::new(DatabaseSyncStorage {
                database: Arc::clone(api.database()),
            }),
            Arc::clone(&store),
            Arc::clone(&client),
            system_now(),
            ratings_enabled,
        ));
        let library = Arc::new(MdbListLibraryService::new(
            Arc::clone(&client),
            Arc::clone(&sync),
            system_now(),
        ));
        let ratings = Arc::new(MdbListRatingsRepository::new(MdbListRatingsClient::new(
            Arc::clone(&self.http),
            Arc::clone(&client),
            Arc::clone(&store),
        )));
        watch_account(app, &store, &sync);
        let next = Bound {
            owner,
            store,
            auth,
            api: client,
            sync,
            library,
            ratings,
        };
        *bound = Some(next.clone());
        *lock(&self.status) = AccountStatus::default();
        next
    }

    fn stop_polling(&self) {
        if let Some(job) = lock(&self.poll).take() {
            job.abort();
        }
    }

    fn polling(&self) -> bool {
        lock(&self.poll)
            .as_ref()
            .is_some_and(|job| !job.inner().is_finished())
    }

    fn set_status(&self, status: AccountStatus) {
        *lock(&self.status) = status;
    }

    fn update_status(&self, update: impl FnOnce(&mut AccountStatus)) {
        update(&mut lock(&self.status));
    }

    fn status(&self) -> AccountStatus {
        lock(&self.status).clone()
    }

    /// `MdbListAccountController.connect`: the sign-in page of the pending (or a new) code.
    async fn connect(
        &self,
        app: &AppHandle,
        bound: &Bound,
        scope: MdbListAuthScope,
    ) -> Result<Option<String>, MdbListError> {
        let _guard = self.actions.lock().await;
        bound.store.check_scope(scope)?;
        if bound.store.state().is_authenticated {
            return Ok(None);
        }
        self.set_status(AccountStatus {
            is_busy: true,
            ..AccountStatus::of(scope)
        });
        emit_ui(app);
        let now = nuvio_core::release_date::now_epoch_ms();
        let pending = match bound
            .store
            .state()
            .session
            .filter(|session| session.expires_at_epoch_ms > now)
        {
            Some(session) => Ok(session),
            None => bound.auth.start_device_authorization(scope).await,
        };
        let result = match pending {
            Ok(session) => {
                self.set_status(AccountStatus::of(bound.store.scope()));
                self.resume_polling(app, bound, bound.store.scope());
                Ok(Some(session.verification_uri_complete))
            }
            Err(MdbListError::Cancelled) => Err(MdbListError::Cancelled),
            Err(error) => {
                if bound.store.is_current(scope) {
                    self.set_status(AccountStatus::failed(scope, &error));
                }
                Ok(None)
            }
        };
        self.update_status(|status| {
            if status.scope == Some(scope) {
                status.is_busy = false;
            }
        });
        emit_ui(app);
        result
    }

    /// `MdbListAccountController.resumePolling`.
    fn resume_polling(&self, app: &AppHandle, bound: &Bound, scope: MdbListAuthScope) -> Option<String> {
        if bound.store.check_scope(scope).is_err() {
            return None;
        }
        let session = bound.store.state().session?;
        if !self.polling() {
            let app = app.clone();
            let bound = bound.clone();
            let job = tauri::async_runtime::spawn(async move {
                let result = poll_until_settled(&app, &bound, scope).await;
                if let Err(error) = result
                    && !error.is_cancelled()
                    && bound.store.scope().profile_id == scope.profile_id
                {
                    app.state::<MdbListTracker>()
                        .set_status(AccountStatus::failed(bound.store.scope(), &error));
                }
                emit_ui(&app);
            });
            *lock(&self.poll) = Some(job);
        }
        Some(session.verification_uri_complete)
    }

    /// `MdbListAccountController.cancel`.
    fn cancel(&self, bound: &Bound, scope: MdbListAuthScope) -> Result<(), MdbListError> {
        bound.store.check_scope(scope)?;
        self.stop_polling();
        bound.auth.cancel_device_authorization()?;
        self.set_status(AccountStatus::of(bound.store.scope()));
        Ok(())
    }

    /// `MdbListAccountController.disconnect`.
    async fn disconnect(
        &self,
        app: &AppHandle,
        bound: &Bound,
        scope: MdbListAuthScope,
    ) -> Result<(), MdbListError> {
        let _guard = self.actions.lock().await;
        bound.store.check_scope(scope)?;
        self.stop_polling();
        self.set_status(AccountStatus {
            is_busy: true,
            ..AccountStatus::of(scope)
        });
        emit_ui(app);
        let disconnected = MdbListAuthScope {
            generation: scope.generation + 1,
            ..scope
        };
        match bound.auth.disconnect(scope).await {
            Ok(revoked) => {
                if bound.store.is_current(disconnected) {
                    self.set_status(AccountStatus {
                        revoke_failed: !revoked,
                        ..AccountStatus::of(disconnected)
                    });
                }
            }
            Err(MdbListError::Cancelled) => return Err(MdbListError::Cancelled),
            Err(error) => {
                if bound.store.is_current(disconnected) {
                    self.set_status(AccountStatus {
                        revoke_failed: true,
                        ..AccountStatus::of(disconnected)
                    });
                } else if bound.store.is_current(scope) {
                    self.set_status(AccountStatus {
                        error: Some(error.to_sync_error()),
                        ..AccountStatus::of(scope)
                    });
                }
            }
        }
        self.update_status(|status| {
            if status.scope == Some(scope) {
                status.is_busy = false;
            }
        });
        Ok(())
    }
}

/// The `MdbListSyncRepository.init` collector: each account or profile change loads that
/// account's snapshot; every published change updates the card. Ends with the account's store.
fn watch_account(app: &AppHandle, store: &Arc<MdbListAuthStore>, sync: &Arc<MdbListSyncRepository<Engine>>) {
    let app = app.clone();
    let mut auth = store.subscribe();
    let mut changes = sync.subscribe();
    let sync = Arc::downgrade(sync);
    tauri::async_runtime::spawn(async move {
        let mut last = None;
        loop {
            let key = {
                let state = auth.borrow_and_update();
                (state.scope, state.user.as_ref().and_then(|user| user.id))
            };
            let account_changed = last != Some(key);
            if account_changed {
                last = Some(key);
                let Some(sync) = sync.upgrade() else {
                    break;
                };
                sync.on_account_changed().await;
            }
            changes.borrow_and_update();
            emit_ui(&app);
            // `changes` of the progress and watched providers; a connection change can also
            // change the effective sources.
            if let Some(api) = app.state::<Shell>().active() {
                if account_changed {
                    if crate::mdblist_tracking::is_active(&api) {
                        crate::watch_progress::on_provider_changed(&app, &api);
                    } else {
                        crate::watch_progress::notify(&app, api.profile());
                    }
                    crate::watched::notify(&app, api.profile());
                    crate::watched::spawn_extra_keys_check(&app);
                } else {
                    crate::mdblist_tracking::notify_changed(&app, &api);
                }
                // `MdbListLibraryService.changes`.
                if crate::mdblist_library::is_active(&api) {
                    crate::mdblist_library::notify(&app, api.profile());
                }
            }
            tokio::select! {
                changed = auth.changed() => if changed.is_err() { break },
                changed = changes.changed() => if changed.is_err() { break },
            }
        }
    });
}

/// The polling loop of `resumePolling`; an approval reads the new account's identity
/// (`onConnected = api.refreshUser`).
async fn poll_until_settled(
    app: &AppHandle,
    bound: &Bound,
    scope: MdbListAuthScope,
) -> Result<(), MdbListError> {
    while bound.store.is_current(scope) {
        let Some(session) = bound.store.state().session else {
            break;
        };
        let wait = (session.next_poll_at_epoch_ms - nuvio_core::release_date::now_epoch_ms()).max(250);
        tokio::time::sleep(Duration::from_millis(wait as u64)).await;
        match bound.auth.poll_device_authorization(scope).await? {
            MdbListDevicePollResult::Pending => {}
            MdbListDevicePollResult::Authorized => {
                emit_ui(app);
                bound.api.refresh_user(bound.store.scope()).await?;
                return Ok(());
            }
            MdbListDevicePollResult::Denied | MdbListDevicePollResult::Expired => return Ok(()),
        }
        emit_ui(app);
    }
    Ok(())
}

/// `TrackingConnectionCardMode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum MdbListConnectionMode {
    Connected,
    AwaitingApproval,
    Disconnected,
}

/// What `MdbListProviderCard` shows.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MdbListAuthUiState {
    pub mode: MdbListConnectionMode,
    pub credentials_configured: bool,
    pub is_loading: bool,
    pub username: Option<String>,
    pub user_code: Option<String>,
    /// `settings_mdblist_syncing` while true.
    pub is_syncing: bool,
    /// `settings_mdblist_last_synced` (formatted by the page in the local short date-time style).
    pub last_synced_at_epoch_ms: Option<i64>,
    pub error_message: Option<String>,
}

/// `settings_mdblist_revoke_failed`.
const REVOKE_FAILED: &str = "settings_mdblist_revoke_failed";

fn snapshot_ui(app: &AppHandle, bound: &Bound) -> MdbListAuthUiState {
    let tracker = app.state::<MdbListTracker>();
    let auth = bound.store.state();
    let status = Some(tracker.status()).filter(|status| status.scope == Some(auth.scope));
    let sync = Some(bound.sync.state()).filter(|sync| sync.scope == Some(auth.scope));
    let mode = if auth.is_authenticated {
        MdbListConnectionMode::Connected
    } else if auth.session.is_some() {
        MdbListConnectionMode::AwaitingApproval
    } else {
        MdbListConnectionMode::Disconnected
    };
    // `ui_text` markers of the `messageResource` keys: the page shows them in the UI language.
    let error_message = if status.as_ref().is_some_and(|status| status.revoke_failed) {
        Some(ui_text::marker(REVOKE_FAILED))
    } else {
        auth.error
            .or_else(|| status.as_ref().and_then(|status| status.auth_error))
            .map(|error| ui_text::marker(error.message_resource()))
            .or_else(|| {
                status
                    .as_ref()
                    .and_then(|status| status.error)
                    .or_else(|| sync.as_ref().and_then(|sync| sync.error))
                    .map(|error| ui_text::marker(error.message_resource()))
            })
    };
    MdbListAuthUiState {
        mode,
        credentials_configured: bound.auth.has_required_credentials(),
        is_loading: status.as_ref().is_some_and(|status| status.is_busy),
        username: auth.user.and_then(|user| user.username),
        user_code: auth.session.map(|session| session.user_code),
        is_syncing: sync.as_ref().is_some_and(|sync| sync.is_loading),
        last_synced_at_epoch_ms: sync
            .as_ref()
            .filter(|_| auth.is_authenticated)
            .and_then(|sync| sync.snapshot.as_ref())
            .and_then(|snapshot| snapshot.checked_at_epoch_ms),
        error_message,
    }
}

fn emit_ui(app: &AppHandle) {
    let Some(api) = app.state::<Shell>().active() else {
        return;
    };
    let bound = app.state::<MdbListTracker>().bound(app, &api);
    let _ = app.emit(EVENT_MDBLIST_AUTH, snapshot_ui(app, &bound));
}

/// `MdbListTracker.isAuthenticated` for the active profile.
pub(crate) fn is_connected(api: &ApiState) -> bool {
    let persistence = DatabasePersistence {
        database: Arc::clone(api.database()),
    };
    let store = MdbListAuthStore::new(Arc::new(persistence), api.profile());
    store.state().is_authenticated
}

fn failure(error: MdbListError) -> String {
    error.to_string()
}

#[tauri::command]
pub fn mdblist_auth_state(app: AppHandle, state: ActiveApi) -> MdbListAuthUiState {
    let tracker = app.state::<MdbListTracker>();
    let bound = tracker.bound(&app, &state.shared());
    // `LaunchedEffect(auth.scope)`: a pending code keeps polling while the card is shown.
    if bound.store.state().session.is_some() {
        tracker.resume_polling(&app, &bound, bound.store.scope());
    }
    snapshot_ui(&app, &bound)
}

/// `onConnectRequested`: the sign-in page to open, if any.
#[tauri::command]
pub async fn mdblist_connect(app: AppHandle, state: ActiveApi) -> Result<Option<String>, String> {
    let tracker = app.state::<MdbListTracker>();
    let bound = tracker.bound(&app, &state.shared());
    tracker
        .connect(&app, &bound, bound.store.scope())
        .await
        .map_err(failure)
}

/// `onResumeAuthorization`: the sign-in page of the pending code.
#[tauri::command]
pub fn mdblist_resume_authorization(app: AppHandle, state: ActiveApi) -> Option<String> {
    let tracker = app.state::<MdbListTracker>();
    let bound = tracker.bound(&app, &state.shared());
    let url = tracker.resume_polling(&app, &bound, bound.store.scope());
    emit_ui(&app);
    url
}

#[tauri::command]
pub fn mdblist_cancel_connect(app: AppHandle, state: ActiveApi) -> Result<MdbListAuthUiState, String> {
    let tracker = app.state::<MdbListTracker>();
    let bound = tracker.bound(&app, &state.shared());
    tracker.cancel(&bound, bound.store.scope()).map_err(failure)?;
    let ui = snapshot_ui(&app, &bound);
    let _ = app.emit(EVENT_MDBLIST_AUTH, &ui);
    Ok(ui)
}

#[tauri::command]
pub async fn mdblist_disconnect(app: AppHandle, state: ActiveApi) -> Result<MdbListAuthUiState, String> {
    let tracker = app.state::<MdbListTracker>();
    let bound = tracker.bound(&app, &state.shared());
    tracker
        .disconnect(&app, &bound, bound.store.scope())
        .await
        .map_err(failure)?;
    let ui = snapshot_ui(&app, &bound);
    let _ = app.emit(EVENT_MDBLIST_AUTH, &ui);
    Ok(ui)
}

/// "Sync now" (`MdbListProviderCard.onSyncRequested`): a user refresh of the MDBList snapshot.
#[tauri::command]
pub async fn mdblist_sync_now(app: AppHandle, state: ActiveApi) -> Result<MdbListAuthUiState, String> {
    let tracker = app.state::<MdbListTracker>();
    let bound = tracker.bound(&app, &state.shared());
    let scope = bound.store.scope();
    bound.store.check_scope(scope).map_err(failure)?;
    match bound.sync.refresh(TrackingRefreshIntent::UserInitiated).await {
        Ok(()) | Err(MdbListError::Cancelled) => {}
        Err(error) => log::warn!("MDBList sync failed: {error}"),
    }
    // `refreshProviderAndActiveSource`: with MDBList as the active source its read models
    // follow the refreshed snapshot.
    let synced = bound.sync.state();
    if synced.scope == Some(scope)
        && synced.has_loaded()
        && synced.error.is_none()
        && crate::mdblist_tracking::is_active(&state)
    {
        crate::watch_progress::notify(&app, state.profile());
        crate::watched::spawn_provider_refresh(&app);
    }
    let ui = snapshot_ui(&app, &bound);
    let _ = app.emit(EVENT_MDBLIST_AUTH, &ui);
    Ok(ui)
}

/// Sends a MDBList scrobble (`start`, `pause` or `stop`) when MDBList is connected
/// (`MdbListTrackingWrites.scrobble` through `TrackingScrobbleCoordinator`).
pub(crate) async fn scrobble_now(
    app: &AppHandle,
    profile_id: i32,
    action: TrackingScrobbleAction,
    event: &TrackingScrobbleEvent,
) {
    let Some(api) = app.state::<Shell>().active() else {
        return;
    };
    // `MdbListTrackingWrites.scrobble` only runs for the active profile.
    if api.profile() != profile_id {
        return;
    }
    if !app
        .state::<MdbListTracker>()
        .bound(app, &api)
        .store
        .state()
        .is_authenticated
    {
        return;
    }
    if let Err(error) = crate::mdblist_tracking::scrobble(app, &api, action, event).await
        && !error.is_cancelled()
    {
        log::warn!("MDBList scrobble {} failed: {error}", action.wire_value());
    }
}
