//! Shell-side Media Servers state (`ServerRepository` + `ServerStorage`).
//!
//! Connections are stored per profile and credentials live in their own store keyed by
//! `credentialRef`, as `ServerStorage.desktop.kt` does. The active repository state (loaded
//! profile, generation and local sync version) is kept here; media-server cloud sync calls the
//! snapshot/apply/mark functions below.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::Arc;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use nuvio_engines::servers::provider::ServerProvider;
use nuvio_engines::servers::sync::{ServerSyncSnapshot, ServerSyncState, SyncedServer};
use nuvio_engines::servers::{
    ALL_SERVER_PROVIDERS, ServerConnection, ServerConnectionView, ServerError, ServerFailure, ServerLibrary,
    ServerProviderInfo, ServerSession, ServerSignInInput,
};
use serde::{Deserialize, Serialize};

use tauri::Emitter;

use crate::api::{ApiState, Change};
use crate::auth::ActiveApi;

/// UI toast event: the payload is a Compose string-resource key (translated by the shell UI).
pub const EVENT_SERVERS_TOAST: &str = "servers-toast";

pub(crate) fn emit_server_toast(app: &tauri::AppHandle, key: &'static str) {
    let _ = app.emit(EVENT_SERVERS_TOAST, key);
}

/// `ServerFailure.message()` / `Throwable.serverPlaybackMessage()` string-resource keys.
pub(crate) fn playback_failure_message_key(failure: ServerFailure) -> &'static str {
    match failure {
        ServerFailure::AuthRequired => "servers_failure_auth",
        ServerFailure::Unreachable => "servers_failure_unreachable",
        ServerFailure::NotFound => "servers_failure_not_found",
        ServerFailure::Incomplete => "servers_failure_incomplete",
        ServerFailure::Forbidden => "servers_error_forbidden",
        ServerFailure::Unsupported => "servers_failure_unsupported",
        ServerFailure::RemotePlaybackBlocked => "servers_failure_remote_playback",
        ServerFailure::Failed => "servers_playback_failed",
    }
}

/// `ServerRepository.call`/commands reject with the `ServerFailure` code (or `CANCELLED`), so the
/// UI can map it with `Throwable.serverFailure()` / `serverMessage()`.
pub(crate) fn server_error_code(error: &ServerError) -> String {
    if matches!(error, ServerError::Cancelled) {
        CANCELLED_CODE.to_string()
    } else {
        failure_code(error.failure()).to_string()
    }
}

const STORE_PREFIX: &str = "server_credentials.";
const STORE_INDEX: &str = "__keys";
const LEGACY_KEY: &str = "media_servers_v1";
const MAX_ACCOUNT_TOKEN_LENGTH: usize = 1024;

#[derive(Default)]
struct Runtime {
    loaded_profile: Option<i32>,
    /// `ApiState::session_id` of the session `loaded_profile` was read from.
    loaded_session: Option<u64>,
    generation: u64,
    local_version: i64,
    sync_state: ServerSyncState,
    tokens: HashMap<String, String>,
    failures: HashMap<String, ServerFailure>,
    providers: HashMap<String, Arc<dyn ServerProvider>>,
    built_ins: HashMap<(String, String), Arc<dyn ServerProvider>>,
    renewals: HashMap<String, Arc<tokio::sync::Mutex<()>>>,
}

fn runtime() -> &'static Mutex<Runtime> {
    static RUNTIME: OnceLock<Mutex<Runtime>> = OnceLock::new();
    RUNTIME.get_or_init(|| Mutex::new(Runtime::default()))
}

#[cfg(test)]
pub(crate) fn test_lock() -> &'static tokio::sync::Mutex<()> {
    static LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
}

#[cfg(test)]
pub(crate) fn reset_test_runtime() {
    *runtime().lock().unwrap_or_else(|e| e.into_inner()) = Runtime::default();
}

#[cfg(test)]
pub(crate) fn register_test_provider(provider: Arc<dyn ServerProvider>) {
    runtime()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .providers
        .insert(provider.id().to_string(), provider);
}

#[allow(dead_code)] // consumed by the matcher and catalog slices
pub(crate) fn repository_revision(api: &ApiState) -> u64 {
    ensure_loaded(api);
    runtime().lock().unwrap_or_else(|e| e.into_inner()).generation
}

/// Held from reading the list until it is written: every change writes the whole list.
fn writing() -> std::sync::MutexGuard<'static, ()> {
    static WRITING: Mutex<()> = Mutex::new(());
    WRITING.lock().unwrap_or_else(|e| e.into_inner())
}

fn update_connection(
    api: &ApiState,
    connection_id: &str,
    transform: impl FnOnce(ServerConnection) -> ServerConnection,
) -> Result<(), String> {
    let _writing = writing();
    let mut connections = load_connections(api);
    if let Some(index) = connections
        .iter()
        .position(|connection| connection.id == connection_id)
    {
        let current = connections[index].clone();
        connections[index] = transform(current);
    }
    save_connections_local(api, &connections)
}

/// `ServerRepository.setLibrarySelected`: flips one library of the stored list.
pub(crate) fn set_library_selected(
    api: &ApiState,
    connection_id: &str,
    library_id: &str,
    selected: bool,
) -> Result<(), String> {
    update_connection(api, connection_id, |mut connection| {
        for library in &mut connection.libraries {
            if library.id == library_id {
                library.selected = selected;
            }
        }
        connection
    })
}

#[allow(dead_code)]
pub(crate) fn set_catalog_metadata(api: &ApiState, connection_id: &str, enabled: bool) -> bool {
    update_connection(api, connection_id, |mut connection| {
        connection.use_catalog_metadata = enabled;
        connection
    })
    .is_ok()
}

#[allow(dead_code)]
pub(crate) fn set_import_watch_state(api: &ApiState, connection_id: &str, enabled: bool) -> bool {
    update_connection(api, connection_id, |mut connection| {
        connection.import_watch_state = enabled;
        connection
    })
    .is_ok()
}

#[allow(dead_code)]
pub(crate) fn set_enabled(api: &ApiState, connection_id: &str, enabled: bool) -> bool {
    update_connection(api, connection_id, |mut connection| {
        connection.enabled = enabled;
        connection
    })
    .is_ok()
}

fn store_key(key: &str) -> String {
    format!("{STORE_PREFIX}{key}")
}

fn read_store(api: &ApiState, key: &str) -> Option<String> {
    api.store_get(&store_key(key)).ok().flatten()
}

fn write_store(api: &ApiState, key: &str, value: Option<&str>) -> Result<(), String> {
    let index_key = store_key(STORE_INDEX);
    let mut keys: Vec<String> = api
        .store_get(&index_key)
        .ok()
        .flatten()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default();
    match value {
        Some(value) => {
            api.store_set(&store_key(key), value)
                .map_err(|error| error.to_string())?;
            if !keys.iter().any(|existing| existing == key) {
                keys.push(key.to_string());
                keys.sort();
            }
        }
        None => {
            api.store_remove(&store_key(key))
                .map_err(|error| error.to_string())?;
            keys.retain(|existing| existing != key);
        }
    }
    let encoded = serde_json::to_string(&keys).map_err(|error| error.to_string())?;
    api.store_set(&index_key, &encoded)
        .map_err(|error| error.to_string())
}

fn clear_store(api: &ApiState) -> Result<(), String> {
    let index_key = store_key(STORE_INDEX);
    let keys: Vec<String> = api
        .store_get(&index_key)
        .ok()
        .flatten()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default();
    for key in keys {
        api.store_remove(&store_key(&key))
            .map_err(|error| error.to_string())?;
    }
    api.store_remove(&index_key).map_err(|error| error.to_string())
}

fn connections_key(profile_id: i32) -> String {
    format!("profile.{profile_id}.connections")
}

fn sync_key(profile_id: i32) -> String {
    format!("profile.{profile_id}.sync")
}

fn credential_key(reference: &str) -> String {
    format!("credential.{reference}")
}

fn new_id(prefix: &str) -> String {
    let bytes = uuid::Uuid::new_v4();
    let hex = bytes.simple().to_string();
    let mut random = String::with_capacity(15);
    for (index, ch) in hex.chars().enumerate() {
        if index == 12 {
            continue;
        }
        random.push(ch);
        if random.len() == 15 {
            break;
        }
    }
    format!("{prefix}{random}")
}

pub(crate) fn installation_client_id(api: &ApiState) -> String {
    nuvio_sync::installation_id(api.database())
        .unwrap_or_else(|_| format!("nuvio-rs-{}", uuid::Uuid::new_v4()))
}

/// SyncClientIdentity.currentClientId() (the installation id shared with sync).
pub(crate) fn device_id(api: &ApiState) -> String {
    installation_client_id(api)
}

/// ServerRepository.profileDeviceId(clientId): MediaBrowser DeviceId per active profile.
pub(crate) fn media_browser_device_id(api: &ApiState) -> String {
    ensure_loaded(api);
    let profile_id = runtime()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .loaded_profile
        .unwrap_or_else(|| api.profile());
    nuvio_engines::servers::profile_scoped_device_id(&installation_client_id(api), profile_id)
}

