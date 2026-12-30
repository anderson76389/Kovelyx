//! `PlexProviderTest.kt` + `PlexArtworkTest.kt` ported.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use super::super::models::ServerConnection;
use super::*;
use nuvio_trackers::tracking_media::TrackingExternalIds;

#[derive(Debug, Clone)]
struct Request {
    method: String,
    path: String,
    query: HashMap<String, String>,
    headers: HashMap<String, String>,
    #[allow(dead_code)]
    body: String,
}

impl Request {
    fn query(&self, name: &str) -> Option<&str> {
        self.query.get(name).map(String::as_str)
    }
}

struct TestHttp {
    base: String,
    requests: Arc<Mutex<Vec<Request>>>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl TestHttp {
    fn start(route: impl Fn(&Request) -> (u16, String) + Send + Sync + 'static) -> Self {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let recorded = requests.clone();
        let stopping = stop.clone();
        let handle = std::thread::spawn(move || {
            while !stopping.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let mut buf = Vec::new();
                        let mut tmp = [0u8; 4096];
                        loop {
                            let n = stream.read(&mut tmp).unwrap_or(0);
                            if n == 0 {
                                break;
                            }
                            buf.extend_from_slice(&tmp[..n]);
                            if let Some(marker) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                                let head = String::from_utf8_lossy(&buf[..marker]);
                                let content_length = head
                                    .lines()
                                    .find_map(|line| {
                                        let lower = line.to_ascii_lowercase();
                                        lower
                                            .strip_prefix("content-length:")
                                            .and_then(|value| value.trim().parse::<usize>().ok())
                                    })
                                    .unwrap_or(0);
                                if buf.len() >= marker + 4 + content_length {
                                    break;
                                }
                            }
                        }
                        let text = String::from_utf8_lossy(&buf).into_owned();
                        let line = text.lines().next().unwrap_or("");
                        let parts: Vec<&str> = line.split_whitespace().collect();
                        let method = parts.first().copied().unwrap_or("GET").to_string();
                        let raw_target = parts.get(1).copied().unwrap_or("/");
                        let url = url::Url::parse(&format!("http://localhost{raw_target}"))
                            .or_else(|_| url::Url::parse(raw_target))
                            .ok();
                        let path = url.as_ref().map(|url| url.path().to_string()).unwrap_or_else(|| {
                            raw_target.split('?').next().unwrap_or(raw_target).to_string()
                        });
                        let query: HashMap<String, String> = url
                            .as_ref()
                            .map(|url| {
                                url.query_pairs()
                                    .map(|(key, value)| (key.into_owned(), value.into_owned()))
                                    .collect()
                            })
                            .unwrap_or_default();
                        let mut headers = HashMap::new();
                        for header in text.lines().skip(1) {
                            if header.trim().is_empty() {
                                break;
                            }
                            if let Some((name, value)) = header.split_once(':') {
                                headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_string());
                            }
                        }
                        let body = text
                            .split_once("\r\n\r\n")
                            .map(|(_, body)| body.to_string())
                            .unwrap_or_default();
                        let request = Request {
                            method,
                            path,
                            query,
                            headers,
                            body,
                        };
                        recorded.lock().unwrap().push(request.clone());
                        let (status, response_body) = route(&request);
                        let response = format!(
                            "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response_body}",
                            response_body.len()
                        );
                        let _ = stream.write_all(response.as_bytes());
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(std::time::Duration::from_millis(1));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            base,
            requests,
            stop,
            handle: Some(handle),
        }
    }

    fn requests(&self) -> Vec<Request> {
        self.requests.lock().unwrap().clone()
    }

    fn requests_for(&self, path: &str) -> Vec<Request> {
        self.requests()
            .into_iter()
            .filter(|request| request.path == path)
            .collect()
    }
}

