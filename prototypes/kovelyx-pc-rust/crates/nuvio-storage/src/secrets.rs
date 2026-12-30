//! Encryption at rest for provider tokens in the `settings` table (SEC-07).
//!
//! Upstream keeps these values in plain `.properties` files. The port seals them with AES-256-GCM
//! under a random data key that the OS secret store protects (`nuvio_platform::secret_store`:
//! DPAPI on Windows, the Keychain on macOS, the Secret Service on Linux). This module only knows
//! the data key's bytes: which rows are secret, how a sealed value is written, and the cipher.
//!
//! A sealed value is `nuvio-enc:v1:<base64(nonce || ciphertext || tag)>`, authenticated with the
//! row's key as associated data, so a sealed value copied to another row does not open. Rows
//! written before this existed stay readable as plain text until the start-up migration seals
//! them ([`crate::Database::set_secret_cipher`]).

use std::sync::{Arc, RwLock};

use aes_gcm::aead::{Aead, AeadCore, KeyInit, OsRng, Payload};
use aes_gcm::{Aes256Gcm, Key, Nonce};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

/// Prefix of a sealed value.
pub const SEALED_PREFIX: &str = "nuvio-enc:v1:";
const NONCE_LEN: usize = 12;

/// Settings rows that hold a provider token, an API key or a pending device authorization, by
/// their unscoped name (`ProfileScopedKey.of` appends `_<profile>` for profiles above 1).
const SECRET_KEYS: &[&str] = &[
    // Trakt access + refresh token (`TraktAuthStorage`).
    "trakt_auth_state",
    // Simkl access token (`SimklAuthStorage`).
    "simkl_access_token",
    // MDBList sign-in payload and personal API key.
    "mdblist_auth_payload",
    "mdblist_api_key",
    // Personal TMDB and IntroDB keys (`ProviderCredentialSync`).
    "tmdb_api_key",
    "introdb_api_key",
    // Media server connections of older port builds, with their tokens inline.
    "media_servers_v1",
];

/// Raw (unscoped) prefixes: media server tokens (`server_credentials.credential.<ref>`), debrid
/// device authorizations in progress and each profile's built-in Usenet sources, with their NNTP
/// usernames, passwords and indexer API keys (`nuvio_usenet_sources.profile_<id>`, review RUS-05).
const SECRET_PREFIXES: &[&str] = &[
    "server_credentials.credential.",
    "debrid_pending_device_authorization_",
    "nuvio_usenet_sources.profile_",
];

/// `true` when the stored settings key `key` holds a secret.
pub fn is_secret_setting_key(key: &str) -> bool {
    let base = unscoped(key);
    SECRET_KEYS.contains(&base)
        || SECRET_PREFIXES.iter().any(|prefix| key.starts_with(prefix))
        // `DebridSettingsKeys.providerApiKeyKey`: `debrid_<provider>_api_key`.
        || (base.starts_with("debrid_") && base.ends_with("_api_key"))
}

static OBSERVER: std::sync::OnceLock<fn(&str)> = std::sync::OnceLock::new();

/// `observer` receives every secret value this process opens or stores, in clear: the app's log
/// hides them from then on (LOG-07). The first observer stays.
pub fn observe_secrets(observer: fn(&str)) {
    let _ = OBSERVER.set(observer);
}

/// Shows the observer the value of a secret row.
pub(crate) fn observed(key: &str, value: &str) {
    if let Some(observer) = OBSERVER.get()
        && is_secret_setting_key(key)
    {
        observer(value);
    }
}

