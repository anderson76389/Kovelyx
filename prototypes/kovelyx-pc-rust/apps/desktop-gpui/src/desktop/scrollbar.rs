//! `NuvioDesktopVerticalScrollbar` (`DesktopScrollbar.desktop.kt`): a 6 dp rounded thumb, at least
//! 48 dp tall and without a track, over the right edge of a scroll container. Dragging the thumb
//! scrolls; pressing above or below it pages towards the press, and again while held. It is hidden
//! when everything fits.
//!
//! Place it after the scroll container, inside a `relative` parent of the same height, so that it
//! reads the layout of the frame being drawn.
use gpui::{
    App, Bounds, ElementId, Hitbox, HitboxBehavior, IntoElement, ListOffset, ListState, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, RenderOnce, Rgba, ScrollHandle, Styled, Task,
    UniformListScrollHandle, Window, canvas, fill, point, px, size,
};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
    time::{Duration, Instant},
};

const THICKNESS: f32 = 6.;
const MINIMAL_HEIGHT: f32 = 48.;
/// `hoverDurationMillis`.
const HIGHLIGHT: Duration = Duration::from_millis(180);
/// `TrackPressScroller`: the wait before a held press pages again, then between pages.
const FIRST_REPEAT: Duration = Duration::from_millis(300);
const NEXT_REPEAT: Duration = Duration::from_millis(100);
/// At a fractional display scale content that fits exactly can measure a fraction of a pixel more.
const SLACK: f32 = 1.;

