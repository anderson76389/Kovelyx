//! Where a playback counts as finished, for the trackers and for the local progress row:
//! `TRACKING_COMPLETION_BAR_PERCENT` (`TrackingWrites.kt`), the watched threshold of
//! `SimklRewatchMode.kt` (MDBList uses the same rules), `localCompletionThresholdFor`
//! (`TrackingReads.kt`) and `completionFractionFor` (`WatchingPolicies.kt`) at `upstream/Dev` @
//! `7ecfd69ec`.

use nuvio_core::{PLAYBACK_END_TOLERANCE_MS, PlayerPlaybackSnapshot};

use crate::progress::COMPLETION_PERCENT_THRESHOLD;

/// `TRACKING_COMPLETION_BAR_PERCENT`: the player reports a finished playback from here up, and
/// Trakt records a watch on a stop from here up.
pub const TRACKING_COMPLETION_BAR_PERCENT: f64 = 80.0;

/// `SIMKL_REWATCH_MIN_PROGRESS_PERCENT`: where a tracker itself marks a title watched.
pub const MIN_WATCHED_PERCENT: f64 = 80.0;
/// `SIMKL_WATCHED_THRESHOLD_MIN_PERCENT`.
pub const WATCHED_THRESHOLD_MIN_PERCENT: i32 = 80;
/// `SIMKL_WATCHED_THRESHOLD_MAX_PERCENT`.
pub const WATCHED_THRESHOLD_MAX_PERCENT: i32 = 100;
/// `SIMKL_WATCHED_THRESHOLD_DEFAULT_PERCENT`.
pub const WATCHED_THRESHOLD_DEFAULT_PERCENT: i32 = 80;
/// `SIMKL_MIN_PROGRESS_QUERY_KEY` / `MDBLIST_MIN_PROGRESS_QUERY_KEY`.
pub const MIN_PROGRESS_QUERY_KEY: &str = "min_progress";

/// The bounds a tracker accepts for `min_progress`.
const MIN_PROGRESS_MIN_PERCENT: i32 = 50;
const MIN_PROGRESS_MAX_PERCENT: i32 = 100;

/// Whether an engine that reports the end of the file is at the end of the content.
pub fn is_at_end(position_ms: i64, duration_ms: i64) -> bool {
    duration_ms > 0 && duration_ms - position_ms <= PLAYBACK_END_TOLERANCE_MS
}

/// Whether a reported end finishes the playback (REV-01, not upstream). An engine also reports the
/// end when a read fails for good, wherever it was: such an end is an interruption unless the
/// playback had passed `threshold_percent` (the bar of a source that has one, else 80 %).
pub fn reached_end(position_ms: i64, duration_ms: i64, threshold_percent: Option<f64>) -> bool {
    let bar = threshold_percent.unwrap_or(TRACKING_COMPLETION_BAR_PERCENT);
    is_at_end(position_ms, duration_ms)
        || (duration_ms > 0 && position_ms as f64 / duration_ms as f64 * 100.0 >= bar)
}

/// Whether the playback of a snapshot finished. A file that never played has not, however far in it
/// would have started (REV-05).
pub fn is_finished(snapshot: &PlayerPlaybackSnapshot, threshold_percent: Option<f64>) -> bool {
    snapshot.ended
        && snapshot.has_played
        && reached_end(snapshot.position_ms, snapshot.duration_ms, threshold_percent)
}

/// `coerceSimklWatchedThresholdPercent`.
pub fn coerce_watched_threshold_percent(percent: i32) -> i32 {
    percent.clamp(WATCHED_THRESHOLD_MIN_PERCENT, WATCHED_THRESHOLD_MAX_PERCENT)
}

/// `resolvedSimklCompletionPercent`: the credits marker when it is one a tracker can count a watch
/// at, else the user's threshold (never under 80 %).
pub fn resolved_completion_percent(user_threshold_percent: f64, content_end_percent: Option<f64>) -> f64 {
    let user_threshold = if user_threshold_percent.is_finite() {
        user_threshold_percent.max(MIN_WATCHED_PERCENT)
    } else {
        MIN_WATCHED_PERCENT
    };
    content_end_percent
        .filter(|marker| marker.is_finite() && *marker >= MIN_WATCHED_PERCENT)
        .unwrap_or(user_threshold)
}

/// `simklMinProgressPercent`: the whole number a scrobble call carries as `min_progress`.
pub fn min_progress_percent(completion_threshold_percent: f64) -> i32 {
    if completion_threshold_percent.is_finite() {
        (completion_threshold_percent as i32).clamp(MIN_PROGRESS_MIN_PERCENT, MIN_PROGRESS_MAX_PERCENT)
    } else {
        MIN_WATCHED_PERCENT as i32
    }
}

/// `simklCompletionThresholdPercent`: where the account counts a playback as watched, the same
/// whole number on the scrobble and in the local row.
pub fn completion_threshold_percent(user_threshold_percent: i32, content_end_percent: Option<f64>) -> i32 {
    min_progress_percent(resolved_completion_percent(
        f64::from(user_threshold_percent),
        content_end_percent,
    ))
}

/// `simklPlaybackHadSession`: the playback opened a session, or began under the threshold.
pub fn playback_had_session(
    has_playback_session: bool,
    start_progress_percent: Option<f64>,
    completion_threshold_percent: f64,
) -> bool {
    has_playback_session || start_progress_percent.is_some_and(|start| start < completion_threshold_percent)
}