/// `key` without a trailing `_<digits>` profile suffix.
fn unscoped(key: &str) -> &str {
    match key.rsplit_once('_') {
        Some((base, suffix)) if !suffix.is_empty() && suffix.bytes().all(|byte| byte.is_ascii_digit()) => {
            base
        }
        _ => key,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SecretError {
    #[error("the stored secret is malformed")]
    Malformed,
    #[error("the stored secret cannot be decrypted with this data key")]
    Decrypt,
    #[error("the secret cannot be encrypted")]
    Encrypt,
}

/// Seals and opens secret values. `aad` is the settings key the value belongs to.
pub trait SecretCipher: Send + Sync {
    fn seal(&self, aad: &[u8], plain: &[u8]) -> Result<Vec<u8>, SecretError>;
    fn open(&self, aad: &[u8], sealed: &[u8]) -> Result<Vec<u8>, SecretError>;
}

/// AES-256-GCM with a random 96-bit nonce per value.
pub struct AesGcmCipher(Aes256Gcm);

impl AesGcmCipher {
    pub fn new(key: &[u8; 32]) -> Self {
        Self(Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(key)))
    }
}

impl SecretCipher for AesGcmCipher {
    fn seal(&self, aad: &[u8], plain: &[u8]) -> Result<Vec<u8>, SecretError> {
        let nonce = Aes256Gcm::generate_nonce(&mut OsRng);
        let ciphertext = self
            .0
            .encrypt(&nonce, Payload { msg: plain, aad })
            .map_err(|_| SecretError::Encrypt)?;
        let mut sealed = Vec::with_capacity(NONCE_LEN + ciphertext.len());
        sealed.extend_from_slice(&nonce);
        sealed.extend_from_slice(&ciphertext);
        Ok(sealed)
    }

    fn open(&self, aad: &[u8], sealed: &[u8]) -> Result<Vec<u8>, SecretError> {
        if sealed.len() <= NONCE_LEN {
            return Err(SecretError::Malformed);
        }
        let (nonce, ciphertext) = sealed.split_at(NONCE_LEN);
        self.0
            .decrypt(Nonce::from_slice(nonce), Payload { msg: ciphertext, aad })
            .map_err(|_| SecretError::Decrypt)
    }
}

/// A new random 256-bit data key.
pub fn generate_data_key() -> [u8; 32] {
    Aes256Gcm::generate_key(&mut OsRng).into()
}

/// `true` when `value` is a sealed value.
pub fn is_sealed(value: &str) -> bool {
    value.starts_with(SEALED_PREFIX)
}

/// Seals `plain` for the settings key `key`.
pub fn seal_value(cipher: &dyn SecretCipher, key: &str, plain: &str) -> Result<String, SecretError> {
    let sealed = cipher.seal(key.as_bytes(), plain.as_bytes())?;
    Ok(format!("{SEALED_PREFIX}{}", STANDARD.encode(sealed)))
}

/// Opens a value written by [`seal_value`] for the same `key`.
pub fn open_value(cipher: &dyn SecretCipher, key: &str, stored: &str) -> Result<String, SecretError> {
    let encoded = stored.strip_prefix(SEALED_PREFIX).ok_or(SecretError::Malformed)?;
    let sealed = STANDARD.decode(encoded).map_err(|_| SecretError::Malformed)?;
    let plain = cipher.open(key.as_bytes(), &sealed)?;
    String::from_utf8(plain).map_err(|_| SecretError::Malformed)
}

pub(crate) type SharedCipher = Arc<RwLock<Option<Arc<dyn SecretCipher>>>>;

/// Database credential policy selected before any app stores are opened.
/// Non-app callers can retain the historical default, but both desktop frontends require sealing.
#[derive(Clone, Default)]
pub struct SecretProtection {
    pub(super) cipher: Option<Arc<dyn SecretCipher>>,
    pub(super) required: bool,
}

impl SecretProtection {
    /// Require a usable cipher for credential reads/writes. `None` keeps nonsecret settings
    /// working and leaves any existing credential values untouched.
    pub fn required(cipher: Option<Arc<dyn SecretCipher>>) -> Self {
        Self {
            cipher,
            required: true,
        }
    }
}

static DEFAULT_PROTECTION: RwLock<SecretProtection> = RwLock::new(SecretProtection {
    cipher: None,
    required: false,
});

/// Fallback frontend startup policy. An explicitly configured database does not need a global.
pub fn install_default_protection(protection: SecretProtection) {
    *DEFAULT_PROTECTION
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = protection;
}

/// Compatibility: install the cipher and require it for credential writes.
pub fn install_default_cipher(cipher: Arc<dyn SecretCipher>) {
    install_default_protection(SecretProtection::required(Some(cipher)));
}

pub(crate) fn default_protection() -> SecretProtection {
    DEFAULT_PROTECTION
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    const FAKE_KEY: [u8; 32] = [7; 32];

    #[test]
    fn secret_rows_are_recognised_by_name() {
        for key in [
            "trakt_auth_state",
            "trakt_auth_state_3",
            "simkl_access_token",
            "simkl_access_token_2",
            "mdblist_auth_payload",
            "mdblist_api_key_4",
            "tmdb_api_key",
            "introdb_api_key",
            "debrid_torbox_api_key",
            "debrid_real_debrid_api_key_2",
            "debrid_premiumize_api_key",
            "debrid_pending_device_authorization_realdebrid",
            "server_credentials.credential.kabc123",
            "media_servers_v1",
            "media_servers_v1_5",
            "nuvio_usenet_sources.profile_1",
            "nuvio_usenet_sources.profile_12",
        ] {
            assert!(is_secret_setting_key(key), "{key}");
        }
        for key in [
            "client_instance_id",
            "custom_server",
            "theme.key",
            "simkl_auth_metadata",
            "trakt_authorization_expired_reconnect",
            "debrid_enabled",
            "server_credentials.profile.1.connections",
            "server_credentials.index",
            "home_catalog_settings_2",
            "trakt_auth_state_extra",
            // Usenet stores without credentials (`usenet_storage.rs`).
            "nuvio_usenet_performance.configuration",
            "nuvio_usenet_indexer_state.state",
            "nuvio_usenet_unplayable_releases.releases",
            "nuvio_usenet_source_stats.stats",
        ] {
            assert!(!is_secret_setting_key(key), "{key}");
        }
    }

    #[test]
    fn sealed_values_round_trip_and_are_bound_to_their_row() {
        let cipher = AesGcmCipher::new(&FAKE_KEY);
        let sealed = seal_value(&cipher, "trakt_auth_state", "{\"access\":\"fake\"}").unwrap();
        assert!(is_sealed(&sealed));
        assert!(!sealed.contains("fake"));
        assert_eq!(
            open_value(&cipher, "trakt_auth_state", &sealed).unwrap(),
            "{\"access\":\"fake\"}"
        );
        // Every seal uses a fresh nonce.
        assert_ne!(
            sealed,
            seal_value(&cipher, "trakt_auth_state", "{\"access\":\"fake\"}").unwrap()
        );
        assert_eq!(
            open_value(&cipher, "simkl_access_token", &sealed),
            Err(SecretError::Decrypt)
        );
        let other = AesGcmCipher::new(&[8; 32]);
        assert_eq!(
            open_value(&other, "trakt_auth_state", &sealed),
            Err(SecretError::Decrypt)
        );
        assert_eq!(
            open_value(&cipher, "trakt_auth_state", "nuvio-enc:v1:!!"),
            Err(SecretError::Malformed)
        );
        assert_eq!(
            open_value(&cipher, "trakt_auth_state", "plain"),
            Err(SecretError::Malformed)
        );
    }

    #[test]
    fn generated_keys_differ() {
        assert_ne!(generate_data_key(), generate_data_key());
    }
}
