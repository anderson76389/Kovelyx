//! One profile's stored progress (`StoredWatchProgressPayload` via `WatchProgressCodec`) and the
//! local changes of `WatchProgressRepository`: playback upserts, removals, snapshot merges,
//! delta events and push acknowledgements.

use crate::identity::{
    freshness_cmp, newest_by_progress_key, reconcile_with_snapshot, resolve_identity_for_upsert,
    resolve_progress_for_video,
};
use crate::progress::{WatchProgressEntry, is_progress_complete};
use indexmap::IndexMap;
use nuvio_core::watch_progress::{ProgressDeltaEvent, ProgressSyncRecord};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};

/// `WATCH_PROGRESS_DELTA_PAGE_SIZE`.
pub const DELTA_PAGE_SIZE: usize = 900;
/// `WATCH_PROGRESS_REMOTE_WRITE_DEDUP_WINDOW_MS`.
pub const REMOTE_WRITE_DEDUP_WINDOW_MS: i64 = 5_000;
const OPERATION_UPSERT: &str = "upsert";
const OPERATION_DELETE: &str = "delete";

/// `StoredWatchProgressPayload`, with the upstream field names.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct StoredPayload {
    entries: Vec<WatchProgressEntry>,
    last_successful_push_epoch_ms: i64,
    delta_cursor_event_id: i64,
    delta_initialized: bool,
    dirty_progress_keys: BTreeSet<String>,
}

/// The stored progress of one profile.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WatchProgressState {
    entries: IndexMap<String, WatchProgressEntry>,
    dirty: BTreeSet<String>,
    pub last_successful_push_epoch_ms: i64,
    pub delta_cursor_event_id: i64,
    pub delta_initialized: bool,
}

/// What a playback upsert did.
#[derive(Debug, Clone, PartialEq)]
pub enum PlaybackUpsert {
    /// Stored (and marked dirty); push it when remote sync is on.
    Stored(Box<WatchProgressEntry>),
    /// A completion without a duration: the rows were cleared, as "Mark as watched" does.
    Cleared(Vec<WatchProgressEntry>),
}

/// `WatchProgressDeltaDecisionType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatchProgressDeltaDecisionType {
    Upsert,
    Delete,
    PreserveLocal,
    Ignore,
}

/// `WatchProgressDeltaDecision`.
#[derive(Debug, Clone, PartialEq)]
pub struct WatchProgressDeltaDecision {
    pub kind: WatchProgressDeltaDecisionType,
    pub updated: Option<WatchProgressEntry>,
    pub clears_dirty: bool,
}

impl WatchProgressDeltaDecision {
    fn of(kind: WatchProgressDeltaDecisionType) -> Self {
        Self {
            kind,
            updated: None,
            clears_dirty: false,
        }
    }
}

/// `WatchProgressDeltaApplyResult`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DeltaApplyResult {
    pub applied_upserts: usize,
    pub applied_deletes: usize,
    pub preserved_local: bool,
    pub changed: bool,
}

/// `ProgressSyncRecord.toWatchProgressEntry`: the server row over the cached local fields.
pub fn record_to_entry(
    record: &ProgressSyncRecord,
    cached: Option<&WatchProgressEntry>,
) -> WatchProgressEntry {
    let keep =
        |field: fn(&WatchProgressEntry) -> &Option<String>| cached.and_then(|entry| field(entry).clone());
    WatchProgressEntry {
        logo: keep(|entry| &entry.logo),
        poster: keep(|entry| &entry.poster),
        background: keep(|entry| &entry.background),
        season_number: record.season,
        episode_number: record.episode,
        episode_title: keep(|entry| &entry.episode_title),
        episode_thumbnail: keep(|entry| &entry.episode_thumbnail),
        last_position_ms: record.position,
        duration_ms: record.duration,
        last_updated_epoch_ms: record.last_watched,
        provider_name: keep(|entry| &entry.provider_name),
        provider_addon_id: keep(|entry| &entry.provider_addon_id),
        last_stream_title: keep(|entry| &entry.last_stream_title),
        last_stream_subtitle: keep(|entry| &entry.last_stream_subtitle),
        pause_description: keep(|entry| &entry.pause_description),
        last_source_url: keep(|entry| &entry.last_source_url),
        is_completed: is_progress_complete(record.position, record.duration, false, None),
        progress_key: Some(record.resolved_progress_key()),
        ..WatchProgressEntry::new(
            &record.content_type,
            &record.content_id,
            cached.map_or(record.content_type.as_str(), |entry| {
                entry.parent_meta_type.as_str()
            }),
            &record.video_id,
            cached
                .map(|entry| entry.title.as_str())
                .filter(|title| !title.trim().is_empty())
                .unwrap_or(record.content_id.as_str()),
        )
    }
}

