//! Profiles, profile PINs and the avatar catalog (`ProfileRepository`, `AvatarRepository`,
//! `ProfileModels`, `ProfilePinCache`).
//!
//! Account profiles live on the backend (`sync_pull_profiles` / `sync_push_profiles`); a copy is
//! kept in the account database so the gate can open offline. Guest sessions keep their profiles
//! only locally, as anonymous sessions do upstream.

use super::{Accounts, AuthError, User, device::installation_id, lifecycle::deleted_account};
use nuvio_storage::Database;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::time::Duration;
use tokio::time::Instant;

/// Kovelyx accounts hold eight.
pub const MAX_PROFILES: i32 = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProfileCreationResult {
    Created,
    Failed,
    LimitReached,
    SignInRequired,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProfileCreateResponse {
    pub result: ProfileCreationResult,
    pub state: Option<ProfileState>,
}

fn profile_creation_mutex() -> &'static tokio::sync::Mutex<()> {
    static LOCK: std::sync::OnceLock<tokio::sync::Mutex<()>> = std::sync::OnceLock::new();
    LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
}

pub const DEFAULT_AVATAR_COLOR: &str = "#1E88E5";
pub const PROFILE_COLORS: [&str; 16] = [
    "#1E88E5", "#E53935", "#43A047", "#FB8C00", "#8E24AA", "#00ACC1", "#F4511E", "#3949AB", "#C0CA33",
    "#D81B60", "#00897B", "#5E35B1", "#7CB342", "#039BE5", "#FFB300", "#6D4C41",
];

const PROFILES_KEY: &str = "profiles";
const AVATARS_KEY: &str = "avatars";
const PIN_KEY_PREFIX: &str = "profile_pin_";
const AVATAR_REFRESH: Duration = Duration::from_secs(15 * 60);

// `nuvio_core::ui_text` markers of the upstream resources; the UI shows them in its language.
const PIN_INCORRECT: &str = "\u{2}pin_incorrect\u{3}";
const PIN_OFFLINE: &str = "\u{2}profile_pin_offline_verification_requires_online\u{3}";
const PIN_CHANGED: &str = "\u{2}profile_pin_changed_requires_refresh\u{3}";
const PIN_SET_FAILED: &str = "\u{2}profile_pin_set_failed\u{3}";
const PIN_CLEAR_FAILED: &str = "\u{2}profile_pin_clear_failed\u{3}";

