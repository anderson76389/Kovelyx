//! Per-profile cloud data (`AddonRepository.pullFromServer` / `pushToServer`,
//! `SupabaseLibrarySyncAdapter` + `LibraryRepository`, `HomeCatalogSettingsSyncService`).
//!
//! Every call runs as the signed-in, non-anonymous account. Writes go through a session handle
//! of the account database, so a response that arrives after sign-out is dropped.

use super::{Accounts, AuthError, device::installation_id};
use nuvio_core::home_catalog::{HomeCatalogSettings, SyncHomeCatalogPayload};
use nuvio_core::library::LibraryItem;
use nuvio_core::meta::PosterShape;
use nuvio_core::watch_progress::{ProgressDeltaEvent, ProgressSyncRecord};
use nuvio_core::watched::{WatchedDeleteKey, WatchedDeltaEvent, WatchedSyncRecord};
use nuvio_storage::{Database, LibraryDeltaEvent, LibrarySyncKey};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

/// `librarySnapshotPageSize` / `libraryDeltaPageSize` / `libraryMutationBatchSize`.
pub const LIBRARY_PAGE_SIZE: usize = 500;
/// `HOME_CATALOG_SHARED_SYNC_PLATFORM`.
pub const HOME_CATALOG_PLATFORM: &str = "home_catalog_shared";

/// A row of the `addons` table (`AddonRow`).
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct AddonRow {
    pub url: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default = "enabled_default")]
    pub enabled: bool,
    #[serde(default)]
    pub sort_order: i32,
}

fn enabled_default() -> bool {
    true
}

/// `AddonPushItem`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AddonPushItem {
    pub url: String,
    pub name: String,
    pub enabled: bool,
    pub sort_order: i32,
}

/// A row of the `plugins` table (`PluginRow`, PluginRepository.kt).
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct PluginRow {
    pub url: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default = "enabled_default")]
    pub enabled: bool,
    #[serde(default)]
    pub sort_order: i32,
}

/// `PluginPushItem` (`PluginRepository.kt`).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PluginPushItem {
    pub url: String,
    pub name: String,
    pub enabled: bool,
    pub sort_order: i32,
}

/// `LibrarySyncItem` / `LibraryDeltaSyncItem`.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
struct LibrarySyncItem {
    #[serde(skip_serializing)]
    event_id: Option<i64>,
    #[serde(skip_serializing)]
    operation: Option<String>,
    content_id: String,
    content_type: String,
    name: String,
    poster: Option<String>,
    poster_shape: String,
    background: Option<String>,
    logo: Option<String>,
    description: Option<String>,
    release_info: Option<String>,
    imdb_rating: Option<f32>,
    genres: Vec<String>,
    addon_base_url: Option<String>,
    added_at: i64,
    /// The status' wire value (upstream PR #3021); items saved before it send null.
    status: Option<String>,
    status_updated_at: Option<i64>,
}

/// Kotlin's `Float.toString`: always one decimal for whole numbers.
fn rating_text(value: f32) -> String {
    if value.fract() == 0.0 {
        format!("{value:.1}")
    } else {
        value.to_string()
    }
}

impl LibrarySyncItem {
    fn into_item(self) -> LibraryItem {
        LibraryItem {
            id: self.content_id,
            kind: self.content_type,
            name: self.name,
            poster: self.poster,
            banner: self.background,
            logo: self.logo,
            description: self.description,
            release_info: self.release_info,
            imdb_rating: self.imdb_rating.map(rating_text),
            genres: self.genres,
            poster_shape: match self.poster_shape.trim().to_uppercase().as_str() {
                "LANDSCAPE" => PosterShape::Landscape,
                "SQUARE" => PosterShape::Square,
                _ => PosterShape::Poster,
            },
            addon_base_url: self.addon_base_url,
            landscape_poster: None,
            saved_at_epoch_ms: self.added_at,
            status: nuvio_core::library::TrackingListStatus::from_wire_value(self.status.as_deref()),
            status_updated_at: self.status_updated_at.unwrap_or(0),
            ..LibraryItem::default()
        }
    }

    fn from_item(item: &LibraryItem) -> Self {
        Self {
            event_id: None,
            operation: None,
            content_id: item.id.clone(),
            content_type: item.kind.clone(),
            name: item.name.clone(),
            poster: item.poster.clone(),
            poster_shape: match item.poster_shape {
                PosterShape::Poster => "POSTER",
                PosterShape::Square => "SQUARE",
                PosterShape::Landscape => "LANDSCAPE",
            }
            .into(),
            background: item.banner.clone(),
            logo: item.logo.clone(),
            description: item.description.clone(),
            release_info: item.release_info.clone(),
            imdb_rating: item
                .imdb_rating
                .as_deref()
                .and_then(|value| value.trim().parse().ok()),
            genres: item.genres.clone(),
            addon_base_url: item.addon_base_url.clone(),
            added_at: item.saved_at_epoch_ms,
            status: item.status.map(|status| status.wire_value().to_owned()),
            status_updated_at: item.status.map(|_| item.status_updated_at),
        }
    }
}

