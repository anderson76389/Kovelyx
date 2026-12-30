//! `UsenetSources.kt` and `UsenetEngineSettings.kt`: the profile's sources and the device's
//! engine settings.
//!
//! Configuration is strictly generic: nothing here names, lists or suggests a service.

use serde::{Deserialize, Serialize};

use super::ranking::profile::StreamRankingSettings;

/// `NUVIO_USER_AGENT`: how Nuvio names itself to indexers and NZB servers. Built from the
/// installed version, so it follows every update.
pub fn nuvio_user_agent() -> String {
    nuvio_core::app_user_agent::app_user_agent()
}

pub const USER_AGENT: &str = "User-Agent";

/// `isValidUserAgent`: an HTTP header value — printable ASCII on one line.
pub fn is_valid_user_agent(value: &str) -> bool {
    value.encode_utf16().count() <= 256 && value.chars().all(|c| (' '..='~').contains(&c))
}

/// `newUsenetSourceId`: a random UUID.
pub fn new_usenet_source_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// `UsenetProvider`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct UsenetProvider {
    pub id: String,
    pub name: String,
    pub host: String,
    pub port: i32,
    pub tls: bool,
    pub username: String,
    pub password: String,
    pub connections: i32,
    pub enabled: bool,
    /// Equal priorities share article traffic; lower priorities only fill missing articles.
    pub priority: i32,
}

impl Default for UsenetProvider {
    fn default() -> Self {
        Self {
            id: new_usenet_source_id(),
            name: String::new(),
            host: String::new(),
            port: 563,
            tls: true,
            username: String::new(),
            password: String::new(),
            connections: 20,
            enabled: true,
            priority: 1,
        }
    }
}

// `toString()` names no credential.
impl std::fmt::Debug for UsenetProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "UsenetProvider(id={}, enabled={})", self.id, self.enabled)
    }
}

impl UsenetProvider {
    /// `serverUrl`: the provider as the engine is given it — credentials, connection allowance
    /// and priority in one URL.
    pub fn server_url(&self) -> String {
        let authority = if self.host.contains(':') {
            let bare = self
                .host
                .strip_prefix('[')
                .and_then(|rest| rest.strip_suffix(']'))
                .unwrap_or(&self.host);
            format!("[{bare}]")
        } else {
            self.host.clone()
        };
        let credentials = if !self.username.is_empty() || !self.password.is_empty() {
            format!(
                "{}:{}@",
                encode_url_component(&self.username),
                encode_url_component(&self.password)
            )
        } else {
            String::new()
        };
        format!(
            "{}://{credentials}{authority}:{}/{}?priority={}",
            if self.tls { "nntps" } else { "nntp" },
            self.port,
            self.connections,
            self.priority
        )
    }
}

/// `UsenetIndexer`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct UsenetIndexer {
    pub id: String,
    pub name: String,
    /// The indexer's URL; `api_path` is appended to it.
    pub api_url: String,
    pub api_key: String,
    pub enabled: bool,
    /// Equal priorities are searched together; lower priorities only when higher ones find nothing.
    pub priority: i32,
    /// Path of the Newznab API under `api_url`, usually /api, which new indexers start with. A URL
    /// that already ends with it is used as is; an empty path uses the URL as the complete endpoint.
    pub api_path: String,
    /// `None` uses the global fetch setting; zero reads all pages. Independent of the display limit.
    pub fetch_results_limit: Option<i32>,
}

impl Default for UsenetIndexer {
    fn default() -> Self {
        Self {
            id: new_usenet_source_id(),
            name: String::new(),
            api_url: String::new(),
            api_key: String::new(),
            enabled: true,
            priority: 1,
            api_path: String::new(),
            fetch_results_limit: None,
        }
    }
}

impl std::fmt::Debug for UsenetIndexer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "UsenetIndexer(id={}, enabled={})", self.id, self.enabled)
    }
}

/// `UsenetSort`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum UsenetSort {
    #[default]
    Quality,
    Largest,
    Smallest,
    Newest,
    Indexer,
}

