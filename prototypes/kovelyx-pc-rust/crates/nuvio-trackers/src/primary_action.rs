//! The details screen's series play action: `decideSeriesPrimaryAction` (`SeriesContinuity.kt`)
//! behind `MetaDetails.seriesPrimaryAction` (`SeriesPlaybackResolver.kt`).

use nuvio_core::meta::{MetaDetails, MetaVideo};
use serde::Serialize;
use std::cmp::Ordering;

use crate::next_up::surface;
use crate::progress::{build_playback_video_id, is_series_like};
use crate::rewatch::RewatchRunPosition;
use crate::series::is_released_by;
use crate::{WatchProgressEntry, WatchedItem};

/// Which upstream label builder made [`SeriesPrimaryAction::label`]: the UI shows the
/// localized `localizedResumeLabel` / `localizedUpNextLabel` / `localizedPlayLabel` from it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum SeriesPrimaryActionKind {
    Resume,
    UpNext,
    Play,
    /// `watchAgainLabel`: a series watched to its end starts over.
    WatchAgain,
}

/// `SeriesPrimaryAction`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SeriesPrimaryAction {
    /// English label, kept for logs and tests; the UI localizes from `kind`.
    pub label: String,
    pub kind: SeriesPrimaryActionKind,
    pub video_id: String,
    pub season_number: Option<i32>,
    pub episode_number: Option<i32>,
    pub episode_title: Option<String>,
    pub episode_thumbnail: Option<String>,
    pub resume_position_ms: Option<i64>,
}

/// `localizedSeasonEpisodeCode`.
pub fn season_episode_code(season: Option<i32>, episode: Option<i32>) -> Option<String> {
    match (season, episode) {
        (Some(season), Some(episode)) => Some(format!("S{season} E{episode}")),
        (None, Some(episode)) => Some(format!("E{episode}")),
        _ => None,
    }
}

/// `playLabel`.
pub fn play_label(season: Option<i32>, episode: Option<i32>) -> String {
    season_episode_code(season, episode).map_or_else(|| "Play".into(), |code| format!("Play {code}"))
}

/// `watchAgainLabel`.
pub fn watch_again_label(season: Option<i32>, episode: Option<i32>) -> String {
    season_episode_code(season, episode)
        .map_or_else(|| "Watch again".into(), |code| format!("Watch again {code}"))
}

/// `resumeLabel`.
pub fn resume_label(season: Option<i32>, episode: Option<i32>) -> String {
    season_episode_code(season, episode).map_or_else(|| "Resume".into(), |code| format!("Resume {code}"))
}

/// `upNextLabel`.
pub fn up_next_label(season: Option<i32>, episode: Option<i32>) -> String {
    match (season, episode) {
        (Some(season), Some(episode)) => format!("Next Up \u{2022} S{season} E{episode}"),
        _ => "Next Up".into(),
    }
}

/// `normalizeSeasonNumber`.
fn normalize_season(season: Option<i32>) -> i32 {
    season.unwrap_or(0).max(0)
}

/// `WatchingCompletedEpisode`.
#[derive(Debug, Clone, Copy)]
struct CompletedEpisode {
    season: i32,
    episode: i32,
    marked_at: i64,
}

/// `watchingProgressRecencyComparator` over the raw progress rows.
fn recency_cmp(a: &WatchProgressEntry, b: &WatchProgressEntry) -> Ordering {
    a.last_updated_epoch_ms
        .cmp(&b.last_updated_epoch_ms)
        .then(a.season_number.unwrap_or(0).cmp(&b.season_number.unwrap_or(0)))
        .then(a.episode_number.unwrap_or(0).cmp(&b.episode_number.unwrap_or(0)))
        .then(a.last_position_ms.cmp(&b.last_position_ms))
        .then(a.is_completed.cmp(&b.is_completed))
        .then_with(|| a.resolved_progress_key().cmp(&b.resolved_progress_key()))
        .then_with(|| a.video_id.cmp(&b.video_id))
}

/// Kotlin's `maxWithOrNull`: the first of equal maxima wins.
fn max_with<T>(items: impl IntoIterator<Item = T>, cmp: impl Fn(&T, &T) -> Ordering) -> Option<T> {
    let mut best: Option<T> = None;
    for item in items {
        if best
            .as_ref()
            .is_none_or(|current| cmp(&item, current) == Ordering::Greater)
        {
            best = Some(item);
        }
    }
    best
}