/// `createApiHttpClient`: the client server providers use (no redirects, 15 s / 30 s).
pub(crate) fn api_http() -> nuvio_net::HttpClient {
    static CLIENT: OnceLock<nuvio_net::HttpClient> = OnceLock::new();
    CLIENT
        .get_or_init(|| nuvio_net::HttpClient::api(nuvio_net::NetConfig::default()).expect("API HTTP client"))
        .clone()
}

fn build_provider(provider_id: &str, device_id: String) -> Option<Arc<dyn ServerProvider>> {
    match provider_id {
        nuvio_engines::servers::JELLYFIN_ID => Some(Arc::new(
            nuvio_engines::servers::mediabrowser::JellyfinProvider::new(api_http(), device_id),
        )),
        nuvio_engines::servers::EMBY_ID => Some(Arc::new(
            nuvio_engines::servers::mediabrowser::EmbyProvider::new(api_http(), device_id),
        )),
        nuvio_engines::servers::PLEX_ID => Some(Arc::new(nuvio_engines::servers::plex::PlexProvider::new(
            api_http(),
            device_id,
        ))),
        nuvio_engines::servers::SILO_ID => Some(Arc::new(nuvio_engines::servers::silo::SiloProvider::new(
            api_http(),
            device_id,
        ))),
        _ => None,
    }
}

fn built_in_provider(api: &ApiState, provider_id: &str) -> Option<Arc<dyn ServerProvider>> {
    ensure_loaded(api);
    let device = match provider_id {
        nuvio_engines::servers::JELLYFIN_ID | nuvio_engines::servers::EMBY_ID => media_browser_device_id(api),
        nuvio_engines::servers::PLEX_ID | nuvio_engines::servers::SILO_ID => device_id(api),
        _ => return None,
    };
    let mut guard = runtime().lock().unwrap_or_else(|e| e.into_inner());
    let key = (provider_id.to_owned(), device);
    if let Some(provider) = guard.built_ins.get(&key) {
        return Some(provider.clone());
    }
    let provider = build_provider(provider_id, key.1.clone())?;
    guard.built_ins.insert(key, provider.clone());
    Some(provider)
}

/// `ServerProviders.forId`: test providers registered in the runtime shadow the built-ins.
pub(crate) fn provider_for_id(api: &ApiState, provider_id: &str) -> Option<Arc<dyn ServerProvider>> {
    let registered = runtime()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .providers
        .get(provider_id)
        .cloned();
    registered.or_else(|| built_in_provider(api, provider_id))
}

pub(crate) fn provider_for_connection(
    api: &ApiState,
    connection: &ServerConnection,
) -> Option<Arc<dyn ServerProvider>> {
    provider_for_id(api, &connection.provider_id)
}

#[allow(dead_code)]
pub(crate) fn source_label(api: &ApiState, connection: &ServerConnection) -> String {
    format!("{} · {}", provider_display_name(api, connection), connection.name)
}

/// The kind of server a connection is to (Plex, Jellyfin…).
pub(crate) fn provider_display_name(api: &ApiState, connection: &ServerConnection) -> String {
    provider_for_connection(api, connection)
        .map(|provider| provider.display_name().to_string())
        .unwrap_or_else(|| connection.provider_id.clone())
}

pub(crate) fn connection(api: &ApiState, connection_id: &str) -> Option<ServerConnection> {
    load_connections(api)
        .into_iter()
        .find(|connection| connection.id == connection_id)
}

#[allow(dead_code)] // consumed by the server catalog/streams UI integration slice
pub(crate) fn connection_failure(api: &ApiState, connection_id: &str) -> Option<ServerFailure> {
    let _ = api;
    runtime()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .failures
        .get(connection_id)
        .copied()
}

pub(crate) fn server_failures(api: &ApiState) -> HashMap<String, ServerFailure> {
    ensure_loaded(api);
    runtime()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .failures
        .clone()
}

pub(crate) const CANCELLED_CODE: &str = "CANCELLED";

pub(crate) fn failure_code(failure: ServerFailure) -> &'static str {
    match failure {
        ServerFailure::AuthRequired => "AUTH_REQUIRED",
        ServerFailure::Unreachable => "UNREACHABLE",
        ServerFailure::NotFound => "NOT_FOUND",
        ServerFailure::Incomplete => "INCOMPLETE",
        ServerFailure::Forbidden => "FORBIDDEN",
        ServerFailure::Unsupported => "UNSUPPORTED",
        ServerFailure::RemotePlaybackBlocked => "REMOTE_PLAYBACK_BLOCKED",
        ServerFailure::Failed => "FAILED",
    }
}

fn set_failure(api: &ApiState, connection_id: &str, failure: Option<ServerFailure>) {
    let _ = api;
    let mut guard = runtime().lock().unwrap_or_else(|e| e.into_inner());
    match failure {
        Some(failure) => {
            guard.failures.insert(connection_id.to_string(), failure);
        }
        None => {
            guard.failures.remove(connection_id);
        }
    }
}

pub(crate) fn server_session(api: &ApiState, connection_id: &str) -> Option<ServerSession> {
    let connection = connection(api, connection_id)?;
    if !connection.enabled {
        return None;
    }
    let token = read_credential(api, &connection.credential_ref)?;
    Some(ServerSession { connection, token })
}

/// `ServerRepository.call`: renews ahead/after `AUTH_REQUIRED` and tracks connection failures.
pub(crate) async fn call<T, F, Fut>(api: &ApiState, connection_id: &str, block: F) -> Result<T, ServerError>
where
    F: Fn(Arc<dyn ServerProvider>, ServerSession) -> Fut,
    Fut: Future<Output = Result<T, ServerError>>,
{
    ensure_loaded(api);
    let started_generation = runtime().lock().unwrap_or_else(|e| e.into_inner()).generation;
    let connection = connection(api, connection_id).ok_or(ServerError::Failure(ServerFailure::NotFound))?;
    if !connection.enabled {
        return Err(ServerError::Failure(ServerFailure::Unreachable));
    }
    let session =
        server_session(api, connection_id).ok_or(ServerError::Failure(ServerFailure::AuthRequired))?;
    let provider = provider_for_connection(api, &session.connection)
        .ok_or(ServerError::Failure(ServerFailure::Unsupported))?;
    let result: Result<T, ServerError> = match if provider.renewal_due(&session) {
        renewed_ahead(api, provider.clone(), session).await
    } else {
        Ok(session)
    } {
        Err(error) => Err(error),
        Ok(current) => match block(provider.clone(), current.clone()).await {
            Ok(value) => Ok(value),
            Err(error) => {
                if error.failure() != ServerFailure::AuthRequired {
                    Err(error)
                } else {
                    match renewed(api, provider.clone(), current, Some(&error)).await {
                        Ok(Some(renewed)) => block(provider, renewed).await,
                        Ok(None) => Err(error),
                        Err(renew_error) => Err(renew_error),
                    }
                }
            }
        },
    };
    let generation_changed =
        runtime().lock().unwrap_or_else(|e| e.into_inner()).generation != started_generation;
    match result {
        Ok(value) => {
            if generation_changed {
                return Err(ServerError::Cancelled);
            }
            set_failure(api, connection_id, None);
            Ok(value)
        }
        Err(error) => {
            let failure = error.failure();
            if !generation_changed
                && (failure == ServerFailure::AuthRequired || failure == ServerFailure::Unreachable)
            {
                set_failure(api, connection_id, Some(failure));
            }
            Err(error)
        }
    }
}

/// `ServerRepository.callForPlayback`: keeps using the session the player started with.
pub(crate) async fn call_for_playback<T, F, Fut>(
    api: &ApiState,
    started: &ServerSession,
    block: F,
) -> Result<T, ServerError>
where
    F: Fn(Arc<dyn ServerProvider>, ServerSession) -> Fut,
    Fut: Future<Output = Result<T, ServerError>>,
{
    let session = server_session(api, &started.connection.id).unwrap_or_else(|| started.clone());
    let provider = provider_for_connection(api, &session.connection)
        .ok_or(ServerError::Failure(ServerFailure::Unsupported))?;
    let current = if provider.renewal_due(&session) {
        renewed_ahead(api, provider.clone(), session).await?
    } else {
        session
    };
    match block(provider.clone(), current.clone()).await {
        Ok(value) => Ok(value),
        Err(error) if error.failure() == ServerFailure::AuthRequired => {
            match renewed(api, provider.clone(), current, Some(&error)).await {
                Ok(Some(renewed)) => block(provider, renewed).await,
                Ok(None) => Err(error),
                Err(renew_error) => Err(renew_error),
            }
        }
        Err(error) => Err(error),
    }
}

async fn renewed_ahead(
    api: &ApiState,
    provider: Arc<dyn ServerProvider>,
    session: ServerSession,
) -> Result<ServerSession, ServerError> {
    match renewed(api, provider, session.clone(), None).await {
        Ok(Some(renewed)) => Ok(renewed),
        Ok(None) => Ok(session),
        Err(error) if error.failure() == ServerFailure::AuthRequired => Err(error),
        Err(_) => Ok(session),
    }
}

