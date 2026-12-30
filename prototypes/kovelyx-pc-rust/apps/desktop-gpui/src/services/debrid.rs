//! Debrid accounts behind stream results: which torrents the account already holds, and the link
//! a chosen result plays from. Keys and links stay in this module and the player, never in the UI.
use super::{Data, Result};
use nuvio_core::{streams::StreamItem, ui_text::marker};
use nuvio_engines::debrid::{
    direct_resolver::{DirectDebridPlayableResult, DirectDebridPlaybackResolver},
    provider_apis::DebridProviderApis,
    settings::{DebridSettings, DebridSettingsRepository, DebridSettingsStore},
};
pub(crate) use nuvio_gpui_tracking::debrid::{
    DebridProviderStatus as Provider, DebridSettingsChange as Change,
};
use nuvio_gpui_tracking::{
    Manager,
    debrid::{self as release, DebridSettingsView as View, DebridShell},
};
use nuvio_net::{HttpClient, NetConfig, NetError};
use std::{
    sync::{Arc, Mutex, PoisonError, RwLock},
    time::Duration,
};

/// The upstream desktop client's connect and read timeout.
const TIMEOUT: Duration = Duration::from_secs(60);

/// `DirectDebridPlaybackResolver` with the links it resolved for this profile, and the settings
/// the last search or playback read, so drawing a result never reads the database.
#[derive(Clone)]
pub(crate) struct Debrid {
    resolver: Arc<DirectDebridPlaybackResolver>,
    current: Arc<RwLock<Arc<DebridSettings>>>,
    sign_in: Arc<Mutex<Option<SignIn>>>,
}

/// What the dialog of a sign-in with a code shows (`DebridDeviceAuthUiState`).
#[derive(Clone, Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SignIn {
    pub(crate) provider_id: String,
    pub(crate) is_starting: bool,
    pub(crate) is_polling: bool,
    pub(crate) user_code: Option<String>,
    pub(crate) verification_url: Option<String>,
    pub(crate) friendly_verification_url: Option<String>,
    /// The name of a text between two marks, or a sentence of the service.
    pub(crate) status_message: Option<String>,
    pub(crate) status_is_error: bool,
    /// The service answered with a token.
    pub(crate) connected: bool,
}

/// What the settings page shows: everything but the keys themselves.
pub(crate) struct Accounts {
    pub(crate) view: View,
    pub(crate) sign_in: Option<SignIn>,
}

impl Debrid {
    pub(super) fn new() -> std::result::Result<Self, NetError> {
        let http = HttpClient::with_read_timeout(NetConfig::default(), TIMEOUT, TIMEOUT)?;
        Ok(Self::with_apis(DebridProviderApis::new(http, Default::default())))
    }

    pub(super) fn with_apis(apis: DebridProviderApis) -> Self {
        Self {
            resolver: Arc::new(DirectDebridPlaybackResolver::new(Arc::new(apis))),
            current: Default::default(),
            sign_in: Arc::default(),
        }
    }

    pub(super) fn apis(&self) -> &DebridProviderApis {
        self.resolver.apis()
    }

    /// The settings or the accounts are different (`debrid-changed`).
    pub(super) fn changed(&self, payload: &serde_json::Value) {
        self.resolver.clear();
        let sign_in = payload.get("deviceAuth").cloned();
        let sign_in = sign_in.and_then(|state| serde_json::from_value(state).ok());
        *self.sign_in.lock().unwrap_or_else(PoisonError::into_inner) = sign_in;
    }

    fn current(&self) -> Arc<DebridSettings> {
        self.current
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// The profile's saved debrid settings, read only: a stream search never rewrites them.
struct SavedSettings<'a>(&'a Data);

impl DebridSettingsStore for SavedSettings<'_> {
    fn get(&self, key: &str) -> Option<String> {
        self.0.preference(key).ok().flatten()
    }
    fn set(&self, _: &str, _: &str) {}
    fn remove(&self, _: &str) {}
}

