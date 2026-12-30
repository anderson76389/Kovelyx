//! Regression tests of the 2026-12-18 review of the DeepSeek tracking fixes (RTW-01..RTW-04,
//! RTR-01, RTR-02) and the TW-01 / TW-04 behaviour the review proved, against
//! the upstream Kotlin NuvioDesktop at `9419c682c`. Only a local 127.0.0.1 mock and temp
//! databases are used: no real service, account or token.

use super::tests::build_scrobble_item;
use super::*;
use nuvio_net::{HttpClient, ImageCache, NetConfig};
use nuvio_storage::Database;
use nuvio_trackers::WatchProgressPlaybackSession;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn state(root: &std::path::Path) -> Arc<ApiState> {
    let database = Arc::new(Database::open(&root.join("nuvio.db")).unwrap());
    let http = HttpClient::new(NetConfig::default()).unwrap();
    let images = ImageCache::new(http.clone(), root.join("images"), 1024).unwrap();
    Arc::new(ApiState::new(database, http, images))
}

fn section<'a>(source: &'a str, start: &str, end: &str) -> &'a str {
    let from = source.find(start).unwrap_or_else(|| panic!("{start} not found"));
    let rest = &source[from + start.len()..];
    let to = rest.find(end).unwrap_or(rest.len());
    &source[from..from + start.len() + to]
}

/// Production code of a file (its test modules cut off).
fn production(source: &'static str) -> &'static str {
    &source[..source.find("\n#[cfg(test)]").unwrap_or(source.len())]
}

fn expiring(access: &str) -> TraktAuthState {
    TraktAuthState {
        access_token: Some(access.into()),
        refresh_token: Some(format!("{access}-refresh")),
        token_type: Some("bearer".into()),
        // Issued 90 days ago with a 90-day lifetime: expired, so the next read refreshes.
        created_at: Some(nuvio_core::release_date::now_epoch_ms() / 1000 - 7_776_000),
        expires_in: Some(7_776_000),
        username: Some(format!("{access}-user")),
        ..TraktAuthState::default()
    }
}

fn trakt_client(base: String) -> TraktClient {
    TraktClient::with_base_url(
        base,
        TraktCredentials {
            client_id: "client-id-placeholder".into(),
            client_secret: "client-secret-placeholder".into(),
        },
    )
}

/// A `/oauth/token` mock: counts requests and answers each after `delay_ms`.
async fn token_server(status: u16, delay_ms: u64) -> (String, Arc<AtomicUsize>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let hits = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&hits);
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let counter = Arc::clone(&counter);
            tokio::spawn(async move {
                let mut buffer = vec![0_u8; 16 * 1024];
                let _ = socket.read(&mut buffer).await;
                counter.fetch_add(1, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                let body = if (200..300).contains(&status) {
                    format!(
                        r#"{{"access_token":"new-access","refresh_token":"new-refresh","token_type":"bearer","expires_in":7776000,"created_at":{}}}"#,
                        nuvio_core::release_date::now_epoch_ms() / 1000
                    )
                } else {
                    "{}".to_string()
                };
                let reply = format!(
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(reply.as_bytes()).await;
            });
        }
    });
    (format!("http://{address}"), hits)
}

