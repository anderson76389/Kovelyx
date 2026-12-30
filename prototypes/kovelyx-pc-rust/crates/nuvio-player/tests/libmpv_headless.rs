//! Exercises the real libmpv through `mpv_ffi` + `MpvSession` with `vo=null`/`ao=null`.
//!
//! The library is looked up via `NUVIO_LIBMPV_PATH`, the dev staging folder
//! (`target/test-natives/`) or a sibling NuvioDesktop checkout (loaded read-only).
//! On Linux the system loader can also resolve libmpv.so.2. If not installed, skip with a message.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use nuvio_core::{PlayerEvent, PlayerInitConfig, PlayerPlaybackSnapshot, ResizeMode};
use nuvio_player::mpv_ffi::{self, LIBMPV_PATH_ENV, MpvEvent};
use nuvio_player::mpv_session::{MpvOptionsProfile, MpvSession};

fn search_dirs() -> Vec<PathBuf> {
    let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut dirs = vec![workspace.join("target/test-natives")];
    let desktop = std::env::var_os("NUVIO_DESKTOP_REPO")
        .map(PathBuf::from)
        .unwrap_or_else(|| workspace.join("../NuvioDesktop"));
    let platform = if cfg!(windows) {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        "linux"
    };
    dirs.push(
        desktop
            .join("composeApp/src/desktopMain/native")
            .join(platform)
            .join("runtime"),
    );
    dirs
}

fn load_api() -> Option<&'static mpv_ffi::MpvApi> {
    let override_path = std::env::var_os(LIBMPV_PATH_ENV).map(PathBuf::from);
    let candidates = mpv_ffi::library_candidates(override_path.as_deref(), &search_dirs());
    #[cfg(target_os = "linux")]
    if mpv_ffi::find_library(&candidates).is_none() {
        return match mpv_ffi::load_global(&candidates) {
            Ok(api) => Some(api),
            Err(nuvio_core::PlayerError::LibraryLoad(_)) if override_path.is_none() => None,
            Err(error) => panic!("libmpv could not be loaded: {error}"),
        };
    }
    let existing = mpv_ffi::find_library(&candidates)?;
    match mpv_ffi::load_global(&[existing]) {
        Ok(api) => Some(api),
        Err(error) => panic!("libmpv was found but failed to load: {error}"),
    }
}

/// `seconds` of silence as an 8 kHz mono 16-bit PCM WAV.
fn silence(seconds: u32) -> Vec<u8> {
    let sample_rate: u32 = 8_000;
    let samples = sample_rate * seconds;
    let data_len = samples * 2;
    let mut wav = Vec::with_capacity(44 + data_len as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_len).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&1u16.to_le_bytes()); // mono
    wav.extend_from_slice(&sample_rate.to_le_bytes());
    wav.extend_from_slice(&(sample_rate * 2).to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_len.to_le_bytes());
    wav.resize(44 + data_len as usize, 0);
    wav
}

/// Writes a 3-second silent WAV plus a one-cue SRT file.
fn write_fixtures() -> (PathBuf, PathBuf) {
    let dir = std::env::temp_dir().join(format!("nuvio-rs-libmpv-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let wav_path = dir.join("silence.wav");
    std::fs::write(&wav_path, silence(3)).unwrap();
    let srt_path = dir.join("cue.srt");
    std::fs::write(
        &srt_path,
        "1
00:00:00,500 --> 00:00:02,000
Hello from NuvioDesktop-rs
",
    )
    .unwrap();
    (wav_path, srt_path)
}

fn wait_for(session: &MpvSession, timeout: Duration, mut predicate: impl FnMut(&MpvEvent) -> bool) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        match session.wait_event(0.1) {
            Some(event) => {
                let _ = session.handle_event(&event);
                if predicate(&event) {
                    return true;
                }
            }
            None => return false,
        }
    }
    false
}

fn headless_profile() -> MpvOptionsProfile {
    MpvOptionsProfile {
        extra_options: vec![
            ("vo".into(), "null".into()),
            ("ao".into(), "null".into()),
            ("hwdec".into(), "no".into()),
        ],
        ..MpvOptionsProfile::default()
    }
}

/// 10 minutes of grey 64x64 video at 2 frames a second, as YUV4MPEG2.
fn grey_video() -> Vec<u8> {
    let mut video = b"YUV4MPEG2 W64 H64 F2:1 Ip A1:1 C420jpeg\n".to_vec();
    for _ in 0..LINK_SECONDS * 2 {
        video.extend_from_slice(b"FRAME\n");
        video.resize(video.len() + 64 * 64 * 3 / 2, 128);
    }
    video
}

