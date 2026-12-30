//! When the player reports a playback to the trackers
//! (`PlayerScreenRuntimePlaybackActions.kt` at `upstream/Dev` @ `7ecfd69ec`): the start, pause and
//! stop of the item on screen, and what each one tells about the playback behind it.
//!
//! A playback that begins under the completion bar (80 %) opens a session. One that begins past it
//! only reports "watching now": its events are `sessionless`, because Trakt records a watch on
//! every stop from the bar up and would count the same viewing twice.

use crate::completion::TRACKING_COMPLETION_BAR_PERCENT;
use crate::tracking_media::{TrackingMediaReference, TrackingScrobbleAction, TrackingScrobbleEvent};
use std::sync::{Mutex, PoisonError};

const COMPLETION_BAR: f32 = TRACKING_COMPLETION_BAR_PERCENT as f32;

static LAST_ISSUED_PLAYBACK_ID: Mutex<i64> = Mutex::new(0);

/// `nextScrobblePlaybackId`: identifies one run of the player for an item.
pub fn next_scrobble_playback_id(now_epoch_ms: i64) -> i64 {
    let mut last = LAST_ISSUED_PLAYBACK_ID
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    *last = now_epoch_ms.max(*last + 1);
    *last
}

/// `shouldSendPauseScrobble`: a pause stands on a session or on the start above the bar.
pub fn should_send_pause_scrobble(
    has_active_scrobble: bool,
    progress_percent: f32,
    has_start_above_completion_bar: bool,
) -> bool {
    (0.0..=100.0).contains(&progress_percent) && (has_active_scrobble || has_start_above_completion_bar)
}

/// `shouldSendStopScrobble`: a stop also stands on the bar itself, where a viewing ends.
pub fn should_send_stop_scrobble(
    has_active_scrobble: bool,
    progress_percent: f32,
    has_start_above_completion_bar: bool,
) -> bool {
    has_active_scrobble || has_start_above_completion_bar || progress_percent >= COMPLETION_BAR
}

/// `isSessionlessStop`.
pub fn is_sessionless_stop(
    has_opened_session: bool,
    has_active_scrobble: bool,
    has_start_above_completion_bar: bool,
    progress_percent: f32,
) -> bool {
    !has_opened_session
        || (!has_active_scrobble && has_start_above_completion_bar && progress_percent < COMPLETION_BAR)
}

/// `shouldSendStartAboveCompletionBar`: once per stretch of playback.
pub fn should_send_start_above_completion_bar(
    has_sent_above_completion_bar: bool,
    progress_percent: f32,
) -> bool {
    f64::from(progress_percent) >= TRACKING_COMPLETION_BAR_PERCENT && !has_sent_above_completion_bar
}

/// `shouldUpdateTrackingScrobbleAfterSeek`: an active scrobble between 1% and 80%.
pub fn should_update_tracking_scrobble_after_seek(has_active_scrobble: bool, progress_percent: f32) -> bool {
    has_active_scrobble && (1.0..COMPLETION_BAR).contains(&progress_percent)
}

/// A scrobble the player sends, before its media is known (`TrackingScrobbleEvent` without it).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlayerScrobble {
    pub action: TrackingScrobbleAction,
    pub progress_percent: f64,
    pub content_end_percent: Option<f64>,
    pub sessionless: bool,
    pub has_playback_session: bool,
    pub start_progress_percent: Option<f64>,
    pub playback_id: i64,
}

impl PlayerScrobble {
    pub fn event(self, media: TrackingMediaReference) -> TrackingScrobbleEvent {
        TrackingScrobbleEvent {
            media,
            progress_percent: self.progress_percent,
            content_end_percent: self.content_end_percent,
            sessionless: self.sessionless,
            has_playback_session: self.has_playback_session,
            start_progress_percent: self.start_progress_percent,
            playback_id: self.playback_id,
        }
    }
}

/// The scrobble state of the item on screen (`PlayerScreenRuntimeState.kt`).
#[derive(Debug, Clone, Default)]
pub struct PlayerScrobbles {
    /// `hasRequestedScrobbleStartForCurrentItem`.
    active: bool,
    /// `hasSentStartAboveCompletionBarForCurrentItem`.
    start_above_bar: bool,
    /// `hasSentCompletionScrobbleForCurrentItem`.
    completion_sent: bool,
    /// `hasOpenedScrobbleSessionForCurrentItem`.
    opened_session: bool,
    /// `scrobbleStartProgressPercent`.
    start_progress_percent: Option<f64>,
    /// `scrobblePlaybackId`.
    playback_id: i64,
    /// `pendingSeekScrobbleRestart`.
    pub pending_seek_restart: bool,
}

