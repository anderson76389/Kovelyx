//! The parts of what plays that can be skipped (`PlayerNextEpisode.kt`, `SkipIntroRepository`): where
//! they are, and skipping the kinds chosen in Settings → Skip segments without being asked.
use super::*;
use crate::Command;
use nuvio_player::{
    next_episode::SkipInterval,
    skip_intro::{
        active_skip_interval, auto_skip_key, auto_skip_keys_completed_by, intervals_at_seek_positions,
        should_auto_skip,
    },
};
use std::{
    cell::{Cell, RefCell},
    collections::HashSet,
};

/// Seeks that follow each other this closely start where the last one goes (`PendingSeekWindow`).
const PENDING_SEEK: Duration = Duration::from_millis(1_500);

#[derive(Default)]
pub(super) struct Segments {
    /// What was opened.
    pub(super) playing: Option<WatchProgressPlaybackSession>,
    request: Option<Request>,
    /// What the services answered.
    pub(super) known: Vec<SkipInterval>,
    /// Where playback started: what is before it is not skipped anymore.
    start: Option<(i64, f32)>,
    /// Skipped, or passed by, once. The same part is not skipped by itself again.
    keys: HashSet<String>,
    passed: Vec<SkipInterval>,
    /// Where the user last went from, and where to.
    seek: Option<(i64, i64)>,
    pending: Option<(i64, Instant)>,
    pub(super) prompt: Prompt,
    /// The top of what is said over the timeline, in the window.
    pub(super) heading: std::rc::Rc<Cell<Option<f32>>>,
}
/// A question that is given up once nobody waits for the answer.
struct Request(tokio::task::AbortHandle);
impl Drop for Request {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// The button that skips what plays.
#[derive(Default)]
pub(super) struct Prompt {
    /// What it was last there for, since when it runs out, and whether it did.
    state: RefCell<(String, Option<Instant>, bool)>,
    pub(super) lift: Cell<Option<motion::Glide>>,
}
impl Prompt {
    /// Whether it is there, and how much of its time is over while it runs out. That is only while
    /// the controls are hidden.
    pub(super) fn shown(&self, part: &str, controls: bool, now: Instant) -> Option<Option<f32>> {
        const STAYS: Duration = Duration::from_secs(10);
        let mut state = self.state.borrow_mut();
        if state.0 != part {
            *state = (part.to_owned(), None, false);
        }
        if controls {
            state.1 = None;
            return Some(None);
        }
        let since = *state.1.get_or_insert(now);
        let spent = now.saturating_duration_since(since);
        state.2 |= spent >= STAYS;
        (!state.2).then(|| Some(spent.as_secs_f32() / STAYS.as_secs_f32()))
    }
}

impl Segments {
    /// Where to go on when the part that plays is skipped by itself.
    fn next(
        &mut self,
        intervals: &[SkipInterval],
        chosen: &[nuvio_player::skip_intro::AutoSkipSegmentType],
        position_ms: i64,
        duration_ms: i64,
    ) -> Option<i64> {
        let start = self.start.map_or(0, |(position, fraction)| {
            if position > 0 {
                position
            } else {
                (duration_ms as f64 * f64::from(fraction)) as i64
            }
        });
        self.keys.extend(auto_skip_keys_completed_by(intervals, start));
        if let Some((from, to)) = self.seek {
            for interval in intervals_at_seek_positions(intervals, from, to) {
                if !self.passed.contains(interval) {
                    self.passed.push(interval.clone());
                }
            }
        }
        let (interval, action) = active_skip_interval(intervals, position_ms, duration_ms)?;
        let skips = should_auto_skip(interval, chosen)
            && !self.passed.contains(interval)
            && self.keys.insert(auto_skip_key(interval));
        skips.then(|| {
            self.passed.push(interval.clone());
            action.target_ms.max(0)
        })
    }

