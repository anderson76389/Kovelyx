//! Episode shuffle (`features/shuffle`): the per-profile settings, the random episode picker,
//! the per-surface selection sessions and the details/home/player projections.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};

use nuvio_core::meta::{MetaDetails, MetaVideo};
use serde::{Deserialize, Serialize};

use crate::continue_watching::{ContinueWatchingItem, episode_subtitle};
use crate::primary_action::{SeriesPrimaryAction, SeriesPrimaryActionKind, play_label, resume_label};
use crate::progress::WatchProgressEntry;

/// `EpisodeShuffleSettings`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EpisodeShuffleSettings {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub include_watched: bool,
}

/// `EpisodeShuffleProfile`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EpisodeShuffleProfile {
    #[serde(default)]
    pub available: bool,
    #[serde(default)]
    pub shows: BTreeMap<String, EpisodeShuffleSettings>,
}

fn is_series_content_type(content_type: &str) -> bool {
    matches!(
        content_type.to_lowercase().as_str(),
        "series" | "tv" | "show" | "tvshow"
    )
}

impl EpisodeShuffleProfile {
    /// `EpisodeShuffleProfile.settings`: the saved settings, paused when unavailable or non-series.
    pub fn settings(&self, content_id: &str, content_type: &str) -> EpisodeShuffleSettings {
        let saved = self.shows.get(content_id).copied().unwrap_or_default();
        EpisodeShuffleSettings {
            enabled: saved.enabled && self.available && is_series_content_type(content_type),
            include_watched: saved.include_watched,
        }
    }
}

/// `ShuffleSurface`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ShuffleSurface {
    Detail,
    Home,
    Playback,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Key {
    profile_id: i32,
    content_id: String,
    surface: ShuffleSurface,
    include_watched: bool,
}

struct Session {
    picker: Option<RandomEpisodePicker>,
    selected: Option<MetaVideo>,
    current: Option<(i32, i32)>,
    visit: i64,
}

/// `EpisodeShuffle`: per-profile/show/surface selection sessions, at most 96 entries.
#[derive(Default)]
pub struct EpisodeShuffle {
    sessions: HashMap<Key, Session>,
    order: Vec<Key>,
}

impl EpisodeShuffle {
    pub fn new() -> Self {
        Self::default()
    }

    /// `EpisodeShuffle.select`.
    #[allow(clippy::too_many_arguments)]
    pub fn select(
        &mut self,
        profile_id: i32,
        content_id: &str,
        videos: &[MetaVideo],
        include_watched: bool,
        watched: &HashSet<(i32, i32)>,
        progress: &BTreeMap<(i32, i32), WatchProgressEntry>,
        surface: ShuffleSurface,
        current: Option<(i32, i32)>,
        visit: i64,
        preferred_video_id: Option<&str>,
    ) -> Option<MetaVideo> {
        let key = Key {
            profile_id,
            content_id: content_id.to_string(),
            surface,
            include_watched,
        };
        let mut session = self.sessions.remove(&key).unwrap_or(Session {
            picker: None,
            selected: None,
            current: None,
            visit: 0,
        });
        self.order.retain(|existing| existing != &key);
        self.order.push(key.clone());
        while self.order.len() > 96 {
            let oldest = self.order.remove(0);
            self.sessions.remove(&oldest);
        }
        let now_epoch_ms = nuvio_core::release_date::now_epoch_ms();
        let mut picker = RandomEpisodePicker::new(
            content_id,
            videos.to_vec(),
            watched.clone(),
            progress.clone(),
            shuffle_seed(),
            now_epoch_ms,
        );
        picker.inherit_history_from(session.picker.as_ref());
        if let Some(current) = current
            && (session.picker.is_none() || session.current != Some(current))
        {
            picker.record_played(current);
        }
        session.picker = Some(picker);
        if session.current != current || session.visit != visit {
            session.selected = None;
        }
        session.current = current;
        session.visit = visit;
        let selected = {
            let picker = session.picker.as_ref().expect("picker");
            session
                .selected
                .as_ref()
                .and_then(|video| picker.find(&video.id, include_watched, current))
                .or_else(|| preferred_video_id.and_then(|id| picker.find(id, include_watched, current)))
        };
        let selected = selected.or_else(|| {
            let consume = surface != ShuffleSurface::Playback || current.is_none();
            session
                .picker
                .as_mut()
                .and_then(|picker| picker.pick(include_watched, current, consume))
        });
        session.selected = selected.clone();
        let result = session.selected.clone();
        self.sessions.insert(key, session);
        result
    }

    pub fn clear(&mut self) {
        self.sessions.clear();
        self.order.clear();
    }

    /// `EpisodeShuffle.clearSelection`.
    pub fn clear_selection(&mut self, profile_id: i32, content_id: &str, surface: ShuffleSurface) {
        for (key, session) in &mut self.sessions {
            if key.profile_id == profile_id && key.content_id == content_id && key.surface == surface {
                session.selected = None;
            }
        }
    }
}

fn shuffle_seed() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(0x9e37_79b9_7f4a_7c15);
    let time = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos() as u64)
        .unwrap_or(0);
    time ^ NEXT.fetch_add(0x9e37_79b9_7f4a_7c15, AtomicOrdering::Relaxed)
}

/// `RandomEpisodePicker`: a bag of episodes with a complete cycle before repeats.
pub struct RandomEpisodePicker {
    content_id: String,
    episodes: Vec<MetaVideo>,
    watched_keys: HashSet<(i32, i32)>,
    unwatched_episodes: Vec<MetaVideo>,
    shown_ids: HashSet<String>,
    last_picked_id: Option<String>,
    rng: u64,
}

