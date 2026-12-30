//! Which featured title shows (`homeHeroPagerGesture`, `HeroHorizontalPager`): one page each, which
//! follow a held pointer and turn by themselves.
use super::*;
use crate::desktop::fling::Tracker;
use gpui::{
    Canvas, CursorStyle, Hitbox, HitboxBehavior, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point,
    canvas,
};

/// Each title stays this long once it rests.
const TURN: Duration = Duration::from_secs(8);
/// How soon to look again when the page moves or the banner is out of sight.
const LATER: Duration = Duration::from_millis(250);
const BY_ITSELF: Duration = Duration::from_millis(520);
const BY_DOT: Duration = Duration::from_millis(460);
const RELEASED: Duration = Duration::from_millis(340);
const GONE_BACK: Duration = Duration::from_millis(280);
/// A press that moves less is a click.
const SLOP: f32 = 18.;
/// A released drag turns the page after this part of the width, or at this speed.
const SWIPE: f32 = 0.16;
const FLICK: f32 = 300.;

struct Swipe {
    start: Point<Pixels>,
    last: f32,
    /// The pager's position when the pointer started to move it, and how far it went since.
    from: f32,
    by: f32,
    width: f32,
    dragging: bool,
    speed: Tracker,
    began: Instant,
}

/// Pages go on without an end in both directions, and the titles repeat along them.
#[derive(Default)]
pub(in crate::desktop) struct Pager {
    from: f32,
    page: f32,
    since: Option<Instant>,
    length: Duration,
    rested: Option<Instant>,
    swipe: Option<Swipe>,
}

/// One title on screen: how far the pager is past its page, and how much of it shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Layer {
    pub(super) index: usize,
    pub(super) offset: f32,
    pub(super) alpha: f32,
}

pub(super) fn wrapped(page: f32, count: usize) -> usize {
    (page.round() as i64).rem_euclid(count.max(1) as i64) as usize
}

impl Pager {
    fn dragging(&self) -> bool {
        self.swipe.as_ref().is_some_and(|swipe| swipe.dragging)
    }
    /// The page shown now, and whether it moves by itself.
    pub(super) fn position(&self, now: Instant) -> (f32, bool) {
        if let Some(swipe) = self.swipe.as_ref().filter(|swipe| swipe.dragging) {
            let part = (-swipe.by / swipe.width.max(1.)).clamp(-1., 1.);
            return (swipe.from + part, false);
        }
        let Some(since) = self.since else {
            return (self.page, false);
        };
        let t = now.saturating_duration_since(since).as_secs_f32() / self.length.as_secs_f32();
        if t >= 1. {
            return (self.page, false);
        }
        let eased = 1. - (1. - t).powi(3);
        (self.from + (self.page - self.from) * eased, true)
    }
    pub(super) fn settled(&self, now: Instant) -> bool {
        !self.dragging() && !self.position(now).1
    }
    /// The title the banner is on, or on its way to.
    pub(super) fn index(&self, count: usize) -> usize {
        wrapped(self.page, count)
    }
    /// Shows a title at once.
    pub(super) fn place(&mut self, index: usize) {
        *self = Self {
            page: index as f32,
            rested: Some(Instant::now()),
            ..Default::default()
        };
    }
    fn turn(&mut self, page: f32, length: Duration, now: Instant) {
        self.from = self.position(now).0;
        self.swipe = None;
        self.page = page;
        self.length = length;
        self.since = Some(now);
        self.rested = Some(now + length);
    }
    /// Starts the wait for the next title again.
    fn stay(&mut self, now: Instant) {
        self.rested = Some(now);
    }
    fn waited(&self, now: Instant) -> Duration {
        self.rested
            .map_or(TURN, |rested| now.saturating_duration_since(rested))
    }
    fn press(&mut self, at: Point<Pixels>, width: f32) {
        let mut speed = Tracker::default();
        speed.add(0., 0.);
        self.swipe = Some(Swipe {
            start: at,
            last: at.x.into(),
            from: 0.,
            by: 0.,
            width,
            dragging: false,
            speed,
            began: Instant::now(),
        });
    }
    /// The pointer moved, `at` a place while it is held. Returns whether the banner follows it.
    fn drag(&mut self, at: Option<Point<Pixels>>, now: Instant) -> bool {
        let position = self.position(now).0;
        let Some(swipe) = self.swipe.as_mut() else {
            return false;
        };
        let Some(at) = at else {
            // It was released where this window did not see it.
            if self.dragging() {
                self.turn(self.page, GONE_BACK, now);
            }
            self.swipe = None;
            return false;
        };
        let x = f32::from(at.x);
        let along = x - f32::from(swipe.start.x);
        let across = f32::from(at.y - swipe.start.y).abs();
        let time = now.saturating_duration_since(swipe.began).as_secs_f32() * 1_000.;
        swipe.speed.add(time, along);
        let step = x - swipe.last;
        swipe.last = x;
        if !swipe.dragging {
            if across > SLOP && across > along.abs() {
                // The page takes it.
                self.swipe = None;
                return false;
            }
            if along.abs() <= SLOP || along.abs() <= across {
                return false;
            }
            swipe.dragging = true;
            swipe.from = position;
            self.page = position.round();
            self.since = None;
        }
        swipe.by += step;
        true
    }
    /// The pointer was released. Returns whether it had moved the banner.
    fn release(&mut self, at: Point<Pixels>, now: Instant) -> bool {
        let Some(swipe) = self.swipe.as_mut().filter(|swipe| swipe.dragging) else {
            self.swipe = None;
            return false;
        };
        let moved = f32::from(at.x - swipe.start.x);
        let time = now.saturating_duration_since(swipe.began).as_secs_f32() * 1_000.;
        swipe.speed.add(time, moved);
        let page = target(self.page, moved, swipe.speed.velocity(), swipe.width);
        let length = if page == self.page { GONE_BACK } else { RELEASED };
        self.turn(page, length, now);
        true
    }
    /// The titles on screen, and whether they move by themselves.
    pub(super) fn layers(&self, count: usize, now: Instant) -> (Vec<Layer>, bool) {
        let (at, moving) = self.position(now);
        if count == 0 {
            return (Vec::new(), false);
        }
        let first = at.floor();
        let layers = [first, first + 1.]
            .into_iter()
            .map(|page| Layer {
                index: wrapped(page, count),
                offset: at - page,
                alpha: 1. - (at - page).abs(),
            })
            .filter(|layer| layer.alpha > 0.001)
            .collect();
        (layers, moving)
    }
}

