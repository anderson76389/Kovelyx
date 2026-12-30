//! Which account service the app works with (`ServerConfigurationRepository`), and what leaves this
//! computer when an account does (`LocalAccountDataCleaner.wipe`, `account_wipe.rs`).
use super::{Data, Host, Result, downloads};
use nuvio_core::{app_feature_policy::DESKTOP, downloads::DownloadStatus, ui_text::marker};
use nuvio_storage::Database;
use nuvio_sync::{Accounts, AuthError, Server};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

/// Where the choice is kept, apart from the accounts.
const CHOICE: &str = "custom_server";

/// What an account leaves in the app's folder. Its rows are cleared by `Accounts`, and everything
/// else there stays.
const FILES: &[&str] = &[
    "downloads",
    "audiosync",
    "subtitle-fonts",
    "nuvio-engine",
    "torrserver",
    "nuvio_theme_settings.properties",
    "nuvio_discord_rich_presence.properties",
    "nuvio_controller_sound.properties",
    "nuvio_desktop_tray_settings.properties",
    "nuvio_player_runtime.properties",
    "app_icon.json",
    "window_state.json",
    "gpui-window-state.json",
];
/// The same for what can be loaded again.
const CACHES: &[&str] = &["images", "membership", "gpui-p2p", "gpui-usenet"];

