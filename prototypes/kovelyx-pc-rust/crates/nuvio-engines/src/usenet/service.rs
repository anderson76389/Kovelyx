//! `BuiltInUsenetService.kt`: the built-in search across the enabled indexers, its results as
//! streams, and how listed releases are labelled by their outcomes.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use futures::FutureExt;
use futures::future::{BoxFuture, Shared};
use futures::stream::{FuturesUnordered, StreamExt};
use nuvio_core::badges::StreamBadge;
use nuvio_core::meta::{MetaDetails, parse_runtime_minutes};
use nuvio_core::streams::{StreamBehaviorHints, StreamItem};
use tokio::task::JoinHandle;

use crate::debrid::DebridSettings;
use crate::debrid::presentation::render_templates;

use super::kept_links;
use super::labels::UsenetReleaseLabels;
use super::metadata::{UsenetCatalogSource, UsenetMetadataSource, UsenetTitledSeries};
use super::model::{UsenetIndexer, UsenetSourceConfiguration};
use super::newznab::client::NewznabClient;
use super::newznab::dates;
use super::newznab::protocol::{
    self, NewznabCapabilities, NewznabError, UsenetEpisodeFacts, UsenetNamesake, UsenetRelease,
    UsenetSearchRequest,
};
use super::ranking::profile::StreamRankingProfile;
use super::result_values::{UsenetResultFacts, usenet_result_values};
use super::stats_models::{ContentKind, SearchOutcome, UsenetStatsRecorder};
use super::streams::{
    BUILT_IN_USENET_TYPES, USENET_BADGE_AVAILABLE, USENET_BADGE_SEASON_PACK, USENET_BADGE_STYLE_LABEL,
    USENET_BADGE_UNAVAILABLE, USENET_SIBLING_BADGE, episode_numbers,
};
use super::text::{fill_template, format_decimal};
use super::unplayable::{ReleaseOutcome, SiblingOutcome, UnplayableReleases};
use super::video_ids::{
    ImdbEquivalent, absolute_anime_episode_number, anime_meta_id, content_imdb_equivalent, imdb_equivalent,
    is_imdb_id,
};

/// How long a search may use for a season's episode count; the list never waits for it.
const SEASON_LOOKUP_TIMEOUT: Duration = Duration::from_millis(3_000);
/// How long a search of an anime catalog's id waits for its meta when it is no longer held.
const META_LOOKUP_TIMEOUT: Duration = Duration::from_millis(5_000);
/// How long a search of an anime catalog's id waits for Simkl's mapping.
const SIMKL_LOOKUP_TIMEOUT: Duration = Duration::from_millis(5_000);
/// How long a movie's ID results wait for its metadata, and how long a series' list may change once
/// its metadata comes.
const ID_CHECK_WAIT: Duration = Duration::from_millis(3_000);
/// How many of a series' namesakes, the best known first, have their episode looked up.
const MAX_NAMESAKE_EPISODES: usize = 3;
/// How long a series' metadata waits for its namesakes' episodes.
const NAMESAKE_EPISODE_WAIT: Duration = Duration::from_millis(1_500);
/// How long a search waits for every indexer before it shows what came.
pub const COMPLETE_RESULTS_WAIT: Duration = Duration::from_millis(5_000);
const BLURAY_COLOR: &str = "#0B5ED7";
/// Above a UHD disc's peak: such a bitrate comes from a runtime that is not this release's.
const MAX_LISTED_MBPS: f64 = 150.0;
const BINGE_PREFIX: &str = "Built-in Usenet";
const SIBLING_FAILED_COLOR: &str = "#FD7E14";
const SIBLING_PLAYED_COLOR: &str = "#0AA2C0";

/// `UsenetLabels`: the wording of results and failures, as format patterns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsenetLabels {
    pub indexer_paused: String,
    pub indexer_failed: String,
    pub size_season_share: String,
    pub size_pack_share: String,
    pub size_season: String,
    pub size_pack: String,
}

impl Default for UsenetLabels {
    fn default() -> Self {
        Self {
            indexer_paused: "%1$s: indexer limit reached, paused until %2$s.".into(),
            indexer_failed: "%1$s: indexer search failed. Check the API URL, key and limits.".into(),
            size_season_share: "%1$s whole season (~%2$s per episode)".into(),
            size_pack_share: "%1$s whole pack (~%2$s per episode)".into(),
            size_season: "%1$s (whole season)".into(),
            size_pack: "%1$s (whole pack)".into(),
        }
    }
}

/// The built-in group as a search delivers it (`AddonStreamGroup`).
#[derive(Debug, Clone, PartialEq)]
pub struct UsenetGroup {
    pub addon_name: String,
    pub addon_id: String,
    pub streams: Vec<StreamItem>,
    pub is_loading: bool,
    pub error: Option<String>,
}

/// `UsenetSearchUpdate`: the group as it stands now, or an indexer's failure.
#[derive(Debug, Clone, PartialEq)]
pub struct UsenetSearchUpdate {
    pub group: Option<UsenetGroup>,
    pub failure: Option<String>,
}

/// What one search looks up.
#[derive(Debug, Clone)]
pub struct UsenetSearchParams {
    pub content_type: String,
    pub video_id: String,
    pub season: Option<i32>,
    pub episode: Option<i32>,
    pub group_name: String,
    pub group_id: String,
    /// The title's own id, its meta's, when known.
    pub content_id: Option<String>,
}

/// How a listed release, and its upload's other episodes, last went.
#[derive(Debug, Clone, Copy)]
struct ListedOutcome {
    failed: bool,
    played: bool,
    sibling: Option<SiblingOutcome>,
}

type SharedLookup<T> = Shared<BoxFuture<'static, Option<T>>>;

/// One indexer's answer to a search.
type IndexerAnswer<'a> = BoxFuture<'a, (UsenetIndexer, Result<Vec<UsenetRelease>, NewznabError>)>;

fn shared<T: Clone + Send + Sync + 'static>(handle: JoinHandle<Option<T>>) -> SharedLookup<T> {
    async move { handle.await.ok().flatten() }.boxed().shared()
}

