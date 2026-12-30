//! SQLite database (`nuvio.db`): WAL journal, foreign keys on, migrations tracked with
//! `PRAGMA user_version`.

mod native_resume_launch;
mod saved_actions_guarded;
mod saved_lookup;

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use nuvio_core::addons::AddonManifest;
use nuvio_core::library::LibraryItem;
use rusqlite::{Connection, OptionalExtension, params};

use crate::StorageError;
use crate::secrets::{self, SecretCipher, SharedCipher};

/// What `replace_session(_, clear_account = true)` deletes.
const CLEAR_ACCOUNT_SQL: &str = "DELETE FROM addons;
     DELETE FROM library_items;
     DELETE FROM library_sync;
     DELETE FROM library_pending;
     DELETE FROM watch_progress;
     DELETE FROM watched_items;
     DELETE FROM search_history;
     DELETE FROM settings WHERE key <> 'client_instance_id';";

/// Runs `write` with `PRAGMA secure_delete` on, so the pages and cells it frees are overwritten
/// with zeros, then checkpoints the WAL into the database and truncates it (SEC-07). The pragma
/// is turned off again afterwards (its default), even when `write` fails.
fn scrubbed(
    connection: &mut Connection,
    write: impl FnOnce(&mut Connection) -> Result<(), StorageError>,
) -> Result<(), StorageError> {
    connection.pragma_update(None, "secure_delete", "ON")?;
    let result = write(connection);
    if result.is_ok() {
        // `(busy, log frames, checkpointed frames)`; busy only when another connection reads.
        let _: Result<(i64, i64, i64), _> =
            connection.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            });
    }
    connection.pragma_update(None, "secure_delete", "OFF")?;
    result
}

/// Unix: the database file is created `0600` (its `-wal` / `-shm` inherit the mode from it), and
/// an existing one, with its companions, is narrowed to `0600` (SEC-07). Elsewhere a no-op.
#[cfg(unix)]
fn restrict_database_files(path: &Path) -> Result<(), StorageError> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let io = |error: std::io::Error| StorageError::Io(format!("{}: {error}", path.display()));
    if !path.exists() {
        std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(path)
            .map_err(io)?;
    }
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let file = std::path::PathBuf::from(format!("{}{suffix}", path.display()));
        if file.exists() {
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).map_err(io)?;
        }
    }
    Ok(())
}

#[cfg(not(unix))]
fn restrict_database_files(_path: &Path) -> Result<(), StorageError> {
    Ok(())
}

/// Ordered migrations; index + 1 is the schema version they produce.
const MIGRATIONS: &[&str] = &[
    // v1
    "CREATE TABLE addons (
        profile_id INTEGER NOT NULL,
        manifest_url TEXT NOT NULL,
        user_set_name TEXT,
        enabled INTEGER NOT NULL DEFAULT 1,
        sort_order INTEGER NOT NULL,
        manifest_json TEXT,
        PRIMARY KEY (profile_id, manifest_url)
    );
    CREATE TABLE library_items (
        profile_id INTEGER NOT NULL,
        item_key TEXT NOT NULL,
        kind TEXT NOT NULL,
        item_id TEXT NOT NULL,
        name TEXT NOT NULL,
        saved_at INTEGER NOT NULL,
        payload TEXT NOT NULL,
        PRIMARY KEY (profile_id, item_key)
    );
    CREATE INDEX library_items_saved ON library_items (profile_id, saved_at DESC);
    CREATE TABLE search_history (
        profile_id INTEGER NOT NULL,
        query TEXT NOT NULL COLLATE NOCASE,
        searched_at INTEGER NOT NULL,
        PRIMARY KEY (profile_id, query)
    );
    CREATE TABLE settings (
        key TEXT PRIMARY KEY,
        value TEXT NOT NULL
    );",
    "CREATE TABLE account_session (
        singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
        metadata TEXT NOT NULL
    );",
    // v3: library sync state (`StoredLibraryPayload`: delta cursor and pending keys).
    "CREATE TABLE library_sync (
        profile_id INTEGER PRIMARY KEY,
        delta_cursor INTEGER NOT NULL DEFAULT 0,
        delta_initialized INTEGER NOT NULL DEFAULT 0
    );
    CREATE TABLE library_pending (
        profile_id INTEGER NOT NULL,
        item_key TEXT NOT NULL,
        content_id TEXT NOT NULL,
        content_type TEXT NOT NULL,
        deleted INTEGER NOT NULL,
        seq INTEGER NOT NULL,
        PRIMARY KEY (profile_id, item_key)
    );",
    // v4: watch progress (`DesktopStorage` `nuvio_watch_progress` / `watch_progress_<profile>`:
    // the `StoredWatchProgressPayload` JSON of each profile).
    "CREATE TABLE watch_progress (
        profile_id INTEGER PRIMARY KEY,
        payload TEXT NOT NULL
    );",
    // v5: watched history (`DesktopStorage` `nuvio_watched` / `watched_<profile>`: the `StoredWatchedPayload`
    // JSON of each profile).
    "CREATE TABLE watched_items (
        profile_id INTEGER PRIMARY KEY,
        payload TEXT NOT NULL
    );",
    // v6: `StoredLibraryPayload.snapshotVersion`: a library pulled before statuses is pulled in
    // full once more (upstream PR #3021).
    "ALTER TABLE library_sync ADD COLUMN snapshot_version INTEGER NOT NULL DEFAULT 0;",
];

/// The tables holding one JSON payload per profile.
#[derive(Clone, Copy)]
enum PayloadTable {
    WatchProgress,
    Watched,
}

impl PayloadTable {
    fn name(self) -> &'static str {
        match self {
            Self::WatchProgress => "watch_progress",
            Self::Watched => "watched_items",
        }
    }
}

/// Search history entries kept per profile (`SearchHistoryRepository.MAX_RECENT_SEARCHES`).
pub const SEARCH_HISTORY_LIMIT: usize = 10;

/// A stored addon row.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredAddon {
    pub manifest_url: String,
    pub user_set_name: Option<String>,
    pub enabled: bool,
    /// Last successfully fetched manifest, so Home can render before refreshing.
    pub manifest: Option<AddonManifest>,
}

pub struct Database {
    conn: Arc<Mutex<Connection>>,
    generation: Arc<AtomicU64>,
    scope: Option<u64>,
    /// Serializes payload updates per table without holding the SQLite connection lock while the
    /// caller computes the new payload.
    payload_locks: Arc<[Mutex<()>; 2]>,
    /// The sync client id this process uses, shared by every handle of the file
    /// (`SyncClientIdentity.cachedClientId`): it outlives the stored row, which an account wipe
    /// deletes, until the next launch.
    installation_id: Arc<Mutex<Option<String>>>,
    /// Seals the provider-token rows (SEC-07); shared by every handle of the file.
    secrets: SharedCipher,
    require_secret_cipher: bool,
}

impl std::fmt::Debug for Database {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Database").finish_non_exhaustive()
    }
}

