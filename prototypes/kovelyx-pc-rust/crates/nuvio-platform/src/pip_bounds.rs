//! The size, place and shape of the Picture-in-Picture window (`DesktopPlayerPipSizing.kt`). Nothing
//! here needs a window, so a frontend with its own windows compiles this file as well.

pub const PIP_DEFAULT_WIDTH: i32 = 480;
pub const PIP_MIN_WIDTH: i32 = 320;
pub const PIP_MIN_HEIGHT: i32 = 180;
pub const PIP_MARGIN_PX: i32 = 24;
pub const PIP_DEFAULT_ASPECT_RATIO: f32 = 16.0 / 9.0;
/// `setWindowResizable(true)` upstream (`player_bridge.cpp:2947-2955`): RGB(65,65,65) border
/// (COLORREF is 0x00BBGGRR) and black caption.
pub const PIP_BORDER_COLORREF: u32 = 0x0041_4141;
pub const PIP_CAPTION_COLORREF: u32 = 0x0000_0000;

/// `desktopPipBoundsForAspectRatio`: the window follows the media ratio, keeping its right
/// edge; at least 320 wide and 180 tall. Returns `(x, y, width, height)`.
pub fn pip_bounds_for_aspect_ratio(x: i32, y: i32, width: i32, ratio: f32) -> (i32, i32, i32, i32) {
    let ratio = if ratio.is_finite() && ratio > 0.0 {
        ratio
    } else {
        PIP_DEFAULT_ASPECT_RATIO
    };
    let new_width = width
        .max(PIP_MIN_WIDTH)
        .max((f64::from(PIP_MIN_HEIGHT) * f64::from(ratio)).ceil() as i32);
    let new_height = ((new_width as f32) / ratio).round().max(PIP_MIN_HEIGHT as f32) as i32;
    (x + width - new_width, y, new_width, new_height)
}

/// `computeDefaultBounds`: the ratio's size from a 480×180 start, at the bottom right of the
/// monitor's work area with a 24 px margin.
pub fn compute_default_pip_bounds(
    _work_left: i32,
    _work_top: i32,
    work_right: i32,
    work_bottom: i32,
    aspect_ratio: f32,
) -> (i32, i32, i32, i32) {
    let (_, _, width, height) = pip_bounds_for_aspect_ratio(0, 0, PIP_DEFAULT_WIDTH, aspect_ratio);
    (
        work_right - width - PIP_MARGIN_PX,
        work_bottom - height - PIP_MARGIN_PX,
        width,
        height,
    )
}

/// `computeDefaultBounds` with AWT logical units and a monitor scale (DIP -> physical px).
/// The 480x180 start, 320x180 minimum and 24 margin are logical (`PiP.kt:195-207`); at 150 %
/// this gives 720x405 px with a 36 px margin on a 1920x1128 work area.
pub fn compute_default_pip_bounds_scaled(
    _work_left: i32,
    _work_top: i32,
    work_right: i32,
    work_bottom: i32,
    aspect_ratio: f32,
    scale: f64,
) -> (i32, i32, i32, i32) {
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let (_, _, width, height) = pip_bounds_for_aspect_ratio(0, 0, PIP_DEFAULT_WIDTH, aspect_ratio);
    let physical_width = (f64::from(width) * scale).round() as i32;
    let physical_height = (f64::from(height) * scale).round() as i32;
    let margin = (f64::from(PIP_MARGIN_PX) * scale).round() as i32;
    (
        work_right - physical_width - margin,
        work_bottom - physical_height - margin,
        physical_width,
        physical_height,
    )
}

/// `set_aspect_ratio` with a physical window rect and monitor scale: the width is measured in
/// logical units (as AWT `window.bounds.width`), the ratio applied with the logical minimums
/// (`PiP.kt:102-158`, `DesktopPlayerPipSizing.kt:21-26`) and the result returned in physical px
/// while keeping the right edge and top.
pub fn pip_bounds_for_aspect_ratio_scaled(
    left: i32,
    top: i32,
    right: i32,
    _bottom: i32,
    aspect_ratio: f32,
    scale: f64,
) -> (i32, i32, i32, i32) {
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let logical_width = (f64::from((right - left).max(1)) / scale).round().max(1.0) as i32;
    let (_, _, logical_w, logical_h) = pip_bounds_for_aspect_ratio(0, 0, logical_width, aspect_ratio);
    let width = (f64::from(logical_w) * scale).round() as i32;
    let height = (f64::from(logical_h) * scale).round() as i32;
    (right - width, top, width, height)
}

/// The `WM_SIZING` aspect lock of the upstream native bridge (`pipWindowSubclassProc`): edges
/// drive the other dimension; corners follow the larger relative change; minimum 320 wide and
/// `max(180, 320 / ratio)` tall.
pub fn adjust_pip_sizing_rect(
    edge: u32,
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
    aspect_ratio: f32,
) -> Option<(i32, i32, i32, i32)> {
    let ratio = if aspect_ratio.is_finite() && aspect_ratio > 0.05 {
        aspect_ratio
    } else {
        PIP_DEFAULT_ASPECT_RATIO
    };
    let min_w = PIP_MIN_WIDTH;
    let min_h = PIP_MIN_HEIGHT.max((min_w as f32 / ratio).round() as i32);
    let current_w = (right - left).max(1);
    let current_h = (bottom - top).max(1);
    let from_width = |width: i32| {
        let w = min_w.max(width);
        (w, min_h.max((w as f32 / ratio).round() as i32))
    };
    let from_height = |height: i32| {
        let h = min_h.max(height);
        (min_w.max((h as f32 * ratio).round() as i32), h)
    };
    let corner = || {
        if current_w as f32 / current_h as f32 > ratio {
            from_width(current_w)
        } else {
            from_height(current_h)
        }
    };
    // WMSZ_LEFT 1, RIGHT 2, TOP 3, TOPLEFT 4, TOPRIGHT 5, BOTTOM 6, BOTTOMLEFT 7, BOTTOMRIGHT 8.
    Some(match edge {
        1 => {
            let (w, h) = from_width(current_w);
            (right - w, bottom - h, right, bottom)
        }
        2 => {
            let (w, h) = from_width(current_w);
            (left, top, left + w, top + h)
        }
        3 => {
            let (w, h) = from_height(current_h);
            (left, bottom - h, left + w, bottom)
        }
        6 => {
            let (w, h) = from_height(current_h);
            (left, top, left + w, top + h)
        }
        8 => {
            let (w, h) = corner();
            (left, top, left + w, top + h)
        }
        7 => {
            let (w, h) = corner();
            (right - w, top, right, top + h)
        }
        5 => {
            let (w, h) = corner();
            (left, bottom - h, left + w, bottom)
        }
        4 => {
            let (w, h) = corner();
            (right - w, bottom - h, right, bottom)
        }
        _ => return None,
    })
}
