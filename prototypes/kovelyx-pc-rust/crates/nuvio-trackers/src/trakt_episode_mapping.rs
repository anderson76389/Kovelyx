//! The pure half of `TraktEpisodeMappingService.kt`: mapping episode numbers between addon
//! metadata (multi-season, often for anime) and Trakt (often absolute numbering), by a unique
//! normalized title, else by air date, else by number or the global sorted index. The shell
//! fetches and caches the lists.

use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use nuvio_core::meta::MetaVideo;
use nuvio_core::release_date::{SystemZone, parse_episode_release_epoch_ms_in};
use regex::Regex;
use serde::Deserialize;

use crate::trakt_ids::parse_trakt_content_ids;
use crate::trakt_sync::remote::parse_trakt_timestamp;

/// `EpisodeMappingEntry`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EpisodeMappingEntry {
    pub season: i32,
    pub episode: i32,
    pub title: Option<String>,
    pub video_id: Option<String>,
    pub aired_at_ms: Option<i64>,
}

/// `TraktEpisodeResolution`: the Trakt number of an addon episode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TraktEpisodeResolution {
    /// The same as the addon's.
    Unchanged,
    Mapped(EpisodeMappingEntry),
    /// Not known: a list could not be read, or no episode matches.
    Unavailable,
}

/// `AddonEpisodeResolution`: the addon number of a Trakt episode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AddonEpisodeResolution {
    /// The same as Trakt's.
    Unchanged,
    Mapped(EpisodeMappingEntry),
    /// Not known: a list could not be read.
    Unavailable,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct TraktSeasonEpisodeDto {
    #[serde(default)]
    pub number: Option<i32>,
    #[serde(default)]
    pub season: Option<i32>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub first_aired: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct TraktSeasonDto {
    #[serde(default)]
    pub number: Option<i32>,
    #[serde(default)]
    pub episodes: Option<Vec<TraktSeasonEpisodeDto>>,
}

/// `hasSameSeasonStructure`: the same episode count in every season.
pub fn has_same_season_structure(addon: &[EpisodeMappingEntry], trakt: &[EpisodeMappingEntry]) -> bool {
    let counts = |episodes: &[EpisodeMappingEntry]| {
        let mut per_season: HashMap<i32, usize> = HashMap::new();
        for episode in episodes {
            *per_season.entry(episode.season).or_default() += 1;
        }
        per_season
    };
    counts(addon) == counts(trakt)
}

/// `hasSameSeasonNumbers`: the same seasons, whatever their episode counts.
pub fn has_same_season_numbers(addon: &[EpisodeMappingEntry], trakt: &[EpisodeMappingEntry]) -> bool {
    let seasons = |episodes: &[EpisodeMappingEntry]| {
        episodes
            .iter()
            .map(|episode| episode.season)
            .filter(|season| *season > 0)
            .collect::<HashSet<i32>>()
    };
    seasons(addon) == seasons(trakt)
}

static NON_ALPHANUMERIC: LazyLock<Regex> = LazyLock::new(|| Regex::new("[^a-z0-9]+").unwrap());
static COLLAPSED_SPACES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+").unwrap());
static GENERIC_TITLE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(episode|ep|e) \d+$").unwrap());

/// `normalizeEpisodeTitle`.
pub fn normalize_episode_title(title: Option<&str>) -> String {
    let Some(title) = title else { return String::new() };
    let lowered = title.to_lowercase();
    let spaced = NON_ALPHANUMERIC.replace_all(&lowered, " ");
    COLLAPSED_SPACES.replace_all(spaced.trim(), " ").into_owned()
}

/// `isUsefulEpisodeTitle`: not blank and not a generic "Episode 3".
pub fn is_useful_episode_title(normalized: &str) -> bool {
    !normalized.trim().is_empty() && !GENERIC_TITLE.is_match(normalized)
}

fn sorted(episodes: &[EpisodeMappingEntry]) -> Vec<&EpisodeMappingEntry> {
    let mut ordered: Vec<&EpisodeMappingEntry> = episodes.iter().collect();
    ordered.sort_by_key(|episode| (episode.season, episode.episode));
    ordered
}

/// `remapEpisodeBetweenLists`.
fn remap_between_lists(
    requested_season: i32,
    requested_episode: i32,
    requested_video_id: Option<&str>,
    requested_title: Option<&str>,
    source: &[EpisodeMappingEntry],
    target: &[EpisodeMappingEntry],
    prefer_same_number_over_index: bool,
) -> Option<EpisodeMappingEntry> {
    if source.is_empty() || target.is_empty() {
        return None;
    }
    let ordered_source = sorted(source);
    let ordered_target = sorted(target);
    let current = requested_video_id
        .filter(|id| !id.trim().is_empty())
        .and_then(|id| {
            ordered_source
                .iter()
                .find(|episode| episode.video_id.as_deref() == Some(id))
        })
        .or_else(|| {
            ordered_source
                .iter()
                .find(|episode| episode.season == requested_season && episode.episode == requested_episode)
        })
        .copied()?;
    let title = normalize_episode_title(requested_title.or(current.title.as_deref()));
    if is_useful_episode_title(&title) {
        let matches: Vec<&&EpisodeMappingEntry> = ordered_target
            .iter()
            .filter(|episode| normalize_episode_title(episode.title.as_deref()) == title)
            .collect();
        if matches.len() == 1 {
            return Some((**matches[0]).clone());
        }
    }
    let index = ordered_source.iter().position(|episode| *episode == current)?;
    let air_dates = AirDateMatcher::new(&ordered_source, &ordered_target);
    if let Some(target) = air_dates.confirmed(index) {
        return Some(ordered_target[target].clone());
    }
    if prefer_same_number_over_index
        && let Some(same) = ordered_target
            .iter()
            .find(|episode| episode.season == current.season && episode.episode == current.episode)
    {
        return Some((*same).clone());
    }
    if let Some(target) = air_dates.anchored(index) {
        let target = usize::try_from(target).ok()?;
        return ordered_target.get(target).map(|episode| (*episode).clone());
    }
    ordered_target.get(index).map(|episode| (*episode).clone())
}

/// `AIR_DATE_WINDOW_MS`: the lists disagree by up to 60 hours on the same episode.
const AIR_DATE_WINDOW_MS: i64 = 60 * 60 * 60 * 1_000;
/// `AIR_DATE_ANCHOR_DISTANCE`.
const AIR_DATE_ANCHOR_DISTANCE: usize = 30;

/// `AirDateMatcher`: pairs the episodes of two lists by when they aired.
struct AirDateMatcher<'a> {
    source: &'a [&'a EpisodeMappingEntry],
    target: &'a [&'a EpisodeMappingEntry],
    source_times: OnceCell<AiredIndex>,
    target_times: OnceCell<AiredIndex>,
}

