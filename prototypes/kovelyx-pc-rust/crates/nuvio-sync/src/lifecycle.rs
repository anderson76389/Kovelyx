use super::{Accounts, AuthError, Database, Duration, Grant, Instant, Session, State, User};
use serde::{Deserialize, Serialize};

#[derive(Default, Deserialize, Serialize)]
pub(super) enum SavedSession {
    #[default]
    SignedOut,
    Lost,
    Guest {
        id: String,
    },
    Remote {
        endpoint: String,
        id: String,
        #[serde(default)]
        email: Option<String>,
    },
}

/// Set while a session ended and the app has not run its part of `LocalAccountDataCleaner.wipe`
/// yet (`Accounts::take_ended_session`). Stored, so a restart before that still runs it: upstream
/// `resetAfterLostSession` wipes at once, also for a session lost in a background call.
pub(super) const DEVICE_WIPE_PENDING_KEY: &str = "account.device_wipe_pending";

/// The stored session as this server reads it at startup.
pub(super) enum Loaded {
    Usable(SavedSession),
    /// A record this server cannot restore: another server's account (the wipe forgot the custom
    /// server while this process kept it, so the next sign-in was saved under it) or an
    /// unreadable record. Upstream then finds no session for its server and runs
    /// `resetAfterLostSession`; the endpoint names the refresh token to drop.
    Stale {
        endpoint: String,
    },
}

impl SavedSession {
    pub(super) fn load(database: &Database, base: &str) -> Result<Loaded, AuthError> {
        let Some(json) = database.session_metadata().map_err(|_| AuthError::Storage)? else {
            return Ok(Loaded::Usable(Self::SignedOut));
        };
        Ok(match serde_json::from_str::<Self>(&json) {
            Ok(Self::Remote { endpoint, .. }) if endpoint != base => Loaded::Stale { endpoint },
            Ok(saved) => Loaded::Usable(saved),
            Err(_) => Loaded::Stale {
                endpoint: base.to_owned(),
            },
        })
    }

    fn save(&self, database: &Database, wipe: bool) -> Result<(), AuthError> {
        let metadata = serde_json::to_string(self).map_err(|_| AuthError::Storage)?;
        database
            .replace_session(&metadata, wipe)
            .map_err(|_| AuthError::Storage)
    }

    pub(super) fn active(&self) -> bool {
        matches!(self, Self::Guest { .. } | Self::Remote { .. })
    }

    pub(super) fn remote(&self) -> bool {
        matches!(self, Self::Remote { .. })
    }

    pub(super) fn guest(&self) -> Option<User> {
        match self {
            Self::Guest { id } => Some(User {
                id: id.clone(),
                email: None,
                is_anonymous: true,
            }),
            _ => None,
        }
    }

    /// The cached remote account user: the local session copy Supabase keeps while the token
    /// refresh is unavailable (`AuthRepository` keeps `AuthState.Authenticated`).
    pub(super) fn remote_user(&self) -> Option<User> {
        match self {
            Self::Remote { id, email, .. } => Some(User {
                id: id.clone(),
                email: email.clone(),
                is_anonymous: false,
            }),
            _ => None,
        }
    }
}

enum Validation {
    Valid,
    Unavailable,
    Retry,
    Invalid,
}

impl Session {
    pub(super) fn check(&self) -> Result<(), AuthError> {
        if self.user.id.trim().is_empty()
            || self.access_token.trim().is_empty()
            || self.refresh_token.trim().is_empty()
        {
            return Err(AuthError::InvalidResponse);
        }
        Ok(())
    }
}

impl Accounts {
    pub async fn expires_in(&self) -> Option<Duration> {
        self.state
            .lock()
            .await
            .expires
            .map(|deadline| deadline.saturating_duration_since(Instant::now()))
    }
    /// Whether the saved session is a registered account (what `cloud_database` needs), read
    /// without the session lock: a token refresh holds that lock across the network, and Home's
    /// cached Continue Watching rows must not wait on it (`AuthRepository.state` is a state flow
    /// upstream, read without suspending).
    pub fn has_registered_session(&self) -> bool {
        self.registered_session.load(std::sync::atomic::Ordering::Acquire)
    }

    fn note_registered_session(&self, saved: &SavedSession) {
        self.registered_session
            .store(saved.remote(), std::sync::atomic::Ordering::Release);
    }

    pub async fn current_user(&self) -> Option<User> {
        let state = self.state.lock().await;
        state
            .saved
            .guest()
            .or_else(|| state.current.as_ref().map(|(user, _)| user.clone()))
            .or_else(|| state.saved.remote_user())
    }

