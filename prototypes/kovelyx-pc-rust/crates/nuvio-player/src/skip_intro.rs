//! Port of `SkipModels.kt`, `InternalSkipAction.kt`, `AutoSkipSegmentType.kt` and IntroDB
//! segment parsing (`upstream/Dev` @ `3bc13a527`).

use crate::next_episode::SkipInterval;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

const SHORT_PLACEHOLDER_DURATION_MS: i64 = 120_999;
const POST_CREDITS_GAP_MS: i64 = 5_000;
const OUTRO_TYPES: &[&str] = &["outro", "ed", "mixed-ed"];

/// `AutoSkipSegmentType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AutoSkipSegmentType {
    Intro,
    Recap,
    Outro,
    MovieCredits,
}

impl AutoSkipSegmentType {
    pub const ALL: [Self; 4] = [Self::Intro, Self::Recap, Self::Outro, Self::MovieCredits];

    pub fn stored_value(self) -> &'static str {
        match self {
            Self::Intro => "intro",
            Self::Recap => "recap",
            Self::Outro => "outro",
            Self::MovieCredits => "movie-credits",
        }
    }

    pub fn from_stored_value(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "intro" => Some(Self::Intro),
            "recap" => Some(Self::Recap),
            "outro" => Some(Self::Outro),
            "movie-credits" => Some(Self::MovieCredits),
            _ => None,
        }
    }

    pub fn from_skip_interval_type(kind: &str) -> Option<Self> {
        match kind.trim().to_ascii_lowercase().as_str() {
            "op" | "opening" | "mixed-op" | "intro" => Some(Self::Intro),
            "recap" => Some(Self::Recap),
            "ed" | "ending" | "mixed-ed" | "outro" | "credits" => Some(Self::Outro),
            "movie-credits" => Some(Self::MovieCredits),
            _ => None,
        }
    }
}

/// Persisted Skip Segments settings (`PlayerSettingsRepository` / `PlaybackSkipSettings.kt`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkipSegmentsSettings {
    pub skip_intro_enabled: bool,
    pub auto_skip_segment_types: Vec<AutoSkipSegmentType>,
    /// `animeSkipEnabled`.
    #[serde(default)]
    pub anime_skip_enabled: bool,
    /// `animeSkipClientId` (a credential: never in the settings blob).
    #[serde(default)]
    pub anime_skip_client_id: String,
    /// `introSubmitEnabled`.
    #[serde(default)]
    pub intro_submit_enabled: bool,
    /// `introDbApiKey` (a credential: never in the settings blob).
    #[serde(default)]
    pub intro_db_api_key: String,
}

impl Default for SkipSegmentsSettings {
    fn default() -> Self {
        Self {
            skip_intro_enabled: true,
            auto_skip_segment_types: Vec::new(),
            anime_skip_enabled: false,
            anime_skip_client_id: String::new(),
            intro_submit_enabled: false,
            intro_db_api_key: String::new(),
        }
    }
}

impl SkipSegmentsSettings {
    pub fn decode_auto_skip_csv(raw: Option<&str>) -> Vec<AutoSkipSegmentType> {
        let Some(raw) = raw else { return Vec::new() };
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for part in raw.split(',') {
            if let Some(kind) = AutoSkipSegmentType::from_stored_value(part)
                && seen.insert(kind)
            {
                out.push(kind);
            }
        }
        out
    }

    pub fn encode_auto_skip_csv(types: &[AutoSkipSegmentType]) -> String {
        let mut seen = HashSet::new();
        let mut parts = Vec::new();
        for &kind in types {
            if seen.insert(kind) {
                parts.push(kind.stored_value());
            }
        }
        parts.join(",")
    }
}