/// `matchesWatchingContent`: series-like types match by trimmed id, others exactly.
fn matches_content(kind: &str, id: &str, content_kind: &str, content_id: &str) -> bool {
    if is_series_like(kind, false) && is_series_like(content_kind, false) {
        id.trim() == content_id.trim()
    } else {
        kind == content_kind && id == content_id
    }
}

/// `resumeProgressForSeries`.
fn resume_progress<'a>(
    kind: &str,
    id: &str,
    entries: &'a [WatchProgressEntry],
) -> Option<&'a WatchProgressEntry> {
    max_with(
        entries
            .iter()
            .filter(|entry| matches_content(&entry.parent_meta_type, &entry.parent_meta_id, kind, id)),
        |a, b| recency_cmp(a, b),
    )
    .filter(|entry| !entry.is_completed)
}

/// `shouldPreferResume` (upstream PR #3008): with `preferFurthestEpisode`, a completion behind
/// the resume's position never retires it; one at or after it does when it is newer. Otherwise
/// recency alone decides.
fn should_prefer_resume(
    resume: &WatchProgressEntry,
    latest: Option<CompletedEpisode>,
    prefer_furthest: bool,
) -> bool {
    let Some(latest) = latest else {
        return true;
    };
    if prefer_furthest {
        let position = (
            normalize_season(resume.season_number),
            resume.episode_number.unwrap_or(0),
        );
        if (normalize_season(Some(latest.season)), latest.episode) < position {
            return true;
        }
    }
    resume.last_updated_epoch_ms > latest.marked_at
}

/// `latestCompletedSeriesEpisode`: completed progress rows and watched marks of exactly this
/// content, the furthest or the most recent.
fn latest_completed(
    kind: &str,
    id: &str,
    entries: &[WatchProgressEntry],
    watched: &[WatchedItem],
    prefer_furthest: bool,
) -> Option<CompletedEpisode> {
    let from_progress = entries.iter().filter_map(|entry| {
        if entry.parent_meta_type != kind || entry.parent_meta_id != id || !entry.is_completed {
            return None;
        }
        Some(CompletedEpisode {
            season: entry.season_number?,
            episode: entry.episode_number?,
            marked_at: entry.last_updated_epoch_ms,
        })
    });
    let from_watched = watched.iter().filter_map(|item| {
        if item.kind != kind || item.id != id {
            return None;
        }
        Some(CompletedEpisode {
            season: item.season?,
            episode: item.episode?,
            marked_at: item.normalized_marked_at().marked_at_epoch_ms,
        })
    });
    max_with(from_progress.chain(from_watched), |a, b| {
        let key = |marker: &CompletedEpisode| {
            if prefer_furthest {
                (
                    i64::from(normalize_season(Some(marker.season))),
                    i64::from(marker.episode),
                    marker.marked_at,
                )
            } else {
                (
                    marker.marked_at,
                    i64::from(normalize_season(Some(marker.season))),
                    i64::from(marker.episode),
                )
            }
        };
        key(a).cmp(&key(b))
    })
}

/// `nextReleasedEpisodeAfter` (domain): the next episode after the given one that should
/// surface, never a special; the global-index fallback maps an absolute episode number.
fn next_released_episode_after<'a>(
    id: &str,
    sorted: &[&'a MetaVideo],
    season: i32,
    episode: i32,
    today: &str,
    now: i64,
    show_unaired: bool,
) -> Option<&'a MetaVideo> {
    let watched_id = build_playback_video_id(id, Some(season), Some(episode), None);
    let mut index = sorted.iter().position(|video| {
        build_playback_video_id(id, video.season, video.episode, Some(&video.id)) == watched_id
    });
    if index.is_none() && season == 1 && episode > 0 {
        let main: Vec<&&MetaVideo> = sorted
            .iter()
            .filter(|video| normalize_season(video.season) > 0)
            .collect();
        let seasons: std::collections::HashSet<i32> =
            main.iter().map(|video| normalize_season(video.season)).collect();
        if seasons.len() > 1
            && let Some(target) = main.get(episode as usize - 1)
        {
            index = sorted.iter().position(|video| std::ptr::eq(*video, **target));
        }
    }
    let index = index?;
    let watched_season = sorted[index].season;
    sorted[index + 1..]
        .iter()
        .filter(|video| surface(video, watched_season, today, now, show_unaired))
        .find(|video| normalize_season(video.season) > 0)
        .copied()
}