/// `localCompletionThresholdFor`: the fraction of a local row when the progress source counts a
/// watch only from a higher point than the app's own 90 %.
pub fn local_completion_threshold_for(source_threshold_percent: Option<f64>) -> Option<f64> {
    let fraction = source_threshold_percent.filter(|percent| percent.is_finite())? / 100.0;
    (fraction > f64::from(COMPLETION_PERCENT_THRESHOLD) / 100.0).then(|| fraction.min(1.0))
}

/// `completionFractionFor`: the credits marker as a fraction of the content; a marker at the very
/// start is not one.
pub fn completion_fraction_for(content_end_percent: Option<f64>) -> Option<f64> {
    content_end_percent
        .filter(|percent| percent.is_finite() && *percent > 0.0)
        .map(|percent| percent / 100.0)
        .filter(|fraction| (0.0..=1.0).contains(fraction))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::progress::is_progress_complete;

    #[test]
    fn an_end_counts_only_near_the_end_or_past_the_bar() {
        let duration = 600_000;
        assert!(reached_end(duration, duration, None));
        assert!(reached_end(480_000, duration, None));
        // A stream that broke at 35 %, one that never opened and one without a duration.
        assert!(!reached_end(210_000, duration, None));
        assert!(!reached_end(0, duration, None));
        assert!(!reached_end(210_000, 0, None));
        // A source that counts a watch only from 95 %.
        assert!(!reached_end(510_000, duration, Some(95.0)));
        assert!(reached_end(595_500, duration, Some(100.0)));
        assert!(is_at_end(595_000, duration) && !is_at_end(594_999, duration));
    }

    /// REV-05: a resume whose source gave nothing ends as well, and finishes nothing.
    #[test]
    fn a_file_that_never_played_is_not_finished() {
        let snapshot = PlayerPlaybackSnapshot {
            position_ms: 598_000,
            duration_ms: 600_000,
            ended: true,
            has_played: true,
            ..PlayerPlaybackSnapshot::default()
        };
        assert!(is_finished(&snapshot, None));
        assert!(!is_finished(
            &PlayerPlaybackSnapshot {
                has_played: false,
                ..snapshot.clone()
            },
            None
        ));
        assert!(!is_finished(
            &PlayerPlaybackSnapshot {
                position_ms: 300_000,
                ..snapshot
            },
            None
        ));
    }

    #[test]
    fn the_threshold_is_the_users_or_a_usable_credits_marker() {
        assert_eq!(coerce_watched_threshold_percent(12), 80);
        assert_eq!(coerce_watched_threshold_percent(140), 100);
        assert_eq!(completion_threshold_percent(95, None), 95);
        assert_eq!(completion_threshold_percent(50, None), 80);
        // The marker wins on both sides of the user's number, cut to a whole one.
        assert_eq!(completion_threshold_percent(95, Some(91.6)), 91);
        assert_eq!(completion_threshold_percent(80, Some(94.9)), 94);
        // Under 80 % the account would not count the stop, so the threshold decides.
        assert_eq!(completion_threshold_percent(95, Some(70.0)), 95);
        assert_eq!(completion_threshold_percent(95, Some(f64::NAN)), 95);
        assert_eq!(min_progress_percent(f64::NAN), 80);
        assert_eq!(min_progress_percent(12.0), 50);
        assert_eq!(min_progress_percent(140.0), 100);
    }

    #[test]
    fn a_playback_that_began_past_the_threshold_had_no_session() {
        assert!(playback_had_session(true, None, 80.0));
        assert!(playback_had_session(false, Some(86.0), 94.0));
        assert!(!playback_had_session(false, Some(85.0), 80.0));
        assert!(!playback_had_session(false, None, 80.0));
    }

    #[test]
    fn only_a_higher_source_bar_raises_the_local_one() {
        assert_eq!(local_completion_threshold_for(None), None);
        assert_eq!(local_completion_threshold_for(Some(f64::NAN)), None);
        assert_eq!(local_completion_threshold_for(Some(80.0)), None);
        assert_eq!(local_completion_threshold_for(Some(90.0)), None);
        assert_eq!(local_completion_threshold_for(Some(96.0)), Some(0.96));
        assert_eq!(local_completion_threshold_for(Some(140.0)), Some(1.0));

        let threshold = local_completion_threshold_for(Some(96.0));
        let complete = |position, threshold| is_progress_complete(position, 6_000_000, false, threshold);
        assert!(!complete(5_520_000, threshold));
        assert!(complete(5_760_000, threshold));
        assert!(complete(5_520_000, None));
    }

    #[test]
    fn the_credits_marker_becomes_the_completion_fraction() {
        assert_eq!(completion_fraction_for(None), None);
        assert_eq!(completion_fraction_for(Some(96.0)), Some(0.96));
        for unusable in [0.0, -5.0, f64::NAN, 101.0] {
            assert_eq!(completion_fraction_for(Some(unusable)), None);
        }
        let marker = completion_fraction_for(Some(95.75));
        assert!(!is_progress_complete(1_910_000, 2_000_000, false, marker));
        assert!(is_progress_complete(1_918_000, 2_000_000, false, marker));
        assert!(!is_progress_complete(1_780_000, 2_000_000, false, None));
        assert!(is_progress_complete(1_800_000, 2_000_000, false, None));
        assert!(is_progress_complete(1, 2_000_000, true, marker));
    }
}