impl<'a> AirDateMatcher<'a> {
    fn new(source: &'a [&'a EpisodeMappingEntry], target: &'a [&'a EpisodeMappingEntry]) -> Self {
        Self {
            source,
            target,
            source_times: OnceCell::new(),
            target_times: OnceCell::new(),
        }
    }

    /// `confirmed`: the only episode of that date, with a neighbour that matches its own.
    fn confirmed(&self, index: usize) -> Option<usize> {
        let target = self.candidate(index)?;
        let before = index.checked_sub(1).and_then(|before| self.candidate(before));
        let consistent =
            (target > 0 && before == Some(target - 1)) || self.candidate(index + 1) == Some(target + 1);
        consistent.then_some(target)
    }

    /// `anchored`: counted from the nearest confirmed episode.
    fn anchored(&self, index: usize) -> Option<i64> {
        (1..=AIR_DATE_ANCHOR_DISTANCE).find_map(|distance| {
            let before = index
                .checked_sub(distance)
                .and_then(|anchor| self.confirmed(anchor))
                .map(|target| target as i64 + distance as i64);
            before.or_else(|| {
                self.confirmed(index + distance)
                    .map(|target| target as i64 - distance as i64)
            })
        })
    }

    fn candidate(&self, index: usize) -> Option<usize> {
        let aired_at = self.source.get(index)?.aired_at_ms?;
        let target = self
            .target_times
            .get_or_init(|| AiredIndex::new(self.target))
            .only_within(aired_at)?;
        let back = self
            .source_times
            .get_or_init(|| AiredIndex::new(self.source))
            .only_within(self.target[target].aired_at_ms?);
        (back == Some(index)).then_some(target)
    }
}

