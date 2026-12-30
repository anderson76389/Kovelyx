//! `settings.json`, written atomically: `settings.json.tmp` + `sync_all()` + `rename()`.

use std::io::Write;
use std::path::{Path, PathBuf};

use nuvio_core::settings::AppSettings;

use crate::StorageError;

#[derive(Debug, Clone)]
pub struct SettingsFile {
    path: PathBuf,
}

impl SettingsFile {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Loads settings; a missing or unreadable file yields defaults (a corrupt file is kept
    /// aside as `settings.json.corrupt` so it is never silently lost).
    pub fn load(&self) -> AppSettings {
        let text = match std::fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return AppSettings::default(),
            Err(error) => {
                log::warn!("could not read {}: {error}", self.path.display());
                return AppSettings::default();
            }
        };
        match serde_json::from_str(&text) {
            Ok(settings) => settings,
            Err(error) => {
                log::warn!("{} is corrupt ({error}); using defaults", self.path.display());
                let _ = std::fs::rename(&self.path, self.path.with_extension("json.corrupt"));
                AppSettings::default()
            }
        }
    }

    pub fn save(&self, settings: &AppSettings) -> Result<(), StorageError> {
        let json = serde_json::to_vec_pretty(settings).map_err(|e| StorageError::Serde(e.to_string()))?;
        write_atomically(&self.path, &json)
    }
}

/// Writes `bytes` to `path` through a synced temporary file and an atomic rename.
pub fn write_atomically(path: &Path, bytes: &[u8]) -> Result<(), StorageError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| StorageError::Io(e.to_string()))?;
    }
    let tmp = path.with_extension(match path.extension() {
        Some(ext) => format!("{}.tmp", ext.to_string_lossy()),
        None => "tmp".to_string(),
    });
    let io = |e: std::io::Error| StorageError::Io(format!("{}: {e}", path.display()));
    {
        let mut file = std::fs::File::create(&tmp).map_err(io)?;
        file.write_all(bytes).map_err(io)?;
        file.sync_all().map_err(io)?;
    }
    std::fs::rename(&tmp, path).map_err(io)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use nuvio_core::theme::AppTheme;

    #[test]
    fn saves_atomically_and_recovers_from_corruption() {
        let dir = std::env::temp_dir().join(format!("nuvio-rs-settings-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let file = SettingsFile::new(dir.join("settings.json"));
        assert_eq!(file.load(), AppSettings::default());

        let mut settings = AppSettings::default();
        settings.appearance.theme = AppTheme::Ocean;
        settings.network.ipv4_only = true;
        file.save(&settings).unwrap();
        assert!(!dir.join("settings.json.tmp").exists());
        assert_eq!(file.load(), settings);

        std::fs::write(file.path(), "{ not json").unwrap();
        assert_eq!(file.load(), AppSettings::default());
        assert!(dir.join("settings.json.corrupt").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
