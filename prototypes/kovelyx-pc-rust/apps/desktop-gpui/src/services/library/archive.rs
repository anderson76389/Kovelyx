//! The collections of a profile as text, and the copy of them that the account has.
use crate::services::{Data, Result};
use nuvio_core::collections::{Collection, decode_collections, merge_collections_json};
use nuvio_sync::User;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashSet;

impl Data {
    fn archive_rows(&self) -> Result<Vec<Value>> {
        let key = nuvio_storage::profile_setting_key(super::COLLECTIONS_KEY, self.profile);
        let raw = self
            .db
            .get_setting(&key)
            .map_err(|_| "The active profile cannot be accessed.")?;
        match raw.as_deref().map(str::trim) {
            Some(s) if !s.is_empty() => {
                serde_json::from_str(s).map_err(|_| "The saved collections archive is invalid.".into())
            }
            _ => Ok(Vec::new()),
        }
    }
    /// `exportToJson`: as they are stored, with what other apps wrote in them.
    pub(crate) fn collections_text(&self) -> Result<String> {
        Ok(Value::Array(self.archive_rows()?).to_string())
    }
    /// `importFromJson`: the text takes the place of all the collections there are.
    pub(crate) fn replace_collections(&self, text: &str) -> Result<Vec<Collection>> {
        let mut known = HashSet::new();
        let mut list = decode_collections(text)?;
        list.retain(|collection| known.insert(collection.id.clone()));
        let written: Value = serde_json::from_str(text.trim()).unwrap_or_default();
        let merged = merge_collections_json(&written, &list);
        let Value::Array(rows) = merged else {
            return Err("The collections could not be read.".into());
        };
        self.db
            .update_collections(self.profile, |stored| {
                *stored = rows;
                Ok(())
            })
            .map_err(|_| "The collections could not be saved.")?;
        Ok(list)
    }
    /// The account's copy when this computer last read or sent it (`sync/documents.rs`).
    fn known_copy_key(&self, user: &User) -> String {
        format!("gpui_collections_known_{}_{}", user.id, self.profile)
    }
    /// The fingerprint of that copy, if there was one.
    pub(crate) fn known_collections(&self, user: &User) -> Result<Option<String>> {
        self.db
            .get_setting(&self.known_copy_key(user))
            .map_err(|_| "The active profile cannot be accessed.".into())
    }
    /// When this cannot be saved, changes made while the app is closed are taken for old ones.
    pub(crate) fn remember_collections(&self, user: &User, copy: &[Value]) {
        let _ = self
            .db
            .set_setting(&self.known_copy_key(user), &fingerprint(copy));
    }
}
/// The server stores the array as `jsonb`, which gives the keys back in another order.
pub(crate) fn fingerprint(copy: &[Value]) -> String {
    let mut copy = Value::Array(copy.to_vec());
    copy.sort_all_objects();
    Sha256::digest(copy.to_string().as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::Arc;
    #[test]
    fn a_copy_is_known_whatever_order_the_server_gives_its_keys_in() {
        let sent = [json!({ "id": "a", "title": "T" })];
        let back: Vec<Value> = serde_json::from_str(r#"[{"title":"T","id":"a"}]"#).unwrap();
        assert_eq!(fingerprint(&sent), fingerprint(&back));
        assert_ne!(
            fingerprint(&sent),
            fingerprint(&[json!({ "id": "a", "title": "U" })])
        );
    }

    #[test]
    fn collections_go_to_another_profile_with_what_is_not_known_here() {
        let db = Arc::new(nuvio_storage::Database::open_in_memory().unwrap());
        let [mine, other] = [1, 2].map(|n| super::super::test_profile_data(db.clone(), n).unwrap());
        let written = json!([{"id":"a","title":"One","later":{"version":9},"folders":[{
            "id":"f","title":"Folder","coverImageUrl":"https://art.invalid/a.png?size=2",
            "sources":[{"provider":"future","customId":"x"}]
        }]}]);
        mine.replace_collections(&format!("\n{written:#}\n")).unwrap();
        assert!(other.collections().unwrap().is_empty());
        let text = mine.collections_text().unwrap();
        assert!(text.contains(r#""later":{"version":9}"#) && text.contains("size=2"));
        other.replace_collections(&text).unwrap();
        assert_eq!(other.collections().unwrap()[0].title, "One");
        assert!(other.replace_collections("{").is_err());
        let twice = r#"[{"id":"a","title":"One"},{"id":"a","title":"Again"}]"#;
        assert_eq!(other.replace_collections(twice).unwrap().len(), 1);
    }
}
