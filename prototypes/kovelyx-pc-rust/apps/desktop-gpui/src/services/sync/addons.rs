//! The addons of the account (`AddonRepository.pullFromServer`, `pushToServer`): their addresses in
//! order, which are on, and the names given to them. The manifests are read by every computer
//! itself (`services/addon_manifests.rs`).
//!
//! The release sends its own list over the account's. Here only what was added, removed, moved,
//! named or switched goes over the newest one, as for the other documents.
use super::{Halt, Link, Step, documents::arranged};
use crate::services::library::archive::fingerprint;
use nuvio_addons::ensure_manifest_suffix;
use nuvio_storage::{StoredAddon, profile_setting_key};
use nuvio_sync::{AddonPushItem, AddonRow};
use serde_json::Value;
use std::collections::HashMap;

/// The addons that the account had at the last exchange. The addresses of some hold keys, so only
/// what tells them apart is kept.
const EXCHANGED: &str = "gpui_exchanged_addons";

#[derive(Clone, Debug, PartialEq, Eq)]
struct Row {
    address: String,
    /// The name it was given, which can be the one of its manifest.
    name: Option<String>,
    enabled: bool,
}

#[derive(Default)]
pub(super) struct Addons {
    pub ready: bool,
    pub changed: bool,
    /// The list of the account at the last exchange, with the names as they are kept here.
    base: Vec<Row>,
    /// This profile never exchanged its addons.
    first: bool,
    /// The manifests being read. They are given up with the sync.
    reading: Reading,
}
#[derive(Default)]
struct Reading(Option<tokio::task::AbortHandle>);
impl Reading {
    fn replace(&mut self, task: Option<tokio::task::AbortHandle>) {
        if let Some(before) = std::mem::replace(&mut self.0, task) {
            before.abort();
        }
    }
}
impl Drop for Reading {
    fn drop(&mut self) {
        self.replace(None);
    }
}

fn given(name: Option<&String>) -> Option<String> {
    name.filter(|name| !name.trim().is_empty()).cloned()
}
fn view(stored: &[StoredAddon]) -> Vec<Row> {
    let row = |addon: &StoredAddon| Row {
        address: addon.manifest_url.clone(),
        name: given(addon.user_set_name.as_ref()),
        enabled: addon.enabled,
    };
    stored.iter().map(row).collect()
}
fn with<'a>(rows: &'a [Row], address: &str) -> Option<&'a Row> {
    rows.iter().find(|row| row.address == address)
}
fn addresses(rows: &[Row]) -> Vec<String> {
    rows.iter().map(|row| row.address.clone()).collect()
}
fn mark(address: &str) -> String {
    fingerprint(&[Value::from(address)])
}

/// The list `theirs` with what was changed in `ours` since `base`. An addon that was added here
/// comes last unless it was moved.
fn merged(base: &[Row], ours: &[Row], theirs: &[Row]) -> Vec<Row> {
    if base == theirs {
        return ours.to_vec();
    }
    let mut out: Vec<Row> = theirs
        .iter()
        .filter(|row| with(ours, &row.address).is_some() || with(base, &row.address).is_none())
        .cloned()
        .collect();
    let mut unmoved: Vec<_> = addresses(base);
    unmoved.retain(|address| with(ours, address).is_some());
    for mine in ours {
        let before = with(base, &mine.address);
        if before.is_none() {
            unmoved.push(mine.address.clone());
        }
        match (out.iter_mut().find(|row| row.address == mine.address), before) {
            (Some(there), Some(before)) => {
                if mine.enabled != before.enabled {
                    there.enabled = mine.enabled;
                }
                if mine.name != before.name {
                    there.name.clone_from(&mine.name);
                }
            }
            (None, None) => out.push(mine.clone()),
            // Both added it, or it was removed on another device.
            (Some(_), None) | (None, Some(_)) => {}
        }
    }
    let order = addresses(ours);
    if order != unmoved {
        let wanted = arranged(&order, &addresses(&out));
        out.sort_by_key(|row| wanted.iter().position(|address| *address == row.address));
    }
    out
}

/// Makes the stored list say what `rows` do. An addon that was not here yet has no manifest.
fn apply(stored: &mut Vec<StoredAddon>, rows: &[Row]) {
    let mut here: HashMap<_, _> = std::mem::take(stored)
        .into_iter()
        .map(|addon| (addon.manifest_url.clone(), addon))
        .collect();
    stored.extend(rows.iter().map(|row| StoredAddon {
        manifest_url: row.address.clone(),
        user_set_name: row.name.clone(),
        enabled: row.enabled,
        manifest: here.remove(&row.address).and_then(|addon| addon.manifest),
    }));
}

/// What the screens show of the list.
fn shown(stored: &[StoredAddon]) -> Vec<(String, bool, Option<String>)> {
    let name = |addon: &StoredAddon| {
        let own = addon.manifest.as_ref().map(|manifest| manifest.name.clone());
        given(addon.user_set_name.as_ref()).or(own)
    };
    let one = |addon: &StoredAddon| (addon.manifest_url.clone(), addon.enabled, name(addon));
    stored.iter().map(one).collect()
}

