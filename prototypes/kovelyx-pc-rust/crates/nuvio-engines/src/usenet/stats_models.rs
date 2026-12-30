//! `UsenetStatsModels.kt`: what the statistics count, and the events that feed them.

use serde::{Deserialize, Serialize};

use super::model::UsenetProvider;

/// The days the statistics page counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum StatsPeriod {
    #[serde(rename = "LAST_7_DAYS")]
    Last7Days,
    #[default]
    #[serde(rename = "LAST_30_DAYS")]
    Last30Days,
    AllTime,
}

/// The searches and playback the statistics page counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum StatsContent {
    #[default]
    All,
    Movies,
    Shows,
}

/// What an event was for; `None` where it belongs to neither, such as a capabilities request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ContentKind {
    Movie,
    Show,
}

/// `contentKindOf`: the same rule as a built-in search — every type but a movie is a series.
pub fn content_kind_of(content_type: Option<&str>) -> Option<ContentKind> {
    let content_type = content_type.filter(|value| !value.trim().is_empty())?;
    Some(if content_type.eq_ignore_ascii_case("movie") {
        ContentKind::Movie
    } else {
        ContentKind::Show
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum RequestOutcome {
    Answered,
    Failed,
    Limited,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum SearchOutcome {
    Answered,
    Failed,
    Paused,
}

/// `IndexerCounts`: searches, requests, NZB downloads, and how its releases played.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct IndexerCounts {
    pub searches: i32,
    pub empty_searches: i32,
    pub failed_searches: i32,
    pub paused_searches: i32,
    pub releases: i64,
    pub requests: i32,
    pub failed_requests: i32,
    pub limited_requests: i32,
    pub answered: i32,
    pub response_ms: i64,
    pub grabs: i32,
    pub played: i32,
    pub unavailable: i32,
}

impl std::ops::Add for IndexerCounts {
    type Output = Self;

    fn add(self, other: Self) -> Self {
        Self {
            searches: self.searches + other.searches,
            empty_searches: self.empty_searches + other.empty_searches,
            failed_searches: self.failed_searches + other.failed_searches,
            paused_searches: self.paused_searches + other.paused_searches,
            releases: self.releases + other.releases,
            requests: self.requests + other.requests,
            failed_requests: self.failed_requests + other.failed_requests,
            limited_requests: self.limited_requests + other.limited_requests,
            answered: self.answered + other.answered,
            response_ms: self.response_ms + other.response_ms,
            grabs: self.grabs + other.grabs,
            played: self.played + other.played,
            unavailable: self.unavailable + other.unavailable,
        }
    }
}

/// `ProviderCounts`: what a provider did for the engine's sessions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ProviderCounts {
    pub sessions: i32,
    pub failed_opens: i32,
    pub articles: i64,
    pub bytes: i64,
    pub missing: i64,
    pub errors: i64,
    pub ttfb_ms: i64,
    pub ttfb_sessions: i32,
}

impl std::ops::Add for ProviderCounts {
    type Output = Self;

    fn add(self, other: Self) -> Self {
        Self {
            sessions: self.sessions + other.sessions,
            failed_opens: self.failed_opens + other.failed_opens,
            articles: self.articles + other.articles,
            bytes: self.bytes + other.bytes,
            missing: self.missing + other.missing,
            errors: self.errors + other.errors,
            ttfb_ms: self.ttfb_ms + other.ttfb_ms,
            ttfb_sessions: self.ttfb_sessions + other.ttfb_sessions,
        }
    }
}

/// The events a search, a request and the engine's sessions count (`UsenetSourceStats`'s
/// recording side). Every method does nothing by default.
pub trait UsenetStatsRecorder: Send + Sync {
    /// Every request sent to an indexer, for `kind` when it searched for one.
    fn indexer_request(
        &self,
        _indexer: &str,
        _kind: Option<ContentKind>,
        _outcome: RequestOutcome,
        _elapsed_ms: i64,
    ) {
    }
    /// One search of an indexer and the releases it found.
    fn indexer_search(&self, _indexer: &str, _kind: ContentKind, _outcome: SearchOutcome, _releases: i32) {}
    /// The releases an indexer listed, so their download and playback count for it.
    fn remember(&self, _nzb_urls: &[String], _indexer: &str, _kind: Option<ContentKind>) {}
    /// An NZB the engine fetched for an open that succeeded.
    fn grabbed(&self, _nzb_url: Option<&str>) {}
    /// A release that showed its first frame.
    fn played(&self, _nzb_url: Option<&str>) {}
    /// A release that failed for good.
    fn unavailable(&self, _nzb_url: Option<&str>) {}
    /// What each provider did for a closed (or refused) session, as the engine reported it.
    fn provider_session(
        &self,
        _servers: &[String],
        _kind: Option<ContentKind>,
        _body: &str,
        _refused: bool,
        _failure: Option<&str>,
    ) {
    }
    /// The providers' server URLs, so engine reports, which name servers by URL, count for them.
    fn know_providers(&self, _providers: &[UsenetProvider]) {}
}

/// Records nothing (unit tests that do not look).
pub struct NoStats;

impl UsenetStatsRecorder for NoStats {}

/// `IndexerStatsUi`: an indexer's counts in the chosen period, today's, and since when it is
/// counted; with what the page derives from them.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexerStatsUi {
    pub counts: Option<IndexerCounts>,
    pub today: Option<IndexerCounts>,
    pub since: Option<i64>,
    pub search_yield: Option<SearchYield>,
    pub average_response_ms: Option<i64>,
}

impl IndexerStatsUi {
    pub fn new(counts: Option<IndexerCounts>, today: Option<IndexerCounts>, since: Option<i64>) -> Self {
        Self {
            search_yield: counts.as_ref().and_then(IndexerCounts::search_yield),
            average_response_ms: counts.as_ref().and_then(IndexerCounts::average_response_ms),
            counts,
            today,
            since,
        }
    }
}

/// `ProviderStatsUi`, with what the page derives from its counts.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderStatsUi {
    pub counts: Option<ProviderCounts>,
    pub since: Option<i64>,
    pub completion: Option<f64>,
    pub average_first_byte_ms: Option<i64>,
}

