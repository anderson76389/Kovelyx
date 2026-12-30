//! The shared Trakt answer and retry rules (`TraktSyncRemote.kt`) and the provider policies of
//! `TraktTrackingProgressProvider.kt`: what Continue Watching shows of the snapshot, which rows
//! seed next up and the removals shown before Trakt confirms them.

use std::collections::HashMap;

use crate::progress::{SOURCE_TRAKT_HISTORY, WatchProgressEntry};
use crate::trakt_episode_mapping::EpisodeMappingEntry;
use crate::trakt_sync::projection::{
    TraktSnapshotProjection, canonical_content_id, entry_in_addon_numbering,
};

/// `WatchProgressSourceTraktPlayback`.
pub const SOURCE_TRAKT_PLAYBACK: &str = "trakt_playback";
pub const MILLIS_PER_DAY: i64 = 24 * 60 * 60 * 1000;
/// `MAX_RECENT_HISTORY_SHOWS`.
pub const MAX_RECENT_HISTORY_SHOWS: usize = 300;
/// `OPTIMISTIC_REMOVAL_TTL_MS`.
pub const OPTIMISTIC_REMOVAL_TTL_MS: i64 = 3 * 60 * 1_000;

pub const TRAKT_WATCHED_MAX_RESPONSE_BODY_BYTES: usize = 8 * 1024 * 1024;
pub const TRAKT_WATCHED_MAX_ATTEMPTS: u32 = 2;
pub const TRAKT_WATCHED_MAX_RETRY_DELAY_MS: i64 = 60_000;

/// `RawHttpResponse` (headers keyed in lower case).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TraktRawResponse {
    pub status: u16,
    pub body: String,
    pub headers: HashMap<String, String>,
}

impl TraktRawResponse {
    /// `headerInt`.
    pub fn header_int(&self, name: &str) -> Option<i32> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))?
            .1
            .split(',')
            .next()?
            .trim()
            .parse()
            .ok()
    }
}

/// `isTransientTraktWatchedStatus`.
pub fn is_transient_trakt_watched_status(status: u16) -> bool {
    status == 429 || (500..=599).contains(&status)
}

/// `traktWatchedRetryDelayMs`.
pub fn trakt_watched_retry_delay_ms(attempt: u32, retry_after_seconds: Option<&str>) -> i64 {
    retry_after_seconds
        .and_then(|value| value.trim().parse::<i64>().ok())
        .map(|seconds| (seconds.max(0) * 1_000).min(TRAKT_WATCHED_MAX_RETRY_DELAY_MS))
        .unwrap_or_else(|| (1_000i64 << attempt.min(5)).min(TRAKT_WATCHED_MAX_RETRY_DELAY_MS))
}

// ---- `TraktTrackingProgressProvider` policy ----

/// `OPTIMISTIC_NEXT_UP_SEED_WINDOW_MS`.
pub const OPTIMISTIC_NEXT_UP_SEED_WINDOW_MS: i64 = 3 * 60 * 1_000;
/// `TRAKT_PLAYBACK_NEXT_UP_SEED_PERCENT_THRESHOLD`.
pub const TRAKT_PLAYBACK_NEXT_UP_SEED_PERCENT_THRESHOLD: f32 = 95.0;
/// `TRAKT_CONTINUE_WATCHING_DAYS_CAP_ALL`.
pub const TRAKT_CONTINUE_WATCHING_DAYS_CAP_ALL: i32 = 0;

/// `normalizeTraktContinueWatchingDaysCap`.
pub fn normalize_trakt_continue_watching_days_cap(days: i32) -> i32 {
    if days == TRAKT_CONTINUE_WATCHING_DAYS_CAP_ALL {
        days
    } else {
        days.clamp(7, 365)
    }
}

/// `continueWatchingCutoffEpochMs`.
pub fn continue_watching_cutoff_epoch_ms(days_cap: i32, now_ms: i64) -> Option<i64> {
    let days = normalize_trakt_continue_watching_days_cap(days_cap);
    (days != TRAKT_CONTINUE_WATCHING_DAYS_CAP_ALL).then(|| now_ms - i64::from(days) * MILLIS_PER_DAY)
}

