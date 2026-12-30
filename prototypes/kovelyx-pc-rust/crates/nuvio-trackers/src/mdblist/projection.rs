//! `MdbListProgressProjection.kt` and the `MdbListEpisodeMapping` class of
//! `MdbListEpisodeMappingService.kt` at `upstream/Dev` @ `3bc13a527`: the progress, next-up
//! seeds, watched items and hidden shows read from a sync snapshot, and the episode numbering
//! between an addon and MDBList (TMDB).

use super::http::MdbListError;
use super::sync::{
    MdbListIds, MdbListItemType, MdbListMedia, MdbListMediaIndex, MdbListSyncSnapshot, MdbListWatchedRecord,
    mdblist_timestamp,
};
use crate::progress::{SOURCE_MDBLIST_PLAYBACK, WatchProgressEntry, build_playback_video_id};
use crate::tracking_media::{TrackingExternalIds, parse_tracking_external_ids};
use crate::trakt_episode_mapping::EpisodeMappingEntry;
use crate::watched::{WatchedItem, watched_item_keys};
use indexmap::{IndexMap, IndexSet};
use regex::Regex;
use std::collections::{BTreeSet, HashMap};
use std::sync::LazyLock;

/// `COMPLETION_PERCENT`.
pub const COMPLETION_PERCENT: f32 = 80.0;
pub const TRACKING_PROVIDER_ID: &str = "mdblist";

static IMDB_ID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^tt[0-9]+$").expect("regex"));
static SOURCE_ID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z0-9_-]+$").expect("regex"));

/// `TrackingExternalIds.toMdbListIds`.
pub fn to_mdblist_ids(ids: &TrackingExternalIds) -> Option<MdbListIds> {
    let converted = MdbListIds {
        imdb: ids.imdb.clone().filter(|imdb| IMDB_ID.is_match(imdb)),
        tmdb: ids.tmdb.filter(|id| *id > 0),
        tvdb: ids
            .tvdb
            .as_deref()
            .and_then(|id| id.parse::<i64>().ok())
            .filter(|id| *id > 0),
        trakt: ids.trakt.filter(|id| *id > 0),
        mdblist: ids.mdblist.clone().filter(|id| !id.trim().is_empty()),
    };
    (!converted.aliases().is_empty()).then_some(converted)
}

/// `MdbListMedia.sourceUrl`.
pub fn source_url(media: &MdbListMedia, kind: MdbListItemType) -> Option<String> {
    let id = media.ids.mdblist.as_deref().filter(|id| SOURCE_ID.is_match(id))?;
    let path = if kind == MdbListItemType::Movie {
        "movie"
    } else {
        "show"
    };
    Some(format!("https://mdblist.com/{path}/{id}"))
}

/// The provider item id of `media` (`mdblist:<id>`).
fn provider_item_id(media: &MdbListMedia) -> Option<String> {
    media.ids.mdblist.as_ref().map(|id| format!("mdblist:{id}"))
}

/// `MdbListProgressProjection`.
pub struct MdbListProgressProjection {
    media_index: MdbListMediaIndex,
    dropped_by_id: IndexMap<String, Vec<Option<i32>>>,
    watched_records: Vec<MdbListWatchedRecord>,
    pub watched_items: Vec<WatchedItem>,
    pub watched_keys: IndexSet<String>,
    pub hidden_content_ids: IndexSet<String>,
    pub show_id_siblings: HashMap<String, IndexSet<String>>,
    pub progress: Vec<WatchProgressEntry>,
    pub next_up_seeds: Vec<WatchProgressEntry>,
}

struct RecordEpisode {
    season: Option<i32>,
    episode: Option<i32>,
    video_id: Option<String>,
}

impl MdbListProgressProjection {
    /// `MdbListProgressProjection.Empty`.
    pub fn empty() -> Self {
        Self::new(&MdbListSyncSnapshot::new(0)).expect("empty projection")
    }

