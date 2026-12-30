//! Simkl in the shell (`SimklAuthRepository.kt`, `SimklPlatform.desktop.kt` and
//! `SimklProviderCard` at `upstream/Dev` @ `3bc13a527`): the auth repository and API client of
//! the active account database and profile, the PIN sign-in polling, the card state and the
//! scrobbles. The rules live in `nuvio_trackers::simkl`.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use nuvio_trackers::mdblist::http::{system_now, tokio_sleep};
use nuvio_trackers::simkl::api::system_jitter;
use nuvio_trackers::simkl::rewatch::RewatchConsent;
use nuvio_trackers::simkl::sync::RewatchSettings;
use nuvio_trackers::simkl::sync::SimklApiSyncRemote;
use nuvio_trackers::simkl::sync_repository::{
    SYNC_PAYLOAD_KEY, SimklRefreshOrigin, SimklSyncAccount, SimklSyncRepository, SimklSyncStorage,
};
use nuvio_trackers::simkl::tracker::{SimklTracker, SimklTrackerParts, SimklTrackerSettings};
use nuvio_trackers::simkl::{
    SimklApiClient, SimklAuthPersistence, SimklAuthRepository, SimklAuthUiState, SimklConfig,
    SimklConnectStart, SimklCredentialSource, SimklNetworkEngine, SimklPinOutcome, SimklPinPlan,
};
use nuvio_trackers::tracking_media::{TrackingRefreshIntent, TrackingScrobbleAction, TrackingScrobbleEvent};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

use crate::api::ApiState;
use crate::auth::{ActiveApi, Shell};

pub const EVENT_SIMKL_AUTH: &str = "simkl-auth-changed";
/// Whether the rewatch question is open.
const EVENT_REWATCH_QUESTION: &str = "simkl-rewatch-question";

type Engine = SimklNetworkEngine;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `SimklConfig`: the client id of this build and the upstream app name.
fn config() -> SimklConfig {
    let client_id = crate::build_env::runtime_override("SIMKL_CLIENT_ID")
        .or_else(|| option_env!("SIMKL_CLIENT_ID").map(ToString::to_string))
        .map(|value| value.trim().to_string())
        .unwrap_or_default();
    SimklConfig::new(client_id, "nuvio", env!("CARGO_PKG_VERSION"))
}

/// `SimklConfig.CLIENT_ID` of this build (empty when it has none).
pub(crate) fn client_id() -> String {
    config().client_id
}

/// `SimklAuthStorage` on the account database (profile-scoped keys).
struct DatabasePersistence {
    database: Arc<nuvio_storage::Database>,
}

impl SimklAuthPersistence for DatabasePersistence {
    fn read(&self, profile_id: i32, key: &str) -> Option<String> {
        self.database
            .get_setting(&nuvio_storage::profile_setting_key(key, profile_id))
            .ok()
            .flatten()
    }

    fn write(&self, profile_id: i32, key: &str, value: Option<&str>) {
        let key = nuvio_storage::profile_setting_key(key, profile_id);
        let result = match value {
            Some(value) => self.database.set_setting(&key, value),
            None => self.database.remove_setting(&key),
        };
        if let Err(error) = result {
            log::warn!("Simkl auth storage failed: {error}");
        }
    }
}

/// `SimklSyncStorage` on the account database.
struct DatabaseSyncStorage {
    database: Arc<nuvio_storage::Database>,
}

impl SimklSyncStorage for DatabaseSyncStorage {
    fn load(&self, profile_id: i32) -> Option<String> {
        self.database
            .get_setting(&nuvio_storage::profile_setting_key(SYNC_PAYLOAD_KEY, profile_id))
            .ok()
            .flatten()
    }

    fn save(&self, profile_id: i32, payload: &str) {
        if let Err(error) = self.database.set_setting(
            &nuvio_storage::profile_setting_key(SYNC_PAYLOAD_KEY, profile_id),
            payload,
        ) {
            log::warn!("Simkl sync storage failed: {error}");
        }
    }

