#![cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
#[path = "../src/desktop/streams/status.rs"]
mod status;
use gpui::{
    App, AppContext, Bounds, Context, HeadlessAppContext, InputEvent, InteractiveElement, IntoElement,
    MouseButton, MouseDownEvent, MouseUpEvent, ParentElement, Pixels, Render, SharedString,
    StatefulInteractiveElement, Styled, Window, WindowHandle, canvas, div, point, px, rgb, size,
};
use status::{FetchState, Layout, Palette};
use std::{cell::Cell, sync::Arc};
thread_local! {
    static REFRESH: Cell<Option<Bounds<Pixels>>> = const {Cell::new(None)};
    static BLOCK: Cell<Option<Bounds<Pixels>>> = const {Cell::new(None)};
}
struct Fixture {
    state: FetchState,
    requests: usize,
}
impl Render for Fixture {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let v = w.viewport_size();
        let geometry = status::layout(v.width.into(), v.height.into(), false);
        let (left, top, padding) = match geometry {
            Layout::Compact { hero_height } => (0., hero_height, 0.),
            Layout::Wide { pane_left } => (pane_left, 60., 16.),
        };
        let pane = div()
            .absolute()
            .left(px(left))
            .right(px(if padding > 0. { 12. } else { 0. }))
            .top(px(top))
            .bottom(px(12.))
            .p(px(padding))
            .bg(rgb(0x101218))
            .rounded(px(24.))
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                div().h(px(52.)).px(px(12.)).flex().items_center().child(
                    div()
                        .id("refresh")
                        .relative()
                        .h(px(36.))
                        .w(px(100.))
                        .bg(rgb(0x343434))
                        .rounded_full()
                        .flex()
                        .justify_center()
                        .items_center()
                        .child("Refresh")
                        .child(
                            canvas(|_, _, _| (), |b, _, _, _| REFRESH.set(Some(b)))
                                .absolute()
                                .inset_0(),
                        )
                        .on_click(cx.listener(|v, _, _, cx| {
                            v.state = FetchState::Loading;
                            v.requests += 1;
                            cx.notify();
                        })),
                ),
            )
            .child(
                div()
                    .id("status-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(12.))
                    .pt(px(12.))
                    .child(
                        div()
                            .relative()
                            .children(status::block(
                                self.state.visible(0),
                                Palette {
                                    accent: rgb(0x99a9e3),
                                    muted: rgb(0xc3c5cd),
                                },
                                status::Parts {
                                    text: &|size, line| div().text_size(px(size)).line_height(px(line)),
                                    light: &|| div().size_full().bg(rgb(0x343434)).into_any_element(),
                                    sweep: &|words| div().child(words).into_any_element(),
                                },
                                |_, fallback| SharedString::from(fallback),
                            ))
                            .child(
                                canvas(|_, _, _| (), |b, _, _, _| BLOCK.set(Some(b)))
                                    .absolute()
                                    .inset_0(),
                            ),
                    ),
            );
        div()
            .size_full()
            .relative()
            .bg(rgb(0x171b20))
            .text_color(rgb(0xf5f5f5))
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .w(px(if left > 0. { left } else { v.width.into() }))
                    .h(px(if left > 0. { v.height.into() } else { top }))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(32.))
                    .child("Synthetic title"),
            )
            .child(pane)
    }
}
fn draw(app: &mut HeadlessAppContext, w: WindowHandle<Fixture>) {
    app.update_window(w.into(), |_, w, cx| w.draw(cx).clear(cx))
        .unwrap();
    app.run_until_parked();
}
fn set(app: &mut HeadlessAppContext, w: WindowHandle<Fixture>, s: FetchState) {
    app.update_window(w.into(), |root, _, cx: &mut App| {
        root.downcast::<Fixture>().unwrap().update(cx, |v, cx| {
            v.state = s;
            cx.notify();
        });
    })
    .unwrap();
    draw(app, w);
}
fn capture(app: &mut HeadlessAppContext, w: WindowHandle<Fixture>, name: &str) {
    let Some(dir) = std::env::var_os("NUVIO_STREAM_SYNTHETIC_CAPTURE_DIR") else {
        return;
    };
    let frame = app.capture_screenshot(w.into()).unwrap();
    frame
        .save(std::path::PathBuf::from(dir).join(format!("{name}.png")))
        .unwrap();
    println!(
        "{name}: {}x{}, status {:?}",
        frame.width(),
        frame.height(),
        BLOCK.get()
    );
}
#[test]
fn actual_refresh_and_native_state_frames() {
    for (width, height, tag) in [(1100., 860., "wide"), (640., 576., "compact")] {
        let mut app = HeadlessAppContext::with_platform(
            gpui_platform::current_platform(true).text_system(),
            Arc::new(()),
            gpui_platform::current_headless_renderer,
        );
        let win = app
            .open_window(size(px(width), px(height)), |_, cx| {
                cx.new(|_| Fixture {
                    state: FetchState::Unavailable,
                    requests: 0,
                })
            })
            .unwrap();
        app.simulate_window_scale_factor_change(win.into(), 1.);
        draw(&mut app, win);
        capture(&mut app, win, &format!("{tag}-unavailable"));
        let b = REFRESH.get().expect("real refresh bound");
        let p = point(b.origin.x + b.size.width / 2., b.origin.y + b.size.height / 2.);
        app.update_window(win.into(), |_, w, cx| {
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
        })
        .unwrap();
        draw(&mut app, win);
        app.update_window(win.into(), |root, _, cx| {
            let v = root.downcast::<Fixture>().unwrap();
            let v = v.read(cx);
            assert_eq!(v.requests, 1);
            assert_eq!(v.state, FetchState::Loading);
        })
        .unwrap();
        capture(&mut app, win, &format!("{tag}-loading"));
        set(&mut app, win, FetchState::completed(0, 2, 2));
        capture(&mut app, win, &format!("{tag}-failed"));
        set(&mut app, win, FetchState::completed(0, 2, 1));
        capture(&mut app, win, &format!("{tag}-empty"));
        assert!(BLOCK.get().unwrap().size.width > px(100.));
    }
}
#[test]
fn classifications_use_attempted_providers_and_actual_rows() {
    use FetchState::*;
    assert_eq!(FetchState::completed(0, 0, 0), Unavailable);
    assert_eq!(FetchState::completed(0, 3, 3), Failed);
    assert_eq!(FetchState::completed(0, 3, 1), Empty);
    assert_eq!(FetchState::completed(0, 3, 0), Empty);
    assert_eq!(FetchState::completed(1, 0, 0), Settled);
    assert_eq!(FetchState::completed(1, 3, 3), Settled);
    assert_eq!(Failed.visible(1), Settled);
    assert_eq!(Settled.visible(0), Empty);
    assert!(
        matches!(status::layout(768.,600.,false),Layout::Wide {pane_left} if (pane_left-307.2).abs()<0.01)
    );
    assert_eq!(
        status::layout(767., 600., true),
        Layout::Compact { hero_height: 220. }
    );
    assert_eq!(
        status::layout(1920., 720., false),
        Layout::Wide { pane_left: 1152. }
    );
}