    pub fn new(snapshot: &MdbListSyncSnapshot) -> Result<Self, MdbListError> {
        let media_index = MdbListMediaIndex::new(snapshot);
        let mut dropped_by_id: IndexMap<String, Vec<Option<i32>>> = IndexMap::new();
        for record in &snapshot.dropped {
            for alias in media_index
                .resolve(MdbListItemType::Show, &record.ids)
                .ids
                .aliases()
            {
                dropped_by_id.entry(alias).or_default().push(record.season);
            }
        }
        let history_by_key: HashMap<String, &MdbListWatchedRecord> = snapshot
            .watched
            .iter()
            .map(|record| (record.key(), record))
            .collect();
        let watched_records = snapshot
            .watched
            .iter()
            .filter(|record| matches!(record.kind, MdbListItemType::Movie | MdbListItemType::Episode))
            .cloned()
            .collect::<Vec<_>>();
        let hidden_content_ids = dropped_by_id
            .iter()
            .filter(|(_, seasons)| seasons.contains(&None))
            .map(|(id, _)| id.clone())
            .collect();
        let mut show_id_siblings = HashMap::new();
        let show_aliases = snapshot
            .watched
            .iter()
            .filter(|record| record.kind != MdbListItemType::Movie)
            .map(|record| record.media.ids.aliases())
            .chain(
                snapshot
                    .playback
                    .iter()
                    .filter(|session| session.kind != MdbListItemType::Movie)
                    .map(|session| session.media.ids.aliases()),
            );
        for aliases in show_aliases {
            for alias in &aliases {
                show_id_siblings.insert(alias.clone(), aliases.clone());
            }
        }
        let mut projection = Self {
            media_index,
            dropped_by_id,
            watched_records,
            watched_items: Vec::new(),
            watched_keys: IndexSet::new(),
            hidden_content_ids,
            show_id_siblings,
            progress: Vec::new(),
            next_up_seeds: Vec::new(),
        };

        let mut entries = Vec::new();
        for session in &snapshot.playback {
            let key = format!(
                "{}:{}:{}:{}",
                session.kind.name(),
                session.media.ids.key(),
                session.season.unwrap_or(-1),
                session.episode.unwrap_or(-1)
            );
            let watched = history_by_key.get(&key);
            let newer = match watched {
                None => true,
                Some(watched) => {
                    mdblist_timestamp(&session.updated_at)? > mdblist_timestamp(&watched.watched_at)?
                }
            };
            // A paused row stays a resume point at any percentage; a watch arrives as history.
            if !projection.is_hidden(&session.media.ids.content_id(), session.season) && newer {
                entries.push(projection.entry(
                    session.kind,
                    &session.media,
                    session.season,
                    session.episode,
                    session.episode_title.clone(),
                    session.progress,
                    &session.updated_at,
                    session.runtime_minutes,
                    SOURCE_MDBLIST_PLAYBACK,
                )?);
            }
        }
        let mut latest: IndexMap<(String, Option<i32>, Option<i32>), WatchProgressEntry> = IndexMap::new();
        for entry in entries {
            let key = (
                entry.parent_meta_id.clone(),
                entry.season_number,
                entry.episode_number,
            );
            match latest.get_mut(&key) {
                Some(current) if entry.last_updated_epoch_ms > current.last_updated_epoch_ms => {
                    *current = entry
                }
                Some(_) => {}
                None => {
                    latest.insert(key, entry);
                }
            }
        }
        let mut progress = latest.into_values().collect::<Vec<_>>();
        progress.sort_by_key(|entry| std::cmp::Reverse(entry.last_updated_epoch_ms));
        projection.progress = progress;

        let mut seeds = Vec::new();
        for record in &snapshot.watched {
            if record.kind == MdbListItemType::Episode
                && record.season.is_some_and(|season| season > 0)
                && !projection.is_hidden(&record.media.ids.content_id(), None)
            {
                seeds.push(projection.entry(
                    record.kind,
                    &record.media,
                    record.season,
                    record.episode,
                    record.episode_title.clone(),
                    100.0,
                    &record.watched_at,
                    None,
                    "mdblist_history",
                )?);
            }
        }
        projection.next_up_seeds = seeds;
        projection.watched_items = projection.watched_items_with(&|_| None)?;
        projection.watched_keys = projection.watched_keys_with(&|_| None);
        Ok(projection)
    }

