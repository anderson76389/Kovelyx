//! The frame of the floating window (Picture-in-Picture): none of its own, in front of the other
//! windows and in the shape of the video, as `crates/nuvio-platform/src/pip.rs` makes it for the
//! release. Windows uses a native frame, macOS a floating panel and X11 a keep-above request.
use gpui::{Bounds, Pixels, Window, point, px, size};

#[allow(dead_code)]
#[path = "../../../crates/nuvio-platform/src/pip_bounds.rs"]
mod bounds;

pub(crate) use bounds::{PIP_DEFAULT_ASPECT_RATIO as DEFAULT_RATIO, PIP_MIN_HEIGHT, PIP_MIN_WIDTH};
#[cfg(windows)]
pub(crate) use native::Frame;

/// `PIP_RESIZE_BORDER` in `controls.js`.
const EDGE: f32 = 8.;

/// A stable identifier for Linux window rules, independent of the localized PiP title.
#[cfg(target_os = "linux")]
pub(crate) const APP_ID: &str = "io.github.anderson76389.KovelyxEssai.PiP";

/// GPUI maps the window after Platform::open_window returns. Set the initial EWMH state
/// before then. Native Wayland leaves stacking to the compositor.
#[cfg(target_os = "linux")]
pub(crate) fn keep_above(window: &dyn gpui::PlatformWindow) -> gpui::private::anyhow::Result<()> {
    use raw_window_handle::RawWindowHandle;
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt, PropMode};
    use x11rb::wrapper::ConnectionExt as _;

    let RawWindowHandle::Xcb(handle) = window.window_handle()?.as_raw() else {
        return Ok(());
    };
    let (connection, _) = x11rb::connect(None)?;
    let state = connection.intern_atom(false, b"_NET_WM_STATE")?;
    let above = connection.intern_atom(false, b"_NET_WM_STATE_ABOVE")?;
    connection
        .change_property32(
            PropMode::APPEND,
            handle.window.get(),
            state.reply()?.atom,
            AtomEnum::ATOM,
            &[above.reply()?.atom],
        )?
        .check()?;
    Ok(())
}

/// Bottom right in what a display has free (`computeDefaultBounds`).
pub(crate) fn place(free: Bounds<Pixels>, ratio: f32) -> Bounds<Pixels> {
    let corner = free.bottom_right();
    let [left, top, right, bottom] =
        [free.origin.x, free.origin.y, corner.x, corner.y].map(|n| f32::from(n).round() as i32);
    let (x, y, width, height) = bounds::compute_default_pip_bounds(left, top, right, bottom, ratio);
    Bounds::new(
        point(px(x as f32), px(y as f32)),
        size(px(width as f32), px(height as f32)),
    )
}

/// Goes on with a drag that began on the picture.
pub(crate) fn drag(window: &Window) {
    #[cfg(windows)]
    if let Some(host) = crate::video_surface::host(window) {
        native::drag(host);
    }
    #[cfg(not(windows))]
    window.start_window_move();
}

#[cfg(not(windows))]
pub(crate) struct Frame {
    ratio: std::cell::Cell<f32>,
}

#[cfg(not(windows))]
impl Frame {
    pub(crate) fn new(_: Option<isize>, _: Option<isize>, _: bool, ratio: f32) -> Self {
        Self {
            ratio: std::cell::Cell::new(ratio),
        }
    }

    /// Follows a video of another shape.
    pub(crate) fn follow(&self, ratio: f32, window: &mut Window, _: &mut gpui::App) {
        if self.ratio.replace(ratio) != ratio {
            let width = f32::from(window.viewport_size().width).round() as i32;
            let (_, _, width, height) = bounds::pip_bounds_for_aspect_ratio(0, 0, width, ratio);
            window.resize(size(px(width as f32), px(height as f32)));
        }
    }

    pub(crate) fn lock(&self, _: bool) {}

    pub(crate) fn resizing(&self) -> bool {
        false
    }
}

/// The edge or corner under the pointer. Windows asks for it itself.
#[cfg(not(windows))]
pub(crate) fn edge(at: gpui::Point<Pixels>, area: gpui::Size<Pixels>) -> Option<gpui::ResizeEdge> {
    use gpui::ResizeEdge::*;
    let [left, top] = [at.x < px(EDGE), at.y < px(EDGE)];
    let [right, bottom] = [at.x >= area.width - px(EDGE), at.y >= area.height - px(EDGE)];
    Some(match (left, right, top, bottom) {
        (true, _, true, _) => TopLeft,
        (_, true, true, _) => TopRight,
        (true, _, _, true) => BottomLeft,
        (_, true, _, true) => BottomRight,
        (true, ..) => Left,
        (_, true, ..) => Right,
        (_, _, true, _) => Top,
        (.., true) => Bottom,
        _ => return None,
    })
}