/// The record a push sends for an entry (`WatchProgressSyncEntry`).
pub fn entry_to_record(entry: &WatchProgressEntry) -> ProgressSyncRecord {
    ProgressSyncRecord {
        content_id: entry.parent_meta_id.clone(),
        content_type: entry.content_type.clone(),
        video_id: entry.video_id.clone(),
        season: entry.season_number,
        episode: entry.episode_number,
        position: entry.last_position_ms,
        duration: entry.duration_ms,
        last_watched: entry.last_updated_epoch_ms,
        progress_key: entry.resolved_progress_key(),
    }
}

/// Newest remote row per key, the cached local fields filled in.
fn remote_by_key(
    server: &[ProgressSyncRecord],
    local: &IndexMap<String, WatchProgressEntry>,
) -> IndexMap<String, WatchProgressEntry> {
    let mut merged: IndexMap<String, WatchProgressEntry> = IndexMap::new();
    for record in server {
        let key = record.resolved_progress_key();
        let candidate = record_to_entry(record, local.get(&key));
        match merged.get(&key) {
            Some(existing) if !candidate.is_fresher_than(existing) => {}
            _ => {
                merged.insert(key, candidate);
            }
        }
    }
    merged
}

/// `mergeWatchProgressEntriesPreservingUnsynced`: the snapshot is authoritative except for
/// dirty local rows that are fresher than (or missing from) it.
pub fn merge_preserving_unsynced(
    server: &[ProgressSyncRecord],
    local: &[WatchProgressEntry],
    dirty: &BTreeSet<String>,
) -> IndexMap<String, WatchProgressEntry> {
    let reconciliation = reconcile_with_snapshot(server, local);
    let effective_dirty: BTreeSet<String> = dirty
        .iter()
        .map(|key| reconciliation.migrated_keys.get(key).unwrap_or(key).clone())
        .collect();
    let local_by_key = newest_by_progress_key(reconciliation.entries.iter());
    let mut merged = remote_by_key(server, &local_by_key);
    for (key, local_entry) in &local_by_key {
        if !effective_dirty.contains(key) {
            continue;
        }
        if merged
            .get(key)
            .is_none_or(|remote| local_entry.is_fresher_than(remote))
        {
            merged.insert(key.clone(), local_entry.clone());
        }
    }
    merged
}

/// `decideWatchProgressDeltaEvent`.
pub fn decide_delta_event(
    current: Option<&WatchProgressEntry>,
    event: &ProgressDeltaEvent,
    is_local_dirty: bool,
) -> WatchProgressDeltaDecision {
    use WatchProgressDeltaDecisionType as Kind;
    match event.operation.to_lowercase().as_str() {
        OPERATION_UPSERT => {
            if event.video_id.trim().is_empty() {
                return WatchProgressDeltaDecision::of(Kind::Ignore);
            }
            let updated = record_to_entry(&event.to_record(), current);
            match current {
                None => WatchProgressDeltaDecision {
                    kind: Kind::Upsert,
                    updated: Some(updated),
                    clears_dirty: true,
                },
                Some(current) if is_local_dirty && current.is_fresher_than(&updated) => {
                    WatchProgressDeltaDecision::of(Kind::PreserveLocal)
                }
                Some(current) if *current == updated => WatchProgressDeltaDecision {
                    kind: Kind::Ignore,
                    updated: None,
                    clears_dirty: true,
                },
                Some(_) => WatchProgressDeltaDecision {
                    kind: Kind::Upsert,
                    updated: Some(updated),
                    clears_dirty: true,
                },
            }
        }
        OPERATION_DELETE => match current {
            None => WatchProgressDeltaDecision::of(Kind::Ignore),
            Some(_) if is_local_dirty => WatchProgressDeltaDecision::of(Kind::PreserveLocal),
            Some(_) => WatchProgressDeltaDecision {
                kind: Kind::Delete,
                updated: None,
                clears_dirty: true,
            },
        },
        _ => WatchProgressDeltaDecision::of(Kind::Ignore),
    }
}

impl WatchProgressState {
    /// `WatchProgressCodec.decodePayload`: a corrupt or missing payload is an empty state.
    pub fn decode(payload: Option<&str>) -> Self {
        let stored: StoredPayload = payload
            .map(str::trim)
            .filter(|payload| !payload.is_empty())
            .and_then(|payload| serde_json::from_str(payload).ok())
            .unwrap_or_default();
        let normalized: Vec<WatchProgressEntry> = stored
            .entries
            .iter()
            .map(|entry| entry.normalized_completion().with_resolved_progress_key())
            .collect();
        let entries = newest_by_progress_key(normalized.iter());
        let dirty = stored
            .dirty_progress_keys
            .into_iter()
            .filter(|key| entries.contains_key(key))
            .collect();
        Self {
            entries,
            dirty,
            last_successful_push_epoch_ms: stored.last_successful_push_epoch_ms,
            delta_cursor_event_id: stored.delta_cursor_event_id,
            delta_initialized: stored.delta_initialized,
        }
    }

