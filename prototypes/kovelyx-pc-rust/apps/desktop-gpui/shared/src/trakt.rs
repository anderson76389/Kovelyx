//! Shell-side Trakt OAuth device flow, per-profile token storage and scrobbling
//! (`TraktAuthRepository.kt` + `TraktScrobbleRepository.kt` at `upstream/Dev` @ `3bc13a527`).

use crate::api::ApiState;
use crate::auth::{ActiveApi, Shell};
use nuvio_trackers::tracking_media::{TrackingMediaKind, TrackingMediaReference, TrackingScrobbleEvent};
use nuvio_trackers::trakt::{
    DeviceTokenPoll, ScrobbleDeduper, TRAKT_BASE_URL, TokenResponse, TraktAuthState, TraktAuthUiState,
    TraktClient, TraktCommentsPage, TraktCredentials, TraktExternalIds, TraktScrobbleAction,
    TraktScrobbleItem, TraktTokenRefreshFailure, TraktUserProfile,
};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};

pub const EVENT_TRAKT_AUTH: &str = "trakt-auth-changed";
const TRAKT_AUTH_KEY: &str = "trakt_auth_state";
const TRAKT_COMMENTS_KEY: &str = "trakt_comments_enabled";
const REFRESH_MARGIN_MS: i64 = 60 * 1000;
const RECONNECT_ERROR_KEY: &str = "trakt_authorization_expired_reconnect";

fn refresh_mutex() -> &'static tokio::sync::Mutex<()> {
    static REFRESH: std::sync::OnceLock<tokio::sync::Mutex<()>> = std::sync::OnceLock::new();
    REFRESH.get_or_init(|| tokio::sync::Mutex::new(()))
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The account session and profile a device-code sign-in belongs to (`currentProfileId` and
/// `profileGeneration` captured by `startDeviceAuthorization`). Every write of that flow goes
/// to this profile, and the flow stops once another session or profile is active
/// (`TraktAuthRepository.kt:294, 361-368, 593`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DeviceFlowOwner {
    session: u64,
    profile: i32,
}

impl DeviceFlowOwner {
    fn of(api: &ApiState) -> Self {
        Self {
            session: api.session_id(),
            profile: api.profile(),
        }
    }

    fn is_current(self, api: &ApiState) -> bool {
        self == Self::of(api)
    }
}

pub struct TraktShell {
    /// Bumped by every action that ends the running poll (connect, cancel, disconnect, profile
    /// change, account wipe): `devicePollingJob?.cancel()`.
    poll_generation: AtomicU64,
    /// Bumped by profile changes and account wipes only (`profileGeneration`).
    profile_generation: AtomicU64,
    /// The running poll: its generation and owner (`devicePollingJob?.isActive`).
    poll_owner: Mutex<Option<(u64, DeviceFlowOwner)>>,
    status_message: Mutex<Option<String>>,
    error_message: Mutex<Option<String>>,
    loading: Mutex<bool>,
    deduper: Mutex<ScrobbleDeduper>,
}

impl Default for TraktShell {
    fn default() -> Self {
        Self {
            poll_generation: AtomicU64::new(0),
            profile_generation: AtomicU64::new(0),
            poll_owner: Mutex::new(None),
            status_message: Mutex::new(None),
            error_message: Mutex::new(None),
            loading: Mutex::new(false),
            deduper: Mutex::new(ScrobbleDeduper::default()),
        }
    }
}

impl TraktShell {
    /// `devicePollingJob?.cancel()`.
    fn stop_polling(&self) {
        self.poll_generation.fetch_add(1, Ordering::SeqCst);
        *lock(&self.poll_owner) = None;
    }

    /// `loadFromDisk` on a profile change or `clearLocalState`: the poll stops, the flow's
    /// generation moves on and the shared messages are cleared.
    fn reset_for_new_profile(&self) {
        self.stop_polling();
        self.profile_generation.fetch_add(1, Ordering::SeqCst);
        *lock(&self.loading) = false;
        *lock(&self.status_message) = None;
        *lock(&self.error_message) = None;
    }

    fn is_polling_for(&self, owner: DeviceFlowOwner) -> bool {
        lock(&self.poll_owner).is_some_and(|(generation, running)| {
            running == owner && generation == self.poll_generation.load(Ordering::SeqCst)
        })
    }
}

/// `TraktAuthRepository.onProfileChanged`: stops the poll of the previous profile and resumes
/// the new profile's pending code, if any (`TraktAuthRepository.kt:100-103, 726-743`).
pub(crate) fn on_profile_changed(app: &AppHandle, api: &ApiState) {
    app.state::<TraktShell>().reset_for_new_profile();
    resume_pending_poll(app, api);
    emit_ui(app, api);
}

/// `TraktAuthRepository.clearLocalState` (from `LocalAccountDataCleaner.wipe`): the poll stops.
pub(crate) fn clear_local_state(app: &AppHandle) {
    app.state::<TraktShell>().reset_for_new_profile();
}

/// `TraktSyncRepository.clearCurrentProfile()` and `TraktLibraryRepository.clearCurrentProfile()`:
/// a sign-in or sign-out of `profile` forgets what was stored of its earlier session. Never under
/// [`refresh_mutex`]: it waits for a running sync, whose requests may need that lock.
async fn clear_provider_state(app: &AppHandle, api: &std::sync::Arc<ApiState>, profile: i32) {
    crate::trakt_sync::clear_profile(app, api, profile).await;
    app.state::<crate::trakt_library::TraktLibrary>()
        .clear_profile(api, profile);
    // The progress source may be another one now.
    crate::watch_progress::notify(app, profile);
}

pub(crate) fn credentials() -> TraktCredentials {
    let read = |key: &str, compiled: Option<&str>| {
        crate::build_env::runtime_override(key)
            .or_else(|| compiled.map(ToString::to_string))
            .map(|s| s.trim().to_string())
            .unwrap_or_default()
    };
    TraktCredentials {
        client_id: read("TRAKT_CLIENT_ID", option_env!("TRAKT_CLIENT_ID")),
        client_secret: read("TRAKT_CLIENT_SECRET", option_env!("TRAKT_CLIENT_SECRET")),
    }
}

