//! Lists that follow a held pointer and roll on when it lets go (`nuvioDesktopDragScroll`), and the
//! arrows that turn a row's pages.
use super::fling::{Estimator, Fling};
use super::scrollbar::Target;
use super::stretch::Stretch;
use super::{frame_clock, motion};
use gpui::{
    AnyElement, App, Axis, Canvas, Hitbox, HitboxBehavior, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, Point, ScrollEvent, ScrollHandle, Window, canvas, div, point, prelude::*, px, rgb,
    rgba, svg,
};
use std::{
    cell::RefCell,
    rc::Rc,
    time::{Duration, Instant},
};

/// `DRAG_TOUCH_SLOP_DP`: a press that moves less is a click.
const SLOP: f32 = 8.;
/// One press of an arrow, out of the row's width.
const PAGE: f32 = 0.9;
const PAGE_TURN: Duration = Duration::from_millis(420);

#[derive(Clone, Copy)]
enum Roll {
    Fling(Fling),
    /// To this distance, slowing down.
    Turn(f32),
}

#[derive(Clone, Copy)]
struct Rolling {
    from: f32,
    since: Instant,
    way: Roll,
}

#[derive(Clone, Copy)]
struct Hold {
    start: Point<Pixels>,
    offset: f32,
    dragging: bool,
}

#[derive(Default)]
struct State {
    hold: Option<Hold>,
    rolling: Option<Rolling>,
    speed: Estimator,
    last: f32,
    began: Option<Instant>,
    /// Where a list that measures its rows as they appear is, counted from its last press: it only
    /// knows how far it moves.
    counted: f32,
}
impl State {
    fn time(&self) -> f32 {
        self.began.map_or(0., |t| t.elapsed().as_secs_f32() * 1_000.)
    }
}

thread_local! {
    static DRAGS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}
/// Changes when a press turns into a drag. Such a press is not a long one, too.
pub(super) fn drags() -> u64 {
    DRAGS.get()
}

/// What is moved: a scroll container along an axis, or a list that only draws what is on screen.
#[derive(Clone)]
enum Moved {
    Whole(ScrollHandle, Axis),
    Rows(Target),
}
impl Moved {
    fn axis(&self) -> Axis {
        match self {
            Self::Whole(_, axis) => *axis,
            Self::Rows(_) => Axis::Vertical,
        }
    }
    fn view(&self) -> gpui::Bounds<Pixels> {
        match self {
            Self::Whole(handle, _) => handle.bounds(),
            Self::Rows(list) => list.view(),
        }
    }
}

/// Moves one scroll container. Clones share the same state.
#[derive(Clone, Default)]
pub(super) struct Mover(Rc<RefCell<State>>);

fn along(axis: Axis, at: Point<Pixels>) -> f32 {
    f32::from(match axis {
        Axis::Horizontal => at.x,
        Axis::Vertical => at.y,
    })
}
fn across(axis: Axis, at: Point<Pixels>) -> f32 {
    along(
        match axis {
            Axis::Horizontal => Axis::Vertical,
            Axis::Vertical => Axis::Horizontal,
        },
        at,
    )
}
/// Scrolls to `offset`, which is negative away from the start. Returns whether the list still moves.
fn place(handle: &ScrollHandle, axis: Axis, offset: f32) -> bool {
    let most = -along(axis, handle.max_offset());
    let reached = offset.clamp(most.min(0.), 0.);
    let at = handle.offset();
    handle.set_offset(match axis {
        Axis::Horizontal => point(px(reached), at.y),
        Axis::Vertical => point(at.x, px(reached)),
    });
    (reached - offset).abs() < 0.5
}

impl Mover {
    fn offset(&self, moved: &Moved) -> f32 {
        match moved {
            Moved::Whole(handle, axis) => along(*axis, handle.offset()),
            Moved::Rows(_) => self.0.borrow().counted,
        }
    }
    fn place(&self, moved: &Moved, offset: f32) -> bool {
        match moved {
            Moved::Whole(handle, axis) => place(handle, *axis, offset),
            Moved::Rows(list) => {
                let on = std::mem::replace(&mut self.0.borrow_mut().counted, offset) - offset;
                let at = list.scrolled();
                let to = (at + on).clamp(0., list.most().max(at));
                list.scroll_on(to - at);
                (to - at - on).abs() < 0.5
            }
        }
    }

