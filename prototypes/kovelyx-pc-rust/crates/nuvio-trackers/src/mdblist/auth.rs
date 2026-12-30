//! `MdbListAuthModels.kt`, `MdbListAuthStore.kt` and `MdbListAuthRepository.kt` at
//! `upstream/Dev` @ `3bc13a527`: the per-profile credentials with their scope generation, and the
//! OAuth device flow, token refresh and revocation.

use super::http::{
    MdbListAuthError, MdbListConfiguration, MdbListError, MdbListHttpClient, MdbListHttpEngine,
    MdbListHttpMethod, MdbListHttpRequest, MdbListHttpResponse, NowFn,
};
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// `MdbListAuthScope`: the profile and the generation of its credentials; any connection change
/// advances the generation so late responses of the previous one are discarded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MdbListAuthScope {
    pub profile_id: i32,
    pub generation: i64,
}

/// `MdbListDeviceSession`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MdbListDeviceSession {
    pub user_code: String,
    pub verification_uri: String,
    pub verification_uri_complete: String,
    pub expires_at_epoch_ms: i64,
    pub interval_seconds: i32,
    pub next_poll_at_epoch_ms: i64,
}

impl fmt::Debug for MdbListDeviceSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "MdbListDeviceSession(expiresAtEpochMs={})",
            self.expires_at_epoch_ms
        )
    }
}

/// `MdbListUser` (`GET /user`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MdbListUser {
    #[serde(rename = "user_id")]
    pub id: Option<i64>,
    pub username: Option<String>,
    #[serde(rename = "is_supporter")]
    pub is_supporter: bool,
    #[serde(rename = "rate_limit")]
    pub rate_limit: Option<i32>,
    #[serde(rename = "rate_limit_remaining")]
    pub rate_limit_remaining: Option<i32>,
    #[serde(rename = "rate_limit_reset")]
    pub rate_limit_reset: Option<i64>,
}

/// `MdbListTokens`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MdbListTokens {
    pub access_token: String,
    pub refresh_token: String,
    pub expires_at_epoch_ms: i64,
}

impl fmt::Debug for MdbListTokens {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "MdbListTokens(expiresAtEpochMs={})", self.expires_at_epoch_ms)
    }
}

/// `MdbListAuthorization`.
#[derive(Clone)]
pub struct MdbListAuthorization {
    pub scope: MdbListAuthScope,
    pub tokens: MdbListTokens,
}

impl fmt::Debug for MdbListAuthorization {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "MdbListAuthorization(scope={:?})", self.scope)
    }
}

/// `MdbListAuthState`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MdbListAuthState {
    pub scope: MdbListAuthScope,
    pub is_authenticated: bool,
    pub user: Option<MdbListUser>,
    pub session: Option<MdbListDeviceSession>,
    pub error: Option<MdbListAuthError>,
}

/// `MdbListDevicePollResult`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MdbListDevicePollResult {
    Pending,
    Authorized,
    Expired,
    Denied,
}

/// `MdbListStoredAuth` (written with `encodeDefaults`).
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct MdbListStoredAuth {
    tokens: Option<MdbListTokens>,
    user: Option<MdbListUser>,
    session: Option<MdbListDeviceSession>,
    device_code: Option<String>,
}

/// Read-only status for another desktop shell sharing the same profile store. It deliberately
/// exposes no credentials, pending authorization data, or claim that a server session is live.
pub fn has_saved_connection(payload: &str) -> bool {
    serde_json::from_str::<MdbListStoredAuth>(payload)
        .ok()
        .and_then(|state| state.tokens)
        .is_some_and(|tokens| !tokens.access_token.trim().is_empty())
}

/// The saved provider identity for checking ownership of an offline snapshot. No token is exposed.
pub fn saved_account_id(payload: &str) -> Option<i64> {
    let state: MdbListStoredAuth = serde_json::from_str(payload).ok()?;
    if state.tokens?.access_token.trim().is_empty() {
        return None;
    }
    state.user?.id.filter(|id| *id > 0)
}

/// A saved account and local expiry, not a claim that the session is live.
pub fn unexpired_saved_account(payload: &str, now: i64) -> Option<(i64, i64)> {
    let state: MdbListStoredAuth = serde_json::from_str(payload).ok()?;
    let tokens = state.tokens?;
    if tokens.access_token.trim().is_empty() || tokens.expires_at_epoch_ms <= now {
        return None;
    }
    Some((state.user?.id.filter(|id| *id > 0)?, tokens.expires_at_epoch_ms))
}

#[derive(Deserialize)]
struct MdbListDeviceResponse {
    device_code: Option<String>,
    user_code: Option<String>,
    verification_uri: Option<String>,
    verification_uri_complete: Option<String>,
    expires_in: Option<i64>,
    #[serde(default = "default_interval")]
    interval: i32,
}

fn default_interval() -> i32 {
    5
}

#[derive(Deserialize)]
struct MdbListTokenResponse {
    access_token: Option<String>,
    refresh_token: Option<String>,
    token_type: Option<String>,
    expires_in: Option<i64>,
    scope: Option<String>,
}

/// `MdbListAuthPersistence`: one payload per profile.
pub trait MdbListAuthPersistence: Send + Sync {
    fn read(&self, profile_id: i32) -> Option<String>;
    fn write(&self, profile_id: i32, value: Option<&str>) -> Result<(), String>;
    fn clear(&self);
}

struct StoreInner {
    scope: MdbListAuthScope,
    stored: MdbListStoredAuth,
}