    fn remove(&self, profile_id: i32) {
        let _ = self
            .database
            .remove_setting(&nuvio_storage::profile_setting_key(SYNC_PAYLOAD_KEY, profile_id));
    }
}

pub(crate) type SimklSync = SimklSyncRepository<SimklApiSyncRemote<Engine>>;

/// The Simkl objects of one account database.
#[derive(Clone)]
pub(crate) struct Bound {
    owner: Weak<ApiState>,
    pub auth: Arc<SimklAuthRepository>,
    pub api: Arc<SimklApiClient<Engine>>,
    pub sync: Arc<SimklSync>,
    pub tracker: Arc<SimklTracker<Engine>>,
}

impl Bound {
    fn consent(&self) -> &Arc<RewatchConsent> {
        self.tracker.consent()
    }
}

pub struct SimklShell {
    config: SimklConfig,
    bound: Mutex<Option<Bound>>,
    poll: Mutex<Option<tauri::async_runtime::JoinHandle<()>>>,
}

impl Default for SimklShell {
    fn default() -> Self {
        Self {
            config: config(),
            bound: Mutex::new(None),
            poll: Mutex::new(None),
        }
    }
}

impl SimklShell {
    pub(crate) fn memory_stats(&self) -> Vec<(&'static str, usize, usize)> {
        let bound = lock(&self.bound);
        let Some(bound) = bound.as_ref() else {
            return Vec::new();
        };
        bound.sync.memory_stats()
    }

    fn credentials_configured(&self) -> bool {
        !self.config.client_id.trim().is_empty()
    }

