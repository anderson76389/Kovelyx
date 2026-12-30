//! `UnplayableReleases.kt`: how releases last went with the current providers. Entries are keyed
//! by hashes of the NZB URL and of the title and size: nothing secret is stored. A change of
//! providers forgets an entry, as do 30 days.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use nuvio_core::streams::StreamItem;
use nuvio_net::log_releases::release_label;
use serde::{Deserialize, Serialize};

use super::newznab::protocol::{episode_template, pack_seasons};
use super::text::sha256_hex;
use super::urls::is_valid_host;

/// `UnplayableReleaseStorage`.
pub trait UnplayableReleaseStorage: Send + Sync {
    fn load(&self) -> Option<String>;
    fn save(&self, value: &str);
    /// Changes when the stored list is cleared from outside, so a loaded copy is dropped.
    fn generation(&self) -> u64 {
        0
    }
}

/// `UnplayableRelease`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UnplayableRelease {
    pub kind: String,
    pub at: i64,
    pub providers: String,
    #[serde(default)]
    pub episode: Option<i32>,
    #[serde(default)]
    pub posted: Option<i64>,
}

/// `SiblingOutcome`: how another episode of the same upload last went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SiblingOutcome {
    pub episode: i32,
    pub failed: bool,
    pub blank: bool,
}

/// `ReleaseOutcome`: it failed for good, or it played recently.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ReleaseOutcome {
    pub failed: bool,
    pub played: bool,
}

/// Engine failures that the same release repeats with the same providers.
pub const KINDS: [&str; 4] = ["missing-article", "hole-limit", "invalid-article", BLANK];
/// A release whose video holds only zeros: a fake post under a real name.
const BLANK: &str = "blank-content";
/// A release that played; not a failure kind.
const PLAYED: &str = "played";
const RETENTION_MS: i64 = 30 * 24 * 3600 * 1000;
/// Articles of a release that played can still be removed later: trust it for two weeks.
const PLAYED_MS: i64 = 14 * 24 * 3600 * 1000;
const REPLAYED_MS: i64 = 24 * 3600 * 1000;
/// An airing season's episodes are posted about a week apart; a whole season at once.
const EPISODE_INTERVAL_MS: i64 = 8 * 24 * 3600 * 1000;
const POSTING_SLACK_MS: i64 = 2 * 24 * 3600 * 1000;
const MAX_ENTRIES: usize = 2000;
const MB: i64 = 1_000_000;

pub fn is_failure_kind(kind: Option<&str>) -> bool {
    kind.is_some_and(|kind| KINDS.contains(&kind))
}

struct Loaded {
    entries: Option<HashMap<String, UnplayableRelease>>,
    generation: u64,
    last_servers: Option<Vec<String>>,
    last_providers_key: String,
}

/// `UnplayableReleases`.
pub struct UnplayableReleases {
    storage: Arc<dyn UnplayableReleaseStorage>,
    now: Arc<dyn Fn() -> i64 + Send + Sync>,
    loaded: Mutex<Loaded>,
    revision: AtomicU64,
    /// Called after each change of [`UnplayableReleases::revision`] (`outcomeChanges` collectors).
    listener: std::sync::OnceLock<Box<dyn Fn() + Send + Sync>>,
}

impl UnplayableReleases {
    pub fn new(storage: Arc<dyn UnplayableReleaseStorage>, now: Arc<dyn Fn() -> i64 + Send + Sync>) -> Self {
        Self {
            storage,
            now,
            loaded: Mutex::new(Loaded {
                entries: None,
                generation: 0,
                last_servers: None,
                last_providers_key: String::new(),
            }),
            revision: AtomicU64::new(0),
            listener: std::sync::OnceLock::new(),
        }
    }

    /// Tells `listener` each time a release is remembered, so shown lists are arranged again.
    pub fn set_listener(&self, listener: Box<dyn Fn() + Send + Sync>) {
        let _ = self.listener.set(listener);
    }

    /// Increments when a release is remembered, so a shown result list can be arranged again.
    pub fn revision(&self) -> u64 {
        self.revision.load(Ordering::Acquire)
    }

