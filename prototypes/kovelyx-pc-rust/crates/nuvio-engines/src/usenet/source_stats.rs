//! Port of `UsenetSourceStats.kt`: how each indexer and provider did. Searches, requests, NZB
//! downloads and how releases played for an indexer; articles served and missing for a provider.
//! Kept per day for a month and in total, each split by movies and shows, so settings can show the
//! last week, the last month or everything. Sources are kept under their ids, so an edited source,
//! such as one with a new API key, keeps its counts; nothing names a source or holds a key or
//! credential. The same counts as NuvioTV's.
//!
//! A search sends several requests to every indexer within a second, so counts are saved at most
//! every [`SAVE_INTERVAL_MS`]; [`UsenetSourceStats::flush`] saves the rest when the app leaves the
//! foreground.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use serde::{Deserialize, Serialize};

use super::model::UsenetProvider;
use super::stats_models::{
    ContentKind, IndexerCounts, ProviderCounts, RequestOutcome, SearchOutcome, StatsContent, StatsPeriod,
    UsenetStatsRecorder,
};
use super::text::LruMap;
use super::urls::is_valid_host;

/// How many days are kept per day.
pub const DAYS: i64 = 30;
pub const SAVE_INTERVAL_MS: i64 = 5_000;
pub const OUTCOME_INTERVAL_MS: i64 = 12 * 3600 * 1000;
pub const RETENTION_MS: i64 = 180 * 24 * 3600 * 1000;
/// Per kind of source.
pub const MAX_SOURCES: usize = 32;
const MAX_ATTRIBUTIONS: usize = 4000;
const MAX_PROVIDER_LINKS: usize = 64;
/// Engine failure kinds a provider causes: articles it lacks or serves damaged.
pub const PROVIDER_FAILURES: [&str; 3] = ["missing-article", "hole-limit", "invalid-article"];
const PERIOD: &str = "period";
const CONTENT: &str = "content";
const NEVER: i64 = i64::MIN / 2;
const DAY_MS: i64 = 86_400_000;

/// `UsenetStatsStorage`: where the counts persist; the app uses its settings store.
pub trait UsenetStatsStorage: Send + Sync {
    fn load(&self) -> Option<String>;
    fn save(&self, value: &str);
    /// Removes the saved counts at once; the chosen period and content stay.
    fn clear(&self);
    fn load_preference(&self, name: &str) -> Option<String>;
    fn save_preference(&self, name: &str, value: &str);
    /// Changes when the stored counts are cleared from outside, so a loaded copy is dropped.
    fn generation(&self) -> u64 {
        0
    }
}

/// `Split`: counts split by what they were for; only the parts with events exist.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(bound(serialize = "T: Serialize", deserialize = "T: Deserialize<'de>"))]
pub struct Split<T> {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub movie: Option<T>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub show: Option<T>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub other: Option<T>,
}

impl<T> Default for Split<T> {
    fn default() -> Self {
        Self {
            movie: None,
            show: None,
            other: None,
        }
    }
}

impl<T: Copy + Default + std::ops::Add<Output = T>> Split<T> {
    fn update(&mut self, kind: Option<ContentKind>, change: &dyn Fn(T) -> T) {
        let part = match kind {
            Some(ContentKind::Movie) => &mut self.movie,
            Some(ContentKind::Show) => &mut self.show,
            None => &mut self.other,
        };
        *part = Some(change(part.unwrap_or_default()));
    }

    fn select(&self, content: StatsContent) -> Option<T> {
        match content {
            StatsContent::All => [self.movie, self.show, self.other]
                .into_iter()
                .flatten()
                .reduce(|a, b| a + b),
            StatsContent::Movies => self.movie,
            StatsContent::Shows => self.show,
        }
    }
}

/// `SourceRecord`: one source's counts, per local day for the last [`DAYS`] days, and since it was
/// first counted.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    rename_all = "camelCase",
    bound(serialize = "T: Serialize", deserialize = "T: Deserialize<'de>")
)]
pub struct SourceRecord<T> {
    pub since: i64,
    pub touched_at: i64,
    #[serde(default)]
    pub total: Split<T>,
    /// By local epoch day.
    #[serde(default)]
    pub days: BTreeMap<i64, Split<T>>,
}

impl<T: Copy + Default + std::ops::Add<Output = T>> SourceRecord<T> {
    fn counts(&self, period: StatsPeriod, content: StatsContent, today: i64) -> Option<T> {
        if period == StatsPeriod::AllTime {
            return self.total.select(content);
        }
        let first = today - if period == StatsPeriod::Last7Days { 7 } else { DAYS } + 1;
        self.days
            .range(first..)
            .filter_map(|(_, split)| split.select(content))
            .reduce(|a, b| a + b)
    }
}