impl Addons {
    pub fn open(link: &Link) -> Step<Self> {
        let owner = link.data.addon_profile;
        let here = view(&link.data.db.load_addons(owner)?);
        let known = link.data.db.get_setting(&profile_setting_key(EXCHANGED, owner))?;
        let known: Option<Vec<String>> = known.and_then(|raw| serde_json::from_str(&raw).ok());
        Ok(Self {
            first: known.is_none(),
            // One that never got to the account, because it could not be reached, is still new.
            // Any other change made while it could not be reached gives way to the account's.
            base: match known {
                Some(known) => {
                    let there = |row: &Row| known.contains(&mark(&row.address));
                    here.into_iter().filter(there).collect()
                }
                None => here,
            },
            ..Self::default()
        })
    }

    pub async fn first(&mut self, link: &Link) -> Step {
        if self.ready {
            return Ok(());
        }
        let done = self.sync(link).await;
        // Also those that did not answer the last time, whatever came of the account.
        self.read_manifests(link)?;
        done
    }

    pub async fn send(&mut self, link: &Link) -> Step {
        // The addons of the primary profile are changed there.
        let own = link.data.own_addons().is_ok();
        if !self.ready || !own || view(&link.data.db.load_addons(link.data.addon_profile)?) == self.base {
            return Ok(());
        }
        self.sync(link).await?;
        self.read_manifests(link)
    }

    async fn sync(&mut self, link: &Link) -> Step {
        let (owner, own) = (link.data.addon_profile, link.data.own_addons().is_ok());
        let rows = link.ask(link.accounts.pull_addon_rows(owner)).await?;
        let mut as_sent = HashMap::new();
        let mut theirs: Vec<Row> = Vec::new();
        for AddonRow {
            url, name, enabled, ..
        } in rows
        {
            let address = ensure_manifest_suffix(&url);
            if with(&theirs, &address).is_none() {
                as_sent.insert(address.clone(), url);
                theirs.push(Row {
                    address,
                    name: given(name.as_ref()),
                    enabled,
                });
            }
        }
        // Addons that were added before anything was exchanged are not given up for none.
        let keep = self.first && theirs.is_empty();
        let (wanted, stored) = link.data.db.update_addons(owner, |stored| {
            let ours = view(stored);
            let wanted = if keep {
                ours
            } else {
                merged(&self.base, &ours, &theirs)
            };
            let before = shown(stored);
            apply(stored, &wanted);
            self.changed |= shown(stored) != before;
            (wanted, stored.clone())
        })?;
        let send = own && wanted != theirs;
        self.base = theirs;
        if send {
            let item = |(row, sort_order): (&Row, i32)| {
                let manifest = stored.iter().find(|addon| addon.manifest_url == row.address);
                let manifest = manifest.and_then(|addon| addon.manifest.as_ref());
                AddonPushItem {
                    url: as_sent.get(&row.address).unwrap_or(&row.address).clone(),
                    name: row
                        .name
                        .clone()
                        .or_else(|| manifest.map(|manifest| manifest.name.clone()))
                        .unwrap_or_default(),
                    enabled: row.enabled,
                    sort_order,
                }
            };
            let items: Vec<_> = wanted.iter().zip(0..).map(item).collect();
            link.ask(link.accounts.push_addons(owner, &items)).await?;
            self.base = wanted;
        }
        // The primary profile still has to send its own.
        if own || !self.base.is_empty() {
            let known: Vec<_> = self.base.iter().map(|row| mark(&row.address)).collect();
            let known = serde_json::to_string(&known)
                .map_err(|_| Halt::Failed("the list of addons could not be written"))?;
            link.data
                .db
                .set_setting(&profile_setting_key(EXCHANGED, owner), &known)?;
            self.first = false;
        }
        self.ready = true;
        Ok(())
    }

    /// Reads the manifests that are missing, without holding up the rest.
    fn read_manifests(&mut self, link: &Link) -> Step {
        let stored = link.data.db.load_addons(link.data.addon_profile)?;
        let missing = stored
            .into_iter()
            .filter(|addon| addon.enabled && addon.manifest.is_none());
        let missing: Vec<_> = missing.map(|addon| addon.manifest_url).collect();
        let read = (!missing.is_empty()).then(|| tokio::spawn(link.data.read_manifests(missing)));
        self.reading.replace(read.map(|task| task.abort_handle()));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(rows: &[(&str, bool)]) -> Vec<Row> {
        let row = |(address, enabled): &(&str, bool)| Row {
            address: (*address).into(),
            name: None,
            enabled: *enabled,
        };
        rows.iter().map(row).collect()
    }

    #[test]
    fn a_change_made_here_goes_over_what_other_devices_did() {
        let base = rows(&[("a", true), ("b", true), ("c", true)]);
        // Removed and switched here; added and moved there.
        let ours = rows(&[("a", false), ("c", true)]);
        let theirs = rows(&[("c", true), ("b", true), ("new", true), ("a", true)]);
        let both = rows(&[("c", true), ("new", true), ("a", false)]);
        assert_eq!(merged(&base, &ours, &theirs), both);
        // Added here, and removed there.
        let ours = rows(&[("a", true), ("b", true), ("c", true), ("mine", true)]);
        let theirs = rows(&[("c", true), ("a", true)]);
        let both = rows(&[("c", true), ("a", true), ("mine", true)]);
        assert_eq!(merged(&base, &ours, &theirs), both);
        // Moved here, with one there that is not here yet.
        let ours = rows(&[("mine", true), ("c", true), ("a", true), ("b", true)]);
        let theirs = rows(&[("a", true), ("new", true), ("b", true), ("c", true)]);
        let both = rows(&[
            ("mine", true),
            ("c", true),
            ("a", true),
            ("new", true),
            ("b", true),
        ]);
        assert_eq!(merged(&base, &ours, &theirs), both);
    }
}
