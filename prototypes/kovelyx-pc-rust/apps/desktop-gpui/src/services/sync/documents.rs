//! What the account keeps as one document that a send replaces whole: the Home layout
//! (`HomeCatalogSettingsSyncService`) and the collections (`CollectionSyncService`).
//!
//! Only an edit made here is ever sent. When another device changed the document since it was
//! last read, the edit goes over that newer copy instead of replacing it.
use super::{Halt, Link, Step};
use crate::services::{
    catalog_settings::{differs_elsewhere, home_keys},
    library::{COLLECTIONS_KEY, archive::fingerprint},
    settings::HOME_CATALOG,
};
use nuvio_core::{
    collections::decode_collections,
    home_catalog::{HomeCatalogDefinition, HomeCatalogSettings, SyncCatalogItem, SyncHomeCatalogPayload},
};
use nuvio_storage::{StorageError, profile_setting_key};
use nuvio_sync::{decode_home_catalog_payload, merge_home_catalog_json};
use serde_json::{Map, Value};
use std::collections::HashSet;

/// `theirs` with the rows both lists have in the order of `ours`. A row only `theirs` has stays
/// behind the one it followed there.
pub(super) fn arranged(ours: &[String], theirs: &[String]) -> Vec<String> {
    let shared: HashSet<_> = theirs.iter().collect();
    let mut out: Vec<String> = ours.iter().filter(|key| shared.contains(key)).cloned().collect();
    let mut place = 0;
    for key in theirs {
        match out.iter().position(|known| known == key) {
            Some(at) => place = at + 1,
            None => {
                out.insert(place, key.clone());
                place += 1;
            }
        }
    }
    out
}

/// Whether the rows both lists have come in another order.
fn moved(before: &[String], now: &[String]) -> bool {
    let (old, new): (HashSet<_>, HashSet<_>) = (before.iter().collect(), now.iter().collect());
    !before
        .iter()
        .filter(|key| new.contains(key))
        .eq(now.iter().filter(|key| old.contains(key)))
}

fn saved(link: &Link, key: &str) -> Step<Option<Value>> {
    let raw = link
        .data
        .db
        .get_setting(&profile_setting_key(key, link.data.profile))?;
    match raw.as_deref().map(str::trim) {
        Some(raw) if !raw.is_empty() => serde_json::from_str(raw)
            .map(Some)
            .map_err(|_| Halt::Failed("the saved copy could not be read")),
        _ => Ok(None),
    }
}

/// A saved copy that cannot be read holds back its own part when it is needed, not the others.
fn or_none<T: Default>(copy: Step<T>) -> Step<T> {
    match copy {
        Err(Halt::Failed(_)) => Ok(T::default()),
        other => other,
    }
}

/// A write built from a copy that is no longer the stored one is given up; the next turn starts
/// again from the newer copy.
fn replaced_meanwhile() -> StorageError {
    StorageError::Io("the saved copy changed meanwhile".into())
}

pub(super) struct Home {
    pub ready: bool,
    pub changed: bool,
    /// The stored layout at the last exchange.
    base: Value,
    /// The account's document at the last exchange.
    remote: Option<Value>,
}

/// The stored layout, which older versions kept as the bare list of rows.
fn layout(stored: &Value) -> HomeCatalogSettings {
    let raw = match stored {
        Value::Array(rows) => serde_json::json!({ "items": rows }).to_string(),
        other => other.to_string(),
    };
    HomeCatalogSettings::decode(Some(&raw))
}

fn keys(layout: &SyncHomeCatalogPayload) -> Vec<String> {
    let mut rows: Vec<_> = layout.items.iter().collect();
    rows.sort_by_key(|row| row.order);
    rows.into_iter().map(SyncCatalogItem::preference_key).collect()
}

fn row<'a>(layout: &'a SyncHomeCatalogPayload, key: &str) -> Option<&'a SyncCatalogItem> {
    layout.items.iter().find(|row| row.preference_key() == key)
}

/// The layout `theirs` with what was changed here since `base`: hidden, shown, renamed and new
/// rows, the two switches, and the order when rows were moved here.
fn merge_layouts(
    base: &SyncHomeCatalogPayload,
    ours: &SyncHomeCatalogPayload,
    theirs: &SyncHomeCatalogPayload,
) -> SyncHomeCatalogPayload {
    let mut out = theirs.clone();
    out.items.sort_by_key(|row| row.order);
    let order = keys(ours);
    for key in &order {
        let Some(mine) = row(ours, key) else { continue };
        let before = row(base, key);
        if before.is_some_and(|old| old.enabled == mine.enabled && old.custom_title == mine.custom_title) {
            continue;
        }
        match out.items.iter_mut().find(|row| row.preference_key() == *key) {
            Some(there) => {
                there.enabled = mine.enabled;
                there.custom_title.clone_from(&mine.custom_title);
            }
            None => out.items.push(mine.clone()),
        }
    }
    if moved(&keys(base), &order) {
        let there: Vec<_> = out.items.iter().map(SyncCatalogItem::preference_key).collect();
        let wanted = arranged(&order, &there);
        out.items
            .sort_by_key(|row| wanted.iter().position(|key| *key == row.preference_key()));
    }
    for (place, row) in out.items.iter_mut().enumerate() {
        row.order = i32::try_from(place).unwrap_or(i32::MAX);
    }
    if base.show_catalog_type != ours.show_catalog_type {
        out.show_catalog_type = ours.show_catalog_type;
    }
    if base.hide_unreleased_content != ours.hide_unreleased_content {
        out.hide_unreleased_content = ours.hide_unreleased_content;
    }
    out
}