    /// Current session access token (for in-process transports such as Watch Party; never
    /// exposed to the UI or logged).
    pub async fn access_token(&self) -> Option<String> {
        self.state
            .lock()
            .await
            .current
            .as_ref()
            .map(|(_, token)| token.clone())
    }

    pub async fn signed_out_notice(&self) -> bool {
        matches!(self.state.lock().await.saved, SavedSession::Lost)
    }

    pub async fn sign_in_anonymously(&self) -> Result<User, AuthError> {
        let mut state = self.state.lock().await;
        if state.saved.active() {
            return Err(AuthError::ActiveSession);
        }
        let saved = SavedSession::Guest {
            id: uuid::Uuid::new_v4().to_string(),
        };
        saved.save(&self.database, true)?;
        state.saved = saved;
        self.note_registered_session(&state.saved);
        state.saved.guest().ok_or(AuthError::Storage)
    }

    pub async fn with_account_data<T>(
        &self,
        user: &User,
        action: impl FnOnce(&Database) -> T,
    ) -> Result<T, AuthError> {
        let state = self.state.lock().await;
        if state.current.as_ref().map(|(current, _)| current) != Some(user)
            && state.saved.guest().as_ref() != Some(user)
            && state.saved.remote_user().as_ref() != Some(user)
        {
            return Err(AuthError::Expired);
        }
        Ok(action(&self.database))
    }

    pub async fn refresh_if_due(&self) -> Result<Option<User>, AuthError> {
        self.drop_stale_credential().await;
        let mut state = self.state.lock().await;
        if let Some((user, _)) = &state.current
            && state.expires.is_none_or(|deadline| deadline > Instant::now())
        {
            return Ok(Some(user.clone()));
        }
        self.refresh_locked(&mut state).await
    }

    pub async fn sign_out(&self) -> Result<(), AuthError> {
        let mut state = self.state.lock().await;
        let token = state.current.as_ref().map(|(_, token)| token.clone());
        self.reset(&mut state, false).await?;
        if let Some(token) = token {
            let request = self
                .client
                .post(format!("{}/auth/v1/logout", self.base))
                .header("apikey", &self.api_key)
                .bearer_auth(token);
            let response = self.client.send(request).await?;
            if !response.status().is_success() {
                return Err(AuthError::Rejected(response.status().as_u16()));
            }
        }
        Ok(())
    }

    /// `AuthRepository.clearLocalSessionAfterRemoteInvalidation`: the backend rejected the
    /// session, so it is only cleared locally (no logout request with the rejected token) and
    /// the next status reports the signed-out notice (`resetAfterLostSession`).
    pub async fn invalidate_session(&self) -> Result<(), AuthError> {
        let mut state = self.state.lock().await;
        self.reset(&mut state, true).await
    }

    /// Invokes the `delete-account` Edge Function (`AuthRepository.deleteAccount`), clears
    /// local account state and signs out.
    pub async fn delete_account(&self) -> Result<(), AuthError> {
        let mut state = self.state.lock().await;
        let token = state
            .current
            .as_ref()
            .map(|(_, token)| token.clone())
            .ok_or(AuthError::Expired)?;
        let request = self
            .client
            .post(format!("{}/functions/v1/delete-account", self.base))
            .header("apikey", &self.api_key)
            .bearer_auth(&token);
        let response = self.client.send(request).await?;
        if !response.status().is_success() {
            return Err(AuthError::Rejected(response.status().as_u16()));
        }
        self.reset(&mut state, false).await?;
        let logout = self
            .client
            .post(format!("{}/auth/v1/logout", self.base))
            .header("apikey", &self.api_key)
            .bearer_auth(token);
        let _ = self.client.send(logout).await;
        Ok(())
    }

    /// Whether an active session ended since the last call (in this process, or before a restart
    /// that came first): the app then deletes its device files like `DesktopStorage.wipe`
    /// (`LocalAccountDataCleaner.wipe`).
    pub fn take_ended_session(&self) -> bool {
        let in_process = self
            .session_ended
            .swap(false, std::sync::atomic::Ordering::AcqRel);
        let stored = self
            .database
            .get_setting(DEVICE_WIPE_PENDING_KEY)
            .ok()
            .flatten()
            .is_some();
        if stored {
            let _ = self.database.remove_setting(DEVICE_WIPE_PENDING_KEY);
        }
        in_process || stored
    }

    /// An active session ended: `DesktopStorage.wipe` also deletes `nuvio_sync_client_identity`
    /// (the running process keeps its remembered id, `device::installation_id`), and the app is
    /// asked once for its device-file wipe, also after a restart.
    fn mark_session_ended(&self) {
        let _ = self.database.remove_setting(super::device::ID_KEY);
        let _ = self.database.set_setting(DEVICE_WIPE_PENDING_KEY, "true");
        self.session_ended
            .store(true, std::sync::atomic::Ordering::Release);
    }