impl Drop for TestHttp {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Ok(server) = url::Url::parse(&self.base)
            && let Some(port) = server.port()
        {
            let _ = std::net::TcpStream::connect(("127.0.0.1", port));
        }
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn movies() -> ServerLibrary {
    ServerLibrary {
        id: "1".into(),
        name: "Movies".into(),
        kind: ServerMediaKind::Movie,
        selected: true,
    }
}

fn shows() -> ServerLibrary {
    ServerLibrary {
        id: "2".into(),
        name: "TV Shows".into(),
        kind: ServerMediaKind::Series,
        selected: true,
    }
}

fn session(address: &str) -> ServerSession {
    ServerSession {
        connection: ServerConnection {
            id: "c1".into(),
            provider_id: "plex".into(),
            name: "Home".into(),
            address: address.into(),
            remote_server_id: "machine-1".into(),
            remote_user_id: "1".into(),
            user_name: "viewer".into(),
            credential_ref: "k1".into(),
            libraries: vec![movies(), shows()],
            enabled: true,
            use_catalog_metadata: false,
            import_watch_state: false,
        },
        token: "server-token".into(),
    }
}

fn provider(http: &HttpClient) -> PlexProvider {
    PlexProvider::with_now(http.clone(), "device-1".into(), || 1_000_000)
}

fn http_client() -> HttpClient {
    HttpClient::new(nuvio_net::NetConfig::default()).unwrap()
}

fn movie_item() -> &'static str {
    r#"{"MediaContainer":{"Metadata":[{"ratingKey":"10","key":"/library/metadata/10","type":"movie","title":"Heat","duration":600000,
        "Media":[{"id":1,"videoResolution":"4k","videoCodec":"hevc","audioCodec":"truehd","audioChannels":8,"bitrate":24000,"container":"mkv",
          "Part":[{"id":5,"key":"/library/parts/5/123/file.mkv","file":"/media/Heat.mkv","size":1000,
            "Stream":[
              {"id":100,"streamType":2,"codec":"truehd","languageCode":"eng","displayTitle":"English (TRUEHD 7.1)","selected":true},
              {"id":101,"streamType":3,"codec":"srt","key":"/library/streams/101","languageCode":"eng","displayTitle":"English (SRT External)"},
              {"id":102,"streamType":3,"codec":"pgs","languageCode":"fre","displayTitle":"Français (PGS)"}]}]}]}]}}"#
}

fn direct_request() -> ServerPlaybackRequest {
    ServerPlaybackRequest {
        target: ServerPlaybackTarget {
            item: super::super::models::ServerItemRef {
                connection_id: "c1".into(),
                item_id: "10".into(),
            },
            media_source_id: Some("5".into()),
        },
        capabilities: ServerPlayerCapabilities {
            direct_play_all: true,
            allow_direct_play: true,
        },
        audio_stream_index: None,
        subtitle_stream_index: None,
    }
}

#[tokio::test]
async fn lists_movie_and_show_libraries_only() {
    let server = TestHttp::start(|_| {
        (
            200,
            r#"{"MediaContainer":{"Directory":[
                {"key":"1","title":"Movies","type":"movie"},
                {"key":"2","title":"TV Shows","type":"show"},
                {"key":"3","title":"Music","type":"artist"}]}}"#
                .into(),
        )
    });
    let plex = provider(&http_client());
    let session = session(&server.base);
    let libraries = ServerProvider::libraries(&plex, &session).await.unwrap();
    assert_eq!(libraries, vec![movies(), shows()]);
    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(
        requests[0].headers.get("x-plex-token").map(String::as_str),
        Some("server-token")
    );
    assert_eq!(
        requests[0]
            .headers
            .get("x-plex-client-identifier")
            .map(String::as_str),
        Some("device-1")
    );
}

#[tokio::test]
async fn reads_library_pages_with_numeric_tag_ids_and_unsigned_artwork() {
    let server = TestHttp::start(|_| {
        (
            200,
            r#"{"MediaContainer":{"totalSize":120,"Metadata":[{
                "ratingKey":"10","type":"movie","title":"The Matrix","year":1999,"thumb":"/library/metadata/10/thumb/1",
                "art":"/library/metadata/10/art/1","audienceRating":8.66,
                "Genre":[{"id":7,"tag":"Action"}],
                "Guid":[{"id":"imdb://tt0133093"},{"id":"tmdb://603"},{"id":"tvdb://169"}]}]}}"#
                .into(),
        )
    });
    let plex = provider(&http_client());
    let session = session(&server.base);
    let page = ServerProvider::library_page(&plex, &session, &movies(), 50, 50)
        .await
        .unwrap();
    let title = page.items.single();
    assert_eq!(page.total_count, Some(120));
    assert_eq!(
        title.preview.id,
        super::super::models::ServerItemRef {
            connection_id: "c1".into(),
            item_id: "10".into()
        }
        .encode()
    );
    assert_eq!(title.preview.kind, "movie");
    assert_eq!(title.preview.genres, vec!["Action"]);
    assert_eq!(title.preview.imdb_rating.as_deref(), Some("8.7"));
    assert_eq!(
        title.external_ids,
        TrackingExternalIds {
            imdb: Some("tt0133093".into()),
            tmdb: Some(603),
            tvdb: Some("169".into()),
            ..Default::default()
        }
    );
    let poster = title.preview.poster.unwrap_or_default();
    assert!(poster.starts_with(&format!("{}/photo/:/transcode?", server.base)));
    assert!(poster.ends_with("#nuvio-plex=c1"));
    assert!(!poster.contains("server-token"));
    let request = server.requests().single();
    assert_eq!(request.path, "/library/sections/1/all");
    assert_eq!(request.query("type"), Some("1"));
    assert_eq!(request.query("X-Plex-Container-Start"), Some("50"));
    assert_eq!(request.query("sort"), Some("addedAt:desc"));
}

