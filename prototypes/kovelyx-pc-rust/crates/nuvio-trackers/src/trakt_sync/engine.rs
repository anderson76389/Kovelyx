//! `TraktSyncEngine.kt` and `TraktRefreshPolicy.kt`: what a refresh reads, and when one runs.

use super::models::{TRAKT_SNAPSHOT_SCHEMA_VERSION, TraktSyncActivities, TraktSyncSnapshot};
use super::remote::TraktSyncRemote;
use crate::tracking_media::TrackingRefreshIntent;

/// `TRAKT_AUTOMATIC_REFRESH_INTERVAL_MS`.
pub const AUTOMATIC_REFRESH_INTERVAL_MS: i64 = 5 * 60_000;
/// `TRAKT_ERROR_RETRY_INTERVAL_MS`.
pub const ERROR_RETRY_INTERVAL_MS: i64 = 60_000;

/// `shouldRunTraktRefresh`.
pub fn should_run_trakt_refresh(
    intent: TrackingRefreshIntent,
    last_checked_at_epoch_ms: Option<i64>,
    now_epoch_ms: i64,
    failed_at_epoch_ms: Option<i64>,
) -> bool {
    if intent != TrackingRefreshIntent::Automatic {
        return true;
    }
    if let Some(failed_at) = failed_at_epoch_ms {
        return !(0..ERROR_RETRY_INTERVAL_MS).contains(&(now_epoch_ms - failed_at));
    }
    let Some(last_checked) = last_checked_at_epoch_ms else {
        return true;
    };
    !(0..AUTOMATIC_REFRESH_INTERVAL_MS).contains(&(now_epoch_ms - last_checked))
}

/// `TraktSyncEngine.synchronize`: the activities, then only the lists they say have changed.
pub async fn synchronize<R: TraktSyncRemote>(
    remote: &R,
    current: &TraktSyncSnapshot,
    now_epoch_ms: &(dyn Fn() -> i64 + Send + Sync),
) -> Result<TraktSyncSnapshot, String> {
    let activities = remote.fetch_activities().await?;
    let previous = match &current.activities {
        Some(previous)
            if current.is_initialized && current.schema_version >= TRAKT_SNAPSHOT_SCHEMA_VERSION =>
        {
            previous
        }
        _ => return initial_sync(remote, activities, now_epoch_ms).await,
    };
    if activities.all.is_some() && activities.all == previous.all && current.ratings.is_some() {
        return Ok(TraktSyncSnapshot {
            activities: Some(activities),
            last_checked_at_epoch_ms: Some(now_epoch_ms()),
            ..current.clone()
        });
    }

    let movies_changed = activities.movies_watched_at != previous.movies_watched_at;
    let episodes_changed = activities.episodes_watched_at != previous.episodes_watched_at;
    let playback_changed = movies_changed
        || episodes_changed
        || activities.movies_paused_at != previous.movies_paused_at
        || activities.episodes_paused_at != previous.episodes_paused_at;
    let dropped_changed = activities.shows_dropped_at != previous.shows_dropped_at
        || activities.shows_hidden_at != previous.shows_hidden_at;
    let ratings_changed = current.ratings.is_none()
        || activities.movies_rated_at != previous.movies_rated_at
        || activities.shows_rated_at != previous.shows_rated_at
        || activities.episodes_rated_at != previous.episodes_rated_at;

    let (watched_movies, watched_shows, playback, dropped_shows, ratings) = tokio::try_join!(
        async {
            if movies_changed {
                remote.fetch_watched_movies().await.map(Into::into)
            } else {
                Ok(current.watched_movies.clone())
            }
        },
        async {
            if episodes_changed {
                remote.fetch_watched_shows().await.map(Into::into)
            } else {
                Ok(current.watched_shows.clone())
            }
        },
        async {
            if playback_changed {
                remote.fetch_playback().await.map(Into::into)
            } else {
                Ok(current.playback.clone())
            }
        },
        async {
            if dropped_changed {
                remote.fetch_dropped_shows().await.map(Into::into)
            } else {
                Ok(current.dropped_shows.clone())
            }
        },
        async {
            if ratings_changed {
                remote.fetch_ratings().await.map(|ratings| Some(ratings.into()))
            } else {
                Ok(current.ratings.clone())
            }
        },
    )?;
    let now = now_epoch_ms();
    Ok(TraktSyncSnapshot {
        activities: Some(activities),
        watched_movies,
        watched_shows,
        playback,
        dropped_shows,
        ratings,
        last_synced_at_epoch_ms: Some(now),
        last_checked_at_epoch_ms: Some(now),
        ..current.clone()
    })
}

/// `initialSync`: every list.
async fn initial_sync<R: TraktSyncRemote>(
    remote: &R,
    activities: TraktSyncActivities,
    now_epoch_ms: &(dyn Fn() -> i64 + Send + Sync),
) -> Result<TraktSyncSnapshot, String> {
    let (movies, shows, playback, dropped, ratings) = tokio::try_join!(
        remote.fetch_watched_movies(),
        remote.fetch_watched_shows(),
        remote.fetch_playback(),
        remote.fetch_dropped_shows(),
        remote.fetch_ratings(),
    )?;
    let now = now_epoch_ms();
    Ok(TraktSyncSnapshot {
        schema_version: TRAKT_SNAPSHOT_SCHEMA_VERSION,
        is_initialized: true,
        activities: Some(activities),
        watched_movies: movies.into(),
        watched_shows: shows.into(),
        playback: playback.into(),
        dropped_shows: dropped.into(),
        ratings: Some(ratings.into()),
        last_synced_at_epoch_ms: Some(now),
        last_checked_at_epoch_ms: Some(now),
        storage_revision: None,
    })
}

