//! Plugin repository/storage shell (`PluginRepository` + `PluginPlatform.desktop`).
//!
//! Slice 2: profile-scoped storage, manifest/repository fetch, install/refresh/toggles.
//! The QuickJS runtime and provider execution are a later slice. Never logs scraper URLs/keys.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use nuvio_core::plugins::{
    AddPluginRepositoryResult, PluginManifestError, PluginManifestScraper, PluginRepositoryItem,
    PluginScraper, PluginsUiState, StoredPluginsState, dedupe_plugin_manifest_urls,
    is_plugin_repository_refresh_due, normalize_plugin_manifest_url, parse_plugin_manifest,
};
use nuvio_core::streams::{StreamBehaviorHints, StreamItem, StreamProxyHeaders, StreamSubtitle};
use nuvio_sync::{Accounts, PluginPushItem, PluginRow};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::sync::Mutex;

use crate::auth::{ActiveApi, Shell as AuthShell};

pub const EVENT_PLUGINS: &str = "plugins-state";

pub trait PluginStore {
    fn get(&self, key: &str) -> Option<String>;
    fn set(&self, key: &str, value: &str) -> bool;
    fn has(&self, key: &str) -> bool;
}

impl PluginStore for crate::api::ApiState {
    fn get(&self, key: &str) -> Option<String> {
        self.store_get(key).ok().flatten()
    }

    fn set(&self, key: &str, value: &str) -> bool {
        self.store_set(key, value).is_ok()
    }

    fn has(&self, key: &str) -> bool {
        self.store_get(key).ok().flatten().is_some()
    }
}

impl<T: PluginStore + ?Sized> PluginStore for Arc<T> {
    fn get(&self, key: &str) -> Option<String> {
        (**self).get(key)
    }

    fn set(&self, key: &str, value: &str) -> bool {
        (**self).set(key, value)
    }

    fn has(&self, key: &str) -> bool {
        (**self).has(key)
    }
}

pub fn plugin_state_key(profile_id: i32) -> String {
    nuvio_core::plugins::stored_plugin_state_key(profile_id)
}

pub fn plugin_code_key(profile_id: i32, scraper_id: &str) -> String {
    let digest = Sha256::digest(scraper_id.as_bytes());
    let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("scraper_code_{profile_id}_{hex}")
}

#[allow(dead_code)] // runtime slice will read/write provider settings.
pub fn plugin_scraper_settings_key(scraper_id: &str) -> String {
    format!("settings_{scraper_id}")
}

/// `PluginPlatform.desktop.currentPluginPlatformTags`: desktop, jvm and the host OS tag.
pub fn current_plugin_platform_tags() -> Vec<String> {
    let os_tag = match std::env::consts::OS {
        "macos" => Some("macos"),
        "windows" => Some("windows"),
        "linux" => Some("linux"),
        _ => None,
    };
    let mut tags = vec!["desktop".to_owned(), "jvm".to_owned()];
    if let Some(tag) = os_tag {
        tags.push(tag.to_owned());
    }
    tags
}

/// `resolveEffectiveProfileId` / `effectiveProfileId` (`PluginRepository.kt:682-686`).
pub fn effective_plugin_profile_id(profile_index: i32, profile: Option<&nuvio_sync::NuvioProfile>) -> i32 {
    nuvio_core::plugins::effective_plugin_profile(
        profile_index,
        profile.is_some_and(|p| !p.id.is_empty()),
        profile.is_some_and(|p| p.uses_primary_plugins),
    )
}

pub fn save_scraper_code(
    store: &impl PluginStore,
    profile_id: i32,
    scraper_id: &str,
    code: &str,
    overwrite: bool,
) -> bool {
    let key = plugin_code_key(profile_id, scraper_id);
    if !overwrite && store.has(&key) {
        return true;
    }
    store.set(&key, code)
}

pub fn load_scraper_code(store: &impl PluginStore, profile_id: i32, scraper_id: &str) -> Option<String> {
    store.get(&plugin_code_key(profile_id, scraper_id))
}

pub fn save_plugin_state(store: &impl PluginStore, profile_id: i32, state: &PluginsUiState) {
    if let Ok(payload) = serde_json::to_string(&state.to_stored()) {
        store.set(&plugin_state_key(profile_id), &payload);
    }
}

pub fn load_plugin_state(store: &impl PluginStore, profile_id: i32) -> (PluginsUiState, bool) {
    let stored = store
        .get(&plugin_state_key(profile_id))
        .and_then(|raw| serde_json::from_str::<StoredPluginsState>(raw.trim()).ok());
    PluginsUiState::restore(stored, |scraper_id| {
        load_scraper_code(store, profile_id, scraper_id)
    })
}

pub fn should_refresh_repository(
    repository: &PluginRepositoryItem,
    scrapers: &[PluginScraper],
    now_epoch_ms: i64,
) -> bool {
    is_plugin_repository_refresh_due(repository.last_updated, now_epoch_ms)
        || (scrapers
            .iter()
            .filter(|scraper| scraper.repository_url == repository.manifest_url)
            .count() as i32)
            < repository.scraper_count
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as i64)
        .unwrap_or(0)
}

fn make_client() -> reqwest::Client {
    reqwest::Client::builder()
        // `httpGetText` runs on the desktop OkHttp client, which names the app (PR #1517).
        .user_agent(nuvio_core::app_user_agent::app_user_agent())
        .referer(false)
        .connect_timeout(std::time::Duration::from_secs(60))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
}

fn manifest_error_key(error: &PluginManifestError) -> String {
    error.message_key().to_owned()
}

async fn http_get_text(client: &reqwest::Client, url: &str) -> Result<String, String> {
    let response = tokio::time::timeout(std::time::Duration::from_secs(60), client.get(url).send())
        .await
        .map_err(|_| "plugins_repository_refresh_failed".to_owned())?
        .map_err(|error| {
            let _ = error.without_url();
            "plugins_repository_refresh_failed".to_owned()
        })?;
    if !response.status().is_success() {
        return Err("plugins_repository_refresh_failed".into());
    }
    response
        .text()
        .await
        .map_err(|_| "plugins_repository_refresh_failed".into())
}

async fn fetch_repository_data(
    client: &reqwest::Client,
    store: &impl PluginStore,
    profile_id: i32,
    manifest_url: &str,
    previous_scrapers: &HashMap<String, PluginScraper>,
) -> Result<(PluginRepositoryItem, Vec<PluginScraper>), String> {
    let payload = http_get_text(client, manifest_url).await?;
    let manifest = parse_plugin_manifest(&payload).map_err(|error| manifest_error_key(&error))?;
    let base_url = manifest_url
        .split('?')
        .next()
        .unwrap_or(manifest_url)
        .strip_suffix("/manifest.json")
        .unwrap_or(manifest_url.split('?').next().unwrap_or(manifest_url));
    let tags = current_plugin_platform_tags();
    let mut scrapers = Vec::new();
    for info in &manifest.scrapers {
        if !info.is_supported_on_platform(&tags) {
            continue;
        }
        let code_url = if info.filename.starts_with("http://") || info.filename.starts_with("https://") {
            info.filename.clone()
        } else {
            format!("{base_url}/{}", info.filename.trim_start_matches('/'))
        };
        let Ok(code) = http_get_text(client, &code_url).await else {
            continue;
        };
        let scraper_id = format!("{}:{}", manifest_url.to_lowercase(), info.id);
        let _ = save_scraper_code(store, profile_id, &scraper_id, &code, true);
        let previous = previous_scrapers.get(&scraper_id);
        let enabled = if !info.enabled {
            false
        } else if let Some(previous) = previous {
            previous.enabled
        } else {
            info.enabled
        };
        scrapers.push(scraper_from_manifest(
            info,
            manifest_url,
            &scraper_id,
            code,
            enabled,
        ));
    }
    let repository = PluginRepositoryItem {
        manifest_url: manifest_url.to_owned(),
        name: manifest.name,
        description: manifest.description,
        version: Some(manifest.version),
        scraper_count: scrapers.len() as i32,
        last_updated: now_ms(),
        is_refreshing: false,
        error_message: None,
    };
    Ok((repository, scrapers))
}

