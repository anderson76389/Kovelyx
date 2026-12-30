use crate::continue_watching::{CachedInProgressItem, build_in_progress_snapshot, cached_in_progress_by_key};
use crate::progress::build_playback_video_id;
use crate::rewatch::{RewatchRunPosition, has_episode_after_run, offerable_episode_after_run};
use crate::series::is_released_by;
use crate::{ContinueWatchingItem, WatchProgressEntry, WatchedItem};
use nuvio_core::meta::{MetaDetails, MetaVideo};
use nuvio_core::release_date::{
    SystemZone, days_until_episode_release_in, is_episode_release_aired, parse_episode_release_epoch_ms_in,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

const ALERT_WINDOW_MS: i64 = 60 * 24 * 60 * 60 * 1000;
/// `UpcomingNextSeasonWindowDays`.
const UPCOMING_NEXT_SEASON_WINDOW_DAYS: i64 = 7;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Seed {
    pub id: String,
    pub kind: String,
    pub season: i32,
    pub episode: i32,
    pub timestamp: i64,
    excluded: BTreeSet<i32>,
    /// The seed stands on the rewatch run of the series ([`crate::rewatch`]).
    pub is_rewatch_run: bool,
}

/// `continueWatchingCardsAwaitingNextUp`: the cards on screen of a title nothing places while the next
/// up of its new seed resolves. They stay until it does instead of leaving the row for a moment.
pub fn cards_awaiting_next_up(
    shown: &[ContinueWatchingItem],
    placed: &HashSet<String>,
    pending: &[Seed],
    is_dismissed: impl Fn(&str) -> bool,
    is_hidden: impl Fn(&str) -> bool,
) -> Vec<(i64, ContinueWatchingItem)> {
    shown
        .iter()
        .filter_map(|item| {
            let id = item.parent_meta_id.as_str();
            let seed = pending.iter().find(|seed| seed.id == id)?;
            let waits = !placed.contains(id) && !is_hidden(id) && !(item.is_next_up && is_dismissed(id));
            waits.then(|| (seed.timestamp, item.clone()))
        })
        .collect()
}

/// `buildHomeNextUpSeedCandidates`: one seed per series from its latest completed episode,
/// the furthest one (`upNextFromFurthestEpisode`) or the most recently marked one.
pub fn seeds(entries: &[WatchProgressEntry], watched: &[WatchedItem], prefer_furthest: bool) -> Vec<Seed> {
    let mut completed = BTreeMap::new();
    let mut active = HashMap::new();
    let mut add = |id: &str, kind: &str, season: Option<i32>, episode: Option<i32>, timestamp: i64| {
        let (Some(season), Some(episode)) = (season, episode) else {
            return;
        };
        if season == 0
            || !matches!(kind.to_ascii_lowercase().as_str(), "series" | "tv")
            || matches!(
                id.trim().to_ascii_lowercase().as_str(),
                "" | "tmdb" | "tmdb:" | "imdb" | "imdb:" | "trakt" | "trakt:"
            )
        {
            return;
        }
        let marker = (season, episode, timestamp);
        // `latestCompletedSeriesEpisode` ordering.
        let rank = |(season, episode, timestamp): (i32, i32, i64)| {
            if prefer_furthest {
                (i64::from(season), i64::from(episode), timestamp)
            } else {
                (timestamp, i64::from(season), i64::from(episode))
            }
        };
        let best = completed
            .entry((id.to_owned(), kind.to_owned()))
            .or_insert(marker);
        if rank(marker) > rank(*best) {
            *best = marker;
        }
    };
    for entry in entries {
        if entry.is_effectively_completed() {
            add(
                &entry.parent_meta_id,
                &entry.parent_meta_type,
                entry.season_number,
                entry.episode_number,
                entry.last_updated_epoch_ms,
            );
        } else if entry.is_in_progress_for_continue_watching() {
            let latest = active.entry(entry.parent_meta_id.as_str()).or_insert(i64::MIN);
            *latest = (*latest).max(entry.last_updated_epoch_ms);
        }
    }
    for item in watched {
        add(
            &item.id,
            &item.kind,
            item.season,
            item.episode,
            item.normalized_marked_at().marked_at_epoch_ms,
        );
    }
    let mut result: Vec<_> = completed
        .into_iter()
        .filter_map(|((id, kind), (season, episode, timestamp))| {
            if active.get(id.as_str()).is_some_and(|time| *time >= timestamp) {
                return None;
            }
            Some(Seed {
                id,
                kind,
                season,
                episode,
                timestamp,
                excluded: BTreeSet::new(),
                is_rewatch_run: false,
            })
        })
        .collect();
    for entry in entries
        .iter()
        .filter(|entry| !entry.excluded_next_up_seasons.is_empty())
    {
        for seed in &mut result {
            if entry.parent_meta_id == seed.id && entry.parent_meta_type.eq_ignore_ascii_case(&seed.kind) {
                seed.excluded.extend(&entry.excluded_next_up_seasons);
            }
        }
    }
    result.sort_by_key(|seed| std::cmp::Reverse((seed.timestamp, seed.season, seed.episode)));
    result
}

/// `shouldSurfaceNextEpisode` (seasons compared through `normalizeSeasonNumber`).
pub(crate) fn surface(
    video: &MetaVideo,
    previous: Option<i32>,
    today: &str,
    now: i64,
    show_unaired: bool,
) -> bool {
    let normalize = |season: Option<i32>| season.unwrap_or(0).max(0);
    let rollover = normalize(video.season) != normalize(previous);
    let released = video.released.as_deref();
    let days = || days_until_episode_release_in(today, released, &SystemZone);
    if !video.available {
        let Some(days) = days() else { return false };
        if days <= 0 {
            return true;
        }
        return show_unaired && (!rollover || days <= UPCOMING_NEXT_SEASON_WINDOW_DAYS);
    }
    if !rollover {
        return show_unaired || is_released_by(released, true, now);
    }
    if is_episode_release_aired(released, now) == Some(true) {
        return true;
    }
    show_unaired && days().is_some_and(|days| (0..=UPCOMING_NEXT_SEASON_WINDOW_DAYS).contains(&days))
}

/// `nextUpWatchedItems` and the `isContentHidden` filter of `buildHomeNextUpSeedCandidates`
/// (`HomeScreen.kt:266-268, 1475-1486`): the watched history seeds next up unless the progress
/// provider owns completed history; hidden or dropped titles never seed.
pub fn next_up_watched_items(
    source: crate::tracking::WatchProgressSource,
    watched: Vec<WatchedItem>,
    is_hidden: impl Fn(&str) -> bool,
) -> Vec<WatchedItem> {
    if source.owns_completed_history_projection() {
        return Vec::new();
    }
    watched.into_iter().filter(|item| !is_hidden(&item.id)).collect()
}

/// `isHomeNextUpSeedSourceLoaded` (`HomeScreen.kt:1525-1532`): next up resolves (and its cache
/// is replaced) only once the remote progress and, unless the provider owns completed history,
/// the local and remote watched history are loaded.
pub fn is_seed_source_loaded(
    provider_owns_completed_history: bool,
    has_loaded_remote_progress: bool,
    has_loaded_watched_items: bool,
    has_loaded_remote_watched_items: bool,
) -> bool {
    has_loaded_remote_progress
        && (provider_owns_completed_history || (has_loaded_watched_items && has_loaded_remote_watched_items))
}

pub fn retry_delay_ms(attempt: usize, online: bool) -> Option<u64> {
    [1500, 3000, 6000].get(attempt).copied().filter(|_| online)
}

/// `hasUsableHomeNextUpMetadata` (`HomeScreen.kt:1552-1562`): a resolved title and any artwork. A
/// cached card of the current seed with usable metadata skips the next-up resolution
/// (`cachedResolvedNextUpItems`, `:700-712`).
pub fn has_usable_next_up_metadata(item: &ContinueWatchingItem) -> bool {
    let has_resolved_title =
        !item.title.trim().is_empty() && !item.title.eq_ignore_ascii_case(&item.parent_meta_id);
    let has_artwork = [
        &item.image_url,
        &item.poster,
        &item.background,
        &item.episode_thumbnail,
    ]
    .into_iter()
    .any(|value| value.as_deref().is_some_and(|value| !value.trim().is_empty()));
    has_resolved_title && has_artwork
}

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
pub struct NextUpCache {
    next_up: Vec<CachedItem>,
    in_progress: Vec<CachedInProgressItem>,
}

#[derive(Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
struct CachedItem {
    content_id: String,
    content_type: String,
    name: String,
    poster: Option<String>,
    backdrop: Option<String>,
    logo: Option<String>,
    video_id: String,
    season: Option<i32>,
    episode: Option<i32>,
    episode_title: Option<String>,
    episode_thumbnail: Option<String>,
    pause_description: Option<String>,
    released: Option<String>,
    #[serde(default)]
    has_aired: bool,
    last_watched: i64,
    sort_timestamp: i64,
    #[serde(default)]
    is_release_alert: bool,
    #[serde(default)]
    is_new_season_release: bool,
    seed_season: Option<i32>,
    seed_episode: Option<i32>,
    #[serde(default)]
    excluded_seasons: BTreeSet<i32>,
}

impl CachedItem {
    /// The seed the card was resolved from (`seedSeason`, `seedEpisode`, `lastWatched`).
    fn seed(&self) -> Seed {
        Seed {
            id: self.content_id.clone(),
            kind: self.content_type.clone(),
            season: self.seed_season.unwrap_or_default(),
            episode: self.seed_episode.unwrap_or_default(),
            timestamp: self.last_watched,
            excluded: self.excluded_seasons.clone(),
            is_rewatch_run: false,
        }
    }

    /// The card for `seed`, unless the seed changed since it was cached
    /// (`hasHomeNextUpSeedChangedFromCache`; a card without its seed episode never changed) or it
    /// is unaired without `show_unaired`.
    fn card(&self, seed: &Seed, now: i64, show_unaired: bool) -> Option<(i64, ContinueWatchingItem)> {
        if let (Some(season), Some(episode)) = (self.seed_season, self.seed_episode)
            && (season != seed.season || episode != seed.episode)
        {
            return None;
        }
        if self.video_id.trim().is_empty() {
            return None;
        }
        let aired = parse_episode_release_epoch_ms_in(self.released.as_deref(), &SystemZone)
            .map_or(self.has_aired, |release| now >= release);
        if !aired && !show_unaired {
            return None;
        }
        let mut entry = WatchProgressEntry::new(&seed.kind, &seed.id, &seed.kind, &self.video_id, &self.name);
        entry.poster.clone_from(&self.poster);
        entry.logo.clone_from(&self.logo);
        entry.background.clone_from(&self.backdrop);
        entry.season_number = self.season;
        entry.episode_number = self.episode;
        entry.episode_title.clone_from(&self.episode_title);
        entry.episode_thumbnail.clone_from(&self.episode_thumbnail);
        entry.pause_description.clone_from(&self.pause_description);
        let mut item = entry.to_continue_watching_item();
        seed.mark(&mut item);
        item.released.clone_from(&self.released);
        Some((seed.update_alert(&mut item, now), item))
    }
}

impl NextUpCache {
    /// `getInProgressSnapshot` as fallback cards by progress key.
    pub fn in_progress_by_key(&self) -> HashMap<String, ContinueWatchingItem> {
        cached_in_progress_by_key(&self.in_progress)
    }

    /// The in-progress half of `saveContinueWatchingSnapshots`; `true` when it changed.
    pub fn replace_in_progress(&mut self, entries: &[WatchProgressEntry]) -> bool {
        let updated = build_in_progress_snapshot(entries, &self.in_progress);
        if self.in_progress == updated {
            return false;
        }
        self.in_progress = updated;
        true
    }

    /// `cachedNextUpItems` (`HomeScreen.kt:423-491`): the cached cards of the current seeds whose
    /// seed did not change, whatever their metadata (the ones without usable metadata are shown
    /// while they resolve, see [`has_usable_next_up_metadata`]), plus, until the seed sources have
    /// loaded (`shouldValidateMissingNextUpSeeds` false), the cards whose title has no current
    /// seed yet unless it is hidden, dropped or dismissed. Unaired cards only with `show_unaired`
    /// (`cachedNextUpHasAired`).
    pub fn restore(
        &self,
        candidates: &[Seed],
        now: i64,
        show_unaired: bool,
        validate_missing_seeds: bool,
        is_hidden_or_dismissed: impl Fn(&str) -> bool,
    ) -> Vec<(i64, ContinueWatchingItem)> {
        let current: HashMap<_, _> = candidates
            .iter()
            .map(|seed| ((seed.id.as_str(), seed.kind.as_str()), seed))
            .collect();
        self.next_up
            .iter()
            .filter_map(|cached| {
                match current.get(&(cached.content_id.as_str(), cached.content_type.as_str())) {
                    Some(seed) => {
                        // Only a card of the same seed episode is kept.
                        if cached.seed_season != Some(seed.season)
                            || cached.seed_episode != Some(seed.episode)
                            || cached.excluded_seasons != seed.excluded
                        {
                            return None;
                        }
                        cached.card(seed, now, show_unaired)
                    }
                    None if !validate_missing_seeds
                        && current.keys().all(|(id, _)| *id != cached.content_id)
                        && !is_hidden_or_dismissed(&cached.content_id) =>
                    {
                        cached.card(&cached.seed(), now, show_unaired)
                    }
                    None => None,
                }
            })
            .collect()
    }

    /// `cachedFallbackItem` of `resolveHomeNextUpCandidate` (`HomeScreen.kt:762`): the cached card
    /// of the seed's title unless the seed changed, whatever its metadata.
    pub fn fallback_item(&self, seed: &Seed, now: i64, show_unaired: bool) -> Option<ContinueWatchingItem> {
        self.next_up
            .iter()
            .find(|cached| cached.content_id == seed.id && cached.content_type == seed.kind)
            .and_then(|cached| cached.card(seed, now, show_unaired))
            .map(|(_, item)| item)
    }

    pub fn replace(&mut self, candidates: &[Seed], items: &[(i64, ContinueWatchingItem)], now: i64) -> bool {
        let current: HashMap<_, _> = candidates
            .iter()
            .map(|seed| ((seed.id.as_str(), seed.kind.as_str()), seed))
            .collect();
        let updated: Vec<_> = items
            .iter()
            .filter_map(|(timestamp, item)| {
                let seed = current.get(&(item.parent_meta_id.as_str(), item.parent_meta_type.as_str()))?;
                Some(CachedItem {
                    content_id: seed.id.clone(),
                    content_type: seed.kind.clone(),
                    name: item.title.clone(),
                    poster: item.poster.clone(),
                    backdrop: item.background.clone(),
                    logo: item.logo.clone(),
                    video_id: item.video_id.clone(),
                    season: item.season_number,
                    episode: item.episode_number,
                    episode_title: item.episode_title.clone(),
                    episode_thumbnail: item.episode_thumbnail.clone(),
                    pause_description: item.pause_description.clone(),
                    released: item.released.clone(),
                    has_aired: is_episode_release_aired(item.released.as_deref(), now).unwrap_or(true),
                    last_watched: seed.timestamp,
                    sort_timestamp: *timestamp,
                    is_release_alert: item.is_release_alert,
                    is_new_season_release: item.is_new_season_release,
                    seed_season: Some(seed.season),
                    seed_episode: Some(seed.episode),
                    excluded_seasons: seed.excluded.clone(),
                })
            })
            .collect();
        if self.next_up == updated {
            return false;
        }
        self.next_up = updated;
        true
    }
}

#[derive(Debug)]
pub struct IncompleteMetadata;

impl Seed {
    /// The seed of one finished episode entry (`ResumePromptRepository` asks for the episode
    /// after it with `nextReleasedEpisodeAfter`).
    pub fn from_entry(entry: &WatchProgressEntry) -> Option<Self> {
        Some(Self {
            id: entry.parent_meta_id.clone(),
            kind: entry.parent_meta_type.clone(),
            season: entry.season_number?,
            episode: entry.episode_number?,
            timestamp: entry.last_updated_epoch_ms,
            excluded: BTreeSet::new(),
            is_rewatch_run: false,
        })
    }

    /// The seed of a series only its rewatch run puts in the row.
    pub fn of_run(run: &RewatchRunPosition) -> Self {
        Self {
            id: run.content_id.clone(),
            kind: "series".into(),
            season: run.season_number,
            episode: run.episode_number,
            timestamp: run.marked_at_epoch_ms,
            excluded: BTreeSet::new(),
            is_rewatch_run: true,
        }
    }

    /// `nextUpSeedSeasonNumber` and `nextUpSeedEpisodeNumber` of the card.
    pub fn mark(&self, item: &mut ContinueWatchingItem) {
        item.is_next_up = true;
        item.next_up_seed_season_number = Some(self.season);
        item.next_up_seed_episode_number = Some(self.episode);
    }

    pub fn update_alert(&self, item: &mut ContinueWatchingItem, now: i64) -> i64 {
        let release =
            parse_episode_release_epoch_ms_in(item.released.as_deref(), &SystemZone).filter(|&instant| {
                instant > self.timestamp && (0..ALERT_WINDOW_MS).contains(&now.saturating_sub(instant))
            });
        item.is_release_alert = release.is_some();
        item.is_new_season_release =
            release.is_some() && item.season_number.is_some_and(|season| season != self.season);
        release.unwrap_or(self.timestamp)
    }

    #[cfg(test)]
    pub fn resolve(&self, meta: &MetaDetails, today: &str, now: i64) -> Option<ContinueWatchingItem> {
        self.resolve_candidate(meta, today, now, true, None)
            .ok()
            .flatten()
            .map(|(_, item)| item)
    }

    /// `resolveHomeNextUpCandidate` (`HomeScreen.kt:1611-1700`): the next episode's card, with the
    /// cached card's metadata filling its blanks before the usability check
    /// (`classifyHomeNextUpCandidateMetadata`, `:1589-1609`).
    pub fn resolve_candidate(
        &self,
        meta: &MetaDetails,
        today: &str,
        now: i64,
        show_unaired: bool,
        cached_fallback: Option<&ContinueWatchingItem>,
    ) -> Result<Option<(i64, ContinueWatchingItem)>, IncompleteMetadata> {
        // A run offers the first step after it that may be shown. When none may be yet, the card ends
        // there instead of falling back to a position the user has already finished.
        let run_step = self
            .is_rewatch_run
            .then(|| offerable_episode_after_run(meta, (self.season, self.episode), show_unaired, today))
            .flatten();
        let video = if run_step.is_none()
            && self.is_rewatch_run
            && has_episode_after_run(meta, (self.season, self.episode))
        {
            None
        } else {
            run_step.or_else(|| self.next_video(meta, today, now, show_unaired))
        };
        let Some(video) = video else {
            return Ok(None);
        };
        let mut item = self
            .card(meta, video)
            .with_fallback_metadata(cached_fallback, false);
        if !has_usable_next_up_metadata(&item) {
            return Err(IncompleteMetadata);
        }
        Ok(Some((self.update_alert(&mut item, now), item)))
    }

    fn next_video<'meta>(
        &self,
        meta: &'meta MetaDetails,
        today: &str,
        now: i64,
        show_unaired: bool,
    ) -> Option<&'meta MetaVideo> {
        let mut episodes: Vec<_> = meta
            .videos
            .iter()
            .filter(|video| {
                video
                    .season
                    .is_some_and(|season| season > 0 && !self.excluded.contains(&season))
            })
            .collect();
        episodes.sort_by_key(|video| (video.season, video.episode.unwrap_or(0)));
        let index = episodes
            .iter()
            .position(|video| video.season == Some(self.season) && video.episode == Some(self.episode))
            .or_else(|| {
                (self.season == 1 && self.episode > 0 && episodes.first()?.season != episodes.last()?.season)
                    .then(|| self.episode as usize - 1)
            })?;
        let previous = episodes.get(index)?.season;
        episodes[index + 1..]
            .iter()
            .find(|video| surface(video, previous, today, now, show_unaired))
            .copied()
    }

    fn card(&self, meta: &MetaDetails, video: &MetaVideo) -> ContinueWatchingItem {
        let id = if video.id.trim().is_empty() {
            build_playback_video_id(&self.id, video.season, video.episode, None)
        } else {
            video.id.clone()
        };
        let mut entry = WatchProgressEntry::new(&self.kind, &self.id, &self.kind, &id, &meta.name);
        entry.poster.clone_from(&meta.poster);
        entry.logo.clone_from(&meta.logo);
        entry.background.clone_from(&meta.background);
        entry.season_number = video.season;
        entry.episode_number = video.episode;
        entry.episode_title = Some(video.title.clone());
        entry.episode_thumbnail.clone_from(&video.thumbnail);
        entry.pause_description.clone_from(&video.overview);
        let mut item = entry.to_continue_watching_item();
        self.mark(&mut item);
        item.released = video.released.clone().filter(|raw| !raw.trim().is_empty());
        item
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::continue_watching::merge_home_items;

    const TODAY: &str = "2024-06-01";
    const NOW: i64 = 1_717_200_000_000;

    fn progress(episode: i32, timestamp: i64, completed: bool) -> WatchProgressEntry {
        let mut entry =
            WatchProgressEntry::new("series", "tt1", "series", &format!("tt1:1:{episode}"), "Show");
        entry.season_number = Some(1);
        entry.episode_number = Some(episode);
        entry.last_position_ms = 80_000;
        entry.duration_ms = 400_000;
        entry.last_updated_epoch_ms = timestamp;
        entry.is_completed = completed;
        entry
    }

    fn video(season: i32, episode: i32, date: Option<&str>) -> MetaVideo {
        MetaVideo {
            season: Some(season),
            episode: Some(episode),
            released: date.map(str::to_owned),
            available: true,
            ..MetaVideo::default()
        }
    }

    fn show(videos: Vec<MetaVideo>) -> MetaDetails {
        MetaDetails {
            name: "Show".into(),
            poster: Some("art".into()),
            videos,
            ..MetaDetails::default()
        }
    }

    #[test]
    fn furthest_marker_beats_rewatch_but_not_active_resume() {
        let mut mark = WatchedItem::new("tt1", "series", "Show", Some(2), Some(1));
        mark.marked_at_epoch_ms = 20;
        let mut entries = vec![progress(3, 30, true), progress(4, 19, false)];
        let watched = [mark];
        let result = seeds(&entries, &watched, true);
        assert_eq!(
            (result[0].season, result[0].episode, result[0].timestamp),
            (2, 1, 20)
        );
        entries[1].last_updated_epoch_ms = 20;
        assert!(seeds(&entries, &watched, true).is_empty());
    }

    #[test]
    fn specials_title_marks_and_malformed_ids_are_not_seeds() {
        let watched = [
            WatchedItem::new("tt1", "series", "Show", Some(0), Some(1)),
            WatchedItem::new("tt1", "series", "Show", None, None),
            WatchedItem::new(" IMDb: ", "tv", "Show", Some(1), Some(1)),
            WatchedItem::new("tt1", "movie", "Film", Some(1), Some(1)),
        ];
        assert!(seeds(&[], &watched, true).is_empty());
    }

    #[test]
    fn future_episode_uses_actual_id_and_cannot_be_marked() {
        let seed = seeds(&[progress(1, 10, true)], &[], true).remove(0);
        let mut next = video(1, 2, Some("2099-01-01"));
        next.id = "custom".into();
        next.thumbnail = Some("thumb".into());
        let meta = show(vec![next, video(1, 1, None)]);
        let item = seed.resolve(&meta, TODAY, NOW).unwrap();
        assert!(item.is_next_up);
        assert_eq!(item.video_id, "custom");
        assert_eq!(item.image_url.as_deref(), Some("thumb"));
        assert_eq!(item.resume_position_ms, 0);
        assert!(!crate::watched::can_mark_continue_watching_watched(
            &item,
            |date| crate::series::is_released_by(date, true, NOW)
        ));
    }

    #[test]
    fn episode_alert_requires_a_release_after_the_seed_and_within_sixty_days() {
        let mut seed = seeds(&[progress(1, NOW - 1, true)], &[], true).remove(0);
        let meta = show(vec![
            video(1, 1, None),
            video(1, 2, Some("2024-06-01T02:00:00+02:00")),
        ]);
        for (now, active) in [
            (NOW - 1, false),
            (NOW, true),
            (NOW + ALERT_WINDOW_MS - 1, true),
            (NOW + ALERT_WINDOW_MS, false),
        ] {
            let (time, item) = seed
                .resolve_candidate(&meta, TODAY, now, true, None)
                .unwrap()
                .unwrap();
            assert_eq!(time, if active { NOW } else { seed.timestamp });
            assert_eq!(item.is_release_alert, active);
            assert!(!item.is_new_season_release);
        }
        for timestamp in [NOW, NOW + 1] {
            seed.timestamp = timestamp;
            assert!(!seed.resolve(&meta, TODAY, NOW + 2).unwrap().is_release_alert);
        }
    }

    #[test]
    fn cached_season_alert_uses_release_priority_only_while_active() {
        let candidates = seeds(&[progress(1, 10, true)], &[], true);
        let meta = show(vec![video(1, 1, None), video(2, 1, Some(TODAY))]);
        let pair = candidates[0]
            .resolve_candidate(&meta, TODAY, NOW, true, None)
            .unwrap()
            .unwrap();
        assert!(pair.1.is_release_alert && pair.1.is_new_season_release);
        let mut cache = NextUpCache::default();
        cache.replace(&candidates, &[pair], NOW);
        let mut raw = serde_json::to_value(cache).unwrap();
        let cached = &mut raw["nextUp"][0];
        assert_eq!(cached["lastWatched"], 10);
        assert_eq!(cached["sortTimestamp"], NOW);
        for key in ["isReleaseAlert", "isNewSeasonRelease"] {
            assert_eq!(cached.as_object_mut().unwrap().remove(key).unwrap(), true);
        }
        let legacy: NextUpCache = serde_json::from_value(raw).unwrap();
        let resume = progress(1, NOW - 1, false);
        for (now, active) in [(NOW - 1, false), (NOW, true), (NOW + ALERT_WINDOW_MS, false)] {
            let items = legacy.restore(&candidates, now, true, true, |_| false);
            assert_eq!(items[0].1.is_new_season_release, active);
            assert_eq!(items[0].1.is_release_alert, active);
            let row = merge_home_items(std::slice::from_ref(&resume), &items);
            assert_eq!(row[0].is_next_up, active);
        }
    }

    #[test]
    fn finished_entry_seeds_its_next_released_episode() {
        let entry = progress(1, 10, true);
        let seed = Seed::from_entry(&entry).unwrap();
        let meta = show(vec![
            video(1, 1, None),
            video(1, 2, Some("2099-01-01")),
            video(1, 3, None),
        ]);
        // The unaired episode is skipped; an undated one counts as released.
        let skipped = seed
            .resolve_candidate(&meta, TODAY, NOW, false, None)
            .unwrap()
            .unwrap()
            .1;
        assert_eq!(skipped.video_id, "tt1:1:3");
        let aired = show(vec![video(1, 1, None), video(1, 2, Some("2024-05-01"))]);
        let item = seed
            .resolve_candidate(&aired, TODAY, NOW, false, None)
            .unwrap()
            .unwrap()
            .1;
        assert_eq!(item.video_id, "tt1:1:2");
        let mut movie = entry.clone();
        movie.season_number = None;
        assert!(Seed::from_entry(&movie).is_none());
    }

    #[test]
    fn most_recent_marker_wins_without_furthest_preference() {
        let entries = [progress(5, 10, true), progress(2, 30, true)];
        let furthest = seeds(&entries, &[], true).remove(0);
        assert_eq!((furthest.episode, furthest.timestamp), (5, 10));
        let recent = seeds(&entries, &[], false).remove(0);
        assert_eq!((recent.episode, recent.timestamp), (2, 30));
    }

    #[test]
    fn hidden_unaired_episodes_need_an_aired_date() {
        let seed = seeds(&[progress(1, 10, true)], &[], true).remove(0);
        for (date, shown, hidden) in [
            (None, true, true),
            (Some("2024-05-31"), true, true),
            (Some("2024-06-05"), true, false),
            (Some("2099-01-01"), true, false),
        ] {
            let meta = show(vec![video(1, 1, None), video(1, 2, date)]);
            assert_eq!(
                seed.resolve_candidate(&meta, TODAY, NOW, true, None)
                    .unwrap()
                    .is_some(),
                shown
            );
            assert_eq!(
                seed.resolve_candidate(&meta, TODAY, NOW, false, None)
                    .unwrap()
                    .is_some(),
                hidden
            );
        }
        let rollover = show(vec![video(1, 1, None), video(2, 1, Some("2024-06-05"))]);
        assert!(
            seed.resolve_candidate(&rollover, TODAY, NOW, true, None)
                .unwrap()
                .is_some()
        );
        assert!(
            seed.resolve_candidate(&rollover, TODAY, NOW, false, None)
                .unwrap()
                .is_none()
        );
        let mut missing = video(1, 2, Some("2024-06-05"));
        missing.available = false;
        let unavailable = show(vec![video(1, 1, None), missing]);
        assert!(
            seed.resolve_candidate(&unavailable, TODAY, NOW, true, None)
                .unwrap()
                .is_some()
        );
        assert!(
            seed.resolve_candidate(&unavailable, TODAY, NOW, false, None)
                .unwrap()
                .is_none()
        );
        let candidates = vec![seed];
        let future = show(vec![video(1, 1, None), video(1, 2, Some("2099-01-01"))]);
        let pair = candidates[0]
            .resolve_candidate(&future, TODAY, NOW, true, None)
            .unwrap()
            .unwrap();
        let mut cache = NextUpCache::default();
        cache.replace(&candidates, &[pair], NOW);
        assert_eq!(cache.restore(&candidates, NOW, true, true, |_| false).len(), 1);
        assert!(cache.restore(&candidates, NOW, false, true, |_| false).is_empty());
    }

    #[test]
    fn rollover_requires_explicit_date_within_seven_days() {
        let seed = seeds(&[progress(1, 10, true)], &[], true).remove(0);
        for (date, expected) in [
            (None, false),
            (Some("2024-06-08"), true),
            (Some("2024-06-09"), false),
            (Some("2024-05-01"), true),
        ] {
            let meta = show(vec![video(1, 1, None), video(2, 1, date)]);
            assert_eq!(seed.resolve(&meta, TODAY, NOW).is_some(), expected);
        }
    }

    #[test]
    fn absolute_numbering_skips_specials_and_stops_at_finale() {
        let meta = show(vec![
            video(0, 1, None),
            video(1, 1, None),
            video(2, 1, None),
            video(2, 2, None),
        ]);
        let seed = seeds(&[progress(2, 10, true)], &[], true).remove(0);
        assert_eq!(seed.resolve(&meta, TODAY, NOW).unwrap().video_id, "tt1:2:2");
        let last = seeds(&[progress(3, 10, true)], &[], true).remove(0);
        assert!(last.resolve(&meta, TODAY, NOW).is_none());
    }

    #[test]
    fn excludes_seasons_and_undated_unavailable_episodes() {
        let mut entry = progress(1, 10, true);
        entry.excluded_next_up_seasons.insert(2);
        let seed = seeds(&[entry], &[], true).remove(0);
        let mut missing = video(1, 2, None);
        missing.available = false;
        let meta = show(vec![video(1, 1, None), missing, video(2, 1, Some("2024-01-01"))]);
        assert!(seed.resolve(&meta, TODAY, NOW).is_none());
    }

    #[test]
    fn snapshot_round_trip_uses_current_timestamp_and_preserves_other_section() {
        let mut candidates = seeds(&[progress(1, 10, true)], &[], true);
        let mut meta = show(vec![video(1, 1, None), video(1, 2, Some("2099-01-01"))]);
        meta.videos[1].thumbnail = Some("thumb".into());
        meta.videos[1].title = "Second episode".into();
        let item = candidates[0].resolve(&meta, TODAY, NOW).unwrap();
        let mut cache: NextUpCache = serde_json::from_value(serde_json::json!({"inProgress":[{
            "contentId":"tt9","contentType":"movie","name":"Film","videoId":"tt9",
            "position":5,"duration":10,"lastWatched":3
        }]}))
        .unwrap();
        let items = [(10, item.clone())];
        assert!(cache.replace(&candidates, &items, NOW));
        assert!(!cache.replace(&candidates, &items, NOW));
        let raw = serde_json::to_value(cache).unwrap();
        assert_eq!(raw["inProgress"][0]["name"], "Film");
        assert_eq!(raw["nextUp"][0]["hasAired"], false);
        let restored: NextUpCache = serde_json::from_value(raw).unwrap();
        candidates[0].timestamp = 50;
        assert_eq!(
            restored.restore(&candidates, NOW, true, true, |_| false),
            [(50, item)]
        );
    }

    #[test]
    fn cache_drops_missing_changed_or_excluded_seeds_and_keeps_unusable_art() {
        let mut candidates = seeds(&[progress(1, 10, true)], &[], true);
        let meta = show(vec![video(1, 1, None), video(1, 2, None)]);
        let mut cache = NextUpCache::default();
        cache.replace(
            &candidates,
            &[(10, candidates[0].resolve(&meta, TODAY, NOW).unwrap())],
            NOW,
        );
        assert!(cache.restore(&[], NOW, true, true, |_| false).is_empty());
        assert!(
            cache
                .restore(
                    &seeds(&[progress(2, 20, true)], &[], true),
                    NOW,
                    true,
                    true,
                    |_| false
                )
                .is_empty()
        );
        candidates[0].excluded.insert(1);
        assert!(cache.restore(&candidates, NOW, true, true, |_| false).is_empty());
        candidates[0].excluded.clear();
        // A card without usable metadata is still shown (`cachedNextUpItems`); it only does not
        // skip the resolution (RCW-04).
        cache.next_up[0].poster = None;
        cache.next_up[0].backdrop = None;
        cache.next_up[0].episode_thumbnail = None;
        let shown = cache.restore(&candidates, NOW, true, true, |_| false);
        assert_eq!(shown.len(), 1);
        assert!(!has_usable_next_up_metadata(&shown[0].1));
    }

    #[test]
    fn missing_metadata_retries_but_series_end_is_conclusive() {
        let seed = seeds(&[progress(1, 10, true)], &[], true).remove(0);
        let mut meta = show(vec![video(1, 1, None)]);
        assert!(matches!(
            seed.resolve_candidate(&meta, TODAY, NOW, true, None),
            Ok(None)
        ));
        meta.videos.push(video(1, 2, None));
        meta.name = seed.id.clone();
        assert!(seed.resolve_candidate(&meta, TODAY, NOW, true, None).is_err());
        meta.name = "Show".into();
        meta.poster = None;
        assert!(seed.resolve_candidate(&meta, TODAY, NOW, true, None).is_err());
    }

    /// `shouldValidateMissingNextUpSeeds` (`HomeScreen.kt:410-446`): before the seed sources load,
    /// a cached card whose title has no current seed yet stays (unless hidden or dismissed); once
    /// they load it goes. A changed seed always drops the card.
    #[test]
    fn cached_next_up_without_a_seed_stays_until_the_seed_sources_load() {
        let candidates = seeds(&[progress(1, 10, true)], &[], true);
        let meta = show(vec![video(1, 1, None), video(1, 2, None)]);
        let mut cache = NextUpCache::default();
        cache.replace(
            &candidates,
            &[(10, candidates[0].resolve(&meta, TODAY, NOW).unwrap())],
            NOW,
        );
        let kept = cache.restore(&[], NOW, true, false, |_| false);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].0, 10);
        assert_eq!(kept[0].1.video_id, "tt1:1:2");
        assert!(cache.restore(&[], NOW, true, false, |id| id == "tt1").is_empty());
        assert!(cache.restore(&[], NOW, true, true, |_| false).is_empty());
        let changed = seeds(&[progress(2, 20, true)], &[], true);
        assert!(cache.restore(&changed, NOW, true, false, |_| false).is_empty());
    }

    /// `classifyHomeNextUpCandidateMetadata` (`HomeScreen.kt:1589-1609`): the cached card fills
    /// the fresh card's blanks before the usability check, and only for the same seed.
    #[test]
    fn next_up_candidate_takes_cached_metadata_before_the_usability_check() {
        let candidates = seeds(&[progress(1, 10, true)], &[], true);
        let meta = show(vec![video(1, 1, None), video(1, 2, None)]);
        let mut cache = NextUpCache::default();
        cache.replace(
            &candidates,
            &[(10, candidates[0].resolve(&meta, TODAY, NOW).unwrap())],
            NOW,
        );
        let mut sparse = meta.clone();
        sparse.poster = None;
        assert!(
            candidates[0]
                .resolve_candidate(&sparse, TODAY, NOW, true, None)
                .is_err()
        );
        let fallback = cache.fallback_item(&candidates[0], NOW, true);
        let (_, item) = candidates[0]
            .resolve_candidate(&sparse, TODAY, NOW, true, fallback.as_ref())
            .unwrap()
            .unwrap();
        assert_eq!(item.poster.as_deref(), Some("art"));
        assert_eq!(item.video_id, "tt1:1:2");
        let changed = seeds(&[progress(2, 20, true)], &[], true).remove(0);
        assert!(cache.fallback_item(&changed, NOW, true).is_none());
    }

    /// `hasUsableHomeNextUpMetadata` (`HomeScreen.kt:1552-1562`): any of the four artworks.
    #[test]
    fn usable_next_up_needs_a_title_and_any_artwork() {
        let mut item =
            WatchProgressEntry::new("series", "tt1", "series", "tt1:1:2", "Show").to_continue_watching_item();
        item.image_url = None;
        assert!(!has_usable_next_up_metadata(&item));
        item.episode_thumbnail = Some("thumb".into());
        assert!(has_usable_next_up_metadata(&item));
        item.title = "TT1".into();
        assert!(!has_usable_next_up_metadata(&item));
    }

    /// `HomeScreenTest.home next up waits for the selected seed source before resolving or
    /// clearing cache`.
    #[test]
    fn next_up_waits_for_the_selected_seed_source() {
        assert!(!is_seed_source_loaded(false, false, true, true));
        assert!(!is_seed_source_loaded(false, true, false, true));
        assert!(!is_seed_source_loaded(false, true, true, false));
        assert!(is_seed_source_loaded(false, true, true, true));
        assert!(is_seed_source_loaded(true, true, false, false));
    }

    /// Simkl keeps `ownsCompletedHistoryProjection = false`: its progress rows are paused
    /// playback sessions only (`toSimklProgressEntries`), so next up seeds from the watched
    /// history (`HomeScreen.kt:266-268`, `buildHomeNextUpSeedCandidates`).
    #[test]
    fn simkl_next_up_seeds_from_watched_history() {
        let mut paused = progress(1, 5_000, false);
        paused.parent_meta_id = "tt2".into();
        paused.video_id = "tt2:1:1".into();
        paused.source = "simkl_playback".into();
        let mut watched = WatchedItem::new("tt1", "series", "Show", Some(1), Some(3));
        watched.marked_at_epoch_ms = 1_700_000_000_000;
        let dropped = WatchedItem::new("tt3", "series", "Dropped", Some(2), Some(1));
        let history = next_up_watched_items(
            crate::tracking::WatchProgressSource::Simkl,
            vec![watched.clone(), dropped],
            |id| id == "tt3",
        );
        let result = seeds(std::slice::from_ref(&paused), &history, true);
        assert_eq!(
            result
                .iter()
                .map(|seed| (seed.id.as_str(), seed.season, seed.episode))
                .collect::<Vec<_>>(),
            [("tt1", 1, 3)]
        );
        // `HomeScreenTest.provider-owned completed history ignores the separate watched
        // projection`.
        for source in [
            crate::tracking::WatchProgressSource::Trakt,
            crate::tracking::WatchProgressSource::MdbList,
        ] {
            assert!(next_up_watched_items(source, vec![watched.clone()], |_| false).is_empty());
        }
    }

    #[test]
    fn retries_are_bounded_and_only_online() {
        assert_eq!(
            (0..4)
                .map(|attempt| retry_delay_ms(attempt, true))
                .collect::<Vec<_>>(),
            [Some(1500), Some(3000), Some(6000), None]
        );
        assert_eq!(retry_delay_ms(0, false), None);
    }

    #[test]
    fn merge_keeps_one_card_and_progress_wins_ties() {
        let seed = seeds(&[progress(1, 10, true)], &[], true).remove(0);
        let meta = show(vec![video(1, 1, None), video(1, 2, None)]);
        let next = [(10, seed.resolve(&meta, TODAY, NOW).unwrap())];
        for (time, wins) in [(9, true), (10, false), (11, false)] {
            let row = merge_home_items(&[progress(1, time, false)], &next);
            assert_eq!(row.len(), 1);
            assert_eq!(row[0].is_next_up, wins);
        }
    }

    /// `buildHomeContinueWatchingItems` (`HomeScreen.kt:1747-1762`): the cached in-progress cards
    /// only fill the metadata of live rows; with no live rows (an offline Trakt start) they show
    /// nothing.
    #[test]
    fn cached_in_progress_cards_never_become_rows() {
        let mut entry = WatchProgressEntry::new("movie", "tt123", "movie", "tt123", "Film");
        entry.poster = Some("poster.jpg".into());
        entry.last_position_ms = 60_000;
        entry.duration_ms = 3_600_000;
        entry.last_updated_epoch_ms = 1_700_000_000_000;
        let mut cache = NextUpCache::default();
        assert!(cache.replace_in_progress(std::slice::from_ref(&entry)));
        let cached = cache.in_progress_by_key();
        assert!(crate::continue_watching::merge_home_items_with_cache(&[], &cached, &[]).is_empty());
        let mut sparse = entry.clone();
        sparse.poster = None;
        let row = crate::continue_watching::merge_home_items_with_cache(&[sparse], &cached, &[]);
        assert_eq!(row.len(), 1);
        assert_eq!(row[0].poster.as_deref(), Some("poster.jpg"));
    }
}
