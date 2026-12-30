//! Shell side of Debrid: the profile's settings through `DebridSettingsRepository`, the device
//! sign-in of `DebridDeviceAuthDialog` (pending session kept per provider, polling until the
//! provider answers), stream resolution and the cloud library commands.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use nuvio_core::streams::StreamItem;
use nuvio_engines::cloud_library::{
    CloudLibraryFile, CloudLibraryItem, CloudLibraryPlaybackResult, CloudLibraryUiState,
};
use nuvio_engines::debrid::direct_resolver::{DirectDebridPlayableResult, DirectDebridPlaybackResolver};
use nuvio_engines::debrid::provider_apis::{
    DebridDeviceAuthorization, DebridDeviceAuthorizationTokenResult, DebridProviderApis,
};
use nuvio_engines::debrid::settings::formatter_defaults;
use nuvio_engines::debrid::{
    DebridAuthMethod, DebridSettings, DebridSettingsRepository, DebridSettingsStore, DebridStreamPreferences,
    provider_by_id, visible_providers,
};
use nuvio_net::{HttpClient, NetConfig};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};

use crate::api::{ApiState, Change};
use crate::auth::{ActiveApi, Shell};
use crate::cloud::CloudSync;

pub const EVENT_DEBRID_CHANGED: &str = "debrid-changed";
/// `DEVICE_AUTH_MAX_POLL_DURATION`.
const DEVICE_AUTH_MAX_POLL_DURATION: Duration = Duration::from_secs(15 * 60);
/// `startDeviceAuthorization("Nuvio")`.
const DEVICE_AUTH_APP_NAME: &str = "Nuvio";

// `nuvio_core::ui_text` markers of the `settings_debrid_device_auth_*` resources; the Debrid
// page shows them in the UI language.
const DEVICE_AUTH_WAITING: &str = "\u{2}settings_debrid_device_auth_waiting\u{3}";
const DEVICE_AUTH_FAILED: &str = "\u{2}settings_debrid_device_auth_failed\u{3}";
const DEVICE_AUTH_MISSING_CONFIGURATION: &str = "\u{2}settings_debrid_device_auth_missing_configuration\u{3}";
const DEVICE_AUTH_EXPIRED: &str = "\u{2}settings_debrid_device_auth_expired\u{3}";

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What `DebridDeviceAuthDialog` shows while a provider is not connected.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DebridDeviceAuthUiState {
    pub provider_id: String,
    pub is_starting: bool,
    pub is_polling: bool,
    pub user_code: Option<String>,
    pub verification_url: Option<String>,
    pub friendly_verification_url: Option<String>,
    pub status_message: Option<String>,
    /// The message is one of the failure texts (shown in the error colour).
    pub status_is_error: bool,
    /// The provider answered with a token; the dialog closes.
    pub connected: bool,
}

impl DebridDeviceAuthUiState {
    fn starting(provider_id: &str) -> Self {
        Self {
            provider_id: provider_id.into(),
            is_starting: true,
            is_polling: false,
            user_code: None,
            verification_url: None,
            friendly_verification_url: None,
            status_message: None,
            status_is_error: false,
            connected: false,
        }
    }

    fn with_session(mut self, session: Option<&DebridDeviceAuthorization>) -> Self {
        self.user_code = session.map(|session| session.user_code.clone());
        self.verification_url = session.map(|session| session.verification_url.clone());
        self.friendly_verification_url = session.map(|session| session.friendly_verification_url.clone());
        self
    }

    fn with_status(mut self, message: &str) -> Self {
        self.status_is_error = [
            DEVICE_AUTH_FAILED,
            DEVICE_AUTH_EXPIRED,
            DEVICE_AUTH_MISSING_CONFIGURATION,
        ]
        .contains(&message);
        self.status_message = Some(message.to_string());
        self
    }
}

