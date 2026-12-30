//! `SimklMutationRepositoryTest`, `SimklMutationReconciliationTest`,
//! `SimklScrobbleReconciliationTest` and `SimklHistoryPushGuardTest` at `upstream/Dev` @
//! `3bc13a527`. Assertions on the library projection wait for its port (step 6d).

use super::*;
use crate::simkl::api::test_support::{Clock, StaticCredentials, TestEngine, client};
use crate::simkl::models::SimklSeason;

const PREF: SimklAnimeIdPreference = SimklAnimeIdPreference::Imdb;

fn object(body: &str) -> Map<String, Value> {
    serde_json::from_str::<Value>(body)
        .unwrap()
        .as_object()
        .unwrap()
        .clone()
}

fn reference(
    kind: TrackingMediaKind,
    title: &str,
    year: i32,
    ids: TrackingExternalIds,
) -> TrackingMediaReference {
    TrackingMediaReference {
        kind,
        title: Some(title.into()),
        year: Some(year),
        ids,
        episode: None,
        catalog: None,
        poster_url: None,
    }
}

fn movie() -> TrackingMediaReference {
    reference(
        TrackingMediaKind::Movie,
        "Sample Movie",
        2003,
        TrackingExternalIds {
            simkl: Some(53536),
            imdb: Some("tt0181852".into()),
            tmdb: Some(296),
            trakt: Some(123),
            ..TrackingExternalIds::default()
        },
    )
}

fn episode(season: Option<i32>, number: i32) -> TrackingEpisode {
    TrackingEpisode {
        season,
        number,
        ..TrackingEpisode::default()
    }
}

fn show(episode: Option<TrackingEpisode>) -> TrackingMediaReference {
    TrackingMediaReference {
        episode,
        ..reference(
            TrackingMediaKind::Show,
            "Sample Show",
            2010,
            TrackingExternalIds {
                simkl: Some(2090),
                imdb: Some("tt1520211".into()),
                tvdb: Some("153021".into()),
                ..TrackingExternalIds::default()
            },
        )
    }
}

fn anime(episode: Option<TrackingEpisode>) -> TrackingMediaReference {
    TrackingMediaReference {
        episode,
        ..reference(
            TrackingMediaKind::Anime,
            "Sample Anime",
            2013,
            TrackingExternalIds {
                simkl: Some(39687),
                mal: Some(16498),
                anidb: Some(9541),
                ..TrackingExternalIds::default()
            },
        )
    }
}

fn history(media: TrackingMediaReference, watched_at: Option<i64>) -> TrackingHistoryItem {
    TrackingHistoryItem::new(media, watched_at)
}

fn response(status: u16, body: &str) -> SimklApiResponse {
    SimklApiResponse {
        status,
        body: body.into(),
        headers: Vec::new(),
        is_soft_success: false,
    }
}

fn media(title: &str, year: i32, ids: Value) -> SimklMedia {
    SimklMedia {
        title: Some(title.into()),
        year: Some(year),
        ids: ids
            .as_object()
            .unwrap()
            .iter()
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect(),
        ..SimklMedia::default()
    }
}

// ---- SimklMutationRepositoryTest ----

#[test]
fn list_mutation_batches_types_and_puts_destination_on_every_item() {
    let body = object(&build_list_mutation_body(
        &[
            TrackingMediaReference {
                poster_url: Some("https://catalog.example/poster.webp".into()),
                ..movie()
            },
            anime(None),
        ],
        TrackingListStatus::PlanToWatch,
    ));
    assert!(body.get("to").is_none());
    let movie = body["movies"][0].as_object().unwrap();
    let anime = body["shows"][0].as_object().unwrap();
    assert_eq!(body["movies"].as_array().unwrap().len(), 1);
    assert_eq!(movie["to"], "plantowatch");
    assert_eq!(anime["to"], "plantowatch");
    assert_eq!(movie["ids"]["simkl"], 53536);
    assert_eq!(movie["ids"]["imdb"], "tt0181852");
    assert!(movie["ids"].get("trakt").is_none());
    assert!(movie.get("poster").is_none());
    assert!(movie.get("posterUrl").is_none());
    assert_eq!(anime["ids"]["mal"], 16498);
}

#[test]
fn history_mutation_groups_show_episodes_and_keeps_timestamps_at_event_granularity() {
    let body = object(&build_history_mutation_body(&[
        history(show(Some(episode(Some(1), 1))), Some(1_700_000_000_000)),
        history(show(Some(episode(Some(1), 2))), Some(1_700_003_600_000)),
        history(movie(), Some(1_700_000_000_000)),
    ]));
    let show_item = &body["shows"].as_array().unwrap()[0];
    assert_eq!(body["shows"].as_array().unwrap().len(), 1);
    let seasons = show_item["seasons"].as_array().unwrap();
    assert_eq!(seasons.len(), 1);
    let episodes = seasons[0]["episodes"].as_array().unwrap();
    assert_eq!(episodes.len(), 2);
    assert!(episodes[0].get("season").is_none());
    assert_eq!(episodes[0]["watched_at"], "2023-11-14T22:13:20Z");
    assert_eq!(episodes[1]["watched_at"], "2023-11-14T23:13:20Z");
    assert_eq!(body["movies"][0]["watched_at"], "2023-11-14T22:13:20Z");
}