/// Settings the shell keeps for itself; the UI may neither read nor write them.
pub fn reserved_setting(key: &str) -> bool {
    key == PROFILES_KEY
        || key == AVATARS_KEY
        || key.starts_with(PIN_KEY_PREFIX)
        || key == super::lifecycle::DEVICE_WIPE_PENDING_KEY
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct NuvioProfile {
    pub id: String,
    pub user_id: String,
    pub profile_index: i32,
    pub name: String,
    pub avatar_color_hex: String,
    pub avatar_id: Option<String>,
    pub avatar_url: Option<String>,
    pub profile_background_id: Option<String>,
    pub profile_background_url: Option<String>,
    pub uses_primary_addons: bool,
    pub uses_primary_plugins: bool,
    pub pin_enabled: bool,
    pub pin_locked_until: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl Default for NuvioProfile {
    fn default() -> Self {
        Self {
            id: String::new(),
            user_id: String::new(),
            profile_index: 1,
            name: String::new(),
            avatar_color_hex: DEFAULT_AVATAR_COLOR.into(),
            avatar_id: None,
            avatar_url: None,
            profile_background_id: None,
            profile_background_url: None,
            uses_primary_addons: false,
            uses_primary_plugins: false,
            pin_enabled: false,
            pin_locked_until: None,
            created_at: String::new(),
            updated_at: String::new(),
        }
    }
}

/// The editable fields of a profile (`ProfilePushPayload`).
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct ProfilePushPayload {
    pub profile_index: i32,
    pub name: String,
    pub avatar_color_hex: String,
    #[serde(default)]
    pub uses_primary_addons: bool,
    #[serde(default)]
    pub uses_primary_plugins: bool,
    #[serde(default)]
    pub avatar_id: Option<String>,
    #[serde(default)]
    pub avatar_url: Option<String>,
    #[serde(default)]
    pub profile_background_id: Option<String>,
    #[serde(default)]
    pub profile_background_url: Option<String>,
}

impl From<&NuvioProfile> for ProfilePushPayload {
    fn from(profile: &NuvioProfile) -> Self {
        Self {
            profile_index: profile.profile_index,
            name: profile.name.clone(),
            avatar_color_hex: profile.avatar_color_hex.clone(),
            uses_primary_addons: profile.uses_primary_addons,
            uses_primary_plugins: profile.uses_primary_plugins,
            avatar_id: profile.avatar_id.clone(),
            avatar_url: profile.avatar_url.clone(),
            profile_background_id: profile.profile_background_id.clone(),
            profile_background_url: profile.profile_background_url.clone(),
        }
    }
}

/// What the profile editor saves. `profile_index = None` creates a profile.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileDraft {
    pub profile_index: Option<i32>,
    pub name: String,
    pub avatar_color_hex: String,
    pub avatar_id: Option<String>,
    pub avatar_url: Option<String>,
    #[serde(default)]
    pub profile_background_id: Option<String>,
    #[serde(default)]
    pub profile_background_url: Option<String>,
    #[serde(default)]
    pub uses_primary_addons: bool,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct PinVerifyResult {
    pub unlocked: bool,
    pub retry_after_seconds: i32,
    pub message: Option<String>,
}

impl PinVerifyResult {
    fn unlocked() -> Self {
        Self {
            unlocked: true,
            ..Self::default()
        }
    }

    fn failed(message: &str) -> Self {
        Self {
            message: Some(message.into()),
            ..Self::default()
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct ProfileLockState {
    pub profile_index: i32,
    pub pin_enabled: bool,
    pub pin_locked_until: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ProfileState {
    pub profiles: Vec<NuvioProfile>,
    pub active_profile: Option<NuvioProfile>,
    pub is_loaded: bool,
    pub has_ever_selected_profile: bool,
    pub remember_last_profile_enabled: bool,
    /// `ProfileRepository.activeProfileId`: kept even when no profile has that index yet.
    pub active_profile_index: i32,
}

impl ProfileState {
    /// `AddonRepository.resolveEffectiveProfileId`: a secondary profile that uses the primary
    /// addons reads profile 1's list.
    pub fn addon_profile(&self, profile: i32) -> i32 {
        match &self.active_profile {
            Some(active) if active.profile_index != 1 && active.uses_primary_addons => 1,
            _ => profile,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct AvatarCatalogItem {
    pub id: String,
    pub display_name: String,
    pub storage_path: String,
    pub category: String,
    pub sort_order: i32,
    pub is_active: bool,
    pub bg_color: Option<String>,
}

impl Default for AvatarCatalogItem {
    fn default() -> Self {
        Self {
            id: String::new(),
            display_name: String::new(),
            storage_path: String::new(),
            category: "character".into(),
            sort_order: 0,
            is_active: true,
            bg_color: None,
        }
    }
}

/// An avatar as the UI shows it, with its public image URL resolved (`avatarImageUrl`).
#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Avatar {
    pub id: String,
    pub display_name: String,
    pub category: String,
    pub bg_color: Option<String>,
    pub image_url: Option<String>,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
struct StoredProfilePayload {
    user_id: String,
    active_profile_index: i32,
    has_ever_selected_profile: bool,
    remember_last_profile_enabled: bool,
    profiles: Vec<NuvioProfile>,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
struct StoredAvatarCatalogPayload {
    items: Vec<AvatarCatalogItem>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct CachedProfilePinPayload {
    salt: String,
    digest: String,
    #[serde(default)]
    profile_updated_at: String,
}

pub(super) struct ProfileRuntime {
    state: ProfileState,
    active: i32,
    loaded_for: Option<String>,
    avatars: Vec<AvatarCatalogItem>,
    avatars_hydrated: bool,
    avatars_refreshed: Option<Instant>,
}

impl Default for ProfileRuntime {
    fn default() -> Self {
        Self {
            state: ProfileState::default(),
            active: 1,
            loaded_for: None,
            avatars: Vec::new(),
            avatars_hydrated: false,
            avatars_refreshed: None,
        }
    }
}

fn sorted(mut profiles: Vec<NuvioProfile>) -> Vec<NuvioProfile> {
    profiles.sort_by_key(|profile| profile.profile_index);
    profiles
}

fn pin_key(profile: i32) -> String {
    format!("{PIN_KEY_PREFIX}{profile}")
}

fn generate_salt() -> String {
    format!("{:x}{:x}", rand::random::<u64>(), rand::random::<u64>())
}

/// `hashProfilePin`.
pub fn hash_pin(profile: i32, salt: &str, pin: &str) -> String {
    Sha256::digest(format!("profile:{profile}:{salt}:{pin}").as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// `isValidAvatarUrl` / `normalizedAvatarUrl`.
pub fn normalized_avatar_url(url: Option<&str>) -> Option<String> {
    let value = url?.trim();
    (value.encode_utf16().count() <= 2048
        && !value.chars().any(char::is_whitespace)
        && (value.starts_with("https://") || value.starts_with("http://")))
    .then(|| value.to_owned())
}

/// `parseHexColor` validation: `#RRGGBB` or `#AARRGGBB`, falling back to the default colour.
fn normalized_color(hex: &str) -> String {
    let cleaned = hex.trim().trim_start_matches('#');
    if matches!(cleaned.len(), 6 | 8) && cleaned.chars().all(|ch| ch.is_ascii_hexdigit()) {
        format!("#{cleaned}")
    } else {
        DEFAULT_AVATAR_COLOR.into()
    }
}

/// PostgREST returns a scalar-returning function as an object and a set-returning one as an array.
fn single<T: serde::de::DeserializeOwned>(value: Value) -> Result<T, AuthError> {
    let value = match value {
        Value::Array(mut items) if !items.is_empty() => items.swap_remove(0),
        other => other,
    };
    serde_json::from_value(value).map_err(|_| AuthError::InvalidResponse)
}

impl ProfileRuntime {
    fn snapshot(&self) -> ProfileState {
        ProfileState {
            active_profile_index: self.active,
            ..self.state.clone()
        }
    }

    fn persist(&self, database: &Database, user: &User) -> Result<(), AuthError> {
        let payload = StoredProfilePayload {
            user_id: user.id.clone(),
            active_profile_index: self.active,
            has_ever_selected_profile: self.state.has_ever_selected_profile,
            remember_last_profile_enabled: self.state.remember_last_profile_enabled,
            profiles: self.state.profiles.clone(),
        };
        let json = serde_json::to_string(&payload).map_err(|_| AuthError::Storage)?;
        database
            .set_setting(PROFILES_KEY, &json)
            .map_err(|_| AuthError::Storage)
    }

    fn ensure_loaded(&mut self, database: &Database, user: &User) {
        if self.loaded_for.as_deref() == Some(user.id.as_str()) {
            return;
        }
        let avatars = std::mem::take(&mut self.avatars);
        let hydrated = self.avatars_hydrated;
        let refreshed = self.avatars_refreshed;
        *self = Self {
            avatars,
            avatars_hydrated: hydrated,
            avatars_refreshed: refreshed,
            loaded_for: Some(user.id.clone()),
            ..Self::default()
        };
        let stored = database
            .get_setting(PROFILES_KEY)
            .ok()
            .flatten()
            .and_then(|json| serde_json::from_str::<StoredProfilePayload>(json.trim()).ok());
        let Some(stored) = stored.filter(|stored| stored.user_id == user.id) else {
            return;
        };
        let profiles = sorted(stored.profiles);
        self.active = stored.active_profile_index.max(1);
        self.state = ProfileState {
            active_profile: profiles
                .iter()
                .find(|profile| profile.profile_index == self.active)
                .or_else(|| profiles.first())
                .cloned(),
            is_loaded: !profiles.is_empty(),
            has_ever_selected_profile: stored.has_ever_selected_profile,
            remember_last_profile_enabled: stored.remember_last_profile_enabled,
            active_profile_index: 0,
            profiles,
        };
        if let Some(active) = &self.state.active_profile {
            self.active = active.profile_index;
        }
        self.sync_pin_cache(database);
    }

    /// Replaces the profile list, keeping the active profile when it still exists.
    fn apply_profiles(&mut self, profiles: Vec<NuvioProfile>) {
        let profiles = sorted(profiles);
        self.state.active_profile = profiles
            .iter()
            .find(|profile| profile.profile_index == self.active)
            .or_else(|| profiles.first())
            .cloned();
        self.state.profiles = profiles;
        self.state.is_loaded = true;
        if let Some(active) = &self.state.active_profile {
            self.active = active.profile_index;
        }
    }

    /// `syncPinCache`: drops cached PINs of missing or unlocked profiles, and of profiles that
    /// changed since the PIN was verified.
    fn sync_pin_cache(&self, database: &Database) {
        for index in 1..=MAX_PROFILES {
            let profile = self
                .state
                .profiles
                .iter()
                .find(|profile| profile.profile_index == index);
            let Some(profile) = profile.filter(|profile| profile.pin_enabled) else {
                let _ = database.remove_setting(&pin_key(index));
                continue;
            };
            let Some(raw) = database.get_setting(&pin_key(index)).ok().flatten() else {
                continue;
            };
            let stale = serde_json::from_str::<CachedProfilePinPayload>(raw.trim()).map_or(true, |cached| {
                !cached.profile_updated_at.is_empty()
                    && !profile.updated_at.is_empty()
                    && cached.profile_updated_at != profile.updated_at
            });
            if stale {
                let _ = database.remove_setting(&pin_key(index));
            }
        }
    }

    fn remember_pin(&self, database: &Database, index: i32, pin: &str) {
        let salt = generate_salt();
        let payload = CachedProfilePinPayload {
            digest: hash_pin(index, &salt, pin),
            salt,
            profile_updated_at: self
                .state
                .profiles
                .iter()
                .find(|profile| profile.profile_index == index)
                .map(|profile| profile.updated_at.clone())
                .unwrap_or_default(),
        };
        if let Ok(json) = serde_json::to_string(&payload) {
            let _ = database.set_setting(&pin_key(index), &json);
        }
    }

    /// `verifyPinLocally`.
    fn verify_locally(&self, database: &Database, index: i32, pin: &str) -> PinVerifyResult {
        let profile = self
            .state
            .profiles
            .iter()
            .find(|profile| profile.profile_index == index);
        let Some(profile) = profile.filter(|profile| profile.pin_enabled) else {
            return PinVerifyResult::unlocked();
        };
        let raw = database
            .get_setting(&pin_key(index))
            .ok()
            .flatten()
            .unwrap_or_default();
        if raw.trim().is_empty() {
            return PinVerifyResult::failed(PIN_OFFLINE);
        }
        let Ok(cached) = serde_json::from_str::<CachedProfilePinPayload>(raw.trim()) else {
            return PinVerifyResult::failed(PIN_OFFLINE);
        };
        if !cached.profile_updated_at.is_empty()
            && !profile.updated_at.is_empty()
            && cached.profile_updated_at != profile.updated_at
        {
            let _ = database.remove_setting(&pin_key(index));
            return PinVerifyResult::failed(PIN_CHANGED);
        }
        if hash_pin(index, &cached.salt, pin) == cached.digest {
            PinVerifyResult::unlocked()
        } else {
            PinVerifyResult::failed(PIN_INCORRECT)
        }
    }
}

/// The profile and database of the session that started an operation. Writes through the
/// handle fail once that session ends, so a late response never lands in the next account.
struct Scope {
    user: User,
    database: Database,
}

impl Accounts {
    async fn profile_scope(&self) -> Result<Scope, AuthError> {
        let user = self.current_user().await.ok_or(AuthError::Expired)?;
        let database = self.with_account_data(&user, Database::session_handle).await?;
        Ok(Scope { user, database })
    }

    /// The runtime, loaded for `scope`'s user.
    async fn runtime(&self, scope: &Scope) -> tokio::sync::MutexGuard<'_, ProfileRuntime> {
        let mut runtime = self.profiles.lock().await;
        runtime.ensure_loaded(&scope.database, &scope.user);
        runtime
    }

    /// `SupabaseProvider.client.storage[bucket].downloadAuthenticated(path)` for member assets.
    pub async fn download_member_asset(&self, bucket: &str, path: &str) -> Result<Vec<u8>, AuthError> {
        self.refresh_if_due().await?.ok_or(AuthError::Expired)?;
        let token = {
            let state = self.state.lock().await;
            state
                .current
                .as_ref()
                .map(|(_, token)| token.clone())
                .ok_or(AuthError::Transport)?
        };
        let response = self
            .client
            .send_authenticated(
                reqwest::Method::GET,
                &self.base,
                &format!(
                    "/storage/v1/object/authenticated/{bucket}/{}",
                    path.trim_start_matches('/')
                ),
                &self.api_key,
                &token,
                None,
            )
            .await?;
        let status = response.status().as_u16();
        if !(200..300).contains(&status) {
            return Err(AuthError::Rejected(status));
        }
        response
            .bytes()
            .await
            .map(|bytes| bytes.to_vec())
            .map_err(|_| AuthError::Transport)
    }

    /// Supabase storage `createSignedUrl` (`POST /storage/v1/object/sign/<bucket>/<path>`).
    /// Returns the full signed URL; callers never log it.
    pub async fn create_signed_storage_url(
        &self,
        bucket: &str,
        path: &str,
        expires_in_secs: u64,
    ) -> Result<String, AuthError> {
        self.refresh_if_due().await?.ok_or(AuthError::Expired)?;
        let token = {
            let state = self.state.lock().await;
            state
                .current
                .as_ref()
                .map(|(_, token)| token.clone())
                .ok_or(AuthError::Transport)?
        };
        let body = json!({ "expiresIn": expires_in_secs });
        let response = self
            .client
            .send_authenticated(
                reqwest::Method::POST,
                &self.base,
                &format!(
                    "/storage/v1/object/sign/{bucket}/{}",
                    path.trim_start_matches('/')
                ),
                &self.api_key,
                &token,
                Some(&body),
            )
            .await?;
        let status = response.status().as_u16();
        if !(200..300).contains(&status) {
            return Err(AuthError::Rejected(status));
        }
        let value: Value = response.json().await.map_err(|_| AuthError::InvalidResponse)?;
        let signed = value
            .get("signedURL")
            .or_else(|| value.get("signedUrl"))
            .or_else(|| value.get("signed_url"))
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .ok_or(AuthError::InvalidResponse)?;
        if signed.starts_with("https://") || signed.starts_with("http://") {
            return Ok(signed.to_owned());
        }
        let suffix = if signed.starts_with('/') {
            signed.to_owned()
        } else {
            format!("/{signed}")
        };
        Ok(format!("{}/storage/v1{suffix}", self.base.trim_end_matches('/')))
    }

    /// Calls a PostgREST function as the signed-in account (`postgrest.rpc`). A response that
    /// shows the account was deleted, or a refresh rejected after an expired token, ends the
    /// session (`signOutIfSessionInvalid`).
    pub(super) async fn rpc(&self, name: &str, params: Value) -> Result<Value, AuthError> {
        self.authorized(reqwest::Method::POST, &format!("rpc/{name}"), Some(params))
            .await
    }

    /// A PostgREST request (`/rest/v1/<path>`) as the signed-in account.
    pub(super) async fn authorized(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<Value, AuthError> {
        self.authorized_for(None, method, path, body).await
    }

    pub(super) async fn authorized_for(
        &self,
        expected_user: Option<&str>,
        method: reqwest::Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<Value, AuthError> {
        self.authorized_for_bounded(expected_user, method, path, body, None)
            .await
    }

    pub(super) async fn authorized_for_bounded(
        &self,
        expected_user: Option<&str>,
        method: reqwest::Method,
        path: &str,
        body: Option<Value>,
        response_limit: Option<usize>,
    ) -> Result<Value, AuthError> {
        let bound = super::REQUEST_USER.try_with(Clone::clone).ok();
        let expected_user = expected_user.or(bound.as_deref());
        self.refresh_if_due().await?.ok_or(AuthError::Expired)?;
        let token = {
            let state = self.state.lock().await;
            let (user, token) = state.current.as_ref().ok_or(if expected_user.is_some() {
                AuthError::Expired
            } else {
                AuthError::Transport
            })?;
            if expected_user.is_some_and(|id| id != user.id || user.is_anonymous) {
                return Err(AuthError::Expired);
            }
            token.clone()
        };
        let asked = body;
        let mut response = self
            .client
            .send_authenticated(
                method,
                &self.base,
                &format!("/rest/v1/{path}"),
                &self.api_key,
                &token,
                asked.as_ref(),
            )
            .await?;
        let status = response.status().as_u16();
        let body = if let Some(limit) = response_limit {
            if response.content_length().is_some_and(|size| size > limit as u64) {
                return Err(AuthError::InvalidResponse);
            }
            let mut data = Vec::new();
            while let Some(chunk) = response.chunk().await.map_err(|_| AuthError::Transport)? {
                if chunk.len() > limit.saturating_sub(data.len()) {
                    return Err(AuthError::InvalidResponse);
                }
                data.extend_from_slice(&chunk);
            }
            String::from_utf8(data).map_err(|_| AuthError::InvalidResponse)?
        } else {
            response.text().await.map_err(|_| AuthError::Transport)?
        };
        if (200..300).contains(&status) {
            if let Some(folder) = &self.copies {
                // Without the copy nothing is read, and what is not read is never sent either.
                super::copies::keep(folder, path, asked.as_ref(), &body).map_err(|_| AuthError::Storage)?;
            }
            return if body.trim().is_empty() {
                Ok(Value::Null)
            } else {
                serde_json::from_str(&body).map_err(|_| AuthError::InvalidResponse)
            };
        }
        let message = body.to_lowercase();
        if message.contains("jwt expired") {
            let mut state = self.state.lock().await;
            if expected_user.is_some()
                && state
                    .current
                    .as_ref()
                    .is_none_or(|(_, current)| current != &token)
            {
                return Err(AuthError::Expired);
            }
            state.expires = Some(Instant::now());
            self.refresh_locked(&mut state).await?;
        } else if deleted_account(&message) {
            let mut state = self.state.lock().await;
            if expected_user.is_some()
                && state
                    .current
                    .as_ref()
                    .is_none_or(|(_, current)| current != &token)
            {
                return Err(AuthError::Expired);
            }
            self.reset(&mut state, true).await?;
            return Err(AuthError::Expired);
        }
        Err(AuthError::Rejected(status))
    }

    async fn remote(&self, scope: &Scope) -> bool {
        !scope.user.is_anonymous && self.state.lock().await.saved.remote()
    }

    pub async fn profile_state(&self) -> Result<ProfileState, AuthError> {
        let scope = self.profile_scope().await?;
        Ok(self.runtime(&scope).await.snapshot())
    }

    /// Tri-state read: `Some(profiles)` loaded, `None` failed (marks loaded and keeps cached list; createProfile treats it as Failed), `Err` session expired.
    async fn pull_profiles_outcome(&self, scope: &Scope) -> Result<Option<Vec<NuvioProfile>>, AuthError> {
        if !self.remote(scope).await {
            let mut runtime = self.runtime(scope).await;
            runtime.state.is_loaded = true;
            return Ok(Some(runtime.state.profiles.clone()));
        }
        match self.rpc("sync_pull_profiles", json!({})).await {
            Ok(value) => {
                let mut profiles: Vec<NuvioProfile> =
                    serde_json::from_value(value).map_err(|_| AuthError::InvalidResponse)?;
                profiles.sort_by_key(|profile| profile.profile_index);
                let mut runtime = self.runtime(scope).await;
                runtime.apply_profiles(profiles.clone());
                runtime.persist(&scope.database, &scope.user)?;
                Ok(Some(profiles))
            }
            Err(AuthError::Expired) => Err(AuthError::Expired),
            Err(_) => {
                let mut runtime = self.runtime(scope).await;
                runtime.state.is_loaded = true;
                Ok(None)
            }
        }
    }

    /// `pullProfiles`. Failures keep the cached list and do not mark it loaded.
    pub async fn pull_profiles(&self) -> Result<ProfileState, AuthError> {
        let scope = self.profile_scope().await?;
        self.pull_profiles_outcome(&scope).await?;
        Ok(self.runtime(&scope).await.snapshot())
    }

    /// `switchToProfile`. Returns the profile and addon profile the data commands now use.
    pub async fn switch_profile(&self, index: i32) -> Result<(ProfileState, i32), AuthError> {
        let scope = self.profile_scope().await?;
        let mut runtime = self.runtime(&scope).await;
        runtime.active = index;
        let selected = runtime
            .state
            .profiles
            .iter()
            .find(|profile| profile.profile_index == index)
            .cloned();
        runtime.state.has_ever_selected_profile |= selected.is_some();
        runtime.state.active_profile = selected;
        runtime.persist(&scope.database, &scope.user)?;
        Ok((runtime.snapshot(), runtime.active))
    }

    pub async fn set_remember_last_profile(&self, enabled: bool) -> Result<ProfileState, AuthError> {
        let scope = self.profile_scope().await?;
        let mut runtime = self.runtime(&scope).await;
        if runtime.state.remember_last_profile_enabled != enabled {
            runtime.state.remember_last_profile_enabled = enabled;
            runtime.persist(&scope.database, &scope.user)?;
        }
        Ok(runtime.snapshot())
    }

    /// `pushProfiles`: guests apply the list locally (`applyPayloadsLocally`).
    async fn push_profiles(
        &self,
        scope: &Scope,
        payloads: Vec<ProfilePushPayload>,
    ) -> Result<ProfileState, AuthError> {
        if !self.remote(scope).await {
            let mut runtime = self.runtime(scope).await;
            let profiles = payloads
                .into_iter()
                .map(|payload| NuvioProfile {
                    user_id: scope.user.id.clone(),
                    profile_index: payload.profile_index,
                    name: payload.name,
                    avatar_color_hex: payload.avatar_color_hex,
                    avatar_id: payload.avatar_id,
                    avatar_url: payload.avatar_url,
                    profile_background_id: payload.profile_background_id,
                    profile_background_url: payload.profile_background_url,
                    uses_primary_addons: payload.uses_primary_addons,
                    uses_primary_plugins: payload.uses_primary_plugins,
                    ..NuvioProfile::default()
                })
                .collect();
            runtime.apply_profiles(profiles);
            runtime.sync_pin_cache(&scope.database);
            runtime.persist(&scope.database, &scope.user)?;
            return Ok(runtime.snapshot());
        }
        let origin = installation_id(&scope.database).map_err(|_| AuthError::Storage)?;
        self.rpc(
            "sync_push_profiles",
            json!({
                "p_client_max_profiles": MAX_PROFILES,
                "p_profiles": payloads,
                "p_origin_client_id": origin,
            }),
        )
        .await?;
        self.pull_profiles().await
    }

    /// `createProfile` with the ProfileCreationResult contract: re-reads before allocating an index.
    pub async fn create_profile_result(
        &self,
        draft: ProfileDraft,
    ) -> Result<ProfileCreateResponse, AuthError> {
        let _guard = profile_creation_mutex().lock().await;
        let scope = match self.profile_scope().await {
            Ok(scope) => scope,
            Err(AuthError::Expired) => {
                return Ok(ProfileCreateResponse {
                    result: ProfileCreationResult::SignInRequired,
                    state: None,
                });
            }
            Err(error) => return Err(error),
        };
        let existing = match self.pull_profiles_outcome(&scope).await {
            Ok(Some(profiles)) => profiles,
            Ok(None) => {
                return Ok(ProfileCreateResponse {
                    result: ProfileCreationResult::Failed,
                    state: self.runtime(&scope).await.snapshot().into(),
                });
            }
            Err(AuthError::Expired) => {
                return Ok(ProfileCreateResponse {
                    result: ProfileCreationResult::SignInRequired,
                    state: None,
                });
            }
            Err(error) => return Err(error),
        };
        let occupied: std::collections::HashSet<i32> =
            existing.iter().map(|profile| profile.profile_index).collect();
        let Some(next) = (1..=MAX_PROFILES).find(|index| !occupied.contains(index)) else {
            return Ok(ProfileCreateResponse {
                result: ProfileCreationResult::LimitReached,
                state: self.runtime(&scope).await.snapshot().into(),
            });
        };
        // `createProfile`/`updateProfile` send the name as typed (`ProfileRepository.kt:255-345`).
        let name = draft.name.clone();
        let color = normalized_color(&draft.avatar_color_hex);
        let avatar_url = normalized_avatar_url(draft.avatar_url.as_deref());
        let avatar_id = if avatar_url.is_some() {
            None
        } else {
            draft.avatar_id
        };
        let payloads: Vec<ProfilePushPayload> = existing
            .iter()
            .map(ProfilePushPayload::from)
            .chain(std::iter::once(ProfilePushPayload {
                profile_index: next,
                name,
                avatar_color_hex: color,
                uses_primary_addons: draft.uses_primary_addons,
                uses_primary_plugins: false,
                avatar_id,
                avatar_url,
                profile_background_id: None,
                profile_background_url: None,
            }))
            .collect();
        match self.push_profiles(&scope, payloads).await {
            Ok(state) => Ok(ProfileCreateResponse {
                result: ProfileCreationResult::Created,
                state: Some(state),
            }),
            Err(AuthError::Expired) => Ok(ProfileCreateResponse {
                result: ProfileCreationResult::SignInRequired,
                state: None,
            }),
            Err(_) => Ok(ProfileCreateResponse {
                result: ProfileCreationResult::Failed,
                state: self.runtime(&scope).await.snapshot().into(),
            }),
        }
    }

    /// `updateProfile` (and legacy create wrapper): the whole list is pushed with the draft applied.
    pub async fn save_profile(&self, draft: ProfileDraft) -> Result<ProfileState, AuthError> {
        if draft.profile_index.is_none() {
            let response = self.create_profile_result(draft).await?;
            return match response.state {
                Some(state) => Ok(state),
                None => self.profile_state().await,
            };
        }
        let _guard = profile_creation_mutex().lock().await;
        let scope = self.profile_scope().await?;
        // The whole list goes back, so it is read first: another device may have changed the others.
        // Upstream sends the one it read when it started (`ProfileRepository.kt:303-341`).
        let existing = self
            .pull_profiles_outcome(&scope)
            .await?
            .ok_or(AuthError::Transport)?;
        if !existing
            .iter()
            .any(|profile| Some(profile.profile_index) == draft.profile_index)
        {
            return Err(AuthError::Rejected(404));
        }
        // `createProfile`/`updateProfile` send the name as typed (`ProfileRepository.kt:255-345`).
        let name = draft.name.clone();
        let color = normalized_color(&draft.avatar_color_hex);
        let avatar_url = normalized_avatar_url(draft.avatar_url.as_deref());
        let avatar_id = if avatar_url.is_some() {
            None
        } else {
            draft.avatar_id
        };
        let index = draft.profile_index.expect("update has index");
        let payloads: Vec<ProfilePushPayload> = existing
            .iter()
            .map(|profile| {
                if profile.profile_index != index {
                    return ProfilePushPayload::from(profile);
                }
                ProfilePushPayload {
                    profile_index: index,
                    name: name.clone(),
                    avatar_color_hex: color.clone(),
                    uses_primary_addons: draft.uses_primary_addons,
                    // The editor does not ask for it. Upstream leaves it out, and so takes the
                    // plugins of the primary profile away from every profile that is renamed.
                    uses_primary_plugins: profile.uses_primary_plugins,
                    avatar_id: avatar_id.clone(),
                    avatar_url: avatar_url.clone(),
                    profile_background_id: draft.profile_background_id.clone(),
                    profile_background_url: draft.profile_background_url.clone(),
                }
            })
            .collect();
        self.push_profiles(&scope, payloads).await
    }

    /// `deleteProfile`. The primary profile cannot be deleted. Its local rows go too, since the
    /// next profile created with the same index must not inherit them.
    pub async fn delete_profile(&self, index: i32) -> Result<ProfileState, AuthError> {
        if index <= 1 {
            return Err(AuthError::Rejected(400));
        }
        let scope = self.profile_scope().await?;
        if self.remote(&scope).await {
            let origin = installation_id(&scope.database).map_err(|_| AuthError::Storage)?;
            self.rpc(
                "sync_delete_profile_data",
                json!({ "p_profile_id": index, "p_origin_client_id": origin }),
            )
            .await?;
        }
        scope
            .database
            .delete_profile_data(index)
            .map_err(|_| AuthError::Storage)?;
        let _ = scope.database.remove_setting(&pin_key(index));
        if self.remote(&scope).await {
            return self.pull_profiles().await;
        }
        let mut runtime = self.runtime(&scope).await;
        let remaining: Vec<NuvioProfile> = runtime
            .state
            .profiles
            .iter()
            .filter(|profile| profile.profile_index != index)
            .cloned()
            .collect();
        if runtime
            .state
            .active_profile
            .as_ref()
            .is_some_and(|active| active.profile_index == index)
        {
            runtime.state.active_profile = remaining.first().cloned();
        }
        runtime.state.profiles = remaining;
        if let Some(active) = &runtime.state.active_profile {
            runtime.active = active.profile_index;
        }
        runtime.persist(&scope.database, &scope.user)?;
        Ok(runtime.snapshot())
    }

    /// `verifyPin`: online first, then the PIN cached by the last online unlock.
    pub async fn verify_pin(&self, index: i32, pin: &str) -> Result<PinVerifyResult, AuthError> {
        let scope = self.profile_scope().await?;
        if self.remote(&scope).await {
            let result = self
                .rpc(
                    "verify_profile_pin",
                    json!({ "p_profile_id": index, "p_pin": pin }),
                )
                .await
                .and_then(single::<PinVerifyResult>);
            match result {
                Ok(result) => {
                    if result.unlocked {
                        self.pull_profiles().await?;
                        self.runtime(&scope)
                            .await
                            .remember_pin(&scope.database, index, pin);
                    }
                    return Ok(result);
                }
                Err(AuthError::Expired) => return Err(AuthError::Expired),
                Err(_) => {}
            }
        }
        Ok(self
            .runtime(&scope)
            .await
            .verify_locally(&scope.database, index, pin))
    }

    /// `setProfilePin`. Guests have no backend to hold the PIN.
    pub async fn set_pin(
        &self,
        index: i32,
        pin: &str,
        current: Option<&str>,
    ) -> Result<PinVerifyResult, AuthError> {
        let scope = self.profile_scope().await?;
        if !self.remote(&scope).await {
            return Ok(PinVerifyResult::failed(PIN_SET_FAILED));
        }
        let mut params = json!({ "p_profile_id": index, "p_pin": pin });
        if let Some(current) = current {
            params["p_current_pin"] = json!(current);
        }
        match self.rpc("set_profile_pin", params).await {
            Ok(_) => {
                self.pull_profiles().await?;
                self.runtime(&scope)
                    .await
                    .remember_pin(&scope.database, index, pin);
                Ok(PinVerifyResult::unlocked())
            }
            Err(AuthError::Expired) => Err(AuthError::Expired),
            Err(_) => Ok(PinVerifyResult::failed(PIN_SET_FAILED)),
        }
    }

    /// `clearPin`.
    pub async fn clear_pin(&self, index: i32, current: Option<&str>) -> Result<PinVerifyResult, AuthError> {
        let scope = self.profile_scope().await?;
        if !self.remote(&scope).await {
            return Ok(PinVerifyResult::failed(PIN_CLEAR_FAILED));
        }
        let mut params = json!({ "p_profile_id": index });
        if let Some(current) = current {
            params["p_current_pin"] = json!(current);
        }
        match self.rpc("clear_profile_pin", params).await {
            Ok(_) => {
                self.pull_profiles().await?;
                let _ = scope.database.remove_setting(&pin_key(index));
                Ok(PinVerifyResult::unlocked())
            }
            Err(AuthError::Expired) => Err(AuthError::Expired),
            Err(_) => Ok(PinVerifyResult::failed(PIN_CLEAR_FAILED)),
        }
    }

    /// `clearPinWithPassword` ("Forgot PIN?").
    pub async fn clear_pin_with_password(
        &self,
        index: i32,
        password: &str,
    ) -> Result<ProfileState, AuthError> {
        let scope = self.profile_scope().await?;
        if self.remote(&scope).await {
            self.rpc(
                "clear_profile_pin_with_account_password",
                json!({ "p_account_password": password, "p_profile_id": index }),
            )
            .await?;
            let state = self.pull_profiles().await?;
            let _ = scope.database.remove_setting(&pin_key(index));
            return Ok(state);
        }
        self.profile_state().await
    }

    /// `pullProfileLocks`.
    pub async fn pull_profile_locks(&self) -> Vec<ProfileLockState> {
        self.rpc("sync_pull_profile_locks", json!({}))
            .await
            .ok()
            .and_then(|value| serde_json::from_value(value).ok())
            .unwrap_or_default()
    }

    fn avatar(&self, item: &AvatarCatalogItem) -> Avatar {
        let path = item.storage_path.trim();
        Avatar {
            id: item.id.clone(),
            display_name: item.display_name.clone(),
            category: item.category.clone(),
            bg_color: item.bg_color.clone(),
            image_url: (!path.is_empty()).then(|| {
                if path.starts_with("https://") || path.starts_with("http://") {
                    path.to_owned()
                } else {
                    format!("{}/storage/v1/object/public/avatars/{path}", self.base)
                }
            }),
        }
    }

    /// Standard avatar catalog entries (`get_avatar_catalog`), cached and refreshed every 15 min.
    pub async fn avatar_catalog_items(&self, force: bool) -> Result<Vec<AvatarCatalogItem>, AuthError> {
        let scope = self.profile_scope().await?;
        let due = {
            let mut runtime = self.runtime(&scope).await;
            if !runtime.avatars_hydrated {
                runtime.avatars_hydrated = true;
                if let Some(stored) = scope
                    .database
                    .get_setting(AVATARS_KEY)
                    .ok()
                    .flatten()
                    .and_then(|json| serde_json::from_str::<StoredAvatarCatalogPayload>(&json).ok())
                {
                    runtime.avatars = stored.items;
                }
            }
            force
                || runtime.avatars.is_empty()
                || runtime
                    .avatars_refreshed
                    .is_none_or(|last| last.elapsed() >= AVATAR_REFRESH)
        };
        if due && let Ok(items) = self.fetch_avatar_catalog().await {
            let mut runtime = self.runtime(&scope).await;
            runtime.avatars = items;
            runtime.avatars_refreshed = Some(Instant::now());
            if let Ok(json) = serde_json::to_string(&StoredAvatarCatalogPayload {
                items: runtime.avatars.clone(),
            }) {
                let _ = scope.database.set_setting(AVATARS_KEY, &json);
            }
        }
        let runtime = self.runtime(&scope).await;
        Ok(runtime.avatars.clone())
    }

    /// Cached standard avatar catalog entries without fetching (`AvatarRepository.avatars.value`).
    pub async fn cached_avatar_catalog_items(&self) -> Vec<AvatarCatalogItem> {
        let Ok(scope) = self.profile_scope().await else {
            return Vec::new();
        };
        let mut runtime = self.runtime(&scope).await;
        if !runtime.avatars_hydrated {
            runtime.avatars_hydrated = true;
            if let Some(stored) = scope
                .database
                .get_setting(AVATARS_KEY)
                .ok()
                .flatten()
                .and_then(|json| serde_json::from_str::<StoredAvatarCatalogPayload>(&json).ok())
            {
                runtime.avatars = stored.items;
            }
        }
        runtime.avatars.clone()
    }

    /// `AvatarRepository.fetchAvatars` / `refreshAvatars`: the cached catalog first, refreshed
    /// from `get_avatar_catalog` every 15 minutes. Supporter avatars are not ported here.
    pub async fn avatars(&self, force: bool) -> Result<Vec<Avatar>, AuthError> {
        let items = self.avatar_catalog_items(force).await?;
        Ok(items.iter().map(|item| self.avatar(item)).collect())
    }

    async fn fetch_avatar_catalog(&self) -> Result<Vec<AvatarCatalogItem>, AuthError> {
        let token = {
            let state = self.state.lock().await;
            state
                .current
                .as_ref()
                .map(|(_, token)| token.clone())
                .unwrap_or_else(|| self.api_key.clone())
        };
        let empty = json!({});
        let response = self
            .client
            .send_authenticated(
                reqwest::Method::POST,
                &self.base,
                "/rest/v1/rpc/get_avatar_catalog",
                &self.api_key,
                &token,
                Some(&empty),
            )
            .await?;
        if !response.status().is_success() {
            return Err(AuthError::Rejected(response.status().as_u16()));
        }
        let mut items: Vec<AvatarCatalogItem> =
            response.json().await.map_err(|_| AuthError::InvalidResponse)?;
        items.retain(|item| item.is_active);
        items.sort_by(|a, b| a.category.cmp(&b.category).then(a.sort_order.cmp(&b.sort_order)));
        Ok(items)
    }
}