#[cfg(test)]
mod tests {
    //! `TraktSyncEngineTest.kt`.

    use std::sync::Arc;

    use super::super::test_support::*;
    use super::*;

    fn base() -> TraktSyncActivities {
        let at = |value: &str| Some(value.to_owned());
        TraktSyncActivities {
            all: at("2026-12-09T09:00:00.000Z"),
            movies_watched_at: at("2026-05-07T10:54:36.000Z"),
            movies_paused_at: at("2026-03-30T08:20:05.000Z"),
            episodes_watched_at: at("2026-09-22T06:01:31.000Z"),
            episodes_paused_at: at("2026-12-09T09:00:00.000Z"),
            shows_hidden_at: at("2026-04-03T20:56:58.000Z"),
            shows_dropped_at: at("2026-05-28T21:42:11.000Z"),
            ..TraktSyncActivities::default()
        }
    }

    async fn initialized() -> (Arc<FakeRemote>, TraktSyncSnapshot) {
        let remote = Arc::new(FakeRemote::default());
        *remote.activities.lock().unwrap() = base();
        let snapshot = synchronize(&remote, &TraktSyncSnapshot::default(), &|| 1)
            .await
            .unwrap();
        assert_eq!(
            std::mem::take(&mut *remote.calls.lock().unwrap()),
            ["activities", "movies", "shows", "playback", "dropped", "ratings"]
        );
        (remote, snapshot)
    }

    /// What a sync reads after `change`.
    async fn reads_after(change: impl FnOnce(&mut TraktSyncActivities)) -> Vec<&'static str> {
        let (remote, snapshot) = initialized().await;
        {
            let mut activities = remote.activities.lock().unwrap();
            activities.all = Some("2026-12-09T09:35:04.000Z".into());
            change(&mut activities);
        }
        synchronize(&remote, &snapshot, &|| 2).await.unwrap();
        std::mem::take(&mut *remote.calls.lock().unwrap())
    }

    #[tokio::test]
    async fn the_first_sync_reads_every_list_after_the_activities() {
        let (_, snapshot) = initialized().await;
        assert!(snapshot.is_initialized);
        assert_eq!(snapshot.activities, Some(base()));
        assert_eq!(snapshot.last_synced_at_epoch_ms, Some(1));
        assert_eq!(snapshot.watched_shows.to_vec(), [second_show()]);
    }

    #[tokio::test]
    async fn nothing_is_read_again_while_the_activities_are_unchanged() {
        let (remote, current) = initialized().await;
        let snapshot = synchronize(&remote, &current, &|| 99).await.unwrap();
        assert_eq!(*remote.calls.lock().unwrap(), ["activities"]);
        assert!(snapshot.has_same_lists_as(&current));
        assert_eq!(snapshot.last_checked_at_epoch_ms, Some(99));
        assert_eq!(snapshot.last_synced_at_epoch_ms, Some(1));
    }

    #[tokio::test]
    async fn an_older_schema_is_read_again_in_full_and_missing_ratings_once() {
        let (remote, current) = initialized().await;
        let older = TraktSyncSnapshot {
            schema_version: 0,
            ..current.clone()
        };
        let snapshot = synchronize(&remote, &older, &|| 2).await.unwrap();
        assert_eq!(std::mem::take(&mut *remote.calls.lock().unwrap()).len(), 6);
        assert_eq!(snapshot.schema_version, TRAKT_SNAPSHOT_SCHEMA_VERSION);

        let unrated = TraktSyncSnapshot {
            ratings: None,
            ..current
        };
        let snapshot = synchronize(&remote, &unrated, &|| 2).await.unwrap();
        assert_eq!(*remote.calls.lock().unwrap(), ["activities", "ratings"]);
        assert!(snapshot.ratings.unwrap().is_empty());
    }

    #[tokio::test]
    async fn each_activity_reads_only_what_it_changes() {
        let at = || Some("2026-12-09T09:35:04.000Z".to_owned());
        assert_eq!(
            reads_after(|activities| activities.movies_rated_at = at()).await,
            ["activities", "ratings"]
        );
        assert_eq!(
            reads_after(|activities| activities.movies_paused_at = at()).await,
            ["activities", "playback"]
        );
        assert_eq!(
            reads_after(|activities| activities.movies_watched_at = at()).await,
            ["activities", "movies", "playback"]
        );
        assert_eq!(
            reads_after(|activities| activities.episodes_watched_at = at()).await,
            ["activities", "shows", "playback"]
        );
        assert_eq!(
            reads_after(|activities| activities.shows_dropped_at = at()).await,
            ["activities", "dropped"]
        );
        assert_eq!(reads_after(|_| {}).await, ["activities"]);
    }

    #[test]
    fn automatic_refreshes_follow_the_interval_and_the_error_backoff() {
        use TrackingRefreshIntent::{Automatic, Invalidated, UserInitiated};
        assert!(should_run_trakt_refresh(Automatic, None, 0, None));
        assert!(!should_run_trakt_refresh(Automatic, Some(0), 299_999, None));
        assert!(should_run_trakt_refresh(Automatic, Some(0), 300_000, None));
        // A clock set back.
        assert!(should_run_trakt_refresh(Automatic, Some(10), 0, None));
        assert!(!should_run_trakt_refresh(Automatic, None, 59_999, Some(0)));
        assert!(should_run_trakt_refresh(Automatic, Some(0), 60_000, Some(0)));
        assert!(should_run_trakt_refresh(Invalidated, Some(0), 1, Some(1)));
        assert!(should_run_trakt_refresh(UserInitiated, Some(0), 1, Some(1)));
    }
}
