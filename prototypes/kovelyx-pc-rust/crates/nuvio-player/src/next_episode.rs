//! Port of `PlayerNextEpisodeRules.kt` and `PlayerStillWatching.kt` (`upstream/Dev` @ `3bc13a527`):
//! next-episode resolution, threshold rules (percentage, minutes before end, outro/post-credits
//! skip intervals), aired-date check, and "Are you still watching?" binge guard.

use nuvio_core::meta::MetaVideo;
use serde::{Deserialize, Serialize};

pub const DEFAULT_STILL_WATCHING_EPISODE_THRESHOLD: i32 = 3;
pub const MIN_STILL_WATCHING_EPISODE_THRESHOLD: i32 = 2;
pub const MAX_STILL_WATCHING_EPISODE_THRESHOLD: i32 = 6;
pub const STILL_WATCHING_COUNTDOWN_SECONDS: i32 = 60;

pub const MIN_THRESHOLD_PERCENT: f32 = 97.0;
pub const MAX_THRESHOLD_PERCENT: f32 = 100.0;
pub const DEFAULT_THRESHOLD_PERCENT: f32 = 99.0;

pub const MIN_THRESHOLD_MINUTES: f32 = 0.0;
pub const MAX_THRESHOLD_MINUTES: f32 = 3.5;
pub const DEFAULT_THRESHOLD_MINUTES: f32 = 2.0;

/// Matches `isShortPlaceholderDuration` (`durationMs <= 120_999L`).
const SHORT_PLACEHOLDER_DURATION_MS: i64 = 120_999;
const POST_CREDITS_GAP_MS: i64 = 5_000;
const OUTRO_SEGMENT_TYPES: &[&str] = &["outro", "ed", "mixed-ed"];

/// `NextEpisodeThresholdMode`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum NextEpisodeThresholdMode {
    #[default]
    Percentage,
    MinutesBeforeEnd,
}

impl NextEpisodeThresholdMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Percentage => "PERCENTAGE",
            Self::MinutesBeforeEnd => "MINUTES_BEFORE_END",
        }
    }

    pub fn parse(value: &str) -> Self {
        match value.trim().to_ascii_uppercase().as_str() {
            "MINUTES_BEFORE_END" => Self::MinutesBeforeEnd,
            _ => Self::Percentage,
        }
    }
}

/// Persisted Up Next settings (`PlayerSettingsRepository` / `PlaybackUpNextSettings.kt`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpNextSettings {
    pub auto_play_next_episode_enabled: bool,
    pub auto_play_next_episode_fallback_enabled: bool,
    pub still_watching_enabled: bool,
    pub still_watching_episode_threshold: i32,
    pub preload_next_episode_sources: bool,
    pub threshold_mode: NextEpisodeThresholdMode,
    pub threshold_percent: f32,
    pub threshold_minutes_before_end: f32,
}

impl Default for UpNextSettings {
    fn default() -> Self {
        Self {
            auto_play_next_episode_enabled: false,
            auto_play_next_episode_fallback_enabled: true,
            still_watching_enabled: false,
            still_watching_episode_threshold: DEFAULT_STILL_WATCHING_EPISODE_THRESHOLD,
            preload_next_episode_sources: false,
            threshold_mode: NextEpisodeThresholdMode::Percentage,
            threshold_percent: DEFAULT_THRESHOLD_PERCENT,
            threshold_minutes_before_end: DEFAULT_THRESHOLD_MINUTES,
        }
    }
}

impl UpNextSettings {
    pub fn clamped(mut self) -> Self {
        self.still_watching_episode_threshold = self.still_watching_episode_threshold.clamp(
            MIN_STILL_WATCHING_EPISODE_THRESHOLD,
            MAX_STILL_WATCHING_EPISODE_THRESHOLD,
        );
        self.threshold_percent = snap_half(
            self.threshold_percent
                .clamp(MIN_THRESHOLD_PERCENT, MAX_THRESHOLD_PERCENT),
        );
        self.threshold_minutes_before_end = snap_half(
            self.threshold_minutes_before_end
                .clamp(MIN_THRESHOLD_MINUTES, MAX_THRESHOLD_MINUTES),
        );
        self
    }
}