/// `BuiltInUsenetService`.
pub struct BuiltInUsenetService {
    pub client: Arc<NewznabClient>,
    pub metadata: Arc<dyn UsenetMetadataSource>,
    pub unplayable: Option<Arc<UnplayableReleases>>,
    pub labels: Arc<dyn Fn() -> UsenetLabels + Send + Sync>,
    pub stats: Arc<dyn UsenetStatsRecorder>,
    pub catalog: Option<Arc<dyn UsenetCatalogSource>>,
    /// Whether results show the size badge.
    pub size_badges: Arc<dyn Fn() -> bool + Send + Sync>,
    /// The stream formatter's templates, which debrid results use; read when
    /// [`UsenetSourceConfiguration::use_stream_formatter`] is on. Without them results keep their
    /// usual text.
    pub stream_templates: Arc<dyn Fn() -> Option<DebridSettings> + Send + Sync>,
    /// `UsenetPlatform.clockTime`: a short local time of day.
    pub clock_time: Arc<dyn Fn(i64) -> String + Send + Sync>,
    pub now: Arc<dyn Fn() -> i64 + Send + Sync>,
    /// Runs the search's lookups, whichever executor polls the search.
    pub runtime: tokio::runtime::Handle,
}

impl BuiltInUsenetService {
    /// `search`: searches every enabled indexer and delivers the group as it grows; nothing when
    /// the sources are not ready or the type is not searched.
    pub async fn search(
        &self,
        config: &UsenetSourceConfiguration,
        params: &UsenetSearchParams,
        emit: &mut (dyn FnMut(UsenetSearchUpdate) + Send),
    ) {
        let kind = params.content_type.to_lowercase();
        if !config.ready() || !BUILT_IN_USENET_TYPES.contains(&kind.as_str()) {
            return;
        }
        let text = (self.labels)();
        let templates = config
            .use_stream_formatter
            .then(|| (self.stream_templates)())
            .flatten();
        let series = kind != "movie";
        let video_id = params.video_id.as_str();
        let (id_season, id_episode) = episode_numbers(video_id);
        let base_imdb = video_id
            .split(':')
            .next()
            .filter(|id| is_imdb_id(id))
            .map(str::to_owned);
        let base_tmdb = video_id
            .strip_prefix("tmdb:")
            .unwrap_or(video_id)
            .split(':')
            .next()
            .filter(|id| id.parse::<i32>().is_ok())
            .map(str::to_owned);
        // Indexers do not know an anime catalog's ids: the title, its meta or Simkl give the IMDb
        // id and numbering.
        let equivalent = if base_imdb.is_none() && base_tmdb.is_none() {
            self.catalog_imdb_equivalent(params, series).await
        } else {
            None
        };
        let resolved_season = equivalent
            .as_ref()
            .and_then(|e| e.season)
            .or(params.season)
            .or(id_season);
        let resolved_episode = equivalent
            .as_ref()
            .and_then(|e| e.episode)
            .or(params.episode)
            .or(id_episode);
        // The episode as searched, which picks its file in a pack, when it differs from the player's.
        let searched = equivalent.as_ref().and_then(|e| e.season.zip(e.episode));
        // TMDB finds the show by its IMDb id when the video id is a catalog's own.
        let lookup_id = equivalent
            .as_ref()
            .map_or_else(|| video_id.to_owned(), |e| e.imdb_id.clone());
        let request = UsenetSearchRequest {
            imdb_id: base_imdb
                .clone()
                .or_else(|| equivalent.as_ref().map(|e| e.imdb_id.clone())),
            tmdb_id: base_tmdb.clone(),
            season: resolved_season,
            episode: resolved_episode,
            series,
            ..Default::default()
        };
        if series && (resolved_season.is_none_or(|s| s < 0) || resolved_episode.is_none_or(|e| e < 1)) {
            return;
        }
        let profile = config.ranking.profile();
        let size_badge = (self.size_badges)();
        let mut runtime: Option<Option<i32>> = None;
        let runtime_ids: Vec<String> = [
            params.content_id.clone(),
            base_imdb.clone(),
            base_tmdb.clone().map(|id| format!("tmdb:{id}")),
        ]
        .into_iter()
        .flatten()
        .collect();

        // A series' TMDB id and details, asked for once.
        let series_lookup: Option<SharedLookup<super::metadata::UsenetSeriesDetails>> = series.then(|| {
            shared(
                self.runtime
                    .spawn(self.metadata.series(request.tmdb_id.clone(), lookup_id.clone())),
            )
        });
        // Results are checked against the title's names and year, asked for alongside the indexers.
        let title_lookup: SharedLookup<UsenetSearchRequest> = {
            let metadata = self.metadata.clone();
            let series_lookup = series_lookup.clone();
            let request = request.clone();
            let lookup_id = lookup_id.clone();
            shared(self.runtime.spawn(async move {
                let details = match series_lookup {
                    Some(lookup) => lookup.await,
                    None => None,
                };
                let found = metadata
                    .title(
                        request.imdb_id.clone(),
                        request.tmdb_id.clone(),
                        lookup_id,
                        series,
                        details.clone(),
                    )
                    .await
                    .ok()?;
                let namesakes = match &found.title {
                    Some(title) => {
                        namesakes(
                            metadata.clone(),
                            found.same_title_series.clone(),
                            title,
                            found.tmdb_id.clone(),
                            request.season,
                            request.episode,
                        )
                        .await
                    }
                    None => None,
                };
                Some(UsenetSearchRequest {
                    imdb_id: found.imdb_id,
                    tmdb_id: found.tmdb_id,
                    tvdb_id: found.tvdb_id,
                    title: found.title,
                    original_title: found.original_title,
                    other_titles: found.other_titles,
                    year: found.year,
                    season_year: details
                        .as_ref()
                        .and_then(|details| details.season_year(request.season)),
                    last_year: found.last_year,
                    countries: found.countries,
                    votes: found.votes,
                    namesakes: namesakes.as_ref().map(|n| n.0.clone()),
                    episode_facts: namesakes.and_then(|n| n.1),
                    ..request
                })
            }))
        };
        // A series' metadata, once it came within a few seconds: the list never waits for it.
        let series_facts: Arc<Mutex<Option<UsenetSearchRequest>>> = Arc::new(Mutex::new(None));
        let mut facts_lookup: Option<JoinHandle<()>> = series.then(|| {
            let facts = series_facts.clone();
            let lookup = title_lookup.clone();
            self.runtime.spawn(async move {
                if let Ok(Some(found)) = tokio::time::timeout(ID_CHECK_WAIT, lookup).await {
                    *facts.lock().unwrap_or_else(PoisonError::into_inner) = Some(found);
                }
            })
        });
        let season_episodes: Arc<Mutex<Option<HashMap<i32, i32>>>> = Arc::new(Mutex::new(None));
        let mut season_lookup: Option<JoinHandle<()>> = None;
        let mut season_started = false;
        let servers = config.servers();
        let mut releases: Vec<UsenetRelease> = Vec::new();

        let enabled: Vec<UsenetIndexer> = config
            .indexers
            .iter()
            .filter(|indexer| indexer.enabled)
            .cloned()
            .collect();
        // Every indexer is searched at once unless the user chose priority fallback.
        let tiers: Vec<Vec<UsenetIndexer>> = if config.indexer_fallback {
            let mut priorities: Vec<i32> = enabled.iter().map(|indexer| indexer.priority).collect();
            priorities.sort_unstable();
            priorities.dedup();
            priorities
                .into_iter()
                .map(|priority| {
                    enabled
                        .iter()
                        .filter(|indexer| indexer.priority == priority)
                        .cloned()
                        .collect()
                })
                .collect()
        } else {
            vec![enabled]
        };
        let tier_count = tiers.len();
        for (tier_index, tier) in tiers.into_iter().enumerate() {
            let mut pending: FuturesUnordered<IndexerAnswer<'_>> = tier
                .into_iter()
                .map(|indexer| {
                    let request = request.clone();
                    let title_lookup = title_lookup.clone();
                    let series_facts = series_facts.clone();
                    async move {
                        let result = self
                            .search_indexer(config, &indexer, &request, &title_lookup, &series_facts, series)
                            .await;
                        self.count_search(
                            &indexer,
                            if series {
                                ContentKind::Show
                            } else {
                                ContentKind::Movie
                            },
                            &result,
                        );
                        (indexer, result)
                    }
                    .boxed()
                })
                .collect();
            let started = (self.now)();
            let progressive = config.progressive_results;
            let wait = tokio::time::sleep(if progressive {
                Duration::ZERO
            } else {
                COMPLETE_RESULTS_WAIT
            });
            tokio::pin!(wait);
            let mut waiting = !progressive;
            let mut lookup_shown = false;
            let mut facts_shown = false;
            let ctx = ShowContext {
                config,
                series,
                params,
                text: &text,
                servers: &servers,
                searched,
                profile: profile.as_ref(),
                size_badge,
                templates: templates.as_ref(),
                series_facts: &series_facts,
                season_episodes: &season_episodes,
                now: &*self.now,
            };
            loop {
                if pending.is_empty() {
                    break;
                }
                let season_active =
                    !lookup_shown && season_lookup.as_ref().is_some_and(|handle| !handle.is_finished());
                let facts_active =
                    !facts_shown && facts_lookup.as_ref().is_some_and(|handle| !handle.is_finished());
                tokio::select! {
                    answer = pending.next() => {
                        let Some((indexer, result)) = answer else { break };
                        log::info!(
                            target: "UsenetSearch",
                            "{}ms {} answered: {}",
                            (self.now)() - started,
                            indexer.name,
                            result.as_ref().map_or_else(|_| "failed".to_owned(), |found| found.len().to_string())
                        );
                        match result {
                            Err(error) => {
                                // Never display raw exception messages: network/parser errors can contain keys.
                                let failure = match error {
                                    NewznabError::Cooldown(until) => {
                                        fill_template(&text.indexer_paused, &[&indexer.name, &(self.clock_time)(until)])
                                    }
                                    _ => fill_template(&text.indexer_failed, &[&indexer.name]),
                                };
                                emit(UsenetSearchUpdate { group: None, failure: Some(failure) });
                            }
                            Ok(found) => {
                                releases.extend(found);
                                if !season_started && releases.iter().any(|release| !release.pack_seasons.is_empty())
                                    && let Some(lookup) = &series_lookup
                                {
                                    season_started = true;
                                    let lookup = lookup.clone();
                                    let counts = season_episodes.clone();
                                    season_lookup = Some(self.runtime.spawn(async move {
                                        let found = tokio::time::timeout(SEASON_LOOKUP_TIMEOUT, lookup)
                                            .await
                                            .ok()
                                            .flatten()
                                            .and_then(|details| details.episode_counts());
                                        *counts.lock().unwrap_or_else(PoisonError::into_inner) = found;
                                    }));
                                }
                                if !waiting {
                                    let group = self.show(&ctx, &releases, true, &runtime_ids, &mut runtime).await;
                                    emit(group);
                                }
                            }
                        }
                    }
                    _ = &mut wait, if waiting => {
                        waiting = false;
                        let group = self.show(&ctx, &releases, true, &runtime_ids, &mut runtime).await;
                        emit(group);
                    }
                    _ = async { if let Some(handle) = season_lookup.as_mut() { let _ = handle.await; } }, if season_active => {
                        lookup_shown = true;
                        let counted = season_episodes.lock().unwrap_or_else(PoisonError::into_inner).is_some();
                        if !waiting && counted {
                            let group = self.show(&ctx, &releases, true, &runtime_ids, &mut runtime).await;
                            emit(group);
                        }
                    }
                    _ = async { if let Some(handle) = facts_lookup.as_mut() { let _ = handle.await; } }, if facts_active => {
                        facts_shown = true;
                        if !waiting && ctx.of_series(&releases).len() != releases.len() {
                            let group = self.show(&ctx, &releases, true, &runtime_ids, &mut runtime).await;
                            emit(group);
                        }
                    }
                }
            }
            // Every indexer answered before the episode count or the series' metadata: the list is
            // shown, and arranged again when they come within their few seconds.
            let count_pending =
                !lookup_shown && season_lookup.as_ref().is_some_and(|handle| !handle.is_finished());
            let facts_pending =
                !facts_shown && facts_lookup.as_ref().is_some_and(|handle| !handle.is_finished());
            if count_pending || facts_pending {
                let group = self.show(&ctx, &releases, true, &runtime_ids, &mut runtime).await;
                emit(group);
                if count_pending && let Some(handle) = season_lookup.as_mut() {
                    let _ = handle.await;
                }
                if facts_pending && let Some(handle) = facts_lookup.as_mut() {
                    let _ = handle.await;
                }
            }
            let last = tier_index + 1 == tier_count;
            let found = !ctx
                .arranged(&releases, &self.outcomes(&releases, &servers))
                .is_empty();
            let group = self
                .show(&ctx, &releases, !last && !found, &runtime_ids, &mut runtime)
                .await;
            emit(group);
            // A lower priority is searched only when this one listed nothing.
            if last || found {
                break;
            }
        }
        if let Some(handle) = facts_lookup.take() {
            handle.abort();
        }
        if let Some(handle) = season_lookup.take() {
            handle.abort();
        }
    }

