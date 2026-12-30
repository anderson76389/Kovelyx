//! Native edits use current transactional data rather than replacing a stale UI snapshot.
use crate::services::{Data, Result};
use nuvio_core::collections::{
    Collection, CollectionCatalogSource, CollectionSource, collections_for_editor, collections_from_editor,
    deduplicated_by_id, merge_collections_json,
};
use nuvio_storage::StorageError;
use serde_json::{Value, json};
use std::sync::Arc;

/// `AvailableCollectionCatalog`.
#[derive(Clone, Debug)]
pub(crate) struct CatalogChoice {
    pub(crate) addon_id: String,
    pub(crate) addon_name: String,
    pub(crate) kind: String,
    pub(crate) catalog_id: String,
    pub(crate) title: String,
    pub(crate) genres: Vec<String>,
    pub(crate) requires_genre: bool,
    pub(crate) default_genre: Option<String>,
}
impl CatalogChoice {
    pub(crate) fn is(&self, source: &CollectionSource) -> bool {
        source.addon_catalog_source().is_some_and(|source| {
            source.addon_id == self.addon_id
                && source.kind == self.kind
                && source.catalog_id == self.catalog_id
        })
    }
    /// The catalog as a new source of a folder, with the first genre when it needs one.
    pub(crate) fn source(&self) -> CollectionSource {
        let first = self.genres.first().filter(|_| self.requires_genre);
        CollectionSource {
            addon_id: Some(self.addon_id.clone()),
            kind: Some(self.kind.clone()),
            catalog_id: Some(self.catalog_id.clone()),
            genre: self.default_genre.clone().or(first.cloned()),
            ..source("addon")
        }
    }
}
/// A source without anything but who provides it.
pub(crate) fn source(provider: &str) -> CollectionSource {
    CollectionSource {
        provider: provider.into(),
        addon_id: None,
        kind: None,
        catalog_id: None,
        genre: None,
        tmdb_source_type: None,
        title: None,
        tmdb_id: None,
        trakt_list_id: None,
        media_type: None,
        sort_by: None,
        sort_how: None,
        filters: None,
    }
}

/// What the list of the collections does by itself.
#[derive(Clone, Debug)]
pub(crate) enum CollectionChange {
    Move(String, usize),
    Delete(String),
}

/// An opened collection, and what was saved when it was opened.
#[derive(Clone)]
pub(crate) struct CollectionDraft {
    owner: Arc<nuvio_storage::Database>,
    profile: i32,
    baseline: Vec<Value>,
    root_id: String,
    is_new: bool,
}
impl CollectionDraft {
    pub(crate) fn is_new(&self) -> bool {
        self.is_new
    }
    fn matches_owner(&self, data: &Data) -> bool {
        self.profile == data.profile && Arc::ptr_eq(&self.owner, &data.db)
    }
}

fn invalid(message: &str) -> StorageError {
    StorageError::Serde(message.into())
}
fn explain(error: StorageError) -> String {
    match error {
        StorageError::Serde(message) => message,
        _ => "The collection could not be saved for this profile.".into(),
    }
}

impl Data {
    /// `getAvailableCatalogs`: what the addons can list without being asked for more than a genre.
    pub(crate) fn collection_choices(&self) -> Result<Vec<CatalogChoice>> {
        let mut choices = Vec::new();
        for addon in self.addons().active_addons().map_err(super::super::err)? {
            let name = addon.display_title();
            let Some(manifest) = addon.manifest else { continue };
            for catalog in manifest.catalogs {
                let mut asked = catalog.required_extra_names().into_iter();
                if !asked.all(|name| name.eq_ignore_ascii_case("genre")) {
                    continue;
                }
                let genres = || {
                    let extras = catalog.extra.iter();
                    extras.filter(|extra| extra.name.trim().eq_ignore_ascii_case("genre"))
                };
                let genre = genres().find(|extra| !extra.options.is_empty());
                let named = !catalog.name.trim().is_empty();
                choices.push(CatalogChoice {
                    addon_id: manifest.id.clone(),
                    addon_name: name.clone(),
                    genres: genre.map(|extra| extra.options.clone()).unwrap_or_default(),
                    requires_genre: catalog.requires_extra("genre"),
                    default_genre: catalog.required_genre_default(),
                    title: if named { &catalog.name } else { &catalog.id }.clone(),
                    kind: catalog.kind,
                    catalog_id: catalog.id,
                });
            }
        }
        Ok(choices)
    }

