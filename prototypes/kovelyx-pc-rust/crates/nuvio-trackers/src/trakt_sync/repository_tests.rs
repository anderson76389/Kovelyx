//! `TraktSyncRepositoryTest.kt`.

use std::sync::atomic::Ordering::SeqCst;

use super::super::engine::AUTOMATIC_REFRESH_INTERVAL_MS;
use super::super::receipt::TraktReceiptShow;
use super::super::test_support::*;
use super::*;

use TrackingRefreshIntent::{Automatic, Invalidated, UserInitiated};

fn added(season: i32, episode: i32, at: i64) -> TraktMutationReceipt {
    TraktMutationReceipt::HistoryAdded {
        movies: Vec::new(),
        shows: vec![TraktReceiptShow {
            media: second_show().media,
            episodes: vec![(season, episode)],
        }],
        watched_at_ms: at,
    }
}

#[tokio::test]
async fn a_stored_snapshot_is_served_before_any_request() {
    let harness = Harness::default();
    let mut snapshot = synced_snapshot(Vec::new(), vec![first_show()]);
    snapshot.last_checked_at_epoch_ms = Some(harness.sync.now());
    harness.store.seed(1, &snapshot);

    harness.sync.await_loaded().await;

    assert!(harness.sync.state().has_loaded);
    assert_eq!(
        numbers(&harness.sync.projection(), "tt1000001"),
        [(1, 1), (1, 2), (1, 3)]
    );
    harness.sync.refresh(Automatic).await;
    assert_eq!(harness.remote.activities_calls(), 0);
}

#[tokio::test]
async fn a_sync_is_stored_for_the_profile_and_survives_a_restart() {
    let harness = Harness::default();
    harness.sync.refresh(Invalidated).await;
    assert!(harness.sync.state().snapshot.is_initialized);

    let restarted = Harness::with_store(Arc::clone(&harness.store));
    restarted.sync.await_loaded().await;
    let projection = restarted.sync.projection();
    assert_eq!(numbers(&projection, "tt1000002"), [(1, 7), (1, 8)]);
    assert!(projection.watched_movie_ids.contains("tt1000003"));
    assert_eq!(restarted.sync.state().snapshot, harness.sync.state().snapshot);
}

#[tokio::test]
async fn a_sync_without_changes_does_not_rewrite_the_stored_snapshot() {
    let harness = Harness::default();
    harness.sync.refresh(Invalidated).await;
    assert_eq!(harness.store.saves.load(SeqCst), 1);

    harness.sync.refresh(UserInitiated).await;
    assert_eq!(harness.store.saves.load(SeqCst), 1);
    assert_eq!(harness.store.playback_saves.load(SeqCst), 0);

    harness.remote.activities.lock().unwrap().all = Some("2026-12-09T09:30:00.000Z".into());
    harness.sync.refresh(UserInitiated).await;
    assert_eq!(harness.store.saves.load(SeqCst), 1);
    assert_eq!(harness.store.playback_saves.load(SeqCst), 1);
    let restarted = Harness::with_store(Arc::clone(&harness.store));
    restarted.sync.await_loaded().await;
    assert_eq!(
        restarted.sync.state().snapshot.activities.unwrap().all.as_deref(),
        Some("2026-12-09T09:30:00.000Z")
    );
}

#[tokio::test]
async fn a_pause_stores_only_the_playback_and_survives_a_restart() {
    let harness = Harness::default();
    harness.sync.refresh(Invalidated).await;
    let paused = episode_playback(7, &second_show(), 1, 8, 40.0, "2026-12-09T10:00:00Z");

    harness
        .sync
        .commit(&TraktMutationReceipt::PlaybackPaused(paused.clone()))
        .await;

    assert_eq!(harness.store.saves.load(SeqCst), 1);
    assert_eq!(harness.store.playback_saves.load(SeqCst), 1);
    assert_eq!(numbers(&harness.sync.projection(), "tt1000002"), [(1, 7), (1, 8)]);
    assert_eq!(harness.sync.projection().progress[0].progress_percent, Some(40.0));
    let restarted = Harness::with_store(Arc::clone(&harness.store));
    restarted.sync.await_loaded().await;
    assert_eq!(restarted.sync.state().snapshot.playback.to_vec(), [paused]);
}

