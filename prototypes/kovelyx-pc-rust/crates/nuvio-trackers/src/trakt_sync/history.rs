//! `TraktHistoryService.kt`: the history and playback writes. A write is applied to the
//! snapshot only when Trakt confirms it; anything else asks for a sync instead.

use std::collections::HashSet;
use std::future::Future;

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::http::{TraktHttp, TraktHttpError};
use super::models::{TraktSyncIds, TraktSyncMedia, TraktSyncPlaybackEpisode, filled};
use super::projection::{EpisodeNumber, canonical_content_id};
use super::receipt::{TraktMutationReceipt, TraktReceiptShow};
use super::remote::TraktSyncRemote;
use super::repository::TraktSyncRepository;
use crate::tracking_media::TrackingRefreshIntent;
use crate::trakt_episode_mapping::TraktEpisodeResolution;
use crate::trakt_ids::{extract_trakt_year, parse_trakt_content_ids};
use crate::trakt_progress::TraktRawResponse;
use crate::watched::{WatchedItem, normalize_watched_marked_at_epoch_ms};

/// Earlier marks have no usable time.
const MIN_WATCHED_AT_MS: i64 = 10_000_000_000;

/// What the service asks the app for.
pub trait TraktHistoryHost: Send + Sync {
    /// `traktEpisode`: the Trakt number of an addon episode.
    fn trakt_episode(&self, item: &WatchedItem) -> impl Future<Output = TraktEpisodeResolution> + Send;
    /// `imdbForTmdb`.
    fn imdb_for_tmdb(&self, tmdb: i64, media_type: &str) -> impl Future<Output = Option<String>> + Send;
    /// `TraktSyncRepository.refreshAsync(INVALIDATED)`.
    fn refresh_async(&self);
}

/// `TraktHistoryTarget`.
#[derive(Debug, Clone, PartialEq)]
struct Target {
    media: TraktSyncMedia,
    episode: Option<EpisodeNumber>,
    watched_at_ms: i64,
}

/// `TraktHistoryService`.
pub struct TraktHistoryService<'a, R, W, H> {
    pub sync: &'a TraktSyncRepository<R>,
    pub http: &'a W,
    pub host: &'a H,
}

/// `traktUtcDateTime`: `Instant.toString()`, with the milliseconds only when there are some.
pub fn trakt_utc_date_time(epoch_ms: i64) -> String {
    let format = if epoch_ms.rem_euclid(1_000) == 0 {
        "%Y-%m-%dT%H:%M:%SZ"
    } else {
        "%Y-%m-%dT%H:%M:%S%.3fZ"
    };
    chrono::DateTime::from_timestamp_millis(epoch_ms)
        .map(|time| time.format(format).to_string())
        .unwrap_or_default()
}

fn is_movie_type(kind: &str) -> bool {
    matches!(kind.trim().to_lowercase().as_str(), "movie" | "film")
}

/// `WatchedItem.shouldSyncToTraktHistory`: movies and episodes, never a whole series.
pub fn should_sync_to_trakt_history(item: &WatchedItem) -> bool {
    is_movie_type(&item.kind) || (item.season.is_some() && item.episode.is_some())
}

fn sync_ids(content_id: &str) -> Option<TraktSyncIds> {
    TraktSyncIds::from(parse_trakt_content_ids(content_id)).cleaned()
}

