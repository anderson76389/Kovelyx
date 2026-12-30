//! `TraktSnapshotProjectionTest.kt`.

use super::super::test_support::*;
use super::*;
use crate::trakt_sync::models::TraktSyncMedia;

fn snapshot(
    movies: Vec<TraktSyncMovie>,
    shows: Vec<TraktSyncShow>,
    playback: Vec<TraktSyncPlayback>,
    dropped: Vec<TraktSyncMedia>,
) -> TraktSyncSnapshot {
    TraktSyncSnapshot {
        playback: playback.into(),
        dropped_shows: dropped.into(),
        ..synced_snapshot(movies, shows)
    }
}

fn shows(shows: Vec<TraktSyncShow>) -> TraktSnapshotProjection {
    TraktSnapshotProjection::create(&snapshot(Vec::new(), shows, Vec::new(), Vec::new()))
}

fn number(entry: &WatchProgressEntry) -> (Option<i32>, Option<i32>) {
    (entry.season_number, entry.episode_number)
}

#[test]
fn a_playback_change_projects_the_same_as_a_full_rebuild() {
    let before = snapshot(
        vec![a_movie()],
        vec![first_show(), second_show()],
        vec![episode_playback(
            1,
            &second_show(),
            1,
            8,
            30.0,
            "2026-12-08T20:00:00Z",
        )],
        Vec::new(),
    );
    let after = TraktSyncSnapshot {
        playback: vec![
            episode_playback(1, &second_show(), 1, 8, 95.0, "2026-12-09T20:00:00Z"),
            episode_playback(2, &first_show(), 1, 4, 20.0, "2026-12-09T21:00:00Z"),
            movie_playback(3, &a_movie(), 50.0, "2026-12-09T22:00:00Z"),
        ]
        .into(),
        ..before.clone()
    };
    let updated = TraktSnapshotProjection::create(&before).with_updated_playback(&after);
    let rebuilt = TraktSnapshotProjection::create(&after);
    assert_eq!(rebuilt.progress, updated.progress);
    assert_eq!(rebuilt.next_up(true), updated.next_up(true));
    assert_eq!(rebuilt.watched_items, updated.watched_items);
    assert_eq!(rebuilt.extra_watched_keys, updated.extra_watched_keys);
}

#[test]
fn watched_episodes_are_published_under_every_show_id() {
    let projection = shows(vec![first_show()]);
    for id in ["tt1000001", "tmdb:1001", "trakt:2001"] {
        assert_eq!(numbers(&projection, id), [(1, 1), (1, 2), (1, 3)]);
    }
    assert_eq!(
        projection.show_id_siblings["tt1000001"],
        HashSet::from(["tmdb:1001".to_string(), "trakt:2001".to_string()])
    );
}

#[test]
fn watched_items_carry_every_episode_and_their_keys_are_announced() {
    let projection = TraktSnapshotProjection::create(&snapshot(
        vec![a_movie()],
        vec![first_show()],
        Vec::new(),
        Vec::new(),
    ));
    let episodes: Vec<&WatchedItem> = projection
        .watched_items
        .iter()
        .filter(|item| item.kind == "series")
        .collect();
    assert_eq!(episodes.len(), 3);
    assert!(episodes.iter().all(|item| item.id == "tt1000001"));
    for item in &projection.watched_items {
        let key = watched_item_key(&item.kind, &item.id, item.season, item.episode);
        assert!(projection.extra_watched_keys.contains(&key), "{key}");
    }
    for key in [
        watched_item_key("series", "tmdb:1001", Some(1), Some(2)),
        watched_item_key("movie", "tmdb:278", None, None),
    ] {
        assert!(projection.extra_watched_keys.contains(&key), "{key}");
    }
}

#[test]
fn episodes_watched_before_a_reset_no_longer_count() {
    let rewatch = trakt_show(
        Some("tt5"),
        5,
        55,
        "Rewatched",
        Some("2026-01-01T00:00:00Z"),
        vec![
            watched_episode(1, 1, "2020-03-01T20:00:00Z"),
            watched_episode(1, 2, "2020-03-02T20:00:00Z"),
            watched_episode(1, 3, "2026-02-01T20:00:00Z"),
        ],
    );
    let projection = shows(vec![rewatch]);
    assert_eq!(numbers(&projection, "tt5"), [(1, 3)]);
    assert_eq!(projection.watched_items.len(), 1);
    assert_eq!(projection.watched_items[0].episode, Some(3));
    assert!(
        !projection
            .extra_watched_keys
            .contains(&watched_item_key("series", "tt5", Some(1), Some(1)))
    );
    assert_eq!(number(&projection.next_up(false)[0]), (Some(1), Some(3)));
}

#[test]
fn a_show_reset_with_nothing_watched_since_has_no_seed() {
    let projection = shows(vec![trakt_show(
        Some("tt5"),
        5,
        55,
        "Reset",
        Some("2026-01-01T00:00:00Z"),
        vec![watched_episode(1, 1, "2020-03-01T20:00:00Z")],
    )]);
    assert!(projection.next_up(true).is_empty());
    assert!(projection.progress.is_empty());
    assert!(numbers(&projection, "tt5").is_empty());
}

#[test]
fn next_up_follows_the_latest_or_the_furthest_episode_without_specials() {
    let projection = shows(vec![trakt_show(
        Some("tt5"),
        5,
        55,
        "Show",
        None,
        vec![
            watched_episode(2, 4, "2026-01-01T00:00:00Z"),
            watched_episode(1, 2, "2026-03-01T00:00:00Z"),
            watched_episode(0, 1, "2026-04-01T00:00:00Z"),
        ],
    )]);
    let recent = &projection.next_up(false)[0];
    assert_eq!(number(recent), (Some(1), Some(2)));
    assert_eq!(recent.source, SOURCE_TRAKT_SHOW_PROGRESS);
    assert_eq!(number(&projection.next_up(true)[0]), (Some(2), Some(4)));
}

