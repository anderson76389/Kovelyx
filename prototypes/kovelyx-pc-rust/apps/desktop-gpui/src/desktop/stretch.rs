//! Pulling a page past its top stretches the banner there (`HeroStretchOverscroll`).
use super::frame_clock;
use gpui::{
    Canvas, DispatchPhase, Hitbox, HitboxBehavior, ScrollDelta, ScrollEvent, ScrollHandle, canvas, point,
    prelude::*, px,
};
use std::{
    cell::RefCell,
    rc::Rc,
    time::{Duration, Instant},
};

const MOST: f32 = 200.;
const RESISTANCE: f32 = 0.55;
/// A turn of the wheel at the top pulls this far.
const NOTCH: f32 = 48.;
/// The banner goes back once the wheel rests this long.
const IDLE: Duration = Duration::from_millis(140);
/// Spring stiffness after a pull, and after a rolling page hits its top.
const RELEASED: f32 = 320.;
const BOUNCED: f32 = 110.;
/// What a released drag, and one frame of a rolling page, hand on to the spring.
const ABSORBED: f32 = 0.35;
const FRAMES: f32 = 60.;

#[derive(Clone, Copy)]
struct Spring {
    from: f32,
    velocity: f32,
    stiffness: f32,
    since: Instant,
}
impl Spring {
    /// A critically damped spring towards zero, and whether it still moves.
    fn at(self, now: Instant) -> (f32, bool) {
        let t = now.saturating_duration_since(self.since).as_secs_f32();
        let pull = self.stiffness.sqrt();
        let (b, decay) = (self.velocity + pull * self.from, (-pull * t).exp());
        let value = (self.from + b * t) * decay;
        let velocity = (self.velocity - pull * b * t) * decay;
        let rests = t > 0. && value.abs() <= 0.01 && velocity.abs() <= 0.1 || t > 10.;
        if rests { (0., false) } else { (value, true) }
    }
}

#[derive(Default)]
struct State {
    value: f32,
    spring: Option<Spring>,
    /// The last pull by the wheel, which has no end of its own.
    wheel: Option<Instant>,
}
impl State {
    fn settle(&mut self, velocity: f32, stiffness: f32, since: Instant) {
        self.wheel = None;
        self.spring = Some(Spring {
            from: self.value,
            velocity,
            stiffness,
            since,
        });
    }
    /// The stretch now, and whether it changes without another event.
    fn at(&mut self, now: Instant) -> (f32, bool) {
        if let Some(wheel) = self.wheel
            && now.saturating_duration_since(wheel) >= IDLE
        {
            self.settle(0., RELEASED, wheel + IDLE);
        }
        if let Some(spring) = self.spring {
            let (value, moving) = spring.at(now);
            self.value = value.clamp(0., MOST);
            if !moving {
                self.spring = None;
            }
        }
        (self.value, self.spring.is_some() || self.wheel.is_some())
    }
    fn pull(&mut self, by: f32, now: Instant) {
        self.at(now);
        self.spring = None;
        self.value = (self.value + by * RESISTANCE * (1. - self.value / MOST)).clamp(0., MOST);
    }
    /// Gives back up to `by`, and returns how much of it was used.
    fn slacken(&mut self, by: f32, now: Instant) -> f32 {
        let used = self.at(now).0.min(by);
        if used > 0. {
            self.spring = None;
            self.value -= used;
        }
        used
    }
}

/// The stretch of one page. Clones share it.
#[derive(Clone, Default)]
pub(super) struct Stretch(Rc<RefCell<State>>);
impl Stretch {
    pub(super) fn now(&self) -> (f32, bool) {
        self.0.borrow_mut().at(frame_clock::now())
    }
    /// A held pointer pulls the page `by` past its top.
    pub(super) fn pull(&self, by: f32) {
        let mut state = self.0.borrow_mut();
        state.wheel = None;
        state.pull(by, frame_clock::now());
    }
    pub(super) fn slacken(&self, by: f32) -> f32 {
        self.0.borrow_mut().slacken(by, frame_clock::now())
    }
    /// The pointer lets go. Returns whether there was a stretch to let go of.
    pub(super) fn release(&self, velocity: f32) -> bool {
        let now = frame_clock::now();
        let mut state = self.0.borrow_mut();
        let held = state.at(now).0 > 0.5;
        if held {
            state.settle(velocity * ABSORBED, RELEASED, now);
        }
        held
    }
    /// A rolling page would have gone `by` past its top in this frame.
    pub(super) fn hit(&self, by: f32) {
        let now = frame_clock::now();
        let mut state = self.0.borrow_mut();
        state.at(now);
        state.settle(by * FRAMES, BOUNCED, now);
    }