#[test]
fn anime_history_uses_tvdb_mapping_flag_only_for_seasonal_coordinates() {
    let seasonal = object(&build_history_mutation_body(&[history(
        anime(Some(episode(Some(2), 4))),
        Some(1_700_000_000_000),
    )]));
    assert_eq!(seasonal["shows"][0]["use_tvdb_anime_seasons"], true);

    let flat = object(&build_history_mutation_body(&[history(
        anime(Some(episode(None, 4))),
        Some(1_700_000_000_000),
    )]));
    assert!(flat["shows"][0].get("use_tvdb_anime_seasons").is_none());

    let show_body = object(&build_history_mutation_body(&[history(
        show(Some(episode(Some(2), 4))),
        Some(1_700_000_000_000),
    )]));
    assert!(show_body["shows"][0].get("use_tvdb_anime_seasons").is_none());
}

#[test]
fn anime_removal_uses_shows_array_and_contains_no_response_only_or_watch_fields() {
    let body = object(&build_history_removal_body(&[anime(Some(episode(None, 4)))]));
    assert!(body.get("anime").is_none());
    let item = &body["shows"][0];
    assert!(item.get("watched_at").is_none());
    assert!(item.get("status").is_none());
    assert_eq!(item["episodes"][0]["number"], 4);

    let seasonal = object(&build_history_removal_body(&[anime(Some(episode(Some(2), 4)))]));
    assert_eq!(seasonal["shows"][0]["use_tvdb_anime_seasons"], true);
}

#[test]
fn scrobble_payload_clamps_progress_and_uses_type_specific_wrappers() {
    let movie_body = object(&build_scrobble_body(&TrackingScrobbleEvent::new(
        movie(),
        105.129,
    )));
    assert_eq!(movie_body["progress"].as_f64(), Some(100.0));
    assert!(movie_body.contains_key("movie"));
    assert!(!movie_body.contains_key("show"));

    let tv_style = object(&build_scrobble_body(&TrackingScrobbleEvent::new(
        anime(Some(episode(Some(2), 4))),
        42.236,
    )));
    assert_eq!(tv_style["progress"].as_f64(), Some(42.24));
    assert!(tv_style.contains_key("show"));
    assert!(!tv_style.contains_key("anime"));
    assert_eq!(tv_style["episode"]["season"], 2);
    assert_eq!(tv_style["episode"]["number"], 4);

    let native = object(&build_scrobble_body(&TrackingScrobbleEvent::new(
        anime(Some(episode(None, 4))),
        42.236,
    )));
    assert!(native.contains_key("anime"));
    assert!(!native.contains_key("show"));
    assert!(native["episode"].get("season").is_none());
}

fn service(engine: &TestEngine) -> SimklMutationService<TestEngine> {
    let credentials = Arc::new(StaticCredentials::default());
    *credentials.token.lock().unwrap() = Some("token".into());
    SimklMutationService::new(Arc::new(client(engine, &Clock::new(), credentials)))
}

fn paths(engine: &TestEngine) -> Vec<String> {
    engine
        .sent()
        .iter()
        .map(|request| {
            let path = request.url.split("api.simkl.com").nth(1).unwrap_or(&request.url);
            path.split('?').next().unwrap().to_string()
        })
        .collect()
}

#[tokio::test]
async fn service_reports_partial_not_found_and_returns_duplicate_stop_as_scrobbled() {
    let engine = TestEngine::default();
    engine.reply(
        201,
        r#"{"added":{"movies":[{"to":"completed"}]},"not_found":{"movies":[{"title":"Missing"}],"shows":[]}}"#,
    );
    engine.reply(
        409,
        r#"{"watched_at":"2026-05-14T23:46:29Z","expires_at":"2026-05-15T00:46:29Z"}"#,
    );
    let service = service(&engine);
    let missing = TrackingMediaReference {
        title: Some("Missing".into()),
        ids: TrackingExternalIds::default(),
        ..movie()
    };
    let receipt = service
        .move_to_list(&[movie(), missing], TrackingListStatus::PlanToWatch)
        .await
        .unwrap();
    let scrobble = service
        .scrobble(
            TrackingScrobbleAction::Stop,
            &TrackingScrobbleEvent::new(movie(), 90.0),
            false,
            80,
        )
        .await
        .unwrap();
    let result = receipt_result(receipt.as_ref());
    assert_eq!(result.attempted_count, 2);
    assert_eq!(result.not_found_count, 1);
    assert_eq!(
        result.resolved_list_statuses(),
        vec![TrackingListStatus::Completed]
    );
    assert!(!result.is_complete());
    assert_eq!(paths(&engine), vec!["/sync/add-to-list", "/scrobble/stop"]);
    assert_eq!(scrobble.outcome, SimklScrobbleOutcome::Scrobble);
    assert_eq!(scrobble.watched_at.as_deref(), Some("2026-05-14T23:46:29Z"));
}

#[tokio::test]
async fn history_response_exposes_resolved_status_catalog_and_anime_subtype() {
    let engine = TestEngine::default();
    engine.reply(
        201,
        r#"{
          "added": {
            "movies": 0, "shows": 1, "episodes": 1,
            "statuses": [
              {
                "request": {"title":"Sample Anime","type":"show"},
                "response": {"status":"watching","simkl_type":"anime","anime_type":"tv"}
              }
            ]
          },
          "not_found": {"movies":[],"shows":[],"episodes":[]}
        }"#,
    );
    let receipt = service(&engine)
        .add_to_history(&[history(anime(Some(episode(None, 1))), Some(1_700_000_000_000))])
        .await
        .unwrap();
    let result = receipt_result(receipt.as_ref());
    assert_eq!(
        result.resolved_list_statuses(),
        vec![TrackingListStatus::Watching]
    );
    assert_eq!(result.resolutions.len(), 1);
    assert_eq!(result.resolutions[0].media_kind, Some(TrackingMediaKind::Anime));
    assert_eq!(result.resolutions[0].provider_subtype.as_deref(), Some("tv"));
}