/// `StoredUsenetStats`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StoredUsenetStats {
    pub indexers: HashMap<String, SourceRecord<IndexerCounts>>,
    pub providers: HashMap<String, SourceRecord<ProviderCounts>>,
}

/// What the engine says each provider did for a session; a provider is named by its index in the
/// session's servers.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ProviderReports {
    providers: Vec<ProviderReport>,
}

#[derive(Debug, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct ProviderReport {
    server: i64,
    articles: i64,
    bytes: i64,
    missing: i64,
    errors: i64,
    ttfb_ms: f64,
}

impl Default for ProviderReport {
    fn default() -> Self {
        Self {
            server: -1,
            articles: 0,
            bytes: 0,
            missing: 0,
            errors: 0,
            ttfb_ms: 0.0,
        }
    }
}

/// `providerAccount`: which account a server is, its address and username. Its password,
/// connections and priority are left out, so a server listed with another password is still the
/// same account.
pub fn provider_account(server_url: Option<&str>) -> Option<String> {
    let text = server_url?;
    let (scheme, rest) = text.split_once("://")?;
    let mut chars = scheme.chars();
    if !chars.next().is_some_and(|first| first.is_ascii_alphabetic())
        || !chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
    {
        return None;
    }
    let authority = rest
        .split('/')
        .next()
        .unwrap_or_default()
        .split('?')
        .next()
        .unwrap_or_default()
        .split('#')
        .next()
        .unwrap_or_default();
    let host_and_port = authority.rsplit_once('@').map_or(authority, |(_, after)| after);
    let (host, port) = if host_and_port.starts_with('[') {
        let host = format!("{}]", host_and_port.split(']').next().unwrap_or_default());
        let port = host_and_port.split_once(']').map_or("", |(_, after)| after);
        (host, port.strip_prefix(':').unwrap_or(port).to_owned())
    } else {
        let mut parts = host_and_port.splitn(2, ':');
        (
            parts.next().unwrap_or_default().to_owned(),
            parts.next().unwrap_or_default().to_owned(),
        )
    };
    if host.is_empty() || host == "[]" || !is_valid_host(&host) {
        return None;
    }
    let port_number =
        port.parse::<i32>()
            .ok()
            .filter(|it| *it > 0)
            .unwrap_or(if scheme.eq_ignore_ascii_case("nntps") {
                563
            } else {
                119
            });
    let user = authority
        .rsplit_once('@')
        .map_or("", |(before, _)| before)
        .split(':')
        .next()
        .unwrap_or_default();
    Some(format!(
        "{}:{port_number}\n{}",
        host.to_lowercase(),
        decode_url_part(user)
    ))
}

/// `decodeURLPart`, or the text itself when it is not well encoded.
fn decode_url_part(text: &str) -> String {
    let bytes = text.as_bytes();
    let malformed = bytes.iter().enumerate().any(|(index, byte)| {
        *byte == b'%'
            && !(bytes.get(index + 1).is_some_and(u8::is_ascii_hexdigit)
                && bytes.get(index + 2).is_some_and(u8::is_ascii_hexdigit))
    });
    if malformed {
        return text.to_owned();
    }
    percent_encoding::percent_decode_str(text)
        .decode_utf8()
        .map_or_else(|_| text.to_owned(), |decoded| decoded.into_owned())
}

/// Which indexer listed a release, and what for. Memory only: release URLs carry API keys.
/// `outcome_at` keeps a replayed first frame from counting twice.
struct Attribution {
    indexer: String,
    kind: Option<ContentKind>,
    outcome_at: i64,
}

struct Records {
    indexers: HashMap<String, SourceRecord<IndexerCounts>>,
    providers: HashMap<String, SourceRecord<ProviderCounts>>,
}

struct Inner {
    loaded: Option<Records>,
    loaded_generation: u64,
    dirty: bool,
    saved_at: i64,
    period: StatsPeriod,
    content: StatsContent,
    attributions: LruMap<String, Attribution>,
    /// Configured providers' ids by server URL and by account, from `know_providers`. The engine
    /// names a session's providers by the URLs it was opened with, which may predate an edit; those
    /// stay here, so the session still counts for the edited provider. Memory only: URLs hold
    /// passwords.
    provider_ids: LruMap<String, String>,
    account_ids: LruMap<String, String>,
}

/// Runs saves in order, off the calling thread.
pub type Background = Arc<dyn Fn(Box<dyn FnOnce() + Send>) + Send + Sync>;