fn scraper_from_manifest(
    info: &PluginManifestScraper,
    manifest_url: &str,
    scraper_id: &str,
    code: String,
    enabled: bool,
) -> PluginScraper {
    PluginScraper {
        id: scraper_id.to_owned(),
        repository_url: manifest_url.to_owned(),
        name: info.name.clone(),
        description: info.description.clone().unwrap_or_default(),
        version: info.version.clone(),
        filename: info.filename.clone(),
        supported_types: info.supported_types.clone(),
        enabled,
        manifest_enabled: info.enabled,
        has_settings: info.has_settings,
        logo: info.logo.clone(),
        content_language: info.content_language.clone().unwrap_or_default(),
        formats: info.formats.clone().or_else(|| info.supported_formats.clone()),
        code,
    }
}

#[derive(Clone)]
pub struct PluginsShell {
    inner: Arc<Mutex<Inner>>,
}

struct Inner {
    profile_id: i32,
    /// `ApiState::session_id` the state was loaded from (a new account session reloads).
    session: u64,
    initialized: bool,
    state: PluginsUiState,
    refreshing: std::collections::HashSet<String>,
}

impl Default for PluginsShell {
    fn default() -> Self {
        Self {
            inner: Arc::new(Mutex::new(Inner {
                profile_id: 1,
                session: 0,
                initialized: false,
                state: PluginsUiState::default(),
                refreshing: std::collections::HashSet::new(),
            })),
        }
    }
}

impl PluginsShell {
    fn handle(&self) -> Self {
        self.clone()
    }

    /// `PluginRepository.clearLocalState` (`LocalAccountDataCleaner.wipe`).
    pub(crate) fn clear_local_state(&self) {
        let inner = Arc::clone(&self.inner);
        tauri::async_runtime::spawn(async move {
            let mut inner = inner.lock().await;
            inner.initialized = false;
            inner.session = 0;
            inner.state = PluginsUiState::default();
            inner.refreshing.clear();
        });
    }
}

async fn resolve_profile(auth: &AuthShell, api: &ActiveApi) -> i32 {
    let active = api.profile();
    let profile_state = match auth.accounts() {
        Ok(accounts) => accounts.profile_state().await.ok(),
        Err(_) => None,
    };
    let profile = profile_state.as_ref().and_then(|state| {
        state
            .profiles
            .iter()
            .find(|profile| profile.profile_index == active)
    });
    effective_plugin_profile_id(active, profile)
}

async fn ensure_loaded(api: &ActiveApi, profile_id: i32, shell: &PluginsShell) -> PluginsUiState {
    let store = api.shared();
    let mut inner = shell.inner.lock().await;
    if inner.initialized && inner.profile_id == profile_id && inner.session == store.session_id() {
        return inner.state.clone();
    }
    inner.profile_id = profile_id;
    inner.session = store.session_id();
    inner.initialized = true;
    inner.refreshing.clear();
    let (state, requires_migration) = load_plugin_state(&*store, profile_id);
    inner.state = state;
    if requires_migration {
        save_plugin_state(&*store, profile_id, &inner.state);
    }
    inner.state.clone()
}

fn emit_state(app: &AppHandle, state: &PluginsUiState) {
    let _ = app.emit(EVENT_PLUGINS, state);
}

/// `PluginRepository.pushToServer` item mapping: all pushed rows are enabled with sort order.
pub fn plugin_push_items(repositories: &[PluginRepositoryItem]) -> Vec<PluginPushItem> {
    repositories
        .iter()
        .enumerate()
        .map(|(index, repository)| PluginPushItem {
            url: repository.manifest_url.clone(),
            name: repository.name.clone(),
            enabled: true,
            sort_order: index as i32,
        })
        .collect()
}

async fn push_to_server(accounts: Arc<Accounts>, profile_id: i32, repositories: Vec<PluginRepositoryItem>) {
    let items = plugin_push_items(&repositories);
    if accounts.push_plugins(profile_id, &items).await.is_err() {
        log::warn!("plugin push failed");
    }
}

fn spawn_push(accounts: Option<Arc<Accounts>>, profile_id: i32, repositories: Vec<PluginRepositoryItem>) {
    if let Some(accounts) = accounts {
        tauri::async_runtime::spawn(async move {
            push_to_server(accounts, profile_id, repositories).await;
        });
    }
}

pub(crate) struct PluginRuntimeGroup {
    pub addon_id: String,
    pub addon_name: String,
    pub scrapers: Vec<PluginScraper>,
}

fn repository_fallback_label(manifest_url: &str) -> String {
    let without_query = manifest_url.split('?').next().unwrap_or(manifest_url);
    let after_scheme = without_query
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(without_query);
    let host = after_scheme.split('/').next().unwrap_or("");
    if !host.is_empty() {
        return host.to_owned();
    }
    without_query
        .split('/')
        .rfind(|part| !part.is_empty())
        .unwrap_or(manifest_url)
        .to_owned()
}

fn plugin_provider_groups(state: &PluginsUiState, kind: &str) -> Vec<PluginRuntimeGroup> {
    if !nuvio_core::app_feature_policy::DESKTOP.plugins_enabled || !state.plugins_enabled {
        return Vec::new();
    }
    let scrapers: Vec<PluginScraper> = state
        .scrapers
        .iter()
        .filter(|scraper| scraper.enabled && scraper.supports_type(kind))
        .cloned()
        .collect();
    if !state.group_streams_by_repository {
        return scrapers
            .into_iter()
            .map(|scraper| PluginRuntimeGroup {
                addon_id: format!("plugin:{}", scraper.id),
                addon_name: scraper.name.clone(),
                scrapers: vec![scraper],
            })
            .collect();
    }
    let repository_names: HashMap<String, String> = state
        .repositories
        .iter()
        .map(|repository| (repository.manifest_url.clone(), repository.name.clone()))
        .collect();
    let mut grouped: Vec<(String, Vec<PluginScraper>)> = Vec::new();
    for scraper in scrapers {
        if let Some((_, list)) = grouped.iter_mut().find(|(url, _)| url == &scraper.repository_url) {
            list.push(scraper);
        } else {
            grouped.push((scraper.repository_url.clone(), vec![scraper]));
        }
    }
    let mut groups: Vec<PluginRuntimeGroup> = grouped
        .into_iter()
        .map(|(repository_url, mut list)| {
            list.sort_by_key(|scraper| scraper.name.to_lowercase());
            let name = repository_names
                .get(&repository_url)
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| repository_fallback_label(&repository_url));
            PluginRuntimeGroup {
                addon_id: format!("plugin-repo:{}", repository_url.to_lowercase()),
                addon_name: name,
                scrapers: list,
            }
        })
        .collect();
    groups.sort_by(|left, right| {
        left.addon_name
            .to_lowercase()
            .cmp(&right.addon_name.to_lowercase())
    });
    groups
}

