//! Windows implementation: DWM dark chrome, borderless fullscreen and a size/move hook.
//!
//! Ported from `applyDwmWindowChrome`, `reapplyDwmWindowChrome` and `setBorderlessFullscreen`
//! in NuvioDesktop `windows/player_bridge.cpp` (`upstream/Dev` @ `3bc13a527`).

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{Mutex, PoisonError};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DWMWINDOWATTRIBUTE, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    BLACK_BRUSH, GetMonitorInfoW, GetStockObject, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
    RDW_ALLCHILDREN, RDW_ERASE, RDW_FRAME, RDW_INVALIDATE, RDW_UPDATENOW, RedrawWindow,
};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    GCLP_HBRBACKGROUND, GWL_EXSTYLE, GWL_STYLE, GetWindowLongPtrW, GetWindowPlacement, HWND_TOP, IsIconic,
    IsWindow, IsZoomed, SW_MAXIMIZE, SW_RESTORE, SW_SHOWMAXIMIZED, SW_SHOWNORMAL, SWP_FRAMECHANGED,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOREDRAW, SWP_NOSIZE, SWP_NOZORDER, SendMessageW,
    SetClassLongPtrW, SetWindowLongPtrW, SetWindowPlacement, SetWindowPos, ShowWindow, WINDOWPLACEMENT,
    WM_ENTERSIZEMOVE, WM_EXITSIZEMOVE, WM_NCDESTROY, WM_SETREDRAW, WM_SIZE, WS_CAPTION, WS_EX_CLIENTEDGE,
    WS_EX_DLGMODALFRAME, WS_EX_STATICEDGE, WS_EX_WINDOWEDGE, WS_THICKFRAME,
};

use crate::{PlatformError, RawWindow, SizeMoveEvent, WindowChromeColors, colorref};

/// Pre-Windows 10 20H1 attribute id for immersive dark mode.
const DWMWA_USE_IMMERSIVE_DARK_MODE_LEGACY: DWMWINDOWATTRIBUTE = DWMWINDOWATTRIBUTE(19);

#[derive(Clone, Copy)]
struct SavedWindowState {
    style: isize,
    ex_style: isize,
    placement: WINDOWPLACEMENT,
}

// SAFETY: WINDOWPLACEMENT only contains plain integers/points/rects.
unsafe impl Send for SavedWindowState {}

static FULLSCREEN_STATES: Mutex<Option<HashMap<RawWindow, SavedWindowState>>> = Mutex::new(None);
static CHROME_COLORS: Mutex<Option<HashMap<RawWindow, WindowChromeColors>>> = Mutex::new(None);

fn hwnd(window: RawWindow) -> HWND {
    HWND(window as *mut c_void)
}

fn is_window(window: RawWindow) -> bool {
    // SAFETY: IsWindow accepts any value and only reports whether it is a live window.
    window != 0 && unsafe { IsWindow(Some(hwnd(window))) }.as_bool()
}

fn set_dwm_u32(window: HWND, attribute: DWMWINDOWATTRIBUTE, value: u32) -> windows::core::Result<()> {
    // SAFETY: the pointer refers to a live u32 for the duration of the call.
    unsafe {
        DwmSetWindowAttribute(
            window,
            attribute,
            (&value as *const u32).cast(),
            std::mem::size_of::<u32>() as u32,
        )
    }
}

/// Applies Nuvio's DWM title bar colours and remembers them so they can be restored after
/// leaving borderless fullscreen (re-adding `WS_CAPTION` otherwise flashes a white title bar).
/// The window class background brush is also switched to black so erased regions never
/// flash white before the WebView repaints.
pub fn apply_window_chrome(window: RawWindow, colors: &WindowChromeColors) -> Result<(), PlatformError> {
    if !is_window(window) {
        return Err(PlatformError::InvalidWindow);
    }
    apply_chrome_attributes(window, colors);
    CHROME_COLORS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get_or_insert_with(HashMap::new)
        .insert(window, *colors);
    // SAFETY: valid window; the stock brush never needs to be freed.
    unsafe {
        let brush = GetStockObject(BLACK_BRUSH);
        SetClassLongPtrW(hwnd(window), GCLP_HBRBACKGROUND, brush.0 as isize);
    }
    Ok(())
}

fn apply_chrome_attributes(window: RawWindow, colors: &WindowChromeColors) {
    let handle = hwnd(window);
    let dark = u32::from(colors.dark_mode);
    if set_dwm_u32(handle, DWMWA_USE_IMMERSIVE_DARK_MODE, dark).is_err() {
        let _ = set_dwm_u32(handle, DWMWA_USE_IMMERSIVE_DARK_MODE_LEGACY, dark);
    }
    // Caption/border/text colours need Windows 11; failures on Windows 10 are expected.
    let _ = set_dwm_u32(handle, DWMWA_CAPTION_COLOR, colorref(colors.caption));
    let _ = set_dwm_u32(handle, DWMWA_BORDER_COLOR, colorref(colors.border));
    let _ = set_dwm_u32(handle, DWMWA_TEXT_COLOR, colorref(colors.text));
}