#[tokio::test]
async fn service_leaves_failed_scrobble_retry_to_the_next_player_event() {
    let engine = TestEngine::default();
    engine.reply(503, "{}");
    engine.reply(200, "{}");
    let result = service(&engine)
        .scrobble(
            TrackingScrobbleAction::Pause,
            &TrackingScrobbleEvent::new(movie(), 45.0),
            false,
            80,
        )
        .await;
    assert!(result.is_err());
    assert_eq!(paths(&engine), vec!["/scrobble/pause"]);
}

#[tokio::test]
async fn successful_pause_returns_local_reconciliation_data() {
    let engine = TestEngine::default();
    engine.reply(
        201,
        r#"{"id":42,"action":"pause","progress":45,"movie":{"title":"Sample Movie","year":2003,"ids":{"simkl":53536}}}"#,
    );
    let result = service(&engine)
        .scrobble(
            TrackingScrobbleAction::Pause,
            &TrackingScrobbleEvent::new(movie(), 45.0),
            false,
            80,
        )
        .await
        .unwrap();
    assert_eq!(paths(&engine), vec!["/scrobble/pause"]);
    assert_eq!(result.outcome, SimklScrobbleOutcome::Pause);
    assert_eq!(result.playback_id, Some(42));
    assert_eq!(result.progress, 45.0);
}

#[tokio::test]
async fn low_progress_stop_returns_a_paused_playback() {
    let engine = TestEngine::default();
    engine.reply(
        201,
        r#"{"id":42,"action":"pause","progress":30,"movie":{"title":"Sample Movie","year":2003,"ids":{"simkl":53536}}}"#,
    );
    let result = service(&engine)
        .scrobble(
            TrackingScrobbleAction::Stop,
            &TrackingScrobbleEvent::new(movie(), 30.0),
            false,
            80,
        )
        .await
        .unwrap();
    assert_eq!(paths(&engine), vec!["/scrobble/stop"]);
    assert_eq!(result.outcome, SimklScrobbleOutcome::Pause);
    assert_eq!(result.playback_id, Some(42));
    assert_eq!(result.progress, 30.0);
}

/// `(method, path and query, body)` of every request sent.
fn sent(engine: &TestEngine) -> Vec<(String, String, String)> {
    engine
        .sent()
        .into_iter()
        .map(|request| {
            // The client's own parameters are the same on every request.
            let path = request.url.split("api.simkl.com").nth(1).unwrap().to_owned();
            let (path, query) = path.split_once('?').unwrap_or((&path, ""));
            let query: Vec<&str> = query
                .split('&')
                .filter(|part| {
                    !["client_id=", "app-name=", "app-version="]
                        .iter()
                        .any(|own| part.starts_with(own))
                })
                .collect();
            (
                request.method,
                format!("{path}?{}", query.join("&")),
                request.body,
            )
        })
        .collect()
}

fn repeat(media: TrackingMediaReference, rewatch_id: Option<i64>) -> TrackingHistoryItem {
    TrackingHistoryItem {
        is_rewatch: true,
        rewatch_id,
        ..history(media, Some(1_700_000_000_000))
    }
}

/// The exact requests of the rewatch writes.
#[tokio::test]
async fn rewatch_writes_name_their_session_and_ask_for_recording() {
    let engine = TestEngine::default();
    let service = service(&engine);
    let watched = show(Some(episode(Some(1), 1)));
    engine.reply(
        201,
        r#"{"added":{"movies":0,"shows":0,"episodes":1,"statuses":[{"request":{},"response":{"rewatch_status":"active"}}]},"not_found":{}}"#,
    );
    let receipt = service
        .add_to_history(&[repeat(watched.clone(), Some(4321))])
        .await
        .unwrap();
    let result = receipt_result(receipt.as_ref());
    assert_eq!(result.added_count, 1);
    assert_eq!(result.resolutions[0].rewatch_status.as_deref(), Some("active"));
    // A conflict means the session is there already: not an error.
    engine.reply(409, "{}");
    service
        .add_to_history(&[repeat(watched.clone(), None)])
        .await
        .unwrap();
    engine.reply(
        200,
        r#"{"deleted":{"movies":0,"shows":0,"episodes":1},"not_found":{}}"#,
    );
    service
        .remove_rewatch_from_history(std::slice::from_ref(&watched), 4321)
        .await
        .unwrap();
    engine.reply(200, "{}");
    service.close_rewatch_session(&show(None), 4321).await.unwrap();
    // A first watch asks for nothing.
    engine.reply(201, "{}");
    service.add_to_history(&[history(watched, None)]).await.unwrap();

    let entry = |fields: Value| {
        let mut entry = json!({
            "title": "Sample Show",
            "year": 2010,
            "ids": {"simkl": 2090, "imdb": "tt1520211", "tvdb": 153021}
        });
        entry
            .as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        json!({ "shows": [entry] })
    };
    let dated = json!([{"number": 1, "episodes": [{"number": 1, "watched_at": "2023-11-14T22:13:20Z"}]}]);
    let undated = json!([{"number": 1, "episodes": [{"number": 1}]}]);
    let expected = [
        (
            "/sync/history?allow_rewatch=yes",
            entry(json!({"seasons": dated, "is_rewatch": true, "rewatch_id": 4321})),
        ),
        (
            "/sync/history?allow_rewatch=yes",
            entry(json!({"seasons": dated, "is_rewatch": true})),
        ),
        (
            "/sync/history/remove?",
            entry(json!({"seasons": undated, "rewatch_id": 4321})),
        ),
        (
            "/sync/history?allow_rewatch=yes",
            entry(json!({"is_rewatch": true, "rewatch_id": 4321, "rewatch_status": "closed"})),
        ),
        ("/sync/history?", entry(json!({"seasons": undated}))),
    ];
    let requests = sent(&engine);
    assert_eq!(requests.len(), expected.len());
    for ((method, path, body), (expected_path, expected_body)) in requests.iter().zip(expected) {
        assert_eq!((method.as_str(), path.as_str()), ("POST", expected_path));
        assert_eq!(Value::Object(object(body)), expected_body, "{path}");
    }
}

