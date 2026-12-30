//! The shipping Settings → Layout → Detail Page preference, decoded by nuvio-core.
//! Each change is an in-transaction edit of the currently stored profile, not a stale UI snapshot.
use super::{Data, Result};
use nuvio_core::meta_screen::{MetaScreenSettings as Layout, MetaScreenSettingsChange as Change};
use nuvio_storage::StorageError;
use serde_json::{Map, Value};
fn invalid(e: serde_json::Error) -> StorageError {
    StorageError::Serde(e.to_string())
}
impl Data {
    pub(crate) fn edit_meta(&self, change: Change) -> Result<Layout> {
        self.db
            .update_meta_screen_payload(self.profile, move |map| {
                let raw = serde_json::to_string(map).map_err(invalid)?;
                let mut state = Layout::decode(Some(&raw));
                let old: Map<String, Value> = serde_json::from_str(&state.encode()).map_err(invalid)?;
                state.apply(change);
                let updated: Map<String, Value> = serde_json::from_str(&state.encode()).map_err(invalid)?;
                for (k, v) in updated {
                    if old.get(&k) == Some(&v) {
                        continue;
                    }
                    if k == "items" {
                        // Unknown section IDs and unknown fields of current rows belong to other versions.
                        let mut existing = map.get(&k).and_then(Value::as_array).cloned().unwrap_or_default();
                        for entry in v.as_array().into_iter().flatten() {
                            let key = entry.get("key");
                            if let Some(previous) = existing.iter_mut().find(|row| row.get("key") == key) {
                                if let Some(obj) = previous.as_object_mut() {
                                    for (f, x) in entry.as_object().into_iter().flatten() {
                                        obj.insert(f.clone(), x.clone());
                                    }
                                }
                            } else {
                                existing.push(entry.clone());
                            }
                        }
                        map.insert(k, Value::Array(existing));
                    } else {
                        map.insert(k, v);
                    }
                }
                Ok(state)
            })
            .map_err(super::err)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use nuvio_core::meta_screen::{MetaScreenBackgroundMode as Mode, MetaScreenSectionKey as K, STORAGE_KEY};
    use std::sync::Arc;
    #[test]
    fn changes_keep_foreign_fields_other_profiles_and_real_section_names() {
        let db = Arc::new(nuvio_storage::Database::open_in_memory().unwrap());
        let d = Data::new(db.clone(), 1, 1).unwrap();
        let key = nuvio_storage::profile_setting_key(STORAGE_KEY, 1);
        db.set_setting(&key,r#"{"future":42,"items":[{"key":"CAST","enabled":true,"order":4,"futureRow":17},{"key":"UNKNOWN","custom":"kept"}]}"#).unwrap();
        std::thread::scope(|s| {
            s.spawn(|| {
                d.edit_meta(Change::Enabled {
                    key: K::Cast,
                    enabled: false,
                })
                .unwrap()
            });
            s.spawn(|| {
                d.edit_meta(Change::BackgroundMode { mode: Mode::Normal })
                    .unwrap()
            });
        });
        let val: Value = serde_json::from_str(&db.get_setting(&key).unwrap().unwrap()).unwrap();
        assert_eq!(val["future"], 42);
        assert!(
            val["items"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["futureRow"] == 17)
        );
        assert!(
            val["items"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["custom"] == "kept")
        );
        let reopened = Data::new(db.clone(), 1, 1).unwrap();
        assert_eq!(reopened.meta_screen.background_mode, Mode::Normal);
        assert!(!reopened.meta_screen.is_enabled(K::Cast));
        let other = Data::new(db, 2, 2).unwrap();
        assert!(other.meta_screen.is_enabled(K::Cast));
        assert_eq!(other.meta_screen.background_mode, Mode::DominantColor);
    }
}