    /// One indexer's search, with the checks and second attempts upstream makes.
    async fn search_indexer(
        &self,
        config: &UsenetSourceConfiguration,
        indexer: &UsenetIndexer,
        request: &UsenetSearchRequest,
        title_lookup: &SharedLookup<UsenetSearchRequest>,
        series_facts: &Arc<Mutex<Option<UsenetSearchRequest>>>,
        series: bool,
    ) -> Result<Vec<UsenetRelease>, NewznabError> {
        let unavailable = || NewznabError::Other("Metadata unavailable".into());
        let caps = self.client.capabilities(indexer, false).await?;
        let can_search_id = protocol::search_url(indexer, request, &caps, 0, false)?.is_some();
        let search = if can_search_id {
            request.clone()
        } else {
            title_lookup.clone().await.ok_or_else(unavailable)?
        };
        // Without the ids or title TMDB gives, such an indexer cannot be asked at all: that is a
        // failure to show, not a search that found nothing.
        if !can_search_id && protocol::search_url(indexer, &search, &caps, 0, false)?.is_none() {
            return Err(unavailable());
        }
        let fetch_limit = config.indexer_results_for(indexer);
        let check_series = |found: Vec<UsenetRelease>| {
            let known = series_facts
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone()
                .or_else(|| title_lookup.peek().cloned().flatten());
            series_checked(indexer, found, known.as_ref())
        };
        let found = self.client.search(indexer, &search, &caps, fetch_limit).await?;
        let found = if series {
            check_series(found)
        } else if can_search_id {
            self.confirmed(indexer, found, title_lookup).await
        } else {
            found
        };
        if !found.is_empty() {
            return Ok(found);
        }
        let again = self
            .ask_again(
                indexer,
                &search,
                &caps,
                fetch_limit,
                series.then_some(&check_series as &(dyn Fn(Vec<UsenetRelease>) -> Vec<UsenetRelease> + Sync)),
                title_lookup,
            )
            .await?;
        Ok(again.unwrap_or(found))
    }

