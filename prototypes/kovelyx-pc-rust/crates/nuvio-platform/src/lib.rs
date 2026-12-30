//! OS integration for NuvioDesktop-rs.
//!
//! Window handles are passed as `isize` values (`HWND` on Windows, an opaque registry token
//! on GTK). This crate doesn't depend on `tauri`, `wry` or `tao`.
//!
//! On Windows the implementations port the proven behaviour of NuvioDesktop's
//! `windows/player_bridge.cpp` (`upstream/Dev` @ `3bc13a527`).

pub mod controller;
pub use nuvio_discord as discord;
mod error;
pub mod pip;
pub mod pip_bounds;
pub mod secret_store;
mod sleep;

#[cfg(windows)]
mod windows;

#[cfg(any(test, target_os = "linux"))]
mod fullscreen_request;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(all(test, target_os = "linux"))]
mod linux_smoke;
#[cfg(target_os = "linux")]
pub mod mpris;

#[cfg(not(any(windows, target_os = "linux")))]
mod fallback;

pub use controller::{
    AnalogScrollState, ControllerDirection, ControllerEvent, ControllerInputHandle, ControllerMessage,
    ForegroundGate, PadState, XboxButton, controller_input_enabled, set_controller_input_enabled,
    start_controller_input,
};
pub use error::PlatformError;
pub use nuvio_core::paths::HostOs;
pub use nuvio_core::theme::{NUVIO_WINDOW_CHROME, WindowChromeColors};
pub use sleep::{is_display_sleep_inhibited, set_display_sleep_inhibited};

#[cfg(windows)]
pub use windows::{
    apply_window_chrome, install_size_move_hook, is_borderless_fullscreen, reapply_window_chrome,
    set_borderless_fullscreen, toggle_borderless_fullscreen,
};

#[cfg(target_os = "linux")]
pub use linux::{
    apply_window_chrome, begin_window_drag, begin_window_resize, connect_fullscreen_changed,
    install_size_move_hook, is_borderless_fullscreen, linux_window, on_window_resize_end,
    reapply_window_chrome, register_linux_window, set_borderless_fullscreen, set_minimized,
    toggle_borderless_fullscreen,
};

#[cfg(not(any(windows, target_os = "linux")))]
pub use fallback::{
    apply_window_chrome, install_size_move_hook, is_borderless_fullscreen, reapply_window_chrome,
    set_borderless_fullscreen, toggle_borderless_fullscreen,
};

/// Native `HWND` on Windows. On Linux this is a token, not a pointer or X11 id.
pub type RawWindow = isize;

/// Live window size/move notifications delivered by [`install_size_move_hook`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SizeMoveEvent {
    /// The user started an interactive move/resize (`WM_ENTERSIZEMOVE`).
    Started,
    /// The client area changed size (`WM_SIZE`), in physical pixels.
    Resized { width: u32, height: u32 },
    /// The interactive move/resize finished (`WM_EXITSIZEMOVE`).
    Ended,
}

/// Total physical memory (`OperatingSystemMXBean.totalMemorySize`); 0 when unknown.
pub fn total_physical_memory_bytes() -> u64 {
    #[cfg(windows)]
    {
        use ::windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        let mut status = MEMORYSTATUSEX {
            dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        // SAFETY: `status` is a valid, sized MEMORYSTATUSEX.
        if unsafe { GlobalMemoryStatusEx(&mut status) }.is_ok() {
            return status.ullTotalPhys;
        }
        0
    }
    #[cfg(target_os = "linux")]
    {
        std::fs::read_to_string("/proc/meminfo")
            .ok()
            .and_then(|contents| linux::memory_bytes(&contents))
            .unwrap_or_default()
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        0
    }
}

/// Name of the OS this binary runs on (`"windows"`, `"macos"` or `"linux"`).
pub fn platform_name() -> &'static str {
    HostOs::current().as_str()
}

/// `DeviceLanguagePreferences.preferredLanguageCodes()` on desktop: the user's default locale as
/// a BCP 47 tag (`Locale.getDefault().toLanguageTag()`, e.g. `pt-PT`), or empty when unknown.
pub fn device_language_tags() -> Vec<String> {
    #[cfg(windows)]
    {
        windows::user_default_locale().into_iter().collect()
    }
    #[cfg(not(windows))]
    {
        std::env::var("LANG")
            .ok()
            .and_then(|value| value.split('.').next().map(|tag| tag.replace('_', "-")))
            .filter(|tag| !tag.is_empty() && tag != "C" && tag != "POSIX")
            .into_iter()
            .collect()
    }
}

/// Converts an sRGB colour into a Win32 `COLORREF` (`0x00BBGGRR`).
pub const fn colorref(color: nuvio_core::theme::Rgba) -> u32 {
    (color.r as u32) | ((color.g as u32) << 8) | ((color.b as u32) << 16)
}

#[cfg(test)]
mod tests {
    use super::*;
    use nuvio_core::theme::Rgba;

    #[test]
    fn colorref_swaps_red_and_blue() {
        assert_eq!(colorref(Rgba::rgb(0x12, 0x34, 0x56)), 0x0056_3412);
        assert_eq!(colorref(NUVIO_WINDOW_CHROME.caption), 0x000D_0D0D);
        assert_eq!(colorref(NUVIO_WINDOW_CHROME.text), 0x00F8_F7F5);
    }

    #[test]
    fn platform_name_matches_target() {
        let expected = if cfg!(windows) {
            "windows"
        } else if cfg!(target_os = "macos") {
            "macos"
        } else {
            "linux"
        };
        assert_eq!(platform_name(), expected);
    }

    #[test]
    fn invalid_window_is_rejected() {
        assert!(apply_window_chrome(0, &NUVIO_WINDOW_CHROME).is_err());
        assert!(set_borderless_fullscreen(0, true).is_err());
        assert!(!is_borderless_fullscreen(0));
        assert!(install_size_move_hook(0, |_| {}).is_err());
    }
}
