//! `TraktRatings.kt`: the user's ratings in the snapshot, and the rating writes
//! (`POST /sync/ratings`, `POST /sync/ratings/remove`). Episodes are rated in the Trakt
//! numbering; one whose Trakt number is unknown is not rated.

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde::Serialize;

use super::history::TraktHistoryResult;
use super::http::TraktHttp;
use super::models::{TraktRatingType, TraktSyncIds, TraktSyncMedia};
use super::projection::EpisodeNumber;
use super::receipt::TraktMutationReceipt;
use super::remote::TraktSyncRemote;
use super::repository::TraktSyncRepository;
use crate::tracking_media::{TrackingMediaKind, TrackingMediaReference};
use crate::trakt_episode_mapping::TraktEpisodeResolution;

/// `TrackingMediaReference.ratingType`.
fn rating_type(media: &TrackingMediaReference) -> TraktRatingType {
    if media.episode.is_some() {
        TraktRatingType::Episode
    } else if media.kind == TrackingMediaKind::Movie {
        TraktRatingType::Movie
    } else {
        TraktRatingType::Show
    }
}

/// `TrackingMediaReference.traktIds`.
fn trakt_ids(media: &TrackingMediaReference) -> Option<TraktSyncIds> {
    TraktSyncIds {
        trakt: media.ids.trakt,
        slug: None,
        imdb: media.ids.imdb.clone(),
        tmdb: media.ids.tmdb,
        tvdb: media.ids.tvdb.as_deref().and_then(|tvdb| tvdb.parse().ok()),
    }
    .cleaned()
}

/// `supports`.
pub fn supports(media: &TrackingMediaReference) -> bool {
    trakt_ids(media).is_some()
        && media
            .episode
            .as_ref()
            .is_none_or(|episode| episode.season.is_some())
}

/// The Trakt numbers of the episodes rated or read so far (`traktEpisodes`, `resolving`).
#[derive(Default)]
pub struct TraktRatingEpisodes {
    known: Mutex<HashMap<String, EpisodeNumber>>,
    resolving: Mutex<HashSet<String>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `episodeKey`.
fn episode_key(profile_id: i32, media: &TrackingMediaReference) -> Option<String> {
    let episode = media.episode.as_ref()?;
    let video_id = media
        .catalog
        .as_ref()
        .and_then(|catalog| catalog.video_id.as_deref())
        .unwrap_or_default();
    Some(format!(
        "{profile_id}|{}|{video_id}|{}|{}",
        media.stable_key(),
        episode.season?,
        episode.number
    ))
}

/// A rating read from the snapshot.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum StoredRating {
    Known(Option<f64>),
    /// The Trakt number of the episode has to be resolved first ([`TraktRatingEpisodes::resolve`]).
    EpisodeUnknown,
}

impl TraktRatingEpisodes {
    /// `rating`.
    pub fn rating<R: TraktSyncRemote>(
        &self,
        sync: &TraktSyncRepository<R>,
        media: &TrackingMediaReference,
    ) -> StoredRating {
        let state = sync.state();
        let (Some(ratings), Some(ids)) = (&state.snapshot.ratings, trakt_ids(media)) else {
            return StoredRating::Known(None);
        };
        let kind = rating_type(media);
        let episode = if kind == TraktRatingType::Episode {
            let Some(key) = episode_key(sync.profile_id(), media) else {
                return StoredRating::Known(None);
            };
            match lock(&self.known).get(&key) {
                Some(number) => Some(*number),
                None => return StoredRating::EpisodeUnknown,
            }
        } else {
            None
        };
        StoredRating::Known(
            ratings
                .iter()
                .find(|rating| {
                    rating.matches(
                        kind,
                        &ids,
                        episode.map(|(season, _)| season),
                        episode.map(|(_, number)| number),
                    )
                })
                .map(|rating| f64::from(rating.rating)),
        )
    }

    /// `resolveTraktEpisode`: the Trakt number of the episode, resolved once.
    async fn trakt_episode<F>(
        &self,
        profile_id: i32,
        media: &TrackingMediaReference,
        resolve: impl FnOnce() -> F,
    ) -> Option<EpisodeNumber>
    where
        F: Future<Output = TraktEpisodeResolution>,
    {
        let key = episode_key(profile_id, media)?;
        if let Some(number) = lock(&self.known).get(&key) {
            return Some(*number);
        }
        let episode = media.episode.as_ref()?;
        let number = match resolve().await {
            TraktEpisodeResolution::Unchanged => (episode.season?, episode.number),
            TraktEpisodeResolution::Mapped(entry) => (entry.season, entry.episode),
            TraktEpisodeResolution::Unavailable => return None,
        };
        lock(&self.known).insert(key, number);
        Some(number)
    }