/// One show entry has one answer for its session and its flag.
#[test]
fn a_group_that_disagrees_travels_as_first_watches() {
    let episode_of = |number| show(Some(episode(Some(1), number)));
    let entry =
        |items: &[TrackingHistoryItem]| object(&build_history_mutation_body(items))["shows"][0].clone();
    let mixed = entry(&[repeat(episode_of(1), Some(7)), history(episode_of(2), None)]);
    assert!(mixed.get("is_rewatch").is_none());
    assert!(mixed.get("rewatch_id").is_none());
    let two_sessions = entry(&[repeat(episode_of(1), Some(7)), repeat(episode_of(2), Some(8))]);
    assert_eq!(two_sessions["is_rewatch"], json!(true));
    assert!(two_sessions.get("rewatch_id").is_none());
    let agreed = entry(&[repeat(episode_of(1), Some(7)), repeat(episode_of(2), None)]);
    assert_eq!(agreed["rewatch_id"], json!(7));
}

#[tokio::test]
async fn a_scrobble_carries_the_threshold_and_asks_for_a_rewatch_only_when_told() {
    let engine = TestEngine::default();
    engine.reply(
        201,
        r#"{"id":1,"action":"scrobble","progress":96,"rewatch_id":77,"rewatch_status":"Pro_Required"}"#,
    );
    engine.reply(201, "{}");
    let service = service(&engine);
    let event = TrackingScrobbleEvent::new(movie(), 93.0);
    let recorded = service
        .scrobble(TrackingScrobbleAction::Stop, &event, true, 95)
        .await
        .unwrap();
    assert_eq!(recorded.rewatch_id, Some(77));
    assert_eq!(recorded.rewatch_status, Some(SimklRewatchStatus::ProRequired));
    // Without an action in the answer, a stop under the threshold is a pause.
    let paused = service
        .scrobble(TrackingScrobbleAction::Stop, &event, false, 95)
        .await
        .unwrap();
    assert_eq!(paused.outcome, SimklScrobbleOutcome::Pause);
    assert_eq!(paused.rewatch_status, None);
    let requests: Vec<String> = sent(&engine).into_iter().map(|(_, path, _)| path).collect();
    assert_eq!(
        requests,
        vec![
            "/scrobble/stop?min_progress=95&allow_rewatch=yes",
            "/scrobble/stop?min_progress=95"
        ]
    );
}

// ---- SimklMutationReconciliationTest ----

fn rec_movie() -> TrackingMediaReference {
    reference(
        TrackingMediaKind::Movie,
        "Sample Film",
        2010,
        TrackingExternalIds {
            simkl: Some(472214),
            imdb: Some("tt1375666".into()),
            ..TrackingExternalIds::default()
        },
    )
}

fn rec_show(episode: Option<TrackingEpisode>) -> TrackingMediaReference {
    TrackingMediaReference {
        episode,
        ..reference(
            TrackingMediaKind::Show,
            "Sample Show",
            2010,
            TrackingExternalIds {
                simkl: Some(2090),
                imdb: Some("tt1520211".into()),
                ..TrackingExternalIds::default()
            },
        )
    }
}

fn rec_anime(episode: Option<TrackingEpisode>) -> TrackingMediaReference {
    TrackingMediaReference {
        episode,
        ..reference(
            TrackingMediaKind::Anime,
            "Sample Anime",
            2013,
            TrackingExternalIds {
                simkl: Some(39687),
                mal: Some(16498),
                ..TrackingExternalIds::default()
            },
        )
    }
}

fn movie_media() -> SimklMedia {
    media("Sample Film", 2010, json!({"simkl": 472214, "imdb": "tt1375666"}))
}

fn show_media() -> SimklMedia {
    media("Sample Show", 2010, json!({"simkl": 2090, "imdb": "tt1520211"}))
}

fn initialized(watermark: &str) -> SimklSyncSnapshot {
    SimklSyncSnapshot {
        is_initialized: true,
        watermark: Some(watermark.into()),
        ..SimklSyncSnapshot::default()
    }
}

const LIST_COMPLETED: &str = r#"{
  "added": {"movies": [{"to": "completed", "ids": {"simkl": 472214, "imdb": "tt1375666"}, "type": "movie"}], "shows": []},
  "not_found": {"movies": [], "shows": []}
}"#;

#[test]
fn list_response_commits_the_server_rewritten_status_without_advancing_watermark() {
    let receipt = list_mutation_receipt(&response(201, LIST_COMPLETED), &[rec_movie()]);
    let updated = initialized("v1").apply_mutation_receipt(&receipt, 1_700_000_000_000, PREF);
    assert_eq!(updated.watermark.as_deref(), Some("v1"));
    assert_eq!(updated.entries.len(), 1);
    assert_eq!(updated.entries[0].status, Some(SimklListStatus::Completed));
    assert_eq!(
        updated.entries[0].media().unwrap().simkl_id_value().as_deref(),
        Some("472214")
    );
    assert!(!receipt.requires_reconciliation);
    assert_eq!(
        receipt.result.resolved_list_statuses(),
        vec![TrackingListStatus::Completed]
    );
}

