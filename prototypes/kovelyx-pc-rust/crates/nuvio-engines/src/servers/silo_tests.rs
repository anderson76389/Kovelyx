//! `SiloProviderTest.kt` + `SiloArtworkTest.kt` ported.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use serde_json::Value;

use super::super::models::{ServerConnection, ServerPlayerCapabilities};
use super::*;

#[derive(Debug, Clone)]
struct Request {
    method: String,
    path: String,
    query: HashMap<String, String>,
    headers: HashMap<String, String>,
    body: String,
}

impl Request {
    fn query(&self, name: &str) -> Option<&str> {
        self.query.get(name).map(String::as_str)
    }
    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or(Value::Null)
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
                        let target = parts.get(1).copied().unwrap_or("/");
                        let url = url::Url::parse(&format!("http://localhost{target}")).ok();
                        let path = url
                            .as_ref()
                            .map(|url| url.path().to_string())
                            .unwrap_or_else(|| target.split('?').next().unwrap_or(target).to_string());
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
                        std::thread::sleep(Duration::from_millis(1));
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

fn ok(body: &str) -> (u16, String) {
    (200, body.to_string())
}

fn problem(status: u16, code: &str) -> (u16, String) {
    (
        status,
        format!(r#"{{"type":"https://silo.example/problems/{code}","title":"x"}}"#),
    )
}

fn http_client() -> HttpClient {
    HttpClient::new(nuvio_net::NetConfig::default()).unwrap()
}

fn provider(_server: &TestHttp, clock: Arc<AtomicI64>) -> SiloProvider {
    SiloProvider::with_now(http_client(), "device-1".into(), move || {
        clock.load(Ordering::SeqCst)
    })
}

fn credential(clock: i64) -> SiloCredential {
    SiloCredential {
        access: "access-1".into(),
        refresh: "refresh-1".into(),
        issued_at_ms: clock,
        access_expires_at_ms: clock + 8 * 3_600_000,
        profile_id: "p1".into(),
        profile_token: Some("pin-token".into()),
        sign_in_id: String::new(),
        synced_at_ms: 0,
    }
}

fn session(address: &str, credential: &SiloCredential, libraries: Vec<ServerLibrary>) -> ServerSession {
    ServerSession {
        connection: ServerConnection {
            id: "c1".into(),
            provider_id: "silo".into(),
            name: "Silo".into(),
            address: address.into(),
            remote_server_id: "server-1".into(),
            remote_user_id: "u1".into(),
            user_name: "viewer".into(),
            credential_ref: "k1".into(),
            libraries,
            enabled: true,
            use_catalog_metadata: false,
            import_watch_state: false,
        },
        token: serde_json::to_string(credential).unwrap(),
    }
}

fn silo_server(address: &str, name: &str, password: bool, code: bool, cancels: bool) -> SiloServer {
    SiloServer {
        address: address.into(),
        server_id: "server-1".into(),
        name: name.into(),
        password_sign_in: password,
        code_sign_in: code,
        cancels_codes: cancels,
    }
}

fn movies() -> ServerLibrary {
    ServerLibrary {
        id: "l1".into(),
        name: "Movies".into(),
        kind: ServerMediaKind::Movie,
        selected: true,
    }
}

fn playback_route(request: &Request) -> (u16, String) {
    match request.path.as_str() {
        "/api/v2/playback/capabilities" => ok(
            r#"{"installation_id":"inst-1","state":"available","allowed":true,"protocol_versions":[3],"features":["sequenced_progress_v1"]}"#,
        ),
        "/api/v2/watch/movie-tmdb-603" => ok(
            r#"{"content_id":"movie-tmdb-603","versions":[{"file_id":"f1","resolution":"2160p","codec_video":"hevc","container":"mkv",
               "video_tracks":[{"dv_profile":7,"dv_bl_compat_id":6}],
               "audio_tracks":[{"codec":"truehd","profile":"Dolby TrueHD + Dolby Atmos","layout":"7.1","language":"eng","default":true}]}]}"#,
        ),
        "/api/v2/playback/start" => ok(
            r#"{"outcome":"playable","session_id":"s1","playback_plan":{"plan_id":"p","plan_attempt_key":"k","delivery":"original_http",
               "stream":{"url":"/api/v2/stream/s1/original"},
               "selected_tracks":{"audio":{"id":"a0","index":0}},
               "subtitle":{"inventory":[{"track_id":"t1","combined_index":3,"source":"sidecar","language":"eng","label":"English","delivery":"sidecar","url":"/api/v2/subs/t1.vtt"}]},
               "timeline":{"timeline_offset_seconds":0,"can_seek_anywhere":true}}}"#,
        ),
        _ => ok("{}"),
    }
}