#[tokio::test]
async fn show_details_carry_every_episode_and_its_watch_state() {
    let server = TestHttp::start(|request| {
        match request.path.as_str() {
        "/library/metadata/20" => (
            200,
            r#"{"MediaContainer":{"Metadata":[{"ratingKey":"20","type":"show","title":"Severance"}]}}"#
                .into(),
        ),
        "/library/metadata/20/allLeaves" => (
            200,
            r#"{"MediaContainer":{"Metadata":[
                {"ratingKey":"21","type":"episode","title":"Good News","parentIndex":1,"index":1,"duration":3000000,"viewCount":1},
                {"ratingKey":"22","type":"episode","title":"Half Loop","parentIndex":1,"index":2,"duration":3000000,"viewOffset":60000,"lastViewedAt":1700000000}]}}"#
                .into(),
        ),
        _ => (404, "".into()),
    }
    });
    let plex = provider(&http_client());
    let session = session(&server.base);
    let details = ServerProvider::details(&plex, &session, "20").await.unwrap();
    assert_eq!(details.meta.kind, "series");
    assert_eq!(
        details
            .meta
            .videos
            .iter()
            .map(|video| (video.season, video.episode))
            .collect::<Vec<_>>(),
        vec![(Some(1), Some(1)), (Some(1), Some(2))]
    );
    assert_eq!(details.user_states.len(), 2);
    assert!(details.user_states[0].played);
    assert!(!details.user_states[1].played);
    assert_eq!(details.user_states[1].position_ms, 60_000);
    assert_eq!(
        details.user_states[1].last_played_epoch_ms,
        Some(1_700_000_000_000)
    );
}

#[tokio::test]
async fn resume_row_shows_started_items_from_chosen_libraries() {
    let server = TestHttp::start(|_| {
        (
            200,
            r#"{"MediaContainer":{"Metadata":[
                {"ratingKey":"31","type":"episode","title":"Pilot","grandparentRatingKey":"30","grandparentTitle":"Lost","viewOffset":5000,"librarySectionID":2},
                {"ratingKey":"40","type":"movie","title":"Heat","viewOffset":0,"librarySectionID":1},
                {"ratingKey":"50","type":"movie","title":"Other","viewOffset":9000,"librarySectionID":9}]}}"#
                .into(),
        )
    });
    let plex = provider(&http_client());
    let session = session(&server.base);
    let resume = ServerProvider::resume_items(&plex, &session, 10).await.unwrap();
    assert_eq!(
        resume
            .iter()
            .map(|title| title.preview.id.clone())
            .collect::<Vec<_>>(),
        vec![
            super::super::models::ServerItemRef {
                connection_id: "c1".into(),
                item_id: "30".into()
            }
            .encode()
        ]
    );
    assert_eq!(resume[0].preview.name, "Lost");
}

#[tokio::test]
async fn finds_a_title_by_name_and_checks_its_ids() {
    let server = TestHttp::start(|_| {
        (
            200,
            r#"{"MediaContainer":{"Metadata":[
                {"ratingKey":"10","type":"movie","title":"The Matrix","year":1999,"Guid":[{"id":"tmdb://603"}]},
                {"ratingKey":"11","type":"movie","title":"The Matrix Reloaded","year":2003,"Guid":[{"id":"tmdb://604"}]}]}}"#
                .into(),
        )
    });
    let plex = provider(&http_client());
    let session = session(&server.base);
    let found = ServerProvider::lookup_title(
        &plex,
        &session,
        &movies(),
        ServerTitleQuery {
            ids: TrackingExternalIds {
                tmdb: Some(603),
                ..Default::default()
            },
            name: Some("The Matrix".into()),
            year: Some(1999),
            original_name: None,
        },
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(
        found
            .iter()
            .map(|entry| entry.item_id.as_str())
            .collect::<Vec<_>>(),
        vec!["10", "11"]
    );
    assert_eq!(server.requests()[0].query("year"), Some("1999"));
}