/// What the bar scrolls.
#[derive(Clone)]
pub(super) enum Target {
    /// All of it is drawn, or else only the rows on screen.
    Area(ScrollHandle, Drawn),
    /// A list that measures its rows as they appear. The others count as tall as the usual row on
    /// screen, or the thumb would only stand for the rows already drawn.
    Rows {
        list: ListState,
        /// The width the estimate was last given for: a list forgets it when its width changes.
        estimated: Rc<Cell<f32>>,
    },
}
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Drawn {
    Whole,
    OnScreen,
}
impl From<&ScrollHandle> for Target {
    fn from(handle: &ScrollHandle) -> Self {
        Self::Area(handle.clone(), Drawn::Whole)
    }
}
impl From<&UniformListScrollHandle> for Target {
    fn from(handle: &UniformListScrollHandle) -> Self {
        Self::Area(handle.0.borrow().base_handle.clone(), Drawn::OnScreen)
    }
}
impl Target {
    pub(super) fn is_lazy(&self) -> bool {
        !matches!(self, Self::Area(_, Drawn::Whole))
    }
    /// Where it is in the window.
    pub(super) fn view(&self) -> Bounds<Pixels> {
        match self {
            Self::Area(handle, _) => handle.bounds(),
            Self::Rows { list, .. } => list.viewport_bounds(),
        }
    }
    pub(super) fn scrolled(&self) -> f32 {
        self.extent().scrolled
    }
    pub(super) fn most(&self) -> f32 {
        self.extent().max.max(0.)
    }
    /// Scrolls on by this much, or back.
    pub(super) fn scroll_on(&self, by: f32) {
        match self {
            Self::Rows { list, .. } => list.scroll_by(gpui::px(by)),
            Self::Area(..) => self.scroll_to(self.scrolled() + by),
        }
    }
    /// Called once the list was laid out in this frame.
    fn estimate(&self) {
        let Self::Rows { list, estimated } = self else {
            return;
        };
        let width = f32::from(list.viewport_bounds().size.width);
        if width <= 0. || estimated.get() == width {
            return;
        }
        let mut drawn: Vec<f32> = (list.logical_scroll_top().item_ix..list.item_count())
            .map_while(|row| list.bounds_for_item(row))
            .map(|row| f32::from(row.size.height))
            .collect();
        drawn.sort_by(f32::total_cmp);
        if let Some(usual) = drawn.get(drawn.len() / 2) {
            estimated.set(width);
            let _ = list.clone().with_uniform_item_height(px(*usual));
        }
    }
    fn extent(&self) -> Extent {
        let (offset, max, viewport) = match self {
            Self::Area(handle, _) => (handle.offset(), handle.max_offset(), handle.bounds()),
            Self::Rows { list, .. } => (
                list.scroll_px_offset_for_scrollbar(),
                list.max_offset_for_scrollbar(),
                list.viewport_bounds(),
            ),
        };
        Extent {
            scrolled: -f32::from(offset.y),
            max: f32::from(max.y),
            viewport: f32::from(viewport.size.height),
        }
    }
    pub(super) fn scroll_to(&self, scrolled: f32) {
        let max = self.extent().max.max(0.);
        let y = px(-scrolled.clamp(0., max));
        match self {
            Self::Area(handle, _) => handle.set_offset(point(handle.offset().x, y)),
            // The end is the last row, however far off the estimate was.
            Self::Rows { list, .. } if scrolled >= max - 1. => list.scroll_to(ListOffset {
                item_ix: list.item_count(),
                offset_in_item: px(0.),
            }),
            Self::Rows { list, .. } => list.set_offset_from_scrollbar(point(px(0.), y)),
        }
    }
    /// A list measures rows as they appear; its length must not change under the pointer.
    fn hold(&self, held: bool) {
        if let Self::Rows { list, .. } = self {
            if held {
                list.scrollbar_drag_started();
            } else {
                list.scrollbar_drag_ended();
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Extent {
    scrolled: f32,
    max: f32,
    viewport: f32,
}

/// The thumb inside a track, in pixels from the track's top.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Thumb {
    top: f32,
    height: f32,
}
impl Thumb {
    fn new(extent: Extent, track: f32) -> Option<Self> {
        if extent.max <= SLACK || extent.viewport <= 0. {
            return None;
        }
        let height = (track * extent.viewport / (extent.viewport + extent.max)).max(MINIMAL_HEIGHT);
        (height < track).then(|| Self {
            top: (extent.scrolled / extent.max).clamp(0., 1.) * (track - height),
            height,
        })
    }
    /// Where a press beside the thumb goes: one viewport towards it.
    fn page(self, press: f32, extent: Extent) -> Option<f32> {
        if press < self.top {
            Some(extent.scrolled - extent.viewport)
        } else if press > self.top + self.height {
            Some(extent.scrolled + extent.viewport)
        } else {
            None
        }
    }
    fn drag(self, from: f32, moved: f32, extent: Extent, track: f32) -> f32 {
        from + moved / (track - self.height) * extent.max
    }
}

/// The thumb's two colors: at rest, and under the pointer or dragged.
#[derive(Clone, Copy)]
pub(super) struct Tone {
    rest: Rgba,
    lit: Rgba,
}
impl Tone {
    /// `onSurfaceVariant` at 34 %, `primary` at 78 %.
    pub(super) fn themed(a: &super::Desktop) -> Self {
        let accent = gpui::rgb(super::shell::colors(a).secondary.to_rgb_u32());
        Self {
            rest: gpui::rgba(0x969ca357),
            lit: Rgba { a: 0.78, ..accent },
        }
    }
    /// Black or white, whichever has more contrast with a known backdrop.
    pub(super) fn over(backdrop: u32) -> Self {
        let linear = |shift: u32| {
            let channel = f64::from(backdrop >> shift & 0xff) / 255.;
            if channel <= 0.04045 {
                channel / 12.92
            } else {
                ((channel + 0.055) / 1.055).powf(2.4)
            }
        };
        let luminance = 0.2126 * linear(16) + 0.7152 * linear(8) + 0.0722 * linear(0);
        let thumb = gpui::rgb(if luminance > 0.179 { 0 } else { 0xffffff });
        Self {
            rest: Rgba { a: 0.72, ..thumb },
            lit: Rgba { a: 0.94, ..thumb },
        }
    }
    fn at(self, share: f32) -> Rgba {
        let mix = |from: f32, to: f32| from + (to - from) * share;
        Rgba {
            r: mix(self.rest.r, self.lit.r),
            g: mix(self.rest.g, self.lit.g),
            b: mix(self.rest.b, self.lit.b),
            a: mix(self.rest.a, self.lit.a),
        }
    }
}

/// Scroll positions of the panes that keep none of their own, until the next navigation.
#[derive(Default)]
pub(super) struct Panes(RefCell<HashMap<String, ScrollHandle>>);
impl Panes {
    pub(super) fn handle(&self, pane: &str) -> ScrollHandle {
        self.0.borrow_mut().entry(pane.to_owned()).or_default().clone()
    }
    pub(super) fn all(&self) -> Vec<ScrollHandle> {
        self.0.borrow().values().cloned().collect()
    }
    pub(super) fn clear(&self) {
        self.0.borrow_mut().clear();
    }
}

#[derive(Default)]
struct Bar {
    hovered: bool,
    /// Where the pointer and the content were when the drag began.
    drag: Option<(f32, f32)>,
    lit: bool,
    /// The highlight the last change started from, and when.
    fade: Option<(f32, Instant)>,
    paging: Option<Task<()>>,
}
impl Bar {
    fn share(&self, now: Instant) -> (f32, bool) {
        let goal = if self.lit { 1. } else { 0. };
        let Some((from, since)) = self.fade else {
            return (goal, false);
        };
        let progress = now.saturating_duration_since(since).as_secs_f32() / HIGHLIGHT.as_secs_f32();
        if progress >= 1. {
            return (goal, false);
        }
        (from + (goal - from) * gpui::ease_in_out(progress), true)
    }
    fn light(&mut self, still: bool, now: Instant) {
        let lit = self.hovered || self.drag.is_some();
        if lit != self.lit {
            let from = self.share(now).0;
            self.lit = lit;
            self.fade = (!still).then_some((from, now));
        }
    }
}

#[derive(IntoElement)]
pub(super) struct Scrollbar {
    id: ElementId,
    target: Target,
    tone: Tone,
    top: f32,
}

pub(super) fn vertical(id: impl Into<ElementId>, target: impl Into<Target>, tone: Tone) -> Scrollbar {
    Scrollbar {
        id: id.into(),
        target: target.into(),
        tone,
        top: 8.,
    }
}

impl Scrollbar {
    /// `topOffset`, for a container that scrolls under a heading.
    pub(super) fn top(mut self, top: f32) -> Self {
        self.top = top;
        self
    }
}

impl RenderOnce for Scrollbar {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let bar = window.use_keyed_state(self.id, cx, |_, _| Bar::default());
        let (target, tone) = (self.target, self.tone);
        let measured = target.clone();
        canvas(
            move |track: Bounds<Pixels>, window, _| {
                measured.estimate();
                let thumb = Thumb::new(measured.extent(), track.size.height.into())?;
                let hitbox = window.insert_hitbox(track, HitboxBehavior::BlockMouseExceptScroll);
                Some((thumb, hitbox))
            },
            move |track, shown: Option<(Thumb, Hitbox)>, window, cx| {
                super::spatial::note_page(&target, cx);
                let Some((thumb, hitbox)) = shown else {
                    bar.update(cx, |bar, _| {
                        if bar.drag.take().is_some() {
                            target.hold(false);
                        }
                        bar.paging = None;
                    });
                    return;
                };
                let (share, moving) = bar.read(cx).share(Instant::now());
                if moving {
                    window.request_animation_frame();
                }
                let place = Bounds {
                    origin: point(track.left(), track.top() + px(thumb.top)),
                    size: size(px(THICKNESS), px(thumb.height)),
                };
                window.paint_quad(fill(place, tone.at(share)).corner_radii(px(THICKNESS / 2.)));
                let view = window.current_view();
                let (top, length) = (f32::from(track.top()), f32::from(track.size.height));

                let (state, scrolled, pressed) = (bar.clone(), target.clone(), hitbox.clone());
                window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                    if !phase.bubble() || event.button != MouseButton::Left || !pressed.is_hovered(window) {
                        return;
                    }
                    // Neither a card below nor the keyboard focus reacts to the bar.
                    window.prevent_default();
                    cx.stop_propagation();
                    let press = f32::from(event.position.y) - top;
                    let extent = scrolled.extent();
                    let Some(thumb) = Thumb::new(extent, length) else {
                        return;
                    };
                    let still = cx.reduce_motion();
                    let paged = page_towards(&scrolled, press, length);
                    let repeat = paged.then(|| {
                        let scrolled = scrolled.clone();
                        window.spawn(cx, async move |cx| {
                            let mut wait = FIRST_REPEAT;
                            loop {
                                cx.background_executor().timer(wait).await;
                                wait = NEXT_REPEAT;
                                let paged = cx.update(|_, cx| {
                                    let paged = page_towards(&scrolled, press, length);
                                    cx.notify(view);
                                    paged
                                });
                                if !paged.unwrap_or(false) {
                                    return;
                                }
                            }
                        })
                    });
                    state.update(cx, |bar, _| {
                        bar.paging = repeat;
                        if thumb.page(press, extent).is_none() {
                            bar.drag = Some((press, extent.scrolled));
                            scrolled.hold(true);
                            bar.light(still, Instant::now());
                        }
                    });
                    cx.notify(view);
                });

                let (state, scrolled) = (bar.clone(), target.clone());
                // The whole track lights the thumb.
                let over = hitbox.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if !phase.bubble() {
                        return;
                    }
                    let still = cx.reduce_motion();
                    let drag = state.read(cx).drag;
                    let held = event.pressed_button == Some(MouseButton::Left);
                    if let Some((from, start)) = drag.filter(|_| held) {
                        let extent = scrolled.extent();
                        if let Some(thumb) = Thumb::new(extent, length) {
                            let moved = f32::from(event.position.y) - top - from;
                            scrolled.scroll_to(thumb.drag(start, moved, extent, length));
                        }
                        cx.stop_propagation();
                        cx.notify(view);
                        return;
                    }
                    let hovered = over.is_hovered(window);
                    let changed = state.update(cx, |bar, _| {
                        if bar.drag.take().is_some() {
                            scrolled.hold(false);
                        }
                        bar.hovered = hovered;
                        let before = bar.lit;
                        bar.light(still, Instant::now());
                        before != bar.lit
                    });
                    if changed {
                        cx.notify(view);
                    }
                });

                let (state, scrolled) = (bar, target);
                window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                    if !phase.capture() || event.button != MouseButton::Left {
                        return;
                    }
                    let still = cx.reduce_motion();
                    let released = state.update(cx, |bar, _| {
                        bar.paging = None;
                        let released = bar.drag.take().is_some();
                        if released {
                            scrolled.hold(false);
                            bar.light(still, Instant::now());
                        }
                        released
                    });
                    if released {
                        cx.stop_propagation();
                        cx.notify(view);
                    }
                });
            },
        )
        .absolute()
        .top(px(self.top))
        .bottom(px(8.))
        .right(px(4.))
        .w(px(THICKNESS))
    }
}

