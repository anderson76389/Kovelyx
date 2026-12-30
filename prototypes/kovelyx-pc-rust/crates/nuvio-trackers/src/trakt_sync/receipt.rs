//! `TraktMutationReceipt.kt`: what a confirmed write changed, applied to the snapshot at once.

use std::collections::{BTreeMap, HashSet};

use super::models::{
    TraktRatingType, TraktSyncEpisode, TraktSyncIds, TraktSyncMedia, TraktSyncMovie, TraktSyncPlayback,
    TraktSyncRating, TraktSyncShow, TraktSyncSnapshot,
};

/// `TraktReceiptShow`: the episodes as `(season, number)` in the Trakt numbering.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TraktReceiptShow {
    pub media: TraktSyncMedia,
    pub episodes: Vec<(i32, i32)>,
}

/// `TraktMutationReceipt`.
#[derive(Debug, Clone, PartialEq)]
pub enum TraktMutationReceipt {
    HistoryAdded {
        movies: Vec<TraktSyncMedia>,
        shows: Vec<TraktReceiptShow>,
        watched_at_ms: i64,
    },
    HistoryRemoved {
        movies: Vec<TraktSyncIds>,
        shows: Vec<TraktReceiptShow>,
    },
    PlaybackRemoved(HashSet<i64>),
    PlaybackPaused(TraktSyncPlayback),
    RatingChanged {
        kind: TraktRatingType,
        media: TraktSyncMedia,
        rating: Option<i32>,
        rated_at_ms: i64,
        season: Option<i32>,
        number: Option<i32>,
    },
}

impl TraktSyncSnapshot {
    /// `applyReceipt`: the unchanged lists stay the same list.
    pub fn apply_receipt(&self, receipt: &TraktMutationReceipt) -> Self {
        match receipt {
            TraktMutationReceipt::HistoryAdded {
                movies,
                shows,
                watched_at_ms,
            } => self.with_history_added(movies, shows, *watched_at_ms),
            TraktMutationReceipt::HistoryRemoved { movies, shows } => {
                self.with_history_removed(movies, shows)
            }
            TraktMutationReceipt::PlaybackRemoved(ids) => {
                self.with_playback(|item| !ids.contains(&item.id), None)
            }
            TraktMutationReceipt::PlaybackPaused(paused) => {
                self.with_playback(|item| !is_same_item(item, paused), Some(paused.clone()))
            }
            TraktMutationReceipt::RatingChanged {
                kind,
                media,
                rating,
                rated_at_ms,
                season,
                number,
            } => {
                let Some(ratings) = &self.ratings else {
                    return self.clone();
                };
                let ratings: Vec<TraktSyncRating> = ratings
                    .iter()
                    .filter(|stored| !stored.matches(*kind, &media.ids, *season, *number))
                    .cloned()
                    .chain(rating.map(|value| TraktSyncRating {
                        kind: *kind,
                        media: media.clone(),
                        rating: value,
                        rated_at_ms: Some(*rated_at_ms),
                        season: *season,
                        number: *number,
                    }))
                    .collect();
                Self {
                    ratings: Some(ratings.into()),
                    ..self.clone()
                }
            }
        }
    }

    fn with_playback(
        &self,
        keep: impl Fn(&TraktSyncPlayback) -> bool,
        added: Option<TraktSyncPlayback>,
    ) -> Self {
        let playback: Vec<TraktSyncPlayback> = self
            .playback
            .iter()
            .filter(|item| keep(item))
            .cloned()
            .chain(added)
            .collect();
        Self {
            playback: playback.into(),
            ..self.clone()
        }
    }

