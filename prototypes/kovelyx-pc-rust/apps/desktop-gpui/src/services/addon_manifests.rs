//! Reads the manifests of installed addons again (`AddonRepository.refreshAddon`).
use super::{Data, Result, sync::Pulled, tracking::Event};
use futures::{StreamExt, stream::FuturesUnordered};
use nuvio_addons::AddonClient;
use nuvio_storage::Database;
use std::{
    collections::HashSet,
    future::Future,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

/// Why an addon that did not follow the user keeps its old manifest.
const ASKS: &str = "This addon now asks to follow what you watch. Remove it and add it again to agree.";

/// The addons whose manifest could not be read the last time.
pub(super) type Failed = Arc<Mutex<HashSet<String>>>;
fn known(failed: &Failed) -> MutexGuard<'_, HashSet<String>> {
    failed.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What the addons that are on can be asked for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Installed {
    /// None is on.
    #[default]
    Nothing,
    /// No manifest is here yet (`hasPendingEnabledManifests`).
    Reading,
    /// No manifest is here, and one could not be read (`firstEnabledManifestError`).
    Unreachable,
    Ready,
}

/// Returns whether the stored manifest is another one now. An addon that is gone stays gone.
async fn read(db: &Database, client: &AddonClient, owner: i32, address: &str, force: bool) -> Result<bool> {
    let manifest = client.reload_manifest(address, force).await;
    let manifest = manifest.map_err(|error| error.to_string())?;
    let stored = db.update_addons(owner, |addons| {
        let Some(addon) = addons.iter_mut().find(|addon| addon.manifest_url == address) else {
            return Ok(false);
        };
        // One that did not follow the user must not start to without being agreed to. One that the
        // account or another app brought was agreed to there.
        let agreed = |before: &nuvio_core::addons::AddonManifest| {
            !manifest.is_tracking_addon() || before.is_tracking_addon() && before.id == manifest.id
        };
        if !addon.manifest.as_ref().is_none_or(agreed) {
            return Err(ASKS.to_owned());
        }
        let changed = addon.manifest.as_ref() != Some(&manifest);
        addon.manifest = Some(manifest);
        Ok(changed)
    });
    stored.map_err(|error| error.to_string())?
}

impl Data {
    /// The Refresh button of an addon.
    pub(crate) async fn refresh_addon(&self, address: &str) -> Result<()> {
        let done = read(&self.db, &self.client, self.addon_profile, address, true).await;
        let mut failed = known(&self.unread);
        match done {
            Ok(_) => failed.remove(address),
            Err(_) => failed.insert(address.to_owned()),
        };
        done.map(|_| ())
    }

    /// Reads these manifests together. Each one that changed is told to the screens as it arrives, so
    /// a slow addon does not hold back the others. The profile can be left meanwhile.
    pub(crate) fn read_manifests(
        &self,
        addresses: Vec<String>,
    ) -> impl Future<Output = ()> + Send + 'static + use<> {
        let (db, client, owner) = (self.db.clone(), self.client.clone(), self.addon_profile);
        let screens = Arc::downgrade(&self.tracking);
        let failed = self.unread.clone();
        known(&failed).retain(|address| !addresses.contains(address));
        async move {
            let ask = |address: &String| {
                let (db, client, failed, address) = (&db, &client, &failed, address.clone());
                async move {
                    let done = read(db, client, owner, &address, false).await;
                    if done.is_err() {
                        known(failed).insert(address);
                    }
                    done
                }
            };
            let mut asked: FuturesUnordered<_> = addresses.iter().map(ask).collect();
            while let Some(done) = asked.next().await {
                match (done, screens.upgrade()) {
                    (_, None) => return,
                    (Ok(true), Some(screens)) => screens.tell(Event::Changed(Pulled {
                        addons: true,
                        ..Pulled::default()
                    })),
                    (Ok(false), _) => {}
                    // The reason can name the address, and that can hold a key.
                    (Err(_), Some(screens)) => {
                        log::warn!("the manifest of an addon could not be read");
                        screens.tell(Event::Unreachable);
                    }
                }
            }
        }
    }

    pub(crate) fn installed_addons(&self) -> Result<Installed> {
        let mut addons = self.addon_list()?;
        addons.retain(|addon| addon.enabled);
        let failed = known(&self.unread);
        Ok(if addons.is_empty() {
            Installed::Nothing
        } else if addons.iter().any(|addon| addon.manifest.is_some()) {
            Installed::Ready
        } else if addons.iter().all(|addon| failed.contains(&addon.manifest_url)) {
            Installed::Unreachable
        } else {
            Installed::Reading
        })
    }

    /// `AddonRepository.initialize`: what the addons in use can do now. Until each answers, its
    /// stored manifest stays in use.
    pub(crate) fn read_all_manifests(&self) -> impl Future<Output = ()> + Send + 'static + use<> {
        let addons = self.addon_list().unwrap_or_default().into_iter();
        let addresses = addons
            .filter(|addon| addon.enabled)
            .map(|addon| addon.manifest_url);
        self.read_manifests(addresses.collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nuvio_storage::StoredAddon;

    #[tokio::test]
    async fn an_addon_that_does_not_answer_is_not_the_same_as_none() {
        let db = Arc::new(Database::open_in_memory().unwrap());
        let data = Data::new(db, 1, 1).unwrap();
        assert_eq!(data.installed_addons(), Ok(Installed::Nothing));
        let address = "http://127.0.0.1:9/manifest.json";
        let mut addon = StoredAddon {
            manifest_url: address.into(),
            user_set_name: None,
            enabled: true,
            manifest: None,
        };
        data.db.save_addons(1, std::slice::from_ref(&addon)).unwrap();
        assert_eq!(data.installed_addons(), Ok(Installed::Reading));
        data.read_all_manifests().await;
        assert_eq!(data.installed_addons(), Ok(Installed::Unreachable));
        // Asked again, it may answer.
        let again = data.read_all_manifests();
        assert_eq!(data.installed_addons(), Ok(Installed::Reading));
        drop(again);
        addon.enabled = false;
        data.db.save_addons(1, &[addon]).unwrap();
        assert_eq!(data.installed_addons(), Ok(Installed::Nothing));
    }
}
