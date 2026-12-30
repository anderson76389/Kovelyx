//! Borderless, always-on-top Picture-in-Picture host window (`DesktopPlayerPipWindow.kt` +
//! `DesktopPlayerPictureInPicture.kt` at `upstream/Dev` @ `3bc13a527`).

use crate::{PlatformError, RawWindow};
use std::sync::Arc;

pub use crate::pip_bounds::*;

/// RLX-02: what entering PiP did with the main window's fullscreen, so leaving PiP can undo it.
///
/// PIP-09 keeps the main window fullscreen behind an always-on-top PiP (`PiP.kt:102-158`). That
/// needs a window manager that keeps the PiP above a fullscreen window. Native Wayland has no such
/// request: `xdg_toplevel` has no keep-above (its only stacking relation is `set_parent`), so GDK
/// cannot honour `gtk_window_set_keep_above` there and one click on the fullscreen library covers
/// the PiP for good. There the main window leaves fullscreen while PiP is open and gets it back
/// when PiP closes (hond's original Linux behaviour, plus the restore). `set_transient_for` would
/// keep the PiP above its owner, but window managers minimise or hide a transient child with its
/// parent (KWin `updateMinimizedOfTransients`), and upstream's PiP has no owner
/// (`ownerWindow = null`), so minimising the library must not hide the video.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PipFullscreen {
    left: bool,
}

impl PipFullscreen {
    /// Entering PiP with the main window `owner_fullscreen`, on a display where the PiP
    /// `stays_above_fullscreen` ([`stays_above_fullscreen_owner`]) or not.
    pub fn on_enter(owner_fullscreen: bool, stays_above_fullscreen: bool) -> Self {
        Self {
            left: owner_fullscreen && !stays_above_fullscreen,
        }
    }

    /// The main window must leave fullscreen now, and get it back when PiP closes.
    pub fn leaves_fullscreen(self) -> bool {
        self.left
    }

    /// The main window's fullscreen as PIP-09 sees it: what the HUD shows, what is saved as
    /// `was_fullscreen` and what a fullscreen toggle from PiP starts from.
    pub fn logical_fullscreen(self, window_fullscreen: bool) -> bool {
        self.left || window_fullscreen
    }

    /// Leaving PiP: put the main window back in fullscreen (unless it already is).
    pub fn restore_on_exit(self, window_fullscreen: bool) -> bool {
        self.left && !window_fullscreen
    }
}

/// Whether the GDK display type is native Wayland (`GdkWaylandDisplay`); XWayland is X11.
#[cfg(any(test, target_os = "linux"))]
pub(crate) fn is_wayland_display_type(name: &str) -> bool {
    name == "GdkWaylandDisplay"
}

/// Whether the PiP window can stay above the fullscreen window `owner_hwnd` (RLX-02): not on
/// native Wayland. Elsewhere (Windows `WS_EX_TOPMOST`, macOS `NSFloatingWindowLevel`, X11
/// `_NET_WM_STATE_ABOVE`) PIP-09 applies. Call on the main (GTK) thread.
pub fn stays_above_fullscreen_owner(owner_hwnd: RawWindow) -> bool {
    #[cfg(target_os = "linux")]
    {
        !imp::is_native_wayland(owner_hwnd)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = owner_hwnd;
        true
    }
}

