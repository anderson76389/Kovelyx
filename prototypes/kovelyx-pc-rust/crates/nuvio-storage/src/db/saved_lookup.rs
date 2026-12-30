//! Single-row, profile-bound lookup used when activating an expanded Saved card.
use crate::StorageError;
use nuvio_core::library::LibraryItem;
use rusqlite::{Connection, OptionalExtension, params};

pub(crate) fn read(
    connection: &Connection,
    profile: i32,
    kind: &str,
    id: &str,
) -> Result<Option<LibraryItem>, StorageError> {
    let payload: Option<String> = connection
        .query_row(
            "SELECT payload FROM library_items WHERE profile_id = ?1 AND item_key = ?2 AND kind = ?3 AND item_id = ?4",
            params![profile, format!("{kind}:{id}"), kind, id],
            |r| r.get(0),
        )
        .optional()?;
    payload
        .map(|json| {
            let item: LibraryItem = serde_json::from_str(&json)
                .map_err(|_| StorageError::Serde("Unreadable Saved item.".into()))?;
            if item.kind != kind || item.id != id {
                return Err(StorageError::Serde("Saved item identity changed.".into()));
            }
            Ok(item)
        })
        .transpose()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn db() -> Connection {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch("CREATE TABLE library_items(profile_id INTEGER NOT NULL,item_key TEXT NOT NULL,kind TEXT NOT NULL,item_id TEXT NOT NULL,payload TEXT NOT NULL,PRIMARY KEY(profile_id,item_key));").unwrap();
        c
    }
    fn put(c: &Connection, profile: i32, kind: &str, id: &str, name: &str) {
        let item = LibraryItem {
            kind: kind.into(),
            id: id.into(),
            name: name.into(),
            ..Default::default()
        };
        c.execute(
            "INSERT INTO library_items VALUES (?1,?2,?3,?4,?5)",
            params![
                profile,
                format!("{kind}:{id}"),
                kind,
                id,
                serde_json::to_string(&item).unwrap()
            ],
        )
        .unwrap();
    }
    #[test]
    fn exact_profile_and_kind_select_their_own_rows_only() {
        let c = db();
        put(&c, 1, "movie", "sample:2", "one");
        put(&c, 2, "movie", "sample:2", "two");
        put(&c, 1, "series", "sample:2", "three");
        assert_eq!(read(&c, 1, "movie", "sample:2").unwrap().unwrap().name, "one");
        assert_eq!(read(&c, 2, "movie", "sample:2").unwrap().unwrap().name, "two");
        assert_eq!(read(&c, 1, "series", "sample:2").unwrap().unwrap().name, "three");
        assert!(read(&c, 3, "series", "sample:2").unwrap().is_none());
    }
    #[test]
    fn rejects_stale_identity_and_unreadable_payload_without_changing_rows() {
        let c = db();
        put(&c, 1, "movie", "example", "one");
        c.execute("UPDATE library_items SET item_id='renamed'", [])
            .unwrap();
        assert!(read(&c, 1, "movie", "example").unwrap().is_none());
        c.execute("UPDATE library_items SET item_id='example',payload='{}'", [])
            .unwrap();
        assert!(read(&c, 1, "movie", "example").is_err());
        assert_eq!(
            c.query_row("SELECT payload FROM library_items", [], |r| r.get::<_, String>(0))
                .unwrap(),
            "{}"
        );
    }
    #[test]
    fn rejects_even_decodable_mismatched_document() {
        let c = db();
        put(&c, 1, "movie", "a", "A");
        put(&c, 2, "movie", "b", "B");
        c.execute("UPDATE library_items SET payload=(SELECT payload FROM library_items WHERE profile_id=2) WHERE profile_id=1",[]).unwrap();
        assert!(read(&c, 1, "movie", "a").is_err());
        assert!(read(&c, 1, "movie", "b").unwrap().is_none());
    }
    #[test]
    fn lookup_does_not_decode_neighboring_rows_or_retain_deleted_title() {
        let c = db();
        put(&c, 1, "movie", "good", "Valid");
        put(&c, 1, "movie", "bad", "Bad");
        c.execute(
            "UPDATE library_items SET payload='malformed' WHERE item_id='bad'",
            [],
        )
        .unwrap();
        assert_eq!(read(&c, 1, "movie", "good").unwrap().unwrap().name, "Valid");
        c.execute("DELETE FROM library_items WHERE item_id='good'", [])
            .unwrap();
        assert!(read(&c, 1, "movie", "good").unwrap().is_none());
    }
}