/// `AiredIndex`: the dated episodes in air order, with their list index.
struct AiredIndex(Vec<(i64, usize)>);

impl AiredIndex {
    fn new(episodes: &[&EpisodeMappingEntry]) -> Self {
        let mut sorted: Vec<(i64, usize)> = episodes
            .iter()
            .enumerate()
            .filter_map(|(index, episode)| Some((episode.aired_at_ms?, index)))
            .collect();
        sorted.sort_by_key(|(aired_at, _)| *aired_at);
        Self(sorted)
    }

    /// `within(airedAtMs).singleOrNull()`.
    fn only_within(&self, aired_at: i64) -> Option<usize> {
        let from = self
            .0
            .partition_point(|(time, _)| *time < aired_at - AIR_DATE_WINDOW_MS);
        let mut within = self.0[from..]
            .iter()
            .take_while(|(time, _)| *time <= aired_at + AIR_DATE_WINDOW_MS);
        let (_, index) = within.next()?;
        within.next().is_none().then_some(*index)
    }
}

/// `remapEpisodeByTitleOrIndex`: addon → Trakt.
pub fn remap_episode_by_title_or_index(
    requested_season: i32,
    requested_episode: i32,
    requested_video_id: Option<&str>,
    requested_title: Option<&str>,
    addon: &[EpisodeMappingEntry],
    trakt: &[EpisodeMappingEntry],
    prefer_same_number_over_index: bool,
) -> Option<EpisodeMappingEntry> {
    remap_between_lists(
        requested_season,
        requested_episode,
        requested_video_id,
        requested_title,
        addon,
        trakt,
        prefer_same_number_over_index,
    )
}

/// `reverseRemapEpisodeByTitleOrIndex`: Trakt → addon.
pub fn reverse_remap_episode_by_title_or_index(
    requested_season: i32,
    requested_episode: i32,
    requested_title: Option<&str>,
    addon: &[EpisodeMappingEntry],
    trakt: &[EpisodeMappingEntry],
) -> Option<EpisodeMappingEntry> {
    remap_between_lists(
        requested_season,
        requested_episode,
        None,
        requested_title,
        trakt,
        addon,
        false,
    )
}

/// `parseTraktSeasonsPayload`: every episode of the numbered seasons (specials left out).
pub fn parse_trakt_seasons_payload(payload: &str) -> Vec<EpisodeMappingEntry> {
    let Ok(mut seasons) = serde_json::from_str::<Vec<TraktSeasonDto>>(payload) else {
        return Vec::new();
    };
    seasons.retain(|season| season.number.unwrap_or(0) > 0);
    seasons.sort_by_key(|season| season.number);
    seasons
        .iter()
        .flat_map(|season| {
            season.episodes.iter().flatten().filter_map(move |episode| {
                Some(EpisodeMappingEntry {
                    season: episode.season.or(season.number)?,
                    episode: episode.number?,
                    title: episode.title.clone(),
                    video_id: None,
                    aired_at_ms: parse_trakt_timestamp(episode.first_aired.as_deref()),
                })
            })
        })
        .collect()
}

/// `toEpisodeMappingEntries`: the numbered episodes of an addon meta, once each, in order.
pub fn addon_episode_entries(videos: &[MetaVideo]) -> Vec<EpisodeMappingEntry> {
    let mut seen = std::collections::HashSet::new();
    let mut entries: Vec<EpisodeMappingEntry> = videos
        .iter()
        .filter_map(|video| {
            let season = video.season.filter(|season| *season > 0)?;
            let episode = video.episode?;
            Some(EpisodeMappingEntry {
                season,
                episode,
                title: Some(video.title.clone()).filter(|title| !title.trim().is_empty()),
                video_id: Some(video.id.clone()).filter(|id| !id.trim().is_empty()),
                aired_at_ms: parse_episode_release_epoch_ms_in(video.released.as_deref(), &SystemZone),
            })
        })
        .filter(|entry| {
            seen.insert(
                entry
                    .video_id
                    .clone()
                    .unwrap_or_else(|| format!("{}:{}", entry.season, entry.episode)),
            )
        })
        .collect();
    entries.sort_by_key(|entry| (entry.season, entry.episode));
    entries
}

