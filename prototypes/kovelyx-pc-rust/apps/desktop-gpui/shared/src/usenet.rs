//! Built-in Usenet for the shell: `UsenetRepository.kt` (the active profile's sources and the
//! device's engine settings) over `UsenetStorage.desktop.kt` (`usenet_storage`).
//!
//! Sources hold provider passwords and indexer keys: they stay on this device and are never part
//! of profile or cloud sync, as upstream keeps them. Engine settings, indexer state, release
//! outcomes and statistics are device-wide and shared by profiles; an account reset clears them all.

use std::sync::{Mutex, MutexGuard, PoisonError};

use nuvio_engines::usenet::model::{
    UsenetConfiguration, UsenetIndexer, UsenetProvider, UsenetSourceConfiguration,
};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};

use crate::api::ApiState;
use crate::auth::Shell;
use crate::usenet_storage::UsenetStorage;

/// The repository's state changed; the payload is the new [`UsenetUiState`].
pub const EVENT_USENET_STATE: &str = "usenet-state";

/// `UsenetUiState`.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsenetUiState {
    pub profile_id: i32,
    pub sources: UsenetSourceConfiguration,
    pub engine: UsenetConfiguration,
    pub loaded: bool,
    /// The stored sources could not be read.
    pub error: bool,
    /// `UsenetRepository.isSupported`: this build and computer can play Usenet at all.
    pub supported: bool,
    /// `NUVIO_USER_AGENT`, which a blank User-Agent setting sends.
    pub nuvio_user_agent: String,
}

#[derive(Default)]
struct Runtime {
    state: UsenetUiState,
    has_loaded: bool,
    /// The account session the state was loaded for (`ApiState::session_id`).
    loaded_session: Option<u64>,
}

static RUNTIME: Mutex<Option<Runtime>> = Mutex::new(None);

fn runtime() -> MutexGuard<'static, Option<Runtime>> {
    RUNTIME.lock().unwrap_or_else(PoisonError::into_inner)
}

fn with_runtime<T>(f: impl FnOnce(&mut Runtime) -> T) -> T {
    f(runtime().get_or_insert_with(Runtime::default))
}

/// `UsenetRepository.isSupported`: whether this build and platform can play Usenet at all — the
/// desktop feature policy, an engine built for this computer and, unlike upstream, which always
/// ships it, the engine file in this build (`usenet_platform::install`, review RUS-02).
pub(crate) fn is_supported() -> bool {
    nuvio_core::app_feature_policy::DESKTOP.usenet_enabled
        && nuvio_engines::usenet::engine_host::engine_available()
        && nuvio_core::app_feature_policy::usenet_engine_present()
}

/// `UsenetRepository.ensureLoaded`; a new account session reloads, as a new process would.
pub(crate) fn ensure_loaded(api: &ApiState) {
    let stale =
        with_runtime(|runtime| !runtime.has_loaded || runtime.loaded_session != Some(api.session_id()));
    if stale && is_supported() {
        load(api);
    }
}

/// `UsenetRepository.onProfileChanged`.
pub(crate) fn on_profile_changed(api: &ApiState) {
    if is_supported() {
        load(api);
    }
}

/// `UsenetRepository.clearLocalState`: after an account reset every profile's sources and the
/// search state are gone.
pub(crate) fn clear_local_state(api: Option<&ApiState>) {
    if is_supported()
        && let Some(api) = api
    {
        UsenetStorage::new(api).clear_all();
    }
    with_runtime(|runtime| *runtime = Runtime::default());
}

/// `UsenetRepository.removeProfile`: a deleted profile's sources and credentials are removed
/// from this device.
pub(crate) fn remove_profile(api: &ApiState, profile_id: i32) {
    if !is_supported() {
        return;
    }
    UsenetStorage::new(api).remove_profile(profile_id);
    let loaded = with_runtime(|runtime| runtime.state.profile_id == profile_id);
    if loaded {
        load(api);
    }
}