    /// The objects of `api`'s account on its active profile (`ensureLoaded` / `onProfileChanged`).
    pub(crate) fn bound(&self, app: &AppHandle, api: &Arc<ApiState>) -> Bound {
        let owner = Arc::downgrade(api);
        let mut bound = lock(&self.bound);
        if let Some(current) = bound.as_ref()
            && current.owner.ptr_eq(&owner)
        {
            if current.auth.profile_id() != api.profile() {
                self.stop_polling();
                current.auth.select_profile(api.profile());
                current.sync.on_profile_changed(api.profile());
                // The answers belong to the profile that gave them.
                current.consent().clear();
            }
            return current.clone();
        }
        self.stop_polling();
        let auth = Arc::new(SimklAuthRepository::new(
            Arc::new(DatabasePersistence {
                database: Arc::clone(api.database()),
            }),
            api.profile(),
            self.credentials_configured(),
            system_now(),
        ));
        let client = Arc::new(SimklApiClient::new(
            SimklNetworkEngine::new(api.addon_client().http().clone()),
            self.config.clone(),
            Arc::clone(&auth) as Arc<dyn SimklCredentialSource>,
            system_now(),
            tokio_sleep(),
            system_jitter(),
        ));
        let settings = {
            let owner = owner.clone();
            move || {
                owner
                    .upgrade()
                    .map(|api| crate::tracking::load_settings(&api))
                    .unwrap_or_default()
            }
        };
        let account = SimklSyncAccount {
            is_authenticated: {
                let auth = Arc::clone(&auth);
                Arc::new(move || auth.is_authenticated())
            },
            synchronize_user_settings: {
                let auth = Arc::clone(&auth);
                let client = Arc::clone(&client);
                Arc::new(move |watermark| {
                    let auth = Arc::clone(&auth);
                    let client = Arc::clone(&client);
                    Box::pin(async move {
                        auth.synchronize_user_settings(&client, watermark.as_deref())
                            .await;
                    })
                })
            },
            anime_id_preference: {
                let settings = settings.clone();
                Arc::new(move || settings().simkl_anime_id_preference)
            },
            rewatch: {
                let settings = settings.clone();
                let auth = Arc::clone(&auth);
                Arc::new(move || RewatchSettings {
                    mode: settings().simkl_rewatch_mode,
                    account_type: auth.account_type(),
                })
            },
            ensure_plan_loaded: {
                let auth = Arc::clone(&auth);
                let client = Arc::clone(&client);
                Arc::new(move || {
                    let auth = Arc::clone(&auth);
                    let client = Arc::clone(&client);
                    Box::pin(async move {
                        auth.ensure_plan_loaded(&client).await;
                    })
                })
            },
        };
        let sync = Arc::new(SimklSyncRepository::new(
            SimklApiSyncRemote::new(Arc::clone(&client)),
            Arc::new(DatabaseSyncStorage {
                database: Arc::clone(api.database()),
            }),
            account,
            api.profile(),
            system_now(),
        ));
        // `SimklAuthRepository.invalidateCredentials` clears the sync state; a profile switch
        // only reloads from disk (`SimklAuthRepository.kt:77-79, 581-591`).
        let consent = Arc::<RewatchConsent>::default();
        let clear_sync = Arc::downgrade(&sync);
        let clear_consent = Arc::clone(&consent);
        auth.set_invalidation_listener(Arc::new(move || {
            clear_consent.clear();
            if let Some(sync) = clear_sync.upgrade() {
                sync.clear_local_state();
            }
        }));
        let tracker = SimklTracker::new(SimklTrackerParts {
            api: Arc::clone(&client),
            sync: Arc::clone(&sync),
            auth: Arc::clone(&auth),
            consent,
            settings: Arc::new(move || {
                let settings = settings();
                SimklTrackerSettings {
                    anime_id_preference: settings.simkl_anime_id_preference,
                    rewatch_mode: settings.simkl_rewatch_mode,
                    watched_threshold_percent: settings.simkl_watched_threshold_percent,
                }
            }),
            now: system_now(),
            sleep: tokio_sleep(),
            spawn: Arc::new(|task| {
                tauri::async_runtime::spawn(task);
            }),
        });
        watch_rewatch_question(app, tracker.consent());
        watch_account(app, &auth, &sync);
        let next = Bound {
            owner,
            auth,
            api: client,
            sync,
            tracker,
        };
        *bound = Some(next.clone());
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

    /// `startPinPollingIfNeeded`.
    fn start_polling(&self, bound: &Bound, plan: SimklPinPlan) {
        if self.polling() {
            return;
        }
        let bound = bound.clone();
        let job = tauri::async_runtime::spawn(async move {
            let sleep = tokio_sleep();
            if bound.auth.poll_pin(&bound.api, &plan, &sleep).await == SimklPinOutcome::Authorized {
                on_authorized(&bound).await;
            }
        });
        *lock(&self.poll) = Some(job);
    }

    /// `onConnectRequested`: the page to open, if one is ready.
    fn connect(&self, bound: &Bound) -> Option<String> {
        match bound.auth.connect_requested() {
            SimklConnectStart::MissingClientId => None,
            SimklConnectStart::Existing { url, plan } => {
                self.start_polling(bound, plan);
                Some(url)
            }
            SimklConnectStart::Request { generation } => {
                self.stop_polling();
                let task_bound = bound.clone();
                let job = tauri::async_runtime::spawn(async move {
                    let Some(plan) = task_bound.auth.request_pin(&task_bound.api, generation).await else {
                        return;
                    };
                    let sleep = tokio_sleep();
                    if task_bound.auth.poll_pin(&task_bound.api, &plan, &sleep).await
                        == SimklPinOutcome::Authorized
                    {
                        on_authorized(&task_bound).await;
                    }
                });
                *lock(&self.poll) = Some(job);
                None
            }
        }
    }
}

/// `completePinAuthorization`: `SimklSyncRepository.refreshAsync(INVALIDATED, AUTHORIZATION)`.
async fn on_authorized(bound: &Bound) {
    bound
        .sync
        .refresh(
            TrackingRefreshIntent::Invalidated,
            SimklRefreshOrigin::Authorization,
        )
        .await;
}

/// The card: the account state and the sync state (`SimklProviderCard`'s `isSyncing` and
/// `syncErrorMessage`).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SimklCardState {
    #[serde(flatten)]
    pub auth: SimklAuthUiState,
    pub is_syncing: bool,
    pub sync_error_message: Option<String>,
}

fn card_state(bound: &Bound) -> SimklCardState {
    let sync = bound.sync.state();
    SimklCardState {
        auth: bound.auth.ui_state(),
        is_syncing: sync.is_loading,
        sync_error_message: sync.error_message,
    }
}