    fn lock(&self) -> MutexGuard<'_, Loaded> {
        let mut loaded = self.loaded.lock().unwrap_or_else(PoisonError::into_inner);
        let generation = self.storage.generation();
        if loaded.entries.is_none() || loaded.generation != generation {
            loaded.generation = generation;
            loaded.entries = Some(
                self.storage
                    .load()
                    .and_then(|json| serde_json::from_str(&json).ok())
                    .unwrap_or_default(),
            );
        }
        loaded
    }

    /// `record`: remembers a release whose open or playback failed with an engine `kind` in
    /// [`KINDS`]; others are ignored. `true` when it was remembered.
    pub fn record(
        &self,
        nzb_url: Option<&str>,
        title: Option<&str>,
        size: Option<i64>,
        servers: &[String],
        kind: Option<&str>,
        posted: Option<i64>,
    ) -> bool {
        let Some(kind) = kind.filter(|kind| KINDS.contains(kind)) else {
            return false;
        };
        let mut loaded = self.lock();
        self.put(&mut loaded, nzb_url, title, size, servers, kind, posted)
    }

    /// `recordPlayed`: a release that showed its first frame. A later failure replaces this, and so
    /// does a newer success; one marked within a day is not written again, unless its upload's
    /// newest outcome is another episode's.
    pub fn record_played(
        &self,
        nzb_url: Option<&str>,
        title: Option<&str>,
        size: Option<i64>,
        servers: &[String],
        posted: Option<i64>,
    ) {
        let mut loaded = self.lock();
        let known = self.find(&mut loaded, nzb_url, title, size, servers, posted);
        let siblings_know = match sibling_key(title) {
            Some((key, episode)) => loaded
                .entries
                .as_ref()
                .and_then(|entries| entries.get(&key))
                .is_some_and(|entry| {
                    entry.kind == PLAYED && entry.episode == Some(episode) && entry.posted == posted
                }),
            None => true,
        };
        if known.is_some_and(|known| known.kind == PLAYED && (self.now)() - known.at < REPLAYED_MS)
            && siblings_know
        {
            return;
        }
        self.put(&mut loaded, nzb_url, title, size, servers, PLAYED, posted);
    }

    #[allow(clippy::too_many_arguments)]
    fn put(
        &self,
        loaded: &mut Loaded,
        nzb_url: Option<&str>,
        title: Option<&str>,
        size: Option<i64>,
        servers: &[String],
        kind: &str,
        posted: Option<i64>,
    ) -> bool {
        let keys = keys(nzb_url, title, &[size.map(|size| size / MB)]);
        if keys.is_empty() {
            return false;
        }
        let now = (self.now)();
        let entry = UnplayableRelease {
            kind: kind.to_owned(),
            at: now,
            providers: providers_key(loaded, servers),
            episode: None,
            posted,
        };
        let entries = loaded.entries.get_or_insert_with(HashMap::new);
        for key in keys {
            entries.insert(key, entry.clone());
        }
        // The upload's other episodes are told by the newest outcome among its episodes.
        if let Some((key, episode)) = sibling_key(title) {
            entries.insert(
                key,
                UnplayableRelease {
                    episode: Some(episode),
                    ..entry
                },
            );
        }
        entries.retain(|_, entry| now - entry.at <= RETENTION_MS);
        while entries.len() > MAX_ENTRIES {
            let oldest = entries
                .iter()
                .min_by_key(|(_, entry)| entry.at)
                .map(|(key, _)| key.clone())
                .expect("not empty");
            entries.remove(&oldest);
        }
        if let Ok(json) = serde_json::to_string(entries) {
            self.storage.save(&json);
        }
        self.revision.fetch_add(1, Ordering::AcqRel);
        if let Some(listener) = self.listener.get() {
            listener();
        }
        true
    }

    /// The newest entry for this release with these providers, if any.
    fn find(
        &self,
        loaded: &mut Loaded,
        nzb_url: Option<&str>,
        title: Option<&str>,
        size: Option<i64>,
        servers: &[String],
        posted: Option<i64>,
    ) -> Option<UnplayableRelease> {
        let providers = providers_key(loaded, servers);
        // Indexers round sizes differently (one to thousands of bytes): compare by megabyte,
        // either side.
        let megabytes: Vec<Option<i64>> = match size.filter(|size| *size > 0) {
            Some(size) => (size / MB - 1..=size / MB + 1).map(Some).collect(),
            None => vec![None],
        };
        let entries = loaded.entries.as_ref()?;
        keys(nzb_url, title, &megabytes)
            .iter()
            .filter_map(|key| entries.get(key))
            // A blank post is the same with every provider.
            .filter(|entry| entry.providers == providers || entry.kind == BLANK)
            // A repost under the same title and size is another upload.
            .filter(|entry| match (posted, entry.posted) {
                (Some(posted), Some(known)) => (posted - known).abs() <= POSTING_SLACK_MS,
                _ => true,
            })
            .max_by_key(|entry| entry.at)
            .cloned()
    }

    /// `outcome`: `contains` and `played` from one lookup.
    pub fn outcome(
        &self,
        nzb_url: Option<&str>,
        title: Option<&str>,
        size: Option<i64>,
        servers: &[String],
        posted: Option<i64>,
    ) -> ReleaseOutcome {
        let mut loaded = self.lock();
        let Some(entry) = self.find(&mut loaded, nzb_url, title, size, servers, posted) else {
            return ReleaseOutcome::default();
        };
        let age = (self.now)() - entry.at;
        ReleaseOutcome {
            failed: KINDS.contains(&entry.kind.as_str()) && age <= RETENTION_MS,
            played: entry.kind == PLAYED && age <= PLAYED_MS,
        }
    }

    pub fn contains(
        &self,
        nzb_url: Option<&str>,
        title: Option<&str>,
        size: Option<i64>,
        servers: &[String],
        posted: Option<i64>,
    ) -> bool {
        self.outcome(nzb_url, title, size, servers, posted).failed
    }

    /// Whether the release showed its first frame with these providers within two weeks.
    pub fn played(
        &self,
        nzb_url: Option<&str>,
        title: Option<&str>,
        size: Option<i64>,
        servers: &[String],
        posted: Option<i64>,
    ) -> bool {
        self.outcome(nzb_url, title, size, servers, posted).played
    }

    /// `sibling`: how another episode of this upload last went with these providers. `None` for a
    /// pack, or when only this episode was tried. Only a release posted about when that episode was
    /// is told.
    pub fn sibling(
        &self,
        title: Option<&str>,
        servers: &[String],
        posted: Option<i64>,
    ) -> Option<SiblingOutcome> {
        let (key, episode) = sibling_key(title)?;
        let mut loaded = self.lock();
        let providers = providers_key(&mut loaded, servers);
        let entry = loaded.entries.as_ref()?.get(&key)?.clone();
        let other = entry.episode.filter(|other| *other != episode)?;
        if entry.providers != providers && entry.kind != BLANK {
            return None;
        }
        let window = i64::from((episode - other).abs()) * EPISODE_INTERVAL_MS + POSTING_SLACK_MS;
        let (Some(posted), Some(known)) = (posted, entry.posted) else {
            return None;
        };
        if (posted - known).abs() > window {
            return None;
        }
        let age = (self.now)() - entry.at;
        if KINDS.contains(&entry.kind.as_str()) && age <= RETENTION_MS {
            Some(SiblingOutcome {
                episode: other,
                failed: true,
                blank: entry.kind == BLANK,
            })
        } else if entry.kind == PLAYED && age <= PLAYED_MS {
            Some(SiblingOutcome {
                episode: other,
                failed: false,
                blank: false,
            })
        } else {
            None
        }
    }

    pub fn record_stream(&self, stream: &StreamItem, kind: Option<&str>) {
        let remembered = self.record(
            stream.nzb_url.as_deref(),
            stream.title.as_deref(),
            stream.behavior_hints.video_size,
            &stream.nzb_servers,
            kind,
            stream.published_at,
        );
        if remembered {
            log::info!(
                "remembered kind={} {}",
                kind.unwrap_or_default(),
                release_label(stream)
            );
        }
    }

    pub fn contains_stream(&self, stream: &StreamItem) -> bool {
        self.contains(
            stream.nzb_url.as_deref(),
            stream.title.as_deref(),
            stream.behavior_hints.video_size,
            &stream.nzb_servers,
            stream.published_at,
        )
    }

    pub fn record_played_stream(&self, stream: &StreamItem) {
        self.record_played(
            stream.nzb_url.as_deref(),
            stream.title.as_deref(),
            stream.behavior_hints.video_size,
            &stream.nzb_servers,
            stream.published_at,
        );
    }

    pub fn played_stream(&self, stream: &StreamItem) -> bool {
        self.played(
            stream.nzb_url.as_deref(),
            stream.title.as_deref(),
            stream.behavior_hints.video_size,
            &stream.nzb_servers,
            stream.published_at,
        )
    }

    pub fn sibling_stream(&self, stream: &StreamItem) -> Option<SiblingOutcome> {
        self.sibling(stream.title.as_deref(), &stream.nzb_servers, stream.published_at)
    }
}

