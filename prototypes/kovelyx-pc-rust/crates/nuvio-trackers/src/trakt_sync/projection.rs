//! `TraktSnapshotProjection.kt`: what the app reads from a snapshot (Continue Watching rows,
//! next-up seeds, the watched history and the ids of each show).

use std::collections::{BTreeSet, HashMap, HashSet};

use indexmap::{IndexMap, IndexSet};

use super::models::{
    TraktSyncEpisode, TraktSyncIds, TraktSyncMovie, TraktSyncPlayback, TraktSyncShow, TraktSyncSnapshot,
    filled,
};
use crate::progress::{
    SOURCE_TRAKT_HISTORY, SOURCE_TRAKT_SHOW_PROGRESS, WatchProgressEntry, build_playback_video_id,
};
use crate::trakt_episode_mapping::EpisodeMappingEntry;
use crate::trakt_ids::parse_trakt_content_ids;
use crate::trakt_progress::SOURCE_TRAKT_PLAYBACK;
use crate::trakt_watched::{
    TraktWatchedProjection, TraktWatchedProjectionCandidate, ambiguous_trakt_watched_show_ids,
    build_trakt_watched_projection, trakt_watched_content_ids,
};
use crate::watched::{WatchedItem, watched_item_key};

/// `AMBIGUOUS_SIBLING`: the only sibling of an id two shows share.
pub const AMBIGUOUS_SIBLING: &str = "__ambiguous__";
/// `TRAKT_PLAYBACK_COMPLETION_PERCENT`.
const PLAYBACK_COMPLETION_PERCENT: f32 = 90.0;

/// `(season, number)`.
pub type EpisodeNumber = (i32, i32);
/// The episodes of a show the addon numbers differently, by their Trakt number.
pub type AddonNumbers = HashMap<EpisodeNumber, EpisodeMappingEntry>;
/// [`AddonNumbers`] by every id of the show (`TraktWatchedEpisodeMappings.remapped`).
pub type RemappedShows = HashMap<String, std::sync::Arc<AddonNumbers>>;

type Siblings = HashMap<String, HashSet<String>>;
type EpisodesByKey = HashMap<String, BTreeSet<EpisodeNumber>>;

/// `TraktSnapshotProjection`.
#[derive(Debug, Clone, Default)]
pub struct TraktSnapshotProjection {
    pub progress: Vec<WatchProgressEntry>,
    pub watched_items: Vec<WatchedItem>,
    pub extra_watched_keys: BTreeSet<String>,
    pub watched_movie_ids: HashSet<String>,
    pub watched_show_episodes: EpisodesByKey,
    pub show_id_siblings: Siblings,
    recent_next_up: Vec<WatchProgressEntry>,
    furthest_next_up: Vec<WatchProgressEntry>,
    dropped_keys: HashSet<String>,
    watched_candidates: Vec<TraktWatchedProjectionCandidate>,
    history: Vec<WatchProgressEntry>,
}

impl TraktSnapshotProjection {
    /// `create`.
    pub fn create(snapshot: &TraktSyncSnapshot) -> Self {
        let mut siblings = Siblings::new();
        for show in snapshot.watched_shows.iter() {
            let keys = show_keys(&show.media.ids);
            if keys.len() <= 1 {
                continue;
            }
            for key in &keys {
                let own = match siblings.contains_key(key) {
                    true => HashSet::from([AMBIGUOUS_SIBLING.to_owned()]),
                    false => keys.iter().filter(|other| *other != key).cloned().collect(),
                };
                siblings.insert(key.clone(), own);
            }
        }
        let is_ambiguous = |key: &String| {
            siblings
                .get(key)
                .is_some_and(|siblings| siblings.contains(AMBIGUOUS_SIBLING))
        };

        let mut watched_show_episodes = EpisodesByKey::new();
        for show in snapshot.watched_shows.iter() {
            let episodes: BTreeSet<EpisodeNumber> = show
                .counted_episodes()
                .map(|episode| (episode.season, episode.number))
                .collect();
            if episodes.is_empty() {
                continue;
            }
            for key in show_keys(&show.media.ids) {
                if !is_ambiguous(&key) {
                    watched_show_episodes
                        .entry(key)
                        .or_default()
                        .extend(episodes.iter().copied());
                }
            }
        }

        let dropped_keys: HashSet<String> = snapshot
            .dropped_shows
            .iter()
            .flat_map(|show| show_keys(&show.ids))
            .collect();
        let watched_movies: Vec<&TraktSyncMovie> = snapshot
            .watched_movies
            .iter()
            .filter(|movie| movie.plays > 0)
            .collect();
        let watched_movie_ids: HashSet<String> = watched_movies
            .iter()
            .flat_map(|movie| movie_keys(&movie.media.ids))
            .collect();

        let visible: Vec<&TraktSyncShow> = snapshot
            .watched_shows
            .iter()
            .filter(|show| {
                !show_keys(&show.media.ids)
                    .iter()
                    .any(|key| dropped_keys.contains(key))
            })
            .collect();
        let next_up = |furthest: bool| {
            newest_first(
                visible
                    .iter()
                    .filter_map(|show| next_up_seed(show, furthest, &siblings))
                    .collect(),
            )
        };
        let recent_next_up = next_up(false);
        let furthest_next_up = next_up(true);

        let history: Vec<WatchProgressEntry> = visible
            .iter()
            .filter_map(|show| latest_watched_episode(show))
            .collect();
        let watched_candidates = watched_candidates(&watched_movies, &snapshot.watched_shows);
        let watched = watched_projection(&watched_candidates);
        let mut projection = Self {
            progress: Vec::new(),
            watched_items: watched.items,
            extra_watched_keys: watched.extra_watched_keys,
            watched_movie_ids,
            watched_show_episodes,
            show_id_siblings: siblings,
            recent_next_up,
            furthest_next_up,
            dropped_keys,
            watched_candidates,
            history,
        };
        projection.progress = projection.merged_progress(snapshot);
        projection
    }