    /// `resetAfterLostSession` at startup for a stored session this server cannot restore
    /// (`Loaded::Stale`): the account tables are wiped, the session is `Lost` (signed-out notice)
    /// and the device wipe is requested. The stale refresh token is dropped by the first
    /// `refresh_if_due` (`drop_stale_credential`).
    pub(super) fn end_stale_session(&self) -> Result<(), AuthError> {
        let local = SavedSession::Lost.save(&self.database, true);
        self.mark_session_ended();
        local
    }

    pub(super) async fn reset(&self, state: &mut State, lost: bool) -> Result<(), AuthError> {
        let remote = state.saved.remote();
        let ended = state.saved.active();
        let saved = if lost {
            SavedSession::Lost
        } else {
            SavedSession::SignedOut
        };
        *state = State {
            saved,
            ..State::default()
        };
        self.note_registered_session(&state.saved);
        let local = state.saved.save(&self.database, true);
        if ended {
            self.mark_session_ended();
        }
        if remote {
            self.credential(|vault| vault.clear()).await?;
        }
        local
    }

    pub(super) async fn exchange(&self, state: &mut State, grant: Grant<'_>) -> Result<User, AuthError> {
        let session = match self.request_session(grant).await {
            Err(AuthError::Expired) => {
                self.reset(state, true).await?;
                return Err(AuthError::Expired);
            }
            result => result?,
        };
        self.accept_session(state, session).await
    }

    pub(super) async fn accept_session(
        &self,
        state: &mut State,
        mut session: Session,
    ) -> Result<User, AuthError> {
        session.check()?;
        if let SavedSession::Remote { id, .. } = &state.saved
            && id != &session.user.id
        {
            self.reset(state, true).await?;
            return Err(AuthError::Expired);
        }
        let mut validated = state.validated;
        if !validated {
            match self.validate(&session).await {
                Validation::Invalid => {
                    self.reset(state, true).await?;
                    return Err(AuthError::Expired);
                }
                Validation::Retry => {
                    match self
                        .request_session(Grant::Refresh {
                            refresh_token: &session.refresh_token,
                        })
                        .await
                    {
                        Ok(next) if next.user.id == session.user.id => session = next,
                        Ok(_) | Err(AuthError::Expired) => {
                            self.reset(state, true).await?;
                            return Err(AuthError::Expired);
                        }
                        Err(_) => {}
                    }
                }
                Validation::Valid => validated = true,
                Validation::Unavailable => {}
            }
        }
        self.credential(move |vault| vault.write(&session.refresh_token))
            .await?;
        if !state.saved.remote() {
            let saved = SavedSession::Remote {
                endpoint: self.base.clone(),
                id: session.user.id.clone(),
                email: session.user.email.clone(),
            };
            if let Err(error) = saved.save(&self.database, true) {
                self.credential(|vault| vault.clear()).await?;
                return Err(error);
            }
            state.saved = saved;
            self.note_registered_session(&state.saved);
        }
        state.validated = validated;
        state.expires = session
            .expires_in
            .map(|seconds| Instant::now() + Duration::from_secs(seconds.into()));
        state.current = Some((session.user.clone(), session.access_token));
        Ok(session.user)
    }

    async fn validate(&self, session: &Session) -> Validation {
        let Ok(response) = self
            .client
            .user(&self.base, &self.api_key, &session.access_token)
            .await
        else {
            return Validation::Unavailable;
        };
        if response.status().is_success() {
            return match response.json::<User>().await {
                Ok(user) if user.id == session.user.id => Validation::Valid,
                Ok(_) => Validation::Invalid,
                Err(_) => Validation::Unavailable,
            };
        }
        let status = response.status().as_u16();
        if !matches!(status, 400..=499) || matches!(status, 408 | 429) {
            return Validation::Unavailable;
        }
        let message = response.text().await.unwrap_or_default().to_lowercase();
        if message.contains("jwt expired") {
            return Validation::Retry;
        }
        let deleted = deleted_account(&message);
        if status == 401
            || deleted
            || [
                "session not found",
                "session_not_found",
                "invalid session",
                "invalid token",
                "invalid jwt",
            ]
            .iter()
            .any(|marker| message.contains(marker))
        {
            Validation::Invalid
        } else {
            Validation::Unavailable
        }
    }
}

/// `isDeletedAccountError`: the backend no longer knows the signed-in user.
pub(super) fn deleted_account(message: &str) -> bool {
    message.contains("user")
        && ["does not exist", "not found", "deleted"]
            .iter()
            .any(|marker| message.contains(marker))
        || message.contains("foreign key") && (message.contains("auth.users") || message.contains("user_id"))
}