#[test]
fn list_response_keeps_catalog_poster_as_a_local_fallback() {
    let local_poster = "https://catalog.example/poster.webp";
    let request = TrackingMediaReference {
        poster_url: Some(local_poster.into()),
        ..rec_movie()
    };
    let receipt = list_mutation_receipt(
        &response(
            201,
            r#"{"added": {"movies": [{"to": "plantowatch", "ids": {"simkl": 472214, "imdb": "tt1375666"}, "type": "movie"}], "shows": []},
                "not_found": {"movies": [], "shows": []}}"#,
        ),
        &[request],
    );
    let updated = SimklSyncSnapshot::default().apply_mutation_receipt(&receipt, 1_700_000_000_000, PREF);
    assert_eq!(updated.entries[0].local_poster_url.as_deref(), Some(local_poster));
    assert!(!receipt.requires_reconciliation);
}

#[test]
fn partial_list_response_commits_only_items_present_in_added() {
    let missing = TrackingMediaReference {
        title: Some("Missing".into()),
        ids: TrackingExternalIds {
            imdb: Some("tt0000000".into()),
            ..TrackingExternalIds::default()
        },
        ..rec_movie()
    };
    let receipt = list_mutation_receipt(
        &response(
            201,
            r#"{"added": {"movies": [{"to": "plantowatch", "ids": {"simkl": 472214, "imdb": "tt1375666"}, "type": "movie"}], "shows": []},
                "not_found": {"movies": [{"title": "Missing", "ids": {"imdb": "tt0000000"}}], "shows": []}}"#,
        ),
        &[rec_movie(), missing],
    );
    let updated = SimklSyncSnapshot::default().apply_mutation_receipt(&receipt, 1_700_000_000_000, PREF);
    assert_eq!(updated.entries.len(), 1);
    assert_eq!(updated.entries[0].status, Some(SimklListStatus::PlanToWatch));
    assert_eq!(receipt.result.not_found_count, 1);
    assert!(!receipt.result.is_complete());
}

fn movie_history_receipt(poster_url: &str) -> SimklMutationReceipt {
    history_mutation_receipt(
        &response(
            201,
            r#"{
              "added": {
                "movies": 1, "shows": 0, "episodes": 0,
                "statuses": [
                  {
                    "request": {"ids": {"simkl": 472214, "imdb": "tt1375666"}, "type": "movie"},
                    "response": {"status": "completed", "simkl_type": "movie"}
                  }
                ]
              },
              "not_found": {"movies": [], "shows": [], "episodes": []}
            }"#,
        ),
        &[history(
            TrackingMediaReference {
                poster_url: Some(poster_url.into()),
                ..rec_movie()
            },
            None,
        )],
    )
}

#[test]
fn newly_watched_movie_keeps_its_catalog_poster_and_the_sync_markers() {
    let poster_url = "https://catalog.example/poster.webp";
    let receipt = movie_history_receipt(poster_url);
    let snapshot = SimklSyncSnapshot {
        last_checked_at_epoch_ms: Some(1_700_000_000_000),
        ..initialized("v1")
    };
    let updated = snapshot.apply_mutation_receipt(&receipt, 1_700_000_100_000, PREF);
    let entry = &updated.entries[0];
    assert_eq!(updated.entries.len(), 1);
    assert_eq!(entry.status, Some(SimklListStatus::Completed));
    assert_eq!(entry.local_poster_url.as_deref(), Some(poster_url));
    assert!(entry.media().unwrap().poster.is_none());
    assert_eq!(updated.watermark.as_deref(), Some("v1"));
    assert_eq!(
        updated.last_checked_at_epoch_ms,
        snapshot.last_checked_at_epoch_ms
    );
    assert!(!receipt.requires_reconciliation);
    let watched = updated.watched_projection(PREF).items;
    assert_eq!(watched.len(), 1);
    assert_eq!(watched[0].id, "tt1375666");
}

#[test]
fn marking_a_movie_watched_preserves_existing_library_artwork() {
    let existing_poster = "https://catalog.example/existing.webp";
    let receipt = movie_history_receipt("https://catalog.example/new.webp");
    for simkl_poster in [None, Some("movie-poster")] {
        let snapshot = SimklSyncSnapshot {
            entries: vec![SimklLibraryEntry {
                media_type: SimklMediaType::Movies,
                status: Some(SimklListStatus::PlanToWatch),
                local_poster_url: Some(existing_poster.into()),
                movie: Some(SimklMedia {
                    poster: simkl_poster.map(str::to_string),
                    ..movie_media()
                }),
                ..SimklLibraryEntry::default()
            }],
            ..SimklSyncSnapshot::default()
        };
        let updated = snapshot.apply_mutation_receipt(&receipt, 1_700_000_100_000, PREF);
        assert_eq!(
            updated.entries[0].local_poster_url.as_deref(),
            Some(existing_poster)
        );
        assert_eq!(
            updated.entries[0].media().unwrap().poster.as_deref(),
            simkl_poster
        );
    }
}

