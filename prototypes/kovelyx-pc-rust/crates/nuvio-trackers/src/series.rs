//! Episode release and series watched rules (`WatchingPolicies` release helpers,
//! `WatchedEpisodeActions`, `SeriesPlaybackResolver.sortedPlayableEpisodes` and
//! `SeriesSeasonSupport`).

use crate::kotlin_cmp;
use crate::progress::build_playback_video_id;
use crate::watched::WatchedItem;
use nuvio_core::meta::{MetaDetails, MetaVideo, SPECIALS_SEASON_NUMBER};
use nuvio_core::release_date::is_episode_release_aired;
use std::cmp::Ordering;
use std::collections::HashSet;

/// `isReleasedBy`: unavailable videos are not released; a missing or unreadable date counts as
/// released.
pub fn is_released_by(released: Option<&str>, available: bool, now_epoch_ms: i64) -> bool {
    available && is_episode_release_aired(released, now_epoch_ms).unwrap_or(true)
}

/// `List<MetaVideo>.filterUnavailableFutureSeasons`: drops every main season whose first
/// episode is not released yet, using the shared release rule.
pub fn filter_unavailable_future_seasons(videos: &[MetaVideo], now_epoch_ms: i64) -> Vec<MetaVideo> {
    let mut first_by_season: std::collections::BTreeMap<i32, &MetaVideo> = std::collections::BTreeMap::new();
    for video in videos {
        let season = video.season.unwrap_or(0).max(0);
        if season <= 0 {
            continue;
        }
        let candidate = (
            video.episode.unwrap_or(i32::MAX),
            video.released.clone().unwrap_or_default(),
        );
        first_by_season
            .entry(season)
            .and_modify(|current| {
                let current_key = (
                    current.episode.unwrap_or(i32::MAX),
                    current.released.clone().unwrap_or_default(),
                );
                if candidate < current_key {
                    *current = video;
                }
            })
            .or_insert(video);
    }
    let unavailable: HashSet<i32> = first_by_season
        .into_iter()
        .filter(|(_, video)| !is_released_by(video.released.as_deref(), video.available, now_epoch_ms))
        .map(|(season, _)| season)
        .collect();
    if unavailable.is_empty() {
        return videos.to_vec();
    }
    videos
        .iter()
        .filter(|video| !unavailable.contains(&video.season.unwrap_or(0).max(0)))
        .cloned()
        .collect()
}

/// `seasonSortKey`: specials (and no season) last.
fn season_sort_key(season: Option<i32>) -> i32 {
    match season {
        Some(season) if season > SPECIALS_SEASON_NUMBER => season,
        _ => i32::MAX,
    }
}

/// `normalizeSeasonNumber` of the details screen: specials and no season are season 0.
pub fn normalize_details_season(season: Option<i32>) -> i32 {
    match season {
        Some(season) if season > SPECIALS_SEASON_NUMBER => season,
        _ => SPECIALS_SEASON_NUMBER,
    }
}

/// `metaVideoSeasonEpisodeComparator`.
fn season_episode_cmp(a: &MetaVideo, b: &MetaVideo) -> Ordering {
    season_sort_key(a.season)
        .cmp(&season_sort_key(b.season))
        .then_with(|| a.episode.unwrap_or(i32::MAX).cmp(&b.episode.unwrap_or(i32::MAX)))
        .then_with(|| {
            kotlin_cmp(
                a.released.as_deref().unwrap_or(""),
                b.released.as_deref().unwrap_or(""),
            )
        })
        .then_with(|| kotlin_cmp(&a.title, &b.title))
}

/// `sortedPlayableEpisodes`: videos with a season or an episode number, in season order.
pub fn sorted_playable_episodes(meta: &MetaDetails) -> Vec<&MetaVideo> {
    let mut episodes: Vec<&MetaVideo> = meta
        .videos
        .iter()
        .filter(|video| video.season.is_some() || video.episode.is_some())
        .collect();
    episodes.sort_by(|a, b| season_episode_cmp(a, b));
    episodes
}

