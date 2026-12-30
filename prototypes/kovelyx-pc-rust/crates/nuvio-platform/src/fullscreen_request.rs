//! RLX-04: a GTK window's fullscreen state as the shell sees it. GTK documents that "not all
//! window managers honor requests to fullscreen windows" and that the result is tracked through
//! `window-state-event` (`gtk_window_fullscreen`). A refused request sends no event at all, so a
//! request is trusted only until the window manager answers, or until a check
//! [`SETTLE_AFTER`] later reads the real `GdkWindow` state (`gdk_window_get_state`).
//!
//! Kept free of GTK so the decisions run in the Windows test suite.

use std::time::Duration;

/// How long an unanswered fullscreen request is trusted before the real GDK state wins.
pub(crate) const SETTLE_AFTER: Duration = Duration::from_millis(500);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct FullscreenState {
    /// The last state GDK reported (`window-state-event`, or `gdk_window_get_state` when settling).
    reported: bool,
    /// The newest request the window manager has not answered yet: target and serial.
    pending: Option<(bool, u64)>,
    serial: u64,
}

impl FullscreenState {
    pub(crate) fn new(reported: bool) -> Self {
        Self {
            reported,
            ..Self::default()
        }
    }

    /// The state the shell shows and toggles from: the GDK state, or a request younger than
    /// [`SETTLE_AFTER`] that the window manager has not answered (so a second F11 during the
    /// round trip reverses the first instead of repeating it).
    pub(crate) fn effective(&self) -> bool {
        self.pending.map_or(self.reported, |(target, _)| target)
    }

    /// A fullscreen or unfullscreen request goes to the window manager. Returns the serial the
    /// settle check passes back to [`Self::settle`].
    pub(crate) fn request(&mut self, target: bool) -> u64 {
        self.serial = self.serial.wrapping_add(1);
        self.pending = Some((target, self.serial));
        self.serial
    }

    /// GDK reported a fullscreen change (`window-state-event` with `FULLSCREEN` in its changed
    /// mask). The window manager answered, whatever was pending. Returns the new effective state
    /// when it changed.
    pub(crate) fn report(&mut self, fullscreen: bool) -> Option<bool> {
        let before = self.effective();
        self.reported = fullscreen;
        self.pending = None;
        (before != fullscreen).then_some(fullscreen)
    }

    /// The check [`SETTLE_AFTER`] after request `serial`. `actual` is the real GDK state then,
    /// `None` while the GTK window has no `GdkWindow` (GTK applies the request when it maps the
    /// window and reports it then). A newer request or an answer since then makes this a no-op.
    /// Returns the new effective state when the window manager ignored the request.
    pub(crate) fn settle(&mut self, serial: u64, actual: Option<bool>) -> Option<bool> {
        if !matches!(self.pending, Some((_, pending)) if pending == serial) {
            return None;
        }
        let actual = actual?;
        let before = self.effective();
        self.reported = actual;
        self.pending = None;
        (before != actual).then_some(actual)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unanswered_request_is_trusted_for_half_a_second() {
        // RLX-04: long enough for a window manager's answer, short enough for a second F11.
        assert_eq!(SETTLE_AFTER, Duration::from_millis(500));
    }

    #[test]
    fn a_request_shows_at_once_and_the_answer_keeps_it() {
        let mut state = FullscreenState::new(false);
        let serial = state.request(true);
        assert!(
            state.effective(),
            "the HUD switches before the window manager answers"
        );
        // The window manager answers: nothing changes for the shell.
        assert_eq!(state.report(true), None);
        assert!(state.effective());
        // The settle check of that request finds nothing to do.
        assert_eq!(state.settle(serial, Some(true)), None);
        assert!(state.effective());
    }

    #[test]
    fn a_refused_request_falls_back_to_the_real_state_after_the_check() {
        // RLX-04: a window manager that refuses fullscreen sends no window-state-event.
        let mut state = FullscreenState::new(false);
        let serial = state.request(true);
        assert!(state.effective());
        assert_eq!(
            state.settle(serial, Some(false)),
            Some(false),
            "reconcile the HUD and was_fullscreen"
        );
        assert!(!state.effective());
        // So the next F11 asks for fullscreen again: one press, not two.
        let next = state.request(!state.effective());
        assert!(state.effective());
        assert_eq!(state.settle(next, Some(true)), None);
    }

    #[test]
    fn a_second_toggle_during_the_round_trip_reverses_the_first() {
        let mut state = FullscreenState::new(false);
        let first = state.request(!state.effective());
        let second = state.request(!state.effective());
        assert!(!state.effective(), "two quick F11 presses end windowed");
        // The first check is stale; the second one confirms the real state.
        assert_eq!(state.settle(first, Some(false)), None);
        assert_eq!(state.settle(second, Some(false)), None);
        assert!(!state.effective());
    }

    #[test]
    fn a_late_answer_after_the_check_still_wins() {
        // A slow compositor confirms after the check gave up: the event corrects it again.
        let mut state = FullscreenState::new(false);
        let serial = state.request(true);
        assert_eq!(state.settle(serial, Some(false)), Some(false));
        assert_eq!(state.report(true), Some(true));
        assert!(state.effective());
    }

    #[test]
    fn window_manager_changes_are_followed() {
        // A WM shortcut or the compositor leaves fullscreen on its own.
        let mut state = FullscreenState::new(true);
        assert_eq!(state.report(false), Some(false));
        assert_eq!(state.report(false), None);
        assert!(!state.effective());
    }

    #[test]
    fn an_unrealized_window_keeps_its_request_until_it_maps() {
        // `gtk_window_fullscreen` before the window is shown: GTK applies it at map time.
        let mut state = FullscreenState::new(false);
        let serial = state.request(true);
        assert_eq!(state.settle(serial, None), None);
        assert!(state.effective(), "PLH-08: the launch restore stays requested");
        assert_eq!(state.report(true), None);
        assert!(state.effective());
    }

    #[test]
    fn a_request_matching_the_real_state_settles_quietly() {
        // `unfullscreen` on a windowed window: no event will come, and nothing changes.
        let mut state = FullscreenState::new(false);
        let serial = state.request(false);
        assert_eq!(state.settle(serial, Some(false)), None);
        assert!(!state.effective());
    }
}