#[tokio::test]
async fn finds_an_episode_by_its_numbers() {
    let server = TestHttp::start(|_| {
        (
            200,
            r#"{"MediaContainer":{"Metadata":[
                {"ratingKey":"21","type":"episode","parentIndex":1,"index":1,"originallyAvailableAt":"2022-02-18"},
                {"ratingKey":"22","type":"episode","parentIndex":1,"index":2}]}}"#
                .into(),
        )
    });
    let plex = provider(&http_client());
    let session = session(&server.base);
    let episode = ServerProvider::find_episode(&plex, &session, "20", 1, 1)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(episode.item_id, "21");
    assert_eq!(episode.premiere_date.as_deref(), Some("2022-02-18"));
    assert!(
        ServerProvider::find_episode(&plex, &session, "20", 2, 1)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn marks_watched_with_the_library_scrobble() {
    let server = TestHttp::start(|_| (200, "".into()));
    let plex = provider(&http_client());
    let session = session(&server.base);
    ServerProvider::set_played(&plex, &session, "10", true)
        .await
        .unwrap();
    ServerProvider::set_played(&plex, &session, "10", false)
        .await
        .unwrap();
    let requests = server.requests();
    assert_eq!(
        requests
            .iter()
            .map(|request| request.path.as_str())
            .collect::<Vec<_>>(),
        vec!["/:/scrobble", "/:/unscrobble"]
    );
    assert_eq!(requests[0].query("key"), Some("10"));
    assert_eq!(
        requests[0].query("identifier"),
        Some("com.plexapp.plugins.library")
    );
}

#[tokio::test]
async fn describes_each_version() {
    let server = TestHttp::start(|_| (200, movie_item().into()));
    let plex = provider(&http_client());
    let session = session(&server.base);
    let candidate = ServerProvider::candidates(&plex, &session, "10")
        .await
        .unwrap()
        .remove(0);
    assert_eq!(candidate.target.media_source_id.as_deref(), Some("5"));
    assert_eq!(candidate.title, "4K");
    assert_eq!(candidate.description.as_deref(), Some("HEVC • TrueHD 7.1 • MKV"));
    assert_eq!(candidate.filename.as_deref(), Some("Heat.mkv"));
    assert_eq!(candidate.media.resolution, Some(2160));
    assert_eq!(candidate.media.video_codec.as_deref(), Some("HEVC"));
    assert_eq!(candidate.media.bitrate_kbps, Some(24_000));
    assert_eq!(
        candidate.media.labels,
        vec!["English (TRUEHD 7.1)", "eng", "TrueHD", "TrueHD", "7.1"]
    );
}

#[tokio::test]
async fn leaves_track_titles_out_of_the_formatter_labels() {
    // A track's title is its owner's free text, which Plex also puts in front of extendedDisplayTitle.
    let commentary = r#"{"id":103,"streamType":2,"codec":"ac3","languageCode":"eng","title":"Commentary with Stan Lee","displayTitle":"English (AC3 Stereo)","extendedDisplayTitle":"Commentary with Stan Lee (English AC3 Stereo)"},"#;
    let body = movie_item().replace("\"Stream\":[", &format!("\"Stream\":[{commentary}"));
    let server = TestHttp::start(move |_| (200, body.clone()));
    let plex = provider(&http_client());
    let session = session(&server.base);
    let labels = ServerProvider::candidates(&plex, &session, "10")
        .await
        .unwrap()
        .remove(0)
        .media
        .labels;
    assert!(
        labels
            .iter()
            .all(|label| !label.contains("Stan") && !label.contains("Commentary")),
        "{labels:?}"
    );
    assert!(
        labels.iter().any(|label| label == "English AC3 Stereo"),
        "{labels:?}"
    );
}

#[tokio::test]
async fn names_dts_by_its_usual_name() {
    let body = movie_item().replace(
        "\"audioCodec\":\"truehd\",\"audioChannels\":8",
        "\"audioCodec\":\"dca\",\"audioChannels\":6",
    );
    let server = TestHttp::start(move |_| (200, body.clone()));
    let plex = provider(&http_client());
    let session = session(&server.base);
    let candidate = ServerProvider::candidates(&plex, &session, "10")
        .await
        .unwrap()
        .remove(0);
    assert_eq!(candidate.description.as_deref(), Some("HEVC • DTS 5.1 • MKV"));
}

#[tokio::test]
async fn direct_play_streams_the_part_with_the_token_in_headers() {
    let server = TestHttp::start(|request| {
        if request.path.starts_with("/library/parts/") {
            (206, "x".into())
        } else {
            (200, movie_item().into())
        }
    });
    let plex = provider(&http_client());
    let session = session(&server.base);
    let playback = ServerProvider::prepare_playback(&plex, &session, direct_request())
        .await
        .unwrap();
    assert_eq!(playback.play_method, ServerPlayMethod::DirectPlay);
    assert!(
        playback
            .url
            .starts_with(&format!("{}/library/parts/5/123/file.mkv?", server.base))
    );
    let session_id = playback.play_session_id.clone().unwrap();
    assert_eq!(session_id.len(), 32);
    assert_eq!(
        playback.url,
        format!(
            "{}{}?X-Plex-Session-Identifier={session_id}",
            server.base, "/library/parts/5/123/file.mkv"
        )
    );
    assert_eq!(
        playback.headers.get("X-Plex-Token").map(String::as_str),
        Some("server-token")
    );
    assert!(!playback.url.contains("server-token"));
    let subtitle = playback.subtitles.single();
    assert_eq!(subtitle.url, format!("{}/library/streams/101", server.base));
    assert_eq!(subtitle.language, "eng");
    assert_eq!(
        subtitle
            .headers
            .as_ref()
            .and_then(|headers| headers.get("X-Plex-Token"))
            .map(String::as_str),
        Some("server-token")
    );
    assert_eq!(
        server.requests_for("/library/parts/5/123/file.mkv")[0]
            .headers
            .get("range")
            .map(String::as_str),
        Some("bytes=0-0")
    );
}

/// SEC-02: Plex signs playback through the `X-Plex-Token` header, which upstream already
/// refused to share; the stricter host guard still refuses the stream (media-server target),
/// and an addon URL that carries the token in its query is refused too.
#[tokio::test]
async fn party_host_still_refuses_plex_streams() {
    let server = TestHttp::start(|request| {
        if request.path.starts_with("/library/parts/") {
            (206, "x".into())
        } else {
            (200, movie_item().into())
        }
    });
    let plex = provider(&http_client());
    let session = session(&server.base);
    let playback = ServerProvider::prepare_playback(&plex, &session, direct_request())
        .await
        .unwrap();
    assert!(playback.headers.contains_key("X-Plex-Token"));
    assert!(!nuvio_party::can_share_stream(&playback.url, true));
    let signed = format!("{}{}", playback.url, "&X-Plex-Token=server-token");
    assert!(!nuvio_party::can_share_stream(&signed, false));
}

#[tokio::test]
async fn a_format_exo_player_cannot_play_goes_straight_to_plexs_conversion() {
    let server = TestHttp::start(|request| {
        if request.path == "/video/:/transcode/universal/decision" {
            (
                200,
                r#"{"MediaContainer":{"generalDecisionCode":1001,"transcodeDecisionText":"Audio is transcoding"}}"#
                    .into(),
            )
        } else {
            (200, movie_item().into())
        }
    });
    let plex = provider(&http_client());
    let session = session(&server.base);
    let mut request = direct_request();
    request.capabilities = ServerPlayerCapabilities {
        direct_play_all: false,
        allow_direct_play: true,
    };
    let playback = ServerProvider::prepare_playback(&plex, &session, request)
        .await
        .unwrap();
    assert_eq!(playback.play_method, ServerPlayMethod::Transcode);
    assert!(
        !server
            .requests()
            .iter()
            .any(|request| request.path.starts_with("/library/parts/"))
    );
}

#[tokio::test]
async fn a_format_exo_player_can_play_is_played_directly() {
    let body = movie_item().replace("\"audioCodec\":\"truehd\"", "\"audioCodec\":\"eac3\"");
    let server = TestHttp::start(move |request| {
        if request.path.starts_with("/library/parts/") {
            (206, "x".into())
        } else {
            (200, body.clone())
        }
    });
    let plex = provider(&http_client());
    let session = session(&server.base);
    let mut request = direct_request();
    request.capabilities = ServerPlayerCapabilities {
        direct_play_all: false,
        allow_direct_play: true,
    };
    let playback = ServerProvider::prepare_playback(&plex, &session, request)
        .await
        .unwrap();
    assert_eq!(playback.play_method, ServerPlayMethod::DirectPlay);
}

#[tokio::test]
async fn a_refused_file_means_plex_blocks_playing_away_from_home() {
    let server = TestHttp::start(|request| {
        if request.path.starts_with("/library/parts/") {
            (403, "".into())
        } else {
            (200, movie_item().into())
        }
    });
    let plex = provider(&http_client());
    let session = session(&server.base);
    let error = ServerProvider::prepare_playback(&plex, &session, direct_request())
        .await
        .unwrap_err();
    assert_eq!(error.failure(), ServerFailure::RemotePlaybackBlocked);
}

#[tokio::test]
async fn prepare_playback_fetches_fresh_parts_even_when_provider_is_reused() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let updated = std::sync::Arc::new(AtomicBool::new(false));
    let updated_flag = updated.clone();
    let server = TestHttp::start(move |request| {
        if request.path.starts_with("/library/parts/") {
            (206, "x".into())
        } else if updated_flag.load(Ordering::Acquire) {
            (
                200,
                movie_item()
                    .replace("\"id\":5", "\"id\":6")
                    .replace("/library/parts/5/123/file.mkv", "/library/parts/6/123/file.mkv"),
            )
        } else {
            (200, movie_item().into())
        }
    });
    let plex = provider(&http_client());
    let session = session(&server.base);
    ServerProvider::details(&plex, &session, "10").await.unwrap();
    updated.store(true, Ordering::Release);
    let error = ServerProvider::prepare_playback(&plex, &session, direct_request())
        .await
        .unwrap_err();
    assert_eq!(error.failure(), ServerFailure::NotFound);
    assert!(server.requests_for("/library/parts/5/123/file.mkv").is_empty());
    assert!(server.requests_for("/library/parts/6/123/file.mkv").is_empty());
}

