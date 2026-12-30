use gpui::{
    AppContext, Context, HeadlessAppContext, InputEvent, Render, ScrollDelta, ScrollEvent, ScrollHandle,
    TouchPhase, Window, div, point, prelude::*, px, rgb, size,
};

struct Nested {
    parent: ScrollHandle,
    shelf: ScrollHandle,
    restrict: bool,
    custom: bool,
    router: std::rc::Rc<std::cell::RefCell<crate::desktop::home_scroll_router::Router>>,
    time: std::time::Instant,
}

impl Render for Nested {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let mut row = div()
            .id("horizontal-shelf")
            .flex()
            .flex_none()
            .w_full()
            .h(px(120.))
            .overflow_x_scroll()
            .track_scroll(&self.shelf)
            .when(self.restrict, |e| e.restrict_scroll_to_axis());
        let mut cards = div().flex().flex_none().min_w_full().h_full();
        for _ in 0..6 {
            cards = cards.child(div().flex_none().w(px(180.)).h_full().bg(rgb(0x407080)));
        }
        if self.custom {
            let parent = self.parent.clone();
            let shelf = self.shelf.clone();
            let state = self.router.clone();
            let start = self.time;
            row = row.child(cards.id("inner-scroll-router").on_scroll(move |event, w, cx| {
                use crate::desktop::home_scroll_router::Phase;
                let precise = event.delta.precise();
                let raw = match event.delta {
                    ScrollDelta::Lines(d) => (d.x, d.y),
                    ScrollDelta::Pixels(d) => (d.x.into(), d.y.into()),
                };
                let phase = match event.touch_phase {
                    TouchPhase::Started => Phase::Started,
                    TouchPhase::Moved => Phase::Moved,
                    TouchPhase::Ended => Phase::Ended,
                    TouchPhase::Cancelled => Phase::Cancelled,
                };
                let (x, y) = state.borrow_mut().route(
                    raw.0,
                    raw.1,
                    precise,
                    event.modifiers.shift,
                    phase,
                    start.elapsed().as_millis() as u64,
                );
                let scale = if precise { 1. } else { f32::from(w.line_height()) };
                let mut a = shelf.offset();
                let mut b = parent.offset();
                a.x = (a.x + px(x * scale)).clamp(-shelf.max_offset().x, px(0.));
                b.y = (b.y + px(y * scale)).clamp(-parent.max_offset().y, px(0.));
                shelf.set_offset(a);
                parent.set_offset(b);
                cx.stop_propagation();
                w.refresh();
            }));
        } else {
            for _ in 0..6 {
                row = row.child(div().flex_none().w(px(180.)).h_full().bg(rgb(0x407080)));
            }
        }
        div()
            .id("vertical-page")
            .size_full()
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .track_scroll(&self.parent)
            .when(self.restrict, |e| e.restrict_scroll_to_axis())
            .child(row)
            .child(div().flex_none().w_full().h(px(800.)).bg(rgb(0x304050)))
    }
}

fn trace(restrict: bool, events: &[(ScrollDelta, TouchPhase)]) -> Vec<(f32, f32)> {
    trace_impl(restrict, false, events)
}
fn trace_impl(restrict: bool, custom: bool, events: &[(ScrollDelta, TouchPhase)]) -> Vec<(f32, f32)> {
    let mut app = HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        std::sync::Arc::new(()),
        gpui_platform::current_headless_renderer,
    );
    let parent = ScrollHandle::new();
    let shelf = ScrollHandle::new();
    let p = parent.clone();
    let s = shelf.clone();
    let win = app
        .open_window(size(px(400.), px(320.)), move |_, cx| {
            cx.new(|_| Nested {
                parent: p,
                shelf: s,
                restrict,
                custom,
                router: Default::default(),
                time: std::time::Instant::now(),
            })
        })
        .unwrap();
    app.simulate_window_scale_factor_change(win.into(), 1.);
    app.update_window(win.into(), |_, w, cx| w.draw(cx).clear(cx))
        .unwrap();
    app.run_until_parked();
    app.update_window(win.into(), |_, w, cx| w.draw(cx).clear(cx))
        .unwrap();
    assert!(f32::from(parent.max_offset().y) > 0. && f32::from(shelf.max_offset().x) > 0.);
    let mut result = Vec::new();
    for &(delta, touch_phase) in events {
        app.update_window(win.into(), |_, w, cx| {
            w.dispatch_event(
                ScrollEvent {
                    position: point(px(60.), px(16.)),
                    delta,
                    touch_phase,
                    ..Default::default()
                }
                .to_platform_input(),
                cx,
            );
            w.draw(cx).clear(cx);
        })
        .unwrap();
        app.run_until_parked();
        result.push((shelf.offset().x.into(), parent.offset().y.into()));
    }
    println!("restrict={restrict} offsets (shelf_x,page_y)={result:?}");
    result
}
fn pixels(x: f32, y: f32) -> ScrollDelta {
    ScrollDelta::Pixels(point(px(x), px(y)))
}
fn lines(x: f32, y: f32) -> ScrollDelta {
    ScrollDelta::Lines(point(x, y))
}