/// Plugin provider groups for the player next-episode search (`toPluginProviderGroups`).
pub(crate) async fn runtime_plugin_groups(
    app: &AppHandle,
    api: &Arc<crate::api::ApiState>,
    kind: &str,
) -> Vec<PluginRuntimeGroup> {
    let auth = app.state::<AuthShell>();
    let active = ActiveApi::from_shared(Arc::clone(api));
    let started = std::time::Instant::now();
    let profile_id = resolve_profile(&auth, &active).await;
    let resolved = started.elapsed();
    let state = ensure_loaded(&active, profile_id, &app.state::<PluginsShell>()).await;
    let loaded = started.elapsed();
    if loaded >= std::time::Duration::from_millis(50) {
        log::info!(
            target: crate::stream_search::LOG,
            "plugin targets waited {} ms for the profile and {} ms for the plugin state",
            resolved.as_millis(),
            (loaded - resolved).as_millis()
        );
    }
    plugin_provider_groups(&state, kind)
}

fn plugin_result_to_stream_item(
    result: nuvio_core::plugins::PluginRuntimeResult,
    scraper: &PluginScraper,
    addon_name: &str,
    addon_id: &str,
    include_scraper_name_in_subtitle: bool,
) -> StreamItem {
    // `PluginRuntimeResult.toStreamItem` (`StreamFetchSupport.kt:87-138`).
    let mut parts: Vec<String> = Vec::new();
    if include_scraper_name_in_subtitle && !scraper.name.trim().is_empty() {
        parts.push(scraper.name.clone());
    }
    for part in [
        result.quality.as_deref(),
        result.size.as_deref(),
        result.language.as_deref(),
    ] {
        if let Some(value) = part.map(str::trim).filter(|value| !value.is_empty()) {
            parts.push(value.to_owned());
        }
    }
    let description = (!parts.is_empty()).then(|| parts.join(" \u{2022} "));
    let mut request_headers = std::collections::BTreeMap::new();
    if let Some(headers) = result.headers {
        for (key, value) in headers {
            let key = key.trim();
            let value = value.trim();
            if key.is_empty() || value.is_empty() || key.eq_ignore_ascii_case("range") {
                continue;
            }
            request_headers.insert(key.to_owned(), value.to_owned());
        }
    }
    let has_headers = !request_headers.is_empty();
    let external_subtitles = result
        .subtitles
        .unwrap_or_default()
        .into_iter()
        .map(|subtitle| StreamSubtitle {
            url: subtitle.url,
            language: subtitle.language,
            name: subtitle.name,
            headers: subtitle.headers,
        })
        .collect();
    let source_name = scraper.name.clone();
    let proxy_headers = if has_headers {
        Some(StreamProxyHeaders {
            request: Some(request_headers),
            response: None,
        })
    } else {
        None
    };
    StreamItem {
        name: Some(result.name.unwrap_or_else(|| result.title.clone())),
        // Upstream does not pass `title` for plugin results.
        title: None,
        description,
        url: Some(result.url),
        info_hash: result.info_hash,
        source_name: Some(source_name),
        addon_name: addon_name.to_owned(),
        addon_id: addon_id.to_owned(),
        // `scraper.logo?.trim()?.takeIf { isNotEmpty() }`: each provider keeps its manifest logo,
        // in a repository group too (PR #3053).
        addon_logo: scraper
            .logo
            .as_deref()
            .map(str::trim)
            .filter(|logo| !logo.is_empty())
            .map(str::to_owned),
        stream_type: nuvio_core::streams::normalize_stream_type(result.kind.as_deref()),
        behavior_hints: StreamBehaviorHints {
            not_web_ready: has_headers,
            proxy_headers,
            clear_keys: result.clear_keys,
            ..StreamBehaviorHints::default()
        },
        external_subtitles,
        ..StreamItem::default()
    }
}

/// `List<StreamItem>.sortedForGroupedDisplay` (`StreamFetchSupport.kt:141-148`), called when
/// plugin completions merge (`StreamsRepository.kt:485`, `PlayerStreamsRepository.kt:428`).
pub(crate) fn sorted_for_grouped_display(mut streams: Vec<StreamItem>) -> Vec<StreamItem> {
    streams.sort_by_cached_key(|stream| {
        (
            stream.source_name.as_deref().unwrap_or_default().to_lowercase(),
            stream
                .name
                .as_deref()
                .filter(|name| !name.trim().is_empty())
                .unwrap_or("Stream")
                .to_lowercase(),
            stream.description.as_deref().unwrap_or_default().to_lowercase(),
        )
    });
    streams
}

/// `PluginRepository.executeScraper` + `toStreamItem` for one scraper of a source search
/// (`StreamSearchSessions.kt:280-320`), the way `plugins_execute_scraper` runs it for the Streams
/// screen: the content id resolved to a TMDB id first.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn execute_scraper_streams(
    api: &Arc<crate::api::ApiState>,
    scraper: &PluginScraper,
    addon_name: &str,
    addon_id: &str,
    kind: &str,
    video_id: &str,
    season: Option<i32>,
    episode: Option<i32>,
) -> Vec<StreamItem> {
    let content_id = nuvio_core::plugins::plugin_content_id(video_id, season, episode);
    let js_type = nuvio_core::plugins::js_plugin_media_type(
        &nuvio_core::plugins::normalize_plugin_type(kind),
        &scraper.supported_types,
        season,
        episode,
    );
    let tmdb_key = crate::tmdb::load(api)
        .effective_api_key(crate::tmdb::bundled_api_key())
        .to_owned();
    let trimmed = content_id.trim();
    let resolved_tmdb_id = if trimmed.is_empty() {
        content_id.clone()
    } else {
        api.tmdb
            .ids()
            .ensure_tmdb_id(&tmdb_key, trimmed, kind, None)
            .await
            .unwrap_or_else(|| trimmed.to_owned())
    };
    let settings = PluginStore::get(&**api, &plugin_scraper_settings_key(&scraper.id));
    nuvio_engines::plugins::execute_plugin(
        scraper.code.clone(),
        resolved_tmdb_id,
        js_type,
        season,
        episode,
        scraper.id.clone(),
        settings,
        Some(tmdb_key),
    )
    .await
    .into_iter()
    // `StreamSearchSessions.kt:297-303` passes includeScraperNameInSubtitle = false.
    .map(|result| plugin_result_to_stream_item(result, scraper, addon_name, addon_id, false))
    .collect()
}

