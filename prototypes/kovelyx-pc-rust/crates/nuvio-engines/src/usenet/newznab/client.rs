//! `NewznabClient.kt`: the requests a built-in search sends to an indexer. API keys are in query
//! strings, so nothing here logs a URL and no error carries one.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use url::Url;

use super::dates;
use super::protocol::{
    self, NewznabCapabilities, NewznabError, NewznabPage, UsenetRelease, UsenetSearchRequest,
    set_query_parameter,
};
use super::state::{
    NewznabIndexerState, NewznabIndexerStates, NewznabStateStorage, UsenetIndexerProblem, UsenetIndexerStatus,
};
use crate::usenet::model::{USER_AGENT, UsenetIndexer, UsenetSourceConfiguration};
use crate::usenet::stats_models::{ContentKind, RequestOutcome, UsenetStatsRecorder};
use crate::usenet::text::sha256_hex;

const MAX_XML_BYTES: usize = 4 * 1024 * 1024;
const CAPS_TTL_MS: i64 = 7 * 24 * 3600 * 1000;
const THROTTLE_MS: i64 = 60_000;
const MAX_THROTTLE_MS: i64 = 15 * 60_000;
const QUOTA_MS: i64 = 30 * 60_000;
const EXHAUSTED_MS: i64 = 15 * 60_000;
const SEASON_TTL_MS: i64 = 2 * 3_600_000;
const MAX_SEASONS: usize = 50;
const LEFT_TTL_MS: i64 = 24 * 3_600_000;
const API_LEFT_HEADERS: [&str; 2] = ["X-RateLimit-Daily-Remaining", "x-api-remaining"];
const GRABS_LEFT_HEADERS: [&str; 2] = ["X-DNZBLimit-Daily-Remaining", "x-grab-remaining"];

/// `createUsenetHttpClient`: follows redirects, connects within 10 s and waits up to `socket` for
/// data and `request` for a whole request. No cookies, no cache, no logging of URLs.
///
/// Never uses a proxy, as upstream's Ktor CIO client (`UsenetPlatform.desktop.kt:284-292`), which
/// has no proxy unless one is configured: the engine's loopback control API, the HEAD probe and the
/// indexers are all reached directly. reqwest would otherwise honour the system and environment
/// proxy, loopback included, and send the bearer token and credentials to it (RUS-01).
pub fn usenet_http_client(socket: Duration, request: Duration) -> reqwest::Client {
    reqwest::Client::builder()
        .no_proxy()
        // An indexer's URL carries its API key (TST-38).
        .referer(false)
        .connect_timeout(Duration::from_secs(10))
        .read_timeout(socket)
        .timeout(request)
        .build()
        .unwrap_or_default()
}

struct IndexerResponse {
    code: u16,
    headers: reqwest::header::HeaderMap,
    body: String,
}

/// `NewznabClient`.
pub struct NewznabClient {
    http: reqwest::Client,
    states: NewznabIndexerStates,
    /// Least recently used first; memory only, as release URLs carry the API key.
    seasons: Mutex<Vec<(String, i64, Vec<UsenetRelease>)>>,
    stats: Arc<dyn UsenetStatsRecorder>,
    /// The User-Agent of the next request; settings can change it at any time.
    agent: Arc<dyn Fn() -> String + Send + Sync>,
    now: Arc<dyn Fn() -> i64 + Send + Sync>,
}

impl NewznabClient {
    pub fn new(
        storage: Arc<dyn NewznabStateStorage>,
        stats: Arc<dyn UsenetStatsRecorder>,
        agent: Arc<dyn Fn() -> String + Send + Sync>,
        now: Arc<dyn Fn() -> i64 + Send + Sync>,
    ) -> Self {
        Self {
            http: usenet_http_client(Duration::from_secs(20), Duration::from_secs(25)),
            states: NewznabIndexerStates::new(storage, now.clone()),
            seasons: Mutex::new(Vec::new()),
            stats,
            agent,
            now,
        }
    }

    fn now(&self) -> i64 {
        (self.now)()
    }

    /// `capabilities`: caps cost an API hit on most indexers and rarely change; `live` skips the
    /// cache and any cooldown.
    pub async fn capabilities(
        &self,
        indexer: &UsenetIndexer,
        live: bool,
    ) -> Result<NewznabCapabilities, NewznabError> {
        let cached = self
            .states
            .get(indexer)
            .and_then(|state| state.caps.clone().map(|caps| (caps, state.caps_fetched_at)));
        if !live
            && let Some((caps, fetched)) = &cached
            && self.now() - fetched < CAPS_TTL_MS
        {
            return Ok(caps.clone());
        }
        let url = protocol::api_url(indexer, "caps")?;
        let caps = match self
            .request(indexer, url, live, None, protocol::capabilities)
            .await
        {
            Ok(caps) => caps,
            // An expired copy still describes the indexer better than failing the search.
            Err(error) => {
                return match cached {
                    Some((caps, _)) if !live => Ok(caps),
                    _ => Err(error),
                };
            }
        };
        let now = self.now();
        self.states.update(indexer, |state| NewznabIndexerState {
            caps: Some(caps.clone()),
            caps_fetched_at: now,
            ..state
        });
        Ok(caps)
    }

