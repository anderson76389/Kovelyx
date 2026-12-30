//! `UsenetValidation.kt`: indexer endpoints and the checks sources pass before they are stored.
//! Every message names no credential.

use std::sync::LazyLock;

use regex::Regex;
use url::Url;

use super::model::{USENET_PRIORITIES, UsenetIndexer, UsenetProvider, UsenetSourceConfiguration};
use super::ranking::profile::ValidationError;
use super::text::sha256_hex;
use super::urls::{http_url_or_none, is_valid_host};

static HOST_FORBIDDEN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\s/@?#]").expect("host"));
static CREDENTIAL_FORBIDDEN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[\r\n\x{0000}]").expect("credentials"));
static API_PATH_FORBIDDEN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[?#\\\s]").expect("api path"));

fn require(condition: bool, message: &str) -> Result<(), ValidationError> {
    if condition {
        Ok(())
    } else {
        Err(message.to_owned())
    }
}

/// Ktor's `Url.segments`: the decoded, non-empty path segments.
fn segments(url: &Url) -> Vec<String> {
    url.path_segments()
        .map(|segments| {
            segments
                .filter(|segment| !segment.is_empty())
                .map(|segment| {
                    percent_encoding::percent_decode_str(segment)
                        .decode_utf8_lossy()
                        .into_owned()
                })
                .collect()
        })
        .unwrap_or_default()
}

impl UsenetIndexer {
    /// `endpointUrl`: the Newznab endpoint — `api_url` with `api_path` appended, keeping the
    /// URL's query parameters. A URL that already ends with the path is used as is, so a pasted
    /// complete endpoint still works.
    pub fn endpoint_url(&self) -> Option<Url> {
        let mut url = http_url_or_none(&self.api_url)?;
        let path = self.api_path.trim().trim_matches('/');
        if path.is_empty() {
            return Some(url);
        }
        let wanted: Vec<&str> = path.split('/').collect();
        let existing = segments(&url);
        if existing.len() >= wanted.len() && existing[existing.len() - wanted.len()..] == wanted[..] {
            return Some(url);
        }
        {
            let mut path_segments = url.path_segments_mut().ok()?;
            path_segments.pop_if_empty();
            for segment in wanted.iter().filter(|segment| !segment.is_empty()) {
                path_segments.push(segment);
            }
        }
        Some(url)
    }

    /// `endpoint`: [`Self::endpoint_url`] as text; the URL as entered while it is invalid or has no
    /// path to add.
    pub fn endpoint(&self) -> String {
        if self.api_path.trim().is_empty() {
            return self.api_url.clone();
        }
        self.endpoint_url()
            .map_or_else(|| self.api_url.clone(), |url| url.to_string())
    }

    /// `stateKey`: what an indexer's state is kept under — a hash of its endpoint and key, so no
    /// secret is stored and an edited indexer starts fresh.
    pub fn state_key(&self) -> String {
        sha256_hex(&format!("{}\n{}", self.endpoint(), self.api_key))
    }

    pub fn validate(&self) -> Result<(), ValidationError> {
        let url = self.endpoint_url();
        require(
            !self.name.trim().is_empty() && url.is_some(),
            "A name and valid HTTP(S) API URL are required",
        )?;
        require(USENET_PRIORITIES.contains(&self.priority), "Invalid priority")?;
        require(
            self.fetch_results_limit
                .is_none_or(|limit| (0..=UsenetSourceConfiguration::MAX_INDEXER_RESULTS).contains(&limit)),
            "Invalid fetch limit",
        )?;
        require(
            !API_PATH_FORBIDDEN.is_match(&self.api_path)
                && self.api_path.split('/').all(|s| s != "." && s != ".."),
            "Enter an API path such as /api",
        )?;
        let url = url.expect("checked above");
        require(
            url.username().is_empty()
                && url.password().is_none_or(str::is_empty)
                && !self.api_url.contains('#'),
            "Use an API URL without user credentials or a fragment",
        )
    }
}

impl UsenetProvider {
    pub fn validate(&self) -> Result<(), ValidationError> {
        require(
            !self.name.trim().is_empty() && !self.host.trim().is_empty(),
            "Name and server host are required",
        )?;
        require(
            (1..=65535).contains(&self.port) && (1..=4096).contains(&self.connections),
            "Invalid port or connection limit",
        )?;
        require(USENET_PRIORITIES.contains(&self.priority), "Invalid priority")?;
        require(
            !HOST_FORBIDDEN.is_match(&self.host),
            "Enter a server host without a URL or port",
        )?;
        require(
            !self.username.contains(':')
                && !CREDENTIAL_FORBIDDEN.is_match(&format!("{}{}", self.username, self.password)),
            "Invalid provider credentials",
        )?;
        require(is_valid_host(&self.host), "Enter a valid server host")
    }
}

impl UsenetSourceConfiguration {
    pub fn validate(&self) -> Result<(), ValidationError> {
        self.ranking.validate()?;
        require(
            self.providers.len() <= 64 && self.indexers.len() <= 20,
            "Too many providers or indexers",
        )?;
        require(
            self.addons_above.as_ref().map_or(0, Vec::len) <= 500,
            "Too many addons above built-in Usenet",
        )?;
        let mut provider_ids: Vec<&str> = self.providers.iter().map(|p| p.id.as_str()).collect();
        provider_ids.sort_unstable();
        provider_ids.dedup();
        require(provider_ids.len() == self.providers.len(), "Failed requirement.")?;
        let mut indexer_ids: Vec<&str> = self.indexers.iter().map(|i| i.id.as_str()).collect();
        indexer_ids.sort_unstable();
        indexer_ids.dedup();
        require(indexer_ids.len() == self.indexers.len(), "Failed requirement.")?;
        self.providers.iter().try_for_each(UsenetProvider::validate)?;
        self.indexers.iter().try_for_each(UsenetIndexer::validate)?;
        let connections: i64 = self
            .providers
            .iter()
            .filter(|p| p.enabled)
            .map(|p| i64::from(p.connections))
            .sum();
        require(connections <= 4096, "Total connections exceed 4096")?;
        require(
            [0, 480, 720, 1080, 2160].contains(&self.min_resolution),
            "Failed requirement.",
        )?;
        require(
            (0..=1000).contains(&self.max_size_gb)
                && (0..=10000).contains(&self.max_age_days)
                && (self.max_results == Self::UNLIMITED_RESULTS
                    || (1..=Self::MAX_LISTED_RESULTS).contains(&self.max_results))
                && (Self::AUTO_INDEXER_RESULTS..=Self::MAX_INDEXER_RESULTS)
                    .contains(&self.indexer_results_limit),
            "Failed requirement.",
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn indexer(api_url: &str, api_path: &str) -> UsenetIndexer {
        UsenetIndexer {
            id: "i".into(),
            name: "Indexer".into(),
            api_url: api_url.into(),
            api_key: "key".into(),
            api_path: api_path.into(),
            ..Default::default()
        }
    }

    // `UsenetIndexerEndpointTest`.
    #[test]
    fn the_api_path_is_appended_once_and_keeps_the_query() {
        assert_eq!(
            indexer("https://idx.example", "/api").endpoint(),
            "https://idx.example/api"
        );
        assert_eq!(
            indexer("https://idx.example/", "api").endpoint(),
            "https://idx.example/api"
        );
        assert_eq!(
            indexer("https://idx.example/api", "/api").endpoint(),
            "https://idx.example/api"
        );
        assert_eq!(
            indexer("https://idx.example/sub/", "/api").endpoint(),
            "https://idx.example/sub/api"
        );
        assert_eq!(
            indexer("https://idx.example/sub?x=1", "/api/v2").endpoint(),
            "https://idx.example/sub/api/v2?x=1"
        );
        assert_eq!(
            indexer("https://idx.example/feed", "").endpoint(),
            "https://idx.example/feed"
        );
        assert_eq!(indexer("not a url", "/api").endpoint(), "not a url");
        assert_ne!(
            indexer("https://a.example", "/api").state_key(),
            indexer("https://b.example", "/api").state_key()
        );
    }

    #[test]
    fn indexers_need_a_clean_http_endpoint() {
        assert!(indexer("https://idx.example", "/api").validate().is_ok());
        assert!(indexer("ftp://idx.example", "/api").validate().is_err());
        assert_eq!(
            indexer("https://u:p@idx.example", "/api").validate().unwrap_err(),
            "Use an API URL without user credentials or a fragment"
        );
        assert_eq!(
            indexer("https://idx.example", "/../api").validate().unwrap_err(),
            "Enter an API path such as /api"
        );
        let limited = UsenetIndexer {
            fetch_results_limit: Some(1001),
            ..indexer("https://idx.example", "/api")
        };
        assert_eq!(limited.validate().unwrap_err(), "Invalid fetch limit");
    }

    #[test]
    fn providers_need_a_bare_host_and_clean_credentials() {
        let base = UsenetProvider {
            name: "P".into(),
            host: "news.example".into(),
            ..Default::default()
        };
        assert!(base.validate().is_ok());
        let url_host = UsenetProvider {
            host: "nntps://news.example".into(),
            ..base.clone()
        };
        assert_eq!(
            url_host.validate().unwrap_err(),
            "Enter a server host without a URL or port"
        );
        let colon_user = UsenetProvider {
            username: "a:b".into(),
            ..base.clone()
        };
        assert_eq!(colon_user.validate().unwrap_err(), "Invalid provider credentials");
        let newline = UsenetProvider {
            password: "a\nb".into(),
            ..base.clone()
        };
        assert_eq!(newline.validate().unwrap_err(), "Invalid provider credentials");
        let zero_connections = UsenetProvider {
            connections: 0,
            ..base.clone()
        };
        assert_eq!(
            zero_connections.validate().unwrap_err(),
            "Invalid port or connection limit"
        );
        let priority = UsenetProvider { priority: 6, ..base };
        assert_eq!(priority.validate().unwrap_err(), "Invalid priority");
    }

    #[test]
    fn configurations_limit_sources_and_connections() {
        let provider = UsenetProvider {
            name: "P".into(),
            host: "news.example".into(),
            connections: 3000,
            ..Default::default()
        };
        let config = UsenetSourceConfiguration {
            providers: vec![
                provider.clone(),
                UsenetProvider {
                    id: "other".into(),
                    ..provider
                },
            ],
            ..Default::default()
        };
        assert_eq!(config.validate().unwrap_err(), "Total connections exceed 4096");
        let bad_resolution = UsenetSourceConfiguration {
            min_resolution: 900,
            ..Default::default()
        };
        assert!(bad_resolution.validate().is_err());
        assert!(UsenetSourceConfiguration::default().validate().is_ok());
    }
}
