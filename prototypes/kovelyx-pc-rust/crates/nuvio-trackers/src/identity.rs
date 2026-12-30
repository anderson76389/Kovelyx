//! Progress identity (`WatchProgressIdentity`): the server's progress key names a logical
//! row; `video_id` is only the playback identity and may be shared by metadata aliases.

use crate::kotlin_cmp;
use crate::progress::WatchProgressEntry;
use indexmap::IndexMap;
use nuvio_core::watch_progress::{ProgressSyncRecord, build_watch_progress_key};
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

impl WatchProgressEntry {
    /// `resolvedProgressKey`.
    pub fn resolved_progress_key(&self) -> String {
        match self.progress_key.as_deref() {
            Some(key) if !key.trim().is_empty() => key.to_owned(),
            _ => build_watch_progress_key(&self.parent_meta_id, self.season_number, self.episode_number),
        }
    }

    /// `withResolvedProgressKey`.
    pub fn with_resolved_progress_key(mut self) -> Self {
        let key = self.resolved_progress_key();
        if self.progress_key.as_deref() != Some(key.as_str()) {
            self.progress_key = Some(key);
        }
        self
    }

    /// `isFresherThan`.
    pub fn is_fresher_than(&self, other: &Self) -> bool {
        freshness_cmp(self, other) == Ordering::Greater
    }
}

fn text(value: &Option<String>) -> &str {
    value.as_deref().unwrap_or("")
}

/// `watchProgressEntryFreshnessComparator`: newest update first, then every field so the
/// winner never depends on input order.
pub fn freshness_cmp(a: &WatchProgressEntry, b: &WatchProgressEntry) -> Ordering {
    let percent =
        |entry: &WatchProgressEntry| entry.normalized_progress_percent().unwrap_or(f32::NEG_INFINITY);
    a.last_updated_epoch_ms
        .cmp(&b.last_updated_epoch_ms)
        .then(a.last_position_ms.cmp(&b.last_position_ms))
        .then(a.duration_ms.cmp(&b.duration_ms))
        .then_with(|| kotlin_cmp(&a.video_id, &b.video_id))
        .then_with(|| kotlin_cmp(&a.parent_meta_id, &b.parent_meta_id))
        .then_with(|| kotlin_cmp(&a.content_type, &b.content_type))
        .then(
            a.season_number
                .unwrap_or(i32::MIN)
                .cmp(&b.season_number.unwrap_or(i32::MIN)),
        )
        .then(
            a.episode_number
                .unwrap_or(i32::MIN)
                .cmp(&b.episode_number.unwrap_or(i32::MIN)),
        )
        .then(a.is_completed.cmp(&b.is_completed))
        .then(percent(a).total_cmp(&percent(b)))
        .then_with(|| kotlin_cmp(&a.source, &b.source))
        .then_with(|| kotlin_cmp(&a.parent_meta_type, &b.parent_meta_type))
        .then_with(|| kotlin_cmp(&a.title, &b.title))
        .then_with(|| kotlin_cmp(text(&a.logo), text(&b.logo)))
        .then_with(|| kotlin_cmp(text(&a.poster), text(&b.poster)))
        .then_with(|| kotlin_cmp(text(&a.background), text(&b.background)))
        .then_with(|| kotlin_cmp(text(&a.episode_title), text(&b.episode_title)))
        .then_with(|| kotlin_cmp(text(&a.episode_thumbnail), text(&b.episode_thumbnail)))
        .then_with(|| kotlin_cmp(text(&a.provider_name), text(&b.provider_name)))
        .then_with(|| kotlin_cmp(text(&a.provider_addon_id), text(&b.provider_addon_id)))
        .then_with(|| kotlin_cmp(text(&a.last_stream_title), text(&b.last_stream_title)))
        .then_with(|| kotlin_cmp(text(&a.last_stream_subtitle), text(&b.last_stream_subtitle)))
        .then_with(|| kotlin_cmp(text(&a.pause_description), text(&b.pause_description)))
        .then_with(|| kotlin_cmp(text(&a.last_source_url), text(&b.last_source_url)))
        .then_with(|| kotlin_cmp(text(&a.progress_key), text(&b.progress_key)))
}

