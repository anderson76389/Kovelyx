//! Read-only importer for NuvioDesktop's `DesktopStorage` (`<store>.properties` files in
//! `%APPDATA%\Nuvio`, `~/Library/Application Support/Nuvio` or `~/.config/nuvio`).
//!
//! Nothing here ever writes, renames or locks files in that folder: stores are read whole
//! with `std::fs::read` and parsed in memory.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use nuvio_core::library::LibraryItem;
use nuvio_core::player_settings::PlayerSettings;
use nuvio_core::settings::NavBarStyle;
use nuvio_core::theme::{AppTheme, CustomThemeColors};
use serde::Deserialize;

use crate::StorageError;
use crate::properties::parse_properties;

pub const ADDONS_STORE: &str = "nuvio_addons";
pub const THEME_STORE: &str = "nuvio_theme_settings";
pub const LIBRARY_STORE: &str = "nuvio_library";
pub const HOME_CATALOG_STORE: &str = "nuvio_home_catalog_settings";
pub const PLAYER_SETTINGS_STORE: &str = "nuvio_player_settings";

/// The default NuvioDesktop data folder for this OS, if the environment exposes it.
pub fn default_legacy_dir() -> Option<PathBuf> {
    if cfg!(windows) {
        std::env::var_os("APPDATA").map(|appdata| PathBuf::from(appdata).join("Nuvio"))
    } else if cfg!(target_os = "macos") {
        std::env::var_os("HOME").map(|home| PathBuf::from(home).join("Library/Application Support/Nuvio"))
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
            .map(|config| config.join("nuvio"))
    }
}

/// An addon entry as NuvioDesktop stored it (URL not yet normalized).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyAddon {
    pub url: String,
    pub enabled: bool,
}

/// What can be imported for one profile.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LegacySnapshot {
    pub addons: Vec<LegacyAddon>,
    pub theme: Option<AppTheme>,
    pub custom_theme_colors: Option<CustomThemeColors>,
    pub amoled: Option<bool>,
    pub nav_bar_style: Option<NavBarStyle>,
    pub navigation_layout: Option<nuvio_core::settings::DesktopNavigationLayout>,
    pub library: Vec<LibraryItem>,
    /// Raw `home_catalog_settings_<profile>` JSON, decoded by `nuvio-core::home_catalog`.
    pub home_catalog_settings: Option<String>,
    /// The external-player subset; absent when the legacy store has none of those keys.
    pub player_settings: Option<PlayerSettings>,
}

impl LegacySnapshot {
    pub fn is_empty(&self) -> bool {
        self.addons.is_empty()
            && self.library.is_empty()
            && self.theme.is_none()
            && self.amoled.is_none()
            && self.nav_bar_style.is_none()
            && self.navigation_layout.is_none()
            && self.home_catalog_settings.is_none()
            && self.player_settings.is_none()
    }
}

#[derive(Debug, Clone)]
pub struct LegacyDesktopStorage {
    root: PathBuf,
}

#[derive(Deserialize)]
struct StoredLibraryPayload {
    #[serde(default)]
    items: Vec<LibraryItem>,
}

impl LegacyDesktopStorage {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn exists(&self) -> bool {
        self.root.join(format!("{ADDONS_STORE}.properties")).is_file()
            || self.root.join(format!("{THEME_STORE}.properties")).is_file()
            || self.root.join(format!("{LIBRARY_STORE}.properties")).is_file()
            || self
                .root
                .join(format!("{HOME_CATALOG_STORE}.properties"))
                .is_file()
            || self
                .root
                .join(format!("{PLAYER_SETTINGS_STORE}.properties"))
                .is_file()
    }

    /// Reads one store. Missing stores are `Ok(None)`.
    pub fn read_store(&self, name: &str) -> Result<Option<HashMap<String, String>>, StorageError> {
        let path = self.root.join(format!("{name}.properties"));
        match std::fs::read(&path) {
            // `Properties.store(OutputStream)` writes ISO-8859-1 (non-ASCII is `\u`-escaped).
            Ok(bytes) => Ok(Some(parse_properties(
                &bytes.iter().map(|b| char::from(*b)).collect::<String>(),
            ))),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(StorageError::Io(format!("{}: {error}", path.display()))),
        }
    }