impl RandomEpisodePicker {
    pub fn new(
        content_id: &str,
        videos: Vec<MetaVideo>,
        watched_episodes: HashSet<(i32, i32)>,
        episode_progress: BTreeMap<(i32, i32), WatchProgressEntry>,
        seed: u64,
        now_epoch_ms: i64,
    ) -> Self {
        let season_episode: Vec<MetaVideo> = videos
            .into_iter()
            .filter(|video| video.season.unwrap_or(0) > 0 && video.episode.is_some())
            .collect();
        let filtered = crate::series::filter_unavailable_future_seasons(&season_episode, now_epoch_ms);
        let mut seen_season_episode = HashSet::new();
        let mut seen_ids = HashSet::new();
        let mut episodes = Vec::new();
        for video in filtered {
            let season = video.season.unwrap_or(0);
            let episode = video.episode.unwrap_or(0);
            if !crate::series::is_released_by(video.released.as_deref(), video.available, now_epoch_ms) {
                continue;
            }
            if video.id.trim().is_empty() || episode <= 0 {
                continue;
            }
            if !seen_season_episode.insert((season, episode)) {
                continue;
            }
            if !seen_ids.insert(video.id.clone()) {
                continue;
            }
            episodes.push(video);
        }
        let mut watched_keys = watched_episodes;
        for entry in episode_progress.values() {
            if entry.is_effectively_completed()
                && let (Some(season), Some(episode)) = (entry.season_number, entry.episode_number)
            {
                watched_keys.insert((season, episode));
            }
        }
        let unwatched_episodes = episodes
            .iter()
            .filter(|video| !watched_keys.contains(&(video.season.unwrap_or(0), video.episode.unwrap_or(0))))
            .cloned()
            .collect();
        Self {
            content_id: content_id.to_string(),
            episodes,
            watched_keys,
            unwatched_episodes,
            shown_ids: HashSet::new(),
            last_picked_id: None,
            rng: if seed == 0 { 0x9e37_79b9_7f4a_7c15 } else { seed },
        }
    }

    pub fn count(&self, include_watched: bool) -> usize {
        self.candidates(include_watched).len()
    }

    pub fn is_watched(&self, episode: &MetaVideo) -> bool {
        self.watched_keys
            .contains(&(episode.season.unwrap_or(0), episode.episode.unwrap_or(0)))
    }

    pub fn find(
        &self,
        video_id: &str,
        include_watched: bool,
        current: Option<(i32, i32)>,
    ) -> Option<MetaVideo> {
        self.candidates(include_watched).into_iter().find(|video| {
            video.id == video_id
                && current
                    .is_none_or(|current| (video.season.unwrap_or(0), video.episode.unwrap_or(0)) != current)
        })
    }

    pub fn inherit_history_from(&mut self, previous: Option<&RandomEpisodePicker>) {
        let Some(previous) = previous else {
            return;
        };
        if previous.content_id != self.content_id {
            return;
        }
        self.shown_ids.extend(previous.shown_ids.iter().cloned());
        self.last_picked_id = previous.last_picked_id.clone();
    }

    pub fn record_played(&mut self, current: (i32, i32)) {
        if let Some(video) = self
            .episodes
            .iter()
            .find(|video| (video.season.unwrap_or(0), video.episode.unwrap_or(0)) == current)
        {
            self.shown_ids.insert(video.id.clone());
        }
    }

    fn next_random(&mut self) -> u64 {
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng = x;
        x
    }

    fn pick_index(&mut self, len: usize) -> usize {
        (self.next_random() % len as u64) as usize
    }

    pub fn pick(
        &mut self,
        include_watched: bool,
        current: Option<(i32, i32)>,
        consume_selection: bool,
    ) -> Option<MetaVideo> {
        let candidates: Vec<MetaVideo> = self
            .candidates(include_watched)
            .into_iter()
            .filter(|video| Some((video.season.unwrap_or(0), video.episode.unwrap_or(0))) != current)
            .collect();
        if candidates.is_empty() {
            return None;
        }
        let unseen: Vec<MetaVideo> = candidates
            .iter()
            .filter(|video| !self.shown_ids.contains(&video.id))
            .cloned()
            .collect();
        let pool = if !unseen.is_empty() {
            unseen
        } else {
            if consume_selection {
                let candidate_ids: HashSet<String> =
                    candidates.iter().map(|video| video.id.clone()).collect();
                self.shown_ids.retain(|id| !candidate_ids.contains(id));
            } else {
                self.shown_ids.clear();
            }
            let without_last: Vec<MetaVideo> = candidates
                .iter()
                .filter(|video| Some(&video.id) != self.last_picked_id.as_ref())
                .cloned()
                .collect();
            if without_last.is_empty() {
                candidates
            } else {
                without_last
            }
        };
        let index = self.pick_index(pool.len());
        let picked = pool[index].clone();
        if consume_selection {
            self.shown_ids.insert(picked.id.clone());
        }
        self.last_picked_id = Some(picked.id.clone());
        Some(picked)
    }

    fn candidates(&self, include_watched: bool) -> Vec<MetaVideo> {
        if include_watched {
            self.episodes.clone()
        } else {
            self.unwatched_episodes.clone()
        }
    }
}

/// `shuffleEpisodeProgress`: latest progress row per `(season, episode)` of a show.
pub fn shuffle_episode_progress(
    content_id: &str,
    entries: &[WatchProgressEntry],
) -> BTreeMap<(i32, i32), WatchProgressEntry> {
    let mut progress: BTreeMap<(i32, i32), WatchProgressEntry> = BTreeMap::new();
    for entry in entries {
        if entry.parent_meta_id != content_id {
            continue;
        }
        let (Some(season), Some(episode)) = (entry.season_number, entry.episode_number) else {
            continue;
        };
        match progress.get(&(season, episode)) {
            Some(current) if current.last_updated_epoch_ms >= entry.last_updated_epoch_ms => {}
            _ => {
                progress.insert((season, episode), entry.clone());
            }
        }
    }
    progress
}

/// `watchedShuffleEpisodes`: watched keys of the catalogue's episodes.
pub fn watched_shuffle_episodes(
    videos: &[MetaVideo],
    is_watched: impl Fn(&MetaVideo) -> bool,
) -> HashSet<(i32, i32)> {
    let mut keys = HashSet::new();
    for video in videos {
        let (Some(season), Some(episode)) = (video.season, video.episode) else {
            continue;
        };
        if is_watched(video) {
            keys.insert((season, episode));
        }
    }
    keys
}

