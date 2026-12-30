//! `SimklAuthModels.kt`, `SimklPinAuthorization.kt`, `SimklAuthRepository.kt` and
//! `SimklPlatform.desktop.kt` (`SimklAuthStorage`) at `upstream/Dev` @ `3bc13a527`, desktop path:
//! the PIN sign-in (`/oauth/pin`, polling `/oauth/pin/{code}`), the per-profile metadata and
//! access token, the user settings (`/users/settings`) and the generation that drops the work of
//! a previous account or profile. The browser redirect (PKCE) flow is the mobile path and is not
//! used on desktop.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde::{Deserialize, Serialize};
use tokio::sync::watch;

use super::api::{
    SimklApiClient, SimklApiRequest, SimklCredentialSource, SimklHttpEngine, SimklHttpMethod, SimklNowFn,
    SimklRetryPolicy, SimklSleepFn, encode_url_parameter,
};
use super::rewatch::{FREE_PLAN, is_rewatch_plan_eligible};

/// `SimklAuthStorage` keys (profile scoped).
pub const METADATA_KEY: &str = "simkl_auth_metadata";
pub const ACCESS_TOKEN_KEY: &str = "simkl_access_token";
pub const CODE_VERIFIER_KEY: &str = "simkl_code_verifier";
/// `TOKEN_EXPIRY_SKEW_MS`.
const TOKEN_EXPIRY_SKEW_MS: i64 = 60_000;

/// `SimklConnectionMode`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum SimklConnectionMode {
    #[default]
    Disconnected,
    AwaitingApproval,
    Connected,
}

/// `SimklAuthError`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum SimklAuthError {
    MissingClientId,
    InvalidCallback,
    InvalidCallbackState,
    AuthorizationExpired,
    TokenExchangeFailed,
    InvalidTokenResponse,
    AuthorizationRevoked,
}

/// `SimklAuthUiState`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SimklAuthUiState {
    pub mode: SimklConnectionMode,
    pub credentials_configured: bool,
    pub is_loading: bool,
    pub username: Option<String>,
    pub account_id: Option<i64>,
    /// The plan (`free`, `pro`, `vip`); only the last two record rewatches.
    pub account_type: Option<String>,
    pub token_expires_at_epoch_ms: Option<i64>,
    pub pending_authorization_started_at_epoch_ms: Option<i64>,
    pub uses_pin_flow: bool,
    pub pending_pin_user_code: Option<String>,
    pub pending_pin_verification_url: Option<String>,
    pub pending_pin_expires_at_epoch_ms: Option<i64>,
    pub error: Option<SimklAuthError>,
}

/// `SimklStoredAuthState` (written with `encodeDefaults`, nulls omitted).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SimklStoredAuthState {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_id: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_type: Option<String>,
    pub has_fetched_user_settings: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub settings_activity_watermark: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token_expires_at_epoch_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pending_authorization_state: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pending_authorization_started_at_epoch_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pending_pin_user_code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pending_pin_verification_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pending_pin_interval_seconds: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pending_pin_expires_at_epoch_ms: Option<i64>,
}

fn not_blank(value: &Option<String>) -> bool {
    value.as_deref().is_some_and(|text| !text.trim().is_empty())
}

impl SimklStoredAuthState {
    pub fn has_pending_pin_authorization(&self) -> bool {
        not_blank(&self.pending_pin_user_code)
            && not_blank(&self.pending_pin_verification_url)
            && self.pending_pin_interval_seconds.is_some()
            && self.pending_pin_expires_at_epoch_ms.is_some()
    }

    pub fn has_pending_authorization(&self) -> bool {
        not_blank(&self.pending_authorization_state) || self.has_pending_pin_authorization()
    }

    /// `clearPendingAuthorization` (the code verifier is cleared by the caller).
    fn clear_pending(&mut self) {
        self.pending_authorization_state = None;
        self.pending_authorization_started_at_epoch_ms = None;
        self.pending_pin_user_code = None;
        self.pending_pin_verification_url = None;
        self.pending_pin_interval_seconds = None;
        self.pending_pin_expires_at_epoch_ms = None;
    }
}

/// `SimklSettingsRefreshAction`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SimklSettingsRefreshAction {
    None,
    RecordWatermark,
    Fetch,
}

/// `simklSettingsRefreshAction`.
pub fn simkl_settings_refresh_action(
    state: &SimklStoredAuthState,
    activity_watermark: Option<&str>,
) -> SimklSettingsRefreshAction {
    match activity_watermark.filter(|watermark| !watermark.trim().is_empty()) {
        None => SimklSettingsRefreshAction::None,
        Some(watermark) if Some(watermark) == state.settings_activity_watermark.as_deref() => {
            SimklSettingsRefreshAction::None
        }
        Some(_) if state.settings_activity_watermark.is_none() && state.has_fetched_user_settings => {
            SimklSettingsRefreshAction::RecordWatermark
        }
        Some(_) => SimklSettingsRefreshAction::Fetch,
    }
}