/// `UsenetRepository.sources`: the active profile's sources, loaded if needed; empty where Usenet
/// is unsupported.
pub(crate) fn sources(api: &ApiState) -> UsenetSourceConfiguration {
    ensure_loaded(api);
    with_runtime(|runtime| {
        if runtime.state.profile_id == api.profile() {
            runtime.state.sources.clone()
        } else {
            UsenetSourceConfiguration::default()
        }
    })
}

/// A built-in release as it leaves the backend for the webview (review RUS-04): no provider
/// servers (`nntps://user:password@host`) and the NZB link without indexer keys, in the form
/// Reuse Last Link keeps (`UsenetKeptLinks.withoutApiKeys`). Upstream's UI shares the process
/// with the sources, so it has no such boundary. Other releases come back as they are: an addon's
/// servers and link are the addon's own.
pub(crate) fn release_for_webview(
    mut stream: nuvio_core::streams::StreamItem,
    sources: &UsenetSourceConfiguration,
) -> nuvio_core::streams::StreamItem {
    if stream.addon_id != nuvio_engines::usenet::streams::BUILT_IN_USENET_GROUP_ID {
        return stream;
    }
    stream.nzb_servers.clear();
    stream.nzb_url = stream
        .nzb_url
        .map(|url| nuvio_engines::usenet::kept_links::without_api_keys(&url, sources));
    stream
}

fn has_built_in(streams: &[nuvio_core::streams::StreamItem]) -> bool {
    streams
        .iter()
        .any(|stream| stream.addon_id == nuvio_engines::usenet::streams::BUILT_IN_USENET_GROUP_ID)
}

/// [`release_for_webview`] for each release, with the active profile's sources.
pub(crate) fn releases_for_webview(
    api: &ApiState,
    streams: Vec<nuvio_core::streams::StreamItem>,
) -> Vec<nuvio_core::streams::StreamItem> {
    if !has_built_in(&streams) {
        return streams;
    }
    let sources = sources(api);
    streams
        .into_iter()
        .map(|stream| release_for_webview(stream, &sources))
        .collect()
}

/// A built-in release the webview sent back, completed again with today's sources before it
/// reaches the engine, a fallback session or the outcomes (review RUS-04): the indexer keys put
/// back (`UsenetKeptLinks.withApiKeys`) and, as the webview never gets them, the enabled
/// providers' servers (`UsenetSourceConfiguration.servers`, what the search gave it). A release
/// that already has them, as the player's own lists do, is unchanged.
pub(crate) fn release_from_webview(
    mut stream: nuvio_core::streams::StreamItem,
    sources: &UsenetSourceConfiguration,
) -> nuvio_core::streams::StreamItem {
    if stream.addon_id != nuvio_engines::usenet::streams::BUILT_IN_USENET_GROUP_ID {
        return stream;
    }
    if let Some(url) = stream
        .nzb_url
        .as_deref()
        .and_then(|url| nuvio_engines::usenet::kept_links::with_api_keys(url, sources))
    {
        stream.nzb_url = Some(url);
    }
    if stream.nzb_servers.is_empty() {
        stream.nzb_servers = sources.servers();
    }
    stream
}

/// [`release_from_webview`] for each release, with the active profile's sources.
pub(crate) fn releases_from_webview(
    api: &ApiState,
    streams: Vec<nuvio_core::streams::StreamItem>,
) -> Vec<nuvio_core::streams::StreamItem> {
    if !has_built_in(&streams) {
        return streams;
    }
    let sources = sources(api);
    streams
        .into_iter()
        .map(|stream| release_from_webview(stream, &sources))
        .collect()
}

/// `UsenetRepository.engineSettings`.
pub(crate) fn engine_settings(api: &ApiState) -> UsenetConfiguration {
    ensure_loaded(api);
    with_runtime(|runtime| runtime.state.engine.clone())
}

/// `UsenetRepository.onAppForegrounded`.
pub(crate) fn on_app_foregrounded(app: &AppHandle) {
    if !is_supported() {
        return;
    }
    let prewarm = app
        .try_state::<Shell>()
        .and_then(|shell| shell.active())
        .is_some_and(|api| engine_settings(&api).prewarm_on_launch);
    if let Some(platform) = crate::usenet_platform::shared() {
        platform.set_foreground(true, prewarm);
    }
}