async fn renewed(
    api: &ApiState,
    provider: Arc<dyn ServerProvider>,
    session: ServerSession,
    failure: Option<&ServerError>,
) -> Result<Option<ServerSession>, ServerError> {
    let connection_id = session.connection.id.clone();
    let mutex = {
        let mut guard = runtime().lock().unwrap_or_else(|e| e.into_inner());
        guard
            .renewals
            .entry(connection_id.clone())
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone()
    };
    let _lock = mutex.lock().await;
    let Some(latest) = server_session(api, &connection_id) else {
        return Ok(None);
    };
    if latest.token != session.token {
        return Ok(Some(latest));
    }
    let Some(profile_id) = runtime().lock().unwrap_or_else(|e| e.into_inner()).loaded_profile else {
        return Ok(None);
    };
    let Some(token) = provider.renew_token(&latest, failure).await? else {
        return Ok(None);
    };
    if !replace_token(
        api,
        profile_id,
        &latest.connection,
        &latest.token,
        &token,
        provider.as_ref(),
    ) {
        return Ok(None);
    }
    Ok(Some(ServerSession {
        connection: latest.connection,
        token,
    }))
}

fn replace_token(
    api: &ApiState,
    profile_id: i32,
    connection: &ServerConnection,
    previous: &str,
    token: &str,
    provider: &dyn ServerProvider,
) -> bool {
    {
        let guard = runtime().lock().unwrap_or_else(|e| e.into_inner());
        if guard.loaded_profile != Some(profile_id) {
            return false;
        }
    }
    let current = read_credential(api, &connection.credential_ref);
    if current.as_deref() != Some(previous) {
        return false;
    }
    if write_credential(api, &connection.credential_ref, token).is_err() {
        return false;
    }
    if provider.renewal_changes_account(previous, token) {
        {
            let mut guard = runtime().lock().unwrap_or_else(|e| e.into_inner());
            guard.sync_state.pending_push = true;
            guard.local_version += 1;
        }
        persist_sync_state(api, profile_id);
        api.notify(Change::MediaServers);
    }
    true
}