/// `toDeviceAuthStatusMessage`.
fn device_auth_status_message(value: Option<&str>) -> String {
    let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) else {
        return DEVICE_AUTH_FAILED.into();
    };
    let lower = value.to_lowercase();
    if value.chars().count() > 180
        || lower.contains("exception in http request")
        || lower.contains("nsurlerrordomain")
        || lower.contains("userinfo=")
    {
        DEVICE_AUTH_FAILED.into()
    } else {
        value.to_string()
    }
}

pub struct DebridShell {
    /// Bumped when the dialog closes or restarts; a poll loop of an older generation stops.
    auth_generation: AtomicU64,
    device_auth: Mutex<Option<DebridDeviceAuthUiState>>,
    apis: Mutex<Option<Arc<DebridProviderApis>>>,
    /// `DirectDebridPlaybackResolver` (one per process, like the upstream object).
    resolver: Mutex<Option<Arc<DirectDebridPlaybackResolver>>>,
}

impl Default for DebridShell {
    fn default() -> Self {
        Self {
            auth_generation: AtomicU64::new(0),
            device_auth: Mutex::new(None),
            apis: Mutex::new(None),
            resolver: Mutex::new(None),
        }
    }
}

/// `desktopHttpClient` (60 s connect/read, redirects followed).
fn debrid_http() -> HttpClient {
    HttpClient::with_read_timeout(
        NetConfig::default(),
        Duration::from_secs(60),
        Duration::from_secs(60),
    )
    .expect("debrid HTTP client")
}

impl DebridShell {
    pub(crate) fn apis(&self) -> Arc<DebridProviderApis> {
        lock(&self.apis)
            .get_or_insert_with(|| Arc::new(DebridProviderApis::new(debrid_http(), Default::default())))
            .clone()
    }

    pub(crate) fn resolver(&self) -> Arc<DirectDebridPlaybackResolver> {
        let apis = self.apis();
        lock(&self.resolver)
            .get_or_insert_with(|| Arc::new(DirectDebridPlaybackResolver::new(apis)))
            .clone()
    }

    /// Settings or accounts changed: resolved links are dropped.
    fn clear_cache(&self) {
        if let Some(resolver) = lock(&self.resolver).as_ref() {
            resolver.clear();
        }
    }

    fn emit_changed(app: &AppHandle, view: &DebridSettingsView, auth: Option<&DebridDeviceAuthUiState>) {
        #[derive(Clone, Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Payload<'a> {
            settings: &'a DebridSettingsView,
            device_auth: Option<&'a DebridDeviceAuthUiState>,
        }
        let _ = app.emit(
            EVENT_DEBRID_CHANGED,
            Payload {
                settings: view,
                device_auth: auth,
            },
        );
    }

    fn publish_auth(&self, app: &AppHandle, api: &ApiState, state: Option<DebridDeviceAuthUiState>) {
        *lock(&self.device_auth) = state.clone();
        let view = DebridSettingsView::from(&load_settings(api));
        Self::emit_changed(app, &view, state.as_ref());
    }
}

/// `DebridSettingsStorage` over the active profile's settings.
struct ProfileStore<'a>(&'a ApiState);

impl DebridSettingsStore for ProfileStore<'_> {
    fn get(&self, key: &str) -> Option<String> {
        self.0.get_setting(key).ok().flatten()
    }

    fn set(&self, key: &str, value: &str) {
        if let Err(error) = self.0.set_setting(key, value) {
            log::warn!("debrid setting {key} not saved: {error}");
        }
    }

    fn remove(&self, key: &str) {
        if let Err(error) = self.0.remove_setting(key) {
            log::warn!("debrid setting {key} not removed: {error}");
        }
    }
}

/// `DebridSettingsRepository.snapshot()` for the active profile.
pub fn load_settings(api: &ApiState) -> DebridSettings {
    DebridSettingsRepository::load(&ProfileStore(api)).into_settings()
}