    /// `search`: reads up to `results` items of each search, or every page when zero. An episode
    /// is always searched on its own; the season search adds the season packs and the episode's
    /// releases an indexer filed without the episode, alongside it.
    pub async fn search(
        &self,
        indexer: &UsenetIndexer,
        request: &UsenetSearchRequest,
        caps: &NewznabCapabilities,
        results: i32,
    ) -> Result<Vec<UsenetRelease>, NewznabError> {
        let season = async {
            self.season_releases(indexer, request, caps, results)
                .await
                .map(|releases| {
                    releases
                        .unwrap_or_default()
                        .into_iter()
                        .filter(|release| protocol::matches(release, request, true, true))
                        .collect::<Vec<_>>()
                })
        };
        let url = protocol::search_url(indexer, request, caps, 0, false)?;
        let Some(url) = url else {
            return season.await;
        };
        let id_search = protocol::is_id_search(&url);
        let episode = async {
            self.pages(indexer, url, request, caps, results, false)
                .await
                .map(|releases| {
                    releases
                        .into_iter()
                        .filter(|release| protocol::matches(release, request, id_search, false))
                        .collect::<Vec<_>>()
                })
        };
        let (season, episode) = tokio::join!(season, episode);
        let episode = match episode {
            Ok(episode) => episode,
            // When the season answered, a failed or paused episode search still shows its releases.
            Err(error) => {
                return match season {
                    Ok(found) if !found.is_empty() => Ok(found),
                    _ => Err(error),
                };
            }
        };
        // A failed season search leaves only the packs out.
        let mut seen = std::collections::HashSet::new();
        Ok(episode
            .into_iter()
            .chain(season.unwrap_or_default())
            .filter(|release| seen.insert(release.nzb_url.clone()))
            .collect())
    }

    /// `verify`: checks the endpoint and the API key with live requests. Caps alone prove nothing
    /// about the key; a one-result search uses it.
    pub async fn verify(&self, indexer: &UsenetIndexer) -> Result<(), NewznabError> {
        self.capabilities(indexer, true).await?;
        let mut latest = protocol::api_url(indexer, "search")?;
        set_query_parameter(&mut latest, "limit", "1");
        // A search refused for its parameters still means the key was accepted; a page that is no
        // Newznab answer (a login page served with the public caps) does not.
        self.request(indexer, latest, true, None, protocol::require_search_answer)
            .await
    }

    /// `seasonReleases`: a season search's packs, kept for `SEASON_TTL_MS` across episodes.
    async fn season_releases(
        &self,
        indexer: &UsenetIndexer,
        request: &UsenetSearchRequest,
        caps: &NewznabCapabilities,
        results: i32,
    ) -> Result<Option<Vec<UsenetRelease>>, NewznabError> {
        let Some(url) = protocol::search_url(indexer, request, caps, 0, true)? else {
            return Ok(None);
        };
        // A season read for fewer results than asked for is read again.
        let key = format!("{url}#{results}");
        let now = self.now();
        {
            let mut seasons = self.seasons.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(index) = seasons.iter().position(|(known, _, _)| *known == key) {
                let entry = seasons.remove(index);
                let fresh = now - entry.1 < SEASON_TTL_MS;
                let releases = entry.2.clone();
                seasons.push(entry);
                if fresh {
                    // Reused releases take the asking indexer's id and name.
                    return Ok(Some(
                        releases
                            .iter()
                            .map(|release| release.with_indexer(&indexer.id, &indexer.name))
                            .collect(),
                    ));
                }
            }
        }
        let releases = match self.pages(indexer, url, request, caps, results, true).await {
            Ok(releases) => releases,
            // Some indexers reject season-only searches; remember it so each episode does not retry.
            Err(error) if error.is_search_rejection() => Vec::new(),
            Err(error) => return Err(error),
        };
        let mut seasons = self.seasons.lock().unwrap_or_else(PoisonError::into_inner);
        seasons.retain(|(known, _, _)| *known != key);
        seasons.push((key, self.now(), releases.clone()));
        if seasons.len() > MAX_SEASONS {
            seasons.remove(0);
        }
        Ok(Some(releases))
    }

