//! `SimklSyncRemote.kt`, `SimklSyncEngine.kt` and `SimklPlaybackMerge.kt` at `upstream/Dev` @
//! `3bc13a527`: the first full download, the incremental sync driven by `/sync/activities`, the
//! removal reconciliation and the playback merge that keeps the app's own newer rows.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::Arc;

use indexmap::IndexMap;
use serde_json::Value;

use super::api::{SimklApiClient, SimklApiError, SimklApiRequest, SimklHttpEngine, SimklHttpMethod};
use super::models::{
    SimklActivities, SimklActivityDomain, SimklAllItemsResponse, SimklAnimeIdPreference, SimklLibraryEntry,
    SimklMediaType, SimklPlaybackSession, SimklSyncSnapshot,
};
use super::projections::parse_simkl_utc_epoch_ms;
use super::rewatch::{ALLOW_REWATCH_QUERY, is_rewatch_plan_eligible};
use super::rewatch_runs::{derive_rewatch_runs, merge_rewatch_sessions};
use crate::rewatch::RewatchRunPosition;
use crate::tracking::SimklRewatchMode;

/// A sync failure: an API error, an undecodable body, or a changed account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SimklSyncError {
    Api(SimklApiError),
    Decoding(String),
}

impl SimklSyncError {
    pub fn is_cancelled(&self) -> bool {
        matches!(self, Self::Api(error) if error.is_cancelled())
    }
}

impl std::fmt::Display for SimklSyncError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Api(error) => write!(f, "{error}"),
            Self::Decoding(message) => f.write_str(message),
        }
    }
}

impl From<SimklApiError> for SimklSyncError {
    fn from(error: SimklApiError) -> Self {
        Self::Api(error)
    }
}

/// `SimklAllItemsRequest`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SimklAllItemsRequest {
    Bootstrap(SimklMediaType),
    Changes { date_from: String },
    CurrentIds,
}

/// `SimklSyncRemote`.
pub trait SimklSyncRemote: Send + Sync {
    fn fetch_activities(&self) -> impl Future<Output = Result<SimklActivities, SimklSyncError>> + Send;
    fn fetch_all_items(
        &self,
        request: SimklAllItemsRequest,
    ) -> impl Future<Output = Result<SimklAllItemsResponse, SimklSyncError>> + Send;
    fn fetch_playback(
        &self,
    ) -> impl Future<Output = Result<Vec<SimklPlaybackSession>, SimklSyncError>> + Send;
    /// `fetchRewatchSessions`: the sessions of the shows and the anime, apart from the library read
    /// so that no session replaces its canonical row. `date_from` pairs the read with the sync
    /// watermark: only the changed items come back. `None` reads every item.
    fn fetch_rewatch_sessions(
        &self,
        date_from: Option<&str>,
    ) -> impl Future<Output = Result<Vec<SimklLibraryEntry>, SimklSyncError>> + Send;
}

/// `REWATCH_SESSION_TYPES`: a movie session has no episodes, so it never becomes a run.
const REWATCH_SESSION_TYPES: [SimklMediaType; 2] = [SimklMediaType::Shows, SimklMediaType::Anime];

/// The rewatch settings a sync reads at the moment it needs them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RewatchSettings {
    pub mode: SimklRewatchMode,
    /// The plan of the account, `None` while it was never read.
    pub account_type: Option<String>,
}

fn decode<T: serde::de::DeserializeOwned>(body: &str) -> Result<T, SimklSyncError> {
    serde_json::from_str(body).map_err(|error| SimklSyncError::Decoding(error.to_string()))
}

/// `decodeAllItems`: `null` and `[]` are an empty answer.
pub fn decode_all_items(body: &str) -> Result<SimklAllItemsResponse, SimklSyncError> {
    let element: Value = decode(body)?;
    match &element {
        Value::Null => Ok(SimklAllItemsResponse::default()),
        Value::Array(items) if items.is_empty() => Ok(SimklAllItemsResponse::default()),
        _ => serde_json::from_value(element).map_err(|error| SimklSyncError::Decoding(error.to_string())),
    }
}

/// `SimklApiSyncRemote`.
pub struct SimklApiSyncRemote<E> {
    client: Arc<SimklApiClient<E>>,
}

impl<E> SimklApiSyncRemote<E> {
    pub fn new(client: Arc<SimklApiClient<E>>) -> Self {
        Self { client }
    }
}