/// IntroDB API response (`IntroDbSegmentsResponse`).
#[derive(Debug, Clone, Default, Deserialize)]
pub struct IntroDbSegmentsResponse {
    pub intro: Option<IntroDbSegment>,
    pub recap: Option<IntroDbSegment>,
    pub outro: Option<IntroDbSegment>,
    pub post_credits: Option<IntroDbSegment>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct IntroDbSegment {
    pub start_sec: Option<f64>,
    pub end_sec: Option<f64>,
    pub start_ms: Option<i64>,
    pub end_ms: Option<i64>,
}

impl IntroDbSegment {
    fn to_interval(&self, kind: &str) -> Option<SkipInterval> {
        let start = self
            .start_sec
            .or_else(|| self.start_ms.map(|ms| ms as f64 / 1000.0))?;
        let end = self
            .end_sec
            .or_else(|| self.end_ms.map(|ms| ms as f64 / 1000.0))?;
        if !start.is_finite() || !end.is_finite() || start < 0.0 || end <= start {
            return None;
        }
        Some(SkipInterval {
            start_time: start,
            end_time: end,
            kind: kind.into(),
            provider: "introdb".into(),
        })
    }
}

impl IntroDbSegmentsResponse {
    /// Port of `SkipIntroRepository.fetchFromIntroDb` segment extraction.
    pub fn episode_intervals(&self) -> Vec<SkipInterval> {
        let mut out = Vec::new();
        if let Some(seg) = self.intro.as_ref().and_then(|s| s.to_interval("intro")) {
            out.push(seg);
        }
        if let Some(seg) = self.recap.as_ref().and_then(|s| s.to_interval("recap")) {
            out.push(seg);
        }
        if let Some(seg) = self.outro.as_ref().and_then(|s| s.to_interval("outro")) {
            out.push(seg);
        }
        out
    }

    /// Port of `IntroDbSegmentsResponse.movieSkipIntervals`.
    pub fn movie_intervals(&self) -> Vec<SkipInterval> {
        let credits = self.outro.as_ref().and_then(|s| s.to_interval("movie-credits"));
        let scene = self
            .post_credits
            .as_ref()
            .and_then(|s| s.to_interval("post-credits"));
        let safe_credits = match (credits, &scene) {
            (Some(mut c), Some(s)) if s.start_time < c.end_time && s.end_time > c.start_time => {
                c.end_time = s.start_time;
                (c.end_time > c.start_time).then_some(c)
            }
            (c, _) => c,
        };
        safe_credits.into_iter().chain(scene).collect()
    }
}

/// Port of `InternalSkipAction`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InternalSkipAction {
    pub target_ms: i64,
    pub skips_to_post_credits: bool,
}

fn has_valid_seek_times(interval: &SkipInterval) -> bool {
    interval.start_time.is_finite()
        && interval.end_time.is_finite()
        && interval.start_time >= 0.0
        && interval.end_time > interval.start_time
        && interval.end_time * 1000.0 < i64::MAX as f64
}

/// Port of `SkipInterval.internalSkipAction`.
pub fn internal_skip_action(
    interval: &SkipInterval,
    intervals: &[SkipInterval],
    duration_ms: i64,
) -> Option<InternalSkipAction> {
    if duration_ms <= SHORT_PLACEHOLDER_DURATION_MS {
        return None;
    }
    let normalized = interval.kind.trim().to_ascii_lowercase();
    if normalized == "post-credits" {
        return None;
    }
    let is_movie_credits = normalized == "movie-credits";
    if is_movie_credits && !has_valid_seek_times(interval) {
        return None;
    }
    let can_have_post_credits = is_movie_credits || OUTRO_TYPES.contains(&normalized.as_str());
    let scene = if can_have_post_credits {
        intervals
            .iter()
            .filter(|candidate| {
                candidate.kind.trim().eq_ignore_ascii_case("post-credits")
                    && has_valid_seek_times(candidate)
                    && candidate.start_time >= interval.end_time
                    && (duration_ms <= 0 || candidate.start_time < duration_ms as f64 / 1000.0)
            })
            .min_by(|a, b| a.start_time.total_cmp(&b.start_time))
    } else {
        None
    };
    let has_post_credits_tail = can_have_post_credits
        && has_valid_seek_times(interval)
        && duration_ms > 0
        && duration_ms - (interval.end_time * 1000.0) as i64 > POST_CREDITS_GAP_MS;
    Some(InternalSkipAction {
        target_ms: ((scene.map_or(interval.end_time, |s| s.start_time)) * 1000.0) as i64,
        skips_to_post_credits: scene.is_some() || has_post_credits_tail,
    })
}

