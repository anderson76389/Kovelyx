//! `TraktMutationReceiptTest.kt`.

use super::super::projection::TraktSnapshotProjection;
use super::super::test_support::*;
use super::*;

const NOW: i64 = 1_796_810_400_000;
const PAUSED_AT: &str = "2026-06-21T18:33:04Z";

fn show_change(ids: TraktSyncIds, episodes: &[(i32, i32)]) -> TraktReceiptShow {
    TraktReceiptShow {
        media: media(ids, None),
        episodes: episodes.to_vec(),
    }
}

fn numbers_of(show: &TraktSyncShow) -> Vec<(i32, i32)> {
    show.episodes
        .iter()
        .map(|episode| (episode.season, episode.number))
        .collect()
}

#[test]
fn marking_an_episode_watched_adds_it_and_clears_its_playback_like_trakt_does() {
    let snapshot = TraktSyncSnapshot {
        playback: vec![
            episode_playback(1, &second_show(), 2, 1, 40.0, PAUSED_AT),
            episode_playback(2, &second_show(), 2, 2, 10.0, PAUSED_AT),
        ]
        .into(),
        ..synced_snapshot(vec![a_movie()], vec![second_show()])
    };
    let updated = snapshot.apply_receipt(&TraktMutationReceipt::HistoryAdded {
        movies: Vec::new(),
        shows: vec![show_change(ids(Some("tt1000002"), None, None), &[(2, 1)])],
        watched_at_ms: NOW,
    });
    let show = &updated.watched_shows[0];
    assert_eq!(numbers_of(show), [(1, 7), (1, 8), (2, 1)]);
    assert_eq!(show.last_watched_at_ms, Some(NOW));
    assert_eq!(show.media, second_show().media);
    assert_eq!(updated.playback.len(), 1);
    assert_eq!(updated.playback[0].id, 2);
    assert!(updated.watched_movies.is_same(&snapshot.watched_movies));
    let projection = TraktSnapshotProjection::create(&updated);
    assert_eq!(projection.next_up(false)[0].season_number, Some(2));
}

#[test]
fn a_new_show_is_added_and_a_rewatched_movie_counts_one_more_play() {
    let snapshot = synced_snapshot(vec![a_movie()], Vec::new());
    let updated = snapshot.apply_receipt(&TraktMutationReceipt::HistoryAdded {
        movies: vec![media(ids(None, Some(278), None), None)],
        shows: vec![show_change(ids(Some("tt5"), Some(1396), None), &[(1, 1), (1, 2)])],
        watched_at_ms: NOW,
    });
    assert_eq!(updated.watched_movies.len(), 1);
    assert_eq!(updated.watched_movies[0].plays, 2);
    assert_eq!(updated.watched_movies[0].last_watched_at_ms, Some(NOW));
    let projection = TraktSnapshotProjection::create(&updated);
    assert_eq!(numbers(&projection, "tmdb:1396"), [(1, 1), (1, 2)]);
}

#[test]
fn removing_history_drops_the_episodes_and_an_emptied_show() {
    let snapshot = synced_snapshot(vec![a_movie()], vec![first_show(), second_show()]);
    let updated = snapshot.apply_receipt(&TraktMutationReceipt::HistoryRemoved {
        movies: vec![ids(Some("tt1000003"), None, None)],
        shows: vec![
            show_change(ids(None, Some(1001), None), &[(1, 2)]),
            show_change(ids(Some("tt1000002"), None, None), &[(1, 7), (1, 8)]),
        ],
    });
    assert!(updated.watched_movies.is_empty());
    assert_eq!(updated.watched_shows.len(), 1);
    assert_eq!(numbers_of(&updated.watched_shows[0]), [(1, 1), (1, 3)]);
}

#[test]
fn a_pause_replaces_the_playback_of_the_same_episode_and_removed_ones_leave() {
    let snapshot = TraktSyncSnapshot {
        playback: vec![
            episode_playback(1, &second_show(), 2, 1, 18.0, PAUSED_AT),
            movie_playback(2, &a_movie(), 30.0, PAUSED_AT),
        ]
        .into(),
        ..synced_snapshot(Vec::new(), Vec::new())
    };
    let paused = episode_playback(-NOW, &second_show(), 2, 1, 55.0, PAUSED_AT);
    let updated = snapshot.apply_receipt(&TraktMutationReceipt::PlaybackPaused(paused));
    let progress: Vec<(i64, f32)> = updated
        .playback
        .iter()
        .map(|item| (item.id, item.progress))
        .collect();
    assert_eq!(progress, [(2, 30.0), (-NOW, 55.0)]);

    let removed = snapshot.apply_receipt(&TraktMutationReceipt::PlaybackRemoved(HashSet::from([2])));
    assert_eq!(removed.playback.len(), 1);
    assert_eq!(removed.playback[0].id, 1);
}

#[test]
fn a_rating_replaces_the_old_one_only_once_the_ratings_were_read() {
    let change = |rating| TraktMutationReceipt::RatingChanged {
        kind: TraktRatingType::Movie,
        media: a_movie().media,
        rating,
        rated_at_ms: NOW,
        season: None,
        number: None,
    };
    let snapshot = synced_snapshot(Vec::new(), Vec::new());
    let rated = snapshot
        .apply_receipt(&change(Some(4)))
        .apply_receipt(&change(Some(9)));
    let ratings = rated.ratings.as_ref().unwrap();
    assert_eq!(ratings.len(), 1);
    assert_eq!(ratings[0].rating, 9);
    assert!(rated.apply_receipt(&change(None)).ratings.unwrap().is_empty());
    let unread = TraktSyncSnapshot {
        ratings: None,
        ..snapshot
    };
    assert_eq!(unread.apply_receipt(&change(Some(4))).ratings, None);
}