/// `UsenetSourceConfiguration`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct UsenetSourceConfiguration {
    pub enabled: bool,
    /// Set once the notice shown before the first switch-on in this profile was accepted.
    pub first_use_accepted: bool,
    pub providers: Vec<UsenetProvider>,
    pub indexers: Vec<UsenetIndexer>,
    pub sort: UsenetSort,
    /// Missing in existing settings: retain their exact ordering until a profile is chosen.
    pub ranking: StreamRankingSettings,
    pub min_resolution: i32,
    pub max_size_gb: i32,
    pub max_age_days: i32,
    /// [`Self::UNLIMITED_RESULTS`] lists every result.
    pub max_results: i32,
    /// Default fetch allowance for indexers without an override. [`Self::AUTO_INDEXER_RESULTS`]
    /// follows `max_results`; a number caps the pages read, each an API hit on most indexers.
    pub indexer_results_limit: i32,
    pub exclude_low_quality: bool,
    /// On: whole Blu-ray and DVD releases are hidden. Off by default: a Blu-ray plays from its
    /// feature clip.
    pub exclude_full_disc: bool,
    /// On: lower indexer priorities are only searched when higher ones find nothing.
    pub indexer_fallback: bool,
    /// On: a release found by several indexers is shown once, from the highest priority.
    pub hide_duplicates: bool,
    /// On: each result shows its release name above its size, age and indexer.
    pub show_release_names: bool,
    /// On: the stream formatter's templates, which debrid results use, name and describe each
    /// result instead.
    pub use_stream_formatter: bool,
    /// On: releases that played recently are listed first, whatever the sort; fallback reaches
    /// them first too.
    pub available_first: bool,
    /// On: results show as each indexer answers. Off: the list shows once all answered, or after
    /// a short wait.
    pub progressive_results: bool,
    /// The addons listed above built-in Usenet, by URL; `None` keeps it after every addon. Kept
    /// here, on this device, and never in the synced addon order (`BuiltInUsenetOrder`).
    pub addons_above: Option<Vec<String>>,
}

impl Default for UsenetSourceConfiguration {
    fn default() -> Self {
        Self {
            enabled: false,
            first_use_accepted: false,
            providers: Vec::new(),
            indexers: Vec::new(),
            sort: UsenetSort::Quality,
            ranking: StreamRankingSettings::default(),
            min_resolution: 0,
            max_size_gb: 0,
            max_age_days: 0,
            max_results: 50,
            indexer_results_limit: Self::DEFAULT_INDEXER_RESULTS,
            exclude_low_quality: true,
            exclude_full_disc: false,
            indexer_fallback: false,
            hide_duplicates: false,
            show_release_names: true,
            use_stream_formatter: false,
            available_first: false,
            progressive_results: false,
            addons_above: None,
        }
    }
}

impl UsenetSourceConfiguration {
    pub const UNLIMITED_RESULTS: i32 = 0;
    pub const MAX_LISTED_RESULTS: i32 = 500;
    pub const DEFAULT_INDEXER_RESULTS: i32 = 200;
    pub const MAX_INDEXER_RESULTS: i32 = 1000;
    pub const AUTO_INDEXER_RESULTS: i32 = 0;
    /// The choices offered for `indexer_results_limit`; indexers send at most 100 per page.
    pub const INDEXER_RESULT_CHOICES: [i32; 4] = [100, 200, 500, Self::MAX_INDEXER_RESULTS];

    /// `ready`.
    pub fn ready(&self) -> bool {
        self.enabled && self.providers.iter().any(|p| p.enabled) && self.indexers.iter().any(|i| i.enabled)
    }

    /// `configured`: has a provider and an indexer, so it can be switched on.
    pub fn configured(&self) -> bool {
        !self.providers.is_empty() && !self.indexers.is_empty()
    }

    /// `resultLimit`: how many results are listed.
    pub fn result_limit(&self) -> usize {
        if self.max_results == Self::UNLIMITED_RESULTS {
            usize::MAX
        } else {
            self.max_results.max(0) as usize
        }
    }