fn sibling_key(title: Option<&str>) -> Option<(String, i32)> {
    let name = title
        .map(|title| title.trim().to_lowercase())
        .filter(|name| !name.is_empty())?;
    episode_template(&name).map(|(template, episode)| (format!("s:{}", sha256_hex(&template)), episode))
}

/// The keys of a release at each of `megabytes`; every key is hashed once.
fn keys(nzb_url: Option<&str>, title: Option<&str>, megabytes: &[Option<i64>]) -> Vec<String> {
    let name = title
        .map(|title| title.trim().to_lowercase())
        .filter(|name| !name.is_empty());
    let titles: Vec<String> = match name {
        None => Vec::new(),
        // A season pack's title names it, and its listed size changes once the episode count gives
        // an episode's share: the size is left out of its key.
        Some(name) if !pack_seasons(&name).is_empty() => {
            vec![format!("t:{}", sha256_hex(&format!("{name}\npack")))]
        }
        Some(name) => {
            let mut sizes: Vec<i64> = Vec::new();
            for size in megabytes.iter().flatten().filter(|size| **size > 0) {
                if !sizes.contains(size) {
                    sizes.push(*size);
                }
            }
            sizes
                .into_iter()
                .map(|size| format!("t:{}", sha256_hex(&format!("{name}\n{size}MB"))))
                .collect()
        }
    };
    nzb_url
        .filter(|url| !url.trim().is_empty())
        .map(|url| format!("u:{}", sha256_hex(url)))
        .into_iter()
        .chain(titles)
        .collect()
}