fn decode<T: serde::de::DeserializeOwned>(value: Value) -> Result<T, AuthError> {
    serde_json::from_value(value).map_err(|_| AuthError::InvalidResponse)
}

/// A scalar function result (`decodeAs<Long>`), also when PostgREST wraps it.
fn scalar_i64(value: &Value) -> Result<i64, AuthError> {
    match value {
        Value::Number(number) => number.as_i64().ok_or(AuthError::InvalidResponse),
        Value::String(text) => text.trim().parse().map_err(|_| AuthError::InvalidResponse),
        Value::Array(items) if items.len() == 1 => scalar_i64(&items[0]),
        Value::Object(map) if map.len() == 1 => scalar_i64(map.values().next().unwrap_or(&Value::Null)),
        _ => Err(AuthError::InvalidResponse),
    }
}

fn storage(error: nuvio_storage::StorageError) -> AuthError {
    match error {
        nuvio_storage::StorageError::SessionClosed => AuthError::Expired,
        _ => AuthError::Storage,
    }
}

/// `mergeHomeCatalogSettingsJson`: remote keys first, then the local ones over them.
pub fn merge_home_catalog_json(remote: Option<&Value>, local: &Value) -> Value {
    let mut merged = Map::new();
    if let Some(Value::Object(remote)) = remote {
        merged.extend(remote.clone());
    }
    if let Value::Object(local) = local {
        merged.extend(local.clone());
    }
    Value::Object(merged)
}

/// `decodePayloadPreservingLocalDefaults`: flags the remote blob lacks keep the local value.
pub fn decode_home_catalog_payload(
    settings_json: &Value,
    local: &HomeCatalogSettings,
) -> Option<SyncHomeCatalogPayload> {
    let mut payload: SyncHomeCatalogPayload = serde_json::from_value(settings_json.clone()).ok()?;
    let object = settings_json.as_object()?;
    if !object.contains_key("show_catalog_type") {
        payload.show_catalog_type = local.show_catalog_type;
    }
    if !object.contains_key("hide_unreleased_content") {
        payload.hide_unreleased_content = local.hide_unreleased_content;
    }
    Some(payload)
}

impl Accounts {
    /// The account database of a registered (non-anonymous) session, for cloud data.
    pub async fn cloud_database(&self) -> Option<Database> {
        let user = self.current_user().await?;
        if user.is_anonymous || !self.state.lock().await.saved.remote() {
            return None;
        }
        self.with_account_data(&user, Database::session_handle).await.ok()
    }

    async fn origin(&self) -> Result<String, AuthError> {
        installation_id(&self.database).map_err(|_| AuthError::Storage)
    }

    /// `AddonRepository.pullFromServer`: the profile's rows in sort order.
    pub async fn pull_addon_rows(&self, profile: i32) -> Result<Vec<AddonRow>, AuthError> {
        let value = self
            .authorized(
                reqwest::Method::GET,
                &format!(
                    "addons?select=url,name,enabled,sort_order&profile_id=eq.{profile}&order=sort_order.asc"
                ),
                None,
            )
            .await?;
        decode(value)
    }

    /// `sync_push_addons`.
    pub async fn push_addons(&self, profile: i32, addons: &[AddonPushItem]) -> Result<(), AuthError> {
        self.rpc(
            "sync_push_addons",
            json!({ "p_profile_id": profile, "p_addons": addons, "p_origin_client_id": self.origin().await? }),
        )
        .await
        .map(|_| ())
    }

    /// `PluginRepository.pullFromServer`: the profile's plugin rows in sort order.
    pub async fn pull_plugin_rows(&self, profile: i32) -> Result<Vec<PluginRow>, AuthError> {
        let value = self
            .authorized(
                reqwest::Method::GET,
                &format!(
                    "plugins?select=url,name,enabled,sort_order&profile_id=eq.{profile}&order=sort_order.asc"
                ),
                None,
            )
            .await?;
        decode(value)
    }

    /// `PluginRepository.pushToServer` → RPC `sync_push_plugins`.
    pub async fn push_plugins(&self, profile: i32, plugins: &[PluginPushItem]) -> Result<(), AuthError> {
        self.rpc(
            "sync_push_plugins",
            json!({ "p_profile_id": profile, "p_plugins": plugins }),
        )
        .await
        .map(|_| ())
    }

    /// `LibraryRepository.pullFromServer`: a paged snapshot (taken after reading the delta
    /// cursor) on first sync, then the delta pages. Returns whether the saved items changed.
    pub async fn pull_library(&self, database: &Database, profile: i32) -> Result<bool, AuthError> {
        self.pull_library_inner(database, profile, None).await
    }