/// `UsenetSourceStats`.
pub struct UsenetSourceStats {
    storage: Arc<dyn UsenetStatsStorage>,
    now: Arc<dyn Fn() -> i64 + Send + Sync>,
    /// The local time zone's offset from UTC at an instant, which sets where days start.
    offset_ms: Arc<dyn Fn(i64) -> i64 + Send + Sync>,
    background: Background,
    inner: Mutex<Inner>,
    /// Increments on every change, so settings can show counts that searches and playback update.
    revision: AtomicU64,
    listener: OnceLock<Box<dyn Fn() + Send + Sync>>,
}

impl UsenetSourceStats {
    pub fn new(
        storage: Arc<dyn UsenetStatsStorage>,
        now: Arc<dyn Fn() -> i64 + Send + Sync>,
        offset_ms: Arc<dyn Fn(i64) -> i64 + Send + Sync>,
        background: Background,
    ) -> Self {
        Self {
            storage,
            now,
            offset_ms,
            background,
            inner: Mutex::new(Inner {
                loaded: None,
                loaded_generation: 0,
                dirty: false,
                saved_at: NEVER,
                period: StatsPeriod::Last30Days,
                content: StatsContent::All,
                attributions: LruMap::new(MAX_ATTRIBUTIONS),
                provider_ids: LruMap::new(MAX_PROVIDER_LINKS),
                account_ids: LruMap::new(MAX_PROVIDER_LINKS),
            }),
            revision: AtomicU64::new(0),
            listener: OnceLock::new(),
        }
    }

    /// Called after every change (`revision`'s collectors upstream).
    pub fn set_listener(&self, listener: Box<dyn Fn() + Send + Sync>) {
        let _ = self.listener.set(listener);
    }

