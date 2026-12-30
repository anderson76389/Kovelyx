//! App settings persisted by `nuvio-storage` (`settings.json`).

use serde::{Deserialize, Serialize};

use crate::theme::{AppTheme, CustomThemeColors};

/// `NavBarStyle` (keys match NuvioDesktop's stored values).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NavBarStyle {
    #[default]
    Adaptive,
    Expanded,
    Compact,
    Classic,
}

impl NavBarStyle {
    pub const ALL: [NavBarStyle; 4] = [
        NavBarStyle::Adaptive,
        NavBarStyle::Expanded,
        NavBarStyle::Compact,
        NavBarStyle::Classic,
    ];

    /// The styles the desktop top bar offers (`NavBarStyleBottomSheet`).
    pub const DESKTOP: [NavBarStyle; 3] =
        [NavBarStyle::Adaptive, NavBarStyle::Expanded, NavBarStyle::Compact];

    /// English label (NuvioDesktop's default `strings.xml`).
    pub fn label(self) -> &'static str {
        match self {
            NavBarStyle::Adaptive => "Adaptive",
            NavBarStyle::Expanded => "Always Expanded",
            NavBarStyle::Compact => "Always Compact",
            NavBarStyle::Classic => "Classic",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            NavBarStyle::Adaptive => "adaptive",
            NavBarStyle::Expanded => "expanded",
            NavBarStyle::Compact => "compact",
            NavBarStyle::Classic => "classic",
        }
    }

    /// `fromKey`: unknown or missing keys fall back to Adaptive.
    pub fn from_key(key: Option<&str>) -> Self {
        key.and_then(|key| {
            Self::ALL
                .into_iter()
                .find(|style| style.key().eq_ignore_ascii_case(key.trim()))
        })
        .unwrap_or_default()
    }
}

/// `DesktopNavigationLayout`: the left sidebar (default) or the top pill bar. Stored by name
/// (`Sidebar`, `TopBar`) under `desktop_navigation_layout`, as `ThemeSettingsStorage` does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum DesktopNavigationLayout {
    #[default]
    Sidebar,
    TopBar,
}

impl DesktopNavigationLayout {
    pub const ALL: [DesktopNavigationLayout; 2] =
        [DesktopNavigationLayout::Sidebar, DesktopNavigationLayout::TopBar];

    pub fn name(self) -> &'static str {
        match self {
            DesktopNavigationLayout::Sidebar => "Sidebar",
            DesktopNavigationLayout::TopBar => "TopBar",
        }
    }

    /// English label (`settings_appearance_desktop_navigation_*`).
    pub fn label(self) -> &'static str {
        match self {
            DesktopNavigationLayout::Sidebar => "Sidebar",
            DesktopNavigationLayout::TopBar => "Top Bar",
        }
    }

    /// `fromName`: unknown or missing names fall back to Sidebar.
    pub fn from_name(name: Option<&str>) -> Self {
        name.and_then(|name| {
            Self::ALL
                .into_iter()
                .find(|layout| layout.name().eq_ignore_ascii_case(name.trim()))
        })
        .unwrap_or_default()
    }
}

/// Appearance settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AppearanceSettings {
    pub theme: AppTheme,
    pub amoled: bool,
    pub custom_theme_colors: CustomThemeColors,
    pub nav_bar_style: NavBarStyle,
    /// `nav_bar_glow_enabled`; the glass glow around the floating bar.
    pub nav_bar_glow: bool,
    /// Home rows use 16:9 landscape cards instead of 2:3 posters.
    pub landscape_posters: bool,
    pub hero_enabled: bool,
}

impl Default for AppearanceSettings {
    fn default() -> Self {
        Self {
            theme: AppTheme::White,
            amoled: false,
            custom_theme_colors: CustomThemeColors::default(),
            nav_bar_style: NavBarStyle::Adaptive,
            nav_bar_glow: true,
            landscape_posters: false,
            hero_enabled: true,
        }
    }
}

/// Network settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct NetworkSettings {
    /// Opt-in "Use IPv4 only" for addon and metadata requests.
    pub ipv4_only: bool,
}

/// Every persisted setting (`AppSettings`). Unknown fields are ignored and missing ones take
/// their defaults, so older or newer files always load.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AppSettings {
    pub appearance: AppearanceSettings,
    pub network: NetworkSettings,
    /// Set once the user answered the "import from Nuvio" prompt.
    pub legacy_import_prompted: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nav_bar_style_keys() {
        assert_eq!(NavBarStyle::from_key(Some("COMPACT")), NavBarStyle::Compact);
        assert_eq!(NavBarStyle::from_key(Some("unknown")), NavBarStyle::Adaptive);
        assert_eq!(NavBarStyle::from_key(None), NavBarStyle::Adaptive);
        assert_eq!(
            NavBarStyle::DESKTOP.map(NavBarStyle::key),
            ["adaptive", "expanded", "compact"]
        );
        assert_eq!(NavBarStyle::Expanded.label(), "Always Expanded");
        assert_eq!(NavBarStyle::Compact.label(), "Always Compact");
    }

    #[test]
    fn desktop_navigation_layout_names() {
        assert_eq!(
            DesktopNavigationLayout::default(),
            DesktopNavigationLayout::Sidebar
        );
        assert_eq!(
            DesktopNavigationLayout::from_name(Some("topbar")),
            DesktopNavigationLayout::TopBar
        );
        assert_eq!(
            DesktopNavigationLayout::from_name(Some("x")),
            DesktopNavigationLayout::Sidebar
        );
        assert_eq!(
            DesktopNavigationLayout::from_name(None),
            DesktopNavigationLayout::Sidebar
        );
        assert_eq!(DesktopNavigationLayout::TopBar.label(), "Top Bar");
    }

    #[test]
    fn settings_tolerate_partial_json() {
        let settings: AppSettings =
            serde_json::from_str(r#"{"appearance":{"theme":"JADE","amoled":true},"future":1}"#).unwrap();
        assert_eq!(settings.appearance.theme, AppTheme::Jade);
        assert!(settings.appearance.amoled);
        assert!(settings.appearance.hero_enabled);
        assert!(!settings.network.ipv4_only);
        let round_trip: AppSettings =
            serde_json::from_str(&serde_json::to_string(&settings).unwrap()).unwrap();
        assert_eq!(round_trip, settings);
    }
}