    async fn library_rpc(
        &self,
        database: &Database,
        profile: i32,
        expected_user: Option<&str>,
        name: &str,
        params: Value,
    ) -> Result<Value, AuthError> {
        if let Some(user) = expected_user {
            database.library_sync_state(profile).map_err(storage)?;
            self.authorized_for(
                Some(user),
                reqwest::Method::POST,
                &format!("rpc/{name}"),
                Some(params),
            )
            .await
        } else {
            self.rpc(name, params).await
        }
    }

    /// Sync an unlocked profile's application library as the explicit account that opened it.
    /// A caller must supply its live, revocable account database handle.
    pub async fn sync_library_for(
        &self,
        database: &Database,
        profile: i32,
        user: &super::User,
    ) -> Result<bool, AuthError> {
        if user.is_anonymous
            || self.current_user().await.as_ref().map(|u| u.id.as_str()) != Some(user.id.as_str())
        {
            return Err(AuthError::Expired);
        }
        let expected = Some(user.id.as_str());
        self.push_library_inner(database, profile, expected).await?;
        self.pull_library_inner(database, profile, expected).await
    }

    async fn pull_library_inner(
        &self,
        database: &Database,
        profile: i32,
        expected_user: Option<&str>,
    ) -> Result<bool, AuthError> {
        let mut changed = false;
        if database.library_needs_snapshot(profile).map_err(storage)? {
            let cursor = scalar_i64(
                &self
                    .library_rpc(
                        database,
                        profile,
                        expected_user,
                        "sync_get_library_delta_cursor",
                        json!({ "p_profile_id": profile }),
                    )
                    .await?,
            )?;
            let mut items = Vec::new();
            let mut offset = 0;
            loop {
                let page: Vec<LibrarySyncItem> = decode(
                    self.library_rpc(
                        database,
                        profile,
                        expected_user,
                        "sync_pull_library",
                        json!({ "p_profile_id": profile, "p_limit": LIBRARY_PAGE_SIZE, "p_offset": offset }),
                    )
                    .await?,
                )?;
                let full = page.len() == LIBRARY_PAGE_SIZE;
                items.extend(page.into_iter().map(LibrarySyncItem::into_item));
                if !full {
                    break;
                }
                offset += LIBRARY_PAGE_SIZE;
            }
            changed |= database
                .apply_library_snapshot(profile, &items, cursor)
                .map_err(storage)?;
        }
        loop {
            let (cursor, _) = database.library_sync_state(profile).map_err(storage)?;
            let page: Vec<LibrarySyncItem> = decode(
                self.library_rpc(database,profile,expected_user,
                    "sync_pull_library_delta",
                    json!({ "p_profile_id": profile, "p_since_event_id": cursor, "p_limit": LIBRARY_PAGE_SIZE }),
                )
                .await?,
            )?;
            if page.is_empty() {
                break;
            }
            let full = page.len() == LIBRARY_PAGE_SIZE;
            let events: Vec<LibraryDeltaEvent> = page
                .into_iter()
                .map(|row| LibraryDeltaEvent {
                    event_id: row.event_id.unwrap_or_default(),
                    operation: row.operation.clone().unwrap_or_default(),
                    item: row.into_item(),
                })
                .collect();
            let (page_changed, next) = database.apply_library_delta(profile, &events).map_err(storage)?;
            changed |= page_changed;
            if next <= cursor || !full {
                break;
            }
        }
        Ok(changed)
    }

    /// `LibraryRepository.pushToServer`: pending upserts then deletions, in batches of 500;
    /// the marks are cleared only after both succeed.
    pub async fn push_library(&self, database: &Database, profile: i32) -> Result<(), AuthError> {
        self.push_library_inner(database, profile, None).await
    }

    async fn push_library_inner(
        &self,
        database: &Database,
        profile: i32,
        expected_user: Option<&str>,
    ) -> Result<(), AuthError> {
        let pending = database.library_pending(profile).map_err(storage)?;
        if pending.is_empty() {
            return Ok(());
        }
        let origin = self.origin().await?;
        let upserts: Vec<&nuvio_core::library::LibraryItem> = pending
            .upserts
            .iter()
            .filter(|item| !nuvio_core::library::is_server_item_id(Some(&item.id)))
            .collect();
        let deletes: Vec<&LibrarySyncKey> = pending
            .deletes
            .iter()
            .filter(|key| !nuvio_core::library::is_server_item_id(Some(&key.content_id)))
            .collect();
        for batch in upserts.chunks(LIBRARY_PAGE_SIZE) {
            let items: Vec<LibrarySyncItem> = batch
                .iter()
                .map(|item| LibrarySyncItem::from_item(item))
                .collect();
            self.library_rpc(
                database,
                profile,
                expected_user,
                "sync_push_library_items",
                json!({ "p_profile_id": profile, "p_items": items, "p_origin_client_id": origin }),
            )
            .await?;
        }
        for batch in deletes.chunks(LIBRARY_PAGE_SIZE) {
            let keys: Vec<&LibrarySyncKey> = batch.to_vec();
            self.library_rpc(
                database,
                profile,
                expected_user,
                "sync_delete_library_items",
                json!({ "p_profile_id": profile, "p_keys": keys, "p_origin_client_id": origin }),
            )
            .await?;
        }
        database
            .clear_library_pending(profile, pending.seq)
            .map_err(storage)
    }

