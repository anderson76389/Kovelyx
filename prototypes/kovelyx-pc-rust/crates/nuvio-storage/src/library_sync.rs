//! Library sync state (`LibraryLocalState`, `LibrarySyncReconciler`): the delta cursor and the
//! keys changed locally since the last push, kept in the same transactions as the items.

use std::collections::{HashMap, HashSet};

use nuvio_core::library::{LibraryItem, LibraryStatusChange, is_server_item_id};
use rusqlite::{OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};

use crate::{Database, StorageError};

/// `LIBRARY_SNAPSHOT_VERSION`: the snapshot that carries the statuses.
pub const LIBRARY_SNAPSHOT_VERSION: i64 = 1;

/// `LibrarySyncKey`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct LibrarySyncKey {
    pub content_id: String,
    pub content_type: String,
}

/// `LibraryDeltaEvent`.
#[derive(Debug, Clone, PartialEq)]
pub struct LibraryDeltaEvent {
    pub event_id: i64,
    pub operation: String,
    pub item: LibraryItem,
}

/// Local changes not yet pushed. `seq` marks how far a successful push may clear.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LibraryPending {
    pub upserts: Vec<LibraryItem>,
    pub deletes: Vec<LibrarySyncKey>,
    pub seq: i64,
}

impl LibraryPending {
    pub fn is_empty(&self) -> bool {
        self.upserts.is_empty() && self.deletes.is_empty()
    }
}

fn key(kind: &str, id: &str) -> String {
    format!("{kind}:{id}")
}

/// Records a local upsert or deletion; the latest change of a key wins.
pub(crate) fn mark_pending(
    tx: &Transaction<'_>,
    profile_id: i32,
    kind: &str,
    id: &str,
    deleted: bool,
) -> Result<(), StorageError> {
    tx.execute(
        "INSERT OR REPLACE INTO library_pending
         (profile_id, item_key, content_id, content_type, deleted, seq)
         VALUES (?1, ?2, ?3, ?4, ?5, (SELECT IFNULL(MAX(seq), 0) + 1 FROM library_pending))",
        params![profile_id, key(kind, id), id, kind, deleted],
    )?;
    Ok(())
}

fn pending_keys(
    tx: &Transaction<'_>,
    profile_id: i32,
) -> Result<(HashSet<String>, HashSet<String>), StorageError> {
    let mut statement = tx.prepare("SELECT item_key, deleted FROM library_pending WHERE profile_id = ?1")?;
    let rows = statement.query_map(params![profile_id], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, bool>(1)?))
    })?;
    let mut upserts = HashSet::new();
    let mut deletes = HashSet::new();
    for row in rows {
        let (key, deleted) = row?;
        if deleted {
            deletes.insert(key);
        } else {
            upserts.insert(key);
        }
    }
    Ok((upserts, deletes))
}

fn load_items(tx: &Transaction<'_>, profile_id: i32) -> Result<HashMap<String, LibraryItem>, StorageError> {
    let mut statement = tx.prepare("SELECT item_key, payload FROM library_items WHERE profile_id = ?1")?;
    let rows = statement.query_map(params![profile_id], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    let mut items = HashMap::new();
    for row in rows {
        let (key, payload) = row?;
        if let Ok(item) = serde_json::from_str::<LibraryItem>(&payload) {
            items.insert(key, item);
        }
    }
    Ok(items)
}

/// One saved item, by its key.
pub(crate) fn load_item(
    tx: &Transaction<'_>,
    profile_id: i32,
    key: &str,
) -> Result<Option<LibraryItem>, StorageError> {
    let payload: Option<String> = tx
        .query_row(
            "SELECT payload FROM library_items WHERE profile_id = ?1 AND item_key = ?2",
            params![profile_id, key],
            |row| row.get(0),
        )
        .optional()?;
    Ok(payload.and_then(|payload| serde_json::from_str(&payload).ok()))
}

fn write_items(
    tx: &Transaction<'_>,
    profile_id: i32,
    items: &HashMap<String, LibraryItem>,
) -> Result<(), StorageError> {
    tx.execute(
        "DELETE FROM library_items WHERE profile_id = ?1",
        params![profile_id],
    )?;
    for item in items.values() {
        let payload = serde_json::to_string(item).map_err(|e| StorageError::Serde(e.to_string()))?;
        tx.execute(
            "INSERT OR REPLACE INTO library_items
             (profile_id, item_key, kind, item_id, name, saved_at, payload)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                profile_id,
                item.key(),
                item.kind,
                item.id,
                item.name,
                item.saved_at_epoch_ms,
                payload
            ],
        )?;
    }
    Ok(())
}