#[test]
fn route_stamps_reject_stale_request_video_and_profile_session() {
    struct Db;
    let db = Arc::new(Db);
    let sibling_db = Arc::new(Db);
    let meta = Arc::new("same logical title");
    let other_meta = Arc::new("same logical title");
    let stamp = status::RouteStamp::new(8, &meta, "episode-2", &db, 1);
    let taken = stamp.clone();
    assert!(taken.matches(8, &meta.clone(), "episode-2", &db.clone(), 1));
    assert!(!stamp.matches(9, &meta, "episode-2", &db, 1));
    assert!(!stamp.matches(8, &other_meta, "episode-2", &db, 1));
    assert!(!stamp.matches(8, &meta, "episode-3", &db, 1));
    assert!(!stamp.matches(8, &meta, "episode-2", &db, 2));
    assert!(!stamp.matches(8, &meta, "episode-2", &sibling_db, 1));
    assert_eq!(Arc::strong_count(&db), 1);
    assert_eq!(Arc::strong_count(&meta), 1);
    drop(meta);
    drop(db);
    assert!(!taken.matches(8, &other_meta, "episode-2", &sibling_db, 1));
}

#[test]
fn row_witness_and_filter_offer_fail_closed() {
    #[derive(PartialEq)]
    struct Source {
        provider: &'static str,
        opaque_id: i32,
    }
    let old = Source {
        provider: "A",
        opaque_id: 1,
    };
    let witness = status::RowWitness::new(0, old.into());
    let cloned = witness.clone();
    assert_eq!(cloned.index(), 0);
    let rows = [
        Source {
            provider: "A",
            opaque_id: 1,
        },
        Source {
            provider: "A",
            opaque_id: 2,
        },
    ]
    .map(std::sync::Arc::new);
    assert!(std::ptr::eq(
        witness.current(&rows, false, Some(0), true).unwrap(),
        &rows[0]
    ));
    assert!(witness.current(&rows, false, None, false).is_some());
    assert!(witness.current(&rows, true, Some(0), true).is_none());
    assert!(witness.current(&rows, false, None, true).is_none());
    assert!(witness.current(&rows, false, Some(1), true).is_none());
    assert!(witness.current(&rows[1..], false, Some(0), true).is_none());
    assert!(witness.current(&[], false, Some(0), true).is_none());
    assert!(status::filter_present(None, ["A"].into_iter(), false));
    assert!(status::filter_present(Some("A"), ["A", "B"].into_iter(), false));
    assert!(!status::filter_present(Some("A"), ["B"].into_iter(), false));
    assert!(!status::filter_present(None, ["A"].into_iter(), true));
    assert!(!status::filter_present(Some("A"), ["A"].into_iter(), true));
}