    /// `sync_pull_profile_settings_blob` (desktop platform): the blob's `settings_json`, if any.
    pub async fn pull_profile_settings(&self, profile: i32) -> Result<Option<Value>, AuthError> {
        let value = self
            .rpc(
                "sync_pull_profile_settings_blob",
                json!({ "p_profile_id": profile, "p_platform": crate::settings_blob::DESKTOP_PLATFORM }),
            )
            .await?;
        let rows = match value {
            Value::Array(rows) => rows,
            Value::Null => Vec::new(),
            other => vec![other],
        };
        Ok(rows
            .into_iter()
            .next()
            .and_then(|row| row.get("settings_json").cloned())
            .filter(Value::is_object))
    }

    /// Bounded read of the official Desktop payload for an explicit registered identity.
    /// Invalid data is never interpreted as an empty settings snapshot.
    pub async fn pull_profile_settings_for(
        &self,
        user: &super::User,
        profile: i32,
    ) -> Result<Option<Value>, AuthError> {
        if profile < 1 || user.is_anonymous || self.current_user().await.as_ref() != Some(user) {
            return Err(AuthError::Expired);
        }
        let value = self
            .authorized_for_bounded(
                Some(&user.id),
                reqwest::Method::POST,
                "rpc/sync_pull_profile_settings_blob",
                Some(
                    json!({ "p_profile_id": profile, "p_platform": crate::settings_blob::DESKTOP_PLATFORM }),
                ),
                Some(1024 * 1024),
            )
            .await?;
        if self.current_user().await.as_ref() != Some(user) {
            return Err(AuthError::Expired);
        }
        let row = match value {
            Value::Null => return Ok(None),
            Value::Array(rows) if rows.is_empty() => return Ok(None),
            Value::Array(mut rows) if rows.len() == 1 => rows.pop().expect("single row"),
            row @ Value::Object(_) => row,
            _ => return Err(AuthError::InvalidResponse),
        };
        match row.get("settings_json") {
            Some(Value::Null) => Ok(None),
            Some(blob) if blob.get("features").is_some_and(Value::is_object) => Ok(Some(blob.clone())),
            _ => Err(AuthError::InvalidResponse),
        }
    }

    /// `sync_push_profile_settings_blob`.
    pub async fn push_profile_settings(&self, profile: i32, blob: &Value) -> Result<(), AuthError> {
        self.rpc(
            "sync_push_profile_settings_blob",
            json!({
                "p_profile_id": profile,
                "p_platform": crate::settings_blob::DESKTOP_PLATFORM,
                "p_settings_json": blob,
                "p_origin_client_id": self.origin().await?,
            }),
        )
        .await
        .map(|_| ())
    }

    /// `sync_pull_provider_credentials`.
    pub async fn pull_provider_credentials(
        &self,
        profile: i32,
    ) -> Result<Vec<crate::provider_credentials::ProviderCredentialRow>, AuthError> {
        let value = self
            .rpc(
                "sync_pull_provider_credentials",
                json!({ "p_profile_id": profile }),
            )
            .await?;
        let rows = match value {
            Value::Array(rows) => rows,
            Value::Null => Vec::new(),
            other => vec![other],
        };
        // `decodeList<SupabaseProviderCredential>()`: a row that does not decode fails the pull.
        rows.into_iter().map(decode).collect()
    }

    /// `sync_push_provider_credentials`.
    pub async fn push_provider_credentials(
        &self,
        profile: i32,
        credentials: &[crate::provider_credentials::ProviderCredentialRow],
    ) -> Result<(), AuthError> {
        let payload: Vec<Value> = credentials
            .iter()
            .map(|c| {
                json!({
                    "provider": c.provider,
                    "credential_json": c.credential_json,
                })
            })
            .collect();
        self.rpc(
            "sync_push_provider_credentials",
            json!({
                "p_profile_id": profile,
                "p_credentials": payload,
                "p_origin_client_id": self.origin().await?,
            }),
        )
        .await
        .map(|_| ())
    }

    /// `CalendarSync.pull`: rows of `sync_pull_calendar_series`.
    pub async fn pull_calendar_series(
        &self,
        profile: i32,
        since: Option<&str>,
    ) -> Result<Vec<Value>, AuthError> {
        let mut params = json!({ "p_profile_id": profile });
        if let Some(since) = since {
            params["p_since"] = json!(since);
        }
        let value = self.rpc("sync_pull_calendar_series", params).await?;
        Ok(value.as_array().cloned().unwrap_or_default())
    }

    /// `CalendarSync.push`.
    pub async fn push_calendar_series(&self, profile: i32, series: &Value) -> Result<(), AuthError> {
        self.rpc(
            "sync_push_calendar_series",
            json!({ "p_series": series, "p_profile_id": profile }),
        )
        .await
        .map(|_| ())
    }

