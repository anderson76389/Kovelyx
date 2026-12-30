//! Compile-clean stubs for hosts without native window integration.

use crate::{PlatformError, RawWindow, SizeMoveEvent, WindowChromeColors};

pub fn apply_window_chrome(window: RawWindow, _colors: &WindowChromeColors) -> Result<(), PlatformError> {
    if window == 0 {
        return Err(PlatformError::InvalidWindow);
    }
    Ok(())
}

pub fn reapply_window_chrome(_window: RawWindow) {}

pub fn set_borderless_fullscreen(window: RawWindow, _fullscreen: bool) -> Result<bool, PlatformError> {
    if window == 0 {
        return Err(PlatformError::InvalidWindow);
    }
    Err(PlatformError::Unsupported)
}

pub fn toggle_borderless_fullscreen(window: RawWindow) -> Result<bool, PlatformError> {
    set_borderless_fullscreen(window, true)
}

pub fn is_borderless_fullscreen(_window: RawWindow) -> bool {
    false
}

pub fn install_size_move_hook(
    window: RawWindow,
    _callback: impl Fn(SizeMoveEvent) + Send + Sync + 'static,
) -> Result<(), PlatformError> {
    if window == 0 {
        return Err(PlatformError::InvalidWindow);
    }
    Err(PlatformError::Unsupported)
}
