//! `UsenetStorage.desktop.kt`: the Usenet stores of the app's data, kept like the desktop's other
//! credentials and settings. Each upstream `DesktopStorage.store(name)` is a key prefix of the
//! port's global store (`ApiState::store_*`): `<store name>.<key>`.
//!
//! - `nuvio_usenet_sources`: profile-local sources (`profile_<id>`), credentials included. They
//!   are never part of profile or cloud sync, and the row is sealed at rest and scrubbed when
//!   removed, as the other provider tokens (`nuvio_storage::secrets`, SEC-07 / review RUS-05).
//! - `nuvio_usenet_performance`: device-local engine tuning, shared by profiles; never holds
//!   credentials or NZB URLs.
//! - `nuvio_usenet_indexer_state`, `nuvio_usenet_unplayable_releases`, `nuvio_usenet_source_stats`
//!   and the startup report store hold no credentials and are shared by profiles; only an account
//!   reset clears them.

use nuvio_engines::usenet::model::{UsenetConfiguration, UsenetSourceConfiguration};

use crate::api::ApiState;

pub(crate) const SOURCES_STORE: &str = "nuvio_usenet_sources";
pub(crate) const PERFORMANCE_STORE: &str = "nuvio_usenet_performance";
pub(crate) const INDEXER_STATE_STORE: &str = "nuvio_usenet_indexer_state";
pub(crate) const UNPLAYABLE_STORE: &str = "nuvio_usenet_unplayable_releases";
pub(crate) const STATS_STORE: &str = "nuvio_usenet_source_stats";
/// `UsenetStartupReports.PREFERENCES`.
pub(crate) const STARTUP_REPORTS_STORE: &str = "usenet_startup_diagnostics";
/// `UsenetStartupReports.KEY`.
pub(crate) const STARTUP_REPORT_KEY: &str = "lastReport";

/// What `UsenetPlatform.clearAll` clears. The engine settings stay, as upstream keeps them; the
/// sign-out wipe of the account's settings (`Database::replace_session`, upstream's
/// `DesktopStorage.wipe`) removes every store.
pub(crate) const CLEARED_STORES: [&str; 5] = [
    SOURCES_STORE,
    INDEXER_STATE_STORE,
    UNPLAYABLE_STORE,
    STATS_STORE,
    STARTUP_REPORTS_STORE,
];

pub(crate) fn store_key(store: &str, key: &str) -> String {
    format!("{store}.{key}")
}

pub(crate) fn sources_key(profile_id: i32) -> String {
    store_key(SOURCES_STORE, &format!("profile_{profile_id}"))
}

fn engine_key() -> String {
    store_key(PERFORMANCE_STORE, "configuration")
}

/// The Usenet stores of one account session's database.
pub(crate) struct UsenetStorage<'a> {
    api: &'a ApiState,
}

impl<'a> UsenetStorage<'a> {
    pub(crate) fn new(api: &'a ApiState) -> Self {
        Self { api }
    }

    /// `DesktopStorage.Store.clear`: removes every key of `store`.
    pub(crate) fn clear(&self, store: &str) {
        if let Err(error) = self
            .api
            .database()
            .remove_settings_with_prefix(&format!("{store}."))
        {
            log::warn!("Usenet store {store} not cleared: {error}");
        }
    }

    /// `DesktopUsenetSourceStorage.read`: sources that cannot be read fail; they must not be
    /// silently replaced by empty ones.
    pub(crate) fn sources(&self, profile_id: i32) -> Result<UsenetSourceConfiguration, String> {
        let stored = self
            .api
            .store_get(&sources_key(profile_id))
            .map_err(|error| error.to_string())?;
        match stored {
            None => Ok(UsenetSourceConfiguration::default()),
            Some(json) => serde_json::from_str(&json).map_err(|error| error.to_string()),
        }
    }

    /// `DesktopUsenetSourceStorage.update`: validated before it is written.
    pub(crate) fn save_sources(
        &self,
        profile_id: i32,
        value: &UsenetSourceConfiguration,
    ) -> Result<(), String> {
        value.validate()?;
        let json = serde_json::to_string(value).map_err(|error| error.to_string())?;
        self.api
            .store_set(&sources_key(profile_id), &json)
            .map_err(|error| error.to_string())
    }

    /// `DesktopUsenetSourceStorage.removeProfile`.
    pub(crate) fn remove_profile(&self, profile_id: i32) {
        let _ = self.api.store_remove(&sources_key(profile_id));
    }

    /// `DesktopUsenetEngineSettingsStorage.read`: unreadable settings are the defaults.
    pub(crate) fn engine_settings(&self) -> UsenetConfiguration {
        self.api
            .store_get(&engine_key())
            .ok()
            .flatten()
            .and_then(|json| serde_json::from_str::<UsenetConfiguration>(&json).ok())
            .map(|settings| settings.sanitized())
            .unwrap_or_default()
    }

    pub(crate) fn save_engine_settings(&self, value: &UsenetConfiguration) -> Result<(), String> {
        let json = serde_json::to_string(&value.sanitized()).map_err(|error| error.to_string())?;
        self.api
            .store_set(&engine_key(), &json)
            .map_err(|error| error.to_string())
    }

    /// `UsenetPlatform.clearAll`: every profile's sources and the device-local search state.
    pub(crate) fn clear_all(&self) {
        for store in CLEARED_STORES {
            self.clear(store);
        }
    }
}