    /// `withHistoryAdded`: one more play, and the paused playback of the same items goes.
    fn with_history_added(
        &self,
        movies: &[TraktSyncMedia],
        shows: &[TraktReceiptShow],
        watched_at_ms: i64,
    ) -> Self {
        let latest = |current: Option<i64>| Some(current.unwrap_or(0).max(watched_at_ms));
        let mut next = self.clone();
        if !movies.is_empty() {
            let mut watched = self.watched_movies.to_vec();
            for media in movies {
                match watched
                    .iter_mut()
                    .find(|movie| movie.media.ids.matches(&media.ids))
                {
                    Some(movie) => {
                        movie.plays += 1;
                        movie.last_watched_at_ms = latest(movie.last_watched_at_ms);
                    }
                    None => watched.push(TraktSyncMovie {
                        media: media.clone(),
                        plays: 1,
                        last_watched_at_ms: Some(watched_at_ms),
                    }),
                }
            }
            next.watched_movies = watched.into();
        }
        if !shows.is_empty() {
            let mut watched = self.watched_shows.to_vec();
            for change in shows {
                let index = watched
                    .iter()
                    .position(|show| show.media.ids.matches(&change.media.ids))
                    .unwrap_or_else(|| {
                        watched.push(TraktSyncShow {
                            media: change.media.clone(),
                            ..TraktSyncShow::default()
                        });
                        watched.len() - 1
                    });
                let show = &mut watched[index];
                let mut episodes: BTreeMap<(i32, i32), TraktSyncEpisode> = std::mem::take(&mut show.episodes)
                    .into_iter()
                    .map(|episode| ((episode.season, episode.number), episode))
                    .collect();
                for key in &change.episodes {
                    let episode = episodes.entry(*key).or_insert(TraktSyncEpisode {
                        season: key.0,
                        number: key.1,
                        plays: 0,
                        last_watched_at_ms: None,
                    });
                    episode.plays += 1;
                    episode.last_watched_at_ms = latest(episode.last_watched_at_ms);
                }
                show.plays += change.episodes.len() as i32;
                show.last_watched_at_ms = latest(show.last_watched_at_ms);
                show.episodes = episodes.into_values().collect();
            }
            next.watched_shows = watched.into();
        }
        let watched_now = |item: &TraktSyncPlayback| {
            let movie = item
                .movie
                .as_ref()
                .is_some_and(|movie| movies.iter().any(|media| movie.ids.matches(&media.ids)));
            let episode = item
                .show
                .as_ref()
                .zip(item.episode.as_ref())
                .is_some_and(|(show, episode)| {
                    shows.iter().any(|change| {
                        show.ids.matches(&change.media.ids)
                            && change.episodes.contains(&(episode.season, episode.number))
                    })
                });
            movie || episode
        };
        if self.playback.iter().any(watched_now) {
            next.playback = self
                .playback
                .iter()
                .filter(|item| !watched_now(item))
                .cloned()
                .collect::<Vec<_>>()
                .into();
        }
        next
    }

    /// `withHistoryRemoved`: a show without episodes left goes.
    fn with_history_removed(&self, movies: &[TraktSyncIds], shows: &[TraktReceiptShow]) -> Self {
        let kept_movies: Vec<TraktSyncMovie> = self
            .watched_movies
            .iter()
            .filter(|movie| !movies.iter().any(|ids| movie.media.ids.matches(ids)))
            .cloned()
            .collect();
        let kept_shows: Vec<TraktSyncShow> = self
            .watched_shows
            .iter()
            .filter_map(|show| {
                let removed: HashSet<(i32, i32)> = shows
                    .iter()
                    .filter(|change| show.media.ids.matches(&change.media.ids))
                    .flat_map(|change| change.episodes.iter().copied())
                    .collect();
                if removed.is_empty() {
                    return Some(show.clone());
                }
                let episodes: Vec<TraktSyncEpisode> = show
                    .episodes
                    .iter()
                    .filter(|episode| !removed.contains(&(episode.season, episode.number)))
                    .cloned()
                    .collect();
                (!episodes.is_empty()).then(|| TraktSyncShow {
                    episodes,
                    ..show.clone()
                })
            })
            .collect();
        Self {
            watched_movies: kept_movies.into(),
            watched_shows: kept_shows.into(),
            ..self.clone()
        }
    }
}

/// `isSameItem`.
fn is_same_item(item: &TraktSyncPlayback, other: &TraktSyncPlayback) -> bool {
    if let (Some(movie), Some(other)) = (&item.movie, &other.movie) {
        return movie.ids.matches(&other.ids);
    }
    let (Some(show), Some(other_show)) = (&item.show, &other.show) else {
        return false;
    };
    let number = |playback: &TraktSyncPlayback| {
        playback
            .episode
            .as_ref()
            .map(|episode| (episode.season, episode.number))
    };
    show.ids.matches(&other_show.ids) && number(item) == number(other)
}

#[cfg(test)]
#[path = "receipt_tests.rs"]
mod tests;