/// `SimklPinResponse`.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct SimklPinResponse {
    #[serde(default)]
    pub result: Option<String>,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub device_code: Option<String>,
    #[serde(default)]
    pub user_code: Option<String>,
    #[serde(default)]
    pub verification_uri: Option<String>,
    #[serde(default)]
    pub verification_url: Option<String>,
    #[serde(default)]
    pub expires_in: Option<i64>,
    #[serde(default)]
    pub interval: Option<i32>,
    #[serde(default)]
    pub access_token: Option<String>,
}

/// `SimklPendingPinAuthorization`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SimklPendingPinAuthorization {
    pub user_code: String,
    pub verification_url: String,
    pub interval_seconds: i32,
    pub expires_at_epoch_ms: i64,
}

/// `SimklPinPollResult`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SimklPinPollResult {
    Authorized(String),
    Pending,
    Gone,
    Failed,
}

fn trimmed(value: &Option<String>) -> Option<String> {
    value
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

impl SimklPinResponse {
    /// `toPendingAuthorization`.
    pub fn to_pending_authorization(&self, now_epoch_ms: i64) -> Option<SimklPendingPinAuthorization> {
        if !self
            .result
            .as_deref()
            .is_some_and(|result| result.eq_ignore_ascii_case("OK"))
        {
            return None;
        }
        let user_code = trimmed(&self.user_code)?;
        let verification_url = trimmed(&self.verification_uri).or_else(|| trimmed(&self.verification_url))?;
        let lifetime_seconds = self.expires_in.map_or(900, |seconds| seconds.max(1));
        Some(SimklPendingPinAuthorization {
            user_code,
            verification_url,
            interval_seconds: self.interval.map_or(5, |interval| interval.max(1)),
            expires_at_epoch_ms: now_epoch_ms + lifetime_seconds * 1_000,
        })
    }

    /// `toPollResult`.
    pub fn to_poll_result(&self) -> SimklPinPollResult {
        let ok = |expected: &str| {
            self.result
                .as_deref()
                .is_some_and(|result| result.eq_ignore_ascii_case(expected))
        };
        if not_blank(&self.device_code) {
            SimklPinPollResult::Gone
        } else if ok("OK") && not_blank(&self.access_token) {
            SimklPinPollResult::Authorized(
                self.access_token
                    .as_deref()
                    .unwrap_or_default()
                    .trim()
                    .to_string(),
            )
        } else if ok("KO") {
            SimklPinPollResult::Pending
        } else {
            SimklPinPollResult::Failed
        }
    }
}

/// `isSimklPinAuthorizationExpired`.
pub fn is_simkl_pin_authorization_expired(expires_at_epoch_ms: Option<i64>, now_epoch_ms: i64) -> bool {
    expires_at_epoch_ms.is_none_or(|expires_at| now_epoch_ms >= expires_at)
}

#[derive(Debug, Default, Deserialize)]
struct SimklUserSettingsResponse {
    #[serde(default)]
    user: Option<SimklUser>,
    #[serde(default)]
    account: Option<SimklAccount>,
}

#[derive(Debug, Default, Deserialize)]
struct SimklUser {
    #[serde(default)]
    name: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct SimklAccount {
    #[serde(default)]
    id: Option<i64>,
    #[serde(default, rename = "type")]
    kind: Option<String>,
}

/// `SimklAuthStorage`: per-profile values.
pub trait SimklAuthPersistence: Send + Sync {
    fn read(&self, profile_id: i32, key: &str) -> Option<String>;
    fn write(&self, profile_id: i32, key: &str, value: Option<&str>);
}

/// A pending PIN to poll: its code, interval and the generation that started it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SimklPinPlan {
    pub user_code: String,
    pub interval_seconds: i32,
    pub generation: u64,
}

/// What `onConnectRequested` does next.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SimklConnectStart {
    /// `MISSING_CLIENT_ID`.
    MissingClientId,
    /// A pending PIN is still valid: open its page and keep polling.
    Existing { url: String, plan: SimklPinPlan },
    /// Request a new PIN for this generation.
    Request { generation: u64 },
}

/// How a polling loop ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SimklPinOutcome {
    /// The account was connected; the sync should refresh (`INVALIDATED`, `AUTHORIZATION`).
    Authorized,
    Stopped,
}

#[derive(Default)]
struct Inner {
    profile_id: i32,
    generation: u64,
    stored: SimklStoredAuthState,
    access_token: Option<String>,
    is_loading: bool,
    error: Option<SimklAuthError>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `SimklAuthRepository` for one account database.
pub struct SimklAuthRepository {
    persistence: Arc<dyn SimklAuthPersistence>,
    credentials_configured: bool,
    now: SimklNowFn,
    inner: Mutex<Inner>,
    state: watch::Sender<SimklAuthUiState>,
    /// `authorizationMutex`.
    authorization: tokio::sync::Mutex<()>,
    /// Shell hook for `SimklSyncRepository.clearLocalState` in `invalidateCredentials`.
    on_invalidated: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
}

impl SimklAuthRepository {
    pub fn new(
        persistence: Arc<dyn SimklAuthPersistence>,
        profile_id: i32,
        credentials_configured: bool,
        now: SimklNowFn,
    ) -> Self {
        let repository = Self {
            persistence,
            credentials_configured,
            now,
            inner: Mutex::new(Inner {
                profile_id,
                ..Inner::default()
            }),
            state: watch::channel(SimklAuthUiState::default()).0,
            authorization: tokio::sync::Mutex::new(()),
            on_invalidated: Mutex::new(None),
        };
        repository.load_from_disk(profile_id);
        repository
    }

