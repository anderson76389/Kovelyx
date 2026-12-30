//! Time curves shared by the release's transitions, and values that glide between two states.
use gpui::{App, Canvas, canvas, prelude::*};
use std::{
    cell::Cell,
    time::{Duration, Instant},
};

/// `CubicBezierEasing`: the curve's height at `x`, both from 0 to 1.
pub(crate) fn bezier(x1: f32, y1: f32, x2: f32, y2: f32, x: f32) -> f32 {
    if x <= 0. || x >= 1. {
        return x.clamp(0., 1.);
    }
    let sample = |a: f32, b: f32, t: f32| {
        let s = 1. - t;
        3. * a * t * s * s + 3. * b * t * t * s + t * t * t
    };
    let (mut low, mut high) = (0., 1.);
    for _ in 0..20 {
        let t = (low + high) / 2.;
        if sample(x1, x2, t) < x {
            low = t;
        } else {
            high = t;
        }
    }
    sample(y1, y2, (low + high) / 2.)
}

/// `FastOutSlowInEasing`, the default of Compose's `tween`.
pub(super) fn standard(x: f32) -> f32 {
    bezier(0.4, 0., 0.2, 1., x)
}

/// CSS `ease`.
pub(crate) fn ease(x: f32) -> f32 {
    bezier(0.25, 0.1, 0.25, 1., x)
}

/// CSS `ease-out`.
pub(super) fn ease_out(x: f32) -> f32 {
    bezier(0., 0., 0.58, 1., x)
}

/// `animateFloatAsState` with a `tween`: a change of goal starts from the value on screen.
#[derive(Clone, Copy)]
pub(crate) struct Glide {
    from: f32,
    to: f32,
    since: Option<Instant>,
}
impl Glide {
    pub(crate) fn goal(self) -> f32 {
        self.to
    }
    fn sample(self, now: Instant, length: Duration, curve: fn(f32) -> f32) -> (f32, bool) {
        let Some(since) = self.since else {
            return (self.to, false);
        };
        let t = now.saturating_duration_since(since).as_secs_f32() / length.as_secs_f32();
        if t >= 1. {
            return (self.to, false);
        }
        (self.from + (self.to - self.from) * curve(t), true)
    }
}

/// Moves the value kept in `slot` towards `goal`, and returns it with whether it is still moving.
/// The first goal applies at once, as does every one with reduced motion.
pub(crate) fn glide(
    slot: &Cell<Option<Glide>>,
    goal: f32,
    length: Duration,
    curve: fn(f32) -> f32,
    cx: &App,
) -> (f32, bool) {
    let now = super::frame_clock::steady(cx.background_executor().now());
    let next = match slot.get() {
        Some(old) if old.to == goal => old,
        Some(old) if !cx.reduce_motion() => Glide {
            from: old.sample(now, length, curve).0,
            to: goal,
            since: Some(now),
        },
        _ => Glide {
            from: goal,
            to: goal,
            since: None,
        },
    };
    slot.set(Some(next));
    next.sample(now, length, curve)
}

/// Draws nothing, and asks for the next frame while something moves.
pub(super) fn next_frame(moving: bool) -> Option<Canvas<()>> {
    moving.then(|| {
        canvas(|_, window, _| window.request_animation_frame(), |_, (), _, _| {})
            .absolute()
            .size_0()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn curves_start_and_end_where_they_should() {
        for curve in [standard, ease_out] {
            assert_eq!(curve(0.), 0.);
            assert_eq!(curve(1.), 1.);
            assert!((1..100).all(|i| curve(i as f32 / 100.) <= curve((i + 1) as f32 / 100.)));
        }
        assert!((bezier(0.25, 0.25, 0.75, 0.75, 0.3) - 0.3).abs() < 1e-3);
        assert!((standard(0.5) - 0.7756).abs() < 1e-3);
    }
    #[test]
    fn a_new_goal_starts_from_the_value_on_screen() {
        let start = Instant::now();
        let length = Duration::from_millis(200);
        let opening = Glide {
            from: 68.,
            to: 192.,
            since: Some(start),
        };
        let (half, moving) = opening.sample(start + length / 2, length, standard);
        assert!(moving && half > 130. && half < 192.);
        assert_eq!(opening.sample(start + length, length, standard), (192., false));
    }
}
