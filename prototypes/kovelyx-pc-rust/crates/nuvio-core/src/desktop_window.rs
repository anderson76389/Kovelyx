//! Main window placement and the desktop UI scale.
//!
//! - Window state: `DesktopWindowModeStorage.kt` and `Main.kt:93-114` (NuvioDesktop
//!   `9419c682c`): the window opens maximized unless it was last closed un-maximized with a
//!   usable, on-screen windowed geometry (macOS never restores maximized), and the floating
//!   default is 1280 x 820 dp. Geometry is stored in logical units (dp = DIPs), like the
//!   Compose `WindowState`.
//! - UI scale: `desktopUiScaleForWindow` (`Theme.kt:200-214`), applied by `NuvioTheme` as
//!   `Density(density * desktopUiScale)` (`Theme.kt:232-243`) from the window size measured
//!   in dp before the scale (`App.kt:136-141`).

use serde::{Deserialize, Serialize};

use crate::paths::HostOs;

/// `rememberWindowState(width = 1280.dp, height = 820.dp)` (`Main.kt:106-108`).
pub const DEFAULT_WINDOW_WIDTH_DP: f64 = 1280.0;
pub const DEFAULT_WINDOW_HEIGHT_DP: f64 = 820.0;

/// `NuvioDesktopBaseWidthDp` / `NuvioDesktopBaseHeightDp` (`Theme.kt:201-202`).
pub const DESKTOP_BASE_WIDTH_DP: f64 = 1280.0;
pub const DESKTOP_BASE_HEIGHT_DP: f64 = 820.0;
/// `NuvioDesktopMinUiScale` / `NuvioDesktopMaxUiScale` (`Theme.kt:203-204`).
pub const DESKTOP_MIN_UI_SCALE: f64 = 1.0;
pub const DESKTOP_MAX_UI_SCALE: f64 = 1.18;

/// `desktopUiScaleForWindow(widthDp, heightDp)`: the smaller of the two ratios to the
/// 1280 x 820 dp base, clamped to 1.0-1.18; 1.0 for an empty or invalid size.
pub fn desktop_ui_scale_for_window(width_dp: f64, height_dp: f64) -> f64 {
    if !(width_dp.is_finite() && height_dp.is_finite()) || width_dp <= 0.0 || height_dp <= 0.0 {
        return DESKTOP_MIN_UI_SCALE;
    }
    let raw = (width_dp / DESKTOP_BASE_WIDTH_DP).min(height_dp / DESKTOP_BASE_HEIGHT_DP);
    raw.clamp(DESKTOP_MIN_UI_SCALE, DESKTOP_MAX_UI_SCALE)
}

/// Physical pixels to DIPs (Compose dp before the UI scale). An invalid scale factor counts
/// as 1.0, so a bad monitor report can never inflate the UI scale.
pub fn physical_to_dips(width_px: u32, height_px: u32, scale_factor: f64) -> (f64, f64) {
    let scale = if scale_factor.is_finite() && scale_factor > 0.0 {
        scale_factor
    } else {
        1.0
    };
    (f64::from(width_px) / scale, f64::from(height_px) / scale)
}

/// The UI scale for a window inner size in physical pixels at `scale_factor`. It is measured
/// on the window, never on the (already zoomed) CSS viewport, so applying it cannot feed back.
pub fn desktop_ui_scale_for_physical(width_px: u32, height_px: u32, scale_factor: f64) -> f64 {
    let (width, height) = physical_to_dips(width_px, height_px, scale_factor);
    desktop_ui_scale_for_window(width, height)
}