    /// `askAgain`: by title after an ID search, then by the original title. `None` when none
    /// found anything.
    async fn ask_again(
        &self,
        indexer: &UsenetIndexer,
        searched: &UsenetSearchRequest,
        caps: &NewznabCapabilities,
        results: i32,
        check: Option<&(dyn Fn(Vec<UsenetRelease>) -> Vec<UsenetRelease> + Sync)>,
        metadata: &SharedLookup<UsenetSearchRequest>,
    ) -> Result<Option<Vec<UsenetRelease>>, NewznabError> {
        let Some(url) = protocol::search_url(indexer, searched, caps, 0, false)? else {
            return Ok(None);
        };
        let Some(found) = metadata.clone().await else {
            return Ok(None);
        };
        let by_title = UsenetSearchRequest {
            imdb_id: None,
            tmdb_id: None,
            tvdb_id: None,
            ..found
        };
        let mut attempts = Vec::new();
        if protocol::is_id_search(&url) {
            attempts.push(by_title.clone());
        }
        // Indexers search Latin text; an original title in another script would find nothing.
        if let Some(original) = by_title
            .original_title
            .clone()
            .filter(|title| protocol::has_latin_letter(title))
        {
            attempts.push(UsenetSearchRequest {
                title: Some(original),
                original_title: by_title.title.clone(),
                ..by_title.clone()
            });
        }
        for attempt in attempts {
            if !matches!(
                protocol::search_url(indexer, &attempt, caps, 0, false),
                Ok(Some(_))
            ) {
                continue;
            }
            let found = match self.client.search(indexer, &attempt, caps, results).await {
                Ok(found) => match check {
                    Some(check) => check(found),
                    None => found,
                },
                Err(error @ NewznabError::Cooldown(_)) => return Err(error),
                // The first search succeeded; a failed later attempt only means nothing more was found.
                Err(_) => continue,
            };
            if !found.is_empty() {
                return Ok(Some(found));
            }
        }
        Ok(None)
    }

    /// `confirmed`: a movie's ID results that its names and year confirm, once its metadata comes
    /// within `ID_CHECK_WAIT` of the indexer's answer; without it, the indexer's tags are trusted.
    async fn confirmed(
        &self,
        indexer: &UsenetIndexer,
        releases: Vec<UsenetRelease>,
        metadata: &SharedLookup<UsenetSearchRequest>,
    ) -> Vec<UsenetRelease> {
        if releases.is_empty() {
            return releases;
        }
        let Ok(Some(movie)) = tokio::time::timeout(ID_CHECK_WAIT, metadata.clone()).await else {
            return releases;
        };
        let total = releases.len();
        let kept = protocol::id_results_of(&movie, releases);
        if kept.len() < total {
            log::info!(target: "UsenetSearch", "{}: {} ID results of another film", indexer.name, total - kept.len());
        }
        kept
    }

    /// Each release's outcome, looked up once per list.
    fn outcomes(&self, releases: &[UsenetRelease], servers: &[String]) -> HashMap<String, ListedOutcome> {
        releases
            .iter()
            .map(|release| {
                let posted = (release.published_at > 0).then_some(release.published_at);
                let known = self
                    .unplayable
                    .as_ref()
                    .map_or(ReleaseOutcome::default(), |unplayable| {
                        unplayable.outcome(
                            Some(&release.nzb_url),
                            Some(&release.title),
                            Some(release.size),
                            servers,
                            posted,
                        )
                    });
                let sibling = self
                    .unplayable
                    .as_ref()
                    .and_then(|unplayable| unplayable.sibling(Some(&release.title), servers, posted));
                (
                    release.nzb_url.clone(),
                    ListedOutcome {
                        failed: known.failed,
                        played: known.played,
                        sibling,
                    },
                )
            })
            .collect()
    }