    fn now(&self) -> i64 {
        (self.now)()
    }

    pub fn profile_id(&self) -> i32 {
        lock(&self.inner).profile_id
    }

    pub fn generation(&self) -> u64 {
        lock(&self.inner).generation
    }

    pub fn ui_state(&self) -> SimklAuthUiState {
        self.state.borrow().clone()
    }

    pub fn subscribe(&self) -> watch::Receiver<SimklAuthUiState> {
        self.state.subscribe()
    }

    /// Registers the shell's `SimklSyncRepository.clearLocalState` for `invalidateCredentials`.
    pub fn set_invalidation_listener(&self, listener: Arc<dyn Fn() + Send + Sync>) {
        *lock(&self.on_invalidated) = Some(listener);
    }

    pub fn is_authenticated(&self) -> bool {
        lock(&self.inner)
            .access_token
            .as_deref()
            .is_some_and(|token| !token.is_empty())
    }

    pub fn stored_state(&self) -> SimklStoredAuthState {
        lock(&self.inner).stored.clone()
    }

    /// `onProfileChanged` / `loadFromDisk`.
    pub fn select_profile(&self, profile_id: i32) {
        self.load_from_disk(profile_id);
    }

    fn load_from_disk(&self, profile_id: i32) {
        let now = self.now();
        let mut inner = lock(&self.inner);
        inner.profile_id = profile_id;
        inner.generation += 1;
        inner.stored = self
            .persistence
            .read(profile_id, METADATA_KEY)
            .map(|payload| payload.trim().to_string())
            .filter(|payload| !payload.is_empty())
            .and_then(
                |payload| match serde_json::from_str::<SimklStoredAuthState>(&payload) {
                    Ok(stored) => Some(stored),
                    Err(error) => {
                        log::warn!("Failed to parse Simkl auth metadata: {error}");
                        None
                    }
                },
            )
            .unwrap_or_default();
        inner.access_token = self
            .persistence
            .read(profile_id, ACCESS_TOKEN_KEY)
            .filter(|token| !token.trim().is_empty());
        if inner.access_token.is_some()
            && inner
                .stored
                .token_expires_at_epoch_ms
                .is_some_and(|expires_at| now >= expires_at - TOKEN_EXPIRY_SKEW_MS)
        {
            inner.access_token = None;
            self.persistence.write(profile_id, ACCESS_TOKEN_KEY, None);
            inner.stored = SimklStoredAuthState::default();
            self.persist(&inner);
        }
        // Desktop uses the PIN flow: a pending browser redirect is from another platform.
        let wrong_platform = not_blank(&inner.stored.pending_authorization_state);
        let expired = inner.stored.has_pending_pin_authorization()
            && is_simkl_pin_authorization_expired(inner.stored.pending_pin_expires_at_epoch_ms, now);
        if wrong_platform || expired {
            self.clear_pending(&mut inner);
            self.persist(&inner);
        }
        inner.error = None;
        self.publish(&inner);
    }

    fn persist(&self, inner: &Inner) {
        let payload = serde_json::to_string(&inner.stored).unwrap_or_else(|_| "{}".into());
        self.persistence
            .write(inner.profile_id, METADATA_KEY, Some(&payload));
    }

    fn clear_pending(&self, inner: &mut Inner) {
        self.persistence.write(inner.profile_id, CODE_VERIFIER_KEY, None);
        inner.stored.clear_pending();
    }

    fn publish(&self, inner: &Inner) {
        let authenticated = inner
            .access_token
            .as_deref()
            .is_some_and(|token| !token.is_empty());
        let stored = &inner.stored;
        self.state.send_replace(SimklAuthUiState {
            mode: if authenticated {
                SimklConnectionMode::Connected
            } else if stored.has_pending_authorization() {
                SimklConnectionMode::AwaitingApproval
            } else {
                SimklConnectionMode::Disconnected
            },
            credentials_configured: self.credentials_configured,
            is_loading: inner.is_loading,
            username: stored.username.clone(),
            account_id: stored.account_id,
            account_type: stored.account_type.clone(),
            token_expires_at_epoch_ms: stored.token_expires_at_epoch_ms,
            pending_authorization_started_at_epoch_ms: stored.pending_authorization_started_at_epoch_ms,
            uses_pin_flow: true,
            pending_pin_user_code: stored.pending_pin_user_code.clone(),
            pending_pin_verification_url: stored.pending_pin_verification_url.clone(),
            pending_pin_expires_at_epoch_ms: stored.pending_pin_expires_at_epoch_ms,
            error: inner.error,
        });
    }

    fn plan(inner: &Inner) -> Option<SimklPinPlan> {
        inner
            .stored
            .has_pending_pin_authorization()
            .then(|| SimklPinPlan {
                user_code: inner.stored.pending_pin_user_code.clone().unwrap_or_default(),
                interval_seconds: inner.stored.pending_pin_interval_seconds.unwrap_or(5).max(1),
                generation: inner.generation,
            })
    }