impl<R: TraktSyncRemote, W: TraktHttp, H: TraktHistoryHost> TraktHistoryService<'_, R, W, H> {
    /// `addToHistory`: `POST /sync/history`.
    pub async fn add_to_history(&self, items: &[WatchedItem]) {
        let targets = self.resolve_targets(items).await;
        if targets.len() < items.len() {
            self.host.refresh_async();
        }
        if targets.is_empty() {
            return;
        }
        let Some(response) = self
            .post(
                "/sync/history",
                &TraktHistoryRequest::from_targets(&targets, true),
            )
            .await
        else {
            return;
        };
        let result = TraktHistoryResult::parse(&response);
        if !result.confirms(response.status, result.added) {
            log::warn!("Trakt did not confirm the watched items ({})", response.status);
            self.host.refresh_async();
            return;
        }
        self.commit_and_refresh(&TraktMutationReceipt::HistoryAdded {
            movies: movie_targets(&targets)
                .map(|target| target.media.clone())
                .collect(),
            shows: show_receipts(&targets),
            watched_at_ms: targets
                .iter()
                .map(|target| target.watched_at_ms)
                .max()
                .unwrap_or_default(),
        })
        .await;
    }

    /// `removeFromHistory`: `POST /sync/history/remove`.
    pub async fn remove_from_history(&self, items: &[WatchedItem]) {
        let targets = self.resolve_targets(items).await;
        if targets.len() < items.len() {
            self.host.refresh_async();
        }
        if targets.is_empty() {
            return;
        }
        let Some(response) = self
            .post(
                "/sync/history/remove",
                &TraktHistoryRequest::from_targets(&targets, false),
            )
            .await
        else {
            return;
        };
        let result = TraktHistoryResult::parse(&response);
        if !result.confirms(response.status, result.deleted) {
            log::warn!(
                "Trakt did not confirm removing the watched items ({})",
                response.status
            );
            self.host.refresh_async();
            return;
        }
        self.commit_and_refresh(&TraktMutationReceipt::HistoryRemoved {
            movies: movie_targets(&targets)
                .map(|target| target.media.ids.clone())
                .collect(),
            shows: show_receipts(&targets),
        })
        .await;
    }

    /// `removePlayback`: `DELETE /sync/playback/{id}` for every paused playback of the title, or
    /// of one episode, in a snapshot synced right before.
    pub async fn remove_playback(&self, content_id: &str, season: Option<i32>, episode: Option<i32>) {
        self.sync.refresh(TrackingRefreshIntent::Invalidated).await;
        let Some(target) = sync_ids(content_id) else {
            return;
        };
        let published = self.sync.published();
        let is_movie = if season.is_some() {
            Some(false)
        } else {
            let canonical = canonical_content_id(content_id);
            published
                .projection
                .progress
                .iter()
                .find(|entry| canonical_content_id(&entry.parent_meta_id) == canonical)
                .map(|entry| entry.content_type.eq_ignore_ascii_case("movie"))
        };
        let mapped = match season.zip(episode) {
            Some((season, episode)) => {
                let item = WatchedItem::new(content_id, "series", content_id, Some(season), Some(episode));
                match self.host.trakt_episode(&item).await {
                    TraktEpisodeResolution::Mapped(entry) => Some((entry.season, entry.episode)),
                    _ => None,
                }
            }
            None => None,
        };
        let matches_target = |ids: &TraktSyncIds| {
            if is_movie.is_some() {
                ids.matches(&target)
            } else {
                filled(&ids.imdb).is_some_and(|imdb| {
                    target
                        .imdb
                        .as_deref()
                        .is_some_and(|other| imdb.to_lowercase() == other.to_lowercase())
                })
            }
        };
        let matches_episode = |current: Option<&TraktSyncPlaybackEpisode>| {
            let Some(asked) = season.zip(episode) else {
                return true;
            };
            current.is_some_and(|current| {
                let number = (current.season, current.number);
                number == asked || Some(number) == mapped
            })
        };
        let ids: Vec<i64> = published
            .state
            .snapshot
            .playback
            .iter()
            .filter(|item| {
                let movie = is_movie != Some(false)
                    && item
                        .movie
                        .as_ref()
                        .is_some_and(|movie| matches_target(&movie.ids));
                let show = is_movie != Some(true)
                    && item.show.as_ref().is_some_and(|show| matches_target(&show.ids))
                    && matches_episode(item.episode.as_ref());
                movie || show
            })
            .map(|item| item.id)
            // A playback only this app knows of yet (its pause was just reported) has no Trakt id.
            .filter(|id| *id > 0)
            .collect();
        let mut removed = HashSet::new();
        for id in ids {
            match self
                .http
                .send("DELETE", &format!("/sync/playback/{id}"), "")
                .await
            {
                Ok(response) if (200..=299).contains(&response.status) || response.status == 404 => {
                    removed.insert(id);
                }
                Ok(response) => log::warn!("Trakt playback not deleted (HTTP {})", response.status),
                Err(TraktHttpError::NotConnected) => break,
                Err(error) => log::warn!("Failed to delete a Trakt playback: {error}"),
            }
        }
        if !removed.is_empty() {
            self.commit_and_refresh(&TraktMutationReceipt::PlaybackRemoved(removed))
                .await;
        }
    }

    async fn commit_and_refresh(&self, receipt: &TraktMutationReceipt) {
        self.sync.commit(receipt).await;
        self.host.refresh_async();
    }

    async fn post(&self, path: &str, request: &TraktHistoryRequest) -> Option<TraktRawResponse> {
        let body = serde_json::to_string(request).ok()?;
        match self.http.send("POST", path, &body).await {
            Ok(response) => Some(response),
            Err(TraktHttpError::NotConnected) => None,
            Err(error) => {
                log::warn!("Trakt history request failed: {error}");
                self.host.refresh_async();
                None
            }
        }
    }

    /// `resolveTargets`: the items Trakt can take, in its numbering. An episode whose Trakt
    /// number is unknown is left out rather than written under the addon's.
    async fn resolve_targets(&self, items: &[WatchedItem]) -> Vec<Target> {
        let mut targets = Vec::new();
        for item in items {
            let is_movie = is_movie_type(&item.kind);
            let number = item.season.zip(item.episode);
            if !is_movie && number.is_none() {
                continue;
            }
            let Some(ids) = self
                .resolve_ids(item, if is_movie { "movie" } else { "series" })
                .await
            else {
                continue;
            };
            let marked_at = normalize_watched_marked_at_epoch_ms(item.marked_at_epoch_ms);
            let watched_at_ms = if marked_at >= MIN_WATCHED_AT_MS {
                marked_at
            } else {
                self.sync.now()
            };
            let episode = if is_movie {
                None
            } else {
                match self.host.trakt_episode(item).await {
                    TraktEpisodeResolution::Unchanged => number,
                    TraktEpisodeResolution::Mapped(entry) => Some((entry.season, entry.episode)),
                    TraktEpisodeResolution::Unavailable => {
                        log::warn!("An episode is not written to Trakt: its Trakt number is unknown");
                        continue;
                    }
                }
            };
            targets.push(Target {
                media: TraktSyncMedia {
                    ids,
                    title: Some(item.name.clone()).filter(|name| !name.trim().is_empty()),
                    year: extract_trakt_year(item.release_info.as_deref()),
                    runtime_minutes: None,
                },
                episode,
                watched_at_ms,
            });
        }
        targets
    }

    /// `resolveIds`: the item's ids, else its video's; a TMDB id is completed with the IMDb one.
    async fn resolve_ids(&self, item: &WatchedItem, media_type: &str) -> Option<TraktSyncIds> {
        let ids = sync_ids(&item.id).or_else(|| {
            filled(&item.video_id)
                .filter(|video_id| *video_id != item.id)
                .and_then(sync_ids)
        })?;
        match ids.tmdb {
            Some(tmdb) if ids.imdb.is_none() => {
                let imdb = self.host.imdb_for_tmdb(tmdb, media_type).await;
                Some(TraktSyncIds { imdb, ..ids })
            }
            _ => Some(ids),
        }
    }
}