    /// `sync_pull_home_catalog_settings`: the shared blob's `settings_json`, if any.
    pub async fn pull_home_catalog(&self, profile: i32) -> Result<Option<Value>, AuthError> {
        let value = self
            .rpc(
                "sync_pull_home_catalog_settings",
                json!({ "p_profile_id": profile, "p_platform": HOME_CATALOG_PLATFORM }),
            )
            .await?;
        let rows = match value {
            Value::Array(rows) => rows,
            Value::Null => Vec::new(),
            other => vec![other],
        };
        Ok(rows
            .into_iter()
            .next()
            .map(|row| row.get("settings_json").cloned().unwrap_or_else(|| json!({}))))
    }

    /// `sync_pull_media_servers`: the row's `servers_json` payload, if any.
    pub async fn pull_media_servers(&self, profile: i32) -> Result<Option<Value>, AuthError> {
        let value = self
            .rpc("sync_pull_media_servers", json!({ "p_profile_id": profile }))
            .await?;
        let rows = match value {
            Value::Array(rows) => rows,
            Value::Null => Vec::new(),
            other => vec![other],
        };
        Ok(rows
            .into_iter()
            .next()
            .map(|row| row.get("servers_json").cloned().unwrap_or_else(|| json!([]))))
    }

    /// `sync_push_media_servers`.
    pub async fn push_media_servers(&self, profile: i32, servers_json: &Value) -> Result<(), AuthError> {
        self.rpc(
            "sync_push_media_servers",
            json!({
                "p_profile_id": profile,
                "p_servers": servers_json,
                "p_origin_client_id": self.origin().await?,
            }),
        )
        .await
        .map(|_| ())
    }

    /// `sync_push_home_catalog_settings`.
    pub async fn push_home_catalog(&self, profile: i32, settings_json: &Value) -> Result<(), AuthError> {
        self.rpc(
            "sync_push_home_catalog_settings",
            json!({
                "p_profile_id": profile,
                "p_platform": HOME_CATALOG_PLATFORM,
                "p_settings_json": settings_json,
                "p_origin_client_id": self.origin().await?,
            }),
        )
        .await
        .map(|_| ())
    }

    /// `sync_pull_collections` (`CollectionSyncService.pullFromServer`).
    pub async fn pull_collections(&self, profile: i32) -> Result<Option<Value>, AuthError> {
        self.pull_collections_for(None, profile).await
    }

    /// Scoped variant for a frontend that may switch accounts while a request is pending.
    pub async fn pull_collections_for(
        &self,
        expected_user: Option<&str>,
        profile: i32,
    ) -> Result<Option<Value>, AuthError> {
        let value = self
            .authorized_for_bounded(
                expected_user,
                reqwest::Method::POST,
                "rpc/sync_pull_collections",
                Some(json!({"p_profile_id": profile})),
                expected_user.map(|_| 4 * 1024 * 1024),
            )
            .await?;
        // Never interpret a malformed scoped response as an explicit empty snapshot:
        // the GPUI caller replaces durable local collections only for a valid payload.
        if expected_user.is_some() {
            let row = match value {
                Value::Null => return Ok(None),
                Value::Array(rows) if rows.is_empty() => return Ok(None),
                Value::Array(mut rows) if rows.len() == 1 => rows.pop().expect("single row"),
                row @ Value::Object(_) => row,
                _ => return Err(AuthError::InvalidResponse),
            };
            return match row.get("collections_json") {
                Some(Value::Null) => Ok(None),
                Some(snapshot @ Value::Array(_)) => Ok(Some(snapshot.clone())),
                _ => Err(AuthError::InvalidResponse),
            };
        }
        let rows = match value {
            Value::Array(rows) => rows,
            Value::Null => Vec::new(),
            other => vec![other],
        };
        Ok(rows
            .into_iter()
            .next()
            .map(|row| row.get("collections_json").cloned().unwrap_or_else(|| json!([]))))
    }

    /// `sync_push_collections` (`CollectionSyncService.pushToServer`).
    pub async fn push_collections(&self, profile: i32, collections_json: &Value) -> Result<(), AuthError> {
        self.push_collections_for(None, profile, collections_json).await
    }