    fn expire(&self, inner: &mut Inner) {
        self.clear_pending(inner);
        self.persist(inner);
        inner.is_loading = false;
        inner.error = Some(SimklAuthError::AuthorizationExpired);
        self.publish(inner);
    }

    /// `startPinPollingIfNeeded`: the PIN to poll, if one is pending and valid.
    pub fn polling_plan(&self) -> Option<SimklPinPlan> {
        let now = self.now();
        let mut inner = lock(&self.inner);
        if !inner.stored.has_pending_pin_authorization() {
            return None;
        }
        if is_simkl_pin_authorization_expired(inner.stored.pending_pin_expires_at_epoch_ms, now) {
            self.expire(&mut inner);
            return None;
        }
        if inner.access_token.is_some() {
            return None;
        }
        Self::plan(&inner)
    }

    /// `onConnectRequested` (desktop: `startPinAuthorization`).
    pub fn connect_requested(&self) -> SimklConnectStart {
        let now = self.now();
        let mut inner = lock(&self.inner);
        if !self.credentials_configured {
            inner.error = Some(SimklAuthError::MissingClientId);
            self.publish(&inner);
            return SimklConnectStart::MissingClientId;
        }
        let existing = inner
            .stored
            .pending_pin_verification_url
            .clone()
            .filter(|_| inner.stored.has_pending_pin_authorization())
            .filter(|_| {
                !is_simkl_pin_authorization_expired(inner.stored.pending_pin_expires_at_epoch_ms, now)
            });
        if let Some(url) = existing {
            inner.is_loading = false;
            inner.error = None;
            self.publish(&inner);
            if let Some(plan) = Self::plan(&inner) {
                return SimklConnectStart::Existing { url, plan };
            }
        }
        inner.generation += 1;
        self.clear_pending(&mut inner);
        self.persist(&inner);
        inner.is_loading = true;
        inner.error = None;
        self.publish(&inner);
        SimklConnectStart::Request {
            generation: inner.generation,
        }
    }

    /// `requestPinAuthorization`: the PIN to poll, or `None` (failed or superseded).
    pub async fn request_pin<E: SimklHttpEngine>(
        &self,
        api: &SimklApiClient<E>,
        generation: u64,
    ) -> Option<SimklPinPlan> {
        let mut request = SimklApiRequest::new(SimklHttpMethod::Get, "/oauth/pin");
        request.requires_authentication = false;
        request.retry_policy = SimklRetryPolicy::Never;
        let response = match api.execute(&request).await {
            Ok(response) => Some(response),
            Err(error) => {
                log::warn!("Failed to start Simkl PIN authorization: {error}");
                None
            }
        };
        let now = self.now();
        let mut inner = lock(&self.inner);
        if inner.generation != generation {
            return None;
        }
        let pending = response
            .and_then(|response| serde_json::from_str::<SimklPinResponse>(&response.body).ok())
            .and_then(|response| response.to_pending_authorization(now));
        let Some(pending) = pending else {
            self.clear_pending(&mut inner);
            self.persist(&inner);
            inner.is_loading = false;
            inner.error = Some(SimklAuthError::InvalidTokenResponse);
            self.publish(&inner);
            return None;
        };
        self.persistence.write(inner.profile_id, CODE_VERIFIER_KEY, None);
        inner.stored.pending_authorization_state = None;
        inner.stored.pending_authorization_started_at_epoch_ms = Some(now);
        inner.stored.pending_pin_user_code = Some(pending.user_code);
        inner.stored.pending_pin_verification_url = Some(pending.verification_url);
        inner.stored.pending_pin_interval_seconds = Some(pending.interval_seconds);
        inner.stored.pending_pin_expires_at_epoch_ms = Some(pending.expires_at_epoch_ms);
        self.persist(&inner);
        inner.is_loading = false;
        inner.error = None;
        self.publish(&inner);
        Self::plan(&inner)
    }

    /// `pendingAuthorizationUrl`: the pending PIN page, or `None` after it expired.
    pub fn pending_authorization_url(&self) -> Option<(String, SimklPinPlan)> {
        let now = self.now();
        let mut inner = lock(&self.inner);
        let url = inner
            .stored
            .pending_pin_verification_url
            .clone()
            .filter(|_| inner.stored.has_pending_pin_authorization())?;
        if is_simkl_pin_authorization_expired(inner.stored.pending_pin_expires_at_epoch_ms, now) {
            self.expire(&mut inner);
            return None;
        }
        Self::plan(&inner).map(|plan| (url, plan))
    }

    fn is_current_pin(&self, plan: &SimklPinPlan) -> bool {
        let inner = lock(&self.inner);
        inner.generation == plan.generation
            && inner.stored.pending_pin_user_code.as_deref() == Some(plan.user_code.as_str())
            && inner.stored.has_pending_pin_authorization()
            && inner.access_token.is_none()
    }

    /// Expires the PIN when its time is up; `true` when it did.
    fn expire_if_due(&self) -> bool {
        let now = self.now();
        let mut inner = lock(&self.inner);
        if is_simkl_pin_authorization_expired(inner.stored.pending_pin_expires_at_epoch_ms, now) {
            self.expire(&mut inner);
            true
        } else {
            false
        }
    }

