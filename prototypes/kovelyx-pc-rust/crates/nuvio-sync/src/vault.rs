use super::AuthError;

pub(crate) trait Vault: Send + Sync {
    fn read(&self) -> Result<Option<String>, AuthError>;
    fn write(&self, token: &str) -> Result<(), AuthError>;
    fn clear(&self) -> Result<(), AuthError>;
}

pub(crate) struct Keyring(pub String);

impl Keyring {
    fn entry(&self) -> Result<keyring::Entry, AuthError> {
        let service = nuvio_core::paths::CREDENTIAL_SERVICE;
        keyring::Entry::new(service, &format!("refresh:{}", self.0)).map_err(|_| AuthError::Storage)
    }
}

impl Vault for Keyring {
    fn read(&self) -> Result<Option<String>, AuthError> {
        match self.entry()?.get_password() {
            Ok(value) => Ok(Some(value)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(_) => Err(AuthError::Storage),
        }
    }

    fn write(&self, token: &str) -> Result<(), AuthError> {
        self.entry()?.set_password(token).map_err(|_| AuthError::Storage)
    }

    fn clear(&self) -> Result<(), AuthError> {
        match self.entry()?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(_) => Err(AuthError::Storage),
        }
    }
}