pub(crate) fn base_url() -> String {
    crate::build_env::runtime_override("TRAKT_API_BASE")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| TRAKT_BASE_URL.to_string())
}

fn client() -> TraktClient {
    TraktClient::with_base_url(base_url(), credentials())
}

pub(crate) fn is_connected(api: &ApiState) -> bool {
    credentials().is_configured() && load_auth_state(api).is_authenticated()
}

fn token_expired_or_expiring(auth: &TraktAuthState) -> bool {
    let (Some(created_at), Some(expires_in)) = (auth.created_at, auth.expires_in) else {
        return true;
    };
    let now_seconds = nuvio_core::release_date::now_epoch_ms() / 1000;
    now_seconds
        >= created_at
            .saturating_add(expires_in)
            .saturating_sub(REFRESH_MARGIN_MS / 1000)
}

fn refresh_result_is_stale(
    profile_changed: bool,
    stored_refresh_token: Option<&str>,
    used_refresh_token: &str,
) -> bool {
    profile_changed || stored_refresh_token != Some(used_refresh_token)
}

/// The app, for the Trakt readers that run without one (progress poll, watched pull, related
/// titles, episode mapping), so a rejected refresh always reaches the UI.
static APP: std::sync::OnceLock<AppHandle> = std::sync::OnceLock::new();

/// Called once at startup, after `TraktShell` is managed.
pub(crate) fn install(app: &AppHandle) {
    let _ = APP.set(app.clone());
}

/// `invalidateCredentials`: whichever reader found the rejected refresh, the card shows
/// `trakt_authorization_expired_reconnect` (`TraktAuthRepository.kt:716-724`).
fn publish_reconnect_error(app: Option<&AppHandle>, api: &ApiState) {
    let Some(app) = app.or_else(|| APP.get()) else {
        return;
    };
    let shell = app.state::<TraktShell>();
    *lock(&shell.loading) = false;
    *lock(&shell.status_message) = None;
    *lock(&shell.error_message) = Some(RECONNECT_ERROR_KEY.into());
    emit_ui(app, api);
}

async fn refresh_auth_state(
    api: &ApiState,
    app: Option<&AppHandle>,
    trakt: &TraktClient,
) -> Option<TraktAuthState> {
    let _guard = refresh_mutex().lock().await;
    let profile = api.profile();
    let stored = load_auth_state(api);
    if !stored.is_authenticated() {
        return None;
    }
    if !token_expired_or_expiring(&stored) {
        return Some(stored);
    }
    let refresh_token = stored.refresh_token.clone()?;
    let result = trakt
        .refresh_token_outcome(api.addon_client().http(), &refresh_token)
        .await;
    let latest = load_auth_state(api);
    if refresh_result_is_stale(
        api.profile() != profile,
        latest.refresh_token.as_deref(),
        &refresh_token,
    ) {
        return None;
    }
    match result {
        Ok(refreshed) => {
            let mut next = latest;
            next.access_token = Some(refreshed.access_token);
            next.refresh_token = Some(refreshed.refresh_token);
            if refreshed.token_type.is_some() {
                next.token_type = refreshed.token_type;
            }
            next.created_at = Some(refreshed.created_at);
            next.expires_in = Some(refreshed.expires_in);
            if api.profile() != profile
                || load_auth_state(api).refresh_token.as_deref() != Some(refresh_token.as_str())
            {
                return None;
            }
            let _ = save_auth_state(api, &next);
            Some(next)
        }
        Err(TraktTokenRefreshFailure::InvalidCredentials) => {
            let _ = save_auth_state(api, &TraktAuthState::default());
            publish_reconnect_error(app, api);
            None
        }
        Err(TraktTokenRefreshFailure::Transient(error)) => {
            log::warn!("Trakt token refresh failed: {error}");
            None
        }
    }
}

async fn authorized_client_inner(api: &ApiState, app: Option<&AppHandle>) -> Option<(TraktClient, String)> {
    if !credentials().is_configured() {
        return None;
    }
    let auth = load_auth_state(api);
    if !auth.is_authenticated() {
        return None;
    }
    let trakt = client();
    let auth = if token_expired_or_expiring(&auth) {
        refresh_auth_state(api, app, &trakt).await?
    } else {
        auth
    };
    auth.access_token
        .filter(|token| !token.trim().is_empty())
        .map(|token| (trakt, token))
}

pub(crate) async fn authorized_client(api: &ApiState) -> Option<(TraktClient, String)> {
    authorized_client_inner(api, None).await
}

pub(crate) async fn authorized_client_with_app(
    app: &AppHandle,
    api: &ApiState,
) -> Option<(TraktClient, String)> {
    authorized_client_inner(api, Some(app)).await
}

