//! Runtime data directory naming.
//!
//! During the parallel phase NuvioDesktop-rs writes only to its own directories
//! (`Kovelyx-Essai` / `kovelyx-essai`), never to the Compose app's `Nuvio` / `nuvio` folders.
//! These helpers are pure: callers pass the platform base directories in.

use std::path::{Path, PathBuf};

/// Directory name under `%APPDATA%` / `%LOCALAPPDATA%` (Windows) and
/// `~/Library/Application Support` / `~/Library/Caches` (macOS).
pub const APP_DIR_NAME: &str = named("Kovelyx-Essai");
/// Directory name under `$XDG_CONFIG_HOME` / `$XDG_CACHE_HOME` (Linux).
pub const APP_DIR_NAME_LINUX: &str = named("kovelyx-essai");
/// The service that the system's store keeps the session of an account under.
pub const CREDENTIAL_SERVICE: &str = named("Kovelyx-Essai");

/// A build for a test has a name of its own (`NUVIO_APP_NAME` while it is compiled), and with it its
/// own data, caches and session. It then lives beside the installed app and changes nothing of it.
const fn named(usual: &'static str) -> &'static str {
    match option_env!("NUVIO_APP_NAME") {
        Some(name) => name,
        None => usual,
    }
}
/// Directory names used by NuvioDesktop (Compose). Read-only for optional imports.
pub const LEGACY_APP_DIR_NAMES: [&str; 2] = ["Nuvio", "nuvio"];

/// Host operating system families supported by the desktop app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostOs {
    Windows,
    MacOs,
    Linux,
}

impl HostOs {
    /// The OS this binary was compiled for.
    pub const fn current() -> Self {
        if cfg!(target_os = "windows") {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::MacOs
        } else {
            Self::Linux
        }
    }

    /// Stable lowercase name exposed to the UI (`data-platform` attribute).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Windows => "windows",
            Self::MacOs => "macos",
            Self::Linux => "linux",
        }
    }

    /// The app directory name for this OS.
    pub const fn app_dir_name(self) -> &'static str {
        match self {
            Self::Linux => APP_DIR_NAME_LINUX,
            _ => APP_DIR_NAME,
        }
    }
}

/// Resolves the NuvioDesktop-rs directory below a platform base directory
/// (for example `%APPDATA%` → `%APPDATA%\Kovelyx-Essai`).
pub fn app_dir(base: &Path, os: HostOs) -> PathBuf {
    base.join(os.app_dir_name())
}

/// Resolves a named sub-directory of the NuvioDesktop-rs directory below `base`.
pub fn app_subdir(base: &Path, os: HostOs, name: &str) -> PathBuf {
    app_dir(base, os).join(name)
}

/// Returns `true` when `path` points inside a legacy NuvioDesktop (Compose) directory
/// directly below `base`. Writers use it as a guard: those folders are read-only.
pub fn is_legacy_app_path(base: &Path, path: &Path) -> bool {
    LEGACY_APP_DIR_NAMES
        .iter()
        .any(|name| path.starts_with(base.join(name)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_and_macos_use_capitalized_isolated_dir() {
        let base = Path::new("C:/Users/test/AppData/Roaming");
        assert_eq!(app_dir(base, HostOs::Windows), base.join("Kovelyx-Essai"));
        assert_eq!(app_dir(base, HostOs::MacOs), base.join("Kovelyx-Essai"));
    }

    #[test]
    fn linux_uses_lowercase_isolated_dir() {
        let base = Path::new("/home/test/.config");
        assert_eq!(app_dir(base, HostOs::Linux), base.join("kovelyx-essai"));
    }

    #[test]
    fn isolated_dirs_are_never_legacy_dirs() {
        let base = Path::new("C:/Users/test/AppData/Local");
        for os in [HostOs::Windows, HostOs::MacOs, HostOs::Linux] {
            let dir = app_subdir(base, os, "WebView2");
            assert!(
                !is_legacy_app_path(base, &dir),
                "{dir:?} must not be a legacy path"
            );
        }
        assert!(is_legacy_app_path(base, &base.join("Nuvio").join("WebView2")));
        assert!(is_legacy_app_path(base, &base.join("nuvio")));
    }

    #[test]
    fn host_os_names_match_ui_contract() {
        assert_eq!(HostOs::Windows.as_str(), "windows");
        assert_eq!(HostOs::MacOs.as_str(), "macos");
        assert_eq!(HostOs::Linux.as_str(), "linux");
    }
}