    /// Bind the authentication token to the account that confirmed a collection push.
    pub async fn push_collections_for(
        &self,
        expected_user: Option<&str>,
        profile: i32,
        collections_json: &Value,
    ) -> Result<(), AuthError> {
        self.authorized_for_bounded(
            expected_user,
            reqwest::Method::POST,
            "rpc/sync_push_collections",
            Some(
                json!({"p_profile_id":profile,"p_collections_json":collections_json,
                "p_origin_client_id":self.origin().await?}),
            ),
            expected_user.map(|_| 4 * 1024 * 1024),
        )
        .await
        .map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn collection_rpc_stays_pinned_to_the_confirmed_account_and_profile() {
        use std::{
            io::{BufRead, BufReader, Read, Write},
            net::TcpListener,
            time::{Duration, Instant},
        };
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let registration = std::thread::spawn(move || {
            for (i, (push, huge)) in [
                (false, false),
                (true, false),
                (false, true),
                (false, false),
                (false, false),
            ]
            .into_iter()
            .enumerate()
            {
                let deadline = Instant::now() + Duration::from_secs(8);
                let mut stream = loop {
                    match listener.accept() {
                        Ok((c, _)) => break c,
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline => {
                            std::thread::sleep(Duration::from_millis(5))
                        }
                        Err(e) => panic!("missing synthetic cloud collection request: {e}"),
                    }
                };
                // On Windows it does not wait either, like the listener it came from.
                stream.set_nonblocking(false).unwrap();
                stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
                let mut reader = BufReader::new(&stream);
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                assert!(line.starts_with(if push {
                    "POST /rest/v1/rpc/sync_push_collections "
                } else {
                    "POST /rest/v1/rpc/sync_pull_collections "
                }));
                let mut length = 0;
                let mut checked_token = false;
                loop {
                    line.clear();
                    if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                        break;
                    }
                    let lower = line.to_ascii_lowercase();
                    if let Some(size) = lower.strip_prefix("content-length:") {
                        length = size.trim().parse::<usize>().unwrap()
                    }
                    if lower.trim() == "authorization: bearer fixture-auth-token" {
                        checked_token = true;
                    }
                }
                assert!(checked_token);
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                let body: Value = serde_json::from_slice(&body).unwrap();
                assert_eq!(body["p_profile_id"], 2);
                if push {
                    assert_eq!(body["p_collections_json"][0]["id"], "stable-id");
                }
                if huge {
                    stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 4194305\r\nConnection: close\r\n\r\n").unwrap();
                    continue;
                }
                let result = match i {
                    0 => r#"[{"collections_json":[{"id":"stable-id","title":"Fixture"}]}]"#,
                    1 => "null",
                    3 => r#"[{"unexpected_payload":[] }]"#,
                    4 => r#"[{"collections_json":null}]"#,
                    _ => unreachable!(),
                };
                write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{result}",result.len()).unwrap();
            }
        });
        let db = Database::open_in_memory().unwrap();
        let account = Accounts::new(&base, "fixture-key", db).unwrap();
        account.state.lock().await.current = Some((
            crate::User {
                id: "first".into(),
                email: None,
                is_anonymous: false,
            },
            "fixture-auth-token".into(),
        ));
        // Wrong-account requests are stopped before network I/O; the fake server only accepts requests for the matching account.
        assert!(matches!(
            account.pull_collections_for(Some("second"), 2).await,
            Err(AuthError::Expired)
        ));
        let found = account
            .pull_collections_for(Some("first"), 2)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(found[0]["id"], "stable-id");
        account
            .push_collections_for(Some("first"), 2, &found)
            .await
            .unwrap();
        assert!(matches!(
            account.pull_collections_for(Some("first"), 2).await,
            Err(AuthError::InvalidResponse)
        ));
        assert!(matches!(
            account.pull_collections_for(Some("first"), 2).await,
            Err(AuthError::InvalidResponse)
        ));
        assert_eq!(
            account.pull_collections_for(Some("first"), 2).await.unwrap(),
            None
        );
        registration.join().unwrap();
    }

    #[test]
    fn library_rows_round_trip_the_upstream_fields() {
        let row: LibrarySyncItem = serde_json::from_value(json!({
            "event_id": 4, "operation": "upsert", "content_id": "tt1", "content_type": "movie",
            "name": "Film", "poster_shape": "landscape", "background": "b", "imdb_rating": 7.0,
            "genres": ["Drama"], "added_at": 12
        }))
        .unwrap();
        let item = row.into_item();
        assert_eq!(item.banner.as_deref(), Some("b"));
        assert_eq!(item.imdb_rating.as_deref(), Some("7.0"));
        assert_eq!(item.poster_shape, PosterShape::Landscape);
        assert_eq!(item.saved_at_epoch_ms, 12);
        let out = serde_json::to_value(LibrarySyncItem::from_item(&item)).unwrap();
        assert_eq!(out["poster_shape"], "LANDSCAPE");
        assert_eq!(out["imdb_rating"], 7.0);
        assert!(out.get("event_id").is_none() && out.get("operation").is_none());
    }

    #[test]
    fn home_catalog_json_merges_and_keeps_missing_flags() {
        let merged = merge_home_catalog_json(Some(&json!({"other": 1, "items": []})), &json!({"items": [1]}));
        assert_eq!(merged, json!({"other": 1, "items": [1]}));
        let local = HomeCatalogSettings {
            show_catalog_type: false,
            hide_unreleased_content: true,
            ..HomeCatalogSettings::default()
        };
        let payload = decode_home_catalog_payload(&json!({"items": []}), &local).unwrap();
        assert!(!payload.show_catalog_type && payload.hide_unreleased_content);
        assert_eq!(
            scalar_i64(&json!([{"sync_get_library_delta_cursor": 9}])).unwrap(),
            9
        );
    }
}