#[tokio::test]
async fn playback_stored_for_an_older_snapshot_is_ignored() {
    let harness = Harness::default();
    harness.sync.refresh(Invalidated).await;
    let paused = episode_playback(7, &second_show(), 1, 8, 40.0, "2026-12-09T10:00:00Z");
    harness
        .sync
        .commit(&TraktMutationReceipt::PlaybackPaused(paused))
        .await;
    let stale = harness.store.playback.lock().unwrap()[&1].clone();
    harness.sync.commit(&added(2, 1, harness.sync.now())).await;
    let stale = stale.replace("\"progress\":40.0", "\"progress\":75.0");
    assert!(stale.contains("\"progress\":75.0"));
    harness.store.playback.lock().unwrap().insert(1, stale);

    let restarted = Harness::with_store(Arc::clone(&harness.store));
    restarted.sync.await_loaded().await;
    let snapshot = restarted.sync.state().snapshot;
    assert_eq!(snapshot.playback[0].progress, 40.0);
    assert_eq!(snapshot.watched_shows[0].episodes.len(), 3);
}

#[tokio::test]
async fn a_failed_sync_keeps_the_stored_snapshot_and_backs_off() {
    let harness = Harness::default();
    harness
        .store
        .seed(1, &synced_snapshot(Vec::new(), vec![first_show()]));
    harness.remote.fail.store(true, SeqCst);

    harness.sync.refresh(UserInitiated).await;

    let state = harness.sync.state();
    assert_eq!(state.error_message.as_deref(), Some("offline"));
    assert!(!state.is_loading);
    assert_eq!(state.snapshot.watched_shows.to_vec(), [first_show()]);
    assert!(!harness.sync.projection().watched_show_episodes.is_empty());
    assert_eq!(harness.remote.activities_calls(), 1);

    harness.sync.refresh(Automatic).await;
    assert_eq!(harness.remote.activities_calls(), 1);
    harness.sync.refresh(UserInitiated).await;
    assert_eq!(harness.remote.activities_calls(), 2);
    harness.clock.fetch_add(60_000, SeqCst);
    harness.sync.refresh(Automatic).await;
    assert_eq!(harness.remote.activities_calls(), 3);
}

#[tokio::test]
async fn automatic_refreshes_wait_for_the_interval() {
    let harness = Harness::default();
    harness.sync.refresh(Automatic).await;
    assert_eq!(harness.remote.activities_calls(), 1);
    harness.clock.fetch_add(AUTOMATIC_REFRESH_INTERVAL_MS - 1, SeqCst);
    harness.sync.refresh(Automatic).await;
    assert_eq!(harness.remote.activities_calls(), 1);
    harness.clock.fetch_add(1, SeqCst);
    harness.sync.refresh(Automatic).await;
    assert_eq!(harness.remote.activities_calls(), 2);
}

#[tokio::test]
async fn nothing_is_requested_while_signed_out() {
    let harness = Harness::default();
    harness.authenticated.store(false, SeqCst);
    harness.sync.refresh(UserInitiated).await;
    assert_eq!(harness.remote.activities_calls(), 0);
    assert!(!harness.sync.state().snapshot.is_initialized);
}

#[tokio::test]
async fn a_committed_receipt_is_projected_and_stored() {
    let harness = Harness::default();
    harness.sync.refresh(Invalidated).await;
    harness.sync.commit(&added(2, 1, harness.sync.now())).await;
    assert_eq!(
        numbers(&harness.sync.projection(), "tt1000002"),
        [(1, 7), (1, 8), (2, 1)]
    );
    assert_eq!(
        harness.store.stored(1).unwrap().watched_shows[0].episodes.len(),
        3
    );
}

#[tokio::test]
async fn profiles_keep_separate_snapshots() {
    let harness = Harness::default();
    harness
        .store
        .seed(2, &synced_snapshot(Vec::new(), vec![first_show()]));
    harness.sync.refresh(Invalidated).await;

    harness.sync.on_profile_changed(2);
    assert!(harness.sync.projection().watched_show_episodes.is_empty());
    harness.sync.await_loaded().await;

    let projection = harness.sync.projection();
    assert!(numbers(&projection, "tt1000002").is_empty());
    assert_eq!(numbers(&projection, "tt1000001"), [(1, 1), (1, 2), (1, 3)]);
    assert!(harness.store.stored(1).is_some());
}

#[tokio::test]
async fn signing_out_clears_the_profile_snapshot() {
    let harness = Harness::default();
    harness.sync.refresh(Invalidated).await;
    harness.sync.clear_current_profile().await;
    assert!(harness.store.stored(1).is_none());
    let state = harness.sync.state();
    assert!(state.has_loaded);
    assert!(!state.snapshot.is_initialized);
    assert!(harness.sync.projection().watched_show_episodes.is_empty());
}

/// The answers of a sync that was running when the profile changed belong to nobody.
#[tokio::test]
async fn a_sync_that_outlives_its_profile_is_dropped() {
    let harness = Harness::default();
    harness.sync.await_loaded().await;
    let scope = harness.sync.scope();
    harness.sync.on_profile_changed(2);
    harness.sync.refresh_snapshot(scope).await;
    assert_eq!(harness.remote.activities_calls(), 0);
    assert!(harness.store.payloads.lock().unwrap().is_empty());
}
