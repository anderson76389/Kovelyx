//! PiP visual audit (2026-12-17). Opens the port's real
//! Win32 PiP window (`nuvio_platform::pip::PipWindow`) in a per-monitor-v2 DPI-aware process, as
//! tao makes the app (`tao-0.38.0/src/platform_impl/windows/dpi.rs:26`), and measures it. A second
//! window rebuilds the upstream native frame (`player_bridge.cpp:2931-2969` @ 9419c682c:
//! `WS_THICKFRAME`, `DwmExtendFrameIntoClientArea(1,1,1,1)`, round corners, border RGB(65,65,65),
//! caption black) at the size AWT gives `Rectangle(480, 270)` on this monitor (logical units ×
//! scale, measured with `tools/audit-pip/AuditPipJDialogProbe.java`). Both are captured from the
//! screen over a white backdrop.
//!
//! Run (opens windows for ~3 s):
//!   set AUDIT_PIP_OUT=<dir> && cargo test -p nuvio-platform --test audit_pip_window -- --ignored --nocapture
#![cfg(windows)]

use std::ffi::c_void;
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
    DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLACK_BRUSH, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits, GetMonitorInfoW, GetStockObject, HBRUSH,
    MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow, ReleaseDC, SRCCOPY, SelectObject, WHITE_BRUSH,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GW_OWNER, GWL_EXSTYLE, GWL_STYLE,
    GetWindow, GetWindowLongPtrW, GetWindowRect, MSG, PM_REMOVE, PeekMessageW, RegisterClassW,
    SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos, TranslateMessage,
    WINDOW_EX_STYLE, WM_NCCALCSIZE, WNDCLASSW, WS_CLIPCHILDREN, WS_EX_TOPMOST, WS_POPUP, WS_THICKFRAME,
    WS_VISIBLE,
};
use windows::core::{HSTRING, PCWSTR};

#[link(name = "user32")]
unsafe extern "system" {
    fn SetProcessDpiAwarenessContext(value: isize) -> i32;
    fn GetDpiForWindow(hwnd: *mut c_void) -> u32;
}

#[link(name = "dwmapi")]
unsafe extern "system" {
    fn DwmExtendFrameIntoClientArea(hwnd: *mut c_void, margins: *const [i32; 4]) -> i32;
}

const PMV2: isize = -4;
const WS_EX_TOOLWINDOW_BIT: isize = 0x80;