#[tokio::test]
async fn fallback_asks_plex_to_convert_and_stops_the_conversion_at_the_end() {
    let server = TestHttp::start(|request| {
        match request.path.as_str() {
        "/video/:/transcode/universal/decision" => (
            200,
            r#"{"MediaContainer":{"generalDecisionCode":1001,"transcodeDecisionText":"Video is transcoding"}}"#
                .into(),
        ),
        "/library/parts/5" => (200, "".into()),
        "/:/timeline" | "/video/:/transcode/universal/stop" => (200, "".into()),
        _ => (200, movie_item().into()),
    }
    });
    let plex = provider(&http_client());
    let session = session(&server.base);
    let mut request = direct_request();
    request.capabilities = ServerPlayerCapabilities {
        direct_play_all: true,
        allow_direct_play: false,
    };
    request.subtitle_stream_index = Some(102);
    let playback = ServerProvider::prepare_playback(&plex, &session, request)
        .await
        .unwrap();
    ServerProvider::report(
        &plex,
        &session,
        &playback,
        ServerPlaybackEvent {
            event_type: ServerPlaybackEventType::Start,
            position_ms: 60_000,
            is_paused: false,
        },
    )
    .await
    .unwrap();
    ServerProvider::report(
        &plex,
        &session,
        &playback,
        ServerPlaybackEvent {
            event_type: ServerPlaybackEventType::Stop,
            position_ms: 120_000,
            is_paused: true,
        },
    )
    .await
    .unwrap();
    assert_eq!(playback.play_method, ServerPlayMethod::Transcode);
    assert!(playback.url.starts_with(&format!(
        "{}/video/:/transcode/universal/start.m3u8?",
        server.base
    )));
    assert_eq!(playback.transcode_reasons, vec!["Video is transcoding"]);
    assert_eq!(
        playback
            .burn_in_subtitles
            .iter()
            .map(|track| (track.index, track.selected))
            .collect::<Vec<_>>(),
        vec![(101, false), (102, true)]
    );
    let choice = server.requests_for("/library/parts/5").single();
    assert_eq!(choice.method, "PUT");
    assert_eq!(choice.query("subtitleStreamID"), Some("102"));
    let timeline: Vec<Request> = server.requests_for("/:/timeline");
    assert_eq!(
        timeline
            .iter()
            .filter_map(|request| request.query("state"))
            .collect::<Vec<_>>(),
        vec!["playing", "stopped"]
    );
    assert_eq!(timeline.last().unwrap().query("state"), Some("stopped"));
    assert_eq!(timeline.last().unwrap().query("time"), Some("120000"));
    let stop = server.requests_for("/video/:/transcode/universal/stop").single();
    assert_eq!(stop.query("session"), playback.play_session_id.as_deref());
}