/// `DesktopWindowGeometry`: windowed position and outer size in logical units (dp).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct WindowGeometry {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl WindowGeometry {
    /// `DesktopWindowGeometry.MinUsableSize`.
    pub const MIN_USABLE_SIZE: f64 = 200.0;

    /// `hasUsableSize`: a window caught mid-transition can report a sliver such as 1x38.
    pub fn has_usable_size(&self) -> bool {
        self.width >= Self::MIN_USABLE_SIZE && self.height >= Self::MIN_USABLE_SIZE
    }

    /// `loadWindowedGeometry`'s on-screen test: the centre lies inside some monitor.
    pub fn is_on_screen(&self, monitors: &[WindowGeometry]) -> bool {
        let cx = self.x + self.width / 2.0;
        let cy = self.y + self.height / 2.0;
        monitors
            .iter()
            .any(|m| cx >= m.x && cx < m.x + m.width && cy >= m.y && cy < m.y + m.height)
    }
}

/// The persisted `nuvio_window_state` store (`was_fullscreen`, `was_maximized`,
/// `window_x/y/width/height`). Fullscreen is the app window's (the player and the app's
/// fullscreen button share it), so it is restored at the next launch like `Main.kt:92, 153`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowModeState {
    /// `loadWasFullscreen()` (`false` when absent).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub was_fullscreen: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub was_maximized: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub geometry: Option<WindowGeometry>,
}

impl WindowModeState {
    /// `loadWindowedGeometry`: `None` unless usable and on screen. An empty monitor list (the
    /// query failed) keeps the geometry, like `getOrDefault(true)`.
    pub fn usable_geometry(&self, monitors: &[WindowGeometry]) -> Option<WindowGeometry> {
        let geometry = self.geometry?;
        if !geometry.has_usable_size() {
            return None;
        }
        if !monitors.is_empty() && !geometry.is_on_screen(monitors) {
            return None;
        }
        Some(geometry)
    }

    /// `saveWindowedGeometry`: slivers are ignored.
    pub fn record_geometry(&mut self, geometry: WindowGeometry) {
        if geometry.has_usable_size() {
            self.geometry = Some(geometry);
        }
    }
}

/// LXV-05 (Linux only, a port deviation): fit a restored floating geometry into `area`, a
/// monitor's work area in the same logical units. Upstream restores the saved size as is
/// (`Main.kt:106-111`); a size saved before the Linux fix could be larger than the screen.
/// The size shrinks to the area, then the position moves the window inside it.
pub fn fit_to_work_area(geometry: WindowGeometry, area: WindowGeometry) -> WindowGeometry {
    if !(area.width > 0.0 && area.height > 0.0) {
        return geometry;
    }
    let width = geometry.width.min(area.width);
    let height = geometry.height.min(area.height);
    let x = geometry.x.clamp(area.x, area.x + area.width - width);
    let y = geometry.y.clamp(area.y, area.y + area.height - height);
    WindowGeometry { x, y, width, height }
}

/// Where the main window opens.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InitialPlacement {
    pub maximized: bool,
    /// The floating geometry: the saved one, else `None` (1280 x 820 dp, platform position).
    /// Also the size the window restores to when it is un-maximized.
    pub geometry: Option<WindowGeometry>,
}

