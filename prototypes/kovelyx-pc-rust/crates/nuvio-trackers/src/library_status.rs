//! `LibraryStatusRules.kt` (upstream PR #3021): the Nuvio library statuses follow watch
//! activity.

use std::collections::HashMap;

use nuvio_core::library::{LibraryItem, LibraryStatusChange, TrackingListStatus};

use crate::progress::WatchProgressEntry;
use crate::watched::WatchedItem;

/// `LibrarySeriesTypes`.
pub const LIBRARY_SERIES_TYPES: [&str; 5] = ["series", "tv", "show", "tvshow", "anime"];

/// `LibraryStatusRules.changes`: the statuses the activity moves. `fully_watched` answers for a
/// series (`fullyWatchedSeriesKeys`).
pub fn status_changes(
    items: &[LibraryItem],
    progress: &[WatchProgressEntry],
    watched: &[WatchedItem],
    fully_watched: impl Fn(&str, &str) -> bool,
) -> Vec<LibraryStatusChange> {
    if items.is_empty() {
        return Vec::new();
    }
    let mut progress_by_id: HashMap<&str, Vec<&WatchProgressEntry>> = HashMap::new();
    for entry in progress {
        progress_by_id
            .entry(entry.parent_meta_id.as_str())
            .or_default()
            .push(entry);
    }
    let mut watched_by_id: HashMap<&str, Vec<&WatchedItem>> = HashMap::new();
    for item in watched {
        watched_by_id.entry(item.id.as_str()).or_default().push(item);
    }
    items
        .iter()
        .filter_map(|item| {
            change(
                item,
                progress_by_id
                    .get(item.id.as_str())
                    .map_or(&[][..], Vec::as_slice),
                watched_by_id.get(item.id.as_str()).map_or(&[][..], Vec::as_slice),
                fully_watched(&item.kind, &item.id),
            )
        })
        .collect()
}

/// `LibraryStatusRules.initialStatus`: what a title saved now starts with.
pub fn initial_status(
    item: &LibraryItem,
    progress: &[WatchProgressEntry],
    watched: &[WatchedItem],
    fully_watched: impl Fn(&str, &str) -> bool,
) -> TrackingListStatus {
    let mut unset = item.clone();
    unset.status = None;
    unset.status_updated_at = 0;
    status_changes(std::slice::from_ref(&unset), progress, watched, fully_watched)
        .first()
        .map_or(TrackingListStatus::PlanToWatch, |change| change.status)
}

fn change(
    item: &LibraryItem,
    progress: &[&WatchProgressEntry],
    watched: &[&WatchedItem],
    series_fully_watched: bool,
) -> Option<LibraryStatusChange> {
    let is_movie = item.kind.eq_ignore_ascii_case("movie");
    let series_like = LIBRARY_SERIES_TYPES.contains(&item.kind.trim().to_lowercase().as_str());
    if !is_movie && !series_like {
        return None;
    }
    let last_watched = watched
        .iter()
        .map(|item| item.normalized_marked_at().marked_at_epoch_ms)
        .max()
        .unwrap_or(0);
    let last_completed = progress
        .iter()
        .filter(|entry| entry.is_effectively_completed())
        .map(|entry| entry.last_updated_epoch_ms)
        .max()
        .unwrap_or(0)
        .max(last_watched);
    let last_played = progress
        .iter()
        .filter(|entry| is_in_progress(entry))
        .map(|entry| entry.last_updated_epoch_ms)
        .max()
        .unwrap_or(0);
    let last_activity = last_completed.max(last_played);
    if last_activity <= 0 {
        return None;
    }
    let target = if is_movie {
        (last_completed >= last_played).then_some(TrackingListStatus::Completed)?
    } else if series_fully_watched {
        TrackingListStatus::Completed
    } else {
        TrackingListStatus::Watching
    };
    let effective = item.effective_status();
    if target == effective {
        return None;
    }
    let status_updated_at = if last_activity > item.status_updated_at {
        last_activity
    } else if last_activity == item.status_updated_at
        && effective == TrackingListStatus::Watching
        && target == TrackingListStatus::Completed
    {
        last_activity + 1
    } else {
        return None;
    };
    Some(LibraryStatusChange {
        content_id: item.id.clone(),
        content_type: item.kind.clone(),
        status: target,
        status_updated_at,
    })
}

fn is_in_progress(entry: &WatchProgressEntry) -> bool {
    !entry.is_effectively_completed()
        && (entry.last_position_ms > 0 || entry.normalized_progress_percent().unwrap_or(0.0) > 0.0)
}

#[cfg(test)]
mod tests;