#[tokio::test]
async fn failed_final_timeline_still_stops_the_transcode_once() {
    let server = TestHttp::start(|request| {
        match request.path.as_str() {
        "/video/:/transcode/universal/decision" => (
            200,
            r#"{"MediaContainer":{"generalDecisionCode":1001,"transcodeDecisionText":"Video is transcoding"}}"#.into(),
        ),
        "/:/timeline" if request.query("state") == Some("stopped") => (500, "".into()),
        "/:/timeline" | "/video/:/transcode/universal/stop" => (200, "".into()),
        _ => (200, movie_item().into()),
    }
    });
    let plex = provider(&http_client());
    let session = session(&server.base);
    let mut request = direct_request();
    request.capabilities.allow_direct_play = false;
    let playback = plex.prepare_playback(&session, request).await.unwrap();
    let event = ServerPlaybackEvent {
        event_type: ServerPlaybackEventType::Start,
        position_ms: 1000,
        is_paused: false,
    };
    plex.report(&session, &playback, event).await.unwrap();
    let stop = ServerPlaybackEvent {
        event_type: ServerPlaybackEventType::Stop,
        ..event
    };
    assert!(plex.report(&session, &playback, stop).await.is_err());
    plex.report(&session, &playback, stop).await.unwrap();
    assert_eq!(server.requests_for("/video/:/transcode/universal/stop").len(), 1);
}

