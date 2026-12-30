//! Installed addon repository, ported from the stateful half of `AddonRepository.kt`.
//!
//! The list is small (dozens of addons), so every mutation goes over the profile's list in one step
//! with [`Database::update_addons`], which preserves order and what is stored at the same time.

use std::sync::Arc;

use nuvio_core::addons::{AddonManifest, ManagedAddon};
use nuvio_storage::{Database, StoredAddon};

use crate::AddonError;
use crate::client::AddonClient;

/// The user's installed addons for one profile.
#[derive(Debug, Clone)]
pub struct AddonRepository {
    database: Arc<Database>,
    profile_id: i32,
}

impl AddonRepository {
    pub fn new(database: Arc<Database>, profile_id: i32) -> Self {
        Self { database, profile_id }
    }

    pub fn profile_id(&self) -> i32 {
        self.profile_id
    }

    /// `AddonRepository.addons`: the installed addons in their display order.
    pub fn load(&self) -> Result<Vec<ManagedAddon>, AddonError> {
        Ok(self
            .database
            .load_addons(self.profile_id)?
            .into_iter()
            .map(managed_from_stored)
            .collect())
    }

    /// Manifests of the enabled addons, the ones Home, Search and Streams may query.
    pub fn active_manifests(&self) -> Result<Vec<AddonManifest>, AddonError> {
        Ok(self
            .active_addons()?
            .into_iter()
            .filter_map(|addon| addon.manifest)
            .collect())
    }

    /// Enabled addons with their manifests and custom names (`enabledAddons()`).
    pub fn active_addons(&self) -> Result<Vec<ManagedAddon>, AddonError> {
        Ok(self.load()?.into_iter().filter(ManagedAddon::is_active).collect())
    }

    /// `AddonRepository.addAddon` (AddonRepository.kt:208-216): normalizes the URL and refuses one
    /// that is already installed, before any request.
    pub fn ensure_not_installed(&self, raw_url: &str) -> Result<String, AddonError> {
        let manifest_url = crate::transport::normalize_manifest_url(raw_url)?;
        if self
            .load()?
            .iter()
            .any(|addon| addon.manifest_url == manifest_url)
        {
            return Err(AddonError::AlreadyInstalled);
        }
        Ok(manifest_url)
    }

    /// Installs an addon from any accepted URL form at the end of the list
    /// (`installManifest`). An URL that is already installed is refused with
    /// [`AddonError::AlreadyInstalled`].
    pub async fn install(
        &self,
        client: &AddonClient,
        raw_url: &str,
        enabled: bool,
    ) -> Result<ManagedAddon, AddonError> {
        self.ensure_not_installed(raw_url)?;
        let manifest = client.fetch_manifest(raw_url, true).await?;
        self.install_inspected(manifest, enabled)
    }

    /// Install precisely the manifest the user inspected; never fetch a replacement between
    /// checking requested capabilities and persisting their decision.
    pub fn install_inspected(
        &self,
        manifest: AddonManifest,
        enabled: bool,
    ) -> Result<ManagedAddon, AddonError> {
        let manifest_url = manifest.transport_url.clone();
        let mut addon = ManagedAddon::pending(manifest_url, enabled);
        addon.manifest = Some(manifest);
        self.change(|addons| {
            if addons
                .iter()
                .any(|other| other.manifest_url == addon.manifest_url)
            {
                return Err(AddonError::AlreadyInstalled);
            }
            addons.push(stored_from_managed(&addon));
            Ok(())
        })?;
        Ok(addon)
    }

    /// `AddonRepository.refresh` with `forceRefresh = true`.
    pub async fn refresh(
        &self,
        client: &AddonClient,
        manifest_url: &str,
    ) -> Result<ManagedAddon, AddonError> {
        self.reload(client, manifest_url, true).await
    }

    /// `refreshAddon(manifestUrl, forceRefresh)`: fetches the manifest again and stores it. On a
    /// failure the stored manifest stays; the error is the caller's to keep
    /// (`ManagedAddon.errorMessage` is runtime state upstream, never persisted).
    pub async fn reload(
        &self,
        client: &AddonClient,
        manifest_url: &str,
        force_refresh: bool,
    ) -> Result<ManagedAddon, AddonError> {
        if !self
            .load()?
            .iter()
            .any(|addon| addon.manifest_url == manifest_url)
        {
            return Err(AddonError::NotFound(manifest_url.to_string()));
        }
        let manifest = client.reload_manifest(manifest_url, force_refresh).await?;
        // The list may have changed while the request ran.
        self.change(|addons| {
            let addon = find(addons, manifest_url)?;
            addon.manifest = Some(manifest);
            Ok(managed_from_stored(addon.clone()))
        })
    }

    pub fn set_enabled(&self, manifest_url: &str, enabled: bool) -> Result<Vec<ManagedAddon>, AddonError> {
        self.update(manifest_url, |addon| addon.enabled = enabled)
    }