    /// Opens a saved collection, or a new one, for its page to change.
    pub(crate) fn begin_collection_draft(
        &self,
        existing: Option<&str>,
    ) -> Result<(CollectionDraft, Collection)> {
        let unreadable = "The saved collection data could not be read.";
        let key = nuvio_storage::profile_setting_key(super::COLLECTIONS_KEY, self.profile);
        let saved = self.db.get_setting(&key).map_err(super::super::err)?;
        let baseline: Vec<Value> = saved
            .map(|raw| serde_json::from_str(&raw))
            .transpose()
            .map_err(|_| unreadable)?
            .unwrap_or_default();
        let opened: Collection = match existing {
            Some(id) => {
                let same = |row: &&Value| row.get("id").and_then(Value::as_str) == Some(id);
                if baseline.iter().filter(same).count() != 1 {
                    return Err("The collection is unavailable or its identity is ambiguous.".into());
                }
                let all = serde_json::from_value(Value::Array(baseline.clone())).map_err(|_| unreadable)?;
                let all = self.with_folder_settings(collections_for_editor(all));
                let found = all.into_iter().find(|collection| collection.id == id);
                found.ok_or(unreadable)?
            }
            None => serde_json::from_value(json!({"id": uuid::Uuid::new_v4().to_string(), "title": ""}))
                .map_err(|_| "Could not create an empty collection draft.")?,
        };
        let draft = CollectionDraft {
            owner: self.db.clone(),
            profile: self.profile,
            baseline,
            root_id: opened.id.clone(),
            is_new: existing.is_none(),
        };
        Ok((draft, opened))
    }

    /// Saves the opened collection as it is now. What this app does not know about it, and the
    /// other collections, stay as they were written.
    pub(crate) fn save_collection_draft(
        &self,
        draft: &CollectionDraft,
        mut edited: Collection,
    ) -> Result<Vec<Collection>> {
        if !draft.matches_owner(self) || edited.id != draft.root_id {
            return Err("The selected profile changed. Open the collection again.".into());
        }
        edited.title = edited.title.trim().to_owned();
        if edited.title.is_empty() {
            return Err("Enter a name for the collection.".into());
        }
        self.keep_folder_settings(&edited)?;
        let touched = collections_from_editor(vec![edited]);
        let saved = self.db.update_collections(self.profile, |stored| {
            if stored != &draft.baseline {
                return Err(invalid(
                    "Collections changed while this one was open. Open it again to edit the latest copy.",
                ));
            }
            let slot = stored
                .iter()
                .position(|row| row.get("id").and_then(Value::as_str) == Some(&draft.root_id));
            let original = Value::Array(slot.map(|i| vec![stored[i].clone()]).unwrap_or_default());
            let mut merged = merge_collections_json(&original, &touched);
            restore_original_sources(&original, &mut merged, &touched);
            let edited = merged.as_array_mut().filter(|edited| edited.len() == 1);
            let edited = edited.and_then(Vec::pop);
            let mut edited = edited.ok_or_else(|| invalid("Invalid collection draft."))?;
            if let Some(raw) = slot.map(|i| &stored[i]) {
                let old: Collection =
                    serde_json::from_value(raw.clone()).map_err(|_| invalid("Invalid saved collection."))?;
                let before = serde_json::to_value(&collections_for_editor(vec![old])[0])
                    .map_err(|_| invalid("Invalid saved collection."))?;
                let after =
                    serde_json::to_value(&touched[0]).map_err(|_| invalid("Invalid collection draft."))?;
                preserve_unchanged_fields(&before, &after, raw, &mut edited);
            }
            match slot {
                Some(i) => stored[i] = edited,
                None => stored.push(edited),
            }
            serde_json::from_value::<Vec<Collection>>(Value::Array(stored.clone()))
                .map(deduplicated_by_id)
                .map_err(|_| invalid("Could not save an invalid collection list."))
        });
        saved.map(|list| self.with_folder_settings(list)).map_err(explain)
    }

    pub(crate) fn edit_collections(&self, change: CollectionChange) -> Result<Vec<Collection>> {
        let saved = self.db.update_collections(self.profile, |stored| {
            let raw = Value::Array(stored.clone());
            let collections = serde_json::from_value::<Vec<Collection>>(raw.clone()).map_err(|_| {
                invalid("The current collection data could not be read; nothing was changed.")
            })?;
            let mut list = collections_for_editor(deduplicated_by_id(collections));
            match change {
                CollectionChange::Move(id, to) => {
                    let from = list.iter().position(|collection| collection.id == id);
                    let from = from.ok_or_else(|| invalid("This collection no longer exists."))?;
                    let moved = list.remove(from);
                    list.insert(to.min(list.len()), moved);
                }
                CollectionChange::Delete(id) => list.retain(|collection| collection.id != id),
            }
            let list = collections_from_editor(list);
            let mut merged = merge_collections_json(&raw, &list);
            restore_original_sources(&raw, &mut merged, &list);
            *stored = merged.as_array_mut().map(std::mem::take).unwrap_or_default();
            Ok(list)
        });
        saved.map(|list| self.with_folder_settings(list)).map_err(explain)
    }
}