/// `WM_ACTIVATE` gained focus when the low word is not `WA_INACTIVE` (0).
pub fn activate_gained_focus(wparam: usize) -> bool {
    wparam & 0xFFFF != 0
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::ffi::c_void;
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicIsize, Ordering};
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows::Win32::Graphics::Dwm::{
        DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
        DwmSetWindowAttribute,
    };
    use windows::Win32::Graphics::Gdi::{
        BLACK_BRUSH, GetMonitorInfoW, GetStockObject, HBRUSH, MONITOR_DEFAULTTONEAREST, MONITORINFO,
        MonitorFromWindow,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA, GetWindowLongPtrW, GetWindowRect,
        IsWindow, MINMAXINFO, RegisterClassW, SW_SHOW, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE,
        SWP_NOSIZE, SWP_NOZORDER, SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow, WM_ACTIVATE,
        WM_CLOSE, WM_ENTERSIZEMOVE, WM_EXITSIZEMOVE, WM_GETMINMAXINFO, WM_NCCALCSIZE, WM_NCDESTROY, WM_SIZE,
        WM_SIZING, WNDCLASSW, WS_CLIPCHILDREN, WS_EX_TOPMOST, WS_POPUP, WS_THICKFRAME, WS_VISIBLE,
    };
    use windows::core::{HSTRING, PCWSTR};

    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetDpiForWindow(hwnd: *mut c_void) -> u32;
    }

    #[link(name = "dwmapi")]
    unsafe extern "system" {
        fn DwmExtendFrameIntoClientArea(hwnd: HWND, margins: *const [i32; 4]) -> i32;
    }

    const CLASS_NAME: &str = "NuvioDesktopRsPipWindow";

    struct WindowCallbacks {
        aspect_ratio: f32,
        on_resize: Arc<dyn Fn() + Send + Sync>,
        on_resize_started: Arc<dyn Fn() + Send + Sync>,
        on_resize_ended: Arc<dyn Fn() + Send + Sync>,
        on_focus: Arc<dyn Fn() + Send + Sync>,
        on_close: Arc<dyn Fn() + Send + Sync>,
    }

    fn ensure_class_registered() -> Result<(), PlatformError> {
        static REGISTERED: OnceLock<Result<(), String>> = OnceLock::new();
        let res = REGISTERED.get_or_init(|| {
            let class_name = HSTRING::from(CLASS_NAME);
            // SAFETY: BLACK_BRUSH is a standard stock GDI brush.
            let brush = unsafe { HBRUSH(GetStockObject(BLACK_BRUSH).0) };
            let wc = WNDCLASSW {
                lpfnWndProc: Some(pip_wnd_proc),
                lpszClassName: PCWSTR(class_name.as_ptr()),
                hbrBackground: brush,
                ..Default::default()
            };
            // SAFETY: valid WNDCLASSW with static window procedure.
            let atom = unsafe { RegisterClassW(&wc) };
            if atom == 0 {
                Err("RegisterClassW failed for PiP window".into())
            } else {
                Ok(())
            }
        });
        res.clone().map_err(PlatformError::Os)
    }

    unsafe extern "system" fn pip_wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        // SAFETY: user data stores a boxed WindowCallbacks installed during creation.
        let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut WindowCallbacks;
        match msg {
            WM_NCCALCSIZE if wparam.0 != 0 => LRESULT(0),
            WM_SIZING if !ptr.is_null() => {
                // SAFETY: `lparam` points to a valid RECT during WM_SIZING.
                let rect = unsafe { &mut *(lparam.0 as *mut RECT) };
                let ratio = unsafe { (*ptr).aspect_ratio };
                let Some((l, t, r, b)) = adjust_pip_sizing_rect(
                    wparam.0 as u32,
                    rect.left,
                    rect.top,
                    rect.right,
                    rect.bottom,
                    ratio,
                ) else {
                    return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
                };
                rect.left = l;
                rect.top = t;
                rect.right = r;
                rect.bottom = b;
                LRESULT(1)
            }
            WM_GETMINMAXINFO => {
                // SAFETY: `lparam` points to a valid MINMAXINFO during WM_GETMINMAXINFO.
                let info = unsafe { &mut *(lparam.0 as *mut MINMAXINFO) };
                info.ptMinTrackSize.x = PIP_MIN_WIDTH;
                info.ptMinTrackSize.y = PIP_MIN_HEIGHT;
                LRESULT(0)
            }
            WM_SIZE if !ptr.is_null() => {
                // SAFETY: valid callback pointer until WM_NCDESTROY.
                let cb = unsafe { Arc::clone(&(*ptr).on_resize) };
                cb();
                LRESULT(0)
            }
            WM_ACTIVATE if !ptr.is_null() => {
                if activate_gained_focus(wparam.0) {
                    // SAFETY: valid callback pointer until WM_NCDESTROY.
                    let cb = unsafe { Arc::clone(&(*ptr).on_focus) };
                    cb();
                }
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
            WM_ENTERSIZEMOVE if !ptr.is_null() => {
                // SAFETY: valid callback pointer until WM_NCDESTROY.
                let cb = unsafe { Arc::clone(&(*ptr).on_resize_started) };
                cb();
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
            WM_EXITSIZEMOVE if !ptr.is_null() => {
                // Upstream calls the original proc first, then syncs bounds, notifies the end and
                // requests keyboard focus (`player_bridge.cpp:2857-2910`).
                let result = unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
                // SAFETY: valid callback pointer until WM_NCDESTROY.
                let cb = unsafe { Arc::clone(&(*ptr).on_resize_ended) };
                cb();
                result
            }
            WM_CLOSE if !ptr.is_null() => {
                // SAFETY: valid callback pointer until WM_NCDESTROY.
                let cb = unsafe { Arc::clone(&(*ptr).on_close) };
                cb();
                LRESULT(0)
            }
            WM_NCDESTROY => {
                if !ptr.is_null() {
                    // SAFETY: take ownership back and drop once on window destruction.
                    unsafe {
                        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                        drop(Box::from_raw(ptr));
                    }
                }
                // SAFETY: default cleanup.
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
            _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        }
    }

    /// Live Win32 Picture-in-Picture host window. Must be created and destroyed on the UI thread.
    pub struct PipWindow {
        hwnd: AtomicIsize,
    }

    impl PipWindow {
        #[allow(clippy::too_many_arguments)]
        pub fn create(
            owner_hwnd: RawWindow,
            title: &str,
            aspect_ratio: f32,
            on_resize: Arc<dyn Fn() + Send + Sync>,
            on_focus: Arc<dyn Fn() + Send + Sync>,
            on_resize_started: Arc<dyn Fn() + Send + Sync>,
            on_resize_ended: Arc<dyn Fn() + Send + Sync>,
            on_close: Arc<dyn Fn() + Send + Sync>,
        ) -> Result<Self, PlatformError> {
            ensure_class_registered()?;
            let mut work = RECT {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1080,
            };
            if owner_hwnd != 0 {
                // SAFETY: MonitorFromWindow + GetMonitorInfoW on the owner HWND.
                unsafe {
                    let monitor =
                        MonitorFromWindow(HWND(owner_hwnd as *mut c_void), MONITOR_DEFAULTTONEAREST);
                    let mut info = MONITORINFO {
                        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                        ..Default::default()
                    };
                    if GetMonitorInfoW(monitor, &mut info).as_bool() {
                        work = info.rcWork;
                    }
                }
            }
            let scale = if owner_hwnd != 0 {
                // SAFETY: user32 GetDpiForWindow on a live owner HWND (0 falls back to 96 DPI).
                let dpi = unsafe { GetDpiForWindow(owner_hwnd as *mut c_void) };
                if dpi > 0 { f64::from(dpi) / 96.0 } else { 1.0 }
            } else {
                1.0
            };
            let (x, y, w, h) = compute_default_pip_bounds_scaled(
                work.left,
                work.top,
                work.right,
                work.bottom,
                aspect_ratio,
                scale,
            );
            let class_name = HSTRING::from(CLASS_NAME);
            let title_h = HSTRING::from(title);
            // SAFETY: creates a top-level borderless always-on-top resizable popup window.
            let created = unsafe {
                CreateWindowExW(
                    // Upstream JDialog(ownerWindow = null) has no toolwindow style: exstyle 0x8
                    // (TOPMOST only), so the PiP gets a taskbar button and an Alt+Tab entry.
                    WS_EX_TOPMOST,
                    PCWSTR(class_name.as_ptr()),
                    PCWSTR(title_h.as_ptr()),
                    WS_POPUP | WS_VISIBLE | WS_THICKFRAME | WS_CLIPCHILDREN,
                    x,
                    y,
                    w,
                    h,
                    None,
                    None,
                    None,
                    None,
                )
            }
            .map_err(|e| PlatformError::Os(format!("CreateWindowExW for PiP failed: {e}")))?;

            let callbacks = Box::new(WindowCallbacks {
                aspect_ratio,
                on_resize,
                on_resize_started,
                on_resize_ended,
                on_focus,
                on_close,
            });
            // SAFETY: stores callbacks for the lifetime of `created` (freed in WM_NCDESTROY).
            unsafe {
                SetWindowLongPtrW(created, GWLP_USERDATA, Box::into_raw(callbacks) as isize);
                let round = DWMWCP_ROUND;
                let _ = DwmSetWindowAttribute(
                    created,
                    DWMWA_WINDOW_CORNER_PREFERENCE,
                    (&raw const round).cast::<c_void>(),
                    std::mem::size_of_val(&round) as u32,
                );
                // Upstream `setWindowResizable(true)`: DWM frame extended by 1 px, dark grey border
                // and black caption (`player_bridge.cpp:2947-2955`).
                let margins = [1i32, 1, 1, 1];
                let _ = DwmExtendFrameIntoClientArea(created, &margins);
                let border_color = PIP_BORDER_COLORREF;
                let caption_color = PIP_CAPTION_COLORREF;
                let _ = DwmSetWindowAttribute(
                    created,
                    DWMWA_BORDER_COLOR,
                    (&raw const border_color).cast::<c_void>(),
                    std::mem::size_of::<u32>() as u32,
                );
                let _ = DwmSetWindowAttribute(
                    created,
                    DWMWA_CAPTION_COLOR,
                    (&raw const caption_color).cast::<c_void>(),
                    std::mem::size_of::<u32>() as u32,
                );
                let _ = SetWindowPos(
                    created,
                    None,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                );
                let _ = ShowWindow(created, SW_SHOW);
            }
            Ok(Self {
                hwnd: AtomicIsize::new(created.0 as isize),
            })
        }

        pub fn hwnd(&self) -> RawWindow {
            self.hwnd.load(Ordering::SeqCst)
        }

        /// `DesktopPlayerPictureInPicture.update`: a new media ratio locks future resizes and
        /// resizes the window, keeping its right edge (`desktopPipBoundsForAspectRatio`).
        pub fn set_aspect_ratio(&self, ratio: f32) {
            if !ratio.is_finite() || ratio <= 0.0 {
                return;
            }
            let raw = self.hwnd.load(Ordering::SeqCst);
            if raw == 0 {
                return;
            }
            let handle = HWND(raw as *mut c_void);
            // SAFETY: our own live window; the callbacks pointer stays valid until WM_NCDESTROY,
            // and the window procedure runs on this (UI) thread.
            unsafe {
                if !IsWindow(Some(handle)).as_bool() {
                    return;
                }
                let ptr = GetWindowLongPtrW(handle, GWLP_USERDATA) as *mut WindowCallbacks;
                if ptr.is_null() || (*ptr).aspect_ratio == ratio {
                    return;
                }
                (*ptr).aspect_ratio = ratio;
                let mut rect = RECT::default();
                if GetWindowRect(handle, &mut rect).is_ok() {
                    // SAFETY: GetDpiForWindow on our own live window.
                    let dpi = GetDpiForWindow(raw as *mut c_void);
                    let scale = if dpi > 0 { f64::from(dpi) / 96.0 } else { 1.0 };
                    let (x, y, w, h) = pip_bounds_for_aspect_ratio_scaled(
                        rect.left,
                        rect.top,
                        rect.right,
                        rect.bottom,
                        ratio,
                        scale,
                    );
                    let _ = SetWindowPos(handle, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
                }
            }
        }

        pub fn set_title(&self, title: &str) {
            let raw = self.hwnd.load(Ordering::SeqCst);
            if raw == 0 {
                return;
            }
            let handle = HWND(raw as *mut c_void);
            // SAFETY: valid HWND check before SetWindowTextW.
            unsafe {
                if IsWindow(Some(handle)).as_bool() {
                    let _ = SetWindowTextW(handle, &HSTRING::from(title));
                }
            }
        }

        pub fn close(&self) {
            let raw = self.hwnd.swap(0, Ordering::SeqCst);
            if raw == 0 {
                return;
            }
            let handle = HWND(raw as *mut c_void);
            // SAFETY: destroys our own PiP window if still alive.
            unsafe {
                if IsWindow(Some(handle)).as_bool() {
                    let _ = DestroyWindow(handle);
                }
            }
        }
    }

    impl Drop for PipWindow {
        fn drop(&mut self) {
            self.close();
        }
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use super::*;
    use block2::RcBlock;
    use dispatch2::{MainThreadBound, run_on_main};
    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, NSObjectProtocol, ProtocolObject};
    use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send};
    use objc2_app_kit::{
        NSBackingStoreType, NSColor, NSFloatingWindowLevel, NSScreen, NSView, NSWindow,
        NSWindowDidBecomeKeyNotification, NSWindowDidResizeNotification, NSWindowStyleMask,
        NSWindowWillCloseNotification,
    };
    use objc2_foundation::{NSNotification, NSNotificationCenter, NSRect, NSSize, NSString};
    use std::ptr::NonNull;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};

    struct PipWindowIvars;

    define_class!(
        // SAFETY: NSWindow has no additional subclassing requirements.
        #[unsafe(super(NSWindow))]
        #[thread_kind = MainThreadOnly]
        #[name = "NuvioPipWindow"]
        #[ivars = PipWindowIvars]
        struct PipPlayerWindow;

        impl PipPlayerWindow {
            #[unsafe(method_id(initWithContentRect:styleMask:backing:defer:))]
            unsafe fn init_with_content_rect(
                this: objc2::rc::Allocated<Self>,
                rect: NSRect,
                style: NSWindowStyleMask,
                backing: NSBackingStoreType,
                defer: bool,
            ) -> Retained<Self> {
                unsafe {
                    msg_send![
                        super(this.set_ivars(PipWindowIvars)),
                        initWithContentRect: rect,
                        styleMask: style,
                        backing: backing,
                        defer: defer
                    ]
                }
            }

            #[unsafe(method(canBecomeKeyWindow))]
            fn can_become_key_window(&self) -> bool {
                true
            }

            #[unsafe(method(canBecomeMainWindow))]
            fn can_become_main_window(&self) -> bool {
                false
            }
        }

        unsafe impl NSObjectProtocol for PipPlayerWindow {}
    );

    struct PipState {
        window: Retained<PipPlayerWindow>,
        view: Retained<NSView>,
        observers: Vec<Retained<ProtocolObject<dyn NSObjectProtocol>>>,
        closing: Arc<AtomicBool>,
    }

    pub struct PipWindow {
        state: Mutex<Option<MainThreadBound<PipState>>>,
    }

    impl PipWindow {
        #[allow(clippy::too_many_arguments)]
        pub fn create(
            owner_hwnd: RawWindow,
            title: &str,
            aspect_ratio: f32,
            on_resize: Arc<dyn Fn() + Send + Sync>,
            on_focus: Arc<dyn Fn() + Send + Sync>,
            _on_resize_started: Arc<dyn Fn() + Send + Sync>,
            _on_resize_ended: Arc<dyn Fn() + Send + Sync>,
            on_close: Arc<dyn Fn() + Send + Sync>,
        ) -> Result<Self, PlatformError> {
            let title = title.to_string();
            run_on_main(move |mtm| {
                if owner_hwnd == 0 {
                    return Err(PlatformError::InvalidWindow);
                }
                let ratio = if aspect_ratio.is_finite() && aspect_ratio > 0.0 {
                    aspect_ratio
                } else {
                    PIP_DEFAULT_ASPECT_RATIO
                };
                let owner_view = unsafe { &*(owner_hwnd as *const NSView) };
                let visible = owner_view
                    .window()
                    .and_then(|window| window.screen())
                    .or_else(|| NSScreen::mainScreen(mtm))
                    .map(|screen| screen.visibleFrame())
                    .ok_or(PlatformError::Unsupported)?;
                let (_, _, width, height) = pip_bounds_for_aspect_ratio(0, 0, PIP_DEFAULT_WIDTH, ratio);
                // Cocoa coordinates are bottom-up: bottom-right margin is minY + 24,
                // while the AWT helper's top-down y is converted by anchoring bottom.
                let x = visible.origin.x + visible.size.width - f64::from(width) - f64::from(PIP_MARGIN_PX);
                let y = visible.origin.y + f64::from(PIP_MARGIN_PX);
                let frame = NSRect::new(
                    objc2_foundation::NSPoint::new(x, y),
                    NSSize::new(width as f64, height as f64),
                );
                let allocated = PipPlayerWindow::alloc(mtm);
                let window: Retained<PipPlayerWindow> = unsafe {
                    msg_send![
                        allocated,
                        initWithContentRect: frame,
                        styleMask: NSWindowStyleMask::Borderless,
                        backing: NSBackingStoreType::Buffered,
                        defer: false
                    ]
                };
                let view = NSView::initWithFrame(
                    NSView::alloc(mtm),
                    NSRect::new(
                        objc2_foundation::NSPoint::new(0.0, 0.0),
                        NSSize::new(width as f64, height as f64),
                    ),
                );
                window.setContentView(Some(&view));
                window.setTitle(&NSString::from_str(&title));
                window.setLevel(NSFloatingWindowLevel);
                let black = NSColor::blackColor();
                window.setBackgroundColor(Some(&black));
                window.setContentMinSize(NSSize::new(PIP_MIN_WIDTH as f64, PIP_MIN_HEIGHT as f64));
                window.setContentAspectRatio(NSSize::new(f64::from(ratio), 1.0));
                window.makeKeyAndOrderFront(None);
                let closing = Arc::new(AtomicBool::new(false));
                let center = NSNotificationCenter::defaultCenter();
                let object = unsafe { &*(Retained::as_ptr(&window) as *const NSWindow as *const AnyObject) };
                let mut observers = Vec::new();
                let resize_callback = Arc::clone(&on_resize);
                let resize: RcBlock<dyn Fn(NonNull<NSNotification>)> =
                    RcBlock::new(move |_note: NonNull<NSNotification>| {
                        resize_callback();
                    });
                let token = unsafe {
                    center.addObserverForName_object_queue_usingBlock(
                        Some(NSWindowDidResizeNotification),
                        Some(object),
                        None,
                        &resize,
                    )
                };
                observers.push(token);
                let focus_callback = Arc::clone(&on_focus);
                let focus: RcBlock<dyn Fn(NonNull<NSNotification>)> =
                    RcBlock::new(move |_note: NonNull<NSNotification>| {
                        focus_callback();
                    });
                let token = unsafe {
                    center.addObserverForName_object_queue_usingBlock(
                        Some(NSWindowDidBecomeKeyNotification),
                        Some(object),
                        None,
                        &focus,
                    )
                };
                observers.push(token);
                let closing_for_close = Arc::clone(&closing);
                let close_callback = Arc::clone(&on_close);
                let close: RcBlock<dyn Fn(NonNull<NSNotification>)> =
                    RcBlock::new(move |_note: NonNull<NSNotification>| {
                        if !closing_for_close.swap(true, Ordering::SeqCst) {
                            close_callback();
                        }
                    });
                let token = unsafe {
                    center.addObserverForName_object_queue_usingBlock(
                        Some(NSWindowWillCloseNotification),
                        Some(object),
                        None,
                        &close,
                    )
                };
                observers.push(token);
                Ok(Self {
                    state: Mutex::new(Some(MainThreadBound::new(
                        PipState {
                            window,
                            view,
                            observers,
                            closing,
                        },
                        mtm,
                    ))),
                })
            })
        }

        pub fn hwnd(&self) -> RawWindow {
            let Some(mtm) = MainThreadMarker::new() else {
                return 0;
            };
            let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            guard
                .as_ref()
                .map_or(0, |bound| Retained::as_ptr(&bound.get(mtm).view) as RawWindow)
        }

        pub fn set_aspect_ratio(&self, ratio: f32) {
            if !ratio.is_finite() || ratio <= 0.0 {
                return;
            }
            run_on_main(|mtm| {
                let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
                let Some(state) = guard.as_ref().map(|bound| bound.get(mtm)) else {
                    return;
                };
                let frame = state.window.frame();
                let new_width = frame
                    .size
                    .width
                    .max(PIP_MIN_WIDTH as f64)
                    .max((PIP_MIN_HEIGHT as f64 * f64::from(ratio)).ceil());
                let new_height = ((new_width as f32) / ratio).round().max(PIP_MIN_HEIGHT as f32) as f64;
                let new_x = frame.origin.x + frame.size.width - new_width;
                let new_y = frame.origin.y + frame.size.height - new_height;
                state
                    .window
                    .setContentAspectRatio(NSSize::new(f64::from(ratio), 1.0));
                state.window.setFrame_display(
                    NSRect::new(
                        objc2_foundation::NSPoint::new(new_x, new_y),
                        NSSize::new(new_width, new_height),
                    ),
                    true,
                );
            });
        }

        pub fn set_title(&self, title: &str) {
            let title = title.to_string();
            run_on_main(move |mtm| {
                let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(state) = guard.as_ref().map(|bound| bound.get(mtm)) {
                    state.window.setTitle(&NSString::from_str(&title));
                }
            });
        }

        pub fn close(&self) {
            run_on_main(|mtm| {
                let Some(state) = self
                    .state
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .take()
                    .map(|bound| bound.into_inner(mtm))
                else {
                    return;
                };
                state.closing.store(true, Ordering::SeqCst);
                let center = NSNotificationCenter::defaultCenter();
                for token in &state.observers {
                    let any: &AnyObject = unsafe { &*(Retained::as_ptr(token) as *const AnyObject) };
                    unsafe { center.removeObserver(any) };
                }
                state.window.orderOut(None);
                state.window.close();
            });
        }
    }
}

