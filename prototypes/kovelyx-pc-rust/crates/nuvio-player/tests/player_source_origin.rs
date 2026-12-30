//! SEC-05 regression tests from the security fix review (2026-12-18): the allow-list only sees the
//! top-level URL.
//! An addon can still return an http(s) playlist whose entries are file-system paths (a UNC
//! path is one). This checks, through real libmpv and a 127.0.0.1 server only, that libmpv's own
//! origin rule (`load-unsafe-playlists=no`, the default the port keeps) refuses a file-system
//! entry from a network playlist while a network entry still plays. The entry is a local file
//! in a temp dir, never a network share, so no SMB/WebDAV connection can happen.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use nuvio_core::PlayerInitConfig;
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

/// Serves `/list.m3u` (the given entry) and `/a.wav`.
fn serve(entry: impl Fn(&str) -> String + Send + 'static) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let own_base = base.clone();
    let wav = silent_wav();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut buffer = vec![0u8; 8192];
            let read = stream.read(&mut buffer).unwrap_or(0);
            let request = String::from_utf8_lossy(&buffer[..read]).to_string();
            let path = request.split_whitespace().nth(1).unwrap_or("/").to_owned();
            let (content_type, body) = if path.starts_with("/list.m3u") {
                (
                    "audio/x-mpegurl",
                    format!("#EXTM3U\n{}\n", entry(&own_base)).into_bytes(),
                )
            } else {
                ("audio/wav", wav.clone())
            };
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(&body);
        }
    });
    base
}

/// Plays `url` until a file loads or `max_ends` files ended (a playlist ends once before its
/// entry); returns whether a file loaded and every log line.
fn play(api: &'static mpv_ffi::MpvApi, url: &str, max_ends: usize) -> (bool, Vec<String>) {
    let cfg = PlayerInitConfig {
        source_url: url.into(),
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
    let mut log = Vec::new();
    let mut ends = 0;
    while Instant::now() < deadline {
        match session.wait_event(0.1) {
            Some(MpvEvent::FileLoaded) => {
                loaded = true;
                break;
            }
            Some(MpvEvent::LogMessage { prefix, text, .. }) => {
                log.push(format!("[{prefix}] {}", text.trim_end()))
            }
            Some(MpvEvent::EndFile { .. }) => {
                ends += 1;
                if ends >= max_ends {
                    break;
                }
            }
            Some(event) => {
                let _ = session.handle_event(&event);
            }
            None => {}
        }
    }
    session.terminate(Duration::from_secs(5));
    (loaded, log)
}

#[test]
fn a_network_playlist_cannot_open_a_file_system_entry() {
    let Some(api) = load_api() else {
        eprintln!("SKIPPED: libmpv not found");
        return;
    };
    let local = std::env::temp_dir().join(format!("nuvio-origin-test-{}.wav", std::process::id()));
    std::fs::write(&local, silent_wav()).unwrap();
    let local_entry = local.display().to_string();

    // Control: a network entry in the same playlist plays.
    let base = serve(|base| format!("{base}/a.wav"));
    let (loaded, log) = play(api, &format!("{base}/list.m3u"), 2);
    assert!(loaded, "a network playlist entry should play: {log:#?}");

    // Control: the same local file opened directly (as the app would) plays.
    let (loaded, log) = play(api, &local_entry, 1);
    assert!(
        loaded,
        "the local file should play when opened directly: {log:#?}"
    );

    // The same file as an entry of a network playlist is refused by libmpv's origin rule
    // (mpv reports no allowed protocol handler for it).
    let entry = local_entry.clone();
    let base = serve(move |_| entry.clone());
    let (loaded, log) = play(api, &format!("{base}/list.m3u"), 2);
    let _ = std::fs::remove_file(&local);
    let refused = log.iter().any(|line| {
        let line = line.to_ascii_lowercase();
        line.contains("unsafe") || line.contains("no protocol handler")
    });
    assert!(!loaded, "a network playlist opened a local file: {log:#?}");
    assert!(refused, "no refusal logged: {log:#?}");
}

/// Serves a 302 from `/redirect` to `location`.
fn serve_redirect(location: String) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut buffer = vec![0u8; 8192];
            let _ = stream.read(&mut buffer);
            let head = format!(
                "HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            let _ = stream.write_all(head.as_bytes());
        }
    });
    base
}

/// An http(s) stream that redirects to a `file://` URL never opens the local file (FFmpeg's
/// http protocol follows redirects over tcp/tls only). Local temp file, loopback server only.
#[test]
fn an_http_redirect_cannot_open_a_local_file() {
    let Some(api) = load_api() else {
        eprintln!("SKIPPED: libmpv not found");
        return;
    };
    let local = std::env::temp_dir().join(format!("nuvio-origin-test-redirect-{}.wav", std::process::id()));
    std::fs::write(&local, silent_wav()).unwrap();
    let file_url = format!("file:///{}", local.display().to_string().replace('\\', "/"));
    let base = serve_redirect(file_url);
    let (loaded, log) = play(api, &format!("{base}/redirect"), 1);
    let _ = std::fs::remove_file(&local);
    assert!(!loaded, "an http redirect opened a local file: {log:#?}");
}
