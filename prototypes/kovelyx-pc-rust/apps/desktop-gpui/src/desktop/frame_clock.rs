//! One time for all that moves in a frame, and as even as the screen is. What moves is drawn a few
//! milliseconds after the screen asked for the frame, now sooner and now later: by the clock on the wall
//! a list goes 19, 20, 15 and 16 pixels when it should go 19, 18, 17 and 16.
use std::{
    cell::Cell,
    time::{Duration, Instant},
};

/// Calls closer than this are for the same frame.
const SAME: Duration = Duration::from_millis(3);
/// After this long nothing was moving, and the next frame begins anew.
const REST: Duration = Duration::from_millis(100);

#[derive(Clone, Copy)]
struct Clock {
    /// When the frame began, and the time it goes by.
    began: Option<Instant>,
    steady: Option<Instant>,
    /// Seconds from one frame to the next.
    pace: f32,
}
impl Clock {
    const NEW: Self = Self {
        began: None,
        steady: None,
        pace: 1. / 60.,
    };

    fn begin(&mut self, now: Instant) {
        let (Some(began), Some(steady)) = (self.began, self.steady) else {
            (self.began, self.steady) = (Some(now), Some(now));
            return;
        };
        let gap = now.saturating_duration_since(began);
        if gap < SAME {
            return;
        }
        self.began = Some(now);
        if gap > REST {
            self.steady = Some(now.max(steady));
            return;
        }
        // Frames that did not make it leave a gap of two or three.
        let frames = (gap.as_secs_f32() / self.pace).round().max(1.);
        let expected = steady + Duration::from_secs_f32(self.pace * frames);
        let late = if now >= expected {
            (now - expected).as_secs_f32()
        } else {
            -(expected - now).as_secs_f32()
        };
        let near = late.abs() < self.pace * 0.5;
        self.pace += (gap.as_secs_f32() / frames - self.pace) * if near { 0.05 } else { 0.3 };
        self.steady = Some(if near {
            // Back to the clock on the wall little by little.
            let back = Duration::from_secs_f32(late.abs() * 0.1);
            if late > 0. {
                expected + back
            } else {
                expected - back
            }
        } else {
            now.max(steady)
        });
    }

    fn at(&self, now: Instant) -> Instant {
        match (self.began, self.steady) {
            (Some(began), Some(steady)) if now.saturating_duration_since(began) < REST => steady,
            _ => now,
        }
    }
}

thread_local! {
    static CLOCK: Cell<Clock> = const { Cell::new(Clock::NEW) };
}

/// A frame of the window begins, or something is moved before it is drawn.
pub(crate) fn begin() {
    let mut clock = CLOCK.get();
    clock.begin(Instant::now());
    CLOCK.set(clock);
}

/// The time of the frame, or just the time when nothing has been drawn for a while.
pub(crate) fn now() -> Instant {
    steady(Instant::now())
}

/// The time of the frame for `now`. Tests have clocks of their own.
pub(crate) fn steady(now: Instant) -> Instant {
    if cfg!(test) { now } else { CLOCK.get().at(now) }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_micros(1_000);

    fn steps(pace: f32, wobble: &[f32]) -> Vec<f32> {
        let start = Instant::now();
        let mut clock = Clock::NEW;
        let mut last = None;
        let mut steps = Vec::new();
        for n in 0..200 {
            let at = pace * n as f32 + wobble[n % wobble.len()];
            clock.begin(start + MS.mul_f32(at));
            let steady = clock.steady.unwrap();
            if let Some(last) = last.replace(steady) {
                steps.push((steady - last).as_secs_f32() * 1_000.);
            }
        }
        steps.split_off(60)
    }

    #[test]
    fn frames_that_come_early_and_late_are_an_even_time_apart() {
        let wobble = [2., 4.5, 1.5, 3., 5., 2.5, 1.];
        for pace in [16.667, 6.944, 8.333, 33.333] {
            let steps = steps(pace, &wobble.map(|w| w * pace / 16.667));
            let far = steps.iter().map(|step| (step - pace).abs()).fold(0., f32::max);
            assert!(far < pace * 0.06, "{pace}: {far}");
        }
    }

    #[test]
    fn a_lost_frame_counts_and_a_pause_begins_anew() {
        let start = Instant::now();
        let mut clock = Clock::NEW;
        for n in [0., 1., 2., 3., 5., 6.] {
            clock.begin(start + MS.mul_f32(16.667 * n));
        }
        let steady = clock.steady.unwrap() - start;
        assert!((steady.as_secs_f32() - 0.1).abs() < 0.001);
        // Twice in one frame, and long after it.
        clock.begin(start + MS.mul_f32(101.5));
        assert_eq!(clock.steady.unwrap() - start, steady);
        let later = start + MS * 900;
        assert_eq!(clock.at(later), later);
        clock.begin(later);
        assert_eq!(clock.steady, Some(later));
    }
}