    /// `withUpdatedPlayback`: only the playback changed since this projection.
    pub fn with_updated_playback(&self, snapshot: &TraktSyncSnapshot) -> Self {
        Self {
            progress: self.merged_progress(snapshot),
            ..self.clone()
        }
    }

    /// `watchedInAddonNumbering`.
    pub fn watched_in_addon_numbering(&self, mappings: &RemappedShows) -> TraktWatchedProjection {
        if mappings.is_empty() {
            return TraktWatchedProjection {
                items: self.watched_items.clone(),
                extra_watched_keys: self.extra_watched_keys.clone(),
            };
        }
        let candidates: Vec<TraktWatchedProjectionCandidate> = self
            .watched_candidates
            .iter()
            .map(|candidate| candidate_in_addon_numbering(candidate, mappings))
            .collect();
        watched_projection(&candidates)
    }

    /// `watchedShowKeys`: the ids of a watched show and its watched episodes, specials included.
    pub fn watched_show_keys(&self, content_id: &str) -> Option<(BTreeSet<String>, BTreeSet<EpisodeNumber>)> {
        let key = content_id.trim();
        let mut keys = BTreeSet::new();
        for found in [key.to_owned(), canonical_content_id(key)] {
            if !self.watched_show_episodes.contains_key(&found) {
                continue;
            }
            if let Some(siblings) = self.show_id_siblings.get(&found) {
                keys.extend(siblings.iter().filter(|id| *id != AMBIGUOUS_SIBLING).cloned());
            }
            keys.insert(found);
        }
        if keys.is_empty() {
            return None;
        }
        let episodes = self
            .watched_candidates
            .iter()
            .filter(|candidate| candidate.content_ids.iter().any(|id| keys.contains(id)))
            .filter_map(|candidate| candidate.item.season.zip(candidate.item.episode))
            .collect();
        Some((keys, episodes))
    }

    /// `nextUp`.
    pub fn next_up(&self, prefer_furthest_episode: bool) -> &[WatchProgressEntry] {
        if prefer_furthest_episode {
            &self.furthest_next_up
        } else {
            &self.recent_next_up
        }
    }

    /// `isHidden`: a dropped show, by any of its ids.
    pub fn is_hidden(&self, content_id: &str) -> bool {
        if self.dropped_keys.is_empty() {
            return false;
        }
        let key = content_id.trim();
        self.dropped_keys.contains(key)
            || self.dropped_keys.contains(&canonical_content_id(key))
            || self
                .show_id_siblings
                .get(key)
                .is_some_and(|siblings| siblings.iter().any(|id| self.dropped_keys.contains(id)))
    }

    /// The ids of the dropped shows.
    pub fn dropped_keys(&self) -> &HashSet<String> {
        &self.dropped_keys
    }

    /// Rows held, for the diagnostics.
    pub fn entry_count(&self) -> usize {
        self.progress.len() + self.watched_candidates.len() + self.recent_next_up.len() * 2
    }