    /// Turns a page of the row, `forward` or back.
    fn turn(&self, handle: &ScrollHandle, forward: bool, pad: f32, cx: &App) {
        let width = (f32::from(handle.bounds().size.width) - pad * 2.).max(1.) * PAGE;
        let from = f32::from(handle.offset().x);
        let by = if forward { -width } else { width };
        if cx.reduce_motion() {
            place(handle, Axis::Horizontal, from + by);
            return;
        }
        self.0.borrow_mut().rolling = Some(Rolling {
            from,
            since: frame_clock::now(),
            way: Roll::Turn(by),
        });
    }

    fn roll(&self, moved: &Moved, stretch: Option<&Stretch>) -> bool {
        let Some(rolling) = self.0.borrow().rolling else {
            return false;
        };
        let elapsed = frame_clock::now().saturating_duration_since(rolling.since);
        let (far, length) = match rolling.way {
            Roll::Fling(fling) => (fling.at(elapsed), fling.length),
            Roll::Turn(by) => {
                let t = elapsed.as_secs_f32() / PAGE_TURN.as_secs_f32();
                (by * motion::standard(t), PAGE_TURN)
            }
        };
        let offset = rolling.from + far;
        let room = self.place(moved, offset);
        if offset > 0.
            && let Some(stretch) = stretch
        {
            stretch.hit(offset);
        }
        if !room || elapsed >= length {
            self.0.borrow_mut().rolling = None;
        }
        true
    }

    /// Rolls on in the next frame, before anything of it is drawn: what goes by where the list is, like the
    /// banner behind a page, is then in the same place as the list.
    fn roll_on(&self, moved: Moved, stretch: Option<Stretch>, view: gpui::EntityId, window: &Window) {
        if self.0.borrow().rolling.is_none() {
            return;
        }
        let mover = self.clone();
        window.on_next_frame(move |_, cx| {
            frame_clock::begin();
            if mover.roll(&moved, stretch.as_ref()) {
                cx.notify(view);
            }
        });
    }