const FULL_QUERY: [(&str, &str); 5] = [
    ("extended", "full_anime_seasons"),
    ("episode_watched_at", "yes"),
    ("episode_tvdb_id", "yes"),
    ("include_all_episodes", "yes"),
    ("language", "en"),
];

impl<E: SimklHttpEngine> SimklSyncRemote for SimklApiSyncRemote<E> {
    async fn fetch_activities(&self) -> Result<SimklActivities, SimklSyncError> {
        let response = self
            .client
            .execute(&SimklApiRequest::new(SimklHttpMethod::Get, "/sync/activities"))
            .await?;
        decode(&response.body)
    }

    async fn fetch_all_items(
        &self,
        request: SimklAllItemsRequest,
    ) -> Result<SimklAllItemsResponse, SimklSyncError> {
        let path = match &request {
            SimklAllItemsRequest::Bootstrap(kind) => format!("/sync/all-items/{}", kind.api_value()),
            _ => "/sync/all-items".to_string(),
        };
        let pairs = |pairs: &[(&str, &str)]| -> Vec<(String, String)> {
            pairs
                .iter()
                .map(|(key, value)| (key.to_string(), value.to_string()))
                .collect()
        };
        let query = match &request {
            SimklAllItemsRequest::Bootstrap(_) => pairs(&FULL_QUERY),
            SimklAllItemsRequest::Changes { date_from } => {
                let mut query = vec![("date_from".to_string(), date_from.clone())];
                query.extend(pairs(&FULL_QUERY));
                query
            }
            SimklAllItemsRequest::CurrentIds => pairs(&[("extended", "simkl_ids_only")]),
        };
        let mut api_request = SimklApiRequest::new(SimklHttpMethod::Get, path);
        api_request.query = query;
        let response = self.client.execute(&api_request).await?;
        decode_all_items(&response.body)
    }

    async fn fetch_playback(&self) -> Result<Vec<SimklPlaybackSession>, SimklSyncError> {
        let response = self
            .client
            .execute(&SimklApiRequest::new(SimklHttpMethod::Get, "/sync/playback"))
            .await?;
        decode(&response.body)
    }

    async fn fetch_rewatch_sessions(
        &self,
        date_from: Option<&str>,
    ) -> Result<Vec<SimklLibraryEntry>, SimklSyncError> {
        let mut sessions = Vec::new();
        for kind in REWATCH_SESSION_TYPES {
            let mut request = SimklApiRequest::new(
                SimklHttpMethod::Get,
                format!("/sync/all-items/{}", kind.api_value()),
            );
            request.query = [
                Some(("extended", "full_anime_seasons")),
                Some(("episode_tvdb_id", "yes")),
                Some(ALLOW_REWATCH_QUERY),
                Some(("episode_watched_at", "yes")),
                Some(("language", "en")),
                date_from.map(|value| ("date_from", value)),
            ]
            .into_iter()
            .flatten()
            .map(|(key, value)| (key.to_owned(), value.to_owned()))
            .collect();
            let response = self.client.execute(&request).await?;
            sessions.extend(decode_all_items(&response.body)?.entries_for(kind));
        }
        Ok(sessions)
    }
}