/// A visible provider as the settings screen shows it; the key itself stays in the backend.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DebridProviderStatus {
    pub id: String,
    pub display_name: String,
    pub short_name: String,
    pub auth_method: DebridAuthMethod,
    pub connected: bool,
    /// `maskDebridApiKey` for API-key providers (`None` = "Not set").
    pub masked_key: Option<String>,
    /// JVM `String.hashCode` of the key, used by the cloud library to detect account switches.
    pub api_key_hash: Option<i32>,
}

fn java_string_hash(value: &str) -> i32 {
    value.encode_utf16().fold(0i32, |hash, unit| {
        hash.wrapping_mul(31).wrapping_add(i32::from(unit))
    })
}

/// `DebridSettings` without the provider keys.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DebridSettingsView {
    pub enabled: bool,
    pub cloud_library_enabled: bool,
    pub can_resolve_playable_links: bool,
    pub can_use_cloud_library: bool,
    pub has_resolver_provider: bool,
    pub has_cloud_library_provider: bool,
    pub active_resolver_provider_id: Option<String>,
    pub resolver_provider_ids: Vec<String>,
    pub instant_playback_preparation_limit: i32,
    /// `DebridStreamPreferences` with every field.
    pub stream_preferences: serde_json::Value,
    pub stream_name_template: String,
    pub stream_description_template: String,
    pub format_server_results: bool,
    pub providers: Vec<DebridProviderStatus>,
}

/// `maskDebridApiKey`.
fn mask_api_key(key: &str) -> Option<String> {
    let trimmed = key.trim();
    if trimmed.is_empty() {
        return None;
    }
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.len() <= 4 {
        return Some("****".into());
    }
    Some(format!(
        "******{}",
        chars[chars.len() - 4..].iter().collect::<String>()
    ))
}

impl From<&DebridSettings> for DebridSettingsView {
    fn from(settings: &DebridSettings) -> Self {
        Self {
            enabled: settings.enabled,
            cloud_library_enabled: settings.cloud_library_enabled,
            can_resolve_playable_links: settings.can_resolve_playable_links(),
            can_use_cloud_library: settings.can_use_cloud_library(),
            has_resolver_provider: settings.has_resolver_provider(),
            has_cloud_library_provider: settings.has_cloud_library_provider(),
            active_resolver_provider_id: settings.active_resolver_provider_id().map(str::to_string),
            resolver_provider_ids: settings
                .resolver_services()
                .iter()
                .map(|credential| credential.provider.id.to_string())
                .collect(),
            instant_playback_preparation_limit: settings.instant_playback_preparation_limit,
            stream_preferences: settings.stream_preferences.to_full_json(),
            stream_name_template: settings.stream_name_template.clone(),
            stream_description_template: settings.stream_description_template.clone(),
            format_server_results: settings.format_server_results,
            providers: visible_providers()
                .into_iter()
                .map(|provider| {
                    let key = settings.api_key_for(provider.id);
                    DebridProviderStatus {
                        id: provider.id.to_string(),
                        display_name: provider.display_name.to_string(),
                        short_name: provider.short_name.to_string(),
                        auth_method: provider.auth_method,
                        connected: !key.trim().is_empty(),
                        masked_key: if provider.auth_method == DebridAuthMethod::ApiKey {
                            mask_api_key(&key)
                        } else {
                            None
                        },
                        api_key_hash: if key.trim().is_empty() {
                            None
                        } else {
                            Some(java_string_hash(key.trim()))
                        },
                    }
                })
                .collect(),
        }
    }
}

/// One `DebridSettingsRepository` setter.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum DebridSettingsChange {
    #[serde(rename_all = "camelCase")]
    Enabled {
        value: bool,
    },
    #[serde(rename_all = "camelCase")]
    CloudLibraryEnabled {
        value: bool,
    },
    #[serde(rename_all = "camelCase")]
    PreferredResolverProviderId {
        value: String,
    },
    #[serde(rename_all = "camelCase")]
    InstantPlaybackPreparationLimit {
        value: i32,
    },
    #[serde(rename_all = "camelCase")]
    StreamPreferences {
        value: Box<DebridStreamPreferences>,
    },
    #[serde(rename_all = "camelCase")]
    StreamNameTemplate {
        value: String,
    },
    #[serde(rename_all = "camelCase")]
    StreamDescriptionTemplate {
        value: String,
    },
    ResetStreamTemplates,
    /// The detailed preset for both templates.
    DetailedStreamTemplates,
    #[serde(rename_all = "camelCase")]
    FormatServerResults {
        value: bool,
    },
}