/// `PluginRepository.pullFromServer` state merge: replace repositories with deduped server order,
/// preserve enabled/group flags, drop scrapers of removed repos and mark new/due repos refreshing.
pub fn apply_pulled_plugin_rows(
    state: &PluginsUiState,
    rows: &[PluginRow],
    now_epoch_ms: i64,
) -> PluginsUiState {
    let urls = dedupe_plugin_manifest_urls(&rows.iter().map(|row| row.url.clone()).collect::<Vec<_>>());
    let existing_by_url: HashMap<String, &PluginRepositoryItem> = state
        .repositories
        .iter()
        .map(|repository| (repository.manifest_url.clone(), repository))
        .collect();
    let repositories = urls
        .iter()
        .map(|url| {
            if let Some(existing) = existing_by_url.get(url) {
                let should_refresh = should_refresh_repository(existing, &state.scrapers, now_epoch_ms);
                PluginRepositoryItem {
                    is_refreshing: should_refresh,
                    error_message: if should_refresh {
                        None
                    } else {
                        existing.error_message.clone()
                    },
                    ..(*existing).clone()
                }
            } else {
                PluginRepositoryItem {
                    manifest_url: url.clone(),
                    name: url
                        .split('?')
                        .next()
                        .unwrap_or(url)
                        .rsplit('/')
                        .next()
                        .unwrap_or("")
                        .to_owned(),
                    description: None,
                    version: None,
                    scraper_count: 0,
                    last_updated: 0,
                    is_refreshing: true,
                    error_message: None,
                }
            }
        })
        .collect();
    let scrapers = state
        .scrapers
        .iter()
        .filter(|scraper| urls.contains(&scraper.repository_url))
        .cloned()
        .collect();
    PluginsUiState {
        plugins_enabled: state.plugins_enabled,
        group_streams_by_repository: state.group_streams_by_repository,
        repositories,
        scrapers,
    }
}

/// `SyncManager.pullPlugins` → `PluginRepository.pullFromServer`: replace local repos from the
/// server rows then refresh the ones flagged `isRefreshing` (pushAfterRefresh = false).
pub(crate) async fn pull_plugins_from_server(
    app: &AppHandle,
    accounts: &Accounts,
    api: &Arc<crate::api::ApiState>,
    requested_profile: i32,
) -> Result<bool, String> {
    let profile_state = accounts.profile_state().await.ok();
    let profile = profile_state.as_ref().and_then(|state| {
        state
            .profiles
            .iter()
            .find(|profile| profile.profile_index == requested_profile)
    });
    let profile_id = effective_plugin_profile_id(requested_profile, profile);
    let rows = accounts
        .pull_plugin_rows(profile_id)
        .await
        .map_err(|_| "plugins pull failed".to_owned())?;
    let active = ActiveApi::from_shared(Arc::clone(api));
    let shell = app.state::<PluginsShell>();
    let current = ensure_loaded(&active, profile_id, &shell).await;
    let next = apply_pulled_plugin_rows(&current, &rows, now_ms());
    let refreshing: Vec<String> = next
        .repositories
        .iter()
        .filter(|repository| repository.is_refreshing)
        .map(|repository| repository.manifest_url.clone())
        .collect();
    {
        let mut inner = shell.inner.lock().await;
        if inner.profile_id == profile_id && inner.session == api.session_id() {
            inner.state = next.clone();
            save_plugin_state(api, profile_id, &inner.state);
        }
    }
    emit_state(app, &next);
    for manifest_url in refreshing {
        spawn_refresh(
            app.clone(),
            Arc::clone(api),
            profile_id,
            shell.handle(),
            manifest_url,
            false,
            None,
        );
    }
    Ok(false)
}

#[tauri::command]
pub async fn plugins_state(
    app: AppHandle,
    api: ActiveApi,
    auth: State<'_, AuthShell>,
    shell: State<'_, PluginsShell>,
) -> Result<PluginsUiState, String> {
    let profile_id = resolve_profile(&auth, &api).await;
    let state = ensure_loaded(&api, profile_id, &shell).await;
    // Refresh due/count-mismatched repositories when (re)loading this profile.
    let due: Vec<String> = state
        .repositories
        .iter()
        .filter(|repository| should_refresh_repository(repository, &state.scrapers, now_ms()))
        .map(|repository| repository.manifest_url.clone())
        .collect();
    for manifest_url in due {
        spawn_refresh(
            app.clone(),
            api.shared(),
            profile_id,
            shell.handle(),
            manifest_url,
            false,
            None,
        );
    }
    Ok(state)
}

#[tauri::command]
pub async fn plugins_add_repository(
    app: AppHandle,
    api: ActiveApi,
    auth: State<'_, AuthShell>,
    shell: State<'_, PluginsShell>,
    raw_url: String,
) -> Result<AddPluginRepositoryResult, String> {
    let profile_id = resolve_profile(&auth, &api).await;
    let _ = ensure_loaded(&api, profile_id, &shell).await;
    let manifest_url = match normalize_plugin_manifest_url(&raw_url) {
        Ok(url) => url,
        Err(key) => return Ok(AddPluginRepositoryResult::Error(key.to_owned())),
    };
    {
        let inner = shell.inner.lock().await;
        if inner
            .state
            .repositories
            .iter()
            .any(|repository| repository.manifest_url == manifest_url)
        {
            return Ok(AddPluginRepositoryResult::Error(
                "plugins_repository_already_installed".into(),
            ));
        }
    }
    let previous: HashMap<String, PluginScraper> = {
        let inner = shell.inner.lock().await;
        inner
            .state
            .scrapers
            .iter()
            .map(|scraper| (scraper.id.clone(), scraper.clone()))
            .collect()
    };
    let store = api.shared();
    let client = make_client();
    match fetch_repository_data(&client, &*store, profile_id, &manifest_url, &previous).await {
        Ok((repository, scrapers)) => {
            let state = {
                let mut inner = shell.inner.lock().await;
                if inner.profile_id == profile_id {
                    inner.state.repositories.push(repository.clone());
                    inner
                        .state
                        .scrapers
                        .retain(|scraper| scraper.repository_url != manifest_url);
                    inner.state.scrapers.extend(scrapers);
                    save_plugin_state(&*store, profile_id, &inner.state);
                }
                inner.state.clone()
            };
            emit_state(&app, &state);
            spawn_push(auth.accounts().ok(), profile_id, state.repositories.clone());
            Ok(AddPluginRepositoryResult::Success(repository))
        }
        Err(error_key) => Ok(AddPluginRepositoryResult::Error(error_key)),
    }
}

#[tauri::command]
pub async fn plugins_remove_repository(
    app: AppHandle,
    api: ActiveApi,
    auth: State<'_, AuthShell>,
    shell: State<'_, PluginsShell>,
    manifest_url: String,
) -> Result<PluginsUiState, String> {
    let profile_id = resolve_profile(&auth, &api).await;
    let _ = ensure_loaded(&api, profile_id, &shell).await;
    let state = {
        let mut inner = shell.inner.lock().await;
        inner
            .state
            .repositories
            .retain(|repository| repository.manifest_url != manifest_url);
        inner
            .state
            .scrapers
            .retain(|scraper| scraper.repository_url != manifest_url);
        save_plugin_state(&api.shared(), profile_id, &inner.state);
        inner.state.clone()
    };
    emit_state(&app, &state);
    spawn_push(auth.accounts().ok(), profile_id, state.repositories.clone());
    Ok(state)
}