fn snap_half(value: f32) -> f32 {
    (value * 2.0).round() / 2.0
}

/// A skip segment (`SkipInterval`: intro/outro/post-credits).
#[derive(Debug, Clone, PartialEq)]
pub struct SkipInterval {
    pub start_time: f64,
    pub end_time: f64,
    pub kind: String,
    pub provider: String,
}

/// Summary of the next episode shown in the player overlay (`NextEpisodeInfo`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NextEpisodeInfo {
    pub video_id: String,
    pub season: i32,
    pub episode: i32,
    pub title: String,
    pub thumbnail: Option<String>,
    pub has_aired: bool,
    pub is_watched: bool,
}

impl NextEpisodeInfo {
    /// `compose_player_episode_title_format` (`S%1$d E%2$d • %3$s`).
    pub fn formatted_title(&self) -> String {
        let title = self.title.trim();
        if title.is_empty() {
            format!("S{} E{}", self.season, self.episode)
        } else {
            format!("S{} E{} • {title}", self.season, self.episode)
        }
    }
}

/// Port of `PlayerNextEpisodeRules.resolveNextEpisode`.
pub fn resolve_next_episode(
    videos: &[MetaVideo],
    current_season: Option<i32>,
    current_episode: Option<i32>,
) -> Option<&MetaVideo> {
    let current_season = current_season?;
    let current_episode = current_episode?;
    let mut sorted: Vec<&MetaVideo> = videos
        .iter()
        .filter(|video| video.season.is_some() && video.episode.is_some())
        .collect();
    sorted.sort_by_key(|video| {
        (
            video.season.unwrap_or(i32::MAX),
            video.episode.unwrap_or(i32::MAX),
        )
    });
    let current_index = sorted
        .iter()
        .position(|video| video.season == Some(current_season) && video.episode == Some(current_episode))?;
    // Another cut of the episode that plays is not the next one. Upstream takes it, and so can stay
    // on the same episode for ever.
    let same =
        |video: &&&MetaVideo| video.season == Some(current_season) && video.episode == Some(current_episode);
    sorted[current_index..].iter().find(|video| !same(video)).copied()
}

pub(crate) fn is_outro(kind: &str) -> bool {
    OUTRO_SEGMENT_TYPES.contains(&kind)
}

fn user_threshold_position_ms(
    duration_ms: i64,
    mode: NextEpisodeThresholdMode,
    threshold_percent: f32,
    threshold_minutes_before_end: f32,
) -> i64 {
    match mode {
        NextEpisodeThresholdMode::Percentage => {
            let clamped = threshold_percent.clamp(MIN_THRESHOLD_PERCENT, MAX_THRESHOLD_PERCENT);
            ((duration_ms as f64) * (f64::from(clamped) / 100.0)).ceil() as i64
        }
        NextEpisodeThresholdMode::MinutesBeforeEnd => {
            let clamped = threshold_minutes_before_end.clamp(MIN_THRESHOLD_MINUTES, MAX_THRESHOLD_MINUTES);
            duration_ms - (clamped * 60_000.0) as i64
        }
    }
}

fn find_following_post_credits_scene(
    outro: &SkipInterval,
    intervals: &[SkipInterval],
    duration_ms: i64,
) -> Option<SkipInterval> {
    if !is_outro(&outro.kind) {
        return None;
    }
    let explicit = intervals
        .iter()
        .filter(|interval| {
            interval.kind.trim().eq_ignore_ascii_case("post-credits")
                && interval.start_time.is_finite()
                && interval.end_time.is_finite()
                && interval.start_time >= outro.end_time
                && interval.end_time > interval.start_time
                && (duration_ms <= 0 || interval.start_time * 1000.0 < duration_ms as f64)
        })
        .min_by(|a, b| a.start_time.total_cmp(&b.start_time));
    if let Some(scene) = explicit {
        return Some(scene.clone());
    }
    if duration_ms > 0 {
        let credits_end_ms = (outro.end_time * 1000.0) as i64;
        if duration_ms - credits_end_ms > POST_CREDITS_GAP_MS {
            return Some(SkipInterval {
                start_time: outro.end_time,
                end_time: duration_ms as f64 / 1000.0,
                kind: "post-credits".into(),
                provider: "heuristic".into(),
            });
        }
    }
    None
}