/// `SimklSyncEngine.synchronize`.
pub async fn synchronize<R: SimklSyncRemote>(
    remote: &R,
    current: &SimklSyncSnapshot,
    preference: SimklAnimeIdPreference,
    rewatch: &(dyn Fn() -> RewatchSettings + Send + Sync),
    force_rewatch_read: bool,
    now: &(dyn Fn() -> i64 + Send + Sync),
) -> Result<SimklSyncSnapshot, SimklSyncError> {
    if !current.is_initialized {
        return initial_sync(remote, preference, rewatch, now).await;
    }
    let activities = remote.fetch_activities().await?;
    if activities.all == current.watermark && !force_rewatch_read && current.rewatch_sessions_complete {
        return Ok(SimklSyncSnapshot {
            activities: Some(activities),
            last_checked_at_epoch_ms: Some(now()),
            ..current.clone()
        });
    }
    let Some(watermark) = current.watermark.clone() else {
        return initial_sync(remote, preference, rewatch, now).await;
    };
    let mut entries = current.entries.clone();
    if has_all_items_activity_changed(current.activities.as_ref(), &activities) {
        let delta = remote
            .fetch_all_items(SimklAllItemsRequest::Changes { date_from: watermark })
            .await?;
        entries = merge_delta(&entries, &delta);
    }
    if has_removal_activity_changed(current.activities.as_ref(), &activities) {
        let authoritative = remote.fetch_all_items(SimklAllItemsRequest::CurrentIds).await?;
        entries = reconcile_removed_entries(&entries, &authoritative);
    }
    let playback = if has_playback_activity_changed(current.activities.as_ref(), &activities) {
        merge_fetched_playback(remote.fetch_playback().await?, &current.playback)
    } else {
        current.playback.clone()
    };
    let now = now();
    let sessions = if force_rewatch_read
        || !current.rewatch_sessions_complete
        || has_rewatch_activity_changed(current.activities.as_ref(), &activities)
    {
        read_rewatch_runs(remote, Some(current), preference, rewatch()).await
    } else {
        RewatchRead::kept(Some(current))
    };
    Ok(SimklSyncSnapshot {
        watermark: activities.all.clone(),
        activities: Some(activities),
        entries,
        playback,
        rewatch_runs: sessions.runs,
        rewatch_sessions: sessions.sessions,
        rewatch_sessions_complete: sessions.complete,
        last_synced_at_epoch_ms: Some(now),
        last_checked_at_epoch_ms: Some(now),
        ..current.clone()
    }
    .reconcile_watched_playback(preference))
}

/// `SimklRewatchRead`: the runs and the sessions they were derived from.
struct RewatchRead {
    runs: Vec<RewatchRunPosition>,
    sessions: Vec<SimklLibraryEntry>,
    complete: bool,
}

impl RewatchRead {
    /// What the snapshot holds already.
    fn kept(current: Option<&SimklSyncSnapshot>) -> Self {
        Self {
            runs: current
                .map(|snapshot| snapshot.rewatch_runs.clone())
                .unwrap_or_default(),
            sessions: current
                .map(|snapshot| snapshot.rewatch_sessions.clone())
                .unwrap_or_default(),
            complete: current.is_some_and(|snapshot| snapshot.rewatch_sessions_complete),
        }
    }
}

/// `readRewatchRuns`: the sessions of the account and their runs. Nothing is read while rewatches are
/// off or the plan cannot hold them: the runs go, the sessions stay for when they are turned on
/// again. A failed read keeps what the last one found, and the next one starts over.
async fn read_rewatch_runs<R: SimklSyncRemote>(
    remote: &R,
    current: Option<&SimklSyncSnapshot>,
    preference: SimklAnimeIdPreference,
    settings: RewatchSettings,
) -> RewatchRead {
    let kept = RewatchRead::kept(current);
    let account_type = settings.account_type.as_deref();
    if settings.mode == SimklRewatchMode::Off || !is_rewatch_plan_eligible(account_type) {
        let holds_no_sessions = settings.mode == SimklRewatchMode::Off || account_type.is_some();
        return RewatchRead {
            runs: if holds_no_sessions { Vec::new() } else { kept.runs },
            ..kept
        };
    }
    // Only a completed read may be continued as a delta.
    let date_from = current
        .filter(|snapshot| snapshot.rewatch_sessions_complete)
        .and_then(|snapshot| snapshot.watermark.as_deref());
    match remote.fetch_rewatch_sessions(date_from).await {
        Ok(read) => {
            let sessions = merge_rewatch_sessions(&read, &kept.sessions);
            RewatchRead {
                runs: derive_rewatch_runs(&sessions, true, preference),
                sessions,
                complete: true,
            }
        }
        Err(error) => {
            log::warn!("Simkl rewatch sessions could not be read: {error}");
            RewatchRead {
                complete: false,
                ..kept
            }
        }
    }
}

