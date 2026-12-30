//! `LibraryStatusRulesTest.kt` (upstream PR #3021).

use super::*;
use TrackingListStatus::{Completed, Dropped, OnHold, PlanToWatch, Watching};

fn item(id: &str, kind: &str, status: Option<TrackingListStatus>, updated: i64) -> LibraryItem {
    LibraryItem {
        id: id.into(),
        kind: kind.into(),
        name: id.into(),
        saved_at_epoch_ms: 1,
        status,
        status_updated_at: updated,
        ..LibraryItem::default()
    }
}

fn watched(id: &str, at: i64, episode: Option<(i32, i32)>) -> WatchedItem {
    let kind = if episode.is_none() { "movie" } else { "series" };
    let mut item = WatchedItem::new(id, kind, id, episode.map(|e| e.0), episode.map(|e| e.1));
    item.marked_at_epoch_ms = at;
    item
}

fn progress(id: &str, at: i64, percent: f32, episode: Option<(i32, i32)>) -> WatchProgressEntry {
    let kind = if episode.is_none() { "movie" } else { "series" };
    let mut entry = WatchProgressEntry::new(kind, id, kind, id, id);
    entry.season_number = episode.map(|e| e.0);
    entry.episode_number = episode.map(|e| e.1);
    entry.last_position_ms = (percent * 60_000.0) as i64;
    entry.duration_ms = 6_000_000;
    entry.last_updated_epoch_ms = at;
    entry
}

fn change(id: &str, kind: &str, status: TrackingListStatus, at: i64) -> LibraryStatusChange {
    LibraryStatusChange {
        content_id: id.into(),
        content_type: kind.into(),
        status,
        status_updated_at: at,
    }
}

/// `fullyWatchedSeriesKeys` of the listed ids.
fn complete<'a>(ids: &'a [&'a str]) -> impl Fn(&str, &str) -> bool + 'a {
    |_, id| ids.contains(&id)
}

fn none(_: &str, _: &str) -> bool {
    false
}

#[test]
fn a_finished_movie_becomes_completed_at_the_watch_time() {
    let movie = [item("m", "movie", Some(PlanToWatch), 10)];
    assert_eq!(
        status_changes(&movie, &[], &[watched("m", 50, None)], none),
        [change("m", "movie", Completed, 50)]
    );
    assert_eq!(
        status_changes(&movie, &[progress("m", 50, 95.0, None)], &[], none),
        [change("m", "movie", Completed, 50)]
    );
    // Only playing: it stays put.
    assert!(status_changes(&movie, &[progress("m", 50, 40.0, None)], &[], none).is_empty());
    // A rewatch in progress does not complete it again.
    let dropped = [item("m", "movie", Some(Dropped), 10)];
    assert!(
        status_changes(
            &dropped,
            &[progress("m", 80, 30.0, None)],
            &[watched("m", 50, None)],
            none
        )
        .is_empty()
    );
}

#[test]
fn playing_a_series_moves_it_to_watching_from_any_other_status() {
    for status in [PlanToWatch, OnHold, Dropped, Completed] {
        assert_eq!(
            status_changes(
                &[item("s", "series", Some(status), 10)],
                &[progress("s", 60, 20.0, Some((2, 1)))],
                &[],
                none
            ),
            [change("s", "series", Watching, 60)]
        );
    }
}

#[test]
fn a_fully_watched_series_becomes_completed_whatever_type_it_was_saved_as() {
    assert_eq!(
        status_changes(
            &[item("s", "anime", Some(Watching), 10)],
            &[],
            &[watched("s", 70, Some((1, 12)))],
            complete(&["s"])
        ),
        [change("s", "anime", Completed, 70)]
    );
}

#[test]
fn a_status_picked_after_the_last_watch_is_kept() {
    let items = [
        item("s", "series", Some(OnHold), 90),
        item("m", "movie", Some(PlanToWatch), 90),
    ];
    assert!(
        status_changes(
            &items,
            &[progress("s", 60, 20.0, Some((1, 3)))],
            &[watched("m", 50, None)],
            none
        )
        .is_empty()
    );
}

#[test]
fn an_automatic_watching_is_upgraded_once_the_series_is_known_to_be_done() {
    let items = [
        item("s", "series", Some(Watching), 70),
        item("t", "series", Some(Watching), 71),
    ];
    assert_eq!(
        status_changes(
            &items,
            &[],
            &[watched("s", 70, Some((1, 8))), watched("t", 70, Some((1, 8)))],
            complete(&["s", "t"])
        ),
        [change("s", "series", Completed, 71)]
    );
}

#[test]
fn items_without_history_or_of_other_types_are_ignored() {
    let items = [
        item("quiet", "series", Some(PlanToWatch), 0),
        item("channel", "channel", Some(PlanToWatch), 0),
    ];
    assert!(
        status_changes(
            &items,
            &[progress("channel", 60, 20.0, None)],
            &[watched("channel", 60, None)],
            none
        )
        .is_empty()
    );
    // Without a stored status an item counts as planned.
    let unset = [item("m", "movie", None, 0), item("n", "movie", None, 0)];
    assert_eq!(
        status_changes(&unset, &[], &[watched("m", 5, None)], none),
        [change("m", "movie", Completed, 5)]
    );
}

#[test]
fn a_new_item_takes_its_status_from_the_watch_history() {
    let progress = [
        progress("started", 40, 50.0, Some((1, 2))),
        progress("playing", 30, 40.0, None),
    ];
    let watched = [watched("seen", 30, None), watched("finished", 20, Some((1, 1)))];
    let initial = |id: &str, kind: &str, status, updated| {
        initial_status(
            &item(id, kind, status, updated),
            &progress,
            &watched,
            complete(&["finished"]),
        )
    };
    assert_eq!(initial("unseen", "movie", None, 0), PlanToWatch);
    assert_eq!(initial("seen", "movie", None, 0), Completed);
    assert_eq!(initial("playing", "movie", None, 0), PlanToWatch);
    assert_eq!(initial("started", "series", None, 0), Watching);
    assert_eq!(initial("finished", "series", None, 0), Completed);
    // The current status does not count.
    assert_eq!(initial("started", "series", Some(Watching), 999), Watching);
}
