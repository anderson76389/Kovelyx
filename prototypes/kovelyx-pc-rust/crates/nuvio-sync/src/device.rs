use nuvio_storage::{Database, StorageError};
use rand::Rng;
use serde::Serialize;

pub(super) const ID_KEY: &str = "client_instance_id";
const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";

/// `SyncClientIdentity.currentClientId`: the stored id (repaired or created when invalid), kept
/// for the rest of the process like `cachedClientId`. An account wipe deletes the stored row
/// (`DesktopStorage.wipe` deletes `nuvio_sync_client_identity`), so the next launch creates a new
/// id while this process keeps using the remembered one.
pub fn installation_id(db: &Database) -> Result<String, StorageError> {
    if let Some(id) = db.remembered_installation_id() {
        return Ok(id);
    }
    let id = stored_or_new_installation_id(db)?;
    db.remember_installation_id(&id);
    Ok(id)
}

fn stored_or_new_installation_id(db: &Database) -> Result<String, StorageError> {
    db.get_or_init_setting(ID_KEY, |stored| {
        if let Some(value) = stored.map(str::trim).filter(|value| {
            (16..=96).contains(&value.chars().count())
                && value
                    .chars()
                    .all(|ch| ch.is_alphanumeric() || matches!(ch, '-' | '_'))
        }) {
            return value.to_owned();
        }
        let mut rng = rand::rng();
        let suffix: String = (0..32)
            .map(|_| ALPHABET[rng.random_range(0..ALPHABET.len())] as char)
            .collect();
        format!("nuvio-mobile-{suffix}")
    })
}

#[derive(Serialize)]
pub struct Device {
    p_installation_id: String,
    p_client_name: &'static str,
    p_client_version: String,
    p_platform: String,
    pub(super) p_device_name: String,
}

impl Device {
    pub fn current(db: &Database, version: &str) -> Result<Self, StorageError> {
        let info = os_info::get();
        let name = match info.os_type() {
            os_info::Type::Windows => info.edition().unwrap_or("Windows"),
            os_info::Type::Macos => "Mac OS X",
            _ => "Linux",
        };
        let device_name = ["COMPUTERNAME", "HOSTNAME"]
            .into_iter()
            .filter_map(|key| std::env::var(key).ok())
            .chain(std::iter::once_with(|| {
                hostname::get().unwrap_or_default().to_string_lossy().into_owned()
            }))
            .map(|value| value.trim().to_owned())
            .find(|value| !value.is_empty())
            .unwrap_or_else(|| format!("{name} device"));
        Ok(Self {
            p_installation_id: installation_id(db)?,
            p_client_name: "Nuvio Desktop",
            p_client_version: version.to_owned(),
            p_platform: format!("{name} {}", info.version()),
            p_device_name: device_name,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repairs_invalid_ids_and_reuses_the_installation() {
        let db = Database::open_in_memory().unwrap();
        db.set_setting(ID_KEY, "bad id").unwrap();
        let id = installation_id(&db).unwrap();
        let suffix = id.strip_prefix("nuvio-mobile-").unwrap();
        assert_eq!(suffix.len(), 32);
        assert!(suffix.bytes().all(|byte| ALPHABET.contains(&byte)));
        assert_eq!(installation_id(&db).unwrap(), id);
        assert_eq!(db.get_setting(ID_KEY).unwrap().as_deref(), Some(id.as_str()));
        let other = Database::open_in_memory().unwrap();
        other.set_setting(ID_KEY, "  existing-install_01  ").unwrap();
        assert_eq!(installation_id(&other).unwrap(), "existing-install_01");
    }

    /// Destructive-ops DEL-06: a wiped row does not change the id of the running process
    /// (`cachedClientId`); the next launch, with a fresh handle, creates a new one.
    #[test]
    fn a_wiped_row_keeps_the_process_id_until_the_next_launch() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("account.db");
        let db = Database::open(&path).unwrap();
        let id = installation_id(&db).unwrap();
        db.remove_setting(ID_KEY).unwrap();
        assert_eq!(installation_id(&db.session_handle()).unwrap(), id);
        assert_eq!(db.get_setting(ID_KEY).unwrap(), None);
        drop(db);
        let relaunched = Database::open(&path).unwrap();
        assert_ne!(installation_id(&relaunched).unwrap(), id);
    }
}