/// `initialSync`: the watermark, every type, then playback. The watermark comes first, so what
/// changes during the download is in the next delta.
async fn initial_sync<R: SimklSyncRemote>(
    remote: &R,
    preference: SimklAnimeIdPreference,
    rewatch: &(dyn Fn() -> RewatchSettings + Send + Sync),
    now: &(dyn Fn() -> i64 + Send + Sync),
) -> Result<SimklSyncSnapshot, SimklSyncError> {
    let activities = remote.fetch_activities().await?;
    let mut entries: Vec<SimklLibraryEntry> = Vec::new();
    for kind in SimklMediaType::ALL {
        entries.extend(
            remote
                .fetch_all_items(SimklAllItemsRequest::Bootstrap(kind))
                .await?
                .entries_for(kind),
        );
    }
    let playback = remote.fetch_playback().await?;
    let now = now();
    let sessions = read_rewatch_runs(remote, None, preference, rewatch()).await;
    // `distinctBy(stableKey)`: the first of each key; all entries without a key count as one.
    let mut seen: HashSet<Option<String>> = HashSet::new();
    entries.retain(|entry| seen.insert(entry.stable_key()));
    Ok(SimklSyncSnapshot {
        is_initialized: true,
        watermark: activities.all.clone(),
        activities: Some(activities),
        entries,
        playback,
        rewatch_runs: sessions.runs,
        rewatch_sessions: sessions.sessions,
        rewatch_sessions_complete: sessions.complete,
        last_synced_at_epoch_ms: Some(now),
        last_checked_at_epoch_ms: Some(now),
    }
    .reconcile_watched_playback(preference))
}

/// `simklEntryComparator`: type, lowercase title, stable key.
fn compare_entries(left: &SimklLibraryEntry, right: &SimklLibraryEntry) -> Ordering {
    let title = |entry: &SimklLibraryEntry| {
        entry
            .media()
            .and_then(|media| media.title.clone())
            .unwrap_or_default()
            .to_lowercase()
    };
    left.media_type
        .cmp(&right.media_type)
        .then_with(|| title(left).cmp(&title(right)))
        .then_with(|| {
            left.stable_key()
                .unwrap_or_default()
                .cmp(&right.stable_key().unwrap_or_default())
        })
}

/// `mergeDelta`: the delta replaces entries by stable key; entries without one are dropped. An entry
/// that comes back under a new key also replaces the one held under the old key.
pub fn merge_delta(current: &[SimklLibraryEntry], delta: &SimklAllItemsResponse) -> Vec<SimklLibraryEntry> {
    let mut merged: IndexMap<String, SimklLibraryEntry> = current
        .iter()
        .filter_map(|entry| entry.stable_key().map(|key| (key, entry.clone())))
        .collect();
    for kind in delta.present_types() {
        for entry in delta.entries_for(kind) {
            if let Some(key) = entry.stable_key() {
                merged.insert(key, entry);
            }
        }
    }
    for kind in delta.present_types() {
        for changed in delta.entries_for(kind) {
            let changed_key = changed.stable_key();
            if let Some(media) = changed.media() {
                merged.retain(|key, entry| {
                    changed_key.as_ref() == Some(key)
                        || entry.media_type != kind
                        || !entry.media().is_some_and(|held| held.matches_target(media))
                });
            }
        }
    }
    let mut entries: Vec<SimklLibraryEntry> = merged.into_values().collect();
    entries.sort_by(compare_entries);
    entries
}

/// `reconcileRemovedEntries`: only entries Simkl still lists stay.
pub fn reconcile_removed_entries(
    current: &[SimklLibraryEntry],
    authoritative: &SimklAllItemsResponse,
) -> Vec<SimklLibraryEntry> {
    let allowed: HashSet<String> = SimklMediaType::ALL
        .into_iter()
        .flat_map(|kind| authoritative.entries_for(kind))
        .filter_map(|entry| entry.stable_key())
        .collect();
    let mut entries: Vec<SimklLibraryEntry> = current
        .iter()
        .filter(|entry| entry.stable_key().is_some_and(|key| allowed.contains(&key)))
        .cloned()
        .collect();
    entries.sort_by(compare_entries);
    entries
}

fn domain_changed(previous: &SimklActivityDomain, current: &SimklActivityDomain) -> bool {
    current.rated_at != previous.rated_at
        || current.plantowatch != previous.plantowatch
        || current.watching != previous.watching
        || current.completed != previous.completed
        || current.hold != previous.hold
        || current.dropped != previous.dropped
}

fn has_all_items_activity_changed(previous: Option<&SimklActivities>, current: &SimklActivities) -> bool {
    let Some(previous) = previous else {
        return true;
    };
    SimklMediaType::ALL
        .into_iter()
        .any(|kind| domain_changed(previous.domain(kind), current.domain(kind)))
}

fn has_removal_activity_changed(previous: Option<&SimklActivities>, current: &SimklActivities) -> bool {
    previous.is_none_or(|previous| {
        SimklMediaType::ALL
            .into_iter()
            .any(|kind| previous.domain(kind).removed_from_list != current.domain(kind).removed_from_list)
    })
}