fn movie_targets(targets: &[Target]) -> impl Iterator<Item = &Target> {
    targets.iter().filter(|target| target.episode.is_none())
}

/// The episode targets by show, in order (`groupBy { it.media.ids }`).
fn show_targets(targets: &[Target]) -> IndexMap<&TraktSyncIds, Vec<(&Target, EpisodeNumber)>> {
    let mut shows: IndexMap<&TraktSyncIds, Vec<(&Target, EpisodeNumber)>> = IndexMap::new();
    for target in targets {
        if let Some(number) = target.episode {
            shows.entry(&target.media.ids).or_default().push((target, number));
        }
    }
    shows
}

/// `showReceipts`.
fn show_receipts(targets: &[Target]) -> Vec<TraktReceiptShow> {
    show_targets(targets)
        .into_values()
        .map(|targets| {
            let mut episodes = Vec::new();
            for (_, number) in &targets {
                if !episodes.contains(number) {
                    episodes.push(*number);
                }
            }
            TraktReceiptShow {
                media: targets[0].0.media.clone(),
                episodes,
            }
        })
        .collect()
}

/// `TraktHistoryRequestDto`.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct TraktHistoryRequest {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    movies: Vec<HistoryMedia>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    shows: Vec<HistoryMedia>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
struct HistoryMedia {
    #[serde(skip_serializing_if = "Option::is_none")]
    title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    year: Option<i32>,
    ids: TraktSyncIds,
    #[serde(skip_serializing_if = "Option::is_none")]
    watched_at: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    seasons: Vec<HistorySeason>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
struct HistorySeason {
    number: i32,
    episodes: Vec<HistoryEpisode>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
struct HistoryEpisode {
    number: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    watched_at: Option<String>,
}

impl TraktHistoryRequest {
    /// `from`.
    fn from_targets(targets: &[Target], with_watched_at: bool) -> Self {
        let watched_at = |target: &Target| with_watched_at.then(|| trakt_utc_date_time(target.watched_at_ms));
        let movies = movie_targets(targets)
            .map(|target| HistoryMedia {
                title: target.media.title.clone(),
                year: target.media.year,
                ids: target.media.ids.clone(),
                watched_at: watched_at(target),
                seasons: Vec::new(),
            })
            .collect();
        let shows = show_targets(targets)
            .into_iter()
            .map(|(ids, targets)| {
                let mut seasons: IndexMap<i32, Vec<HistoryEpisode>> = IndexMap::new();
                for (target, (season, number)) in &targets {
                    seasons.entry(*season).or_default().push(HistoryEpisode {
                        number: *number,
                        watched_at: watched_at(target),
                    });
                }
                HistoryMedia {
                    title: targets[0].0.media.title.clone(),
                    year: targets[0].0.media.year,
                    ids: ids.clone(),
                    watched_at: None,
                    seasons: seasons
                        .into_iter()
                        .map(|(number, episodes)| HistorySeason { number, episodes })
                        .collect(),
                }
            })
            .collect();
        Self { movies, shows }
    }
}

/// `TraktHistoryCountsDto`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub(crate) struct TraktCounts {
    pub movies: Option<i32>,
    pub shows: Option<i32>,
    pub episodes: Option<i32>,
}

/// `TraktHistoryNotFoundDto`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct NotFound {
    movies: Option<Vec<Value>>,
    shows: Option<Vec<Value>>,
    seasons: Option<Vec<Value>>,
    episodes: Option<Vec<Value>>,
}