    /// `userSetName`: an empty value clears the custom name and falls back to the manifest name.
    pub fn rename(&self, manifest_url: &str, name: Option<&str>) -> Result<Vec<ManagedAddon>, AddonError> {
        let name = name
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_string);
        self.update(manifest_url, |addon| addon.user_set_name = name)
    }

    pub fn remove(&self, manifest_url: &str) -> Result<Vec<ManagedAddon>, AddonError> {
        self.change(|addons| {
            find(addons, manifest_url)?;
            addons.retain(|addon| addon.manifest_url != manifest_url);
            Ok(managed(addons))
        })
    }

    /// Reorders the list to follow `ordered_urls`; addons the caller forgot keep their relative
    /// order at the end, so a stale UI cannot lose an installation.
    pub fn reorder(&self, ordered_urls: &[String]) -> Result<Vec<ManagedAddon>, AddonError> {
        self.change(|addons| {
            let mut reordered = Vec::with_capacity(addons.len());
            for url in ordered_urls {
                if let Some(index) = addons.iter().position(|addon| addon.manifest_url == *url) {
                    reordered.push(addons.remove(index));
                }
            }
            reordered.append(addons);
            *addons = reordered;
            Ok(managed(addons))
        })
    }

    /// Replaces the stored list, used by the read-only importer of NuvioDesktop's `.properties`
    /// stores and by cloud sync.
    pub fn replace_all(&self, addons: &[ManagedAddon]) -> Result<(), AddonError> {
        self.store(addons)
    }

    fn update(
        &self,
        manifest_url: &str,
        change: impl FnOnce(&mut StoredAddon),
    ) -> Result<Vec<ManagedAddon>, AddonError> {
        self.change(|addons| {
            change(find(addons, manifest_url)?);
            Ok(managed(addons))
        })
    }

    fn change<T>(
        &self,
        change: impl FnOnce(&mut Vec<StoredAddon>) -> Result<T, AddonError>,
    ) -> Result<T, AddonError> {
        self.database.update_addons(self.profile_id, change)?
    }

    fn store(&self, addons: &[ManagedAddon]) -> Result<(), AddonError> {
        let stored: Vec<StoredAddon> = addons.iter().map(stored_from_managed).collect();
        self.database.save_addons(self.profile_id, &stored)?;
        Ok(())
    }
}

fn find<'a>(addons: &'a mut [StoredAddon], manifest_url: &str) -> Result<&'a mut StoredAddon, AddonError> {
    addons
        .iter_mut()
        .find(|addon| addon.manifest_url == manifest_url)
        .ok_or_else(|| AddonError::NotFound(manifest_url.to_string()))
}

fn managed(addons: &[StoredAddon]) -> Vec<ManagedAddon> {
    addons.iter().cloned().map(managed_from_stored).collect()
}

fn managed_from_stored(stored: StoredAddon) -> ManagedAddon {
    ManagedAddon {
        manifest_url: stored.manifest_url,
        manifest: stored.manifest,
        user_set_name: stored.user_set_name,
        enabled: stored.enabled,
        is_refreshing: false,
        error_message: None,
    }
}