fn playback_request() -> ServerPlaybackRequest {
    ServerPlaybackRequest {
        target: ServerPlaybackTarget {
            item: super::super::models::ServerItemRef {
                connection_id: "c1".into(),
                item_id: "movie-tmdb-603".into(),
            },
            media_source_id: Some("f1".into()),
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
async fn finds_the_server_and_how_it_signs_in() {
    let server = TestHttp::start(|request| match request.path.as_str() {
        "/api/v2/system/info" => ok(r#"{"api_major":2}"#),
        "/api/v2/system/identity" => ok(r#"{"server_id":"server-1"}"#),
        "/api/v2/auth/providers" => ok(r#"{"password_login":true,"items":[]}"#),
        "/api/v2/theme/branding" => ok(r#"{"server_name":"Paul's Silo"}"#),
        "/api/v2/auth/device/capability" => ok(r#"{"state":"available","cancel":true}"#),
        other => panic!("unexpected {other}"),
    });
    let clock = Arc::new(AtomicI64::new(1_000_000));
    let silo = provider(&server, clock);
    let typed = format!("{}/", server.base.trim_start_matches("http://"));
    let found = silo.find_server(&typed).await.unwrap();
    assert_eq!(found.address, server.base);
    assert_eq!(found.server_id, "server-1");
    assert_eq!(found.name, "Paul's Silo");
    assert!(found.password_sign_in);
    assert!(found.code_sign_in);
}

#[tokio::test]
async fn a_website_that_is_not_silo_says_so() {
    let server = TestHttp::start(|_| ok("<html>Welcome</html>"));
    let clock = Arc::new(AtomicI64::new(1_000_000));
    let silo = provider(&server, clock);
    let error = silo.find_server(&server.base).await.unwrap_err();
    assert_eq!(
        error.sign_in_problem(),
        Some(super::super::silo_account::SiloSignInProblem::NotSilo)
    );
}

#[tokio::test]
async fn a_code_moves_its_deadline_while_someone_has_it_open() {
    let server = TestHttp::start(|request| match request.path.as_str() {
        "/api/v2/auth/device/start" => ok(
            r#"{"device_code":"dev","user_code":"48217730","verification_uri":"https://silo.example.com/activate",
               "verification_uri_complete":"https://silo.example.com/activate?code=48217730","expires_in":900,
               "expires_at":"2026-11-08T10:15:00Z","interval":3}"#,
        ),
        _ => ok(r#"{"status":"pending","opened":true,"expires_at":"2026-11-08T10:20:00Z","poll_after":5}"#),
    });
    let clock = Arc::new(AtomicI64::new(1_000_000));
    let silo = provider(&server, clock);
    let server_info = silo_server(&server.base, "Silo", true, true, true);
    let code = silo.start_code(&server_info).await.unwrap();
    let status = silo.poll_code(&server_info, &code).await.unwrap();
    assert_eq!(code.shown_code(), "4821 7730");
    match status {
        SiloCodeStatus::Waiting {
            opened,
            expires_at_ms,
            poll_after_ms,
        } => {
            assert!(opened);
            assert_eq!(expires_at_ms, 1_000_000 + 900_000 + 300_000);
            assert_eq!(poll_after_ms, 5_000);
        }
        _ => panic!("expected waiting"),
    }
}

#[tokio::test]
async fn an_approved_code_hands_over_the_tokens() {
    let server = TestHttp::start(|_| {
        ok(
            r#"{"status":"approved","tokens":{"access_token":"a","refresh_token":"r","expires_in":3600,"user":{"id":"u1","username":"paul"}}}"#,
        )
    });
    let clock = Arc::new(AtomicI64::new(1_000_000));
    let silo = provider(&server, clock);
    let server_info = silo_server(&server.base, "Silo", true, true, true);
    let code = SiloCode {
        device_code: "dev".into(),
        user_code: "48217730".into(),
        link: String::new(),
        link_with_code: String::new(),
        expires_at_ms: 1_001_000,
        server_expires_at: None,
        poll_every_ms: 3_000,
    };
    match silo.poll_code(&server_info, &code).await.unwrap() {
        SiloCodeStatus::Approved(tokens) => {
            assert_eq!(tokens.user_name, "paul");
            assert_eq!(tokens.access_expires_at_ms, 1_000_000 + 3_600_000);
        }
        _ => panic!("expected approved"),
    }
}

#[tokio::test]
async fn a_temporary_password_is_refused_and_the_sign_in_ended() {
    let server = TestHttp::start(|request| match request.path.as_str() {
        "/api/v2/auth/login" => ok(
            r#"{"access_token":"a","refresh_token":"r","expires_in":3600,"user":{"id":"u1","username":"paul","password_change_required":true}}"#,
        ),
        _ => ok(""),
    });
    let clock = Arc::new(AtomicI64::new(1_000_000));
    let silo = provider(&server, clock);
    let server_info = silo_server(&server.base, "Silo", true, false, false);
    let error = silo
        .password_sign_in(&server_info, "paul", "secret")
        .await
        .err()
        .expect("expected error");
    assert_eq!(
        error.sign_in_problem(),
        Some(super::super::silo_account::SiloSignInProblem::TemporaryPassword)
    );
    let logout = server.requests_for("/api/v2/auth/logout").single();
    assert_eq!(
        logout.headers.get("authorization").map(String::as_str),
        Some("Bearer a")
    );
}

#[tokio::test]
async fn password_sign_in_switched_off_is_named() {
    let server = TestHttp::start(|_| problem(403, "local_login_disabled"));
    let clock = Arc::new(AtomicI64::new(1_000_000));
    let silo = provider(&server, clock);
    let server_info = silo_server(&server.base, "Silo", true, true, true);
    let error = silo
        .password_sign_in(&server_info, "paul", "secret")
        .await
        .err()
        .expect("expected error");
    assert_eq!(error.failure, ServerFailure::Forbidden);
    assert_eq!(
        error.sign_in_problem(),
        Some(super::super::silo_account::SiloSignInProblem::PasswordSignInOff)
    );
}

#[tokio::test]
async fn the_saved_token_holds_the_profile() {
    let server = TestHttp::start(|_| panic!("no request expected"));
    let clock = Arc::new(AtomicI64::new(1_000_000));
    let silo = provider(&server, clock);
    let server_info = silo_server(&server.base, "Paul's Silo", true, true, true);
    let tokens = SiloTokens {
        access: "a".into(),
        refresh: "r".into(),
        issued_at_ms: 1_000_000,
        access_expires_at_ms: 1_000_000 + 3_600_000,
        user_id: "u1".into(),
        user_name: "paul".into(),
        password_change_needed: false,
    };
    let kids = SiloProfile {
        id: "p2".into(),
        name: "Kids".into(),
        has_pin: true,
        is_child: true,
        is_primary: false,
    };
    let sign_in = silo.sign_in(&server_info, &tokens, &kids, Some("pin-token".into()), 2);
    assert_eq!(sign_in.user_name, "paul · Kids");
    assert_eq!(sign_in.user_id, "u1/p2");
    let saved = silo.credential_or_null(&sign_in.token).unwrap();
    assert_eq!(saved.profile_id, "p2");
    assert_eq!(saved.profile_token.as_deref(), Some("pin-token"));
    assert_eq!(saved.refresh, "r");
}

#[tokio::test]
async fn requests_carry_the_token_and_profile() {
    let server = TestHttp::start(|_| {
        ok(r#"{"items":[
            {"id":"l1","name":"Movies","type":"movies","sort_order":2},
            {"id":"l2","name":"Shows","type":"series","sort_order":1},
            {"id":"l3","name":"Everything","type":"mixed","sort_order":3},
            {"id":"l4","name":"Music","type":"music","sort_order":4}]}"#)
    });
    let clock = Arc::new(AtomicI64::new(1_000_000));
    let silo = provider(&server, clock);
    let cred = credential(1_000_000);
    let session = session(&server.base, &cred, Vec::new());
    let libraries = ServerProvider::libraries(&silo, &session).await.unwrap();
    assert_eq!(
        libraries
            .iter()
            .map(|library| library.id.as_str())
            .collect::<Vec<_>>(),
        vec!["l2", "l1", "l3"]
    );
    assert_eq!(libraries.last().unwrap().kind, ServerMediaKind::Mixed);
    let request = server.requests().single();
    assert_eq!(
        request.headers.get("authorization").map(String::as_str),
        Some("Bearer access-1")
    );
    assert_eq!(
        request.headers.get("x-profile-id").map(String::as_str),
        Some("p1")
    );
    assert_eq!(
        request.headers.get("x-profile-token").map(String::as_str),
        Some("pin-token")
    );
}

#[tokio::test]
async fn pages_through_a_library_with_silos_cursors() {
    let server = TestHttp::start(|request| {
        let cursor = request.query("cursor");
        ok(&format!(
            r#"{{"items":[{{"content_id":"movie-tmdb-{}","type":"movie","title":"T",
               "poster_url":"/api/v2/artwork/p.jpg?exp=2000000000&sig=x"}}],
               "page":{{"has_more":true,"next_cursor":"next-1"}},"total":2,"total_exact":true,"window_cursor":"w"}}"#,
            if cursor.is_none() { 1 } else { 2 }
        ))
    });
    let clock = Arc::new(AtomicI64::new(1_000_000));
    let silo = provider(&server, clock);
    let cred = credential(1_000_000);
    let session = session(&server.base, &cred, Vec::new());
    let first = ServerProvider::library_page(&silo, &session, &movies(), 0, 1)
        .await
        .unwrap();
    let second = ServerProvider::library_page(&silo, &session, &movies(), 1, 1)
        .await
        .unwrap();
    assert_eq!(first.total_count, Some(2));
    assert_eq!(
        first.items[0].preview.id,
        super::super::models::ServerItemRef {
            connection_id: "c1".into(),
            item_id: "movie-tmdb-1".into()
        }
        .encode()
    );
    assert_eq!(
        first.items[0].external_ids,
        TrackingExternalIds {
            tmdb: Some(1),
            ..Default::default()
        }
    );
    let requests = server.requests();
    assert_eq!(requests[1].query("cursor"), Some("next-1"));
    assert_eq!(
        second.items[0].preview.id,
        super::super::models::ServerItemRef {
            connection_id: "c1".into(),
            item_id: "movie-tmdb-2".into()
        }
        .encode()
    );
    assert_eq!(requests[0].query("type"), Some("movie"));
    assert_eq!(requests[0].query("sort"), Some("-added_at"));
    let poster = first.items[0].preview.poster.clone().unwrap_or_default();
    assert!(poster.starts_with(&format!("{}/api/v2/artwork/p.jpg?exp=2000000000", server.base)));
    assert!(poster.ends_with("#nuvio-silo=c1.movie-tmdb-1.poster"));
}

#[tokio::test]
async fn a_title_named_after_its_id_is_one_read_away() {
    let server = TestHttp::start(|request| match request.path.as_str() {
        "/api/v2/catalog/items/movie-tmdb-603" => ok(
            r#"{"content_id":"movie-tmdb-603","type":"movie","title":"The Matrix","year":1999,"imdb_id":"tt0133093"}"#,
        ),
        _ => (404, String::new()),
    });
    let clock = Arc::new(AtomicI64::new(1_000_000));
    let silo = provider(&server, clock);
    let cred = credential(1_000_000);
    let session = session(&server.base, &cred, Vec::new());
    let found = ServerProvider::lookup_title(
        &silo,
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
        vec!["movie-tmdb-603"]
    );
    assert_eq!(found[0].ids.imdb.as_deref(), Some("tt0133093"));
    assert_eq!(server.requests().len(), 1);
}

#[tokio::test]
async fn finds_an_episode_under_a_series_named_after_its_id() {
    let server = TestHttp::start(|request| match request.path.as_str() {
        "/api/v2/catalog/items/episode-tvdb-121361-1-2" => ok(
            r#"{"content_id":"episode-tvdb-121361-1-2","type":"episode","season_number":1,"episode_number":2,"air_date":"2011-04-24"}"#,
        ),
        _ => (404, String::new()),
    });
    let clock = Arc::new(AtomicI64::new(1_000_000));
    let silo = provider(&server, clock);
    let cred = credential(1_000_000);
    let session = session(&server.base, &cred, Vec::new());
    let found = ServerProvider::find_episode(&silo, &session, "series-tvdb-121361", 1, 2)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(found.item_id, "episode-tvdb-121361-1-2");
    assert_eq!(found.premiere_date.as_deref(), Some("2011-04-24"));
}

#[tokio::test]
async fn describes_each_version() {
    let server = TestHttp::start(playback_route);
    let clock = Arc::new(AtomicI64::new(1_000_000));
    let silo = provider(&server, clock);
    let cred = credential(1_000_000);
    let session = session(&server.base, &cred, Vec::new());
    let candidate = ServerProvider::candidates(&silo, &session, "movie-tmdb-603")
        .await
        .unwrap()
        .remove(0);
    assert_eq!(candidate.title, "2160p");
    assert_eq!(
        candidate.description.as_deref(),
        Some("HEVC • DV P7.6 • eng TrueHD Atmos 7.1 • MKV")
    );
    assert_eq!(candidate.media.resolution, Some(2160));
    assert_eq!(candidate.media.video_codec.as_deref(), Some("HEVC"));
    assert_eq!(
        candidate.media.labels,
        vec![
            "HEVC • DV P7.6",
            "eng TrueHD Atmos 7.1",
            "Dolby TrueHD + Dolby Atmos",
            "eng"
        ]
    );
}

#[tokio::test]
async fn leaves_out_language_codes_that_are_not_a_language() {
    let server = TestHttp::start(|request| {
        if request.path == "/api/v2/watch/movie-tmdb-603" {
            ok(
                r#"{"content_id":"movie-tmdb-603","versions":[{"file_id":"f1","resolution":"1080p","codec_video":"h264","container":"mkv",
               "audio_tracks":[{"codec":"eac3","layout":"5.1(side)","language":"mul","default":true}]}]}"#,
            )
        } else {
            playback_route(request)
        }
    });
    let clock = Arc::new(AtomicI64::new(1_000_000));
    let silo = provider(&server, clock);
    let cred = credential(1_000_000);
    let session = session(&server.base, &cred, Vec::new());
    let candidate = ServerProvider::candidates(&silo, &session, "movie-tmdb-603")
        .await
        .unwrap()
        .remove(0);
    assert_eq!(candidate.description.as_deref(), Some("AVC • EAC3 5.1 • MKV"));
}