/// The addons of a profile in their order.
fn read_addons(conn: &Connection, profile_id: i32) -> Result<Vec<StoredAddon>, StorageError> {
    let mut statement = conn.prepare(
        "SELECT manifest_url, user_set_name, enabled, manifest_json FROM addons
         WHERE profile_id = ?1 ORDER BY sort_order ASC",
    )?;
    let rows = statement.query_map(params![profile_id], |row| {
        let manifest_json: Option<String> = row.get(3)?;
        Ok(StoredAddon {
            manifest_url: row.get(0)?,
            user_set_name: row.get(1)?,
            enabled: row.get::<_, i64>(2)? != 0,
            manifest: manifest_json.and_then(|json| serde_json::from_str(&json).ok()),
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

fn write_addons(conn: &Connection, profile_id: i32, addons: &[StoredAddon]) -> Result<(), StorageError> {
    conn.execute("DELETE FROM addons WHERE profile_id = ?1", params![profile_id])?;
    let mut insert = conn.prepare(
        "INSERT OR REPLACE INTO addons
         (profile_id, manifest_url, user_set_name, enabled, sort_order, manifest_json)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
    )?;
    for (order, addon) in addons.iter().enumerate() {
        let manifest_json = addon
            .manifest
            .as_ref()
            .and_then(|manifest| serde_json::to_string(manifest).ok());
        insert.execute(params![
            profile_id,
            addon.manifest_url,
            addon.user_set_name,
            i64::from(addon.enabled),
            order as i64,
            manifest_json,
        ])?;
    }
    Ok(())
}

impl Database {
    pub fn open(path: &Path) -> Result<Self, StorageError> {
        Self::open_with_protection(path, secrets::default_protection())
    }

    pub fn open_with_protection(
        path: &Path,
        protection: secrets::SecretProtection,
    ) -> Result<Self, StorageError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| StorageError::Io(e.to_string()))?;
        }
        restrict_database_files(path)?;
        let conn = Connection::open(path)?;
        Self::init(conn, protection)
    }

    pub fn open_in_memory() -> Result<Self, StorageError> {
        Self::open_in_memory_with_protection(secrets::default_protection())
    }

    pub fn open_in_memory_with_protection(
        protection: secrets::SecretProtection,
    ) -> Result<Self, StorageError> {
        Self::init(Connection::open_in_memory()?, protection)
    }

    fn init(conn: Connection, protection: secrets::SecretProtection) -> Result<Self, StorageError> {
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        let db = Self {
            conn: Arc::new(Mutex::new(conn)),
            generation: Arc::default(),
            scope: None,
            payload_locks: Arc::new([Mutex::new(()), Mutex::new(())]),
            installation_id: Arc::default(),
            secrets: Arc::default(),
            require_secret_cipher: protection.required,
        };
        db.migrate()?;
        if let Some(cipher) = protection.cipher {
            db.set_secret_cipher(cipher)?;
        }
        Ok(db)
    }

    /// Seals the provider-token rows with `cipher` from now on, and seals the rows still in plain
    /// text (written before SEC-07, or while no cipher was available). Idempotent; returns how many
    /// rows it sealed.
    pub fn set_secret_cipher(&self, cipher: Arc<dyn SecretCipher>) -> Result<usize, StorageError> {
        *self
            .secrets
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(cipher);
        self.seal_plaintext_secrets()
    }

    /// Whether this initialized store can open and seal provider credentials.
    pub fn provider_credentials_available(&self) -> bool {
        self.cipher().is_some() && self.lock().is_ok()
    }

    fn cipher(&self) -> Option<Arc<dyn SecretCipher>> {
        self.secrets
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// The start-up migration of [`Database::set_secret_cipher`]: the plain-text secret rows are
    /// rewritten sealed with `secure_delete` on, then the WAL is checkpointed and truncated so no
    /// old page keeps the plain text.
    fn seal_plaintext_secrets(&self) -> Result<usize, StorageError> {
        let Some(cipher) = self.cipher() else {
            return Ok(0);
        };
        let mut conn = self.lock()?;
        let rows: Vec<(String, String)> = {
            let mut statement = conn.prepare("SELECT key, value FROM settings")?;
            statement
                .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))?
                .collect::<Result<_, _>>()?
        };
        let plain: Vec<(String, String)> = rows
            .into_iter()
            .filter(|(key, value)| secrets::is_secret_setting_key(key) && !secrets::is_sealed(value))
            .collect();
        if plain.is_empty() {
            return Ok(0);
        }
        let count = plain.len();
        scrubbed(&mut conn, |conn| {
            let tx = conn.transaction()?;
            for (key, value) in &plain {
                let sealed = secrets::seal_value(cipher.as_ref(), key, value)
                    .map_err(|error| StorageError::Io(error.to_string()))?;
                tx.execute(
                    "UPDATE settings SET value = ?2 WHERE key = ?1",
                    params![key, sealed],
                )?;
            }
            tx.commit()?;
            Ok(())
        })?;
        log::info!("sealed {count} stored provider credential(s)");
        Ok(count)
    }

    /// Another handle that can do what this one can.
    pub fn same_handle(&self) -> Self {
        Self {
            scope: self.scope,
            ..self.session_handle()
        }
    }

    pub fn session_handle(&self) -> Self {
        Self {
            conn: self.conn.clone(),
            generation: self.generation.clone(),
            scope: Some(
                self.scope
                    .unwrap_or_else(|| self.generation.load(Ordering::Acquire)),
            ),
            payload_locks: self.payload_locks.clone(),
            installation_id: self.installation_id.clone(),
            secrets: self.secrets.clone(),
            require_secret_cipher: self.require_secret_cipher,
        }
    }

    pub(crate) fn lock(&self) -> Result<MutexGuard<'_, Connection>, StorageError> {
        let conn = self.conn.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if self
            .scope
            .is_some_and(|scope| scope != self.generation.load(Ordering::Acquire))
        {
            return Err(StorageError::SessionClosed);
        }
        Ok(conn)
    }

    /// The installation id remembered for this process (see `installation_id`).
    pub fn remembered_installation_id(&self) -> Option<String> {
        self.installation_id
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub fn remember_installation_id(&self, id: &str) {
        *self
            .installation_id
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(id.to_owned());
    }

    pub fn schema_version(&self) -> Result<i64, StorageError> {
        Ok(self
            .lock()?
            .query_row("PRAGMA user_version", [], |row| row.get(0))?)
    }

    pub fn session_metadata(&self) -> Result<Option<String>, StorageError> {
        Ok(self
            .lock()?
            .query_row(
                "SELECT metadata FROM account_session WHERE singleton = 1",
                [],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn replace_session(&self, metadata: &str, clear_account: bool) -> Result<(), StorageError> {
        if self.scope.is_some() {
            return Err(StorageError::SessionClosed);
        }
        let _payload_guard = self.lock_payload_updates();
        let mut connection = self.lock()?;
        if clear_account {
            self.generation.fetch_add(1, Ordering::AcqRel);
        }
        if clear_account {
            // Sign-out, account deletion and a lost session: the deleted rows (tokens included)
            // are zeroed, not just unlinked, and the WAL is emptied (SEC-07).
            return scrubbed(&mut connection, |connection| {
                let transaction = connection.transaction()?;
                transaction.execute_batch(CLEAR_ACCOUNT_SQL)?;
                transaction.execute(
                    "INSERT OR REPLACE INTO account_session (singleton, metadata) VALUES (1, ?1)",
                    [metadata],
                )?;
                transaction.commit()?;
                Ok(())
            });
        }
        let transaction = connection.transaction()?;
        transaction.execute(
            "INSERT OR REPLACE INTO account_session (singleton, metadata) VALUES (1, ?1)",
            [metadata],
        )?;
        transaction.commit()?;
        Ok(())
    }

    fn migrate(&self) -> Result<(), StorageError> {
        let mut conn = self.lock()?;
        let current: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        for (index, sql) in MIGRATIONS.iter().enumerate() {
            let version = index as i64 + 1;
            if version <= current {
                continue;
            }
            let tx = conn.transaction()?;
            tx.execute_batch(sql)?;
            tx.pragma_update(None, "user_version", version)?;
            tx.commit()?;
            log::info!("database migrated to schema v{version}");
        }
        Ok(())
    }

    // ---- addons ----

    pub fn load_addons(&self, profile_id: i32) -> Result<Vec<StoredAddon>, StorageError> {
        let conn = self.lock()?;
        read_addons(&conn, profile_id)
    }

    /// Replaces the profile's addon list, preserving the given order.
    pub fn save_addons(&self, profile_id: i32, addons: &[StoredAddon]) -> Result<(), StorageError> {
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;
        write_addons(&tx, profile_id, addons)?;
        tx.commit()?;
        Ok(())
    }

    /// Changes the profile's addon list in one step, so that no other change is lost in between.
    /// Nothing is written when `update` leaves the list as it was.
    pub fn update_addons<T>(
        &self,
        profile_id: i32,
        update: impl FnOnce(&mut Vec<StoredAddon>) -> T,
    ) -> Result<T, StorageError> {
        let mut conn = self.lock()?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let before = read_addons(&tx, profile_id)?;
        let mut addons = before.clone();
        let done = update(&mut addons);
        if addons != before {
            write_addons(&tx, profile_id, &addons)?;
            tx.commit()?;
        }
        Ok(done)
    }

    /// Atomically revalidates the confirmed addon and deletes only that profile's row.
    /// A concurrent manifest/permission change is not approval for the replacement.
    pub fn remove_addon_if_unchanged(
        &self,
        profile_id: i32,
        expected: &StoredAddon,
    ) -> Result<bool, StorageError> {
        let mut conn = self.lock()?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let current = tx
            .query_row(
                "SELECT user_set_name, enabled, manifest_json FROM addons
             WHERE profile_id = ?1 AND manifest_url = ?2",
                params![profile_id, expected.manifest_url],
                |r| {
                    Ok((
                        r.get::<_, Option<String>>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, Option<String>>(2)?,
                    ))
                },
            )
            .optional()?;
        let Some((name, enabled, manifest)) = current else {
            return Ok(false);
        };
        let manifest = manifest
            .as_deref()
            .map(serde_json::from_str::<AddonManifest>)
            .transpose();
        if name != expected.user_set_name
            || (enabled != 0) != expected.enabled
            || !manifest.is_ok_and(|manifest| manifest == expected.manifest)
        {
            return Ok(false);
        }
        let removed = tx.execute(
            "DELETE FROM addons WHERE profile_id = ?1 AND manifest_url = ?2",
            params![profile_id, expected.manifest_url],
        )?;
        tx.commit()?;
        Ok(removed == 1)
    }

    // ---- library ----

    /// Snapshot only profile-local lookup keys; the renderer never parses library documents.
    pub fn load_library_membership(
        &self,
        profile_id: i32,
    ) -> Result<std::collections::HashSet<String>, StorageError> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare("SELECT item_key FROM library_items WHERE profile_id = ?1")?;
        let rows = stmt.query_map([profile_id], |row| row.get::<_, String>(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn load_library(&self, profile_id: i32) -> Result<Vec<LibraryItem>, StorageError> {
        let conn = self.lock()?;
        let mut statement =
            conn.prepare("SELECT payload FROM library_items WHERE profile_id = ?1 ORDER BY saved_at DESC")?;
        let rows = statement.query_map(params![profile_id], |row| row.get::<_, String>(0))?;
        let mut items = Vec::new();
        for payload in rows {
            match serde_json::from_str::<LibraryItem>(&payload?) {
                Ok(item) => items.push(item),
                Err(error) => log::warn!("skipping unreadable library row: {error}"),
            }
        }
        Ok(items)
    }

    /// Reads only the exact profile-local Saved document, without mutating sync or membership caches.
    pub fn load_library_item(
        &self,
        profile_id: i32,
        kind: &str,
        id: &str,
    ) -> Result<Option<LibraryItem>, StorageError> {
        let connection = self.lock()?;
        saved_lookup::read(&connection, profile_id, kind, id)
    }

    /// Saves an item and marks it for the next library push (`LibraryLocalState.upsert`): a write
    /// without a status keeps the saved item's, a new one is dated (`withLocalStatus`).
    pub fn upsert_library_item(&self, profile_id: i32, item: &LibraryItem) -> Result<(), StorageError> {
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;
        let existing = crate::library_sync::load_item(&tx, profile_id, &item.key())?;
        let item = item.clone().with_local_status(existing.as_ref());
        let payload = serde_json::to_string(&item).map_err(|e| StorageError::Serde(e.to_string()))?;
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
        crate::library_sync::mark_pending(&tx, profile_id, &item.kind, &item.id, false)?;
        tx.commit()?;
        Ok(())
    }

    /// Removes an item and marks the deletion for the next library push.
    pub fn remove_library_item(&self, profile_id: i32, kind: &str, id: &str) -> Result<bool, StorageError> {
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;
        let removed = tx.execute(
            "DELETE FROM library_items WHERE profile_id = ?1 AND item_key = ?2",
            params![profile_id, format!("{kind}:{id}")],
        )?;
        if removed > 0 {
            crate::library_sync::mark_pending(&tx, profile_id, kind, id, true)?;
        }
        tx.commit()?;
        Ok(removed > 0)
    }

    pub fn is_in_library(&self, profile_id: i32, kind: &str, id: &str) -> Result<bool, StorageError> {
        Ok(self
            .lock()?
            .query_row(
                "SELECT 1 FROM library_items WHERE profile_id = ?1 AND item_key = ?2",
                params![profile_id, format!("{kind}:{id}")],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
    }

    // ---- search history ----

    /// Records a query (exact-match dedupe, newest first) and trims to [`SEARCH_HISTORY_LIMIT`].
    pub fn add_search_query(
        &self,
        profile_id: i32,
        query: &str,
        at_epoch_ms: i64,
    ) -> Result<(), StorageError> {
        let query = query.trim();
        if query.is_empty() {
            return Ok(());
        }
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;
        tx.execute(
            "DELETE FROM search_history WHERE profile_id = ?1 AND query = ?2",
            params![profile_id, query],
        )?;
        tx.execute(
            "INSERT INTO search_history (profile_id, query, searched_at) VALUES (?1, ?2, ?3)",
            params![profile_id, query, at_epoch_ms],
        )?;
        tx.execute(
            "DELETE FROM search_history WHERE profile_id = ?1 AND query NOT IN (
                SELECT query FROM search_history WHERE profile_id = ?1
                ORDER BY searched_at DESC LIMIT ?2)",
            params![profile_id, SEARCH_HISTORY_LIMIT as i64],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn search_history(&self, profile_id: i32) -> Result<Vec<String>, StorageError> {
        let conn = self.lock()?;
        let mut statement =
            conn.prepare("SELECT query FROM search_history WHERE profile_id = ?1 ORDER BY searched_at DESC")?;
        let rows = statement.query_map(params![profile_id], |row| row.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn remove_search_query(&self, profile_id: i32, query: &str) -> Result<(), StorageError> {
        self.lock()?.execute(
            "DELETE FROM search_history WHERE profile_id = ?1 AND query = ?2",
            params![profile_id, query.trim()],
        )?;
        Ok(())
    }

    pub fn clear_search_history(&self, profile_id: i32) -> Result<(), StorageError> {
        self.lock()?.execute(
            "DELETE FROM search_history WHERE profile_id = ?1",
            params![profile_id],
        )?;
        Ok(())
    }

    /// Rows written, changed or deleted through this database since it was opened. A caller that
    /// watches for changes reads its data again only when this moved.
    pub fn change_count(&self) -> Result<u64, StorageError> {
        Ok(self.lock()?.total_changes())
    }

    // ---- key/value settings ----

    /// A secret row ([`secrets::is_secret_setting_key`]) is opened transparently. One that
    /// cannot be opened (another data key, no key this session, damage) reads as missing, which
    /// signs that provider out instead of failing; the value is never logged.
    pub fn get_setting(&self, key: &str) -> Result<Option<String>, StorageError> {
        let stored: Option<String> = self
            .lock()?
            .query_row("SELECT value FROM settings WHERE key = ?1", params![key], |row| {
                row.get(0)
            })
            .optional()?;
        let Some(stored) = stored else {
            return Ok(None);
        };
        if !secrets::is_secret_setting_key(key) {
            secrets::observed(key, &stored);
            return Ok(Some(stored));
        }
        let cipher = self.cipher();
        if self.require_secret_cipher && cipher.is_none() {
            return Ok(None);
        }
        if !secrets::is_sealed(&stored) {
            return Ok(Some(stored));
        }
        let opened = match cipher {
            Some(cipher) => {
                secrets::open_value(cipher.as_ref(), key, &stored).map_err(|error| error.to_string())
            }
            None => Err("no data key is available".to_string()),
        };
        match opened {
            Ok(value) => {
                secrets::observed(key, &value);
                Ok(Some(value))
            }
            Err(reason) => {
                log::warn!("stored credential {key} cannot be read ({reason}); treating it as signed out");
                Ok(None)
            }
        }
    }

    /// With desktop protection enabled, a secret write requires a usable key. A failed
    /// secret store must never overwrite a sealed or legacy credential with plaintext.
    pub fn set_setting(&self, key: &str, value: &str) -> Result<(), StorageError> {
        secrets::observed(key, value);
        let stored = match (secrets::is_secret_setting_key(key), self.cipher()) {
            (true, Some(cipher)) => secrets::seal_value(cipher.as_ref(), key, value)
                .map_err(|error| StorageError::Io(error.to_string()))?,
            (true, None) if self.require_secret_cipher => return Err(StorageError::SecretsUnavailable),
            _ => value.to_owned(),
        };
        self.lock()?.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)",
            params![key, stored],
        )?;
        Ok(())
    }

    /// Atomically change the existing protected Usenet source document for one profile.
    /// A sealed row that cannot be read is not an empty document and cannot be replaced.
    pub fn edit_usenet_sources(
        &self,
        profile: i32,
        edit: impl FnOnce(Option<&str>) -> Result<String, StorageError>,
    ) -> Result<(), StorageError> {
        if profile < 1 {
            return Err(StorageError::SessionClosed);
        }
        let key = format!("nuvio_usenet_sources.profile_{profile}");
        let cipher = self.cipher();
        if self.require_secret_cipher && cipher.is_none() {
            return Err(StorageError::SecretsUnavailable);
        }
        let mut connection = self.lock()?;
        let tx = connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let stored: Option<String> = tx
            .query_row("SELECT value FROM settings WHERE key = ?1", [&key], |r| r.get(0))
            .optional()?;
        let raw = stored
            .map(|raw| {
                if !secrets::is_sealed(&raw) {
                    return Ok(raw);
                }
                let cipher = cipher.as_ref().ok_or(StorageError::SecretsUnavailable)?;
                secrets::open_value(cipher.as_ref(), &key, &raw).map_err(|_| StorageError::SecretsUnavailable)
            })
            .transpose()?;
        let raw = edit(raw.as_deref())?;
        let stored = if let Some(cipher) = cipher {
            secrets::seal_value(cipher.as_ref(), &key, &raw).map_err(|_| StorageError::SecretsUnavailable)?
        } else {
            raw
        };
        tx.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)",
            params![key, stored],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Apply a caller-validated batch of non-secret profile preferences atomically.
    /// Revoked database handles are rejected under the same lock as the write.
    pub fn merge_profile_preferences(
        &self,
        profile: i32,
        preferences: &[(&str, String)],
    ) -> Result<usize, StorageError> {
        if profile < 1
            || preferences.iter().any(|(key, _)| {
                key.is_empty()
                    || !key
                        .bytes()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
                    || secrets::is_secret_setting_key(&crate::profile_setting_key(key, profile))
            })
        {
            return Err(StorageError::Io("Invalid non-secret profile preference".into()));
        }
        let mut connection = self.lock()?;
        let tx = connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let mut changed = 0;
        for (key, value) in preferences {
            let key = crate::profile_setting_key(key, profile);
            changed += tx.execute(
                "INSERT INTO settings (key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value WHERE value <> excluded.value",
                params![key, value],
            )?;
        }
        tx.commit()?;
        Ok(changed)
    }

    /// Update the legacy profile download payload in one session-checked transaction.
    pub fn update_downloads<T>(
        &self,
        profile_id: i32,
        update: impl FnOnce(&mut nuvio_core::downloads::StoredDownloadsPayload) -> Result<T, StorageError>,
    ) -> Result<T, StorageError> {
        self.update_profile_setting_json("downloads", profile_id, update)
    }

    /// Edit the raw JSON array so fields unknown to this client survive a local collection edit.
    pub fn update_collections<T>(
        &self,
        profile_id: i32,
        update: impl FnOnce(&mut Vec<serde_json::Value>) -> Result<T, StorageError>,
    ) -> Result<T, StorageError> {
        self.update_profile_setting_json("collections_json", profile_id, update)
    }

    /// Update the selected profile's non-secret poster presentation settings, preserving
    /// unknown JSON fields and an atomic read/modify/write with other editors.
    pub fn update_poster_style<T>(
        &self,
        profile_id: i32,
        update: impl FnOnce(&mut serde_json::Map<String, serde_json::Value>) -> Result<T, StorageError>,
    ) -> Result<T, StorageError> {
        self.update_profile_setting_json("poster_card_style", profile_id, update)
    }

    /// Update the native/fallback Detail Page's exact shared prefix in one profile transaction.
    pub fn update_meta_screen_payload<T>(
        &self,
        profile_id: i32,
        update: impl FnOnce(&mut serde_json::Map<String, serde_json::Value>) -> Result<T, StorageError>,
    ) -> Result<T, StorageError> {
        self.update_profile_setting_json(nuvio_core::meta_screen::STORAGE_KEY, profile_id, update)
    }

    /// Atomically edit a profile’s Home payload, keeping unrelated/unknown fields.
    /// Supports the legacy array as well as today's object; never makes cloud writes.
    pub fn update_native_home_catalog_payload<T>(
        &self,
        profile_id: i32,
        update: impl FnOnce(&mut serde_json::Value) -> Result<T, StorageError>,
    ) -> Result<T, StorageError> {
        if profile_id < 1 {
            return Err(StorageError::SessionClosed);
        }
        self.update_profile_setting_json("home_catalog_settings", profile_id, update)
    }

    /// One-shot native interrupted internal-player marker. Uses the existing fixed
    /// per-profile settings row and revocable transaction; no URLs or credentials.
    pub fn update_native_resume_launch_payload<T>(
        &self,
        profile_id: i32,
        update: impl FnOnce(&mut serde_json::Value) -> Result<T, StorageError>,
    ) -> Result<T, StorageError> {
        if profile_id < 1 {
            return Err(StorageError::SessionClosed);
        }
        let mut connection = self.lock()?;
        native_resume_launch::update(&mut connection, profile_id, update)
    }

    /// Atomic, revocable storage for the opt-in native playback activity outbox.
    pub fn update_native_playback_activity<T, P>(
        &self,
        profile_id: i32,
        update: impl FnOnce(&mut P) -> Result<T, StorageError>,
    ) -> Result<T, StorageError>
    where
        P: serde::de::DeserializeOwned + serde::Serialize + Default,
    {
        self.update_profile_setting_json("gpui_playback_activity", profile_id, update)
    }

    /// Atomically merge a local embedded player choice with the original profile/title record.
    /// No account calls, and no new provider credentials or URL fields are produced here.
    pub fn update_player_track_choice<T>(
        &self,
        profile_id: i32,
        title: &str,
        edit: impl FnOnce(&mut serde_json::Map<String, serde_json::Value>) -> Result<T, StorageError>,
    ) -> Result<T, StorageError> {
        if profile_id < 1 || !crate::valid_player_track_title_id(title) {
            return Err(StorageError::SessionClosed);
        }
        self.update_profile_setting_json(&format!("player_track_preference|{title}"), profile_id, edit)
    }

    fn update_profile_setting_json<T, P>(
        &self,
        setting: &str,
        profile_id: i32,
        update: impl FnOnce(&mut P) -> Result<T, StorageError>,
    ) -> Result<T, StorageError>
    where
        P: serde::de::DeserializeOwned + serde::Serialize + Default,
    {
        let key = crate::profile_setting_key(setting, profile_id);
        let mut connection = self.lock()?;
        let transaction = connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let stored: Option<String> = transaction
            .query_row("SELECT value FROM settings WHERE key = ?1", [&key], |row| {
                row.get(0)
            })
            .optional()?;
        let mut payload: P = match stored.as_deref().map(str::trim) {
            Some(raw) if !raw.is_empty() => {
                serde_json::from_str(raw).map_err(|e| StorageError::Serde(e.to_string()))?
            }
            _ => P::default(),
        };
        let result = update(&mut payload)?;
        let raw = serde_json::to_string(&payload).map_err(|e| StorageError::Serde(e.to_string()))?;
        transaction.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)",
            params![key, raw],
        )?;
        transaction.commit()?;
        Ok(result)
    }

    /// Apply the canonical remove-repository semantics (drop only the
    /// matching repository and providers) without the fallback's auto-sync.
    /// Cached code/settings are not part of this operation, as in the
    /// shipping repository removal. Unknown fields of other rows survive.
    pub fn remove_stored_plugin_repository(
        &self,
        profile_id: i32,
        expected: &nuvio_core::plugins::StoredPluginRemoval,
    ) -> Result<bool, StorageError> {
        use nuvio_core::plugins::{
            MAX_NATIVE_PLUGIN_INVENTORY_BYTES, StoredPluginRemoval, StoredPluginsState,
            stored_plugin_state_key,
        };
        use serde_json::Value;

        if profile_id <= 0 {
            return Err(StorageError::SessionClosed);
        }
        let key = stored_plugin_state_key(profile_id);
        let mut connection = self.lock()?;
        let tx = connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let raw: Option<String> = tx
            .query_row("SELECT value FROM settings WHERE key = ?1", [&key], |row| {
                row.get(0)
            })
            .optional()?;
        let Some(raw) = raw else { return Ok(false) };
        if raw.len() > MAX_NATIVE_PLUGIN_INVENTORY_BYTES {
            return Err(StorageError::Serde("Plugin inventory is too large.".into()));
        }
        let mut payload: Value = serde_json::from_str(&raw)
            .map_err(|_| StorageError::Serde("Invalid plugin inventory.".into()))?;
        let parsed: StoredPluginsState = serde_json::from_str(&raw)
            .map_err(|_| StorageError::Serde("Invalid plugin inventory.".into()))?;
        let url = expected.repository.manifest_url.as_str();
        if StoredPluginRemoval::from_state(&parsed, url).as_ref() != Some(expected) {
            return Ok(false);
        }
        let repos = payload
            .get_mut("repositories")
            .and_then(Value::as_array_mut)
            .ok_or_else(|| StorageError::Serde("Invalid plugin repository list.".into()))?;
        repos.retain(|row| row.get("manifestUrl").and_then(Value::as_str) != Some(url));
        if let Some(scrapers) = payload.get_mut("scrapers") {
            scrapers
                .as_array_mut()
                .ok_or_else(|| StorageError::Serde("Invalid plugin provider list.".into()))?
                .retain(|row| row.get("repositoryUrl").and_then(Value::as_str) != Some(url));
        }
        let raw = serde_json::to_string(&payload)
            .map_err(|_| StorageError::Serde("Invalid plugin inventory.".into()))?;
        tx.execute("UPDATE settings SET value = ?1 WHERE key = ?2", params![raw, key])?;
        tx.commit()?;
        Ok(true)
    }

    /// Revoke a stored fallback plugin preference without opening executable content or writing any
    /// code/cache keys. Preserve fields not understood by this build, including legacy metadata.
    pub fn revoke_stored_plugin_consent(
        &self,
        profile_id: i32,
        provider: Option<(&str, &str)>,
    ) -> Result<bool, StorageError> {
        use nuvio_core::plugins::{MAX_NATIVE_PLUGIN_INVENTORY_BYTES, stored_plugin_state_key};
        use serde_json::Value;

        if profile_id <= 0 {
            return Err(StorageError::SessionClosed);
        }
        let key = stored_plugin_state_key(profile_id);
        let mut connection = self.lock()?;
        let transaction = connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let raw: Option<String> = transaction
            .query_row("SELECT value FROM settings WHERE key = ?1", [&key], |row| {
                row.get(0)
            })
            .optional()?;
        let Some(raw) = raw else {
            return Ok(false);
        };
        if raw.len() > MAX_NATIVE_PLUGIN_INVENTORY_BYTES {
            return Err(StorageError::Serde("Plugin inventory is too large.".into()));
        }
        let mut state: Value = serde_json::from_str(&raw)
            .map_err(|_| StorageError::Serde("Invalid plugin inventory.".into()))?;
        let target = if let Some((id, repo)) = provider {
            let entries = state
                .get_mut("scrapers")
                .and_then(Value::as_array_mut)
                .ok_or_else(|| StorageError::Serde("Invalid plugin provider list.".into()))?;
            let mut matching = entries.iter_mut().filter(|row| {
                row.get("id").and_then(Value::as_str) == Some(id)
                    && row.get("repositoryUrl").and_then(Value::as_str) == Some(repo)
            });
            let Some(row) = matching.next() else {
                return Ok(false);
            };
            if matching.next().is_some() {
                return Ok(false);
            }
            row.as_object_mut()
        } else {
            state.as_object_mut()
        }
        .ok_or_else(|| StorageError::Serde("Invalid plugin record.".into()))?;
        let field = if provider.is_some() {
            "enabled"
        } else {
            "pluginsEnabled"
        };
        if target.get(field).and_then(Value::as_bool) == Some(false) {
            return Ok(false);
        }
        target.insert(field.into(), Value::Bool(false));
        let raw = serde_json::to_string(&state)
            .map_err(|_| StorageError::Serde("Invalid plugin inventory.".into()))?;
        transaction.execute("UPDATE settings SET value = ?1 WHERE key = ?2", params![raw, key])?;
        transaction.commit()?;
        Ok(true)
    }

    /// Removing a secret row (a provider sign-out) zeroes it and empties the WAL (SEC-07).
    pub fn remove_setting(&self, key: &str) -> Result<(), StorageError> {
        let mut conn = self.lock()?;
        if secrets::is_secret_setting_key(key) {
            return scrubbed(&mut conn, |conn| {
                conn.execute("DELETE FROM settings WHERE key = ?1", params![key])?;
                Ok(())
            });
        }
        conn.execute("DELETE FROM settings WHERE key = ?1", params![key])?;
        Ok(())
    }

    /// Removes every key that starts with `prefix` (`DesktopStorage.Store.clear` of a store whose
    /// keys share the prefix). When one of them is a secret row (the Usenet sources), the delete
    /// zeroes the freed cells and empties the WAL, as a provider sign-out does (SEC-07, RUS-05).
    pub fn remove_settings_with_prefix(&self, prefix: &str) -> Result<(), StorageError> {
        let escaped: String = prefix
            .chars()
            .flat_map(|c| match c {
                '%' | '_' | '\\' => vec!['\\', c],
                other => vec![other],
            })
            .collect();
        let pattern = format!("{escaped}%");
        let mut conn = self.lock()?;
        let keys: Vec<String> = {
            let mut statement = conn.prepare("SELECT key FROM settings WHERE key LIKE ?1 ESCAPE '\\'")?;
            statement
                .query_map(params![pattern], |row| row.get::<_, String>(0))?
                .collect::<Result<_, _>>()?
        };
        let delete = |conn: &mut Connection| -> Result<(), StorageError> {
            conn.execute(
                "DELETE FROM settings WHERE key LIKE ?1 ESCAPE '\\'",
                params![pattern],
            )?;
            Ok(())
        };
        if keys.iter().any(|key| secrets::is_secret_setting_key(key)) {
            return scrubbed(&mut conn, delete);
        }
        delete(&mut conn)
    }

    /// Removes everything stored for one profile: addons, library, search history and its
    /// scoped settings (`profile_setting_key`). Profile 1 keeps unscoped keys, so it is refused.
    pub fn delete_profile_data(&self, profile_id: i32) -> Result<(), StorageError> {
        if profile_id <= 1 {
            return Ok(());
        }
        let _payload_guard = self.lock_payload_updates();
        let mut conn = self.lock()?;
        scrubbed(&mut conn, |conn| delete_profile_rows(conn, profile_id))
    }
}

/// `delete_profile_data`'s deletes, in one transaction.
fn delete_profile_rows(conn: &mut Connection, profile_id: i32) -> Result<(), StorageError> {
    let tx = conn.transaction()?;
    for table in [
        "addons",
        "library_items",
        "library_sync",
        "library_pending",
        "watch_progress",
        "watched_items",
        "search_history",
    ] {
        tx.execute(
            &format!("DELETE FROM {table} WHERE profile_id = ?1"),
            params![profile_id],
        )?;
    }
    tx.execute(
        "DELETE FROM settings WHERE key LIKE ?1 ESCAPE '\\'",
        params![format!("%\\_{profile_id}")],
    )?;
    tx.commit()?;
    Ok(())
}

impl Database {
    /// `WatchProgressStorage.loadPayload`.
    pub fn watch_progress_payload(&self, profile_id: i32) -> Result<Option<String>, StorageError> {
        self.profile_payload(PayloadTable::WatchProgress, profile_id)
    }

    /// Reads, changes and writes a profile's progress payload in one transaction, so a
    /// playback tick and a pull never overwrite each other. `update` returns the new payload
    /// (or `None` to leave it) and a value for the caller.
    pub fn update_watch_progress<T>(
        &self,
        profile_id: i32,
        update: impl FnMut(Option<&str>) -> (Option<String>, T),
    ) -> Result<T, StorageError> {
        self.update_profile_payload(PayloadTable::WatchProgress, profile_id, update)
    }

    /// `WatchedStorage.loadPayload`.
    pub fn watched_payload(&self, profile_id: i32) -> Result<Option<String>, StorageError> {
        self.profile_payload(PayloadTable::Watched, profile_id)
    }

    /// [`Self::update_watch_progress`] for the watched history payload.
    pub fn update_watched<T>(
        &self,
        profile_id: i32,
        update: impl FnMut(Option<&str>) -> (Option<String>, T),
    ) -> Result<T, StorageError> {
        self.update_profile_payload(PayloadTable::Watched, profile_id, update)
    }

    /// Atomically change the two existing payloads for a user-initiated watched action.
    /// The closure must only perform bounded in-memory transformations, never network I/O.
    pub fn update_watched_with_progress<T>(
        &self,
        profile_id: i32,
        update: impl FnOnce(Option<&str>, Option<&str>) -> (Option<String>, Option<String>, T),
    ) -> Result<T, StorageError> {
        let _guards = self.lock_payload_updates();
        let mut conn = self.lock()?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let read = |table: PayloadTable| -> Result<Option<String>, rusqlite::Error> {
            tx.query_row(
                &format!("SELECT payload FROM {} WHERE profile_id = ?1", table.name()),
                [profile_id],
                |row| row.get(0),
            )
            .optional()
        };
        let watched = read(PayloadTable::Watched)?;
        let progress = read(PayloadTable::WatchProgress)?;
        let (new_watched, new_progress, value) = update(watched.as_deref(), progress.as_deref());
        for (table, next) in [
            (PayloadTable::Watched, new_watched),
            (PayloadTable::WatchProgress, new_progress),
        ] {
            if let Some(payload) = next {
                tx.execute(
                    &format!(
                        "INSERT OR REPLACE INTO {} (profile_id,payload) VALUES (?1,?2)",
                        table.name()
                    ),
                    params![profile_id, payload],
                )?;
            }
        }
        tx.commit()?;
        Ok(value)
    }

    fn profile_payload(&self, table: PayloadTable, profile_id: i32) -> Result<Option<String>, StorageError> {
        Ok(self
            .lock()?
            .query_row(
                &format!("SELECT payload FROM {} WHERE profile_id = ?1", table.name()),
                [profile_id],
                |row| row.get(0),
            )
            .optional()?)
    }

    fn update_profile_payload<T>(
        &self,
        table: PayloadTable,
        profile_id: i32,
        mut update: impl FnMut(Option<&str>) -> (Option<String>, T),
    ) -> Result<T, StorageError> {
        let lock_index = match table {
            PayloadTable::WatchProgress => 0,
            PayloadTable::Watched => 1,
        };
        let _update_guard = self.payload_locks[lock_index]
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        const MAX_RETRIES: usize = 8;
        let mut attempts = 0;
        loop {
            let start_generation = self.generation.load(Ordering::Acquire);
            let previous = self.profile_payload(table, profile_id)?;
            let (next, value) = update(previous.as_deref());
            let mut conn = self.lock()?;
            if self.generation.load(Ordering::Acquire) != start_generation {
                return Err(StorageError::SessionClosed);
            }
            let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let current: Option<String> = tx
                .query_row(
                    &format!("SELECT payload FROM {} WHERE profile_id = ?1", table.name()),
                    [profile_id],
                    |row| row.get(0),
                )
                .optional()?;
            if current != previous {
                drop(tx);
                drop(conn);
                attempts += 1;
                if attempts > MAX_RETRIES {
                    return Err(StorageError::Io(
                        "payload update conflict after retries".to_string(),
                    ));
                }
                continue;
            }
            if let Some(next) = next.filter(|next| previous.as_deref() != Some(next.as_str())) {
                tx.execute(
                    &format!(
                        "INSERT OR REPLACE INTO {} (profile_id, payload) VALUES (?1, ?2)",
                        table.name()
                    ),
                    params![profile_id, next],
                )?;
            }
            tx.commit()?;
            return Ok(value);
        }
    }

    fn lock_payload_updates(&self) -> (MutexGuard<'_, ()>, MutexGuard<'_, ()>) {
        // Fixed order (watch_progress then watched) matches single-table update locks.
        let first = self.payload_locks[0]
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let second = self.payload_locks[1]
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        (first, second)
    }

    pub fn get_or_init_setting(
        &self,
        key: &str,
        resolve: impl FnOnce(Option<&str>) -> String,
    ) -> Result<String, StorageError> {
        if secrets::is_secret_setting_key(key) {
            return Err(StorageError::SecretsUnavailable);
        }
        let mut conn = self.lock()?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let previous: Option<String> = tx
            .query_row("SELECT value FROM settings WHERE key = ?1", [key], |row| {
                row.get(0)
            })
            .optional()?;
        let value = resolve(previous.as_deref());
        if previous.as_deref() != Some(&value) {
            tx.execute(
                "INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)",
                params![key, value],
            )?;
        }
        tx.commit()?;
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn library_item(id: &str, saved: i64) -> LibraryItem {
        LibraryItem {
            id: id.into(),
            kind: "movie".into(),
            name: format!("Movie {id}"),
            saved_at_epoch_ms: saved,
            ..LibraryItem::default()
        }
    }

    #[test]
    fn migrates_to_latest_schema_once() {
        let db = Database::open_in_memory().unwrap();
        assert_eq!(db.schema_version().unwrap(), MIGRATIONS.len() as i64);
        db.migrate().unwrap();
        assert_eq!(db.schema_version().unwrap(), MIGRATIONS.len() as i64);
    }

    #[test]
    fn the_change_count_moves_with_writes_only() {
        let db = Database::open_in_memory().unwrap();
        let handle = db.session_handle();
        let before = db.change_count().unwrap();
        db.get_setting("theme").unwrap();
        assert_eq!(db.change_count().unwrap(), before);
        handle.set_setting("theme", "value").unwrap();
        assert!(db.change_count().unwrap() > before);
    }

    #[test]
    fn watch_progress_payloads_are_per_profile_and_cleared_with_the_account() {
        let db = Database::open_in_memory().unwrap();
        let stored = db
            .update_watch_progress(2, |previous| {
                assert!(previous.is_none());
                (Some("{\"entries\":[]}".to_owned()), 7)
            })
            .unwrap();
        assert_eq!(stored, 7);
        db.update_watch_progress(3, |_| (Some("three".to_owned()), ()))
            .unwrap();
        db.update_watch_progress(2, |previous| {
            assert_eq!(previous, Some("{\"entries\":[]}"));
            (None, ())
        })
        .unwrap();
        assert_eq!(
            db.watch_progress_payload(2).unwrap().as_deref(),
            Some("{\"entries\":[]}")
        );
        db.delete_profile_data(3).unwrap();
        assert!(db.watch_progress_payload(3).unwrap().is_none());
        db.replace_session("{}", true).unwrap();
        assert!(db.watch_progress_payload(2).unwrap().is_none());
    }

    #[test]
    fn payload_update_computes_without_holding_the_sqlite_lock() {
        let db = Arc::new(Database::open_in_memory().unwrap());
        db.update_watched(1, |_| (Some("{\"v\":0}".to_owned()), ()))
            .unwrap();
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let worker = Arc::clone(&db);
        let handle = std::thread::spawn(move || {
            worker
                .update_watched(1, |_| {
                    entered_tx.send(()).unwrap();
                    release_rx.recv().unwrap();
                    (Some("{\"v\":1}".to_owned()), 11)
                })
                .unwrap()
        });
        entered_rx.recv().unwrap();
        let reader = Arc::clone(&db);
        let (read_tx, read_rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = read_tx.send(reader.get_setting("unrelated"));
        });
        let read = read_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("get_setting blocked behind payload computation");
        assert!(read.is_ok());
        release_tx.send(()).unwrap();
        assert_eq!(handle.join().unwrap(), 11);
        assert_eq!(db.watched_payload(1).unwrap().as_deref(), Some("{\"v\":1}"));
    }

    #[test]
    fn clear_account_during_in_flight_update_does_not_resurrect_payload() {
        let db = Arc::new(Database::open_in_memory().unwrap());
        db.update_watched(1, |_| (Some("{\"v\":0}".to_owned()), ()))
            .unwrap();
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let worker = Arc::clone(&db);
        let update = std::thread::spawn(move || {
            worker
                .update_watched(1, |_| {
                    entered_tx.send(()).unwrap();
                    release_rx.recv().unwrap();
                    (Some("{\"v\":1}".to_owned()), ())
                })
                .unwrap();
        });
        entered_rx.recv().unwrap();
        let clearer = Arc::clone(&db);
        let clear = std::thread::spawn(move || clearer.replace_session("{}", true));
        release_tx.send(()).unwrap();
        update.join().unwrap();
        clear.join().unwrap().unwrap();
        assert!(db.watched_payload(1).unwrap().is_none());
        assert!(db.watch_progress_payload(1).unwrap().is_none());
    }

    #[test]
    fn concurrent_payload_updates_do_not_lose_changes() {
        let db = Arc::new(Database::open_in_memory().unwrap());
        db.update_watched(1, |_| (Some("0".to_owned()), ())).unwrap();
        let handles: Vec<_> = (0..2)
            .map(|_| {
                let db = Arc::clone(&db);
                std::thread::spawn(move || {
                    for _ in 0..50 {
                        db.update_watched(1, |previous| {
                            let value = previous
                                .and_then(|payload| payload.parse::<i32>().ok())
                                .unwrap_or(0);
                            (Some((value + 1).to_string()), ())
                        })
                        .unwrap();
                    }
                })
            })
            .collect();
        for handle in handles {
            handle.join().unwrap();
        }
        assert_eq!(db.watched_payload(1).unwrap().as_deref(), Some("100"));
    }

    #[test]
    fn watched_payloads_are_separate_from_progress_and_cleared_with_the_account() {
        let db = Database::open_in_memory().unwrap();
        db.update_watched(2, |_| (Some("watched".to_owned()), ()))
            .unwrap();
        db.update_watched(3, |_| (Some("three".to_owned()), ())).unwrap();
        assert!(db.watch_progress_payload(2).unwrap().is_none());
        assert_eq!(db.watched_payload(2).unwrap().as_deref(), Some("watched"));
        db.delete_profile_data(3).unwrap();
        assert!(db.watched_payload(3).unwrap().is_none());
        db.replace_session("{}", true).unwrap();
        assert!(db.watched_payload(2).unwrap().is_none());
    }

    #[test]
    fn retired_account_handles_cannot_read_or_write_the_next_session() {
        let db = Database::open_in_memory().unwrap();
        let previous = db.session_handle();
        previous.set_setting("theme", "first").unwrap();
        db.replace_session("next", true).unwrap();
        let active = db.session_handle();
        active.set_setting("theme", "second").unwrap();
        assert!(matches!(
            previous.get_setting("theme"),
            Err(StorageError::SessionClosed)
        ));
        assert!(matches!(
            previous.session_handle().set_setting("theme", "late"),
            Err(StorageError::SessionClosed)
        ));
        assert_eq!(active.get_setting("theme").unwrap().as_deref(), Some("second"));
    }

    #[test]
    fn account_reset_clears_every_profile_but_keeps_installation_identity() {
        let db = Database::open_in_memory().unwrap();
        db.set_setting("client_instance_id", "installation").unwrap();
        db.set_setting("theme.key", "private").unwrap();
        db.add_search_query(1, "private", 1).unwrap();
        db.upsert_library_item(2, &library_item("tt1", 1)).unwrap();
        db.save_addons(
            3,
            &[StoredAddon {
                manifest_url: "https://example.invalid/manifest.json".into(),
                user_set_name: None,
                enabled: true,
                manifest: None,
            }],
        )
        .unwrap();
        db.replace_session("signed-out", true).unwrap();
        assert_eq!(db.session_metadata().unwrap().as_deref(), Some("signed-out"));
        assert_eq!(
            db.get_setting("client_instance_id").unwrap().as_deref(),
            Some("installation")
        );
        assert_eq!(db.get_setting("theme.key").unwrap(), None);
        assert!(db.search_history(1).unwrap().is_empty());
        assert!(db.load_library(2).unwrap().is_empty());
        assert!(db.load_addons(3).unwrap().is_empty());
    }

    #[test]
    fn addons_round_trip_in_order_per_profile() {
        let db = Database::open_in_memory().unwrap();
        let addon = |url: &str, enabled| StoredAddon {
            manifest_url: url.into(),
            user_set_name: None,
            enabled,
            manifest: None,
        };
        db.save_addons(
            1,
            &[
                addon("https://b.invalid/manifest.json", true),
                addon("https://a.invalid/manifest.json", false),
            ],
        )
        .unwrap();
        db.save_addons(2, &[addon("https://c.invalid/manifest.json", true)])
            .unwrap();
        let loaded = db.load_addons(1).unwrap();
        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded[0].manifest_url, "https://b.invalid/manifest.json");
        assert!(!loaded[1].enabled);
        db.save_addons(1, &loaded[1..]).unwrap();
        assert_eq!(db.load_addons(1).unwrap().len(), 1);
        assert_eq!(db.load_addons(2).unwrap().len(), 1);
        let before = db.change_count().unwrap();
        assert_eq!(db.update_addons(1, |addons| addons.len()).unwrap(), 1);
        assert_eq!(
            db.change_count().unwrap(),
            before,
            "an unchanged list is not written"
        );
        db.update_addons(1, |addons| {
            addons.insert(0, addon("https://d.invalid/manifest.json", true))
        })
        .unwrap();
        let loaded = db.load_addons(1).unwrap();
        assert_eq!(loaded[0].manifest_url, "https://d.invalid/manifest.json");
        assert_eq!(loaded.len(), 2);
    }

    #[test]
    fn library_round_trips_newest_first() {
        let db = Database::open_in_memory().unwrap();
        db.upsert_library_item(1, &library_item("tt1", 10)).unwrap();
        db.upsert_library_item(1, &library_item("tt2", 20)).unwrap();
        db.upsert_library_item(1, &library_item("tt1", 30)).unwrap();
        let items = db.load_library(1).unwrap();
        assert_eq!(
            items.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(),
            ["tt1", "tt2"]
        );
        assert!(db.is_in_library(1, "movie", "tt2").unwrap());
        assert!(db.remove_library_item(1, "movie", "tt2").unwrap());
        assert!(!db.remove_library_item(1, "movie", "tt2").unwrap());
        assert!(!db.is_in_library(1, "movie", "tt2").unwrap());
        assert!(db.load_library(2).unwrap().is_empty());
    }

    #[test]
    fn search_history_dedupes_case_insensitively_and_trims() {
        let db = Database::open_in_memory().unwrap();
        db.add_search_query(1, "Dune", 1).unwrap();
        db.add_search_query(1, "  ", 2).unwrap();
        db.add_search_query(1, "dune", 3).unwrap();
        db.add_search_query(1, "Alien", 4).unwrap();
        assert_eq!(db.search_history(1).unwrap(), ["Alien", "dune"]);
        for i in 0..30 {
            db.add_search_query(1, &format!("q{i}"), 10 + i).unwrap();
        }
        let history = db.search_history(1).unwrap();
        assert_eq!(history.len(), SEARCH_HISTORY_LIMIT);
        assert_eq!(history[0], "q29");
        db.remove_search_query(1, "q29").unwrap();
        assert_eq!(db.search_history(1).unwrap()[0], "q28");
        db.clear_search_history(1).unwrap();
        assert!(db.search_history(1).unwrap().is_empty());
    }

    #[test]
    fn prefix_removal_takes_only_the_store_keys() {
        let db = Database::open_in_memory().unwrap();
        db.set_setting("store_a.k1", "1").unwrap();
        db.set_setting("store_a.k2", "2").unwrap();
        db.set_setting("storeXa.k3", "3").unwrap();
        db.set_setting("store_ab.k4", "4").unwrap();
        db.remove_settings_with_prefix("store_a.").unwrap();
        assert_eq!(db.get_setting("store_a.k1").unwrap(), None);
        assert_eq!(db.get_setting("store_a.k2").unwrap(), None);
        // `_` is literal, not a LIKE wildcard.
        assert_eq!(db.get_setting("storeXa.k3").unwrap().as_deref(), Some("3"));
        assert_eq!(db.get_setting("store_ab.k4").unwrap().as_deref(), Some("4"));
    }

    #[test]
    fn settings_kv_and_file_backed_wal() {
        let dir = std::env::temp_dir().join(format!("nuvio-rs-db-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("nuvio.db");
        {
            let db = Database::open(&path).unwrap();
            db.set_setting("k", "v").unwrap();
            let mode: String = db
                .lock()
                .unwrap()
                .query_row("PRAGMA journal_mode", [], |r| r.get(0))
                .unwrap();
            assert_eq!(mode.to_lowercase(), "wal");
        }
        let db = Database::open(&path).unwrap();
        assert_eq!(db.get_setting("k").unwrap().as_deref(), Some("v"));
        assert_eq!(db.get_setting("missing").unwrap(), None);
        drop(db);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ---- SEC-07: sealed provider tokens (fake keys and values only) ----

    use crate::secrets::{AesGcmCipher, SEALED_PREFIX};

    const FAKE_TOKEN: &str = "FAKE-TOKEN-0123456789-PLAINTEXT";

    fn fake_cipher(byte: u8) -> Arc<dyn SecretCipher> {
        Arc::new(AesGcmCipher::new(&[byte; 32]))
    }

    fn raw_setting(db: &Database, key: &str) -> Option<String> {
        db.lock()
            .unwrap()
            .query_row("SELECT value FROM settings WHERE key = ?1", [key], |row| {
                row.get(0)
            })
            .optional()
            .unwrap()
    }

    /// Every byte the database keeps on disk: the main file, the WAL and the shared memory.
    fn file_bytes(path: &Path) -> Vec<u8> {
        let mut bytes = Vec::new();
        for suffix in ["", "-wal", "-shm"] {
            if let Ok(chunk) = std::fs::read(format!("{}{suffix}", path.display())) {
                bytes.extend(chunk);
            }
        }
        bytes
    }

    fn contains(haystack: &[u8], needle: &str) -> bool {
        haystack
            .windows(needle.len())
            .any(|window| window == needle.as_bytes())
    }

    #[test]
    fn secret_rows_round_trip_sealed_and_other_rows_stay_plain() {
        let db = Database::open_in_memory().unwrap();
        db.set_secret_cipher(fake_cipher(1)).unwrap();
        db.set_setting("trakt_auth_state_2", FAKE_TOKEN).unwrap();
        db.set_setting("theme.key", "ocean").unwrap();
        let raw = raw_setting(&db, "trakt_auth_state_2").unwrap();
        assert!(
            raw.starts_with(SEALED_PREFIX) && !raw.contains(FAKE_TOKEN),
            "{raw}"
        );
        assert_eq!(
            db.get_setting("trakt_auth_state_2").unwrap().as_deref(),
            Some(FAKE_TOKEN)
        );
        assert_eq!(raw_setting(&db, "theme.key").as_deref(), Some("ocean"));
        // Session handles share the cipher.
        let handle = db.session_handle();
        assert_eq!(
            handle.get_setting("trakt_auth_state_2").unwrap().as_deref(),
            Some(FAKE_TOKEN)
        );
        handle.set_setting("simkl_access_token", FAKE_TOKEN).unwrap();
        assert!(
            raw_setting(&db, "simkl_access_token")
                .unwrap()
                .starts_with(SEALED_PREFIX)
        );
    }

    #[test]
    fn plain_text_tokens_are_sealed_once_on_first_start() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("account.db");
        {
            // An install from before SEC-07: plain text rows, no cipher.
            let db = Database::open(&path).unwrap();
            db.set_setting("trakt_auth_state", FAKE_TOKEN).unwrap();
            db.set_setting("server_credentials.credential.kfake", FAKE_TOKEN)
                .unwrap();
            db.set_setting("debrid_torbox_api_key_2", FAKE_TOKEN).unwrap();
            db.set_setting("custom_server", "null").unwrap();
            assert_eq!(raw_setting(&db, "trakt_auth_state").as_deref(), Some(FAKE_TOKEN));
        }
        assert!(contains(&file_bytes(&path), FAKE_TOKEN));
        let db = Database::open(&path).unwrap();
        // Old rows stay readable before the migration.
        assert_eq!(
            db.get_setting("trakt_auth_state").unwrap().as_deref(),
            Some(FAKE_TOKEN)
        );
        assert_eq!(db.set_secret_cipher(fake_cipher(2)).unwrap(), 3);
        for key in [
            "trakt_auth_state",
            "server_credentials.credential.kfake",
            "debrid_torbox_api_key_2",
        ] {
            assert!(raw_setting(&db, key).unwrap().starts_with(SEALED_PREFIX), "{key}");
            assert_eq!(db.get_setting(key).unwrap().as_deref(), Some(FAKE_TOKEN), "{key}");
        }
        assert_eq!(raw_setting(&db, "custom_server").as_deref(), Some("null"));
        // Idempotent: nothing left to seal, and sealed rows are not sealed twice.
        assert_eq!(db.set_secret_cipher(fake_cipher(2)).unwrap(), 0);
        assert_eq!(
            db.get_setting("trakt_auth_state").unwrap().as_deref(),
            Some(FAKE_TOKEN)
        );
        assert!(
            !contains(&file_bytes(&path), FAKE_TOKEN),
            "no free page, cell or WAL frame keeps the plain text"
        );
    }

    /// RUS-05: the built-in Usenet sources (NNTP usernames, passwords, indexer keys) are sealed like
    /// the other provider tokens, old plain rows are sealed on the first start with a key, and the
    /// removals of `UsenetStorage` (a deleted profile, `clear_all` / `clear(SOURCES_STORE)`) leave
    /// nothing in the file or the WAL.
    #[test]
    fn usenet_sources_are_sealed_at_rest_and_scrubbed_when_removed() {
        const SOURCES: &str = "nuvio_usenet_sources.profile_1";
        const FAKE_PASSWORD: &str = "FAKE-NNTP-PASSWORD-0123456789";
        const FAKE_API_KEY: &str = "FAKE-INDEXER-KEY-0123456789";
        let json = format!(
            "{{\"providers\":[{{\"host\":\"news.invalid\",\"username\":\"fake-user\",\"password\":\"{FAKE_PASSWORD}\"}}],\
             \"indexers\":[{{\"apiUrl\":\"https://indexer.invalid\",\"apiKey\":\"{FAKE_API_KEY}\"}}]}}"
        );
        let leaks = |path: &Path| {
            let bytes = file_bytes(path);
            contains(&bytes, FAKE_PASSWORD) || contains(&bytes, FAKE_API_KEY)
        };
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("account.db");
        {
            // Sources saved before RUS-05: plain JSON.
            let db = Database::open(&path).unwrap();
            db.set_setting(SOURCES, &json).unwrap();
            db.set_setting("nuvio_usenet_performance.configuration", "{}")
                .unwrap();
        }
        assert!(leaks(&path));
        let db = Database::open(&path).unwrap();
        assert_eq!(db.set_secret_cipher(fake_cipher(3)).unwrap(), 1);
        assert!(raw_setting(&db, SOURCES).unwrap().starts_with(SEALED_PREFIX));
        assert_eq!(db.get_setting(SOURCES).unwrap().as_deref(), Some(json.as_str()));
        assert_eq!(
            raw_setting(&db, "nuvio_usenet_performance.configuration").as_deref(),
            Some("{}"),
            "the engine settings hold no credential and stay plain"
        );
        assert!(!leaks(&path), "the migration leaves no plain copy behind");

        // A save with the key is sealed straight away.
        db.set_setting("nuvio_usenet_sources.profile_2", &json).unwrap();
        assert!(!leaks(&path));
        assert_eq!(
            db.get_setting("nuvio_usenet_sources.profile_2")
                .unwrap()
                .as_deref(),
            Some(json.as_str())
        );

        // Without a secret store the rows are plain, as before; every removal scrubs them.
        let plain = Database::open(&dir.path().join("plain.db")).unwrap();
        let plain_path = dir.path().join("plain.db");
        plain.set_setting(SOURCES, &json).unwrap();
        plain
            .set_setting("nuvio_usenet_sources.profile_4", &json)
            .unwrap();
        assert!(leaks(&plain_path));
        // `UsenetStorage::remove_profile`.
        plain.remove_setting("nuvio_usenet_sources.profile_4").unwrap();
        // `UsenetStorage::clear(SOURCES_STORE)` / `clear_all`.
        plain
            .remove_settings_with_prefix("nuvio_usenet_sources.")
            .unwrap();
        assert_eq!(plain.get_setting(SOURCES).unwrap(), None);
        assert!(
            !leaks(&plain_path),
            "no free page, cell or WAL frame keeps a credential"
        );
        let wal = std::fs::metadata(format!("{}-wal", plain_path.display()))
            .map(|m| m.len())
            .unwrap_or(0);
        assert_eq!(wal, 0, "the WAL is truncated");
        // A deleted profile (`delete_profile_data`) and sign-out (`replace_session`) also scrub.
        plain
            .set_setting("nuvio_usenet_sources.profile_5", &json)
            .unwrap();
        plain.delete_profile_data(5).unwrap();
        assert!(!leaks(&plain_path));
        plain.set_setting(SOURCES, &json).unwrap();
        plain.replace_session("{}", true).unwrap();
        assert_eq!(plain.get_setting(SOURCES).unwrap(), None);
        assert!(!leaks(&plain_path));
        // A store without secret rows is cleared without the scrub's checkpoint.
        plain
            .set_setting("nuvio_usenet_indexer_state.state", "{}")
            .unwrap();
        plain
            .remove_settings_with_prefix("nuvio_usenet_indexer_state.")
            .unwrap();
        assert_eq!(
            plain.get_setting("nuvio_usenet_indexer_state.state").unwrap(),
            None
        );
    }

    #[test]
    fn a_token_that_cannot_be_opened_reads_as_signed_out() {
        let db = Database::open_in_memory().unwrap();
        db.set_secret_cipher(fake_cipher(3)).unwrap();
        db.set_setting("mdblist_api_key", FAKE_TOKEN).unwrap();
        // Another data key (the OS store lost or replaced it).
        db.set_secret_cipher(fake_cipher(4)).unwrap();
        assert_eq!(db.get_setting("mdblist_api_key").unwrap(), None);
        // Signing in again works and replaces the row.
        db.set_setting("mdblist_api_key", "FAKE-NEW").unwrap();
        assert_eq!(
            db.get_setting("mdblist_api_key").unwrap().as_deref(),
            Some("FAKE-NEW")
        );
        // A sealed value moved to another row does not open there.
        let sealed = raw_setting(&db, "mdblist_api_key").unwrap();
        db.lock()
            .unwrap()
            .execute(
                "INSERT OR REPLACE INTO settings (key, value) VALUES ('tmdb_api_key', ?1)",
                [sealed],
            )
            .unwrap();
        assert_eq!(db.get_setting("tmdb_api_key").unwrap(), None);
    }

    #[test]
    fn without_a_data_key_tokens_stay_plain_and_sealed_rows_read_as_signed_out() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("account.db");
        {
            let db = Database::open(&path).unwrap();
            db.set_secret_cipher(fake_cipher(5)).unwrap();
            db.set_setting("trakt_auth_state", FAKE_TOKEN).unwrap();
        }
        // A start without the OS secret store: the provider reads as signed out, a new sign-in
        // is stored as before, and the next start with the key seals it.
        let db = Database::open(&path).unwrap();
        assert_eq!(db.get_setting("trakt_auth_state").unwrap(), None);
        db.set_setting("trakt_auth_state", "FAKE-AGAIN").unwrap();
        assert_eq!(
            raw_setting(&db, "trakt_auth_state").as_deref(),
            Some("FAKE-AGAIN")
        );
        assert_eq!(db.set_secret_cipher(fake_cipher(5)).unwrap(), 1);
        assert_eq!(
            db.get_setting("trakt_auth_state").unwrap().as_deref(),
            Some("FAKE-AGAIN")
        );
    }

    #[test]
    fn sign_out_and_provider_sign_out_scrub_the_file_and_the_wal() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("account.db");
        let db = Database::open(&path).unwrap();
        // No cipher: the worst case, plain text rows.
        db.set_setting("simkl_access_token", FAKE_TOKEN).unwrap();
        db.set_setting("client_instance_id", "fake-install").unwrap();
        db.replace_session("{}", false).unwrap();
        assert!(contains(&file_bytes(&path), FAKE_TOKEN));
        // Sign-out / account deletion.
        db.replace_session("{}", true).unwrap();
        assert_eq!(db.get_setting("simkl_access_token").unwrap(), None);
        assert_eq!(
            db.get_setting("client_instance_id").unwrap().as_deref(),
            Some("fake-install")
        );
        let wal = std::fs::metadata(format!("{}-wal", path.display()))
            .map(|m| m.len())
            .unwrap_or(0);
        assert_eq!(wal, 0, "the WAL is truncated");
        let secure: i64 = db
            .lock()
            .unwrap()
            .query_row("PRAGMA secure_delete", [], |r| r.get(0))
            .unwrap();
        assert_eq!(secure, 0, "secure_delete is only on for the scrubbed write");
        assert!(!contains(&file_bytes(&path), FAKE_TOKEN));

        // A provider sign-out (one secret row).
        db.set_setting("mdblist_auth_payload_2", FAKE_TOKEN).unwrap();
        assert!(contains(&file_bytes(&path), FAKE_TOKEN));
        db.remove_setting("mdblist_auth_payload_2").unwrap();
        assert!(!contains(&file_bytes(&path), FAKE_TOKEN));

        // A deleted profile.
        db.set_setting("trakt_auth_state_3", FAKE_TOKEN).unwrap();
        db.delete_profile_data(3).unwrap();
        assert_eq!(db.get_setting("trakt_auth_state_3").unwrap(), None);
        assert!(!contains(&file_bytes(&path), FAKE_TOKEN));
    }

    #[cfg(unix)]
    #[test]
    fn database_files_are_private_to_the_user() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("account.db");
        let db = Database::open(&path).unwrap();
        db.set_setting("k", "v").unwrap();
        for suffix in ["", "-wal"] {
            let mode = std::fs::metadata(format!("{}{suffix}", path.display()))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600, "{suffix}");
        }
        drop(db);
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        let _db = Database::open(&path).unwrap();
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
}