#[tokio::test]
async fn a_play_that_never_started_leaves_the_resume_point_alone() {
    let server = TestHttp::start(|request| {
        match request.path.as_str() {
        "/video/:/transcode/universal/decision" => (
            200,
            r#"{"MediaContainer":{"generalDecisionCode":1001,"transcodeDecisionText":"Video is transcoding"}}"#
                .into(),
        ),
        "/library/parts/5" => (200, "".into()),
        "/:/timeline" | "/video/:/transcode/universal/stop" => (200, "".into()),
        _ => (200, movie_item().into()),
    }
    });
    let plex = provider(&http_client());
    let session = session(&server.base);
    let mut request = direct_request();
    request.capabilities = ServerPlayerCapabilities {
        direct_play_all: true,
        allow_direct_play: false,
    };
    let playback = ServerProvider::prepare_playback(&plex, &session, request)
        .await
        .unwrap();
    ServerProvider::report(
        &plex,
        &session,
        &playback,
        ServerPlaybackEvent {
            event_type: ServerPlaybackEventType::Stop,
            position_ms: 0,
            is_paused: true,
        },
    )
    .await
    .unwrap();
    assert!(server.requests_for("/:/timeline").is_empty());
    assert_eq!(server.requests_for("/video/:/transcode/universal/stop").len(), 1);
}

#[tokio::test]
async fn a_conversion_that_copies_the_video_is_a_direct_stream() {
    let server = TestHttp::start(|request| {
        if request.path == "/video/:/transcode/universal/decision" {
            (
                200,
                r#"{"MediaContainer":{"generalDecisionCode":1001,"transcodeDecisionText":"Direct play not available; Conversion OK.",
                    "Metadata":[{"Media":[{"Part":[{"Stream":[{"streamType":1,"decision":"copy"},{"streamType":2,"decision":"transcode"}]}]}]}]}}"#
                    .into(),
            )
        } else {
            (200, movie_item().into())
        }
    });
    let plex = provider(&http_client());
    let session = session(&server.base);
    let mut request = direct_request();
    request.capabilities = ServerPlayerCapabilities {
        direct_play_all: true,
        allow_direct_play: false,
    };
    let playback = ServerProvider::prepare_playback(&plex, &session, request)
        .await
        .unwrap();
    assert_eq!(playback.play_method, ServerPlayMethod::DirectStream);
    assert!(playback.transcode_reasons.is_empty());
}

#[tokio::test]
async fn a_refused_conversion_fails() {
    let server = TestHttp::start(|request| {
        if request.path == "/video/:/transcode/universal/decision" {
            (
                200,
                r#"{"MediaContainer":{"generalDecisionCode":2000,"generalDecisionText":"Not allowed"}}"#
                    .into(),
            )
        } else {
            (200, movie_item().into())
        }
    });
    let plex = provider(&http_client());
    let session = session(&server.base);
    let mut request = direct_request();
    request.capabilities = ServerPlayerCapabilities {
        direct_play_all: true,
        allow_direct_play: false,
    };
    let error = ServerProvider::prepare_playback(&plex, &session, request)
        .await
        .unwrap_err();
    assert_eq!(error.failure(), ServerFailure::Unsupported);
}