    /// `indexerResults`: resolves the global fallback. Auto requests at least 200, increasing
    /// with the display limit; with an unlimited display it requests `MAX_INDEXER_RESULTS`.
    pub fn indexer_results(&self) -> i32 {
        if (1..=Self::MAX_INDEXER_RESULTS).contains(&self.indexer_results_limit) {
            self.indexer_results_limit
        } else if self.max_results == Self::UNLIMITED_RESULTS {
            Self::MAX_INDEXER_RESULTS
        } else {
            Self::DEFAULT_INDEXER_RESULTS.max(self.max_results)
        }
    }

    /// `indexerResults(indexer)`: zero means unlimited fetching, independently of how many results
    /// are listed.
    pub fn indexer_results_for(&self, indexer: &UsenetIndexer) -> i32 {
        indexer
            .fetch_results_limit
            .unwrap_or_else(|| self.indexer_results())
    }

    /// `servers`: the enabled providers, as the engine is given them.
    pub fn servers(&self) -> Vec<String> {
        self.providers
            .iter()
            .filter(|p| p.enabled)
            .map(UsenetProvider::server_url)
            .collect()
    }

    /// `normalized`: list order is the hierarchy — by priority, then by the user's order within a
    /// priority (a stable sort).
    pub fn normalized(mut self) -> Self {
        self.providers.sort_by_key(|provider| provider.priority);
        self.indexers.sort_by_key(|indexer| indexer.priority);
        self
    }
}

/// `DEFAULT_API_PATH`: the usual Newznab API path, filled in for new indexers.
pub const DEFAULT_API_PATH: &str = "/api";

/// `USENET_PRIORITIES`: 1 is the highest priority.
pub const USENET_PRIORITIES: std::ops::RangeInclusive<i32> = 1..=5;

/// `replaceOrAdd`: replaces the element with the same id as `value`, or adds it at the end.
pub fn replace_or_add<T: Clone>(list: &[T], value: T, id: impl Fn(&T) -> &str) -> Vec<T> {
    let key = id(&value).to_owned();
    if list.iter().any(|item| id(item) == key) {
        list.iter()
            .map(|item| {
                if id(item) == key {
                    value.clone()
                } else {
                    item.clone()
                }
            })
            .collect()
    } else {
        let mut out = list.to_vec();
        out.push(value);
        out
    }
}

/// `encodeUrlComponent`: percent-encodes `value` for a URL's user info, as form encoding does
/// but with %20 for spaces.
pub fn encode_url_component(value: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        let c = byte as char;
        if byte < 0x80 && (c.is_ascii_alphanumeric() || ".-*_".contains(c)) {
            out.push(c);
        } else {
            out.push('%');
            out.push(HEX[(byte >> 4) as usize] as char);
            out.push(HEX[(byte & 0x0F) as usize] as char);
        }
    }
    out
}

/// `UsenetConfiguration`: device-local engine tuning; never contains provider credentials or
/// NZB URLs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct UsenetConfiguration {
    pub profile: String,
    pub read_ahead: i32,
    pub max_connections: i32,
    pub prewarm_on_launch: bool,
    pub fast_mkv_startup: bool,
    pub fast_nzb_fetch: bool,
    pub prefetch_results: bool,
    pub cache_nzb: bool,
    pub allow_private_network: bool,
    pub hole_filling: bool,
    pub max_missing_articles: i32,
    pub max_consecutive_missing: i32,
    /// Blank means [`nuvio_user_agent`]; only a User-Agent the user chose is stored.
    pub search_user_agent: String,
    /// Blank means [`nuvio_user_agent`]; independent of the search User-Agent.
    pub download_user_agent: String,
    /// When a Usenet release fails to open or play, try the following Usenet releases.
    pub fallback_enabled: bool,
    /// How many following releases automatic fallback tries for one selection.
    pub fallback_max_attempts: i32,
}