    /// `WatchProgressCodec.encodePayload`: the newest row per key, freshest first.
    pub fn encode(&self) -> String {
        let payload = StoredPayload {
            entries: self.entries_freshest_first(),
            last_successful_push_epoch_ms: self.last_successful_push_epoch_ms,
            delta_cursor_event_id: self.delta_cursor_event_id,
            delta_initialized: self.delta_initialized,
            dirty_progress_keys: self.dirty.clone(),
        };
        serde_json::to_string(&payload).unwrap_or_default()
    }

    fn entries_freshest_first(&self) -> Vec<WatchProgressEntry> {
        let mut entries: Vec<WatchProgressEntry> = self.entries.values().cloned().collect();
        entries.sort_by(|a, b| freshness_cmp(b, a));
        entries
    }

    /// Every row, newest update first (`publish`).
    pub fn entries(&self) -> Vec<WatchProgressEntry> {
        let mut entries: Vec<WatchProgressEntry> = self.entries.values().cloned().collect();
        entries.sort_by_key(|entry| std::cmp::Reverse(entry.last_updated_epoch_ms));
        entries
    }

    pub fn entry(&self, key: &str) -> Option<&WatchProgressEntry> {
        self.entries.get(key)
    }

    pub fn dirty_keys(&self) -> &BTreeSet<String> {
        &self.dirty
    }

    pub fn is_dirty(&self, key: &str) -> bool {
        self.dirty.contains(key)
    }

    /// `progressForVideo`.
    pub fn progress_for_video(
        &self,
        video_id: &str,
        parent_meta_id: Option<&str>,
        season: Option<i32>,
        episode: Option<i32>,
    ) -> Option<WatchProgressEntry> {
        let entries: Vec<WatchProgressEntry> = self.entries.values().cloned().collect();
        resolve_progress_for_video(&entries, video_id, parent_meta_id, season, episode)
    }

    /// `localEntriesSnapshot().resolveIdentityForUpsert`: the key this row is stored under.
    pub fn resolve_identity(&self, candidate: WatchProgressEntry) -> WatchProgressEntry {
        resolve_identity_for_upsert(self.entries.values(), candidate)
    }

    fn upsert_local(&mut self, entry: WatchProgressEntry) {
        let entry = entry.with_resolved_progress_key();
        self.entries.insert(entry.resolved_progress_key(), entry);
    }

    fn remove_local(&mut self, key: &str) -> Option<WatchProgressEntry> {
        self.dirty.remove(key);
        self.entries.shift_remove(key)
    }

    /// The stored half of `upsert`, after the identity is resolved and de-duplication passed.
    /// A completion without a duration under remote sync is recorded by clearing the row.
    pub fn apply_playback(&mut self, entry: WatchProgressEntry, sync_remote: bool) -> PlaybackUpsert {
        if sync_remote && entry.is_completed && entry.duration_ms <= 0 {
            let parent = entry.parent_meta_id.clone();
            return PlaybackUpsert::Cleared(self.clear_progress(&[entry.video_id], Some(&parent)));
        }
        self.dirty.insert(entry.resolved_progress_key());
        self.upsert_local(entry.clone());
        PlaybackUpsert::Stored(Box::new(entry))
    }

    /// `WatchProgressRepository.applyExternalProgress`: a server row replaces a local one only
    /// when it is newer, without marking it dirty for upload.
    pub fn apply_external_progress(&mut self, entries: Vec<WatchProgressEntry>) -> bool {
        let mut changed = false;
        for candidate in entries {
            let entry = self.resolve_identity(candidate);
            let key = entry.resolved_progress_key();
            if self
                .entries
                .get(&key)
                .is_some_and(|existing| existing.last_updated_epoch_ms >= entry.last_updated_epoch_ms)
            {
                continue;
            }
            self.entries.insert(key, entry);
            changed = true;
        }
        changed
    }

    /// Remove one history record only if it still matches the user's confirmed snapshot.
    /// Unlike clear_progress, sibling aliases or episodes with reused video ids are not removed.
    pub fn remove_confirmed_history_entry(&mut self, confirmed: &WatchProgressEntry) -> bool {
        let key = confirmed.resolved_progress_key();
        if self.entries.get(&key) != Some(confirmed) {
            return false;
        }
        self.remove_local(&key).is_some()
    }