fn set_cursor(tx: &Transaction<'_>, profile_id: i32, cursor: i64) -> Result<(), StorageError> {
    tx.execute(
        "INSERT INTO library_sync (profile_id, delta_cursor, delta_initialized)
         VALUES (?1, ?2, 1)
         ON CONFLICT (profile_id) DO UPDATE SET delta_cursor = ?2, delta_initialized = 1",
        params![profile_id, cursor.max(0)],
    )?;
    Ok(())
}

impl Database {
    /// `(deltaCursorEventId, deltaInitialized)`.
    pub fn library_sync_state(&self, profile_id: i32) -> Result<(i64, bool), StorageError> {
        Ok(self
            .lock()?
            .query_row(
                "SELECT delta_cursor, delta_initialized FROM library_sync WHERE profile_id = ?1",
                params![profile_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?
            .unwrap_or((0, false)))
    }

    /// `needsSnapshot`: never pulled, or pulled before the statuses (`snapshotVersion`).
    pub fn library_needs_snapshot(&self, profile_id: i32) -> Result<bool, StorageError> {
        let row: Option<(bool, i64)> = self
            .lock()?
            .query_row(
                "SELECT delta_initialized, snapshot_version FROM library_sync WHERE profile_id = ?1",
                params![profile_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        Ok(row.is_none_or(|(initialized, version)| !initialized || version < LIBRARY_SNAPSHOT_VERSION))
    }

    /// `LibraryLocalState.setStatuses`: each change applies to a saved item when it differs and
    /// is newer; the item is pushed again. Returns how many changed.
    pub fn set_library_statuses(
        &self,
        profile_id: i32,
        changes: &[LibraryStatusChange],
    ) -> Result<usize, StorageError> {
        if changes.is_empty() {
            return Ok(0);
        }
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;
        let mut affected = 0;
        for change in changes {
            let key = key(&change.content_type, &change.content_id);
            let Some(mut item) = load_item(&tx, profile_id, &key)? else {
                continue;
            };
            if item.status == Some(change.status) || change.status_updated_at <= item.status_updated_at {
                continue;
            }
            item.status = Some(change.status);
            item.status_updated_at = change.status_updated_at;
            let payload = serde_json::to_string(&item).map_err(|e| StorageError::Serde(e.to_string()))?;
            tx.execute(
                "UPDATE library_items SET payload = ?3 WHERE profile_id = ?1 AND item_key = ?2",
                params![profile_id, key, payload],
            )?;
            mark_pending(&tx, profile_id, &item.kind, &item.id, false)?;
            affected += 1;
        }
        tx.commit()?;
        Ok(affected)
    }

    /// The changes to push: upserted items still saved, deletions, and the latest mark.
    pub fn library_pending(&self, profile_id: i32) -> Result<LibraryPending, StorageError> {
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;
        let items = load_items(&tx, profile_id)?;
        let mut pending = LibraryPending::default();
        {
            let mut statement = tx.prepare(
                "SELECT item_key, content_id, content_type, deleted, seq FROM library_pending
                 WHERE profile_id = ?1 ORDER BY seq",
            )?;
            let rows = statement.query_map(params![profile_id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    LibrarySyncKey {
                        content_id: row.get(1)?,
                        content_type: row.get(2)?,
                    },
                    row.get::<_, bool>(3)?,
                    row.get::<_, i64>(4)?,
                ))
            })?;
            for row in rows {
                let (key, sync_key, deleted, seq) = row?;
                pending.seq = pending.seq.max(seq);
                if deleted {
                    pending.deletes.push(sync_key);
                } else if let Some(item) = items.get(&key) {
                    pending.upserts.push(item.clone());
                }
            }
        }
        tx.commit()?;
        Ok(pending)
    }

    /// `markPushCompleted`: clears the marks a push covered, keeping later changes.
    pub fn clear_library_pending(&self, profile_id: i32, up_to_seq: i64) -> Result<(), StorageError> {
        self.lock()?.execute(
            "DELETE FROM library_pending WHERE profile_id = ?1 AND seq <= ?2",
            params![profile_id, up_to_seq],
        )?;
        Ok(())
    }

    /// `applyServerItems` / `reconcileLibrarySnapshot`: the server list replaces the local one,
    /// except that pending deletions stay deleted and pending upserts keep the local item. An
    /// item without a server status keeps the local one, and a newer server status reaches a
    /// pending item. A list whose items all carry a status needs no further full pull.
    /// Returns whether the saved items changed.
    pub fn apply_library_snapshot(
        &self,
        profile_id: i32,
        server_items: &[LibraryItem],
        cursor: i64,
    ) -> Result<bool, StorageError> {
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;
        let local = load_items(&tx, profile_id)?;
        let (upserts, deletes) = pending_keys(&tx, profile_id)?;
        let mut items: HashMap<String, LibraryItem> = server_items
            .iter()
            .map(|item| {
                let key = item.key();
                let item = item.clone().with_preserved_local_status(local.get(&key));
                (key, item)
            })
            .collect();
        for key in &deletes {
            items.remove(key);
        }
        for key in &upserts {
            if let Some(item) = local.get(key) {
                let item = item.clone().with_newer_status_from(items.get(key));
                items.insert(key.clone(), item);
            }
        }
        // Media-server titles are never pushed, so the account cannot list them: a full pull,
        // which runs again while the server sends no statuses, must not remove them.
        for (key, item) in &local {
            if is_server_item_id(Some(&item.id)) && !deletes.contains(key) {
                items.entry(key.clone()).or_insert_with(|| item.clone());
            }
        }
        let changed = items != local;
        if changed {
            write_items(&tx, profile_id, &items)?;
        }
        set_cursor(&tx, profile_id, cursor)?;
        if server_items.iter().all(|item| item.status.is_some()) {
            tx.execute(
                "UPDATE library_sync SET snapshot_version = ?2 WHERE profile_id = ?1",
                params![profile_id, LIBRARY_SNAPSHOT_VERSION],
            )?;
        }
        tx.commit()?;
        Ok(changed)
    }

    /// `applyDeltaEvents` / `reconcileLibraryDelta`: events in id order. A key with a pending
    /// deletion is skipped; a pending upsert only takes a newer status. Returns whether the items
    /// changed and the new cursor.
    pub fn apply_library_delta(
        &self,
        profile_id: i32,
        events: &[LibraryDeltaEvent],
    ) -> Result<(bool, i64), StorageError> {
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;
        let current: i64 = tx
            .query_row(
                "SELECT delta_cursor FROM library_sync WHERE profile_id = ?1",
                params![profile_id],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or(0);
        let local = load_items(&tx, profile_id)?;
        let (upserts, deletes) = pending_keys(&tx, profile_id)?;
        let mut items = local.clone();
        let mut ordered: Vec<&LibraryDeltaEvent> = events.iter().collect();
        ordered.sort_by_key(|event| event.event_id);
        for event in &ordered {
            let key = event.item.key();
            let operation = event.operation.trim().to_lowercase();
            if deletes.contains(&key) {
                continue;
            }
            if upserts.contains(&key) {
                if operation == "upsert"
                    && let Some(item) = items.remove(&key)
                {
                    items.insert(key, item.with_newer_status_from(Some(&event.item)));
                }
                continue;
            }
            match operation.as_str() {
                "upsert" => {
                    let item = event.item.clone().with_preserved_local_status(items.get(&key));
                    items.insert(key, item);
                }
                "delete" => {
                    items.remove(&key);
                }
                _ => {}
            }
        }
        let changed = items != local;
        if changed {
            write_items(&tx, profile_id, &items)?;
        }
        let cursor = ordered.iter().map(|event| event.event_id).fold(current, i64::max);
        set_cursor(&tx, profile_id, cursor)?;
        tx.commit()?;
        Ok((changed, cursor))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nuvio_core::library::TrackingListStatus;

    fn item(id: &str, name: &str) -> LibraryItem {
        LibraryItem {
            id: id.into(),
            kind: "movie".into(),
            name: name.into(),
            ..LibraryItem::default()
        }
    }

    #[test]
    fn local_changes_survive_snapshot_and_delta_until_pushed() {
        let db = Database::open_in_memory().unwrap();
        db.upsert_library_item(1, &item("a", "Local A")).unwrap();
        db.upsert_library_item(1, &item("b", "B")).unwrap();
        db.remove_library_item(1, "movie", "b").unwrap();
        let pending = db.library_pending(1).unwrap();
        assert_eq!(pending.upserts.len(), 1);
        assert_eq!(pending.deletes.len(), 1);

        let server = [item("a", "Server A"), item("b", "Server B"), item("c", "C")];
        assert!(db.apply_library_snapshot(1, &server, 7).unwrap());
        let names: Vec<String> = db.load_library(1).unwrap().into_iter().map(|i| i.name).collect();
        assert!(names.contains(&"Local A".to_owned()) && names.contains(&"C".to_owned()));
        assert!(!names.contains(&"Server B".to_owned()));
        assert_eq!(db.library_sync_state(1).unwrap(), (7, true));

        let events = [
            LibraryDeltaEvent {
                event_id: 9,
                operation: "delete".into(),
                item: item("a", ""),
            },
            LibraryDeltaEvent {
                event_id: 8,
                operation: "upsert".into(),
                item: item("d", "D"),
            },
            LibraryDeltaEvent {
                event_id: 10,
                operation: "delete".into(),
                item: item("c", ""),
            },
        ];
        let (changed, cursor) = db.apply_library_delta(1, &events).unwrap();
        assert!(changed);
        assert_eq!(cursor, 10);
        let ids: Vec<String> = db.load_library(1).unwrap().into_iter().map(|i| i.id).collect();
        assert!(ids.contains(&"a".to_owned()) && ids.contains(&"d".to_owned()));
        assert!(!ids.contains(&"c".to_owned()));

        // A change made while the push is in flight keeps its mark.
        db.upsert_library_item(1, &item("e", "E")).unwrap();
        db.clear_library_pending(1, pending.seq).unwrap();
        let left = db.library_pending(1).unwrap();
        assert_eq!(
            left.upserts.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(),
            ["e"]
        );
        assert!(left.deletes.is_empty());
    }

    fn status(status: TrackingListStatus, updated: i64, id: &str) -> LibraryItem {
        LibraryItem {
            status: Some(status),
            status_updated_at: updated,
            ..item(id, id)
        }
    }

    /// `LibraryStatusSyncTest.kt` (upstream PR #3021).
    #[test]
    fn statuses_survive_snapshots_and_deltas() {
        use TrackingListStatus::{Completed, Dropped, OnHold, PlanToWatch, Watching};
        let db = Database::open_in_memory().unwrap();
        db.apply_library_snapshot(1, &[item("a", "a"), item("b", "b")], 1)
            .unwrap();
        // Without statuses from the server the next pull is a full one again.
        assert!(db.library_needs_snapshot(1).unwrap());
        assert_eq!(
            db.set_library_statuses(
                1,
                &[LibraryStatusChange {
                    content_id: "a".into(),
                    content_type: "movie".into(),
                    status: OnHold,
                    status_updated_at: 10,
                }]
            )
            .unwrap(),
            1
        );
        // The same status, or an older time, changes nothing.
        for (status, at) in [(OnHold, 20), (Dropped, 10), (Dropped, 5)] {
            let change = LibraryStatusChange {
                content_id: "a".into(),
                content_type: "movie".into(),
                status,
                status_updated_at: at,
            };
            assert_eq!(db.set_library_statuses(1, &[change]).unwrap(), 0);
        }
        let pending = db.library_pending(1).unwrap();
        assert_eq!(pending.upserts.len(), 1);
        assert_eq!(pending.upserts[0].status, Some(OnHold));

        // A newer server status reaches the pending item; an older one does not.
        db.apply_library_snapshot(1, &[status(Watching, 5, "a"), status(PlanToWatch, 1, "b")], 2)
            .unwrap();
        let find = |id: &str| {
            db.load_library(1)
                .unwrap()
                .into_iter()
                .find(|item| item.id == id)
                .unwrap()
        };
        assert_eq!(find("a").status, Some(OnHold));
        // Every server item carried a status.
        assert!(!db.library_needs_snapshot(1).unwrap());
        let newer = LibraryDeltaEvent {
            event_id: 3,
            operation: "upsert".into(),
            item: status(Completed, 30, "a"),
        };
        db.apply_library_delta(1, &[newer]).unwrap();
        assert_eq!(
            (find("a").status, find("a").status_updated_at),
            (Some(Completed), 30)
        );
        // A server item without a status keeps the local one.
        let plain = LibraryDeltaEvent {
            event_id: 4,
            operation: "upsert".into(),
            item: item("b", "renamed"),
        };
        db.apply_library_delta(1, &[plain]).unwrap();
        assert_eq!(
            (find("b").status, find("b").name),
            (Some(PlanToWatch), "renamed".into())
        );
    }

    #[test]
    fn a_full_pull_keeps_the_media_server_titles() {
        let db = Database::open_in_memory().unwrap();
        db.upsert_library_item(1, &item("srv1:connection:item", "Server title"))
            .unwrap();
        db.upsert_library_item(1, &item("gone", "Gone")).unwrap();
        db.clear_library_pending(1, i64::MAX).unwrap();
        db.apply_library_snapshot(1, &[item("kept", "Kept")], 3).unwrap();
        let mut ids: Vec<String> = db.load_library(1).unwrap().into_iter().map(|i| i.id).collect();
        ids.sort();
        assert_eq!(ids, ["kept", "srv1:connection:item"]);
    }

    #[test]
    fn a_local_save_keeps_the_status_it_had() {
        let db = Database::open_in_memory().unwrap();
        let mut saved = item("a", "a");
        saved.saved_at_epoch_ms = 100;
        db.upsert_library_item(1, &saved).unwrap();
        let first = db.load_library(1).unwrap().remove(0);
        assert_eq!(
            (first.status, first.status_updated_at),
            (Some(TrackingListStatus::PlanToWatch), 100)
        );
        db.upsert_library_item(1, &status(TrackingListStatus::Dropped, 200, "a"))
            .unwrap();
        db.upsert_library_item(1, &saved).unwrap();
        assert_eq!(
            db.load_library(1).unwrap()[0].status,
            Some(TrackingListStatus::Dropped)
        );
    }

    #[test]
    fn profiles_and_sessions_keep_separate_sync_state() {
        let db = Database::open_in_memory().unwrap();
        db.upsert_library_item(2, &item("x", "X")).unwrap();
        db.apply_library_snapshot(2, &[], 3).unwrap();
        assert!(db.library_pending(1).unwrap().is_empty());
        db.delete_profile_data(2).unwrap();
        assert_eq!(db.library_sync_state(2).unwrap(), (0, false));
        assert!(db.library_pending(2).unwrap().is_empty());
    }
}