fn read_sync_state(api: &ApiState, profile_id: i32) -> ServerSyncState {
    read_store(api, &sync_key(profile_id))
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

fn persist_sync_state(api: &ApiState, profile_id: i32) {
    let state = runtime()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .sync_state
        .clone();
    if let Ok(raw) = serde_json::to_string(&state) {
        let _ = write_store(api, &sync_key(profile_id), Some(&raw));
    }
}

/// Captures the repository generation/profile before a sign-in (`connect`).
pub(crate) fn server_scope(api: &ApiState) -> (u64, i32) {
    ensure_loaded(api);
    let guard = runtime().lock().unwrap_or_else(|e| e.into_inner());
    (
        guard.generation,
        guard.loaded_profile.unwrap_or_else(|| api.profile()),
    )
}

pub(crate) fn server_scope_changed(api: &ApiState, started_generation: u64, profile_id: i32) -> bool {
    let _ = api;
    let guard = runtime().lock().unwrap_or_else(|e| e.into_inner());
    guard.generation != started_generation || guard.loaded_profile != Some(profile_id)
}

/// `ServerRepository.ensureLoaded`: load the active profile's sync state when it changed.
pub(crate) fn ensure_loaded(api: &ApiState) {
    let profile = api.profile();
    let changed = {
        let guard = runtime().lock().unwrap_or_else(|e| e.into_inner());
        guard.loaded_profile != Some(profile) || guard.loaded_session != Some(api.session_id())
    };
    if changed {
        load_profile(api, profile);
    }
}

/// `ServerRepository.load`: switch the active repository to `profile_id`.
fn load_profile(api: &ApiState, profile_id: i32) {
    {
        let mut guard = runtime().lock().unwrap_or_else(|e| e.into_inner());
        guard.generation = guard.generation.wrapping_add(1);
        guard.tokens.clear();
        guard.loaded_profile = Some(profile_id);
        guard.loaded_session = Some(api.session_id());
        guard.sync_state = read_sync_state(api, profile_id);
        guard.failures.clear();
        guard.built_ins.clear();
        guard.renewals.clear();
    }
    crate::servers_matcher::ServerMatcher::shared().clear();
}

/// `ServerRepository.clearLocalState` (`LocalAccountDataCleaner.wipe`).
pub(crate) fn clear_local_state(api: &ApiState) {
    clear_runtime();
    if let Err(error) = clear_store(api) {
        log::warn!("Unable to clear server storage: {error}");
    }
}

/// The in-memory half of `clearLocalState` (`generation++`, tokens, `loadedProfileId = null`,
/// `syncState = ServerSyncState()`), for a session whose tables are already gone.
pub(crate) fn clear_runtime() {
    {
        let mut guard = runtime().lock().unwrap_or_else(|e| e.into_inner());
        guard.generation = guard.generation.wrapping_add(1);
        guard.loaded_profile = None;
        guard.loaded_session = None;
        guard.sync_state = ServerSyncState::default();
        guard.tokens.clear();
        guard.failures.clear();
        guard.built_ins.clear();
        guard.renewals.clear();
    }
    crate::servers_matcher::ServerMatcher::shared().clear();
}

/// `ServerRepository.removeProfile`: drop that profile's connections, sync state and tokens.
pub(crate) fn remove_profile(api: &ApiState, profile_id: i32) {
    for connection in read_connections_for(api, profile_id) {
        delete_credential(api, &connection.credential_ref);
    }
    let _ = write_store(api, &connections_key(profile_id), None);
    let _ = write_store(api, &sync_key(profile_id), None);
    let reload = runtime().lock().unwrap_or_else(|e| e.into_inner()).loaded_profile == Some(profile_id);
    if reload {
        load_profile(api, profile_id);
    }
}

/// `ServerRepository.onProfileChanged`.
pub(crate) fn on_profile_changed(api: &ApiState) {
    {
        let mut guard = runtime().lock().unwrap_or_else(|e| e.into_inner());
        guard.loaded_profile = None;
    }
    ensure_loaded(api);
}

/// The active profile's server addresses, read without touching the repository runtime (the
/// image target guard asks for them, SEC-04).
pub(crate) fn configured_addresses(api: &ApiState) -> Vec<String> {
    read_connections_for(api, api.profile())
        .into_iter()
        .map(|connection| connection.address)
        .collect()
}

fn read_connections_for(api: &ApiState, profile_id: i32) -> Vec<ServerConnection> {
    read_store(api, &connections_key(profile_id))
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LegacyConnection {
    id: String,
    provider_id: String,
    name: String,
    address: String,
    remote_server_id: String,
    remote_user_id: String,
    user_name: String,
    token: String,
    #[serde(default)]
    libraries: Vec<ServerLibrary>,
    #[serde(default = "default_true")]
    enabled: bool,
    #[serde(default)]
    use_catalog_metadata: bool,
    #[serde(default)]
    import_watch_state: bool,
}

fn default_true() -> bool {
    true
}

fn migrate_legacy(api: &ApiState, profile_id: i32) -> Option<Vec<ServerConnection>> {
    let raw = api.get_setting(LEGACY_KEY).ok().flatten()?;
    let legacy: Vec<LegacyConnection> = serde_json::from_str(&raw).ok()?;
    if legacy.is_empty() {
        return None;
    }
    let connections: Vec<ServerConnection> = legacy
        .into_iter()
        .map(|legacy| {
            let credential_ref = new_id("k");
            let _ = write_store(api, &credential_key(&credential_ref), Some(&legacy.token));
            ServerConnection {
                id: legacy.id,
                provider_id: legacy.provider_id,
                name: legacy.name,
                address: legacy.address,
                remote_server_id: legacy.remote_server_id,
                remote_user_id: legacy.remote_user_id,
                user_name: legacy.user_name,
                credential_ref,
                libraries: legacy.libraries,
                enabled: legacy.enabled,
                use_catalog_metadata: legacy.use_catalog_metadata,
                import_watch_state: legacy.import_watch_state,
            }
        })
        .collect();
    if let Ok(encoded) = serde_json::to_string(&connections) {
        let _ = write_store(api, &connections_key(profile_id), Some(&encoded));
        let _ = api.remove_setting(LEGACY_KEY);
        let mut guard = runtime().lock().unwrap_or_else(|e| e.into_inner());
        guard.sync_state.pending_push = true;
        guard.local_version += 1;
        guard.generation = guard.generation.wrapping_add(1);
        drop(guard);
        persist_sync_state(api, profile_id);
    }
    Some(connections)
}

pub(crate) fn load_connections(api: &ApiState) -> Vec<ServerConnection> {
    ensure_loaded(api);
    let profile_id = api.profile();
    let connections = read_store(api, &connections_key(profile_id))
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_else(|| migrate_legacy(api, profile_id).unwrap_or_default());
    hide_from_log(&connections);
    connections
}

/// Keeps a media server's address and account out of the log file: libmpv and network errors name
/// them in free text (LOG-07). Local network addresses stay readable.
fn hide_from_log(connections: &[ServerConnection]) {
    use nuvio_net::log_privacy::{Private, protect, protect_server_url};
    for connection in connections {
        protect_server_url(&connection.address);
        protect(Private::User, &connection.user_name);
    }
}

fn persist_connections(api: &ApiState, connections: &[ServerConnection]) -> Result<(), String> {
    let profile_id = api.profile();
    let raw = serde_json::to_string(connections).map_err(|error| error.to_string())?;
    write_store(api, &connections_key(profile_id), Some(&raw))
}

fn save_connections_local(api: &ApiState, connections: &[ServerConnection]) -> Result<(), String> {
    ensure_loaded(api);
    let profile_id = api.profile();
    persist_connections(api, connections)?;
    {
        let mut guard = runtime().lock().unwrap_or_else(|e| e.into_inner());
        guard.local_version += 1;
        guard.sync_state.pending_push = true;
        guard.generation = guard.generation.wrapping_add(1);
    }
    persist_sync_state(api, profile_id);
    api.notify(Change::MediaServers);
    Ok(())
}

fn save_connections_remote(api: &ApiState, connections: &[ServerConnection]) -> Result<(), String> {
    ensure_loaded(api);
    persist_connections(api, connections)?;
    let mut guard = runtime().lock().unwrap_or_else(|e| e.into_inner());
    guard.generation = guard.generation.wrapping_add(1);
    Ok(())
}

/// `ServerRepository.token`: the stored token, an empty one included. Only a missing key means
/// no credential, so a server whose account token is empty stays in the push snapshot
/// (media servers audit MSP-04).
fn read_credential(api: &ApiState, reference: &str) -> Option<String> {
    if let Some(token) = runtime()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .tokens
        .get(reference)
        .cloned()
    {
        return Some(token);
    }
    let token = read_store(api, &credential_key(reference))?;
    nuvio_net::log_privacy::protect(nuvio_net::log_privacy::Private::Secret, &token);
    runtime()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .tokens
        .insert(reference.to_string(), token.clone());
    Some(token)
}

fn write_credential(api: &ApiState, reference: &str, token: &str) -> Result<(), String> {
    nuvio_net::log_privacy::protect(nuvio_net::log_privacy::Private::Secret, token);
    write_store(api, &credential_key(reference), Some(token))?;
    runtime()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .tokens
        .insert(reference.to_string(), token.to_string());
    Ok(())
}

fn delete_credential(api: &ApiState, reference: &str) {
    runtime()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .tokens
        .remove(reference);
    let _ = write_store(api, &credential_key(reference), None);
}

/// `ServerRepository.mergeLibraries`: keeps earlier choices; new libraries start selected.
pub(crate) fn merge_libraries(previous: &[ServerLibrary], current: Vec<ServerLibrary>) -> Vec<ServerLibrary> {
    current
        .into_iter()
        .map(|mut library| {
            library.selected = previous
                .iter()
                .find(|p| p.id == library.id)
                .map(|p| p.selected)
                .unwrap_or(true);
            library
        })
        .collect()
}

/// `ServerRepository.connect` storage part: finds the existing server by identity, stores the
/// token under a fresh credential ref and persists the connection as a local change.
pub(crate) fn commit_connection(
    api: &ApiState,
    mut connection: ServerConnection,
    token: &str,
) -> Result<ServerConnection, String> {
    let _writing = writing();
    let mut list = load_connections(api);
    let existing = list
        .iter()
        .find(|candidate| {
            candidate.provider_id == connection.provider_id
                && candidate.remote_server_id == connection.remote_server_id
                && candidate.remote_user_id == connection.remote_user_id
        })
        .cloned();
    let id = existing
        .as_ref()
        .map(|existing| existing.id.clone())
        .unwrap_or_else(|| new_id("c"));
    let credential_ref = new_id("k");
    connection.id = id;
    connection.credential_ref = credential_ref.clone();
    connection.libraries = merge_libraries(
        existing
            .as_ref()
            .map(|existing| existing.libraries.as_slice())
            .unwrap_or(&[]),
        connection.libraries,
    );
    connection.enabled = true;
    if let Some(existing) = &existing {
        connection.use_catalog_metadata = existing.use_catalog_metadata;
        connection.import_watch_state = existing.import_watch_state;
    }
    write_credential(api, &credential_ref, token)?;
    list.retain(|candidate| candidate.id != connection.id);
    list.push(connection.clone());
    if let Err(error) = save_connections_local(api, &list) {
        delete_credential(api, &credential_ref);
        return Err(error);
    }
    set_failure(api, &connection.id, None);
    if let Some(existing) = existing {
        delete_credential(api, &existing.credential_ref);
    }
    Ok(connection)
}

/// `ServerRepository.store`: writes the credential and connection as a local change.
#[allow(dead_code)] // repository store API used by tests and the connection integration slice
pub(crate) fn store_connection(
    api: &ApiState,
    connection: &ServerConnection,
    token: &str,
) -> Result<(), String> {
    ensure_loaded(api);
    let _writing = writing();
    write_credential(api, &connection.credential_ref, token)?;
    let mut connections = load_connections(api);
    connections.retain(|existing| existing.id != connection.id);
    connections.push(connection.clone());
    save_connections_local(api, &connections)?;
    set_failure(api, &connection.id, None);
    Ok(())
}

/// `ServerRepository.remove`: removes the connection and credential, then signs out in the
/// background with the same 5 s limit as upstream.
pub(crate) fn remove_connection(api: &ApiState, connection_id: &str) -> Result<(), String> {
    let _writing = writing();
    let mut connections = load_connections(api);
    let removed = connections
        .iter()
        .find(|connection| connection.id == connection_id)
        .cloned();
    let Some(removed) = removed else {
        return Ok(());
    };
    let session = server_session(api, connection_id);
    connections.retain(|connection| connection.id != connection_id);
    save_connections_local(api, &connections)?;
    delete_credential(api, &removed.credential_ref);
    set_failure(api, connection_id, None);
    if let Some(session) = session
        && let Some(provider) = provider_for_connection(api, &removed)
    {
        let handle = tauri::async_runtime::handle().inner().clone();
        handle.spawn(async move {
            if tokio::time::timeout(Duration::from_secs(5), provider.sign_out(&session))
                .await
                .is_err()
            {
                log::warn!("server sign-out timed out after connection removal");
            }
        });
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServersListResponse {
    pub providers: Vec<ServerProviderInfo>,
    pub connections: Vec<ServerConnectionView>,
    pub failures: HashMap<String, ServerFailure>,
}

#[tauri::command]
pub async fn servers_list(api: ActiveApi) -> Result<ServersListResponse, String> {
    let connections = load_connections(&api)
        .iter()
        .map(ServerConnectionView::from)
        .collect();
    Ok(ServersListResponse {
        providers: ALL_SERVER_PROVIDERS.to_vec(),
        connections,
        failures: server_failures(&api),
    })
}

#[tauri::command]
pub async fn servers_sign_in(
    api: ActiveApi,
    input: ServerSignInInput,
) -> Result<ServerConnectionView, String> {
    let (started_generation, profile_id) = server_scope(&api);
    let provider = provider_for_id(&api, &input.provider_id)
        .ok_or_else(|| format!("unsupported provider: {}", input.provider_id))?;
    {
        use nuvio_net::log_privacy::{Private, protect, protect_server_url};
        protect_server_url(&input.address);
        protect(Private::User, input.username.as_deref().unwrap_or(""));
        protect(Private::Secret, input.password.as_deref().unwrap_or(""));
    }
    let sign_in = provider
        .sign_in(
            &input.address,
            input.username.as_deref().unwrap_or(""),
            input.password.as_deref().unwrap_or(""),
        )
        .await
        .map_err(|error| server_error_code(&error))?;
    let token = sign_in.token.clone();
    let mut connection = ServerConnection {
        id: String::new(),
        provider_id: provider.id().to_string(),
        name: sign_in.server_name,
        address: sign_in.address,
        remote_server_id: sign_in.server_id,
        remote_user_id: sign_in.user_id,
        user_name: sign_in.user_name,
        credential_ref: String::new(),
        libraries: Vec::new(),
        enabled: true,
        use_catalog_metadata: false,
        import_watch_state: false,
    };
    let libraries = provider
        .libraries(&ServerSession {
            connection: connection.clone(),
            token: token.clone(),
        })
        .await
        .map_err(|error| server_error_code(&error))?;
    if server_scope_changed(&api, started_generation, profile_id) {
        return Err(CANCELLED_CODE.to_string());
    }
    connection.libraries = libraries;
    let saved = commit_connection(&api, connection, &token)?;
    Ok(ServerConnectionView::from(&saved))
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerUpdatePatch {
    pub id: String,
    pub enabled: Option<bool>,
    pub use_catalog_metadata: Option<bool>,
    pub import_watch_state: Option<bool>,
}

#[tauri::command]
pub async fn servers_update(
    api: ActiveApi,
    patch: ServerUpdatePatch,
) -> Result<ServerConnectionView, String> {
    let _writing = writing();
    let mut list = load_connections(&api);
    let target = list
        .iter_mut()
        .find(|c| c.id == patch.id)
        .ok_or_else(|| format!("Server not found: {}", patch.id))?;
    if let Some(v) = patch.enabled {
        target.enabled = v;
    }
    if let Some(v) = patch.use_catalog_metadata {
        target.use_catalog_metadata = v;
    }
    if let Some(v) = patch.import_watch_state {
        target.import_watch_state = v;
    }
    let view = ServerConnectionView::from(&*target);
    save_connections_local(&api, &list)?;
    Ok(view)
}

/// `ServerRepository.setLibrarySelected` (`MediaServerSettingsPage.kt` library switch): changes
/// only that library in the stored list, so a page loaded before a pull never writes its old copy.
#[tauri::command]
pub async fn servers_set_library_selected(
    api: ActiveApi,
    id: String,
    library_id: String,
    selected: bool,
) -> Result<ServerConnectionView, String> {
    set_library_selected(&api, &id, &library_id, selected)?;
    connection(&api, &id)
        .map(|connection| ServerConnectionView::from(&connection))
        .ok_or_else(|| format!("Server not found: {id}"))
}

#[tauri::command]
pub async fn servers_refresh_libraries(api: ActiveApi, id: String) -> Result<ServerConnectionView, String> {
    let fresh = call(&api, &id, |provider, session| async move {
        provider.libraries(&session).await
    })
    .await
    .map_err(|error| server_error_code(&error))?;
    let _writing = writing();
    let mut list = load_connections(&api);
    let target = list
        .iter_mut()
        .find(|c| c.id == id)
        .ok_or_else(|| format!("Server not found: {id}"))?;
    target.libraries = merge_libraries(&target.libraries, fresh);
    let view = ServerConnectionView::from(&*target);
    save_connections_local(&api, &list)?;
    Ok(view)
}

#[tauri::command]
pub async fn servers_remove(api: ActiveApi, id: String) -> Result<(), String> {
    remove_connection(&api, &id)
}

/// `ServerRepository.syncSnapshot`.
pub(crate) fn server_sync_snapshot(api: &ApiState, profile_id: i32) -> Option<ServerSyncSnapshot> {
    ensure_loaded(api);
    let (version, pending_push, synced_keys) = {
        let guard = runtime().lock().unwrap_or_else(|e| e.into_inner());
        if guard.loaded_profile != Some(profile_id) {
            return None;
        }
        (
            guard.local_version,
            guard.sync_state.pending_push,
            guard
                .sync_state
                .synced_keys
                .as_ref()
                .map(|keys| keys.iter().cloned().collect::<HashSet<_>>()),
        )
    };
    let connections = load_connections(api);
    let servers = connections
        .iter()
        .filter_map(|connection| {
            let token = read_credential(api, &connection.credential_ref)?;
            let account_token = provider_for_connection(api, connection)
                .map(|provider| provider.token_for_account(&token))
                .unwrap_or(token);
            if account_token.len() > MAX_ACCOUNT_TOKEN_LENGTH {
                return None;
            }
            Some(connection.to_synced(&account_token))
        })
        .collect();
    Some(ServerSyncSnapshot {
        profile_id,
        version,
        servers,
        pending_push,
        synced_keys,
    })
}

/// `ServerRepository.applySync`.
pub(crate) fn server_sync_apply(
    api: &ApiState,
    snapshot: &ServerSyncSnapshot,
    servers: &[SyncedServer],
    keys: &HashSet<String>,
) -> bool {
    ensure_loaded(api);
    let _writing = writing();
    {
        let guard = runtime().lock().unwrap_or_else(|e| e.into_inner());
        if guard.loaded_profile != Some(snapshot.profile_id) || guard.local_version != snapshot.version {
            return false;
        }
    }
    let current = load_connections(api);
    let current_by_key: HashMap<String, ServerConnection> = current
        .iter()
        .map(|connection| {
            (
                nuvio_engines::servers::sync::server_key(
                    &connection.provider_id,
                    &connection.remote_server_id,
                    &connection.remote_user_id,
                ),
                connection.clone(),
            )
        })
        .collect();
    let mut used_ids: HashSet<String> = HashSet::new();
    let mut changed = false;
    let mut merged = Vec::new();
    for server in servers {
        let local = current_by_key.get(&server.key());
        let credential_ref = local
            .map(|local| local.credential_ref.clone())
            .unwrap_or_else(|| new_id("k"));
        let id = match local {
            Some(local) => local.id.clone(),
            None => {
                let id = server.id.clone();
                if current.iter().any(|connection| connection.id == id) || used_ids.contains(&id) {
                    new_id("c")
                } else {
                    id
                }
            }
        };
        used_ids.insert(id.clone());
        let local_token = local.and_then(|local| read_credential(api, &local.credential_ref));
        let provider = local.and_then(|local| provider_for_connection(api, local));
        let chosen = match (&local_token, provider) {
            (Some(local_token), Some(provider)) if provider.keeps_local_token(local_token, &server.token) => {
                local_token.clone()
            }
            _ => server.token.clone(),
        };
        if local_token.as_deref() != Some(chosen.as_str()) {
            if write_credential(api, &credential_ref, &chosen).is_err() {
                return false;
            }
            if let Some(local) = local {
                set_failure(api, &local.id, None);
            }
            changed = true;
        }
        merged.push(server.to_connection(&id, &credential_ref));
    }
    let offered: HashSet<String> = snapshot.servers.iter().map(SyncedServer::key).collect();
    let device_only: Vec<ServerConnection> = current
        .iter()
        .filter(|connection| {
            !used_ids.contains(&connection.id)
                && !offered.contains(&nuvio_engines::servers::sync::server_key(
                    &connection.provider_id,
                    &connection.remote_server_id,
                    &connection.remote_user_id,
                ))
        })
        .cloned()
        .collect();
    for connection in &device_only {
        used_ids.insert(connection.id.clone());
    }
    merged.extend(device_only);
    let removed: Vec<ServerConnection> = current
        .iter()
        .filter(|connection| !used_ids.contains(&connection.id))
        .cloned()
        .collect();
    for connection in removed {
        delete_credential(api, &connection.credential_ref);
        set_failure(api, &connection.id, None);
        changed = true;
    }
    let mut synced_keys: Vec<String> = keys.iter().cloned().collect();
    synced_keys.sort();
    {
        let mut guard = runtime().lock().unwrap_or_else(|e| e.into_inner());
        guard.sync_state = ServerSyncState {
            pending_push: false,
            synced_keys: Some(synced_keys),
        };
    }
    persist_sync_state(api, snapshot.profile_id);
    if changed || merged != current {
        let _ = save_connections_remote(api, &merged);
    }
    true
}

/// What was changed here is still to be sent, after the servers of the account were put beside it.
pub(crate) fn server_sync_mark_pending(api: &ApiState, profile_id: i32) {
    ensure_loaded(api);
    {
        let mut guard = runtime().lock().unwrap_or_else(|e| e.into_inner());
        if guard.loaded_profile != Some(profile_id) {
            return;
        }
        guard.sync_state.pending_push = true;
    }
    persist_sync_state(api, profile_id);
}

/// `ServerRepository.markPushed`.
pub(crate) fn server_sync_mark_pushed(api: &ApiState, snapshot: &ServerSyncSnapshot) {
    ensure_loaded(api);
    let profile_id = {
        let mut guard = runtime().lock().unwrap_or_else(|e| e.into_inner());
        if guard.loaded_profile != Some(snapshot.profile_id) {
            return;
        }
        let synced_keys: Vec<String> = snapshot.servers.iter().map(SyncedServer::key).collect();
        guard.sync_state.pending_push =
            guard.sync_state.pending_push && guard.local_version != snapshot.version;
        guard.sync_state.synced_keys = Some(synced_keys);
        snapshot.profile_id
    };
    persist_sync_state(api, profile_id);
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::future::BoxFuture;
    use nuvio_engines::servers::models::ServerCapability;
    use nuvio_net::{HttpClient, ImageCache, NetConfig};
    use nuvio_storage::Database;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    fn state(root: &std::path::Path) -> ApiState {
        let database = Arc::new(Database::open(&root.join("nuvio.db")).unwrap());
        let http = HttpClient::new(NetConfig::default()).unwrap();
        let images = ImageCache::new(http.clone(), root.join("images"), 1024).unwrap();
        ApiState::new(database, http, images)
    }

    fn reset_runtime() {
        *runtime().lock().unwrap_or_else(|e| e.into_inner()) = Runtime::default();
    }

    struct RenewingProvider {
        due: AtomicBool,
        renewals: AtomicUsize,
        refuse: AtomicBool,
        changes_account: AtomicBool,
        keeps_local: AtomicBool,
        account_token: Option<String>,
    }

    impl RenewingProvider {
        fn new() -> Self {
            Self {
                due: AtomicBool::new(false),
                renewals: AtomicUsize::new(0),
                refuse: AtomicBool::new(false),
                changes_account: AtomicBool::new(true),
                keeps_local: AtomicBool::new(false),
                account_token: None,
            }
        }
    }

    impl ServerProvider for RenewingProvider {
        fn id(&self) -> &'static str {
            "fake"
        }
        fn display_name(&self) -> &'static str {
            "Fake"
        }
        fn capabilities(&self) -> &'static [ServerCapability] {
            &[]
        }
        fn minimum_version(&self) -> &'static str {
            "1.0"
        }
        fn renewal_due(&self, _session: &ServerSession) -> bool {
            self.due.load(Ordering::SeqCst)
        }
        fn renew_token<'a>(
            &'a self,
            _session: &'a ServerSession,
            _failure: Option<&'a ServerError>,
        ) -> BoxFuture<'a, Result<Option<String>, ServerError>> {
            Box::pin(async move {
                if self.refuse.load(Ordering::SeqCst) {
                    return Err(ServerError::Failure(ServerFailure::AuthRequired));
                }
                let count = self.renewals.fetch_add(1, Ordering::SeqCst) + 1;
                Ok(Some(format!("token-{}", count + 1)))
            })
        }
        fn token_for_account(&self, token: &str) -> String {
            self.account_token.clone().unwrap_or_else(|| token.to_string())
        }
        fn keeps_local_token(&self, _local: &str, _from_account: &str) -> bool {
            self.keeps_local.load(Ordering::SeqCst)
        }
        fn renewal_changes_account(&self, _previous: &str, _renewed: &str) -> bool {
            self.changes_account.load(Ordering::SeqCst)
        }
    }

    const CONNECTION: &str = "crenew";

    fn install(api: &ApiState, provider: Arc<RenewingProvider>, token: &str) -> ServerConnection {
        runtime()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .providers
            .insert(provider.id().to_string(), provider);
        let connection = ServerConnection {
            id: CONNECTION.into(),
            provider_id: "fake".into(),
            name: "Box".into(),
            address: "https://box.example".into(),
            remote_server_id: "server-1".into(),
            remote_user_id: "user-1".into(),
            user_name: "viewer".into(),
            credential_ref: "kcrenew".into(),
            libraries: Vec::new(),
            enabled: true,
            use_catalog_metadata: false,
            import_watch_state: false,
        };
        store_connection(api, &connection, token).unwrap();
        connection
    }

    /// LOG-07: a stored server's address, account and token never reach the log in free text.
    #[tokio::test]
    async fn stored_servers_are_hidden_from_the_log() {
        let _guard = test_lock().lock().await;
        reset_test_runtime();
        let dir = tempfile::tempdir().unwrap();
        let api = state(dir.path());
        let mut connection = install(&api, Arc::new(RenewingProvider::new()), "opaque+hidden");
        connection.address = "https://home-hidden.example:8443".into();
        connection.user_name = "Jane Hidden".into();
        store_connection(&api, &connection, "opaque+hidden").unwrap();
        assert_eq!(load_connections(&api).len(), 1);
        assert_eq!(
            crate::logging::redact_line(
                "Failed to resolve hostname home-hidden.example: jane hidden sent opaque+hidden"
            ),
            "Failed to resolve hostname <server>: <user> sent <secret>"
        );
        reset_test_runtime();
    }

    /// SEC-04: the image target guard allows the active profile's media servers and addons.
    #[tokio::test]
    async fn configured_servers_and_addons_feed_the_image_target_guard() {
        let _guard = test_lock().lock().await;
        reset_runtime();
        let dir = tempfile::tempdir().unwrap();
        let api = state(dir.path());
        let mut connection = install(&api, Arc::new(RenewingProvider::new()), "token-1");
        connection.address = "http://192.168.1.20:8096".into();
        save_connections_local(&api, &[connection]).unwrap();
        nuvio_addons::AddonRepository::new(Arc::clone(api.database()), api.addon_profile())
            .replace_all(&[nuvio_core::addons::ManagedAddon::pending(
                "http://127.0.0.1:11470/manifest.json",
                true,
            )])
            .unwrap();
        let urls = crate::api::configured_local_target_urls(&api);
        assert!(urls.contains(&"http://192.168.1.20:8096".to_string()), "{urls:?}");
        assert!(
            urls.contains(&"http://127.0.0.1:11470/manifest.json".to_string()),
            "{urls:?}"
        );
        let guard = nuvio_net::target_guard::LocalTargetGuard::with_source(Arc::new(move || urls.clone()));
        let allowed = |raw: &str| guard.check_url(&reqwest::Url::parse(raw).unwrap()).is_ok();
        assert!(allowed("http://192.168.1.20:8096/Items/1/Images/Primary"));
        assert!(allowed("http://127.0.0.1:11470/poster.jpg"));
        assert!(!allowed("http://192.168.1.1/"));
        reset_runtime();
    }

    #[tokio::test]
    async fn an_expired_token_is_renewed_and_the_call_repeated() {
        let _guard = test_lock().lock().await;
        reset_runtime();
        let dir = tempfile::tempdir().unwrap();
        let api = state(dir.path());
        install(&api, Arc::new(RenewingProvider::new()), "token-1");
        let seen = Arc::new(Mutex::new(Vec::<String>::new()));
        let seen_calls = seen.clone();
        let result = call(&api, CONNECTION, move |_provider, session| {
            let seen = seen_calls.clone();
            async move {
                seen.lock().unwrap().push(session.token.clone());
                if session.token == "token-1" {
                    Err(ServerError::Failure(ServerFailure::AuthRequired))
                } else {
                    Ok("done".to_string())
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(result, "done");
        assert_eq!(*seen.lock().unwrap(), vec!["token-1", "token-2"]);
        assert_eq!(server_session(&api, CONNECTION).unwrap().token, "token-2");
    }

    #[tokio::test]
    async fn a_token_running_out_is_renewed_before_the_call() {
        let _guard = test_lock().lock().await;
        reset_runtime();
        let dir = tempfile::tempdir().unwrap();
        let api = state(dir.path());
        let provider = Arc::new(RenewingProvider::new());
        provider.due.store(true, Ordering::SeqCst);
        install(&api, provider, "token-1");
        let token = call(
            &api,
            CONNECTION,
            |_provider, session| async move { Ok(session.token) },
        )
        .await
        .unwrap();
        assert_eq!(token, "token-2");
    }

    #[tokio::test]
    async fn calls_at_the_same_time_share_one_renewal() {
        let _guard = test_lock().lock().await;
        reset_runtime();
        let dir = tempfile::tempdir().unwrap();
        let api = state(dir.path());
        let provider = Arc::new(RenewingProvider::new());
        install(&api, provider.clone(), "token-1");
        let futures = (0..5).map(|_| {
            call(&api, CONNECTION, |_provider, session| async move {
                if session.token == "token-1" {
                    Err(ServerError::Failure(ServerFailure::AuthRequired))
                } else {
                    Ok(session.token)
                }
            })
        });
        let tokens = futures::future::join_all(futures).await;
        let tokens: Vec<String> = tokens.into_iter().map(Result::unwrap).collect();
        assert_eq!(tokens, vec!["token-2"; 5]);
        assert_eq!(provider.renewals.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_renewal_is_queued_for_the_account() {
        let _guard = test_lock().lock().await;
        reset_runtime();
        let dir = tempfile::tempdir().unwrap();
        let api = state(dir.path());
        let provider = Arc::new(RenewingProvider::new());
        provider.due.store(true, Ordering::SeqCst);
        install(&api, provider, "token-1");
        let profile = api.profile();
        let before = server_sync_snapshot(&api, profile).unwrap();
        server_sync_mark_pushed(&api, &before);
        call::<(), _, _>(&api, CONNECTION, |_provider, _session| async { Ok(()) })
            .await
            .unwrap();
        let after = server_sync_snapshot(&api, profile).unwrap();
        assert!(after.pending_push);
        assert_eq!(after.servers.single().token, "token-2");
    }

    #[tokio::test]
    async fn a_renewal_the_account_does_not_need_is_not_uploaded() {
        let _guard = test_lock().lock().await;
        reset_runtime();
        let dir = tempfile::tempdir().unwrap();
        let api = state(dir.path());
        let provider = Arc::new(RenewingProvider::new());
        provider.due.store(true, Ordering::SeqCst);
        provider.changes_account.store(false, Ordering::SeqCst);
        install(&api, provider, "token-1");
        let profile = api.profile();
        let before = server_sync_snapshot(&api, profile).unwrap();
        server_sync_mark_pushed(&api, &before);
        call::<(), _, _>(&api, CONNECTION, |_provider, _session| async { Ok(()) })
            .await
            .unwrap();
        assert_eq!(server_session(&api, CONNECTION).unwrap().token, "token-2");
        let after = server_sync_snapshot(&api, profile).unwrap();
        assert_eq!(before.version, after.version);
        assert!(!after.pending_push);
    }

    #[tokio::test]
    async fn a_kept_token_survives_an_account_copy() {
        let _guard = test_lock().lock().await;
        reset_runtime();
        let dir = tempfile::tempdir().unwrap();
        let api = state(dir.path());
        let provider = Arc::new(RenewingProvider::new());
        provider.keeps_local.store(true, Ordering::SeqCst);
        let mut provider = Arc::try_unwrap(provider).unwrap_or_else(|_| unreachable!());
        provider.account_token = Some("account-copy".into());
        install(&api, Arc::new(provider), "device-token");
        let profile = api.profile();
        let snapshot = server_sync_snapshot(&api, profile).unwrap();
        assert_eq!(snapshot.servers[0].token, "account-copy");
        assert_eq!(snapshot.servers.len(), 1);
        assert!(server_sync_apply(
            &api,
            &snapshot,
            &snapshot.servers,
            &snapshot.servers.iter().map(SyncedServer::key).collect()
        ));
        assert_eq!(server_session(&api, CONNECTION).unwrap().token, "device-token");
    }

    #[tokio::test]
    async fn an_account_copy_too_long_for_the_backend_stays_on_the_device() {
        let _guard = test_lock().lock().await;
        reset_runtime();
        let dir = tempfile::tempdir().unwrap();
        let api = state(dir.path());
        let provider = Arc::new(RenewingProvider::new());
        let mut provider = Arc::try_unwrap(provider).unwrap_or_else(|_| unreachable!());
        provider.account_token = Some("x".repeat(1_025));
        install(&api, Arc::new(provider), "device-token");
        let profile = api.profile();
        let snapshot = server_sync_snapshot(&api, profile).unwrap();
        assert!(snapshot.servers.is_empty());
        assert!(server_sync_apply(&api, &snapshot, &[], &HashSet::new()));
        assert_eq!(
            load_connections(&api)
                .iter()
                .map(|connection| connection.id.clone())
                .collect::<Vec<_>>(),
            vec![CONNECTION.to_string()]
        );
        assert_eq!(server_session(&api, CONNECTION).unwrap().token, "device-token");
    }

    #[tokio::test]
    async fn a_playing_report_outlasts_a_server_list_change() {
        let _guard = test_lock().lock().await;
        reset_runtime();
        let dir = tempfile::tempdir().unwrap();
        let api = state(dir.path());
        install(&api, Arc::new(RenewingProvider::new()), "token-1");
        let started = server_session(&api, CONNECTION).unwrap();
        remove_connection(&api, CONNECTION).unwrap();
        let token = call_for_playback(
            &api,
            &started,
            |_provider, session| async move { Ok(session.token) },
        )
        .await
        .unwrap();
        assert_eq!(token, "token-1");
    }

    #[tokio::test]
    async fn a_playing_report_renews_once_after_an_expired_token() {
        let _guard = test_lock().lock().await;
        reset_runtime();
        let dir = tempfile::tempdir().unwrap();
        let api = state(dir.path());
        install(&api, Arc::new(RenewingProvider::new()), "token-1");
        let started = server_session(&api, CONNECTION).unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_inner = calls.clone();
        let token = call_for_playback(&api, &started, move |_provider, session| {
            let calls = calls_inner.clone();
            async move {
                if calls.fetch_add(1, Ordering::SeqCst) == 0 {
                    Err(ServerError::Failure(ServerFailure::AuthRequired))
                } else {
                    Ok(session.token)
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert_eq!(token, "token-2");
    }

    #[tokio::test]
    async fn an_ended_sign_in_asks_to_sign_in_again() {
        let _guard = test_lock().lock().await;
        reset_runtime();
        let dir = tempfile::tempdir().unwrap();
        let api = state(dir.path());
        let provider = Arc::new(RenewingProvider::new());
        provider.refuse.store(true, Ordering::SeqCst);
        install(&api, provider, "token-1");
        let error = call::<(), _, _>(&api, CONNECTION, |_provider, _session| async {
            Err(ServerError::Failure(ServerFailure::AuthRequired))
        })
        .await
        .unwrap_err();
        assert_eq!(error.failure(), ServerFailure::AuthRequired);
        assert_eq!(
            connection_failure(&api, CONNECTION),
            Some(ServerFailure::AuthRequired)
        );
    }

    #[tokio::test]
    async fn a_refused_ahead_renewal_flags_the_connection() {
        let _guard = test_lock().lock().await;
        reset_runtime();
        let dir = tempfile::tempdir().unwrap();
        let api = state(dir.path());
        let provider = Arc::new(RenewingProvider::new());
        provider.due.store(true, Ordering::SeqCst);
        provider.refuse.store(true, Ordering::SeqCst);
        install(&api, provider, "token-1");
        let error = call::<(), _, _>(&api, CONNECTION, |_provider, _session| async {
            panic!("the call must not run when the ahead renewal is refused")
        })
        .await
        .unwrap_err();
        assert_eq!(error.failure(), ServerFailure::AuthRequired);
        assert_eq!(
            connection_failure(&api, CONNECTION),
            Some(ServerFailure::AuthRequired)
        );
    }

    #[tokio::test]
    async fn repository_snapshot_exposes_and_clears_connection_failures() {
        let _guard = test_lock().lock().await;
        reset_runtime();
        let dir = tempfile::tempdir().unwrap();
        let api = state(dir.path());
        install(&api, Arc::new(RenewingProvider::new()), "token-1");
        let _ = call::<(), _, _>(&api, CONNECTION, |_provider, _session| async {
            Err(ServerError::Failure(ServerFailure::Unreachable))
        })
        .await
        .unwrap_err();
        let failures = server_failures(&api);
        assert_eq!(failures.get(CONNECTION), Some(&ServerFailure::Unreachable));
        call::<(), _, _>(&api, CONNECTION, |_provider, _session| async { Ok(()) })
            .await
            .unwrap();
        assert!(server_failures(&api).is_empty());
        assert_eq!(connection_failure(&api, CONNECTION), None);
    }

    /// Destructive-ops audit DEL-02: a lost session wipes the account tables; the next session
    /// on the same profile must start from its own (empty) sync state and never take the
    /// push-only branch of `cloud.rs` `sync_media_servers` with the wiped, empty list. The
    /// runtime reloads for a new `ApiState` session even before `profiles_switch` reloads it.
    #[tokio::test]
    async fn a_lost_session_with_a_pending_push_never_uploads_an_empty_server_list() {
        let _guard = test_lock().lock().await;
        reset_runtime();
        let dir = tempfile::tempdir().unwrap();
        let api = state(dir.path());
        let profile = api.profile();
        install(&api, Arc::new(RenewingProvider::new()), "token-1");
        let synced = server_sync_snapshot(&api, profile).unwrap();
        server_sync_mark_pushed(&api, &synced);
        save_connections_local(&api, &load_connections(&api)).unwrap();
        assert!(server_sync_snapshot(&api, profile).unwrap().pending_push);
        // `Accounts::reset(lost)` wipes the tables; nothing else has run yet.
        api.database().replace_session("{}", true).unwrap();
        drop(api);
        let next = state(dir.path());
        let local = server_sync_snapshot(&next, profile).unwrap();
        assert!(local.servers.is_empty());
        assert!(!local.pending_push);
        assert!(local.synced_keys.is_none());
    }

    /// DEL-02: `clear_runtime` (the account wipe without an open session) drops the sync state.
    #[tokio::test]
    async fn clear_runtime_drops_the_previous_session_sync_state() {
        let _guard = test_lock().lock().await;
        reset_runtime();
        let dir = tempfile::tempdir().unwrap();
        let api = state(dir.path());
        install(&api, Arc::new(RenewingProvider::new()), "token-1");
        let synced = server_sync_snapshot(&api, api.profile()).unwrap();
        server_sync_mark_pushed(&api, &synced);
        clear_runtime();
        let guard = runtime().lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(guard.loaded_profile, None);
        assert_eq!(guard.loaded_session, None);
        assert!(guard.sync_state.synced_keys.is_none());
        assert!(!guard.sync_state.pending_push);
        assert!(guard.tokens.is_empty());
    }

    #[tokio::test]
    async fn remove_profile_reloads_connections_sync_state_and_tokens() {
        let _guard = test_lock().lock().await;
        reset_runtime();
        let dir = tempfile::tempdir().unwrap();
        let api = state(dir.path());
        let profile = api.profile();
        install(&api, Arc::new(RenewingProvider::new()), "token-1");
        let _ = call::<(), _, _>(&api, CONNECTION, |_provider, _session| async {
            Err(ServerError::Failure(ServerFailure::Unreachable))
        })
        .await
        .unwrap_err();
        assert!(!server_sync_snapshot(&api, profile).unwrap().servers.is_empty());
        remove_profile(&api, profile);
        assert!(load_connections(&api).is_empty());
        assert!(server_session(&api, CONNECTION).is_none());
        assert!(server_failures(&api).is_empty());
        let snapshot = server_sync_snapshot(&api, profile).unwrap();
        assert!(snapshot.servers.is_empty());
        assert!(!snapshot.pending_push);
    }

    #[tokio::test]
    async fn applying_remote_sync_clears_failure_for_removed_servers() {
        let _guard = test_lock().lock().await;
        reset_runtime();
        let dir = tempfile::tempdir().unwrap();
        let api = state(dir.path());
        install(&api, Arc::new(RenewingProvider::new()), "token-1");
        let _ = call::<(), _, _>(&api, CONNECTION, |_provider, _session| async {
            Err(ServerError::Failure(ServerFailure::AuthRequired))
        })
        .await
        .unwrap_err();
        let profile = api.profile();
        let snapshot = server_sync_snapshot(&api, profile).unwrap();
        assert_eq!(
            connection_failure(&api, CONNECTION),
            Some(ServerFailure::AuthRequired)
        );
        assert!(server_sync_apply(&api, &snapshot, &[], &HashSet::new()));
        assert!(load_connections(&api).is_empty());
        assert_eq!(connection_failure(&api, CONNECTION), None);
        assert!(server_failures(&api).is_empty());
    }

    #[tokio::test]
    async fn provider_info_matches_the_shared_provider_interface() {
        let _guard = test_lock().lock().await;
        reset_runtime();
        let dir = tempfile::tempdir().unwrap();
        let api = state(dir.path());
        let ids: Vec<&str> = ALL_SERVER_PROVIDERS.iter().map(|info| info.id).collect();
        assert_eq!(ids, vec!["jellyfin", "emby", "plex", "silo"]);
        for info in ALL_SERVER_PROVIDERS {
            let provider =
                provider_for_id(&api, info.id).unwrap_or_else(|| panic!("missing provider {}", info.id));
            assert_eq!(provider.id(), info.id);
            assert_eq!(provider.display_name(), info.display_name);
            assert_eq!(provider.minimum_version(), info.minimum_version);
            assert_eq!(provider.capabilities(), info.capabilities);
            for capability in info.capabilities {
                assert!(provider.supports(*capability));
            }
            assert_eq!(info.capabilities.len(), 5);
        }
        assert_eq!(
            nuvio_engines::servers::server_provider_by_id("jellyfin")
                .unwrap()
                .minimum_version,
            "10.9"
        );
        assert_eq!(
            nuvio_engines::servers::server_provider_by_id("emby")
                .unwrap()
                .minimum_version,
            "4.7"
        );
    }

    #[test]
    fn command_failure_codes_match_the_ui_contract() {
        assert_eq!(
            server_error_code(&ServerError::Failure(ServerFailure::AuthRequired)),
            "AUTH_REQUIRED"
        );
        assert_eq!(
            server_error_code(&ServerError::InvalidAddress("bad".into())),
            "NOT_FOUND"
        );
        assert_eq!(server_error_code(&ServerError::Cancelled), "CANCELLED");
    }

    #[tokio::test]
    async fn credential_store_keeps_an_index_and_clears_on_remove_and_wipe() {
        let _guard = test_lock().lock().await;
        let dir = tempfile::tempdir().unwrap();
        let api = state(dir.path());
        reset_runtime();
        install(&api, Arc::new(RenewingProvider::new()), "token-1");
        let index: Vec<String> = serde_json::from_str(&read_store(&api, STORE_INDEX).unwrap()).unwrap();
        assert!(index.contains(&credential_key("kcrenew")));
        assert!(read_store(&api, &credential_key("kcrenew")).is_some());
        remove_connection(&api, CONNECTION).unwrap();
        assert!(read_store(&api, &credential_key("kcrenew")).is_none());
        let index: Vec<String> = serde_json::from_str(&read_store(&api, STORE_INDEX).unwrap()).unwrap();
        assert!(!index.contains(&credential_key("kcrenew")));
        install(&api, Arc::new(RenewingProvider::new()), "token-2");
        clear_local_state(&api);
        assert!(read_store(&api, STORE_INDEX).is_none());
        assert!(read_store(&api, &credential_key("kcrenew")).is_none());
    }

    fn msp_library(id: &str, selected: bool) -> ServerLibrary {
        ServerLibrary {
            id: id.into(),
            name: format!("Library {id}"),
            kind: nuvio_engines::servers::models::ServerMediaKind::Movie,
            selected,
        }
    }

    fn msp_synced(remote_server_id: &str, token: &str, libraries: &[(&str, bool)]) -> SyncedServer {
        SyncedServer {
            id: format!("remote-{remote_server_id}"),
            provider_id: "fake".into(),
            name: "Box".into(),
            address: "https://box.example.test".into(),
            remote_server_id: remote_server_id.into(),
            remote_user_id: "user-1".into(),
            user_name: "viewer".into(),
            token: token.into(),
            libraries: libraries
                .iter()
                .map(|(id, selected)| nuvio_engines::servers::sync::SyncedLibrary {
                    id: (*id).into(),
                    name: format!("Library {id}"),
                    kind: "movie".into(),
                    selected: *selected,
                })
                .collect(),
            enabled: true,
            use_catalog_metadata: false,
            import_watch_state: Some(false),
        }
    }

    /// `MediaServerSync.sync` (pull branch) against a local remote list.
    fn msp_pull(api: &ApiState, remote: &[SyncedServer]) {
        let local = server_sync_snapshot(api, api.profile()).unwrap();
        let merged = nuvio_engines::servers::sync::merge_synced_servers(
            &local.servers,
            remote,
            local.synced_keys.as_ref(),
        );
        let keys: HashSet<String> = remote.iter().map(SyncedServer::key).collect();
        assert!(server_sync_apply(api, &local, &merged, &keys));
    }

    /// Media servers audit MSP-01: the library switch changes only that library of the stored
    /// list (`ServerRepository.setLibrarySelected`), so a settings page loaded before a pull never
    /// writes its old copy back to the account.
    #[tokio::test]
    async fn a_library_switch_on_a_page_loaded_before_a_pull_keeps_the_pulled_libraries() {
        let _guard = test_lock().lock().await;
        reset_runtime();
        let dir = tempfile::tempdir().unwrap();
        let api = Arc::new(state(dir.path()));
        let mut connection = install(&api, Arc::new(RenewingProvider::new()), "token-1");
        connection.libraries = vec![msp_library("A", true), msp_library("B", true)];
        store_connection(&api, &connection, "token-1").unwrap();
        let first = server_sync_snapshot(&api, api.profile()).unwrap();
        server_sync_mark_pushed(&api, &first);

        // The page loads the list, then another device's refresh and choices arrive by pull.
        let page = servers_list(ActiveApi::from_shared(Arc::clone(&api)))
            .await
            .unwrap();
        assert_eq!(page.connections[0].libraries.len(), 2);
        msp_pull(
            &api,
            &[msp_synced(
                "server-1",
                "token-1",
                &[("A", false), ("B", true), ("C", true)],
            )],
        );

        let view = servers_set_library_selected(
            ActiveApi::from_shared(Arc::clone(&api)),
            CONNECTION.into(),
            "B".into(),
            false,
        )
        .await
        .unwrap();
        let selection: Vec<(String, bool)> = view
            .libraries
            .iter()
            .map(|library| (library.id.clone(), library.selected))
            .collect();
        let expected: Vec<(String, bool)> =
            vec![("A".into(), false), ("B".into(), false), ("C".into(), true)];
        assert_eq!(selection, expected);
        let pushed = server_sync_snapshot(&api, api.profile()).unwrap();
        assert!(pushed.pending_push);
        let pushed_selection: Vec<(String, bool)> = pushed.servers[0]
            .libraries
            .iter()
            .map(|library| (library.id.clone(), library.selected))
            .collect();
        assert_eq!(pushed_selection, expected);
        assert!(
            servers_set_library_selected(
                ActiveApi::from_shared(Arc::clone(&api)),
                "gone".into(),
                "A".into(),
                true
            )
            .await
            .is_err()
        );
    }

    /// Media servers audit MSP-04: a pulled server whose account token is empty stays in the
    /// next push (`ServerRepository.syncSnapshot` keeps it), so it is never deleted from the account.
    #[tokio::test]
    async fn a_pulled_server_with_an_empty_token_stays_in_the_next_push() {
        let _guard = test_lock().lock().await;
        reset_runtime();
        let dir = tempfile::tempdir().unwrap();
        let api = state(dir.path());
        msp_pull(
            &api,
            &[
                msp_synced("server-1", "", &[("A", true)]),
                msp_synced("server-2", "token-2", &[("B", true)]),
            ],
        );
        assert_eq!(load_connections(&api).len(), 2);
        let snapshot = server_sync_snapshot(&api, api.profile()).unwrap();
        let tokens: Vec<&str> = snapshot
            .servers
            .iter()
            .map(|server| server.token.as_str())
            .collect();
        assert_eq!(tokens, vec!["", "token-2"]);
        reset_runtime();
        let reloaded = server_sync_snapshot(&api, api.profile()).unwrap();
        assert_eq!(
            reloaded.servers.len(),
            2,
            "the empty token survives a reload from storage"
        );
    }

    trait SingleExt<T> {
        fn single(self) -> T;
    }

    impl<T> SingleExt<T> for Vec<T> {
        fn single(mut self) -> T {
            assert_eq!(self.len(), 1, "expected exactly one item");
            self.remove(0)
        }
    }
}