    /// `clearProgress`: removes the rows of these playback ids (of one title, when given).
    pub fn clear_progress(
        &mut self,
        video_ids: &[String],
        parent_meta_id: Option<&str>,
    ) -> Vec<WatchProgressEntry> {
        let keys: Vec<String> = self
            .entries
            .iter()
            .filter(|(_, entry)| {
                video_ids.contains(&entry.video_id)
                    && parent_meta_id.is_none_or(|parent| entry.parent_meta_id == parent)
            })
            .map(|(key, _)| key.clone())
            .collect();
        keys.iter().filter_map(|key| self.remove_local(key)).collect()
    }

    /// `removeStoredLocalEntries`: the stored rows of these entries, matched by progress key or
    /// by `(parentMetaId, seasonNumber, episodeNumber)`; their dirty marks go too.
    pub fn remove_stored_entries(&mut self, targets: &[WatchProgressEntry]) -> Vec<WatchProgressEntry> {
        let target_keys: BTreeSet<String> = targets
            .iter()
            .map(WatchProgressEntry::resolved_progress_key)
            .collect();
        let keys: Vec<String> = self
            .entries
            .iter()
            .filter(|(_, entry)| {
                target_keys.contains(&entry.resolved_progress_key())
                    || targets.iter().any(|target| {
                        entry.parent_meta_id == target.parent_meta_id
                            && entry.season_number == target.season_number
                            && entry.episode_number == target.episode_number
                    })
            })
            .map(|(key, _)| key.clone())
            .collect();
        keys.iter().filter_map(|key| self.remove_local(key)).collect()
    }

    /// `resolveRemoteMetadata` (local rows): enriches the stored rows of these keys from the
    /// title's metadata without marking them for push (`upsertLocalEntry`). Returns how many
    /// rows changed.
    pub fn apply_metadata(
        &mut self,
        keys: &[String],
        meta: &crate::continue_watching::MetadataEnrichment,
    ) -> usize {
        let mut changed = 0;
        for key in keys {
            let Some(current) = self.entries.get(key) else {
                continue;
            };
            let enriched = crate::continue_watching::enrich_entry(current, meta);
            if enriched != *current {
                self.entries.insert(key.clone(), enriched);
                changed += 1;
            }
        }
        changed
    }

    /// `removeProgress`: a title's rows, or one episode's.
    pub fn remove_progress(
        &mut self,
        content_id: &str,
        season: Option<i32>,
        episode: Option<i32>,
    ) -> Vec<WatchProgressEntry> {
        let content_id = content_id.trim();
        if content_id.is_empty() {
            return Vec::new();
        }
        let keys: Vec<String> = self
            .entries
            .iter()
            .filter(|(_, entry)| {
                entry.parent_meta_id == content_id
                    && match (season, episode) {
                        (Some(season), Some(episode)) => {
                            entry.season_number == Some(season) && entry.episode_number == Some(episode)
                        }
                        _ => true,
                    }
            })
            .map(|(key, _)| key.clone())
            .collect();
        keys.iter().filter_map(|key| self.remove_local(key)).collect()
    }

    /// `pullFullFromAdapter` (local half): merges a snapshot, keeping dirty rows that are
    /// fresher, and acknowledges dirty rows the snapshot already holds. Returns whether the
    /// rows changed.
    pub fn apply_snapshot(&mut self, server: &[ProgressSyncRecord], reset_delta_state: bool) -> bool {
        let before = self.entries.clone();
        let local: Vec<WatchProgressEntry> = self.entries.values().cloned().collect();
        let reconciliation = reconcile_with_snapshot(server, &local);
        for (old, new) in &reconciliation.migrated_keys {
            if self.dirty.remove(old) {
                self.dirty.insert(new.clone());
            }
        }
        let dirty_before = self.dirty.clone();
        let merged = merge_preserving_unsynced(server, &reconciliation.entries, &dirty_before);
        self.entries = newest_by_progress_key(merged.values());
        if !dirty_before.is_empty() {
            let local_by_key = newest_by_progress_key(reconciliation.entries.iter());
            let remote = remote_by_key(server, &local_by_key);
            for key in &dirty_before {
                if let Some(remote) = remote.get(key)
                    && local_by_key
                        .get(key)
                        .is_none_or(|local| !local.is_fresher_than(remote))
                {
                    self.dirty.remove(key);
                }
            }
        }
        if reset_delta_state {
            self.delta_cursor_event_id = 0;
            self.delta_initialized = false;
        }
        let mut sorted_before: Vec<&WatchProgressEntry> = before.values().collect();
        let mut sorted_after: Vec<&WatchProgressEntry> = self.entries.values().collect();
        sorted_before.sort_by(|a, b| freshness_cmp(a, b));
        sorted_after.sort_by(|a, b| freshness_cmp(a, b));
        sorted_before != sorted_after
    }