#[tokio::test]
async fn starts_playback_from_silos_plan() {
    let server = TestHttp::start(playback_route);
    let clock = Arc::new(AtomicI64::new(1_000_000));
    let silo = provider(&server, clock);
    let cred = credential(1_000_000);
    let session = session(&server.base, &cred, Vec::new());
    let playback = ServerProvider::prepare_playback(&silo, &session, playback_request())
        .await
        .unwrap();
    assert_eq!(playback.play_method, ServerPlayMethod::DirectPlay);
    assert_eq!(playback.url, format!("{}/api/v2/stream/s1/original", server.base));
    assert_eq!(
        playback.headers.get("Authorization").map(String::as_str),
        Some("Bearer access-1")
    );
    assert_eq!(
        playback.subtitles[0].url,
        format!("{}/api/v2/subs/t1.vtt", server.base)
    );
    assert_eq!(
        playback
            .audio_tracks
            .iter()
            .map(|track| (track.index, track.selected))
            .collect::<Vec<_>>(),
        vec![(0, true)]
    );
    let start = server.requests_for("/api/v2/playback/start").single().json();
    assert_eq!(start["installation_id"], "inst-1");
    assert_eq!(start["file_id"], "f1");
    assert_eq!(start["profile_id"], "p1");
    assert_eq!(start["quality_preference"], "auto");
}