/// Runs a repository change for the active profile; when it changed anything the profile
/// settings (and, for keys, the provider credentials) are pushed and the UI is told.
fn apply_change(
    app: &AppHandle,
    api: &ApiState,
    debrid: &DebridShell,
    credentials: bool,
    change: impl FnOnce(&mut DebridSettingsRepository<'_>) -> bool,
) -> DebridSettingsView {
    let store = ProfileStore(api);
    let mut repository = DebridSettingsRepository::load(&store);
    let changed = change(&mut repository);
    let view = DebridSettingsView::from(repository.settings());
    if changed {
        let cloud = app.state::<CloudSync>();
        cloud.changed(app, Change::ProfileSettings);
        if credentials {
            cloud.changed(app, Change::ProviderCredentials);
        }
        debrid.clear_cache();
        let auth = lock(&debrid.device_auth).clone();
        DebridShell::emit_changed(app, &view, auth.as_ref());
    }
    view
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DebridFullState {
    pub settings: DebridSettingsView,
    pub device_auth: Option<DebridDeviceAuthUiState>,
}

#[tauri::command]
pub async fn debrid_settings_update(
    app: AppHandle,
    api: ActiveApi,
    debrid: tauri::State<'_, DebridShell>,
    change: DebridSettingsChange,
) -> Result<DebridSettingsView, String> {
    Ok(apply_change(
        &app,
        &api,
        &debrid,
        false,
        |repository| match change {
            DebridSettingsChange::Enabled { value } => repository.set_enabled(value),
            DebridSettingsChange::CloudLibraryEnabled { value } => {
                repository.set_cloud_library_enabled(value)
            }
            DebridSettingsChange::PreferredResolverProviderId { value } => {
                repository.set_preferred_resolver_provider_id(&value)
            }
            DebridSettingsChange::InstantPlaybackPreparationLimit { value } => {
                repository.set_instant_playback_preparation_limit(value)
            }
            DebridSettingsChange::StreamPreferences { value } => repository.set_stream_preferences(&value),
            DebridSettingsChange::StreamNameTemplate { value } => repository.set_stream_name_template(&value),
            DebridSettingsChange::StreamDescriptionTemplate { value } => {
                repository.set_stream_description_template(&value)
            }
            DebridSettingsChange::ResetStreamTemplates => {
                repository.reset_stream_templates();
                true
            }
            DebridSettingsChange::DetailedStreamTemplates => {
                repository.set_stream_templates(
                    formatter_defaults::DETAILED_NAME_TEMPLATE,
                    formatter_defaults::DETAILED_DESCRIPTION_TEMPLATE,
                );
                true
            }
            DebridSettingsChange::FormatServerResults { value } => {
                repository.set_format_server_results(value)
            }
        },
    ))
}

#[tauri::command]
pub async fn debrid_settings_get(
    api: ActiveApi,
    debrid: tauri::State<'_, DebridShell>,
) -> Result<DebridFullState, String> {
    let settings = load_settings(&api);
    Ok(DebridFullState {
        settings: DebridSettingsView::from(&settings),
        device_auth: lock(&debrid.device_auth).clone(),
    })
}

/// `loadPendingDeviceAuthorization`: the saved session when it is this provider's.
fn load_pending(api: &ApiState, provider_id: &str) -> Option<DebridDeviceAuthorization> {
    let store = ProfileStore(api);
    let repository = DebridSettingsRepository::load(&store);
    repository
        .pending_device_authorization(provider_id)
        .map(|payload| payload.trim().to_string())
        .filter(|payload| !payload.is_empty())
        .and_then(|payload| serde_json::from_str::<DebridDeviceAuthorization>(&payload).ok())
        .filter(|session| session.provider_id == provider_id)
}

fn with_repository(api: &ApiState, action: impl FnOnce(&DebridSettingsRepository<'_>)) {
    let store = ProfileStore(api);
    action(&DebridSettingsRepository::load(&store));
}

/// Opens (or, with `restart`, retries) `DebridDeviceAuthDialog` for a provider that is not
/// connected: a saved pending session is resumed on the first open, otherwise a new one starts.
#[tauri::command]
pub async fn debrid_device_auth_open(
    app: AppHandle,
    api: ActiveApi,
    debrid: tauri::State<'_, DebridShell>,
    provider_id: String,
    restart: bool,
) -> Result<Option<DebridDeviceAuthUiState>, String> {
    let Some(provider) = provider_by_id(&provider_id) else {
        return Err(format!("Unsupported provider: {provider_id}"));
    };
    let provider_id = provider.id.to_string();
    let generation = debrid.auth_generation.fetch_add(1, Ordering::SeqCst) + 1;
    if !load_settings(&api).api_key_for(&provider_id).trim().is_empty() {
        debrid.publish_auth(&app, &api, None);
        return Ok(None);
    }
    if restart {
        with_repository(&api, |repository| {
            repository.clear_pending_device_authorization(&provider_id)
        });
    }
    debrid.publish_auth(&app, &api, Some(DebridDeviceAuthUiState::starting(&provider_id)));

    let session = match (!restart).then(|| load_pending(&api, &provider_id)).flatten() {
        Some(pending) => Some(pending),
        None => {
            let started = debrid
                .apis()
                .start_device_authorization(&provider_id, DEVICE_AUTH_APP_NAME)
                .await;
            if debrid.auth_generation.load(Ordering::SeqCst) != generation {
                return Ok(lock(&debrid.device_auth).clone());
            }
            let (session, error) = match started {
                Ok(session) => (session, None),
                Err(error) => (None, Some(error.to_string())),
            };
            if let Some(session) = &session
                && let Ok(payload) = serde_json::to_string(session)
            {
                with_repository(&api, |repository| {
                    repository.save_pending_device_authorization(&session.provider_id, &payload)
                });
            }
            if session.is_none() {
                let message = if error.is_some_and(|error| error.contains("PREMIUMIZE_CLIENT_ID")) {
                    DEVICE_AUTH_MISSING_CONFIGURATION
                } else {
                    DEVICE_AUTH_FAILED
                };
                let state = DebridDeviceAuthUiState {
                    is_starting: false,
                    ..DebridDeviceAuthUiState::starting(&provider_id)
                }
                .with_status(message);
                debrid.publish_auth(&app, &api, Some(state.clone()));
                return Ok(Some(state));
            }
            session
        }
    };
    let session = session.expect("session");
    let waiting = DebridDeviceAuthUiState {
        is_starting: false,
        ..DebridDeviceAuthUiState::starting(&provider_id)
    }
    .with_session(Some(&session))
    .with_status(DEVICE_AUTH_WAITING);
    debrid.publish_auth(&app, &api, Some(waiting.clone()));
    spawn_device_auth_poll(app.clone(), generation, session);
    Ok(Some(waiting))
}

/// The redeem loop of `DebridDeviceAuthDialog`.
fn spawn_device_auth_poll(app: AppHandle, generation: u64, session: DebridDeviceAuthorization) {
    tauri::async_runtime::spawn(async move {
        let deadline = Instant::now() + DEVICE_AUTH_MAX_POLL_DURATION;
        let interval = Duration::from_secs(session.interval_seconds.max(1) as u64);
        let provider_id = session.provider_id.clone();
        let current =
            |app: &AppHandle| app.state::<DebridShell>().auth_generation.load(Ordering::SeqCst) == generation;
        let base = DebridDeviceAuthUiState {
            is_starting: false,
            ..DebridDeviceAuthUiState::starting(&provider_id)
        }
        .with_session(Some(&session));
        loop {
            tokio::time::sleep(interval).await;
            if !current(&app) {
                return;
            }
            let Some(api) = app.state::<Shell>().active() else {
                return;
            };
            let debrid = app.state::<DebridShell>();
            let polling = lock(&debrid.device_auth).clone().map(|mut state| {
                state.is_polling = true;
                state
            });
            debrid.publish_auth(&app, &api, polling);
            let result = match debrid
                .apis()
                .redeem_device_authorization(&provider_id, &session.device_code)
                .await
            {
                Ok(result) => result,
                // A throwing redeem is usually lost connectivity: keep polling until the deadline.
                Err(_) if Instant::now() >= deadline => DebridDeviceAuthorizationTokenResult::Failed(None),
                Err(_) => DebridDeviceAuthorizationTokenResult::Pending,
            };
            if !current(&app) {
                return;
            }
            match result {
                DebridDeviceAuthorizationTokenResult::Authorized(token) => {
                    with_repository(&api, |repository| {
                        repository.clear_pending_device_authorization(&provider_id)
                    });
                    *lock(&debrid.device_auth) = Some(DebridDeviceAuthUiState {
                        connected: true,
                        ..base.clone()
                    });
                    apply_change(&app, &api, &debrid, true, |repository| {
                        repository.set_provider_api_key(&provider_id, &token)
                    });
                    return;
                }
                DebridDeviceAuthorizationTokenResult::Pending => {
                    debrid.publish_auth(&app, &api, Some(base.clone().with_status(DEVICE_AUTH_WAITING)));
                }
                DebridDeviceAuthorizationTokenResult::Expired => {
                    with_repository(&api, |repository| {
                        repository.clear_pending_device_authorization(&provider_id)
                    });
                    debrid.publish_auth(&app, &api, Some(base.clone().with_status(DEVICE_AUTH_EXPIRED)));
                    return;
                }
                DebridDeviceAuthorizationTokenResult::Failed(message) => {
                    with_repository(&api, |repository| {
                        repository.clear_pending_device_authorization(&provider_id)
                    });
                    let text = device_auth_status_message(message.as_deref());
                    debrid.publish_auth(&app, &api, Some(base.clone().with_status(&text)));
                    return;
                }
                DebridDeviceAuthorizationTokenResult::Unsupported => {
                    with_repository(&api, |repository| {
                        repository.clear_pending_device_authorization(&provider_id)
                    });
                    debrid.publish_auth(&app, &api, Some(base.clone().with_status(DEVICE_AUTH_FAILED)));
                    return;
                }
            }
        }
    });
}

/// Dismissing `DebridDeviceAuthDialog` stops polling; the pending session stays saved.
#[tauri::command]
pub fn debrid_device_auth_close(
    app: AppHandle,
    shell: tauri::State<'_, Shell>,
    debrid: tauri::State<'_, DebridShell>,
) -> Result<(), String> {
    debrid.auth_generation.fetch_add(1, Ordering::SeqCst);
    if let Some(api) = shell.active() {
        debrid.publish_auth(&app, &api, None);
    }
    Ok(())
}

/// The dialog's Disconnect: the pending session and the provider key are cleared.
#[tauri::command]
pub fn debrid_disconnect(
    app: AppHandle,
    api: ActiveApi,
    debrid: tauri::State<'_, DebridShell>,
    provider_id: String,
) -> Result<DebridSettingsView, String> {
    debrid.auth_generation.fetch_add(1, Ordering::SeqCst);
    *lock(&debrid.device_auth) = None;
    with_repository(&api, |repository| {
        repository.clear_pending_device_authorization(&provider_id)
    });
    Ok(apply_change(&app, &api, &debrid, true, |repository| {
        repository.set_provider_api_key(&provider_id, "")
    }))
}

/// `DebridApiKeyDialog`: validates an API-key provider credential, then stores/clears it.
#[tauri::command]
pub async fn debrid_set_api_key(
    app: AppHandle,
    api: ActiveApi,
    debrid: tauri::State<'_, DebridShell>,
    provider_id: String,
    api_key: String,
) -> Result<DebridSettingsView, String> {
    let Some(provider) = provider_by_id(&provider_id) else {
        return Err(format!("Unsupported provider: {provider_id}"));
    };
    if provider.auth_method != DebridAuthMethod::ApiKey {
        return Err(format!("Unsupported provider: {provider_id}"));
    }
    let provider_id = provider.id.to_string();
    let normalized = api_key.trim().to_string();
    if !normalized.is_empty() && !debrid.apis().validate_provider(&provider_id, &normalized).await {
        return Err("invalid_api_key".into());
    }
    Ok(apply_change(&app, &api, &debrid, true, |repository| {
        repository.set_provider_api_key(&provider_id, &normalized)
    }))
}

/// A stream click through `DirectDebridPlaybackResolver`: `null` when the resolver does not apply
/// (`shouldResolveToPlayableStream`), otherwise its result and `toastMessage`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DebridPlayableResponse {
    result: DirectDebridPlayableResult,
    /// A `ui_text` marker of the `toastMessage` resource.
    toast: Option<String>,
}

#[tauri::command]
pub async fn debrid_resolve_playable(
    api: ActiveApi,
    debrid: tauri::State<'_, DebridShell>,
    stream: StreamItem,
    season: Option<i32>,
    episode: Option<i32>,
    force_refresh: Option<bool>,
) -> Result<Option<DebridPlayableResponse>, String> {
    let settings = load_settings(&api);
    if !DirectDebridPlaybackResolver::should_resolve_to_playable_stream(&settings, &stream) {
        return Ok(None);
    }
    let resolver = debrid.resolver();
    let result = resolver
        .resolve_to_playable_stream(
            &settings,
            &stream,
            season,
            episode,
            force_refresh.unwrap_or(false),
        )
        .await;
    let toast = result.toast_message_key().map(nuvio_core::ui_text::marker);
    Ok(Some(DebridPlayableResponse { result, toast }))
}

/// `DirectDebridStreamPreparer.prepare` + `replacePreparedStream` over a settled search: the
/// streams with the prepared Debrid links swapped in (same order and length).
#[tauri::command]
pub async fn debrid_prepare_streams(
    api: ActiveApi,
    debrid: tauri::State<'_, DebridShell>,
    streams: Vec<StreamItem>,
    season: Option<i32>,
    episode: Option<i32>,
) -> Result<Vec<StreamItem>, String> {
    let settings = load_settings(&api);
    let resolver = debrid.resolver();
    let prepared =
        nuvio_engines::debrid::preparer::prepare(&resolver, &settings, &streams, season, episode).await;
    let mut streams = streams;
    for (original, ready) in &prepared {
        nuvio_engines::debrid::preparer::replace_prepared_stream(&mut streams, original, ready);
    }
    Ok(streams)
}

#[tauri::command]
pub async fn cloud_library_refresh(api: ActiveApi) -> Result<CloudLibraryUiState, String> {
    let settings = load_settings(&api);
    let http = debrid_http();
    Ok(nuvio_engines::cloud_library::refresh_cloud_library(&http, &settings).await)
}

#[tauri::command]
pub async fn cloud_library_resolve_playback(
    api: ActiveApi,
    item: CloudLibraryItem,
    file: CloudLibraryFile,
) -> Result<CloudLibraryPlaybackResult, String> {
    let settings = load_settings(&api);
    let http = debrid_http();
    Ok(nuvio_engines::cloud_library::resolve_cloud_library_playback(&http, &settings, &item, &file).await)
}