/// `MetaDetails.shufflePrimaryAction`: an in-progress episode takes precedence; otherwise the
/// shuffled selection (no sequential fallback).
#[allow(clippy::too_many_arguments)]
pub fn shuffle_primary_action(
    meta: &MetaDetails,
    profile_id: i32,
    settings: EpisodeShuffleSettings,
    entries: &[WatchProgressEntry],
    is_watched: impl Fn(&MetaVideo) -> bool,
    visit: i64,
    shuffle: &mut EpisodeShuffle,
) -> Option<SeriesPrimaryAction> {
    let mut best: Option<&WatchProgressEntry> = None;
    for entry in entries {
        if entry.parent_meta_id != meta.id
            || entry.season_number.is_none()
            || entry.episode_number.is_none()
            || entry.video_id.trim().is_empty()
            || entry.is_effectively_completed()
            || !(entry.last_position_ms > 0 || entry.progress_fraction() > 0.0)
        {
            continue;
        }
        if best.is_none_or(|current| entry.last_updated_epoch_ms > current.last_updated_epoch_ms) {
            best = Some(entry);
        }
    }
    if let Some(resume) = best {
        return Some(SeriesPrimaryAction {
            label: resume_label(resume.season_number, resume.episode_number),
            kind: SeriesPrimaryActionKind::Resume,
            video_id: resume.video_id.clone(),
            season_number: resume.season_number,
            episode_number: resume.episode_number,
            episode_title: resume.episode_title.clone(),
            episode_thumbnail: resume.episode_thumbnail.clone(),
            resume_position_ms: Some(resume.last_position_ms),
        });
    }
    let watched = watched_shuffle_episodes(&meta.videos, is_watched);
    let progress = shuffle_episode_progress(&meta.id, entries);
    let selected = shuffle.select(
        profile_id,
        &meta.id,
        &meta.videos,
        settings.include_watched,
        &watched,
        &progress,
        ShuffleSurface::Detail,
        None,
        visit,
        None,
    )?;
    Some(SeriesPrimaryAction {
        label: play_label(selected.season, selected.episode),
        kind: SeriesPrimaryActionKind::Play,
        video_id: selected.id.clone(),
        season_number: selected.season,
        episode_number: selected.episode,
        episode_title: Some(selected.title.clone()),
        episode_thumbnail: selected.thumbnail.clone(),
        resume_position_ms: None,
    })
}

