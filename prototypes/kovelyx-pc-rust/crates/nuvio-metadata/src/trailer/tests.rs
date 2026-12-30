use super::*;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex as StdMutex};

fn manifest(url: &str) -> ManifestCandidate {
    ManifestCandidate {
        client: "ios".into(),
        priority: 2,
        manifest_url: url.into(),
        selected_variant_url:
            "https://manifest.googlevideo.com/api/manifest/hls_playlist/itag/137/index.m3u8".into(),
        height: 1080,
        bandwidth: 4_000_000,
    }
}

#[test]
fn single_url_mode_uses_the_master_playlist_not_the_best_variant() {
    let master = "https://manifest.googlevideo.com/api/manifest/hls_variant/index.m3u8";
    assert_eq!(
        select_single_url_manifest(Some(&manifest(master))).as_deref(),
        Some(master)
    );
}

#[test]
fn single_url_mode_has_no_manifest_when_there_is_none_or_it_is_blank() {
    assert_eq!(select_single_url_manifest(None), None);
    assert_eq!(select_single_url_manifest(Some(&manifest("  "))), None);
}

#[tokio::test]
async fn blank_input_resolves_to_nothing_without_a_network_call() {
    let extractor = InAppYouTubeExtractor::new().unwrap();
    assert_eq!(extractor.extract_single_url("").await, None);
    assert_eq!(extractor.extract_single_url("   ").await, None);
    let resolver = TrailerPlaybackResolver::new().unwrap();
    assert_eq!(resolver.resolve_single_url_from_youtube_url("").await, None);
    assert_eq!(resolver.resolve_from_youtube_url(" ").await, None);
}

#[test]
fn video_ids_come_from_bare_ids_and_every_youtube_url_shape() {
    for (input, expected) in [
        ("dQw4w9WgXcQ", Some("dQw4w9WgXcQ")),
        (
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ&t=1",
            Some("dQw4w9WgXcQ"),
        ),
        (
            "youtube.com/watch?feature=x&v=dQw4w9WgXcQ#t=3",
            Some("dQw4w9WgXcQ"),
        ),
        ("https://youtu.be/dQw4w9WgXcQ?si=abc", Some("dQw4w9WgXcQ")),
        ("https://www.youtube.com/embed/dQw4w9WgXcQ", Some("dQw4w9WgXcQ")),
        ("https://www.youtube.com/shorts/dQw4w9WgXcQ", Some("dQw4w9WgXcQ")),
        ("https://www.youtube.com/live/dQw4w9WgXcQ", Some("dQw4w9WgXcQ")),
        ("https://www.youtube.com/watch?v=short", None),
        ("https://example.com/video/dQw4w9WgXcQ", None),
        ("", None),
    ] {
        assert_eq!(extract_video_id(input).as_deref(), expected, "{input}");
    }
}