impl ProviderStatsUi {
    pub fn new(counts: Option<ProviderCounts>, since: Option<i64>) -> Self {
        Self {
            completion: counts.as_ref().and_then(ProviderCounts::completion),
            average_first_byte_ms: counts.as_ref().and_then(ProviderCounts::average_first_byte_ms),
            counts,
            since,
        }
    }
}

/// `SearchYield`: how often an indexer's answered searches found something, and how much on
/// average when they did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchYield {
    pub percent: i32,
    pub average_releases: i32,
}

impl IndexerCounts {
    /// `searchYield`: `None` without an answered search; failed and paused searches say nothing
    /// about what it finds.
    pub fn search_yield(&self) -> Option<SearchYield> {
        let answered = self.searches - self.failed_searches - self.paused_searches;
        if answered <= 0 {
            return None;
        }
        let with_results = (answered - self.empty_searches).clamp(0, answered);
        Some(SearchYield {
            percent: (f64::from(with_results) * 100.0 / f64::from(answered)).round() as i32,
            average_releases: if with_results == 0 {
                0
            } else {
                (self.releases as f64 / f64::from(with_results)).round() as i32
            },
        })
    }

    /// `averageResponseMs`: `None` when no request was answered.
    pub fn average_response_ms(&self) -> Option<i64> {
        (self.answered > 0).then(|| (self.response_ms as f64 / f64::from(self.answered)).round() as i64)
    }
}