/// Waits until the mock has received `count` requests (the refresh mutex is process-wide, so a
/// parallel test can hold it for a while).
async fn wait_for_hits(hits: &AtomicUsize, count: usize) {
    for _ in 0..200 {
        if hits.load(Ordering::SeqCst) >= count {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("the refresh request never reached the mock");
}

// ---- TW-04: behaviour of the serialized refresh ----

/// TW-04: Disconnect (credentials cleared) while a refresh is in flight: the refreshed token is
/// dropped, the credentials are not restored and no token is handed to the writer
/// (`TraktAuthRepository.kt:681`).
#[tokio::test(flavor = "multi_thread")]
async fn tw04_refresh_after_disconnect_does_not_restore_credentials() {
    let dir = tempfile::tempdir().unwrap();
    let api = state(dir.path());
    api.set_profile(1, 1);
    save_auth_state(&api, &expiring("old-access")).unwrap();
    let (base, hits) = token_server(200, 400).await;
    let trakt = trakt_client(base);
    let refreshing = {
        let api = Arc::clone(&api);
        tokio::spawn(async move { refresh_auth_state(&api, None, &trakt).await })
    };
    wait_for_hits(&hits, 1).await;
    // What Disconnect / the account wipe leave behind, while the refresh is in flight.
    save_auth_state(&api, &TraktAuthState::default()).unwrap();
    let result = refreshing.await.unwrap();
    assert_eq!(hits.load(Ordering::SeqCst), 1);
    assert!(result.is_none(), "a stale refresh must not hand out a token");
    assert!(
        !load_auth_state(&api).is_authenticated(),
        "a stale refresh must not restore the credentials"
    );
}

/// TW-04: two writers that find the token expired at the same time send one refresh request
/// and both get the refreshed token (`refreshMutex.withLock` + re-check).
#[tokio::test(flavor = "multi_thread")]
async fn tw04_concurrent_refreshes_send_one_request() {
    let dir = tempfile::tempdir().unwrap();
    let api = state(dir.path());
    api.set_profile(1, 1);
    save_auth_state(&api, &expiring("old-access")).unwrap();
    let (base, hits) = token_server(200, 200).await;
    let first = {
        let api = Arc::clone(&api);
        let trakt = trakt_client(base.clone());
        tokio::spawn(async move { refresh_auth_state(&api, None, &trakt).await })
    };
    let second = {
        let api = Arc::clone(&api);
        let trakt = trakt_client(base.clone());
        tokio::spawn(async move { refresh_auth_state(&api, None, &trakt).await })
    };
    let (first, second) = (first.await.unwrap(), second.await.unwrap());
    assert_eq!(
        hits.load(Ordering::SeqCst),
        1,
        "one refresh request for both writers"
    );
    for result in [first, second] {
        assert_eq!(
            result.and_then(|auth| auth.access_token).as_deref(),
            Some("new-access")
        );
    }
    let stored = load_auth_state(&api);
    assert_eq!(stored.refresh_token.as_deref(), Some("new-refresh"));
    assert_eq!(
        stored.username.as_deref(),
        Some("old-access-user"),
        "other fields kept"
    );
}

/// TW-04: a transient failure (HTTP 503) gives no token, so no write is sent, and keeps the
/// stored credentials (`TRANSIENT_FAILURE -> return false`).
#[tokio::test(flavor = "multi_thread")]
async fn tw04_transient_failure_sends_nothing_and_keeps_the_account() {
    let dir = tempfile::tempdir().unwrap();
    let api = state(dir.path());
    api.set_profile(1, 1);
    save_auth_state(&api, &expiring("old-access")).unwrap();
    let (base, _) = token_server(503, 0).await;
    assert!(
        refresh_auth_state(&api, None, &trakt_client(base))
            .await
            .is_none()
    );
    let stored = load_auth_state(&api);
    assert_eq!(stored.access_token.as_deref(), Some("old-access"));
    assert_eq!(stored.refresh_token.as_deref(), Some("old-access-refresh"));
}

/// TW-04: a profile switch while the refresh is in flight drops the result: neither profile's
/// stored account changes (`activeProfileId != profileId -> return false`).
#[tokio::test(flavor = "multi_thread")]
async fn tw04_profile_switch_during_refresh_changes_no_profile() {
    let dir = tempfile::tempdir().unwrap();
    let api = state(dir.path());
    api.set_profile(1, 1);
    save_auth_state(&api, &expiring("profile-one")).unwrap();
    api.set_profile(2, 2);
    save_auth_state(&api, &expiring("profile-two")).unwrap();
    api.set_profile(1, 1);
    let (base, hits) = token_server(200, 400).await;
    let trakt = trakt_client(base);
    let refreshing = {
        let api = Arc::clone(&api);
        tokio::spawn(async move { refresh_auth_state(&api, None, &trakt).await })
    };
    wait_for_hits(&hits, 1).await;
    api.set_profile(2, 2);
    assert!(refreshing.await.unwrap().is_none());
    assert_eq!(
        load_auth_state_for(&api, 1).access_token.as_deref(),
        Some("profile-one")
    );
    assert_eq!(
        load_auth_state_for(&api, 2).access_token.as_deref(),
        Some("profile-two")
    );
}

// ---- TW-01: buildItem(media) cases ----

fn session(
    content_type: &str,
    parent: &str,
    video: &str,
    season: Option<i32>,
    episode: Option<i32>,
) -> WatchProgressPlaybackSession {
    WatchProgressPlaybackSession {
        profile_id: 1,
        content_type: content_type.into(),
        parent_meta_id: parent.into(),
        parent_meta_type: content_type.into(),
        video_id: video.into(),
        title: "  Example Title  ".into(),
        season_number: season,
        episode_number: episode,
        ..WatchProgressPlaybackSession::default()
    }
}

#[test]
fn tw01_build_item_follows_the_media_kind() {
    // Anime ids make the kind ANIME even for a "movie" type: needs a season or nothing is sent.
    assert!(build_scrobble_item(&session("movie", "kitsu:12", "kitsu:12:3", None, Some(3))).is_none());
    // `tv` is a show: an episode with a season becomes an episode scrobble.
    assert!(matches!(
        build_scrobble_item(&session("tv", "tt0944947", "tt0944947:1:2", Some(1), Some(2))),
        Some(TraktScrobbleItem::Episode {
            season: 1,
            number: 2,
            ..
        })
    ));
    // `imdb:` prefix and the trimmed title (`title?.trim()`), `film` is a movie.
    match build_scrobble_item(&session("film", "imdb:tt0111161", "imdb:tt0111161", None, None)) {
        Some(TraktScrobbleItem::Movie { title, ids, .. }) => {
            assert_eq!(title.as_deref(), Some("Example Title"));
            assert_eq!(ids.imdb.as_deref(), Some("tt0111161"));
        }
        other => panic!("expected a movie, got {other:?}"),
    }
    // Out-of-range Trakt/TMDB ids are dropped (`toTraktIntOrNull`): nothing left, nothing sent.
    assert!(build_scrobble_item(&session("movie", "tmdb:0", "trakt:3000000000", None, None)).is_none());
    // The video id fills missing ids (`parent + video` merge).
    assert!(matches!(
        build_scrobble_item(&session(
            "series",
            "addon-only",
            "tt0944947:1:2",
            Some(1),
            Some(2)
        )),
        Some(TraktScrobbleItem::Episode {
            show_ids: TraktExternalIds { imdb: Some(_), .. },
            ..
        })
    ));
}

// ---- Review findings ----

/// RTW-01: the Trakt episode mapping takes `toTraktEpisodeMappingInput()`, the reference's catalog
/// (`contentId`, `contentType ?: "series"`, `videoId`), so a media-server episode with a meta IMDb
/// id is mapped with `tt…` and no video id, not with its `srv1:` ids
/// (`TraktScrobbleRepository.kt:59-75, 206-213`).
#[test]
fn rtw01_episode_mapping_uses_the_reference_catalog() {
    let mut progress = session(
        "series",
        "srv1:c2VydmVyOnNob3c",
        "srv1:c2VydmVyOmVw",
        Some(1),
        Some(2),
    );
    progress.imdb_id = Some("tt0944947".into());
    progress.episode_title = Some("Pilot".into());
    let media = crate::mdblist_tracking::playback_reference(&progress);
    assert_eq!(
        episode_mapping_input(&media),
        Some(EpisodeMappingInput {
            content_id: "tt0944947".into(),
            content_type: "series".into(),
            video_id: None,
            season: 1,
            episode: 2,
            episode_title: Some("Pilot".into()),
        })
    );
    // A blank content type maps as `series` (it used to skip the mapping).
    let blank = session("", "tt0944947", "tt0944947:3:4", Some(3), Some(4));
    let input = episode_mapping_input(&crate::mdblist_tracking::playback_reference(&blank)).unwrap();
    assert_eq!(input.content_type, "series");
    assert_eq!(input.content_id, "tt0944947");
    assert_eq!(input.video_id.as_deref(), Some("tt0944947:3:4"));
    // No catalog id: imdb, then `tmdb:`, then `trakt:` (`toTraktEpisodeMappingInput`).
    let mut media = crate::mdblist_tracking::playback_reference(&blank);
    media.catalog = None;
    media.ids.imdb = None;
    media.ids.tmdb = Some(1399);
    assert_eq!(episode_mapping_input(&media).unwrap().content_id, "tmdb:1399");
    // No season: no input, so no episode scrobble.
    assert!(
        episode_mapping_input(&crate::mdblist_tracking::playback_reference(&session(
            "series",
            "tt0944947",
            "tt0944947",
            None,
            Some(5)
        )))
        .is_none()
    );
    // `scrobble_now` maps with that input, not with the raw session.
    let scrobble = section(
        production(include_str!("trakt.rs")),
        "pub async fn scrobble_now(",
        "\n}\n",
    );
    let mapping = section(scrobble, ".resolve_episode_mapping(", ".await");
    assert!(mapping.contains("input.content_id"), "{mapping}");
    assert!(!mapping.contains("progress."), "{mapping}");
}


/// RTW-04: with Trakt active, Remove from Continue Watching removes every listed row from the
/// snapshot before the background deletes (`WatchProgressRepository.kt:1262-1268`), also when no
/// row is Trakt-compatible (then nothing is sent). The removal itself is tested in
/// `nuvio_trackers::trakt_progress::tests::removed_playbacks_are_hidden_for_three_minutes`.
#[test]
fn rtw04_trakt_cw_removal_is_optimistic_for_every_row_first() {
    let progress = production(include_str!("watch_progress.rs"));
    let remove = section(progress, "pub async fn watch_progress_remove(", "\n}\n");
    let trakt_branch = section(
        remove,
        "if crate::trakt_progress::is_active(&api) {",
        "return Ok(());\n    }",
    );
    let optimistic = trakt_branch
        .find(".apply_optimistic_removal_of(profile, &entries)")
        .expect("optimistic removal");
    let spawn = trakt_branch.find("tauri::async_runtime::spawn").expect("spawn");
    assert!(optimistic < spawn, "{trakt_branch}");
    assert!(!trakt_branch.contains("if targets.is_empty() {\n            return Ok(());"));
}

/// RTR-01: a poll cancelled while its request ran (Cancel, a new Connect, a profile change) stops
/// before its result, even a transport error, so it cannot clear the pending code of the flow
/// that replaced it (`devicePollingJob?.cancel()`, `TraktAuthRepository.kt:266, 384-389`).
#[test]
fn rtr01_stale_poll_stops_before_its_result() {
    // Why it matters: `clear_pending_for` does not look at the device code.
    let dir = tempfile::tempdir().unwrap();
    let api = state(dir.path());
    api.set_profile(1, 1);
    let owner = DeviceFlowOwner::of(&api);
    let new_flow = TraktAuthState {
        pending_device_code: Some("device-new".into()),
        pending_device_user_code: Some("NEW-CODE".into()),
        pending_device_verification_url: Some("https://trakt.tv/activate".into()),
        pending_device_interval_seconds: Some(5),
        pending_device_expires_at_millis: Some(nuvio_core::release_date::now_epoch_ms() + 600_000),
        ..TraktAuthState::default()
    };
    save_auth_state_for(&api, 1, &new_flow).unwrap();
    clear_pending_for(&api, owner);
    assert!(load_auth_state_for(&api, 1).pending_device_code.is_none());
    // So the generation / owner check runs right after the request, before the Ok/Err split.
    let poll = section(
        production(include_str!("trakt.rs")),
        "async fn poll_device_token(",
        "\n}\n",
    );
    let request = poll
        .find(".poll_device_token(api.addon_client().http(), device_code)")
        .expect("request");
    let check = poll[request..]
        .find("shell.poll_generation.load(Ordering::SeqCst) != generation || !flow_is_current(app, owner)")
        .expect("generation check after the request")
        + request;
    let error_arm = poll.find("Err(err) => {").expect("Err arm");
    let result_match = poll.find("match poll {").expect("result match");
    assert!(
        request < check && check < error_arm && check < result_match,
        "{poll}"
    );
}

/// RTR-02: Cancel publishes no status (`onCancelAuthorization`, `TraktAuthRepository.kt:162-168`)
/// and Disconnect publishes `trakt_disconnected_status` (`:636-642`).
#[test]
fn rtr02_cancel_and_disconnect_status_match_upstream() {
    let source = production(include_str!("trakt.rs"));
    let cancel = section(source, "pub fn trakt_cancel_connect(", "\n}\n");
    let disconnect = section(source, "pub async fn trakt_disconnect(", "\n}\n");
    assert!(
        cancel.contains("*lock(&shell.status_message) = None;"),
        "{cancel}"
    );
    assert!(!cancel.contains("trakt_disconnected_status"), "{cancel}");
    assert!(
        disconnect.contains("*lock(&shell.status_message) = Some(\"trakt_disconnected_status\".into());"),
        "{disconnect}"
    );
}