    /// `isHidden`: the whole show, or `season`, was dropped.
    pub fn is_hidden(&self, content_id: &str, season: Option<i32>) -> bool {
        self.dropped_by_id.get(content_id).is_some_and(|seasons| {
            seasons
                .iter()
                .any(|dropped| dropped.is_none() || (season.is_some() && *dropped == season))
        })
    }

    /// `canonicalContentId`.
    pub fn canonical_content_id(&self, content_id: &str) -> Option<String> {
        let ids = to_mdblist_ids(&parse_tracking_external_ids(Some(content_id)))?;
        let resolved = self.media_index.resolve(MdbListItemType::Show, &ids);
        resolved.ids.key_opt()?;
        Some(resolved.ids.content_id())
    }

    /// `tmdbShowId`.
    pub fn tmdb_show_id(&self, content_id: &str) -> Option<i64> {
        let ids = to_mdblist_ids(&parse_tracking_external_ids(Some(content_id)))?;
        self.media_index.resolve(MdbListItemType::Show, &ids).ids.tmdb
    }

    /// `watchedItems(mappingFor)`: watched movies and episodes, the episodes of remapped shows in
    /// the addon's numbering; episodes the addon does not list are left out.
    pub fn watched_items_with<'m>(
        &self,
        mapping_for: &dyn Fn(&str) -> Option<&'m MdbListEpisodeMapping>,
    ) -> Result<Vec<WatchedItem>, MdbListError> {
        let mut items = Vec::new();
        for record in &self.watched_records {
            let Some(episode) = addon_episode(record, mapping_for) else {
                continue;
            };
            let content_id = record.media.ids.content_id();
            let mut item = WatchedItem::new(
                &content_id,
                record.kind.content_type(),
                record.media.title.as_deref().unwrap_or(&content_id),
                episode.season,
                episode.episode,
            );
            item.video_id = Some(episode.video_id.unwrap_or_else(|| {
                build_playback_video_id(&content_id, episode.season, episode.episode, None)
            }));
            item.marked_at_epoch_ms = mdblist_timestamp(&record.watched_at)?;
            item.poster = record.media.poster.clone();
            item.release_info = record.media.year.map(|year| year.to_string());
            item.tracking_provider_id = Some(TRACKING_PROVIDER_ID.into());
            item.tracking_provider_item_id = provider_item_id(&record.media);
            item.tracking_source_url = source_url(&record.media, record.kind);
            items.push(item);
        }
        items.sort_by_key(|item| std::cmp::Reverse(item.marked_at_epoch_ms));
        Ok(items)
    }

    /// `watchedKeys(mappingFor)`: the keys of every id the show is known by.
    pub fn watched_keys_with<'m>(
        &self,
        mapping_for: &dyn Fn(&str) -> Option<&'m MdbListEpisodeMapping>,
    ) -> IndexSet<String> {
        let mut keys = IndexSet::new();
        for record in &self.watched_records {
            let Some(episode) = addon_episode(record, mapping_for) else {
                continue;
            };
            for id in record.media.ids.aliases() {
                keys.extend(watched_item_keys(
                    record.kind.content_type(),
                    &id,
                    episode.season,
                    episode.episode,
                ));
            }
        }
        keys
    }

    #[allow(clippy::too_many_arguments)]
    fn entry(
        &self,
        kind: MdbListItemType,
        media: &MdbListMedia,
        season: Option<i32>,
        episode: Option<i32>,
        episode_title: Option<String>,
        percent: f32,
        timestamp: &str,
        runtime: Option<i32>,
        source: &str,
    ) -> Result<WatchProgressEntry, MdbListError> {
        // MDBList reports the runtime of a show as the total of the whole series, so it only
        // stands in for a movie's own runtime.
        let duration = i64::from(
            runtime
                .or(media.runtime_minutes.filter(|_| kind == MdbListItemType::Movie))
                .unwrap_or(0),
        ) * 60_000;
        let content_id = media.ids.content_id();
        let mut entry = WatchProgressEntry::new(
            kind.content_type(),
            &content_id,
            kind.content_type(),
            &build_playback_video_id(&content_id, season, episode, None),
            media.title.as_deref().unwrap_or(&content_id),
        );
        entry.poster = media.poster.clone();
        entry.background = media.backdrop.clone();
        entry.season_number = season;
        entry.episode_number = episode;
        entry.episode_title = episode_title;
        entry.last_position_ms = (duration as f64 * f64::from(percent) / 100.0) as i64;
        entry.duration_ms = duration;
        entry.last_updated_epoch_ms = mdblist_timestamp(timestamp)?;
        entry.progress_percent = Some(percent);
        entry.is_completed = source != SOURCE_MDBLIST_PLAYBACK && percent >= COMPLETION_PERCENT;
        entry.source = source.into();
        entry.tracking_provider_id = Some(TRACKING_PROVIDER_ID.into());
        entry.tracking_provider_item_id = provider_item_id(media);
        entry.tracking_source_url = source_url(media, kind);
        entry.excluded_next_up_seasons = self
            .dropped_by_id
            .get(&content_id)
            .map(|seasons| seasons.iter().flatten().copied().collect::<BTreeSet<_>>())
            .unwrap_or_default();
        Ok(entry)
    }
}