impl ProviderCounts {
    /// `completion`: the share of the articles asked of a provider that it had, to one decimal;
    /// `None` before it was asked for any. Errors are left out: they say nothing about what it holds.
    pub fn completion(&self) -> Option<f64> {
        let asked = self.articles + self.missing;
        if asked <= 0 {
            return None;
        }
        Some((self.articles as f64 * 1000.0 / asked as f64).round() / 10.0)
    }

    /// `averageFirstByteMs`: `None` when no session measured one.
    pub fn average_first_byte_ms(&self) -> Option<i64> {
        (self.ttfb_sessions > 0).then(|| (self.ttfb_ms as f64 / f64::from(self.ttfb_sessions)).round() as i64)
    }
}

/// `StatsBarSource`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatsBarSource {
    pub id: String,
    pub name: String,
    pub value: i64,
}

/// `StatsBar`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StatsBar {
    pub id: String,
    pub name: String,
    pub value: i64,
    pub fraction: f32,
}

/// `statsBars`: one bar per source, largest first, as a share of the largest. Empty when there is
/// nothing to compare: fewer than two sources, or no source with a count.
pub fn stats_bars(sources: Vec<StatsBarSource>) -> Vec<StatsBar> {
    let max = sources.iter().map(|source| source.value).max().unwrap_or(0);
    if sources.len() < 2 || max <= 0 {
        return Vec::new();
    }
    let mut sources = sources;
    sources.sort_by(|a, b| {
        b.value
            .cmp(&a.value)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    sources
        .into_iter()
        .map(|source| StatsBar {
            fraction: (source.value.max(0) as f64 / max as f64) as f32,
            id: source.id,
            name: source.name,
            value: source.value,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_yield_counts_only_answered_searches() {
        assert_eq!(IndexerCounts::default().search_yield(), None);
        let failed = IndexerCounts {
            searches: 2,
            failed_searches: 1,
            paused_searches: 1,
            ..Default::default()
        };
        assert_eq!(failed.search_yield(), None);
        let counts = IndexerCounts {
            searches: 5,
            failed_searches: 1,
            empty_searches: 1,
            releases: 50,
            ..Default::default()
        };
        assert_eq!(
            counts.search_yield(),
            Some(SearchYield {
                percent: 75,
                average_releases: 17
            })
        );
        let empty = IndexerCounts {
            searches: 1,
            empty_searches: 1,
            ..Default::default()
        };
        assert_eq!(
            empty.search_yield(),
            Some(SearchYield {
                percent: 0,
                average_releases: 0
            })
        );
    }

    #[test]
    fn averages_and_completion_round_as_upstream() {
        let indexer = IndexerCounts {
            answered: 3,
            response_ms: 1000,
            ..Default::default()
        };
        assert_eq!(indexer.average_response_ms(), Some(333));
        assert_eq!(IndexerCounts::default().average_response_ms(), None);
        let provider = ProviderCounts {
            articles: 2,
            missing: 1,
            ttfb_ms: 301,
            ttfb_sessions: 2,
            ..Default::default()
        };
        assert_eq!(provider.completion(), Some(66.7));
        assert_eq!(provider.average_first_byte_ms(), Some(151));
        assert_eq!(ProviderCounts::default().completion(), None);
        assert_eq!(ProviderCounts::default().average_first_byte_ms(), None);
    }

    #[test]
    fn bars_compare_two_or_more_sources_with_a_count() {
        let source = |id: &str, name: &str, value| StatsBarSource {
            id: id.into(),
            name: name.into(),
            value,
        };
        assert!(stats_bars(vec![source("a", "A", 3)]).is_empty());
        assert!(stats_bars(vec![source("a", "A", 0), source("b", "B", 0)]).is_empty());
        let bars = stats_bars(vec![
            source("a", "beta", 2),
            source("b", "Alpha", 2),
            source("c", "c", 4),
        ]);
        let order: Vec<_> = bars.iter().map(|bar| (bar.id.as_str(), bar.fraction)).collect();
        assert_eq!(order, [("c", 1.0), ("b", 0.5), ("a", 0.5)]);
    }
}