/// `resolveShowLookupId`: imdb, Trakt id or slug of the content id, else of the video id.
pub fn resolve_show_lookup_id(content_id: Option<&str>, video_id: Option<&str>) -> Option<String> {
    let pick = |raw: Option<&str>| {
        let ids = parse_trakt_content_ids(raw.unwrap_or_default());
        let has_any = ids.imdb.as_deref().is_some_and(|imdb| !imdb.trim().is_empty())
            || ids.trakt.is_some()
            || ids.slug.as_deref().is_some_and(|slug| !slug.trim().is_empty());
        (
            has_any,
            ids.imdb
                .filter(|imdb| !imdb.trim().is_empty())
                .or_else(|| ids.trakt.map(|trakt| trakt.to_string()))
                .or_else(|| ids.slug.filter(|slug| !slug.trim().is_empty())),
        )
    };
    let (content_has_any, content) = pick(content_id);
    if content_has_any {
        return content;
    }
    pick(video_id).1
}

/// The meta ids `fetchAddonEpisodes` tries: the id, and what follows `tmdb:` / `trakt:`.
pub fn addon_episode_id_candidates(content_id: &str) -> Vec<String> {
    let mut ids = vec![content_id.to_owned()];
    for prefix in ["tmdb:", "trakt:"] {
        if let Some(rest) = content_id.strip_prefix(prefix) {
            // `substringAfter(':')`: everything after the first colon.
            ids.push(rest.to_owned());
        }
    }
    ids.dedup();
    ids
}

/// The meta types `fetchAddonEpisodes` tries.
pub fn addon_episode_type_candidates(content_type: &str) -> Vec<String> {
    let normalized = content_type.to_lowercase();
    let mut types = Vec::new();
    if !normalized.trim().is_empty() {
        types.push(normalized.clone());
    }
    if matches!(normalized.as_str(), "series" | "tv") {
        types.push("series".into());
        types.push("tv".into());
    }
    let mut unique = Vec::new();
    for value in types {
        if !unique.contains(&value) {
            unique.push(value);
        }
    }
    unique
}

#[cfg(test)]
mod tests {
    use super::*;

    fn episode(
        season: i32,
        episode: i32,
        title: Option<&str>,
        video_id: Option<&str>,
    ) -> EpisodeMappingEntry {
        EpisodeMappingEntry {
            season,
            episode,
            title: title.map(str::to_owned),
            video_id: video_id.map(str::to_owned),
            aired_at_ms: None,
        }
    }

    fn plain(season: i32, number: i32) -> EpisodeMappingEntry {
        episode(season, number, None, None)
    }

    #[test]
    fn same_structure_compares_per_season_episode_counts() {
        let addon = [plain(1, 1), plain(1, 2), plain(2, 1)];
        assert!(!has_same_season_structure(
            &addon,
            &[plain(1, 1), plain(2, 1), plain(2, 2)]
        ));
        assert!(has_same_season_structure(
            &addon,
            &[plain(1, 1), plain(1, 2), plain(2, 1)]
        ));
    }

    #[test]
    fn forward_mapping_uses_global_sorted_index_for_anime_numbering() {
        let addon = [
            episode(1, 1, None, Some("show:1:1")),
            episode(1, 2, None, Some("show:1:2")),
            episode(2, 1, None, Some("show:2:1")),
            episode(2, 2, None, Some("show:2:2")),
        ];
        let trakt = [plain(1, 1), plain(1, 2), plain(1, 3), plain(1, 4)];
        let mapped = remap_episode_by_title_or_index(2, 1, None, None, &addon, &trakt, false).unwrap();
        assert_eq!((mapped.season, mapped.episode), (1, 3));
    }