/// `WatchProgressSyncEntry` / `WatchProgressDeltaSyncEntry`.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
struct WatchProgressSyncEntry {
    #[serde(skip_serializing)]
    event_id: i64,
    #[serde(skip_serializing)]
    operation: String,
    content_id: String,
    content_type: String,
    video_id: String,
    season: Option<i32>,
    episode: Option<i32>,
    position: i64,
    duration: i64,
    last_watched: i64,
    progress_key: String,
}

impl WatchProgressSyncEntry {
    fn into_record(self) -> ProgressSyncRecord {
        ProgressSyncRecord {
            content_id: self.content_id,
            content_type: self.content_type,
            video_id: self.video_id,
            season: self.season,
            episode: self.episode,
            position: self.position,
            duration: self.duration,
            last_watched: self.last_watched,
            progress_key: self.progress_key,
        }
    }

    fn into_event(self) -> ProgressDeltaEvent {
        ProgressDeltaEvent {
            event_id: self.event_id,
            operation: self.operation,
            progress_key: self.progress_key,
            content_id: self.content_id,
            content_type: self.content_type,
            video_id: self.video_id,
            season: self.season,
            episode: self.episode,
            position: self.position,
            duration: self.duration,
            last_watched: self.last_watched,
        }
    }

    fn from_record(record: &ProgressSyncRecord) -> Self {
        Self {
            content_id: record.content_id.clone(),
            content_type: record.content_type.clone(),
            video_id: record.video_id.clone(),
            season: record.season,
            episode: record.episode,
            position: record.position,
            duration: record.duration,
            last_watched: record.last_watched,
            progress_key: record.progress_key.clone(),
            ..Self::default()
        }
    }
}

/// `SupabaseProgressSyncAdapter`.
impl Accounts {
    /// `sync_get_watch_progress_delta_cursor`.
    pub async fn watch_progress_delta_cursor(&self, profile: i32) -> Result<i64, AuthError> {
        scalar_i64(
            &self
                .rpc(
                    "sync_get_watch_progress_delta_cursor",
                    json!({ "p_profile_id": profile }),
                )
                .await?,
        )
    }

    /// `sync_pull_watch_progress`: the whole snapshot.
    pub async fn pull_watch_progress(&self, profile: i32) -> Result<Vec<ProgressSyncRecord>, AuthError> {
        let rows: Vec<WatchProgressSyncEntry> = decode(
            self.rpc("sync_pull_watch_progress", json!({ "p_profile_id": profile }))
                .await?,
        )?;
        Ok(rows
            .into_iter()
            .map(WatchProgressSyncEntry::into_record)
            .collect())
    }

    /// Fetch playback progress for an explicit registered identity without changing cloud state.
    /// The frontend must supply the currently unlocked profile and use a revocable local handle.
    pub async fn pull_watch_progress_for(
        &self,
        user: &super::User,
        profile: i32,
    ) -> Result<Vec<ProgressSyncRecord>, AuthError> {
        if profile < 1 || user.is_anonymous || self.current_user().await.as_ref() != Some(user) {
            return Err(AuthError::Expired);
        }
        let value = self
            .authorized_for_bounded(
                Some(&user.id),
                reqwest::Method::POST,
                "rpc/sync_pull_watch_progress",
                Some(json!({ "p_profile_id": profile })),
                Some(2 * 1024 * 1024),
            )
            .await?;
        if self.current_user().await.as_ref() != Some(user) {
            return Err(AuthError::Expired);
        }
        let rows: Vec<WatchProgressSyncEntry> = decode(value)?;
        if rows.len() > 5_000 {
            return Err(AuthError::InvalidResponse);
        }
        Ok(rows
            .into_iter()
            .map(WatchProgressSyncEntry::into_record)
            .collect())
    }

    /// `sync_pull_watch_progress_delta`.
    pub async fn pull_watch_progress_delta(
        &self,
        profile: i32,
        since_event_id: i64,
        limit: usize,
    ) -> Result<Vec<ProgressDeltaEvent>, AuthError> {
        let rows: Vec<WatchProgressSyncEntry> = decode(
            self.rpc(
                "sync_pull_watch_progress_delta",
                json!({ "p_profile_id": profile, "p_since_event_id": since_event_id, "p_limit": limit }),
            )
            .await?,
        )?;
        Ok(rows.into_iter().map(WatchProgressSyncEntry::into_event).collect())
    }

    /// `sync_push_watch_progress`.
    pub async fn push_watch_progress(
        &self,
        profile: i32,
        records: &[ProgressSyncRecord],
    ) -> Result<(), AuthError> {
        let entries: Vec<WatchProgressSyncEntry> =
            records.iter().map(WatchProgressSyncEntry::from_record).collect();
        self.rpc(
            "sync_push_watch_progress",
            json!({ "p_profile_id": profile, "p_entries": entries, "p_origin_client_id": self.origin().await? }),
        )
        .await
        .map(|_| ())
    }