fn matches_user_threshold(
    position_ms: i64,
    duration_ms: i64,
    mode: NextEpisodeThresholdMode,
    threshold_percent: f32,
    threshold_minutes_before_end: f32,
) -> bool {
    match mode {
        NextEpisodeThresholdMode::Percentage => {
            let clamped = threshold_percent.clamp(MIN_THRESHOLD_PERCENT, MAX_THRESHOLD_PERCENT);
            (position_ms as f64 / duration_ms as f64) >= (f64::from(clamped) / 100.0)
        }
        NextEpisodeThresholdMode::MinutesBeforeEnd => {
            let clamped = threshold_minutes_before_end.clamp(MIN_THRESHOLD_MINUTES, MAX_THRESHOLD_MINUTES);
            (duration_ms - position_ms) <= (clamped * 60_000.0) as i64
        }
    }
}

/// Port of `PlayerNextEpisodeRules.postCreditsSkipStartMs`: the earliest skip interval whose
/// skip lands on a post-credits scene.
pub fn post_credits_skip_start_ms(skip_intervals: &[SkipInterval], duration_ms: i64) -> Option<i64> {
    skip_intervals
        .iter()
        .filter(|interval| {
            interval.start_time.is_finite()
                && crate::skip_intro::internal_skip_action(interval, skip_intervals, duration_ms)
                    .is_some_and(|action| action.skips_to_post_credits)
        })
        .map(|interval| (interval.start_time * 1_000.0) as i64)
        .min()
}

/// The preload half of `isAtNextEpisodeThreshold` (`PlayerNextEpisodeAutoPlay.kt:34-57`): the
/// next episode's sources are searched `max(auto-play timeout, 10 s)` (at most 30 s) before the
/// card would show, the video ends, or a skip reaches the post-credits scene.
pub fn should_preload_next_episode_sources(
    position_ms: i64,
    duration_ms: i64,
    skip_intervals: &[SkipInterval],
    mode: NextEpisodeThresholdMode,
    threshold_percent: f32,
    threshold_minutes_before_end: f32,
    auto_play_timeout_seconds: i32,
) -> bool {
    if duration_ms <= SHORT_PLACEHOLDER_DURATION_MS {
        return false;
    }
    let lead_ms = (i64::from(auto_play_timeout_seconds) * 1_000).clamp(10_000, 30_000);
    let by_card = should_show_next_episode_card(
        position_ms + lead_ms,
        duration_ms,
        skip_intervals,
        mode,
        threshold_percent,
        threshold_minutes_before_end,
    );
    let by_end = duration_ms > 0 && duration_ms - position_ms <= lead_ms;
    let by_post_credits_skip = post_credits_skip_start_ms(skip_intervals, duration_ms)
        .is_some_and(|start_ms| position_ms + lead_ms >= start_ms);
    by_card || by_end || by_post_credits_skip
}