    /// `applyWatchProgressDeltaEvents`: the last event per key, in event order.
    pub fn apply_delta(&mut self, events: &[ProgressDeltaEvent]) -> DeltaApplyResult {
        let mut ordered: Vec<&ProgressDeltaEvent> = events.iter().collect();
        ordered.sort_by_key(|event| event.event_id);
        let mut latest: IndexMap<String, &ProgressDeltaEvent> = IndexMap::new();
        for event in ordered {
            let key = event.resolved_progress_key();
            if key.trim().is_empty() {
                continue;
            }
            match event.operation.to_lowercase().as_str() {
                OPERATION_DELETE => {
                    latest.insert(key, event);
                }
                OPERATION_UPSERT if !event.video_id.trim().is_empty() => {
                    latest.insert(key, event);
                }
                _ => {}
            }
        }
        let mut result = DeltaApplyResult::default();
        for (key, event) in latest {
            let decision = decide_delta_event(self.entries.get(&key), event, self.dirty.contains(&key));
            match decision.kind {
                WatchProgressDeltaDecisionType::Upsert => {
                    if let Some(updated) = decision.updated {
                        self.upsert_local(updated);
                        result.changed = true;
                        result.applied_upserts += 1;
                    }
                }
                WatchProgressDeltaDecisionType::Delete => {
                    if self.remove_local(&key).is_some() {
                        result.changed = true;
                        result.applied_deletes += 1;
                    }
                }
                WatchProgressDeltaDecisionType::PreserveLocal => result.preserved_local = true,
                WatchProgressDeltaDecisionType::Ignore => {}
            }
            if decision.clears_dirty {
                self.dirty.remove(&key);
            }
        }
        result
    }

    /// `recordSuccessfulPush`: clears the dirty mark of rows not updated since, and moves the
    /// push watermark. Returns whether anything changed.
    pub fn acknowledge_push(&mut self, pushed: &[WatchProgressEntry]) -> bool {
        let mut changed = false;
        for entry in pushed {
            let key = entry.resolved_progress_key();
            let current_is_older = self
                .entries
                .get(&key)
                .is_none_or(|current| current.last_updated_epoch_ms <= entry.last_updated_epoch_ms);
            if current_is_older && self.dirty.remove(&key) {
                changed = true;
            }
        }
        let latest = pushed
            .iter()
            .map(|entry| entry.last_updated_epoch_ms)
            .max()
            .unwrap_or(0);
        if latest > self.last_successful_push_epoch_ms {
            self.last_successful_push_epoch_ms = latest;
            changed = true;
        }
        changed
    }
}

/// `RemoteProgressWriteDeduplicator`: an identical row of the same profile is not sent twice
/// within five seconds.
#[derive(Debug, Default)]
pub struct RemoteProgressWriteDeduplicator {
    recent: HashMap<(i32, String), (WatchProgressEntry, i64)>,
}

impl RemoteProgressWriteDeduplicator {
    pub fn should_send(&mut self, profile: i32, entry: &WatchProgressEntry, now_ms: i64) -> bool {
        self.recent.retain(|_, (_, sent)| {
            let elapsed = now_ms - *sent;
            (0..REMOTE_WRITE_DEDUP_WINDOW_MS).contains(&elapsed)
        });
        let key = (profile, entry.resolved_progress_key());
        let normalized = WatchProgressEntry {
            last_updated_epoch_ms: 0,
            ..entry.clone()
        };
        if self
            .recent
            .get(&key)
            .is_some_and(|(previous, _)| *previous == normalized)
        {
            return false;
        }
        self.recent.insert(key, (normalized, now_ms));
        true
    }

