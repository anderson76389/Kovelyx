//! Persistence for NuvioDesktop-rs.
//!
//! - [`db::Database`]: SQLite (`nuvio.db`, WAL) for addons, library and search history.
//! - [`secrets`]: provider tokens sealed at rest in the `settings` table (SEC-07).
//! - [`settings_file::SettingsFile`]: `settings.json` written atomically.
//! - [`legacy::LegacyDesktopStorage`]: read-only importer for NuvioDesktop's
//!   `DesktopStorage` `.properties` stores.
//!
//! Depends only on `nuvio-core`; never on Tauri.

pub mod app_language;
pub mod db;
pub mod legacy;
pub mod library_sync;
pub mod properties;
pub mod secrets;
pub mod settings_file;

pub use db::{Database, StoredAddon};
pub use legacy::{LegacyAddon, LegacyDesktopStorage, LegacySnapshot};
pub use library_sync::{LibraryDeltaEvent, LibraryPending, LibrarySyncKey};
pub use settings_file::SettingsFile;

#[derive(Debug, thiserror::Error)]
pub enum StorageError {
    #[error(
        "The OS credential store is unavailable. Unlock it and restart Nuvio to use provider credentials."
    )]
    SecretsUnavailable,
    #[error("Account session closed")]
    SessionClosed,
    #[error("database error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("I/O error: {0}")]
    Io(String),
    #[error("serialization error: {0}")]
    Serde(String),
}

/// `ProfileScopedKey.of`: settings of profile `n` are stored as `key_n`. Profile 1 keeps the
/// unscoped key so the single-profile data written before profiles existed stays in place.
pub fn profile_setting_key(key: &str, profile_id: i32) -> String {
    if profile_id <= 1 {
        key.to_owned()
    } else {
        format!("{key}_{profile_id}")
    }
}

/// Local track choices are keyed by bounded catalog IDs, never a locator or credential.
pub fn valid_player_track_title_id(title: &str) -> bool {
    let locator = ["http:", "https:", "file:", "ftp:", "magnet:", "torrent:"]
        .iter()
        .any(|scheme| title.to_ascii_lowercase().starts_with(scheme));
    // The existing profile key appends "_N" for siblings. Excluding underscores
    // prevents a profile-1 ID from aliasing another profile's suffixed key.
    !locator
        && title.len() <= 256
        && !title.contains("..")
        && title.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && title
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'.' | b':'))
}