/// `MdbListAuthStore`.
pub struct MdbListAuthStore {
    persistence: Arc<dyn MdbListAuthPersistence>,
    inner: Mutex<StoreInner>,
    state: tokio::sync::watch::Sender<MdbListAuthState>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl MdbListAuthStore {
    pub fn new(persistence: Arc<dyn MdbListAuthPersistence>, initial_profile_id: i32) -> Self {
        let stored = load(persistence.as_ref(), initial_profile_id);
        let scope = MdbListAuthScope {
            profile_id: initial_profile_id,
            generation: 0,
        };
        let state = tokio::sync::watch::Sender::new(state_for(scope, &stored, None));
        Self {
            persistence,
            inner: Mutex::new(StoreInner { scope, stored }),
            state,
        }
    }

    pub fn state(&self) -> MdbListAuthState {
        self.state.borrow().clone()
    }

    pub fn subscribe(&self) -> tokio::sync::watch::Receiver<MdbListAuthState> {
        self.state.subscribe()
    }

    pub fn scope(&self) -> MdbListAuthScope {
        lock(&self.inner).scope
    }

    pub fn is_current(&self, scope: MdbListAuthScope) -> bool {
        lock(&self.inner).scope == scope
    }

    pub fn check_scope(&self, scope: MdbListAuthScope) -> Result<(), MdbListError> {
        if self.is_current(scope) {
            Ok(())
        } else {
            Err(MdbListError::Cancelled)
        }
    }

    pub fn authorization(&self) -> Option<MdbListAuthorization> {
        let inner = lock(&self.inner);
        inner.stored.tokens.clone().map(|tokens| MdbListAuthorization {
            scope: inner.scope,
            tokens,
        })
    }

    pub fn device_code(&self, scope: MdbListAuthScope) -> Option<String> {
        let inner = lock(&self.inner);
        inner.stored.device_code.clone().filter(|_| inner.scope == scope)
    }

    pub fn select_profile(&self, profile_id: i32) {
        let mut inner = lock(&self.inner);
        if inner.scope.profile_id == profile_id {
            return;
        }
        let value = load(self.persistence.as_ref(), profile_id);
        inner.scope = MdbListAuthScope {
            profile_id,
            generation: inner.scope.generation + 1,
        };
        inner.stored = value;
        self.publish(&inner, None);
    }

    pub fn save_session(
        &self,
        session: MdbListDeviceSession,
        device_code: String,
        scope: MdbListAuthScope,
    ) -> Result<bool, MdbListError> {
        self.mutate(scope, true, None, |stored| MdbListStoredAuth {
            session: Some(session),
            device_code: Some(device_code),
            ..stored
        })
    }

    pub fn update_session(
        &self,
        session: MdbListDeviceSession,
        scope: MdbListAuthScope,
    ) -> Result<bool, MdbListError> {
        self.mutate(scope, false, None, |stored| MdbListStoredAuth {
            session: Some(session),
            ..stored
        })
    }

    pub fn cancel_session(
        &self,
        error: Option<MdbListAuthError>,
        scope: Option<MdbListAuthScope>,
    ) -> Result<bool, MdbListError> {
        let scope = scope.unwrap_or_else(|| self.scope());
        self.mutate(scope, true, error, |stored| MdbListStoredAuth {
            session: None,
            device_code: None,
            ..stored
        })
    }

    pub fn authorize(&self, tokens: MdbListTokens, scope: MdbListAuthScope) -> Result<bool, MdbListError> {
        self.mutate(scope, true, None, |_| MdbListStoredAuth {
            tokens: Some(tokens),
            ..MdbListStoredAuth::default()
        })
    }

    pub fn refresh_tokens(
        &self,
        tokens: MdbListTokens,
        expected: &MdbListAuthorization,
    ) -> Result<bool, MdbListError> {
        let mut inner = lock(&self.inner);
        if inner.stored.tokens.as_ref().map(|current| &current.access_token)
            != Some(&expected.tokens.access_token)
        {
            return Ok(false);
        }
        self.mutate_locked(&mut inner, expected.scope, false, None, |stored| {
            MdbListStoredAuth {
                tokens: Some(tokens),
                ..stored
            }
        })
    }

    pub fn save_user(&self, user: MdbListUser, scope: MdbListAuthScope) -> Result<bool, MdbListError> {
        self.mutate(scope, false, None, |stored| MdbListStoredAuth {
            user: Some(user),
            ..stored
        })
    }

    pub fn clear_auth(
        &self,
        scope: Option<MdbListAuthScope>,
        error: Option<MdbListAuthError>,
        expected_access_token: Option<&str>,
    ) -> Result<bool, MdbListError> {
        let mut inner = lock(&self.inner);
        let scope = scope.unwrap_or(inner.scope);
        if let Some(expected) = expected_access_token
            && inner
                .stored
                .tokens
                .as_ref()
                .map(|tokens| tokens.access_token.as_str())
                != Some(expected)
        {
            return Ok(false);
        }
        self.mutate_locked(&mut inner, scope, true, error, |_| MdbListStoredAuth::default())
    }

    pub fn remove_profile(&self, profile_id: i32) -> Result<(), MdbListError> {
        let mut inner = lock(&self.inner);
        self.persistence
            .write(profile_id, None)
            .map_err(MdbListError::Storage)?;
        if inner.scope.profile_id == profile_id {
            inner.scope.generation += 1;
            inner.stored = MdbListStoredAuth::default();
            self.publish(&inner, None);
        }
        Ok(())
    }

    pub fn clear_all_profiles(&self) {
        let mut inner = lock(&self.inner);
        self.persistence.clear();
        inner.scope.generation += 1;
        inner.stored = MdbListStoredAuth::default();
        self.publish(&inner, None);
    }

    fn mutate(
        &self,
        scope: MdbListAuthScope,
        advance_generation: bool,
        error: Option<MdbListAuthError>,
        transform: impl FnOnce(MdbListStoredAuth) -> MdbListStoredAuth,
    ) -> Result<bool, MdbListError> {
        let mut inner = lock(&self.inner);
        self.mutate_locked(&mut inner, scope, advance_generation, error, transform)
    }

    fn mutate_locked(
        &self,
        inner: &mut StoreInner,
        scope: MdbListAuthScope,
        advance_generation: bool,
        error: Option<MdbListAuthError>,
        transform: impl FnOnce(MdbListStoredAuth) -> MdbListStoredAuth,
    ) -> Result<bool, MdbListError> {
        if inner.scope != scope {
            return Ok(false);
        }
        let value = transform(inner.stored.clone());
        let payload =
            serde_json::to_string(&value).map_err(|error| MdbListError::Other(error.to_string()))?;
        self.persistence
            .write(scope.profile_id, Some(&payload))
            .map_err(MdbListError::Storage)?;
        inner.stored = value;
        if advance_generation {
            inner.scope.generation += 1;
        }
        self.publish(inner, error);
        Ok(true)
    }

    fn publish(&self, inner: &StoreInner, error: Option<MdbListAuthError>) {
        self.state
            .send_replace(state_for(inner.scope, &inner.stored, error));
    }
}

fn load(persistence: &dyn MdbListAuthPersistence, profile_id: i32) -> MdbListStoredAuth {
    persistence
        .read(profile_id)
        .and_then(|value| serde_json::from_str::<MdbListStoredAuth>(&value).ok())
        .filter(|value| {
            value.tokens.as_ref().is_none_or(|tokens| {
                !tokens.access_token.trim().is_empty() && !tokens.refresh_token.trim().is_empty()
            })
        })
        .unwrap_or_default()
}

fn state_for(
    scope: MdbListAuthScope,
    stored: &MdbListStoredAuth,
    error: Option<MdbListAuthError>,
) -> MdbListAuthState {
    MdbListAuthState {
        scope,
        is_authenticated: stored.tokens.is_some(),
        user: stored.user.clone(),
        session: stored.session.clone(),
        error,
    }
}

/// `MdbListAuthRepository`.
pub struct MdbListAuthRepository<E> {
    http: Arc<MdbListHttpClient<E>>,
    configuration: MdbListConfiguration,
    store: Arc<MdbListAuthStore>,
    now: NowFn,
    device_mutex: tokio::sync::Mutex<()>,
    refresh_mutex: tokio::sync::Mutex<()>,
}

fn invalid_response() -> MdbListError {
    MdbListError::Auth(MdbListAuthError::InvalidResponse)
}

impl<E: MdbListHttpEngine> MdbListAuthRepository<E> {
    pub fn new(
        http: Arc<MdbListHttpClient<E>>,
        configuration: MdbListConfiguration,
        store: Arc<MdbListAuthStore>,
        now: NowFn,
    ) -> Self {
        Self {
            http,
            configuration,
            store,
            now,
            device_mutex: tokio::sync::Mutex::new(()),
            refresh_mutex: tokio::sync::Mutex::new(()),
        }
    }