/// `resolveHeroTargetPage`.
fn target(page: f32, moved: f32, velocity: f32, width: f32) -> f32 {
    if moved == 0. || moved.abs() <= width * SWIPE && velocity.abs() <= FLICK {
        page
    } else if moved > 0. {
        page - 1.
    } else {
        page + 1.
    }
}

/// The page that shows the title `index`, the short way round.
fn nearest(page: f32, index: usize, count: usize) -> f32 {
    let count = count as f32;
    let mut away = index as f32 - page.rem_euclid(count);
    if away > count / 2. {
        away -= count;
    } else if away < -count / 2. {
        away += count;
    }
    page + away
}

impl Player {
    fn turn_banner(&mut self, page: f32, length: Duration, cx: &mut Context<Self>) {
        let home = &mut self.app().home;
        if home.slides.len() < 2 {
            return;
        }
        if cx.reduce_motion() {
            home.pager.place(wrapped(page, home.slides.len()));
        } else {
            home.pager.turn(page, length, Instant::now());
        }
        home.remember_hero();
        cx.notify();
    }

    #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
    pub(super) fn slide(&mut self, direction: isize, cx: &mut Context<Self>) {
        let page = self.app().home.pager.page + direction as f32;
        self.turn_banner(page, BY_ITSELF, cx);
    }

    pub(super) fn feature(&mut self, index: usize, cx: &mut Context<Self>) {
        let home = &self.app().home;
        let from = home.pager.page;
        let page = nearest(from, index, home.slides.len());
        if page != from {
            self.turn_banner(page, BY_DOT, cx);
        }
    }

    /// Moves the featured title on while Home is the page and nothing holds it.
    pub(in crate::desktop) fn schedule_home_rotation(&mut self, cx: &mut Context<Self>) {
        let token = preview_epoch();
        let home = &mut self.app().home;
        home.rotation = token;
        home.pager.stay(Instant::now());
        cx.spawn(async move |this, cx| {
            let mut wait = TURN;
            loop {
                cx.background_executor().timer(wait).await;
                let next = this.update(cx, |v, cx| {
                    let a = v.desktop.as_mut().filter(|a| {
                        a.home.rotation == token && matches!(a.page, Page::Section(Section::Home))
                    })?;
                    let (now, home) = (Instant::now(), &mut a.home);
                    let held = home.trailer_preview.busy() || !home.in_front.get();
                    if held || home.slides.len() < 2 {
                        home.pager.stay(now);
                        return Some(TURN);
                    }
                    let waited = home.pager.waited(now);
                    if waited < TURN {
                        return Some((TURN - waited).max(LATER));
                    }
                    let moves = home
                        .moved
                        .get()
                        .1
                        .is_some_and(|at| now.saturating_duration_since(at) < Duration::from_millis(150));
                    if moves || !home.pager.settled(now) || home.scrolled() >= home.tall.get() {
                        return Some(LATER);
                    }
                    let page = home.pager.page + 1.;
                    v.turn_banner(page, BY_ITSELF, cx);
                    Some(TURN + BY_ITSELF)
                });
                let Ok(Some(next)) = next else { break };
                wait = next;
            }
        })
        .detach();
    }
}

