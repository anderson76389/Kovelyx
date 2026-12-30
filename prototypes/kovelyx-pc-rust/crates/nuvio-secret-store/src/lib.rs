//! The OS secret store that protects the data key of sealed provider tokens (SEC-07).
//!
//! - Windows: the key is protected with DPAPI for the current user (`CryptProtectData`, no UI)
//!   and the protected blob is kept in `<data dir>/secret-store.dpapi`. Another Windows account,
//!   or a copy of the file on another machine, cannot unprotect it.
//! - macOS: the key is a generic password in the login Keychain (`Kovelyx-Essai` /
//!   `settings-data-key`).
//! - Linux: the key is a secret in the Secret Service (GNOME Keyring, KWallet, KeePassXC…) under
//!   the same service and account names.
//!
//! When the OS store cannot be used, a protected frontend keeps its nonsecret settings available
//! while existing provider credentials remain untouched and new credential writes fail closed.

use std::path::Path;

/// Keychain / Secret Service service and account names.
pub const SERVICE: &str = match option_env!("NUVIO_APP_NAME") {
    // A build for a test (`nuvio_core::paths`).
    Some(name) => name,
    None => "Kovelyx-Essai",
};
pub const ACCOUNT: &str = "settings-data-key";
/// Windows: the DPAPI-protected key in the data directory.
pub const DPAPI_FILE: &str = "secret-store.dpapi";

/// Where the data key came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeySource {
    Dpapi,
    Keychain,
    SecretService,
}

/// The data key and whether it was created by this call.
pub struct DataKey {
    pub bytes: [u8; 32],
    pub source: KeySource,
    pub created: bool,
    /// A stored key existed but could not be read and was replaced: rows sealed with it read
    /// as signed out.
    pub replaced: bool,
}

impl std::fmt::Debug for DataKey {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("DataKey")
            .field("source", &self.source)
            .field("created", &self.created)
            .field("replaced", &self.replaced)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SecretStoreError {
    #[error("the OS secret store is not available: {0}")]
    Unavailable(String),
    #[error("the OS secret store refused the data key: {0}")]
    Failed(String),
}

/// Loads the data key from the OS secret store, or creates one with `generate` and stores it.
/// `data_dir` is the app data directory (only used on Windows, for the protected blob).
pub fn load_or_create_data_key(
    data_dir: &Path,
    generate: impl FnOnce() -> [u8; 32],
) -> Result<DataKey, SecretStoreError> {
    platform::load_or_create(data_dir, generate)
}

/// Prepare shared app data/cache roots and select the protected database policy. The provider
/// can be injected by isolated tests, but production frontends use only the OS secret store.
pub fn prepare_storage(
    root: &Path,
    cache: Option<&Path>,
    provider: impl FnOnce(&Path) -> Result<DataKey, SecretStoreError>,
) -> std::io::Result<nuvio_storage::secrets::SecretProtection> {
    create_private_dir(root)?;
    if let Some(cache) = cache {
        create_private_dir(cache)?;
    }
    let cipher: Option<std::sync::Arc<dyn nuvio_storage::secrets::SecretCipher>> = match provider(root) {
        Ok(mut key) => {
            if key.replaced {
                log::warn!(
                    "The prior OS data key was unreadable; previously sealed provider sign-ins may need to be restored."
                );
            }
            let cipher = nuvio_storage::secrets::AesGcmCipher::new(&key.bytes);
            key.bytes.fill(0);
            Some(std::sync::Arc::new(cipher))
        }
        Err(_) => {
            log::warn!(
                "OS secret store unavailable; provider credentials are disabled until it can be unlocked."
            );
            None
        }
    };
    Ok(nuvio_storage::secrets::SecretProtection::required(cipher))
}

pub fn prepare_os_storage(
    root: &Path,
    cache: Option<&Path>,
) -> std::io::Result<nuvio_storage::secrets::SecretProtection> {
    prepare_storage(root, cache, |root| {
        // The two frontends can both start on a fresh install. Serialize first provisioning
        // for the common OS identity so they cannot each seal rows under different new keys.
        let lock = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(root.join("secret-store.lock"))
            .map_err(|error| SecretStoreError::Unavailable(error.to_string()))?;
        lock.try_lock()
            .map_err(|error| SecretStoreError::Unavailable(error.to_string()))?;
        load_or_create_data_key(root, nuvio_storage::secrets::generate_data_key)
    })
}

fn key_from(bytes: &[u8]) -> Option<[u8; 32]> {
    bytes.try_into().ok()
}

#[cfg(windows)]
mod platform {
    use super::{DPAPI_FILE, DataKey, KeySource, SecretStoreError, key_from};
    use std::path::Path;

    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    };
    use windows::core::w;