/// The sorted episodes whose id is among the released ones (`releasedIds` mapping of the domain
/// selection back to the videos).
fn released_selection(meta: &MetaDetails, now_epoch_ms: i64, main_seasons_only: bool) -> Vec<&MetaVideo> {
    let sorted = sorted_playable_episodes(meta);
    let released: HashSet<&str> = sorted
        .iter()
        .filter(|video| is_released_by(video.released.as_deref(), video.available, now_epoch_ms))
        // Domain `normalizeSeasonNumber`: no season is 0, negatives clamp to 0.
        .filter(|video| !main_seasons_only || video.season.unwrap_or(0).max(0) > 0)
        .map(|video| video.id.as_str())
        .collect();
    sorted
        .into_iter()
        .filter(|video| released.contains(video.id.as_str()))
        .collect()
}

/// `releasedPlayableEpisodes`.
pub fn released_playable_episodes(meta: &MetaDetails, now_epoch_ms: i64) -> Vec<&MetaVideo> {
    released_selection(meta, now_epoch_ms, false)
}

/// `releasedMainSeasonEpisodes`: released episodes outside the specials.
pub fn released_main_season_episodes(meta: &MetaDetails, now_epoch_ms: i64) -> Vec<&MetaVideo> {
    released_selection(meta, now_epoch_ms, true)
}

/// `episodePlaybackId`.
pub fn episode_playback_id(meta: &MetaDetails, video: &MetaVideo) -> String {
    build_playback_video_id(&meta.id, video.season, video.episode, Some(&video.id))
}

/// `previousReleasedEpisodesBefore`: the released episodes before `target`.
pub fn previous_released_episodes_before<'a>(
    meta: &'a MetaDetails,
    target: &MetaVideo,
    now_epoch_ms: i64,
) -> Vec<&'a MetaVideo> {
    let target_id = episode_playback_id(meta, target);
    released_playable_episodes(meta, now_epoch_ms)
        .into_iter()
        .take_while(|episode| episode_playback_id(meta, episode) != target_id)
        .collect()
}

/// `releasedEpisodesForSeason`.
pub fn released_episodes_for_season(
    meta: &MetaDetails,
    season: Option<i32>,
    now_epoch_ms: i64,
) -> Vec<&MetaVideo> {
    let season = normalize_details_season(season);
    released_playable_episodes(meta, now_epoch_ms)
        .into_iter()
        .filter(|episode| normalize_details_season(episode.season) == season)
        .collect()
}

/// The season sheet's previous seasons: released episodes of main seasons before `season`.
pub fn released_episodes_before_season(
    meta: &MetaDetails,
    season: i32,
    now_epoch_ms: i64,
) -> Vec<&MetaVideo> {
    let season = season.max(0);
    released_playable_episodes(meta, now_epoch_ms)
        .into_iter()
        .filter(|episode| {
            let episode_season = episode.season.unwrap_or(0).max(0);
            episode_season > 0 && episode_season < season
        })
        .collect()
}

/// `hasWatchedAllMainSeasonEpisodes`: every released main-season episode is watched (and there
/// is at least one).
pub fn has_watched_all_main_season_episodes(
    meta: &MetaDetails,
    now_epoch_ms: i64,
    is_episode_watched: impl Fn(&MetaVideo) -> bool,
) -> bool {
    let sorted = sorted_playable_episodes(meta);
    let main: Vec<&MetaVideo> = sorted
        .iter()
        .filter(|video| is_released_by(video.released.as_deref(), video.available, now_epoch_ms))
        .filter(|video| video.season.unwrap_or(0).max(0) > 0)
        .copied()
        .collect();
    !main.is_empty()
        && main.iter().all(|domain| {
            sorted
                .iter()
                .find(|episode| episode.id == domain.id)
                .is_some_and(|episode| is_episode_watched(episode))
        })
}

/// `MetaDetails.toSeriesWatchedItem` (and `MetaPreview.toWatchedItem` for the hero toggle).
pub fn series_watched_item(meta: &MetaDetails) -> WatchedItem {
    WatchedItem {
        poster: meta.poster.clone(),
        release_info: meta.release_info.clone(),
        ..WatchedItem::new(&meta.id, &meta.kind, &meta.name, None, None)
    }
}