/// `settings` written over the stored layout, which can hold fields this app does not know.
fn over(stored: &Value, settings: &HomeCatalogSettings) -> Step<Value> {
    let unreadable = |_| Halt::Failed("the Home layout could not be written");
    let mut next: Value = serde_json::from_str(&settings.encode()).map_err(unreadable)?;
    let (root, old_rows) = match stored {
        Value::Object(root) => (root.clone(), root.get("items").and_then(Value::as_array)),
        Value::Array(rows) => (Map::new(), Some(rows)),
        _ => (Map::new(), None),
    };
    if let Some(rows) = next.get_mut("items").and_then(Value::as_array_mut) {
        for row in rows {
            let old = old_rows
                .into_iter()
                .flatten()
                .find(|old| old.get("key") == row.get("key"))
                .and_then(Value::as_object);
            if let (Some(old), Some(new)) = (old, row.as_object()) {
                let mut merged = old.clone();
                merged.extend(new.clone());
                *row = Value::Object(merged);
            }
        }
    }
    let mut out = root;
    if let Value::Object(next) = next {
        out.extend(next);
    }
    Ok(Value::Object(out))
}

impl Home {
    pub fn open(link: &Link) -> Step<Self> {
        Ok(Self {
            ready: false,
            changed: false,
            base: or_none(saved(link, HOME_CATALOG))?.unwrap_or(Value::Null),
            remote: None,
        })
    }

    pub async fn first(&mut self, link: &Link) -> Step {
        if self.ready { Ok(()) } else { self.sync(link).await }
    }

    pub async fn send(&mut self, link: &Link) -> Step {
        if !self.ready || saved(link, HOME_CATALOG)?.unwrap_or(Value::Null) == self.base {
            return Ok(());
        }
        self.sync(link).await
    }

    async fn sync(&mut self, link: &Link) -> Step {
        let profile = link.data.profile;
        let remote = link.ask(link.accounts.pull_home_catalog(profile)).await?;
        let definitions: Vec<HomeCatalogDefinition> = link
            .data
            .catalogs()?
            .iter()
            .filter(|catalog| catalog.entry.shows_on_home())
            .map(|catalog| HomeCatalogDefinition {
                addon_id: catalog.manifest.id.clone(),
                kind: catalog.entry.kind.clone(),
                catalog_id: catalog.entry.id.clone(),
            })
            .collect();
        let stored = saved(link, HOME_CATALOG)?.unwrap_or(Value::Null);
        let ours = layout(&stored);
        let mine = ours.to_sync_payload(&definitions);
        let base = layout(&self.base).to_sync_payload(&definitions);
        // Choosing the featured catalogs writes rows here that say nothing to other devices.
        let edited = mine != base && differs_elsewhere(&link.data, &self.base, &stored)?;
        // An unreadable copy is neither applied nor replaced.
        let theirs = match &remote {
            Some(json) => Some(
                decode_home_catalog_payload(json, &ours)
                    .ok_or(Halt::Failed("the Home layout of the account could not be read"))?,
            ),
            None => None,
        };
        let mut from_there = remote.is_some();
        let wanted = match theirs {
            Some(theirs) if !edited => theirs,
            // Nobody else changed it, and the edit loses none of its rows.
            Some(theirs)
                if self.ready
                    && remote == self.remote
                    && theirs
                        .items
                        .iter()
                        .all(|there| row(&mine, &there.preference_key()).is_some()) =>
            {
                from_there = false;
                mine
            }
            Some(theirs) => merge_layouts(&base, &mine, &theirs),
            None => mine,
        };
        let mut next = stored.clone();
        if from_there {
            let mut known = home_keys(&link.data)?;
            known.extend(
                ours.items
                    .iter()
                    .filter(|row| row.key.starts_with("server:"))
                    .map(|row| row.key.clone()),
            );
            let applied = ours.clone().apply_sync_payload(&wanted, &known);
            if applied != ours {
                next = over(&stored, &applied)?;
                link.data.db.update_native_home_catalog_payload(profile, |raw| {
                    if *raw != stored {
                        return Err(replaced_meanwhile());
                    }
                    raw.clone_from(&next);
                    Ok(())
                })?;
                self.changed = true;
            }
        }
        if !edited {
            self.base = next;
            self.remote = remote;
            self.ready = true;
            return Ok(());
        }
        let local = serde_json::to_value(&wanted)
            .map_err(|_| Halt::Failed("the Home layout could not be written"))?;
        let sent = merge_home_catalog_json(remote.as_ref(), &local);
        if remote.as_ref() != Some(&sent) {
            link.ask(link.accounts.push_home_catalog(profile, &sent)).await?;
        }
        self.base = next;
        self.remote = Some(sent);
        self.ready = true;
        Ok(())
    }
}