    /// `pollPinAuthorization`: waits the interval, asks Simkl, until the PIN is approved,
    /// expires, fails or is superseded.
    pub async fn poll_pin<E: SimklHttpEngine>(
        &self,
        api: &SimklApiClient<E>,
        plan: &SimklPinPlan,
        sleep: &SimklSleepFn,
    ) -> SimklPinOutcome {
        while self.is_current_pin(plan) {
            if self.expire_if_due() {
                return SimklPinOutcome::Stopped;
            }
            sleep(i64::from(plan.interval_seconds) * 1_000).await;
            if !self.is_current_pin(plan) {
                return SimklPinOutcome::Stopped;
            }
            if self.expire_if_due() {
                return SimklPinOutcome::Stopped;
            }
            match self.poll_pin_once(api, &plan.user_code).await {
                SimklPinPollResult::Authorized(token) => {
                    return if self.complete_pin_authorization(api, token, plan.generation).await {
                        SimklPinOutcome::Authorized
                    } else {
                        SimklPinOutcome::Stopped
                    };
                }
                SimklPinPollResult::Pending => {
                    let mut inner = lock(&self.inner);
                    if inner.generation == plan.generation {
                        inner.is_loading = false;
                        inner.error = None;
                        self.publish(&inner);
                    }
                }
                SimklPinPollResult::Gone => {
                    let mut inner = lock(&self.inner);
                    if inner.generation == plan.generation {
                        self.expire(&mut inner);
                    }
                    return SimklPinOutcome::Stopped;
                }
                SimklPinPollResult::Failed => {
                    let mut inner = lock(&self.inner);
                    if inner.generation == plan.generation {
                        self.clear_pending(&mut inner);
                        self.persist(&inner);
                        inner.is_loading = false;
                        inner.error = Some(SimklAuthError::TokenExchangeFailed);
                        self.publish(&inner);
                    }
                    return SimklPinOutcome::Stopped;
                }
            }
        }
        SimklPinOutcome::Stopped
    }

    async fn poll_pin_once<E: SimklHttpEngine>(
        &self,
        api: &SimklApiClient<E>,
        user_code: &str,
    ) -> SimklPinPollResult {
        let mut request = SimklApiRequest::new(
            SimklHttpMethod::Get,
            format!("/oauth/pin/{}", encode_url_parameter(user_code)),
        );
        request.requires_authentication = false;
        request.retry_policy = SimklRetryPolicy::Never;
        match api.execute(&request).await {
            Ok(response) => serde_json::from_str::<SimklPinResponse>(&response.body)
                .map(|response| response.to_poll_result())
                .unwrap_or(SimklPinPollResult::Failed),
            Err(error) => {
                log::warn!("Failed to poll Simkl PIN authorization: {error}");
                SimklPinPollResult::Failed
            }
        }
    }

    /// `completePinAuthorization`: stores the token, then reads the account.
    async fn complete_pin_authorization<E: SimklHttpEngine>(
        &self,
        api: &SimklApiClient<E>,
        token: String,
        generation: u64,
    ) -> bool {
        let _authorization = self.authorization.lock().await;
        {
            let mut inner = lock(&self.inner);
            if inner.generation != generation {
                return false;
            }
            inner.access_token = Some(token.clone());
            self.persistence
                .write(inner.profile_id, ACCESS_TOKEN_KEY, Some(&token));
            self.clear_pending(&mut inner);
            inner.stored.token_expires_at_epoch_ms = None;
            self.persist(&inner);
            inner.is_loading = false;
            inner.error = None;
            self.publish(&inner);
        }
        self.fetch_and_store_user_settings(api, None).await;
        true
    }

    /// `onCancelAuthorization`.
    pub fn cancel_authorization(&self) {
        let mut inner = lock(&self.inner);
        inner.generation += 1;
        self.clear_pending(&mut inner);
        self.persist(&inner);
        inner.error = None;
        self.publish(&inner);
    }

    /// `onDisconnectRequested` (the caller clears the sync state).
    pub fn disconnect(&self) {
        let mut inner = lock(&self.inner);
        inner.generation += 1;
        inner.access_token = None;
        self.persistence.write(inner.profile_id, ACCESS_TOKEN_KEY, None);
        self.clear_pending(&mut inner);
        inner.stored = SimklStoredAuthState::default();
        self.persist(&inner);
        inner.error = None;
        self.publish(&inner);
    }

    /// `invalidateCredentials` (the caller clears the sync state).
    pub fn invalidate_credentials(&self, error: SimklAuthError) {
        {
            let mut inner = lock(&self.inner);
            inner.generation += 1;
            inner.access_token = None;
            self.persistence.write(inner.profile_id, ACCESS_TOKEN_KEY, None);
            self.clear_pending(&mut inner);
            inner.stored = SimklStoredAuthState::default();
            self.persist(&inner);
            inner.is_loading = false;
            inner.error = Some(error);
            self.publish(&inner);
        }
        if let Some(listener) = lock(&self.on_invalidated).clone() {
            listener();
        }
    }

    /// `removeStoredProfile`.
    pub fn remove_profile(&self, profile_id: i32) {
        for key in [METADATA_KEY, ACCESS_TOKEN_KEY, CODE_VERIFIER_KEY] {
            self.persistence.write(profile_id, key, None);
        }
    }