/// The settings page. Changes are the release's own code (`nuvio-gpui-tracking`), which tells of them
/// with `debrid-changed`; reading for the page never writes.
impl Data {
    pub(crate) fn debrid_accounts(&self) -> Accounts {
        let sign_in = self.debrid.sign_in.lock();
        Accounts {
            view: View::from(&*self.debrid_settings()),
            sign_in: sign_in.unwrap_or_else(PoisonError::into_inner).clone(),
        }
    }
    pub(crate) async fn change_debrid(&self, change: Change) -> Result<()> {
        let (app, api) = (self.tracking().app(), self.tracking().api());
        let shell = app.clone();
        release::debrid_settings_update(app, api, shell.state::<DebridShell>(), change).await?;
        Ok(())
    }
    /// Checks the key with its service and keeps it. An empty one takes the account away.
    pub(crate) async fn set_debrid_key(&self, provider: String, key: String) -> Result<()> {
        let (app, api) = (self.tracking().app(), self.tracking().api());
        let shell = app.clone();
        release::debrid_set_api_key(app, api, shell.state::<DebridShell>(), provider, key).await?;
        Ok(())
    }
    pub(crate) async fn begin_debrid_sign_in(&self, provider: String, again: bool) -> Result<()> {
        let (app, api) = (self.tracking().app(), self.tracking().api());
        let shell = app.clone();
        release::debrid_device_auth_open(app, api, shell.state::<DebridShell>(), provider, again).await?;
        Ok(())
    }
    /// Stops asking the service. The code stays valid, and opening the dialog again goes on with it.
    pub(crate) fn leave_debrid_sign_in(&self) {
        let app = self.tracking().app();
        let shell = app.clone();
        let _ = release::debrid_device_auth_close(app, shell.state(), shell.state::<DebridShell>());
    }
    pub(crate) fn disconnect_debrid(&self, provider: String) -> Result<()> {
        let (app, api) = (self.tracking().app(), self.tracking().api());
        let shell = app.clone();
        release::debrid_disconnect(app, api, shell.state::<DebridShell>(), provider)?;
        Ok(())
    }
}

impl Data {
    /// `DebridSettingsRepository.snapshot()` for this profile.
    pub(super) fn debrid_settings(&self) -> Arc<DebridSettings> {
        let settings = Arc::new(DebridSettingsRepository::load(&SavedSettings(self)).into_settings());
        *self
            .debrid
            .current
            .write()
            .unwrap_or_else(PoisonError::into_inner) = settings.clone();
        settings
    }

    /// Whether some engine or account of this profile can open the result.
    /// A debrid account opens the result, and not the torrent engine.
    pub(crate) fn asks_debrid(&self, row: &StreamItem) -> bool {
        row.behavior_hints.clear_keys.is_none()
            && DirectDebridPlaybackResolver::should_resolve_to_playable_stream(&self.debrid.current(), row)
    }
    pub(crate) fn can_play(&self, row: &StreamItem) -> bool {
        self.engines.can_play(row) || super::downloads::is_local(row) || self.asks_debrid(row)
    }

    /// `resolveToPlayableStream`: the result with the account's own link, or the result itself
    /// when no debrid account applies to it.
    pub(crate) async fn resolve_debrid(
        &self,
        row: &StreamItem,
        season: Option<i32>,
        episode: Option<i32>,
    ) -> Result<StreamItem> {
        self.resolve(row, season, episode, false).await
    }
    /// The same without what was answered before.
    pub(super) async fn resolve_debrid_again(
        &self,
        row: &StreamItem,
        season: Option<i32>,
        episode: Option<i32>,
    ) -> Result<StreamItem> {
        self.resolve(row, season, episode, true).await
    }
    async fn resolve(
        &self,
        row: &StreamItem,
        season: Option<i32>,
        episode: Option<i32>,
        again: bool,
    ) -> Result<StreamItem> {
        let settings = self.debrid_settings();
        let result = self
            .debrid
            .resolver
            .resolve_to_playable_stream(&settings, row, season, episode, again)
            .await;
        match result {
            DirectDebridPlayableResult::Success { stream } => Ok(*stream),
            other => Err(marker(
                other.toast_message_key().unwrap_or("debrid_resolve_failed"),
            )),
        }
    }
}