/// The official account service, and the one the user connected to instead.
pub struct Servers {
    official: Server,
    custom: Mutex<Option<Server>>,
    preferences: Database,
    root: PathBuf,
    cache: Option<PathBuf>,
}
impl Servers {
    pub(super) fn open(
        official: Server,
        preferences: Database,
        root: &Path,
        cache: Option<PathBuf>,
    ) -> Result<Self> {
        let saved = match DESKTOP.custom_server_connections_enabled {
            true => preferences.get_setting(CHOICE).map_err(super::err)?,
            false => None,
        };
        let custom = saved.and_then(|saved| serde_json::from_str::<Option<Server>>(&saved).ok().flatten());
        Ok(Self {
            official,
            custom: Mutex::new(custom),
            preferences,
            root: root.into(),
            cache,
        })
    }
    fn chosen(&self) -> Option<Server> {
        self.custom.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
    pub(super) fn selected(&self) -> (Server, bool) {
        match self.chosen() {
            Some(server) => (server, true),
            None => (self.official.clone(), false),
        }
    }
    /// Where the user's own one is.
    pub(crate) fn custom(&self) -> Option<String> {
        Some(self.chosen()?.url().to_owned())
    }
    /// `ServerDiscovery.discover`. What it says on failure names a text (`ui_text`).
    pub(crate) async fn discover(&self, address: &str) -> Result<Server> {
        let version = env!("CARGO_PKG_VERSION");
        self.official
            .discover(address, version, self.chosen().is_some())
            .await
    }

    /// Deletes the files of an account that is gone. One that is still in use is tried again for a
    /// moment, and then left.
    pub(crate) async fn wipe(&self) {
        // The next start is with the official service again. This one goes on where it is.
        let _ = self.preferences.remove_setting(CHOICE);
        for _ in 0..10 {
            let (root, cache) = (self.root.clone(), self.cache.clone());
            let left = tokio::task::spawn_blocking(move || {
                let files = remove(&root, FILES);
                cache.map_or(0, |cache| remove(&cache, CACHES)) + files
            });
            if left.await.unwrap_or_default() == 0 {
                return;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }
}

/// Deletes `names` in `folder`, and says how many could not be. A link is removed itself, so
/// nothing outside of the folder is touched.
fn remove(folder: &Path, names: &[&str]) -> usize {
    let left = |name: &&&str| {
        let path = folder.join(name);
        let Ok(found) = path.symlink_metadata() else {
            return false;
        };
        let removed = match found.is_dir() {
            true => std::fs::remove_dir_all(&path),
            false => std::fs::remove_file(&path).or_else(|_| std::fs::remove_dir(&path)),
        };
        removed.is_err() && path.symlink_metadata().is_ok()
    };
    names.iter().filter(left).count()
}

impl Host {
    /// `auth_switch`: goes over to `server`, or back to the official one. Nobody may be signed in.
    pub(crate) async fn switch(&mut self, server: Option<Server>) -> Result<()> {
        let restart = || marker("server_error_restart");
        let Self::Cloud(accounts, servers) = self else {
            return Err(restart());
        };
        if server.is_some() && !DESKTOP.custom_server_connections_enabled {
            return Err("Custom server connections are disabled.".into());
        }
        let next = server.as_ref().unwrap_or(&servers.official);
        let switched = accounts
            .switched(next, &servers.preferences, server.is_some())
            .await;
        let switched = switched.map_err(|error| {
            marker(match error {
                AuthError::ActiveSession => "server_error_session_clear",
                AuthError::Storage => "server_error_save",
                _ => "server_error_restart",
            })
        })?;
        *accounts = Arc::new(switched);
        *servers.custom.lock().unwrap_or_else(PoisonError::into_inner) = server;
        Ok(())
    }

    /// Whether the last session ended without the user, whose files go then as well.
    pub(crate) async fn lost_session(&self) -> bool {
        let Self::Cloud(accounts, servers) = self else {
            return false;
        };
        clean_up(accounts, servers).await;
        accounts.signed_out_notice().await
    }
}

/// Deletes the files of a session that ended, once.
pub(crate) async fn clean_up(accounts: &Accounts, servers: &Servers) {
    if accounts.take_ended_session() {
        servers.wipe().await;
    }
}

impl Data {
    /// `device_has_downloads`: signing out would delete downloaded videos, of any profile.
    pub(crate) fn any_downloads(&self) -> bool {
        let listed = (1..=nuvio_sync::MAX_PROFILES).any(|profile| {
            let mut data = self.clone();
            data.profile = profile;
            let stored = data.stored_downloads().unwrap_or_default();
            stored
                .items
                .iter()
                .any(|item| item.status != DownloadStatus::Failed)
        });
        let folder = || std::fs::read_dir(downloads::folder().ok()?).ok()?.next();
        listed || folder().is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn servers(root: &Path, cache: Option<PathBuf>) -> Servers {
        let official = Server::official("https://official.invalid".into(), "fixture".into());
        let preferences = Database::open(&root.join("server.db")).unwrap();
        Servers::open(official, preferences, root, cache).unwrap()
    }
    fn write(path: PathBuf) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "x").unwrap();
    }

    #[tokio::test]
    async fn only_the_files_of_the_account_go_with_it() {
        let folder = tempfile::tempdir().unwrap();
        let (root, cache) = (folder.path().join("data"), folder.path().join("cache"));
        std::fs::create_dir_all(&root).unwrap();
        let of = |names: &[&str], folder: &Path| {
            let file = |name: &&str| match name.contains('.') {
                true => folder.join(name),
                false => folder.join(name).join("nested/file.bin"),
            };
            names.iter().map(file).collect::<Vec<_>>()
        };
        let (files, caches) = (of(FILES, &root), of(CACHES, &cache));
        let kept = [
            root.join("account.db"),
            root.join("nuvio.db"),
            root.join("downloads-old/film.mkv"),
            cache.join("Cache/mpv-shaders/one"),
        ];
        for file in files.iter().chain(&caches).chain(&kept) {
            write(file.clone());
        }
        let servers = servers(&root, Some(cache));
        servers.preferences.set_setting(CHOICE, "null").unwrap();
        servers.wipe().await;
        assert!(files.iter().chain(&caches).all(|file| !file.exists()));
        assert!(!root.join("downloads").exists());
        assert!(kept.iter().all(|file| file.exists()) && root.join("server.db").exists());
        assert_eq!(servers.preferences.get_setting(CHOICE).unwrap(), None);
        // A second time there is nothing to do.
        servers.wipe().await;
    }

    #[tokio::test]
    async fn another_service_is_chosen_and_left_while_nobody_is_signed_in() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let own: Server = serde_json::from_value(serde_json::json!({
            "backend_url": "https://own.invalid", "publishable_key": "own", "tv_login": false
        }))
        .unwrap();
        let mut host = {
            let servers = Arc::new(servers(root, None));
            let accounts = servers.selected().0.open(root).unwrap();
            Host::Cloud(Arc::new(accounts), servers)
        };
        let at = |host: &Host| match host {
            Host::Cloud(accounts, servers) => (accounts.supports_configured_device_link(), servers.custom()),
            Host::Local(_) => unreachable!(),
        };
        // Something of the last account may still be around.
        let Host::Cloud(before, _) = host.clone() else {
            unreachable!()
        };
        host.switch(Some(own.clone())).await.unwrap();
        assert_eq!(at(&host), (false, Some("https://own.invalid".into())));
        // It is the one of the next start as well.
        assert_eq!(
            servers(root, None).custom().as_deref(),
            Some("https://own.invalid")
        );

        let Host::Cloud(accounts, _) = &host else {
            unreachable!()
        };
        accounts.sign_in_anonymously().await.unwrap();
        let refused = host.switch(None).await;
        assert_eq!(refused, Err(marker("server_error_session_clear")));
        let Host::Cloud(accounts, _) = &host else {
            unreachable!()
        };
        assert!(before.current_user().await.is_none());
        accounts.sign_out().await.unwrap();
        host.switch(None).await.unwrap();
        assert_eq!(at(&host), (true, None));
        assert_eq!(servers(root, None).custom(), None);
    }
}