#[tokio::test]
async fn stops_the_play_with_its_sequence_and_position() {
    let server = TestHttp::start(playback_route);
    let clock = Arc::new(AtomicI64::new(1_000_000));
    let silo = provider(&server, clock);
    let cred = credential(1_000_000);
    let session = session(&server.base, &cred, Vec::new());
    let playback = ServerProvider::prepare_playback(&silo, &session, playback_request())
        .await
        .unwrap();
    ServerProvider::report(
        &silo,
        &session,
        &playback,
        ServerPlaybackEvent {
            event_type: ServerPlaybackEventType::Progress,
            position_ms: 10_000,
            is_paused: false,
        },
    )
    .await
    .unwrap();
    ServerProvider::report(
        &silo,
        &session,
        &playback,
        ServerPlaybackEvent {
            event_type: ServerPlaybackEventType::Stop,
            position_ms: 20_000,
            is_paused: true,
        },
    )
    .await
    .unwrap();
    let progress = server
        .requests_for("/api/v2/playback/s1/progress")
        .single()
        .json();
    let stop = server.requests_for("/api/v2/playback/s1").single();
    let stop_body = stop.json();
    assert_eq!(progress["sequence"], 1);
    assert_eq!(stop.method, "DELETE");
    assert_eq!(stop_body["sequence"], 2);
    assert_eq!(stop_body["position"].as_f64(), Some(20.0));
}