#[test]
fn hls_attributes_respect_quotes_and_the_best_variant_wins_by_height_bandwidth_width() {
    let attrs =
        parse_hls_attribute_list(r#"#EXT-X-STREAM-INF:BANDWIDTH=900,CODECS="avc1,mp4a",RESOLUTION=1280x720"#);
    assert_eq!(attrs["BANDWIDTH"], "900");
    assert_eq!(attrs["CODECS"], "avc1,mp4a");
    assert_eq!(attrs["RESOLUTION"], "1280x720");
    assert!(parse_hls_attribute_list("#EXTM3U").is_empty());
    let body = "#EXTM3U\n\
        #EXT-X-STREAM-INF:BANDWIDTH=500,RESOLUTION=640x360\nlow/index.m3u8\n\
        #EXT-X-STREAM-INF:BANDWIDTH=2000,RESOLUTION=1280x720\n/abs/720.m3u8\n\
        #EXT-X-STREAM-INF:BANDWIDTH=2000,RESOLUTION=1281x720\n#comment\n\
        #EXT-X-STREAM-INF:BANDWIDTH=1000,RESOLUTION=1280x720\nhttps://cdn.example/720b.m3u8\n";
    let best = best_hls_variant("https://host.example/api/master.m3u8", body).unwrap();
    assert_eq!(best.url, "https://host.example/abs/720.m3u8");
    assert_eq!((best.width, best.height, best.bandwidth), (1280, 720, 2000));
    assert_eq!(
        absolutize_url("https://host.example/api/master.m3u8", "low/index.m3u8"),
        "https://host.example/api/low/index.m3u8"
    );
    assert_eq!(parse_resolution("bad"), (0, 0));
    assert_eq!(parse_quality_label(Some("1080p60")), Some(1080));
    assert_eq!(parse_quality_label(Some(" ")), None);
}

fn candidate(
    client: &str,
    priority: i32,
    score: f64,
    has_n: bool,
    ext: &str,
    default: bool,
) -> StreamCandidate {
    StreamCandidate {
        client: client.into(),
        priority,
        url: format!("https://x/{client}/{score}/{ext}"),
        score,
        bitrate: 0,
        mime_type: String::new(),
        has_n,
        height: 0,
        fps: 0,
        ext: ext.into(),
        is_default_audio_track: default,
    }
}

#[test]
fn candidates_sort_by_default_track_score_n_container_and_priority() {
    let items = vec![
        candidate("ios", 2, 5.0, false, "mp4", true),
        candidate("android", 1, 5.0, false, "mp4", true),
        candidate("visionos", 0, 5.0, false, "webm", true),
        candidate("visionos", 0, 5.0, true, "mp4", true),
        candidate("visionos", 0, 9.0, false, "mp4", false),
        candidate("visionos", 0, 7.0, false, "mp4", true),
    ];
    let order: Vec<_> = sort_candidates(&items)
        .into_iter()
        .map(|item| (item.client, item.score as i32, item.has_n, item.ext))
        .collect();
    assert_eq!(
        order,
        [
            ("visionos".to_string(), 7, false, "mp4".to_string()),
            ("android".into(), 5, false, "mp4".into()),
            ("ios".into(), 5, false, "mp4".into()),
            ("visionos".into(), 5, false, "webm".into()),
            ("visionos".into(), 5, true, "mp4".into()),
            ("visionos".into(), 9, false, "mp4".into()),
        ]
    );
    let others = [
        candidate("ios", 2, 9.0, false, "mp4", true),
        candidate("android", 1, 1.0, false, "mp4", true),
    ];
    assert_eq!(pick_best_for_client(&others, "visionos").unwrap().client, "ios");
    let mixed = [
        others[0].clone(),
        candidate("visionos", 0, 1.0, false, "mp4", true),
    ];
    assert_eq!(
        pick_best_for_client(&mixed, "visionos").unwrap().client,
        "visionos"
    );
    assert!(video_score(1080, 30, 5.0) > video_score(720, 60, 9e8));
    assert!(has_n_param(
        "https://r.googlevideo.com/videoplayback?itag=1&n=abc"
    ));
    assert!(!has_n_param("https://r.googlevideo.com/videoplayback?n="));
}

#[test]
fn mirror_hosts_come_from_mn() {
    let url = "https://rr3---sn-abc1-def2.googlevideo.com/videoplayback?itag=137&mn=sn-xyz9-q1,sn-abc1-def2&clen=10";
    let candidates = mirror_candidates(url).unwrap();
    assert_eq!(
        candidates,
        [
            url.to_string(),
            "https://rr1---sn-xyz9-q1.googlevideo.com/videoplayback?itag=137&mn=sn-xyz9-q1,sn-abc1-def2&clen=10".into(),
            "https://rr2---sn-abc1-def2.googlevideo.com/videoplayback?itag=137&mn=sn-xyz9-q1,sn-abc1-def2&clen=10".into(),
        ]
    );
    assert_eq!(
        mirror_candidates("https://host.googlevideo.com/v").unwrap().len(),
        1
    );
    assert_eq!(encode_url_component("a+b c&d=e%"), "a%2Bb%20c%26d%3De%25");
}

/// A loopback server: the watch page, the player API (one response per client name) and an
/// HLS master playlist. Returns the base URL and the requests seen (method, path, client name).
/// The requests a test server saw: method, path and client name.
type SeenRequests = Arc<StdMutex<Vec<(String, String, String)>>>;

fn serve(player: &'static str) -> (String, SeenRequests) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let seen = Arc::new(StdMutex::new(Vec::new()));
    let log = seen.clone();
    let hls_base = base.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut request_line = String::new();
            if reader.read_line(&mut request_line).is_err() {
                continue;
            }
            let mut length = 0;
            let mut client = String::new();
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                let lower = line.to_ascii_lowercase();
                if let Some(value) = lower.strip_prefix("content-length:") {
                    length = value.trim().parse().unwrap_or(0);
                }
                if let Some(value) = lower.strip_prefix("x-youtube-client-name:") {
                    client = value.trim().to_owned();
                }
            }
            let mut body = vec![0; length];
            let _ = reader.read_exact(&mut body);
            let mut parts = request_line.split_whitespace();
            let method = parts.next().unwrap_or_default().to_owned();
            let path = parts.next().unwrap_or_default().to_owned();
            log.lock().unwrap().push((method, path.clone(), client.clone()));
            let (status, body) = if path.starts_with("/watch?v=") {
                (
                    200,
                    r#"<script>ytcfg.set({"INNERTUBE_API_KEY":"key 1","VISITOR_DATA":"visitor"})</script>"#
                        .to_owned(),
                )
            } else if path.starts_with("/youtubei/v1/player") {
                match client.as_str() {
                    "101" => (200, player.replace("{base}", &hls_base)),
                    "3" => (500, "nope".into()),
                    _ => (200, "not json".into()),
                }
            } else if path == "/master.m3u8" {
                (
                    200,
                    "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=10,RESOLUTION=640x360\nv360.m3u8\n".into(),
                )
            } else {
                (404, String::new())
            };
            let mut stream = stream;
            let _ = write!(
                stream,
                "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    (base, seen)
}

const PLAYER: &str = r#"{"streamingData":{
    "hlsManifestUrl": "{base}/master.m3u8",
    "formats": [
        {"url": "https://cdn.example/p360.mp4", "mimeType": "video/mp4; codecs=\"avc1\"", "qualityLabel": "360p", "bitrate": 500000}
    ],
    "adaptiveFormats": [
        {"url": "https://cdn.example/v1080.webm", "mimeType": "video/webm; codecs=\"vp9\"", "height": 1080, "fps": 30, "bitrate": "4000000"},
        {"url": "https://cdn.example/v720.mp4", "mimeType": "video/mp4", "height": 720, "fps": 60, "averageBitrate": 2000000},
        {"url": "https://cdn.example/a-dub.m4a", "mimeType": "audio/mp4", "bitrate": 999999, "audioTrack": {"audioIsDefault": false}},
        {"url": "https://cdn.example/a-main.m4a", "mimeType": "audio/mp4", "bitrate": 128000, "audioSampleRate": "44100", "audioTrack": {"audioIsDefault": true}},
        {"mimeType": "audio/webm"}
    ]
}}"#;