fn stored_from_managed(addon: &ManagedAddon) -> StoredAddon {
    StoredAddon {
        manifest_url: addon.manifest_url.clone(),
        user_set_name: addon.user_set_name.clone(),
        enabled: addon.enabled,
        manifest: addon.manifest.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nuvio_net::{HttpClient, NetConfig};
    use std::io::{Read, Write};
    use std::net::TcpListener;

    fn serve(body: &'static str) -> (String, std::thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buffer = [0u8; 4096];
            let _ = stream.read(&mut buffer);
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes());
        });
        (base, handle)
    }

    async fn repository() -> AddonRepository {
        let database = Arc::new(Database::open_in_memory().unwrap());
        AddonRepository::new(database, 1)
    }

    fn client() -> AddonClient {
        AddonClient::new(HttpClient::new(NetConfig::default()).unwrap())
    }

    const MANIFEST: &str = r#"{"id":"org.example","name":"Example","version":"1","resources":["catalog"],"types":["movie"],"catalogs":[{"type":"movie","id":"top"}]}"#;

    #[tokio::test]
    async fn installs_and_persists_each_url_once() {
        let (base, server) = serve(MANIFEST);
        let repository = repository().await;
        let first = repository
            .install(&client(), &format!("{base}/manifest.json"), true)
            .await
            .unwrap();
        server.join().unwrap();
        assert_eq!(first.display_title(), "Example");
        let loaded = repository.load().unwrap();
        assert_eq!(loaded.len(), 1);
        assert!(loaded[0].is_active());
        assert_eq!(repository.active_manifests().unwrap().len(), 1);

        let (base, server) = serve(MANIFEST);
        let second = repository
            .install(&client(), &format!("{base}/manifest.json"), true)
            .await
            .unwrap();
        server.join().unwrap();
        assert_eq!(second.manifest_url, format!("{base}/manifest.json"));
        // A different URL is a different addon.
        assert_eq!(repository.load().unwrap().len(), 2);
    }

    /// Serves `responses` in order, one per connection, on one fixed address.
    fn serve_many(responses: Vec<(u16, &'static str)>) -> (String, std::thread::JoinHandle<usize>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let mut served = 0;
            for (status, body) in responses {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buffer = [0u8; 4096];
                let _ = stream.read(&mut buffer);
                let reason = if status == 200 { "OK" } else { "Error" };
                let response = format!(
                    "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes());
                served += 1;
            }
            served
        });
        (base, handle)
    }

    /// APU-03: `addAddon` refuses an URL that is already installed (`AddonRepository.kt:214-216`)
    /// before any request, in every accepted form of the URL.
    #[tokio::test]
    async fn reinstalling_an_installed_url_is_refused_without_a_request() {
        let (base, server) = serve_many(vec![(200, MANIFEST)]);
        let repository = repository().await;
        let url = format!("{base}/manifest.json");
        repository.install(&client(), &url, true).await.unwrap();
        assert_eq!(server.join().unwrap(), 1);
        for again in [url.clone(), format!("{base}/"), format!("{base}/manifest.json#x")] {
            let second = repository.install(&client(), &again, true).await;
            assert!(
                matches!(second, Err(AddonError::AlreadyInstalled)),
                "{again}: {second:?}"
            );
            assert!(matches!(
                repository.ensure_not_installed(&again),
                Err(AddonError::AlreadyInstalled)
            ));
        }
        assert_eq!(
            AddonError::AlreadyInstalled.to_string(),
            "addon_already_installed"
        );
        assert_eq!(repository.load().unwrap().len(), 1);
    }

    /// APU-01: a failed refresh keeps the stored manifest and returns the error to the caller
    /// (the shell keeps it as runtime state); a later success replaces the manifest.
    #[tokio::test]
    async fn failed_reload_keeps_the_manifest_and_returns_the_error() {
        const NEWER: &str = r#"{"id":"org.example","name":"Example","version":"2","resources":["catalog"],"types":["movie"],"catalogs":[{"type":"movie","id":"top"},{"type":"movie","id":"new"}]}"#;
        let (base, server) = serve_many(vec![(200, MANIFEST), (500, "{}"), (200, NEWER)]);
        let repository = repository().await;
        let url = format!("{base}/manifest.json");
        repository.install(&client(), &url, true).await.unwrap();
        assert!(repository.reload(&client(), &url, true).await.is_err());
        let kept = repository.load().unwrap();
        assert_eq!(kept[0].manifest.as_ref().unwrap().version, "1");
        let reloaded = repository.reload(&client(), &url, false).await.unwrap();
        server.join().unwrap();
        assert_eq!(reloaded.manifest.as_ref().unwrap().version, "2");
        assert_eq!(
            repository.load().unwrap()[0]
                .manifest
                .as_ref()
                .unwrap()
                .catalogs
                .len(),
            2
        );
    }

    #[test]
    fn edits_keep_order_and_report_unknown_urls() {
        let database = Arc::new(Database::open_in_memory().unwrap());
        let repository = AddonRepository::new(database, 1);
        let manifests: Vec<ManagedAddon> = ["a", "b", "c"]
            .iter()
            .map(|name| {
                let mut addon = ManagedAddon::pending(format!("https://{name}.invalid/manifest.json"), true);
                addon.manifest = Some(AddonManifest {
                    id: (*name).into(),
                    name: (*name).into(),
                    description: String::new(),
                    version: "1".into(),
                    logo_url: None,
                    resources: Vec::new(),
                    types: Vec::new(),
                    id_prefixes: Vec::new(),
                    catalogs: Vec::new(),
                    behavior_hints: Default::default(),
                    transport_url: format!("https://{name}.invalid/manifest.json"),
                });
                addon
            })
            .collect();
        repository.replace_all(&manifests).unwrap();

        let renamed = repository
            .rename("https://b.invalid/manifest.json", Some(" Bee "))
            .unwrap();
        assert_eq!(renamed[1].display_title(), "Bee");
        let cleared = repository
            .rename("https://b.invalid/manifest.json", Some("  "))
            .unwrap();
        assert_eq!(cleared[1].user_set_name, None);

        let disabled = repository
            .set_enabled("https://b.invalid/manifest.json", false)
            .unwrap();
        assert!(!disabled[1].enabled);
        assert_eq!(repository.active_manifests().unwrap().len(), 2);

        let reordered = repository
            .reorder(&[
                "https://c.invalid/manifest.json".into(),
                "https://a.invalid/manifest.json".into(),
            ])
            .unwrap();
        let order: Vec<&str> = reordered
            .iter()
            .map(|addon| addon.manifest_url.as_str())
            .collect();
        assert_eq!(
            order,
            vec![
                "https://c.invalid/manifest.json",
                "https://a.invalid/manifest.json",
                "https://b.invalid/manifest.json"
            ]
        );

        assert!(matches!(
            repository.remove("https://missing.invalid/manifest.json"),
            Err(AddonError::NotFound(_))
        ));
        repository.remove("https://a.invalid/manifest.json").unwrap();
        assert_eq!(repository.load().unwrap().len(), 2);
    }
}