/// `hasRewatchActivityChanged`.
fn has_rewatch_activity_changed(previous: Option<&SimklActivities>, current: &SimklActivities) -> bool {
    previous.is_none_or(|previous| previous.tv_shows != current.tv_shows || previous.anime != current.anime)
}

fn has_playback_activity_changed(previous: Option<&SimklActivities>, current: &SimklActivities) -> bool {
    previous.is_none_or(|previous| {
        SimklMediaType::ALL
            .into_iter()
            .any(|kind| previous.domain(kind).playback != current.domain(kind).playback)
    })
}

/// `playbackKey`: the title plus the episode.
fn playback_key(session: &SimklPlaybackSession) -> Option<String> {
    let media = session.media()?;
    let content_id = media
        .simkl_id_value()
        .or_else(|| media.id_value("imdb"))
        .or_else(|| media.id_value("tvdb"))
        .or_else(|| media.title.clone())?;
    let episode = session.episode.as_ref();
    let season = episode
        .and_then(|episode| episode.tvdb_season.or(episode.season))
        .unwrap_or(-1);
    let number = episode
        .and_then(|episode| episode.tvdb_number.or(episode.number))
        .unwrap_or(-1);
    Some(format!("{content_id}|{season}|{number}"))
}

fn played_at_epoch_ms(session: &SimklPlaybackSession) -> Option<i64> {
    parse_simkl_utc_epoch_ms(session.paused_at.as_deref().or(session.watched_at.as_deref()))
}

/// `mergeFetchedPlayback`: Simkl publishes a new position a moment after it answers a write, so
/// a held row newer than the fetched row of the same playback is kept; Simkl stays
/// authoritative for everything else.
pub fn merge_fetched_playback(
    fetched: Vec<SimklPlaybackSession>,
    held: &[SimklPlaybackSession],
) -> Vec<SimklPlaybackSession> {
    if held.is_empty() {
        return fetched;
    }
    let mut fetched_by_key: HashMap<String, &SimklPlaybackSession> = HashMap::new();
    for session in &fetched {
        if let Some(key) = playback_key(session) {
            fetched_by_key.insert(key, session);
        }
    }
    let kept: Vec<SimklPlaybackSession> = held
        .iter()
        .filter(|local| {
            let Some(incoming) = playback_key(local).and_then(|key| fetched_by_key.get(&key).copied()) else {
                return false;
            };
            played_at_epoch_ms(local).unwrap_or(0) > played_at_epoch_ms(incoming).unwrap_or(0)
        })
        .cloned()
        .collect();
    if kept.is_empty() {
        return fetched;
    }
    let kept_keys: HashSet<String> = kept.iter().filter_map(playback_key).collect();
    let mut merged: Vec<SimklPlaybackSession> = fetched
        .into_iter()
        .filter(|session| playback_key(session).is_none_or(|key| !kept_keys.contains(&key)))
        .collect();
    merged.extend(kept);
    merged
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use std::sync::Mutex;

    /// Queued answers per call; the requests are recorded.
    #[derive(Default)]
    pub struct TestRemote {
        pub activities: Mutex<Vec<SimklActivities>>,
        pub all_items: Mutex<Vec<SimklAllItemsResponse>>,
        pub playback: Mutex<Vec<Vec<SimklPlaybackSession>>>,
        /// The rewatch sessions read, `None` for a read that fails.
        pub sessions: Mutex<Vec<Option<Vec<SimklLibraryEntry>>>>,
        pub requests: Mutex<Vec<String>>,
        pub fail: Mutex<bool>,
    }

    impl TestRemote {
        fn record(&self, request: String) -> Result<(), SimklSyncError> {
            self.requests.lock().unwrap().push(request);
            if *self.fail.lock().unwrap() {
                return Err(SimklSyncError::Api(SimklApiError::Api {
                    status: Some(503),
                    error_code: None,
                    message: "Simkl request failed with HTTP 503".into(),
                }));
            }
            Ok(())
        }
    }

    impl SimklSyncRemote for TestRemote {
        async fn fetch_activities(&self) -> Result<SimklActivities, SimklSyncError> {
            self.record("activities".into())?;
            Ok(self.activities.lock().unwrap().remove(0))
        }

        async fn fetch_all_items(
            &self,
            request: SimklAllItemsRequest,
        ) -> Result<SimklAllItemsResponse, SimklSyncError> {
            self.record(format!("{request:?}"))?;
            let mut queue = self.all_items.lock().unwrap();
            Ok(if queue.is_empty() {
                SimklAllItemsResponse::default()
            } else {
                queue.remove(0)
            })
        }

        async fn fetch_rewatch_sessions(
            &self,
            date_from: Option<&str>,
        ) -> Result<Vec<SimklLibraryEntry>, SimklSyncError> {
            self.record(format!("sessions {}", date_from.unwrap_or("all")))?;
            let mut queue = self.sessions.lock().unwrap();
            if queue.is_empty() {
                return Ok(Vec::new());
            }
            queue
                .remove(0)
                .ok_or_else(|| SimklSyncError::Decoding("not readable".into()))
        }

        async fn fetch_playback(&self) -> Result<Vec<SimklPlaybackSession>, SimklSyncError> {
            self.record("playback".into())?;
            let mut queue = self.playback.lock().unwrap();
            Ok(if queue.is_empty() {
                Vec::new()
            } else {
                queue.remove(0)
            })
        }
    }

    pub fn activities(
        all: &str,
        playback: Option<&str>,
        removed: Option<&str>,
        watching: Option<&str>,
    ) -> SimklActivities {
        let mut activities = SimklActivities {
            all: Some(all.into()),
            ..SimklActivities::default()
        };
        activities.tv_shows.playback = playback.map(str::to_string);
        activities.tv_shows.removed_from_list = removed.map(str::to_string);
        activities.tv_shows.watching = watching.map(str::to_string);
        activities
    }
}