    pub fn store(&self) -> &Arc<MdbListAuthStore> {
        &self.store
    }

    pub fn has_required_credentials(&self) -> bool {
        !self.configuration.client_id.trim().is_empty()
    }

    pub async fn start_device_authorization(
        &self,
        scope: MdbListAuthScope,
    ) -> Result<MdbListDeviceSession, MdbListError> {
        let _guard = self.device_mutex.lock().await;
        self.store.check_scope(scope)?;
        if !self.has_required_credentials() {
            return Err(MdbListError::Auth(MdbListAuthError::MissingClientId));
        }
        if self.store.state().is_authenticated {
            return Err(MdbListError::Other("MDBList is already connected".into()));
        }
        let response = self
            .oauth("/oauth/device-authorization/", &[("scope", "write")], scope)
            .await?;
        if !(200..=299).contains(&response.status) {
            return Err(MdbListError::api(Some(response.status), response.error_code()));
        }
        let payload: MdbListDeviceResponse =
            serde_json::from_str(&response.body).map_err(|_| invalid_response())?;
        let device_code = payload
            .device_code
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(invalid_response)?;
        let user_code = payload
            .user_code
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(invalid_response)?;
        let uri = verification_url(payload.verification_uri.as_deref())?;
        let complete = match payload.verification_uri_complete.as_deref() {
            Some(value) => verification_url(Some(value))?,
            None => {
                let mut complete = uri.clone();
                complete.query_pairs_mut().append_pair("user_code", &user_code);
                complete
            }
        };
        if !(1..=3_600).contains(&payload.interval) {
            return Err(invalid_response());
        }
        let now = (self.now)();
        let session = MdbListDeviceSession {
            user_code,
            verification_uri: uri.to_string(),
            verification_uri_complete: complete.to_string(),
            expires_at_epoch_ms: expires_at(payload.expires_in, now)?,
            interval_seconds: payload.interval,
            next_poll_at_epoch_ms: now + i64::from(payload.interval) * 1_000,
        };
        if !self.store.save_session(session.clone(), device_code, scope)? {
            return Err(MdbListError::Cancelled);
        }
        Ok(session)
    }