    /// Reads the wheel over the area of its parent before the page scrolls. It belongs under the
    /// scroll container, in a `relative` parent of the same size.
    pub(super) fn area(&self, page: &ScrollHandle) -> Canvas<Hitbox> {
        let (stretch, page) = (self.0.clone(), page.clone());
        canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |_, hitbox, window, _| {
                let view = window.current_view();
                window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
                    let keys = event.modifiers;
                    if phase != DispatchPhase::Capture
                        || keys.control
                        || keys.alt
                        || keys.shift
                        || keys.platform
                        || !hitbox.should_handle_scroll(window)
                    {
                        return;
                    }
                    // The notches of a wheel come back as the steps they are done in (`wheel.rs`).
                    let ScrollDelta::Pixels(delta) = event.delta else {
                        return;
                    };
                    let (by, aside) = (f32::from(delta.y), f32::from(delta.x));
                    if by == 0. || aside.abs() > by.abs() {
                        return;
                    }
                    let now = frame_clock::now();
                    let mut state = stretch.borrow_mut();
                    let at = f32::from(page.offset().y);
                    if by > 0. {
                        if at >= 0. {
                            let notch = super::wheel::notch(page.bounds().size.height.into()).max(1.);
                            state.pull(by / notch * NOTCH, now);
                            cx.stop_propagation();
                        } else if at + by > 0. {
                            // The rest of this turn, after the page has reached its top.
                            state.pull(at + by, now);
                        } else {
                            return;
                        }
                        state.wheel = Some(now);
                    } else {
                        let used = state.slacken(-by, now);
                        if used <= 0. {
                            return;
                        }
                        state.wheel = Some(now);
                        let most = f32::from(page.max_offset().y).max(0.);
                        page.set_offset(point(page.offset().x, px((at + by + used).clamp(-most, 0.))));
                        cx.stop_propagation();
                    }
                    cx.notify(view);
                });
            },
        )
        .absolute()
        .inset_0()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_pull_gets_harder_and_never_passes_the_limit() {
        let (mut state, now) = (State::default(), Instant::now());
        state.pull(NOTCH, now);
        let first = state.value;
        assert!((first - 26.4).abs() < 0.01);
        state.pull(NOTCH, now);
        assert!(state.value - first < first);
        for _ in 0..200 {
            state.pull(NOTCH, now);
        }
        assert!(state.value <= MOST && state.value > MOST * 0.95);
    }
    #[test]
    fn the_wheel_lets_go_by_itself_and_the_banner_comes_back() {
        let (mut state, now) = (State::default(), Instant::now());
        state.pull(100., now);
        state.wheel = Some(now);
        let pulled = state.value;
        assert_eq!(state.at(now + IDLE / 2), (pulled, true));
        let (half, moving) = state.at(now + IDLE + Duration::from_millis(80));
        assert!(moving && half < pulled && half > 0.);
        assert_eq!(state.at(now + Duration::from_secs(3)), (0., false));
    }
    #[test]
    fn going_down_first_gives_the_stretch_back() {
        let (mut state, now) = (State::default(), Instant::now());
        state.pull(100., now);
        assert!((state.slacken(30., now) - 30.).abs() < 1e-3);
        let left = state.value;
        assert!((state.slacken(90., now) - left).abs() < 1e-3);
        assert_eq!(state.slacken(90., now), 0.);
    }
    #[test]
    fn a_rolling_page_bounces_off_its_top() {
        let (mut state, now) = (State::default(), Instant::now());
        state.settle(20. * FRAMES, BOUNCED, now);
        assert!(state.at(now + Duration::from_millis(90)).0 > 20.);
        assert_eq!(state.at(now + Duration::from_secs(4)), (0., false));
    }
}
