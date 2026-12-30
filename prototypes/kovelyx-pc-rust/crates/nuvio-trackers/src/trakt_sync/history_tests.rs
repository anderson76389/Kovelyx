//! `TraktHistoryServiceTest.kt`, with the exact requests of every write.

use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

use super::super::models::{TraktSyncPlayback, TraktSyncSnapshot};
use super::super::test_support::*;
use super::*;
use crate::trakt_episode_mapping::EpisodeMappingEntry;

struct Host {
    resolution: TraktEpisodeResolution,
    imdb: Option<String>,
    refreshes: AtomicUsize,
}

impl Default for Host {
    fn default() -> Self {
        Self {
            resolution: TraktEpisodeResolution::Unchanged,
            imdb: None,
            refreshes: AtomicUsize::new(0),
        }
    }
}

impl TraktHistoryHost for Host {
    async fn trakt_episode(&self, _item: &WatchedItem) -> TraktEpisodeResolution {
        self.resolution.clone()
    }

    async fn imdb_for_tmdb(&self, _tmdb: i64, _media_type: &str) -> Option<String> {
        self.imdb.clone()
    }

    fn refresh_async(&self) {
        self.refreshes.fetch_add(1, SeqCst);
    }
}

fn mapped(season: i32, episode: i32) -> TraktEpisodeResolution {
    TraktEpisodeResolution::Mapped(EpisodeMappingEntry {
        season,
        episode,
        ..EpisodeMappingEntry::default()
    })
}

struct Run {
    harness: Harness,
    http: RecordingHttp,
    host: Host,
}

impl Run {
    async fn new(snapshot: &TraktSyncSnapshot, host: Host, status: u16, body: &str) -> Self {
        let harness = Harness::seeded(snapshot);
        harness.sync.await_loaded().await;
        Self {
            harness,
            http: RecordingHttp::answering(status, body),
            host,
        }
    }

    fn service(&self) -> TraktHistoryService<'_, std::sync::Arc<FakeRemote>, RecordingHttp, Host> {
        TraktHistoryService {
            sync: &self.harness.sync,
            http: &self.http,
            host: &self.host,
        }
    }

    fn refreshes(&self) -> usize {
        self.host.refreshes.load(SeqCst)
    }

    fn watches_the_movie(&self) -> bool {
        self.harness
            .sync
            .projection()
            .watched_movie_ids
            .contains("tt1000003")
    }

    fn playback_ids(&self) -> Vec<i64> {
        let snapshot = self.harness.sync.state().snapshot;
        snapshot.playback.iter().map(|item| item.id).collect()
    }
}

fn movie_item() -> WatchedItem {
    WatchedItem {
        release_info: Some("1994".into()),
        ..WatchedItem::new("tt1000003", "movie", "A Movie", None, None)
    }
}

fn episode_item(season: i32, episode: i32) -> WatchedItem {
    WatchedItem {
        marked_at_epoch_ms: ms("2026-12-08T20:00:00Z"),
        ..WatchedItem::new("tt1000002", "series", "Second Show", Some(season), Some(episode))
    }
}

const NOTHING_MISSING: &str = r#""not_found":{"movies":[],"shows":[],"seasons":[],"episodes":[]}"#;

#[tokio::test]
async fn a_removal_trakt_did_not_confirm_keeps_the_movie_watched() {
    let snapshot = synced_snapshot(vec![a_movie()], Vec::new());
    let run = Run::new(&snapshot, Host::default(), 503, "").await;
    run.service().remove_from_history(&[movie_item()]).await;
    assert_eq!(
        run.http.log(),
        [
            r#"POST /sync/history/remove {"movies":[{"title":"A Movie","year":1994,"ids":{"imdb":"tt1000003"}}]}"#
        ]
    );
    assert!(run.watches_the_movie());
    assert_eq!(run.refreshes(), 1);
}