#[tauri::command]
pub async fn plugins_refresh_repository(
    app: AppHandle,
    api: ActiveApi,
    auth: State<'_, AuthShell>,
    shell: State<'_, PluginsShell>,
    manifest_url: String,
    push_after_refresh: Option<bool>,
) -> Result<PluginsUiState, String> {
    let profile_id = resolve_profile(&auth, &api).await;
    let state = ensure_loaded(&api, profile_id, &shell).await;
    if state
        .repositories
        .iter()
        .any(|repository| repository.manifest_url == manifest_url)
    {
        spawn_refresh(
            app.clone(),
            api.shared(),
            profile_id,
            shell.handle(),
            manifest_url,
            push_after_refresh.unwrap_or(false),
            auth.accounts().ok(),
        );
    }
    Ok(state)
}

#[tauri::command]
pub async fn plugins_refresh_all(
    app: AppHandle,
    api: ActiveApi,
    auth: State<'_, AuthShell>,
    shell: State<'_, PluginsShell>,
) -> Result<PluginsUiState, String> {
    let profile_id = resolve_profile(&auth, &api).await;
    let state = ensure_loaded(&api, profile_id, &shell).await;
    for repository in &state.repositories {
        spawn_refresh(
            app.clone(),
            api.shared(),
            profile_id,
            shell.handle(),
            repository.manifest_url.clone(),
            false,
            None,
        );
    }
    Ok(state)
}

#[tauri::command]
pub async fn plugins_toggle_scraper(
    app: AppHandle,
    api: ActiveApi,
    auth: State<'_, AuthShell>,
    shell: State<'_, PluginsShell>,
    scraper_id: String,
    enabled: bool,
) -> Result<PluginsUiState, String> {
    let profile_id = resolve_profile(&auth, &api).await;
    let _ = ensure_loaded(&api, profile_id, &shell).await;
    let state = {
        let mut inner = shell.inner.lock().await;
        if let Some(scraper) = inner
            .state
            .scrapers
            .iter_mut()
            .find(|scraper| scraper.id == scraper_id)
        {
            scraper.enabled = if scraper.manifest_enabled { enabled } else { false };
        }
        save_plugin_state(&api.shared(), profile_id, &inner.state);
        inner.state.clone()
    };
    emit_state(&app, &state);
    Ok(state)
}

#[tauri::command]
pub async fn plugins_set_enabled(
    app: AppHandle,
    api: ActiveApi,
    auth: State<'_, AuthShell>,
    shell: State<'_, PluginsShell>,
    enabled: bool,
) -> Result<PluginsUiState, String> {
    let profile_id = resolve_profile(&auth, &api).await;
    let _ = ensure_loaded(&api, profile_id, &shell).await;
    let state = {
        let mut inner = shell.inner.lock().await;
        inner.state.plugins_enabled = enabled;
        save_plugin_state(&api.shared(), profile_id, &inner.state);
        inner.state.clone()
    };
    emit_state(&app, &state);
    Ok(state)
}

#[tauri::command]
pub async fn plugins_set_group_streams(
    app: AppHandle,
    api: ActiveApi,
    auth: State<'_, AuthShell>,
    shell: State<'_, PluginsShell>,
    enabled: bool,
) -> Result<PluginsUiState, String> {
    let profile_id = resolve_profile(&auth, &api).await;
    let _ = ensure_loaded(&api, profile_id, &shell).await;
    let state = {
        let mut inner = shell.inner.lock().await;
        inner.state.group_streams_by_repository = enabled;
        save_plugin_state(&api.shared(), profile_id, &inner.state);
        inner.state.clone()
    };
    emit_state(&app, &state);
    Ok(state)
}

/// `PluginRepository.getEnabledScrapersForType`.
pub fn enabled_scrapers_for_type(api: &ActiveApi, profile_id: i32, kind: &str) -> Vec<PluginScraper> {
    let (state, _) = load_plugin_state(&*api.shared(), profile_id);
    state.enabled_scrapers_for_type(kind)
}

#[tauri::command]
pub async fn plugins_enabled_scrapers(
    api: ActiveApi,
    auth: State<'_, AuthShell>,
    shell: State<'_, PluginsShell>,
    kind: String,
) -> Result<Vec<PluginScraper>, String> {
    let profile_id = resolve_profile(&auth, &api).await;
    let _ = ensure_loaded(&api, profile_id, &shell).await;
    Ok(enabled_scrapers_for_type(&api, profile_id, &kind))
}

fn tmdb_api_key(api: &ActiveApi) -> String {
    let shared = api.shared();
    crate::tmdb::load(&shared)
        .effective_api_key(crate::tmdb::bundled_api_key())
        .to_owned()
}

fn scraper_settings(api: &ActiveApi, scraper_id: &str) -> Option<String> {
    PluginStore::get(&*api.shared(), &plugin_scraper_settings_key(scraper_id))
}

/// `PluginRepository.testScraper`: runs the provider against the upstream smoke query (`603`).
#[tauri::command]
pub async fn plugins_test_scraper(
    api: ActiveApi,
    auth: State<'_, AuthShell>,
    shell: State<'_, PluginsShell>,
    scraper_id: String,
) -> Result<Vec<nuvio_core::plugins::PluginRuntimeResult>, String> {
    let profile_id = resolve_profile(&auth, &api).await;
    let state = ensure_loaded(&api, profile_id, &shell).await;
    let scraper = state
        .scrapers
        .iter()
        .find(|scraper| scraper.id == scraper_id)
        .cloned()
        .ok_or_else(|| "plugins_error_provider_not_found".to_owned())?;
    let media_type = if scraper.supports_type("movie") {
        "movie"
    } else {
        "tv"
    };
    let season = (media_type == "tv").then_some(1);
    let episode = (media_type == "tv").then_some(1);
    Ok(nuvio_engines::plugins::execute_plugin(
        scraper.code,
        "603".into(),
        media_type.into(),
        season,
        episode,
        scraper_id.clone(),
        scraper_settings(&api, &scraper_id),
        Some(tmdb_api_key(&api)),
    )
    .await)
}

/// `PluginRepository.executeScraper`.
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn plugins_execute_scraper(
    api: ActiveApi,
    auth: State<'_, AuthShell>,
    shell: State<'_, PluginsShell>,
    scraper_id: String,
    tmdb_id: String,
    media_type: String,
    season: Option<i32>,
    episode: Option<i32>,
) -> Result<Vec<nuvio_core::plugins::PluginRuntimeResult>, String> {
    let profile_id = resolve_profile(&auth, &api).await;
    let state = ensure_loaded(&api, profile_id, &shell).await;
    let scraper = state
        .scrapers
        .iter()
        .find(|scraper| scraper.id == scraper_id)
        .cloned()
        .ok_or_else(|| "plugins_error_provider_not_found".to_owned())?;
    let js_type = nuvio_core::plugins::js_plugin_media_type(
        &nuvio_core::plugins::normalize_plugin_type(&media_type),
        &scraper.supported_types,
        season,
        episode,
    );
    let shared = api.shared();
    let trimmed = tmdb_id.trim();
    let resolved_tmdb_id = if trimmed.is_empty() {
        tmdb_id
    } else {
        let api_key = crate::tmdb::load(&shared)
            .effective_api_key(crate::tmdb::bundled_api_key())
            .to_owned();
        shared
            .tmdb
            .ids()
            .ensure_tmdb_id(&api_key, trimmed, &media_type, None)
            .await
            .unwrap_or_else(|| trimmed.to_owned())
    };
    Ok(nuvio_engines::plugins::execute_plugin(
        scraper.code,
        resolved_tmdb_id,
        js_type,
        season,
        episode,
        scraper_id.clone(),
        scraper_settings(&api, &scraper_id),
        Some(tmdb_api_key(&api)),
    )
    .await)
}

