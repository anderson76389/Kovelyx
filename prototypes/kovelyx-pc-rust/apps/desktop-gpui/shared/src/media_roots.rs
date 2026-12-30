//! Trusted UNC roots for the player allow-list (fix review RSEC-01).
//!
//! SEC-05 refuses every network path, so a download under a roaming `%APPDATA%` that Windows
//! folder redirection moved to a file server could not play. The app's own data directory is the
//! one UNC root the player, the external player path and `normalize_source` trust: the user's
//! profile already signs in to that server.

use std::path::Path;
use std::sync::OnceLock;

static ROOTS: OnceLock<Vec<String>> = OnceLock::new();

/// Records the app data directory as a trusted root when it is a UNC path (Windows only).
pub(crate) fn init(data_dir: &Path) {
    let _ = ROOTS.set(roots_for(data_dir));
}

/// The trusted UNC roots (empty unless the app data directory is on a file server).
pub(crate) fn trusted() -> Vec<String> {
    ROOTS.get().cloned().unwrap_or_default()
}

fn roots_for(data_dir: &Path) -> Vec<String> {
    if !cfg!(windows) {
        return Vec::new();
    }
    nuvio_core::media_source::unc_root(&data_dir.to_string_lossy())
        .into_iter()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_redirected_app_data_directory_is_a_root() {
        let local = roots_for(Path::new(r"C:\Users\someone\AppData\Roaming\Kovelyx-Essai"));
        assert!(local.is_empty());
        let redirected = roots_for(Path::new(
            r"\\fileserver\profiles$\someone\AppData\Roaming\Kovelyx-Essai",
        ));
        if cfg!(windows) {
            assert_eq!(
                redirected,
                vec![r"\\fileserver\profiles$\someone\AppData\Roaming\Kovelyx-Essai".to_owned()]
            );
        } else {
            assert!(redirected.is_empty());
        }
    }
}