/// The providers' addresses only: credentials, connections and priorities do not change what they
/// hold.
fn providers_key(loaded: &mut Loaded, servers: &[String]) -> String {
    // A search asks with the same providers for every result.
    if loaded.last_servers.as_deref() == Some(servers) {
        return loaded.last_providers_key.clone();
    }
    let mut addresses: Vec<String> = servers.iter().map(|server| server_address(server)).collect();
    addresses.sort();
    addresses.dedup();
    let key = sha256_hex(&addresses.join("\n"));
    loaded.last_servers = Some(servers.to_vec());
    loaded.last_providers_key = key.clone();
    key
}

/// `serverAddress`: a server URL's scheme, host and port as java.net.URI gives them
/// ("nntps://host:563"); empty for a URL that cannot be read.
pub fn server_address(server: &str) -> String {
    let Some((scheme, rest)) = server.split_once("://") else {
        return String::new();
    };
    if !scheme.chars().next().is_some_and(char::is_alphabetic) {
        return String::new();
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host_and_port = authority.rsplit('@').next().unwrap_or(authority);
    let (host, port) = if host_and_port.starts_with('[') {
        match host_and_port.split_once(']') {
            Some((host, rest)) => (
                format!("{host}]"),
                rest.strip_prefix(':').unwrap_or(rest).to_owned(),
            ),
            None => (format!("{host_and_port}]"), String::new()),
        }
    } else {
        match host_and_port.split_once(':') {
            Some((host, port)) => (host.to_owned(), port.to_owned()),
            None => (host_and_port.to_owned(), String::new()),
        }
    };
    if !is_valid_host(&host) {
        return String::new();
    }
    let port = if port.is_empty() {
        "-1".to_owned()
    } else {
        match port.parse::<i32>() {
            Ok(port) => port.to_string(),
            Err(_) => return String::new(),
        }
    };
    format!("{scheme}://{host}:{port}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicI64;

    #[derive(Default)]
    struct Memory(Mutex<Option<String>>);

    impl UnplayableReleaseStorage for Memory {
        fn load(&self) -> Option<String> {
            self.0.lock().unwrap().clone()
        }
        fn save(&self, value: &str) {
            *self.0.lock().unwrap() = Some(value.to_owned());
        }
    }

    fn releases(clock: Arc<AtomicI64>) -> (Arc<Memory>, UnplayableReleases) {
        let storage = Arc::new(Memory::default());
        let releases =
            UnplayableReleases::new(storage.clone(), Arc::new(move || clock.load(Ordering::Acquire)));
        (storage, releases)
    }

    fn servers(host: &str) -> Vec<String> {
        vec![format!("nntps://user:secret@{host}:563/20?priority=1")]
    }

    #[test]
    fn each_remembered_outcome_tells_the_listener() {
        let clock = Arc::new(AtomicI64::new(1_000));
        let (_, releases) = releases(clock);
        let calls = Arc::new(AtomicI64::new(0));
        let seen = calls.clone();
        releases.set_listener(Box::new(move || {
            seen.fetch_add(1, Ordering::AcqRel);
        }));
        let a = servers("news.example");
        releases.record(
            None,
            Some("Movie.2020.1080p-G"),
            Some(5_000_000_000),
            &a,
            Some("missing-article"),
            None,
        );
        // A kind the release would not repeat is not remembered and tells nobody.
        releases.record(
            None,
            Some("Other.2020.1080p-G"),
            Some(5_000_000_000),
            &a,
            Some("network"),
            None,
        );
        assert_eq!(calls.load(Ordering::Acquire), 1);
        assert_eq!(releases.revision(), 1);
    }

    // `UnplayableReleasesTest`.
    #[test]
    fn failures_are_remembered_per_provider_set_without_secrets() {
        let clock = Arc::new(AtomicI64::new(1_000));
        let (storage, releases) = releases(clock.clone());
        let a = servers("news.example");
        releases.record(
            Some("https://indexer.example/get?apikey=K"),
            Some("Movie.2020.1080p-G"),
            Some(5_000_000_000),
            &a,
            Some("missing-article"),
            None,
        );
        assert!(releases.contains(Some("https://indexer.example/get?apikey=K"), None, None, &a, None));
        // Another indexer's link for the same title and size (rounded a megabyte apart).
        assert!(releases.contains(
            Some("https://other.example/x"),
            Some("movie.2020.1080p-g"),
            Some(5_000_900_000),
            &a,
            None
        ));
        // Other providers may still have the articles.
        assert!(!releases.contains(
            Some("https://indexer.example/get?apikey=K"),
            None,
            None,
            &servers("other.example"),
            None
        ));
        // A failure kind the release would not repeat is ignored.
        releases.record(
            Some("https://indexer.example/y"),
            Some("Y"),
            None,
            &a,
            Some("busy"),
            None,
        );
        assert!(!releases.contains(Some("https://indexer.example/y"), None, None, &a, None));
        let stored = storage.0.lock().unwrap().clone().unwrap();
        assert!(!stored.contains("secret") && !stored.contains("apikey") && !stored.contains("Movie"));
        // Thirty days later it is forgotten.
        clock.store(1_000 + RETENTION_MS + 1, Ordering::Release);
        assert!(!releases.contains(Some("https://indexer.example/get?apikey=K"), None, None, &a, None));
    }

    #[test]
    fn played_releases_and_siblings() {
        let clock = Arc::new(AtomicI64::new(10 * 86_400_000));
        let (_, releases) = releases(clock.clone());
        let a = servers("news.example");
        let posted = Some(9 * 86_400_000);
        releases.record_played(
            Some("u1"),
            Some("Show.S01E01.1080p.WEB-DL-G"),
            Some(1),
            &a,
            posted,
        );
        assert!(releases.played(Some("u1"), None, None, &a, posted));
        let sibling = releases
            .sibling(Some("Show.S01E02.1080p.WEB-DL-G"), &a, posted)
            .unwrap();
        assert_eq!(
            sibling,
            SiblingOutcome {
                episode: 1,
                failed: false,
                blank: false
            }
        );
        // A repost far from that episode's posting is another upload.
        assert!(
            releases
                .sibling(
                    Some("Show.S01E02.1080p.WEB-DL-G"),
                    &a,
                    Some(9 * 86_400_000 + 30 * 86_400_000)
                )
                .is_none()
        );
        releases.record(
            Some("u3"),
            Some("Show.S01E03.1080p.WEB-DL-G"),
            Some(1),
            &a,
            Some("blank-content"),
            posted,
        );
        let sibling = releases
            .sibling(Some("Show.S01E02.1080p.WEB-DL-G"), &servers("x.example"), posted)
            .unwrap();
        assert!(sibling.failed && sibling.blank && sibling.episode == 3);
    }

    #[test]
    fn server_addresses_drop_credentials_and_options() {
        assert_eq!(
            server_address("nntps://u:p@news.example:563/20?priority=1"),
            "nntps://news.example:563"
        );
        assert_eq!(server_address("nntp://[::1]/4"), "nntp://[::1]:-1");
        assert_eq!(server_address("not a url"), "");
    }
}