impl Default for UsenetConfiguration {
    fn default() -> Self {
        Self {
            profile: Self::PROFILE_BALANCED.into(),
            read_ahead: 0,
            max_connections: 0,
            prewarm_on_launch: false,
            fast_mkv_startup: true,
            fast_nzb_fetch: true,
            prefetch_results: false,
            cache_nzb: true,
            allow_private_network: false,
            hole_filling: false,
            max_missing_articles: 5,
            max_consecutive_missing: 2,
            search_user_agent: String::new(),
            download_user_agent: String::new(),
            fallback_enabled: false,
            fallback_max_attempts: 5,
        }
    }
}

impl UsenetConfiguration {
    pub const PROFILE_LOW_MEMORY: &'static str = "low-memory";
    pub const PROFILE_BALANCED: &'static str = "balanced";
    pub const PROFILE_THROUGHPUT: &'static str = "throughput";
    pub const PROFILES: [&'static str; 3] = [
        Self::PROFILE_LOW_MEMORY,
        Self::PROFILE_BALANCED,
        Self::PROFILE_THROUGHPUT,
    ];

    /// `searchAgent`: sent by built-in indexer searches, capability checks and connection tests.
    pub fn search_agent(&self) -> String {
        let agent = self.search_user_agent.trim();
        if agent.is_empty() {
            nuvio_user_agent()
        } else {
            agent.to_owned()
        }
    }

    /// `downloadAgent`: sent by NZB downloads, unless an addon supplies its own User-Agent.
    pub fn download_agent(&self) -> String {
        let agent = self.download_user_agent.trim();
        if agent.is_empty() {
            nuvio_user_agent()
        } else {
            agent.to_owned()
        }
    }

    /// `sanitized`: within the ranges the engine accepts; saving Nuvio's own User-Agent keeps the
    /// automatic one.
    pub fn sanitized(&self) -> Self {
        let own = nuvio_user_agent();
        let custom_agent = |agent: &str| {
            let agent = agent.trim();
            if agent == own || !is_valid_user_agent(agent) {
                String::new()
            } else {
                agent.to_owned()
            }
        };
        let missing = self.max_missing_articles.clamp(1, 50);
        Self {
            profile: if Self::PROFILES.contains(&self.profile.as_str()) {
                self.profile.clone()
            } else {
                Self::PROFILE_BALANCED.into()
            },
            read_ahead: self.read_ahead.clamp(0, 512),
            max_connections: self.max_connections.clamp(0, 4096),
            max_missing_articles: missing,
            max_consecutive_missing: self.max_consecutive_missing.clamp(1, 10.min(missing)),
            search_user_agent: custom_agent(&self.search_user_agent),
            download_user_agent: custom_agent(&self.download_user_agent),
            fallback_max_attempts: self.fallback_max_attempts.clamp(1, 50),
            ..self.clone()
        }
    }