/// `UsenetRepository.onAppBackgrounded`: the engine stops unless a session plays.
pub(crate) fn on_app_backgrounded() {
    if is_supported()
        && let Some(platform) = crate::usenet_platform::shared()
    {
        platform.set_foreground(false, false);
    }
}

/// `UsenetStreamSource`: the built-in Usenet search as one source of a stream search.
#[derive(Debug, Clone)]
pub(crate) struct UsenetStreamTarget {
    pub config: UsenetSourceConfiguration,
    pub kind: String,
    pub video_id: String,
    pub season: Option<i32>,
    pub episode: Option<i32>,
    /// The title's own id, its meta's, which maps an anime catalog's episode to IMDb.
    pub content_id: Option<String>,
}

impl UsenetStreamTarget {
    /// `configurationKey`: changes with any source setting, so a held search for an older setup
    /// is not reused (`config.hashCode()` upstream; a hash of the stored form here).
    pub(crate) fn configuration_key(&self) -> String {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        serde_json::to_string(&self.config)
            .unwrap_or_default()
            .hash(&mut hasher);
        format!("{:x}", hasher.finish())
    }
}

/// `UsenetStreamSource.create`: the search for this title, or `None` when built-in Usenet is off,
/// incomplete or cannot search it.
pub(crate) fn stream_target(
    api: &ApiState,
    kind: &str,
    video_id: &str,
    season: Option<i32>,
    episode: Option<i32>,
    content_id: Option<&str>,
) -> Option<UsenetStreamTarget> {
    if !is_supported() {
        return None;
    }
    let config = sources(api);
    if !config.ready() || !nuvio_engines::usenet::streams::can_search(kind, video_id, season, episode) {
        return None;
    }
    Some(UsenetStreamTarget {
        config,
        kind: kind.to_owned(),
        video_id: video_id.to_owned(),
        season,
        episode,
        content_id: content_id.map(str::to_owned),
    })
}

/// `UsenetStreamSource.search`: each update replaces the group, which stays loading until every
/// indexer answered. A failed search is like an addon that failed: the other sources keep going.
pub(crate) async fn search_stream_source(
    api: std::sync::Arc<ApiState>,
    source: UsenetStreamTarget,
    emit: &mut (dyn FnMut(nuvio_engines::usenet::service::UsenetGroup) + Send),
) {
    use nuvio_engines::usenet::service::{UsenetGroup, UsenetSearchParams};
    use nuvio_engines::usenet::streams::{BUILT_IN_USENET_GROUP_ID, BUILT_IN_USENET_GROUP_NAME};
    let Some(platform) = crate::usenet_platform::shared() else {
        return;
    };
    let params = UsenetSearchParams {
        content_type: source.kind.clone(),
        video_id: source.video_id.clone(),
        season: source.season,
        episode: source.episode,
        group_name: BUILT_IN_USENET_GROUP_NAME.to_owned(),
        group_id: BUILT_IN_USENET_GROUP_ID.to_owned(),
        content_id: source.content_id.clone(),
    };
    let mut last: Option<UsenetGroup> = None;
    let mut failures: Vec<String> = Vec::new();
    platform
        .search(api, &source.config, &params, &mut |update| {
            if let Some(failure) = update.failure {
                failures.push(failure);
            }
            if let Some(group) = update.group {
                let error = failures
                    .first()
                    .filter(|_| group.streams.is_empty() && !group.is_loading)
                    .cloned();
                last = Some(group.clone());
                emit(UsenetGroup { error, ..group });
            }
        })
        .await;
    if last.as_ref().is_none_or(|group| group.is_loading) {
        let streams = last.map(|group| group.streams).unwrap_or_default();
        let error = failures.first().filter(|_| streams.is_empty()).cloned();
        emit(UsenetGroup {
            addon_name: BUILT_IN_USENET_GROUP_NAME.to_owned(),
            addon_id: BUILT_IN_USENET_GROUP_ID.to_owned(),
            streams,
            is_loading: false,
            error,
        });
    }
}