/// Stable deduplication key for auto-skip (`SkipInterval.autoSkipKey`).
pub fn auto_skip_key(interval: &SkipInterval) -> String {
    format!(
        "{}:{}:{}:{}",
        interval.provider, interval.kind, interval.start_time, interval.end_time
    )
}

/// Whether `interval` should auto-skip under `selected`.
pub fn should_auto_skip(interval: &SkipInterval, selected: &[AutoSkipSegmentType]) -> bool {
    has_valid_seek_times(interval)
        && AutoSkipSegmentType::from_skip_interval_type(&interval.kind)
            .is_some_and(|kind| selected.contains(&kind))
}

/// `List<SkipInterval>.autoSkipKeysCompletedBy(positionMs)`: the auto-skip keys of the
/// intervals already behind the resume position (none at 0: a fresh playback does not
/// pre-consume them).
pub fn auto_skip_keys_completed_by(
    intervals: &[SkipInterval],
    position_ms: i64,
) -> std::collections::HashSet<String> {
    if position_ms <= 0 {
        return std::collections::HashSet::new();
    }
    intervals
        .iter()
        .filter(|interval| interval.end_time * 1000.0 <= position_ms as f64)
        .map(auto_skip_key)
        .collect()
}

/// `List<SkipInterval>.intervalsAtSeekPositions(fromMs, toMs)`: the recognized intervals the
/// seek starts or ends inside (a manual seek across one consumes it for auto-skip).
pub fn intervals_at_seek_positions(
    intervals: &[SkipInterval],
    from_ms: i64,
    to_ms: i64,
) -> Vec<&SkipInterval> {
    let positions = [from_ms as f64 / 1000.0, to_ms as f64 / 1000.0];
    intervals
        .iter()
        .filter(|interval| {
            AutoSkipSegmentType::from_skip_interval_type(&interval.kind).is_some()
                && positions
                    .iter()
                    .any(|seconds| *seconds >= interval.start_time && *seconds < interval.end_time)
        })
        .collect()
}

/// The active skip interval at `position_ms`, if any.
pub fn active_skip_interval(
    intervals: &[SkipInterval],
    position_ms: i64,
    duration_ms: i64,
) -> Option<(&SkipInterval, InternalSkipAction)> {
    let seconds = position_ms as f64 / 1000.0;
    intervals.iter().find_map(|interval| {
        if seconds >= interval.start_time && seconds < interval.end_time {
            let action = internal_skip_action(interval, intervals, duration_ms)?;
            Some((interval, action))
        } else {
            None
        }
    })
}

/// The skip prompt texts by i18n key, with their English resources.
pub const SKIP_PROMPT_LABELS: [(&str, &str); 6] = [
    ("player_skip_to_post_credits", "Skip to Post-Credits"),
    ("player_skip_intro", "Skip Intro"),
    ("player_skip_movie_credits", "Skip Credits"),
    ("player_skip_outro", "Skip Outro"),
    ("player_skip_recap", "Skip Recap"),
    ("player_skip", "Skip"),
];

/// `skipPromptLabel` (`PlayerScreenRuntimeUi.kt:1596-1603`) with the post-credits case of
/// `skipPromptLabel = …`: the i18n key of the prompt text.
pub fn skip_prompt_label_key(interval: &SkipInterval, action: InternalSkipAction) -> &'static str {
    if action.skips_to_post_credits {
        return "player_skip_to_post_credits";
    }
    match interval.kind.trim().to_ascii_lowercase().as_str() {
        "intro" | "op" | "mixed-op" => "player_skip_intro",
        "movie-credits" => "player_skip_movie_credits",
        "outro" | "ed" | "mixed-ed" | "credits" => "player_skip_outro",
        "recap" => "player_skip_recap",
        _ => "player_skip",
    }
}

/// The English text of [`skip_prompt_label_key`].
pub fn skip_prompt_label(interval: &SkipInterval, action: InternalSkipAction) -> &'static str {
    let key = skip_prompt_label_key(interval, action);
    SKIP_PROMPT_LABELS
        .iter()
        .find(|(candidate, _)| *candidate == key)
        .map_or("Skip", |(_, english)| english)
}