    /// The engine's memory target for this profile, in MiB (`UsenetSidecar.start`).
    pub fn memory_mib(&self) -> i32 {
        match self.profile.as_str() {
            Self::PROFILE_LOW_MEMORY => 96,
            Self::PROFILE_THROUGHPUT => 224,
            _ => 144,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn provider() -> UsenetProvider {
        UsenetProvider {
            id: "p".into(),
            name: "Provider".into(),
            host: "news.example".into(),
            username: "user name".into(),
            password: "p@ss:wörd".into(),
            ..Default::default()
        }
    }

    #[test]
    fn server_urls_carry_credentials_allowance_and_priority() {
        assert_eq!(
            provider().server_url(),
            "nntps://user%20name:p%40ss%3Aw%C3%B6rd@news.example:563/20?priority=1"
        );
        let plain = UsenetProvider {
            host: "::1".into(),
            tls: false,
            port: 119,
            username: String::new(),
            password: String::new(),
            connections: 4,
            priority: 2,
            ..provider()
        };
        assert_eq!(plain.server_url(), "nntp://[::1]:119/4?priority=2");
        assert_eq!(format!("{:?}", provider()), "UsenetProvider(id=p, enabled=true)");
    }

    #[test]
    fn readiness_needs_an_enabled_provider_and_indexer() {
        let mut config = UsenetSourceConfiguration {
            enabled: true,
            providers: vec![provider()],
            ..Default::default()
        };
        assert!(!config.ready() && !config.configured());
        config.indexers.push(UsenetIndexer::default());
        assert!(config.ready() && config.configured());
        config.indexers[0].enabled = false;
        assert!(!config.ready());
    }

    #[test]
    fn indexer_results_follow_the_display_limit_unless_set() {
        let mut config = UsenetSourceConfiguration::default();
        assert_eq!(config.indexer_results(), 200);
        config.indexer_results_limit = UsenetSourceConfiguration::AUTO_INDEXER_RESULTS;
        config.max_results = 300;
        assert_eq!(config.indexer_results(), 300);
        config.max_results = UsenetSourceConfiguration::UNLIMITED_RESULTS;
        assert_eq!(config.indexer_results(), 1000);
        assert_eq!(config.result_limit(), usize::MAX);
        let indexer = UsenetIndexer {
            fetch_results_limit: Some(0),
            ..Default::default()
        };
        assert_eq!(config.indexer_results_for(&indexer), 0);
    }

    #[test]
    fn normalizing_sorts_by_priority_and_keeps_order_within_one() {
        let config = UsenetSourceConfiguration {
            providers: vec![
                UsenetProvider {
                    id: "a".into(),
                    priority: 2,
                    ..provider()
                },
                UsenetProvider {
                    id: "b".into(),
                    priority: 1,
                    ..provider()
                },
                UsenetProvider {
                    id: "c".into(),
                    priority: 2,
                    ..provider()
                },
            ],
            ..Default::default()
        }
        .normalized();
        let ids: Vec<&str> = config.providers.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, ["b", "a", "c"]);
    }

    #[test]
    fn engine_settings_are_sanitized_into_the_engine_ranges() {
        let settings = UsenetConfiguration {
            profile: "fast".into(),
            read_ahead: 9999,
            max_connections: -1,
            max_missing_articles: 3,
            max_consecutive_missing: 9,
            search_user_agent: format!(" {} ", nuvio_user_agent()),
            download_user_agent: "Agent\u{7}".into(),
            fallback_max_attempts: 0,
            ..Default::default()
        }
        .sanitized();
        assert_eq!(settings.profile, "balanced");
        assert_eq!((settings.read_ahead, settings.max_connections), (512, 0));
        assert_eq!(
            (settings.max_missing_articles, settings.max_consecutive_missing),
            (3, 3)
        );
        assert_eq!(settings.search_user_agent, "");
        assert_eq!(settings.download_user_agent, "");
        assert_eq!(settings.fallback_max_attempts, 1);
        assert_eq!(settings.search_agent(), nuvio_user_agent());
        let custom = UsenetConfiguration {
            download_user_agent: " Custom/1.0 ".into(),
            ..Default::default()
        }
        .sanitized();
        assert_eq!(custom.download_agent(), "Custom/1.0");
    }

    #[test]
    fn json_matches_upstream_field_and_enum_names() {
        let json = serde_json::to_value(UsenetSourceConfiguration::default()).unwrap();
        assert_eq!(json["sort"], "QUALITY");
        assert_eq!(json["firstUseAccepted"], false);
        assert_eq!(json["indexerResultsLimit"], 200);
        assert!(json["addonsAbove"].is_null());
        let parsed: UsenetSourceConfiguration = serde_json::from_str(
            r#"{"enabled":true,"providers":[{"id":"x","host":"h.example"}],"unknownKey":1,"ranking":{"preset":"BALANCED"}}"#,
        )
        .unwrap();
        assert!(parsed.enabled);
        assert_eq!(parsed.providers[0].port, 563);
        assert_eq!(parsed.max_results, 50);
        let engine: UsenetConfiguration = serde_json::from_str(r#"{"fastNzbFetch":false}"#).unwrap();
        assert!(!engine.fast_nzb_fetch && engine.fast_mkv_startup);
    }
}