    /// Listens over the area of its parent. It belongs under the scroll container, in a `relative`
    /// parent of the same size. `on_drag` runs once when a press turns into a drag.
    pub(super) fn area(
        &self,
        handle: &ScrollHandle,
        axis: Axis,
        on_drag: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Canvas<Hitbox> {
        self.area_under(handle, axis, None, on_drag)
    }

    /// The same for a page whose banner stretches when it is pulled past the top.
    pub(super) fn area_under(
        &self,
        handle: &ScrollHandle,
        axis: Axis,
        stretch: Option<Stretch>,
        on_drag: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Canvas<Hitbox> {
        self.listen(Moved::Whole(handle.clone(), axis), false, stretch, on_drag)
            .inset_0()
    }

    /// The same for a list that only draws the rows on screen.
    pub(super) fn area_of_rows(&self, list: Target) -> Canvas<Hitbox> {
        self.listen(Moved::Rows(list), false, None, |_, _| {}).inset_0()
    }

    /// Listens over the row that it is in, as its first child.
    pub(super) fn inside(&self, row: &ScrollHandle) -> Canvas<Hitbox> {
        let row = Moved::Whole(row.clone(), Axis::Horizontal);
        self.listen(row, true, None, |_, _| {}).size_0()
    }

    fn listen(
        &self,
        list: Moved,
        inside: bool,
        stretch: Option<Stretch>,
        on_drag: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Canvas<Hitbox> {
        let axis = list.axis();
        let (roller, rolled, hit) = (self.clone(), list.clone(), stretch.clone());
        let mover = self.clone();
        let on_drag = Rc::new(on_drag);
        canvas(
            move |bounds, window, _| {
                roller.roll_on(rolled.clone(), hit.clone(), window.current_view(), window);
                let place = if inside { rolled.view() } else { bounds };
                window.insert_hitbox(place, HitboxBehavior::Normal)
            },
            move |_, hitbox, window, cx| {
                if let Moved::Whole(handle, Axis::Horizontal) = &list {
                    super::spatial::note_row(handle, cx);
                }
                let view = window.current_view();
                let (down, area, scrolled) = (mover.clone(), hitbox.clone(), list.clone());
                window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                    if !phase.bubble() || event.button != MouseButton::Left || !area.is_hovered(window) {
                        return;
                    }
                    let offset = down.offset(&scrolled);
                    let mut state = down.0.borrow_mut();
                    // A press stops a rolling list and holds it.
                    let caught = state.rolling.take().is_some();
                    state.began = Some(Instant::now());
                    state.speed.start(0.);
                    state.last = along(axis, event.position);
                    state.hold = Some(Hold {
                        start: event.position,
                        offset,
                        dragging: caught,
                    });
                    if caught {
                        cx.stop_propagation();
                    }
                });
                let (moved, scrolled, pulled) = (mover.clone(), list.clone(), stretch.clone());
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if !phase.capture() {
                        return;
                    }
                    let mut state = moved.0.borrow_mut();
                    let Some(mut hold) = state.hold else { return };
                    if event.pressed_button != Some(MouseButton::Left) {
                        state.hold = None;
                        return;
                    }
                    let at = along(axis, event.position);
                    let time = state.time();
                    let step = at - state.last;
                    state.speed.add(time, step);
                    state.last = at;
                    let (way, aside) = (
                        at - along(axis, hold.start),
                        across(axis, event.position - hold.start),
                    );
                    if !hold.dragging {
                        if aside.abs() >= SLOP && aside.abs() > way.abs() {
                            // The list the other way takes it.
                            state.hold = None;
                            return;
                        }
                        if way.abs() < SLOP || way.abs() < aside.abs() {
                            return;
                        }
                        hold.dragging = true;
                        hold.offset -= SLOP.copysign(way);
                        state.hold = Some(hold);
                        drop(state);
                        DRAGS.set(DRAGS.get().wrapping_add(1));
                        on_drag(window, cx);
                    } else {
                        drop(state);
                    }
                    if let Some(stretch) = &pulled {
                        // What the banner takes or gives back does not move the page.
                        let before = hold.offset;
                        if step < 0. {
                            hold.offset += stretch.slacken(-step);
                        }
                        let over = hold.offset + way;
                        if over > 0. {
                            stretch.pull(over);
                            hold.offset -= over;
                        }
                        if hold.offset != before {
                            moved.0.borrow_mut().hold = Some(hold);
                        }
                    }
                    moved.place(&scrolled, hold.offset + way);
                    cx.notify(view);
                    cx.stop_propagation();
                });
                let released = mover.clone();
                let (scrolled, let_go) = (list.clone(), stretch.clone());
                window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                    if !phase.capture() || event.button != MouseButton::Left {
                        return;
                    }
                    let from = released.offset(&scrolled);
                    let mut state = released.0.borrow_mut();
                    if !state.hold.take().is_some_and(|hold| hold.dragging) {
                        return;
                    }
                    let velocity = state.speed.velocity(state.time());
                    let sprung = let_go.as_ref().is_some_and(|stretch| stretch.release(velocity));
                    state.rolling = Fling::new(velocity).filter(|_| !sprung).map(|fling| Rolling {
                        from,
                        since: frame_clock::now(),
                        way: Roll::Fling(fling),
                    });
                    drop(state);
                    released.roll_on(scrolled.clone(), let_go.clone(), view, window);
                    // The card under the pointer was not clicked.
                    cx.stop_propagation();
                    cx.notify(view);
                });
                let turned = mover.0.clone();
                window.on_mouse_event(move |_: &ScrollEvent, phase, window, _| {
                    if phase.capture() && hitbox.is_hovered(window) {
                        turned.borrow_mut().rolling = None;
                    }
                });
            },
        )
        .absolute()
    }

    /// The round arrows of a row under the pointer, where it goes on (`ShelfRow.svelte`). The row's
    /// `relative` parent is the `group`.
    pub(super) fn arrows(
        &self,
        handle: &ScrollHandle,
        group: gpui::SharedString,
        pad: f32,
        surface: u32,
    ) -> Vec<AnyElement> {
        let (at, most) = (-f32::from(handle.offset().x), f32::from(handle.max_offset().x));
        [(at > 1., false), (at < most - 1., true)]
            .into_iter()
            .filter(|(there, _)| *there)
            .map(|(_, forward)| {
                let (mover, handle) = (self.clone(), handle.clone());
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .map(|side| {
                        if forward {
                            side.right(px(8.))
                        } else {
                            side.left(px(8.))
                        }
                    })
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .id(if forward { "shelf-next" } else { "shelf-previous" })
                            .occlude()
                            .size(px(40.))
                            .rounded_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .opacity(0.)
                            .group_hover(group.clone(), |s| s.opacity(1.))
                            // The button occludes the row's hitbox while the pointer is over it.
                            .hover(|s| s.opacity(1.))
                            .bg(rgba(surface << 8 | 240))
                            .on_click(move |_, window, cx| {
                                mover.turn(&handle, forward, pad, cx);
                                window.refresh();
                                cx.stop_propagation();
                            })
                            .child(
                                svg()
                                    .path(if forward {
                                        "material:chevronRight"
                                    } else {
                                        "material:chevronLeft"
                                    })
                                    .size(px(24.))
                                    .text_color(rgb(0xf5f7f8)),
                            ),
                    )
                    .into_any_element()
            })
            .collect()
    }
}