    pub fn revision(&self) -> u64 {
        self.revision.load(Ordering::Acquire)
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn bump(&self) {
        self.revision.fetch_add(1, Ordering::AcqRel);
        if let Some(listener) = self.listener.get() {
            listener();
        }
    }

    /// Loaded on first use, and again after an account reset cleared the storage.
    fn records<'a>(&self, inner: &'a mut Inner) -> &'a mut Records {
        let generation = self.storage.generation();
        if inner.loaded.is_none() || inner.loaded_generation != generation {
            inner.loaded_generation = generation;
            inner.dirty = false;
            inner.period = match self.storage.load_preference(PERIOD).as_deref() {
                Some("LAST_7_DAYS") => StatsPeriod::Last7Days,
                Some("ALL_TIME") => StatsPeriod::AllTime,
                _ => StatsPeriod::Last30Days,
            };
            inner.content = match self.storage.load_preference(CONTENT).as_deref() {
                Some("MOVIES") => StatsContent::Movies,
                Some("SHOWS") => StatsContent::Shows,
                _ => StatsContent::All,
            };
            let stored =
                serde_json::from_str::<StoredUsenetStats>(self.storage.load().as_deref().unwrap_or("{}"))
                    .unwrap_or_default();
            inner.loaded = Some(Records {
                indexers: stored.indexers,
                providers: stored.providers,
            });
        }
        inner.loaded.as_mut().expect("loaded above")
    }

    /// Loads the counts and the chosen filters.
    pub fn load(&self) {
        let mut inner = self.lock();
        self.records(&mut inner);
    }

    pub fn period(&self) -> StatsPeriod {
        let mut inner = self.lock();
        self.records(&mut inner);
        inner.period
    }

    pub fn content(&self) -> StatsContent {
        let mut inner = self.lock();
        self.records(&mut inner);
        inner.content
    }

    fn today(&self) -> i64 {
        let now = (self.now)();
        (now + (self.offset_ms)(now)).div_euclid(DAY_MS)
    }

    /// A configured provider's id: by its exact URL, else by account, such as for an addon's
    /// release.
    fn provider_id(inner: &mut Inner, server: Option<&str>) -> Option<String> {
        let server = server?;
        if let Some(id) = inner.provider_ids.get(&server.to_owned()) {
            return Some(id.clone());
        }
        let account = provider_account(Some(server))?;
        inner.account_ids.get(&account).cloned()
    }

    fn add<T: Copy + Default + std::ops::Add<Output = T>>(
        map: &mut HashMap<String, SourceRecord<T>>,
        key: &str,
        kind: Option<ContentKind>,
        at: i64,
        today: i64,
        change: &dyn Fn(T) -> T,
    ) {
        let record = map.entry(key.to_owned()).or_insert_with(|| SourceRecord {
            since: at,
            touched_at: at,
            total: Split::default(),
            days: BTreeMap::new(),
        });
        record.days.entry(today).or_default().update(kind, change);
        record.total.update(kind, change);
        record.touched_at = at;
    }

    fn count_indexer(
        &self,
        key: &str,
        kind: Option<ContentKind>,
        change: &dyn Fn(IndexerCounts) -> IndexerCounts,
    ) {
        let at = (self.now)();
        let today = self.today();
        {
            let mut inner = self.lock();
            Self::add(
                &mut self.records(&mut inner).indexers,
                key,
                kind,
                at,
                today,
                change,
            );
            self.changed(&mut inner);
        }
        self.bump();
    }

    fn changed(&self, inner: &mut Inner) {
        inner.dirty = true;
        if (self.now)() - inner.saved_at >= SAVE_INTERVAL_MS {
            self.save(inner);
        }
    }

    fn save(&self, inner: &mut Inner) {
        let at = (self.now)();
        let first = self.today() - DAYS + 1;
        let records = self.records(inner);
        prune(&mut records.indexers, at, first);
        prune(&mut records.providers, at, first);
        let snapshot = StoredUsenetStats {
            indexers: records.indexers.clone(),
            providers: records.providers.clone(),
        };
        inner.dirty = false;
        inner.saved_at = at;
        let storage = self.storage.clone();
        (self.background)(Box::new(move || {
            if let Ok(json) = serde_json::to_string(&snapshot) {
                storage.save(&json);
            }
        }));
    }

    fn outcome(&self, nzb_url: Option<&str>, change: &dyn Fn(IndexerCounts) -> IndexerCounts) {
        let Some(url) = nzb_url else { return };
        let now = (self.now)();
        let target = {
            let mut inner = self.lock();
            let Some(attribution) = inner.attributions.get_mut(&url.to_owned()) else {
                return;
            };
            // Player restarts and decoder switches show the first frame again.
            if now - attribution.outcome_at < OUTCOME_INTERVAL_MS {
                return;
            }
            attribution.outcome_at = now;
            (attribution.indexer.clone(), attribution.kind)
        };
        self.count_indexer(&target.0, target.1, change);
    }

    pub fn indexer(&self, key: &str, period: StatsPeriod, content: StatsContent) -> Option<IndexerCounts> {
        let today = self.today();
        let mut inner = self.lock();
        self.records(&mut inner)
            .indexers
            .get(key)?
            .counts(period, content, today)
    }

    pub fn indexer_today(&self, key: &str, content: StatsContent) -> Option<IndexerCounts> {
        let today = self.today();
        let mut inner = self.lock();
        self.records(&mut inner)
            .indexers
            .get(key)?
            .days
            .get(&today)?
            .select(content)
    }

    /// When the indexer was first counted, or since the last reset.
    pub fn indexer_since(&self, key: &str) -> Option<i64> {
        let mut inner = self.lock();
        self.records(&mut inner)
            .indexers
            .get(key)
            .map(|record| record.since)
    }

    pub fn provider(&self, key: &str, period: StatsPeriod, content: StatsContent) -> Option<ProviderCounts> {
        let today = self.today();
        let mut inner = self.lock();
        self.records(&mut inner)
            .providers
            .get(key)?
            .counts(period, content, today)
    }

    pub fn provider_since(&self, key: &str) -> Option<i64> {
        let mut inner = self.lock();
        self.records(&mut inner)
            .providers
            .get(key)
            .map(|record| record.since)
    }

    pub fn set_period(&self, period: StatsPeriod) {
        {
            let mut inner = self.lock();
            self.records(&mut inner);
            if inner.period == period {
                return;
            }
            inner.period = period;
            self.storage.save_preference(PERIOD, &enum_name(&period));
        }
        self.bump();
    }

    pub fn set_content(&self, content: StatsContent) {
        {
            let mut inner = self.lock();
            self.records(&mut inner);
            if inner.content == content {
                return;
            }
            inner.content = content;
            self.storage.save_preference(CONTENT, &enum_name(&content));
        }
        self.bump();
    }

    /// Forgets every count at once; the chosen period and content stay.
    pub fn reset(&self) {
        {
            let mut inner = self.lock();
            let records = self.records(&mut inner);
            records.indexers.clear();
            records.providers.clear();
            inner.dirty = false;
            // After any save already queued, so an older copy cannot come back.
            let storage = self.storage.clone();
            (self.background)(Box::new(move || storage.clear()));
        }
        self.bump();
    }

    /// Saves counts that were held back.
    pub fn flush(&self) {
        let mut inner = self.lock();
        if inner.dirty {
            self.save(&mut inner);
        }
    }
}

/// The enum's stored name, such as `ALL_TIME`.
fn enum_name<T: Serialize>(value: &T) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|it| it.as_str().map(str::to_owned))
        .unwrap_or_default()
}