/// Keep the original JSON representation for every field the editor did not change.
fn preserve_unchanged_fields(before: &Value, after: &Value, raw: &Value, merged: &mut Value) {
    let (Some(b), Some(a), Some(r), Some(m)) = (
        before.as_object(),
        after.as_object(),
        raw.as_object(),
        merged.as_object_mut(),
    ) else {
        return;
    };
    for key in b
        .keys()
        .chain(a.keys())
        .collect::<std::collections::BTreeSet<_>>()
    {
        if b.get(key) == a.get(key) {
            if let Some(original) = r.get(key) {
                m.insert(key.clone(), original.clone());
            } else {
                m.remove(key);
            }
        } else if key == "folders"
            && let (Some(before), Some(after), Some(raw), Some(merged)) = (
                b.get(key).and_then(Value::as_array),
                a.get(key).and_then(Value::as_array),
                r.get(key).and_then(Value::as_array),
                m.get_mut(key).and_then(Value::as_array_mut),
            )
        {
            for (dst, next) in merged.iter_mut().zip(after) {
                let id = next.get("id").and_then(Value::as_str);
                let find = |row: &&Value| row.get("id").and_then(Value::as_str) == id;
                if let (Some(before), Some(raw)) = (before.iter().find(find), raw.iter().find(find)) {
                    preserve_unchanged_fields(before, next, raw, dst);
                }
            }
        }
    }
}

fn by_id<'a>(items: &'a Value, id: &str) -> Option<&'a Value> {
    items
        .as_array()?
        .iter()
        .rev()
        .find(|v| v.get("id").and_then(Value::as_str) == Some(id))
}