/// `MetaDetails.nextReleasedEpisodeAfter(seasonNumber, episodeNumber, todayIsoDate)`
/// (`SeriesPlaybackResolver.kt:23-26, 66-130`): the next released episode after the given one
/// among the sorted playable episodes, without unaired episodes.
pub fn next_released_episode<'a>(
    meta: &'a MetaDetails,
    season: i32,
    episode: i32,
    today: &str,
    now: i64,
) -> Option<&'a MetaVideo> {
    let sorted = crate::series::sorted_playable_episodes(meta);
    next_released_episode_after(&meta.id, &sorted, season, episode, today, now, false)
}

/// `RewatchPlayAction`: what the Play action does with an open run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RewatchPlayAction {
    Keep,
    Advance,
    Reject,
}

/// `rewatchPlayActionFor`: `next` is the run's next step and `latest` the last completed viewing.
/// Newer than the run, a mark of the step moves the run on and one past it retires the run.
fn rewatch_play_action(
    run_marked_at: i64,
    next: Option<(i32, i32)>,
    latest: Option<((i32, i32), i64)>,
) -> RewatchPlayAction {
    let Some(next) = next else {
        return RewatchPlayAction::Reject;
    };
    let Some((mark, marked_at)) = latest else {
        return RewatchPlayAction::Keep;
    };
    if run_marked_at <= 0 || marked_at <= run_marked_at {
        return RewatchPlayAction::Keep;
    }
    match mark.cmp(&next) {
        Ordering::Greater => RewatchPlayAction::Reject,
        Ordering::Equal => RewatchPlayAction::Advance,
        Ordering::Less => RewatchPlayAction::Keep,
    }
}

/// `latestCompletedCanonicalMark`: the newest completed viewing of the series, the first of equals.
fn latest_completed_mark(
    kind: &str,
    id: &str,
    entries: &[WatchProgressEntry],
    watched: &[WatchedItem],
) -> Option<((i32, i32), i64)> {
    let mut marks: indexmap::IndexMap<(i32, i32), i64> = indexmap::IndexMap::new();
    let from_watched = watched
        .iter()
        .filter(|item| matches_content(&item.kind, &item.id, kind, id))
        .filter_map(|item| {
            Some((
                item.season.zip(item.episode)?,
                item.normalized_marked_at().marked_at_epoch_ms,
            ))
        });
    let from_progress = entries
        .iter()
        .filter(|entry| {
            entry.is_completed && matches_content(&entry.parent_meta_type, &entry.parent_meta_id, kind, id)
        })
        .filter_map(|entry| {
            Some((
                entry.season_number.zip(entry.episode_number)?,
                entry.last_updated_epoch_ms,
            ))
        });
    for (number, marked_at) in from_watched.chain(from_progress) {
        let latest = marks.entry(number).or_insert(marked_at);
        *latest = (*latest).max(marked_at);
    }
    max_with(marks, |a, b| a.1.cmp(&b.1))
}