#[cfg(test)]
mod tests {
    use super::super::models::SimklListStatus;
    use super::super::projections::test_support::{entry, media};
    use super::test_support::*;
    use super::*;
    use serde_json::json;

    const IMDB: SimklAnimeIdPreference = SimklAnimeIdPreference::Imdb;

    fn now() -> i64 {
        5_000
    }

    /// Rewatches off, as every account starts.
    const OFF: fn() -> RewatchSettings = RewatchSettings::default;

    fn all_items(json: serde_json::Value) -> SimklAllItemsResponse {
        serde_json::from_value(json).unwrap()
    }

    #[test]
    fn empty_answers_decode_as_nothing() {
        assert_eq!(
            decode_all_items("null").unwrap(),
            SimklAllItemsResponse::default()
        );
        assert_eq!(decode_all_items("[]").unwrap(), SimklAllItemsResponse::default());
        assert!(decode_all_items("{\"shows\":5}").is_err());
    }

    #[tokio::test]
    async fn the_first_sync_reads_the_activities_and_then_every_type() {
        let remote = TestRemote::default();
        remote.all_items.lock().unwrap().extend([
            all_items(json!({"shows": [{"show": {"title": "B", "ids": {"simkl": 2}}}]})),
            all_items(json!({"movies": [{"movie": {"title": "A", "ids": {"simkl": 1}}}]})),
            all_items(json!({"anime": [{"show": {"title": "B", "ids": {"simkl": 2}}}]})),
        ]);
        remote
            .activities
            .lock()
            .unwrap()
            .push(activities("w1", None, None, None));
        let snapshot = synchronize(&remote, &SimklSyncSnapshot::default(), IMDB, &OFF, false, &now)
            .await
            .unwrap();
        assert!(snapshot.is_initialized);
        assert_eq!(snapshot.watermark.as_deref(), Some("w1"));
        assert_eq!(snapshot.entries.len(), 3);
        assert_eq!(snapshot.last_synced_at_epoch_ms, Some(5_000));
        assert_eq!(
            remote.requests.lock().unwrap().clone(),
            vec![
                "activities",
                "Bootstrap(Shows)",
                "Bootstrap(Movies)",
                "Bootstrap(Anime)",
                "playback"
            ]
        );
    }

    fn pro() -> RewatchSettings {
        RewatchSettings {
            mode: SimklRewatchMode::Automatic,
            account_type: Some("pro".into()),
        }
    }

    fn session(id: i64) -> SimklLibraryEntry {
        serde_json::from_value(json!({
            "mediaType": "shows",
            "last_watched_at": "2026-01-01T00:00:00Z",
            "show": {"ids": {"simkl": id, "imdb": format!("tt{id}")}},
            "seasons": [{"number": 1, "episodes": [{"number": 2, "watched_at": "2026-01-01T00:00:00Z"}]}],
            "is_rewatch": true,
            "rewatch_id": id,
            "rewatch_status": "active"
        }))
        .unwrap()
    }