#[tokio::test]
async fn extraction_picks_separate_streams_and_single_url_picks_the_master_playlist() {
    let (base, seen) = serve(PLAYER);
    let extractor = InAppYouTubeExtractor::with_base(&base);
    let source = extractor
        .extract_playback_source("https://youtu.be/dQw4w9WgXcQ")
        .await
        .unwrap();
    // Windows plays every container as separate streams; elsewhere only MP4/M4A.
    let expected_video = if cfg!(windows) {
        "https://cdn.example/v1080.webm"
    } else {
        "https://cdn.example/v720.mp4"
    };
    assert_eq!(source.video_url, expected_video);
    assert_eq!(
        source.audio_url.as_deref(),
        Some("https://cdn.example/a-main.m4a")
    );
    let requests = seen.lock().unwrap().clone();
    assert_eq!(requests[0].1, "/watch?v=dQw4w9WgXcQ&hl=en");
    let player: Vec<_> = requests
        .iter()
        .filter(|(method, path, _)| method == "POST" && path == "/youtubei/v1/player?key=key%201")
        .map(|(_, _, client)| client.as_str())
        .collect();
    assert_eq!(player, ["101", "3", "5"]);

    // The master playlist (360p) beats the 360p progressive file only when taller: equal
    // heights keep the progressive one for the combined source, but single-URL mode always
    // takes the master playlist.
    assert_eq!(
        extractor.extract_single_url("dQw4w9WgXcQ").await.as_deref(),
        Some(format!("{base}/master.m3u8").as_str())
    );
}

#[tokio::test]
async fn extraction_without_streams_or_api_key_resolves_to_nothing() {
    let (base, _) = serve(r#"{"playabilityStatus":{"status":"ERROR"}}"#);
    let extractor = InAppYouTubeExtractor::with_base(&base);
    assert_eq!(extractor.extract_playback_source("dQw4w9WgXcQ").await, None);
    assert_eq!(extractor.extract_playback_source("not a video").await, None);
}

#[tokio::test]
async fn combined_fallback_uses_the_progressive_file_without_adaptive_streams() {
    let (base, _) = serve(
        r#"{"streamingData":{"formats":[
            {"url":"https://cdn.example/p720.mp4","mimeType":"video/mp4","height":720},
            {"url":"https://cdn.example/audio-only","mimeType":"audio/mp4"},
            {"url":"https://cdn.example/p480.mp4","mimeType":"","qualityLabel":"480p"}
        ]}}"#,
    );
    let extractor = InAppYouTubeExtractor::with_base(&base);
    let source = extractor.extract_playback_source("dQw4w9WgXcQ").await.unwrap();
    assert_eq!(
        source,
        TrailerPlaybackSource {
            video_url: "https://cdn.example/p720.mp4".into(),
            audio_url: None,
        }
    );
}