/// `CollectionRepository`. The rows are kept as the account has them, unknown fields included.
pub(super) struct Collections {
    pub ready: bool,
    pub changed: bool,
    base: Vec<Value>,
}

fn id(row: &Value) -> Option<&str> {
    row.get("id").and_then(Value::as_str)
}

fn with_id<'a>(rows: &'a [Value], wanted: &str) -> Option<&'a Value> {
    rows.iter().find(|row| id(row) == Some(wanted))
}

/// The collections `theirs` with the ones added, changed or removed here since `base`, in this
/// order when they were moved here. One that was removed here and changed there stays.
fn merge_collections(base: &[Value], ours: &[Value], theirs: &[Value]) -> Vec<Value> {
    let ids = |rows: &[Value]| -> Vec<String> { rows.iter().filter_map(id).map(str::to_owned).collect() };
    let mut out: Vec<Value> = theirs
        .iter()
        .filter(|there| {
            let Some(id) = id(there) else { return true };
            with_id(ours, id).is_some() || with_id(base, id) != Some(*there)
        })
        .cloned()
        .collect();
    for mine in ours {
        let Some(key) = id(mine) else { continue };
        if with_id(base, key) == Some(mine) {
            continue;
        }
        match out.iter_mut().find(|row| id(row) == Some(key)) {
            Some(there) => there.clone_from(mine),
            None => out.push(mine.clone()),
        }
    }
    let order = ids(ours);
    if moved(&ids(base), &order) {
        let wanted = arranged(&order, &ids(&out));
        out.sort_by_key(|row| wanted.iter().position(|key| Some(key.as_str()) == id(row)));
    }
    out
}

impl Collections {
    pub fn open(link: &Link) -> Step<Self> {
        Ok(Self {
            ready: false,
            changed: false,
            base: or_none(Self::stored(link))?,
        })
    }

    fn stored(link: &Link) -> Step<Vec<Value>> {
        match saved(link, COLLECTIONS_KEY)? {
            None => Ok(Vec::new()),
            Some(Value::Array(rows)) => Ok(rows),
            Some(_) => Err(Halt::Failed("the saved collections could not be read")),
        }
    }

    pub async fn first(&mut self, link: &Link) -> Step {
        if self.ready { Ok(()) } else { self.sync(link).await }
    }

    pub async fn send(&mut self, link: &Link) -> Step {
        if !self.ready || Self::stored(link)? == self.base {
            return Ok(());
        }
        self.sync(link).await
    }

    async fn sync(&mut self, link: &Link) -> Step {
        let profile = link.data.profile;
        let remote = link
            .ask(link.accounts.pull_collections_for(Some(&link.user.id), profile))
            .await?;
        let remote = match remote {
            None => None,
            Some(Value::Array(rows)) => Some(rows),
            Some(_) => return Err(Halt::Failed("the collections of the account could not be read")),
        };
        if let Some(rows) = &remote {
            decode_collections(&Value::Array(rows.clone()).to_string())
                .map_err(|_| Halt::Failed("the collections of the account could not be read"))?;
        }
        let stored = Self::stored(link)?;
        // The copy this computer last had, also in an earlier run.
        let known = link.data.known_collections(&link.user)?;
        let same_there = remote
            .as_ref()
            .is_some_and(|theirs| known.as_deref() == Some(fingerprint(theirs).as_str()));
        let unsent = same_there
            && !self.ready
            && !stored.is_empty()
            && known.as_deref() != Some(fingerprint(&stored).as_str());
        let edited = stored != self.base || unsent;
        let wanted = match &remote {
            // Collections made here before anything was exchanged are not given up for none.
            Some(theirs) if known.is_none() && theirs.is_empty() => stored.clone(),
            Some(theirs) if !edited => theirs.clone(),
            Some(theirs) if !same_there => merge_collections(&self.base, &stored, theirs),
            _ => stored.clone(),
        };
        if wanted != stored {
            link.data.db.update_collections(profile, |rows| {
                if *rows != stored {
                    return Err(replaced_meanwhile());
                }
                rows.clone_from(&wanted);
                Ok(())
            })?;
            self.changed = true;
        }
        let nothing = remote.is_none() && wanted.is_empty();
        if edited && !nothing && remote.as_ref() != Some(&wanted) {
            let rows = Value::Array(wanted.clone());
            link.ask(
                link.accounts
                    .push_collections_for(Some(&link.user.id), profile, &rows),
            )
            .await?;
            link.data.remember_collections(&link.user, &wanted);
        } else if remote.as_ref() == Some(&wanted) {
            link.data.remember_collections(&link.user, &wanted);
        }
        self.base = wanted;
        self.ready = true;
        Ok(())
    }
}