    /// The user goes somewhere else, `by` so much or to a place.
    fn moved(&mut self, position_ms: i64, duration_ms: i64, command: Command) {
        let pending = self
            .pending
            .filter(|(_, at)| matches!(command, Command::SeekBy(_)) && at.elapsed() < PENDING_SEEK);
        let from = pending.map_or(position_ms, |(target, _)| target);
        let target = match command {
            Command::SeekBy(ms) => from.saturating_add(ms),
            Command::SeekTo(ms) => ms,
            _ => return,
        };
        let end = if duration_ms > 0 { duration_ms } else { i64::MAX };
        let target = target.clamp(0, end);
        self.seek = Some((from, target));
        self.pending = matches!(command, Command::SeekBy(_)).then(|| (target, Instant::now()));
    }
}

impl Player {
    /// Asks the services about what was just opened.
    pub(super) fn find_segments(
        &mut self,
        playing: &WatchProgressPlaybackSession,
        start_ms: i64,
        fraction: Option<f32>,
        cx: &mut Context<Self>,
    ) {
        let a = self.app();
        let settings = a.playback_navigation.preferences.skip.clone();
        a.playback_navigation.segments = Segments {
            playing: Some(playing.clone()),
            start: Some((start_ms, fraction.unwrap_or_default())),
            ..Default::default()
        };
        let Some(data) = a.data.clone() else { return };
        // Tests ask only a server of their own.
        #[cfg(test)]
        if !nuvio_gpui_tracking::introdb_has_stand_in() {
            return;
        }
        let playing = playing.clone();
        let work = rt().spawn(async move { data.tracking().skip_intervals(&playing, &settings).await });
        self.app().playback_navigation.segments.request = Some(Request(work.abort_handle()));
        let ours = work.id();
        cx.spawn(async move |this, cx| {
            let Ok(known) = work.await else { return };
            let _ = this.update(cx, |v, cx| {
                let Some(a) = v.desktop.as_mut() else { return };
                let segments = &mut a.playback_navigation.segments;
                // Something else may have been opened since.
                if segments
                    .request
                    .as_ref()
                    .is_some_and(|request| request.0.id() == ours)
                {
                    segments.request = None;
                    segments.known = known;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The user seeks. What they left or went into is not skipped by itself anymore.
    pub(crate) fn note_seek(&mut self, command: Command) {
        let playback = &self.output.playback;
        let (position, duration) = (playback.position_ms, playback.duration_ms);
        if let Some(a) = self.desktop.as_mut() {
            a.playback_navigation.segments.moved(position, duration, command);
        }
    }

    /// Skips what is chosen to be skipped, on each update of the player.
    pub(super) fn skip_chosen_segments(&mut self, cx: &mut Context<Self>) {
        let playback = &self.output.playback;
        let (position, duration) = (playback.position_ms, playback.duration_ms);
        let held = self.party_timeline_locked();
        if self.commands.is_none() || playback.loading || self.output.error.is_some() || held {
            return;
        }
        let intervals = self.skip_intervals().into_owned();
        let Some(a) = self.desktop.as_mut() else { return };
        let navigation = &mut a.playback_navigation;
        let chosen = &navigation.preferences.skip.auto_skip_segment_types;
        if intervals.is_empty() || chosen.is_empty() || navigation.segments.playing.is_none() {
            return;
        }
        if let Some(target) = navigation.segments.next(&intervals, chosen, position, duration) {
            self.jump(target);
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nuvio_player::skip_intro::AutoSkipSegmentType::{Intro, Outro};

    fn part(kind: &str, start_time: f64, end_time: f64) -> SkipInterval {
        SkipInterval {
            kind: kind.into(),
            start_time,
            end_time,
            provider: "test".into(),
        }
    }
    const LONG: i64 = 1_800_000;

    #[test]
    fn a_chosen_part_is_skipped_once() {
        let parts = [part("intro", 60., 90.), part("outro", 1_700., 1_760.)];
        let mut segments = Segments::default();
        assert_eq!(segments.next(&parts, &[Intro], 59_000, LONG), None);
        assert_eq!(segments.next(&parts, &[Intro], 60_500, LONG), Some(90_000));
        // Going back to it is wanting to see it.
        assert_eq!(segments.next(&parts, &[Intro], 61_000, LONG), None);
        assert_eq!(segments.next(&parts, &[Intro], 1_701_000, LONG), None);
        assert_eq!(
            segments.next(&parts, &[Intro, Outro], 1_701_000, LONG),
            Some(1_760_000)
        );
    }

    #[test]
    fn the_button_runs_out_while_the_controls_are_hidden() {
        let (prompt, start) = (Prompt::default(), Instant::now());
        let at = |seconds: u64| start + Duration::from_secs(seconds);
        assert_eq!(prompt.shown("a", false, at(0)), Some(Some(0.)));
        assert_eq!(prompt.shown("a", false, at(5)), Some(Some(0.5)));
        // The controls start it over.
        assert_eq!(prompt.shown("a", true, at(6)), Some(None));
        assert_eq!(prompt.shown("a", false, at(8)), Some(Some(0.)));
        assert_eq!(prompt.shown("a", false, at(18)), None);
        assert_eq!(prompt.shown("a", true, at(19)), Some(None));
        assert_eq!(prompt.shown("a", false, at(20)), None);
        assert_eq!(prompt.shown("b", false, at(21)), Some(Some(0.)), "another part");
    }

    #[test]
    fn what_is_behind_the_start_or_was_seeked_into_stays() {
        let parts = [part("recap", 0., 30.), part("intro", 60., 90.)];
        let all = [Intro, nuvio_player::skip_intro::AutoSkipSegmentType::Recap];
        let mut resumed = Segments {
            start: Some((0, 0.1)),
            ..Default::default()
        };
        assert_eq!(resumed.next(&parts, &all, 180_000, LONG), None);
        assert_eq!(resumed.next(&parts, &all, 10_000, LONG), None);

        let mut seeked = Segments::default();
        seeked.moved(40_000, LONG, Command::SeekBy(10_000));
        seeked.moved(41_000, LONG, Command::SeekBy(10_000));
        assert_eq!(seeked.seek, Some((50_000, 60_000)), "from where the first goes");
        assert_eq!(seeked.next(&parts, &all, 60_100, LONG), None);
        assert_eq!(seeked.next(&parts, &all, 1_000, LONG), Some(30_000));
    }
}