    /// `authorizedAccessToken`: the token, unless it expires within a minute.
    pub fn authorized_access_token(&self) -> Option<String> {
        let now = self.now();
        let (token, expires_at) = {
            let inner = lock(&self.inner);
            (
                inner.access_token.clone().filter(|token| !token.is_empty()),
                inner.stored.token_expires_at_epoch_ms,
            )
        };
        let token = token?;
        if expires_at.is_some_and(|expires_at| now >= expires_at - TOKEN_EXPIRY_SKEW_MS) {
            self.invalidate_credentials(SimklAuthError::AuthorizationExpired);
            return None;
        }
        Some(token)
    }

    /// `refreshUserSettings`: the username after a successful read.
    pub async fn refresh_user_settings<E: SimklHttpEngine>(&self, api: &SimklApiClient<E>) -> Option<String> {
        self.authorized_access_token()?;
        if self.fetch_and_store_user_settings(api, None).await {
            lock(&self.inner).stored.username.clone()
        } else {
            None
        }
    }

    /// `accountType`: the plan last read.
    pub fn account_type(&self) -> Option<String> {
        lock(&self.inner).stored.account_type.clone()
    }

    /// `ensurePlanLoaded`: the plan, read once more while it does not prove Pro or VIP.
    pub async fn ensure_plan_loaded<E: SimklHttpEngine>(&self, api: &SimklApiClient<E>) -> Option<String> {
        let cached = self.account_type();
        if self.authorized_access_token().is_none() || is_rewatch_plan_eligible(cached.as_deref()) {
            return cached;
        }
        self.fetch_and_store_user_settings(api, None).await;
        self.account_type()
    }

    /// `markPlanAsFree`: Simkl answered a stop with `pro_required`, so the cached plan is wrong.
    pub fn mark_plan_as_free(&self) -> bool {
        if self.authorized_access_token().is_none() {
            return false;
        }
        let mut inner = lock(&self.inner);
        if !is_rewatch_plan_eligible(inner.stored.account_type.as_deref()) {
            return false;
        }
        inner.stored.account_type = Some(FREE_PLAN.to_owned());
        self.persist(&inner);
        true
    }

    /// `synchronizeUserSettings`: reads the settings again when the activity watermark moved.
    pub async fn synchronize_user_settings<E: SimklHttpEngine>(
        &self,
        api: &SimklApiClient<E>,
        activity_watermark: Option<&str>,
    ) {
        if self.authorized_access_token().is_none() {
            return;
        }
        let action = simkl_settings_refresh_action(&lock(&self.inner).stored, activity_watermark);
        match action {
            SimklSettingsRefreshAction::None => {}
            SimklSettingsRefreshAction::RecordWatermark => {
                let mut inner = lock(&self.inner);
                inner.stored.settings_activity_watermark = activity_watermark.map(str::to_string);
                self.persist(&inner);
            }
            SimklSettingsRefreshAction::Fetch => {
                self.fetch_and_store_user_settings(api, activity_watermark).await;
            }
        }
    }

    async fn fetch_and_store_user_settings<E: SimklHttpEngine>(
        &self,
        api: &SimklApiClient<E>,
        activity_watermark: Option<&str>,
    ) -> bool {
        let generation = self.generation();
        let response = match api
            .execute(&SimklApiRequest::new(SimklHttpMethod::Post, "/users/settings"))
            .await
        {
            Ok(response) => response,
            Err(error) => {
                log::warn!("Failed to fetch Simkl user settings: {error}");
                return false;
            }
        };
        let Ok(settings) = serde_json::from_str::<SimklUserSettingsResponse>(&response.body) else {
            return false;
        };
        let mut inner = lock(&self.inner);
        if inner.generation != generation {
            return false;
        }
        inner.stored.username = settings.user.and_then(|user| user.name);
        let account = settings.account.unwrap_or_default();
        inner.stored.account_id = account.id;
        if let Some(plan) = account.kind.filter(|plan| !plan.trim().is_empty()) {
            inner.stored.account_type = Some(plan);
        }
        inner.stored.has_fetched_user_settings = true;
        if let Some(watermark) = activity_watermark {
            inner.stored.settings_activity_watermark = Some(watermark.to_string());
        }
        self.persist(&inner);
        inner.error = None;
        self.publish(&inner);
        true
    }
}

/// The API client reads the token of this repository and reports 401s to it.
impl SimklCredentialSource for SimklAuthRepository {
    fn access_token(&self) -> Option<String> {
        self.authorized_access_token()
    }