/// `addonEpisode`: specials are not remapped (both sides list them as season 0).
fn addon_episode<'m>(
    record: &MdbListWatchedRecord,
    mapping_for: &dyn Fn(&str) -> Option<&'m MdbListEpisodeMapping>,
) -> Option<RecordEpisode> {
    let same = || RecordEpisode {
        season: record.season,
        episode: record.episode,
        video_id: None,
    };
    let (Some(season), Some(episode)) = (record.season, record.episode) else {
        return Some(same());
    };
    if season == 0 {
        return Some(same());
    }
    let content_id = record.media.ids.content_id();
    let Some(mapping) = mapping_for(&content_id).filter(|mapping| mapping.remaps()) else {
        return Some(same());
    };
    mapping.to_addon(season, episode).map(|entry| RecordEpisode {
        season: Some(entry.season),
        episode: Some(entry.episode),
        video_id: entry.video_id.clone(),
    })
}

/// `MdbListEpisodeMapping`: episode numbering of one show, translated between the addon and
/// MDBList (TMDB).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MdbListEpisodeMapping {
    addon_by_tmdb: HashMap<(i32, i32), EpisodeMappingEntry>,
    tmdb_by_addon: HashMap<(i32, i32), EpisodeMappingEntry>,
    tmdb_by_video_id: HashMap<String, EpisodeMappingEntry>,
}

static NON_ALPHANUMERIC: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[^a-z0-9]+").expect("regex"));
static COLLAPSED_SPACES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+").expect("regex"));
static GENERIC_TITLE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(episode|ep|e) \d+$").expect("regex"));

impl MdbListEpisodeMapping {
    /// `Unchanged`.
    pub fn unchanged() -> Self {
        Self::default()
    }

    /// `remaps`: false when both sides split the show the same way.
    pub fn remaps(&self) -> bool {
        !self.addon_by_tmdb.is_empty() || !self.tmdb_by_addon.is_empty()
    }

    /// `toAddon`.
    pub fn to_addon(&self, season: i32, episode: i32) -> Option<&EpisodeMappingEntry> {
        self.addon_by_tmdb.get(&(season, episode))
    }