    /// `mergedProgress`: the paused playbacks over one watched row per show, newest first.
    fn merged_progress(&self, snapshot: &TraktSyncSnapshot) -> Vec<WatchProgressEntry> {
        let playback: Vec<WatchProgressEntry> = snapshot.playback.iter().filter_map(playback_entry).collect();
        let merged = merge_progress(&self.history, playback)
            .into_iter()
            .filter(|entry| entry.source != SOURCE_TRAKT_PLAYBACK || !self.is_known_watched_playback(entry))
            .filter(|entry| !self.dropped_keys.contains(&entry.parent_meta_id))
            .collect();
        newest_first(merged)
    }

    /// `isKnownWatchedPlayback`: a finished playback of something Trakt already lists as watched.
    fn is_known_watched_playback(&self, entry: &WatchProgressEntry) -> bool {
        if !entry.is_completed {
            return false;
        }
        let keys = self.lookup_keys(entry);
        if entry.content_type == "movie" {
            return keys.iter().any(|key| self.watched_movie_ids.contains(key));
        }
        let Some(number) = entry.season_number.zip(entry.episode_number) else {
            return false;
        };
        keys.iter().any(|key| {
            self.watched_show_episodes
                .get(key)
                .is_some_and(|episodes| episodes.contains(&number))
        })
    }

    /// `lookupKeys`: the id, its canonical form and the other ids of the show.
    fn lookup_keys(&self, entry: &WatchProgressEntry) -> HashSet<String> {
        let id = entry.parent_meta_id.trim();
        let mut keys = HashSet::new();
        if id.is_empty() {
            return keys;
        }
        for key in [id.to_owned(), canonical_content_id(id)] {
            if let Some(siblings) = self.show_id_siblings.get(&key)
                && !siblings.contains(AMBIGUOUS_SIBLING)
            {
                keys.extend(siblings.iter().cloned());
            }
            keys.insert(key);
        }
        keys.retain(|key| !key.trim().is_empty());
        keys
    }
}

/// `sortedByDescending(lastUpdatedEpochMs)`.
fn newest_first(mut entries: Vec<WatchProgressEntry>) -> Vec<WatchProgressEntry> {
    entries.sort_by_key(|entry| std::cmp::Reverse(entry.last_updated_epoch_ms));
    entries
}

/// `traktCanonicalContentId`.
pub fn canonical_content_id(content_id: &str) -> String {
    let parsed = parse_trakt_content_ids(content_id);
    content_id_of(filled(&parsed.imdb), parsed.tmdb, parsed.trakt)
        .unwrap_or_else(|| content_id.trim().to_owned())
}

fn content_id_of(imdb: Option<&str>, tmdb: Option<i64>, trakt: Option<i64>) -> Option<String> {
    imdb.map(str::to_owned)
        .or_else(|| tmdb.map(|tmdb| format!("tmdb:{tmdb}")))
        .or_else(|| trakt.map(|trakt| format!("trakt:{trakt}")))
}

/// `contentId`, `None` where upstream answers an empty text.
fn content_id(ids: &TraktSyncIds) -> Option<String> {
    content_id_of(filled(&ids.imdb), ids.tmdb, ids.trakt)
}

/// `showKeys`.
fn show_keys(ids: &TraktSyncIds) -> Vec<String> {
    filled(&ids.imdb)
        .map(str::to_owned)
        .into_iter()
        .chain(ids.tmdb.map(|tmdb| format!("tmdb:{tmdb}")))
        .chain(ids.trakt.map(|trakt| format!("trakt:{trakt}")))
        .collect()
}

/// `movieKeys`.
fn movie_keys(ids: &TraktSyncIds) -> Vec<String> {
    let mut keys = show_keys(ids);
    keys.extend(filled(&ids.slug).map(str::to_owned));
    keys
}

/// `traktProgressKey`.
fn progress_key(entry: &WatchProgressEntry) -> String {
    match entry.season_number.zip(entry.episode_number) {
        Some((season, episode)) => format!("{}_s{season}e{episode}", entry.parent_meta_id),
        None => entry.parent_meta_id.clone(),
    }
}

