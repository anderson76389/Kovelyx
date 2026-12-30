//! Plugin models and pure helpers (`PluginModels.kt`, `PluginManifestParser.kt`,
//! `PluginContentIds.kt`, `PluginMediaType.kt`, URL helpers from `PluginRepository.kt`).
//!
//! Slice 1: pure data/parsing/persistence helpers. The QuickJS runtime and repository/UI shell
//! are ported separately.

use serde::{Deserialize, Serialize};

pub const PLUGIN_REPOSITORY_REFRESH_INTERVAL_MS: i64 = 6 * 60 * 60 * 1_000;

pub fn is_plugin_repository_refresh_due(last_updated_epoch_ms: i64, now_epoch_ms: i64) -> bool {
    last_updated_epoch_ms <= 0
        || now_epoch_ms - last_updated_epoch_ms >= PLUGIN_REPOSITORY_REFRESH_INTERVAL_MS
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginManifest {
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub scrapers: Vec<PluginManifestScraper>,
}

fn default_supported_types() -> Vec<String> {
    vec!["movie".into(), "tv".into()]
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginManifestScraper {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    pub version: String,
    pub filename: String,
    #[serde(default = "default_supported_types")]
    pub supported_types: Vec<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub has_settings: bool,
    #[serde(default)]
    pub logo: Option<String>,
    #[serde(default)]
    pub content_language: Option<Vec<String>>,
    #[serde(default)]
    pub supported_platforms: Option<Vec<String>>,
    #[serde(default)]
    pub disabled_platforms: Option<Vec<String>>,
    #[serde(default)]
    pub formats: Option<Vec<String>>,
    #[serde(default)]
    pub supported_formats: Option<Vec<String>>,
    #[serde(default)]
    pub supports_external_player: Option<bool>,
    #[serde(default)]
    pub limited: Option<bool>,
}

impl PluginManifestScraper {
    /// `PluginManifestScraper.isSupportedOnCurrentPlatform`.
    pub fn is_supported_on_platform(&self, platform_tags: &[String]) -> bool {
        let current: Vec<String> = platform_tags.iter().map(|tag| tag.to_lowercase()).collect();
        let supported: Vec<String> = self
            .supported_platforms
            .as_ref()
            .map(|values| values.iter().map(|value| value.to_lowercase()).collect())
            .unwrap_or_default();
        let disabled: Vec<String> = self
            .disabled_platforms
            .as_ref()
            .map(|values| values.iter().map(|value| value.to_lowercase()).collect())
            .unwrap_or_default();
        !current.iter().any(|tag| disabled.contains(tag))
            && (supported.is_empty() || current.iter().any(|tag| supported.contains(tag)))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PluginManifestError {
    #[error("plugins_manifest_name_missing")]
    NameMissing,
    #[error("plugins_manifest_version_missing")]
    VersionMissing,
    #[error("plugins_manifest_no_providers")]
    NoProviders,
    #[error("plugins_error_enter_valid_url")]
    InvalidJson(String),
}

impl PluginManifestError {
    pub fn message_key(&self) -> &'static str {
        match self {
            Self::NameMissing => "plugins_manifest_name_missing",
            Self::VersionMissing => "plugins_manifest_version_missing",
            Self::NoProviders => "plugins_manifest_no_providers",
            Self::InvalidJson(_) => "plugins_error_enter_valid_url",
        }
    }
}

/// `PluginManifestParser.parse`: ignores unknown keys, then requires name, version and scrapers.
pub fn parse_plugin_manifest(payload: &str) -> Result<PluginManifest, PluginManifestError> {
    let manifest: PluginManifest =
        serde_json::from_str(payload).map_err(|error| PluginManifestError::InvalidJson(error.to_string()))?;
    if manifest.name.trim().is_empty() {
        return Err(PluginManifestError::NameMissing);
    }
    if manifest.version.trim().is_empty() {
        return Err(PluginManifestError::VersionMissing);
    }
    if manifest.scrapers.is_empty() {
        return Err(PluginManifestError::NoProviders);
    }
    Ok(manifest)
}

/// Desktop plugin repository state is keyed by the effective profile index in the account store.
pub fn stored_plugin_state_key(profile_id: i32) -> String {
    format!("plugins_state_{profile_id}")
}

/// A named profile may intentionally inherit the primary profile's installed plugin inventory.
pub fn effective_plugin_profile(profile_id: i32, named: bool, inherits_primary: bool) -> i32 {
    if named && inherits_primary { 1 } else { profile_id }
}

pub const MAX_NATIVE_PLUGIN_INVENTORY_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginRepositoryItem {
    pub manifest_url: String,
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub scraper_count: i32,
    #[serde(default)]
    pub last_updated: i64,
    pub is_refreshing: bool,
    #[serde(default)]
    pub error_message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginScraper {
    pub id: String,
    pub repository_url: String,
    pub name: String,
    pub description: String,
    pub version: String,
    pub filename: String,
    pub supported_types: Vec<String>,
    pub enabled: bool,
    pub manifest_enabled: bool,
    #[serde(default)]
    pub has_settings: bool,
    #[serde(default)]
    pub logo: Option<String>,
    #[serde(default)]
    pub content_language: Vec<String>,
    #[serde(default)]
    pub formats: Option<Vec<String>>,
    pub code: String,
}

impl PluginScraper {
    pub fn supports_type(&self, kind: &str) -> bool {
        let normalized = normalize_plugin_type(kind);
        self.supported_types
            .iter()
            .any(|value| normalize_plugin_type(value) == normalized)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PluginSubtitleResult {
    pub url: String,
    pub language: String,
    pub name: Option<String>,
    pub headers: Option<std::collections::BTreeMap<String, String>>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PluginRuntimeResult {
    pub title: String,
    pub name: Option<String>,
    pub url: String,
    pub quality: Option<String>,
    pub size: Option<String>,
    pub language: Option<String>,
    pub provider: Option<String>,
    pub kind: Option<String>,
    pub seeders: Option<i32>,
    pub peers: Option<i32>,
    pub info_hash: Option<String>,
    pub headers: Option<std::collections::BTreeMap<String, String>>,
    pub subtitles: Option<Vec<PluginSubtitleResult>>,
    pub clear_keys: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PluginsUiState {
    pub plugins_enabled: bool,
    pub group_streams_by_repository: bool,
    pub repositories: Vec<PluginRepositoryItem>,
    pub scrapers: Vec<PluginScraper>,
}

impl Default for PluginsUiState {
    fn default() -> Self {
        Self {
            plugins_enabled: true,
            group_streams_by_repository: false,
            repositories: Vec::new(),
            scrapers: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AddPluginRepositoryResult {
    Success(PluginRepositoryItem),
    Error(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct StoredPluginsState {
    pub plugins_enabled: bool,
    pub group_streams_by_repository: bool,
    pub repositories: Vec<StoredPluginRepository>,
    pub scrapers: Vec<StoredPluginScraper>,
}

impl Default for StoredPluginsState {
    fn default() -> Self {
        Self {
            plugins_enabled: true,
            group_streams_by_repository: false,
            repositories: Vec::new(),
            scrapers: Vec::new(),
        }
    }
}

/// Snapshot only the metadata that identifies the reviewed repository and its
/// providers. Never include a provider's cached/embedded executable source.
#[derive(Clone, PartialEq, Eq)]
pub struct StoredPluginRemoval {
    pub repository: StoredPluginRepository,
    pub providers: Vec<(String, String, bool, bool)>,
}
impl StoredPluginRemoval {
    pub fn from_state(state: &StoredPluginsState, url: &str) -> Option<Self> {
        let mut matches = state.repositories.iter().filter(|repo| repo.manifest_url == url);
        let repository = matches.next()?.clone();
        if matches.next().is_some() {
            return None;
        }
        let mut providers: Vec<_> = state
            .scrapers
            .iter()
            .filter(|row| row.repository_url == url)
            .map(|row| {
                (
                    row.id.clone(),
                    row.version.clone(),
                    row.enabled,
                    row.manifest_enabled,
                )
            })
            .collect();
        providers.sort_unstable();
        Some(Self {
            repository,
            providers,
        })
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct StoredPluginRepository {
    pub manifest_url: String,
    pub name: String,
    pub description: Option<String>,
    pub version: Option<String>,
    pub scraper_count: i32,
    pub last_updated: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct StoredPluginScraper {
    pub id: String,
    pub repository_url: String,
    pub name: String,
    pub description: String,
    pub version: String,
    pub filename: String,
    pub supported_types: Vec<String>,
    pub enabled: bool,
    pub manifest_enabled: bool,
    pub has_settings: bool,
    pub logo: Option<String>,
    pub content_language: Vec<String>,
    pub formats: Option<Vec<String>>,
    pub code: Option<String>,
}

impl StoredPluginScraper {
    /// `restorePluginScraper`: cached code wins; legacy embedded code requires migration.
    pub fn restore<F: Fn(&str) -> Option<String>>(
        &self,
        load_cached_code: F,
    ) -> Option<RestoredPluginScraper> {
        let cached_code = load_cached_code(&self.id);
        let requires_migration = self.code.is_some();
        let resolved_code = cached_code.or_else(|| self.code.clone())?;
        Some(RestoredPluginScraper {
            scraper: PluginScraper {
                id: self.id.clone(),
                repository_url: self.repository_url.clone(),
                name: self.name.clone(),
                description: self.description.clone(),
                version: self.version.clone(),
                filename: self.filename.clone(),
                supported_types: self.supported_types.clone(),
                enabled: self.enabled,
                manifest_enabled: self.manifest_enabled,
                has_settings: self.has_settings,
                logo: self.logo.clone(),
                content_language: self.content_language.clone(),
                formats: self.formats.clone(),
                code: resolved_code,
            },
            requires_migration,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoredPluginScraper {
    pub scraper: PluginScraper,
    pub requires_migration: bool,
}

impl PluginScraper {
    pub fn to_stored(&self) -> StoredPluginScraper {
        StoredPluginScraper {
            id: self.id.clone(),
            repository_url: self.repository_url.clone(),
            name: self.name.clone(),
            description: self.description.clone(),
            version: self.version.clone(),
            filename: self.filename.clone(),
            supported_types: self.supported_types.clone(),
            enabled: self.enabled,
            manifest_enabled: self.manifest_enabled,
            has_settings: self.has_settings,
            logo: self.logo.clone(),
            content_language: self.content_language.clone(),
            formats: self.formats.clone(),
            code: None,
        }
    }
}

impl PluginsUiState {
    pub fn to_stored(&self) -> StoredPluginsState {
        StoredPluginsState {
            plugins_enabled: self.plugins_enabled,
            group_streams_by_repository: self.group_streams_by_repository,
            repositories: self
                .repositories
                .iter()
                .map(|repository| StoredPluginRepository {
                    manifest_url: repository.manifest_url.clone(),
                    name: repository.name.clone(),
                    description: repository.description.clone(),
                    version: repository.version.clone(),
                    scraper_count: repository.scraper_count,
                    last_updated: repository.last_updated,
                })
                .collect(),
            scrapers: self.scrapers.iter().map(PluginScraper::to_stored).collect(),
        }
    }

    pub fn restore(
        stored: Option<StoredPluginsState>,
        load_cached_code: impl Fn(&str) -> Option<String>,
    ) -> (PluginsUiState, bool) {
        let Some(stored) = stored else {
            return (PluginsUiState::default(), false);
        };
        let mut requires_migration = false;
        let mut scrapers = Vec::new();
        for stored_scraper in &stored.scrapers {
            if let Some(restored) = stored_scraper.restore(&load_cached_code) {
                requires_migration |= restored.requires_migration;
                scrapers.push(restored.scraper);
            }
        }
        (
            PluginsUiState {
                plugins_enabled: stored.plugins_enabled,
                group_streams_by_repository: stored.group_streams_by_repository,
                repositories: stored
                    .repositories
                    .iter()
                    .map(|repository| PluginRepositoryItem {
                        manifest_url: repository.manifest_url.clone(),
                        name: repository.name.clone(),
                        description: repository.description.clone(),
                        version: repository.version.clone(),
                        scraper_count: repository.scraper_count,
                        last_updated: repository.last_updated,
                        is_refreshing: false,
                        error_message: None,
                    })
                    .collect(),
                scrapers,
            },
            requires_migration,
        )
    }

    pub fn enabled_scrapers_for_type(&self, kind: &str) -> Vec<PluginScraper> {
        if !self.plugins_enabled {
            return Vec::new();
        }
        self.scrapers
            .iter()
            .filter(|scraper| scraper.enabled && scraper.supports_type(kind))
            .cloned()
            .collect()
    }
}

/// `normalizePluginType`: series/show/other -> tv; otherwise lowercase.
pub fn normalize_plugin_type(value: &str) -> String {
    match value.to_lowercase().as_str() {
        "series" | "show" | "other" => "tv".into(),
        _ => value.to_lowercase(),
    }
}

/// `pluginContentId`.
pub fn plugin_content_id(video_id: &str, season: Option<i32>, episode: Option<i32>) -> String {
    let trimmed = video_id.trim();
    if trimmed.is_empty() {
        return video_id.to_owned();
    }
    let without_prefix = if let Some(value) = trimmed.strip_prefix("tmdb:") {
        value
    } else if let Some(value) = trimmed.strip_prefix("tmdb/") {
        value
    } else {
        trimmed
    };
    let without_episode_suffix = match (season, episode) {
        (Some(season), Some(episode)) => {
            let suffix = format!(":{season}:{episode}");
            without_prefix.strip_suffix(&suffix).unwrap_or(without_prefix)
        }
        _ => without_prefix,
    };
    let base = without_episode_suffix
        .split('/')
        .next()
        .unwrap_or(without_episode_suffix);
    if base.is_empty() {
        trimmed.to_owned()
    } else {
        base.to_owned()
    }
}

/// `jsPluginMediaType`: restore declared `series` type for episodic requests.
pub fn js_plugin_media_type(
    media_type: &str,
    supported_types: &[String],
    season: Option<i32>,
    episode: Option<i32>,
) -> String {
    if media_type.eq_ignore_ascii_case("tv")
        && season.is_some()
        && episode.is_some()
        && supported_types
            .iter()
            .any(|value| value.eq_ignore_ascii_case("series"))
    {
        "series".into()
    } else {
        media_type.to_owned()
    }
}

/// `String.encodeUnsafeHttpUrlCharacters`.
pub fn encode_unsafe_http_url_characters(value: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            ' ' => out.push_str("%20"),
            '"' => out.push_str("%22"),
            '<' => out.push_str("%3C"),
            '>' => out.push_str("%3E"),
            '\\' => out.push_str("%5C"),
            '^' => out.push_str("%5E"),
            '`' => out.push_str("%60"),
            '{' => out.push_str("%7B"),
            '|' => out.push_str("%7C"),
            '}' => out.push_str("%7D"),
            value if (value as u32) <= 0x1F || (value as u32) == 0x7F => {
                let mut buffer = [0u8; 4];
                for byte in value.encode_utf8(&mut buffer).as_bytes() {
                    out.push('%');
                    out.push(HEX[(byte >> 4) as usize] as char);
                    out.push(HEX[(byte & 0x0F) as usize] as char);
                }
            }
            _ => out.push(character),
        }
    }
    out
}

/// `PluginRepository.ensureManifestSuffix`.
pub fn ensure_plugin_manifest_suffix(url: &str) -> String {
    let path_part = url.split('?').next().unwrap_or("");
    let query = url.split_once('?').map(|(_, query)| query).unwrap_or("");
    let path = path_part.trim_end_matches('/');
    let with_suffix = if path.ends_with("/manifest.json") {
        path.to_owned()
    } else {
        format!("{path}/manifest.json")
    };
    let manifest_url = if query.is_empty() {
        with_suffix
    } else {
        format!("{with_suffix}?{query}")
    };
    encode_unsafe_http_url_characters(&manifest_url)
}

/// `PluginRepository.dedupeManifestUrls`.
pub fn dedupe_plugin_manifest_urls(urls: &[String]) -> Vec<String> {
    let mut result = Vec::new();
    for url in urls {
        let value = ensure_plugin_manifest_suffix(url);
        if !result.contains(&value) {
            result.push(value);
        }
    }
    result
}

/// `PluginRepository.normalizeManifestUrl`; `Err(())` means the blank-URL error key.
pub fn normalize_plugin_manifest_url(raw_url: &str) -> Result<String, &'static str> {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return Err("plugins_error_enter_repo_url");
    }
    let normalized_scheme = if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        trimmed.to_owned()
    } else {
        format!("https://{trimmed}")
    };
    let without_fragment = normalized_scheme.split('#').next().unwrap_or(&normalized_scheme);
    let query = without_fragment
        .split_once('?')
        .map(|(_, query)| query)
        .unwrap_or("");
    let path = without_fragment
        .split('?')
        .next()
        .unwrap_or("")
        .trim_end_matches('/');
    let manifest_path = if path.ends_with("/manifest.json") {
        path.to_owned()
    } else {
        format!("{path}/manifest.json")
    };
    let manifest_url = if query.is_empty() {
        manifest_path
    } else {
        format!("{manifest_path}?{query}")
    };
    Ok(encode_unsafe_http_url_characters(&manifest_url))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scraper(code: &str) -> PluginScraper {
        PluginScraper {
            id: "https://plugins.example/manifest.json:scraper".into(),
            repository_url: "https://plugins.example/manifest.json".into(),
            name: "Scraper".into(),
            description: String::new(),
            version: "1.0.0".into(),
            filename: "scraper.js".into(),
            supported_types: vec!["movie".into(), "tv".into()],
            enabled: true,
            manifest_enabled: true,
            has_settings: false,
            logo: None,
            content_language: Vec::new(),
            formats: None,
            code: code.into(),
        }
    }

    #[test]
    fn manifest_parser_validates_and_ignores_unknown_keys() {
        let payload = r#"{
            "name": "Synthetic Repo",
            "version": "1.2.3",
            "unknown": true,
            "scrapers": [{
                "id": "s1", "name": "Provider", "version": "1.0.0", "filename": "provider.js",
                "supportedTypes": ["movie", "series"], "contentLanguage": ["en"],
                "supportedPlatforms": ["desktop"], "disabledPlatforms": ["android"]
            }]
        }"#;
        let manifest = parse_plugin_manifest(payload).unwrap();
        assert_eq!(manifest.name, "Synthetic Repo");
        assert_eq!(manifest.scrapers[0].supported_types, ["movie", "series"]);
        assert!(manifest.scrapers[0].enabled);
        assert!(manifest.scrapers[0].is_supported_on_platform(&["desktop".into(), "windows".into()]));
        assert!(!manifest.scrapers[0].is_supported_on_platform(&["android".into()]));
        assert_eq!(
            parse_plugin_manifest(
                r#"{"name":"","version":"1","scrapers":[{"id":"s","name":"p","version":"1","filename":"p.js"}]}"#
            )
            .unwrap_err(),
            PluginManifestError::NameMissing
        );
        assert_eq!(
            parse_plugin_manifest(
                r#"{"name":"n","version":" ","scrapers":[{"id":"s","name":"p","version":"1","filename":"p.js"}]}"#
            )
            .unwrap_err(),
            PluginManifestError::VersionMissing
        );
        assert_eq!(
            parse_plugin_manifest(r#"{"name":"n","version":"1","scrapers":[]}"#).unwrap_err(),
            PluginManifestError::NoProviders
        );
        assert!(matches!(
            parse_plugin_manifest("not json"),
            Err(PluginManifestError::InvalidJson(_))
        ));
    }

    #[test]
    fn refresh_interval_and_persistence_match_upstream() {
        let now = 10 * PLUGIN_REPOSITORY_REFRESH_INTERVAL_MS;
        assert!(!is_plugin_repository_refresh_due(
            now - PLUGIN_REPOSITORY_REFRESH_INTERVAL_MS + 1,
            now
        ));
        assert!(is_plugin_repository_refresh_due(
            now - PLUGIN_REPOSITORY_REFRESH_INTERVAL_MS,
            now
        ));
        assert!(is_plugin_repository_refresh_due(0, now));

        let source = format!("module.exports = {}", "x".repeat(4096));
        let state = PluginsUiState {
            scrapers: vec![scraper(&source)],
            ..PluginsUiState::default()
        };
        let stored = state.to_stored();
        assert!(stored.scrapers[0].code.is_none());
        let encoded = serde_json::to_string(&stored).unwrap();
        assert!(encoded.len() < 2048);
        assert!(!encoded.contains(&source));

        let restored = stored.scrapers[0]
            .restore(|id| (id == stored.scrapers[0].id).then(|| source.clone()))
            .unwrap();
        assert_eq!(restored.scraper.code, source);
        assert!(!restored.requires_migration);

        let legacy = StoredPluginScraper {
            code: Some(source.clone()),
            ..scraper(&source).to_stored()
        };
        let restored = legacy.restore(|_| None).unwrap();
        assert_eq!(restored.scraper.code, source);
        assert!(restored.requires_migration);
    }

    #[test]
    fn content_ids_and_media_types_match_upstream() {
        assert_eq!(plugin_content_id("tt2575988:5:8", Some(5), Some(8)), "tt2575988");
        assert_eq!(plugin_content_id("tmdb:12345:2:6", Some(2), Some(6)), "12345");
        assert_eq!(plugin_content_id("tt0133093", None, None), "tt0133093");
        assert_eq!(plugin_content_id("tmdb/999/1/2", Some(1), Some(2)), "999");
        let normalized = normalize_plugin_type("series");
        assert_eq!(normalized, "tv");
        assert_eq!(
            js_plugin_media_type(&normalized, &["series".into()], Some(1), Some(1)),
            "series"
        );
        assert_eq!(
            js_plugin_media_type(&normalized, &["tv".into()], Some(1), Some(1)),
            "tv"
        );
        assert_eq!(
            js_plugin_media_type("tv", &["movie".into(), "series".into()], Some(1), Some(1)),
            "series"
        );
        assert_eq!(
            js_plugin_media_type("TV", &["SERIES".into(), "tv".into()], Some(0), Some(1)),
            "series"
        );
        assert_eq!(
            js_plugin_media_type("tv", &["movie".into(), "tv".into()], Some(1), Some(1)),
            "tv"
        );
        assert_eq!(
            js_plugin_media_type("tv", &["series".into()], None, Some(1)),
            "tv"
        );
        for kind in ["movie", "series", "anime", "channel", "custom"] {
            assert_eq!(
                js_plugin_media_type(kind, &["series".into(), kind.into()], Some(1), Some(1)),
                kind
            );
        }
    }

    #[test]
    fn manifest_urls_are_normalized_and_deduped() {
        assert_eq!(
            normalize_plugin_manifest_url("plugins.example/repo/").unwrap(),
            "https://plugins.example/repo/manifest.json"
        );
        assert_eq!(
            normalize_plugin_manifest_url("http://plugins.example/manifest.json?a=1#frag").unwrap(),
            "http://plugins.example/manifest.json?a=1"
        );
        assert_eq!(
            normalize_plugin_manifest_url(" ").unwrap_err(),
            "plugins_error_enter_repo_url"
        );
        assert_eq!(
            ensure_plugin_manifest_suffix("https://plugins.example/repo"),
            "https://plugins.example/repo/manifest.json"
        );
        assert_eq!(
            dedupe_plugin_manifest_urls(&[
                "https://plugins.example/repo".into(),
                "https://plugins.example/repo/manifest.json".into(),
                "https://a.example/x?b=1&c=2".into(),
            ]),
            vec![
                "https://plugins.example/repo/manifest.json",
                "https://a.example/x/manifest.json?b=1&c=2"
            ]
        );
        assert_eq!(encode_unsafe_http_url_characters("a b\"<>"), "a%20b%22%3C%3E");
    }

    #[test]
    fn scraper_support_and_enabled_filtering_match_upstream() {
        let scraper = scraper("code");
        assert!(scraper.supports_type("series"));
        assert!(scraper.supports_type("tv"));
        assert!(!scraper.supports_type("anime"));
        let mut state = PluginsUiState {
            scrapers: vec![scraper],
            ..PluginsUiState::default()
        };
        assert_eq!(state.enabled_scrapers_for_type("series").len(), 1);
        state.plugins_enabled = false;
        assert!(state.enabled_scrapers_for_type("movie").is_empty());
    }
}