/// Lets a held pointer move the titles sideways, over the area of its `relative` parent.
pub(super) fn swipes(a: &Desktop, width: f32, cx: &Context<Player>) -> Canvas<Hitbox> {
    let dragging = a.home.pager.dragging();
    let (pressed, moved, released) = (cx.weak_entity(), cx.weak_entity(), cx.weak_entity());
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |_, hitbox, window, _| {
            if dragging {
                window.set_cursor_style(CursorStyle::ClosedHand, &hitbox);
            }
            window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                if phase.bubble() && event.button == MouseButton::Left && hitbox.is_hovered(window) {
                    let _ = pressed.update(cx, |v, _| v.app().home.pager.press(event.position, width));
                }
            });
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                if !phase.capture() {
                    return;
                }
                let at = (event.pressed_button == Some(MouseButton::Left)).then_some(event.position);
                let follows = moved.update(cx, |v, cx| {
                    let home = &mut v.app().home;
                    let held = home.pager.dragging();
                    let follows = home.pager.drag(at, Instant::now());
                    if held || follows {
                        cx.notify();
                    }
                    follows
                });
                if follows.unwrap_or(false) {
                    cx.stop_propagation();
                }
            });
            window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                if !phase.capture() || event.button != MouseButton::Left {
                    return;
                }
                let turned = released.update(cx, |v, cx| {
                    let turned = v.app().home.pager.release(event.position, Instant::now());
                    if turned {
                        v.app().home.remember_hero();
                        cx.notify();
                    }
                    turned
                });
                // The title under the pointer was not clicked.
                if turned.unwrap_or(false) {
                    cx.stop_propagation();
                }
            });
        },
    )
    .absolute()
    .inset_0()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(x: f32, y: f32) -> Point<Pixels> {
        gpui::point(px(x), px(y))
    }

    #[test]
    fn the_pages_go_round_and_fade_into_each_other() {
        let now = Instant::now();
        let mut pager = Pager::default();
        pager.place(7);
        let still = Layer {
            index: 7,
            offset: 0.,
            alpha: 1.,
        };
        assert_eq!(pager.layers(8, now).0, [still]);
        pager.turn(8., BY_ITSELF, now);
        assert_eq!(pager.index(8), 0);
        let (layers, moving) = pager.layers(8, now + BY_ITSELF / 4);
        assert!(moving && layers.len() == 2);
        assert_eq!((layers[0].index, layers[1].index), (7, 0));
        assert!((layers[0].alpha + layers[1].alpha - 1.).abs() < 1e-5);
        let (layers, moving) = pager.layers(8, now + BY_ITSELF);
        assert!(!moving && layers.len() == 1 && layers[0].index == 0);
        assert!(pager.waited(now + BY_ITSELF + TURN) >= TURN);
        assert_eq!(pager.waited(now + BY_ITSELF / 2), Duration::ZERO);
    }

    #[test]
    fn a_dot_takes_the_short_way() {
        assert_eq!(nearest(0., 7, 8), -1.);
        assert_eq!(nearest(-1., 0, 8), 0.);
        assert_eq!(nearest(9., 3, 8), 11.);
        assert_eq!(nearest(5., 5, 8), 5.);
    }

    #[test]
    fn a_long_drag_turns_the_page() {
        let now = Instant::now();
        let mut pager = Pager::default();
        pager.press(at(500., 200.), 1_000.);
        assert!(!pager.drag(Some(at(485., 200.)), now));
        assert!(pager.settled(now));
        assert!(pager.drag(Some(at(470., 205.)), now));
        assert!(!pager.settled(now));
        assert!(pager.drag(Some(at(300., 205.)), now + Duration::from_millis(400)));
        // The way before it counted as a drag is not made up for.
        assert!((pager.position(now).0 - 0.185).abs() < 1e-3);
        assert_eq!(pager.index(4), 0);
        assert!(pager.release(at(300., 205.), now + Duration::from_millis(900)));
        assert_eq!((pager.index(4), pager.length), (1, RELEASED));
    }

    #[test]
    fn a_short_drag_goes_back_and_the_page_keeps_its_own() {
        let now = Instant::now();
        let mut pager = Pager::default();
        pager.press(at(500., 200.), 1_000.);
        assert!(pager.drag(Some(at(550., 200.)), now + Duration::from_millis(200)));
        assert!(pager.release(at(550., 200.), now + Duration::from_millis(800)));
        assert_eq!((pager.index(4), pager.length), (0, GONE_BACK));
        pager.press(at(500., 200.), 1_000.);
        assert!(!pager.drag(Some(at(505., 230.)), now));
        assert!(!pager.drag(Some(at(700., 230.)), now));
        assert!(!pager.release(at(700., 230.), now));
        assert_eq!(target(0., -40., -900., 1_000.), 1.);
        assert_eq!(target(0., 40., 900., 1_000.), -1.);
        assert_eq!(target(0., 40., 100., 1_000.), 0.);
    }

    #[test]
    fn a_release_out_of_sight_goes_back() {
        let now = Instant::now();
        let mut pager = Pager::default();
        pager.press(at(500., 200.), 1_000.);
        assert!(pager.drag(Some(at(200., 200.)), now));
        assert!(!pager.drag(None, now));
        assert!(!pager.dragging() && !pager.settled(now));
        assert_eq!(pager.index(4), 0);
        assert!(pager.settled(now + GONE_BACK));
    }
}
