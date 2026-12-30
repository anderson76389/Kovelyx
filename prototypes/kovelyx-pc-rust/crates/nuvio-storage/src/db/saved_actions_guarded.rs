//! Selected-profile Saved mutations; preferences and row checked atomically.
use super::{Database, PayloadTable, saved_lookup};
use crate::StorageError;
use nuvio_core::library::LibraryItem;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::Deserialize;

// Only the two source-selection settings, never credential or token rows.
// A SQL-side limit avoids reading arbitrarily large preferences into memory.
const SOURCE_LIMIT: usize = 64 * 1024;
const WATCHED_BYTE_LIMIT: usize = 16 * 1024 * 1024;
/// Exact source preference rows plus the bounded watched history snapshot.
pub type SavedActionSnapshot = ([Option<String>; 2], Option<String>);
#[derive(Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
enum Progress {
    NuvioSync,
    Trakt,
    Simkl,
    #[serde(rename = "MDBLIST")]
    MdbList,
}
#[derive(Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
enum Library {
    Local,
    Trakt,
    Simkl,
    #[serde(rename = "MDBLIST")]
    MdbList,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Sources {
    watch_progress_source: Progress,
    library_source_mode: Library,
}

fn source_snapshot(conn: &Connection, profile: i32) -> Result<[Option<String>; 2], StorageError> {
    let read = |key| -> Result<Option<String>, rusqlite::Error> {
        conn.query_row("SELECT CASE WHEN length(CAST(value AS BLOB)) <= ?2 THEN value ELSE '' END FROM settings WHERE key=?1", params![crate::profile_setting_key(key, profile), SOURCE_LIMIT as i64], |r| r.get(0)).optional()
    };
    Ok([read("trakt_settings")?, read("tracking_settings")?])
}
fn watched_snapshot(conn: &Connection, profile: i32) -> Result<Option<String>, StorageError> {
    let payload = conn.query_row("SELECT CASE WHEN length(CAST(payload AS BLOB)) <= ?2 THEN payload ELSE '' END FROM watched_items WHERE profile_id=?1", params![profile, WATCHED_BYTE_LIMIT as i64], |r| r.get(0)).optional()?;
    Ok(payload)
}
impl Database {
    /// Both keys must be well-formed if present; canonical wins as in offline_tracking.
    /// Missing both is the only implicit fresh local state. Unknown/missing selectors,
    /// duplicate known keys, wrong type, and oversized/corrupt settings fail closed.
    /// Return (local library, local watched progress), independently.
    pub fn saved_local_sources(&self, sources: &[Option<String>; 2]) -> (bool, bool) {
        let parse = |raw: &Option<String>| -> Option<Option<Sources>> {
            match raw {
                None => Some(None),
                Some(raw) if raw.len() <= SOURCE_LIMIT => serde_json::from_str(raw).ok().map(Some),
                _ => None,
            }
        };
        let (Some(primary), Some(legacy)) = (parse(&sources[0]), parse(&sources[1])) else {
            return (false, false);
        };
        match primary.or(legacy) {
            None => (true, true),
            Some(s) => (
                matches!(s.library_source_mode, Library::Local),
                matches!(s.watch_progress_source, Progress::NuvioSync),
            ),
        }
    }
    /// Coherent read-only menu snapshot, exact owner row and bounded watched data.
    pub fn saved_action_snapshot(
        &self,
        profile: i32,
        expected: &LibraryItem,
    ) -> Result<Option<SavedActionSnapshot>, StorageError> {
        let mut connection = self.lock()?;
        let tx = connection.transaction()?;
        if saved_lookup::read(&tx, profile, &expected.kind, &expected.id)?.as_ref()
            != Some(expected)
        {
            return Ok(None);
        }
        let snapshot = (
            source_snapshot(&tx, profile)?,
            watched_snapshot(&tx, profile)?,
        );
        tx.commit()?;
        Ok(Some(snapshot))
    }
    /// Delete only exact current title and unchanged source preferences, only in local mode.
    pub fn remove_saved_item_if_current(
        &self,
        profile: i32,
        expected: &LibraryItem,
        sources: &[Option<String>; 2],
    ) -> Result<bool, StorageError> {
        let mut connection = self.lock()?;
        let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !self.saved_local_sources(sources).0
            || source_snapshot(&tx, profile)? != *sources
            || saved_lookup::read(&tx, profile, &expected.kind, &expected.id)?.as_ref()
                != Some(expected)
        {
            return Ok(false);
        }
        let affected = tx.execute("DELETE FROM library_items WHERE profile_id=?1 AND item_key=?2 AND kind=?3 AND item_id=?4", params![profile, expected.key(), expected.kind, expected.id])?;
        if affected != 1 {
            return Ok(false);
        }
        crate::library_sync::mark_pending(&tx, profile, &expected.kind, &expected.id, true)?;
        tx.commit()?;
        Ok(true)
    }
    /// Update watched only. Source settings and exact Saved row are checked under
    /// the same transaction. Playback progress is not even read or changed.
    pub fn update_saved_watched_if_current<T>(
        &self,
        profile: i32,
        expected: &LibraryItem,
        sources: &[Option<String>; 2],
        update: impl FnOnce(Option<&str>) -> (Option<String>, T),
    ) -> Result<Option<T>, StorageError> {
        let _payload = self.lock_payload_updates();
        let mut connection = self.lock()?;
        let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !self.saved_local_sources(sources).1
            || source_snapshot(&tx, profile)? != *sources
            || saved_lookup::read(&tx, profile, &expected.kind, &expected.id)?.as_ref()
                != Some(expected)
        {
            return Ok(None);
        }
        let raw = watched_snapshot(&tx, profile)?;
        let (watched, result) = update(raw.as_deref());
        if let Some(value) = watched {
            tx.execute(&format!("INSERT INTO {} (profile_id,payload) VALUES (?1,?2) ON CONFLICT(profile_id) DO UPDATE SET payload=excluded.payload",PayloadTable::Watched.name()), params![profile,value])?;
        }
        tx.commit()?;
        Ok(Some(result))
    }
}
