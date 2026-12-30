//! Fixed-key interrupted-playback marker transaction; never touches other settings.
use crate::{StorageError, profile_setting_key};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde_json::Value;

const MAX_MARKER_BYTES: usize = 2048;

pub(super) fn update<T>(
    connection: &mut Connection,
    profile: i32,
    edit: impl FnOnce(&mut Value) -> Result<T, StorageError>,
) -> Result<T, StorageError> {
    if profile < 1 {
        return Err(StorageError::SessionClosed);
    }
    let key = profile_setting_key("gpui_resume_launch", profile);
    let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    // SQLite returns at most the allowed bytes to Rust. Never deserialize or copy an
    // oversized row into application memory, nor erase it while refusing the operation.
    let old: Option<(i64, Option<String>)> = tx
        .query_row(
            "SELECT length(CAST(value AS BLOB)),
                    CASE WHEN length(CAST(value AS BLOB)) <= ?2 THEN value END
             FROM settings WHERE key = ?1",
            params![key, MAX_MARKER_BYTES as i64],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let previous: Value = match old {
        None => Value::Null,
        Some((size, Some(value))) if size >= 0 && size <= MAX_MARKER_BYTES as i64 => {
            serde_json::from_str(&value).map_err(|e| StorageError::Serde(e.to_string()))?
        }
        Some(_) => {
            return Err(StorageError::Io(
                "Interrupted playback marker exceeds its bound.".into(),
            ));
        }
    };
    let mut next = previous.clone();
    let result = edit(&mut next)?;
    if next != previous {
        if next.is_null() {
            tx.execute("DELETE FROM settings WHERE key = ?1", [&key])?;
        } else {
            let encoded = serde_json::to_string(&next).map_err(|e| StorageError::Serde(e.to_string()))?;
            if encoded.len() > MAX_MARKER_BYTES {
                return Err(StorageError::Io(
                    "Interrupted playback marker exceeds its bound.".into(),
                ));
            }
            tx.execute(
                "INSERT INTO settings (key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![key, encoded],
            )?;
        }
    }
    tx.commit()?;
    Ok(result)
}
