mod backend;
mod cloud;
mod copies;
pub mod membership;
pub mod provider_credentials;
pub mod settings_blob;
pub use cloud::{
    AddonPushItem, AddonRow, PluginPushItem, PluginRow, decode_home_catalog_payload, merge_home_catalog_json,
};
mod device;
mod kovelyx;
mod lifecycle;
mod link;
mod profiles;
mod server;
pub use link::{DeviceLink, LinkGrant, LinkStatus};
pub use profiles::{
    Avatar, MAX_PROFILES, NuvioProfile, PROFILE_COLORS, PinVerifyResult, ProfileCreateResponse,
    ProfileCreationResult, ProfileDraft, ProfileLockState, ProfileState, normalized_avatar_url,
    reserved_setting,
};
pub use server::Server;
mod vault;

use backend::Backend;
pub use device::{Device, installation_id};
use lifecycle::SavedSession;
use nuvio_storage::Database;
use reqwest::{Client, Url, redirect::Policy};
use serde::{Deserialize, Serialize};
use std::{sync::Arc, time::Duration};
use tokio::{sync::Mutex, time::Instant};
use vault::{Keyring, Vault};

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum AuthError {
    #[error("Invalid account configuration")]
    Configuration,
    #[error("Account service unavailable")]
    Transport,
    #[error("Account request rejected ({0})")]
    Rejected(u16),
    /// A rejected auth request that carried a server error description (`safeAuthErrorDescription`).
    #[error("{1}")]
    RejectedDetail(u16, String),
    #[error("Invalid account response")]
    InvalidResponse,
    #[error("Secure credential storage unavailable")]
    Storage,
    #[error("Session expired")]
    Expired,
    #[error("Sign out before switching accounts or servers")]
    ActiveSession,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct User {
    pub id: String,
    pub email: Option<String>,
    #[serde(default)]
    pub is_anonymous: bool,
}

#[derive(Deserialize)]
struct Session {
    access_token: String,
    refresh_token: String,
    user: User,
    expires_in: Option<u32>,
}

#[derive(Serialize)]
#[serde(untagged)]
enum Grant<'a> {
    Password { email: &'a str, password: &'a str },
    Refresh { refresh_token: &'a str },
}

#[derive(Default)]
struct State {
    current: Option<(User, String)>,
    registered: Option<Instant>,
    saved: SavedSession,
    validated: bool,
    expires: Option<Instant>,
}

pub struct Accounts {
    client: Backend,
    base: String,
    api_key: String,
    watch_party_supported: bool,
    device_link_mode: Option<bool>,
    vault: Arc<dyn Vault>,
    state: Mutex<State>,
    database: Database,
    profiles: Mutex<profiles::ProfileRuntime>,
    /// Set when an active session ends (sign-out, account deletion, lost session), until the app
    /// runs its part of `LocalAccountDataCleaner.wipe` (`take_ended_session`).
    session_ended: std::sync::atomic::AtomicBool,
    /// Whether `State::saved` is a registered (remote) session, readable without the session lock
    /// that a token refresh holds across the network (`has_registered_session`).
    registered_session: std::sync::atomic::AtomicBool,
    /// The refresh token of a stored session that was ended at startup because this server
    /// cannot restore it (`lifecycle::Loaded::Stale`), dropped by the first `refresh_if_due`.
    stale_credential: std::sync::Mutex<Option<Arc<dyn Vault>>>,
    /// Where what the account had at first is kept, in a build for a test.
    copies: Option<std::path::PathBuf>,
    _lock: Option<Arc<std::fs::File>>,
}

/// Synthetic session for offscreen app verification only. The caller cannot supply a
/// user, token or hostname; no credentials are loaded and the database is disposable.
#[cfg(feature = "offscreen-fixtures")]
impl Accounts {
    #[doc(hidden)]
    pub fn offscreen_progress_account(port: u16) -> Result<(Self, User), AuthError> {
        struct NoVault;
        impl Vault for NoVault {
            fn read(&self) -> Result<Option<String>, AuthError> {
                Err(AuthError::Storage)
            }
            fn write(&self, _: &str) -> Result<(), AuthError> {
                Err(AuthError::Storage)
            }
            fn clear(&self) -> Result<(), AuthError> {
                Ok(())
            }
        }
        let mut accounts = Self::new(
            &format!("http://127.0.0.1:{port}"),
            "gpui-progress-fixture",
            Database::open_in_memory().map_err(|_| AuthError::Storage)?,
        )?;
        accounts.vault = Arc::new(NoVault);
        let user = User {
            id: "gpui-progress-fixture".into(),
            email: None,
            is_anonymous: false,
        };
        let state = accounts.state.get_mut();
        state.current = Some((user.clone(), "synthetic-progress-token".into()));
        state.saved = SavedSession::Remote {
            endpoint: format!("http://127.0.0.1:{port}"),
            id: user.id.clone(),
            email: None,
        };
        Ok((accounts, user))
    }
}

tokio::task_local! {
    /// The account the requests of [`Accounts::as_user`] belong to.
    static REQUEST_USER: String;
}

impl Accounts {
    /// Runs account requests that only `user` may send. When another account is signed in by the
    /// time one of them leaves, it fails with [`AuthError::Expired`] and nothing is sent, so work
    /// that started before a sign-out never reaches the next account.
    pub async fn as_user<T>(&self, user: &User, work: impl Future<Output = T>) -> T {
        REQUEST_USER.scope(user.id.clone(), work).await
    }

    /// Keeps the first answers of the account in this folder (`copies.rs`).
    pub fn keep_copies_in(&mut self, folder: std::path::PathBuf) {
        self.copies = Some(folder);
    }

    pub fn open(root: &std::path::Path, endpoint: &str, api_key: &str) -> Result<Self, AuthError> {
        Self::open_configured(root, endpoint, api_key, None)
    }

    pub fn open_with_protection(
        root: &std::path::Path,
        endpoint: &str,
        api_key: &str,
        protection: nuvio_storage::secrets::SecretProtection,
    ) -> Result<Self, AuthError> {
        Self::open_configured(root, endpoint, api_key, Some(protection))
    }

    fn open_configured(
        root: &std::path::Path,
        endpoint: &str,
        api_key: &str,
        protection: Option<nuvio_storage::secrets::SecretProtection>,
    ) -> Result<Self, AuthError> {
        std::fs::create_dir_all(root).map_err(|_| AuthError::Storage)?;
        let lock = std::fs::File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(root.join("account.lock"))
            .map_err(|_| AuthError::Storage)?;
        lock.try_lock().map_err(|_| AuthError::Storage)?;
        let path = root.join("account.db");
        let database = match protection {
            Some(protection) => Database::open_with_protection(&path, protection),
            None => Database::open(&path),
        }
        .map_err(|_| AuthError::Storage)?;
        let mut accounts = Self::new(endpoint, api_key, database)?;
        accounts._lock = Some(Arc::new(lock));
        Ok(accounts)
    }

    fn new(endpoint: &str, api_key: &str, database: Database) -> Result<Self, AuthError> {
        let url = Url::parse(endpoint).map_err(|_| AuthError::Configuration)?;
        if !(url.scheme() == "https" || (url.scheme() == "http" && url.host_str() == Some("127.0.0.1")))
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || api_key.trim().is_empty()
        {
            return Err(AuthError::Configuration);
        }
        let base = url.as_str().trim_end_matches('/').to_owned();
        let (saved, stale) = match SavedSession::load(&database, &base)? {
            lifecycle::Loaded::Usable(saved) => (saved, None),
            lifecycle::Loaded::Stale { endpoint } => (SavedSession::Lost, Some(endpoint)),
        };
        let registered = saved.remote();
        let accounts = Self {
            client: Backend::new()?,
            vault: Arc::new(Keyring(base.clone())),
            base,
            api_key: api_key.to_owned(),
            watch_party_supported: false,
            device_link_mode: None,
            state: Mutex::new(State {
                saved,
                ..State::default()
            }),
            database,
            profiles: Mutex::default(),
            session_ended: std::sync::atomic::AtomicBool::new(false),
            registered_session: std::sync::atomic::AtomicBool::new(registered),
            stale_credential: std::sync::Mutex::new(
                stale
                    .as_ref()
                    .map(|endpoint| Arc::new(Keyring(endpoint.clone())) as Arc<dyn Vault>),
            ),
            copies: None,
            _lock: None,
        };
        if stale.is_some() {
            accounts.end_stale_session()?;
        }
        Ok(accounts)
    }

    /// Clears the refresh token of a session ended at startup (`stale_credential`), once.
    async fn drop_stale_credential(&self) {
        let stale = self
            .stale_credential
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(vault) = stale {
            let _ = tokio::task::spawn_blocking(move || vault.clear()).await;
        }
    }

    pub async fn sign_in(&self, email: &str, password: &str) -> Result<User, AuthError> {
        let mut state = self.state.lock().await;
        if state.saved.active() {
            return Err(AuthError::ActiveSession);
        }
        self.exchange(&mut state, Grant::Password { email, password })
            .await
    }

    pub async fn refresh(&self) -> Result<Option<User>, AuthError> {
        let mut state = self.state.lock().await;
        self.refresh_locked(&mut state).await
    }

    pub async fn sign_up(&self, email: &str, password: &str) -> Result<Option<User>, AuthError> {
        let mut state = self.state.lock().await;
        if state.saved.active() {
            return Err(AuthError::ActiveSession);
        }
        let request = self
            .client
            .post(format!("{}/auth/v1/signup", self.base))
            .header("apikey", &self.api_key)
            .json(&Grant::Password { email, password });
        let response = self.client.send(request).await?;
        if !response.status().is_success() {
            let status = response.status().as_u16();
            let body = response.text().await.unwrap_or_default();
            return Err(rejected_error(status, &body));
        }
        let body = response.text().await.map_err(|_| AuthError::Transport)?;
        let payload: serde_json::Value =
            serde_json::from_str(&body).map_err(|_| AuthError::InvalidResponse)?;
        if payload.get("access_token").is_none() {
            serde_json::from_value::<User>(payload).map_err(|_| AuthError::InvalidResponse)?;
            return Ok(None);
        }
        let session = serde_json::from_value(payload).map_err(|_| AuthError::InvalidResponse)?;
        self.accept_session(&mut state, session).await.map(Some)
    }

    async fn refresh_locked(&self, state: &mut State) -> Result<Option<User>, AuthError> {
        if !state.saved.remote() {
            return Ok(state.saved.guest());
        }
        let Some(token) = self.credential(|vault| vault.read()).await? else {
            self.reset(state, true).await?;
            return Err(AuthError::Expired);
        };
        self.exchange(
            state,
            Grant::Refresh {
                refresh_token: &token,
            },
        )
        .await
        .map(Some)
    }

    async fn credential<T: Send + 'static>(
        &self,
        action: impl FnOnce(&dyn Vault) -> Result<T, AuthError> + Send + 'static,
    ) -> Result<T, AuthError> {
        let vault = self.vault.clone();
        tokio::task::spawn_blocking(move || action(vault.as_ref()))
            .await
            .map_err(|_| AuthError::Storage)?
    }

    async fn request_session(&self, grant: Grant<'_>) -> Result<Session, AuthError> {
        let kind = match grant {
            Grant::Password { .. } => "password",
            Grant::Refresh { .. } => "refresh_token",
        };
        let request = self
            .client
            .post(format!("{}/auth/v1/token?grant_type={kind}", self.base))
            .header("apikey", &self.api_key)
            .json(&grant);
        let response = self.client.send(request).await?;
        let status = response.status().as_u16();
        if !response.status().is_success() {
            let body = response.text().await.map_err(|_| AuthError::Transport)?;
            if matches!(grant, Grant::Refresh { .. })
                && matches!(status, 400 | 401 | 403)
                && invalid_refresh(&body)
            {
                return Err(AuthError::Expired);
            }
            return Err(rejected_error(status, &body));
        }
        let body = response.text().await.map_err(|_| AuthError::Transport)?;
        let session: Session = serde_json::from_str(&body).map_err(|_| AuthError::InvalidResponse)?;
        session.check()?;
        Ok(session)
    }

    pub async fn register_if_authenticated(&self, device: &Device, force: bool) -> bool {
        let mut state = self.state.lock().await;
        let Some((user, token)) = &state.current else {
            return false;
        };
        if user.is_anonymous {
            return false;
        }
        if !force
            && state
                .registered
                .is_some_and(|last| last.elapsed() < Duration::from_secs(15 * 60))
        {
            return true;
        }
        let request = self
            .client
            .post(format!("{}/rest/v1/rpc/register_current_device", self.base))
            .header("apikey", &self.api_key)
            .bearer_auth(token)
            .json(device);
        let success = self
            .client
            .send(request)
            .await
            .is_ok_and(|response| response.status().is_success());
        if success {
            state.registered = Some(Instant::now());
        }
        success
    }
}

fn invalid_refresh(message: &str) -> bool {
    let message = message.to_lowercase();
    [
        "invalid refresh token",
        "refresh token is not valid",
        "refresh token not found",
        "refresh_token_not_found",
        "invalid_grant",
        "session not found",
        "session_not_found",
        "invalid session",
    ]
    .iter()
    .any(|marker| message.contains(marker))
}

/// `safeAuthErrorDescription`: the auth server's error description, else the plain rejection.
fn rejected_error(status: u16, body: &str) -> AuthError {
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(body)
        && let Some(message) = ["error_description", "msg", "error"]
            .into_iter()
            .find_map(|key| value.get(key).and_then(|value| value.as_str()))
            .map(str::trim)
            .filter(|message| !message.is_empty())
    {
        return AuthError::RejectedDetail(status, message.to_owned());
    }
    AuthError::Rejected(status)
}

#[cfg(test)]
mod tests;
