//! Profile-scoped, local Catalogs settings adapter. No provider or account calls are
//! made by loading, reordering, toggling, renaming or resetting this projection.
#[path = "catalog_order.rs"]
mod order;
use super::{Catalog, Data, Result};
use nuvio_core::{collections::Collection, home_catalog::HomeCatalogSettings};
use nuvio_storage::{Database, StorageError, profile_setting_key};
pub(crate) use order::{Definition, Edit, Projection, Row};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

const STORAGE: &str = "home_catalog_settings";

#[derive(Clone, Debug, PartialEq, Eq, Default)]
struct Definitions {
    rows: Vec<Definition>,
    pub pending: bool,
    pub unavailable: bool,
}

fn collection_row(c: &Collection) -> Option<Definition> {
    (!c.folders.is_empty()).then(|| Definition {
        key: format!("collection_{}", c.id),
        name: c.title.clone(),
        media_type: None,
        addon_name: String::new(),
        addon_group: None,
        collection_folders: Some(c.folders.len()),
        pinned: c.pin_to_top,
    })
}

fn load_definitions(data: &Data) -> Result<Definitions> {
    let mut output = Definitions::default();
    let mut seen = BTreeSet::new();
    for (group, addon) in data.addon_list()?.into_iter().enumerate() {
        if !addon.enabled {
            continue;
        }
        output.pending |= addon.is_refreshing;
        output.unavailable |= addon.error_message.is_some();
        if addon.manifest.is_none() {
            continue;
        }
        let name = addon.display_title();
        let Some(manifest) = addon.manifest else { continue };
        for e in manifest.catalogs.iter().filter(|e| e.shows_on_home()) {
            let key = format!("{}:{}:{}", manifest.id, e.kind, e.id);
            if seen.insert(key.clone()) {
                output.rows.push(Definition {
                    key,
                    name: if e.name.trim().is_empty() {
                        manifest.name.clone()
                    } else {
                        e.name.clone()
                    },
                    media_type: Some(e.kind.clone()),
                    addon_name: name.clone(),
                    addon_group: Some(group),
                    collection_folders: None,
                    pinned: false,
                });
            }
        }
    }
    let groups = output.rows.iter().filter_map(|row| row.addon_group).max();
    let servers = data.server_definitions(groups.map_or(0, |last| last + 1))?;
    output
        .rows
        .extend(servers.into_iter().filter(|row| seen.insert(row.key.clone())));
    for c in data.collections()? {
        if let Some(row) = collection_row(&c) {
            if !seen.insert(row.key.clone()) {
                return Err("The Home collection identifier conflicts with a catalog.".into());
            }
            output.rows.push(row);
        }
    }
    Ok(output)
}

/// The keys of every row Home can show now.
pub(crate) fn home_keys(data: &Data) -> Result<Vec<String>> {
    let rows = load_definitions(data)?.rows;
    Ok(rows.into_iter().map(|row| row.key).collect())
}

/// Whether two stored layouts show Home differently on the other devices: another order, other
/// names, other hidden rows or other switches. The featured catalogs, following the addons' order
/// and the rows of media servers are choices of this computer.
pub(crate) fn differs_elsewhere(data: &Data, a: &Value, b: &Value) -> Result<bool> {
    let definitions = load_definitions(data)?.rows;
    let seen = |raw: &Value| -> Result<_> {
        let settings = order::settings(raw)?;
        let mut view = order::project(raw, &definitions)?;
        view.stored.retain(|key| !key.starts_with("server:"));
        let rows: BTreeMap<_, _> = view
            .rows
            .into_iter()
            .filter(|row| !row.definition.key.starts_with("server:"))
            .map(|row| (row.definition.key, (row.custom_title, row.enabled)))
            .collect();
        let switches = (settings.show_catalog_type, settings.hide_unreleased_content);
        Ok((switches, view.stored, rows))
    };
    Ok(seen(a)? != seen(b)?)
}

fn load_raw(data: &Data) -> Result<Value> {
    let key = profile_setting_key(STORAGE, data.profile);
    match data.db.get_setting(&key).map_err(|e| e.to_string())? {
        Some(raw) if !raw.trim().is_empty() => {
            serde_json::from_str(&raw).map_err(|_| "Saved Home catalog preferences could not be read.".into())
        }
        _ => Ok(Value::Null),
    }
}