#[tokio::test]
async fn a_refused_play_fails() {
    let server = TestHttp::start(|request| {
        if request.path == "/api/v2/playback/start" {
            ok(
                r#"{"outcome":"terminal","terminal":{"reason":"stream_limit_reached","message":"Too many streams"}}"#,
            )
        } else {
            playback_route(request)
        }
    });
    let clock = Arc::new(AtomicI64::new(1_000_000));
    let silo = provider(&server, clock);
    let cred = credential(1_000_000);
    let session = session(&server.base, &cred, Vec::new());
    let error = ServerProvider::prepare_playback(&silo, &session, playback_request())
        .await
        .unwrap_err();
    assert_eq!(error.failure(), ServerFailure::Unsupported);
}

#[tokio::test]
async fn renews_the_token_once_half_its_life_has_passed() {
    let server = TestHttp::start(|_| panic!("no request expected"));
    let clock = Arc::new(AtomicI64::new(1_000_000));
    let silo = provider(&server, clock.clone());
    let cred = credential(1_000_000);
    let session = session(&server.base, &cred, Vec::new());
    assert!(!ServerProvider::renewal_due(&silo, &session));
    clock.fetch_add(4 * 3_600_000, Ordering::SeqCst);
    assert!(ServerProvider::renewal_due(&silo, &session));
}