#[test]
fn history_response_records_episode_and_resolved_anime_classification_locally() {
    let receipt = history_mutation_receipt(
        &response(
            201,
            r#"{
              "added": {
                "movies": 0, "shows": 1, "episodes": 1,
                "statuses": [
                  {
                    "request": {"ids": {"simkl": 39687, "mal": 16498}, "type": "show"},
                    "response": {"status": "watching", "simkl_type": "anime", "anime_type": "tv"}
                  }
                ]
              },
              "not_found": {"movies": [], "shows": [], "episodes": []}
            }"#,
        ),
        &[history(
            rec_anime(Some(episode(None, 3))),
            Some(1_700_000_000_000),
        )],
    );
    let updated = initialized("v1").apply_mutation_receipt(&receipt, 1_700_000_100_000, PREF);
    let entry = &updated.entries[0];
    assert_eq!(updated.entries.len(), 1);
    assert_eq!(updated.watermark.as_deref(), Some("v1"));
    assert_eq!(entry.media_type, SimklMediaType::Anime);
    assert_eq!(entry.status, Some(SimklListStatus::Watching));
    assert_eq!(entry.anime_type.as_deref(), Some("tv"));
    assert_eq!(entry.seasons.len(), 1);
    assert_eq!(
        entry.seasons[0].episodes[0].watched_at.as_deref(),
        Some("2023-11-14T22:13:20Z")
    );
    // An episode write reconciles like any other show write.
    assert!(receipt.requires_reconciliation);
}

#[test]
fn whole_show_history_response_keeps_reconciliation_because_server_expands_episodes() {
    let receipt = history_mutation_receipt(
        &response(
            201,
            r#"{
              "added": {
                "movies": 0, "shows": 1, "episodes": 6,
                "statuses": [
                  {"request": {"ids": {"simkl": 2090}, "type": "show"}, "response": {"status": "watching", "simkl_type": "tv"}}
                ]
              },
              "not_found": {"movies": [], "shows": [], "episodes": []}
            }"#,
        ),
        &[history(rec_show(None), None)],
    );
    assert!(receipt.requires_reconciliation);
}

#[test]
fn episode_history_removal_clears_watched_state_and_retains_reconciliation() {
    let receipt = history_removal_receipt(
        &response(
            200,
            r#"{"deleted": {"movies": 0, "shows": 0, "episodes": 1}, "not_found": {"movies": [], "shows": []}}"#,
        ),
        &[rec_show(Some(episode(Some(1), 2)))],
        None,
    );
    let snapshot = SimklSyncSnapshot {
        entries: vec![SimklLibraryEntry {
            media_type: SimklMediaType::Shows,
            status: Some(SimklListStatus::Watching),
            last_watched_at: Some("2023-11-14T22:13:20Z".into()),
            watched_episodes_count: 1,
            show: Some(show_media()),
            seasons: vec![SimklSeason {
                number: Some(1),
                episodes: vec![SimklEpisode {
                    number: Some(2),
                    watched_at: Some("2023-11-14T22:13:20Z".into()),
                    ..SimklEpisode::default()
                }],
            }],
            ..SimklLibraryEntry::default()
        }],
        ..initialized("v1")
    };
    let updated = snapshot.apply_mutation_receipt(&receipt, 1_700_000_100_000, PREF);
    let entry = &updated.entries[0];
    assert_eq!(updated.watermark.as_deref(), Some("v1"));
    assert!(entry.seasons[0].episodes[0].watched_at.is_none());
    assert_eq!(entry.watched_episodes_count, 0);
    assert!(entry.last_watched_at.is_none());
    assert!(receipt.requires_reconciliation);
    let SimklCommittedMutation::RemoveFromHistory { deleted, .. } = &receipt.mutation else {
        panic!("expected a history removal");
    };
    assert_eq!(deleted.episodes, 1);
}

#[test]
fn whole_title_removal_deletes_local_entry_without_reconciliation() {
    let receipt = history_removal_receipt(
        &response(
            200,
            r#"{"deleted": {"movies": 1, "shows": 0, "episodes": 0}, "not_found": {"movies": [], "shows": []}}"#,
        ),
        &[rec_movie()],
        None,
    );
    let snapshot = SimklSyncSnapshot {
        entries: vec![SimklLibraryEntry {
            media_type: SimklMediaType::Movies,
            status: Some(SimklListStatus::Completed),
            movie: Some(movie_media()),
            ..SimklLibraryEntry::default()
        }],
        ..initialized("v1")
    };
    let updated = snapshot.apply_mutation_receipt(&receipt, 1_700_000_000_000, PREF);
    assert!(updated.entries.is_empty());
    assert_eq!(updated.watermark.as_deref(), Some("v1"));
    assert!(!receipt.requires_reconciliation);
}

// ---- SimklScrobbleReconciliationTest ----

fn scrobble_show_media() -> SimklMedia {
    media("Sample Show", 2010, json!({"simkl": 2090, "imdb": "tt1520211"}))
}

fn playback_episode(season: i32, number: i32) -> SimklPlaybackEpisode {
    SimklPlaybackEpisode {
        season: Some(season),
        number: Some(number),
        ..SimklPlaybackEpisode::default()
    }
}

#[test]
fn pause_replaces_local_playback_without_advancing_the_sync_watermark() {
    let media = scrobble_show_media();
    let snapshot = SimklSyncSnapshot {
        entries: vec![SimklLibraryEntry {
            media_type: SimklMediaType::Shows,
            status: Some(SimklListStatus::Watching),
            show: Some(media.clone()),
            ..SimklLibraryEntry::default()
        }],
        playback: vec![SimklPlaybackSession {
            id: Some(4),
            progress: 20.0,
            paused_at: Some("2023-11-14T21:00:00Z".into()),
            kind: Some("episode".into()),
            episode: Some(playback_episode(1, 2)),
            show: Some(media.clone()),
            ..SimklPlaybackSession::default()
        }],
        ..initialized("v1")
    };
    let updated = snapshot.apply_scrobble_result(
        &SimklScrobbleResult {
            outcome: SimklScrobbleOutcome::Pause,
            playback_id: Some(8),
            progress: 45.0,
            media_type: SimklMediaType::Shows,
            media,
            episode: Some(playback_episode(1, 2)),
            watched_at: None,
            rewatch_id: None,
            rewatch_status: None,
        },
        1_700_000_000_000,
        PREF,
    );
    assert_eq!(updated.watermark.as_deref(), Some("v1"));
    assert_eq!(updated.playback.len(), 1);
    assert_eq!(updated.playback[0].id, Some(8));
    assert_eq!(updated.playback[0].progress, 45.0);
    assert_eq!(
        updated.playback[0].paused_at.as_deref(),
        Some("2023-11-14T22:13:20Z")
    );
    assert!(updated.watched_projection(PREF).items.is_empty());
}