#[derive(Clone)]
pub(crate) struct Snapshot {
    db: Arc<Database>,
    profile: i32,
    raw: Arc<Value>,
    revision: Arc<()>,
    definitions: Arc<Definitions>,
    pub projection: Arc<Projection>,
}
impl Snapshot {
    pub fn bound(&self, data: &Data) -> bool {
        self.profile == data.profile && Arc::ptr_eq(&self.db, &data.db)
    }
    pub fn same_revision(&self, other: &Self) -> bool {
        self.profile == other.profile
            && Arc::ptr_eq(&self.db, &other.db)
            && Arc::ptr_eq(&self.revision, &other.revision)
    }
    pub fn revision(&self) -> Arc<()> {
        self.revision.clone()
    }
    pub fn matches_revision(&self, revision: &Arc<()>) -> bool {
        Arc::ptr_eq(&self.revision, revision)
    }
    pub fn pending(&self) -> bool {
        self.definitions.pending
    }
    pub fn unavailable(&self) -> bool {
        self.definitions.unavailable
    }
}

impl Data {
    pub(crate) fn native_catalog_settings(&self) -> Result<Snapshot> {
        let raw = load_raw(self)?;
        let definitions = load_definitions(self)?;
        let projection = order::project(&raw, &definitions.rows)?;
        Ok(Snapshot {
            db: self.db.clone(),
            profile: self.profile,
            raw: Arc::new(raw),
            revision: Arc::new(()),
            definitions: Arc::new(definitions),
            projection: Arc::new(projection),
        })
    }

    pub(crate) fn edit_native_catalog_settings(&self, expected: &Snapshot, change: Edit) -> Result<Snapshot> {
        if !expected.bound(self) {
            return Err("These catalog settings belong to another profile. Reopen Catalogs.".into());
        }
        // Verify current cached catalog and collection definitions independently of the payload.
        // The raw preference CAS below is atomic under the existing profile DB transaction.
        let definitions = load_definitions(self)?;
        if *expected.definitions != definitions {
            return Err("Available catalogs changed. Reopen Catalogs.".into());
        }
        let (raw, projection) = self
            .db
            .update_native_home_catalog_payload(self.profile, |raw| {
                if *raw != *expected.raw {
                    return Err(StorageError::Io(
                        "Catalog settings changed. Reopen Catalogs.".into(),
                    ));
                }
                let next = order::edit(raw, &definitions.rows, &change).map_err(StorageError::Io)?;
                let projection = order::project(&next, &definitions.rows).map_err(StorageError::Io)?;
                *raw = next.clone();
                Ok((next, projection))
            })
            .map_err(|e| e.to_string())?;
        Ok(Snapshot {
            db: self.db.clone(),
            profile: self.profile,
            raw: Arc::new(raw),
            revision: Arc::new(()),
            definitions: Arc::new(definitions),
            projection: Arc::new(projection),
        })
    }
}

// Compute the combined key order off the UI thread, from the exact same native Home
// sources that will be rendered. Actual visibility is still handled by HomeSpec.
pub(crate) fn home_order(
    settings: &HomeCatalogSettings,
    catalogs: &[Catalog],
    collections: &[Collection],
) -> Result<Vec<String>> {
    let mut seen = BTreeSet::new();
    let mut owners = BTreeMap::new();
    let mut definitions = Vec::new();
    for c in catalogs.iter().filter(|c| c.entry.shows_on_home()) {
        let key = super::settings::catalog_key(c);
        if !seen.insert(key.clone()) {
            continue;
        }
        let next = owners.len();
        // Compare transport identities only in this transient local map. They are never
        // put in the rendered model, logs or preference payload.
        let group = *owners.entry(c.manifest.transport_url.as_str()).or_insert(next);
        definitions.push(Definition {
            key,
            name: c.entry.name.clone(),
            media_type: Some(c.entry.kind.clone()),
            addon_name: c.manifest.name.clone(),
            addon_group: Some(group),
            collection_folders: None,
            pinned: false,
        });
    }
    for c in collections {
        if let Some(row) = collection_row(c) {
            if !seen.insert(row.key.clone()) {
                return Err("The Home collection identifier conflicts with a catalog.".into());
            }
            definitions.push(row);
        }
    }
    let raw = serde_json::to_value(settings).map_err(|_| "Invalid Home catalog settings.")?;
    Ok(order::project(&raw, &definitions)?
        .rows
        .into_iter()
        .map(|r| r.definition.key)
        .collect())
}