    pub async fn poll_device_authorization(
        &self,
        scope: MdbListAuthScope,
    ) -> Result<MdbListDevicePollResult, MdbListError> {
        let _guard = self.device_mutex.lock().await;
        self.store.check_scope(scope)?;
        let session = self.store.state().session.ok_or(MdbListError::Cancelled)?;
        let now = (self.now)();
        if now >= session.expires_at_epoch_ms {
            self.store
                .cancel_session(Some(MdbListAuthError::CodeExpired), Some(scope))?;
            return Ok(MdbListDevicePollResult::Expired);
        }
        if now < session.next_poll_at_epoch_ms {
            return Ok(MdbListDevicePollResult::Pending);
        }
        let device_code = self.store.device_code(scope).ok_or(MdbListError::Cancelled)?;
        let scheduled = MdbListDeviceSession {
            next_poll_at_epoch_ms: now + i64::from(session.interval_seconds) * 1_000,
            ..session.clone()
        };
        if !self.store.update_session(scheduled, scope)? {
            return Err(MdbListError::Cancelled);
        }
        let response = self
            .oauth(
                "/oauth/token/",
                &[
                    ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
                    ("device_code", &device_code),
                    ("scope", "write"),
                ],
                scope,
            )
            .await?;
        if (200..=299).contains(&response.status) {
            let tokens = self.tokens_from(&response, None)?;
            if !self.store.authorize(tokens, scope)? {
                return Err(MdbListError::Cancelled);
            }
            return Ok(MdbListDevicePollResult::Authorized);
        }
        match response.error_code().as_deref() {
            Some("authorization_pending") => Ok(MdbListDevicePollResult::Pending),
            Some("slow_down") => {
                let interval = (session.interval_seconds + 5).min(3_600);
                self.store.update_session(
                    MdbListDeviceSession {
                        interval_seconds: interval,
                        next_poll_at_epoch_ms: (self.now)() + i64::from(interval) * 1_000,
                        ..session
                    },
                    scope,
                )?;
                Ok(MdbListDevicePollResult::Pending)
            }
            Some("access_denied") => {
                self.store
                    .cancel_session(Some(MdbListAuthError::AccessDenied), Some(scope))?;
                Ok(MdbListDevicePollResult::Denied)
            }
            Some("expired_token") => {
                self.store
                    .cancel_session(Some(MdbListAuthError::CodeExpired), Some(scope))?;
                Ok(MdbListDevicePollResult::Expired)
            }
            other => Err(MdbListError::api(
                Some(response.status),
                other.map(str::to_string),
            )),
        }
    }

    pub fn cancel_device_authorization(&self) -> Result<bool, MdbListError> {
        self.store.cancel_session(None, None)
    }

    pub async fn authorization(
        &self,
        scope: MdbListAuthScope,
        rejected_access_token: Option<&str>,
    ) -> Result<MdbListAuthorization, MdbListError> {
        let _guard = self.refresh_mutex.lock().await;
        self.store.check_scope(scope)?;
        let current = self
            .store
            .authorization()
            .ok_or(MdbListError::Auth(MdbListAuthError::AuthorizationRevoked))?;
        if let Some(rejected) = rejected_access_token
            && current.tokens.access_token != rejected
        {
            return Ok(current);
        }
        if rejected_access_token.is_none() && current.tokens.expires_at_epoch_ms - (self.now)() > 60_000 {
            return Ok(current);
        }
        let response = self
            .oauth(
                "/oauth/token/",
                &[
                    ("grant_type", "refresh_token"),
                    ("refresh_token", &current.tokens.refresh_token),
                ],
                scope,
            )
            .await?;
        if !(200..=299).contains(&response.status) {
            let code = response.error_code();
            if matches!(code.as_deref(), Some("invalid_grant" | "invalid_token")) {
                self.store.clear_auth(
                    Some(scope),
                    Some(MdbListAuthError::AuthorizationRevoked),
                    Some(&current.tokens.access_token),
                )?;
                return Err(MdbListError::Auth(MdbListAuthError::AuthorizationRevoked));
            }
            return Err(MdbListError::api(Some(response.status), code));
        }
        let tokens = self.tokens_from(&response, Some(&current.tokens.refresh_token))?;
        if !self.store.refresh_tokens(tokens.clone(), &current)? {
            return Err(MdbListError::Cancelled);
        }
        Ok(MdbListAuthorization { scope, tokens })
    }

    /// Clears the local credentials, then revokes the refresh token; `false` when revoking failed.
    pub async fn disconnect(&self, scope: MdbListAuthScope) -> Result<bool, MdbListError> {
        self.store.check_scope(scope)?;
        let current = self.store.authorization();
        if current.as_ref().is_some_and(|current| current.scope != scope) {
            return Err(MdbListError::Cancelled);
        }
        if !self.store.clear_auth(Some(scope), None, None)? {
            return Err(MdbListError::Cancelled);
        }
        let Some(current) = current else {
            return Ok(true);
        };
        let mut request = MdbListHttpRequest::new(MdbListHttpMethod::Post, "/oauth/revoke_token/");
        request.form = Some(IndexMap::from([
            ("client_id".to_string(), self.configuration.client_id.clone()),
            ("token".to_string(), current.tokens.refresh_token.clone()),
            ("token_type_hint".to_string(), "refresh_token".to_string()),
        ]));
        match self.http.execute(&request, &|| Ok(())).await {
            Ok(response) => Ok((200..=299).contains(&response.status)),
            Err(MdbListError::Api { .. }) => Ok(false),
            Err(error) => Err(error),
        }
    }

    async fn oauth(
        &self,
        path: &str,
        fields: &[(&str, &str)],
        scope: MdbListAuthScope,
    ) -> Result<MdbListHttpResponse, MdbListError> {
        let mut form: IndexMap<String, String> = fields
            .iter()
            .map(|(key, value)| (key.to_string(), value.to_string()))
            .collect();
        form.insert("client_id".into(), self.configuration.client_id.clone());
        let mut request = MdbListHttpRequest::new(MdbListHttpMethod::Post, path);
        request.form = Some(form);
        request.limit_key = format!("oauth:{}", scope.profile_id);
        let store = Arc::clone(&self.store);
        self.http
            .execute(&request, &move || store.check_scope(scope))
            .await
    }