#[test]
fn an_id_shared_by_two_shows_is_ambiguous_and_seeds_by_tmdb() {
    let show = |tmdb, trakt, title: &str, episode, at: &str| {
        trakt_show(
            Some("tt9"),
            tmdb,
            trakt,
            title,
            None,
            vec![watched_episode(1, episode, at)],
        )
    };
    let projection = shows(vec![
        show(10, 100, "Anthology", 8, "2026-01-01T00:00:00Z"),
        show(11, 110, "Anthology Two", 2, "2026-02-01T00:00:00Z"),
    ]);
    assert_eq!(
        projection.show_id_siblings["tt9"],
        HashSet::from([AMBIGUOUS_SIBLING.to_string()])
    );
    assert!(numbers(&projection, "tt9").is_empty());
    assert_eq!(numbers(&projection, "tmdb:10"), [(1, 8)]);
    assert_eq!(numbers(&projection, "tmdb:11"), [(1, 2)]);
    let seeds: Vec<&str> = projection
        .next_up(false)
        .iter()
        .map(|entry| entry.parent_meta_id.as_str())
        .collect();
    assert_eq!(seeds, ["tmdb:11", "tmdb:10"]);
    assert!(projection.watched_items.iter().all(|item| item.id != "tt9"));
}

#[test]
fn continue_watching_keeps_one_history_row_per_show_and_the_paused_playback() {
    let projection = TraktSnapshotProjection::create(&snapshot(
        Vec::new(),
        vec![first_show(), second_show()],
        vec![episode_playback(
            7,
            &second_show(),
            2,
            1,
            18.05,
            "2026-06-21T18:33:04Z",
        )],
        Vec::new(),
    ));
    let playback = &projection.progress[0];
    assert_eq!(playback.source, SOURCE_TRAKT_PLAYBACK);
    assert_eq!(playback.parent_meta_id, "tt1000002");
    assert_eq!(number(playback), (Some(2), Some(1)));
    assert_eq!(playback.progress_percent, Some(18.05));
    assert_eq!(playback.episode_title.as_deref(), Some("Episode 1"));
    let history: Vec<&WatchProgressEntry> = projection
        .progress
        .iter()
        .filter(|entry| entry.source == SOURCE_TRAKT_HISTORY)
        .collect();
    assert_eq!(history.len(), 2);
    assert_eq!(history[0].parent_meta_id, "tt1000002");
    assert_eq!(number(history[0]), (Some(1), Some(8)));
    assert_eq!(history[1].parent_meta_id, "tt1000001");
}

#[test]
fn a_playback_of_a_watched_episode_is_hidden_once_it_is_complete() {
    let projection = TraktSnapshotProjection::create(&snapshot(
        Vec::new(),
        vec![second_show()],
        vec![
            episode_playback(1, &second_show(), 1, 7, 95.0, "2026-06-12T20:00:00Z"),
            episode_playback(2, &second_show(), 1, 8, 30.0, "2026-06-12T21:00:00Z"),
        ],
        Vec::new(),
    ));
    // The paused episode resumes over its watched row.
    assert_eq!(projection.progress.len(), 1);
    let row = &projection.progress[0];
    assert_eq!(row.source, SOURCE_TRAKT_PLAYBACK);
    assert_eq!(number(row), (Some(1), Some(8)));
    assert_eq!(row.progress_percent, Some(30.0));
}

#[test]
fn dropped_shows_leave_continue_watching_and_next_up() {
    let projection = TraktSnapshotProjection::create(&snapshot(
        Vec::new(),
        vec![first_show(), second_show()],
        vec![episode_playback(
            5,
            &second_show(),
            2,
            1,
            30.0,
            "2026-06-12T21:00:00Z",
        )],
        vec![media(ids(Some("tt1000002"), Some(1002), Some(2002)), None)],
    ));
    assert!(projection.is_hidden("tt1000002"));
    assert!(projection.is_hidden("tmdb:1002"));
    assert!(!projection.is_hidden("tt1000001"));
    let shown: Vec<&str> = projection
        .progress
        .iter()
        .chain(projection.next_up(false))
        .map(|entry| entry.parent_meta_id.as_str())
        .collect();
    assert_eq!(shown, ["tt1000001", "tt1000001"]);
    // They stay watched.
    assert_eq!(numbers(&projection, "tt1000002"), [(1, 7), (1, 8)]);
}

#[test]
fn watched_movies_match_by_any_id_and_paused_movies_stay_in_progress() {
    let other = trakt_movie("tt7", 7, 70, "Another Movie", "2026-01-01T00:00:00Z");
    let mut unplayed = trakt_movie("tt8", 8, 80, "Unplayed", "2026-01-01T00:00:00Z");
    unplayed.plays = 0;
    let projection = TraktSnapshotProjection::create(&snapshot(
        vec![a_movie(), unplayed],
        Vec::new(),
        vec![movie_playback(9, &other, 40.0, "2026-06-01T00:00:00Z")],
        Vec::new(),
    ));
    for id in ["tt1000003", "tmdb:278", "trakt:234"] {
        assert!(projection.watched_movie_ids.contains(id), "{id}");
    }
    assert!(!projection.watched_movie_ids.contains("tt7"));
    assert!(!projection.watched_movie_ids.contains("tt8"));
    assert_eq!(projection.watched_items.len(), 1);
    assert_eq!(projection.progress.len(), 1);
    let movie = &projection.progress[0];
    assert_eq!(
        (movie.content_type.as_str(), movie.parent_meta_id.as_str()),
        ("movie", "tt7")
    );
    assert!(!movie.is_completed);
}
