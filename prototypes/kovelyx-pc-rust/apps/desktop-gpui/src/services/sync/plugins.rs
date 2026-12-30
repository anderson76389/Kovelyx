//! The plugin repositories of the account (`PluginRepository.pullFromServer`, `pushToServer`). The
//! account has their addresses; every computer downloads the providers itself.
//!
//! The release sends its own list over the account's. Here only what was added or removed goes over
//! the newest one, as for the other documents.
use super::{Halt, Link, Step};
use nuvio_core::plugins::{StoredPluginsState, normalize_plugin_manifest_url, stored_plugin_state_key};
use nuvio_sync::{PluginPushItem, PluginRow};

/// A repository: its address and its name.
type Known = (String, String);

pub(super) struct Plugins {
    pub ready: bool,
    /// The addresses here at the last exchange.
    base: Vec<String>,
}

/// Nothing if the list cannot be read, which does not mean that all of them were removed.
fn stored(link: &Link) -> Step<Option<Vec<Known>>> {
    let key = stored_plugin_state_key(link.data.plugin_profile);
    let raw = link.data.db.get_setting(&key)?.unwrap_or_default();
    if raw.trim().is_empty() {
        return Ok(Some(vec![]));
    }
    let state: Option<StoredPluginsState> = serde_json::from_str(raw.trim()).ok();
    let known = state.map(|state| state.repositories.into_iter());
    Ok(known.map(|known| known.map(|one| (one.manifest_url, one.name)).collect()))
}
fn addresses(known: &[Known]) -> Vec<String> {
    known.iter().map(|(address, _)| address.clone()).collect()
}

/// The list `theirs` without what was removed here since `base`, and with what was added.
fn merged(base: &[String], ours: &[Known], theirs: Vec<PluginRow>) -> Vec<PluginPushItem> {
    let here = |address: &String| ours.iter().any(|(one, _)| one == address);
    let mut items: Vec<_> = theirs
        .into_iter()
        .map(|row| {
            let address = normalize_plugin_manifest_url(&row.url).unwrap_or_else(|_| row.url.clone());
            (address, row)
        })
        .filter(|(address, _)| here(address) || !base.contains(address))
        .map(|(address, row)| {
            let item = PluginPushItem {
                url: row.url,
                name: row.name.unwrap_or_default(),
                enabled: row.enabled,
                sort_order: 0,
            };
            (address, item)
        })
        .collect();
    for (address, name) in ours {
        if !base.contains(address) && items.iter().all(|(known, _)| known != address) {
            let item = PluginPushItem {
                url: address.clone(),
                name: name.clone(),
                enabled: true,
                sort_order: 0,
            };
            items.push((address.clone(), item));
        }
    }
    let places = items.into_iter().zip(0..);
    places
        .map(|((_, item), sort_order)| PluginPushItem { sort_order, ..item })
        .collect()
}

impl Plugins {
    pub fn open(link: &Link) -> Step<Self> {
        Ok(Self {
            ready: false,
            base: addresses(&stored(link)?.unwrap_or_default()),
        })
    }

    pub async fn first(&mut self, link: &Link) -> Step {
        if self.ready {
            return Ok(());
        }
        self.send_edits(link).await?;
        self.read(link).await
    }

    pub async fn send(&mut self, link: &Link) -> Step {
        if self.ready && self.send_edits(link).await? {
            self.read(link).await?;
        }
        Ok(())
    }

    /// Whether the account has other repositories than those here.
    async fn send_edits(&mut self, link: &Link) -> Step<bool> {
        let Some(ours) = stored(link)? else {
            return Ok(true); // The account's list replaces it.
        };
        let now = addresses(&ours);
        let changed = |address: &&String| !(self.base.contains(address) && now.contains(address));
        if self.base.iter().chain(&now).filter(changed).count() == 0 {
            return Ok(false);
        }
        let owner = link.data.plugin_profile;
        let theirs = link.ask(link.accounts.pull_plugin_rows(owner)).await?;
        let before: Vec<_> = theirs.iter().map(|row| row.url.clone()).collect();
        let wanted = merged(&self.base, &ours, theirs);
        let wanted_addresses: Vec<_> = wanted.iter().map(|item| item.url.clone()).collect();
        if wanted_addresses != before {
            link.ask(link.accounts.push_plugins(owner, &wanted)).await?;
        }
        self.base = now;
        Ok(wanted_addresses.len() != self.base.len()
            || wanted_addresses
                .iter()
                .any(|address| !self.base.contains(address)))
    }

    /// Takes the repositories of the account.
    async fn read(&mut self, link: &Link) -> Step {
        let plugins = link.data.plugin_repositories();
        let read = link.ask(async { Ok(plugins.pull(&link.accounts).await) }).await?;
        read.map_err(|_| Halt::Failed("the plugin repositories could not be read"))?;
        self.base = addresses(&stored(link)?.unwrap_or_default());
        self.ready = true;
        Ok(())
    }
}