impl PlayerScrobbles {
    /// `resetIdentityStateIfNeeded` for a new item.
    pub fn new(now_epoch_ms: i64) -> Self {
        Self {
            playback_id: next_scrobble_playback_id(now_epoch_ms),
            ..Self::default()
        }
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    /// `emitTrackingScrobbleStart`. `has_identity` is the media's `hasResolvableIdentity`; without
    /// it nothing goes out and the start stays unrequested.
    pub fn start(
        &mut self,
        progress_percent: f32,
        has_identity: bool,
        now_epoch_ms: i64,
    ) -> Option<PlayerScrobble> {
        if progress_percent >= COMPLETION_BAR {
            return self.start_above_completion_bar(progress_percent, has_identity);
        }
        self.start_above_bar = false;
        self.opened_session = true;
        self.start_progress_percent = Some(f64::from(progress_percent));
        if self.active {
            return None;
        }
        // A new session is a new viewing: it has its own end.
        if self.completion_sent {
            self.playback_id = next_scrobble_playback_id(now_epoch_ms);
        }
        self.completion_sent = false;
        self.active = has_identity;
        has_identity.then(|| self.session_scrobble(TrackingScrobbleAction::Start, progress_percent))
    }

    /// `emitTrackingScrobbleStartAboveCompletionBar`: a "watching now" report that opens nothing.
    fn start_above_completion_bar(
        &mut self,
        progress_percent: f32,
        has_identity: bool,
    ) -> Option<PlayerScrobble> {
        if !should_send_start_above_completion_bar(self.start_above_bar, progress_percent) {
            return None;
        }
        self.start_progress_percent = Some(f64::from(progress_percent));
        self.completion_sent = false;
        self.start_above_bar = has_identity;
        has_identity.then(|| PlayerScrobble {
            action: TrackingScrobbleAction::Start,
            progress_percent: f64::from(progress_percent),
            content_end_percent: None,
            sessionless: true,
            has_playback_session: false,
            start_progress_percent: None,
            playback_id: self.playback_id,
        })
    }

    /// The seek start and stop (`emitTrackingSeekScrobbleStart`, `scheduleProgressSyncAfterSeek`).
    pub fn session_scrobble(&self, action: TrackingScrobbleAction, progress_percent: f32) -> PlayerScrobble {
        PlayerScrobble {
            action,
            progress_percent: f64::from(progress_percent),
            content_end_percent: None,
            sessionless: false,
            has_playback_session: true,
            start_progress_percent: None,
            playback_id: self.playback_id,
        }
    }

    /// `emitTrackingScrobblePause`.
    pub fn pause(
        &mut self,
        progress_percent: f32,
        content_end_percent: Option<f64>,
    ) -> Option<PlayerScrobble> {
        self.terminal(
            TrackingScrobbleAction::Pause,
            progress_percent,
            content_end_percent,
        )
    }

    /// `emitStopScrobbleForCurrentProgress`: from the bar up, once per viewing.
    pub fn stop(
        &mut self,
        progress_percent: f32,
        content_end_percent: Option<f64>,
    ) -> Option<PlayerScrobble> {
        if !should_send_stop_scrobble(self.active, progress_percent, self.start_above_bar) {
            return None;
        }
        if progress_percent >= COMPLETION_BAR {
            return self.completion_stop(progress_percent, content_end_percent);
        }
        self.terminal(
            TrackingScrobbleAction::Stop,
            progress_percent,
            content_end_percent,
        )
    }

    /// The engine reports the end of the file (`emitCompletionScrobbleStop(100)`). A stream that
    /// breaks also "ends" for the engine, wherever it was (REV-01): away from the end the stop
    /// carries the real percentage, and each tracker judges it by its own threshold. Upstream sends
    /// 100 % for every reported end.
    pub fn ended(
        &mut self,
        progress_percent: f32,
        is_at_end: bool,
        content_end_percent: Option<f64>,
    ) -> Option<PlayerScrobble> {
        if is_at_end {
            self.completion_stop(100.0, content_end_percent)
        } else {
            self.stop(progress_percent, content_end_percent)
        }
    }

    /// `emitCompletionScrobbleStop`: the natural end (100 %), or a stop past the bar, once.
    fn completion_stop(
        &mut self,
        progress_percent: f32,
        content_end_percent: Option<f64>,
    ) -> Option<PlayerScrobble> {
        if progress_percent < COMPLETION_BAR || self.completion_sent {
            return None;
        }
        self.completion_sent = true;
        self.terminal(
            TrackingScrobbleAction::Stop,
            progress_percent,
            content_end_percent,
        )
    }

    /// Whether `emitBackgroundStopScrobble` has a stop to send: paused past the bar, not reported.
    pub fn can_stop_in_background(&self, progress_percent: f32) -> bool {
        progress_percent >= COMPLETION_BAR && !self.completion_sent
    }

    /// `emitTrackingScrobbleTerminal`.
    fn terminal(
        &mut self,
        action: TrackingScrobbleAction,
        progress_percent: f32,
        content_end_percent: Option<f64>,
    ) -> Option<PlayerScrobble> {
        let is_stop = action == TrackingScrobbleAction::Stop;
        let allowed = if is_stop {
            should_send_stop_scrobble(self.active, progress_percent, self.start_above_bar)
        } else {
            should_send_pause_scrobble(self.active, progress_percent, self.start_above_bar)
        };
        if !allowed {
            return None;
        }
        let sessionless = if is_stop {
            is_sessionless_stop(
                self.opened_session,
                self.active,
                self.start_above_bar,
                progress_percent,
            )
        } else {
            !self.active && self.start_above_bar
        };
        self.active = false;
        self.start_above_bar = false;
        self.pending_seek_restart = false;
        Some(PlayerScrobble {
            action,
            progress_percent: f64::from(progress_percent),
            content_end_percent,
            sessionless,
            has_playback_session: self.opened_session,
            start_progress_percent: self.start_progress_percent,
            playback_id: self.playback_id,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_start_above_the_bar_is_sent_once_per_stretch() {
        assert!(should_send_start_above_completion_bar(false, 80.0));
        assert!(!should_send_start_above_completion_bar(true, 85.0));
        assert!(!should_send_start_above_completion_bar(false, 79.9));
    }

    #[test]
    fn a_pause_needs_a_session_or_a_start_above_the_bar() {
        assert!(!should_send_pause_scrobble(false, 50.0, false));
        assert!(should_send_pause_scrobble(false, 50.0, true));
        assert!(should_send_pause_scrobble(true, 50.0, false));
        assert!(!should_send_pause_scrobble(true, 120.0, false));
    }

    #[test]
    fn a_stop_above_the_bar_stands_on_the_bar_alone() {
        assert!(should_send_stop_scrobble(false, 80.0, false));
        assert!(!should_send_stop_scrobble(false, 50.0, false));
        assert!(should_send_stop_scrobble(false, 50.0, true));
        assert!(should_send_stop_scrobble(true, 50.0, false));
    }

    #[test]
    fn a_stop_is_sessionless_when_no_session_was_opened() {
        assert!(is_sessionless_stop(false, false, true, 100.0));
        assert!(is_sessionless_stop(false, false, false, 95.0));
        assert!(!is_sessionless_stop(true, true, false, 100.0));
        assert!(!is_sessionless_stop(true, false, true, 95.0));
        assert!(is_sessionless_stop(true, false, true, 40.0));
    }

    #[test]
    fn only_an_active_scrobble_under_the_bar_follows_a_seek() {
        assert!(should_update_tracking_scrobble_after_seek(true, 1.0));
        assert!(!should_update_tracking_scrobble_after_seek(true, 0.5));
        assert!(!should_update_tracking_scrobble_after_seek(true, 80.0));
        assert!(!should_update_tracking_scrobble_after_seek(false, 50.0));
    }

    #[test]
    fn playback_ids_never_repeat() {
        let first = next_scrobble_playback_id(5);
        let second = next_scrobble_playback_id(5);
        assert!(second > first);
        assert!(next_scrobble_playback_id(i64::from(i32::MAX)) > second);
    }

    #[test]
    fn a_playback_from_the_start_owns_its_pause_and_its_end() {
        let mut scrobbles = PlayerScrobbles::new(0);
        let start = scrobbles.start(1.0, true, 0).unwrap();
        assert_eq!(start.action, TrackingScrobbleAction::Start);
        assert!(start.has_playback_session && !start.sessionless);
        assert!(scrobbles.start(2.0, true, 0).is_none());

        let pause = scrobbles.pause(50.0, Some(95.0)).unwrap();
        assert!(!pause.sessionless && pause.has_playback_session);
        assert_eq!(pause.content_end_percent, Some(95.0));
        assert_eq!(pause.start_progress_percent, Some(2.0));
        assert!(scrobbles.pause(50.0, None).is_none());

        scrobbles.start(50.0, true, 0).unwrap();
        let end = scrobbles.completion_stop(100.0, None).unwrap();
        assert_eq!(end.progress_percent, 100.0);
        assert!(!end.sessionless);
        assert_eq!(end.playback_id, start.playback_id);
        // The end is reported once, however the player leaves.
        assert!(scrobbles.stop(100.0, None).is_none());
        assert!(scrobbles.completion_stop(100.0, None).is_none());
    }

    /// REV-01: the engine reports a stream that breaks at 35 % as ended too.
    #[test]
    fn an_end_away_from_the_end_is_a_stop_where_it_broke() {
        let mut scrobbles = PlayerScrobbles::new(0);
        scrobbles.start(10.0, true, 0).unwrap();
        let broken = scrobbles.ended(35.0, false, Some(95.0)).unwrap();
        assert_eq!(broken.action, TrackingScrobbleAction::Stop);
        assert_eq!(broken.progress_percent, 35.0);
        assert!(scrobbles.ended(35.0, false, None).is_none());
        // Played again to the real end, wherever the engine stops counting.
        scrobbles.start(35.0, true, 0).unwrap();
        let end = scrobbles.ended(99.4, true, None).unwrap();
        assert_eq!(end.progress_percent, 100.0);
        assert!(scrobbles.stop(99.4, None).is_none());
        // Past the bar each tracker judges the real percentage by its own threshold.
        let mut late = PlayerScrobbles::new(0);
        late.start(10.0, true, 0).unwrap();
        assert_eq!(late.ended(85.0, false, None).unwrap().progress_percent, 85.0);
        // Already reported as paused: nothing more to say.
        let mut paused = PlayerScrobbles::new(0);
        paused.start(10.0, true, 0).unwrap();
        paused.pause(35.0, None).unwrap();
        assert!(paused.ended(35.0, false, None).is_none());
    }

    #[test]
    fn a_playback_resumed_past_the_bar_is_sessionless() {
        let mut scrobbles = PlayerScrobbles::new(0);
        let start = scrobbles.start(85.0, true, 0).unwrap();
        assert!(start.sessionless && !start.has_playback_session);
        assert!(scrobbles.start(86.0, true, 0).is_none());

        let pause = scrobbles.pause(88.0, None).unwrap();
        assert!(pause.sessionless);
        // The pause ends the stretch: the resume reports the playback again.
        assert!(scrobbles.start(88.0, true, 0).unwrap().sessionless);
        let stop = scrobbles.stop(97.0, None).unwrap();
        assert!(stop.sessionless && !stop.has_playback_session);
        assert_eq!(stop.start_progress_percent, Some(88.0));
    }

    #[test]
    fn a_seek_back_under_the_bar_is_a_viewing_of_its_own() {
        let mut scrobbles = PlayerScrobbles::new(0);
        let first = scrobbles.start(85.0, true, 0).unwrap();
        scrobbles.stop(99.0, None).unwrap();
        let restarted = scrobbles.start(10.0, true, 0).unwrap();
        assert!(!restarted.sessionless);
        assert_ne!(restarted.playback_id, first.playback_id);
        assert!(!scrobbles.stop(95.0, None).unwrap().sessionless);
    }

    #[test]
    fn a_playback_that_resumes_after_its_end_past_the_bar_keeps_its_id() {
        let mut scrobbles = PlayerScrobbles::new(0);
        scrobbles.start(10.0, true, 0).unwrap();
        let first = scrobbles.stop(85.0, None).unwrap();
        scrobbles.start(85.0, true, 0).unwrap();
        let second = scrobbles.completion_stop(100.0, None).unwrap();
        // Trakt and MDBList drop the second completion of the same playback by this id.
        assert_eq!(second.playback_id, first.playback_id);
        assert!(!second.sessionless);
    }

    #[test]
    fn without_an_identity_nothing_is_sent_and_a_later_start_still_can() {
        let mut scrobbles = PlayerScrobbles::new(0);
        assert!(scrobbles.start(10.0, false, 0).is_none());
        assert!(!scrobbles.is_active());
        assert!(scrobbles.start(10.0, true, 0).is_some());
    }

    #[test]
    fn the_background_stop_waits_for_the_bar_and_is_sent_once() {
        let mut scrobbles = PlayerScrobbles::new(0);
        scrobbles.start(10.0, true, 0).unwrap();
        scrobbles.pause(50.0, None).unwrap();
        assert!(!scrobbles.can_stop_in_background(50.0));
        scrobbles.start(50.0, true, 0).unwrap();
        scrobbles.pause(96.0, None).unwrap();
        assert!(scrobbles.can_stop_in_background(96.0));
        assert_eq!(
            scrobbles.stop(96.0, None).unwrap().action,
            TrackingScrobbleAction::Stop
        );
        assert!(!scrobbles.can_stop_in_background(96.0));
    }
}