/// `UsenetPlayback.arrangeOutcomes(group)`: the built-in group labelled and ordered by how its
/// releases last went; any other group's streams as they are.
pub(crate) fn arrange_outcomes(
    addon_id: &str,
    streams: Vec<nuvio_core::streams::StreamItem>,
) -> Vec<nuvio_core::streams::StreamItem> {
    if addon_id != nuvio_engines::usenet::streams::BUILT_IN_USENET_GROUP_ID
        || streams.is_empty()
        || !is_supported()
    {
        return streams;
    }
    let Some(platform) = crate::usenet_platform::shared() else {
        return streams;
    };
    let available_first = with_runtime(|runtime| runtime.state.sources.available_first);
    let unplayable = platform.unplayable();
    nuvio_engines::usenet::service::arrange_outcomes(
        &streams,
        &|stream| unplayable.contains_stream(stream),
        &|stream| unplayable.played_stream(stream),
        available_first,
        &|stream| unplayable.sibling_stream(stream),
    )
}

/// `UsenetStreamSource.create(type, videoId, null, null) != null`: built-in Usenet is on, set up
/// and can search this title.
pub(crate) fn stream_source_available(api: &ApiState, content_type: &str, video_id: &str) -> bool {
    is_supported()
        && sources(api).ready()
        && nuvio_engines::usenet::streams::can_search(content_type, video_id, None, None)
}

pub(crate) fn ui_state(api: &ApiState) -> UsenetUiState {
    ensure_loaded(api);
    with_runtime(|runtime| UsenetUiState {
        supported: is_supported(),
        nuvio_user_agent: nuvio_engines::usenet::model::nuvio_user_agent(),
        ..runtime.state.clone()
    })
}

/// `UsenetRepository.updateSources`: applies `change` to the active profile's sources and stores
/// the result. The error is the validation message, which names no credential.
pub(crate) fn update_sources(
    api: &ApiState,
    change: impl FnOnce(UsenetSourceConfiguration) -> UsenetSourceConfiguration,
) -> Result<UsenetSourceConfiguration, String> {
    ensure_loaded(api);
    let current = with_runtime(|runtime| runtime.state.clone());
    if !current.loaded || current.profile_id != api.profile() {
        return Err("Usenet sources are not loaded".into());
    }
    let updated = change(current.sources).normalized();
    UsenetStorage::new(api).save_sources(current.profile_id, &updated)?;
    know_providers(&updated);
    with_runtime(|runtime| {
        if runtime.state.profile_id == current.profile_id {
            runtime.state.sources = updated.clone();
            runtime.state.error = false;
        }
    });
    Ok(updated)
}

/// `UsenetRepository.updateEngineSettings`.
pub(crate) fn update_engine_settings(
    api: &ApiState,
    change: impl FnOnce(UsenetConfiguration) -> UsenetConfiguration,
) {
    ensure_loaded(api);
    let updated = change(with_runtime(|runtime| runtime.state.engine.clone())).sanitized();
    match UsenetStorage::new(api).save_engine_settings(&updated) {
        Ok(()) => with_runtime(|runtime| runtime.state.engine = updated),
        Err(error) => log::warn!("Could not save Usenet engine settings: {error}"),
    }
}

/// `UsenetRepository.load`.
fn load(api: &ApiState) {
    let profile_id = api.profile();
    let storage = UsenetStorage::new(api);
    let engine = storage.engine_settings();
    let state = match storage.sources(profile_id) {
        Ok(sources) => {
            know_providers(&sources);
            UsenetUiState {
                profile_id,
                sources,
                engine,
                loaded: true,
                ..Default::default()
            }
        }
        Err(error) => {
            // Never overwrite stored credentials that could not be read.
            log::warn!("Could not read Usenet sources: {error}");
            UsenetUiState {
                profile_id,
                engine,
                error: true,
                ..Default::default()
            }
        }
    };
    with_runtime(|runtime| {
        runtime.state = state;
        runtime.has_loaded = true;
        runtime.loaded_session = Some(api.session_id());
    });
}