/// Port of `PlayerNextEpisodeRules.shouldShowNextEpisodeCard`.
pub fn should_show_next_episode_card(
    position_ms: i64,
    duration_ms: i64,
    skip_intervals: &[SkipInterval],
    mode: NextEpisodeThresholdMode,
    threshold_percent: f32,
    threshold_minutes_before_end: f32,
) -> bool {
    if duration_ms <= 0 || duration_ms <= SHORT_PLACEHOLDER_DURATION_MS {
        return false;
    }
    let outro_segments: Vec<&SkipInterval> = skip_intervals
        .iter()
        .filter(|interval| is_outro(&interval.kind) && interval.start_time * 1_000.0 < duration_ms as f64)
        .collect();
    if !outro_segments.is_empty() {
        let latest_outro = outro_segments
            .iter()
            .copied()
            .max_by(|a, b| a.end_time.total_cmp(&b.end_time));
        if let Some(post_credits) = latest_outro
            .and_then(|outro| find_following_post_credits_scene(outro, skip_intervals, duration_ms))
        {
            let scene_end_ms = ((post_credits.end_time * 1000.0) as i64).min(duration_ms);
            let user_trigger_ms = user_threshold_position_ms(
                duration_ms,
                mode,
                threshold_percent,
                threshold_minutes_before_end,
            );
            let is_heuristic = post_credits.provider == "heuristic";
            let scene_duration_ms = scene_end_ms - (post_credits.start_time * 1000.0) as i64;
            let user_threshold_from_end_ms = duration_ms - user_trigger_ms;
            return if is_heuristic && scene_duration_ms < user_threshold_from_end_ms {
                false
            } else if is_heuristic {
                position_ms >= user_trigger_ms
            } else {
                position_ms >= scene_end_ms.max(user_trigger_ms)
            };
        }

        let latest_outro_end_ms = outro_segments
            .iter()
            .map(|interval| interval.end_time)
            .fold(f64::NEG_INFINITY, f64::max)
            * 1000.0;
        let post_outro_gap_ms = duration_ms - latest_outro_end_ms as i64;
        let user_threshold_ms = match mode {
            NextEpisodeThresholdMode::Percentage => {
                let clamped = threshold_percent.clamp(MIN_THRESHOLD_PERCENT, MAX_THRESHOLD_PERCENT);
                ((1.0 - f64::from(clamped) / 100.0) * duration_ms as f64) as i64
            }
            NextEpisodeThresholdMode::MinutesBeforeEnd => {
                let clamped =
                    threshold_minutes_before_end.clamp(MIN_THRESHOLD_MINUTES, MAX_THRESHOLD_MINUTES);
                (clamped * 60_000.0) as i64
            }
        };
        return if post_outro_gap_ms > user_threshold_ms {
            matches_user_threshold(
                position_ms,
                duration_ms,
                mode,
                threshold_percent,
                threshold_minutes_before_end,
            )
        } else {
            let earliest_outro_start = outro_segments
                .iter()
                .map(|interval| interval.start_time)
                .fold(f64::INFINITY, f64::min);
            (position_ms as f64 / 1000.0) >= earliest_outro_start
        };
    }

    matches_user_threshold(
        position_ms,
        duration_ms,
        mode,
        threshold_percent,
        threshold_minutes_before_end,
    )
}

/// Port of `PlayerNextEpisodeRules.hasEpisodeAired`.
pub fn has_episode_aired(raw: Option<&str>, today: (i32, u32, u32)) -> bool {
    let Some(value) = raw.map(str::trim).filter(|s| s.len() >= 10) else {
        return true;
    };
    let date_part = &value[..10];
    let mut parts = date_part.split('-');
    let (Some(y), Some(m), Some(d)) = (parts.next(), parts.next(), parts.next()) else {
        return true;
    };
    let (Ok(year), Ok(month), Ok(day)) = (y.parse::<i32>(), m.parse::<u32>(), d.parse::<u32>()) else {
        return true;
    };
    (year, month, day) <= today
}

/// Port of `shouldEnterStillWatchingPrompt`.
pub fn should_enter_still_watching_prompt(
    still_watching_enabled: bool,
    auto_play_next_episode_enabled: bool,
    next_episode_has_aired: bool,
    consecutive_auto_play_count: i32,
    threshold: i32,
) -> bool {
    still_watching_enabled
        && auto_play_next_episode_enabled
        && next_episode_has_aired
        && consecutive_auto_play_count >= threshold
}