#[tokio::test]
async fn renewal_keeps_the_profile_and_stores_the_new_pair() {
    let server = TestHttp::start(|_| {
        ok(r#"{"access_token":"access-2","refresh_token":"refresh-2","expires_in":28800}"#)
    });
    let clock = Arc::new(AtomicI64::new(1_000_000));
    let silo = provider(&server, clock);
    let cred = credential(1_000_000);
    let session = session(&server.base, &cred, Vec::new());
    let renewed_token = ServerProvider::renew_token(&silo, &session, None)
        .await
        .unwrap()
        .unwrap();
    let renewed = silo.credential_or_null(&renewed_token).unwrap();
    assert_eq!(renewed.access, "access-2");
    assert_eq!(renewed.refresh, "refresh-2");
    assert_eq!(renewed.profile_id, "p1");
    assert_eq!(renewed.profile_token.as_deref(), Some("pin-token"));
    assert_eq!(renewed.access_expires_at_ms, 1_000_000 + 28_800_000);
    assert!(server.requests().single().body.contains("refresh-1"));
}

#[tokio::test]
async fn a_stop_that_meets_an_expired_token_is_sent_again() {
    let stops = Arc::new(AtomicUsize::new(0));
    let stop_counter = stops.clone();
    let server = TestHttp::start(move |request| {
        if request.method == "DELETE" && stop_counter.fetch_add(1, Ordering::SeqCst) == 0 {
            problem(401, "authentication_required")
        } else {
            playback_route(request)
        }
    });
    let clock = Arc::new(AtomicI64::new(1_000_000));
    let silo = provider(&server, clock);
    let cred = credential(1_000_000);
    let session = session(&server.base, &cred, Vec::new());
    let playback = ServerProvider::prepare_playback(&silo, &session, playback_request())
        .await
        .unwrap();
    let stop = ServerPlaybackEvent {
        event_type: ServerPlaybackEventType::Stop,
        position_ms: 20_000,
        is_paused: true,
    };
    let error = ServerProvider::report(&silo, &session, &playback, stop)
        .await
        .unwrap_err();
    ServerProvider::report(&silo, &session, &playback, stop)
        .await
        .unwrap();
    assert_eq!(error.failure(), ServerFailure::AuthRequired);
    assert_eq!(
        server
            .requests_for("/api/v2/playback/s1")
            .iter()
            .filter(|request| request.method == "DELETE")
            .count(),
        2
    );
}

#[tokio::test]
async fn any_auth_answer_is_worth_one_renewal() {
    let server = TestHttp::start(|request| {
        if request.path.ends_with("/auth/refresh") {
            ok(r#"{"access_token":"access-2","refresh_token":"refresh-2","expires_in":3600}"#)
        } else {
            problem(401, "authentication_required")
        }
    });
    let clock = Arc::new(AtomicI64::new(1_000_000));
    let silo = provider(&server, clock);
    let cred = credential(1_000_000);
    let session = session(&server.base, &cred, Vec::new());
    let auth_failure = ServerProvider::libraries(&silo, &session).await.unwrap_err();
    let renewed = ServerProvider::renew_token(&silo, &session, Some(&auth_failure))
        .await
        .unwrap();
    assert_eq!(auth_failure.failure(), ServerFailure::AuthRequired);
    assert!(renewed.is_some());
    assert_eq!(
        server
            .requests()
            .iter()
            .filter(|request| request.path.ends_with("/auth/refresh"))
            .count(),
        1
    );
}

#[tokio::test]
async fn an_ended_sign_in_cannot_be_renewed() {
    let server = TestHttp::start(|_| problem(401, "session_expired"));
    let clock = Arc::new(AtomicI64::new(1_000_000));
    let silo = provider(&server, clock);
    let cred = credential(1_000_000);
    let session = session(&server.base, &cred, Vec::new());
    let error = ServerProvider::renew_token(&silo, &session, None)
        .await
        .unwrap_err();
    assert_eq!(error.failure(), ServerFailure::AuthRequired);
}

#[tokio::test]
async fn a_profile_that_needs_its_pin_again_asks_for_a_new_sign_in() {
    let server = TestHttp::start(|_| problem(403, "profile_verification_required"));
    let clock = Arc::new(AtomicI64::new(1_000_000));
    let silo = provider(&server, clock);
    let cred = credential(1_000_000);
    let session = session(&server.base, &cred, Vec::new());
    let error = ServerProvider::libraries(&silo, &session).await.unwrap_err();
    assert_eq!(error.failure(), ServerFailure::AuthRequired);
}

#[tokio::test]
async fn the_account_copy_leaves_out_the_access_token() {
    let server = TestHttp::start(|_| panic!("no request expected"));
    let clock = Arc::new(AtomicI64::new(1_000_000));
    let silo = provider(&server, clock);
    let cred = credential(1_000_000);
    let token = serde_json::to_string(&cred).unwrap();
    let copy = silo.credential_or_null(&silo.token_for_account(&token)).unwrap();
    assert_eq!(copy.access, "");
    assert_eq!(copy.refresh, "refresh-1");
    assert_eq!(copy.profile_id, "p1");
    assert_eq!(copy.profile_token.as_deref(), Some("pin-token"));
}

#[tokio::test]
async fn a_copy_without_an_access_token_renews_straight_away() {
    let server = TestHttp::start(|_| panic!("no request expected"));
    let clock = Arc::new(AtomicI64::new(1_000_000));
    let silo = provider(&server, clock);
    let cred = credential(1_000_000);
    let token = serde_json::to_string(&cred).unwrap();
    let copy = silo.token_for_account(&token);
    let copy_session = ServerSession {
        token: copy,
        ..session(&server.base, &cred, Vec::new())
    };
    assert!(ServerProvider::renewal_due(&silo, &copy_session));
}

#[tokio::test]
async fn the_device_keeps_its_own_token_for_the_same_sign_in() {
    let server = TestHttp::start(|_| panic!("no request expected"));
    let clock = Arc::new(AtomicI64::new(1_000_000));
    let silo = provider(&server, clock);
    let mut base = credential(1_000_000);
    base.sign_in_id = "a".into();
    let local = serde_json::to_string(&base).unwrap();
    let mut same_cred = base.clone();
    same_cred.access = String::new();
    let same = serde_json::to_string(&same_cred).unwrap();
    base.sign_in_id = "b".into();
    let newer = serde_json::to_string(&base).unwrap();
    assert!(ServerProvider::keeps_local_token(&silo, &local, &same));
    assert!(!ServerProvider::keeps_local_token(&silo, &local, &newer));
}

#[tokio::test]
async fn renewals_reach_the_account_about_once_a_week() {
    let server = TestHttp::start(|_| {
        ok(r#"{"access_token":"access-2","refresh_token":"refresh-2","expires_in":28800}"#)
    });
    let clock = Arc::new(AtomicI64::new(1_000_000));
    let silo = provider(&server, clock.clone());
    let mut cred = credential(1_000_000);
    cred.synced_at_ms = 1_000_000;
    let session = session(&server.base, &cred, Vec::new());
    let soon = ServerProvider::renew_token(&silo, &session, None)
        .await
        .unwrap()
        .unwrap();
    assert!(!ServerProvider::renewal_changes_account(
        &silo,
        &session.token,
        &soon
    ));
    clock.fetch_add(8 * 24 * 3_600_000, Ordering::SeqCst);
    let later = ServerProvider::renew_token(&silo, &session, None)
        .await
        .unwrap()
        .unwrap();
    assert!(ServerProvider::renewal_changes_account(
        &silo,
        &session.token,
        &later
    ));
}

#[test]
fn reads_ids_from_content_ids() {
    assert_eq!(
        content_id_external_ids("movie-tmdb-603"),
        TrackingExternalIds {
            tmdb: Some(603),
            ..Default::default()
        }
    );
    assert_eq!(
        content_id_external_ids("series-tvdb-121361"),
        TrackingExternalIds {
            tvdb: Some("121361".into()),
            ..Default::default()
        }
    );
    assert_eq!(
        content_id_external_ids("movie-imdb-tt0133093"),
        TrackingExternalIds {
            imdb: Some("tt0133093".into()),
            ..Default::default()
        }
    );
    assert_eq!(
        content_id_external_ids("movie-local-42"),
        TrackingExternalIds::default()
    );
    assert!(episode_content_id("movie-tmdb-603", 1, 1).is_none());
}

#[tokio::test]
async fn asks_silo_as_a_phone() {
    let server = TestHttp::start(playback_route);
    let clock = Arc::new(AtomicI64::new(1_000_000));
    let silo = provider(&server, clock);
    let cred = credential(1_000_000);
    let session = session(&server.base, &cred, Vec::new());
    ServerProvider::prepare_playback(&silo, &session, playback_request())
        .await
        .unwrap();
    let start = server.requests_for("/api/v2/playback/start").single().json();
    let context = &start["client_playback_context"];
    assert_eq!(context["form_factor"], "mobile");
    assert_eq!(context["device"]["platform"], "android");
}

#[tokio::test]
async fn exo_player_only_claims_what_it_plays() {
    let server = TestHttp::start(playback_route);
    let clock = Arc::new(AtomicI64::new(1_000_000));
    let silo = provider(&server, clock);
    let cred = credential(1_000_000);
    let session = session(&server.base, &cred, Vec::new());
    let mut request = playback_request();
    request.capabilities = ServerPlayerCapabilities {
        direct_play_all: false,
        allow_direct_play: true,
    };
    ServerProvider::prepare_playback(&silo, &session, request)
        .await
        .unwrap();
    let start = server.requests_for("/api/v2/playback/start").single().json();
    let audio = start["client_capabilities"]["codecs_audio"].to_string();
    assert!(audio.contains("eac3"));
    assert!(!audio.contains("truehd"));
    assert!(!audio.contains("dts"));
}

#[tokio::test]
async fn a_link_names_its_title() {
    let stale = "https://silo.example.com/api/v2/artwork/a.jpg?exp=1000&sig=old";
    let link = artwork_link::mark(stale, "c1", "movie-tmdb-6.03", SiloArtworkKind::Poster);
    assert_eq!(
        artwork_link::parse(&link),
        Some(SiloArtworkMark {
            connection_id: "c1".into(),
            content_id: "movie-tmdb-6.03".into(),
            kind: SiloArtworkKind::Poster,
        })
    );
    assert_eq!(artwork_link::expires_at(&link), Some(1000));
    assert!(artwork_link::parse(stale).is_none());
}

fn refresher(stale_fresh: (&'static str, &'static str), fetches: Arc<AtomicUsize>) -> SiloArtworkRefresher {
    let (fresh, _) = stale_fresh;
    SiloArtworkRefresher::new(
        move |_mark| {
            let fetches = fetches.clone();
            Box::pin(async move {
                fetches.fetch_add(1, Ordering::SeqCst);
                let mut map = HashMap::new();
                map.insert(SiloArtworkKind::Poster, fresh.to_string());
                Ok(Some(map))
            })
        },
        || 1_500_000,
    )
}

#[tokio::test]
async fn an_expired_link_gets_a_fresh_one() {
    let stale = "https://silo.example.com/api/v2/artwork/a.jpg?exp=1000&sig=old";
    let fresh = "https://silo.example.com/api/v2/artwork/a.jpg?exp=2000000000&sig=new";
    let fetches = Arc::new(AtomicUsize::new(0));
    let refresh = refresher((fresh, stale), fetches);
    let link = artwork_link::mark(stale, "c1", "movie-tmdb-603", SiloArtworkKind::Poster);
    let mark = artwork_link::parse(&link).unwrap();
    assert_eq!(refresh.fresh(mark, &link).await.as_deref(), Some(fresh));
}

#[tokio::test]
async fn the_same_link_is_not_offered_again() {
    let stale = "https://silo.example.com/api/v2/artwork/a.jpg?exp=1000&sig=old";
    let fresh = "https://silo.example.com/api/v2/artwork/a.jpg?exp=2000000000&sig=new";
    let fetches = Arc::new(AtomicUsize::new(0));
    let refresh = refresher((fresh, stale), fetches);
    let current = artwork_link::mark(fresh, "c1", "movie-tmdb-603", SiloArtworkKind::Poster);
    let mark = artwork_link::parse(&current).unwrap();
    assert!(refresh.fresh(mark, &current).await.is_none());
}

#[tokio::test]
async fn fresh_links_are_kept_per_title() {
    let stale = "https://silo.example.com/api/v2/artwork/a.jpg?exp=1000&sig=old";
    let fresh = "https://silo.example.com/api/v2/artwork/a.jpg?exp=2000000000&sig=new";
    let fetches = Arc::new(AtomicUsize::new(0));
    let refresh = refresher((fresh, stale), fetches.clone());
    let mark = SiloArtworkMark {
        connection_id: "c1".into(),
        content_id: "movie-tmdb-603".into(),
        kind: SiloArtworkKind::Poster,
    };
    refresh.fresh(mark.clone(), stale).await;
    refresh
        .fresh(
            SiloArtworkMark {
                kind: SiloArtworkKind::Background,
                ..mark
            },
            stale,
        )
        .await;
    assert_eq!(fetches.load(Ordering::SeqCst), 1);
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

#[tokio::test]
async fn downloads_the_chosen_file_directly_with_profile_headers() {
    let server = TestHttp::start(|_| ok("{}"));
    let clock = Arc::new(AtomicI64::new(1_000));
    let provider = provider(&server, clock.clone());
    let session = session(&server.base, &credential(1_000), Vec::new());
    let target = ServerPlaybackTarget {
        item: super::super::models::ServerItemRef {
            connection_id: "c1".into(),
            item_id: "content-1".into(),
        },
        media_source_id: Some("file-1".into()),
    };
    let download = provider.download(&session, target).await.unwrap();
    assert_eq!(
        download.url,
        format!("{}/api/v2/direct-download?file_id=file-1", server.base)
    );
    assert_eq!(
        download.headers.get("Authorization").map(String::as_str),
        Some("Bearer access-1")
    );
    assert_eq!(
        download.headers.get("X-Profile-Id").map(String::as_str),
        Some("p1")
    );
    assert_eq!(
        download.headers.get("X-Profile-Token").map(String::as_str),
        Some("pin-token")
    );
    assert!(server.requests().is_empty());
}