/// `Main.kt:93-100`: `restoresMaximizedWindowPlacement = os != macOS`, and the window is
/// maximized when `wasMaximizedOnLastExit != false || savedGeometry == null`.
pub fn initial_placement(
    state: &WindowModeState,
    os: HostOs,
    monitors: &[WindowGeometry],
) -> InitialPlacement {
    let geometry = state.usable_geometry(monitors);
    let restores_maximized = os != HostOs::MacOs;
    let maximized = restores_maximized && (state.was_maximized != Some(false) || geometry.is_none());
    InitialPlacement { maximized, geometry }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn geometry(x: f64, y: f64, width: f64, height: f64) -> WindowGeometry {
        WindowGeometry { x, y, width, height }
    }

    #[test]
    fn ui_scale_follows_the_smaller_ratio_clamped_to_upstream_bounds() {
        assert_eq!(desktop_ui_scale_for_window(1280.0, 820.0), 1.0);
        assert_eq!(desktop_ui_scale_for_window(960.0, 600.0), 1.0);
        // 1080p at 100 %, maximized: the height ratio wins, then the 1.18 cap.
        assert_eq!(desktop_ui_scale_for_window(1920.0, 1001.0), 1.18);
        // 1440p at 150 %, maximized: min(1706.7 / 1280, 907 / 820) = 1.106.
        let scale = desktop_ui_scale_for_window(1706.7, 907.0);
        assert!((scale - 907.0 / 820.0).abs() < 1e-9);
        // Wide but short: the height decides.
        assert_eq!(desktop_ui_scale_for_window(3000.0, 820.0), 1.0);
        assert_eq!(desktop_ui_scale_for_window(1408.0, 2000.0), 1.1);
    }

    #[test]
    fn ui_scale_is_one_for_empty_or_invalid_sizes() {
        assert_eq!(desktop_ui_scale_for_window(0.0, 1000.0), 1.0);
        assert_eq!(desktop_ui_scale_for_window(1920.0, -1.0), 1.0);
        assert_eq!(desktop_ui_scale_for_window(f64::NAN, 1000.0), 1.0);
        assert_eq!(desktop_ui_scale_for_window(f64::INFINITY, 1000.0), 1.0);
    }

    #[test]
    fn ui_scale_uses_dips_not_physical_pixels() {
        // 1080p maximized at 150 %: 1920 x 1001 physical = 1280 x 667 DIPs -> 1.0, not 1.18.
        assert_eq!(desktop_ui_scale_for_physical(1920, 1001, 1.5), 1.0);
        assert_eq!(desktop_ui_scale_for_physical(1920, 1001, 1.0), 1.18);
        // 4K at 150 %: 3840 x 2091 physical = 2560 x 1394 DIPs -> capped.
        assert_eq!(desktop_ui_scale_for_physical(3840, 2091, 1.5), 1.18);
    }

    #[test]
    fn invalid_scale_factor_never_inflates_the_ui_scale() {
        assert_eq!(physical_to_dips(1920, 1080, 0.0), (1920.0, 1080.0));
        assert_eq!(physical_to_dips(1920, 1080, f64::NAN), (1920.0, 1080.0));
        assert_eq!(physical_to_dips(1920, 1080, -2.0), (1920.0, 1080.0));
        assert_eq!(physical_to_dips(2880, 1500, 1.5), (1920.0, 1000.0));
    }

    #[test]
    fn restored_geometry_fits_the_work_area() {
        let area = geometry(0.0, 32.0, 1920.0, 1168.0);
        // LXV-05: the size saved on a 1920 x 1200 monitor after the Wayland runs.
        assert_eq!(
            fit_to_work_area(geometry(0.0, 0.0, 1728.0, 1448.0), area),
            geometry(0.0, 32.0, 1728.0, 1168.0)
        );
        // A window that fits keeps its geometry.
        let fits = geometry(40.0, 72.0, 1280.0, 820.0);
        assert_eq!(fit_to_work_area(fits, area), fits);
        // A window hanging off the right and bottom edges moves back inside.
        assert_eq!(
            fit_to_work_area(geometry(1500.0, 900.0, 1280.0, 820.0), area),
            geometry(640.0, 380.0, 1280.0, 820.0)
        );
        // Second monitor to the left, at negative coordinates.
        let left = geometry(-1280.0, 0.0, 1280.0, 1024.0);
        assert_eq!(
            fit_to_work_area(geometry(-1300.0, 10.0, 1400.0, 900.0), left),
            geometry(-1280.0, 10.0, 1280.0, 900.0)
        );
        // An empty work area (the query failed) changes nothing.
        let empty = geometry(0.0, 0.0, 0.0, 0.0);
        assert_eq!(fit_to_work_area(fits, empty), fits);
    }

    #[test]
    fn first_launch_opens_maximized_except_on_macos() {
        let empty = WindowModeState::default();
        let on_windows = initial_placement(&empty, HostOs::Windows, &[]);
        assert!(on_windows.maximized);
        assert_eq!(on_windows.geometry, None);
        assert!(initial_placement(&empty, HostOs::Linux, &[]).maximized);
        assert!(!initial_placement(&empty, HostOs::MacOs, &[]).maximized);
    }

    #[test]
    fn un_maximized_exit_restores_the_saved_floating_geometry() {
        let monitors = [geometry(0.0, 0.0, 1920.0, 1080.0)];
        let saved = geometry(100.0, 80.0, 1000.0, 700.0);
        let state = WindowModeState {
            was_fullscreen: None,
            was_maximized: Some(false),
            geometry: Some(saved),
        };
        let placement = initial_placement(&state, HostOs::Windows, &monitors);
        assert!(!placement.maximized);
        assert_eq!(placement.geometry, Some(saved));
        // Maximized on exit (or unknown) stays maximized, with the saved restore size.
        let state = WindowModeState {
            was_fullscreen: None,
            was_maximized: Some(true),
            geometry: Some(saved),
        };
        let placement = initial_placement(&state, HostOs::Windows, &monitors);
        assert!(placement.maximized);
        assert_eq!(placement.geometry, Some(saved));
        let state = WindowModeState {
            was_fullscreen: None,
            was_maximized: None,
            geometry: Some(saved),
        };
        assert!(initial_placement(&state, HostOs::Windows, &monitors).maximized);
    }

    #[test]
    fn unusable_or_off_screen_geometry_counts_as_missing() {
        let monitors = [geometry(0.0, 0.0, 1920.0, 1080.0)];
        let sliver = WindowModeState {
            was_fullscreen: None,
            was_maximized: Some(false),
            geometry: Some(geometry(10.0, 10.0, 1.0, 38.0)),
        };
        let placement = initial_placement(&sliver, HostOs::Windows, &monitors);
        assert!(placement.maximized);
        assert_eq!(placement.geometry, None);
        let off = WindowModeState {
            was_fullscreen: None,
            was_maximized: Some(false),
            geometry: Some(geometry(3000.0, 100.0, 800.0, 600.0)),
        };
        assert_eq!(initial_placement(&off, HostOs::Windows, &monitors).geometry, None);
        // macOS keeps a floating window without geometry (platform default position).
        let placement = initial_placement(&off, HostOs::MacOs, &monitors);
        assert!(!placement.maximized);
        assert_eq!(placement.geometry, None);
        // No monitor information: keep the geometry (`getOrDefault(true)`).
        let state = WindowModeState {
            was_fullscreen: None,
            was_maximized: Some(false),
            geometry: Some(geometry(3000.0, 100.0, 800.0, 600.0)),
        };
        assert!(state.usable_geometry(&[]).is_some());
    }

    #[test]
    fn slivers_are_never_recorded() {
        let mut state = WindowModeState::default();
        state.record_geometry(geometry(0.0, 0.0, 1.0, 38.0));
        assert_eq!(state.geometry, None);
        state.record_geometry(geometry(5.0, 6.0, 800.0, 600.0));
        assert_eq!(state.geometry, Some(geometry(5.0, 6.0, 800.0, 600.0)));
    }

    #[test]
    fn state_round_trips_as_json() {
        let state = WindowModeState {
            was_fullscreen: Some(true),
            was_maximized: Some(false),
            geometry: Some(geometry(1.5, 2.0, 1280.0, 820.0)),
        };
        let json = serde_json::to_string(&state).unwrap();
        assert_eq!(
            json,
            r#"{"wasFullscreen":true,"wasMaximized":false,"geometry":{"x":1.5,"y":2.0,"width":1280.0,"height":820.0}}"#
        );
        // Files written before `was_fullscreen` existed still load (no fullscreen restore).
        assert_eq!(
            serde_json::from_str::<WindowModeState>(r#"{"wasMaximized":true}"#)
                .unwrap()
                .was_fullscreen,
            None
        );
        assert_eq!(serde_json::from_str::<WindowModeState>(&json).unwrap(), state);
        assert_eq!(
            serde_json::from_str::<WindowModeState>("{}").unwrap(),
            WindowModeState::default()
        );
    }
}
