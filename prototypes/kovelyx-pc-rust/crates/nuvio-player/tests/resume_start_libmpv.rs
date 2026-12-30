//! Regression tests of the 2026-12-18 player progress fixes (PRG-03, PRG-09) with the real libmpv,
//! from the playback-core fix review.
//!
//! A local H.264 clip with one keyframe every 10 s is generated with `ffmpeg` in a temp folder.
//! The session is started with the port's own options (`session_options`), paused, `vo=null`,
//! `ao=null`. Skipped (with a message) when libmpv or ffmpeg is not available.
//!
//! - PRG-09: `start=<seconds>` lands on the exact saved position (upstream `f751b04a2` dropped
//!   `hr-seek=no`). The control re-adds `hr-seek=no` and lands on the keyframe before it, so the
//!   test is sensitive to the option.
//! - PRG-03: a resume by percentage loads the file at `start=NN%` (no seek after load).

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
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

/// 30 s, 10 fps, keyframes at 0, 10 and 20 s only (`-g 100`, no scene cuts, no B-frames). Made
/// once per run (the tests run in parallel) and kept in one temp folder across runs.
fn long_gop_clip() -> Option<PathBuf> {
    static CLIP: OnceLock<Option<PathBuf>> = OnceLock::new();
    CLIP.get_or_init(generate_long_gop_clip).clone()
}

fn generate_long_gop_clip() -> Option<PathBuf> {
    let dir = std::env::temp_dir().join("nuvio-rs-resume-start");
    std::fs::create_dir_all(&dir).ok()?;
    let path = dir.join("long-gop-v1.mp4");
    if path.exists() {
        return Some(path);
    }
    // Written under a per-process name, then renamed, so another test run never reads half a file.
    let partial = dir.join(format!("long-gop-v1.{}.mp4", std::process::id()));
    let status = Command::new("ffmpeg")
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=160x120:rate=10",
            "-t",
            "30",
            "-c:v",
            "libx264",
            "-g",
            "100",
            "-keyint_min",
            "100",
            "-sc_threshold",
            "0",
            "-bf",
            "0",
            "-pix_fmt",
            "yuv420p",
        ])
        .arg(&partial)
        .status()
        .ok()?;
    if !status.success() {
        let _ = std::fs::remove_file(&partial);
        return None;
    }
    if std::fs::rename(&partial, &path).is_err() {
        let _ = std::fs::remove_file(&partial);
    }
    path.exists().then_some(path)
}

/// Starts a paused session on `clip` and returns the position after the first playback restart.
fn start_position_after_load(
    api: &'static mpv_ffi::MpvApi,
    clip: &Path,
    initial_position_ms: i64,
    initial_progress_fraction: Option<f32>,
    extra: &[(&str, &str)],
) -> i64 {
    let cfg = PlayerInitConfig {
        source_url: clip.to_string_lossy().replace('\\', "/"),
        play_when_ready: false,
        initial_position_ms,
        initial_progress_fraction,
        ..PlayerInitConfig::default()
    };
    let mut extra_options = vec![
        ("vo".to_string(), "null".to_string()),
        ("ao".to_string(), "null".to_string()),
        ("hwdec".to_string(), "no".to_string()),
    ];
    extra_options.extend(extra.iter().map(|(k, v)| (k.to_string(), v.to_string())));
    let profile = MpvOptionsProfile {
        extra_options,
        ..MpvOptionsProfile::default()
    };
    let session = MpvSession::start(api, None, &cfg, &profile).expect("mpv session starts");
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut loaded = false;
    let mut restarted = false;
    while Instant::now() < deadline && !restarted {
        if let Some(event) = session.wait_event(0.1) {
            let _ = session.handle_event(&event);
            match event {
                MpvEvent::FileLoaded => loaded = true,
                MpvEvent::PlaybackRestart if loaded => restarted = true,
                _ => {}
            }
        }
    }
    assert!(restarted, "the clip never finished loading");
    let position = session.position_ms();
    assert!(session.terminate(Duration::from_secs(3)));
    position
}

fn setup() -> Option<(&'static mpv_ffi::MpvApi, PathBuf)> {
    let Some(api) = load_api() else {
        eprintln!("SKIPPED: libmpv not found (set {LIBMPV_PATH_ENV})");
        return None;
    };
    let Some(clip) = long_gop_clip() else {
        eprintln!("SKIPPED: ffmpeg could not generate the clip");
        return None;
    };
    Some((api, clip))
}

#[test]
fn prg09_saved_position_resume_is_exact() {
    let Some((api, clip)) = setup() else { return };
    let position = start_position_after_load(api, &clip, 15_000, None, &[]);
    eprintln!("port options: start=15 s landed at {position} ms");
    assert!(
        (14_900..=15_100).contains(&position),
        "resume at 15 s landed at {position} ms"
    );
}

/// Control: with the option PRG-09 removed, the same start lands on the 10 s keyframe.
#[test]
fn prg09_control_hr_seek_no_lands_on_the_keyframe() {
    let Some((api, clip)) = setup() else { return };
    let position = start_position_after_load(api, &clip, 15_000, None, &[("hr-seek", "no")]);
    eprintln!("hr-seek=no: start=15 s landed at {position} ms");
    assert!(
        (9_900..=10_100).contains(&position),
        "hr-seek=no landed at {position} ms, not on the 10 s keyframe"
    );
}

#[test]
fn prg03_fraction_resume_loads_at_the_percentage() {
    let Some((api, clip)) = setup() else { return };
    let position = start_position_after_load(api, &clip, 0, Some(0.5), &[]);
    eprintln!("start=50% landed at {position} ms");
    assert!(
        (14_900..=15_100).contains(&position),
        "a 50 % resume of a 30 s clip landed at {position} ms"
    );
}

/// A start position wins over the fraction (`resumeStartFraction`).
#[test]
fn prg03_position_wins_over_the_fraction() {
    let Some((api, clip)) = setup() else { return };
    let position = start_position_after_load(api, &clip, 6_000, Some(0.5), &[]);
    assert!(
        (5_900..=6_100).contains(&position),
        "position 6 s with a 50 % fraction landed at {position} ms"
    );
}