    /// `pages`: bounds fetching to `results` items, or reads every page when zero; never downloads
    /// NZBs. The reported total says whether to ask for the next page; without one, a full page does.
    async fn pages(
        &self,
        indexer: &UsenetIndexer,
        url: Url,
        request: &UsenetSearchRequest,
        caps: &NewznabCapabilities,
        results: i32,
        whole_season: bool,
    ) -> Result<Vec<UsenetRelease>, NewznabError> {
        if results < 0 {
            return Err(NewznabError::Other("Invalid fetch limit".into()));
        }
        let limit = caps.limit.clamp(1, 100);
        let kind = if request.series {
            ContentKind::Show
        } else {
            ContentKind::Movie
        };
        let mut releases = Vec::new();
        let mut seen_urls = std::collections::HashSet::new();
        let mut seen_pages = std::collections::HashSet::new();
        let mut offset: i32 = 0;
        while results == 0 || offset < results {
            let page_size = if results == 0 {
                limit
            } else {
                limit.min(results - offset)
            };
            let mut next = if offset == 0 {
                url.clone()
            } else {
                match protocol::search_url(indexer, request, caps, offset, whole_season)? {
                    Some(next) => next,
                    None => break,
                }
            };
            set_query_parameter(&mut next, "limit", &page_size.to_string());
            let answer = self
                .request(indexer, next, false, Some(kind), |xml| {
                    protocol::releases(xml, indexer).map(|page| (page, sha256_hex(xml)))
                })
                .await;
            let (page, fingerprint): (NewznabPage, String) = match answer {
                Ok(answer) => answer,
                // A failed first page is still an error; later failures keep the pages already read.
                Err(error) if offset == 0 => return Err(error),
                Err(_) => break,
            };
            if page.items == 0 || !seen_pages.insert(fingerprint) {
                break;
            }
            let fresh: Vec<UsenetRelease> = page
                .releases
                .iter()
                .filter(|release| seen_urls.insert(release.nzb_url.clone()))
                .cloned()
                .collect();
            // Some indexers ignore offsets or cycle through the same pages with changing metadata.
            if !page.releases.is_empty() && fresh.is_empty() {
                break;
            }
            if results == 0 {
                releases.extend(fresh);
            } else {
                releases.extend(fresh.into_iter().take(page_size.max(0) as usize));
            }
            if offset > i32::MAX - page_size {
                break;
            }
            offset += page_size;
            let done = match page.total {
                Some(total) => offset >= total,
                None => (page.items as i64) < i64::from(page_size),
            };
            if done {
                break;
            }
        }
        Ok(releases)
    }

    /// `request`: skips indexers in a cooldown without a request, and opens one when an indexer
    /// throttles or reports a spent quota. Every request sent counts in the indexer's statistics.
    async fn request<T>(
        &self,
        indexer: &UsenetIndexer,
        url: Url,
        ignore_cooldown: bool,
        kind: Option<ContentKind>,
        parse: impl FnOnce(&str) -> Result<T, NewznabError>,
    ) -> Result<T, NewznabError> {
        let blocked_until = self.states.get(indexer).map_or(0, |state| state.blocked_until);
        if !ignore_cooldown && blocked_until > self.now() {
            return Err(NewznabError::Cooldown(blocked_until));
        }
        let count = |outcome: RequestOutcome, elapsed: i64| {
            self.stats.indexer_request(&indexer.id, kind, outcome, elapsed)
        };
        let started = Instant::now();
        let response = match self.get(url).await {
            Ok(response) => response,
            Err(error) => {
                count(RequestOutcome::Failed, 0);
                let problem = if error == NewznabError::Unreachable {
                    UsenetIndexerProblem::Unreachable
                } else {
                    UsenetIndexerProblem::Response
                };
                self.note(indexer, Some(problem));
                return Err(error);
            }
        };
        let elapsed = started.elapsed().as_millis() as i64;
        let retry_after = self.retry_after_ms(header(&response.headers, "Retry-After"));
        if response.code == 429 {
            count(RequestOutcome::Limited, 0);
            return Err(self.cooldown(
                indexer,
                retry_after.map_or(THROTTLE_MS, |after| after.min(MAX_THROTTLE_MS)),
            ));
        }
        let parsed = if !(200..=299).contains(&response.code) {
            Err(
                protocol::known_error(&response.body).unwrap_or(match response.code {
                    401 | 403 => NewznabError::Auth,
                    code => NewznabError::Http(code),
                }),
            )
        } else {
            parse(&response.body)
        };
        match parsed {
            Ok(value) => {
                let api_hits_left = left(&response.headers, &API_LEFT_HEADERS);
                let grabs_left = left(&response.headers, &GRABS_LEFT_HEADERS);
                // Indexers announce a spent daily quota before they start refusing requests.
                if api_hits_left == Some(0) || grabs_left == Some(0) {
                    self.cooldown(indexer, EXHAUSTED_MS);
                }
                if api_hits_left.is_some() || grabs_left.is_some() {
                    let now = self.now();
                    self.states.update(indexer, |state| NewznabIndexerState {
                        problem: None,
                        api_hits_left,
                        grabs_left,
                        left_at: now,
                        ..state
                    });
                } else {
                    self.note(indexer, None);
                }
                count(RequestOutcome::Answered, elapsed);
                Ok(value)
            }
            Err(NewznabError::Quota) => {
                count(RequestOutcome::Limited, 0);
                Err(self.cooldown(indexer, retry_after.unwrap_or(QUOTA_MS)))
            }
            Err(NewznabError::Auth) => {
                count(RequestOutcome::Failed, 0);
                self.note(indexer, Some(UsenetIndexerProblem::Auth));
                Err(NewznabError::Auth)
            }
            Err(error) => {
                count(RequestOutcome::Failed, 0);
                self.note(indexer, Some(UsenetIndexerProblem::Response));
                Err(error)
            }
        }
    }