/// Re-applies the chrome colours previously set with [`apply_window_chrome`].
pub fn reapply_window_chrome(window: RawWindow) {
    if !is_window(window) {
        return;
    }
    let colors = CHROME_COLORS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .and_then(|map| map.get(&window).copied());
    if let Some(colors) = colors {
        apply_chrome_attributes(window, &colors);
    }
}

/// Whether the window is currently in Nuvio's borderless fullscreen mode.
pub fn is_borderless_fullscreen(window: RawWindow) -> bool {
    FULLSCREEN_STATES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .is_some_and(|map| map.contains_key(&window))
}

/// Toggles borderless fullscreen and returns the new state.
pub fn toggle_borderless_fullscreen(window: RawWindow) -> Result<bool, PlatformError> {
    let target = !is_borderless_fullscreen(window);
    set_borderless_fullscreen(window, target)
}

fn monitor_rect(window: HWND) -> Option<RECT> {
    // SAFETY: valid window; MONITORINFO is initialised with its size.
    unsafe {
        let monitor = MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST);
        if monitor.is_invalid() {
            return None;
        }
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(monitor, &mut info).as_bool() {
            return None;
        }
        let rect = info.rcMonitor;
        (rect.right > rect.left && rect.bottom > rect.top).then_some(rect)
    }
}

/// Enters or leaves borderless fullscreen (saves/restores `WINDOWPLACEMENT` and styles).
/// Returns the resulting state. Leaving always restores the DWM chrome before the placement
/// change so the restored caption never flashes white.
pub fn set_borderless_fullscreen(window: RawWindow, fullscreen: bool) -> Result<bool, PlatformError> {
    if !is_window(window) {
        return Err(PlatformError::InvalidWindow);
    }
    let handle = hwnd(window);
    if fullscreen {
        enter_fullscreen(window, handle);
        Ok(true)
    } else {
        leave_fullscreen(window, handle);
        Ok(false)
    }
}

fn enter_fullscreen(window: RawWindow, handle: HWND) {
    {
        let mut states = FULLSCREEN_STATES.lock().unwrap_or_else(PoisonError::into_inner);
        // Only the first entry captures the framed state; re-entering keeps it.
        states
            .get_or_insert_with(HashMap::new)
            .entry(window)
            .or_insert_with(|| {
                let mut placement = WINDOWPLACEMENT {
                    length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
                    ..Default::default()
                };
                // SAFETY: valid window and initialised placement struct.
                unsafe {
                    let _ = GetWindowPlacement(handle, &mut placement);
                    SavedWindowState {
                        style: GetWindowLongPtrW(handle, GWL_STYLE),
                        ex_style: GetWindowLongPtrW(handle, GWL_EXSTYLE),
                        placement,
                    }
                }
            });
    }

    let Some(rect) = monitor_rect(handle) else {
        return;
    };
    let width = rect.right - rect.left;
    let height = rect.bottom - rect.top;

    // SAFETY: valid window; all calls only change this window's styles and position.
    unsafe {
        if IsIconic(handle).as_bool() || IsZoomed(handle).as_bool() {
            let _ = ShowWindow(handle, SW_RESTORE);
        }

        // Suppress painting for the whole transition and draw once at the end; intermediate
        // frames at the old framed size are what shows as a flash on the way in.
        SendMessageW(handle, WM_SETREDRAW, Some(WPARAM(0)), Some(LPARAM(0)));

        let mut style = GetWindowLongPtrW(handle, GWL_STYLE);
        let mut ex_style = GetWindowLongPtrW(handle, GWL_EXSTYLE);
        style &= !((WS_CAPTION.0 | WS_THICKFRAME.0) as isize);
        ex_style &= !((WS_EX_DLGMODALFRAME.0 | WS_EX_WINDOWEDGE.0 | WS_EX_CLIENTEDGE.0 | WS_EX_STATICEDGE.0)
            as isize);
        SetWindowLongPtrW(handle, GWL_STYLE, style);
        SetWindowLongPtrW(handle, GWL_EXSTYLE, ex_style);

        let _ = SetWindowPos(
            handle,
            Some(HWND_TOP),
            rect.left,
            rect.top,
            width,
            height,
            SWP_FRAMECHANGED | SWP_NOOWNERZORDER | SWP_NOACTIVATE | SWP_NOREDRAW,
        );
        // Removing the frame changes client insets but not the outer rect when the window was
        // maximized; nudge the size by 1px so the toolkit recomputes insets and relayouts.
        let nudge =
            SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_FRAMECHANGED | SWP_NOREDRAW;
        let _ = SetWindowPos(handle, None, 0, 0, width, height - 1, nudge);
        let _ = SetWindowPos(handle, None, 0, 0, width, height, nudge);

        SendMessageW(handle, WM_SETREDRAW, Some(WPARAM(1)), Some(LPARAM(0)));
    }
    reapply_window_chrome(window);
    // SAFETY: valid window.
    unsafe {
        let _ = RedrawWindow(
            Some(handle),
            None,
            None,
            RDW_FRAME | RDW_INVALIDATE | RDW_ERASE | RDW_UPDATENOW | RDW_ALLCHILDREN,
        );
    }
}