/// Port of `nextConsecutiveAutoPlayCount`.
pub fn next_consecutive_auto_play_count(current: i32, is_auto_play: bool) -> i32 {
    if is_auto_play { current + 1 } else { 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn episode(id: &str, season: i32, episode: i32, title: &str) -> MetaVideo {
        MetaVideo {
            id: id.into(),
            title: title.into(),
            released: None,
            available: true,
            thumbnail: None,
            season_poster: None,
            season: Some(season),
            episode: Some(episode),
            overview: None,
            runtime: None,
            rating: None,
            streams: Vec::new(),
            imdb_id: None,
            imdb_season: None,
            imdb_episode: None,
        }
    }

    #[test]
    fn another_cut_of_an_episode_is_not_the_next_one() {
        let next = |ids: [&str; 2]| {
            let mut videos = ids.map(|id| episode(id, 1, 1, id)).to_vec();
            videos.push(episode("b", 1, 2, "Second"));
            resolve_next_episode(&videos, Some(1), Some(1)).map(|video| video.id.clone())
        };
        assert_eq!(next(["a", "a-alt"]).as_deref(), Some("b"));
        assert_eq!(next(["a-alt", "a"]).as_deref(), Some("b"));
        let alone = [episode("a", 1, 1, "Pilot"), episode("a-alt", 1, 1, "Pilot")];
        assert!(resolve_next_episode(&alone, Some(1), Some(1)).is_none());
    }

    #[test]
    fn resolves_next_episode_across_seasons() {
        let videos = vec![
            episode("s2e1", 2, 1, "Season 2"),
            episode("s1e2", 1, 2, "Second"),
            episode("s1e1", 1, 1, "Pilot"),
        ];
        assert_eq!(
            resolve_next_episode(&videos, Some(1), Some(1)).map(|v| v.id.as_str()),
            Some("s1e2")
        );
        assert_eq!(
            resolve_next_episode(&videos, Some(1), Some(2)).map(|v| v.id.as_str()),
            Some("s2e1")
        );
        assert!(resolve_next_episode(&videos, Some(2), Some(1)).is_none());
    }

    #[test]
    fn threshold_rules_handle_percentage_minutes_and_placeholder_duration() {
        // Placeholder duration (<= 120_999 ms) never triggers.
        assert!(!should_show_next_episode_card(
            120_000,
            120_000,
            &[],
            NextEpisodeThresholdMode::Percentage,
            99.0,
            2.0
        ));
        // 1 hour episode, 99% = 3_564_000 ms.
        let duration = 3_600_000;
        assert!(!should_show_next_episode_card(
            3_560_000,
            duration,
            &[],
            NextEpisodeThresholdMode::Percentage,
            99.0,
            2.0
        ));
        assert!(should_show_next_episode_card(
            3_564_000,
            duration,
            &[],
            NextEpisodeThresholdMode::Percentage,
            99.0,
            2.0
        ));
        // Minutes before end: 2.0 min = 120_000 ms.
        assert!(!should_show_next_episode_card(
            duration - 130_000,
            duration,
            &[],
            NextEpisodeThresholdMode::MinutesBeforeEnd,
            99.0,
            2.0
        ));
        assert!(should_show_next_episode_card(
            duration - 120_000,
            duration,
            &[],
            NextEpisodeThresholdMode::MinutesBeforeEnd,
            99.0,
            2.0
        ));
    }

    #[test]
    fn outro_segment_triggers_at_outro_start_when_near_end() {
        let duration = 1_800_000; // 30 min
        let intervals = vec![SkipInterval {
            start_time: 1710.0,
            end_time: 1798.0,
            kind: "outro".into(),
            provider: "introdb".into(),
        }];
        assert!(!should_show_next_episode_card(
            1_700_000,
            duration,
            &intervals,
            NextEpisodeThresholdMode::Percentage,
            99.0,
            2.0
        ));
        assert!(should_show_next_episode_card(
            1_710_000,
            duration,
            &intervals,
            NextEpisodeThresholdMode::Percentage,
            99.0,
            2.0
        ));
    }

    #[test]
    fn aired_date_and_still_watching_rules_match_upstream() {
        assert!(has_episode_aired(None, (2026, 12, 13)));
        assert!(has_episode_aired(Some("2026-12-13T00:00:00Z"), (2026, 12, 13)));
        assert!(!has_episode_aired(Some("2026-12-14T00:00:00Z"), (2026, 12, 13)));

        assert!(!should_enter_still_watching_prompt(false, true, true, 3, 3));
        assert!(!should_enter_still_watching_prompt(true, false, true, 3, 3));
        assert!(!should_enter_still_watching_prompt(true, true, false, 3, 3));
        assert!(!should_enter_still_watching_prompt(true, true, true, 2, 3));
        assert!(should_enter_still_watching_prompt(true, true, true, 3, 3));
        assert_eq!(next_consecutive_auto_play_count(2, true), 3);
        assert_eq!(next_consecutive_auto_play_count(2, false), 0);
    }
    #[test]
    fn outro_markers_past_the_end_are_ignored_and_zero_duration_never_triggers() {
        let duration = 1_800_000;
        let intervals = vec![SkipInterval {
            start_time: 2_400.0,
            end_time: 2_500.0,
            kind: "outro".into(),
            provider: "introdb".into(),
        }];
        assert!(!should_show_next_episode_card(
            1_700_000,
            duration,
            &intervals,
            NextEpisodeThresholdMode::Percentage,
            99.0,
            2.0
        ));
        assert!(should_show_next_episode_card(
            1_782_000,
            duration,
            &intervals,
            NextEpisodeThresholdMode::Percentage,
            99.0,
            2.0
        ));
        assert!(!should_show_next_episode_card(
            1_800_000,
            0,
            &intervals,
            NextEpisodeThresholdMode::Percentage,
            99.0,
            2.0
        ));
        assert!(!should_show_next_episode_card(
            1_800_000,
            0,
            &[],
            NextEpisodeThresholdMode::MinutesBeforeEnd,
            99.0,
            2.0
        ));
    }

    #[test]
    fn preload_starts_the_lead_before_the_card_or_the_end() {
        let duration = 40 * 60_000;
        let mode = NextEpisodeThresholdMode::MinutesBeforeEnd;
        // Card at 2 min before the end; lead max(3 s, 10 s) = 10 s.
        let card_at = duration - 120_000;
        assert!(!should_preload_next_episode_sources(
            card_at - 10_001,
            duration,
            &[],
            mode,
            99.0,
            2.0,
            3
        ));
        assert!(should_preload_next_episode_sources(
            card_at - 10_000,
            duration,
            &[],
            mode,
            99.0,
            2.0,
            3
        ));
        // A 20 s timeout leads by 20 s; "unlimited" is capped at 30 s.
        assert!(should_preload_next_episode_sources(
            card_at - 20_000,
            duration,
            &[],
            mode,
            99.0,
            2.0,
            20
        ));
        assert!(!should_preload_next_episode_sources(
            card_at - 30_001,
            duration,
            &[],
            mode,
            99.0,
            2.0,
            i32::MAX
        ));
        assert!(should_preload_next_episode_sources(
            card_at - 30_000,
            duration,
            &[],
            mode,
            99.0,
            2.0,
            i32::MAX
        ));
        // A placeholder duration never preloads.
        assert!(!should_preload_next_episode_sources(
            110_000,
            120_000,
            &[],
            mode,
            99.0,
            2.0,
            3
        ));
    }

    #[test]
    fn preload_starts_the_lead_before_a_skip_to_the_post_credits_scene() {
        let duration = 40 * 60_000;
        let interval = |kind: &str, start: f64, end: f64| SkipInterval {
            start_time: start,
            end_time: end,
            kind: kind.into(),
            provider: "introdb".into(),
        };
        let intervals = vec![
            interval("outro", 1_800.0, 1_900.0),
            interval("post-credits", 1_950.0, 2_000.0),
        ];
        assert_eq!(post_credits_skip_start_ms(&intervals, duration), Some(1_800_000));
        let mode = NextEpisodeThresholdMode::Percentage;
        assert!(should_preload_next_episode_sources(
            1_790_000, duration, &intervals, mode, 100.0, 0.0, 3
        ));
        assert!(!should_preload_next_episode_sources(
            1_789_999, duration, &intervals, mode, 100.0, 0.0, 3
        ));
    }
}