    /// Most requests succeed: only a changed outcome is written.
    fn note(&self, indexer: &UsenetIndexer, problem: Option<UsenetIndexerProblem>) {
        if self.states.get(indexer).and_then(|state| state.problem) != problem {
            self.states
                .update(indexer, |state| NewznabIndexerState { problem, ..state });
        }
    }

    /// `statusChanges`: increments whenever an indexer status may have changed.
    pub fn status_revision(&self) -> u64 {
        self.states.revision()
    }

    /// `status`.
    pub fn status(&self, indexer: &UsenetIndexer) -> UsenetIndexerStatus {
        let Some(state) = self.states.get(indexer) else {
            return UsenetIndexerStatus::default();
        };
        // The counts are daily: one from before the indexer's last reset would mislead.
        let fresh = self.now() - state.left_at < LEFT_TTL_MS;
        UsenetIndexerStatus {
            paused_until: state.blocked_until,
            problem: state.problem,
            api_hits_left: state.api_hits_left.filter(|_| fresh),
            grabs_left: state.grabs_left.filter(|_| fresh),
            left_at: if fresh { state.left_at } else { 0 },
        }
    }

    /// Extends, never shortens, the cooldown: concurrent refusals must not undercut each other.
    fn cooldown(&self, indexer: &UsenetIndexer, duration_ms: i64) -> NewznabError {
        let until = self.now() + duration_ms;
        self.states.update(indexer, |state| NewznabIndexerState {
            blocked_until: state.blocked_until.max(until),
            ..state
        });
        NewznabError::Cooldown(
            self.states
                .get(indexer)
                .map_or(until, |state| state.blocked_until),
        )
    }

    fn retry_after_ms(&self, value: Option<String>) -> Option<i64> {
        let text = value?.trim().to_owned();
        if text.is_empty() {
            return None;
        }
        if let Ok(seconds) = text.parse::<i64>() {
            return (seconds > 0).then(|| seconds * 1000);
        }
        dates::rfc1123(&text)
            .map(|at| at - self.now())
            .filter(|after| *after > 0)
    }

    /// Errors never carry the URL, which holds the API key.
    async fn get(&self, url: Url) -> Result<IndexerResponse, NewznabError> {
        let response = self
            .http
            .get(url)
            .header(USER_AGENT, (self.agent)())
            .header("Cache-Control", "no-store")
            .send()
            .await
            .map_err(|error| {
                if error.is_timeout() || error.is_connect() || error.is_request() || error.is_redirect() {
                    NewznabError::Unreachable
                } else {
                    NewznabError::Other("Indexer request failed".into())
                }
            })?;
        let code = response.status().as_u16();
        let headers = response.headers().clone();
        if response.content_length().unwrap_or(0) > MAX_XML_BYTES as u64 {
            return Err(NewznabError::Other("Indexer response is too large".into()));
        }
        let mut response = response;
        let mut bytes: Vec<u8> = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| NewznabError::Unreachable)? {
            bytes.extend_from_slice(&chunk);
            if bytes.len() > MAX_XML_BYTES {
                return Err(NewznabError::Other("Indexer response is too large".into()));
            }
        }
        Ok(IndexerResponse {
            code,
            headers,
            body: String::from_utf8_lossy(&bytes).into_owned(),
        })
    }
}

fn header(headers: &reqwest::header::HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned)
}

fn left(headers: &reqwest::header::HeaderMap, names: &[&str]) -> Option<i32> {
    names
        .iter()
        .find_map(|name| header(headers, name).and_then(|value| value.trim().parse::<i32>().ok()))
        .map(|value| value.max(0))
}

/// `UsenetSourceConfiguration.DEFAULT_INDEXER_RESULTS`, as `search`'s default.
pub const DEFAULT_RESULTS: i32 = UsenetSourceConfiguration::DEFAULT_INDEXER_RESULTS;