/// `watchedCandidates`: every watched movie and episode with all the ids it answers to.
fn watched_candidates(
    movies: &[&TraktSyncMovie],
    shows: &[TraktSyncShow],
) -> Vec<TraktWatchedProjectionCandidate> {
    let mut candidates = Vec::new();
    for movie in movies {
        let content_ids = trakt_watched_content_ids(&movie.media.ids);
        let Some(id) = content_ids.first().cloned() else {
            continue;
        };
        let name = movie.media.title.clone().unwrap_or_else(|| id.clone());
        candidates.push(TraktWatchedProjectionCandidate {
            item: WatchedItem {
                marked_at_epoch_ms: movie.last_watched_at_ms.unwrap_or(0),
                ..WatchedItem::new(&id, "movie", &name, None, None)
            },
            content_ids,
        });
    }
    let show_ids: Vec<Vec<String>> = shows
        .iter()
        .map(|show| trakt_watched_content_ids(&show.media.ids))
        .collect();
    let ambiguous = ambiguous_trakt_watched_show_ids(&show_ids);
    for (show, content_ids) in shows.iter().zip(show_ids) {
        let content_ids: Vec<String> = content_ids
            .into_iter()
            .filter(|id| !ambiguous.contains(id))
            .collect();
        let Some(id) = content_ids.first().cloned() else {
            continue;
        };
        let name = show.media.title.clone().unwrap_or_else(|| id.clone());
        for episode in show
            .episodes
            .iter()
            .filter(|episode| show.counts_since_reset(episode))
        {
            candidates.push(TraktWatchedProjectionCandidate {
                item: WatchedItem {
                    marked_at_epoch_ms: episode
                        .last_watched_at_ms
                        .or(show.last_watched_at_ms)
                        .unwrap_or(0),
                    ..WatchedItem::new(&id, "series", &name, Some(episode.season), Some(episode.number))
                },
                content_ids: content_ids.clone(),
            });
        }
    }
    candidates
}

/// `watchedProjection`: the items and every key they answer to, their own included.
fn watched_projection(candidates: &[TraktWatchedProjectionCandidate]) -> TraktWatchedProjection {
    let mut projection = build_trakt_watched_projection(candidates);
    projection.extra_watched_keys.extend(
        projection
            .items
            .iter()
            .map(|item| watched_item_key(&item.kind, &item.id, item.season, item.episode)),
    );
    projection
}

/// `TraktWatchedProjectionCandidate.inAddonNumbering`.
fn candidate_in_addon_numbering(
    candidate: &TraktWatchedProjectionCandidate,
    mappings: &RemappedShows,
) -> TraktWatchedProjectionCandidate {
    let item = &candidate.item;
    let Some(addon) = item.season.zip(item.episode).and_then(|number| {
        candidate
            .content_ids
            .iter()
            .find_map(|id| mappings.get(id))?
            .get(&number)
    }) else {
        return candidate.clone();
    };
    TraktWatchedProjectionCandidate {
        item: WatchedItem {
            season: Some(addon.season),
            episode: Some(addon.episode),
            video_id: Some(filled(&addon.video_id).map_or_else(
                || build_playback_video_id(&item.id, Some(addon.season), Some(addon.episode), None),
                str::to_owned,
            )),
            ..item.clone()
        },
        content_ids: candidate.content_ids.clone(),
    }
}

/// `mergeProgress`: an unfinished playback replaces the watched row of the same episode when it
/// is not older; a finished one never does.
fn merge_progress(
    history: &[WatchProgressEntry],
    playback: Vec<WatchProgressEntry>,
) -> Vec<WatchProgressEntry> {
    let mut merged: IndexMap<String, WatchProgressEntry> = IndexMap::new();
    for entry in newest_first(history.to_vec()) {
        merged.insert(progress_key(&entry), entry);
    }
    for entry in newest_first(playback) {
        let key = progress_key(&entry);
        let replaces = merged.get(&key).is_none_or(|existing| {
            !entry.is_completed && entry.last_updated_epoch_ms >= existing.last_updated_epoch_ms - 1_000
        });
        if replaces {
            merged.insert(key, entry);
        }
    }
    let history_keys: IndexSet<String> = history
        .iter()
        .filter(|entry| entry.season_number.is_some() && entry.episode_number.is_some())
        .map(progress_key)
        .collect();
    merged.retain(|key, entry| {
        !(entry.source == SOURCE_TRAKT_PLAYBACK
            && entry.is_completed
            && entry.season_number.is_some()
            && entry.episode_number.is_some()
            && history_keys.contains(key))
    });
    merged.into_values().collect()
}

/// `maxWithOrNull`: the first of equal maxima.
fn best_episode<K: Ord>(
    show: &TraktSyncShow,
    rank: impl Fn(&TraktSyncEpisode) -> K,
) -> Option<&TraktSyncEpisode> {
    show.counted_episodes().reduce(|best, candidate| {
        if rank(candidate) > rank(best) {
            candidate
        } else {
            best
        }
    })
}

fn latest_rank(episode: &TraktSyncEpisode) -> (i64, i32, i32) {
    (
        episode.last_watched_at_ms.unwrap_or(0),
        episode.season,
        episode.number,
    )
}

