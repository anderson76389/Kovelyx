//! Where the content of a playback ends, from its credits marker (`SkipModels.kt` at
//! `upstream/Dev` @ `7ecfd69ec`): the trackers and the local progress row read it instead of a
//! percentage alone, whatever the skip settings say.

use crate::next_episode::{SkipInterval, is_outro};

/// `ContentEndToleranceSeconds`: the marker is read this much early, whatever the runtime.
pub const CONTENT_END_TOLERANCE_SECONDS: f64 = 5.0;

/// `creditsStartSeconds`: the earliest series outro or film credits (`ContentEndSegmentTypes`).
pub fn credits_start_seconds(intervals: &[SkipInterval]) -> Option<f64> {
    intervals
        .iter()
        .filter(|interval| is_outro(&interval.kind) || interval.kind == "movie-credits")
        .map(|interval| interval.start_time)
        .min_by(f64::total_cmp)
}

/// `contentEndPercentAt`: the marker as a percentage of the video, when it is a position inside it.
pub fn content_end_percent_at(credits_start_seconds: Option<f64>, duration_ms: i64) -> Option<f64> {
    let start = credits_start_seconds?;
    if duration_ms <= 0 || !start.is_finite() || start <= 0.0 {
        return None;
    }
    let start_ms = start * 1_000.0;
    (start_ms < duration_ms as f64).then(|| start_ms / duration_ms as f64 * 100.0)
}

/// `contentEndPercentAt(...).contentEndWithTolerance(...)` (`externalContentEndPercent`): where the
/// content ends for a tracker and for the local row.
pub fn content_end_percent(credits_start_seconds: Option<f64>, duration_ms: i64) -> Option<f64> {
    let percent = content_end_percent_at(credits_start_seconds, duration_ms)?;
    let tolerance = CONTENT_END_TOLERANCE_SECONDS * 1_000.0 / duration_ms as f64 * 100.0;
    Some((percent - tolerance).max(0.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    const THIRTY_MINUTES_MS: i64 = 1_800_000;

    fn interval(start: f64, end: f64, kind: &str) -> SkipInterval {
        SkipInterval {
            start_time: start,
            end_time: end,
            kind: kind.into(),
            provider: "introdb".into(),
        }
    }

    fn percent(intervals: &[SkipInterval], duration_ms: i64) -> Option<f64> {
        content_end_percent_at(credits_start_seconds(intervals), duration_ms)
    }

    fn near(actual: Option<f64>, expected: f64) {
        assert!((actual.unwrap() - expected).abs() < 0.001, "{actual:?}");
    }

    #[test]
    fn the_earliest_outro_or_film_credits_end_the_content() {
        near(
            percent(&[interval(1_584.0, 1_740.0, "outro")], THIRTY_MINUTES_MS),
            88.0,
        );
        near(
            percent(&[interval(1_620.0, 1_800.0, "movie-credits")], THIRTY_MINUTES_MS),
            90.0,
        );
        near(
            percent(
                &[
                    interval(1_620.0, 1_750.0, "outro"),
                    interval(1_584.0, 1_700.0, "ed"),
                ],
                THIRTY_MINUTES_MS,
            ),
            88.0,
        );
        assert_eq!(percent(&[interval(90.0, 180.0, "op")], THIRTY_MINUTES_MS), None);
        assert_eq!(percent(&[], THIRTY_MINUTES_MS), None);
    }

    #[test]
    fn a_marker_outside_the_video_is_not_usable() {
        let outro = [interval(1_584.0, 1_740.0, "outro")];
        assert_eq!(percent(&outro, 0), None);
        assert_eq!(percent(&outro, -1), None);
        assert_eq!(
            percent(&[interval(1_900.0, 1_950.0, "outro")], THIRTY_MINUTES_MS),
            None
        );
        assert_eq!(percent(&[interval(0.0, 30.0, "outro")], THIRTY_MINUTES_MS), None);
    }

    #[test]
    fn the_marker_is_read_five_seconds_early_whatever_the_runtime() {
        near(
            content_end_percent(Some(1_100.0), 1_200_000),
            1_095.0 / 1_200.0 * 100.0,
        );
        near(
            content_end_percent(Some(7_100.0), 7_200_000),
            7_095.0 / 7_200.0 * 100.0,
        );
        near(content_end_percent(Some(3.0), 1_200_000), 0.0);
        assert_eq!(content_end_percent(None, 1_200_000), None);
        assert_eq!(content_end_percent(Some(1_584.0), 0), None);
    }
}