/// Deleted sources stop being counted: forget them, bound the size, and drop days past the month.
fn prune<T>(map: &mut HashMap<String, SourceRecord<T>>, at: i64, first_day: i64) {
    map.retain(|_, record| at - record.touched_at <= RETENTION_MS);
    while map.len() > MAX_SOURCES {
        let Some(oldest) = map
            .iter()
            .min_by_key(|(_, record)| record.touched_at)
            .map(|(key, _)| key.clone())
        else {
            break;
        };
        map.remove(&oldest);
    }
    for record in map.values_mut() {
        record.days.retain(|day, _| *day >= first_day);
    }
}

impl UsenetStatsRecorder for UsenetSourceStats {
    fn indexer_request(
        &self,
        indexer: &str,
        kind: Option<ContentKind>,
        outcome: RequestOutcome,
        elapsed_ms: i64,
    ) {
        self.count_indexer(indexer, kind, &|it| match outcome {
            RequestOutcome::Answered => IndexerCounts {
                requests: it.requests + 1,
                answered: it.answered + 1,
                response_ms: it.response_ms + elapsed_ms.max(0),
                ..it
            },
            RequestOutcome::Failed => IndexerCounts {
                requests: it.requests + 1,
                failed_requests: it.failed_requests + 1,
                ..it
            },
            RequestOutcome::Limited => IndexerCounts {
                requests: it.requests + 1,
                limited_requests: it.limited_requests + 1,
                ..it
            },
        });
    }

    fn indexer_search(&self, indexer: &str, kind: ContentKind, outcome: SearchOutcome, releases: i32) {
        self.count_indexer(indexer, Some(kind), &|it| match outcome {
            SearchOutcome::Answered => IndexerCounts {
                searches: it.searches + 1,
                releases: it.releases + i64::from(releases.max(0)),
                empty_searches: it.empty_searches + i32::from(releases <= 0),
                ..it
            },
            SearchOutcome::Failed => IndexerCounts {
                searches: it.searches + 1,
                failed_searches: it.failed_searches + 1,
                ..it
            },
            SearchOutcome::Paused => IndexerCounts {
                searches: it.searches + 1,
                paused_searches: it.paused_searches + 1,
                ..it
            },
        });
    }

    fn remember(&self, nzb_urls: &[String], indexer: &str, kind: Option<ContentKind>) {
        let mut inner = self.lock();
        for url in nzb_urls {
            if url.trim().is_empty() {
                continue;
            }
            // A release listed again keeps when its outcome last counted.
            let outcome_at = inner
                .attributions
                .get(url)
                .map_or(NEVER, |known| known.outcome_at);
            inner.attributions.set(
                url.clone(),
                Attribution {
                    indexer: indexer.to_owned(),
                    kind,
                    outcome_at,
                },
            );
        }
    }

    fn grabbed(&self, nzb_url: Option<&str>) {
        let target = {
            let mut inner = self.lock();
            let Some(url) = nzb_url else { return };
            let Some(attribution) = inner.attributions.get(&url.to_owned()) else {
                return;
            };
            (attribution.indexer.clone(), attribution.kind)
        };
        self.count_indexer(&target.0, target.1, &|it| IndexerCounts {
            grabs: it.grabs + 1,
            ..it
        });
    }

    fn played(&self, nzb_url: Option<&str>) {
        self.outcome(nzb_url, &|it| IndexerCounts {
            played: it.played + 1,
            ..it
        });
    }

    fn unavailable(&self, nzb_url: Option<&str>) {
        self.outcome(nzb_url, &|it| IndexerCounts {
            unavailable: it.unavailable + 1,
            ..it
        });
    }