/// Keeps a provider's server and account and an indexer's server and key out of the log file:
/// engine and network errors name them in free text (LOG-07).
pub(crate) fn hide_from_log(providers: &[UsenetProvider], indexers: &[UsenetIndexer]) {
    use nuvio_net::log_privacy::{Private, protect, protect_server_url};
    for provider in providers {
        protect(Private::Server, &provider.host);
        protect(Private::User, &provider.username);
        protect(Private::Secret, &provider.password);
        // As the engine is given them: percent-encoded.
        protect_server_url(&provider.server_url());
    }
    for indexer in indexers {
        protect_server_url(&indexer.api_url);
        protect(Private::Secret, &indexer.api_key);
    }
}

/// `sourceStats.knowProviders`: the statistics learn the providers' server URLs, so engine
/// reports, which name servers by URL, count for them.
fn know_providers(sources: &UsenetSourceConfiguration) {
    hide_from_log(&sources.providers, &sources.indexers);
    if let Some(platform) = crate::usenet_platform::shared() {
        use nuvio_engines::usenet::stats_models::UsenetStatsRecorder;
        platform.source_stats().know_providers(&sources.providers);
    }
}

fn emit_state(app: &AppHandle, state: &UsenetUiState) {
    let _ = app.emit(EVENT_USENET_STATE, state);
}

// ---- Commands ----

/// The active profile's Usenet state, for the settings screens.
#[tauri::command]
pub async fn usenet_state(shell: State<'_, Shell>) -> Result<UsenetUiState, String> {
    let api = shell.active().ok_or("No active account")?;
    Ok(ui_state(&api))
}

/// Replaces the active profile's sources; the error is the validation message.
#[tauri::command]
pub async fn usenet_save_sources(
    app: AppHandle,
    shell: State<'_, Shell>,
    sources: UsenetSourceConfiguration,
) -> Result<UsenetUiState, String> {
    let api = shell.active().ok_or("No active account")?;
    if !is_supported() {
        return Err("Usenet is not available on this computer".into());
    }
    update_sources(&api, |_| sources)?;
    let state = ui_state(&api);
    emit_state(&app, &state);
    Ok(state)
}

/// Replaces the device's engine settings (sanitized as upstream does).
#[tauri::command]
pub async fn usenet_save_engine_settings(
    app: AppHandle,
    shell: State<'_, Shell>,
    engine: UsenetConfiguration,
) -> Result<UsenetUiState, String> {
    let api = shell.active().ok_or("No active account")?;
    if !is_supported() {
        return Err("Usenet is not available on this computer".into());
    }
    update_engine_settings(&api, |_| engine);
    // `UsenetPlatform.saveEngineSettings` → `sidecar.settingsChanged()`.
    if let Some(platform) = crate::usenet_platform::shared() {
        drop(platform.sidecar().settings_changed());
    }
    let state = ui_state(&api);
    emit_state(&app, &state);
    Ok(state)
}

#[cfg(test)]
pub(crate) fn reset_for_tests() {
    *runtime() = None;
}

#[cfg(test)]
mod tests {
    use super::*;
    use nuvio_net::{HttpClient, ImageCache, NetConfig};
    use nuvio_storage::Database;
    use std::sync::Arc;

    /// The repository is process-wide, as upstream's object is: its tests run one at a time.
    pub(crate) static SERIAL: Mutex<()> = Mutex::new(());

    fn state(root: &std::path::Path) -> ApiState {
        let database = Arc::new(Database::open(&root.join("nuvio.db")).unwrap());
        let http = HttpClient::new(NetConfig::default()).unwrap();
        let images = ImageCache::new(http.clone(), root.join("images"), 1024).unwrap();
        ApiState::new(database, http, images)
    }