#[tokio::test]
async fn a_confirmed_removal_is_applied_locally() {
    let snapshot = synced_snapshot(vec![a_movie()], Vec::new());
    let answer = format!(r#"{{"deleted":{{"movies":1,"episodes":0}},{NOTHING_MISSING}}}"#);
    let run = Run::new(&snapshot, Host::default(), 200, &answer).await;
    run.service().remove_from_history(&[movie_item()]).await;
    assert!(!run.watches_the_movie());
    assert!(run.harness.store.stored(1).unwrap().watched_movies.is_empty());
    assert_eq!(run.refreshes(), 1);
}

#[tokio::test]
async fn an_episode_is_written_in_the_trakt_numbering_with_its_watched_time() {
    let snapshot = synced_snapshot(Vec::new(), vec![second_show()]);
    let host = Host {
        resolution: mapped(1, 25),
        ..Host::default()
    };
    let answer = format!(r#"{{"added":{{"movies":0,"episodes":1}},{NOTHING_MISSING}}}"#);
    let run = Run::new(&snapshot, host, 201, &answer).await;
    run.service().add_to_history(&[episode_item(2, 1)]).await;
    assert_eq!(
        run.http.log(),
        [concat!(
            r#"POST /sync/history {"shows":[{"title":"Second Show","ids":{"imdb":"tt1000002"},"#,
            r#""seasons":[{"number":1,"episodes":[{"number":25,"watched_at":"2026-12-08T20:00:00Z"}]}]}]}"#
        )]
    );
    assert_eq!(
        numbers(&run.harness.sync.projection(), "tt1000002"),
        [(1, 7), (1, 8), (1, 25)]
    );
}

#[tokio::test]
async fn an_episode_whose_trakt_number_is_unknown_is_not_written() {
    let snapshot = synced_snapshot(Vec::new(), vec![second_show()]);
    let host = Host {
        resolution: TraktEpisodeResolution::Unavailable,
        ..Host::default()
    };
    let run = Run::new(&snapshot, host, 201, "{}").await;
    run.service().add_to_history(&[episode_item(2, 1)]).await;
    run.service().remove_from_history(&[episode_item(2, 1)]).await;
    assert!(run.http.log().is_empty());
    assert_eq!(
        numbers(&run.harness.sync.projection(), "tt1000002"),
        [(1, 7), (1, 8)]
    );
    assert_eq!(run.refreshes(), 2);
}

#[tokio::test]
async fn an_item_trakt_does_not_know_is_not_applied_locally() {
    let snapshot = synced_snapshot(Vec::new(), Vec::new());
    let answer =
        r#"{"added":{"movies":0,"episodes":0},"not_found":{"movies":[{"ids":{"imdb":"tt1000003"}}]}}"#;
    let run = Run::new(&snapshot, Host::default(), 201, answer).await;
    run.service().add_to_history(&[movie_item()]).await;
    assert!(!run.watches_the_movie());
    assert_eq!(run.refreshes(), 1);
}

#[tokio::test]
async fn an_item_without_a_time_is_written_as_watched_now() {
    let snapshot = synced_snapshot(Vec::new(), Vec::new());
    let host = Host {
        imdb: Some("tt1000003".into()),
        ..Host::default()
    };
    let run = Run::new(&snapshot, host, 201, r#"{"added":{"movies":1,"episodes":0}}"#).await;
    // A TMDB id is completed with its IMDb one.
    let item = WatchedItem::new("tmdb:278", "movie", "A Movie", None, None);
    run.service().add_to_history(&[item]).await;
    assert_eq!(
        run.http.log(),
        [concat!(
            r#"POST /sync/history {"movies":[{"title":"A Movie","ids":{"imdb":"tt1000003","tmdb":278},"#,
            r#""watched_at":"2026-12-09T10:00:00Z"}]}"#
        )]
    );
    assert!(run.watches_the_movie());
}

/// Several episodes of one show go in one request, grouped by season; a whole series never does.
#[tokio::test]
async fn a_season_is_one_request_and_a_series_mark_is_never_sent() {
    let snapshot = synced_snapshot(Vec::new(), Vec::new());
    let run = Run::new(&snapshot, Host::default(), 201, r#"{"added":{"episodes":3}}"#).await;
    let series = WatchedItem::new("tt1000002", "series", "Second Show", None, None);
    assert!(!should_sync_to_trakt_history(&series));
    run.service().add_to_history(&[series]).await;
    assert!(run.http.log().is_empty());

    run.service()
        .add_to_history(&[episode_item(1, 1), episode_item(1, 2), episode_item(2, 1)])
        .await;
    let at = r#""watched_at":"2026-12-08T20:00:00Z""#;
    let season_one = format!(r#"{{"number":1,"episodes":[{{"number":1,{at}}},{{"number":2,{at}}}]}}"#);
    let season_two = format!(r#"{{"number":2,"episodes":[{{"number":1,{at}}}]}}"#);
    assert_eq!(
        run.http.log(),
        [format!(
            r#"POST /sync/history {{"shows":[{{"title":"Second Show","ids":{{"imdb":"tt1000002"}},"seasons":[{season_one},{season_two}]}}]}}"#
        )]
    );
}

fn paused(playback: Vec<TraktSyncPlayback>) -> TraktSyncSnapshot {
    TraktSyncSnapshot {
        playback: playback.into(),
        ..synced_snapshot(Vec::new(), Vec::new())
    }
}

#[tokio::test]
async fn removing_a_movie_by_tmdb_id_leaves_a_show_with_the_same_tmdb_id_alone() {
    let mut movie = trakt_movie("tt9999999", 1399, 1, "Same Number", "2026-01-01T00:00:00Z");
    movie.media.ids.imdb = None;
    let show = trakt_show(Some("tt0000001"), 1399, 1390, "A Show", None, Vec::new());
    let snapshot = paused(vec![
        movie_playback(11, &movie, 30.0, "2026-12-01T00:00:00Z"),
        episode_playback(22, &show, 1, 2, 40.0, "2026-12-02T00:00:00Z"),
    ]);
    let run = Run::new(&snapshot, Host::default(), 204, "").await;
    run.service().remove_playback("tmdb:1399", None, None).await;
    assert_eq!(run.http.log(), ["DELETE /sync/playback/11"]);
    assert_eq!(run.playback_ids(), [22]);
}

#[tokio::test]
async fn only_the_asked_episode_is_removed_in_either_numbering() {
    let show = second_show();
    let at = "2026-12-02T00:00:00Z";
    let snapshot = paused(vec![
        episode_playback(1, &show, 1, 25, 40.0, at),
        episode_playback(2, &show, 1, 24, 40.0, at),
        episode_playback(3, &first_show(), 1, 25, 40.0, at),
        // Reported by this app a moment ago: Trakt has no id for it yet.
        episode_playback(-5, &show, 2, 1, 40.0, at),
    ]);
    let host = Host {
        resolution: mapped(1, 25),
        ..Host::default()
    };
    let run = Run::new(&snapshot, host, 204, "").await;
    run.service().remove_playback("tt1000002", Some(2), Some(1)).await;
    assert_eq!(run.http.log(), ["DELETE /sync/playback/1"]);
    assert_eq!(run.playback_ids(), [2, 3, -5]);
}

#[tokio::test]
async fn a_playback_trakt_already_removed_is_dropped_and_a_failed_removal_stays() {
    let show = second_show();
    let snapshot = paused(vec![episode_playback(
        22,
        &show,
        2,
        1,
        40.0,
        "2026-12-02T00:00:00Z",
    )]);
    let gone = Run::new(&snapshot, Host::default(), 404, "").await;
    gone.service()
        .remove_playback("tt1000002", Some(2), Some(1))
        .await;
    assert!(gone.playback_ids().is_empty());

    let failed = Run::new(&snapshot, Host::default(), 500, "").await;
    failed
        .service()
        .remove_playback("tt1000002", Some(2), Some(1))
        .await;
    assert_eq!(failed.playback_ids(), [22]);
    assert_eq!(failed.refreshes(), 0);
}

#[tokio::test]
async fn nothing_is_written_without_a_session_or_without_items() {
    let snapshot = synced_snapshot(vec![a_movie()], Vec::new());
    let run = Run::new(&snapshot, Host::default(), 200, "{}").await;
    run.http.connected.store(false, SeqCst);
    run.service().add_to_history(&[movie_item()]).await;
    run.service().remove_from_history(&[movie_item()]).await;
    run.http.connected.store(true, SeqCst);
    run.service().add_to_history(&[]).await;
    run.service().remove_from_history(&[]).await;
    run.service().remove_playback("tt1000003", None, None).await;
    assert!(run.http.log().is_empty());
    assert!(run.watches_the_movie());
}

#[test]
fn times_are_written_like_kotlin_instants() {
    assert_eq!(trakt_utc_date_time(1_704_164_645_000), "2024-01-02T03:04:05Z");
    assert_eq!(trakt_utc_date_time(1_704_164_645_120), "2024-01-02T03:04:05.120Z");
}