    fn provider_session(
        &self,
        servers: &[String],
        kind: Option<ContentKind>,
        body: &str,
        refused: bool,
        failure: Option<&str>,
    ) {
        if body.trim().is_empty() {
            return;
        }
        let provider_failure = refused && failure.is_some_and(|it| PROVIDER_FAILURES.contains(&it));
        let Ok(reports) = serde_json::from_str::<ProviderReports>(body) else {
            return;
        };
        let at = (self.now)();
        let today = self.today();
        {
            let mut inner = self.lock();
            // Two listings of one provider (an addon's, with another password, say) are one here.
            let mut sessions: Vec<(String, ProviderCounts)> = Vec::new();
            for report in reports.providers {
                let server = usize::try_from(report.server)
                    .ok()
                    .and_then(|index| servers.get(index))
                    .map(String::as_str);
                let Some(key) = Self::provider_id(&mut inner, server) else {
                    continue;
                };
                let ttfb = (report.ttfb_ms > 0.0 && report.ttfb_ms.is_finite())
                    .then(|| report.ttfb_ms.round() as i64);
                let counts = ProviderCounts {
                    articles: report.articles.max(0),
                    bytes: report.bytes.max(0),
                    missing: report.missing.max(0),
                    errors: report.errors.max(0),
                    ttfb_ms: ttfb.unwrap_or(0),
                    ttfb_sessions: i32::from(ttfb.is_some()),
                    ..Default::default()
                };
                // An open refused before any article was asked of the provider, such as for an NZB
                // too large to read, did not use it.
                if refused && counts.articles + counts.missing + counts.errors == 0 {
                    continue;
                }
                match sessions.iter_mut().find(|(known, _)| *known == key) {
                    None => sessions.push((key, counts)),
                    // A session measures one first byte per provider: the first listing's.
                    Some((_, known)) if known.ttfb_sessions > 0 => {
                        *known = *known
                            + ProviderCounts {
                                ttfb_ms: 0,
                                ttfb_sessions: 0,
                                ..counts
                            };
                    }
                    Some((_, known)) => *known = *known + counts,
                }
            }
            if sessions.is_empty() {
                return;
            }
            for (key, counts) in sessions {
                let failed_here = provider_failure && counts.missing + counts.errors > 0;
                let session = ProviderCounts {
                    sessions: 1,
                    failed_opens: i32::from(failed_here),
                    ..counts
                };
                Self::add(
                    &mut self.records(&mut inner).providers,
                    &key,
                    kind,
                    at,
                    today,
                    &|it| it + session,
                );
            }
            self.changed(&mut inner);
        }
        self.bump();
    }