/// The shared encoder preserves known source keys. Preserve an exact raw source value when its
/// typed value did not change, even if a future provider has no known identity key or two genres
/// share the same catalog key. Consume matches once so distinct opaque source IDs are not collapsed.
fn keep_sources<T: PartialEq>(
    old: &Value,
    target: &mut Value,
    current: &[T],
    parse: impl Fn(Value) -> Option<T>,
) {
    let (Some(a), Some(b)) = (old.as_array(), target.as_array_mut()) else {
        return;
    };
    let mut unmatched = a
        .iter()
        .filter_map(|raw| {
            let value = parse(raw.clone())?;
            Some((raw, value))
        })
        .collect::<Vec<_>>();
    for (out, value) in b.iter_mut().zip(current) {
        if let Some(i) = unmatched.iter().position(|(_, old)| old == value) {
            *out = unmatched.remove(i).0.clone();
        }
    }
}
fn restore_original_sources(old: &Value, new: &mut Value, collections: &[Collection]) {
    let Some(rows) = new.as_array_mut() else { return };
    for (row, c) in rows.iter_mut().zip(collections) {
        let Some(old) = by_id(old, &c.id).and_then(|r| r.get("folders")) else {
            continue;
        };
        let Some(folders) = row.get_mut("folders").and_then(Value::as_array_mut) else {
            continue;
        };
        for (f, item) in folders.iter_mut().zip(&c.folders) {
            let Some(prev) = by_id(old, &item.id) else {
                continue;
            };
            if let (Some(src), Some(out)) = (prev.get("sources"), f.get_mut("sources")) {
                keep_sources::<CollectionSource>(src, out, &item.resolved_sources(), |raw| {
                    serde_json::from_value(raw).ok()
                });
            }
            if let (Some(src), Some(out)) = (prev.get("catalogSources"), f.get_mut("catalogSources")) {
                keep_sources::<CollectionCatalogSource>(src, out, &item.resolved_catalog_sources(), |raw| {
                    serde_json::from_value(raw).ok()
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data(profile: i32) -> Data {
        let db = Arc::new(nuvio_storage::Database::open_in_memory().unwrap());
        Data::new(db, profile, 1).unwrap()
    }
    fn key(data: &Data) -> String {
        nuvio_storage::profile_setting_key(super::super::COLLECTIONS_KEY, data.profile)
    }
    fn saved(data: &Data) -> Value {
        serde_json::from_str(&data.db.get_setting(&key(data)).unwrap().unwrap()).unwrap()
    }

    #[test]
    fn an_edit_keeps_what_it_did_not_touch_and_gives_way_to_a_newer_one() {
        let owner = data(1);
        let other = Data::new(owner.db.clone(), 2, 1).unwrap();
        let initial = json!([
            {"id":"c","title":"Old","future":{"keep":true},"folders":[
                {"id":"f","title":"Before","x-future":"opaque"}]},
            {"id":"other","title":"untouched","opaque":[3,4],"folders":[]}
        ]);
        owner.db.set_setting(&key(&owner), &initial.to_string()).unwrap();
        let (draft, mut opened) = owner.begin_collection_draft(Some("c")).unwrap();
        assert!(!draft.is_new());
        opened.title = " Edited ".into();
        opened.folders[0].title = "After".into();
        opened.view_mode = "ROWS".into();
        assert!(other.save_collection_draft(&draft, opened.clone()).is_err());
        assert!(data(1).save_collection_draft(&draft, opened.clone()).is_err());
        assert_eq!(saved(&owner), initial);
        let list = owner.save_collection_draft(&draft, opened.clone()).unwrap();
        assert_eq!(
            (list[0].title.as_str(), list[0].view_mode.as_str()),
            ("Edited", "ROWS")
        );
        let raw = saved(&owner);
        assert_eq!(raw[1], initial[1]);
        assert_eq!(raw[0]["future"], initial[0]["future"]);
        assert_eq!(raw[0]["folders"][0]["x-future"], "opaque");
        assert!(
            raw[0].get("pinToTop").is_none(),
            "what was not there and is as before stays out"
        );
        // Another copy was saved since this one was opened.
        assert!(owner.save_collection_draft(&draft, opened).is_err());
        let account = Data::new(Arc::new(owner.db.session_handle()), 1, 1).unwrap();
        let (stale, opened) = account.begin_collection_draft(Some("c")).unwrap();
        owner.db.replace_session("another-fixture-owner", true).unwrap();
        assert!(account.save_collection_draft(&stale, opened).is_err());
    }

    #[test]
    fn moving_and_adding_keep_the_sources_of_other_apps() {
        let data = data(2);
        let raw = json!([
            {"id":"a","title":"A","folders":[{"id":"f","title":"Folder","futureFolderField":true,"sources":[
                {"provider":"future","customId":"private-id-1","unknown":{"preserve":true}},
                {"provider":"future","customId":"private-id-2"}
            ]}],"futureCollectionField":{"key":9}},
            {"id":"b","title":"B","folders":[]}
        ]);
        data.db.set_setting(&key(&data), &raw.to_string()).unwrap();
        data.edit_collections(CollectionChange::Move("b".into(), 0))
            .unwrap();
        let (draft, mut opened) = data.begin_collection_draft(Some("a")).unwrap();
        opened.folders[0].title = "New title".into();
        data.save_collection_draft(&draft, opened).unwrap();
        let (draft, mut opened) = data.begin_collection_draft(None).unwrap();
        assert!(draft.is_new());
        assert!(
            data.save_collection_draft(&draft, opened.clone()).is_err(),
            "it needs a name"
        );
        opened.title = "Another".into();
        data.save_collection_draft(&draft, opened).unwrap();
        let after = saved(&data);
        assert_eq!(after[0]["id"], "b");
        assert_eq!(after[1]["futureCollectionField"], raw[0]["futureCollectionField"]);
        assert_eq!(after[1]["folders"][0]["futureFolderField"], true);
        assert_eq!(after[1]["folders"][0]["sources"], raw[0]["folders"][0]["sources"]);
        assert_eq!(after[1]["folders"][0]["title"], "New title");
        assert_eq!(after[2]["title"], "Another");
        data.edit_collections(CollectionChange::Delete("b".into()))
            .unwrap();
        assert_eq!(saved(&data).as_array().unwrap().len(), 2);
    }

    #[test]
    fn a_folder_can_keep_its_picture_still_on_this_computer() {
        let data = data(1);
        let raw = json!([{"id":"c","title":"C","folders":[
            {"id":"f","title":"F","focusGifUrl":"https://example.invalid/a.gif"}]}]);
        data.db.set_setting(&key(&data), &raw.to_string()).unwrap();
        let (draft, mut opened) = data.begin_collection_draft(Some("c")).unwrap();
        assert!(opened.folders[0].mobile_focus_gif_enabled);
        opened.folders[0].mobile_focus_gif_enabled = false;
        let list = data.save_collection_draft(&draft, opened).unwrap();
        assert!(!list[0].folders[0].mobile_focus_gif_enabled);
        assert!(!data.collections().unwrap()[0].folders[0].mobile_focus_gif_enabled);
        assert!(
            saved(&data)[0]["folders"][0]
                .get("mobileFocusGifEnabled")
                .is_none()
        );
    }
}