#[test]
fn completed_stop_records_the_exact_episode_and_removes_its_playback() {
    let media = scrobble_show_media();
    let snapshot = SimklSyncSnapshot {
        entries: vec![SimklLibraryEntry {
            media_type: SimklMediaType::Shows,
            status: Some(SimklListStatus::Watching),
            show: Some(media.clone()),
            seasons: vec![SimklSeason {
                number: Some(1),
                episodes: vec![SimklEpisode {
                    number: Some(2),
                    ..SimklEpisode::default()
                }],
            }],
            ..SimklLibraryEntry::default()
        }],
        playback: vec![SimklPlaybackSession {
            id: Some(8),
            progress: 70.0,
            paused_at: Some("2023-11-14T21:00:00Z".into()),
            kind: Some("episode".into()),
            episode: Some(playback_episode(1, 2)),
            show: Some(media.clone()),
            ..SimklPlaybackSession::default()
        }],
        ..initialized("v1")
    };
    let updated = snapshot.apply_scrobble_result(
        &SimklScrobbleResult {
            outcome: SimklScrobbleOutcome::Scrobble,
            playback_id: Some(9),
            progress: 90.0,
            media_type: SimklMediaType::Shows,
            media,
            episode: Some(playback_episode(1, 2)),
            watched_at: None,
            rewatch_id: None,
            rewatch_status: None,
        },
        1_700_000_000_000,
        PREF,
    );
    assert_eq!(updated.watermark.as_deref(), Some("v1"));
    assert!(updated.playback.is_empty());
    assert_eq!(updated.entries[0].watched_episodes_count, 1);
    let watched = updated.watched_projection(PREF).items;
    assert_eq!(watched.len(), 1);
    assert_eq!(watched[0].season, Some(1));
    assert_eq!(watched[0].episode, Some(2));
    assert_eq!(watched[0].marked_at_epoch_ms, 1_700_000_000_000);
}

fn anime_media(simkl: i64, imdb: &str, mal: i64) -> SimklMedia {
    media(
        "Sample Anime",
        2013,
        json!({"simkl": simkl, "imdb": imdb, "mal": mal}),
    )
}

fn anime_entry(media: SimklMedia, season: i32, episode: i32, tvdb_season: Option<i32>) -> SimklLibraryEntry {
    SimklLibraryEntry {
        media_type: SimklMediaType::Anime,
        status: Some(SimklListStatus::Watching),
        show: Some(media),
        seasons: vec![SimklSeason {
            number: Some(season),
            episodes: vec![SimklEpisode {
                number: Some(episode),
                tvdb: tvdb_season.map(|value| SimklEpisodeMapping {
                    season: Some(value),
                    episode: Some(episode),
                }),
                ..SimklEpisode::default()
            }],
        }],
        ..SimklLibraryEntry::default()
    }
}

#[test]
fn anime_stop_updates_only_the_matching_simkl_title_when_siblings_share_imdb() {
    let first_media = anime_media(100, "tt2560140", 16498);
    let second_media = anime_media(101, "tt2560140", 25777);
    let snapshot = SimklSyncSnapshot {
        entries: vec![
            anime_entry(first_media, 1, 3, None),
            anime_entry(second_media.clone(), 1, 3, Some(2)),
        ],
        ..SimklSyncSnapshot::default()
    };
    let updated = snapshot.apply_scrobble_result(
        &SimklScrobbleResult {
            outcome: SimklScrobbleOutcome::Scrobble,
            playback_id: Some(12),
            progress: 95.0,
            media_type: SimklMediaType::Anime,
            media: second_media,
            episode: Some(SimklPlaybackEpisode {
                season: Some(1),
                number: Some(3),
                tvdb_season: Some(2),
                tvdb_number: Some(3),
                ..SimklPlaybackEpisode::default()
            }),
            watched_at: None,
            rewatch_id: None,
            rewatch_status: None,
        },
        1_700_000_000_000,
        PREF,
    );
    let by_id = |id: &str| {
        updated
            .entries
            .iter()
            .find(|entry| entry.media().unwrap().simkl_id_value().as_deref() == Some(id))
            .unwrap()
    };
    assert!(by_id("100").seasons[0].episodes[0].watched_at.is_none());
    assert_eq!(
        by_id("101").seasons[0].episodes[0].watched_at.as_deref(),
        Some("2023-11-14T22:13:20Z")
    );
    let watched = updated.watched_projection(PREF).items;
    assert_eq!(watched.len(), 1);
    assert_eq!(watched[0].season, Some(2));
    assert_eq!(watched[0].episode, Some(3));
}