/// `nextUpSeed`: an IMDb id two shows share seeds under the TMDB id.
fn next_up_seed(show: &TraktSyncShow, furthest: bool, siblings: &Siblings) -> Option<WatchProgressEntry> {
    let own = content_id(&show.media.ids)?;
    let episode = if furthest {
        best_episode(show, |episode| {
            (
                episode.season,
                episode.number,
                episode.last_watched_at_ms.unwrap_or(0),
            )
        })
    } else {
        best_episode(show, latest_rank)
    }?;
    let shared = own.starts_with("tt")
        && siblings
            .get(&own)
            .is_some_and(|siblings| siblings.contains(AMBIGUOUS_SIBLING));
    let seed = match show.media.ids.tmdb {
        Some(tmdb) if shared => format!("tmdb:{tmdb}"),
        _ => own,
    };
    Some(completed_episode_entry(
        &seed,
        show,
        episode,
        SOURCE_TRAKT_SHOW_PROGRESS,
    ))
}

/// `latestWatchedEpisode`.
fn latest_watched_episode(show: &TraktSyncShow) -> Option<WatchProgressEntry> {
    let id = content_id(&show.media.ids)?;
    let episode = best_episode(show, latest_rank)?;
    Some(completed_episode_entry(&id, show, episode, SOURCE_TRAKT_HISTORY))
}

/// `completedEpisodeEntry`.
fn completed_episode_entry(
    content_id: &str,
    show: &TraktSyncShow,
    episode: &TraktSyncEpisode,
    source: &str,
) -> WatchProgressEntry {
    let video_id = build_playback_video_id(content_id, Some(episode.season), Some(episode.number), None);
    let title = show.media.title.as_deref().unwrap_or(content_id);
    let mut entry = WatchProgressEntry::new("series", content_id, "series", &video_id, title);
    entry.season_number = Some(episode.season);
    entry.episode_number = Some(episode.number);
    entry.last_position_ms = 1;
    entry.duration_ms = 1;
    entry.last_updated_epoch_ms = episode
        .last_watched_at_ms
        .or(show.last_watched_at_ms)
        .unwrap_or(0);
    entry.is_completed = true;
    entry.progress_percent = Some(100.0);
    entry.source = source.to_owned();
    entry
}

/// `TraktSyncPlayback.toProgressEntry`.
fn playback_entry(playback: &TraktSyncPlayback) -> Option<WatchProgressEntry> {
    if playback.progress <= 0.0 {
        return None;
    }
    let mut entry = if let Some(movie) = &playback.movie {
        let id = content_id(&movie.ids)?;
        WatchProgressEntry::new("movie", &id, "movie", &id, movie.title.as_deref().unwrap_or(&id))
    } else {
        let show = playback.show.as_ref()?;
        let episode = playback.episode.as_ref()?;
        let id = content_id(&show.ids)?;
        let fallback = episode.trakt_id.map(|trakt| format!("trakt:{trakt}"));
        let video_id = build_playback_video_id(
            &id,
            Some(episode.season),
            Some(episode.number),
            fallback.as_deref(),
        );
        let title = show.title.as_deref().unwrap_or(&id);
        let mut entry = WatchProgressEntry::new("series", &id, "series", &video_id, title);
        entry.season_number = Some(episode.season);
        entry.episode_number = Some(episode.number);
        entry.episode_title = episode.title.clone();
        entry
    };
    entry.last_position_ms = 0;
    entry.duration_ms = 0;
    entry.last_updated_epoch_ms = playback.paused_at_ms;
    entry.is_completed = playback.progress >= PLAYBACK_COMPLETION_PERCENT;
    entry.progress_percent = Some(playback.progress);
    entry.source = SOURCE_TRAKT_PLAYBACK.to_owned();
    Some(entry)
}

/// `WatchProgressEntry.inAddonNumbering` (`TraktTrackingProgressProvider.kt`).
pub fn entry_in_addon_numbering(
    entry: &WatchProgressEntry,
    addon: &EpisodeMappingEntry,
) -> WatchProgressEntry {
    let mut mapped = entry.clone();
    mapped.season_number = Some(addon.season);
    mapped.episode_number = Some(addon.episode);
    mapped.video_id = filled(&addon.video_id).map_or_else(
        || {
            build_playback_video_id(
                &entry.parent_meta_id,
                Some(addon.season),
                Some(addon.episode),
                Some(&entry.video_id),
            )
        },
        str::to_owned,
    );
    mapped.episode_title = addon.title.clone().or_else(|| entry.episode_title.clone());
    mapped
}

#[cfg(test)]
#[path = "projection_tests.rs"]
mod tests;