fn load_auth_state(api: &ApiState) -> TraktAuthState {
    api.get_setting(TRAKT_AUTH_KEY)
        .ok()
        .flatten()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

fn save_auth_state(api: &ApiState, state: &TraktAuthState) -> Result<(), String> {
    save_auth_state_for(api, api.profile(), state)
}

/// `TraktAuthStorage.loadPayload(profileId)`: one profile's state, whichever is active.
fn load_auth_state_for(api: &ApiState, profile: i32) -> TraktAuthState {
    api.database()
        .get_setting(&nuvio_storage::profile_setting_key(TRAKT_AUTH_KEY, profile))
        .ok()
        .flatten()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

/// `persist(profileId)`.
fn save_auth_state_for(api: &ApiState, profile: i32, state: &TraktAuthState) -> Result<(), String> {
    let raw = serde_json::to_string(state).map_err(|e| e.to_string())?;
    api.database()
        .set_setting(&nuvio_storage::profile_setting_key(TRAKT_AUTH_KEY, profile), &raw)
        .map_err(|e| e.to_string())
}

/// `completeAuthorizationWithToken`: stores an approved token on the flow's profile, and only
/// while that session and profile are still the active ones (`TraktAuthRepository.kt:593`).
fn store_approved_token(api: &ApiState, owner: DeviceFlowOwner, token: &TokenResponse) -> bool {
    if !owner.is_current(api) {
        return false;
    }
    let mut auth = load_auth_state_for(api, owner.profile);
    auth.clear_pending();
    auth.access_token = Some(token.access_token.clone());
    auth.refresh_token = Some(token.refresh_token.clone());
    auth.token_type = token.token_type.clone();
    auth.created_at = Some(token.created_at);
    auth.expires_in = Some(token.expires_in);
    save_auth_state_for(api, owner.profile, &auth).is_ok()
}

/// `refreshUserSettings` after the approval: the username and slug, on the flow's profile.
fn store_user_profile(api: &ApiState, owner: DeviceFlowOwner, profile: Option<&TraktUserProfile>) {
    let Some(profile) = profile else {
        return;
    };
    if !owner.is_current(api) {
        return;
    }
    let mut auth = load_auth_state_for(api, owner.profile);
    if !auth.is_authenticated() {
        return;
    }
    auth.username = profile.username.clone();
    auth.user_slug = profile.slug.clone();
    let _ = save_auth_state_for(api, owner.profile, &auth);
}

/// Clears the pending code of the flow's profile (expired, denied or failed).
fn clear_pending_for(api: &ApiState, owner: DeviceFlowOwner) {
    if owner.session != api.session_id() {
        return;
    }
    let mut auth = load_auth_state_for(api, owner.profile);
    auth.clear_pending();
    let _ = save_auth_state_for(api, owner.profile, &auth);
}

fn load_comments_enabled(api: &ApiState) -> bool {
    api.get_setting(TRAKT_COMMENTS_KEY)
        .ok()
        .flatten()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(true)
}

pub(crate) fn snapshot_ui(app: &AppHandle, api: &ApiState) -> TraktAuthUiState {
    let shell = app.state::<TraktShell>();
    let auth = load_auth_state(api);
    let (is_syncing, sync_error_message) = crate::trakt_sync::card_sync_state(app, api);
    TraktAuthUiState {
        is_syncing,
        sync_error_message,
        ..auth.to_ui_state(
            credentials().is_configured(),
            *lock(&shell.loading),
            lock(&shell.status_message).clone(),
            lock(&shell.error_message).clone(),
            load_comments_enabled(api),
        )
    }
}

pub(crate) fn emit_ui(app: &AppHandle, api: &ApiState) {
    let _ = app.emit(EVENT_TRAKT_AUTH, snapshot_ui(app, api));
}

#[tauri::command]
pub fn trakt_auth_state(app: AppHandle, state: ActiveApi) -> TraktAuthUiState {
    resume_pending_poll(&app, &state);
    snapshot_ui(&app, &state)
}

/// `startDevicePollingIfNeeded` for the active profile (`loadFromDisk`, `:742`): resumes its
/// pending code unless a poll of this session and profile is already running.
fn resume_pending_poll(app: &AppHandle, api: &ApiState) {
    let shell = app.state::<TraktShell>();
    let owner = DeviceFlowOwner::of(api);
    if shell.is_polling_for(owner) {
        return;
    }
    let mut auth = load_auth_state_for(api, owner.profile);
    if auth.is_authenticated() || !auth.has_pending_device() {
        return;
    }
    let now_ms = nuvio_core::release_date::now_epoch_ms();
    let expires_at_ms = auth.pending_device_expires_at_millis.unwrap_or(0);
    if now_ms >= expires_at_ms {
        auth.clear_pending();
        let _ = save_auth_state_for(api, owner.profile, &auth);
        *lock(&shell.status_message) = None;
        *lock(&shell.error_message) = Some("trakt_device_authorization_expired".into());
        return;
    }
    if let Some(device_code) = auth.pending_device_code.clone() {
        let base_interval = auth.pending_device_interval_seconds.unwrap_or(5).max(1) as u64;
        *lock(&shell.status_message) = Some("trakt_device_authorization_waiting".into());
        spawn_poller(app, owner, device_code, base_interval, expires_at_ms);
    }
}

/// `true` while the flow's session and profile are the active ones.
fn flow_is_current(app: &AppHandle, owner: DeviceFlowOwner) -> bool {
    app.state::<Shell>()
        .active()
        .is_some_and(|api| owner.is_current(&api))
}

fn spawn_poller(
    app: &AppHandle,
    owner: DeviceFlowOwner,
    device_code: String,
    base_interval: u64,
    expires_at_ms: i64,
) {
    let shell = app.state::<TraktShell>();
    let generation = shell.poll_generation.fetch_add(1, Ordering::SeqCst) + 1;
    *lock(&shell.poll_owner) = Some((generation, owner));
    let poll_app = app.clone();
    tauri::async_runtime::spawn(async move {
        poll_device_token(
            &poll_app,
            owner,
            generation,
            &device_code,
            base_interval,
            expires_at_ms,
        )
        .await;
        let shell = poll_app.state::<TraktShell>();
        let mut running = lock(&shell.poll_owner);
        if running.is_some_and(|(running_generation, _)| running_generation == generation) {
            *running = None;
        }
    });
}

/// `pollDeviceAuthorization`: stops when another poll took over or when the session or profile
/// it was started on is no longer active (`TraktAuthRepository.kt:361-368`); every write goes
/// to that profile.
async fn poll_device_token(
    app: &AppHandle,
    owner: DeviceFlowOwner,
    generation: u64,
    device_code: &str,
    base_interval: u64,
    expires_at_ms: i64,
) {
    let mut interval_secs = base_interval;
    loop {
        tokio::time::sleep(Duration::from_secs(interval_secs)).await;
        let shell = app.state::<TraktShell>();
        if shell.poll_generation.load(Ordering::SeqCst) != generation {
            return;
        }
        let Some(api) = app.state::<Shell>().active() else {
            return;
        };
        if !owner.is_current(&api) {
            return;
        }
        if nuvio_core::release_date::now_epoch_ms() >= expires_at_ms {
            clear_pending_for(&api, owner);
            *lock(&shell.status_message) = None;
            *lock(&shell.error_message) = Some("trakt_device_authorization_expired".into());
            emit_ui(app, &api);
            return;
        }
        let trakt = client();
        let polled = trakt
            .poll_device_token(api.addon_client().http(), device_code)
            .await;
        // `devicePollingJob?.cancel()`: a poll that was cancelled (Cancel, a new Connect, a
        // profile change) while its request ran never reaches a result, not even `Failed`, so
        // it cannot clear the pending code of the flow that replaced it.
        if shell.poll_generation.load(Ordering::SeqCst) != generation || !flow_is_current(app, owner) {
            return;
        }
        let poll = match polled {
            Ok(result) => result,
            Err(err) => {
                log::warn!("Trakt device token poll error: {err}");
                clear_pending_for(&api, owner);
                *lock(&shell.status_message) = None;
                *lock(&shell.error_message) = Some("trakt_sign_in_complete_failed".into());
                emit_ui(app, &api);
                return;
            }
        };
        match poll {
            DeviceTokenPoll::Pending => {
                *lock(&shell.status_message) = Some("trakt_device_authorization_waiting".into());
                *lock(&shell.error_message) = None;
            }
            DeviceTokenPoll::SlowDown => {
                interval_secs = interval_secs.saturating_add(base_interval);
                *lock(&shell.status_message) = Some("trakt_device_authorization_waiting".into());
                *lock(&shell.error_message) = None;
            }
            DeviceTokenPoll::Expired => {
                clear_pending_for(&api, owner);
                *lock(&shell.status_message) = None;
                *lock(&shell.error_message) = Some("trakt_device_authorization_expired".into());
                emit_ui(app, &api);
                return;
            }
            DeviceTokenPoll::Denied => {
                clear_pending_for(&api, owner);
                *lock(&shell.status_message) = None;
                *lock(&shell.error_message) = Some("trakt_authorization_denied".into());
                emit_ui(app, &api);
                return;
            }
            DeviceTokenPoll::Failed(msg) => {
                clear_pending_for(&api, owner);
                *lock(&shell.status_message) = None;
                *lock(&shell.error_message) = Some(
                    msg.filter(|value| !value.trim().is_empty())
                        .unwrap_or_else(|| "trakt_sign_in_complete_failed".into()),
                );
                emit_ui(app, &api);
                return;
            }
            DeviceTokenPoll::Authorized(token) => {
                if !store_approved_token(&api, owner, &token) {
                    return;
                }
                // No row of an earlier Trakt session stays.
                clear_provider_state(app, &api, owner.profile).await;
                // `refreshUserSettings(profileId)` after the token is stored.
                let profile = trakt
                    .fetch_user_profile(api.addon_client().http(), &token.access_token)
                    .await
                    .ok();
                if !flow_is_current(app, owner) {
                    return;
                }
                store_user_profile(&api, owner, profile.as_ref());
                *lock(&shell.loading) = false;
                *lock(&shell.status_message) = Some("trakt_connected_status".into());
                *lock(&shell.error_message) = None;
                emit_ui(app, &api);
                // `connectionRefreshIntent = INVALIDATED`: the library refreshes now, and so does
                // the progress when the connection made Trakt its source
                // (`WatchProgressSourceCoordinator`).
                crate::trakt_library::spawn_refresh(app, true);
                if crate::trakt_progress::is_active(&api) {
                    crate::trakt_progress::spawn_forced_refresh(app);
                }
                return;
            }
        }
    }
}

#[tauri::command]
pub async fn trakt_comments_set(
    app: AppHandle,
    state: ActiveApi,
    enabled: bool,
) -> Result<TraktAuthUiState, String> {
    state
        .set_setting(TRAKT_COMMENTS_KEY, &enabled.to_string())
        .map_err(|e| e.to_string())?;
    // `trakt_comments_settings` is part of the profile settings blob (`ProfileSettingsSync.kt:208`).
    state.notify(crate::api::Change::ProfileSettings);
    let ui = snapshot_ui(&app, &state);
    let _ = app.emit(EVENT_TRAKT_AUTH, &ui);
    Ok(ui)
}

#[tauri::command]
pub async fn trakt_comments_fetch(
    app: AppHandle,
    state: ActiveApi,
    kind: String,
    content_id: String,
    page: Option<u32>,
    force_refresh: Option<bool>,
) -> Result<TraktCommentsPage, String> {
    let page = page.unwrap_or(1).max(1);
    if !load_comments_enabled(&state) {
        return Ok(TraktCommentsPage::empty(page));
    }
    let Some((trakt, access_token)) = authorized_client_with_app(&app, &state).await else {
        return Ok(TraktCommentsPage::empty(page));
    };
    trakt
        .fetch_comments_page(
            state.addon_client().http(),
            &access_token,
            &kind,
            &content_id,
            page,
            force_refresh.unwrap_or(false),
        )
        .await
}

#[tauri::command]
pub async fn trakt_connect(app: AppHandle, state: ActiveApi) -> Result<TraktAuthUiState, String> {
    let creds = credentials();
    let shell = app.state::<TraktShell>();
    if !creds.is_configured() {
        *lock(&shell.error_message) = Some("trakt_missing_credentials".into());
        *lock(&shell.status_message) = None;
        let ui = snapshot_ui(&app, &state);
        let _ = app.emit(EVENT_TRAKT_AUTH, &ui);
        return Ok(ui);
    }

    // `startDeviceAuthorization`: the running poll stops and the request belongs to this
    // session, profile and profile generation (`TraktAuthRepository.kt:266-276`).
    let owner = DeviceFlowOwner::of(&state);
    let profile_generation = shell.profile_generation.load(Ordering::SeqCst);
    shell.stop_polling();
    *lock(&shell.loading) = true;
    *lock(&shell.status_message) = Some("trakt_device_authorization_starting".into());
    *lock(&shell.error_message) = None;
    emit_ui(&app, &state);

    let trakt = client();
    let requested = trakt.request_device_code(state.addon_client().http()).await;
    // `if (currentProfileId != profileId || profileGeneration != generation) return` (`:294`).
    if !flow_is_current(&app, owner) || shell.profile_generation.load(Ordering::SeqCst) != profile_generation
    {
        return Ok(snapshot_ui(&app, &state));
    }
    let code = match requested {
        Ok(code) if !code.device_code.trim().is_empty() && !code.user_code.trim().is_empty() => code,
        Ok(_) | Err(_) => {
            *lock(&shell.loading) = false;
            *lock(&shell.status_message) = None;
            *lock(&shell.error_message) = Some("trakt_device_authorization_failed".into());
            let ui = snapshot_ui(&app, &state);
            let _ = app.emit(EVENT_TRAKT_AUTH, &ui);
            return Ok(ui);
        }
    };

    let now_ms = nuvio_core::release_date::now_epoch_ms();
    let mut auth = load_auth_state_for(&state, owner.profile);
    auth.pending_device_code = Some(code.device_code.clone());
    auth.pending_device_user_code = Some(code.user_code.clone());
    auth.pending_device_verification_url = Some(code.verification_url_or_default());
    let interval = code.interval_seconds();
    auth.pending_device_interval_seconds = Some(interval);
    auth.pending_device_expires_at_millis = Some(now_ms + code.expires_in_seconds() * 1000);
    save_auth_state_for(&state, owner.profile, &auth)?;

    *lock(&shell.loading) = false;
    *lock(&shell.status_message) = Some("trakt_device_authorization_waiting".into());
    *lock(&shell.error_message) = None;
    let ui = snapshot_ui(&app, &state);
    let _ = app.emit(EVENT_TRAKT_AUTH, &ui);

    let base_interval = interval as u64;
    let expires_at_ms = auth.pending_device_expires_at_millis.unwrap_or(now_ms + 600_000);
    spawn_poller(&app, owner, code.device_code, base_interval, expires_at_ms);
    Ok(ui)
}

#[tauri::command]
pub fn trakt_cancel_connect(app: AppHandle, state: ActiveApi) -> Result<TraktAuthUiState, String> {
    let shell = app.state::<TraktShell>();
    shell.stop_polling();
    let mut auth = load_auth_state(&state);
    auth.clear_pending();
    save_auth_state(&state, &auth)?;
    *lock(&shell.loading) = false;
    // `onCancelAuthorization`: `publish(statusMessage = null, errorMessage = null)`
    // (`TraktAuthRepository.kt:162-168`).
    *lock(&shell.status_message) = None;
    *lock(&shell.error_message) = None;
    let ui = snapshot_ui(&app, &state);
    let _ = app.emit(EVENT_TRAKT_AUTH, &ui);
    Ok(ui)
}

/// `disconnect(profileId)`: the profile is captured before the revoke request, and the empty
/// state is written to it, whichever profile is active when Trakt answers
/// (`TraktAuthRepository.kt:611-643`).
#[tauri::command]
pub async fn trakt_disconnect(app: AppHandle, state: ActiveApi) -> Result<TraktAuthUiState, String> {
    let refresh_guard = refresh_mutex().lock().await;
    let shell = app.state::<TraktShell>();
    let owner = DeviceFlowOwner::of(&state);
    shell.stop_polling();
    let auth = load_auth_state_for(&state, owner.profile);
    if let Some(token) = auth.access_token.as_deref()
        && credentials().is_configured()
    {
        let _ = client().revoke_token(state.addon_client().http(), token).await;
    }
    let saved = save_auth_state_for(&state, owner.profile, &TraktAuthState::default());
    drop(refresh_guard);
    if flow_is_current(&app, owner) {
        app.state::<crate::trakt_episode_mapping::TraktEpisodeMapping>()
            .clear();
    }
    clear_provider_state(&app, &state.shared(), owner.profile).await;
    *lock(&shell.loading) = false;
    // `disconnect`: `statusMessage = trakt_disconnected_status` (`TraktAuthRepository.kt:636-642`).
    *lock(&shell.status_message) = Some("trakt_disconnected_status".into());
    *lock(&shell.error_message) = None;
    saved?;
    let ui = snapshot_ui(&app, &state);
    let _ = app.emit(EVENT_TRAKT_AUTH, &ui);
    Ok(ui)
}

fn trakt_int_or_none(value: i64) -> Option<i64> {
    (1..=i64::from(i32::MAX)).contains(&value).then_some(value)
}

/// `TraktScrobbleRepository.buildItem(media)` (`TraktScrobbleRepository.kt:188-220`): a movie
/// only when the media kind is `MOVIE`; every other kind needs an episode with a season, or
/// nothing is sent. The ids come from the merged tracking reference (`parent + video`).
fn build_scrobble_item_from_media(media: &TrackingMediaReference) -> Option<TraktScrobbleItem> {
    let ids = TraktExternalIds {
        trakt: media.ids.trakt.and_then(trakt_int_or_none),
        imdb: media.ids.imdb.clone().filter(|value| !value.trim().is_empty()),
        tmdb: media.ids.tmdb.and_then(trakt_int_or_none),
        slug: None,
    };
    if !ids.has_any() {
        return None;
    }
    if media.kind == TrackingMediaKind::Movie {
        return Some(TraktScrobbleItem::Movie {
            title: media.title.clone(),
            year: media.year,
            ids,
        });
    }
    let input = episode_mapping_input(media)?;
    Some(TraktScrobbleItem::Episode {
        show_title: media.title.clone(),
        show_year: media.year,
        show_ids: ids,
        season: input.season,
        number: input.episode,
        episode_title: input.episode_title,
    })
}

/// `TraktEpisodeMappingInput`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct EpisodeMappingInput {
    content_id: String,
    content_type: String,
    video_id: Option<String>,
    season: i32,
    episode: i32,
    episode_title: Option<String>,
}

/// `TrackingMediaReference.toTraktEpisodeMappingInput()` (`TraktScrobbleRepository.kt:59-75`):
/// the reference's catalog ids, so a media-server episode is mapped with the meta's IMDb id
/// (`snapshotTrackingScrobbleItemInputs`) and not with its `srv1:` ids.
fn episode_mapping_input(media: &TrackingMediaReference) -> Option<EpisodeMappingInput> {
    let episode = media.episode.as_ref()?;
    let season = episode.season?;
    let catalog = media.catalog.as_ref();
    let content_id = catalog
        .map(|catalog| catalog.content_id.as_str())
        .filter(|value| !value.trim().is_empty())
        .map(str::to_string)
        .or_else(|| media.ids.imdb.clone().filter(|value| !value.trim().is_empty()))
        .or_else(|| media.ids.tmdb.map(|value| format!("tmdb:{value}")))
        .or_else(|| media.ids.trakt.map(|value| format!("trakt:{value}")))?;
    Some(EpisodeMappingInput {
        content_id,
        content_type: catalog
            .map(|catalog| catalog.content_type.as_str())
            .filter(|value| !value.trim().is_empty())
            .unwrap_or("series")
            .to_string(),
        video_id: catalog
            .and_then(|catalog| catalog.video_id.clone())
            .filter(|value| !value.trim().is_empty()),
        season,
        episode: episode.number,
        episode_title: episode.title.clone(),
    })
}

/// Runs one Trakt scrobble to completion (`scrobble`, `sendScrobble`): the completion gate, auth
/// refresh, episode mapping, dedupe window, the stop retries, and what a stop changed in the snapshot.
pub async fn scrobble_now(
    app: &AppHandle,
    profile_id: i32,
    action: TraktScrobbleAction,
    event: &TrackingScrobbleEvent,
) {
    if !credentials().is_configured() || !lock(&app.state::<TraktShell>().deduper).allows(action, event) {
        return;
    }
    let media = &event.media;
    let Some(item) = build_scrobble_item_from_media(media) else {
        return;
    };
    let progress_pct = event.progress_percent.clamp(0.0, 100.0) as f32;
    let Some(api) = app.state::<Shell>().active() else {
        return;
    };
    // `TraktScrobbleRepository.sendScrobble`: only the active profile scrobbles.
    if api.profile() != profile_id {
        return;
    }
    let Some((trakt, access_token)) = authorized_client_with_app(app, &api).await else {
        return;
    };
    // `TraktEpisodeMappingService.resolveEpisodeMapping` with `toTraktEpisodeMappingInput()`: an
    // addon episode numbered differently from Trakt is sent with Trakt's numbers.
    let mut item = item;
    if let TraktScrobbleItem::Episode { season, number, .. } = &mut item
        && let Some(input) = episode_mapping_input(media)
        && let Some(mapped) = app
            .state::<crate::trakt_episode_mapping::TraktEpisodeMapping>()
            .resolve_episode_mapping(
                &api,
                Some(&input.content_id),
                Some(&input.content_type),
                input.video_id.as_deref(),
                Some(input.season),
                Some(input.episode),
                input.episode_title.as_deref(),
            )
            .await
    {
        *season = mapped.season;
        *number = mapped.episode;
    }
    // `TraktScrobbleRepository.sendScrobble`: the dedupe window is checked on the mapped
    // item, right before sending, and the stamp is recorded only after a successful send.
    let now_ms = nuvio_core::release_date::now_epoch_ms();
    let item_key = item.item_key();
    {
        let shell = app.state::<TraktShell>();
        let deduper = lock(&shell.deduper);
        if deduper.should_skip(profile_id, action, &item_key, progress_pct, now_ms) {
            return;
        }
    }
    let sent = match trakt
        .send_scrobble(
            api.addon_client().http(),
            &access_token,
            action,
            &item,
            progress_pct,
        )
        .await
    {
        Ok(sent) => sent,
        Err(error) => {
            log::warn!("{error}");
            return;
        }
    };
    {
        let shell = app.state::<TraktShell>();
        let mut deduper = lock(&shell.deduper);
        deduper.record(
            profile_id,
            action,
            item_key,
            progress_pct,
            nuvio_core::release_date::now_epoch_ms(),
        );
        deduper.record_completion(action, event);
    }
    if action == TraktScrobbleAction::Stop {
        let now_ms = nuvio_core::release_date::now_epoch_ms();
        let receipt = item.stop_receipt(sent.action.as_deref(), progress_pct, now_ms);
        crate::trakt_sync::commit_stop(app, &api, receipt).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nuvio_trackers::WatchProgressPlaybackSession;

    pub(super) fn build_scrobble_item(progress: &WatchProgressPlaybackSession) -> Option<TraktScrobbleItem> {
        build_scrobble_item_from_media(&crate::mdblist_tracking::playback_reference(progress))
    }

    fn session(
        content_type: &str,
        parent: &str,
        video: &str,
        season: Option<i32>,
        episode: Option<i32>,
    ) -> WatchProgressPlaybackSession {
        WatchProgressPlaybackSession {
            profile_id: 1,
            content_type: content_type.into(),
            parent_meta_id: parent.into(),
            parent_meta_type: content_type.into(),
            video_id: video.into(),
            title: "Example Show".into(),
            season_number: season,
            episode_number: episode,
            ..WatchProgressPlaybackSession::default()
        }
    }

    #[test]
    fn series_without_season_is_not_scrobbled_as_movie() {
        for progress in [
            session("series", "tmdb:1399", "tmdb:1399:5", None, Some(5)),
            session("series", "tmdb:1399", "tmdb:1399", None, None),
        ] {
            let item = build_scrobble_item(&progress);
            assert!(
                !matches!(item, Some(TraktScrobbleItem::Movie { .. })),
                "a show without season/episode must not become a movie: {item:?}"
            );
            assert!(item.is_none());
        }
    }

    #[test]
    fn movie_and_episode_scrobbles_come_from_the_media_kind() {
        let movie = build_scrobble_item(&session("movie", "tmdb:550", "tmdb:550", None, None));
        assert!(matches!(
            movie,
            Some(TraktScrobbleItem::Movie {
                ids: TraktExternalIds { tmdb: Some(550), .. },
                ..
            })
        ));
        let episode = build_scrobble_item(&session("series", "tmdb:1399", "tmdb:1399:2:3", Some(2), Some(3)));
        assert!(matches!(
            episode,
            Some(TraktScrobbleItem::Episode {
                season: 2,
                number: 3,
                ..
            })
        ));
    }

    #[test]
    fn server_item_scrobble_uses_meta_imdb_or_sends_nothing() {
        let mut without_imdb = session(
            "movie",
            "srv1:c2VydmVyOml0ZW0",
            "srv1:c2VydmVyOml0ZW0",
            None,
            None,
        );
        without_imdb.title = "Example Movie".into();
        without_imdb.imdb_id = None;
        let reference = crate::mdblist_tracking::playback_reference(&without_imdb);
        assert!(!reference.has_resolvable_identity());
        assert!(build_scrobble_item(&without_imdb).is_none());

        let mut with_imdb = without_imdb.clone();
        with_imdb.imdb_id = Some("tt1234567".into());
        let reference = crate::mdblist_tracking::playback_reference(&with_imdb);
        assert_eq!(reference.ids.imdb.as_deref(), Some("tt1234567"));
        assert!(reference.ids.tmdb.is_none());
        assert!(
            reference
                .catalog
                .as_ref()
                .is_some_and(|catalog| catalog.video_id.is_none())
        );
        assert!(matches!(
            build_scrobble_item(&with_imdb),
            Some(TraktScrobbleItem::Movie {
                ids: TraktExternalIds {
                    imdb: Some(imdb),
                    trakt: None,
                    tmdb: None,
                    ..
                },
                ..
            }) if imdb == "tt1234567"
        ));
    }

    #[test]
    fn token_refresh_window_and_stale_refresh_result() {
        let now_seconds = nuvio_core::release_date::now_epoch_ms() / 1000;
        let valid = TraktAuthState {
            created_at: Some(now_seconds),
            expires_in: Some(3600),
            refresh_token: Some("refresh-token".into()),
            ..TraktAuthState::default()
        };
        assert!(!token_expired_or_expiring(&valid));
        let inside_margin = TraktAuthState {
            expires_in: Some(30),
            ..valid.clone()
        };
        assert!(token_expired_or_expiring(&inside_margin));
        assert!(token_expired_or_expiring(&TraktAuthState {
            created_at: None,
            expires_in: Some(3600),
            ..valid.clone()
        }));
        assert!(token_expired_or_expiring(&TraktAuthState {
            created_at: Some(now_seconds),
            expires_in: None,
            ..valid
        }));

        assert!(!refresh_result_is_stale(
            false,
            Some("refresh-token"),
            "refresh-token"
        ));
        assert!(refresh_result_is_stale(
            true,
            Some("refresh-token"),
            "refresh-token"
        ));
        assert!(refresh_result_is_stale(
            false,
            Some("another-session"),
            "refresh-token"
        ));
        assert!(refresh_result_is_stale(false, None, "refresh-token"));
    }
}

/// Regression tests of the 2026-12-18 tracking reads audit.
#[cfg(test)]
mod tracking_reads_tests {
    use super::*;
    use nuvio_net::{HttpClient, ImageCache, NetConfig};
    use nuvio_storage::Database;
    use std::sync::Arc;

    fn state(root: &std::path::Path) -> Arc<ApiState> {
        let database = Arc::new(Database::open(&root.join("nuvio.db")).unwrap());
        let http = HttpClient::new(NetConfig::default()).unwrap();
        let images = ImageCache::new(http.clone(), root.join("images"), 1024).unwrap();
        Arc::new(ApiState::new(database, http, images))
    }

    /// `trakt.rs` without its test modules.
    fn production() -> &'static str {
        let source = include_str!("trakt.rs");
        &source[..source.find("\n#[cfg(test)]").unwrap_or(source.len())]
    }

    fn section<'a>(source: &'a str, start: &str, end: &str) -> &'a str {
        let from = source.find(start).unwrap_or_else(|| panic!("{start} not found"));
        let rest = &source[from + start.len()..];
        let to = rest.find(end).unwrap_or(rest.len());
        &source[from..from + start.len() + to]
    }

    fn connected(access: &str) -> TraktAuthState {
        TraktAuthState {
            access_token: Some(access.into()),
            refresh_token: Some(format!("{access}-refresh")),
            created_at: Some(nuvio_core::release_date::now_epoch_ms() / 1000),
            expires_in: Some(7_776_000),
            username: Some(format!("{access}-user")),
            ..TraktAuthState::default()
        }
    }

    fn pending() -> TraktAuthState {
        TraktAuthState {
            pending_device_code: Some("device-a".into()),
            pending_device_user_code: Some("ABCD-1234".into()),
            pending_device_verification_url: Some("https://trakt.tv/activate".into()),
            pending_device_interval_seconds: Some(5),
            pending_device_expires_at_millis: Some(nuvio_core::release_date::now_epoch_ms() + 600_000),
            ..TraktAuthState::default()
        }
    }

    fn token(access: &str) -> TokenResponse {
        TokenResponse {
            access_token: access.into(),
            refresh_token: format!("{access}-refresh"),
            token_type: Some("bearer".into()),
            expires_in: 7_776_000,
            created_at: nuvio_core::release_date::now_epoch_ms() / 1000,
        }
    }

    /// TRR-01: a code started on profile 1 and approved while profile 2 is active is dropped
    /// (`completeAuthorizationWithToken`, `TraktAuthRepository.kt:593`); profile 2 keeps its own
    /// Trakt account. Back on profile 1 the approval is stored there only.
    #[test]
    fn device_approval_is_stored_only_on_the_profile_that_started_it() {
        let dir = tempfile::tempdir().unwrap();
        let api = state(dir.path());
        api.set_profile(2, 2);
        save_auth_state(&api, &connected("profile-two")).unwrap();
        api.set_profile(1, 1);
        save_auth_state(&api, &pending()).unwrap();
        let owner = DeviceFlowOwner::of(&api);

        api.set_profile(2, 2);
        assert!(!store_approved_token(&api, owner, &token("approved-on-one")));
        assert_eq!(
            load_auth_state_for(&api, 2).access_token.as_deref(),
            Some("profile-two"),
            "profile 2's own Trakt account must survive"
        );
        assert!(load_auth_state_for(&api, 1).access_token.is_none());

        api.set_profile(1, 1);
        assert!(store_approved_token(&api, owner, &token("approved-on-one")));
        let one = load_auth_state_for(&api, 1);
        assert_eq!(one.access_token.as_deref(), Some("approved-on-one"));
        assert!(!one.has_pending_device());
        assert_eq!(
            load_auth_state_for(&api, 2).access_token.as_deref(),
            Some("profile-two")
        );
    }

    /// TRR-01: an approval for a flow of another account session is dropped.
    #[test]
    fn device_approval_of_a_previous_session_is_dropped() {
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        let previous = state(first.path());
        let next = state(second.path());
        previous.set_profile(1, 1);
        next.set_profile(1, 1);
        let owner = DeviceFlowOwner::of(&previous);
        assert!(!owner.is_current(&next));
        assert!(!store_approved_token(
            &next,
            owner,
            &token("approved-before-sign-out")
        ));
        assert!(load_auth_state_for(&next, 1).access_token.is_none());
    }

    /// TRR-01: the username read after the approval goes to the flow's profile only.
    #[test]
    fn user_profile_is_stored_on_the_flow_profile() {
        let dir = tempfile::tempdir().unwrap();
        let api = state(dir.path());
        api.set_profile(1, 1);
        let owner = DeviceFlowOwner::of(&api);
        assert!(store_approved_token(&api, owner, &token("approved")));
        let profile = TraktUserProfile {
            username: Some("someone".into()),
            slug: Some("someone".into()),
        };
        api.set_profile(2, 2);
        store_user_profile(&api, owner, Some(&profile));
        assert!(load_auth_state_for(&api, 1).username.is_none());
        assert!(load_auth_state_for(&api, 2).username.is_none());
        api.set_profile(1, 1);
        store_user_profile(&api, owner, Some(&profile));
        assert_eq!(load_auth_state_for(&api, 1).username.as_deref(), Some("someone"));
    }

    /// TRR-01: Disconnect writes the empty state to the profile captured before the revoke
    /// (`persist(profileId)`), whichever profile is active afterwards.
    #[test]
    fn explicit_profile_writes_ignore_the_active_profile() {
        let dir = tempfile::tempdir().unwrap();
        let api = state(dir.path());
        api.set_profile(1, 1);
        save_auth_state(&api, &connected("profile-one")).unwrap();
        api.set_profile(2, 2);
        save_auth_state(&api, &connected("profile-two")).unwrap();
        save_auth_state_for(&api, 1, &TraktAuthState::default()).unwrap();
        assert!(!load_auth_state_for(&api, 1).is_authenticated());
        assert_eq!(load_auth_state(&api).access_token.as_deref(), Some("profile-two"));
    }

    /// TRR-01: a running poll belongs to one session and profile; stopping it or a profile change
    /// ends it, so another profile's pending code is resumed (`startDevicePollingIfNeeded`).
    #[test]
    fn running_poll_is_tracked_per_owner() {
        let shell = TraktShell::default();
        let one = DeviceFlowOwner {
            session: 7,
            profile: 1,
        };
        let two = DeviceFlowOwner {
            session: 7,
            profile: 2,
        };
        let generation = shell.poll_generation.fetch_add(1, Ordering::SeqCst) + 1;
        *lock(&shell.poll_owner) = Some((generation, one));
        assert!(shell.is_polling_for(one));
        assert!(!shell.is_polling_for(two));
        *lock(&shell.status_message) = Some("waiting".into());
        let profile_generation = shell.profile_generation.load(Ordering::SeqCst);
        shell.reset_for_new_profile();
        assert!(!shell.is_polling_for(one));
        assert!(lock(&shell.status_message).is_none());
        assert_ne!(
            shell.profile_generation.load(Ordering::SeqCst),
            profile_generation
        );
    }

    /// TRR-05: a refresh rejected with HTTP 400 clears the credentials (as upstream) and the
    /// reconnect message is published through the installed app when the reader has none.
    #[tokio::test]
    async fn rejected_background_refresh_clears_and_publishes() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let dir = tempfile::tempdir().unwrap();
        let api = state(dir.path());
        api.set_profile(1, 1);
        let mut expiring = connected("old-access");
        expiring.created_at = Some(nuvio_core::release_date::now_epoch_ms() / 1000 - 7_776_000);
        save_auth_state(&api, &expiring).unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            if let Ok((mut socket, _)) = listener.accept().await {
                let mut buffer = vec![0_u8; 16 * 1024];
                let _ = socket.read(&mut buffer).await;
                let reply = "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}";
                let _ = socket.write_all(reply.as_bytes()).await;
            }
        });
        let trakt = TraktClient::with_base_url(
            format!("http://{address}"),
            TraktCredentials {
                client_id: "test-client".into(),
                client_secret: "test-secret".into(),
            },
        );
        assert!(refresh_auth_state(&api, None, &trakt).await.is_none());
        assert!(!load_auth_state(&api).is_authenticated());
        let publish = section(production(), "fn publish_reconnect_error", "\n}\n");
        assert!(publish.contains("app.or_else(|| APP.get())"));
    }

    /// The device poll checks its profile owner on every iteration.
    #[test]
    fn device_poll_checks_the_current_owner() {
        let poll = section(production(), "async fn poll_device_token", "\n}\n");
        assert!(poll.contains("owner.is_current(&api)"));
        assert!(poll.contains("store_approved_token(&api, owner, &token)"));
    }

    /// TRR-04: a transport error while polling ends the flow as Failed with
    /// `trakt_sign_in_complete_failed` (`TraktAuthRepository.kt:382-389, 437-447`).
    #[test]
    fn device_poll_transport_error_ends_the_flow() {
        let poll = section(production(), "async fn poll_device_token", "\n}\n");
        let error_arm = section(poll, "Err(err) => {", "\n            }");
        assert!(!error_arm.contains("continue;"));
        assert!(error_arm.contains("clear_pending_for(&api, owner)"));
        assert!(error_arm.contains("trakt_sign_in_complete_failed"));
    }

    /// TRR-04: auth status/error messages are i18n keys
    /// (`TraktAuthRepository.kt:130, 259, 308, 342, 401, 421, 432, 606`).
    #[test]
    fn device_auth_messages_use_i18n_keys() {
        let source = production();
        for literal in [
            "\"Waiting for Trakt approval…\"",
            "\"Trakt code expired. Try connecting again.\"",
            "\"Trakt authorization was denied.\"",
            "\"Connected to Trakt.\"",
            "\"Trakt credentials are not configured in this build.\"",
        ] {
            assert!(
                !source.contains(literal),
                "hard-coded English Trakt auth text {literal}"
            );
        }
        for key in [
            "trakt_device_authorization_waiting",
            "trakt_device_authorization_starting",
            "trakt_device_authorization_expired",
            "trakt_device_authorization_failed",
            "trakt_sign_in_complete_failed",
            "trakt_authorization_denied",
            "trakt_connected_status",
            "trakt_disconnected_status",
            "trakt_missing_credentials",
        ] {
            assert!(source.contains(key), "missing Trakt auth key {key}");
        }
    }
}

#[cfg(test)]
#[path = "review_tracking_deepseek_tests.rs"]
mod review_tracking_deepseek_tests;