    fn on_unauthorized(&self) {
        self.invalidate_credentials(SimklAuthError::AuthorizationRevoked);
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::super::api::test_support::{Clock, TestEngine, config};
    use super::super::api::{SimklApiClient, SimklCredentialSource};
    use super::*;
    use std::collections::HashMap;

    #[derive(Default)]
    pub struct MemoryPersistence {
        pub values: Mutex<HashMap<(i32, String), String>>,
    }

    impl SimklAuthPersistence for MemoryPersistence {
        fn read(&self, profile_id: i32, key: &str) -> Option<String> {
            lock(&self.values).get(&(profile_id, key.to_string())).cloned()
        }

        fn write(&self, profile_id: i32, key: &str, value: Option<&str>) {
            let mut values = lock(&self.values);
            match value {
                Some(value) => values.insert((profile_id, key.to_string()), value.to_string()),
                None => values.remove(&(profile_id, key.to_string())),
            };
        }
    }

    pub struct Harness {
        pub clock: Clock,
        pub persistence: Arc<MemoryPersistence>,
        pub auth: Arc<SimklAuthRepository>,
        pub engine: TestEngine,
        pub api: SimklApiClient<TestEngine>,
    }

    impl Harness {
        pub fn new() -> Self {
            Self::with_persistence(Arc::new(MemoryPersistence::default()))
        }

        pub fn with_persistence(persistence: Arc<MemoryPersistence>) -> Self {
            let clock = Clock::new();
            let auth = Arc::new(SimklAuthRepository::new(
                persistence.clone(),
                1,
                true,
                clock.now_fn(),
            ));
            let engine = TestEngine::default();
            let api = SimklApiClient::new(
                engine.clone(),
                config(),
                auth.clone() as Arc<dyn SimklCredentialSource>,
                clock.now_fn(),
                clock.sleep_fn(),
                Arc::new(|| 0),
            );
            Self {
                clock,
                persistence,
                auth,
                engine,
                api,
            }
        }

        /// A connected profile 1 with the given token.
        pub fn connected(&self, token: &str) {
            self.persistence.write(1, ACCESS_TOKEN_KEY, Some(token));
            self.auth.select_profile(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::*;
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const PIN: &str = r#"{"result":"OK","device_code":"DEVICE","user_code":"AB12CD","verification_url":"https://simkl.com/pin/","expires_in":900,"interval":5}"#;

    #[test]
    fn pin_responses_and_poll_results() {
        let response: SimklPinResponse = serde_json::from_str(PIN).unwrap();
        assert_eq!(
            response.to_pending_authorization(1_000),
            Some(SimklPendingPinAuthorization {
                user_code: "AB12CD".into(),
                verification_url: "https://simkl.com/pin/".into(),
                interval_seconds: 5,
                expires_at_epoch_ms: 901_000,
            })
        );
        let poll = |json: &str| {
            serde_json::from_str::<SimklPinResponse>(json)
                .unwrap()
                .to_poll_result()
        };
        assert_eq!(poll(r#"{"device_code":"x"}"#), SimklPinPollResult::Gone);
        assert_eq!(
            poll(r#"{"result":"OK","access_token":" tok "}"#),
            SimklPinPollResult::Authorized("tok".into())
        );
        assert_eq!(poll(r#"{"result":"KO"}"#), SimklPinPollResult::Pending);
        assert_eq!(poll(r#"{"result":"OK"}"#), SimklPinPollResult::Failed);
        assert!(
            serde_json::from_str::<SimklPinResponse>(
                r#"{"result":"KO","user_code":"A","verification_url":"u"}"#
            )
            .unwrap()
            .to_pending_authorization(0)
            .is_none()
        );
    }

    #[test]
    fn settings_refresh_action_follows_the_watermark() {
        let mut state = SimklStoredAuthState::default();
        assert_eq!(
            simkl_settings_refresh_action(&state, None),
            SimklSettingsRefreshAction::None
        );
        assert_eq!(
            simkl_settings_refresh_action(&state, Some("w1")),
            SimklSettingsRefreshAction::Fetch
        );
        state.has_fetched_user_settings = true;
        assert_eq!(
            simkl_settings_refresh_action(&state, Some("w1")),
            SimklSettingsRefreshAction::RecordWatermark
        );
        state.settings_activity_watermark = Some("w1".into());
        assert_eq!(
            simkl_settings_refresh_action(&state, Some("w1")),
            SimklSettingsRefreshAction::None
        );
        assert_eq!(
            simkl_settings_refresh_action(&state, Some("w2")),
            SimklSettingsRefreshAction::Fetch
        );
    }

    /// TRR-06: the sync snapshot is cleared on `invalidateCredentials`, not when the auth
    /// observer sees another (unconnected) profile (`SimklAuthRepository.kt:77-79, 581-591`).
    #[test]
    fn invalidation_listener_runs_only_on_invalidate_credentials() {
        let harness = Harness::new();
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&calls);
        harness.auth.set_invalidation_listener(Arc::new(move || {
            counter.fetch_add(1, Ordering::SeqCst);
        }));
        harness.connected("token");
        harness.auth.select_profile(2);
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        harness
            .auth
            .invalidate_credentials(SimklAuthError::AuthorizationRevoked);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn pin_flow_connects_and_reads_the_account() {
        let harness = Harness::new();
        let SimklConnectStart::Request { generation } = harness.auth.connect_requested() else {
            panic!("expected a new PIN request");
        };
        assert!(harness.auth.ui_state().is_loading);
        harness.engine.reply(200, PIN);
        let plan = harness.auth.request_pin(&harness.api, generation).await.unwrap();
        let state = harness.auth.ui_state();
        assert_eq!(state.mode, SimklConnectionMode::AwaitingApproval);
        assert_eq!(state.pending_pin_user_code.as_deref(), Some("AB12CD"));
        assert!(!state.is_loading);
        harness.engine.reply(200, r#"{"result":"KO"}"#);
        harness
            .engine
            .reply(200, r#"{"result":"OK","access_token":"token-1"}"#);
        harness
            .engine
            .reply(200, r#"{"user":{"name":"Viewer"},"account":{"id":42}}"#);
        let sleep = harness.clock.sleep_fn();
        let outcome = harness.auth.poll_pin(&harness.api, &plan, &sleep).await;
        assert_eq!(outcome, SimklPinOutcome::Authorized);
        let state = harness.auth.ui_state();
        assert_eq!(state.mode, SimklConnectionMode::Connected);
        assert_eq!(state.username.as_deref(), Some("Viewer"));
        assert_eq!(state.account_id, Some(42));
        assert_eq!(
            harness.persistence.read(1, ACCESS_TOKEN_KEY).as_deref(),
            Some("token-1")
        );
        let sent = harness.engine.sent();
        assert!(
            sent[0]
                .url
                .starts_with("https://api.simkl.com/oauth/pin?client_id=client")
        );
        assert!(sent[1].url.starts_with("https://api.simkl.com/oauth/pin/AB12CD?"));
        assert_eq!(sent[3].method, "POST");
        assert!(sent[3].url.starts_with("https://api.simkl.com/users/settings?"));
        assert!(
            sent[3]
                .headers
                .contains(&("Authorization".into(), "Bearer token-1".into()))
        );
        // The metadata is stored without nulls and reloads.
        let metadata = harness.persistence.read(1, METADATA_KEY).unwrap();
        assert_eq!(
            metadata,
            r#"{"username":"Viewer","accountId":42,"hasFetchedUserSettings":true}"#
        );
        let reloaded = Harness::with_persistence(harness.persistence.clone());
        assert_eq!(reloaded.auth.ui_state().mode, SimklConnectionMode::Connected);
    }

    #[tokio::test]
    async fn an_existing_pin_is_reused_and_expiry_is_reported() {
        let harness = Harness::new();
        let SimklConnectStart::Request { generation } = harness.auth.connect_requested() else {
            panic!();
        };
        harness.engine.reply(200, PIN);
        harness.auth.request_pin(&harness.api, generation).await.unwrap();
        let SimklConnectStart::Existing { url, .. } = harness.auth.connect_requested() else {
            panic!("expected the pending PIN");
        };
        assert_eq!(url, "https://simkl.com/pin/");
        harness.clock.advance(900_000);
        assert!(harness.auth.pending_authorization_url().is_none());
        let state = harness.auth.ui_state();
        assert_eq!(state.error, Some(SimklAuthError::AuthorizationExpired));
        assert_eq!(state.mode, SimklConnectionMode::Disconnected);
    }

    #[tokio::test]
    async fn a_failed_pin_request_and_a_cancelled_poll() {
        let harness = Harness::new();
        let SimklConnectStart::Request { generation } = harness.auth.connect_requested() else {
            panic!();
        };
        harness.engine.reply(500, "");
        assert!(harness.auth.request_pin(&harness.api, generation).await.is_none());
        assert_eq!(
            harness.auth.ui_state().error,
            Some(SimklAuthError::InvalidTokenResponse)
        );
        let SimklConnectStart::Request { generation } = harness.auth.connect_requested() else {
            panic!();
        };
        harness.engine.reply(200, PIN);
        let plan = harness.auth.request_pin(&harness.api, generation).await.unwrap();
        harness.auth.cancel_authorization();
        let sleep = harness.clock.sleep_fn();
        assert_eq!(
            harness.auth.poll_pin(&harness.api, &plan, &sleep).await,
            SimklPinOutcome::Stopped
        );
        assert_eq!(harness.auth.ui_state().mode, SimklConnectionMode::Disconnected);
    }

    #[tokio::test]
    async fn unauthorized_responses_revoke_the_connection() {
        let harness = Harness::new();
        harness.connected("token");
        assert!(harness.auth.is_authenticated());
        harness.engine.reply(401, "");
        assert!(
            harness
                .api
                .execute(&SimklApiRequest::new(SimklHttpMethod::Get, "/sync/activities"))
                .await
                .is_err()
        );
        let state = harness.auth.ui_state();
        assert_eq!(state.mode, SimklConnectionMode::Disconnected);
        assert_eq!(state.error, Some(SimklAuthError::AuthorizationRevoked));
        assert!(harness.persistence.read(1, ACCESS_TOKEN_KEY).is_none());
    }

    #[tokio::test]
    async fn expired_tokens_are_dropped_and_missing_credentials_reported() {
        let persistence = Arc::new(MemoryPersistence::default());
        persistence.write(1, ACCESS_TOKEN_KEY, Some("token"));
        persistence.write(1, METADATA_KEY, Some(r#"{"tokenExpiresAtEpochMs":1000}"#));
        let harness = Harness::with_persistence(persistence);
        assert!(!harness.auth.is_authenticated());
        assert!(harness.persistence.read(1, ACCESS_TOKEN_KEY).is_none());
        let auth = SimklAuthRepository::new(
            Arc::new(MemoryPersistence::default()),
            1,
            false,
            harness.clock.now_fn(),
        );
        assert_eq!(auth.connect_requested(), SimklConnectStart::MissingClientId);
        assert_eq!(auth.ui_state().error, Some(SimklAuthError::MissingClientId));
    }
}