#[test]
fn completed_movie_stop_creates_watched_state_without_an_activities_refresh() {
    let media = media("Sample Film", 2010, json!({"simkl": 472214, "imdb": "tt1375666"}));
    let updated = SimklSyncSnapshot::default().apply_scrobble_result(
        &SimklScrobbleResult {
            outcome: SimklScrobbleOutcome::Scrobble,
            playback_id: Some(15),
            progress: 95.0,
            media_type: SimklMediaType::Movies,
            media,
            episode: None,
            watched_at: Some("2023-11-14T21:00:00Z".into()),
            rewatch_id: None,
            rewatch_status: None,
        },
        1_700_000_000_000,
        PREF,
    );
    assert_eq!(updated.entries[0].status, Some(SimklListStatus::Completed));
    assert_eq!(
        updated.entries[0].last_watched_at.as_deref(),
        Some("2023-11-14T21:00:00Z")
    );
    assert_eq!(updated.watched_projection(PREF).items[0].id, "tt1375666");
}

// ---- SimklHistoryPushGuardTest ----

fn mark(kind: &str, season: Option<i32>, episode: Option<i32>) -> WatchedItem {
    WatchedItem {
        marked_at_epoch_ms: 1_700_000_000_000,
        ..WatchedItem::new("tt0000001", kind, "Sample Show", season, episode)
    }
}

#[test]
fn a_mark_without_an_episode_never_reaches_simkl_for_a_series() {
    for kind in ["series", "show", "tv", "anime", "documentary-series"] {
        assert!(
            simkl_history_push_items(&[mark(kind, None, None)]).is_empty(),
            "{kind}"
        );
    }
}

#[test]
fn episode_marks_always_reach_simkl() {
    let pushed = simkl_history_push_items(&[mark("series", Some(1), Some(1))]);
    assert_eq!(pushed.len(), 1);
    assert_eq!((pushed[0].season, pushed[0].episode), (Some(1), Some(1)));
}

#[test]
fn films_need_no_episode() {
    for kind in ["movie", "film", "Movie"] {
        assert_eq!(simkl_history_push_items(&[mark(kind, None, None)]).len(), 1);
    }
}

#[test]
fn the_episodes_of_a_whole_series_action_still_travel() {
    let pushed = simkl_history_push_items(&[
        mark("series", None, None),
        mark("series", Some(1), Some(1)),
        mark("series", Some(9), Some(10)),
    ]);
    let coordinates: Vec<_> = pushed.iter().map(|item| (item.season, item.episode)).collect();
    assert_eq!(coordinates, vec![(Some(1), Some(1)), (Some(9), Some(10))]);
}

#[test]
fn a_mixed_push_keeps_the_films_and_the_episodes() {
    let pushed = simkl_history_push_items(&[
        mark("movie", None, None),
        mark("series", None, None),
        mark("series", Some(2), Some(6)),
    ]);
    assert_eq!(pushed.len(), 2);
    assert!(pushed.iter().any(|item| item.kind == "movie"));
    assert!(
        pushed
            .iter()
            .any(|item| item.season == Some(2) && item.episode == Some(6))
    );
}

#[test]
fn epoch_ms_to_utc_iso_matches_upstream() {
    assert_eq!(
        epoch_ms_to_utc_iso(1_700_000_000_000).as_deref(),
        Some("2023-11-14T22:13:20Z")
    );
    assert_eq!(
        epoch_ms_to_utc_iso(951_782_400_000).as_deref(),
        Some("2000-02-29T00:00:00Z")
    );
    assert_eq!(epoch_ms_to_utc_iso(9_999_999_999), None);
}

#[test]
fn an_id_disagreement_resolves_on_the_tv_ids_before_the_anime_ids() {
    let of = |imdb: &str, mal: i64| media("Show", 2020, json!({"imdb": imdb, "mal": mal}));
    assert!(!of("tt100", 111).matches_target(&of("tt200", 111)));
    assert!(of("tt100", 111).matches_target(&of("tt100", 222)));
}

/// The removal of a rewatched episode leaves the original watch alone.
#[test]
fn a_rewatch_removal_only_touches_its_session() {
    let entry = |rewatch_id: Option<i64>, numbers: &[i32]| SimklLibraryEntry {
        media_type: SimklMediaType::Shows,
        show: Some(show_media()),
        seasons: vec![SimklSeason {
            number: Some(1),
            episodes: numbers
                .iter()
                .map(|number| SimklEpisode {
                    number: Some(*number),
                    watched_at: Some("2023-11-14T22:13:20Z".into()),
                    ..SimklEpisode::default()
                })
                .collect(),
        }],
        is_rewatch: rewatch_id.is_some(),
        rewatch_id,
        rewatch_status: rewatch_id.map(|_| "active".into()),
        ..SimklLibraryEntry::default()
    };
    let sessions = vec![entry(Some(7), &[1, 2]), entry(Some(8), &[2])];
    let snapshot = SimklSyncSnapshot {
        entries: vec![entry(None, &[1, 2])],
        rewatch_runs: derive_rewatch_runs(&sessions, true, PREF),
        rewatch_sessions: sessions,
        ..initialized("v1")
    };
    assert_eq!(snapshot.rewatch_runs[0].episode_number, 2);
    let receipt = history_removal_receipt(
        &response(
            200,
            r#"{"deleted": {"movies": 0, "shows": 0, "episodes": 1}, "not_found": {}}"#,
        ),
        &[rec_show(Some(episode(Some(1), 2)))],
        Some(7),
    );
    let updated = snapshot.apply_mutation_receipt(&receipt, 1_700_000_100_000, PREF);
    assert_eq!(updated.entries, snapshot.entries);
    let left: Vec<usize> = updated
        .rewatch_sessions
        .iter()
        .map(|session| session.seasons.iter().map(|season| season.episodes.len()).sum())
        .collect();
    assert_eq!(left, vec![1, 1]);
}