    fn configured() -> UsenetSourceConfiguration {
        UsenetSourceConfiguration {
            enabled: true,
            providers: vec![UsenetProvider {
                name: "Provider".into(),
                host: "news.invalid".into(),
                username: "user".into(),
                password: "secret".into(),
                priority: 2,
                ..Default::default()
            }],
            indexers: vec![UsenetIndexer {
                name: "Indexer".into(),
                api_url: "https://indexer.invalid".into(),
                api_key: "key".into(),
                api_path: "/api".into(),
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    #[test]
    fn sources_are_per_profile_and_validated_before_they_are_stored() {
        let _serial = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
        if !is_supported() {
            return;
        }
        reset_for_tests();
        let dir = tempfile::tempdir().unwrap();
        let api = state(dir.path());
        assert!(ui_state(&api).loaded);
        assert_eq!(sources(&api), UsenetSourceConfiguration::default());
        let saved = update_sources(&api, |_| configured()).unwrap();
        assert!(saved.ready());
        // A second profile starts empty; the first keeps its sources.
        api.set_profile(2, 2);
        on_profile_changed(&api);
        assert_eq!(sources(&api), UsenetSourceConfiguration::default());
        api.set_profile(1, 1);
        on_profile_changed(&api);
        assert_eq!(sources(&api), saved);
        // An invalid change is refused with its message and changes nothing.
        let error = update_sources(&api, |mut config| {
            config.providers[0].host = "nntps://news.invalid".into();
            config
        })
        .unwrap_err();
        assert_eq!(error, "Enter a server host without a URL or port");
        assert_eq!(sources(&api), saved);
        // Deleting the profile removes its credentials from this device.
        remove_profile(&api, 1);
        assert_eq!(sources(&api), UsenetSourceConfiguration::default());
        reset_for_tests();
    }

    /// LOG-07: from the moment the sources are saved or read, their servers, accounts and keys
    /// never reach the log in free text.
    #[test]
    fn stored_sources_are_hidden_from_the_log() {
        let _serial = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
        if !is_supported() {
            return;
        }
        reset_for_tests();
        let dir = tempfile::tempdir().unwrap();
        let api = state(dir.path());
        assert!(ui_state(&api).loaded);
        update_sources(&api, |_| {
            let mut sources = configured();
            sources.providers[0].host = "news-hidden.example".into();
            sources.providers[0].username = "Jane+Hidden".into();
            sources.providers[0].password = "pass/hidden 1".into();
            sources.indexers[0].api_url = "https://indexer-hidden.example/path".into();
            sources.indexers[0].api_key = "hiddenkey".into();
            sources
        })
        .unwrap();
        let line = crate::logging::redact_line(
            "server-1: dial tcp: lookup news-hidden.example: no such host; jane+hidden, Jane%2BHidden, \
             pass/hidden 1; indexer-hidden.example refused hiddenkey",
        );
        assert_eq!(
            line,
            "server-1: dial tcp: lookup <server>: no such host; <user>, <user>, <secret>; <server> refused <secret>"
        );
        reset_for_tests();
    }

    #[test]
    fn unreadable_sources_are_never_overwritten() {
        let _serial = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
        if !is_supported() {
            return;
        }
        reset_for_tests();
        let dir = tempfile::tempdir().unwrap();
        let api = state(dir.path());
        api.store_set(&crate::usenet_storage::sources_key(1), "{not json")
            .unwrap();
        let state = ui_state(&api);
        assert!(state.error && !state.loaded);
        assert_eq!(
            update_sources(&api, |_| configured()).unwrap_err(),
            "Usenet sources are not loaded"
        );
        assert_eq!(
            api.store_get(&crate::usenet_storage::sources_key(1))
                .unwrap()
                .as_deref(),
            Some("{not json")
        );
        reset_for_tests();
    }

    #[test]
    fn engine_settings_are_device_wide_and_an_account_reset_clears_the_sources() {
        let _serial = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
        if !is_supported() {
            return;
        }
        reset_for_tests();
        let dir = tempfile::tempdir().unwrap();
        let api = state(dir.path());
        update_engine_settings(&api, |engine| UsenetConfiguration {
            read_ahead: 9999,
            prefetch_results: true,
            ..engine
        });
        assert_eq!(engine_settings(&api).read_ahead, 512);
        api.set_profile(3, 3);
        on_profile_changed(&api);
        assert!(engine_settings(&api).prefetch_results);
        update_sources(&api, |_| configured()).unwrap();
        clear_local_state(Some(&api));
        // `UsenetPlatform.clearAll` keeps the engine settings; the sources are gone.
        assert!(engine_settings(&api).prefetch_results);
        assert_eq!(sources(&api), UsenetSourceConfiguration::default());
        reset_for_tests();
    }
    /// RUS-04: a built-in release reaches the webview with neither the provider password nor the
    /// indexer key, comes back complete, and other releases pass unchanged.
    #[test]
    fn built_in_releases_cross_the_webview_without_credentials() {
        use nuvio_core::streams::StreamItem;
        use nuvio_engines::usenet::streams::{BUILT_IN_USENET_GROUP_ID, BUILT_IN_USENET_GROUP_NAME};

        let mut sources = configured();
        sources.providers[0].password = "provider-secret-1".into();
        sources.indexers[0].api_key = "INDEXERKEY12345".into();
        let release = StreamItem {
            name: Some("1080p".into()),
            title: Some("A.Movie.2020.1080p.WEB-DL-GRP".into()),
            addon_name: BUILT_IN_USENET_GROUP_NAME.into(),
            addon_id: BUILT_IN_USENET_GROUP_ID.into(),
            nzb_url: Some("https://indexer.invalid/api?t=get&id=1&apikey=INDEXERKEY12345".into()),
            nzb_servers: sources.servers(),
            ..Default::default()
        };
        assert!(release.nzb_servers[0].contains("provider-secret-1"));

        let sent = release_for_webview(release.clone(), &sources);
        let payload = serde_json::to_string(&sent).unwrap();
        assert!(!payload.contains("provider-secret-1"), "{payload}");
        assert!(!payload.contains("INDEXERKEY12345"), "{payload}");
        assert!(sent.nzb_servers.is_empty());
        assert_eq!(
            sent.nzb_url.as_deref(),
            Some(
                format!(
                    "https://indexer.invalid/api?t=get&id=1&apikey={{indexer-key:{}}}",
                    sources.indexers[0].id
                )
                .as_str()
            )
        );
        // Still a Usenet release for the screens (`isUsenet`).
        assert!(sent.is_usenet());

        // Back from the webview: what the engine, the fallback and the outcomes need again.
        assert_eq!(release_from_webview(sent.clone(), &sources), release);
        // The player's own lists already hold complete releases: unchanged.
        assert_eq!(release_from_webview(release.clone(), &sources), release);

        // An addon's release keeps the servers and link the addon gave it.
        let addon = StreamItem {
            addon_name: "Addon".into(),
            addon_id: "addon:example".into(),
            ..release.clone()
        };
        assert_eq!(release_for_webview(addon.clone(), &sources), addon);
        assert_eq!(release_from_webview(addon.clone(), &sources), addon);
    }

    /// RUS-04: the list helpers use the active profile's stored sources.
    #[test]
    fn search_results_reach_the_webview_without_credentials() {
        use nuvio_core::streams::StreamItem;
        use nuvio_engines::usenet::streams::{BUILT_IN_USENET_GROUP_ID, BUILT_IN_USENET_GROUP_NAME};

        let _serial = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
        if !is_supported() {
            return;
        }
        reset_for_tests();
        let dir = tempfile::tempdir().unwrap();
        let api = state(dir.path());
        assert!(ui_state(&api).loaded);
        let saved = update_sources(&api, |_| {
            let mut sources = configured();
            sources.providers[0].password = "provider-secret-2".into();
            sources.indexers[0].api_key = "INDEXERKEY67890".into();
            sources
        })
        .unwrap();
        let release = StreamItem {
            title: Some("A.Show.S01E01.1080p.WEB-DL-GRP".into()),
            addon_name: BUILT_IN_USENET_GROUP_NAME.into(),
            addon_id: BUILT_IN_USENET_GROUP_ID.into(),
            nzb_url: Some("https://indexer.invalid/getnzb/2.nzb?r=INDEXERKEY67890".into()),
            nzb_servers: saved.servers(),
            ..Default::default()
        };
        let sent = releases_for_webview(&api, vec![release.clone()]);
        let payload = serde_json::to_string(&sent).unwrap();
        assert!(
            !payload.contains("provider-secret-2") && !payload.contains("INDEXERKEY67890"),
            "{payload}"
        );
        assert_eq!(releases_from_webview(&api, sent), vec![release]);
        reset_for_tests();
    }
}