/// A link to 10 minutes of video that hands out a minute of each range at once and the rest slowly.
/// Once `dead`, or past `alive_bytes`, it refuses new ranges as an expired link does; once `silent`, it
/// takes them and sends nothing.
struct ExpiringLink {
    url: String,
    dead: Arc<AtomicBool>,
    silent: Arc<AtomicBool>,
    rejected: Arc<AtomicBool>,
}

const LINK_SECONDS: u32 = 600;
const LINK_MS: i64 = LINK_SECONDS as i64 * 1_000;

impl ExpiringLink {
    fn open(alive_bytes: usize) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/video.y4m", listener.local_addr().unwrap());
        let dead = Arc::new(AtomicBool::new(false));
        let silent = Arc::new(AtomicBool::new(false));
        let rejected = Arc::new(AtomicBool::new(false));
        let denied = Arc::clone(&rejected);
        let (is_dead, is_silent) = (Arc::clone(&dead), Arc::clone(&silent));
        let body = Arc::new(grey_video());
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let body = Arc::clone(&body);
                let (is_dead, is_silent) = (Arc::clone(&is_dead), Arc::clone(&is_silent));
                let denied = Arc::clone(&denied);
                std::thread::spawn(move || serve(stream, &body, &is_dead, &is_silent, &denied, alive_bytes));
            }
        });
        Self {
            url,
            dead,
            silent,
            rejected,
        }
    }

    fn session(&self, api: &'static mpv_ffi::MpvApi, initial_position_ms: i64) -> MpvSession {
        let cfg = PlayerInitConfig {
            source_url: self.url.clone(),
            play_when_ready: true,
            initial_position_ms,
            ..PlayerInitConfig::default()
        };
        MpvSession::start(api, None, &cfg, &headless_profile()).expect("mpv session starts")
    }
}

fn serve(
    mut stream: TcpStream,
    body: &[u8],
    is_dead: &AtomicBool,
    is_silent: &AtomicBool,
    denied: &AtomicBool,
    alive_bytes: usize,
) {
    const MINUTE: usize = 60 * 2 * 6_150;
    let mut start = 0;
    for line in BufReader::new(stream.try_clone().unwrap()).lines() {
        let Ok(line) = line else { return };
        if line.is_empty() {
            break;
        }
        if let Some(range) = line.to_lowercase().strip_prefix("range: bytes=") {
            start = range.split('-').next().unwrap().parse().unwrap_or(0);
        }
    }
    if is_dead.load(Ordering::SeqCst) || start >= alive_bytes.min(body.len()) {
        if stream
            .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .is_ok()
        {
            denied.store(true, Ordering::SeqCst);
        }
        return;
    }
    let head = format!(
        "HTTP/1.1 206 Partial Content\r\nContent-Type: application/octet-stream\r\nAccept-Ranges: bytes\r\n\
         Content-Length: {}\r\nContent-Range: bytes {start}-{}/{}\r\nConnection: close\r\n\r\n",
        body.len() - start,
        body.len() - 1,
        body.len(),
    );
    if is_silent.load(Ordering::SeqCst) {
        let _ = stream.write_all(head.as_bytes());
        // Held open for longer than any test.
        std::thread::sleep(Duration::from_secs(60));
        return;
    }
    let end = (start + MINUTE).min(body.len());
    // Then at twice the speed it plays, until mpv goes elsewhere. An expired link still ends what it
    // had begun.
    if stream.write_all(head.as_bytes()).is_err() || stream.write_all(&body[start..end]).is_err() {
        return;
    }
    for chunk in body[end..].chunks(1_600) {
        std::thread::sleep(Duration::from_millis(50));
        if stream.write_all(chunk).is_err() {
            return;
        }
    }
}