    /// The background half of `knownTraktEpisode`: resolves the episode unless it already is
    /// being resolved; `true` when its number became known.
    pub async fn resolve<F>(
        &self,
        profile_id: i32,
        media: &TrackingMediaReference,
        resolve: impl FnOnce() -> F,
    ) -> bool
    where
        F: Future<Output = TraktEpisodeResolution>,
    {
        let Some(key) = episode_key(profile_id, media) else {
            return false;
        };
        if !lock(&self.resolving).insert(key.clone()) {
            return false;
        }
        let known = self.trakt_episode(profile_id, media, resolve).await.is_some();
        lock(&self.resolving).remove(&key);
        known
    }

    /// `rate`: 1 to 10, or `None` to remove the rating; `true` when Trakt took it. The caller
    /// then asks for a sync.
    pub async fn rate<R, W, F>(
        &self,
        sync: &TraktSyncRepository<R>,
        http: &W,
        media: &TrackingMediaReference,
        rating: Option<i32>,
        resolve: impl FnOnce() -> F,
    ) -> bool
    where
        R: TraktSyncRemote,
        W: TraktHttp,
        F: Future<Output = TraktEpisodeResolution>,
    {
        sync.await_loaded().await;
        let Some(ids) = trakt_ids(media) else {
            return false;
        };
        let kind = rating_type(media);
        let episode = if kind == TraktRatingType::Episode {
            let Some(number) = self.trakt_episode(sync.profile_id(), media, resolve).await else {
                return false;
            };
            Some(number)
        } else {
            None
        };
        let path = if rating.is_none() {
            "/sync/ratings/remove"
        } else {
            "/sync/ratings"
        };
        let Ok(body) = serde_json::to_string(&RatingsRequest::new(kind, &ids, rating, episode)) else {
            return false;
        };
        let response = match http.send("POST", path, &body).await {
            Ok(response) => response,
            Err(error) => {
                log::warn!("Trakt rating request failed: {error}");
                return false;
            }
        };
        let result = TraktHistoryResult::parse(&response);
        let added = result.added.unwrap_or_default();
        let counted = added.movies.unwrap_or(0) + added.shows.unwrap_or(0) + added.episodes.unwrap_or(0);
        if !(200..=299).contains(&response.status)
            || !result.found_everything()
            || (rating.is_some() && counted <= 0)
        {
            return false;
        }
        sync.commit(&TraktMutationReceipt::RatingChanged {
            kind,
            media: TraktSyncMedia {
                ids,
                title: media.title.clone(),
                year: media.year,
                runtime_minutes: None,
            },
            rating,
            rated_at_ms: sync.now(),
            season: episode.map(|(season, _)| season),
            number: episode.map(|(_, number)| number),
        })
        .await;
        true
    }
}

/// `TraktRatingsRequestDto`.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
struct RatingsRequest {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    movies: Vec<RatingMedia>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    shows: Vec<RatingMedia>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
struct RatingMedia {
    ids: TraktSyncIds,
    #[serde(skip_serializing_if = "Option::is_none")]
    rating: Option<i32>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    seasons: Vec<RatingSeason>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
struct RatingSeason {
    number: i32,
    episodes: Vec<RatingEpisode>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
struct RatingEpisode {
    number: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    rating: Option<i32>,
}

impl RatingsRequest {
    /// `ratingRequest`.
    fn new(
        kind: TraktRatingType,
        ids: &TraktSyncIds,
        rating: Option<i32>,
        episode: Option<EpisodeNumber>,
    ) -> Self {
        let title = |rating, seasons| RatingMedia {
            ids: ids.clone(),
            rating,
            seasons,
        };
        match (kind, episode) {
            (TraktRatingType::Movie, _) => Self {
                movies: vec![title(rating, Vec::new())],
                shows: Vec::new(),
            },
            (TraktRatingType::Episode, Some((season, number))) => Self {
                movies: Vec::new(),
                shows: vec![title(
                    None,
                    vec![RatingSeason {
                        number: season,
                        episodes: vec![RatingEpisode { number, rating }],
                    }],
                )],
            },
            (TraktRatingType::Show | TraktRatingType::Episode, _) => Self {
                movies: Vec::new(),
                shows: vec![title(rating, Vec::new())],
            },
        }
    }
}

#[cfg(test)]
#[path = "ratings_tests.rs"]
mod tests;