/// Publishes every auth and sync change to the card. The snapshot is cleared on disconnect
/// (`simkl_disconnect`) and invalidation (the auth repository listener above), never on the
/// profile-switch observer (`SimklAuthRepository.kt:77-79, 196-207, 581-591`). Ends with the
/// account's repositories.
fn watch_account(app: &AppHandle, auth: &Arc<SimklAuthRepository>, sync: &Arc<SimklSync>) {
    let app = app.clone();
    let mut auth_changes = auth.subscribe();
    let mut sync_changes = sync.subscribe();
    let auth = Arc::downgrade(auth);
    let sync = Arc::downgrade(sync);
    tauri::async_runtime::spawn(async move {
        loop {
            {
                let (Some(_auth), Some(sync)) = (auth.upgrade(), sync.upgrade()) else {
                    break;
                };
                let state = auth_changes.borrow_and_update().clone();
                sync_changes.borrow_and_update();
                let sync_state = sync.state();
                crate::simkl_tracking::on_sync_changed(&app);
                crate::simkl_library::on_sync_changed(&app);
                let _ = app.emit(
                    EVENT_SIMKL_AUTH,
                    SimklCardState {
                        auth: state,
                        is_syncing: sync_state.is_loading,
                        sync_error_message: sync_state.error_message,
                    },
                );
            }
            tokio::select! {
                changed = auth_changes.changed() => if changed.is_err() { break },
                changed = sync_changes.changed() => if changed.is_err() { break },
            }
        }
    });
}

/// Tells the main window when the question before a playback opens or closes
/// (`RewatchPromptHost`). Ends with the account.
fn watch_rewatch_question(app: &AppHandle, consent: &Arc<RewatchConsent>) {
    let app = app.clone();
    let mut question = consent.subscribe();
    tauri::async_runtime::spawn(async move {
        while question.changed().await.is_ok() {
            let open = question.borrow_and_update().is_open();
            let _ = app.emit(EVENT_REWATCH_QUESTION, open);
        }
    });
}

fn bound(app: &AppHandle, api: &Arc<ApiState>) -> Bound {
    app.state::<SimklShell>().bound(app, api)
}

pub(crate) fn related_client(api: &ApiState) -> SimklApiClient<SimklNetworkEngine> {
    let config = config();
    let auth = SimklAuthRepository::new(
        Arc::new(DatabasePersistence {
            database: Arc::clone(api.database()),
        }),
        api.profile(),
        !config.client_id.is_empty(),
        system_now(),
    );
    SimklApiClient::new(
        SimklNetworkEngine::new(api.addon_client().http().clone()),
        config,
        Arc::new(auth),
        system_now(),
        tokio_sleep(),
        system_jitter(),
    )
}

/// `SimklAuthRepository.isAuthenticated` for the active profile.
pub(crate) fn is_connected(api: &ApiState) -> bool {
    let shell_configured = !config().client_id.trim().is_empty();
    let auth = SimklAuthRepository::new(
        Arc::new(DatabasePersistence {
            database: Arc::clone(api.database()),
        }),
        api.profile(),
        shell_configured,
        system_now(),
    );
    shell_configured && auth.is_authenticated()
}

#[tauri::command]
pub fn simkl_auth_state(app: AppHandle, state: ActiveApi) -> SimklCardState {
    let shell = app.state::<SimklShell>();
    let bound = shell.bound(&app, &state.shared());
    if let Some(plan) = bound.auth.polling_plan() {
        shell.start_polling(&bound, plan);
    }
    card_state(&bound)
}

/// The card's Sync now: `SimklSyncRepository.refresh(USER_INITIATED)`.
#[tauri::command]
pub async fn simkl_sync_now(app: AppHandle, state: ActiveApi) -> Result<SimklCardState, String> {
    let bound = bound(&app, &state.shared());
    bound
        .sync
        .refresh(
            TrackingRefreshIntent::UserInitiated,
            SimklRefreshOrigin::ManualSync,
        )
        .await;
    // `refreshProviderAndActiveSource`: with Simkl as the active source its read models follow
    // the refreshed snapshot.
    let synced = bound.sync.state();
    if synced.has_loaded && synced.error_message.is_none() && crate::simkl_tracking::is_active(&state) {
        crate::watch_progress::notify(&app, state.profile());
        crate::watched::spawn_provider_refresh(&app);
    }
    Ok(card_state(&bound))
}