/// `PluginRuntime.getPluginSettingsLayout`.
#[tauri::command]
pub async fn plugins_get_settings_layout(
    api: ActiveApi,
    auth: State<'_, AuthShell>,
    shell: State<'_, PluginsShell>,
    scraper_id: String,
) -> Result<Option<String>, String> {
    let profile_id = resolve_profile(&auth, &api).await;
    let state = ensure_loaded(&api, profile_id, &shell).await;
    let scraper = state
        .scrapers
        .iter()
        .find(|scraper| scraper.id == scraper_id)
        .cloned()
        .ok_or_else(|| "plugins_error_provider_not_found".to_owned())?;
    Ok(
        nuvio_engines::plugins::get_plugin_settings_layout(
            scraper.code,
            scraper_id,
            Some(tmdb_api_key(&api)),
        )
        .await,
    )
}

#[tauri::command]
pub fn plugins_scraper_settings_get(api: ActiveApi, scraper_id: String) -> Result<Option<String>, String> {
    Ok(scraper_settings(&api, &scraper_id))
}

#[tauri::command]
pub fn plugins_scraper_settings_save(
    api: ActiveApi,
    scraper_id: String,
    payload: String,
) -> Result<(), String> {
    api.shared()
        .set(&plugin_scraper_settings_key(&scraper_id), &payload)
        .then_some(())
        .ok_or_else(|| "plugins_repository_install_failed".to_owned())
}

fn spawn_refresh(
    app: AppHandle,
    store: Arc<crate::api::ApiState>,
    profile_id: i32,
    shell: PluginsShell,
    manifest_url: String,
    push_after: bool,
    accounts: Option<Arc<Accounts>>,
) {
    tauri::async_runtime::spawn(async move {
        refresh_repository(app, store, profile_id, shell, manifest_url, push_after, accounts).await;
    });
}