    fn session_reads(remote: &TestRemote) -> Vec<String> {
        let requests = remote.requests.lock().unwrap();
        requests
            .iter()
            .filter(|request| request.starts_with("sessions"))
            .cloned()
            .collect()
    }

    /// The first read of the sessions is whole, the next ones pair with the watermark, and a failed
    /// read makes the next one whole again.
    #[tokio::test]
    async fn the_rewatch_sessions_are_read_with_the_watermark() {
        let remote = TestRemote::default();
        remote.activities.lock().unwrap().extend([
            activities("w1", None, None, None),
            activities("w1", None, None, None),
            activities("w2", Some("p2"), None, None),
            activities("w2", Some("p2"), None, None),
            activities("w2", Some("p2"), None, None),
        ]);
        remote.sessions.lock().unwrap().extend([
            Some(vec![session(1)]),
            None,
            Some(vec![session(1), session(2)]),
        ]);
        let mut snapshot = SimklSyncSnapshot::default();
        let mut runs = Vec::new();
        for force in [false, false, true, false, false] {
            snapshot = synchronize(&remote, &snapshot, IMDB, &pro, force, &now)
                .await
                .unwrap();
            runs.push((snapshot.rewatch_runs.len(), snapshot.rewatch_sessions_complete));
        }
        assert_eq!(runs, vec![(1, true), (1, true), (1, false), (2, true), (2, true)]);
        assert_eq!(
            session_reads(&remote),
            vec!["sessions all", "sessions w1", "sessions all"]
        );
        assert!(snapshot.entries.is_empty(), "no session replaces a library row");
    }

    #[tokio::test]
    async fn a_sync_with_rewatches_off_keeps_the_sessions_and_drops_the_runs() {
        let current = SimklSyncSnapshot {
            is_initialized: true,
            watermark: Some("w1".into()),
            rewatch_sessions: vec![session(7)],
            rewatch_runs: derive_rewatch_runs(&[session(7)], true, IMDB),
            ..SimklSyncSnapshot::default()
        };
        assert_eq!(current.rewatch_runs.len(), 1);
        let plan = |account_type: Option<&str>| RewatchSettings {
            account_type: account_type.map(str::to_owned),
            ..pro()
        };
        // A plan that was never read proves nothing, so its runs stay.
        for (settings, runs) in [(OFF(), 0), (plan(Some("free")), 0), (plan(None), 1)] {
            let remote = TestRemote::default();
            remote
                .activities
                .lock()
                .unwrap()
                .push(activities("w1", None, None, None));
            let rewatch = move || settings.clone();
            let synced = synchronize(&remote, &current, IMDB, &rewatch, false, &now)
                .await
                .unwrap();
            assert_eq!(synced.rewatch_runs.len(), runs);
            assert_eq!(synced.rewatch_sessions, current.rewatch_sessions);
            assert!(session_reads(&remote).is_empty());
        }
    }

    /// The read of the sessions is a `GET` per type, with `allow_rewatch` and the watermark.
    #[tokio::test]
    async fn the_session_read_asks_for_shows_and_anime() {
        use super::super::api::test_support::{Clock, StaticCredentials, TestEngine, client};
        let engine = TestEngine::default();
        let credentials = Arc::new(StaticCredentials::default());
        *credentials.token.lock().unwrap() = Some("token".into());
        let remote = SimklApiSyncRemote::new(Arc::new(client(&engine, &Clock::new(), credentials)));
        for _ in 0..4 {
            engine.reply(200, "null");
        }
        remote
            .fetch_rewatch_sessions(Some("2026-05-08T14:23:11Z"))
            .await
            .unwrap();
        remote.fetch_rewatch_sessions(None).await.unwrap();
        let sent = engine.sent();
        assert_eq!(sent.len(), 4);
        let expected = [
            ("/shows?", true),
            ("/anime?", true),
            ("/shows?", false),
            ("/anime?", false),
        ];
        for (request, (path, dated)) in sent.iter().zip(expected) {
            assert_eq!(request.method, "GET");
            assert!(request.url.contains(path), "{}", request.url);
            assert!(request.url.contains("allow_rewatch=yes"));
            assert_eq!(request.url.contains("date_from=2026-05-08T14%3A23%3A11Z"), dated);
            assert_eq!(request.url.contains("date_from="), dated);
        }
    }