#[test]
fn legacy_vertical_reproduces_baseline_and_fix_bubbles_to_parent() {
    let events = [(lines(0., -1.), TouchPhase::Moved)];
    let old = trace(false, &events);
    assert!(
        old[0].0 < 0.,
        "baseline vertical wheel did not move shelf unexpectedly"
    );
    let new = trace(true, &events);
    assert!(new[0].0 == 0. && new[0].1 < 0.);
}
#[test]
fn explicit_horizontal_wheel_does_not_move_vertical_page() {
    let events = [(lines(-1., 0.), TouchPhase::Moved)];
    let old = trace(false, &events);
    assert!(
        old[0].1 < 0.,
        "baseline horizontal wheel did not move vertical page unexpectedly"
    );
    let new = trace(true, &events);
    assert!(new[0].0 < 0. && new[0].1 == 0.);
}
#[test]
fn precise_vertical_diagonal_and_small_momentum_remain_vertical() {
    let result = trace(
        true,
        &[
            (pixels(-4., -35.), TouchPhase::Started),
            (pixels(-3., -18.), TouchPhase::Moved),
            (pixels(-4., -1.), TouchPhase::Moved),
            (pixels(0., 0.), TouchPhase::Ended),
        ],
    );
    assert_eq!(result, [(0., -35.), (0., -53.), (0., -54.), (0., -54.)]);
}
#[test]
fn precise_horizontal_diagonal_remains_horizontal() {
    let result = trace(
        true,
        &[
            (pixels(-45., -8.), TouchPhase::Started),
            (pixels(-12., -2.), TouchPhase::Moved),
            (pixels(-1., -4.), TouchPhase::Moved),
        ],
    );
    assert_eq!(result, [(-45., 0.), (-57., 0.), (-58., 0.)]);
}
#[test]
fn mixed_line_axes_and_end_phase_are_characterized_not_hidden() {
    let diagonal = trace(true, &[(lines(-0.2, -1.), TouchPhase::Moved)]);
    // Lines are independently represented; GPUI does not classify precise
    // dominance for nonprecise events. Windows hardware mapping is a
    // separate verification question, not disguised as passing strict axis.
    assert!(diagonal[0].0 < 0. && diagonal[0].1 < 0.);
    let end = trace(
        true,
        &[
            (pixels(-2., -30.), TouchPhase::Started),
            (pixels(-2., -1.), TouchPhase::Ended),
        ],
    );
    assert_eq!(end[0], (0., -30.));
    assert_eq!(end[1], (-2., -31.));
}
#[test]
fn custom_mixed_line_and_end_phase_route_once() {
    let line = trace_impl(true, true, &[(lines(-0.2, -1.), TouchPhase::Moved)]);
    assert_eq!(line, [(0., -26.)]);
    let end = trace_impl(
        true,
        true,
        &[
            (pixels(-2., -30.), TouchPhase::Started),
            (pixels(-2., -1.), TouchPhase::Ended),
        ],
    );
    assert_eq!(end, [(0., -30.), (0., -31.)]);
    let horizontal = trace_impl(true, true, &[(pixels(-40., -7.), TouchPhase::Started)]);
    assert_eq!(horizontal, [(-40., 0.)]);
}
#[test]
fn custom_windows_interleaved_jitter_and_intent() {
    let result = trace_impl(
        true,
        true,
        &[
            (lines(0., -1.), TouchPhase::Moved),
            (lines(-0.2, 0.), TouchPhase::Moved),
            (lines(-2., 0.), TouchPhase::Moved),
        ],
    );
    assert_eq!(result, [(0., -26.), (0., -26.), (-52., -26.)]);
}