#[cfg(target_os = "linux")]
#[path = "linux_pip.rs"]
mod imp;

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
mod imp {
    use super::*;

    pub struct PipWindow;

    impl PipWindow {
        #[allow(clippy::too_many_arguments)]
        pub fn create(
            _owner_hwnd: RawWindow,
            _title: &str,
            _aspect_ratio: f32,
            _on_resize: Arc<dyn Fn() + Send + Sync>,
            _on_focus: Arc<dyn Fn() + Send + Sync>,
            _on_resize_started: Arc<dyn Fn() + Send + Sync>,
            _on_resize_ended: Arc<dyn Fn() + Send + Sync>,
            _on_close: Arc<dyn Fn() + Send + Sync>,
        ) -> Result<Self, PlatformError> {
            Err(PlatformError::Unsupported)
        }

        pub fn hwnd(&self) -> RawWindow {
            0
        }

        pub fn set_aspect_ratio(&self, _ratio: f32) {}

        pub fn set_title(&self, _title: &str) {}

        pub fn close(&self) {}
    }
}

pub use imp::PipWindow;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pip_keeps_fullscreen_where_it_can_stay_above() {
        // PIP-09 on Windows, macOS and X11: the main window stays fullscreen behind the PiP.
        let kept = PipFullscreen::on_enter(true, true);
        assert!(!kept.leaves_fullscreen());
        assert!(kept.logical_fullscreen(true));
        assert!(!kept.restore_on_exit(true));
        // A windowed main window is never touched.
        for stays_above in [true, false] {
            let windowed = PipFullscreen::on_enter(false, stays_above);
            assert!(!windowed.leaves_fullscreen());
            assert!(!windowed.logical_fullscreen(false));
            assert!(!windowed.restore_on_exit(false));
        }
        assert_eq!(PipFullscreen::default(), PipFullscreen::on_enter(false, false));
    }

    #[test]
    fn on_wayland_pip_leaves_fullscreen_and_restores_it() {
        // RLX-02: native Wayland cannot keep the PiP above a fullscreen library.
        let left = PipFullscreen::on_enter(true, false);
        assert!(left.leaves_fullscreen());
        // While PiP is open the library is windowed, but the HUD, `was_fullscreen` and a
        // fullscreen toggle still see the fullscreen state PIP-09 keeps elsewhere.
        assert!(left.logical_fullscreen(false));
        assert!(left.restore_on_exit(false));
        // The user made the library fullscreen again meanwhile: nothing to restore.
        assert!(!left.restore_on_exit(true));
    }

    #[test]
    fn only_native_wayland_counts_as_wayland() {
        assert!(is_wayland_display_type("GdkWaylandDisplay"));
        // XWayland and plain X11 sessions report the X11 display.
        for other in ["GdkX11Display", "GdkBroadwayDisplay", "GdkDisplay", ""] {
            assert!(!is_wayland_display_type(other), "{other}");
        }
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn pip_stays_above_fullscreen_off_linux() {
        assert!(stays_above_fullscreen_owner(0));
        assert!(stays_above_fullscreen_owner(1));
    }

    #[test]
    fn default_pip_bounds_anchor_bottom_right_with_margin() {
        let (x, y, w, h) = compute_default_pip_bounds(0, 0, 1920, 1080, 16.0 / 9.0);
        assert_eq!((w, h), (480, 270));
        assert_eq!((x, y), (1920 - 480 - 24, 1080 - 270 - 24));
    }

    #[test]
    fn scaled_default_bounds_match_the_upstream_awt_measurement() {
        assert_eq!(
            compute_default_pip_bounds_scaled(0, 0, 1920, 1128, 16.0 / 9.0, 1.5),
            (1164, 687, 720, 405)
        );
        assert_eq!(
            compute_default_pip_bounds_scaled(0, 0, 1920, 1080, 16.0 / 9.0, 1.0),
            (1416, 786, 480, 270)
        );
        assert_eq!(
            compute_default_pip_bounds_scaled(0, 0, 1920, 1080, 16.0 / 9.0, 0.0),
            (1416, 786, 480, 270)
        );
    }

    #[test]
    fn scaled_aspect_ratio_uses_logical_minimums_and_physical_units() {
        // 480 px physical at 150 % is 320 logical px; ceil(180 * 16/9f) is 321 in f32 like
        // upstream, so the minimum ratio size is 321x181 logical = 482x272 physical.
        assert_eq!(
            pip_bounds_for_aspect_ratio_scaled(100, 50, 580, 320, 16.0 / 9.0, 1.5),
            (98, 50, 482, 272)
        );
        // 720 px physical = 480 logical wide -> 480x270 logical = 720x405 physical.
        assert_eq!(
            pip_bounds_for_aspect_ratio_scaled(100, 50, 820, 320, 16.0 / 9.0, 1.5),
            (100, 50, 720, 405)
        );
    }

    #[test]
    fn pip_frame_uses_the_upstream_border_and_caption_colors() {
        assert_eq!(PIP_BORDER_COLORREF, 0x0041_4141);
        assert_eq!(PIP_CAPTION_COLORREF, 0);
    }

    #[test]
    fn pip_focus_callback_matches_wm_activate() {
        // `DesktopPlayerPipWindow.windowGainedFocus` -> `requestKeyboardFocus` (`PipWindow.kt:44-48`,
        // `PiP.kt:113`): active WA_ACTIVE/WA_CLICKACTIVE (1/2), not WA_INACTIVE (0).
        assert!(!activate_gained_focus(0));
        assert!(activate_gained_focus(1));
        assert!(activate_gained_focus(2));
    }

    /// `DesktopPlayerPipSizingTest.window follows media ratio while retaining its right edge`.
    #[test]
    fn window_follows_media_ratio_while_retaining_its_right_edge() {
        assert_eq!(
            pip_bounds_for_aspect_ratio(100, 50, 480, 1920.0 / 804.0),
            (100, 50, 480, 201)
        );
        assert_eq!(
            pip_bounds_for_aspect_ratio(100, 50, 480, 9.0 / 16.0),
            (100, 50, 480, 853)
        );
        assert_eq!(pip_bounds_for_aspect_ratio(100, 50, 480, 3.0), (40, 50, 540, 180));
    }

    #[test]
    fn sizing_rect_follows_the_native_bridge() {
        // Right edge to 640 wide -> 360 tall.
        assert_eq!(
            adjust_pip_sizing_rect(2, 100, 100, 740, 300, 16.0 / 9.0),
            Some((100, 100, 740, 460))
        );
        // Below the minimum clamps to 320x180.
        let (l, t, r, b) = adjust_pip_sizing_rect(2, 100, 100, 200, 150, 16.0 / 9.0).unwrap();
        assert_eq!((r - l, b - t), (320, 180));
        // A wide drag on the bottom-right corner follows the width.
        assert_eq!(
            adjust_pip_sizing_rect(8, 0, 0, 800, 300, 16.0 / 9.0),
            Some((0, 0, 800, 450))
        );
        // The top-left corner keeps the bottom-right anchor.
        assert_eq!(
            adjust_pip_sizing_rect(4, 0, 0, 400, 400, 16.0 / 9.0),
            Some((400 - 711, 0, 400, 400))
        );
        assert_eq!(adjust_pip_sizing_rect(9, 0, 0, 400, 400, 16.0 / 9.0), None);
    }
}