/// `MetaDetails.toEpisodeWatchedItem`.
pub fn episode_watched_item(meta: &MetaDetails, video: &MetaVideo) -> WatchedItem {
    let name = if video.title.trim().is_empty() {
        &meta.name
    } else {
        &video.title
    };
    WatchedItem {
        poster: video
            .thumbnail
            .clone()
            .or_else(|| meta.background.clone())
            .or_else(|| meta.poster.clone()),
        release_info: meta.release_info.clone(),
        video_id: Some(video.id.clone()),
        ..WatchedItem::new(&meta.id, &meta.kind, name, video.season, video.episode)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn video(id: &str, season: Option<i32>, episode: Option<i32>, released: Option<&str>) -> MetaVideo {
        MetaVideo {
            id: id.into(),
            title: format!("T {id}"),
            released: released.map(str::to_owned),
            available: true,
            season,
            episode,
            ..MetaVideo::default()
        }
    }

    fn meta(videos: Vec<MetaVideo>) -> MetaDetails {
        MetaDetails {
            id: "tt1".into(),
            kind: "series".into(),
            name: "Show".into(),
            videos,
            ..MetaDetails::default()
        }
    }

    // 2024-06-01T00:00:00Z
    const NOW: i64 = 1_717_200_000_000;

    #[test]
    fn release_rule_treats_missing_dates_as_released() {
        assert!(is_released_by(None, true, NOW));
        assert!(is_released_by(Some("TBA"), true, NOW));
        assert!(is_released_by(Some("2024-06-01"), true, NOW));
        assert!(!is_released_by(Some("2024-06-02"), true, NOW));
        assert!(!is_released_by(None, false, NOW));
    }

    #[test]
    fn episodes_sort_by_season_with_specials_last() {
        let meta = meta(vec![
            video("sp", Some(0), Some(1), None),
            video("s2e1", Some(2), Some(1), None),
            video("s1e2", Some(1), Some(2), None),
            video("s1e1", Some(1), Some(1), None),
            video("trailer", None, None, None),
        ]);
        let ids: Vec<&str> = sorted_playable_episodes(&meta)
            .iter()
            .map(|v| v.id.as_str())
            .collect();
        assert_eq!(ids, ["s1e1", "s1e2", "s2e1", "sp"]);
        let main: Vec<&str> = released_main_season_episodes(&meta, NOW)
            .iter()
            .map(|v| v.id.as_str())
            .collect();
        assert_eq!(main, ["s1e1", "s1e2", "s2e1"]);
    }

    #[test]
    fn previous_and_season_selections_skip_unreleased_episodes() {
        let meta = meta(vec![
            video("s1e1", Some(1), Some(1), Some("2024-01-01")),
            video("s1e2", Some(1), Some(2), Some("2024-01-08")),
            video("s1e3", Some(1), Some(3), Some("2099-01-01")),
            video("s2e1", Some(2), Some(1), Some("2024-02-01")),
        ]);
        let target = &meta.videos[3];
        let previous: Vec<&str> = previous_released_episodes_before(&meta, target, NOW)
            .iter()
            .map(|v| v.id.as_str())
            .collect();
        assert_eq!(previous, ["s1e1", "s1e2"]);
        assert_eq!(released_episodes_for_season(&meta, Some(1), NOW).len(), 2);
        assert_eq!(released_episodes_before_season(&meta, 2, NOW).len(), 2);
        assert_eq!(episode_playback_id(&meta, target), "tt1:2:1");
    }

    #[test]
    fn fully_watched_needs_every_released_main_episode() {
        let meta = meta(vec![
            video("s1e1", Some(1), Some(1), None),
            video("s1e2", Some(1), Some(2), None),
            video("s1e3", Some(1), Some(3), Some("2099-01-01")),
            video("sp", Some(0), Some(1), None),
        ]);
        assert!(has_watched_all_main_season_episodes(&meta, NOW, |v| v
            .id
            .starts_with("s1")));
        assert!(!has_watched_all_main_season_episodes(&meta, NOW, |v| v.id == "s1e1"));
        assert!(!has_watched_all_main_season_episodes(
            &super::tests::meta(vec![]),
            NOW,
            |_| true
        ));
    }

    #[test]
    fn watched_items_take_the_details_shape() {
        let mut meta = meta(vec![video("tt1:1:2", Some(1), Some(2), None)]);
        meta.background = Some("bg".into());
        meta.videos[0].title = " ".into();
        let item = episode_watched_item(&meta, &meta.videos[0]);
        assert_eq!(
            (item.key(), item.name.as_str(), item.poster.as_deref()),
            ("series:tt1:1:2".into(), "Show", Some("bg"))
        );
        assert_eq!(item.video_id.as_deref(), Some("tt1:1:2"));
        assert_eq!(series_watched_item(&meta).key(), "series:tt1:-1:-1");
    }
}