/// Builds the IntroDB segments URL for either a movie or a series episode.
pub fn introdb_segments_url(
    base_url: &str,
    imdb_id: &str,
    season_episode: Option<(i32, i32)>,
) -> Option<String> {
    let base = base_url.trim().trim_end_matches('/');
    let imdb = imdb_id.trim();
    if base.is_empty() || !imdb.starts_with("tt") {
        return None;
    }
    Some(match season_episode {
        Some((season, episode)) => {
            format!("{base}/segments?imdb_id={imdb}&season={season}&episode={episode}")
        }
        None => format!("{base}/segments?imdb_id={imdb}&is_movie=true"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn movie_credits_stop_before_overlapping_post_credits_scene() {
        let response: IntroDbSegmentsResponse = serde_json::from_str(
            r#"{
                "outro": {"start_sec": 6000.0, "end_sec": 6300.0},
                "post_credits": {"start_sec": 6200.0, "end_sec": 6280.0}
            }"#,
        )
        .unwrap();
        let intervals = response.movie_intervals();
        assert_eq!(intervals.len(), 2);
        assert_eq!(intervals[0].kind, "movie-credits");
        assert_eq!(intervals[0].end_time, 6200.0);
        let action = internal_skip_action(&intervals[0], &intervals, 6_350_000).unwrap();
        assert_eq!(action.target_ms, 6_200_000);
        assert!(action.skips_to_post_credits);
        assert_eq!(skip_prompt_label(&intervals[0], action), "Skip to Post-Credits");
    }

    #[test]
    fn active_interval_and_auto_skip_match_upstream_labels() {
        let response: IntroDbSegmentsResponse = serde_json::from_str(
            r#"{
                "intro": {"start_ms": 30000, "end_ms": 90000},
                "recap": {"start_sec": 0.0, "end_sec": 25.0}
            }"#,
        )
        .unwrap();
        let intervals = response.episode_intervals();
        let (interval, action) = active_skip_interval(&intervals, 45_000, 1_800_000).unwrap();
        assert_eq!(skip_prompt_label(interval, action), "Skip Intro");
        assert_eq!(action.target_ms, 90_000);
        assert!(should_auto_skip(interval, &[AutoSkipSegmentType::Intro]));
        assert!(!should_auto_skip(interval, &[AutoSkipSegmentType::Outro]));
    }

    #[test]
    fn auto_skip_csv_round_trips_and_deduplicates() {
        let encoded = SkipSegmentsSettings::encode_auto_skip_csv(&[
            AutoSkipSegmentType::Intro,
            AutoSkipSegmentType::Intro,
            AutoSkipSegmentType::MovieCredits,
        ]);
        assert_eq!(encoded, "intro,movie-credits");
        assert_eq!(
            SkipSegmentsSettings::decode_auto_skip_csv(Some(&encoded)),
            vec![AutoSkipSegmentType::Intro, AutoSkipSegmentType::MovieCredits]
        );
    }

    fn interval(start_time: f64, end_time: f64, kind: &str) -> SkipInterval {
        SkipInterval {
            start_time,
            end_time,
            kind: kind.to_string(),
            provider: "introdb".to_string(),
        }
    }

    #[test]
    fn resumed_playback_consumes_passed_intervals_and_fresh_playback_does_not() {
        let intro = interval(0.0, 90.0, "intro");
        let outro = interval(1_200.0, 1_260.0, "outro");
        let completed = auto_skip_keys_completed_by(&[intro.clone(), outro], 600_000);
        assert_eq!(completed.len(), 1);
        assert!(completed.contains(&auto_skip_key(&intro)));
        assert!(auto_skip_keys_completed_by(&[intro], 0).is_empty());
    }

    #[test]
    fn manual_seek_across_a_recognized_interval_consumes_it() {
        let credits = interval(900.0, 960.0, "movie-credits");
        let scene = interval(970.0, 1_000.0, "post-credits");
        let intervals = vec![credits.clone(), scene];
        let consumed = intervals_at_seek_positions(&intervals, 980_000, 930_000);
        assert_eq!(consumed, vec![&credits]);
        assert!(intervals_at_seek_positions(&intervals, 980_000, 990_000).is_empty());
    }
}