fn pump(duration: Duration) {
    let end = Instant::now() + duration;
    let mut msg = MSG::default();
    while Instant::now() < end {
        // SAFETY: standard message pump on the thread that owns the test windows.
        unsafe {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

unsafe extern "system" fn plain_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// `pipWindowSubclassProc`'s `WM_NCCALCSIZE` (`player_bridge.cpp:2716-2718`): no non-client area.
unsafe extern "system" fn upstream_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_NCCALCSIZE {
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn register(name: &str, proc_: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT, white: bool) {
    let class = HSTRING::from(name);
    // SAFETY: stock brushes; class name outlives the call (RegisterClassW copies it).
    unsafe {
        let brush = HBRUSH(GetStockObject(if white { WHITE_BRUSH } else { BLACK_BRUSH }).0);
        let wc = WNDCLASSW {
            lpfnWndProc: Some(proc_),
            lpszClassName: PCWSTR(class.as_ptr()),
            hbrBackground: brush,
            ..Default::default()
        };
        RegisterClassW(&wc);
    }
}

fn create(class: &str, ex: WINDOW_EX_STYLE, x: i32, y: i32, w: i32, h: i32, extra: u32) -> HWND {
    let class = HSTRING::from(class);
    // SAFETY: plain top-level popup of a registered class.
    unsafe {
        CreateWindowExW(
            ex,
            PCWSTR(class.as_ptr()),
            PCWSTR(class.as_ptr()),
            WS_POPUP | WS_VISIBLE | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(extra),
            x,
            y,
            w,
            h,
            None,
            None,
            None,
            None,
        )
        .expect("CreateWindowExW")
    }
}

fn rect_of(hwnd: HWND) -> RECT {
    let mut rect = RECT::default();
    // SAFETY: live window.
    unsafe { GetWindowRect(hwnd, &mut rect).expect("GetWindowRect") };
    rect
}

fn work_area(hwnd: HWND) -> RECT {
    // SAFETY: monitor of a live window.
    unsafe {
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        assert!(GetMonitorInfoW(monitor, &mut info).as_bool());
        info.rcWork
    }
}

/// Screen capture of `(x, y, w, h)` as top-down BGRA rows.
fn capture(x: i32, y: i32, w: i32, h: i32) -> Vec<u8> {
    // SAFETY: GDI screen capture into our own DIB.
    unsafe {
        let screen = GetDC(None);
        let mem = CreateCompatibleDC(Some(screen));
        let bitmap = CreateCompatibleBitmap(screen, w, h);
        let old = SelectObject(mem, bitmap.into());
        BitBlt(mem, 0, 0, w, h, Some(screen), x, y, SRCCOPY).expect("BitBlt");
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut pixels = vec![0u8; (w * h * 4) as usize];
        GetDIBits(
            mem,
            bitmap,
            0,
            h as u32,
            Some(pixels.as_mut_ptr().cast()),
            &mut info,
            DIB_RGB_COLORS,
        );
        SelectObject(mem, old);
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen);
        pixels
    }
}

fn save_bmp(path: &std::path::Path, w: i32, h: i32, bgra: &[u8]) {
    let row = (w * 3 + 3) & !3;
    let size = 54 + row * h;
    let mut out = Vec::with_capacity(size as usize);
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&(size as u32).to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&54u32.to_le_bytes());
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&w.to_le_bytes());
    out.extend_from_slice(&h.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&24u16.to_le_bytes());
    out.extend_from_slice(&[0; 24]);
    for y in (0..h).rev() {
        let start = out.len();
        for x in 0..w {
            let i = ((y * w + x) * 4) as usize;
            out.extend_from_slice(&bgra[i..i + 3]);
        }
        out.resize(start + row as usize, 0);
    }
    std::fs::write(path, out).expect("write bmp");
}

fn pixel(bgra: &[u8], w: i32, x: i32, y: i32) -> (u8, u8, u8) {
    let i = ((y * w + x) * 4) as usize;
    (bgra[i + 2], bgra[i + 1], bgra[i])
}

fn describe(label: &str, hwnd: HWND) -> (RECT, u32, isize, isize) {
    let rect = rect_of(hwnd);
    // SAFETY: live window queries.
    let (dpi, style, ex, owner) = unsafe {
        (
            GetDpiForWindow(hwnd.0),
            GetWindowLongPtrW(hwnd, GWL_STYLE),
            GetWindowLongPtrW(hwnd, GWL_EXSTYLE),
            GetWindow(hwnd, GW_OWNER).map(|o| o.0 as isize).unwrap_or(0),
        )
    };
    println!(
        "{label}: rect=({},{},{},{}) size={}x{} dpi={dpi} style=0x{style:X} exstyle=0x{ex:X} toolwindow={} owner=0x{owner:X}",
        rect.left,
        rect.top,
        rect.right,
        rect.bottom,
        rect.right - rect.left,
        rect.bottom - rect.top,
        ex & WS_EX_TOOLWINDOW_BIT != 0,
    );
    (rect, dpi, style, ex)
}

/// Shadow probe: the darkest channel average of a strip `gap..gap+4` px outside the window's
/// right and bottom edges, against the white backdrop (255 = no shadow).
fn shadow_strip(bgra: &[u8], w: i32, ox: i32, oy: i32, rect: RECT) -> (f32, f32) {
    let mid_y = (rect.top + rect.bottom) / 2 - oy;
    let mid_x = (rect.left + rect.right) / 2 - ox;
    let mut right = 0f32;
    let mut bottom = 0f32;
    for d in 2..6 {
        let (r, g, b) = pixel(bgra, w, rect.right - ox + d, mid_y);
        right += f32::from(r.min(g).min(b));
        let (r, g, b) = pixel(bgra, w, mid_x, rect.bottom - oy + d);
        bottom += f32::from(r.min(g).min(b));
    }
    (right / 4.0, bottom / 4.0)
}

#[test]
#[ignore = "opens real windows on the desktop; run with --ignored"]
fn pip_window_live_geometry_frame_and_taskbar() {
    // SAFETY: same process-wide awareness tao sets for the app.
    unsafe { SetProcessDpiAwarenessContext(PMV2) };
    register("AuditPipBackdrop", plain_proc, true);
    register("AuditPipUpstreamFrame", upstream_proc, false);

    // White owner/backdrop on the primary monitor, like the main Nuvio window behind PiP.
    let probe = create("AuditPipBackdrop", WINDOW_EX_STYLE(0), 0, 0, 10, 10, 0);
    let work = work_area(probe);
    // SAFETY: own window.
    unsafe { DestroyWindow(probe).unwrap() };
    let backdrop_w = 1000.min(work.right - work.left);
    let backdrop_h = 640.min(work.bottom - work.top);
    let bx = work.right - backdrop_w;
    let by = work.bottom - backdrop_h;
    let backdrop = create(
        "AuditPipBackdrop",
        WINDOW_EX_STYLE(0),
        bx,
        by,
        backdrop_w,
        backdrop_h,
        0,
    );
    // SAFETY: own window.
    let scale = f64::from(unsafe { GetDpiForWindow(backdrop.0) }) / 96.0;
    println!(
        "monitor work area (physical) = ({},{},{},{}), scale = {scale}",
        work.left, work.top, work.right, work.bottom
    );
    pump(Duration::from_millis(400));

    let out_dir = std::env::var_os("AUDIT_PIP_OUT").map(std::path::PathBuf::from);

    // 1. The port's real PiP window, owned by the backdrop like `enter_pip` passes `main_hwnd`.
    let noop: Arc<dyn Fn() + Send + Sync> = Arc::new(|| {});
    let pip = nuvio_platform::pip::PipWindow::create(
        backdrop.0 as isize,
        "Nuvio \u{2022} Picture-in-Picture",
        16.0 / 9.0,
        Arc::clone(&noop),
        Arc::clone(&noop),
        Arc::clone(&noop),
        Arc::clone(&noop),
        Arc::clone(&noop),
    )
    .expect("port PipWindow::create");
    pump(Duration::from_millis(900));
    let port_hwnd = HWND(pip.hwnd() as *mut c_void);
    let (port_rect, _, _, port_ex) = describe("port PipWindow", port_hwnd);
    let shot_port = capture(bx, by, backdrop_w, backdrop_h);
    let port_shadow = shadow_strip(&shot_port, backdrop_w, bx, by, port_rect);
    let port_edge = pixel(
        &shot_port,
        backdrop_w,
        port_rect.left - bx,
        (port_rect.top + port_rect.bottom) / 2 - by,
    );
    println!(
        "port shadow strip (right, bottom) min-channel avg = {port_shadow:?}; left edge pixel = {port_edge:?}"
    );
    if let Some(dir) = &out_dir {
        save_bmp(
            &dir.join("audit-pip-port-window.bmp"),
            backdrop_w,
            backdrop_h,
            &shot_port,
        );
    }
    pip.close();
    pump(Duration::from_millis(300));

    // 2. The upstream window rebuilt: AWT `Rectangle(480, 270)` and the 24 margin are logical.
    let uw = (480.0 * scale).round() as i32;
    let uh = (270.0 * scale).round() as i32;
    let margin = (24.0 * scale).round() as i32;
    let upstream = create(
        "AuditPipUpstreamFrame",
        WS_EX_TOPMOST,
        work.right - uw - margin,
        work.bottom - uh - margin,
        uw,
        uh,
        (WS_THICKFRAME | WS_CLIPCHILDREN).0,
    );
    // SAFETY: `setWindowResizable(true)` DWM calls on our own window.
    unsafe {
        let margins = [1i32, 1, 1, 1];
        DwmExtendFrameIntoClientArea(upstream.0, &margins);
        let round = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            upstream,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&raw const round).cast(),
            4,
        );
        let border: u32 = 65 | (65 << 8) | (65 << 16);
        let _ = DwmSetWindowAttribute(upstream, DWMWA_BORDER_COLOR, (&raw const border).cast(), 4);
        let caption: u32 = 0;
        let _ = DwmSetWindowAttribute(upstream, DWMWA_CAPTION_COLOR, (&raw const caption).cast(), 4);
        let _ = SetWindowPos(
            upstream,
            None,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
    }
    pump(Duration::from_millis(900));
    let (up_rect, _, _, _) = describe("upstream frame rebuilt", upstream);
    let shot_up = capture(bx, by, backdrop_w, backdrop_h);
    let up_shadow = shadow_strip(&shot_up, backdrop_w, bx, by, up_rect);
    let up_edge = pixel(
        &shot_up,
        backdrop_w,
        up_rect.left - bx,
        (up_rect.top + up_rect.bottom) / 2 - by,
    );
    println!(
        "upstream shadow strip (right, bottom) min-channel avg = {up_shadow:?}; left edge pixel = {up_edge:?}"
    );
    if let Some(dir) = &out_dir {
        save_bmp(
            &dir.join("audit-pip-upstream-frame.bmp"),
            backdrop_w,
            backdrop_h,
            &shot_up,
        );
    }
    // SAFETY: own windows.
    unsafe {
        let _ = DestroyWindow(upstream);
        let _ = DestroyWindow(backdrop);
    }
    pump(Duration::from_millis(100));

    // Fixed expectations: geometry/margin scale with the monitor DPI, the window is not a
    // toolwindow (taskbar/Alt+Tab), and the DWM border matches the upstream RGB(65,65,65).
    let port_w = port_rect.right - port_rect.left;
    let port_h = port_rect.bottom - port_rect.top;
    let expected_w = (480.0 * scale).round() as i32;
    let expected_h = (270.0 * scale).round() as i32;
    let margin = (24.0 * scale).round() as i32;
    assert_eq!(
        (port_w, port_h),
        (expected_w, expected_h),
        "PiP size must scale with monitor DPI"
    );
    assert_eq!((port_w, port_h), (uw, uh));
    assert_eq!(
        port_rect.right,
        work.right - margin,
        "margin must scale with monitor DPI"
    );
    assert_eq!(port_rect.bottom, work.bottom - margin);
    assert_eq!(port_ex & WS_EX_TOOLWINDOW_BIT, 0, "PiP needs taskbar/Alt+Tab");
    assert_eq!(port_edge, up_edge, "PiP border must match upstream RGB(65,65,65)");
}