    #[tokio::test]
    async fn an_unchanged_watermark_only_records_the_check() {
        let remote = TestRemote::default();
        remote
            .activities
            .lock()
            .unwrap()
            .push(activities("w1", None, None, None));
        let current = SimklSyncSnapshot {
            is_initialized: true,
            watermark: Some("w1".into()),
            last_synced_at_epoch_ms: Some(1),
            rewatch_sessions_complete: true,
            ..SimklSyncSnapshot::default()
        };
        let snapshot = synchronize(&remote, &current, IMDB, &OFF, false, &now)
            .await
            .unwrap();
        assert_eq!(snapshot.last_checked_at_epoch_ms, Some(5_000));
        assert_eq!(snapshot.last_synced_at_epoch_ms, Some(1));
        assert_eq!(remote.requests.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn changes_fetch_only_the_changed_buckets() {
        let remote = TestRemote::default();
        remote
            .activities
            .lock()
            .unwrap()
            .push(activities("w2", Some("p1"), Some("r2"), Some("x2")));
        remote.all_items.lock().unwrap().extend([
            all_items(
                json!({"shows": [{"status": "watching", "show": {"title": "New", "ids": {"simkl": 3}}}]}),
            ),
            all_items(json!({"shows": [{"show": {"ids": {"simkl": 3}}}]})),
        ]);
        let current = SimklSyncSnapshot {
            is_initialized: true,
            watermark: Some("w1".into()),
            activities: Some(activities("w1", Some("p1"), Some("r1"), Some("x1"))),
            entries: vec![entry(
                SimklMediaType::Shows,
                media("Old", json!({"simkl": 4})),
                Some(SimklListStatus::Watching),
            )],
            ..SimklSyncSnapshot::default()
        };
        let snapshot = synchronize(&remote, &current, IMDB, &OFF, false, &now)
            .await
            .unwrap();
        assert_eq!(snapshot.watermark.as_deref(), Some("w2"));
        assert_eq!(snapshot.entries.len(), 1);
        assert_eq!(snapshot.entries[0].stable_key().as_deref(), Some("shows:simkl:3"));
        assert_eq!(
            remote.requests.lock().unwrap().clone(),
            vec!["activities", "Changes { date_from: \"w1\" }", "CurrentIds"]
        );
    }

    #[test]
    fn delta_merges_by_stable_key_in_comparator_order() {
        let current = vec![
            entry(SimklMediaType::Movies, media("Zed", json!({"simkl": 1})), None),
            entry(SimklMediaType::Shows, media("beta", json!({"simkl": 2})), None),
        ];
        let delta = all_items(
            json!({"shows": [{"status": "completed", "show": {"title": "Alpha", "ids": {"simkl": 2}}}]}),
        );
        let merged = merge_delta(&current, &delta);
        let titles: Vec<&str> = merged
            .iter()
            .map(|entry| entry.media().unwrap().title.as_deref().unwrap())
            .collect();
        assert_eq!(titles, vec!["Alpha", "Zed"]);
        assert_eq!(merged[0].status, Some(SimklListStatus::Completed));
    }

    #[test]
    fn a_delta_drops_a_row_held_under_another_key() {
        let stale = entry(SimklMediaType::Shows, media("Old", json!({"tmdb": 555})), None);
        let delta =
            all_items(json!({"shows": [{"show": {"title": "New", "ids": {"simkl": 20, "tmdb": 555}}}]}));
        let merged = merge_delta(&[stale], &delta);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].stable_key().as_deref(), Some("shows:simkl:20"));
    }

    #[test]
    fn held_playback_wins_only_when_newer() {
        let session = |progress: f64, paused_at: &str| -> SimklPlaybackSession {
            serde_json::from_value(json!({
                "progress": progress,
                "paused_at": paused_at,
                "episode": {"season": 1, "number": 2},
                "show": {"ids": {"simkl": 9}}
            }))
            .unwrap()
        };
        let fetched = vec![session(88.0, "2024-01-01T00:00:00Z")];
        let held = vec![session(83.0, "2024-01-02T00:00:00Z")];
        let merged = merge_fetched_playback(fetched.clone(), &held);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].progress, 83.0);
        let older = vec![session(70.0, "2023-12-31T00:00:00Z")];
        assert_eq!(merge_fetched_playback(fetched.clone(), &older), fetched);
        assert!(merge_fetched_playback(Vec::new(), &held).is_empty());
    }
}
