//! Watched history rows as the cloud exchanges them (`SupabaseWatchedSyncAdapter`).
//!
//! The local model and its rules live in `nuvio-trackers`; these are the plain records the
//! sync RPCs read and write, so `nuvio-sync` needs nothing beyond `nuvio-core`.

/// `WatchedSyncItem`: a row of `sync_pull_watched_items` (and of a push).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WatchedSyncRecord {
    pub content_id: String,
    pub content_type: String,
    pub title: String,
    pub season: Option<i32>,
    pub episode: Option<i32>,
    pub watched_at: i64,
}

/// `WatchedDeltaEvent`: a row of `sync_pull_watched_items_delta`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WatchedDeltaEvent {
    pub event_id: i64,
    pub operation: String,
    pub content_id: String,
    pub content_type: String,
    pub title: String,
    pub season: Option<i32>,
    pub episode: Option<i32>,
    pub watched_at: i64,
}

/// `WatchedDeleteKey`: what `sync_delete_watched_items` matches on.
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct WatchedDeleteKey {
    pub content_id: String,
    pub season: Option<i32>,
    pub episode: Option<i32>,
}