    /// Collects addons, theme and library for `profile_id` (1 is the primary profile).
    pub fn snapshot(&self, profile_id: i32) -> Result<LegacySnapshot, StorageError> {
        let mut snapshot = LegacySnapshot::default();

        if let Some(store) = self.read_store(ADDONS_STORE)? {
            let urls: Vec<String> = store
                .get(&format!("installed_addon_urls_{profile_id}"))
                .and_then(|payload| serde_json::from_str(payload).ok())
                .unwrap_or_default();
            let enabled: HashMap<String, bool> = store
                .get(&format!("addon_enabled_states_{profile_id}"))
                .and_then(|payload| serde_json::from_str(payload).ok())
                .unwrap_or_default();
            let mut seen = std::collections::HashSet::new();
            snapshot.addons = urls
                .into_iter()
                .filter(|url| !url.trim().is_empty() && seen.insert(url.clone()))
                .map(|url| LegacyAddon {
                    enabled: enabled.get(&url).copied().unwrap_or(true),
                    url,
                })
                .collect();
        }

        if let Some(store) = self.read_store(THEME_STORE)? {
            let key = |base: &str| format!("{base}_{profile_id}");
            snapshot.theme = store
                .get(&key("selected_theme"))
                .and_then(|v| AppTheme::from_key(v));
            snapshot.custom_theme_colors = store
                .get(&key("custom_theme_colors"))
                .map(|v| CustomThemeColors::decode(Some(v)));
            snapshot.amoled = store.get(&key("amoled_enabled")).and_then(|v| v.parse().ok());
            snapshot.navigation_layout = store
                .get(&key("desktop_navigation_layout"))
                .map(|v| nuvio_core::settings::DesktopNavigationLayout::from_name(Some(v)));
            snapshot.nav_bar_style = store
                .get(&key("nav_bar_style"))
                .map(|v| NavBarStyle::from_key(Some(v)));
        }

        if let Some(store) = self.read_store(LIBRARY_STORE)?
            && let Some(payload) = store.get(&format!("library_{profile_id}"))
        {
            match serde_json::from_str::<StoredLibraryPayload>(payload) {
                Ok(parsed) => {
                    snapshot.library = parsed
                        .items
                        .into_iter()
                        .filter(|item| !item.id.is_empty() && !item.kind.is_empty())
                        .collect();
                }
                Err(error) => log::warn!("legacy library payload could not be parsed: {error}"),
            }
        }

        if let Some(store) = self.read_store(HOME_CATALOG_STORE)? {
            snapshot.home_catalog_settings =
                store.get(&format!("home_catalog_settings_{profile_id}")).cloned();
        }

        if let Some(store) = self.read_store(PLAYER_SETTINGS_STORE)? {
            let key = |base: &str| format!("{base}_{profile_id}");
            let enabled = store
                .get(&key("external_player_enabled"))
                .and_then(|value| value.parse().ok());
            let forward = store
                .get(&key("external_player_forward_subtitles"))
                .and_then(|value| value.parse().ok());
            let skip = store
                .get(&key("external_player_send_skip_segments"))
                .and_then(|value| value.parse().ok());
            let id = store
                .get(&key("external_player_id"))
                .filter(|value| !value.trim().is_empty())
                .cloned();
            if enabled.is_some() || forward.is_some() || skip.is_some() || id.is_some() {
                snapshot.player_settings = Some(PlayerSettings {
                    external_player_enabled: enabled.unwrap_or(false),
                    external_player_forward_subtitles: forward.unwrap_or(false),
                    external_player_send_skip_segments: skip.unwrap_or(false),
                    external_player_id: id.or_else(|| Some("system".to_string())),
                    ..PlayerSettings::default()
                });
            }
        }

        Ok(snapshot)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("nuvio-rs-legacy-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn imports_addons_theme_and_library_for_a_profile() {
        let dir = temp_dir("full");
        std::fs::write(
            dir.join("nuvio_addons.properties"),
            "#Nuvio desktop preferences\n\
             installed_addon_urls_1=[\"https\\://a.invalid/manifest.json\",\"https\\://b.invalid/x/manifest.json\",\"https\\://a.invalid/manifest.json\"]\n\
             addon_enabled_states_1={\"https\\://b.invalid/x/manifest.json\"\\:false}\n\
             installed_addon_urls_2=[\"https\\://other.invalid/manifest.json\"]\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("nuvio_theme_settings.properties"),
            "selected_theme_1=ROSE_GOLD\ncustom_theme_colors_1=\\#112233,\\#445566,\\#778899\namoled_enabled_1=true\nnav_bar_style_1=compact\ndesktop_navigation_layout_1=TopBar\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("nuvio_library.properties"),
            "library_1={\"items\"\\:[{\"id\"\\:\"tt1\",\"type\"\\:\"movie\",\"name\"\\:\"Caf\\u00E9\",\"savedAtEpochMs\"\\:5}],\"deltaCursorEventId\"\\:0}\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("nuvio_home_catalog_settings.properties"),
            "home_catalog_settings_1={\"heroEnabled\"\\:false,\"items\"\\:[]}\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("nuvio_player_settings.properties"),
            "external_player_enabled_1=true\nexternal_player_forward_subtitles_1=true\nexternal_player_id_1=system\n",
        )
        .unwrap();

        let storage = LegacyDesktopStorage::new(&dir);
        assert!(storage.exists());
        let snapshot = storage.snapshot(1).unwrap();
        assert_eq!(
            snapshot.addons,
            vec![
                LegacyAddon {
                    url: "https://a.invalid/manifest.json".into(),
                    enabled: true
                },
                LegacyAddon {
                    url: "https://b.invalid/x/manifest.json".into(),
                    enabled: false
                },
            ]
        );
        assert_eq!(snapshot.theme, Some(AppTheme::RoseGold));
        assert_eq!(snapshot.custom_theme_colors.unwrap().first, 0x112233);
        assert_eq!(snapshot.amoled, Some(true));
        assert_eq!(snapshot.nav_bar_style, Some(NavBarStyle::Compact));
        assert_eq!(
            snapshot.navigation_layout,
            Some(nuvio_core::settings::DesktopNavigationLayout::TopBar)
        );
        assert_eq!(snapshot.library.len(), 1);
        assert_eq!(snapshot.library[0].name, "Café");
        assert!(
            snapshot
                .home_catalog_settings
                .as_deref()
                .is_some_and(|payload| payload.contains("\"heroEnabled\":false"))
        );
        let player = snapshot.player_settings.unwrap();
        assert!(player.external_player_enabled);
        assert!(player.external_player_forward_subtitles);
        assert!(!player.external_player_send_skip_segments);
        assert_eq!(player.external_player_id.as_deref(), Some("system"));
        assert_eq!(storage.snapshot(2).unwrap().addons.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_folder_is_empty_not_an_error() {
        let storage = LegacyDesktopStorage::new(std::env::temp_dir().join("nuvio-rs-legacy-missing-xyz"));
        assert!(!storage.exists());
        assert!(storage.snapshot(1).unwrap().is_empty());
    }
}