/// `SimklSyncRepository.invalidateProjections`: the anime id preference changed.
pub(crate) fn invalidate_projections(app: &AppHandle, api: &Arc<ApiState>) {
    bound(app, api).sync.invalidate_projections();
}

/// `onConnectRequested`: the PIN page when a valid one is pending; a new PIN is requested in the
/// background and shown on the card.
#[tauri::command]
pub fn simkl_connect(app: AppHandle, state: ActiveApi) -> Option<String> {
    let shell = app.state::<SimklShell>();
    let bound = shell.bound(&app, &state.shared());
    shell.connect(&bound)
}

/// `onResumeAuthorization`: `pendingAuthorizationUrl() ?: onConnectRequested()`.
#[tauri::command]
pub fn simkl_resume_authorization(app: AppHandle, state: ActiveApi) -> Option<String> {
    let shell = app.state::<SimklShell>();
    let bound = shell.bound(&app, &state.shared());
    match bound.auth.pending_authorization_url() {
        Some((url, plan)) => {
            shell.start_polling(&bound, plan);
            Some(url)
        }
        None => shell.connect(&bound),
    }
}

#[tauri::command]
pub fn simkl_cancel_connect(app: AppHandle, state: ActiveApi) -> SimklCardState {
    let shell = app.state::<SimklShell>();
    let bound = shell.bound(&app, &state.shared());
    shell.stop_polling();
    bound.auth.cancel_authorization();
    card_state(&bound)
}

#[tauri::command]
pub fn simkl_disconnect(app: AppHandle, state: ActiveApi) -> SimklCardState {
    let shell = app.state::<SimklShell>();
    let bound = shell.bound(&app, &state.shared());
    shell.stop_polling();
    bound.auth.disconnect();
    bound.consent().clear();
    bound.sync.clear_local_state();
    card_state(&bound)
}

/// Sends a Simkl scrobble (`start`, `pause` or `stop`) when Simkl is connected
/// (`SimklMutationRepository.scrobble` through `TrackingScrobbleCoordinator`).
pub(crate) async fn scrobble_now(
    app: &AppHandle,
    profile_id: i32,
    action: TrackingScrobbleAction,
    event: &TrackingScrobbleEvent,
) {
    if !app.state::<SimklShell>().credentials_configured() {
        return;
    }
    let Some(api) = app.state::<Shell>().active() else {
        return;
    };
    // `SimklMutationRepository.scrobble` only runs for the active profile.
    if api.profile() != profile_id {
        return;
    }
    if let Err(error) = crate::simkl_tracking::scrobble(app, &api, action, event.clone()).await {
        log::warn!("Simkl scrobble {} failed: {error}", action.wire_value());
    }
}

#[cfg(test)]
mod tests {
    fn section<'a>(source: &'a str, start: &str, end: &str) -> &'a str {
        let from = source.find(start).expect("start marker");
        let rest = &source[from..];
        let to = rest.find(end).expect("end marker");
        &rest[..to + end.len()]
    }

    /// TRR-06: the auth observer only publishes; the snapshot is cleared by the disconnect
    /// command and by the invalidation hook (`SimklAuthRepository.kt:77-79, 196-207, 581-591`).
    #[test]
    fn simkl_clears_sync_state_only_on_disconnect_and_invalidation() {
        let source = include_str!("simkl.rs");
        let watcher = section(source, "fn watch_account(", "\n}\n");
        assert!(!watcher.contains("clear_local_state"));
        let bound = section(source, "pub(crate) fn bound(&self", "\n    }\n");
        assert!(bound.contains("set_invalidation_listener"));
        let disconnect = section(source, "pub fn simkl_disconnect(", "\n}\n");
        assert!(disconnect.contains("bound.sync.clear_local_state();"));
    }
}