#[test]
fn reads_ids_from_older_agents() {
    assert_eq!(
        legacy_guid_ids(Some("com.plexapp.agents.imdb://tt0133093?lang=en")),
        TrackingExternalIds {
            imdb: Some("tt0133093".into()),
            ..Default::default()
        }
    );
    assert_eq!(
        legacy_guid_ids(Some("com.plexapp.agents.themoviedb://603?lang=en")),
        TrackingExternalIds {
            tmdb: Some(603),
            ..Default::default()
        }
    );
    assert_eq!(
        legacy_guid_ids(Some("com.plexapp.agents.thetvdb://121361?lang=en")),
        TrackingExternalIds {
            tvdb: Some("121361".into()),
            ..Default::default()
        }
    );
    assert_eq!(
        legacy_guid_ids(Some("com.plexapp.agents.hama://anidb-23?lang=en")),
        TrackingExternalIds {
            anidb: Some(23),
            ..Default::default()
        }
    );
    assert_eq!(
        legacy_guid_ids(Some("plex://movie/5d776825880197001ec967c6")),
        TrackingExternalIds::default()
    );
}

#[test]
fn links_name_the_connection_but_carry_no_token() {
    let link = artwork::picture(
        "http://192.168.1.20:32400",
        "c1",
        "/library/metadata/1/thumb/2",
        400,
        600,
    )
    .unwrap();
    assert!(link.starts_with("http://192.168.1.20:32400/photo/:/transcode?width=400&height=600"));
    assert!(link.ends_with("#nuvio-plex=c1"));
    assert_eq!(artwork::connection_id(&link).as_deref(), Some("c1"));
    assert_eq!(
        artwork::picture(
            "https://media.example",
            "c1",
            "https://image.tmdb.org/a.jpg",
            1,
            1
        )
        .as_deref(),
        Some("https://image.tmdb.org/a.jpg")
    );
    assert!(artwork::picture("https://media.example", "c1", "relative/path", 1, 1).is_none());
    assert!(artwork::connection_id("https://image.tmdb.org/a.jpg").is_none());
}

#[test]
fn signing_adds_the_token_and_drops_the_mark() {
    let link = artwork::picture(
        "http://192.168.1.20:32400",
        "c1",
        "/library/metadata/1/thumb/2",
        400,
        600,
    )
    .unwrap();
    let signed = artwork::signed(&link, "http://192.168.1.20:32400", "server-token").unwrap();
    let signed = url::Url::parse(&signed).unwrap();
    let params: HashMap<String, String> = signed
        .query_pairs()
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect();
    assert_eq!(
        params.get("X-Plex-Token").map(String::as_str),
        Some("server-token")
    );
    assert_eq!(
        params.get("url").map(String::as_str),
        Some("/library/metadata/1/thumb/2")
    );
    assert!(signed.fragment().is_none_or(str::is_empty));
}

#[test]
fn follows_the_server_to_its_current_address() {
    let link = artwork::picture(
        "http://192.168.1.20:32400",
        "c1",
        "/library/metadata/1/thumb/2",
        400,
        600,
    )
    .unwrap();
    let signed = artwork::signed(&link, "https://203-0-113-5.abc.plex.direct:32400", "server-token").unwrap();
    let signed = url::Url::parse(&signed).unwrap();
    assert_eq!(signed.host_str(), Some("203-0-113-5.abc.plex.direct"));
    assert_eq!(signed.port(), Some(32400));
    assert_eq!(signed.path(), "/photo/:/transcode");
    let params: HashMap<String, String> = signed
        .query_pairs()
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect();
    assert_eq!(params.get("width").map(String::as_str), Some("400"));
}

#[test]
fn only_picture_links_are_signed() {
    assert!(
        artwork::signed(
            "http://192.168.1.20:32400/library/parts/5/file.mkv#nuvio-plex=c1",
            "http://x",
            "t"
        )
        .is_none()
    );
}

trait SingleExt<T> {
    fn single(self) -> T;
}

impl<T> SingleExt<T> for Vec<T> {
    fn single(mut self) -> T {
        assert_eq!(self.len(), 1, "expected exactly one item");
        self.remove(0)
    }
}