    async fn show(
        &self,
        ctx: &ShowContext<'_>,
        releases: &[UsenetRelease],
        loading: bool,
        runtime_ids: &[String],
        runtime: &mut Option<Option<i32>>,
    ) -> UsenetSearchUpdate {
        let outcomes = self.outcomes(releases, ctx.servers);
        let arranged = ctx.arranged(releases, &outcomes);
        let minutes = if arranged.iter().any(|release| release.size > 0) {
            if runtime.is_none() {
                let (id_season, id_episode) = episode_numbers(&ctx.params.video_id);
                *runtime = Some(
                    self.held_runtime(
                        &ctx.params.content_type,
                        runtime_ids,
                        &ctx.params.video_id,
                        ctx.params.season.or(id_season),
                        ctx.params.episode.or(id_episode),
                    )
                    .await,
                );
            }
            runtime.flatten()
        } else {
            None
        };
        let season_counts = ctx
            .season_episodes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let streams = arranged
            .iter()
            .map(|release| {
                let outcome = outcomes.get(&release.nzb_url).copied().unwrap_or(ListedOutcome {
                    failed: false,
                    played: false,
                    sibling: None,
                });
                self.to_stream(
                    release,
                    ctx,
                    StreamFacts {
                        failed: outcome.failed,
                        played: outcome.played,
                        pack: ctx.series && !release.pack_seasons.is_empty(),
                        season_episodes: season_counts.as_ref(),
                        sibling: outcome.sibling,
                        runtime_minutes: minutes,
                    },
                )
            })
            .collect();
        UsenetSearchUpdate {
            group: Some(UsenetGroup {
                addon_name: ctx.params.group_name.clone(),
                addon_id: ctx.params.group_id.clone(),
                streams,
                is_loading: loading,
                error: None,
            }),
            failure: None,
        }
    }

    /// `toStream`.
    fn to_stream(
        &self,
        release: &UsenetRelease,
        ctx: &ShowContext<'_>,
        facts: StreamFacts<'_>,
    ) -> StreamItem {
        let config = ctx.config;
        let gb = |bytes: i64| {
            format!(
                "{} GB",
                format_decimal(bytes as f64 / (1024.0 * 1024.0 * 1024.0), 2)
            )
        };
        // A pack's size is its seasons', not the episode's that plays.
        let share = release.episode_size(facts.season_episodes);
        let episode_share = (facts.pack && share != release.size).then_some(share);
        let season = release.pack_seasons.len() == 1;
        let size_label = if release.size <= 0 {
            None
        } else if !facts.pack {
            (!ctx.size_badge).then(|| gb(release.size))
        } else {
            Some(match (episode_share, season) {
                (Some(share), true) => {
                    fill_template(&ctx.text.size_season_share, &[&gb(release.size), &gb(share)])
                }
                (Some(share), false) => {
                    fill_template(&ctx.text.size_pack_share, &[&gb(release.size), &gb(share)])
                }
                (None, true) => fill_template(&ctx.text.size_season, &[&gb(release.size)]),
                (None, false) => fill_template(&ctx.text.size_pack, &[&gb(release.size)]),
            })
        };
        let age = (release.published_at > 0)
            .then(|| format!("{}d", (((self.now)() - release.published_at) / 86_400_000).max(0)));
        // A pack's bitrate is its episode share's, an estimate; unknown until its episodes are counted.
        let bitrate_bytes = if facts.pack {
            episode_share
        } else {
            Some(release.size)
        };
        let bitrate = bitrate_bytes.filter(|bytes| *bytes > 0).and_then(|bytes| {
            let minutes = facts.runtime_minutes.filter(|minutes| *minutes > 0)?;
            let mbps = bytes as f64 * 8.0 / (f64::from(minutes) * 60.0) / 1_000_000.0;
            // Whole megabits from 10 on, so the details stay short.
            if !(0.1..=MAX_LISTED_MBPS).contains(&mbps) {
                None
            } else {
                Some(format!(
                    "{}{} Mbps",
                    if facts.pack { "~" } else { "" },
                    format_decimal(mbps, if mbps < 10.0 { 1 } else { 0 })
                ))
            }
        });
        let ranking = release.ranking_facts();
        let named = release.labels();
        let pixels = if ranking.resolution > 0 {
            ranking.resolution
        } else {
            release.resolution
        };
        let resolution_label = if pixels >= 2160 {
            Some("4K".to_owned())
        } else if pixels > 0 {
            Some(format!("{pixels}p"))
        } else {
            None
        };
        let video: Vec<String> = [
            resolution_label,
            named.service.clone(),
            UsenetReleaseLabels::quality(ranking.quality).map(str::to_owned),
        ]
        .into_iter()
        .flatten()
        .collect();
        let video = (!video.is_empty()).then(|| video.join(" "));
        let tier = ctx
            .profile
            .map(|profile| profile.tier_of(ranking))
            .filter(|tier| *tier >= 0)
            .map(|tier| format!("T{}", tier + 1));
        // With the stream formatter on, its templates name and describe the result; either keeps
        // the usual text when its template renders nothing.
        let (formatted_name, formatted_description) =
            ctx.templates.map_or_else(Default::default, |settings| {
                render_templates(
                    settings,
                    &usenet_result_values(
                        release,
                        &UsenetResultFacts {
                            episode_size: episode_share,
                            failed: facts.failed,
                            now: (self.now)(),
                            bitrate: bitrate.as_deref(),
                            tier: tier.as_deref(),
                            addon_name: &ctx.params.group_name,
                        },
                    ),
                )
            });
        let name_parts: Vec<String> = [
            video,
            UsenetReleaseLabels::visual(&ranking.visual),
            UsenetReleaseLabels::codec(&ranking.codec),
            tier,
        ]
        .into_iter()
        .flatten()
        .collect();
        let name = if name_parts.is_empty() {
            "Usenet".to_owned()
        } else {
            name_parts.join(" • ")
        };
        let details: Vec<String> = [
            named.audio.clone(),
            UsenetReleaseLabels::languages_text(&named.languages),
            size_label,
            bitrate,
            age,
            Some(release.indexer_name.clone()).filter(|indexer| !indexer.trim().is_empty()),
            named.group.clone().filter(|_| !config.show_release_names),
        ]
        .into_iter()
        .flatten()
        .collect();
        let details = details.join(" • ");
        let description: Vec<&str> = [
            config.show_release_names.then_some(release.title.as_str()),
            (!details.is_empty()).then_some(details.as_str()),
        ]
        .into_iter()
        .flatten()
        .collect();
        let mut badges = Vec::new();
        if facts.failed {
            badges.push(label(USENET_BADGE_UNAVAILABLE, "#6C757D"));
        }
        if facts.played && !facts.failed {
            badges.push(label(USENET_BADGE_AVAILABLE, "#198754"));
        }
        if !facts.failed
            && !facts.played
            && let Some(sibling) = facts.sibling
        {
            badges.push(sibling_badge(sibling));
        }
        if facts.pack {
            badges.push(label(USENET_BADGE_SEASON_PACK, "#6F42C1"));
        }
        if let Some(bluray) = &release.bluray_label {
            badges.push(label(bluray, BLURAY_COLOR));
        }
        StreamItem {
            name: Some(
                Some(formatted_name)
                    .filter(|name| !name.trim().is_empty())
                    .unwrap_or(name),
            ),
            title: Some(release.title.clone()),
            description: Some(
                Some(formatted_description)
                    .filter(|description| !description.trim().is_empty())
                    .unwrap_or_else(|| description.join("\n")),
            ),
            source_name: Some(ctx.params.group_name.clone()),
            addon_name: ctx.params.group_name.clone(),
            addon_id: ctx.params.group_id.clone(),
            // The size badge, as other sources show it, and the upload's binge group.
            behavior_hints: StreamBehaviorHints {
                binge_group: binge_group(Some(&release.title), ctx.series),
                video_size: Some(episode_share.unwrap_or(release.size)).filter(|size| *size > 0),
                ..Default::default()
            },
            badges,
            nzb_url: Some(release.nzb_url.clone()),
            nzb_servers: config.servers(),
            published_at: (release.published_at > 0).then_some(release.published_at),
            usenet_season: ctx.searched.map(|(season, _)| season),
            usenet_episode: ctx.searched.map(|(_, episode)| episode),
            ..Default::default()
        }
    }