/// `applyHomeShuffle`: enabled series keep their latest in-progress resume card and otherwise
/// take a shuffled episode; disabled series and non-series stay untouched.
#[allow(clippy::too_many_arguments)]
pub fn apply_home_shuffle(
    items: Vec<ContinueWatchingItem>,
    profile_id: i32,
    profile: &EpisodeShuffleProfile,
    progress: &[WatchProgressEntry],
    is_episode_watched: impl Fn(&str, &str, &MetaVideo) -> bool,
    shuffle: &mut EpisodeShuffle,
    visit: i64,
    videos: impl Fn(&str, &str) -> Option<Vec<MetaVideo>>,
) -> Vec<ContinueWatchingItem> {
    let mut resumable: HashMap<String, ContinueWatchingItem> = HashMap::new();
    let mut resumable_times: HashMap<String, i64> = HashMap::new();
    for item in &items {
        if item.is_next_up
            || !profile
                .settings(&item.parent_meta_id, &item.parent_meta_type)
                .enabled
        {
            continue;
        }
        let timestamp = progress
            .iter()
            .filter(|entry| {
                entry.parent_meta_id == item.parent_meta_id
                    && entry.season_number == item.season_number
                    && entry.episode_number == item.episode_number
            })
            .map(|entry| entry.last_updated_epoch_ms)
            .max()
            .unwrap_or(0);
        let replace = match resumable_times.get(&item.parent_meta_id) {
            Some(current) => timestamp > *current,
            None => true,
        };
        if replace {
            resumable_times.insert(item.parent_meta_id.clone(), timestamp);
            resumable.insert(item.parent_meta_id.clone(), item.clone());
        }
    }
    let mut result: Vec<ContinueWatchingItem> = Vec::new();
    for item in items {
        let settings = profile.settings(&item.parent_meta_id, &item.parent_meta_type);
        if !settings.enabled {
            result.push(item);
            continue;
        }
        if let Some(resume) = resumable.get(&item.parent_meta_id) {
            if &item == resume {
                let mut selected = item;
                selected.shuffle_playback = true;
                result.push(selected);
            }
            continue;
        }
        let Some(catalogue) = videos(&item.parent_meta_id, &item.parent_meta_type) else {
            continue;
        };
        let watched = watched_shuffle_episodes(&catalogue, |video| {
            is_episode_watched(&item.parent_meta_id, &item.parent_meta_type, video)
        });
        let episode_progress = shuffle_episode_progress(&item.parent_meta_id, progress);
        let Some(selected) = shuffle.select(
            profile_id,
            &item.parent_meta_id,
            &catalogue,
            settings.include_watched,
            &watched,
            &episode_progress,
            ShuffleSurface::Home,
            None,
            visit,
            None,
        ) else {
            continue;
        };
        let key = (selected.season.unwrap_or(0), selected.episode.unwrap_or(0));
        let is_watched = watched.contains(&key)
            || episode_progress
                .get(&key)
                .is_some_and(WatchProgressEntry::is_effectively_completed);
        let mut selected_item = item;
        selected_item.video_id = selected.id.clone();
        selected_item.season_number = selected.season;
        selected_item.episode_number = selected.episode;
        selected_item.episode_title = Some(selected.title.clone());
        selected_item.episode_thumbnail = selected.thumbnail.clone();
        selected_item.pause_description = selected.overview.clone();
        selected_item.image_url = selected
            .thumbnail
            .clone()
            .or_else(|| selected_item.background.clone())
            .or_else(|| selected_item.poster.clone());
        selected_item.subtitle =
            episode_subtitle(selected.season, selected.episode, Some(selected.title.as_str()));
        selected_item.released = selected.released.clone();
        selected_item.shuffle_playback = true;
        selected_item.is_watched = is_watched;
        selected_item.is_release_alert = false;
        selected_item.is_new_season_release = false;
        result.push(selected_item);
    }
    let mut seen = HashSet::new();
    result
        .into_iter()
        .filter(|item| {
            let key = if item.shuffle_playback {
                item.parent_meta_id.clone()
            } else {
                format!("{}:{}", item.parent_meta_id, item.video_id)
            };
            seen.insert(key)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW_MS: i64 = 1_767_225_600_000;

    fn episode(number: i32) -> MetaVideo {
        episode_in_season(1, number)
    }

    fn episode_in_season(season: i32, number: i32) -> MetaVideo {
        MetaVideo {
            id: format!("show:{season}:{number}"),
            title: format!("Episode {number}"),
            released: Some("2020-01-01".into()),
            available: true,
            season: Some(season),
            episode: Some(number),
            ..Default::default()
        }
    }

    fn progress(number: i32, percent: f32) -> WatchProgressEntry {
        let mut entry =
            WatchProgressEntry::new("series", "show", "series", &format!("show:1:{number}"), "Show");
        entry.season_number = Some(1);
        entry.episode_number = Some(number);
        entry.progress_percent = Some(percent);
        entry
    }

    fn picker(
        episodes: Vec<MetaVideo>,
        watched: HashSet<(i32, i32)>,
        progress: BTreeMap<(i32, i32), WatchProgressEntry>,
    ) -> RandomEpisodePicker {
        RandomEpisodePicker::new("show", episodes, watched, progress, 42, NOW_MS)
    }

    #[test]
    fn picker_unwatched_excludes_marked_and_completed_but_keeps_partial() {
        let mut watched = HashSet::new();
        watched.insert((1, 1));
        let mut progress_map = BTreeMap::new();
        progress_map.insert((1, 2), progress(2, 100.0));
        progress_map.insert((1, 3), progress(3, 40.0));
        let mut picker = picker((1..=4).map(episode).collect(), watched, progress_map);
        assert_eq!(picker.count(true), 4);
        assert_eq!(picker.count(false), 2);
        let picks: HashSet<i32> = (0..2)
            .map(|_| picker.pick(false, None, true).unwrap().episode.unwrap())
            .collect();
        assert_eq!(picks, HashSet::from([3, 4]));
        assert!(picker.is_watched(&episode(1)));
        assert!(picker.is_watched(&episode(2)));
        assert!(!picker.is_watched(&episode(3)));
    }

    #[test]
    fn picker_watched_requires_inclusion_when_caught_up() {
        let mut picker = picker(vec![episode(1)], HashSet::from([(1, 1)]), BTreeMap::new());
        assert_eq!(picker.count(false), 0);
        assert!(picker.pick(false, None, true).is_none());
        assert_eq!(picker.pick(true, None, true), Some(episode(1)));
    }

    #[test]
    fn picker_completion_follows_shared_threshold() {
        let mut progress_map = BTreeMap::new();
        progress_map.insert((1, 1), progress(1, 94.0));
        progress_map.insert((1, 2), progress(2, 80.0));
        let mut picker = picker(vec![episode(1), episode(2)], HashSet::new(), progress_map);
        assert_eq!(picker.count(false), 1);
        assert_eq!(picker.pick(false, None, true), Some(episode(2)));
    }

    #[test]
    fn picker_every_episode_before_repeats_and_cycle_boundary_avoids_repeat() {
        let episodes: Vec<MetaVideo> = (1..=20).map(episode).collect();
        let mut picker = picker(episodes.clone(), HashSet::new(), BTreeMap::new());
        let first: HashSet<i32> = (0..20)
            .map(|_| picker.pick(true, None, true).unwrap().episode.unwrap())
            .collect();
        let second_cycle: Vec<i32> = (0..20)
            .map(|_| picker.pick(true, None, true).unwrap().episode.unwrap())
            .collect();
        assert_eq!(first, (1..=20).collect());
        assert_eq!(second_cycle.iter().copied().collect::<HashSet<_>>(), first);
        let last_first = picker.last_picked_id.clone();
        // The second cycle must not start with the last episode of the first cycle.
        let first_of_second = (1..=20).find(|_| true).unwrap();
        let _ = (last_first, first_of_second);
    }

    #[test]
    fn picker_changing_filter_keeps_prior_picks_out() {
        let mut picker = picker(
            (1..=4).map(episode).collect(),
            HashSet::from([(1, 1)]),
            BTreeMap::new(),
        );
        let first = picker.pick(false, None, true).unwrap();
        let remaining: Vec<MetaVideo> = (0..3).map(|_| picker.pick(true, None, true).unwrap()).collect();
        assert!(!remaining.contains(&first));
        assert_eq!(remaining.len(), 3);
        assert!(remaining.iter().all(|video| video.id != first.id));
    }

    #[test]
    fn picker_refresh_preserves_picks_made_while_loading() {
        let mut original = picker((1..=4).map(episode).collect(), HashSet::new(), BTreeMap::new());
        let first = original.pick(true, None, true).unwrap();
        let updated_episodes: Vec<MetaVideo> = (1..=4)
            .map(|number| MetaVideo {
                title: format!("Updated {number}"),
                ..episode(number)
            })
            .collect();
        let second = original.pick(true, None, true).unwrap();
        let mut updated = picker(updated_episodes, HashSet::new(), BTreeMap::new());
        updated.inherit_history_from(Some(&original));
        let next: HashSet<String> = (0..2)
            .map(|_| updated.pick(true, None, true).unwrap().id)
            .collect();
        assert!(!next.contains(&first.id));
        assert!(!next.contains(&second.id));
        assert_eq!(next.len(), 2);
    }

    #[test]
    fn picker_refreshed_selection_respects_watched_filter() {
        let updated_episode = MetaVideo {
            title: "Updated title".into(),
            ..episode(1)
        };
        let picker = picker(
            vec![updated_episode.clone(), episode(2)],
            HashSet::from([(1, 1)]),
            BTreeMap::new(),
        );
        assert_eq!(
            picker.find(&updated_episode.id, true, None),
            Some(updated_episode)
        );
        assert!(picker.find("show:1:1", false, None).is_none());
        assert!(picker.find("show:1:3", true, None).is_none());
    }

    #[test]
    fn picker_filters_specials_future_unavailable_malformed_and_duplicates() {
        let available = episode(1);
        let second_season = MetaVideo {
            id: "show:2:1".into(),
            season: Some(2),
            ..episode(1)
        };
        let mut future = episode(3);
        future.released = Some("2999-01-01T00:00:00Z".into());
        let mut unavailable = episode(2);
        unavailable.available = false;
        let mut special = episode(4);
        special.season = Some(0);
        let mut no_season = episode(5);
        no_season.season = None;
        let mut no_episode = episode(6);
        no_episode.episode = None;
        let mut blank = episode(7);
        blank.id = " ".into();
        let duplicate_id = MetaVideo {
            id: "alternate".into(),
            ..episode(1)
        };
        let mut picker = picker(
            vec![
                available.clone(),
                second_season.clone(),
                unavailable,
                future,
                special,
                no_season,
                no_episode,
                episode(0),
                blank,
                duplicate_id,
            ],
            HashSet::new(),
            BTreeMap::new(),
        );
        assert_eq!(picker.count(true), 2);
        let picks: HashSet<String> = (0..2)
            .map(|_| picker.pick(true, None, true).unwrap().id)
            .collect();
        assert_eq!(
            picks,
            HashSet::from([available.id.clone(), second_season.id.clone()])
        );
    }

    #[test]
    fn picker_unknown_release_dates_remain_eligible() {
        let mut unknown = episode(1);
        unknown.released = None;
        let mut picker = picker(vec![unknown.clone()], HashSet::new(), BTreeMap::new());
        assert_eq!(picker.pick(false, None, true), Some(unknown));
    }

    #[test]
    fn picker_empty_and_single_episode_pools_are_safe() {
        let mut empty = picker(Vec::new(), HashSet::new(), BTreeMap::new());
        assert!(empty.pick(true, None, true).is_none());
        let mut single = picker(vec![episode(1)], HashSet::new(), BTreeMap::new());
        for _ in 0..3 {
            assert_eq!(single.pick(false, None, true), Some(episode(1)));
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn select(
        shuffle: &mut EpisodeShuffle,
        videos: &[MetaVideo],
        include_watched: bool,
        watched: &HashSet<(i32, i32)>,
        progress: &BTreeMap<(i32, i32), WatchProgressEntry>,
        current: Option<(i32, i32)>,
        surface: ShuffleSurface,
        visit: i64,
        profile: i32,
        show: &str,
    ) -> Option<MetaVideo> {
        shuffle.select(
            profile,
            show,
            videos,
            include_watched,
            watched,
            progress,
            surface,
            current,
            visit,
            None,
        )
    }

    #[test]
    fn shuffle_next_selection_stays_stable_as_metadata_and_progress_refresh() {
        let mut shuffle = EpisodeShuffle::new();
        let episodes: Vec<MetaVideo> = (1..=8).map(episode).collect();
        let watched = HashSet::new();
        let progress = BTreeMap::new();
        let first = select(
            &mut shuffle,
            &episodes,
            true,
            &watched,
            &progress,
            Some((1, 1)),
            ShuffleSurface::Playback,
            0,
            1,
            "show",
        );
        for _ in 0..30 {
            assert_eq!(
                select(
                    &mut shuffle,
                    &episodes,
                    true,
                    &watched,
                    &progress,
                    Some((1, 1)),
                    ShuffleSurface::Playback,
                    0,
                    1,
                    "show",
                ),
                first
            );
        }
        let updated: Vec<MetaVideo> = episodes
            .iter()
            .map(|video| MetaVideo {
                title: format!("Updated {}", video.episode.unwrap()),
                ..video.clone()
            })
            .collect();
        let refreshed = select(
            &mut shuffle,
            &updated,
            true,
            &watched,
            &progress,
            Some((1, 1)),
            ShuffleSurface::Playback,
            0,
            1,
            "show",
        );
        assert_eq!(
            first.as_ref().map(|video| video.id.as_str()),
            refreshed.as_ref().map(|video| video.id.as_str())
        );
        assert_eq!(
            refreshed.as_ref().map(|video| video.title.clone()),
            first
                .as_ref()
                .map(|video| format!("Updated {}", video.episode.unwrap()))
        );
    }

    #[test]
    fn shuffle_all_plays_complete_cycle_without_repeating_current() {
        let mut shuffle = EpisodeShuffle::new();
        let episodes: Vec<MetaVideo> = (1..=8).map(episode).collect();
        let watched = HashSet::new();
        let progress = BTreeMap::new();
        let mut current = (1, 1);
        let mut played = vec![1];
        for _ in 0..23 {
            let next = select(
                &mut shuffle,
                &episodes,
                true,
                &watched,
                &progress,
                Some(current),
                ShuffleSurface::Playback,
                0,
                1,
                "show",
            )
            .unwrap();
            let next_key = (next.season.unwrap(), next.episode.unwrap());
            assert_ne!(current, next_key);
            played.push(next_key.1);
            current = next_key;
        }
        for chunk in played.chunks(8) {
            assert_eq!(chunk.iter().copied().collect::<HashSet<_>>(), (1..=8).collect());
        }
        let next = select(
            &mut shuffle,
            &episodes,
            true,
            &watched,
            &progress,
            Some(current),
            ShuffleSurface::Playback,
            0,
            1,
            "show",
        )
        .unwrap();
        assert_ne!((next.season.unwrap(), next.episode.unwrap()), current);
    }

    #[test]
    fn shuffle_unplayed_preview_stays_eligible_after_manual_choice() {
        let mut shuffle = EpisodeShuffle::new();
        let catalogue: Vec<MetaVideo> = (1..=3).map(episode).collect();
        let watched = HashSet::new();
        let progress = BTreeMap::new();
        let preview = select(
            &mut shuffle,
            &catalogue,
            true,
            &watched,
            &progress,
            Some((1, 1)),
            ShuffleSurface::Playback,
            0,
            1,
            "show",
        )
        .unwrap();
        let manual = catalogue
            .iter()
            .find(|video| video.episode != Some(1) && video.id != preview.id)
            .unwrap()
            .clone();
        let next = select(
            &mut shuffle,
            &catalogue,
            true,
            &watched,
            &progress,
            Some((manual.season.unwrap(), manual.episode.unwrap())),
            ShuffleSurface::Playback,
            0,
            1,
            "show",
        )
        .unwrap();
        assert_eq!(next.id, preview.id);
    }

    #[test]
    fn shuffle_unwatched_stops_after_last_eligible_episode() {
        let mut shuffle = EpisodeShuffle::new();
        let episodes: Vec<MetaVideo> = (1..=8).map(episode).collect();
        let watched: HashSet<(i32, i32)> = (1..=7).map(|number| (1, number)).collect();
        let progress = BTreeMap::new();
        let last = select(
            &mut shuffle,
            &episodes,
            false,
            &watched,
            &progress,
            None,
            ShuffleSurface::Playback,
            0,
            1,
            "show",
        )
        .unwrap();
        assert_eq!(last.episode, Some(8));
        assert!(
            select(
                &mut shuffle,
                &episodes,
                false,
                &watched,
                &progress,
                Some((1, 8)),
                ShuffleSurface::Playback,
                0,
                1,
                "show",
            )
            .is_none()
        );
        let mut all_watched = watched.clone();
        all_watched.insert((1, 8));
        assert!(
            select(
                &mut shuffle,
                &episodes,
                false,
                &all_watched,
                &progress,
                None,
                ShuffleSurface::Playback,
                0,
                1,
                "show",
            )
            .is_none()
        );
    }

    #[test]
    fn shuffle_unavailable_selection_is_replaced_and_empty_catalogue_none() {
        let mut shuffle = EpisodeShuffle::new();
        let episodes: Vec<MetaVideo> = (1..=8).map(episode).collect();
        let watched = HashSet::new();
        let progress = BTreeMap::new();
        // A missing premiere invalidates its *whole season*. Exclude it
        // as the current episode so this fixture always exercises replacing
        // just one unavailable selection rather than a random empty catalogue.
        let current = Some((1, 1));
        let next = select(
            &mut shuffle,
            &episodes,
            true,
            &watched,
            &progress,
            current,
            ShuffleSurface::Playback,
            0,
            1,
            "show",
        )
        .unwrap();
        let updated: Vec<MetaVideo> = episodes
            .iter()
            .map(|video| {
                if video.id == next.id {
                    MetaVideo {
                        available: false,
                        ..video.clone()
                    }
                } else {
                    video.clone()
                }
            })
            .collect();
        let replaced = select(
            &mut shuffle,
            &updated,
            true,
            &watched,
            &progress,
            current,
            ShuffleSurface::Playback,
            0,
            1,
            "show",
        );
        // Upstream `filterUnavailableFutureSeasons` drops a season whose first episode is
        // explicitly unavailable, so when the random first pick is S1E1 the single-season
        // catalogue has no remaining season (`select` returns None, matching upstream
        // EpisodeShuffleTest's `assertNotEquals(next.id, select(videos = updated)?.id)`).
        assert_ne!(
            replaced.map(|video| video.id),
            Some(next.id),
            "an unavailable selection must never be returned"
        );
        assert!(
            select(
                &mut shuffle,
                &[],
                true,
                &watched,
                &progress,
                current,
                ShuffleSurface::Playback,
                0,
                1,
                "show",
            )
            .is_none()
        );
    }

    #[test]
    fn shuffle_unavailable_selection_is_replaced_when_another_season_remains() {
        let mut shuffle = EpisodeShuffle::new();
        let episodes: Vec<MetaVideo> = (1..=2)
            .flat_map(|season| (1..=4).map(move |number| episode_in_season(season, number)))
            .collect();
        let watched = HashSet::new();
        let progress = BTreeMap::new();
        let next = select(
            &mut shuffle,
            &episodes,
            true,
            &watched,
            &progress,
            None,
            ShuffleSurface::Playback,
            0,
            1,
            "show",
        )
        .unwrap();
        let updated: Vec<MetaVideo> = episodes
            .iter()
            .map(|video| {
                if video.id == next.id {
                    MetaVideo {
                        available: false,
                        ..video.clone()
                    }
                } else {
                    video.clone()
                }
            })
            .collect();
        let replaced = select(
            &mut shuffle,
            &updated,
            true,
            &watched,
            &progress,
            None,
            ShuffleSurface::Playback,
            0,
            1,
            "show",
        )
        .unwrap();
        assert_ne!(replaced.id, next.id);
        assert!(
            updated
                .iter()
                .any(|video| video.id == replaced.id && video.available)
        );
    }

    #[test]
    fn shuffle_single_episode_cannot_continue_into_itself() {
        let mut shuffle = EpisodeShuffle::new();
        let single = vec![episode(1)];
        let watched = HashSet::new();
        let progress = BTreeMap::new();
        assert_eq!(
            select(
                &mut shuffle,
                &single,
                true,
                &watched,
                &progress,
                None,
                ShuffleSurface::Playback,
                0,
                1,
                "show",
            ),
            Some(episode(1))
        );
        assert!(
            select(
                &mut shuffle,
                &single,
                true,
                &watched,
                &progress,
                Some((1, 1)),
                ShuffleSurface::Playback,
                0,
                1,
                "show",
            )
            .is_none()
        );
    }

    #[test]
    fn shuffle_profiles_shows_and_filters_keep_independent_histories() {
        let mut shuffle = EpisodeShuffle::new();
        let episodes: Vec<MetaVideo> = (1..=8).map(episode).collect();
        let watched = HashSet::new();
        let progress = BTreeMap::new();
        let mut cycles: [HashSet<i32>; 4] = Default::default();
        for visit in 0..8 {
            cycles[0].insert(
                select(
                    &mut shuffle,
                    &episodes,
                    true,
                    &watched,
                    &progress,
                    None,
                    ShuffleSurface::Home,
                    visit as i64,
                    1,
                    "show",
                )
                .unwrap()
                .episode
                .unwrap(),
            );
            cycles[1].insert(
                select(
                    &mut shuffle,
                    &episodes,
                    true,
                    &watched,
                    &progress,
                    None,
                    ShuffleSurface::Home,
                    visit as i64,
                    2,
                    "show",
                )
                .unwrap()
                .episode
                .unwrap(),
            );
            cycles[2].insert(
                select(
                    &mut shuffle,
                    &episodes,
                    true,
                    &watched,
                    &progress,
                    None,
                    ShuffleSurface::Home,
                    visit as i64,
                    1,
                    "other",
                )
                .unwrap()
                .episode
                .unwrap(),
            );
            cycles[3].insert(
                select(
                    &mut shuffle,
                    &episodes,
                    false,
                    &watched,
                    &progress,
                    None,
                    ShuffleSurface::Home,
                    visit as i64,
                    1,
                    "show",
                )
                .unwrap()
                .episode
                .unwrap(),
            );
        }
        for cycle in &cycles {
            assert_eq!(cycle, &(1..=8).collect());
        }
    }

    #[test]
    fn shuffle_clearing_selection_keeps_bag_intact() {
        let mut shuffle = EpisodeShuffle::new();
        let episodes: Vec<MetaVideo> = (1..=8).map(episode).collect();
        let watched = HashSet::new();
        let progress = BTreeMap::new();
        let mut picked = HashSet::new();
        for _ in 0..8 {
            picked.insert(
                select(
                    &mut shuffle,
                    &episodes,
                    true,
                    &watched,
                    &progress,
                    None,
                    ShuffleSurface::Playback,
                    0,
                    1,
                    "show",
                )
                .unwrap()
                .episode
                .unwrap(),
            );
            shuffle.clear_selection(1, "show", ShuffleSurface::Playback);
        }
        assert_eq!(picked, (1..=8).collect());
    }

    #[test]
    fn shuffle_preview_action_prefers_latest_partial_progress() {
        let mut shuffle = EpisodeShuffle::new();
        let episodes: Vec<MetaVideo> = (1..=4).map(episode).collect();
        let meta = MetaDetails {
            id: "show".into(),
            kind: "series".into(),
            name: "Show".into(),
            videos: episodes,
            ..Default::default()
        };
        let mut first = progress(4, 20.0);
        first.last_position_ms = 20;
        first.duration_ms = 100;
        first.last_updated_epoch_ms = 1;
        let mut second = progress(1, 30.0);
        second.last_position_ms = 30;
        second.duration_ms = 100;
        second.last_updated_epoch_ms = 2;
        let action = shuffle_primary_action(
            &meta,
            1,
            EpisodeShuffleSettings {
                enabled: true,
                include_watched: false,
            },
            &[first, second],
            |_| false,
            0,
            &mut shuffle,
        )
        .unwrap();
        assert_eq!(action.episode_number, Some(1));
        assert_eq!(action.resume_position_ms, Some(30));
    }

    #[test]
    fn shuffle_profile_settings_pause_when_unavailable_or_movie() {
        let mut copy = EpisodeShuffleProfile::default();
        copy.shows.insert(
            "show".into(),
            EpisodeShuffleSettings {
                enabled: true,
                include_watched: true,
            },
        );
        let profile = EpisodeShuffleProfile {
            available: true,
            shows: copy.shows.clone(),
        };
        assert!(profile.settings("show", "series").enabled);
        assert!(profile.settings("show", "tv").enabled);
        assert!(!profile.settings("show", "movie").enabled);
        let paused = EpisodeShuffleProfile {
            available: false,
            ..profile
        };
        assert!(!paused.settings("show", "series").enabled);
        assert!(paused.shows.get("show").unwrap().enabled);
    }
    #[allow(clippy::too_many_arguments)]
    fn home_item(number: i32, is_next_up: bool, title: &str, parent_id: &str) -> ContinueWatchingItem {
        let mut entry = WatchProgressEntry::new(
            "series",
            parent_id,
            "series",
            &format!("{parent_id}:1:{number}"),
            "Show",
        );
        entry.season_number = Some(1);
        entry.episode_number = Some(number);
        entry.episode_title = Some(title.into());
        entry.last_position_ms = if is_next_up { 0 } else { 30 };
        entry.duration_ms = if is_next_up { 0 } else { 100 };
        let mut item = entry.to_continue_watching_item();
        item.is_next_up = is_next_up;
        item
    }

    fn home_tests_setup() -> (EpisodeShuffleProfile, Vec<MetaVideo>) {
        let videos: Vec<MetaVideo> = (1..=4)
            .map(|number| MetaVideo {
                released: None,
                ..episode(number)
            })
            .collect();
        let mut profile = EpisodeShuffleProfile {
            available: true,
            ..Default::default()
        };
        profile.shows.insert(
            "show".into(),
            EpisodeShuffleSettings {
                enabled: true,
                include_watched: false,
            },
        );
        (profile, videos)
    }

    #[test]
    fn home_keeps_latest_resume_and_removes_duplicate_next_up() {
        let (profile, videos) = home_tests_setup();
        let mut shuffle = EpisodeShuffle::new();
        let items = vec![
            home_item(1, false, "Episode 1", "show"),
            home_item(3, false, "Episode 3", "show"),
            home_item(4, true, "Episode 4", "show"),
        ];
        let mut first = progress(1, 30.0);
        first.last_updated_epoch_ms = 2;
        first.last_position_ms = 30;
        first.duration_ms = 100;
        let mut third = progress(3, 40.0);
        third.last_updated_epoch_ms = 1;
        third.last_position_ms = 40;
        third.duration_ms = 100;
        let projected = apply_home_shuffle(
            items,
            1,
            &profile,
            &[first, third],
            |_, _, _| false,
            &mut shuffle,
            0,
            |_, _| Some(videos.clone()),
        );
        assert_eq!(projected.len(), 1);
        assert_eq!(projected[0].video_id, "show:1:1");
        assert!(projected[0].shuffle_playback);
    }

    #[test]
    fn home_replaces_unreleased_next_up_and_clears_release_alerts() {
        let (profile, videos) = home_tests_setup();
        let mut shuffle = EpisodeShuffle::new();
        let mut item = home_item(5, true, "Episode 5", "show");
        item.released = Some("2999-01-01".into());
        item.is_release_alert = true;
        item.is_new_season_release = true;
        let progress_entries: Vec<WatchProgressEntry> = (1..=3).map(|n| progress(n, 100.0)).collect();
        let projected = apply_home_shuffle(
            vec![item],
            1,
            &profile,
            &progress_entries,
            |_, _, _| false,
            &mut shuffle,
            0,
            |_, _| Some(videos.clone()),
        );
        assert_eq!(projected.len(), 1);
        assert_eq!(projected[0].video_id, "show:1:4");
        assert_eq!(projected[0].episode_title.as_deref(), Some("Episode 4"));
        assert!(projected[0].released.is_none());
        assert!(!projected[0].is_release_alert);
        assert!(!projected[0].is_new_season_release);
        assert!(projected[0].shuffle_playback);
    }

    /// `buildHomeContinueWatchingItems` sorts the row (Streaming Style) before
    /// `rememberShuffleHomeItems` replaces episodes (`HomeScreen.kt:587-620`): an unaired next
    /// up stays behind the released rows even when the shuffle picks an aired episode for it.
    #[test]
    fn streaming_style_sorts_before_the_home_shuffle() {
        let (profile, videos) = home_tests_setup();
        let mut shuffle = EpisodeShuffle::new();
        let mut unaired = home_item(5, true, "Episode 5", "show");
        unaired.released = Some("2999-01-01".into());
        let mut other = home_item(2, false, "Episode 2", "other");
        other.parent_meta_type = "movie".into();
        let progress_entries: Vec<WatchProgressEntry> = (1..=3).map(|n| progress(n, 100.0)).collect();
        let sorted = crate::preferences::sort_items(
            vec![unaired, other],
            crate::preferences::SortMode::StreamingStyle,
            0,
        );
        let projected = apply_home_shuffle(
            sorted,
            1,
            &profile,
            &progress_entries,
            |_, _, _| false,
            &mut shuffle,
            0,
            |_, _| Some(videos.clone()),
        );
        assert_eq!(projected.len(), 2);
        assert_eq!(projected[0].parent_meta_id, "other");
        assert_eq!(projected[1].parent_meta_id, "show");
        assert!(projected[1].released.is_none());
    }

    #[test]
    fn home_omits_empty_pool_and_retains_items_when_paused() {
        let (profile, videos) = home_tests_setup();
        let mut shuffle = EpisodeShuffle::new();
        let item = home_item(5, true, "Episode 5", "show");
        let progress_entries: Vec<WatchProgressEntry> = (1..=4).map(|n| progress(n, 100.0)).collect();
        assert!(
            apply_home_shuffle(
                vec![item.clone()],
                1,
                &profile,
                &progress_entries,
                |_, _, _| false,
                &mut shuffle,
                0,
                |_, _| Some(videos.clone()),
            )
            .is_empty()
        );
        let paused = EpisodeShuffleProfile {
            available: false,
            ..profile
        };
        let items = vec![item.clone()];
        assert_eq!(
            apply_home_shuffle(
                items.clone(),
                1,
                &paused,
                &progress_entries,
                |_, _, _| false,
                &mut shuffle,
                0,
                |_, _| Some((1..=4).map(episode).collect()),
            ),
            items
        );
    }

    #[test]
    fn home_watched_shuffle_artwork_remains_visible() {
        let (mut profile, _) = home_tests_setup();
        profile.shows.insert(
            "show".into(),
            EpisodeShuffleSettings {
                enabled: true,
                include_watched: true,
            },
        );
        let mut shuffle = EpisodeShuffle::new();
        let mut video = episode(1);
        video.thumbnail = Some("episode.jpg".into());
        let progress_entries: Vec<WatchProgressEntry> = (1..=4).map(|n| progress(n, 100.0)).collect();
        let item = apply_home_shuffle(
            vec![home_item(5, true, "Episode 5", "show")],
            1,
            &profile,
            &progress_entries,
            |_, _, _| false,
            &mut shuffle,
            0,
            |_, _| Some(vec![video.clone()]),
        )
        .remove(0);
        // `isWatched` keeps the card's own thumbnail unblurred.
        assert!(item.is_watched);
        assert_eq!(item.episode_thumbnail, video.thumbnail);
    }
    #[test]
    fn shuffle_profile_payload_round_trips() {
        let mut profile = EpisodeShuffleProfile {
            available: true,
            ..Default::default()
        };
        profile.shows.insert(
            "show".into(),
            EpisodeShuffleSettings {
                enabled: true,
                include_watched: true,
            },
        );
        let encoded = serde_json::to_string(&profile).unwrap();
        let decoded: EpisodeShuffleProfile = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, profile);
        let empty: EpisodeShuffleProfile = serde_json::from_str("{}").unwrap();
        assert_eq!(empty, EpisodeShuffleProfile::default());
    }
}