/// Polls the snapshot, as the shell does, until `predicate` holds.
fn poll(
    session: &MpvSession,
    mut predicate: impl FnMut(&PlayerPlaybackSnapshot) -> bool,
) -> PlayerPlaybackSnapshot {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        while session
            .wait_event(0.0)
            .is_some_and(|event| event != MpvEvent::None)
        {}
        let snapshot = session.snapshot();
        if predicate(&snapshot) {
            return snapshot;
        }
        assert!(Instant::now() < deadline, "timed out at {snapshot:?}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

// Some mpv versions report EOF while Ubuntu 24.04's libmpv 0.37 can stay in buffering.
// Require a real HTTP rejection in both cases. Never credit an unplayed seek as progress.
fn after_rejection(session: &MpvSession, link: &ExpiringLink, target: i64) -> PlayerPlaybackSnapshot {
    let start = Instant::now();
    poll(session, |s| {
        link.rejected.load(Ordering::SeqCst)
            && (s.ended
                || (s.loading
                    && (s.position_ms - target).abs() < 1_000
                    && start.elapsed() >= Duration::from_secs(5)))
    })
}

/// REV-05: mpv may report the end of the file, at its duration, when a seek hits a link that expired.
/// However often the user skips ahead, the playback got no further than it had played.
#[test]
fn seeks_onto_an_expired_link_reach_nothing() {
    let Some(api) = load_api() else {
        eprintln!("SKIPPED: libmpv not found");
        return;
    };
    let link = ExpiringLink::open(usize::MAX);
    let session = link.session(api, 0);
    let playing = poll(&session, |snapshot| snapshot.position_ms > 500);
    assert!(playing.has_played && !playing.ended);

    // Once a range is rejected, mpv can cache EOF for the rest of the session.
    // Further seeks must preserve progress even if no new request is sent.
    assert!(!link.rejected.load(Ordering::SeqCst));
    link.dead.store(true, Ordering::SeqCst);
    for target in [300_000, 510_000, 570_000] {
        session.seek_to_ms(target);
        // mpv takes the seek; an end from before it says nothing.
        std::thread::sleep(Duration::from_millis(200));
        let state = after_rejection(&session, &link, target);
        assert_eq!(state.duration_ms, LINK_MS);
        if state.ended {
            assert!(
                session.position_ms() > LINK_MS - 1_000,
                "mpv reports EOF at {}",
                session.position_ms()
            );
        } else {
            assert!(state.unlanded_seek_from_ms.is_some(), "{target}: {state:?}");
        }
        assert!((500..5_000).contains(&state.reached_ms()), "{target}: {state:?}");
        assert!(state.has_played);
    }
    // The last seconds can end before a position is read there.
    session.seek_to_ms(LINK_MS - 2_000);
    std::thread::sleep(Duration::from_millis(200));
    let state = after_rejection(&session, &link, LINK_MS - 2_000);
    if state.ended {
        assert!(state.position_ms > LINK_MS - 5_000, "{state:?}");
    } else {
        assert!((500..5_000).contains(&state.reached_ms()), "{state:?}");
    }
    assert!(session.terminate(Duration::from_secs(3)));
}

/// REV-05: a link that stops sending bytes leaves mpv at the target of the seek, with no end. Only a
/// seek that shows a frame moves what was played, playing or paused.
#[test]
fn a_seek_counts_once_it_shows_a_frame() {
    let Some(api) = load_api() else {
        eprintln!("SKIPPED: libmpv not found");
        return;
    };
    const NEAR_THE_END: i64 = LINK_MS * 947 / 1_000;
    let link = ExpiringLink::open(usize::MAX);
    let session = link.session(api, 0);
    poll(&session, |snapshot| snapshot.position_ms > 500);

    link.silent.store(true, Ordering::SeqCst);
    session.seek_to_ms(NEAR_THE_END);
    let sought = Instant::now();
    while sought.elapsed() < Duration::from_secs(3) {
        let waiting = poll(&session, |_| true);
        assert!(!waiting.ended && waiting.reached_ms() < 5_000, "{waiting:?}");
    }
    let waiting = poll(&session, |_| true);
    assert!((waiting.position_ms - NEAR_THE_END).abs() < 1_000, "{waiting:?}");
    session.set_paused(true);
    let paused = poll(&session, |snapshot| snapshot.paused);
    assert!(paused.reached_ms() < 5_000, "{paused:?}");
    assert!(session.terminate(Duration::from_secs(3)));

    let session = ExpiringLink::open(usize::MAX).session(api, 0);
    poll(&session, |snapshot| snapshot.position_ms > 500);
    session.seek_to_ms(NEAR_THE_END);
    assert!(session.snapshot().reached_ms() < 5_000, "not there yet");
    let landed = poll(&session, |snapshot| snapshot.unlanded_seek_from_ms.is_none());
    assert!(landed.reached_ms() >= NEAR_THE_END, "{landed:?}");
    session.set_paused(true);
    poll(&session, |snapshot| snapshot.paused);
    session.seek_to_ms(300_000);
    let landed = poll(&session, |snapshot| snapshot.unlanded_seek_from_ms.is_none());
    assert!((299_000..=301_000).contains(&landed.reached_ms()), "{landed:?}");
    assert!(session.terminate(Duration::from_secs(3)));
}

/// REV-05: a link that gives the header but not the place to resume at never plays.
#[test]
fn a_resume_on_an_expired_link_never_played() {
    let Some(api) = load_api() else {
        eprintln!("SKIPPED: libmpv not found");
        return;
    };
    let link = ExpiringLink::open(1_000_000);
    let session = link.session(api, 540_000);
    let state = after_rejection(&session, &link, 540_000);
    assert!(!state.has_played, "{state:?}");
    if state.ended {
        assert!(
            session.position_ms() > LINK_MS - 1_000,
            "mpv reports EOF at {}",
            session.position_ms()
        );
    }
    assert_eq!(state.position_ms, 540_000);
    assert!(session.terminate(Duration::from_secs(3)));
}

#[test]
fn headless_session_loads_plays_and_tears_down() {
    let Some(api) = load_api() else {
        eprintln!("SKIPPED: libmpv not found (set {LIBMPV_PATH_ENV} or run tools/dev-stage-natives.py)");
        return;
    };
    let (major, minor) = api.client_api_version();
    assert!(major >= 2, "libmpv client API 2.x expected, got {major}.{minor}");

    let (wav_path, srt_path) = write_fixtures();
    let cfg = PlayerInitConfig {
        source_url: wav_path.to_string_lossy().into_owned(),
        play_when_ready: false,
        initial_position_ms: 1_000,
        ..PlayerInitConfig::default()
    };
    let session = MpvSession::start(api, None, &cfg, &headless_profile()).expect("mpv session starts");
    assert!(
        wait_for(&session, Duration::from_secs(10), |event| matches!(
            event,
            MpvEvent::FileLoaded
        )),
        "file never loaded"
    );

    let snapshot = session.snapshot();
    assert!(snapshot.paused, "play_when_ready=false must start paused");
    assert!(
        (2_900..=3_100).contains(&snapshot.duration_ms),
        "duration {}",
        snapshot.duration_ms
    );
    assert_eq!(snapshot.audio_tracks.len(), 1);
    let audio = &snapshot.audio_tracks[0];
    assert_eq!(audio.label, "Track 1 (Mono, WAV)");
    assert_eq!(audio.mpv_id(), Some(1));
    assert!(audio.selected);
    assert!(snapshot.subtitle_tracks.is_empty());

    session.add_subtitle_url(&srt_path.to_string_lossy());
    assert!(wait_for(&session, Duration::from_secs(5), |_| !session
        .tracks("sub")
        .is_empty()));
    let subtitles = session.tracks("sub");
    assert_eq!(subtitles.len(), 1);
    assert!(subtitles[0].selected);
    assert!(subtitles[0].external);
    assert_eq!(subtitles[0].label, "cue.srt");
    session.clear_external_subtitles(None);
    assert!(wait_for(&session, Duration::from_secs(5), |_| session
        .tracks("sub")
        .is_empty()));

    session.set_volume(1.5);
    assert!((session.volume() - 1.5).abs() < 1e-6);
    session.adjust_volume(80.0);
    assert!((session.volume() - 2.0).abs() < 1e-6, "volume is capped at 200 %");
    session.set_speed(9.0);
    assert!((session.speed() - 4.0).abs() < 1e-6, "speed is clamped to 4x");
    session.set_resize_mode(ResizeMode::Stretch);
    assert_eq!(session.string_or("keepaspect", ""), "no");

    // Before the seek: what mpv prepares at 4x while paused is over between two polls.
    session.set_speed(1.0);
    // The initial `start=1.000` restart may still be queued, so wait on the position itself.
    session.seek_to_ms(2_000);
    assert!(
        wait_for(&session, Duration::from_secs(5), |_| (1_900..=2_100)
            .contains(&session.position_ms())),
        "position {}",
        session.position_ms()
    );

    session.set_paused(false);
    let ended = poll(&session, |snapshot| snapshot.ended);
    assert!(ended.has_played, "{ended:?}");
    assert!((2_000..=3_100).contains(&ended.position_ms), "{ended:?}");
    assert!(!ended.is_playing());

    // A missing file surfaces as an end-file error event.
    session.command(&["loadfile", "Z:/definitely/missing/nuvio-rs-test.mkv"]);
    let mut error_event = None;
    let _ = wait_for(&session, Duration::from_secs(10), |event| {
        error_event = session.handle_event(event);
        matches!(error_event, Some(PlayerEvent::Control { .. }))
    });
    assert_eq!(
        error_event.as_ref().and_then(PlayerEvent::control_name),
        Some("mpvEndFileError")
    );

    let started = Instant::now();
    assert!(session.terminate(Duration::from_secs(3)));
    assert!(started.elapsed() < Duration::from_secs(3));
    assert!(!session.is_alive());
    assert_eq!(session.wait_event(0.0), None);
    assert_eq!(session.snapshot(), nuvio_core::PlayerPlaybackSnapshot::default());
}