    pub fn clear(&mut self) {
        self.recent.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::progress::SOURCE_LOCAL;

    fn entry(key: Option<&str>, updated: i64, position: i64) -> WatchProgressEntry {
        WatchProgressEntry {
            season_number: Some(1),
            episode_number: Some(2),
            last_position_ms: position,
            duration_ms: 1_000,
            last_updated_epoch_ms: updated,
            progress_key: key.map(Into::into),
            ..WatchProgressEntry::new("series", "show", "series", "show:1:2", "Show")
        }
    }

    /// `pullFullFromAdapter(preserveLocalEntries = true)` (the forced snapshot of Settings ->
    /// Advanced -> Clear Continue Watching cache): a row that was not pushed yet survives, a
    /// pushed row the server no longer has goes.
    #[test]
    fn forced_snapshot_keeps_unsynced_rows_and_drops_synced_ones() {
        let mut state = WatchProgressState::default();
        state.apply_playback(entry(Some("show:1:2"), 100, 10), true);
        let mut synced = entry(Some("show:1:3"), 200, 20);
        synced.video_id = "show:1:3".into();
        synced.episode_number = Some(3);
        state.entries.insert("show:1:3".into(), synced);
        state.apply_snapshot(&[], true);
        let ids: Vec<String> = state.entries().into_iter().map(|row| row.video_id).collect();
        assert_eq!(ids, ["show:1:2"]);
        assert!(state.dirty.contains("show:1:2"));
    }

    fn record(
        content: &str,
        key: &str,
        video_id: &str,
        last_watched: i64,
        position: i64,
    ) -> ProgressSyncRecord {
        ProgressSyncRecord {
            content_id: content.into(),
            content_type: "series".into(),
            video_id: video_id.into(),
            season: Some(1),
            episode: Some(2),
            position,
            duration: 1_000,
            last_watched,
            progress_key: key.into(),
        }
    }

    fn delta(operation: &str, key: &str, last_watched: i64, position: i64) -> ProgressDeltaEvent {
        ProgressDeltaEvent {
            event_id: 1,
            operation: operation.into(),
            progress_key: key.into(),
            content_id: "show".into(),
            content_type: "series".into(),
            video_id: "show:1:2".into(),
            season: Some(1),
            episode: Some(2),
            position,
            duration: 1_000,
            last_watched,
        }
    }

    fn dirty(keys: &[&str]) -> BTreeSet<String> {
        keys.iter().map(|key| key.to_string()).collect()
    }

    #[test]
    fn codec_round_trips_entries_freshest_first() {
        let mut state = WatchProgressState::default();
        for (id, updated) in [("movie-1", 100), ("movie-2", 200)] {
            state.upsert_local(WatchProgressEntry {
                last_position_ms: 120_000,
                duration_ms: 1_000_000,
                last_updated_epoch_ms: updated,
                ..WatchProgressEntry::new("movie", id, "movie", id, "Title")
            });
        }
        let decoded = WatchProgressState::decode(Some(&state.encode()));
        let ids: Vec<String> = decoded
            .entries()
            .into_iter()
            .map(|entry| entry.video_id)
            .collect();
        assert_eq!(ids, ["movie-2", "movie-1"]);
    }

    #[test]
    fn codec_persists_dirty_keys_and_drops_keys_without_a_row() {
        let payload = r#"{"entries":[{"contentType":"series","parentMetaId":"show","parentMetaType":"series",
            "videoId":"show:1:2","title":"Show","lastPositionMs":1,"durationMs":0,"lastUpdatedEpochMs":1,
            "progressKey":"opaque-key"}],"dirtyProgressKeys":["opaque-key","missing-key"]}"#;
        assert_eq!(
            WatchProgressState::decode(Some(payload)).dirty,
            dirty(&["opaque-key"])
        );
    }

    #[test]
    fn codec_ignores_corrupt_payload() {
        assert!(WatchProgressState::decode(Some("{not json")).entries().is_empty());
        assert_eq!(WatchProgressState::decode(None), WatchProgressState::default());
    }

    #[test]
    fn legacy_payload_derives_episode_key_and_preserves_completed_position() {
        let payload = r#"{"entries":[{"contentType":"series","parentMetaId":"show","parentMetaType":"series",
            "videoId":"show:1:2","title":"Show","seasonNumber":1,"episodeNumber":2,
            "lastPositionMs":2820000,"durationMs":3000000,"lastUpdatedEpochMs":100}]}"#;
        let decoded = WatchProgressState::decode(Some(payload)).entries();
        assert_eq!(decoded[0].progress_key.as_deref(), Some("show_s1e2"));
        assert_eq!(decoded[0].last_position_ms, 2_820_000);
        assert!(decoded[0].is_completed);
        assert_eq!(decoded[0].source, SOURCE_LOCAL);
    }

    #[test]
    fn codec_normalizes_completed_entries_inferred_from_percent() {
        let payload = r#"{"entries":[{"contentType":"movie","parentMetaId":"m","parentMetaType":"movie",
            "videoId":"m","title":"T","lastPositionMs":0,"durationMs":0,"lastUpdatedEpochMs":1,
            "isCompleted":false,"progressPercent":100}]}"#;
        assert!(WatchProgressState::decode(Some(payload)).entries()[0].is_completed);
    }

    #[test]
    fn codec_keeps_aliases_sharing_a_video_id_and_dedupes_only_equal_keys() {
        let older = WatchProgressEntry {
            parent_meta_id: "show-a".into(),
            video_id: "shared-video".into(),
            ..entry(Some("opaque-a"), 10, 100)
        };
        let newer = WatchProgressEntry {
            last_updated_epoch_ms: 20,
            last_position_ms: 200,
            ..older.clone()
        };
        let other = WatchProgressEntry {
            parent_meta_id: "show-b".into(),
            video_id: "shared-video".into(),
            ..entry(Some("opaque-b"), 15, 100)
        };
        let mut state = WatchProgressState::default();
        for row in [older, other, newer] {
            if state
                .entry(&row.resolved_progress_key())
                .is_none_or(|current| row.is_fresher_than(current))
            {
                state.upsert_local(row);
            }
        }
        let decoded = WatchProgressState::decode(Some(&state.encode()));
        assert_eq!(decoded.entries.len(), 2);
        assert_eq!(decoded.entry("opaque-a").unwrap().last_position_ms, 200);
    }

    #[test]
    fn snapshot_keeps_distinct_keys_that_share_a_playback_video_id() {
        let merged = merge_preserving_unsynced(
            &[
                record("show-a", "opaque-a", "shared-video", 10, 100),
                record("show-b", "opaque-b", "shared-video", 20, 100),
            ],
            &[],
            &BTreeSet::new(),
        );
        assert_eq!(
            merged.keys().cloned().collect::<Vec<_>>(),
            ["opaque-a", "opaque-b"]
        );
    }

    #[test]
    fn snapshot_same_key_winner_is_newest_and_independent_of_order() {
        let older = record("show", "opaque", "older-video", 10, 100);
        let newer = record("show", "opaque", "newer-video", 20, 200);
        let forward = merge_preserving_unsynced(&[older.clone(), newer.clone()], &[], &BTreeSet::new());
        let reversed = merge_preserving_unsynced(&[newer, older], &[], &BTreeSet::new());
        assert_eq!(forward["opaque"].video_id, "newer-video");
        assert_eq!(forward["opaque"], reversed["opaque"]);
    }

    #[test]
    fn snapshot_preserves_unsynced_local_position_when_timestamps_tie() {
        let merged = merge_preserving_unsynced(
            &[record("show", "opaque", "shared-video", 100, 100)],
            &[entry(Some("opaque"), 100, 200)],
            &dirty(&["opaque"]),
        );
        assert_eq!(merged["opaque"].last_position_ms, 200);
    }

    #[test]
    fn authoritative_snapshot_drops_a_clean_cached_row() {
        assert!(
            merge_preserving_unsynced(&[], &[entry(Some("opaque"), 10, 100)], &BTreeSet::new()).is_empty()
        );
    }

    #[test]
    fn snapshot_migrates_dirty_legacy_identity_to_the_sole_server_key() {
        let merged = merge_preserving_unsynced(
            &[record("show", "server/opaque", "shared-video", 10, 100)],
            &[entry(Some("show_s1e2"), 20, 100)],
            &dirty(&["show_s1e2"]),
        );
        assert_eq!(merged.keys().cloned().collect::<Vec<_>>(), ["server/opaque"]);
        assert_eq!(merged["server/opaque"].last_updated_epoch_ms, 20);
    }

    #[test]
    fn delta_upsert_with_equal_timestamp_and_higher_position_wins() {
        let decision = decide_delta_event(
            Some(&entry(Some("opaque"), 100, 100)),
            &delta("upsert", "opaque", 100, 200),
            false,
        );
        assert_eq!(decision.kind, WatchProgressDeltaDecisionType::Upsert);
        assert_eq!(decision.updated.unwrap().last_position_ms, 200);
    }

    #[test]
    fn delta_delete_preserves_a_local_update_made_during_the_pull() {
        let event = ProgressDeltaEvent {
            event_id: 1,
            operation: "delete".into(),
            progress_key: "opaque".into(),
            ..ProgressDeltaEvent::default()
        };
        let current = entry(Some("opaque"), 300, 100);
        assert_eq!(
            decide_delta_event(Some(&current), &event, true).kind,
            WatchProgressDeltaDecisionType::PreserveLocal
        );
        assert_eq!(
            decide_delta_event(Some(&current), &event, false).kind,
            WatchProgressDeltaDecisionType::Delete
        );
    }

    #[test]
    fn causally_newer_clean_delta_applies_an_authoritative_rewind() {
        let decision = decide_delta_event(
            Some(&entry(Some("opaque"), 200, 800)),
            &delta("upsert", "opaque", 100, 100),
            false,
        );
        assert_eq!(decision.kind, WatchProgressDeltaDecisionType::Upsert);
        assert_eq!(decision.updated.unwrap().last_position_ms, 100);
        assert!(decision.clears_dirty);
    }

    #[test]
    fn snapshot_acknowledges_dirty_rows_the_server_already_has() {
        let mut state = WatchProgressState::default();
        state.apply_playback(entry(Some("opaque"), 100, 500), true);
        assert!(state.is_dirty("opaque"));
        let changed = state.apply_snapshot(&[record("show", "opaque", "show:1:2", 100, 500)], false);
        assert!(!state.is_dirty("opaque"));
        assert!(!changed, "the server row equals the local one");
        state.apply_playback(entry(Some("opaque"), 300, 700), true);
        state.apply_snapshot(&[record("show", "opaque", "show:1:2", 100, 500)], true);
        assert!(state.is_dirty("opaque"));
        assert_eq!(state.entry("opaque").unwrap().last_position_ms, 700);
        assert!(!state.delta_initialized);
    }

    #[test]
    fn delta_pages_apply_the_last_event_per_key() {
        let mut state = WatchProgressState::default();
        let mut first = delta("upsert", "a", 10, 100);
        first.event_id = 1;
        let mut second = delta("upsert", "a", 20, 300);
        second.event_id = 3;
        let mut removed = delta("delete", "b", 0, 0);
        removed.event_id = 2;
        state.upsert_local(entry(Some("b"), 5, 5));
        let result = state.apply_delta(&[second, removed, first]);
        assert_eq!((result.applied_upserts, result.applied_deletes), (1, 1));
        assert_eq!(state.entry("a").unwrap().last_position_ms, 300);
        assert!(state.entry("b").is_none());
    }

    #[test]
    fn push_acknowledgement_keeps_rows_updated_after_the_push() {
        let mut state = WatchProgressState::default();
        let pushed = entry(Some("opaque"), 100, 500);
        state.apply_playback(pushed.clone(), true);
        state.apply_playback(entry(Some("opaque"), 200, 600), true);
        assert!(state.acknowledge_push(std::slice::from_ref(&pushed)));
        assert!(state.is_dirty("opaque"));
        assert_eq!(state.last_successful_push_epoch_ms, 100);
        assert!(state.acknowledge_push(&[entry(Some("opaque"), 200, 600)]));
        assert!(!state.is_dirty("opaque"));
    }

    #[test]
    fn completion_without_duration_clears_the_row_under_remote_sync() {
        let mut state = WatchProgressState::default();
        state.apply_playback(entry(Some("show_s1e2"), 10, 500), true);
        let done = WatchProgressEntry {
            duration_ms: 0,
            is_completed: true,
            ..entry(Some("show_s1e2"), 20, 500)
        };
        match state.apply_playback(done, true) {
            PlaybackUpsert::Cleared(removed) => assert_eq!(removed.len(), 1),
            other => panic!("unexpected {other:?}"),
        }
        assert!(state.entries().is_empty());
    }

    #[test]
    fn identical_progress_is_suppressed_inside_the_dedupe_window() {
        let mut dedupe = RemoteProgressWriteDeduplicator::default();
        let row = entry(None, 1_000, 30_000);
        assert!(dedupe.should_send(1, &row, 1_000));
        let later = WatchProgressEntry {
            last_updated_epoch_ms: 1_100,
            ..row.clone()
        };
        assert!(!dedupe.should_send(1, &later, 1_100));
        let moved = WatchProgressEntry {
            last_position_ms: 31_000,
            ..later.clone()
        };
        assert!(dedupe.should_send(1, &moved, 1_100));
        assert!(dedupe.should_send(1, &moved, 6_100));
    }

    /// Cloud sync audit CS-05: `removeStoredLocalEntries` matches by progress key or by
    /// `(parentMetaId, seasonNumber, episodeNumber)` and drops the dirty marks.
    #[test]
    fn remove_stored_entries_matches_key_or_episode_context() {
        let mut state = WatchProgressState::default();
        let mut episode = WatchProgressEntry::new("series", "tt9", "series", "tt9:1:2", "Show");
        episode.season_number = Some(1);
        episode.episode_number = Some(2);
        let other = WatchProgressEntry::new("movie", "tt8", "movie", "tt8", "Film");
        assert!(matches!(
            state.apply_playback(episode.clone(), false),
            PlaybackUpsert::Stored(_)
        ));
        assert!(matches!(
            state.apply_playback(other.clone(), false),
            PlaybackUpsert::Stored(_)
        ));
        // A provider row with another playback id but the same episode context.
        let mut provider_row = WatchProgressEntry::new("series", "tt9", "series", "provider-video", "Show");
        provider_row.season_number = Some(1);
        provider_row.episode_number = Some(2);
        let removed = state.remove_stored_entries(&[provider_row]);
        assert_eq!(removed.len(), 1);
        assert_eq!(removed[0].video_id, "tt9:1:2");
        assert!(!state.is_dirty(&episode.resolved_progress_key()));
        assert!(state.is_dirty(&other.resolved_progress_key()));
        assert_eq!(state.remove_stored_entries(std::slice::from_ref(&other)).len(), 1);
        assert!(state.entries().is_empty());
    }
}