/// `newestByProgressKey`: one newest row per key, in first-seen key order.
pub fn newest_by_progress_key<'a>(
    entries: impl IntoIterator<Item = &'a WatchProgressEntry>,
) -> IndexMap<String, WatchProgressEntry> {
    let mut result: IndexMap<String, WatchProgressEntry> = IndexMap::new();
    for raw in entries {
        let entry = raw.clone().with_resolved_progress_key();
        let key = entry.resolved_progress_key();
        match result.get(&key) {
            Some(existing) if !entry.is_fresher_than(existing) => {}
            _ => {
                result.insert(key, entry);
            }
        }
    }
    result
}

/// Kotlin's `maxWithOrNull` under the freshness order (the first of equal maxima wins).
fn freshest<'a>(entries: impl IntoIterator<Item = &'a WatchProgressEntry>) -> Option<&'a WatchProgressEntry> {
    let mut best: Option<&WatchProgressEntry> = None;
    for entry in entries {
        if best.is_none_or(|current| freshness_cmp(entry, current) == Ordering::Greater) {
            best = Some(entry);
        }
    }
    best
}

/// `resolveIdentityForUpsert`: reuses the key of the same logical row (exact playback id
/// first, then the freshest).
pub fn resolve_identity_for_upsert<'a>(
    entries: impl IntoIterator<Item = &'a WatchProgressEntry>,
    candidate: WatchProgressEntry,
) -> WatchProgressEntry {
    let logical: Vec<&WatchProgressEntry> = entries
        .into_iter()
        .filter(|existing| {
            existing.parent_meta_id == candidate.parent_meta_id
                && existing.season_number == candidate.season_number
                && existing.episode_number == candidate.episode_number
        })
        .collect();
    let existing = freshest(
        logical
            .iter()
            .copied()
            .filter(|entry| entry.video_id == candidate.video_id),
    )
    .or_else(|| freshest(logical.iter().copied()));
    let key = existing.map_or_else(
        || candidate.resolved_progress_key(),
        WatchProgressEntry::resolved_progress_key,
    );
    WatchProgressEntry {
        progress_key: Some(key),
        ..candidate
    }
}

/// `resolveProgressForVideo`: `None` when the matches name more than one logical row.
pub fn resolve_progress_for_video(
    entries: &[WatchProgressEntry],
    video_id: &str,
    parent_meta_id: Option<&str>,
    season: Option<i32>,
    episode: Option<i32>,
) -> Option<WatchProgressEntry> {
    let candidates: Vec<&WatchProgressEntry> = entries
        .iter()
        .filter(|entry| entry.video_id == video_id)
        .filter(|entry| parent_meta_id.is_none_or(|parent| entry.parent_meta_id == parent))
        .filter(|entry| season.is_none_or(|season| entry.season_number == Some(season)))
        .filter(|entry| episode.is_none_or(|episode| entry.episode_number == Some(episode)))
        .collect();
    let identities: HashSet<(&str, Option<i32>, Option<i32>)> = candidates
        .iter()
        .map(|entry| {
            (
                entry.parent_meta_id.as_str(),
                entry.season_number,
                entry.episode_number,
            )
        })
        .collect();
    if identities.len() != 1 {
        return None;
    }
    freshest(candidates).cloned()
}

/// `WatchProgressIdentityReconciliation`.
pub struct Reconciliation {
    pub entries: Vec<WatchProgressEntry>,
    pub migrated_keys: HashMap<String, String>,
}