    /// `sync_delete_watch_progress`.
    pub async fn delete_watch_progress(&self, profile: i32, keys: &[String]) -> Result<(), AuthError> {
        self.rpc(
            "sync_delete_watch_progress",
            json!({ "p_profile_id": profile, "p_keys": keys, "p_origin_client_id": self.origin().await? }),
        )
        .await
        .map(|_| ())
    }
}

/// `WatchedSyncItem` / `WatchedDeltaSyncItem`.
#[derive(Debug, Clone, Deserialize, Serialize)]
struct WatchedSyncItem {
    #[serde(default, skip_serializing)]
    event_id: i64,
    #[serde(default, skip_serializing)]
    operation: String,
    content_id: String,
    content_type: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    season: Option<i32>,
    #[serde(default)]
    episode: Option<i32>,
    #[serde(default)]
    watched_at: i64,
}

impl WatchedSyncItem {
    fn into_record(self) -> WatchedSyncRecord {
        WatchedSyncRecord {
            content_id: self.content_id,
            content_type: self.content_type,
            title: self.title,
            season: self.season,
            episode: self.episode,
            watched_at: self.watched_at,
        }
    }

    fn into_event(self) -> WatchedDeltaEvent {
        WatchedDeltaEvent {
            event_id: self.event_id,
            operation: self.operation,
            content_id: self.content_id,
            content_type: self.content_type,
            title: self.title,
            season: self.season,
            episode: self.episode,
            watched_at: self.watched_at,
        }
    }

    fn from_record(record: &WatchedSyncRecord) -> Self {
        Self {
            event_id: 0,
            operation: String::new(),
            content_id: record.content_id.clone(),
            content_type: record.content_type.clone(),
            title: record.title.clone(),
            season: record.season,
            episode: record.episode,
            watched_at: record.watched_at,
        }
    }
}

/// `SupabaseWatchedSyncAdapter`.
impl Accounts {
    /// `sync_get_watched_items_delta_cursor`.
    pub async fn watched_delta_cursor(&self, profile: i32) -> Result<i64, AuthError> {
        scalar_i64(
            &self
                .rpc(
                    "sync_get_watched_items_delta_cursor",
                    json!({ "p_profile_id": profile }),
                )
                .await?,
        )
    }

    /// `sync_pull_watched_items`: every page, while a page comes back full.
    pub async fn pull_watched(
        &self,
        profile: i32,
        page_size: usize,
    ) -> Result<Vec<WatchedSyncRecord>, AuthError> {
        let mut records = Vec::new();
        let mut page = 1;
        loop {
            let rows: Vec<WatchedSyncItem> = decode(
                self.rpc(
                    "sync_pull_watched_items",
                    json!({ "p_profile_id": profile, "p_page": page, "p_page_size": page_size }),
                )
                .await?,
            )?;
            let full = rows.len() >= page_size;
            records.extend(rows.into_iter().map(WatchedSyncItem::into_record));
            if !full {
                break;
            }
            page += 1;
        }
        Ok(records)
    }

    /// `sync_pull_watched_items_delta`.
    pub async fn pull_watched_delta(
        &self,
        profile: i32,
        since_event_id: i64,
        limit: usize,
    ) -> Result<Vec<WatchedDeltaEvent>, AuthError> {
        let rows: Vec<WatchedSyncItem> = decode(
            self.rpc(
                "sync_pull_watched_items_delta",
                json!({ "p_profile_id": profile, "p_since_event_id": since_event_id, "p_limit": limit }),
            )
            .await?,
        )?;
        Ok(rows.into_iter().map(WatchedSyncItem::into_event).collect())
    }

    /// `sync_push_watched_items`.
    pub async fn push_watched(&self, profile: i32, records: &[WatchedSyncRecord]) -> Result<(), AuthError> {
        let items: Vec<WatchedSyncItem> = records.iter().map(WatchedSyncItem::from_record).collect();
        self.rpc(
            "sync_push_watched_items",
            json!({ "p_profile_id": profile, "p_items": items, "p_origin_client_id": self.origin().await? }),
        )
        .await
        .map(|_| ())
    }

    /// `sync_delete_watched_items`.
    pub async fn delete_watched(&self, profile: i32, keys: &[WatchedDeleteKey]) -> Result<(), AuthError> {
        let keys: Vec<Value> = keys
            .iter()
            .map(|key| json!({ "content_id": key.content_id, "season": key.season, "episode": key.episode }))
            .collect();
        self.rpc(
            "sync_delete_watched_items",
            json!({ "p_profile_id": profile, "p_keys": keys, "p_origin_client_id": self.origin().await? }),
        )
        .await
        .map(|_| ())
    }
}