    /// `toTmdb`.
    pub fn to_tmdb(&self, season: i32, episode: i32, video_id: Option<&str>) -> Option<&EpisodeMappingEntry> {
        video_id
            .filter(|id| !id.trim().is_empty())
            .and_then(|id| self.tmdb_by_video_id.get(id))
            .or_else(|| self.tmdb_by_addon.get(&(season, episode)))
    }

    /// `between`.
    pub fn between(addon_episodes: &[EpisodeMappingEntry], tmdb_episodes: &[EpisodeMappingEntry]) -> Self {
        let addon = ordered(addon_episodes);
        let tmdb = ordered(tmdb_episodes);
        let tmdb_by_addon_episode = matched_in(&addon, &tmdb);
        let mut tmdb_by_video_id = HashMap::new();
        for (episode, matched) in &tmdb_by_addon_episode {
            if let Some(video_id) = &episode.video_id {
                tmdb_by_video_id.insert(video_id.clone(), matched.clone());
            }
        }
        Self {
            addon_by_tmdb: matched_in(&tmdb, &addon)
                .into_iter()
                .map(|(episode, matched)| ((episode.season, episode.episode), matched))
                .collect(),
            tmdb_by_addon: tmdb_by_addon_episode
                .into_iter()
                .map(|(episode, matched)| ((episode.season, episode.episode), matched))
                .collect(),
            tmdb_by_video_id,
        }
    }
}

fn ordered(episodes: &[EpisodeMappingEntry]) -> Vec<EpisodeMappingEntry> {
    let mut seen = std::collections::HashSet::new();
    let mut unique = episodes
        .iter()
        .filter(|episode| seen.insert((episode.season, episode.episode)))
        .cloned()
        .collect::<Vec<_>>();
    unique.sort_by_key(|episode| (episode.season, episode.episode));
    unique
}

/// `matchedIn`: each episode's match in `target`, by its title when exactly one target episode
/// has it, else by its position.
fn matched_in(
    episodes: &[EpisodeMappingEntry],
    target: &[EpisodeMappingEntry],
) -> Vec<(EpisodeMappingEntry, EpisodeMappingEntry)> {
    let mut target_by_title: HashMap<String, Vec<&EpisodeMappingEntry>> = HashMap::new();
    for episode in target {
        target_by_title
            .entry(normalized_title(episode.title.as_deref()))
            .or_default()
            .push(episode);
    }
    episodes
        .iter()
        .enumerate()
        .filter_map(|(index, episode)| {
            let title = normalized_title(episode.title.as_deref());
            let by_title = target_by_title
                .get(&title)
                .filter(|matches| matches.len() == 1)
                .map(|matches| matches[0])
                .filter(|_| is_useful_title(&title));
            let matched = by_title.or_else(|| target.get(index))?;
            Some((episode.clone(), matched.clone()))
        })
        .collect()
}

fn normalized_title(title: Option<&str>) -> String {
    let lower = title.unwrap_or("").to_lowercase();
    let spaced = NON_ALPHANUMERIC.replace_all(&lower, " ");
    COLLAPSED_SPACES.replace_all(spaced.trim(), " ").into_owned()
}

fn is_useful_title(title: &str) -> bool {
    !title.trim().is_empty() && !GENERIC_TITLE.is_match(title)
}

impl MdbListProgressProjection {
    /// Diagnostics only: entry count and approximate bytes of the in-memory projection.
    pub fn memory_stats(&self) -> (usize, usize) {
        fn json_len<T: serde::Serialize>(value: &T) -> usize {
            serde_json::to_vec(value).map(|bytes| bytes.len()).unwrap_or(0)
        }
        let entries = self.watched_records.len()
            + self.watched_items.len()
            + self.watched_keys.len()
            + self.hidden_content_ids.len()
            + self.show_id_siblings.len()
            + self.progress.len()
            + self.next_up_seeds.len();
        let bytes = json_len(&self.watched_records)
            + json_len(&self.watched_items)
            + json_len(&self.watched_keys)
            + json_len(&self.hidden_content_ids)
            + json_len(&self.show_id_siblings)
            + json_len(&self.progress)
            + json_len(&self.next_up_seeds)
            + json_len(&self.dropped_by_id);
        (entries, bytes)
    }
}