/// `TraktHistoryResultDto`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub(crate) struct TraktHistoryResult {
    pub added: Option<TraktCounts>,
    pub deleted: Option<TraktCounts>,
    not_found: Option<NotFound>,
}

impl TraktHistoryResult {
    /// The answer, empty when it is not readable.
    pub(crate) fn parse(response: &TraktRawResponse) -> Self {
        serde_json::from_str(&response.body).unwrap_or_default()
    }

    /// `notFound.isEmpty()`.
    pub(crate) fn found_everything(&self) -> bool {
        self.not_found.as_ref().is_none_or(|not_found| {
            [
                &not_found.movies,
                &not_found.shows,
                &not_found.seasons,
                &not_found.episodes,
            ]
            .iter()
            .all(|items| items.as_ref().is_none_or(Vec::is_empty))
        })
    }

    /// Trakt accepted the write: a 2xx, everything found and at least one row counted.
    fn confirms(&self, status: u16, counts: Option<TraktCounts>) -> bool {
        let counts = counts.unwrap_or_default();
        (200..=299).contains(&status)
            && self.found_everything()
            && counts.movies.unwrap_or(0) + counts.episodes.unwrap_or(0) > 0
    }
}

#[cfg(test)]
#[path = "history_tests.rs"]
mod tests;