/// `reconcileLocalProgressKeysWithSnapshot`: moves a legacy synthetic local key to the
/// server's only key for the same logical row; exact keys win, ambiguous ones stay.
pub fn reconcile_with_snapshot(
    server: &[ProgressSyncRecord],
    local: &[WatchProgressEntry],
) -> Reconciliation {
    let server_keys: HashSet<String> = server
        .iter()
        .map(ProgressSyncRecord::resolved_progress_key)
        .collect();
    let mut keys_by_identity: HashMap<(String, Option<i32>, Option<i32>), Vec<String>> = HashMap::new();
    for record in server {
        let keys = keys_by_identity
            .entry((record.content_id.clone(), record.season, record.episode))
            .or_default();
        let key = record.resolved_progress_key();
        if !keys.contains(&key) {
            keys.push(key);
        }
    }
    let mut migrated_keys = HashMap::new();
    let entries = local
        .iter()
        .map(|entry| {
            let local_key = entry.resolved_progress_key();
            if server_keys.contains(&local_key) {
                return entry.clone();
            }
            let synthetic =
                build_watch_progress_key(&entry.parent_meta_id, entry.season_number, entry.episode_number);
            let server_key = keys_by_identity
                .get(&(
                    entry.parent_meta_id.clone(),
                    entry.season_number,
                    entry.episode_number,
                ))
                .filter(|keys| keys.len() == 1)
                .map(|keys| keys[0].clone());
            match server_key {
                Some(server_key) if local_key == synthetic && server_key != local_key => {
                    migrated_keys.insert(local_key, server_key.clone());
                    WatchProgressEntry {
                        progress_key: Some(server_key),
                        ..entry.clone()
                    }
                }
                _ => entry.clone(),
            }
        })
        .collect();
    Reconciliation {
        entries,
        migrated_keys,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `WatchProgressIdentityTest.entry`.
    fn entry(
        parent: &str,
        video_id: &str,
        key: Option<&str>,
        updated: i64,
        position: i64,
    ) -> WatchProgressEntry {
        WatchProgressEntry {
            season_number: Some(1),
            episode_number: Some(2),
            last_position_ms: position,
            duration_ms: 1_000,
            last_updated_epoch_ms: updated,
            progress_key: key.map(Into::into),
            ..WatchProgressEntry::new("series", parent, "series", video_id, "Show")
        }
    }

    #[test]
    fn same_key_completion_tie_is_independent_of_input_order() {
        let incomplete = entry("show", "show:1:2", Some("opaque"), 100, 900);
        let completed = WatchProgressEntry {
            is_completed: true,
            ..incomplete.clone()
        };
        let forward = newest_by_progress_key([&incomplete, &completed])
            .swap_remove("opaque")
            .unwrap();
        let reversed = newest_by_progress_key([&completed, &incomplete])
            .swap_remove("opaque")
            .unwrap();
        assert!(forward.is_completed);
        assert_eq!(forward, reversed);
    }

    #[test]
    fn video_id_lookup_rejects_ambiguous_aliases_and_contextual_lookup_resolves_them() {
        let older = entry("show-a", "shared-video", Some("opaque-a"), 10, 100);
        let newer = entry("show-b", "shared-video", Some("opaque-b"), 20, 100);
        let entries = [older, newer];
        assert!(resolve_progress_for_video(&entries, "shared-video", None, None, None).is_none());
        assert_eq!(
            resolve_progress_for_video(&entries, "shared-video", Some("show-a"), None, None)
                .map(|entry| entry.resolved_progress_key())
                .as_deref(),
            Some("opaque-a")
        );
    }

    #[test]
    fn contextual_lookup_rejects_episodes_ambiguous_within_the_same_parent() {
        let mut one = entry("show", "shared-video", Some("episode-one"), 10, 100);
        one.episode_number = Some(1);
        let two = WatchProgressEntry {
            progress_key: Some("episode-two".into()),
            episode_number: Some(2),
            last_updated_epoch_ms: 20,
            ..one.clone()
        };
        let entries = [one, two];
        assert!(resolve_progress_for_video(&entries, "shared-video", Some("show"), None, None).is_none());
        assert!(resolve_progress_for_video(&entries, "shared-video", Some("show"), Some(1), None).is_none());
        assert_eq!(
            resolve_progress_for_video(&entries, "shared-video", Some("show"), Some(1), Some(2))
                .map(|entry| entry.resolved_progress_key())
                .as_deref(),
            Some("episode-two")
        );
    }

    #[test]
    fn optimistic_update_reuses_exact_opaque_key_before_a_fresher_alias() {
        let exact = entry("show", "provider-video-a", Some("remote-exact-key"), 10, 100);
        let other = WatchProgressEntry {
            video_id: "provider-video-b".into(),
            progress_key: Some("remote-other-key".into()),
            last_updated_epoch_ms: 20,
            ..exact.clone()
        };
        let candidate = WatchProgressEntry {
            progress_key: None,
            last_updated_epoch_ms: 30,
            ..exact.clone()
        };
        let resolved = resolve_identity_for_upsert([&other, &exact], candidate);
        assert_eq!(resolved.progress_key.as_deref(), Some("remote-exact-key"));
    }

    #[test]
    fn custom_progress_key_is_kept_byte_for_byte() {
        let custom = entry("show", "show:1:2", Some("  Remote/KEY:S1E2  "), 10, 100);
        assert_eq!(custom.resolved_progress_key(), "  Remote/KEY:S1E2  ");
        let legacy = entry("show", "show:1:2", None, 10, 100);
        assert_eq!(
            legacy.with_resolved_progress_key().progress_key.as_deref(),
            Some("show_s1e2")
        );
    }
}
