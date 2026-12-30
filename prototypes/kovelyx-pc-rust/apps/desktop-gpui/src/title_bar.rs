//! The bar of the main window where the desktop leaves it to the app, as GNOME does on Wayland. X11,
//! KDE, Windows and macOS put their own bar around the window, and none of this shows.
//!
//! The pages place much by the coordinates of the window. So that they do not have to know of the bar it
//! is laid out below them, at the end of the window. `ui_scale.rs` takes the pointer there, and the
//! renderer puts the bar first when the frame is shown (`title_bar.rs` in `gpui_renderer_wgpu`).
use crate::Player;
use gpui::{AnyElement, Context, Div, Edges, Pixels, Size, Stateful, Window, prelude::*, px};

/// What the pages have of the window.
pub(crate) fn room(window: &Window) -> Size<Pixels> {
    let mut size = window.viewport_size();
    size.height -= below(window);
    size
}

/// How near a menu comes to the ends of what the pages have.
pub(crate) fn menu_margin() -> Edges<Pixels> {
    #[cfg_attr(not(target_os = "linux"), allow(unused_mut))]
    let mut margin = Edges::all(px(8.));
    #[cfg(target_os = "linux")]
    {
        margin.bottom += px(frame().bar / crate::ui_scale::current());
    }
    margin
}