    /// `catalogImdbEquivalent`: an anime catalog's id on IMDb, from the title's own IMDb id, its
    /// meta, or Simkl's mapping.
    async fn catalog_imdb_equivalent(
        &self,
        params: &UsenetSearchParams,
        series: bool,
    ) -> Option<ImdbEquivalent> {
        let video_id = params.video_id.as_str();
        let meta_id = anime_meta_id(video_id, series)?;
        let held = match &params.content_id {
            Some(id) => self.held_meta(&params.content_type, id).await,
            None => None,
        };
        let video = held
            .as_ref()
            .and_then(|meta| meta.videos.iter().find(|video| video.id == video_id.trim()));
        let mut equivalent = content_imdb_equivalent(
            params.content_id.as_deref(),
            video,
            series,
            params.season,
            params.episode,
        );
        if equivalent.is_none() {
            let meta = match held {
                Some(meta) => Some(meta),
                None => match self.held_meta(&params.content_type, &meta_id).await {
                    Some(meta) => Some(meta),
                    None => self.fetched_meta(&params.content_type, &meta_id).await,
                },
            };
            equivalent = match meta
                .as_ref()
                .and_then(|meta| imdb_equivalent(meta, video_id, series))
            {
                Some(found) => Some(found),
                None => {
                    let meta_imdb = meta.as_ref().and_then(|meta| {
                        meta.videos
                            .iter()
                            .find(|video| video.id == video_id.trim())
                            .and_then(|video| video.imdb_id.clone())
                            .or_else(|| meta.imdb_id.clone())
                    });
                    self.simkl_equivalent(video_id, series, meta_imdb).await
                }
            };
        }
        log::info!(target: "UsenetSearch", "{video_id} on IMDb: {:?}", equivalent.as_ref().map(|e| &e.imdb_id));
        equivalent
    }

    /// `heldRuntime`: the runtime in minutes from the meta the details page holds; nothing is fetched.
    async fn held_runtime(
        &self,
        content_type: &str,
        ids: &[String],
        video_id: &str,
        season: Option<i32>,
        episode: Option<i32>,
    ) -> Option<i32> {
        let mut seen = Vec::new();
        for id in ids {
            if seen.contains(id) {
                continue;
            }
            seen.push(id.clone());
            if let Some(meta) = self.held_meta(content_type, id).await {
                let video = meta
                    .videos
                    .iter()
                    .find(|video| video.id == video_id.trim())
                    .or_else(|| {
                        meta.videos.iter().find(|video| {
                            season.is_some() && video.season == season && video.episode == episode
                        })
                    });
                return video
                    .and_then(|video| video.runtime)
                    .filter(|minutes| *minutes > 0)
                    .or_else(|| {
                        parse_runtime_minutes(meta.runtime.as_deref()).filter(|minutes| *minutes > 0)
                    });
            }
        }
        None
    }

    async fn held_meta(&self, content_type: &str, id: &str) -> Option<MetaDetails> {
        self.catalog
            .as_ref()?
            .held_meta(content_type.to_owned(), id.to_owned())
            .await
    }

    async fn fetched_meta(&self, content_type: &str, id: &str) -> Option<MetaDetails> {
        let catalog = self.catalog.as_ref()?;
        tokio::time::timeout(
            META_LOOKUP_TIMEOUT,
            catalog.fetched_meta(content_type.to_owned(), id.to_owned()),
        )
        .await
        .ok()
        .flatten()
    }