#[cfg(not(windows))]
pub(crate) fn cursor(edge: gpui::ResizeEdge) -> gpui::CursorStyle {
    use gpui::{CursorStyle, ResizeEdge::*};
    match edge {
        TopLeft | BottomRight => CursorStyle::ResizeUpLeftDownRight,
        TopRight | BottomLeft => CursorStyle::ResizeUpRightDownLeft,
        Left | Right => CursorStyle::ResizeLeftRight,
        Top | Bottom => CursorStyle::ResizeUpDown,
    }
}

#[cfg(windows)]
mod native {
    use super::{EDGE, bounds};
    use gpui::{App, Window};
    use std::{cell::Cell, ffi::c_void, rc::Rc};
    use windows::Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::{
            Dwm::{
                DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
                DWMWINDOWATTRIBUTE, DwmExtendFrameIntoClientArea, DwmSetWindowAttribute,
            },
            Gdi::{
                GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow, ScreenToClient,
            },
        },
        UI::{
            Controls::MARGINS,
            HiDpi::GetDpiForWindow,
            Input::KeyboardAndMouse::ReleaseCapture,
            Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
            WindowsAndMessaging::{
                DefWindowProcW, GWL_EXSTYLE, GWL_STYLE, GetClientRect, GetCursorPos, GetWindowRect, HTBOTTOM,
                HTBOTTOMLEFT, HTBOTTOMRIGHT, HTCAPTION, HTCLIENT, HTLEFT, HTRIGHT, HTTOP, HTTOPLEFT,
                HTTOPRIGHT, HWND_TOPMOST, IsWindow, MINMAXINFO, PostMessageW, SW_SHOW, SW_SHOWNOACTIVATE,
                SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOZORDER, SetForegroundWindow, SetWindowLongPtrW,
                SetWindowPos, ShowWindow, WM_EXITSIZEMOVE, WM_GETMINMAXINFO, WM_NCCALCSIZE, WM_NCDESTROY,
                WM_NCHITTEST, WM_NCLBUTTONDOWN, WM_SIZING, WS_CLIPCHILDREN, WS_EX_NOREDIRECTIONBITMAP,
                WS_EX_TOPMOST, WS_POPUP, WS_THICKFRAME,
            },
        },
    };

    const ID: usize = 0x4E55;

    /// Read by the window's own procedure, on the thread that also changes it.
    struct State {
        ratio: Cell<f32>,
        locked: Cell<bool>,
        resizing: Cell<bool>,
    }

    pub(crate) struct Frame {
        window: Option<isize>,
        state: Rc<State>,
    }

    fn hwnd(raw: isize) -> HWND {
        HWND(raw as *mut c_void)
    }

    fn scale(window: HWND) -> f64 {
        // SAFETY: gives 0 for a window that is gone.
        match unsafe { GetDpiForWindow(window) } {
            0 => 1.,
            dpi => f64::from(dpi) / 96.,
        }
    }

    impl Frame {
        /// Takes over a hidden window of GPUI's and shows it at the bottom right of the display with
        /// the main window, in front of what the user works in only if that is `active` itself. Call
        /// where GPUI can handle the messages this sends at once.
        pub(crate) fn new(window: Option<isize>, main: Option<isize>, active: bool, ratio: f32) -> Self {
            let state = Rc::new(State {
                ratio: Cell::new(ratio),
                locked: Cell::new(false),
                resizing: Cell::new(false),
            });
            if let Some(raw) = window {
                let window = hwnd(raw);
                let main = hwnd(main.unwrap_or(raw));
                // SAFETY: a live window of this thread; `state` is released with it (WM_NCDESTROY).
                unsafe {
                    let data = Rc::into_raw(state.clone());
                    if !SetWindowSubclass(window, Some(procedure), ID, data as usize).as_bool() {
                        drop(Rc::from_raw(data));
                    }
                    SetWindowLongPtrW(
                        window,
                        GWL_STYLE,
                        (WS_POPUP | WS_THICKFRAME | WS_CLIPCHILDREN).0 as isize,
                    );
                    SetWindowLongPtrW(
                        window,
                        GWL_EXSTYLE,
                        (WS_EX_TOPMOST | WS_EX_NOREDIRECTIONBITMAP).0 as isize,
                    );
                    dress(window);
                    let mut monitor = MONITORINFO {
                        cbSize: size_of::<MONITORINFO>() as u32,
                        ..Default::default()
                    };
                    let mut work = RECT {
                        left: 0,
                        top: 0,
                        right: 1_920,
                        bottom: 1_080,
                    };
                    if GetMonitorInfoW(MonitorFromWindow(main, MONITOR_DEFAULTTONEAREST), &mut monitor)
                        .as_bool()
                    {
                        work = monitor.rcWork;
                    }
                    let (x, y, width, height) = bounds::compute_default_pip_bounds_scaled(
                        work.left,
                        work.top,
                        work.right,
                        work.bottom,
                        ratio,
                        scale(main),
                    );
                    let _ = SetWindowPos(
                        window,
                        Some(HWND_TOPMOST),
                        x,
                        y,
                        width,
                        height,
                        SWP_NOACTIVATE | SWP_FRAMECHANGED,
                    );
                    let _ = ShowWindow(window, if active { SW_SHOW } else { SW_SHOWNOACTIVATE });
                    if active {
                        let _ = SetForegroundWindow(window);
                    }
                }
            }
            Self { window, state }
        }

        /// Follows a video of another shape, keeping the right edge.
        pub(crate) fn follow(&self, ratio: f32, _: &mut Window, cx: &mut App) {
            let Some(raw) = self.window.filter(|_| self.state.ratio.replace(ratio) != ratio) else {
                return;
            };
            // Later, where GPUI can handle the messages this sends at once.
            cx.spawn(async move |_| {
                let window = hwnd(raw);
                // SAFETY: a window that may have gone in the meantime, which the calls then refuse.
                unsafe {
                    let mut rect = RECT::default();
                    if !IsWindow(Some(window)).as_bool() || GetWindowRect(window, &mut rect).is_err() {
                        return;
                    }
                    let (x, y, width, height) = bounds::pip_bounds_for_aspect_ratio_scaled(
                        rect.left,
                        rect.top,
                        rect.right,
                        rect.bottom,
                        ratio,
                        scale(window),
                    );
                    let _ = SetWindowPos(window, None, x, y, width, height, SWP_NOZORDER | SWP_NOACTIVATE);
                }
            })
            .detach();
        }

        pub(crate) fn lock(&self, locked: bool) {
            self.state.locked.set(locked);
        }

        /// An edge is being dragged, and the controls are out of the way.
        pub(crate) fn resizing(&self) -> bool {
            self.state.resizing.get()
        }
    }

    pub(super) fn drag(host: isize) {
        let mut at = POINT::default();
        // SAFETY: posts what a press on a title bar sends.
        unsafe {
            let _ = ReleaseCapture();
            let _ = GetCursorPos(&mut at);
            let place = (u32::from(at.y as u16) << 16) | u32::from(at.x as u16);
            let _ = PostMessageW(
                Some(hwnd(host)),
                WM_NCLBUTTONDOWN,
                WPARAM(HTCAPTION as usize),
                LPARAM(place as i32 as isize),
            );
        }
    }

    /// Rounded corners, a thin grey border and the system's shadow.
    unsafe fn dress(window: HWND) {
        let set = |attribute: DWMWINDOWATTRIBUTE, value: u32| {
            // SAFETY: the value lives across the call and has the size given.
            let _ = unsafe {
                DwmSetWindowAttribute(
                    window,
                    attribute,
                    (&raw const value).cast(),
                    size_of::<u32>() as u32,
                )
            };
        };
        set(DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND.0 as u32);
        set(DWMWA_BORDER_COLOR, bounds::PIP_BORDER_COLORREF);
        set(DWMWA_CAPTION_COLOR, bounds::PIP_CAPTION_COLORREF);
        let margins = MARGINS {
            cxLeftWidth: 1,
            cxRightWidth: 1,
            cyTopHeight: 1,
            cyBottomHeight: 1,
        };
        // SAFETY: the margins live across the call.
        let _ = unsafe { DwmExtendFrameIntoClientArea(window, &margins) };
    }

    /// `getPipEdgeHit`: the outer 8 pixels resize, unless the controls are locked.
    fn hit(at: POINT, area: RECT, edge: i32) -> u32 {
        let (left, right) = (at.x < edge, at.x >= area.right - edge);
        match (at.y < edge, at.y >= area.bottom - edge) {
            (true, _) if left => HTTOPLEFT,
            (true, _) if right => HTTOPRIGHT,
            (true, _) => HTTOP,
            (_, true) if left => HTBOTTOMLEFT,
            (_, true) if right => HTBOTTOMRIGHT,
            (_, true) => HTBOTTOM,
            _ if left => HTLEFT,
            _ if right => HTRIGHT,
            _ => HTCLIENT,
        }
    }

    unsafe extern "system" fn procedure(
        window: HWND,
        message: u32,
        w: WPARAM,
        l: LPARAM,
        _: usize,
        data: usize,
    ) -> LRESULT {
        // SAFETY: `data` is the `State` that `Frame::new` left here until WM_NCDESTROY. The pointers
        // in `l` are the system's for the message that is handled.
        unsafe {
            let state = &*(data as *const State);
            match message {
                WM_NCCALCSIZE if w.0 != 0 => return LRESULT(0),
                WM_NCHITTEST => {
                    let mut at = POINT {
                        x: i32::from(l.0 as i16),
                        y: i32::from((l.0 >> 16) as i16),
                    };
                    let mut area = RECT::default();
                    if state.locked.get()
                        || !ScreenToClient(window, &mut at).as_bool()
                        || GetClientRect(window, &mut area).is_err()
                    {
                        return LRESULT(HTCLIENT as isize);
                    }
                    let edge = (f64::from(EDGE) * scale(window)).round() as i32;
                    return LRESULT(hit(at, area, edge) as isize);
                }
                // GPUI would take the press; the system moves and resizes with it.
                WM_NCLBUTTONDOWN if w.0 as u32 != HTCLIENT => {
                    return DefWindowProcW(window, message, w, l);
                }
                WM_SIZING => {
                    state.resizing.set(true);
                    let rect = &mut *(l.0 as *mut RECT);
                    if let Some((left, top, right, bottom)) = bounds::adjust_pip_sizing_rect(
                        w.0 as u32,
                        rect.left,
                        rect.top,
                        rect.right,
                        rect.bottom,
                        state.ratio.get(),
                    ) {
                        *rect = RECT {
                            left,
                            top,
                            right,
                            bottom,
                        };
                        return LRESULT(1);
                    }
                }
                WM_GETMINMAXINFO => {
                    let info = &mut *(l.0 as *mut MINMAXINFO);
                    info.ptMinTrackSize = POINT {
                        x: bounds::PIP_MIN_WIDTH,
                        y: bounds::PIP_MIN_HEIGHT,
                    };
                    return LRESULT(0);
                }
                WM_EXITSIZEMOVE => state.resizing.set(false),
                WM_NCDESTROY => {
                    let _ = RemoveWindowSubclass(window, Some(procedure), ID);
                    let result = DefSubclassProc(window, message, w, l);
                    drop(Rc::from_raw(data as *const State));
                    return result;
                }
                _ => {}
            }
            DefSubclassProc(window, message, w, l)
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn the_outer_pixels_resize_and_the_rest_is_the_picture() {
            let area = RECT {
                left: 0,
                top: 0,
                right: 480,
                bottom: 270,
            };
            let at = |x, y| hit(POINT { x, y }, area, 8);
            assert_eq!(at(0, 0), HTTOPLEFT);
            assert_eq!(at(7, 100), HTLEFT);
            assert_eq!(at(8, 100), HTCLIENT);
            assert_eq!(at(471, 261), HTCLIENT);
            assert_eq!(at(472, 262), HTBOTTOMRIGHT);
            assert_eq!(at(240, 269), HTBOTTOM);
            assert_eq!(at(479, 0), HTTOPRIGHT);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_opens_at_the_bottom_right_in_the_shape_of_the_video() {
        let free = Bounds::new(point(px(100.), px(0.)), size(px(1_920.), px(1_040.)));
        let wide = place(free, 16. / 9.);
        assert_eq!(wide.origin, point(px(1_516.), px(746.)));
        assert_eq!(wide.size, size(px(480.), px(270.)));
        // At least as tall as its controls need.
        let cinema = place(free, 3.);
        assert_eq!(cinema.size, size(px(540.), px(180.)));
    }
}
