//! PLH-06 regression (player host audit, 2026-12-18): the User-Agent of the desktop player.
//!
//! Upstream `NativePlayerController.attach` adds `DesktopPlaybackUserAgent.DEFAULT_USER_AGENT`
//! when the stream has no User-Agent and retries once with `NuvioPlayer/1.0` after HTTP 403/428
//! (`DesktopPlaybackUserAgent.kt:9-80`). The host builds the sent headers with
//! `nuvio_core::playback_user_agent`; these tests send them through real libmpv to a local
//! 127.0.0.1 HTTP server with a generated WAV. No external service.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use nuvio_core::PlayerInitConfig;
use nuvio_core::playback_user_agent as ua;
use nuvio_player::mpv_ffi::{self, LIBMPV_PATH_ENV, MpvEvent};
use nuvio_player::mpv_session::{MpvOptionsProfile, MpvSession};

fn load_api() -> Option<&'static mpv_ffi::MpvApi> {
    let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dirs = vec![workspace.join("target/test-natives")];
    let override_path = std::env::var_os(LIBMPV_PATH_ENV).map(PathBuf::from);
    let candidates = mpv_ffi::library_candidates(override_path.as_deref(), &dirs);
    let existing = mpv_ffi::find_library(&candidates)?;
    Some(mpv_ffi::load_global(&[existing]).expect("libmpv loads"))
}

fn silent_wav() -> Vec<u8> {
    let sample_rate: u32 = 8_000;
    let data_len = sample_rate * 2;
    let mut wav = Vec::new();
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_len).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&sample_rate.to_le_bytes());
    wav.extend_from_slice(&(sample_rate * 2).to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_len.to_le_bytes());
    wav.resize(44 + data_len as usize, 0);
    wav
}

/// Serves the WAV; with `reject_browser`, answers 403 to a `Mozilla/` UA (a host that rejects
/// browser UAs). Records every request's User-Agent.
fn serve(reject_browser: bool) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/a.wav", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let record = Arc::clone(&seen);
    let body = silent_wav();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut buffer = vec![0u8; 8192];
            let read = stream.read(&mut buffer).unwrap_or(0);
            let request = String::from_utf8_lossy(&buffer[..read]).to_string();
            let agent = request
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.trim()
                        .eq_ignore_ascii_case("user-agent")
                        .then(|| value.trim().to_string())
                })
                .unwrap_or_default();
            record.lock().unwrap().push(agent.clone());
            if reject_browser && agent.starts_with("Mozilla/") {
                let _ = stream
                    .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                continue;
            }
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: audio/wav\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(&body);
        }
    });
    (url, seen)
}

fn play(api: &'static mpv_ffi::MpvApi, url: &str, header_lines: Vec<String>) -> bool {
    let cfg = PlayerInitConfig {
        source_url: url.into(),
        header_lines,
        play_when_ready: false,
        ..PlayerInitConfig::default()
    };
    let profile = MpvOptionsProfile {
        extra_options: vec![("vo".into(), "null".into()), ("ao".into(), "null".into())],
        ..MpvOptionsProfile::default()
    };
    let session = MpvSession::start(api, None, &cfg, &profile).expect("mpv session starts");
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut loaded = false;
    while Instant::now() < deadline {
        match session.wait_event(0.1) {
            Some(MpvEvent::FileLoaded) => {
                loaded = true;
                break;
            }
            Some(MpvEvent::EndFile { .. }) => break,
            Some(event) => {
                let _ = session.handle_event(&event);
            }
            None => {}
        }
    }
    session.terminate(Duration::from_secs(5));
    loaded
}

fn lines(headers: &[(String, String)]) -> Vec<String> {
    PlayerInitConfig::header_lines_from_pairs(headers.iter().map(|(k, v)| (k.as_str(), v.as_str())))
}

/// A stream without headers plays with the upstream browser User-Agent.
#[test]
fn stream_without_user_agent_sends_the_upstream_default() {
    let Some(api) = load_api() else {
        eprintln!("SKIPPED: libmpv not found");
        return;
    };
    let (url, seen) = serve(false);
    assert!(
        play(api, &url, lines(&ua::with_default_user_agent(&[]))),
        "the stream loads"
    );
    let agents = seen.lock().unwrap().clone();
    assert_eq!(
        agents.first().map(String::as_str),
        Some(ua::DEFAULT_USER_AGENT),
        "{agents:?}"
    );
}

/// A host that answers 403 to the browser UA plays on the one retry with `NuvioPlayer/1.0`.
#[test]
fn http_403_on_the_browser_user_agent_is_retried_with_the_fallback() {
    let Some(api) = load_api() else {
        eprintln!("SKIPPED: libmpv not found");
        return;
    };
    let (url, seen) = serve(true);
    let requested = ua::with_default_user_agent(&[]);
    assert!(!play(api, &url, lines(&requested)), "the browser UA is rejected");
    let retry = ua::retry_headers(Some(403), &requested, &requested, false, false).expect("a retry");
    assert!(play(api, &url, lines(&retry)), "the retry loads");
    assert!(
        ua::retry_headers(Some(403), &retry, &requested, false, true).is_none(),
        "only one retry"
    );
    let agents = seen.lock().unwrap().clone();
    assert_eq!(
        agents.last().map(String::as_str),
        Some(ua::FALLBACK_USER_AGENT),
        "{agents:?}"
    );
}