    #[test]
    fn reverse_mapping_uses_global_sorted_index_for_trakt_absolute_numbering() {
        let addon = [plain(1, 1), plain(1, 2), plain(2, 1), plain(2, 2)];
        let trakt = [plain(1, 1), plain(1, 2), plain(1, 3), plain(1, 4)];
        let mapped = reverse_remap_episode_by_title_or_index(1, 3, None, &addon, &trakt).unwrap();
        assert_eq!((mapped.season, mapped.episode), (2, 1));
    }

    #[test]
    fn unique_normalized_title_wins_over_index() {
        let addon = [
            episode(1, 1, Some("The Storm"), None),
            episode(1, 2, Some("Aftermath"), None),
        ];
        let trakt = [
            episode(1, 1, Some("Aftermath"), None),
            episode(1, 2, Some("The Storm!"), None),
        ];
        let mapped = remap_episode_by_title_or_index(1, 1, None, None, &addon, &trakt, false).unwrap();
        assert_eq!((mapped.season, mapped.episode), (1, 2));
    }

    #[test]
    fn generic_title_falls_back_to_index() {
        let addon = [
            episode(1, 1, Some("Episode 1"), None),
            episode(2, 1, Some("Actual Title"), None),
        ];
        let trakt = [
            episode(1, 1, Some("Actual Title"), None),
            episode(1, 2, Some("Episode 1"), None),
        ];
        let mapped = remap_episode_by_title_or_index(1, 1, None, None, &addon, &trakt, false).unwrap();
        assert_eq!((mapped.season, mapped.episode), (1, 1));
    }

    #[test]
    fn duplicate_title_falls_back_to_index() {
        let addon = [
            episode(1, 1, Some("Pilot"), None),
            episode(2, 1, Some("Other"), None),
        ];
        let trakt = [
            episode(1, 1, Some("Pilot"), None),
            episode(1, 2, Some("Pilot"), None),
        ];
        let mapped = remap_episode_by_title_or_index(1, 1, None, None, &addon, &trakt, false).unwrap();
        assert_eq!((mapped.season, mapped.episode), (1, 1));
    }

    #[test]
    fn video_id_selects_source_episode_before_season_episode() {
        let addon = [
            episode(1, 1, None, Some("show:1:1")),
            episode(2, 1, None, Some("show:2:1")),
        ];
        let trakt = [plain(1, 1), plain(1, 2)];
        let mapped =
            remap_episode_by_title_or_index(1, 1, Some("show:2:1"), None, &addon, &trakt, false).unwrap();
        assert_eq!((mapped.season, mapped.episode), (1, 2));
    }

    #[test]
    fn index_outside_target_range_returns_none() {
        let addon = [plain(1, 1), plain(1, 2)];
        let trakt = [plain(1, 1)];
        assert!(remap_episode_by_title_or_index(1, 2, None, None, &addon, &trakt, false).is_none());
    }