fn leave_fullscreen(window: RawWindow, handle: HWND) {
    let saved = FULLSCREEN_STATES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_mut()
        .and_then(|map| map.remove(&window));
    let Some(mut saved) = saved else {
        return;
    };

    // SAFETY: valid window; restores the styles captured when entering fullscreen.
    unsafe {
        SetWindowLongPtrW(handle, GWL_STYLE, saved.style);
        SetWindowLongPtrW(handle, GWL_EXSTYLE, saved.ex_style);
        let _ = SetWindowPos(
            handle,
            None,
            0,
            0,
            0,
            0,
            SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_NOACTIVATE,
        );
    }

    // Re-adding the caption re-exposes a default (white) title bar: restore the dark chrome and
    // force a non-client redraw before the placement change.
    reapply_window_chrome(window);
    // SAFETY: valid window and placement captured from GetWindowPlacement.
    unsafe {
        let _ = RedrawWindow(
            Some(handle),
            None,
            None,
            RDW_FRAME | RDW_INVALIDATE | RDW_UPDATENOW,
        );
        saved.placement.length = std::mem::size_of::<WINDOWPLACEMENT>() as u32;
        if saved.placement.showCmd == SW_SHOWMAXIMIZED.0 as u32 {
            let mut normal = saved.placement;
            normal.showCmd = SW_SHOWNORMAL.0 as u32;
            let _ = SetWindowPlacement(handle, &normal);
            let _ = ShowWindow(handle, SW_MAXIMIZE);
        } else {
            let _ = SetWindowPlacement(handle, &saved.placement);
        }
    }
}

type SizeMoveCallback = Box<dyn Fn(SizeMoveEvent) + Send + Sync + 'static>;

const SIZE_MOVE_SUBCLASS_ID: usize = 0x4E55_5649; // "NUVI"

/// Installs a comctl32 subclass on `window` that reports interactive size/move start/end and
/// client size changes. Must be called on the thread that owns `window` (the UI thread);
/// the hook removes itself when the window is destroyed.
pub fn install_size_move_hook(
    window: RawWindow,
    callback: impl Fn(SizeMoveEvent) + Send + Sync + 'static,
) -> Result<(), PlatformError> {
    if !is_window(window) {
        return Err(PlatformError::InvalidWindow);
    }
    let boxed: Box<SizeMoveCallback> = Box::new(Box::new(callback));
    let data = Box::into_raw(boxed) as usize;
    // SAFETY: `data` stays alive until WM_NCDESTROY, where it is reclaimed exactly once.
    let installed = unsafe {
        SetWindowSubclass(
            hwnd(window),
            Some(size_move_subclass_proc),
            SIZE_MOVE_SUBCLASS_ID,
            data,
        )
    };
    if installed.as_bool() {
        Ok(())
    } else {
        // SAFETY: the subclass was not installed, so nobody else owns `data`.
        drop(unsafe { Box::from_raw(data as *mut SizeMoveCallback) });
        Err(PlatformError::Os(
            "SetWindowSubclass failed (wrong thread?)".into(),
        ))
    }
}

unsafe extern "system" fn size_move_subclass_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    data: usize,
) -> LRESULT {
    // SAFETY: `data` was produced by `install_size_move_hook` and is only freed below.
    let callback = unsafe { &*(data as *const SizeMoveCallback) };
    match message {
        WM_ENTERSIZEMOVE => callback(SizeMoveEvent::Started),
        WM_EXITSIZEMOVE => callback(SizeMoveEvent::Ended),
        WM_SIZE => {
            let width = (lparam.0 & 0xFFFF) as u32;
            let height = ((lparam.0 >> 16) & 0xFFFF) as u32;
            if width > 0 && height > 0 {
                callback(SizeMoveEvent::Resized { width, height });
            }
        }
        WM_NCDESTROY => {
            // SAFETY: removing our own subclass on the owning thread, then freeing its data once.
            unsafe {
                let _ = RemoveWindowSubclass(window, Some(size_move_subclass_proc), SIZE_MOVE_SUBCLASS_ID);
                drop(Box::from_raw(data as *mut SizeMoveCallback));
            }
            // SAFETY: forwarding to the next handler in the subclass chain.
            return unsafe { DefSubclassProc(window, message, wparam, lparam) };
        }
        _ => {}
    }
    // SAFETY: forwarding to the next handler in the subclass chain.
    unsafe { DefSubclassProc(window, message, wparam, lparam) }
}

/// `GetUserDefaultLocaleName` (what the JVM's default locale reads on Windows).
pub(crate) fn user_default_locale() -> Option<String> {
    let mut buffer = [0u16; 85];
    // SAFETY: the buffer holds LOCALE_NAME_MAX_LENGTH (85) UTF-16 units.
    let length = unsafe { ::windows::Win32::Globalization::GetUserDefaultLocaleName(&mut buffer) };
    let length = usize::try_from(length).ok()?.checked_sub(1)?;
    let tag = String::from_utf16_lossy(&buffer[..length]);
    (!tag.is_empty()).then_some(tag)
}