/// Moves one viewport towards the press; false once the thumb is under it.
fn page_towards(target: &Target, press: f32, track: f32) -> bool {
    let extent = target.extent();
    let Some(goal) = Thumb::new(extent, track).and_then(|thumb| thumb.page(press, extent)) else {
        return false;
    };
    target.scroll_to(goal);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: Extent = Extent {
        scrolled: 0.,
        max: 1500.,
        viewport: 500.,
    };

    #[test]
    fn the_thumb_shows_the_visible_share_and_hides_when_everything_fits() {
        assert_eq!(
            Thumb::new(PAGE, 484.),
            Some(Thumb {
                top: 0.,
                height: 121.
            })
        );
        let end = Extent {
            scrolled: 1500.,
            ..PAGE
        };
        assert_eq!(Thumb::new(end, 484.).unwrap().top, 484. - 121.);
        // A long page keeps a thumb that can be grabbed.
        let long = Extent {
            max: 100_000.,
            ..PAGE
        };
        assert_eq!(Thumb::new(long, 484.).unwrap().height, MINIMAL_HEIGHT);
        for max in [0., 0.8, 1.] {
            assert_eq!(Thumb::new(Extent { max, ..PAGE }, 484.), None);
        }
        assert_eq!(Thumb::new(PAGE, 40.), None);
    }

    #[test]
    fn a_drag_covers_the_page_and_a_press_pages_until_the_thumb_is_there() {
        let thumb = Thumb::new(PAGE, 484.).unwrap();
        assert_eq!(thumb.drag(0., 484. - 121., PAGE, 484.), 1500.);
        assert_eq!(thumb.page(60., PAGE), None);
        assert_eq!(thumb.page(300., PAGE), Some(500.));
        let middle = Extent {
            scrolled: 750.,
            ..PAGE
        };
        assert_eq!(Thumb::new(middle, 484.).unwrap().page(10., middle), Some(250.));
    }

    #[test]
    fn the_thumb_contrasts_with_a_known_backdrop() {
        assert_eq!(Tone::over(0xffffff).rest.r, 0.);
        assert_eq!(Tone::over(0x101820).rest.r, 1.);
        assert_eq!(Tone::over(0x101820).at(1.).a, 0.94);
    }
}