    fn tokens_from(
        &self,
        response: &MdbListHttpResponse,
        previous_refresh_token: Option<&str>,
    ) -> Result<MdbListTokens, MdbListError> {
        let payload: MdbListTokenResponse =
            serde_json::from_str(&response.body).map_err(|_| invalid_response())?;
        let access_token = payload
            .access_token
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(invalid_response)?;
        let refresh_token = payload
            .refresh_token
            .filter(|value| !value.trim().is_empty())
            .or_else(|| previous_refresh_token.map(str::to_string))
            .ok_or_else(invalid_response)?;
        if !payload
            .token_type
            .as_deref()
            .is_some_and(|value| value.eq_ignore_ascii_case("Bearer"))
        {
            return Err(invalid_response());
        }
        if let Some(scope) = &payload.scope
            && !scope.split_whitespace().any(|part| part == "write")
        {
            return Err(MdbListError::Auth(MdbListAuthError::InsufficientScope));
        }
        Ok(MdbListTokens {
            access_token,
            refresh_token,
            expires_at_epoch_ms: expires_at(payload.expires_in, (self.now)())?,
        })
    }
}

/// `verificationUrl`: only `https://mdblist.com` on port 443 without credentials.
fn verification_url(value: Option<&str>) -> Result<url::Url, MdbListError> {
    value
        .and_then(|value| url::Url::parse(value).ok())
        .filter(|url| {
            url.scheme() == "https"
                && url.host_str() == Some("mdblist.com")
                && url.port_or_known_default() == Some(443)
                && url.username().is_empty()
                && url.password().is_none()
        })
        .ok_or_else(invalid_response)
}

fn expires_at(seconds: Option<i64>, now: i64) -> Result<i64, MdbListError> {
    seconds
        .filter(|seconds| *seconds > 0 && *seconds <= (i64::MAX - now) / 1_000)
        .map(|seconds| now + seconds * 1_000)
        .ok_or_else(invalid_response)
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::super::api::MdbListApiClient;
    use super::super::http::test_support::{Clock, TestEngine};
    use super::super::http::{MdbListHttpClient, MdbListHttpResponse};
    use super::*;
    use std::collections::HashMap;

    #[derive(Default)]
    pub struct TestPersistence {
        pub profiles: Mutex<HashMap<i32, String>>,
        pub fail_writes: std::sync::atomic::AtomicBool,
    }

    impl MdbListAuthPersistence for TestPersistence {
        fn read(&self, profile_id: i32) -> Option<String> {
            lock(&self.profiles).get(&profile_id).cloned()
        }

        fn write(&self, profile_id: i32, value: Option<&str>) -> Result<(), String> {
            if self.fail_writes.load(std::sync::atomic::Ordering::SeqCst) {
                return Err("Storage unavailable".into());
            }
            let mut profiles = lock(&self.profiles);
            match value {
                Some(value) => profiles.insert(profile_id, value.to_string()),
                None => profiles.remove(&profile_id),
            };
            Ok(())
        }

        fn clear(&self) {
            lock(&self.profiles).clear();
        }
    }

    pub const DEVICE_RESPONSE: &str = r#"{"device_code":"device-secret","user_code":"ABCD-EFGH","verification_uri":"https://mdblist.com/oauth/device/","verification_uri_complete":"https://mdblist.com/oauth/device/?user_code=ABCD-EFGH","expires_in":300,"interval":5}"#;
    pub const TOKEN_RESPONSE: &str = r#"{"access_token":"access-two","refresh_token":"refresh-two","token_type":"Bearer","expires_in":2592000,"scope":"write"}"#;

    pub struct Harness {
        pub clock: Clock,
        pub persistence: Arc<TestPersistence>,
        pub store: Arc<MdbListAuthStore>,
        pub engine: TestEngine,
        pub http: Arc<MdbListHttpClient<TestEngine>>,
        pub auth: Arc<MdbListAuthRepository<TestEngine>>,
        pub api: MdbListApiClient<TestEngine>,
    }

    impl Harness {
        pub fn new() -> Self {
            let clock = Clock::new();
            let persistence = Arc::new(TestPersistence::default());
            let store = Arc::new(MdbListAuthStore::new(persistence.clone(), 1));
            let engine = TestEngine::default();
            let http = Arc::new(MdbListHttpClient::new(
                engine.clone(),
                clock.now_fn(),
                clock.sleep_fn(),
            ));
            let auth = Arc::new(MdbListAuthRepository::new(
                Arc::clone(&http),
                MdbListConfiguration::new("public-client", "test"),
                Arc::clone(&store),
                clock.now_fn(),
            ));
            let api = MdbListApiClient::new(Arc::clone(&http), Arc::clone(&auth), Arc::clone(&store));
            Self {
                clock,
                persistence,
                store,
                engine,
                http,
                auth,
                api,
            }
        }

        pub fn reply(&self, status: u16, body: &str) {
            self.reply_with(status, body, &[]);
        }

        pub fn reply_with(&self, status: u16, body: &str, headers: &[(&str, &str)]) {
            self.engine
                .0
                .responses
                .lock()
                .unwrap()
                .push_back(MdbListHttpResponse {
                    status,
                    body: body.into(),
                    headers: headers
                        .iter()
                        .map(|(key, value)| (key.to_string(), value.to_string()))
                        .collect(),
                });
        }

        pub fn connected_with(
            &self,
            access: &str,
            refresh: &str,
            expires_in: i64,
        ) -> Result<bool, MdbListError> {
            self.store.authorize(
                MdbListTokens {
                    access_token: access.into(),
                    refresh_token: refresh.into(),
                    expires_at_epoch_ms: self.clock.get() + expires_in,
                },
                self.store.scope(),
            )
        }

        pub fn connected(&self) {
            self.connected_with("access-one", "refresh-one", 120_000).unwrap();
        }

        pub async fn pending(&self) -> MdbListDeviceSession {
            self.reply(200, DEVICE_RESPONSE);
            self.auth
                .start_device_authorization(self.store.scope())
                .await
                .unwrap()
        }

        pub fn requests(&self) -> Vec<MdbListHttpRequest> {
            self.engine.0.requests.lock().unwrap().clone()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::*;
    use super::*;

    fn form(request: &MdbListHttpRequest, key: &str) -> Option<String> {
        request.form.as_ref()?.get(key).cloned()
    }

    #[tokio::test]
    async fn device_flow_uses_form_encoded_public_client_and_stores_both_verification_links() {
        let harness = Harness::new();
        let session = harness.pending().await;
        let requests = harness.requests();
        let request = requests.first().unwrap();

        assert_eq!(request.path, "/oauth/device-authorization/");
        assert_eq!(
            request.form.as_ref().unwrap(),
            &IndexMap::from([
                ("client_id".to_string(), "public-client".to_string()),
                ("scope".to_string(), "write".to_string()),
            ])
        );
        assert_eq!(request.access_token, None);
        assert!(!request.retry_safe);
        assert_eq!(session.user_code, "ABCD-EFGH");
        assert_eq!(
            session.verification_uri_complete,
            "https://mdblist.com/oauth/device/?user_code=ABCD-EFGH"
        );
        assert_eq!(session.expires_at_epoch_ms, harness.clock.get() + 300_000);
        assert!(!harness.store.state().is_authenticated);
    }

    #[tokio::test]
    async fn missing_client_fails_before_network_access() {
        let harness = Harness::new();
        let auth = MdbListAuthRepository::new(
            Arc::clone(&harness.http),
            MdbListConfiguration::new("", "test"),
            Arc::clone(&harness.store),
            harness.clock.now_fn(),
        );

        let error = auth
            .start_device_authorization(harness.store.scope())
            .await
            .unwrap_err();

        assert_eq!(error, MdbListError::Auth(MdbListAuthError::MissingClientId));
        assert!(harness.requests().is_empty());
    }

    #[tokio::test]
    async fn untrusted_verification_destination_and_invalid_response_do_not_persist_authorization() {
        for body in [
            "{}".to_string(),
            "not-json".to_string(),
            DEVICE_RESPONSE.replace("https://mdblist.com", "https://example.com"),
            DEVICE_RESPONSE.replace("\"expires_in\":300", "\"expires_in\":-1"),
            DEVICE_RESPONSE.replace("\"interval\":5", "\"interval\":0"),
        ] {
            let harness = Harness::new();
            harness.reply(200, &body);
            let error = harness
                .auth
                .start_device_authorization(harness.store.scope())
                .await
                .unwrap_err();
            assert!(matches!(error, MdbListError::Auth(_)), "{body}");
            assert!(harness.store.state().session.is_none());
        }
    }

    #[tokio::test]
    async fn polling_before_server_interval_makes_no_request() {
        let harness = Harness::new();
        harness.pending().await;

        for _ in 0..3 {
            assert_eq!(
                harness
                    .auth
                    .poll_device_authorization(harness.store.scope())
                    .await
                    .unwrap(),
                MdbListDevicePollResult::Pending
            );
        }

        assert_eq!(harness.requests().len(), 1);
    }

    #[tokio::test]
    async fn pending_response_preserves_device_code_and_schedules_next_poll() {
        let harness = Harness::new();
        harness.pending().await;
        harness.clock.advance(5_000);
        harness.reply(400, r#"{"error":"authorization_pending"}"#);

        assert_eq!(
            harness
                .auth
                .poll_device_authorization(harness.store.scope())
                .await
                .unwrap(),
            MdbListDevicePollResult::Pending
        );

        let request = harness.requests().pop().unwrap();
        assert_eq!(request.path, "/oauth/token/");
        assert_eq!(form(&request, "device_code").as_deref(), Some("device-secret"));
        assert_eq!(
            form(&request, "grant_type").as_deref(),
            Some("urn:ietf:params:oauth:grant-type:device_code")
        );
        assert_eq!(form(&request, "scope").as_deref(), Some("write"));
        assert_eq!(
            harness.store.state().session.unwrap().next_poll_at_epoch_ms,
            harness.clock.get() + 5_000
        );
    }

    #[tokio::test]
    async fn slow_down_permanently_increases_polling_interval() {
        let harness = Harness::new();
        harness.pending().await;
        harness.clock.advance(5_000);
        harness.reply(400, r#"{"error":"slow_down"}"#);
        harness
            .auth
            .poll_device_authorization(harness.store.scope())
            .await
            .unwrap();

        assert_eq!(harness.store.state().session.unwrap().interval_seconds, 10);
        harness.clock.advance(5_000);
        harness
            .auth
            .poll_device_authorization(harness.store.scope())
            .await
            .unwrap();
        assert_eq!(harness.requests().len(), 2);
        harness.clock.advance(5_000);
        harness.reply(400, r#"{"error":"slow_down"}"#);
        harness
            .auth
            .poll_device_authorization(harness.store.scope())
            .await
            .unwrap();
        assert_eq!(harness.store.state().session.unwrap().interval_seconds, 15);
    }

    #[tokio::test]
    async fn expired_local_session_ends_without_polling() {
        let harness = Harness::new();
        harness.pending().await;
        harness.clock.advance(300_000);

        assert_eq!(
            harness
                .auth
                .poll_device_authorization(harness.store.scope())
                .await
                .unwrap(),
            MdbListDevicePollResult::Expired
        );
        assert!(harness.store.state().session.is_none());
        assert_eq!(harness.requests().len(), 1);
    }

    #[tokio::test]
    async fn denial_and_server_expiry_clear_pending_secret() {
        for (code, expected) in [
            ("access_denied", MdbListDevicePollResult::Denied),
            ("expired_token", MdbListDevicePollResult::Expired),
        ] {
            let harness = Harness::new();
            harness.pending().await;
            harness.clock.advance(5_000);
            harness.reply(400, &format!(r#"{{"error":"{code}"}}"#));

            assert_eq!(
                harness
                    .auth
                    .poll_device_authorization(harness.store.scope())
                    .await
                    .unwrap(),
                expected
            );
            assert_eq!(harness.store.device_code(harness.store.scope()), None);
            assert!(!harness.store.state().is_authenticated);
        }
    }

    #[tokio::test]
    async fn approval_stores_renewable_credentials_without_an_extra_request() {
        let harness = Harness::new();
        harness.pending().await;
        harness.clock.advance(5_000);
        harness.reply(200, TOKEN_RESPONSE);

        assert_eq!(
            harness
                .auth
                .poll_device_authorization(harness.store.scope())
                .await
                .unwrap(),
            MdbListDevicePollResult::Authorized
        );

        let authorization = harness.store.authorization().unwrap();
        assert_eq!(authorization.tokens.access_token, "access-two");
        assert_eq!(authorization.tokens.refresh_token, "refresh-two");
        assert!(harness.store.state().session.is_none());
        assert_eq!(harness.store.device_code(harness.store.scope()), None);
        assert_eq!(harness.requests().len(), 2);
    }

    #[tokio::test]
    async fn read_only_token_cannot_silently_enable_watched_writes() {
        let harness = Harness::new();
        harness.pending().await;
        harness.clock.advance(5_000);
        harness.reply(
            200,
            &TOKEN_RESPONSE.replace("\"scope\":\"write\"", "\"scope\":\"read\""),
        );

        let error = harness
            .auth
            .poll_device_authorization(harness.store.scope())
            .await
            .unwrap_err();

        assert_eq!(error, MdbListError::Auth(MdbListAuthError::InsufficientScope));
        assert!(!harness.store.state().is_authenticated);
    }

    #[tokio::test]
    async fn profile_change_rejects_late_device_and_token_responses() {
        for approve in [false, true] {
            let harness = Harness::new();
            if approve {
                harness.pending().await;
                harness.clock.advance(5_000);
                harness.reply(200, TOKEN_RESPONSE);
            } else {
                harness.reply(200, DEVICE_RESPONSE);
            }
            let store = Arc::clone(&harness.store);
            *harness.engine.0.intercept.lock().unwrap() = Some(Box::new(move |_| {
                store.select_profile(2);
                Ok(())
            }));
            let scope = harness.store.scope();
            let error = if approve {
                harness.auth.poll_device_authorization(scope).await.unwrap_err()
            } else {
                harness.auth.start_device_authorization(scope).await.unwrap_err()
            };
            assert_eq!(error, MdbListError::Cancelled);
            assert!(!harness.store.state().is_authenticated);
            assert!(harness.store.state().session.is_none());
            harness.store.select_profile(1);
            assert!(!harness.store.state().is_authenticated);
        }
    }

    #[tokio::test]
    async fn queued_account_actions_cannot_use_another_profile_or_a_replaced_session() {
        for switch_profile in [false, true] {
            let harness = Harness::new();
            let scope = harness.store.scope();
            if switch_profile {
                harness.store.select_profile(2);
            } else {
                harness.store.cancel_session(None, None).unwrap();
            }
            assert_eq!(
                harness.auth.start_device_authorization(scope).await.unwrap_err(),
                MdbListError::Cancelled
            );
            assert_eq!(
                harness.auth.poll_device_authorization(scope).await.unwrap_err(),
                MdbListError::Cancelled
            );
            harness.connected();
            assert_eq!(
                harness.auth.disconnect(scope).await.unwrap_err(),
                MdbListError::Cancelled
            );
            assert!(harness.store.state().is_authenticated);
            assert!(harness.requests().is_empty());
        }
    }

    #[tokio::test]
    async fn simultaneous_requests_refresh_expiring_tokens_only_once() {
        let harness = Harness::new();
        harness
            .connected_with("access-one", "refresh-one", 30_000)
            .unwrap();
        let scope = harness.store.scope();
        harness.reply(200, TOKEN_RESPONSE);

        let results = futures_join(&harness, scope, 8).await;

        assert!(results.iter().all(|tokens| tokens.access_token == "access-two"));
        let requests = harness.requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(form(&requests[0], "grant_type").as_deref(), Some("refresh_token"));
        assert_eq!(
            harness.store.authorization().unwrap().tokens.refresh_token,
            "refresh-two"
        );
    }

    async fn futures_join(harness: &Harness, scope: MdbListAuthScope, count: usize) -> Vec<MdbListTokens> {
        let mut tasks = Vec::new();
        for _ in 0..count {
            let auth = Arc::clone(&harness.auth);
            tasks.push(tokio::spawn(async move { auth.authorization(scope, None).await }));
        }
        let mut results = Vec::new();
        for task in tasks {
            results.push(task.await.unwrap().unwrap().tokens);
        }
        results
    }

    #[tokio::test]
    async fn refresh_response_may_retain_previous_refresh_token() {
        let harness = Harness::new();
        harness.connected_with("access-one", "refresh-one", 1).unwrap();
        harness.reply(
            200,
            r#"{"access_token":"renewed","token_type":"bearer","expires_in":300}"#,
        );

        let current = harness
            .auth
            .authorization(harness.store.scope(), None)
            .await
            .unwrap();

        assert_eq!(current.tokens.refresh_token, "refresh-one");
    }

    #[tokio::test]
    async fn invalid_grant_disconnects_while_transient_refresh_errors_keep_credentials() {
        for status in [400, 503] {
            let harness = Harness::new();
            harness.connected_with("access-one", "refresh-one", 1).unwrap();
            harness.reply(
                status,
                if status == 400 {
                    r#"{"error":"invalid_grant"}"#
                } else {
                    "{}"
                },
            );

            assert!(
                harness
                    .auth
                    .authorization(harness.store.scope(), None)
                    .await
                    .is_err()
            );

            assert_eq!(harness.store.state().is_authenticated, status != 400);
            assert_eq!(harness.requests().len(), 1);
        }
    }

    #[tokio::test]
    async fn disconnect_removes_local_credentials_even_when_revocation_fails() {
        let harness = Harness::new();
        harness.connected();
        harness.reply(503, "{}");

        assert!(!harness.auth.disconnect(harness.store.scope()).await.unwrap());

        assert!(!harness.store.state().is_authenticated);
        assert!(harness.store.authorization().is_none());
        let requests = harness.requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].path, "/oauth/revoke_token/");
        assert_eq!(
            form(&requests[0], "token_type_hint").as_deref(),
            Some("refresh_token")
        );
    }

    #[test]
    fn profile_switches_load_isolated_credentials_and_reject_stale_scope() {
        let harness = Harness::new();
        harness.connected();
        let first = harness.store.scope();
        harness.store.select_profile(2);
        assert!(!harness.store.state().is_authenticated);
        harness
            .connected_with("second", "second-refresh", 120_000)
            .unwrap();
        harness.store.select_profile(1);

        assert_eq!(
            harness.store.authorization().unwrap().tokens.access_token,
            "access-one"
        );
        assert!(!harness.store.is_current(first));
        assert!(
            !harness
                .store
                .save_user(
                    MdbListUser {
                        id: Some(99),
                        username: Some("stale".into()),
                        ..MdbListUser::default()
                    },
                    first
                )
                .unwrap()
        );
        assert!(!harness.store.clear_auth(Some(first), None, None).unwrap());
    }

    #[test]
    fn credentials_survive_process_restart_through_persistence() {
        let harness = Harness::new();
        harness.connected();
        harness
            .store
            .save_user(
                MdbListUser {
                    id: Some(42),
                    username: Some("viewer".into()),
                    ..MdbListUser::default()
                },
                harness.store.scope(),
            )
            .unwrap();

        let reloaded = MdbListAuthStore::new(harness.persistence.clone(), 1);

        let authorization = reloaded.authorization().unwrap();
        assert_eq!(authorization.tokens.access_token, "access-one");
        assert_eq!(authorization.tokens.refresh_token, "refresh-one");
        assert_eq!(reloaded.state().user.unwrap().id, Some(42));
    }

    #[test]
    fn failed_durable_write_never_publishes_connection() {
        let harness = Harness::new();
        harness
            .persistence
            .fail_writes
            .store(true, std::sync::atomic::Ordering::SeqCst);

        assert!(matches!(
            harness.connected_with("access-one", "refresh-one", 120_000),
            Err(MdbListError::Storage(_))
        ));

        assert!(!harness.store.state().is_authenticated);
        assert!(harness.store.authorization().is_none());
    }

    #[test]
    fn removing_a_profile_deletes_only_that_profiles_credentials() {
        let harness = Harness::new();
        harness.connected();
        harness.store.select_profile(2);
        harness
            .connected_with("second", "second-refresh", 120_000)
            .unwrap();

        harness.store.remove_profile(1).unwrap();

        assert!(harness.store.state().is_authenticated);
        assert_eq!(
            harness
                .persistence
                .profiles
                .lock()
                .unwrap()
                .keys()
                .copied()
                .collect::<Vec<_>>(),
            vec![2]
        );
        harness.store.remove_profile(2).unwrap();
        assert!(!harness.store.state().is_authenticated);
        assert!(harness.persistence.profiles.lock().unwrap().is_empty());
    }

    #[test]
    fn account_cleanup_deletes_every_profile_and_invalidates_current_operations() {
        let harness = Harness::new();
        harness.connected();
        harness.store.select_profile(2);
        harness
            .connected_with("second", "second-refresh", 120_000)
            .unwrap();
        let scope = harness.store.scope();

        harness.store.clear_all_profiles();

        assert!(harness.persistence.profiles.lock().unwrap().is_empty());
        assert!(!harness.store.state().is_authenticated);
        assert!(!harness.store.is_current(scope));
    }

    #[test]
    fn late_unauthorized_response_for_rotated_token_cannot_clear_new_credentials() {
        let harness = Harness::new();
        harness.connected();
        let original = harness.store.authorization().unwrap();
        harness
            .store
            .refresh_tokens(
                MdbListTokens {
                    access_token: "new".into(),
                    refresh_token: "new-refresh".into(),
                    expires_at_epoch_ms: harness.clock.get() + 600_000,
                },
                &original,
            )
            .unwrap();

        assert!(
            !harness
                .store
                .clear_auth(Some(original.scope), None, Some("access-one"))
                .unwrap()
        );
        assert_eq!(harness.store.authorization().unwrap().tokens.access_token, "new");
    }

    #[test]
    fn corrupt_persisted_state_does_not_appear_connected() {
        let persistence = Arc::new(TestPersistence::default());
        persistence.profiles.lock().unwrap().insert(1, "invalid".into());

        assert!(!MdbListAuthStore::new(persistence, 1).state().is_authenticated);
    }
}