/// `shouldUseAsNextUpSeed`: a Trakt playback row only seeds next up when nearly finished and
/// just written (the optimistic row of an episode that ended).
pub fn should_use_as_next_up_seed(entry: &WatchProgressEntry, now_ms: i64) -> bool {
    if !entry.should_use_as_completed_seed_for_continue_watching() {
        return false;
    }
    if entry.source != SOURCE_TRAKT_PLAYBACK {
        return true;
    }
    let Some(percent) = entry.normalized_progress_percent() else {
        return false;
    };
    if percent < TRAKT_PLAYBACK_NEXT_UP_SEED_PERCENT_THRESHOLD {
        return false;
    }
    (0..=OPTIMISTIC_NEXT_UP_SEED_WINDOW_MS).contains(&(now_ms - entry.last_updated_epoch_ms))
}

/// `removals`: the playback rows removed here, hidden until a sync confirms it or three
/// minutes pass.
#[derive(Debug, Default)]
pub struct TraktRemovals(HashMap<(String, i32, i32), i64>);

/// `removalKey`.
fn removal_key(content_id: &str, season: Option<i32>, episode: Option<i32>) -> (String, i32, i32) {
    (
        canonical_content_id(content_id),
        season.unwrap_or(-1),
        episode.unwrap_or(-1),
    )
}

impl TraktRemovals {
    /// `applyOptimisticRemoval`.
    pub fn apply(&mut self, entries: &[WatchProgressEntry], now_ms: i64) {
        for entry in entries {
            self.0.insert(
                removal_key(&entry.parent_meta_id, entry.season_number, entry.episode_number),
                now_ms + OPTIMISTIC_REMOVAL_TTL_MS,
            );
        }
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    /// `isRemoved`: only paused playbacks can be removed.
    fn is_removed(&self, entry: &WatchProgressEntry) -> bool {
        entry.source == SOURCE_TRAKT_PLAYBACK
            && [
                removal_key(&entry.parent_meta_id, entry.season_number, entry.episode_number),
                removal_key(&entry.parent_meta_id, None, None),
            ]
            .iter()
            .any(|key| self.0.contains_key(key))
    }
}

/// The paused episodes of the snapshot rows, in the Trakt numbering: their addon numbers are
/// looked up in the background.
pub fn in_progress_episodes(projection: &TraktSnapshotProjection) -> Vec<&WatchProgressEntry> {
    projection
        .progress
        .iter()
        .filter(|entry| {
            !entry.is_completed && entry.season_number.is_some() && entry.episode_number.is_some()
        })
        .collect()
}

/// `snapshot().entries`: the 300 latest shows, the paused playbacks in the addon numbering when
/// `known` has it, and the next-up seeds, without the removed rows.
pub fn provider_entries(
    projection: &TraktSnapshotProjection,
    prefer_furthest_episode: bool,
    removals: &mut TraktRemovals,
    now_ms: i64,
    known: impl Fn(&str, i32, i32) -> Option<EpisodeMappingEntry>,
) -> Vec<WatchProgressEntry> {
    removals.0.retain(|_, expires_at| *expires_at > now_ms);
    let mut history = 0;
    projection
        .progress
        .iter()
        .filter(|entry| {
            if entry.source != SOURCE_TRAKT_HISTORY {
                return true;
            }
            history += 1;
            history <= MAX_RECENT_HISTORY_SHOWS
        })
        .map(|entry| {
            let number = entry.season_number.zip(entry.episode_number);
            match number {
                Some((season, episode)) if !entry.is_completed => {
                    known(&entry.parent_meta_id, season, episode)
                        .map_or_else(|| entry.clone(), |addon| entry_in_addon_numbering(entry, &addon))
                }
                _ => entry.clone(),
            }
        })
        .chain(projection.next_up(prefer_furthest_episode).iter().cloned())
        .filter(|entry| !removals.is_removed(entry))
        .collect()
}

#[cfg(test)]
mod tests;