/// `MetaDetails.seriesPrimaryAction` → `decideSeriesPrimaryAction`. `is_episode_watched` adds the
/// watched keys' episodes (`WatchingState.isEpisodeWatched`) as watched marks at time 0.
#[allow(clippy::too_many_arguments)]
pub fn series_primary_action(
    meta: &MetaDetails,
    entries: &[WatchProgressEntry],
    watched_items: &[WatchedItem],
    is_episode_watched: impl Fn(&MetaVideo) -> bool,
    today: &str,
    now: i64,
    prefer_furthest: bool,
    show_unaired: bool,
    allow_rewatch: bool,
    rewatch_run: Option<&RewatchRunPosition>,
) -> Option<SeriesPrimaryAction> {
    let (kind, id) = (meta.kind.as_str(), meta.id.as_str());
    let mut watched: Vec<WatchedItem> = watched_items
        .iter()
        .filter(|item| item.kind.eq_ignore_ascii_case(kind) && item.id.eq_ignore_ascii_case(id))
        .cloned()
        .collect();
    let existing: std::collections::HashSet<String> = watched.iter().map(WatchedItem::key).collect();
    for video in &meta.videos {
        let (Some(season), Some(episode)) = (video.season, video.episode) else {
            continue;
        };
        let mark = WatchedItem::new(id, kind, "", Some(season), Some(episode));
        if !existing.contains(&mark.key()) && is_episode_watched(video) {
            watched.push(WatchedItem {
                marked_at_epoch_ms: 0,
                ..mark
            });
        }
    }

    let excluded: std::collections::BTreeSet<i32> = entries
        .iter()
        .filter(|entry| entry.parent_meta_id == id && entry.parent_meta_type.eq_ignore_ascii_case(kind))
        .flat_map(|entry| entry.excluded_next_up_seasons.iter().copied())
        .collect();
    let mut sorted: Vec<&MetaVideo> = meta
        .videos
        .iter()
        .filter(|video| video.season.is_none_or(|season| !excluded.contains(&season)))
        .collect();
    sorted.sort_by_key(|video| (normalize_season(video.season), video.episode.unwrap_or(0)));

    let action = |episode: &MetaVideo, action_kind: SeriesPrimaryActionKind, resume: Option<i64>| {
        let label = match action_kind {
            SeriesPrimaryActionKind::Resume => resume_label,
            SeriesPrimaryActionKind::UpNext => up_next_label,
            SeriesPrimaryActionKind::Play => play_label,
            SeriesPrimaryActionKind::WatchAgain => watch_again_label,
        };
        SeriesPrimaryAction {
            label: label(episode.season, episode.episode),
            kind: action_kind,
            video_id: build_playback_video_id(id, episode.season, episode.episode, Some(&episode.id)),
            season_number: episode.season,
            episode_number: episode.episode,
            episode_title: Some(episode.title.clone()),
            episode_thumbnail: episode.thumbnail.clone(),
            resume_position_ms: resume,
        }
    };
    let next_after =
        |season, episode| next_released_episode_after(id, &sorted, season, episode, today, now, show_unaired);

    // A rewatch run the user follows decides while the canonical watch has not moved past its next
    // step. Without an episode after the run the canonical position decides, as without a run.
    if let Some(run) = rewatch_run {
        let number = |video: &MetaVideo| video.season.zip(video.episode);
        let expected = next_after(run.season_number, run.episode_number);
        let latest = latest_completed_mark(kind, id, entries, &watched);
        let step = match rewatch_play_action(run.marked_at_epoch_ms, expected.and_then(number), latest) {
            RewatchPlayAction::Keep => expected,
            RewatchPlayAction::Advance => expected
                .and_then(number)
                .and_then(|(season, episode)| next_after(season, episode)),
            RewatchPlayAction::Reject => None,
        };
        if let Some(step) = step {
            let paused = entries.iter().find(|entry| {
                matches_content(&entry.parent_meta_type, &entry.parent_meta_id, kind, id)
                    && entry.season_number == step.season
                    && entry.episode_number == step.episode
                    && !entry.is_completed
                    && entry.last_position_ms > 0
            });
            return Some(match paused {
                Some(entry) => action(
                    step,
                    SeriesPrimaryActionKind::Resume,
                    Some(entry.last_position_ms),
                ),
                None => action(step, SeriesPrimaryActionKind::UpNext, None),
            });
        }
    }

    let resume = resume_progress(kind, id, entries);
    let latest = latest_completed(kind, id, entries, &watched, prefer_furthest);
    if let Some(resume) = resume
        && should_prefer_resume(resume, latest, prefer_furthest)
    {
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

    let first_released = |default_video_id: Option<&str>| {
        let released: Vec<&MetaVideo> = sorted
            .iter()
            .copied()
            .filter(|video| is_released_by(video.released.as_deref(), video.available, now))
            .collect();
        default_video_id
            .and_then(|default| released.iter().copied().find(|video| video.id == default))
            .or_else(|| {
                released
                    .iter()
                    .copied()
                    .find(|video| normalize_season(video.season) > 0)
            })
            .or_else(|| released.first().copied())
    };
    let Some(latest) = latest else {
        return first_released(meta.default_video_id.as_deref())
            .map(|episode| action(episode, SeriesPrimaryActionKind::Play, None));
    };
    if let Some(next) = next_after(latest.season, latest.episode) {
        return Some(action(next, SeriesPrimaryActionKind::UpNext, None));
    }
    // Watched to its last episode: from the first one again, which gives the progress and the trackers
    // something real to record.
    allow_rewatch
        .then(|| first_released(None))
        .flatten()
        .map(|episode| action(episode, SeriesPrimaryActionKind::WatchAgain, None))
}

#[cfg(test)]
mod tests;