    fn know_providers(&self, providers: &[UsenetProvider]) {
        let mut inner = self.lock();
        for provider in providers {
            let url = provider.server_url();
            inner.provider_ids.set(url.clone(), provider.id.clone());
            if let Some(account) = provider_account(Some(&url)) {
                inner.account_ids.set(account, provider.id.clone());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct MemoryStorage {
        value: Mutex<Option<String>>,
        preferences: Mutex<HashMap<String, String>>,
        generation: AtomicU64,
    }

    impl UsenetStatsStorage for MemoryStorage {
        fn load(&self) -> Option<String> {
            self.value.lock().unwrap().clone()
        }
        fn save(&self, value: &str) {
            *self.value.lock().unwrap() = Some(value.to_owned());
        }
        fn clear(&self) {
            *self.value.lock().unwrap() = None;
        }
        fn load_preference(&self, name: &str) -> Option<String> {
            self.preferences.lock().unwrap().get(name).cloned()
        }
        fn save_preference(&self, name: &str, value: &str) {
            self.preferences
                .lock()
                .unwrap()
                .insert(name.to_owned(), value.to_owned());
        }
        fn generation(&self) -> u64 {
            self.generation.load(Ordering::Acquire)
        }
    }

    struct Clock(AtomicU64);

    impl Clock {
        fn set(&self, at: i64) {
            self.0.store(at as u64, Ordering::Release);
        }
        fn get(&self) -> i64 {
            self.0.load(Ordering::Acquire) as i64
        }
    }

    const DAY0: i64 = 20_000 * DAY_MS + 12 * 3600 * 1000;

    fn stats(storage: Arc<MemoryStorage>) -> (UsenetSourceStats, Arc<Clock>) {
        let clock = Arc::new(Clock(AtomicU64::new(DAY0 as u64)));
        let now = clock.clone();
        let stats = UsenetSourceStats::new(
            storage,
            Arc::new(move || now.get()),
            Arc::new(|_| 0),
            Arc::new(|task| task()),
        );
        (stats, clock)
    }

    fn provider(id: &str, host: &str, user: &str, password: &str) -> UsenetProvider {
        serde_json::from_value(serde_json::json!({
            "id": id, "name": id, "host": host, "port": 563, "tls": true,
            "username": user, "password": password, "connections": 10,
        }))
        .unwrap()
    }

    #[test]
    fn provider_accounts_leave_out_the_password() {
        assert_eq!(
            provider_account(Some("nntps://User%20A:secret@News.Example.test:563")).as_deref(),
            Some("news.example.test:563\nUser A")
        );
        assert_eq!(
            provider_account(Some("nntp://news.example.test")).as_deref(),
            Some("news.example.test:119\n")
        );
        assert_eq!(
            provider_account(Some("nntps://u:p@[::1]:0/x")).as_deref(),
            Some("[::1]:563\nu")
        );
        assert_eq!(provider_account(Some("u%zz:p@host")), None);
        assert_eq!(
            provider_account(Some("nntp://u%zz:p@host")).as_deref(),
            Some("host:119\nu%zz")
        );
        assert_eq!(provider_account(Some("1nntp://host")), None);
        assert_eq!(provider_account(Some("nntp://")), None);
        assert_eq!(provider_account(None), None);
    }

    #[test]
    fn searches_and_requests_count_per_day_and_in_total() {
        let storage = Arc::new(MemoryStorage::default());
        let (stats, clock) = stats(storage.clone());
        stats.indexer_search("a", ContentKind::Movie, SearchOutcome::Answered, 12);
        stats.indexer_search("a", ContentKind::Show, SearchOutcome::Answered, 0);
        stats.indexer_request("a", Some(ContentKind::Movie), RequestOutcome::Answered, 200);
        stats.indexer_request("a", None, RequestOutcome::Limited, 0);
        clock.set(DAY0 + 10 * DAY_MS);
        stats.indexer_search("a", ContentKind::Show, SearchOutcome::Failed, 0);

        let all = stats
            .indexer("a", StatsPeriod::AllTime, StatsContent::All)
            .unwrap();
        assert_eq!(
            (
                all.searches,
                all.empty_searches,
                all.failed_searches,
                all.releases
            ),
            (3, 1, 1, 12)
        );
        assert_eq!(
            (all.requests, all.answered, all.limited_requests, all.response_ms),
            (2, 1, 1, 200)
        );
        let week = stats
            .indexer("a", StatsPeriod::Last7Days, StatsContent::All)
            .unwrap();
        assert_eq!(week.searches, 1);
        let month_movies = stats
            .indexer("a", StatsPeriod::Last30Days, StatsContent::Movies)
            .unwrap();
        assert_eq!(month_movies.searches, 1);
        assert_eq!(
            stats.indexer("a", StatsPeriod::Last7Days, StatsContent::Movies),
            None
        );
        assert_eq!(
            stats
                .indexer_today("a", StatsContent::Shows)
                .unwrap()
                .failed_searches,
            1
        );
        assert_eq!(stats.indexer_since("a"), Some(DAY0));
        assert_eq!(stats.indexer("b", StatsPeriod::AllTime, StatsContent::All), None);
    }

    #[test]
    fn saves_are_held_back_until_the_interval_or_a_flush() {
        let storage = Arc::new(MemoryStorage::default());
        let (stats, clock) = stats(storage.clone());
        stats.indexer_search("a", ContentKind::Movie, SearchOutcome::Answered, 1);
        assert!(storage.load().unwrap().contains("\"a\""));
        clock.set(DAY0 + 1000);
        stats.indexer_search("b", ContentKind::Movie, SearchOutcome::Answered, 1);
        assert!(!storage.load().unwrap().contains("\"b\""));
        stats.flush();
        assert!(storage.load().unwrap().contains("\"b\""));

        // A new instance reads what was saved, with days keyed by local epoch day.
        let (again, _) = super::tests::stats(storage.clone());
        assert_eq!(
            again
                .indexer("b", StatsPeriod::AllTime, StatsContent::All)
                .unwrap()
                .searches,
            1
        );
        assert!(storage.load().unwrap().contains("\"20000\""));
    }

    #[test]
    fn downloads_and_outcomes_count_for_the_indexer_that_listed_the_release() {
        let storage = Arc::new(MemoryStorage::default());
        let (stats, clock) = stats(storage);
        let url = "http://indexer.test/getnzb/1".to_owned();
        stats.grabbed(Some(&url));
        assert_eq!(stats.indexer("a", StatsPeriod::AllTime, StatsContent::All), None);
        stats.remember(std::slice::from_ref(&url), "a", Some(ContentKind::Show));
        stats.grabbed(Some(&url));
        stats.played(Some(&url));
        stats.played(Some(&url));
        // Listed again, the release keeps when its outcome last counted.
        stats.remember(std::slice::from_ref(&url), "a", Some(ContentKind::Show));
        stats.unavailable(Some(&url));
        clock.set(DAY0 + OUTCOME_INTERVAL_MS);
        stats.unavailable(Some(&url));
        let shows = stats
            .indexer("a", StatsPeriod::AllTime, StatsContent::Shows)
            .unwrap();
        assert_eq!((shows.grabs, shows.played, shows.unavailable), (1, 1, 1));
    }

    #[test]
    fn provider_sessions_count_for_configured_providers_by_url_or_account() {
        let storage = Arc::new(MemoryStorage::default());
        let (stats, _) = stats(storage);
        let configured = provider("p1", "news.example.test", "user", "secret");
        stats.know_providers(std::slice::from_ref(&configured));
        let servers = vec![
            configured.server_url(),
            "nntps://user:other@news.example.test:563".to_owned(),
            "nntps://someone@elsewhere.test:563".to_owned(),
        ];
        let body = r#"{"providers": [
            {"server": 0, "articles": 10, "bytes": 1000, "missing": 2, "ttfbMs": 120.4},
            {"server": 1, "articles": 5, "bytes": 500, "errors": 1, "ttfbMs": 300},
            {"server": 2, "articles": 7},
            {"server": 9, "articles": 7}
        ]}"#;
        stats.provider_session(&servers, Some(ContentKind::Movie), body, false, None);
        let counts = stats
            .provider("p1", StatsPeriod::AllTime, StatsContent::All)
            .unwrap();
        assert_eq!(
            counts,
            ProviderCounts {
                sessions: 1,
                failed_opens: 0,
                articles: 15,
                bytes: 1500,
                missing: 2,
                errors: 1,
                ttfb_ms: 120,
                ttfb_sessions: 1,
            }
        );

        // A refused open counts as a failed one only for a provider failure it took part in.
        stats.provider_session(
            &servers,
            None,
            r#"{"providers": [{"server": 0, "articles": 1, "missing": 3}]}"#,
            true,
            Some("missing-article"),
        );
        stats.provider_session(
            &servers,
            None,
            r#"{"providers": [{"server": 0, "articles": 0}]}"#,
            true,
            Some("missing-article"),
        );
        stats.provider_session(
            &servers,
            None,
            r#"{"providers": [{"server": 0, "articles": 2, "missing": 1}]}"#,
            true,
            Some("password-protected"),
        );
        let counts = stats
            .provider("p1", StatsPeriod::AllTime, StatsContent::All)
            .unwrap();
        assert_eq!((counts.sessions, counts.failed_opens), (3, 1));
        stats.provider_session(&servers, None, "", false, None);
        stats.provider_session(&servers, None, "not json", false, None);
        assert_eq!(
            stats
                .provider("p1", StatsPeriod::AllTime, StatsContent::All)
                .unwrap()
                .sessions,
            3
        );
    }

    #[test]
    fn filters_persist_and_a_reset_keeps_them() {
        let storage = Arc::new(MemoryStorage::default());
        let (stats, _) = stats(storage.clone());
        assert_eq!(stats.period(), StatsPeriod::Last30Days);
        stats.set_period(StatsPeriod::AllTime);
        stats.set_content(StatsContent::Shows);
        stats.indexer_search("a", ContentKind::Show, SearchOutcome::Answered, 1);
        let before = stats.revision();
        stats.reset();
        assert!(stats.revision() > before);
        assert_eq!(storage.load(), None);
        assert_eq!(stats.indexer("a", StatsPeriod::AllTime, StatsContent::All), None);
        let (again, _) = super::tests::stats(storage.clone());
        assert_eq!(
            (again.period(), again.content()),
            (StatsPeriod::AllTime, StatsContent::Shows)
        );

        // An account reset clears the storage from outside: the loaded copy goes.
        again.indexer_search("a", ContentKind::Show, SearchOutcome::Answered, 1);
        storage.clear();
        storage.preferences.lock().unwrap().clear();
        storage.generation.fetch_add(1, Ordering::AcqRel);
        assert_eq!(again.indexer("a", StatsPeriod::AllTime, StatsContent::All), None);
        assert_eq!(again.period(), StatsPeriod::Last30Days);
    }

    #[test]
    fn deleted_sources_and_old_days_are_pruned_on_save() {
        let storage = Arc::new(MemoryStorage::default());
        let (stats, clock) = stats(storage.clone());
        for index in 0..(MAX_SOURCES + 3) {
            clock.set(DAY0 + index as i64 * SAVE_INTERVAL_MS);
            stats.indexer_search(
                &format!("s{index}"),
                ContentKind::Movie,
                SearchOutcome::Answered,
                1,
            );
        }
        let stored: StoredUsenetStats = serde_json::from_str(&storage.load().unwrap()).unwrap();
        assert_eq!(stored.indexers.len(), MAX_SOURCES);
        assert!(!stored.indexers.contains_key("s0"));
        clock.set(DAY0 + 40 * DAY_MS);
        stats.indexer_search("s5", ContentKind::Movie, SearchOutcome::Answered, 1);
        let stored: StoredUsenetStats = serde_json::from_str(&storage.load().unwrap()).unwrap();
        assert_eq!(stored.indexers["s5"].days.len(), 1);
        assert_eq!(stored.indexers["s5"].total.movie.unwrap().searches, 2);
        clock.set(DAY0 + 40 * DAY_MS + RETENTION_MS + 1);
        stats.indexer_search("s6", ContentKind::Movie, SearchOutcome::Answered, 1);
        let stored: StoredUsenetStats = serde_json::from_str(&storage.load().unwrap()).unwrap();
        assert_eq!(stored.indexers.keys().collect::<Vec<_>>(), ["s6"]);
    }
}