    pub(super) fn load_or_create(
        data_dir: &Path,
        generate: impl FnOnce() -> [u8; 32],
    ) -> Result<DataKey, SecretStoreError> {
        let path = data_dir.join(DPAPI_FILE);
        let mut replaced = false;
        match std::fs::read(&path) {
            Ok(blob) => match unprotect(&blob).ok().as_deref().and_then(key_from) {
                Some(bytes) => {
                    return Ok(DataKey {
                        bytes,
                        source: KeySource::Dpapi,
                        created: false,
                        replaced: false,
                    });
                }
                None => {
                    // Another user's or machine's blob (a copied profile): keep it aside, never
                    // delete it, and start with a new key so signing in again works.
                    log::warn!("the stored data key cannot be unprotected; creating a new one");
                    let _ = std::fs::rename(&path, path.with_extension("dpapi.unreadable"));
                    replaced = true;
                }
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(SecretStoreError::Unavailable(error.to_string())),
        }
        let bytes = generate();
        let blob = protect(&bytes)?;
        std::fs::create_dir_all(data_dir).map_err(|error| SecretStoreError::Failed(error.to_string()))?;
        let temporary = path.with_extension("dpapi.tmp");
        std::fs::write(&temporary, &blob)
            .and_then(|()| std::fs::rename(&temporary, &path))
            .map_err(|error| SecretStoreError::Failed(error.to_string()))?;
        Ok(DataKey {
            bytes,
            source: KeySource::Dpapi,
            created: true,
            replaced,
        })
    }

    /// `CryptProtectData` for the current user, never showing UI.
    pub(super) fn protect(plain: &[u8]) -> Result<Vec<u8>, SecretStoreError> {
        let input = CRYPT_INTEGER_BLOB {
            cbData: plain.len() as u32,
            pbData: plain.as_ptr() as *mut u8,
        };
        let mut output = CRYPT_INTEGER_BLOB::default();
        // SAFETY: `input` points at `plain`, alive for the call; `output` is filled by the API and
        // released with `LocalFree` in `take_blob`.
        unsafe {
            CryptProtectData(
                &input,
                w!("Kovelyx-Essai settings data key"),
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        }
        .map_err(|error| SecretStoreError::Failed(error.message()))?;
        Ok(take_blob(output))
    }

    /// `CryptUnprotectData` for the current user, never showing UI.
    pub(super) fn unprotect(blob: &[u8]) -> Result<Vec<u8>, SecretStoreError> {
        let input = CRYPT_INTEGER_BLOB {
            cbData: blob.len() as u32,
            pbData: blob.as_ptr() as *mut u8,
        };
        let mut output = CRYPT_INTEGER_BLOB::default();
        // SAFETY: as in `protect`.
        unsafe {
            CryptUnprotectData(
                &input,
                None,
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        }
        .map_err(|error| SecretStoreError::Failed(error.message()))?;
        Ok(take_blob(output))
    }

    /// Copies a DPAPI output blob, zeroes it and frees it.
    fn take_blob(blob: CRYPT_INTEGER_BLOB) -> Vec<u8> {
        if blob.pbData.is_null() {
            return Vec::new();
        }
        // SAFETY: DPAPI returned `cbData` bytes at `pbData`, allocated with `LocalAlloc`.
        unsafe {
            let bytes = std::slice::from_raw_parts_mut(blob.pbData, blob.cbData as usize);
            let copy = bytes.to_vec();
            bytes.fill(0);
            LocalFree(Some(HLOCAL(blob.pbData.cast())));
            copy
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
mod platform {
    use super::{ACCOUNT, DataKey, KeySource, SERVICE, SecretStoreError, key_from};
    use std::path::Path;

    const SOURCE: KeySource = if cfg!(target_os = "macos") {
        KeySource::Keychain
    } else {
        KeySource::SecretService
    };

    pub(super) fn load_or_create(
        _data_dir: &Path,
        generate: impl FnOnce() -> [u8; 32],
    ) -> Result<DataKey, SecretStoreError> {
        let entry = keyring::Entry::new(SERVICE, ACCOUNT)
            .map_err(|error| SecretStoreError::Unavailable(error.to_string()))?;
        let mut replaced = false;
        match entry.get_secret() {
            Ok(secret) => match key_from(&secret) {
                Some(bytes) => {
                    return Ok(DataKey {
                        bytes,
                        source: SOURCE,
                        created: false,
                        replaced: false,
                    });
                }
                None => {
                    log::warn!("the stored data key is malformed; creating a new one");
                    replaced = true;
                }
            },
            Err(keyring::Error::NoEntry) => {}
            Err(error) => return Err(SecretStoreError::Unavailable(error.to_string())),
        }
        let bytes = generate();
        entry
            .set_secret(&bytes)
            .map_err(|error| SecretStoreError::Failed(error.to_string()))?;
        Ok(DataKey {
            bytes,
            source: SOURCE,
            created: true,
            replaced,
        })
    }
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
mod platform {
    use super::{DataKey, SecretStoreError};
    use std::path::Path;

    pub(super) fn load_or_create(
        _data_dir: &Path,
        _generate: impl FnOnce() -> [u8; 32],
    ) -> Result<DataKey, SecretStoreError> {
        Err(SecretStoreError::Unavailable(
            "no secret store on this platform".into(),
        ))
    }
}

/// Unix: creates `dir` (and missing parents) and narrows it to `0700`, so nothing in the app's
/// data or cache folder is readable by other users (SEC-07). Elsewhere it only creates `dir`.
pub fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn injected_frontends_reopen_sealed_rows_without_using_the_os_store() {
        use nuvio_storage::{Database, StorageError};
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path().join("data");
        let cache = temp.path().join("cache");
        let location = data.join("fixture.db");
        let key = "nuvio_usenet_sources.profile_3";
        let value = "generated-fixture-only";
        let injected = |root: &Path| {
            assert_eq!(root, data);
            Ok(DataKey {
                bytes: [0x53; 32],
                source: KeySource::SecretService,
                created: false,
                replaced: false,
            })
        };
        {
            let protection = prepare_storage(&data, Some(&cache), injected).unwrap();
            let fallback = Database::open_with_protection(&location, protection).unwrap();
            fallback.set_setting(key, value).unwrap();
            fallback
                .set_setting("desktop_navigation_layout_3", "Sidebar")
                .unwrap();
            drop(fallback);
            let reopened = std::fs::read(&location).unwrap();
            assert!(
                reopened
                    .windows(nuvio_storage::secrets::SEALED_PREFIX.len())
                    .any(|b| b == nuvio_storage::secrets::SEALED_PREFIX.as_bytes())
            );
            assert!(!reopened.windows(value.len()).any(|b| b == value.as_bytes()));
        }
        {
            let unavailable = prepare_storage(&data, Some(&cache), |_| {
                Err(SecretStoreError::Unavailable("fixture".into()))
            })
            .unwrap();
            let native = Database::open_with_protection(&location, unavailable).unwrap();
            let scoped = native.session_handle();
            assert_eq!(scoped.get_setting(key).unwrap(), None);
            assert!(matches!(
                scoped.set_setting(key, "not-permitted"),
                Err(StorageError::SecretsUnavailable)
            ));
            assert!(matches!(
                scoped.get_or_init_setting(key, |_| "not-permitted".into()),
                Err(StorageError::SecretsUnavailable)
            ));
            assert_eq!(
                scoped
                    .get_setting("desktop_navigation_layout_3")
                    .unwrap()
                    .as_deref(),
                Some("Sidebar")
            );
            scoped
                .set_setting("desktop_navigation_layout_3", "TopBar")
                .unwrap();
        }
        let restored = Database::open_with_protection(
            &location,
            prepare_storage(&data, Some(&cache), injected).unwrap(),
        )
        .unwrap();
        assert_eq!(restored.get_setting(key).unwrap().as_deref(), Some(value));
        assert_eq!(
            restored
                .get_setting("desktop_navigation_layout_3")
                .unwrap()
                .as_deref(),
            Some("TopBar")
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for dir in [data, cache] {
                assert_eq!(
                    std::fs::metadata(dir).unwrap().permissions().mode() & 0o777,
                    0o700
                );
            }
        }
    }

    #[test]
    fn private_dirs_are_created() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("Kovelyx-Essai").join("nested");
        create_private_dir(&dir).unwrap();
        assert!(dir.is_dir());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
                0o700
            );
        }
    }

    /// DPAPI with a fake key in a temporary folder (never the app's data folder).
    #[cfg(windows)]
    #[test]
    fn dpapi_protects_and_restores_the_data_key() {
        let dir = tempfile::tempdir().unwrap();
        let first = load_or_create_data_key(dir.path(), || [9; 32]).unwrap();
        assert!(first.created && !first.replaced);
        assert_eq!(first.source, KeySource::Dpapi);
        let blob = std::fs::read(dir.path().join(DPAPI_FILE)).unwrap();
        assert!(
            !blob.windows(32).any(|window| window == [9; 32]),
            "the key is not stored in clear"
        );
        let again = load_or_create_data_key(dir.path(), || panic!("the stored key is reused")).unwrap();
        assert_eq!(again.bytes, [9; 32]);
        assert!(!again.created);

        // A blob DPAPI cannot open (another user's or machine's) is kept aside, never deleted.
        std::fs::write(dir.path().join(DPAPI_FILE), b"not a dpapi blob").unwrap();
        let replaced = load_or_create_data_key(dir.path(), || [10; 32]).unwrap();
        assert!(replaced.created && replaced.replaced);
        assert_eq!(replaced.bytes, [10; 32]);
        assert!(dir.path().join("secret-store.dpapi.unreadable").exists());
        assert_eq!(
            load_or_create_data_key(dir.path(), || panic!("reused"))
                .unwrap()
                .bytes,
            [10; 32]
        );
    }

    #[test]
    fn the_key_debug_output_hides_the_bytes() {
        let key = DataKey {
            bytes: [0xAB; 32],
            source: KeySource::Dpapi,
            created: true,
            replaced: false,
        };
        let text = format!("{key:?}");
        assert!(
            !text.contains("171") && !text.to_lowercase().contains("ab, "),
            "{text}"
        );
    }
}