impl MdbListEpisodeMapping {
    /// Diagnostics only: entry count and approximate bytes of the episode mapping.
    pub fn memory_stats(&self) -> (usize, usize) {
        fn entry_bytes(entry: &EpisodeMappingEntry) -> usize {
            std::mem::size_of::<EpisodeMappingEntry>()
                + entry.title.as_ref().map_or(0, |title| title.len() + 24)
                + entry.video_id.as_ref().map_or(0, |id| id.len() + 24)
        }
        let entries = self.addon_by_tmdb.len() + self.tmdb_by_addon.len() + self.tmdb_by_video_id.len();
        let bytes = self
            .addon_by_tmdb
            .values()
            .map(|value| 16 + entry_bytes(value))
            .sum::<usize>()
            + self
                .tmdb_by_addon
                .values()
                .map(|value| 16 + entry_bytes(value))
                .sum::<usize>()
            + self
                .tmdb_by_video_id
                .iter()
                .map(|(key, value)| key.len() + 24 + entry_bytes(value))
                .sum::<usize>();
        (entries, bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::super::sync::test_support::*;
    use super::super::sync::{MdbListDroppedRecord, MdbListPlayback};
    use super::*;

    fn snapshot(
        watched: Vec<MdbListWatchedRecord>,
        playback: Vec<MdbListPlayback>,
        dropped: Vec<MdbListDroppedRecord>,
    ) -> MdbListSyncSnapshot {
        MdbListSyncSnapshot {
            watched,
            playback,
            dropped,
            ..MdbListSyncSnapshot::new(42)
        }
    }

    #[test]
    fn partial_playback_after_the_last_watch_is_progress() {
        let projection = MdbListProgressProjection::new(&snapshot(
            vec![movie(1)],
            vec![playback(40.0, "2026-09-07T00:00:00Z")],
            Vec::new(),
        ))
        .unwrap();

        let entry = &projection.progress[0];
        assert_eq!(projection.progress.len(), 1);
        assert_eq!(entry.parent_meta_id, "tt1");
        assert_eq!(entry.progress_percent, Some(40.0));
        assert_eq!(entry.source, "mdblist_playback");
        assert_eq!(entry.tracking_provider_id.as_deref(), Some("mdblist"));
    }

    #[test]
    fn playback_older_than_the_watch_is_not_progress() {
        let session = playback(40.0, "2026-09-05T00:00:00Z");
        let projection =
            MdbListProgressProjection::new(&snapshot(vec![movie(1)], vec![session], Vec::new())).unwrap();
        assert!(projection.progress.is_empty());
    }

    #[test]
    fn paused_progress_stays_resumable_at_any_percentage_until_the_watch_is_recorded() {
        for percent in [1.0, 79.99, 80.0, 86.0, 92.0, 99.0] {
            let projection = MdbListProgressProjection::new(&snapshot(
                Vec::new(),
                vec![playback(percent, TEST_TIME)],
                Vec::new(),
            ))
            .unwrap();
            let entry = &projection.progress[0];
            assert!(!entry.is_effectively_completed(), "{percent}");
            assert!(entry.is_resumable(), "{percent}");
        }
    }

    #[test]
    fn episode_without_its_own_runtime_does_not_take_the_runtime_of_the_whole_show() {
        let mut session = MdbListPlayback {
            kind: MdbListItemType::Episode,
            season: Some(1),
            episode: Some(6),
            ..playback(3.0, TEST_TIME)
        };
        session.media.runtime_minutes = Some(414);
        let duration = |session: &MdbListPlayback| {
            MdbListProgressProjection::new(&snapshot(Vec::new(), vec![session.clone()], Vec::new()))
                .unwrap()
                .progress[0]
                .duration_ms
        };
        assert_eq!(duration(&session), 0);
        session.runtime_minutes = Some(60);
        assert_eq!(duration(&session), 3_600_000);
        session.kind = MdbListItemType::Movie;
        session.runtime_minutes = None;
        assert_eq!(duration(&session), 414 * 60_000);
    }

    #[test]
    fn dropped_shows_hide_progress_and_seeds_and_dropped_seasons_are_excluded() {
        let show = MdbListDroppedRecord {
            ids: movie(1).media.ids,
            season: None,
        };
        let projection =
            MdbListProgressProjection::new(&snapshot(vec![episode(1, 2, TEST_TIME)], Vec::new(), vec![show]))
                .unwrap();
        assert!(projection.next_up_seeds.is_empty());
        assert!(projection.hidden_content_ids.contains("tt1"));

        let season = MdbListDroppedRecord {
            ids: movie(1).media.ids,
            season: Some(2),
        };
        let projection = MdbListProgressProjection::new(&snapshot(
            vec![episode(1, 2, TEST_TIME)],
            Vec::new(),
            vec![season],
        ))
        .unwrap();
        assert_eq!(projection.next_up_seeds.len(), 1);
        assert_eq!(
            projection.next_up_seeds[0].excluded_next_up_seasons,
            BTreeSet::from([2])
        );
        assert!(projection.is_hidden("tt1", Some(2)));
        assert!(!projection.is_hidden("tt1", Some(1)));
    }

    #[test]
    fn watched_items_and_keys_cover_every_alias() {
        let projection =
            MdbListProgressProjection::new(&snapshot(vec![movie(1)], Vec::new(), Vec::new())).unwrap();
        assert_eq!(projection.watched_items.len(), 1);
        assert_eq!(projection.watched_items[0].id, "tt1");
        assert!(projection.watched_keys.iter().any(|key| key.contains("tmdb:1")));
        assert_eq!(
            projection.canonical_content_id("tmdb:1").as_deref(),
            Some("tmdb:1")
        );
    }

    #[test]
    fn show_ids_resolve_through_known_episodes() {
        let projection =
            MdbListProgressProjection::new(&snapshot(vec![episode(1, 2, TEST_TIME)], Vec::new(), Vec::new()))
                .unwrap();
        assert_eq!(projection.canonical_content_id("tmdb:1").as_deref(), Some("tt1"));
        assert_eq!(projection.tmdb_show_id("tt1"), Some(1));
        assert!(projection.show_id_siblings["tmdb:1"].contains("tt1"));
    }

    fn entry(season: i32, episode: i32, title: &str) -> EpisodeMappingEntry {
        EpisodeMappingEntry {
            season,
            episode,
            title: Some(title.into()),
            video_id: None,
            aired_at_ms: None,
        }
    }

    #[test]
    fn episodes_match_by_unique_title_then_by_position() {
        let addon = vec![
            entry(1, 1, "Pilot"),
            entry(2, 1, "Return"),
            entry(2, 2, "Episode 2"),
        ];
        let tmdb = vec![
            entry(1, 1, "Pilot"),
            entry(1, 2, "Return"),
            entry(1, 3, "Episode 3"),
        ];

        let mapping = MdbListEpisodeMapping::between(&addon, &tmdb);

        assert!(mapping.remaps());
        let addon_episode = mapping.to_addon(1, 2).unwrap();
        assert_eq!((addon_episode.season, addon_episode.episode), (2, 1));
        let tmdb_episode = mapping.to_tmdb(2, 2, None).unwrap();
        assert_eq!((tmdb_episode.season, tmdb_episode.episode), (1, 3));
        assert!(!MdbListEpisodeMapping::unchanged().remaps());
    }
}