async fn refresh_repository(
    app: AppHandle,
    store: Arc<crate::api::ApiState>,
    profile_id: i32,
    shell: PluginsShell,
    manifest_url: String,
    push_after: bool,
    accounts: Option<Arc<Accounts>>,
) {
    {
        let mut inner = shell.inner.lock().await;
        if inner.profile_id != profile_id {
            return;
        }
        if !inner.refreshing.insert(manifest_url.clone()) {
            return;
        }
        if let Some(repository) = inner
            .state
            .repositories
            .iter_mut()
            .find(|repository| repository.manifest_url == manifest_url)
        {
            repository.is_refreshing = true;
            repository.error_message = None;
        }
        let state = inner.state.clone();
        emit_state(&app, &state);
    }
    let previous: HashMap<String, PluginScraper> = {
        let inner = shell.inner.lock().await;
        inner
            .state
            .scrapers
            .iter()
            .map(|scraper| (scraper.id.clone(), scraper.clone()))
            .collect()
    };
    let client = make_client();
    let result = fetch_repository_data(&client, &*store, profile_id, &manifest_url, &previous).await;
    let (state, pushed_repos) = {
        let mut inner = shell.inner.lock().await;
        if inner.profile_id != profile_id {
            return;
        }
        inner.refreshing.remove(&manifest_url);
        let mut succeeded = false;
        match result {
            Ok((repository, scrapers)) => {
                if inner
                    .state
                    .repositories
                    .iter()
                    .any(|existing| existing.manifest_url == manifest_url)
                {
                    inner.state.repositories = inner
                        .state
                        .repositories
                        .iter()
                        .map(|existing| {
                            if existing.manifest_url == manifest_url {
                                repository.clone()
                            } else {
                                existing.clone()
                            }
                        })
                        .collect();
                    inner
                        .state
                        .scrapers
                        .retain(|scraper| scraper.repository_url != manifest_url);
                    inner.state.scrapers.extend(scrapers);
                    succeeded = true;
                }
            }
            Err(error) => {
                if let Some(repository) = inner
                    .state
                    .repositories
                    .iter_mut()
                    .find(|repository| repository.manifest_url == manifest_url)
                {
                    repository.is_refreshing = false;
                    repository.error_message = Some(error);
                }
            }
        }
        save_plugin_state(&*store, profile_id, &inner.state);
        (
            inner.state.clone(),
            if succeeded && push_after {
                Some(inner.state.repositories.clone())
            } else {
                None
            },
        )
    };
    emit_state(&app, &state);
    if let Some(repositories) = pushed_repos {
        spawn_push(accounts, profile_id, repositories);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::sync::Mutex;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[derive(Default)]
    struct MemoryStore(Mutex<BTreeMap<String, String>>);

    impl PluginStore for MemoryStore {
        fn get(&self, key: &str) -> Option<String> {
            self.0.lock().unwrap().get(key).cloned()
        }
        fn set(&self, key: &str, value: &str) -> bool {
            self.0.lock().unwrap().insert(key.to_owned(), value.to_owned());
            true
        }
        fn has(&self, key: &str) -> bool {
            self.0.lock().unwrap().contains_key(key)
        }
    }

    #[test]
    fn platform_tags_are_desktop_jvm_and_os() {
        let tags = current_plugin_platform_tags();
        assert_eq!(tags[0], "desktop");
        assert_eq!(tags[1], "jvm");
        let os = std::env::consts::OS;
        if matches!(os, "windows" | "macos" | "linux") {
            assert!(tags.contains(&os.to_owned()));
        }
        assert_eq!(
            tags.len(),
            if matches!(os, "windows" | "macos" | "linux") {
                3
            } else {
                2
            }
        );
    }

    #[test]
    fn storage_keys_and_short_circuit_match_platform_desktop() {
        assert_eq!(plugin_state_key(2), "plugins_state_2");
        let expected_hash = {
            let digest = Sha256::digest(b"https://plugins.example/manifest.json:s1");
            digest
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>()
        };
        assert_eq!(
            plugin_code_key(3, "https://plugins.example/manifest.json:s1"),
            format!("scraper_code_3_{expected_hash}")
        );
        assert_eq!(plugin_scraper_settings_key("s1"), "settings_s1");
        let store = MemoryStore::default();
        assert!(save_scraper_code(&store, 1, "s1", "first", false));
        assert!(save_scraper_code(&store, 1, "s1", "second", false));
        assert_eq!(load_scraper_code(&store, 1, "s1").as_deref(), Some("first"));
        assert!(save_scraper_code(&store, 1, "s1", "second", true));
        assert_eq!(load_scraper_code(&store, 1, "s1").as_deref(), Some("second"));
        assert_eq!(
            store.get(&plugin_scraper_settings_key("s1")),
            None,
            "settings_<scraperId> is not profile-scoped"
        );
    }

    #[test]
    fn effective_profile_uses_profile_one_for_primary_plugins() {
        let mut profile = nuvio_sync::NuvioProfile {
            id: "p2".into(),
            profile_index: 2,
            ..nuvio_sync::NuvioProfile::default()
        };
        assert_eq!(effective_plugin_profile_id(2, Some(&profile)), 2);
        profile.uses_primary_plugins = true;
        assert_eq!(effective_plugin_profile_id(2, Some(&profile)), 1);
        profile.id.clear();
        assert_eq!(effective_plugin_profile_id(2, Some(&profile)), 2);
        assert_eq!(effective_plugin_profile_id(4, None), 4);
    }

    #[test]
    fn refresh_due_includes_missing_scraper_count() {
        let repository = PluginRepositoryItem {
            manifest_url: "https://plugins.example/manifest.json".into(),
            name: "Repo".into(),
            description: None,
            version: Some("1".into()),
            scraper_count: 2,
            last_updated: now_ms(),
            is_refreshing: false,
            error_message: None,
        };
        let scraper = PluginScraper {
            id: "id".into(),
            repository_url: repository.manifest_url.clone(),
            name: "S".into(),
            description: String::new(),
            version: "1".into(),
            filename: "s.js".into(),
            supported_types: vec!["movie".into()],
            enabled: true,
            manifest_enabled: true,
            has_settings: false,
            logo: None,
            content_language: Vec::new(),
            formats: None,
            code: String::new(),
        };
        assert!(should_refresh_repository(&repository, &[], now_ms()));
        assert!(should_refresh_repository(
            &repository,
            std::slice::from_ref(&scraper),
            now_ms()
        ));
        assert!(!should_refresh_repository(
            &repository,
            &[scraper.clone(), scraper],
            now_ms()
        ));
    }

    #[test]
    fn persisted_state_restores_cached_code_and_flags_migration() {
        let store = MemoryStore::default();
        let scraper = PluginScraper {
            id: "https://plugins.example/manifest.json:s1".into(),
            repository_url: "https://plugins.example/manifest.json".into(),
            name: "S".into(),
            description: "d".into(),
            version: "1".into(),
            filename: "s.js".into(),
            supported_types: vec!["movie".into(), "tv".into()],
            enabled: true,
            manifest_enabled: true,
            has_settings: false,
            logo: None,
            content_language: Vec::new(),
            formats: None,
            code: "cached code".into(),
        };
        let state = PluginsUiState {
            scrapers: vec![scraper.clone()],
            ..PluginsUiState::default()
        };
        save_scraper_code(&store, 2, &scraper.id, "cached code", false);
        save_plugin_state(&store, 2, &state);
        let raw_state = store.get(&plugin_state_key(2)).unwrap();
        assert!(!raw_state.contains("cached code"));
        let (restored, migration) = load_plugin_state(&store, 2);
        assert!(!migration);
        assert_eq!(restored.scrapers[0].code, "cached code");
        // Legacy embedded code is restored and flagged for migration.
        let mut stored: StoredPluginsState = serde_json::from_str(&raw_state).unwrap();
        stored.scrapers[0].code = Some("legacy code".into());
        store.set(&plugin_state_key(3), &serde_json::to_string(&stored).unwrap());
        let (restored, migration) = load_plugin_state(&store, 3);
        assert!(migration);
        assert_eq!(restored.scrapers[0].code, "legacy code");
    }

    #[tokio::test]
    async fn fetch_repository_downloads_manifest_and_scrapers_over_loopback() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let base = format!("http://{address}");
        let manifest_url = format!("{base}/repo/manifest.json");
        let server_base = base.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let base = server_base.clone();
                tokio::spawn(async move {
                    let mut request = Vec::new();
                    let mut buffer = [0u8; 4096];
                    loop {
                        let Ok(read) = stream.read(&mut buffer).await else {
                            return;
                        };
                        if read == 0 {
                            break;
                        }
                        request.extend_from_slice(&buffer[..read]);
                        if request.windows(4).any(|window| window == b"\r\n\r\n") {
                            break;
                        }
                    }
                    let path = String::from_utf8_lossy(&request)
                        .lines()
                        .next()
                        .and_then(|line| line.split_whitespace().nth(1))
                        .unwrap_or("")
                        .to_owned();
                    let body = if path == "/repo/manifest.json" {
                        serde_json::json!({
                            "name": "Synthetic Repo",
                            "version": "1.0.0",
                            "scrapers": [
                                {"id": "a", "name": "A", "version": "1", "filename": "a.js", "supportedTypes": ["movie"]},
                                {"id": "b", "name": "B", "version": "1", "filename": "b.js", "supportedTypes": ["tv"], "enabled": false},
                                {"id": "c", "name": "C", "version": "1", "filename": "c.js", "disabledPlatforms": ["desktop"]},
                                {"id": "d", "name": "D", "version": "1", "filename": format!("{base}/lib/d.js"), "supportedTypes": ["movie", "series"]}
                            ]
                        })
                        .to_string()
                    } else if path == "/repo/a.js" {
                        "module.exports = 'a';".into()
                    } else if path == "/repo/b.js" {
                        "module.exports = 'b';".into()
                    } else if path == "/lib/d.js" {
                        "module.exports = 'd';".into()
                    } else {
                        String::new()
                    };
                    let status = if body.is_empty() {
                        "404 Not Found"
                    } else {
                        "200 OK"
                    };
                    let head = format!(
                        "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(head.as_bytes()).await;
                    let _ = stream.write_all(body.as_bytes()).await;
                    let _ = stream.shutdown().await;
                });
            }
        });
        let store = MemoryStore::default();
        let client = make_client();
        let (repository, scrapers) =
            fetch_repository_data(&client, &store, 1, &manifest_url, &HashMap::new())
                .await
                .unwrap();
        assert_eq!(repository.name, "Synthetic Repo");
        assert_eq!(repository.scraper_count, 3);
        assert_eq!(
            scrapers
                .iter()
                .map(|scraper| scraper.name.as_str())
                .collect::<Vec<_>>(),
            vec!["A", "B", "D"]
        );
        assert!(!scrapers[1].enabled);
        assert!(scrapers[2].supports_type("series"));
        assert_eq!(scrapers[0].id, format!("{manifest_url}:a"));
        assert_eq!(
            load_scraper_code(&store, 1, &scrapers[0].id).as_deref(),
            Some("module.exports = 'a';")
        );
        // Previous enabled state is preserved on refresh.
        let previous: HashMap<String, PluginScraper> = scrapers
            .iter()
            .map(|scraper| (scraper.id.clone(), scraper.clone()))
            .collect();
        let (_, next) = fetch_repository_data(&client, &store, 1, &manifest_url, &previous)
            .await
            .unwrap();
        assert!(next[0].enabled);
        assert!(!next[1].enabled);
    }

    #[test]
    fn push_payload_and_pull_merge_match_upstream() {
        let fresh = now_ms();
        let stale = fresh - 2 * nuvio_core::plugins::PLUGIN_REPOSITORY_REFRESH_INTERVAL_MS;
        let kept_url = "https://plugins.example/keep/manifest.json";
        let new_url = "https://plugins.example/new/manifest.json?x=1";
        let kept = PluginRepositoryItem {
            manifest_url: kept_url.into(),
            name: "Keep".into(),
            description: None,
            version: Some("1".into()),
            scraper_count: 1,
            last_updated: fresh,
            is_refreshing: false,
            error_message: Some("old error".into()),
        };
        let stale_repo = PluginRepositoryItem {
            manifest_url: "https://plugins.example/stale/manifest.json".into(),
            name: "Stale".into(),
            description: None,
            version: None,
            scraper_count: 2,
            last_updated: stale,
            is_refreshing: false,
            error_message: Some("stale error".into()),
        };
        let scraper = |id: &str, repository_url: &str| PluginScraper {
            id: id.into(),
            repository_url: repository_url.into(),
            name: id.into(),
            description: String::new(),
            version: "1".into(),
            filename: "s.js".into(),
            supported_types: vec!["movie".into()],
            enabled: true,
            manifest_enabled: true,
            has_settings: false,
            logo: None,
            content_language: Vec::new(),
            formats: None,
            code: "c".into(),
        };
        let state = PluginsUiState {
            plugins_enabled: false,
            group_streams_by_repository: true,
            repositories: vec![kept.clone(), stale_repo.clone()],
            scrapers: vec![
                scraper("keep:1", kept_url),
                scraper("remove:1", "https://plugins.example/gone/manifest.json"),
            ],
        };
        let rows = vec![
            PluginRow {
                url: kept_url.into(),
                name: None,
                enabled: true,
                sort_order: 0,
            },
            PluginRow {
                url: new_url.into(),
                name: Some("ignored".into()),
                enabled: false,
                sort_order: 1,
            },
            PluginRow {
                url: new_url.into(),
                name: None,
                enabled: true,
                sort_order: 2,
            },
            PluginRow {
                url: "https://plugins.example/stale/manifest.json".into(),
                name: None,
                enabled: true,
                sort_order: 3,
            },
        ];
        let next = apply_pulled_plugin_rows(&state, &rows, fresh);
        assert!(!next.plugins_enabled);
        assert!(next.group_streams_by_repository);
        assert_eq!(
            next.repositories
                .iter()
                .map(|repository| repository.manifest_url.as_str())
                .collect::<Vec<_>>(),
            vec![
                kept_url,
                "https://plugins.example/new/manifest.json?x=1",
                "https://plugins.example/stale/manifest.json"
            ]
        );
        assert!(!next.repositories[0].is_refreshing);
        assert_eq!(next.repositories[0].error_message.as_deref(), Some("old error"));
        assert!(next.repositories[1].is_refreshing);
        assert_eq!(next.repositories[1].name, "manifest.json");
        assert!(next.repositories[2].is_refreshing);
        assert!(next.repositories[2].error_message.is_none());
        assert_eq!(
            next.scrapers
                .iter()
                .map(|scraper| scraper.id.as_str())
                .collect::<Vec<_>>(),
            vec!["keep:1"]
        );
        let pushed = plugin_push_items(&next.repositories);
        assert_eq!(pushed.len(), 3);
        for (index, item) in pushed.iter().enumerate() {
            assert!(item.enabled);
            assert_eq!(item.sort_order, index as i32);
            assert_eq!(item.url, next.repositories[index].manifest_url);
            assert_eq!(item.name, next.repositories[index].name);
        }
    }

    #[test]
    fn plugin_stream_conversion_and_grouped_sort_match_shared_vector() {
        let vector: serde_json::Value =
            serde_json::from_str(include_str!("../../../../tools/plugin-stream-vector.json")).unwrap();
        let scraper: PluginScraper = serde_json::from_value(vector["scraper"].clone()).unwrap();
        let result: nuvio_core::plugins::PluginRuntimeResult =
            serde_json::from_value(vector["result"].clone()).unwrap();
        let addon_name = vector["group"]["addonName"].as_str().unwrap();
        let addon_id = vector["group"]["addonId"].as_str().unwrap();
        let expected = &vector["expected"];

        let stream = plugin_result_to_stream_item(result.clone(), &scraper, addon_name, addon_id, false);
        assert_eq!(stream.name.as_deref(), expected["name"].as_str());
        assert!(stream.title.is_none());
        assert_eq!(stream.description.as_deref(), expected["description"].as_str());
        assert_eq!(stream.url.as_deref(), expected["url"].as_str());
        assert!(stream.info_hash.is_none());
        assert_eq!(stream.source_name.as_deref(), expected["sourceName"].as_str());
        assert_eq!(stream.addon_name, expected["addonName"].as_str().unwrap());
        assert_eq!(stream.addon_id, expected["addonId"].as_str().unwrap());
        assert_eq!(stream.addon_logo.as_deref(), expected["addonLogo"].as_str());
        let blank_logo = PluginScraper {
            logo: Some(" ".into()),
            ..scraper.clone()
        };
        assert!(
            plugin_result_to_stream_item(result.clone(), &blank_logo, addon_name, addon_id, false)
                .addon_logo
                .is_none()
        );
        assert_eq!(stream.stream_type.as_deref(), expected["streamType"].as_str());
        assert_eq!(
            stream.behavior_hints.not_web_ready,
            expected["notWebReady"].as_bool().unwrap()
        );
        let proxy_request: BTreeMap<String, String> =
            serde_json::from_value(expected["proxyRequest"].clone()).unwrap();
        assert_eq!(
            stream
                .behavior_hints
                .proxy_headers
                .as_ref()
                .and_then(|headers| headers.request.as_ref()),
            Some(&proxy_request)
        );
        assert_eq!(
            stream.behavior_hints.clear_keys.as_deref(),
            expected["clearKeys"].as_str()
        );
        assert_eq!(
            serde_json::to_value(&stream.external_subtitles).unwrap(),
            expected["externalSubtitles"]
        );

        let with_name = plugin_result_to_stream_item(result, &scraper, addon_name, addon_id, true);
        assert_eq!(
            with_name.description.as_deref(),
            expected["descriptionWithScraperName"].as_str()
        );

        let no_headers: nuvio_core::plugins::PluginRuntimeResult =
            serde_json::from_value(vector["noHeadersResult"].clone()).unwrap();
        let no_headers_stream =
            plugin_result_to_stream_item(no_headers, &scraper, addon_name, addon_id, false);
        let expected_no_headers = &vector["expectedNoHeaders"];
        assert_eq!(
            no_headers_stream.name.as_deref(),
            expected_no_headers["name"].as_str()
        );
        assert!(no_headers_stream.title.is_none());
        assert!(no_headers_stream.description.is_none());
        assert_eq!(
            no_headers_stream.addon_logo.as_deref(),
            expected_no_headers["addonLogo"].as_str()
        );
        assert_eq!(
            no_headers_stream.stream_type.as_deref(),
            expected_no_headers["streamType"].as_str()
        );
        assert!(!no_headers_stream.behavior_hints.not_web_ready);
        assert!(no_headers_stream.behavior_hints.proxy_headers.is_none());
        assert_eq!(
            no_headers_stream.behavior_hints.clear_keys.as_deref(),
            expected_no_headers["clearKeys"].as_str()
        );

        let streams: Vec<StreamItem> = vector["sortInput"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| StreamItem {
                name: entry["name"].as_str().map(str::to_owned),
                description: entry["description"].as_str().map(str::to_owned),
                source_name: entry["sourceName"].as_str().map(str::to_owned),
                url: entry["url"].as_str().map(str::to_owned),
                addon_name: addon_name.to_owned(),
                addon_id: addon_id.to_owned(),
                ..StreamItem::default()
            })
            .collect();
        let sorted_urls: Vec<String> = sorted_for_grouped_display(streams)
            .into_iter()
            .filter_map(|stream| stream.url)
            .collect();
        let expected_urls: Vec<String> = vector["sortExpected"]
            .as_array()
            .unwrap()
            .iter()
            .map(|value| value.as_str().unwrap().to_owned())
            .collect();
        assert_eq!(sorted_urls, expected_urls);
    }
}