/// How much at the end of the window is not for the pages, in their own pixels.
#[cfg(not(target_os = "linux"))]
pub(crate) fn below(_: &Window) -> Pixels {
    px(0.)
}
#[cfg(not(target_os = "linux"))]
pub(crate) fn around(content: Stateful<Div>, _: &mut Window, _: &mut Context<Player>) -> AnyElement {
    content.into_any_element()
}
#[cfg(target_os = "linux")]
pub(crate) use linux::*;

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use crate::{floating, hud, ui_scale};
    use gpui::{
        Decorations, FontWeight, MouseButton, PlatformInput, PlatformWindow, Point, ResizeEdge, Role, Tiling,
        TouchPhase, WindowId, div, rgb, rgba,
    };
    use std::{
        cell::{Cell, RefCell},
        rc::Rc,
    };

    /// All of these in the pixels of the display.
    const HEIGHT: f32 = 36.;
    const BUTTON: f32 = 24.;
    /// How far from the edge the window can be taken to resize it, and at the corners.
    const EDGE: f32 = 5.;
    const CORNER: f32 = 12.;

    type Close = Rc<RefCell<Box<dyn FnMut() -> bool>>>;
    thread_local! {
        static MAIN: Cell<Option<WindowId>> = const { Cell::new(None) };
        static CLOSE: RefCell<Option<Close>> = const { RefCell::new(None) };
        static FRAME: Cell<Frame> = const { Cell::new(Frame { bar: 0., height: 0. }) };
        /// Whether the button went down on the bar. Until it is up the pointer stays on that side.
        static HELD: Cell<Option<bool>> = const { Cell::new(None) };
        /// The next move of the pointer takes the window along.
        static GRABBED: Cell<bool> = const { Cell::new(false) };
    }

    /// The window as it is on the screen.
    #[derive(Clone, Copy, Debug, Default, PartialEq)]
    pub(crate) struct Frame {
        pub(crate) bar: f32,
        height: f32,
    }

    impl Frame {
        fn on_bar(self, y: Pixels) -> bool {
            (0. ..self.bar).contains(&f32::from(y))
        }
        /// From the screen to where it was laid out.
        fn inward(self, y: Pixels, bar: bool) -> Pixels {
            y + px(if bar { self.height - self.bar } else { -self.bar })
        }
        fn outward(self, y: Pixels) -> Pixels {
            let content = px(self.height - self.bar);
            if y >= content {
                y - content
            } else {
                y + px(self.bar)
            }
        }
    }

    /// Whole pixels of the screen, so that nothing is blurred.
    fn height(decorations: Decorations, fullscreen: bool, factor: f32) -> f32 {
        match decorations {
            Decorations::Client { .. } if !fullscreen => (HEIGHT * factor).round() / factor,
            _ => 0.,
        }
    }

    /// Called for the main window alone, whenever something asks for its size.
    pub(crate) fn measure(window: &dyn PlatformWindow) -> Frame {
        let frame = Frame {
            bar: height(
                window.window_decorations(),
                window.is_fullscreen(),
                window.scale_factor(),
            ),
            height: window.content_size().height.into(),
        };
        FRAME.set(frame);
        frame
    }
    pub(crate) fn frame() -> Frame {
        FRAME.get()
    }

    pub(crate) fn main_window(window: &Window) {
        MAIN.set(Some(window.window_handle().window_id()));
    }

    pub(crate) fn below(window: &Window) -> Pixels {
        if MAIN.get() != Some(window.window_handle().window_id()) {
            return px(0.);
        }
        let factor = window.scale_factor() / ui_scale::current();
        px(height(window.window_decorations(), window.is_fullscreen(), factor) / ui_scale::current())
    }

    pub(crate) fn outward(at: Point<Pixels>) -> Point<Pixels> {
        gpui::point(at.x, frame().outward(at.y))
    }
    /// Where the pointer is, for who only asks.
    pub(crate) fn inward(at: Point<Pixels>) -> Point<Pixels> {
        let frame = frame();
        let bar = HELD.get().unwrap_or(frame.on_bar(at.y));
        gpui::point(at.x, frame.inward(at.y, bar))
    }

    /// Takes an event from the screen to where the window was laid out.
    pub(crate) fn turn(event: &mut PlatformInput) {
        use PlatformInput::*;
        let frame = frame();
        if frame.bar == 0. {
            HELD.set(None);
            return;
        }
        let to = |bar: bool, at: &mut Point<Pixels>| at.y = frame.inward(at.y, bar);
        let side = |at: &Point<Pixels>| HELD.get().unwrap_or(frame.on_bar(at.y));
        match event {
            MouseDown(e) => {
                let bar = side(&e.position);
                HELD.set(Some(bar));
                to(bar, &mut e.position);
            }
            MouseUp(e) => {
                let bar = side(&e.position);
                HELD.set(None);
                to(bar, &mut e.position);
            }
            MouseMove(e) => {
                // The desktop moves and resizes the window, and keeps the button's release to itself.
                if e.pressed_button.is_none() {
                    HELD.set(None);
                }
                let bar = side(&e.position);
                to(bar, &mut e.position);
            }
            MousePressure(e) => to(side(&e.position), &mut e.position),
            MouseExited(e) => to(side(&e.position), &mut e.position),
            Pinch(e) => to(side(&e.position), &mut e.position),
            Scroll(e) => to(side(&e.position), &mut e.position),
            LongPress(e) => {
                let bar = frame.on_bar(e.start_position.y);
                to(bar, &mut e.start_position);
                to(bar, &mut e.position);
            }
            TouchDrag(e) => {
                let bar = frame.on_bar(e.start_position.y);
                to(bar, &mut e.start_position);
                to(bar, &mut e.position);
            }
            BackGesture(e) => to(frame.on_bar(e.start_position.y), &mut e.start_position),
            Touch(e) => {
                if e.phase == TouchPhase::Started {
                    HELD.set(Some(frame.on_bar(e.position.y)));
                }
                let bar = side(&e.position);
                if matches!(e.phase, TouchPhase::Ended | TouchPhase::Cancelled) {
                    HELD.set(None);
                }
                to(bar, &mut e.position);
                if let Some(at) = &mut e.predicted_position {
                    to(bar, at);
                }
            }
            FileDrop(e) => match e {
                gpui::FileDropEvent::Entered { position, .. }
                | gpui::FileDropEvent::Pending { position, .. }
                | gpui::FileDropEvent::Submit { position, .. } => to(frame.on_bar(position.y), position),
                _ => {}
            },
            KeyDown(_) | KeyUp(_) | ModifiersChanged(_) => {}
        }
    }

    /// Keeps what the desktop asks before it closes the window, for the button to ask the same.
    pub(crate) fn closing(ask: Box<dyn FnMut() -> bool>) -> Box<dyn FnMut() -> bool> {
        let ask = Rc::new(RefCell::new(ask));
        CLOSE.set(Some(ask.clone()));
        Box::new(move || ask.borrow_mut()())
    }

    fn close(window: &mut Window, cx: &mut Context<Player>) {
        let ask = CLOSE.with_borrow(Clone::clone);
        // It goes back into the app, which has to be free again.
        cx.spawn_in(window, async move |_, cx| {
            if ask.is_none_or(|ask| ask.borrow_mut()()) {
                let _ = cx.update(|window, _| window.remove_window());
            }
        })
        .detach();
    }

    /// The content, and the bar where the window needs one.
    pub(crate) fn around(
        content: Stateful<Div>,
        window: &mut Window,
        cx: &mut Context<Player>,
    ) -> AnyElement {
        let bar = below(window);
        if bar == px(0.) {
            return content.into_any_element();
        }
        let tiling = match window.window_decorations() {
            Decorations::Client { tiling } if !window.is_maximized() => tiling,
            _ => Tiling::tiled(),
        };
        div()
            .relative()
            .size_full()
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(super::room(window).height)
                    .overflow_hidden()
                    .child(content),
            )
            .child(strip(bar, window, cx))
            .children(edges(tiling, bar))
            .into_any_element()
    }

    fn strip(bar: Pixels, window: &Window, cx: &mut Context<Player>) -> Stateful<Div> {
        let unit = 1. / ui_scale::current();
        let can = window.window_controls();
        let button = |id: &'static str, label: &'static str, icon: &'static str| {
            div()
                .id(id)
                .role(Role::Button)
                .aria_label(label)
                .occlude()
                .size(px(BUTTON * unit))
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(rgba(0xffffff14))
                .hover(|b| b.bg(rgba(0xffffff29)))
                .active(|b| b.bg(rgba(0xffffff3d)))
                .child(hud::icon(icon, 15. * unit))
        };
        let (label, icon) = if window.is_maximized() {
            ("Restore", "window-restore")
        } else {
            ("Maximize", "window-maximise")
        };
        div()
            .id("title-bar")
            .absolute()
            .left_0()
            .bottom_0()
            .w_full()
            .h(bar)
            .flex()
            .items_center()
            .justify_center()
            .bg(rgb(0x151515))
            .font_family(crate::assets::ui_font_family())
            .font_weight(FontWeight::MEDIUM)
            .text_size(px(13. * unit))
            .line_height(px(18. * unit))
            .text_color(rgb(if window.is_window_active() {
                0xf5f5f5
            } else {
                0x8c8c8c
            }))
            .on_mouse_down(MouseButton::Left, |event, window, _| {
                GRABBED.set(event.click_count == 1);
                if event.click_count == 2 {
                    window.zoom_window();
                }
            })
            // A click alone must not start it: the second one of a double click would get lost.
            .on_mouse_move(|event, window, _| {
                if event.pressed_button == Some(MouseButton::Left) && GRABBED.take() {
                    window.start_window_move();
                }
            })
            .when(can.window_menu, |bar| {
                bar.on_mouse_down(MouseButton::Right, |event, window, _| {
                    window.show_window_menu(event.position)
                })
            })
            .child(crate::TITLE)
            .child(
                div()
                    .absolute()
                    .top_0()
                    .right(px(8. * unit))
                    .h_full()
                    .flex()
                    .items_center()
                    .gap(px(10. * unit))
                    .when(can.minimize, |all| {
                        all.child(
                            button("window-minimise", "Minimize", "window-minimise")
                                .on_click(|_, window, _| window.minimize_window()),
                        )
                    })
                    .when(can.maximize, |all| {
                        all.child(
                            button("window-maximise", label, icon)
                                .on_click(|_, window, _| window.zoom_window()),
                        )
                    })
                    .child(
                        button("window-close", "Close", "nav-close")
                            .on_click(cx.listener(|_, _, window, cx| close(window, cx))),
                    ),
            )
    }

    /// What the desktop's own frame would be taken by to resize the window.
    fn edges(tiling: Tiling, bar: Pixels) -> Vec<Stateful<Div>> {
        use ResizeEdge::*;
        let unit = 1. / ui_scale::current();
        let (edge, corner) = (px(EDGE * unit), px(CORNER * unit));
        let (top, foot) = (!tiling.top, !tiling.bottom);
        let (left, right) = (!tiling.left, !tiling.right);
        // The first row of the screen is that of the bar, and the last one that of the pages.
        let head = |part: Stateful<Div>| part.bottom(bar - edge).h(edge);
        let end = |part: Stateful<Div>| part.bottom(bar);
        let part = |id: &'static str, to: ResizeEdge| {
            div()
                .id(id)
                .absolute()
                .occlude()
                .cursor(floating::cursor(to))
                .on_mouse_down(MouseButton::Left, move |_, window, _| {
                    window.start_window_resize(to)
                })
        };
        let mut all = Vec::new();
        if left {
            all.push(part("edge-left", Left).left_0().top_0().h_full().w(edge));
        }
        if right {
            all.push(part("edge-right", Right).right_0().top_0().h_full().w(edge));
        }
        if top {
            all.push(head(part("edge-top", Top)).left_0().w_full());
        }
        if foot {
            all.push(end(part("edge-bottom", Bottom)).left_0().w_full().h(edge));
        }
        if top && left {
            all.push(head(part("edge-top-left", TopLeft)).left_0().w(corner));
        }
        if top && right {
            all.push(head(part("edge-top-right", TopRight)).right_0().w(corner));
        }
        if foot && left {
            all.push(end(part("edge-bottom-left", BottomLeft)).left_0().size(corner));
        }
        if foot && right {
            all.push(end(part("edge-bottom-right", BottomRight)).right_0().size(corner));
        }
        all
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use gpui::{MouseDownEvent, MouseMoveEvent, MouseUpEvent, point};

        #[test]
        fn only_a_window_without_a_frame_has_the_bar() {
            let own = Decorations::Client {
                tiling: Tiling::default(),
            };
            assert_eq!(height(Decorations::Server, false, 1.), 0.);
            assert_eq!(height(own, true, 1.), 0.);
            assert_eq!(height(own, false, 1.), 36.);
            assert_eq!(height(own, false, 1.2) * 1.2, 43.);
        }

        #[test]
        fn a_drag_stays_on_the_side_it_began() {
            FRAME.set(Frame {
                bar: 36.,
                height: 836.,
            });
            let y = |mut event: PlatformInput| {
                turn(&mut event);
                match event {
                    PlatformInput::MouseDown(e) => f32::from(e.position.y),
                    PlatformInput::MouseMove(e) => f32::from(e.position.y),
                    PlatformInput::MouseUp(e) => f32::from(e.position.y),
                    _ => unreachable!(),
                }
            };
            let at = |y| point(px(10.), px(y));
            let hover = |y| {
                PlatformInput::MouseMove(MouseMoveEvent {
                    position: at(y),
                    ..Default::default()
                })
            };
            let drag = |y| {
                PlatformInput::MouseMove(MouseMoveEvent {
                    position: at(y),
                    pressed_button: Some(MouseButton::Left),
                    ..Default::default()
                })
            };
            let down = |y| {
                PlatformInput::MouseDown(MouseDownEvent {
                    position: at(y),
                    ..Default::default()
                })
            };
            let up = |y| {
                PlatformInput::MouseUp(MouseUpEvent {
                    position: at(y),
                    ..Default::default()
                })
            };
            assert_eq!(y(hover(10.)), 810.);
            assert_eq!(y(hover(36.)), 0.);
            // From the page up over the bar, and out of the window.
            assert_eq!(y(down(100.)), 64.);
            assert_eq!(y(drag(10.)), -26.);
            assert_eq!(y(drag(-5.)), -41.);
            assert_eq!(y(up(10.)), -26.);
            assert_eq!(y(hover(10.)), 810.);
            assert_eq!(y(down(10.)), 810.);
            assert_eq!(y(drag(60.)), 860.);
            // The desktop took the button.
            assert_eq!(y(hover(60.)), 24.);
            assert_eq!(outward(at(24.)), at(60.));
            assert_eq!(outward(at(810.)), at(10.));
            FRAME.set(Frame::default());
        }
    }
}