    /// `simklEquivalent`: `video_id` on IMDb as Simkl maps its anime catalog id.
    async fn simkl_equivalent(
        &self,
        video_id: &str,
        series: bool,
        meta_imdb: Option<String>,
    ) -> Option<ImdbEquivalent> {
        let catalog = self.catalog.as_ref()?.clone();
        let parts: Vec<&str> = video_id.trim().split(':').collect();
        let source = parts.first()?.to_lowercase();
        let id = parts.get(1).filter(|id| id.parse::<i64>().is_ok())?.to_string();
        let number = absolute_anime_episode_number(video_id);
        tokio::time::timeout(SIMKL_LOOKUP_TIMEOUT, async move {
            let ids = catalog.simkl_ids(source, id).await?;
            let imdb = [meta_imdb, ids.imdb.clone()]
                .into_iter()
                .flatten()
                .map(|candidate| candidate.trim().to_owned())
                .find(|candidate| is_imdb_id(candidate))?;
            if !series {
                return Some(ImdbEquivalent {
                    imdb_id: imdb,
                    season: None,
                    episode: None,
                });
            }
            let number = number?;
            catalog
                .simkl_episodes(ids.simkl_id, ids.kind)
                .await
                .into_iter()
                .find(|mapping| mapping.anime_episode == number)
                .map(|mapping| ImdbEquivalent {
                    imdb_id: imdb,
                    season: mapping.tvdb_season,
                    episode: mapping.tvdb_episode,
                })
        })
        .await
        .ok()
        .flatten()
    }

    /// `countSearch`: one search of `indexer` in its statistics; its releases count for it once
    /// downloaded or played.
    fn count_search(
        &self,
        indexer: &UsenetIndexer,
        kind: ContentKind,
        result: &Result<Vec<UsenetRelease>, NewznabError>,
    ) {
        match result {
            Ok(found) => {
                self.stats
                    .indexer_search(&indexer.id, kind, SearchOutcome::Answered, found.len() as i32);
                let urls: Vec<String> = found.iter().map(|release| release.nzb_url.clone()).collect();
                self.stats.remember(&urls, &indexer.id, Some(kind));
            }
            Err(error) => {
                let outcome = if matches!(error, NewznabError::Cooldown(_)) {
                    SearchOutcome::Paused
                } else {
                    SearchOutcome::Failed
                };
                self.stats.indexer_search(&indexer.id, kind, outcome, 0);
            }
        }
    }
}

/// What one list is arranged and shown with.
struct ShowContext<'a> {
    config: &'a UsenetSourceConfiguration,
    series: bool,
    params: &'a UsenetSearchParams,
    text: &'a UsenetLabels,
    servers: &'a [String],
    searched: Option<(i32, i32)>,
    profile: Option<&'a StreamRankingProfile>,
    size_badge: bool,
    templates: Option<&'a DebridSettings>,
    series_facts: &'a Arc<Mutex<Option<UsenetSearchRequest>>>,
    season_episodes: &'a Arc<Mutex<Option<HashMap<i32, i32>>>>,
    now: &'a (dyn Fn() -> i64 + Send + Sync),
}

impl ShowContext<'_> {
    /// A series' releases its names leave to it, once its metadata is known.
    fn of_series(&self, found: &[UsenetRelease]) -> Vec<UsenetRelease> {
        match self
            .series_facts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
        {
            Some(facts) => protocol::without_namesake_releases(
                &facts,
                protocol::series_results_of(&facts, found.to_vec()),
            ),
            None => found.to_vec(),
        }
    }

    /// `arranged`: releases that already failed for good go last, still selectable; ones that
    /// played recently go first when chosen.
    fn arranged(
        &self,
        releases: &[UsenetRelease],
        outcomes: &HashMap<String, ListedOutcome>,
    ) -> Vec<UsenetRelease> {
        let ranks: HashMap<&str, i32> = outcomes
            .iter()
            .map(|(url, outcome)| {
                (
                    url.as_str(),
                    outcome_rank(
                        outcome.failed || outcome.sibling.is_some_and(|sibling| sibling.blank),
                        outcome.played,
                        self.config.available_first,
                    ),
                )
            })
            .collect();
        let counts = self
            .season_episodes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let of_series = self.of_series(releases);
        let now = (self.now)();
        let listed = if self.config.hide_duplicates {
            protocol::without_duplicates(of_series, self.config, now, counts.as_ref(), self.series)
        } else {
            of_series
        };
        protocol::arrange(
            listed,
            self.config,
            now,
            counts.as_ref(),
            self.series,
            &|release| ranks.get(release.nzb_url.as_str()).copied().unwrap_or(1),
        )
    }
}

struct StreamFacts<'a> {
    failed: bool,
    played: bool,
    pack: bool,
    season_episodes: Option<&'a HashMap<i32, i32>>,
    sibling: Option<SiblingOutcome>,
    runtime_minutes: Option<i32>,
}

/// `seriesChecked`: a series' releases that their names leave to it, when its metadata is known.
fn series_checked(
    indexer: &UsenetIndexer,
    releases: Vec<UsenetRelease>,
    series: Option<&UsenetSearchRequest>,
) -> Vec<UsenetRelease> {
    let Some(series) = series.filter(|_| !releases.is_empty()) else {
        return releases;
    };
    let total = releases.len();
    let kept = protocol::series_results_of(series, releases);
    if kept.len() < total {
        log::info!(target: "UsenetSearch", "{}: {} results of another series", indexer.name, total - kept.len());
    }
    kept
}

/// `namesakes`: the other series of `title` among those TMDB found by it, its own id left out,
/// with the searched episode of the best known ones.
async fn namesakes(
    metadata: Arc<dyn UsenetMetadataSource>,
    found: Option<Vec<UsenetTitledSeries>>,
    title: &str,
    id: Option<String>,
    season: Option<i32>,
    episode: Option<i32>,
) -> Option<(Vec<UsenetNamesake>, Option<UsenetEpisodeFacts>)> {
    let others: Vec<UsenetTitledSeries> = found?
        .into_iter()
        .filter(|series| {
            Some(&series.tmdb_id) != id.as_ref()
                && (protocol::same_name(series.name.as_deref(), title)
                    || protocol::same_name(series.original_name.as_deref(), title))
        })
        .collect();
    let mut known: Vec<&UsenetTitledSeries> = others
        .iter()
        .filter(|series| series.votes >= protocol::MIN_NAMESAKE_VOTES)
        .collect();
    known.sort_by_key(|series| std::cmp::Reverse(series.votes));
    let known: Vec<String> = known
        .into_iter()
        .take(MAX_NAMESAKE_EPISODES)
        .map(|series| series.tmdb_id.clone())
        .collect();
    let episodes: HashMap<String, Option<UsenetEpisodeFacts>> = match (&id, season, episode) {
        (Some(id), Some(season), Some(episode)) if !known.is_empty() => {
            let shows: Vec<String> = known.iter().cloned().chain(std::iter::once(id.clone())).collect();
            let lookups = shows.into_iter().map(|show| {
                let metadata = metadata.clone();
                async move {
                    let facts = metadata
                        .episode(show.clone(), season, episode)
                        .await
                        .map(|found| UsenetEpisodeFacts {
                            aired: found.air_date.as_deref().and_then(dates::day),
                            name: found.name.filter(|name| !name.trim().is_empty()),
                        });
                    (show, facts)
                }
            });
            tokio::time::timeout(NAMESAKE_EPISODE_WAIT, futures::future::join_all(lookups))
                .await
                .map(|found| found.into_iter().collect())
                .unwrap_or_default()
        }
        _ => HashMap::new(),
    };
    let own = id.as_ref().and_then(|id| episodes.get(id).cloned().flatten());
    Some((
        others
            .into_iter()
            .map(|series| UsenetNamesake {
                year: series.year,
                countries: series.countries,
                votes: series.votes,
                episode: episodes.get(&series.tmdb_id).cloned().flatten(),
            })
            .collect(),
        own,
    ))
}

