//! The plugin repositories of a profile, which can be those of the first one (`plugins.rs`).
//! Adding one downloads its providers; they run only for a search or a test. The account gets and
//! gives repositories in the native account sync (`services/sync/plugins.rs`).
use crate::{
    Manager, Profile,
    host::{ActiveApi, ApiState, Shell},
    plugins as repository,
    plugins::PluginsShell,
};
pub use nuvio_core::plugins::{
    AddPluginRepositoryResult, PluginRepositoryItem, PluginRuntimeResult, PluginScraper, PluginsUiState,
};
use nuvio_sync::Accounts;
use std::sync::Arc;

pub struct Plugins<'a> {
    profile: &'a Profile,
    /// The open profile, on the repositories of `owner`.
    api: Arc<ApiState>,
}
impl Profile {
    /// `owner` is the profile whose repositories are used.
    pub fn plugins(&self, owner: i32) -> Plugins<'_> {
        let api = self
            .plugins
            .get_or_init(|| Arc::new(self.api.on_plugins_of(owner)));
        Plugins {
            profile: self,
            api: api.clone(),
        }
    }
}

type Done = Result<PluginsUiState, String>;
impl Plugins<'_> {
    fn api(&self) -> ActiveApi {
        ActiveApi::from_shared(self.api.clone())
    }
    fn auth(&self) -> crate::State<'_, Shell> {
        self.profile.app.state()
    }
    fn shell(&self) -> crate::State<'_, PluginsShell> {
        self.profile.app.state()
    }

    /// The repositories, and starts updating those that are old.
    pub async fn open(&self) -> Done {
        repository::plugins_state(self.profile.app(), self.api(), self.auth(), self.shell()).await
    }
    /// The same without updating any.
    pub async fn now(&self) -> Done {
        self.refresh("").await
    }
    pub async fn add(&self, address: &str) -> Result<AddPluginRepositoryResult, String> {
        let address = address.to_owned();
        let (app, api) = (self.profile.app(), self.api());
        repository::plugins_add_repository(app, api, self.auth(), self.shell(), address).await
    }
    pub async fn remove(&self, manifest: &str) -> Done {
        let manifest = manifest.to_owned();
        let (app, api) = (self.profile.app(), self.api());
        repository::plugins_remove_repository(app, api, self.auth(), self.shell(), manifest).await
    }
    /// Starts updating one of them.
    pub async fn refresh(&self, manifest: &str) -> Done {
        let manifest = manifest.to_owned();
        let (app, api) = (self.profile.app(), self.api());
        repository::plugins_refresh_repository(app, api, self.auth(), self.shell(), manifest, None).await
    }
    pub async fn enable(&self, on: bool) -> Done {
        let (app, api) = (self.profile.app(), self.api());
        repository::plugins_set_enabled(app, api, self.auth(), self.shell(), on).await
    }
    /// One group of results for each repository instead of one for each provider.
    pub async fn group(&self, on: bool) -> Done {
        let (app, api) = (self.profile.app(), self.api());
        repository::plugins_set_group_streams(app, api, self.auth(), self.shell(), on).await
    }
    pub async fn enable_provider(&self, id: &str, on: bool) -> Done {
        let id = id.to_owned();
        let (app, api) = (self.profile.app(), self.api());
        repository::plugins_toggle_scraper(app, api, self.auth(), self.shell(), id, on).await
    }

    /// Runs a provider for a title that everybody has.
    pub async fn test(&self, id: &str) -> Result<Vec<PluginRuntimeResult>, String> {
        repository::plugins_test_scraper(self.api(), self.auth(), self.shell(), id.to_owned()).await
    }
    /// The fields of its settings, as the provider describes them.
    pub async fn layout(&self, id: &str) -> Result<Option<String>, String> {
        let id = id.to_owned();
        repository::plugins_get_settings_layout(self.api(), self.auth(), self.shell(), id).await
    }
    pub fn settings(&self, id: &str) -> Result<Option<String>, String> {
        repository::plugins_scraper_settings_get(self.api(), id.to_owned())
    }
    pub fn save_settings(&self, id: &str, settings: String) -> Result<(), String> {
        repository::plugins_scraper_settings_save(self.api(), id.to_owned(), settings)
    }

    /// `pullFromServer`: takes the repositories of the account in the place of those here, and
    /// starts downloading the new ones.
    pub async fn pull(&self, accounts: &Accounts) -> Result<(), String> {
        let (app, profile) = (self.profile.app(), self.profile.api.profile());
        repository::pull_plugins_from_server(&app, accounts, &self.api, profile).await?;
        Ok(())
    }
}