    #[test]
    fn seasons_payload_and_lookup_ids() {
        let parsed = parse_trakt_seasons_payload(
            r#"[{"number":2,"episodes":[{"number":1,"title":"B"}]},{"number":0,"episodes":[{"number":1}]},
                {"number":1,"episodes":[{"number":1,"season":1,"title":"A"}]}]"#,
        );
        assert_eq!(
            parsed.iter().map(|e| (e.season, e.episode)).collect::<Vec<_>>(),
            [(1, 1), (2, 1)]
        );
        assert_eq!(resolve_show_lookup_id(Some("tt5"), None).as_deref(), Some("tt5"));
        assert_eq!(
            resolve_show_lookup_id(Some("tmdb:5"), Some("trakt:9")).as_deref(),
            Some("9")
        );
        assert_eq!(addon_episode_id_candidates("tmdb:42"), ["tmdb:42", "42"]);
        assert_eq!(addon_episode_type_candidates("tv"), ["tv", "series"]);
        assert_eq!(normalize_episode_title(Some("  The  Storm!! ")), "the storm");
        assert!(!is_useful_episode_title("ep 4"));
    }

    const HOUR: i64 = 60 * 60 * 1_000;
    const WEEK: i64 = 7 * 24 * HOUR;
    const START: i64 = 1_365_948_900_000;

    /// `TraktEpisodeAirDateMappingTest.weekly`: one episode a week, without the slots of `skip`.
    fn weekly(seasons: &[i32], absolute: bool, skip: &[i64], offset: i64) -> Vec<EpisodeMappingEntry> {
        let (mut total, mut slot) = (0, 0);
        let mut entries = Vec::new();
        for (index, count) in seasons.iter().enumerate() {
            let mut in_season = 0;
            while in_season < *count {
                slot += 1;
                if skip.contains(&slot) {
                    continue;
                }
                total += 1;
                in_season += 1;
                entries.push(EpisodeMappingEntry {
                    aired_at_ms: Some(START + slot * WEEK + offset),
                    ..plain(index as i32 + 1, if absolute { total } else { in_season })
                });
            }
        }
        entries
    }

    fn forward(
        season: i32,
        number: i32,
        addon: &[EpisodeMappingEntry],
        trakt: &[EpisodeMappingEntry],
        prefer_same_number: bool,
    ) -> (i32, i32) {
        let mapped =
            remap_episode_by_title_or_index(season, number, None, None, addon, trakt, prefer_same_number)
                .unwrap();
        (mapped.season, mapped.episode)
    }

    #[test]
    fn an_episode_only_the_target_has_no_longer_shifts_the_later_ones() {
        let addon = weekly(&[8, 12], false, &[10], 4 * HOUR);
        let trakt = weekly(&[20], true, &[], 0);
        assert_eq!(forward(2, 5, &addon, &trakt, false), (1, 14));
        // Reading back maps the same way.
        let addon = weekly(&[8, 12], false, &[10], -30 * HOUR);
        let back = reverse_remap_episode_by_title_or_index(1, 14, None, &addon, &trakt).unwrap();
        assert_eq!((back.season, back.episode), (2, 5));
    }

    #[test]
    fn an_episode_without_a_date_counts_from_the_nearest_dated_one() {
        let mut addon = weekly(&[8, 12], false, &[10], 0);
        for entry in &mut addon {
            if (entry.season, entry.episode) == (2, 7) {
                entry.aired_at_ms = None;
            }
        }
        assert_eq!(
            forward(2, 7, &addon, &weekly(&[20], true, &[], 0), false),
            (1, 16)
        );
    }

    #[test]
    fn a_lone_date_that_disagrees_with_its_neighbours_is_ignored() {
        let trakt = weekly(&[10], true, &[], 0);
        let mut addon = weekly(&[10], false, &[], 0);
        addon[3].aired_at_ms = trakt[4].aired_at_ms;
        addon[4].aired_at_ms = None;
        assert_eq!(forward(1, 4, &addon, &trakt, false), (1, 4));
    }

    #[test]
    fn daily_episodes_are_too_close_to_tell_apart_and_keep_their_number() {
        let daily = |season: i32, count: i64, from: i64| {
            (1..=count).map(move |day| EpisodeMappingEntry {
                aired_at_ms: Some(START + (from + day) * 24 * HOUR),
                ..plain(season, day as i32)
            })
        };
        let addon: Vec<_> = daily(1, 30, 0).chain(daily(2, 30, 30)).collect();
        let trakt: Vec<_> = daily(1, 28, 0).chain(daily(2, 30, 30)).collect();
        assert!(has_same_season_numbers(&addon, &trakt));
        assert!(!has_same_season_structure(&addon, &trakt));
        assert_eq!(forward(2, 10, &addon, &trakt, true), (2, 10));
    }

    #[test]
    fn air_dates_are_read_from_both_lists() {
        let trakt = parse_trakt_seasons_payload(
            r#"[{"number":1,"episodes":[{"number":1,"first_aired":"2013-04-14T14:15:00.000Z"},{"number":2}]}]"#,
        );
        assert_eq!(trakt[0].aired_at_ms, Some(START));
        assert_eq!(trakt[1].aired_at_ms, None);
        let video = |released: &str| MetaVideo {
            id: "a:1:1".into(),
            season: Some(1),
            episode: Some(1),
            released: Some(released.into()),
            ..MetaVideo::default()
        };
        assert_eq!(
            addon_episode_entries(&[video("2013-04-14")])[0].aired_at_ms,
            Some(1_365_897_600_000)
        );
        assert_eq!(addon_episode_entries(&[video("soon")])[0].aired_at_ms, None);
    }
}