fn label(name: &str, color: &str) -> StreamBadge {
    StreamBadge {
        name: name.to_owned(),
        image_url: String::new(),
        tag_color: color.to_owned(),
        tag_style: USENET_BADGE_STYLE_LABEL.to_owned(),
        text_color: "#FFFFFF".to_owned(),
        border_color: String::new(),
    }
}

/// `siblingBadge`: "E02 FAILED" or "E02 PLAYED".
pub fn sibling_badge(outcome: SiblingOutcome) -> StreamBadge {
    label(
        &format!(
            "E{:02} {}",
            outcome.episode,
            if outcome.failed { "FAILED" } else { "PLAYED" }
        ),
        if outcome.failed {
            SIBLING_FAILED_COLOR
        } else {
            SIBLING_PLAYED_COLOR
        },
    )
}

/// `outcomeRank`: available releases first when chosen, unplayable ones last.
fn outcome_rank(failed: bool, available: bool, available_first: bool) -> i32 {
    if failed {
        2
    } else if available && available_first {
        0
    } else {
        1
    }
}

/// `bingeGroup`: one upload's episodes share a binge group; a season pack and a movie's release
/// are their own.
pub fn binge_group(title: Option<&str>, series: bool) -> Option<String> {
    let name = title
        .map(|title| title.trim().to_lowercase())
        .filter(|name| !name.is_empty())?;
    if !series {
        return Some(format!("{BINGE_PREFIX}|{name}"));
    }
    let upload = protocol::episode_template(&name)
        .map(|(template, _)| template)
        .or_else(|| (!protocol::pack_seasons(&name).is_empty()).then(|| name.clone()))?;
    Some(format!("{BINGE_PREFIX}|{upload}"))
}

/// `restoredStream`: a release played before, to open again without a search, with today's
/// providers and indexer key. `None` when the sources are not ready or the link's indexer is gone.
#[allow(clippy::too_many_arguments)]
pub fn restored_stream(
    nzb_url: &str,
    name: &str,
    title: Option<&str>,
    size: Option<i64>,
    published_at: Option<i64>,
    config: &UsenetSourceConfiguration,
    series: bool,
    group_name: &str,
    group_id: &str,
) -> Option<StreamItem> {
    if !config.ready() {
        return None;
    }
    let servers = config.servers();
    if servers.is_empty() {
        return None;
    }
    let download = kept_links::with_api_keys(nzb_url, config)?;
    Some(StreamItem {
        name: Some(name.to_owned()),
        title: title.map(str::to_owned),
        description: title.map(str::to_owned),
        source_name: Some(group_name.to_owned()),
        addon_name: group_name.to_owned(),
        addon_id: group_id.to_owned(),
        behavior_hints: StreamBehaviorHints {
            binge_group: binge_group(title, series),
            video_size: size.filter(|size| *size > 0),
            ..Default::default()
        },
        nzb_url: Some(download),
        nzb_servers: servers,
        published_at,
        ..Default::default()
    })
}

/// `arrangeOutcomes` for the built-in group's streams: labelled by how their releases last went,
/// unplayable releases last, available ones first when `available_first`.
pub fn arrange_outcomes(
    streams: &[StreamItem],
    unplayable: &dyn Fn(&StreamItem) -> bool,
    available: &dyn Fn(&StreamItem) -> bool,
    available_first: bool,
    sibling: &dyn Fn(&StreamItem) -> Option<SiblingOutcome>,
) -> Vec<StreamItem> {
    let mut marked: Vec<(StreamItem, i32)> = streams
        .iter()
        .map(|stream| {
            if !stream.is_usenet() {
                return (stream.clone(), 1);
            }
            let failed = unplayable(stream);
            let good = !failed && available(stream);
            let other = if failed || good { None } else { sibling(stream) };
            let others: Vec<StreamBadge> = stream
                .badges
                .iter()
                .filter(|badge| {
                    badge.name != USENET_BADGE_UNAVAILABLE
                        && badge.name != USENET_BADGE_AVAILABLE
                        && !is_sibling_badge(&badge.name)
                })
                .cloned()
                .collect();
            let mut badges = Vec::new();
            if failed {
                badges.push(label(USENET_BADGE_UNAVAILABLE, "#6C757D"));
            } else if good {
                badges.push(label(USENET_BADGE_AVAILABLE, "#198754"));
            } else if let Some(other) = other {
                badges.push(sibling_badge(other));
            }
            badges.extend(others);
            let rank = outcome_rank(
                failed || other.is_some_and(|other| other.blank),
                good,
                available_first,
            );
            let stream = if badges == stream.badges {
                stream.clone()
            } else {
                StreamItem {
                    badges,
                    ..stream.clone()
                }
            };
            (stream, rank)
        })
        .collect();
    marked.sort_by_key(|(_, rank)| *rank);
    marked.into_iter().map(|(stream, _)| stream).collect()
}

/// `USENET_SIBLING_BADGE.matches(name)`: the whole name.
pub fn is_sibling_badge(name: &str) -> bool {
    USENET_SIBLING_BADGE
        .find(name)
        .is_some_and(|found| found.start() == 0 && found.end() == name.len())
}