#[test]
fn custom_edge_does_not_bleed_into_other_axis() {
    let result = trace_impl(
        true,
        true,
        &[
            (pixels(-2000., 0.), TouchPhase::Started),
            (pixels(-30., -1.), TouchPhase::Moved),
            (pixels(0., 0.), TouchPhase::Ended),
            (pixels(0., -25.), TouchPhase::Started),
        ],
    );
    assert_eq!(result, [(-680., 0.), (-680., 0.), (-680., 0.), (-680., -25.)]);
}
#[test]
fn custom_precise_direction_change_routes_only_new_axis() {
    let result = trace_impl(
        true,
        true,
        &[
            (pixels(-3., -25.), TouchPhase::Started),
            (pixels(-4., -1.), TouchPhase::Moved),
            (pixels(-35., -2.), TouchPhase::Moved),
            (pixels(-1., -20.), TouchPhase::Moved),
            (pixels(-1., -2.), TouchPhase::Cancelled),
        ],
    );
    assert_eq!(
        result,
        [(0., -25.), (0., -26.), (-35., -26.), (-35., -46.), (-35., -46.)]
    );
}
#[test]
fn reusable_adapter_crossing_shelves_offsets_and_buttons() {
    use crate::desktop::home_scroll::{HomeScroll, ShelfKey};
    use gpui::{FocusHandle, KeyDownEvent, Keystroke, MouseButton, MouseDownEvent, MouseUpEvent};
    use std::{cell::Cell, rc::Rc};
    struct Multi {
        home: Rc<HomeScroll>,
        page: ScrollHandle,
        ordinary: Rc<Cell<usize>>,
        manual: Rc<Cell<usize>>,
        clicked: Rc<Cell<usize>>,
        keyed: Rc<Cell<usize>>,
        focus: FocusHandle,
    }
    impl Render for Multi {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let mut page = div()
                .id("page")
                .size_full()
                .flex()
                .flex_col()
                .overflow_y_scroll()
                .restrict_scroll_to_axis()
                .track_scroll(&self.page);
            let home = self.home.clone();
            let ordinary = self.ordinary.clone();
            page = page.on_scroll(move |ev, _, _| {
                home.observe_page_scroll(ev);
                ordinary.set(ordinary.get() + 1);
            });
            for (i, key) in [ShelfKey::ContinueWatching, ShelfKey::Upcoming]
                .into_iter()
                .enumerate()
            {
                let mut row = div().flex().flex_none().h(px(90.)).gap(px(4.));
                let clicked = self.clicked.clone();
                let keyed = self.keyed.clone();
                let focus = self.focus.clone();
                row = row.child(
                    div()
                        .id(("card", i))
                        .w(px(180.))
                        .h_full()
                        .flex_none()
                        .bg(rgb(0x407080))
                        .when(i == 0, |card| {
                            card.track_focus(&self.focus)
                                .on_key_down(move |_, _, _| keyed.set(keyed.get() + 1))
                        })
                        .on_click(move |_, w, cx| {
                            clicked.set(clicked.get() + 1);
                            if i == 0 {
                                focus.focus(w, cx);
                            }
                        }),
                );
                for _ in 0..5 {
                    row = row.child(div().w(px(180.)).h_full().flex_none().bg(rgb(0x305070)));
                }
                let manual = self.manual.clone();
                page = page.child(self.home.shelf(
                    ("shelf", i),
                    key,
                    row,
                    &self.page,
                    0.,
                    0x222222,
                    move |_, _, _| manual.set(manual.get() + 1),
                ));
            }
            page.child(div().flex_none().w_full().h(px(800.)))
        }
    }
    let mut app = HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        std::sync::Arc::new(()),
        gpui_platform::current_headless_renderer,
    );
    let home = Rc::new(HomeScroll::default());
    let page = ScrollHandle::new();
    let a = home.handle(ShelfKey::ContinueWatching);
    let b = home.handle(ShelfKey::Upcoming);
    let ordinary = Rc::new(Cell::new(0));
    let manual = Rc::new(Cell::new(0));
    let clicked = Rc::new(Cell::new(0));
    let keyed = Rc::new(Cell::new(0));
    let win = app
        .open_window(size(px(400.), px(320.)), {
            let home = home.clone();
            let page = page.clone();
            let ordinary = ordinary.clone();
            let manual = manual.clone();
            let clicked = clicked.clone();
            let keyed = keyed.clone();
            move |_, cx| {
                cx.new(|cx| Multi {
                    home,
                    page,
                    ordinary,
                    manual,
                    clicked,
                    keyed,
                    focus: cx.focus_handle(),
                })
            }
        })
        .unwrap();
    app.simulate_window_scale_factor_change(win.into(), 1.);
    app.update_window(win.into(), |_, w, cx| w.draw(cx).clear(cx))
        .unwrap();
    app.run_until_parked();
    // 6*180 + 5*4 gap - 400 viewport, and 14 above the first card + 2*90 + 800 - 320 height.
    assert_eq!(
        (a.max_offset().x, b.max_offset().x, page.max_offset().y),
        (px(700.), px(700.), px(674.))
    );
    let offsets = || {
        (
            f32::from(a.offset().x),
            f32::from(b.offset().x),
            f32::from(page.offset().y),
        )
    };
    for (x, y, dy) in [(0., -1., 16.), (-0.2, 0., 100.), (-2., 0., 100.)] {
        app.update_window(win.into(), |_, w, cx| {
            w.dispatch_event(
                ScrollEvent {
                    position: point(px(60.), px(dy)),
                    delta: lines(x, y),
                    ..Default::default()
                }
                .to_platform_input(),
                cx,
            );
            w.draw(cx).clear(cx);
        })
        .unwrap();
        app.run_until_parked();
        println!("adapter crossing {:?}", offsets());
    }
    assert_eq!(offsets(), (0., -52., -26.));
    assert_eq!((ordinary.get(), manual.get()), (1, 2));
    // The second shelf is partway across. Check the painted buttons, since an invisible
    // arrow can still receive clicks and a click alone would miss a hover regression.
    let mut arrows_at = |position| {
        app.update_window(win.into(), |_, w, cx| {
            let motion = gpui::MouseMoveEvent {
                position,
                ..Default::default()
            };
            w.dispatch_event(motion.to_platform_input(), cx);
            w.draw(cx).clear(cx);
            // Only the arrows have rounded corners. GPUI can paint one circle in several strips.
            let mut centers = w
                .painted_quads()
                .into_iter()
                .filter(|q| q.corner_radii.top_left.as_f32() > 0.)
                .map(|q| q.bounds.center().map(|v| px(v.as_f32())))
                .collect::<Vec<_>>();
            centers.dedup();
            centers
        })
        .unwrap()
    };
    let arrows = arrows_at(b.bounds().center());
    assert_eq!(arrows.len(), 2);
    for center in arrows {
        assert!(
            arrows_at(center).contains(&center),
            "arrow at {center:?} disappeared on hover"
        );
    }
    assert!(arrows_at(point(px(200.), px(250.))).is_empty());

    // Move wheel state across rows, then send real mouse click to a card.
    app.update_window(win.into(), |_, w, cx| {
        let p = point(px(60.), px(16.));
        w.dispatch_event(
            MouseDownEvent {
                button: MouseButton::Left,
                position: p,
                click_count: 1,
                ..Default::default()
            }
            .to_platform_input(),
            cx,
        );
        w.dispatch_event(
            MouseUpEvent {
                button: MouseButton::Left,
                position: p,
                click_count: 1,
                ..Default::default()
            }
            .to_platform_input(),
            cx,
        );
        w.draw(cx).clear(cx);
    })
    .unwrap();
    assert_eq!(clicked.get(), 1);
    app.update_window(win.into(), |_, w, cx| {
        w.dispatch_event(
            KeyDownEvent {
                keystroke: Keystroke::parse("enter").unwrap(),
                is_held: false,
                prefer_character_input: false,
            }
            .to_platform_input(),
            cx,
        );
    })
    .unwrap();
    assert_eq!(keyed.get(), 1);
    assert_eq!(offsets(), (0., -52., -26.));
}
