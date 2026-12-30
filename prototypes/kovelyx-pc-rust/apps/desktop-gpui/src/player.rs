//! One libmpv session per open file. Only the newest image and snapshot cross
//! into GPUI. Neither a slow window nor a paused player can grow a frame queue.
mod frame_delivery;
#[cfg(any(windows, test))]
mod runtime_discovery;
mod user_agent;
pub use frame_delivery::Receiver as OutputReceiver;
use frame_delivery::{Delivery, Policy};

use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use crate::hud::caption_style::CaptionLook;
use crate::presentation::{Viewport, frame_extent, frame_extent_with_captions};
use crate::video_surface::VideoSurface;
use gpui::RenderImage;
use image::{Frame, RgbaImage};
use nuvio_core::{PlayerInitConfig, PlayerPlaybackSnapshot};
use nuvio_gpui_tracking::{SubtitlePanel, Subtitles};
use nuvio_player::mpv_errors::{MpvErrorLog, mpv_http_status_code};
use nuvio_player::mpv_ffi::{self, MPV_END_FILE_REASON_ERROR, MpvEvent};
use nuvio_player::mpv_session::{MpvOptionsProfile, MpvSession, SoftwareRenderer};
use nuvio_player::{chapters, next_episode::SkipInterval, skip_sources::chapter_skip_intervals};
use tokio::sync::{mpsc as signal, watch};

#[derive(Clone, Copy, Debug)]
pub enum Command {
    StepAudio(bool),
    ToggleSubtitleVisibility,
    SubtitleDelayBy(i32),
    ResetSubtitleDelay,
    CaptureSubtitleCue,
    /// The same lines again, from a subtitle that may have changed.
    ReloadSubtitleCues,
    ApplySubtitleCue(u64, usize),
    Toggle,
    SetPaused(bool),
    SeekBy(i64),
    SeekTo(i64),
    Volume(f64),
    Speed(f64),
    Audio(i32),
    Subtitle(i32),
    /// One of the add-ons' subtitles, by its place in their list.
    AddonSubtitle(usize),
    /// What an alignment ended with.
    SubtitleDelay(i32),
    AttachCaption,
}

/// Ordered to match the release player-ui speed panel.
pub const SPEEDS: [f64; 8] = [0.25, 0.5, 0.75, 1., 1.25, 1.5, 1.75, 2.];

/// Arrow keys wrap through the real selectable rows. Empty lists are inert.
pub fn step_index(current: Option<usize>, len: usize, forward: bool) -> Option<usize> {
    if len == 0 {
        return None;
    }
    Some(match (current, forward) {
        (None, true) => 0,
        (None, false) => len - 1,
        (Some(i), true) => (i + 1) % len,
        (Some(0), false) => len - 1,
        (Some(i), false) => i - 1,
    })
}

#[derive(Default)]
struct TrackMemory {
    last_subtitle: Option<i32>,
    /// The subtitle that was added here, and its track. The video can have files of its own beside it.
    external: Option<(tempfile::NamedTempFile, String)>,
    capture: Option<Arc<SubtitleCueCapture>>,
}

pub struct SubtitleCueCapture {
    pub id: u64,
    pub at_ms: i64,
    pub cues: Vec<nuvio_player::subtitle_cues::Cue>,
}

const MAX_CAPTURE_BYTES: u64 = 256 * 1024;
/// `SUBTITLE_DELAY_MAX_MS`.
const DELAY: i32 = 60_000;
static NEXT_SUBTITLE_CAPTURE: AtomicU64 = AtomicU64::new(1);

fn caption_cues(file: &tempfile::NamedTempFile, at_ms: i64) -> Vec<nuvio_player::subtitle_cues::Cue> {
    let mut bytes = Vec::new();
    if !file
        .as_file()
        .metadata()
        .is_ok_and(|m| m.len() <= MAX_CAPTURE_BYTES)
        || !file
            .reopen()
            .is_ok_and(|source| source.take(MAX_CAPTURE_BYTES + 1).read_to_end(&mut bytes).is_ok())
        || bytes.len() as u64 > MAX_CAPTURE_BYTES
    {
        return Vec::new();
    }
    std::str::from_utf8(&bytes).map_or_else(
        |_| Vec::new(),
        |text| {
            let mut cues = nuvio_player::subtitle_cues::nearest(text, at_ms);
            for cue in &mut cues {
                cue.text = cue.text.chars().take(180).collect();
            }
            cues
        },
    )
}

impl Command {
    fn apply(
        self,
        session: &MpvSession,
        memory: &mut TrackMemory,
        output: &watch::Sender<Output>,
        captions: &CaptionInbox,
        delay_store: Option<&SubtitleDelay>,
        subtitles: Option<&Subtitles>,
    ) {
        if matches!(
            self,
            Self::Subtitle(_)
                | Self::AttachCaption
                | Self::SubtitleDelayBy(_)
                | Self::ResetSubtitleDelay
                | Self::ToggleSubtitleVisibility
        ) {
            if let Some(subtitles) = subtitles.filter(|_| matches!(self, Self::SubtitleDelayBy(_) | Self::ResetSubtitleDelay)) {
                subtitles.cancel_alignment();
            }
            memory.capture = None;
            output.send_if_modified(|out| out.subtitle_cue_capture.take().is_some());
        }
        let mut cue_applied = false;
        let of_kind = |kind: &str, id: i32| {
            let mut tracks = session.tracks(kind).into_iter();
            tracks.find(|track| track.id.parse() == Ok(id))
        };
        match self {
            Self::CaptureSubtitleCue if subtitles.is_some() => {
                if let Some(subtitles) = subtitles {
                    subtitles.read_lines(Some(session.position_ms()));
                }
            }
            Self::ReloadSubtitleCues => {
                if let Some(subtitles) = subtitles {
                    subtitles.read_lines(None);
                }
            }
            Self::ApplySubtitleCue(_, index) if subtitles.is_some() => {
                if let Some(subtitles) = subtitles {
                    subtitles.apply_line(index);
                }
            }
            Self::AddonSubtitle(index) => {
                if let Some(subtitles) = subtitles {
                    subtitles.choose_addon(index);
                    memory.external = None;
                    session.set_subtitle_visible(true);
                }
            }
            Self::SubtitleDelay(delay) => session.set_subtitle_delay_ms(delay.clamp(-DELAY, DELAY)),
            Self::CaptureSubtitleCue => {
                if let Some((file, _)) = &memory.external
                    && session.flag_or("sub-visibility", true)
                    && session
                        .tracks("sub")
                        .iter()
                        .any(|track| track.external && track.selected)
                {
                    let at_ms = session.position_ms().max(0);
                    let captured = Arc::new(SubtitleCueCapture {
                        id: NEXT_SUBTITLE_CAPTURE.fetch_add(1, Ordering::Relaxed),
                        at_ms,
                        cues: caption_cues(file, at_ms),
                    });
                    memory.capture = Some(captured.clone());
                    output.send_modify(|o| o.subtitle_cue_capture = Some(captured));
                }
            }
            Self::ApplySubtitleCue(id, index) => {
                if let Some(capture) = memory.capture.as_ref().filter(|capture| capture.id == id)
                    && let Some(cue) = capture.cues.get(index)
                    && memory.external.is_some()
                    && session.flag_or("sub-visibility", true)
                    && session
                        .tracks("sub")
                        .iter()
                        .any(|track| track.external && track.selected)
                {
                    session.set_subtitle_delay_ms(cue.delay(capture.at_ms));
                    memory.capture = None;
                    output.send_modify(|o| o.subtitle_cue_capture = None);
                    cue_applied = true;
                }
            }
            Self::Toggle if session.is_ended() => {
                session.seek_to_ms(0);
                session.set_paused(false);
            }
            Self::Toggle => session.set_paused(!session.is_paused()),
            Self::SetPaused(paused) => session.set_paused(paused),
            Self::SeekBy(ms) => session.seek_by_ms(ms),
            Self::SeekTo(ms) => session.seek_to_ms(ms),
            Self::Volume(level) => session.set_volume(level),
            Self::Speed(speed) => session.set_speed(speed),
            Self::Audio(id) => {
                session.select_audio_track(id);
                if let Some(subtitles) = subtitles {
                    subtitles.remember_audio(of_kind("audio", id).as_ref());
                }
            }
            Self::Subtitle(id) => {
                if id >= 0 {
                    memory.last_subtitle = Some(id);
                } else if let Some(selected) = session.tracks("sub").iter().find(|t| t.selected) {
                    memory.last_subtitle = selected.id.parse().ok();
                }
                if let Some((_, added)) = memory.external.take() {
                    if subtitles.is_some() {
                        session.clear_external_subtitles(Some(id));
                    } else if added.parse() != Ok(id) {
                        session.command(&["sub-remove", &added]);
                    }
                }
                match subtitles {
                    // The title remembers it, and what was added goes.
                    Some(subtitles) => {
                        subtitles.choose_built_in(of_kind("sub", id).map_or(-1, |track| track.index));
                    }
                    None => session.select_subtitle_track(id),
                }
                // Selecting a row must also restore a track hidden with V.
                session.set_subtitle_visible(true);
            }
            Self::AttachCaption => {
                let chosen = captions.lock().ok().and_then(|mut slot| slot.take());
                if let Some(chosen) = chosen
                    && let Some(path) = chosen.file.path().to_str()
                {
                    let previous = session.tracks("sub");
                    session.command(&["sub-add", path, "select", &chosen.label]);
                    let added = session.tracks("sub").into_iter().find(|track| {
                        track.external && track.selected && !previous.iter().any(|old| old.id == track.id)
                    });
                    let applied = added.is_some();
                    if let Some(added) = added {
                        let before = memory.external.take().map(|(_, before)| before);
                        for track in previous.iter().filter(|track| track.external) {
                            if subtitles.is_some() || before.as_ref() == Some(&track.id) {
                                session.command(&["sub-remove", &track.id]);
                            }
                        }
                        session.set_subtitle_visible(true);
                        memory.external = Some((chosen.file, added.id));
                    }
                    output.send_modify(|out| out.caption_result = Some((chosen.result, applied)));
                }
            }
            Self::StepAudio(forward) => {
                let tracks = session.tracks("audio");
                if let Some(i) = step_index(tracks.iter().position(|t| t.selected), tracks.len(), forward)
                    && let Ok(id) = tracks[i].id.parse()
                {
                    session.select_audio_track(id);
                    if let Some(subtitles) = subtitles {
                        subtitles.remember_audio(Some(&tracks[i]));
                    }
                }
            }
            Self::ToggleSubtitleVisibility => {
                let tracks = session.tracks("sub");
                if let Some(t) = tracks.iter().find(|t| t.selected) {
                    memory.last_subtitle = t.id.parse().ok();
                    session.set_subtitle_visible(!session.flag_or("sub-visibility", true));
                } else {
                    let track = memory
                        .last_subtitle
                        .and_then(|id| tracks.iter().find(|t| t.id.parse() == Ok(id)))
                        .or_else(|| tracks.first());
                    if let Some(id) = track.and_then(|t| t.id.parse().ok()) {
                        match subtitles {
                            Some(subtitles) => {
                                subtitles.choose_built_in(track.map_or(-1, |track| track.index));
                            }
                            None => session.select_subtitle_track(id),
                        }
                        session.set_subtitle_visible(true);
                    }
                }
            }
            Self::SubtitleDelayBy(delta) => {
                let previous = (session.f64_or("sub-delay", 0.) * 1000.).round() as i32;
                session.set_subtitle_delay_ms(previous.saturating_add(delta).clamp(-DELAY, DELAY));
            }
            Self::ResetSubtitleDelay => session.set_subtitle_delay_ms(0),
        }
        // Read settings back from mpv only after a related command. Never
        // synchronously query the playback session from the GPUI thread.
        if cue_applied
            || matches!(
                self,
                Self::Subtitle(_)
                    | Self::AddonSubtitle(_)
                    | Self::AttachCaption
                    | Self::ToggleSubtitleVisibility
                    | Self::SubtitleDelay(_)
                    | Self::SubtitleDelayBy(_)
                    | Self::ResetSubtitleDelay
            )
        {
            let hidden = !session.flag_or("sub-visibility", true);
            let delay_ms = subtitle_delay_ms(session);
            if (cue_applied
                || matches!(
                    self,
                    Self::SubtitleDelay(_) | Self::SubtitleDelayBy(_) | Self::ResetSubtitleDelay
                ))
                && let Some(store) = delay_store
                && store.db.set_setting(&store.key, &delay_ms.to_string()).is_err()
            {
                eprintln!("Could not save subtitle timing.");
            }
            output.send_if_modified(|out| {
                if (out.subtitles_hidden, out.subtitle_delay_ms) == (hidden, delay_ms) {
                    return false;
                }
                out.subtitles_hidden = hidden;
                out.subtitle_delay_ms = delay_ms;
                true
            });
        }
    }
}

#[path = "video_diagnostics.rs"]
pub(crate) mod video_diagnostics;

#[derive(Clone, Default)]
pub struct Output {
    pub subtitles_hidden: bool,
    pub subtitle_delay_ms: i32,
    pub subtitle_cue_capture: Option<Arc<SubtitleCueCapture>>,
    /// The subtitles to choose from, in the player of a profile.
    pub subtitles: Option<Arc<SubtitlePanel>>,
    pub caption_result: Option<(u64, bool)>,
    pub frame: Option<Arc<RenderImage>>,
    /// The video's shape once libmpv fills the window with it. A `VideoSurface` has no `frame`.
    pub surface: Option<[i32; 2]>,
    /// `frame` is as large as the window, and stays on the graphics card (`shared_video.rs`).
    pub shared: bool,
    pub playback: Arc<PlayerPlaybackSnapshot>,
    pub error: Option<&'static str>,
    /// Why the source ended, when it is the source that failed.
    pub broken: Option<Arc<Broken>>,
    pub video: Arc<video_diagnostics::VideoDiagnostics>,
    /// What the badges are matched against.
    pub media: Arc<nuvio_core::player_media_info::PlayerMediaInfo>,
    /// It never stands still, and no badge says it.
    pub video_bitrate: Option<i32>,
    pub skip_intervals: Arc<[SkipInterval]>,
    pub chapters: Arc<[chapters::PlayerChapter]>,
}

/// What libmpv said of a source it gave up on. No address is in it.
#[derive(Debug, PartialEq)]
pub struct Broken {
    pub code: i32,
    pub log: Option<String>,
}

impl Output {
    /// The video's shape once its first picture is there.
    pub fn picture(&self) -> Option<[i32; 2]> {
        if self.shared && self.frame.is_none() {
            return None;
        }
        self.surface.or_else(|| {
            let size = self.frame.as_ref()?.size(0);
            Some([size.width.0, size.height.0])
        })
    }
}

type Failure = &'static str;
type Result<T> = std::result::Result<T, Failure>;

// Accept local paths (including relative CLI arguments) and the existing
// media-source allowlist. Don't resolve UNC paths or log signed URLs.
pub fn source(input: &str) -> Result<(String, String)> {
    let path = Path::new(input);
    let absolute;
    let value = if path.is_relative() && !input.contains(':') && !input.starts_with(['/', '\\']) {
        absolute = std::path::absolute(path).map_err(|_| "Cannot resolve this path.")?;
        absolute.to_str().ok_or("Unsupported filename.")?
    } else {
        input
    };
    if input.trim().is_empty()
        || input.contains('\0')
        || !nuvio_core::media_source::is_allowed_player_source(value)
    {
        return Err("Choose a local video or an HTTP(S) stream.");
    }
    let title = if value.contains("://") {
        "Nuvio".into()
    } else {
        Path::new(value)
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    };
    Ok((value.to_owned(), title))
}

/// Dropping the command sender stops the session, even when paused. Retiring
/// workers have their own watch channel and cannot publish into a later open.
type Overflow = Arc<Mutex<std::collections::VecDeque<Command>>>;
const MAX_PENDING: usize = 64;
struct Caption {
    file: tempfile::NamedTempFile,
    label: String,
    /// Which attempt the outcome is for.
    result: u64,
}
type CaptionInbox = Arc<Mutex<Option<Caption>>>;
/// The latest subtitle style asked for: quick changes replace each other.
type LookInbox = Arc<Mutex<Option<CaptionLook>>>;
pub struct Connection {
    pending: Overflow,
    captions: CaptionInbox,
    tx: mpsc::SyncSender<Command>,
    viewport: watch::Sender<Option<Viewport>>,
    speed_hold: Arc<AtomicU64>,
    look: LookInbox,
}

#[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
pub(super) fn fixture_connection() -> (Connection, mpsc::Receiver<Command>) {
    let (tx, rx) = mpsc::sync_channel(32);
    let (viewport, _) = watch::channel(None);
    (
        Connection {
            tx,
            viewport,
            pending: Default::default(),
            captions: Default::default(),
            speed_hold: Default::default(),
            look: Default::default(),
        },
        rx,
    )
}

impl Connection {
    pub(crate) fn set_caption_look(&self, look: CaptionLook) {
        if let Ok(mut inbox) = self.look.lock() {
            *inbox = Some(look);
        }
    }

    pub fn set_speed_hold(&self, speed: Option<f64>) {
        let value = speed.filter(|value| value.is_finite() && (1.0..=4.0).contains(value));
        self.speed_hold
            .store(value.map_or(0, f64::to_bits), Ordering::Release);
    }

    pub fn attach_local_caption(&self, file: tempfile::NamedTempFile, label: String, id: u64) -> Result<()> {
        let mut slot = self
            .captions
            .lock()
            .map_err(|_| "Subtitle controls unavailable.")?;
        if slot.is_some() {
            return Err("A subtitle is already loading.");
        }
        self.try_send(Command::AttachCaption)?;
        *slot = Some(Caption {
            file,
            label,
            result: id,
        });
        Ok(())
    }
    pub fn try_send(&self, command: Command) -> Result<()> {
        let mut pending = self
            .pending
            .lock()
            .map_err(|_| "Playback controls unavailable.")?;
        if pending.is_empty() {
            match self.tx.try_send(command) {
                Ok(()) => return Ok(()),
                Err(mpsc::TrySendError::Disconnected(_)) => return Err("Playback has stopped."),
                Err(mpsc::TrySendError::Full(_)) => {}
            }
        }
        // Only consecutive absolute slider values supersede one another. Relative controls,
        // toggles, subtitle selections, and a barrier between two slider gestures stay ordered.
        if let Some(last) = pending.back_mut()
            && matches!(
                (&*last, command),
                (Command::Volume(_), Command::Volume(_)) | (Command::SeekTo(_), Command::SeekTo(_))
            )
        {
            *last = command;
            return Ok(());
        }
        if pending.len() >= MAX_PENDING {
            return Err("Playback controls are busy. Try that action again.");
        }
        pending.push_back(command);
        Ok(())
    }

    /// Coalesce layouts independently of interactive commands. The active
    /// surface (main or PiP), never both, publishes its physical viewport.
    pub fn set_viewport(&self, target: Viewport) {
        self.viewport.send_if_modified(|previous| {
            if *previous == Some(target) {
                false
            } else {
                *previous = Some(target);
                true
            }
        });
    }
}

/// Track startup preferences from the authenticated profile. CLI/local opening does not
/// inherit whichever user's private profile happened to be active in the shell.
pub struct TrackPreferences {
    audio_targets: Vec<String>,
    subtitle_targets: Vec<String>,
    explicit_off: bool,
    explicit_forced: bool,
    use_forced: bool,
    style: Option<CaptionStyles>,
    delay_store: Option<SubtitleDelay>,
    subtitles: Option<StartSubtitles>,
}

/// Gives the session to the release's own subtitle rules (`nuvio-gpui-tracking`), which choose the
/// tracks a video starts with and remember the user's own choices. It gets what sets a delay and
/// what says that the panel changed.
pub(crate) type StartSubtitles =
    Box<dyn FnOnce(Arc<MpvSession>, Arc<dyn Fn(i32) + Send + Sync>, Arc<dyn Fn() + Send + Sync>) -> Subtitles + Send>;
struct SubtitleDelay {
    db: Arc<nuvio_storage::Database>,
    key: String,
}

fn subtitle_delay_ms(session: &MpvSession) -> i32 {
    (session.f64_or("sub-delay", 0.) * 1000.).round() as i32
}
struct CaptionStyles {
    look: CaptionLook,
    strip_sdh: bool,
    /// The last font of the user that was asked for, with the folder mpv reads it from.
    font: std::cell::RefCell<Option<(String, PreparedFont)>>,
}
type PreparedFont = Option<(String, tempfile::TempDir)>;
impl TrackPreferences {
    fn new(
        audio: String,
        secondary: Option<String>,
        subtitle: String,
        secondary_subtitle: Option<&str>,
    ) -> Self {
        use nuvio_player::languages::*;
        let device = crate::services::settings::device_caption_languages();
        let preferred = normalize_language_code(&subtitle).unwrap_or_else(|| subtitle_option::NONE.into());
        // Tauri keeps secondary as a language-list preference when primary is Off
        // or Forced; it does not silently enable regular captions in those modes.
        let subtitle_targets =
            if [subtitle_option::NONE, subtitle_option::FORCED].contains(&preferred.as_str()) {
                Vec::new()
            } else {
                preferred_subtitle_targets(&preferred, secondary_subtitle, &device)
            };
        Self {
            audio_targets: preferred_audio_targets(&audio, secondary.as_deref(), &device, None),
            subtitle_targets,
            explicit_off: preferred == subtitle_option::NONE,
            explicit_forced: preferred == subtitle_option::FORCED,
            use_forced: true,
            style: None,
            delay_store: None,
            subtitles: None,
        }
    }

    pub(crate) fn caption_look(&self) -> Option<CaptionLook> {
        self.style.as_ref().map(|style| style.look.clone())
    }

    pub fn from_profile(prefs: crate::services::settings::PlaybackPreferences) -> Self {
        let mut tracks = Self::new(
            prefs.primary_audio,
            prefs.secondary_audio,
            prefs.primary_subtitle,
            prefs.secondary_subtitle.as_deref(),
        );
        tracks.use_forced = prefs.subtitle_use_forced;
        tracks.style = Some(CaptionStyles {
            look: CaptionLook {
                plain: prefs.plain_subtitle_style,
                ass: prefs.ass_subtitle_style,
            },
            strip_sdh: prefs.subtitle_strip_sdh,
            font: Default::default(),
        });
        tracks
    }
    pub(crate) fn with_subtitles(mut self, start: StartSubtitles) -> Self {
        self.subtitles = Some(start);
        self
    }

    pub(crate) fn with_video_delay(
        mut self,
        db: Arc<nuvio_storage::Database>,
        profile: i32,
        video: &str,
    ) -> Self {
        let video = video.trim();
        if !video.is_empty() {
            // The same key as the Tauri player: stable video ID, never the source URL.
            let key = nuvio_storage::profile_setting_key(&format!("subtitle_delay_ms|{video}"), profile);
            self.delay_store = Some(SubtitleDelay { db, key });
        }
        self
    }

    fn restore_subtitle_delay(&self, session: &MpvSession, output: &watch::Sender<Output>) {
        if let Some(store) = &self.delay_store
            && let Ok(Some(value)) = store.db.get_setting(&store.key)
            && let Ok(delay) = value.trim().parse::<i32>()
        {
            session.set_subtitle_delay_ms(delay);
            let applied = subtitle_delay_ms(session);
            output.send_modify(|o| o.subtitle_delay_ms = applied);
        }
    }

    fn style(&self, session: &MpvSession, ass: bool) {
        let Some(style) = &self.style else { return };
        let configured = if ass { &style.look.ass } else { &style.look.plain };
        let (mut paint, mut appearance) = nuvio_core::subtitle_style::mpv_style(configured);
        paint.strip_sdh = style.strip_sdh;
        let id = &configured.appearance.font_id;
        let mut font = style.font.borrow_mut();
        if font.as_ref().is_none_or(|(kept, _)| kept != id) {
            *font = Some((id.clone(), crate::services::subtitle_fonts::prepare(id)));
        }
        if let Some((_, Some((family, folder)))) = font.as_ref() {
            appearance.font.clone_from(family);
            appearance.fonts_dir = folder.path().to_string_lossy().into_owned();
        }
        session.apply_subtitle_appearance(&appearance);
        session.apply_subtitle_style(&paint);
    }
    fn initialize(&self, session: &MpvSession) {
        use nuvio_player::track_selection::{
            Mode, Plan, Track, find_preferred_audio_track, find_preferred_subtitle_track, resolve_plan,
            selected_audio_language_target,
        };
        let describe = |tracks: Vec<nuvio_core::MpvTrack>| {
            tracks
                .into_iter()
                .map(|t| {
                    (
                        t.selected,
                        Track {
                            id: t.id,
                            label: Some(t.label),
                            language: Some(t.language),
                            forced: t.forced,
                        },
                    )
                })
                .collect::<Vec<_>>()
        };
        let audio = describe(session.tracks("audio"));
        let audio_tracks = audio.iter().map(|(_, t)| t.clone()).collect::<Vec<_>>();
        let mut selected = audio.iter().position(|(selected, _)| *selected);
        let chosen_audio = find_preferred_audio_track(&audio_tracks, &self.audio_targets)
            .and_then(|index| audio_tracks[index].id.parse().ok());
        if let Some(id) = chosen_audio {
            session.select_audio_track(id);
            selected = audio_tracks
                .iter()
                .position(|track| track.id.parse::<i32>() == Ok(id));
        }
        let audio = selected.and_then(|i| audio_tracks.get(i));
        let subtitles = describe(
            session
                .tracks("sub")
                .into_iter()
                .filter(|track| !track.external)
                .collect(),
        )
        .into_iter()
        .map(|(_, t)| t)
        .collect::<Vec<_>>();
        let plan = if self.explicit_off {
            None
        } else if self.explicit_forced {
            audio.and_then(selected_audio_language_target).map(|target| Plan {
                targets: vec![target],
                mode: Mode::ForcedOnly,
            })
        } else {
            resolve_plan(
                audio,
                &self.audio_targets,
                &self.subtitle_targets,
                self.use_forced,
            )
        };
        let preferred = plan
            .and_then(|plan| find_preferred_subtitle_track(&subtitles, &plan.targets, plan.mode, audio))
            .and_then(|i| subtitles[i].id.parse().ok())
            .unwrap_or(-1);
        session.select_subtitle_track(preferred);
    }
}

#[cfg(test)]
pub fn open(source_url: String) -> Result<(Connection, OutputReceiver)> {
    open_config(PlayerInitConfig {
        source_url,
        decoder_priority: nuvio_core::DecoderPriority::Auto,
        ..Default::default()
    })
}

pub fn open_config(cfg: PlayerInitConfig) -> Result<(Connection, OutputReceiver)> {
    open_config_with_tracks(cfg, None, None)
}

pub fn open_config_with_tracks(
    cfg: PlayerInitConfig,
    tracks: Option<TrackPreferences>,
    surface: Option<Arc<VideoSurface>>,
) -> Result<(Connection, OutputReceiver)> {
    open_with_delivery(cfg, tracks, surface, Policy::Bounded)
}

/// The players whose threads have not ended.
#[cfg(target_os = "linux")]
static RUNNING: (Mutex<usize>, std::sync::Condvar) = (Mutex::new(0), std::sync::Condvar::new());

#[cfg(target_os = "linux")]
struct Running;

#[cfg(target_os = "linux")]
impl Running {
    fn new() -> Self {
        *RUNNING.0.lock().unwrap() += 1;
        Self
    }
}

#[cfg(target_os = "linux")]
impl Drop for Running {
    fn drop(&mut self) {
        *RUNNING.0.lock().unwrap() -= 1;
        RUNNING.1.notify_all();
    }
}

/// Waits for the players that were closed. At the process's end libEGL unloads its driver, which
/// a video thread may still be using.
#[cfg(target_os = "linux")]
pub fn settle() {
    let running = RUNNING.0.lock().unwrap();
    let limit = Duration::from_secs(3);
    let _ = RUNNING.1.wait_timeout_while(running, limit, |count| *count > 0);
}

fn open_with_delivery(
    cfg: PlayerInitConfig,
    tracks: Option<TrackPreferences>,
    surface: Option<Arc<VideoSurface>>,
    policy: Policy,
) -> Result<(Connection, OutputReceiver)> {
    let (tx, rx) = mpsc::sync_channel(32);
    let pending: Overflow = Default::default();
    let worker_pending = pending.clone();
    let captions: CaptionInbox = Default::default();
    let worker_captions = captions.clone();
    let speed_hold = Arc::<AtomicU64>::default();
    let speed_mailbox = speed_hold.clone();
    let look = LookInbox::default();
    let look_inbox = look.clone();
    let (output, updates) = watch::channel(Output::default());
    let (viewport, sizes) = watch::channel(None);
    let (wake, pending_frame) = signal::channel(1);
    let delivery = Arc::new(Delivery::new(policy, wake.clone()));
    let consumer = OutputReceiver {
        output: updates,
        delivery: delivery.clone(),
    };
    #[cfg(target_os = "linux")]
    let running = Running::new();
    thread::Builder::new()
        .name("nuvio-mpv-client".into())
        .spawn(move || {
            #[cfg(target_os = "linux")]
            let _running = running;
            if let Err(message) = play(
                cfg,
                tracks,
                surface,
                rx,
                worker_pending,
                sizes,
                &output,
                worker_captions,
                speed_mailbox,
                look_inbox,
                delivery,
                wake,
                pending_frame,
            ) {
                output.send_modify(|state| state.error = Some(message));
            }
        })
        .map_err(|_| "Could not start the playback thread.")?;
    Ok((
        Connection {
            tx,
            viewport,
            pending,
            captions,
            speed_hold,
            look,
        },
        consumer,
    ))
}

/// How many of libmpv's lines are read once a source ended.
const MOST_LINES: usize = 500;
fn note(log: &mut MpvErrorLog, event: &MpvEvent) {
    if let MpvEvent::LogMessage {
        prefix,
        text,
        log_level,
        ..
    } = event
    {
        log.on_log(prefix, *log_level, text.trim_end());
    }
}

/// Draws until the video ends, and then says so. It is over earlier when GPUI cannot use the pictures.
#[cfg(target_os = "linux")]
fn show_shared(
    stage: &mut crate::shared_video::Stage,
    size: &Mutex<Option<[i32; 2]>>,
    pending: &mut signal::Receiver<()>,
    wake: &signal::Sender<()>,
    delivery: &Delivery,
    output: &watch::Sender<Output>,
    diagnostics: bool,
) -> Result<bool> {
    let started = Instant::now();
    let mut metrics = diagnostics.then(crate::render_metrics::RenderMetrics::default);
    while pending.blocking_recv().is_some() {
        if stage.refused() {
            return Ok(false);
        }
        let Some([width, height]) = *size.lock().unwrap() else {
            break;
        };
        if width <= 0 || height <= 0 || !delivery.should_draw() {
            stage.skip()?;
            continue;
        }
        let tick = Instant::now();
        match stage.draw([width, height]) {
            Ok(Some(image)) => {
                if let Some(stats) = &mut metrics {
                    if stats.frames == 0 {
                        let after = started.elapsed().as_millis();
                        eprintln!("First shared picture {width}x{height} after {after} ms");
                    }
                    stats.record(0, tick.elapsed());
                }
                delivery.published(image.id);
                output.send_modify(|state| state.frame = Some(image));
            }
            // All of them are on their way to the screen, and it has to be drawn all the same.
            Ok(None) => {
                thread::sleep(Duration::from_millis(3));
                let _ = wake.try_send(());
            }
            Err(why) => {
                log::warn!("video goes through the processor: {why}");
                return Ok(false);
            }
        }
    }
    if let Some(stats) = metrics {
        eprintln!(
            "Shared pictures: frames={} draw-total-ms={} draw-max-us={} draw-buckets={:?}",
            stats.frames,
            stats.busy.as_millis(),
            stats.slowest.as_micros(),
            stats.buckets
        );
    }
    Ok(true)
}

#[allow(clippy::too_many_arguments)]
fn play(
    mut cfg: PlayerInitConfig,
    mut track_preferences: Option<TrackPreferences>,
    // Released after the session, which draws into it.
    surface: Option<Arc<VideoSurface>>,
    commands: mpsc::Receiver<Command>,
    deferred_commands: Overflow,
    mut viewport: watch::Receiver<Option<Viewport>>,
    output: &watch::Sender<Output>,
    captions: CaptionInbox,
    speed_hold: Arc<AtomicU64>,
    look: LookInbox,
    delivery: Arc<Delivery>,
    wake: signal::Sender<()>,
    mut pending: signal::Receiver<()>,
) -> Result<()> {
    let started = Instant::now();
    let diagnostics = std::env::var("NUVIO_GPUI_DIAGNOSTICS").as_deref() == Ok("1");
    #[cfg(windows)]
    let api = {
        use runtime_discovery::RuntimeError;
        let exe = std::env::current_exe().map_err(|_| RuntimeError::ExecutableLocation.message())?;
        let choice = runtime_discovery::choose(&exe, mpv_ffi::libmpv_path_override().as_deref())
            .map_err(RuntimeError::message)?;
        let api = mpv_ffi::load_global(&[choice.path().to_owned()]).map_err(|error| {
            match error {
                nuvio_core::PlayerError::MissingSymbol(_) => RuntimeError::Incompatible,
                _ => RuntimeError::Unreadable,
            }
            .message()
        })?;
        choice
            .verify_loaded(api.path(), api.has_render_api(), api.client_api_version().0)
            .map_err(RuntimeError::message)?;
        api
    };
    #[cfg(not(windows))]
    let api = {
        let dirs = std::env::current_exe()
            .ok()
            .and_then(|path| path.parent().map(Path::to_owned))
            .into_iter()
            .collect::<Vec<_>>();
        let candidates = mpv_ffi::library_candidates(mpv_ffi::libmpv_path_override().as_deref(), &dirs);
        mpv_ffi::load_global(&candidates).map_err(|_| "Install libmpv 2 or place it beside Nuvio.")?
    };
    let mut profile = MpvOptionsProfile::default();
    // Let integration tests decode and switch audio on hosts without a sound device.
    #[cfg(test)]
    profile.extra_options.push(("ao".into(), "null".into()));
    let without_hwdec = std::env::var("NUVIO_GPUI_HWDEC").as_deref() == Ok("no");
    // Frames that go through the processor have to be there. mpv can select a copy-capable
    // hardware decoder, with software fallback on unsupported hosts.
    let copying_decoder = if cfg.decoder_priority == nuvio_core::DecoderPriority::Software || without_hwdec {
        "no"
    } else {
        "auto-copy"
    };
    #[cfg(windows)]
    if let Some(surface) = &surface {
        profile.unified_memory_gpu = surface.prepare();
        profile.shader_cache_dir = crate::services::shader_cache();
        profile.d3d11_available = true;
    }
    #[cfg(target_os = "linux")]
    let on_card = surface.is_none() && crate::shared_video::wanted();
    #[cfg(not(target_os = "linux"))]
    let on_card = false;
    #[cfg(target_os = "linux")]
    if on_card {
        profile.unified_memory_gpu = crate::shared_video::integrated();
        profile.shader_cache_dir = crate::services::shader_cache();
        // As the release has them on Linux.
        profile
            .extra_options
            .push(("gpu-hwdec-interop".into(), "auto".into()));
    }
    if surface.is_none() && !on_card {
        profile
            .extra_options
            .push(("hwdec".into(), copying_decoder.into()));
    } else if without_hwdec {
        profile.extra_options.push(("hwdec".into(), "no".into()));
    }
    let mut asked = user_agent::Asked::of(&mut cfg);
    #[cfg(target_os = "macos")]
    if surface.is_some() {
        profile
            .extra_options
            .push(("gpu-hwdec-interop".into(), "auto".into()));
    }
    #[cfg(target_os = "macos")]
    let session = MpvSession::prepare_render(api, &cfg, &profile);
    #[cfg(not(target_os = "macos"))]
    let session = match &surface {
        Some(surface) => MpvSession::prepare_window(api, surface.id(), &cfg, &profile),
        None => MpvSession::prepare_render(api, &cfg, &profile),
    };
    let session = session.map_err(|_| "Could not initialize libmpv.")?;
    let session = Arc::new(session);
    #[cfg(not(target_os = "macos"))]
    let windowed = surface.is_some();
    #[cfg(target_os = "macos")]
    let windowed = surface.as_ref().is_some_and(|surface| surface.attach(&session));
    #[cfg(target_os = "macos")]
    if surface.is_some() && !windowed {
        log::warn!("video goes through the processor: no OpenGL renderer");
        session.set_string("hwdec", copying_decoder);
    }
    // Whether the renderer's pictures stay on the graphics card.
    let shared = AtomicBool::new(on_card);

    // mpv/render.h: creation, draws and destruction share one thread. Never
    // wait on a synchronous mpv client call from that thread.
    let size = Mutex::new(Some([0, 0]));
    let result = thread::scope(|scope| {
        let (ready, attached) = mpsc::sync_channel(1);
        let target = &size;
        let client = &*session;
        let callback = wake.clone();
        let sharing = &shared;
        let draw = move || -> Result<()> {
            #[allow(unused_mut)]
            let mut refused = false;
            #[cfg(target_os = "linux")]
            if sharing.load(Ordering::Acquire) {
                if let Ok(mut stage) = crate::shared_video::Stage::new(client, callback.clone()) {
                    if ready.send(()).is_err() {
                        return Ok(());
                    }
                    if show_shared(
                        &mut stage,
                        target,
                        &mut pending,
                        &callback,
                        &delivery,
                        output,
                        diagnostics,
                    )? {
                        return Ok(());
                    }
                    // GPUI cannot use them. If libmpv still had video when its renderer goes, it would
                    // end the file as failed, unless it has sound. So it lets go of it first. That is
                    // the only wait for libmpv here, and without "advanced control" it is a safe one.
                    client.set_string("hwdec", copying_decoder);
                    client.set_string("vo", "null");
                    drop(stage);
                    sharing.store(false, Ordering::Release);
                    delivery.forget();
                    output.send_modify(|state| state.frame = None);
                    refused = true;
                } else {
                    sharing.store(false, Ordering::Release);
                }
            }
            let _ = sharing;
            let video = SoftwareRenderer::attach(client, callback)
                .map_err(|_| "This libmpv build cannot render software video.")?;
            if refused {
                #[cfg(target_os = "linux")]
                client.command_async(&["set", "vo", "libmpv"]);
            } else if ready.send(()).is_err() {
                return Ok(());
            }
            let mut first = true;
            let mut metrics = diagnostics.then(crate::render_metrics::RenderMetrics::default);
            let mut skipped = 0u64;
            while pending.blocking_recv().is_some() {
                let Some([w, h]) = *target.lock().unwrap() else {
                    break;
                };
                if w == 0 || h == 0 {
                    video
                        .skip()
                        .map_err(|_| "Could not skip an unconfigured frame.")?;
                    continue;
                }
                if !delivery.should_draw() {
                    video
                        .skip()
                        .map_err(|_| "Could not advance an unconsumed frame.")?;
                    if diagnostics {
                        skipped = skipped.saturating_add(1);
                    }
                    continue;
                }
                let tick = diagnostics.then(Instant::now);
                let mut pixels = RgbaImage::new(w as u32, h as u32);
                video
                    .draw_rgb([w, h], w as usize * 4, pixels.as_mut())
                    .map_err(|_| "Video rendering failed.")?;
                if first && diagnostics {
                    eprintln!(
                        "First software frame {w}x{h} after {} ms",
                        started.elapsed().as_millis()
                    );
                    first = false;
                }
                // The GPUI atlas expects BGRA, despite image::Frame's RGBA type.
                opaque_bgra(pixels.as_mut());
                if let (Some(stats), Some(tick)) = (&mut metrics, tick) {
                    stats.record(pixels.as_raw().len(), tick.elapsed());
                }
                let image = Arc::new(RenderImage::new([Frame::new(pixels)]));
                delivery.published(image.id);
                output.send_modify(|state| state.frame = Some(image));
            }
            if let Some(stats) = metrics {
                eprintln!(
                    "CPU surface: frames={} BGRA-bytes={} prepare-total-ms={} prepare-max-us={} prepare-buckets={:?}",
                    stats.frames,
                    stats.bytes,
                    stats.busy.as_millis(),
                    stats.slowest.as_micros(),
                    stats.buckets
                );
                eprintln!("CPU surface unread-backpressure-skips={skipped}");
            }
            Ok(())
        };
        let renderer = if windowed {
            None
        } else {
            let renderer = thread::Builder::new()
                .name("nuvio-mpv-video".into())
                .spawn_scoped(scope, draw)
                .map_err(|_| "Could not start the render thread.")?;
            Some(renderer)
        };

        let result = (|| {
            if !windowed {
                attached.recv().map_err(|_| "Could not attach video.")?;
            }
            if on_card && !shared.load(Ordering::Acquire) {
                session.set_string("hwdec", copying_decoder);
            }
            if let Some(prefs) = track_preferences.as_ref()
                && !prefs.audio_targets.is_empty()
            {
                session.set_audio_languages(&prefs.audio_targets.join(","));
            }
            session
                .start_prepared(&cfg)
                .map_err(|_| "Could not open this video.")?;
            let delays = Arc::<Mutex<Option<i32>>>::default();
            let panel_changed = Arc::<AtomicBool>::default();
            // Before the loop ends, for whatever reason, it lets go of the session.
            let subtitles = track_preferences
                .as_mut()
                .and_then(|prefs| prefs.subtitles.take())
                .map(|start| {
                    let (delays, changed) = (delays.clone(), panel_changed.clone());
                    start(
                        session.clone(),
                        Arc::new(move |delay| {
                            if let Ok(mut inbox) = delays.lock() {
                                *inbox = Some(delay);
                            }
                        }),
                        Arc::new(move || changed.store(true, Ordering::Release)),
                    )
                });
            let subtitles = subtitles.as_ref();
            let mut last_loading = None;
            let mut last_tracks = None::<Arc<PlayerPlaybackSnapshot>>;
            let mut last_update = Instant::now();
            let mut refresh = true;
            let mut display_size = [0; 2];
            let mut last_video_info = None::<Instant>;
            let mut tracks = TrackMemory::default();
            let mut ass_style = false;
            let mut visible_captions = false;
            if let Some(prefs) = track_preferences.as_ref() {
                prefs.style(&session, false);
            }
            let mut chapters = Vec::new();
            let mut chapter_duration = 0;
            let mut base_speed = None;
            let mut active_hold = 0;
            let mut resize_mode = None;
            let mut was_on_card = false;
            let mut log = MpvErrorLog::default();
            loop {
                // Bound a drain so sustained input cannot starve the decoder event loop.
                for _ in 0..16 {
                    let next = {
                        let mut queue = deferred_commands
                            .lock()
                            .map_err(|_| "Playback controls unavailable.")?;
                        match commands.try_recv() {
                            Ok(cmd) => Some(cmd),
                            Err(mpsc::TryRecvError::Disconnected) => return Ok(()),
                            Err(mpsc::TryRecvError::Empty) => queue.pop_front(),
                        }
                    };
                    let Some(command) = next else { break };
                    if matches!(command, Command::Speed(_)) {
                        if let Some(base) = base_speed.take() {
                            session.set_speed(base);
                        }
                        active_hold = 0;
                    }
                    command.apply(
                        &session,
                        &mut tracks,
                        output,
                        &captions,
                        track_preferences
                            .as_ref()
                            .and_then(|prefs| prefs.delay_store.as_ref()),
                        subtitles,
                    );
                    refresh = true;
                }
                if let Some(delay) = delays.lock().ok().and_then(|mut inbox| inbox.take()) {
                    let store = track_preferences.as_ref().and_then(|prefs| prefs.delay_store.as_ref());
                    Command::SubtitleDelay(delay).apply(&session, &mut tracks, output, &captions, store, subtitles);
                    refresh = true;
                }
                if panel_changed.swap(false, Ordering::AcqRel)
                    && let Some(subtitles) = subtitles
                {
                    let panel = subtitles.panel();
                    output.send_if_modified(|out| {
                        let changed = out.subtitles.as_deref() != Some(&panel);
                        if changed {
                            out.subtitles = Some(Arc::new(panel));
                        }
                        changed
                    });
                }
                if let Some(changed) = look.lock().ok().and_then(|mut inbox| inbox.take())
                    && let Some(prefs) = track_preferences.as_mut()
                    && let Some(style) = prefs.style.as_mut()
                {
                    style.look = changed;
                    prefs.style(&session, ass_style);
                }
                // A latest-value mailbox is independent of queued clicks. Given a valid
                // base rate, releasing the mouse cannot lose restoration to a full queue.
                let desired = speed_hold.load(Ordering::Acquire);
                if desired != active_hold {
                    if desired == 0 {
                        if let Some(base) = base_speed.take() {
                            session.set_speed(base);
                        }
                    } else {
                        if base_speed.is_none() {
                            base_speed = Some(session.speed());
                        }
                        session.set_speed(f64::from_bits(desired));
                    }
                    active_hold = desired;
                    refresh = true;
                }
                if renderer.as_ref().is_some_and(|renderer| renderer.is_finished()) {
                    return Err("The video renderer stopped.");
                }
                let Some(event) = session.wait_event(0.02) else {
                    return Ok(());
                };
                session.handle_event(&event);
                note(&mut log, &event);
                if matches!(event, MpvEvent::FileLoaded) {
                    if let Some(prefs) = track_preferences.as_ref() {
                        if subtitles.is_none() {
                            prefs.initialize(&session);
                        }
                        prefs.restore_subtitle_delay(&session, output);
                    }
                    // Query container metadata once, never from GPUI's rendering thread.
                    chapters = chapters::desktop_mpv_chapters(|prop| {
                        let value = session.string_or(prop, "");
                        if prop == "chapter-list/count" {
                            value
                                .parse::<usize>()
                                .ok()
                                .filter(|n| *n <= 512)
                                .map(|n| n.to_string())
                        } else if prop.ends_with("/time") {
                            value
                                .parse::<f64>()
                                .ok()
                                .filter(|n| n.is_finite() && *n >= 0. && *n < (i64::MAX as f64 / 1000.))
                                .map(|n| n.to_string())
                        } else {
                            Some(value.chars().take(240).collect())
                        }
                    });
                    chapter_duration = 0;
                    let menu_chapters = chapters::normalize(chapters.clone());
                    output.send_modify(|out| {
                        out.skip_intervals = Arc::default();
                        out.chapters = menu_chapters.into();
                    });
                }
                match event {
                    MpvEvent::Shutdown => return Err("The player shut down."),
                    MpvEvent::EndFile {
                        reason: MPV_END_FILE_REASON_ERROR,
                        error: code,
                    } => {
                        // What it says of it comes after the end itself.
                        for _ in 0..MOST_LINES {
                            match session.wait_event(0.) {
                                None | Some(MpvEvent::None) => break,
                                Some(event) => note(&mut log, &event),
                            }
                        }
                        let status = mpv_http_status_code(log.log_line());
                        if let Some(asked) = &mut asked
                            && asked.turned_away(status, &mut cfg)
                        {
                            let at = session.position_ms().max(cfg.initial_position_ms);
                            log.clear();
                            session.set_headers(&cfg.header_lines);
                            session.load_source(&cfg.source_url, at, cfg.initial_progress_fraction);
                            continue;
                        }
                        let log = log.log_line().map(str::to_owned);
                        output.send_modify(|out| out.broken = Some(Arc::new(Broken { code, log })));
                        return Err("Could not play this file or stream.");
                    }
                    MpvEvent::VideoReconfig | MpvEvent::FileLoaded => {
                        let (w, h) = session.video_size();
                        display_size = [w, h];
                        // Publish fresh decoder metadata even on a paused video.
                        last_video_info = None;
                        refresh = true;
                        output.send_if_modified(|out| {
                            let changed = out.surface.is_some_and(|size| size != display_size) && w > 0;
                            if changed {
                                out.surface = Some(display_size);
                            }
                            changed
                        });
                    }
                    MpvEvent::PlaybackRestart => {
                        if let Some(asked) = &mut asked {
                            asked.plays(&cfg);
                        }
                        if diagnostics {
                            eprintln!(
                                "Playback at {} ms, source {:?}, hwdec-current={}",
                                session.position_ms(),
                                session.video_size(),
                                session.string_or("hwdec-current", "no")
                            );
                        }
                        refresh = true;
                        let (w, h) = session.video_size();
                        if (windowed || shared.load(Ordering::Acquire)) && w > 0 && h > 0 {
                            display_size = [w, h];
                            output.send_if_modified(|out| out.surface.replace([w, h]).is_none());
                        }
                    }
                    MpvEvent::PropertyChange { .. } => refresh = true,
                    _ => {}
                }
                if last_video_info.is_none_or(|last| last.elapsed() >= Duration::from_secs(2)) {
                    #[cfg(target_os = "macos")]
                    if windowed
                        && let Some(range) =
                            surface.as_ref().and_then(|surface| surface.match_range(&session))
                        && diagnostics
                    {
                        eprintln!(
                            "Range: {range} target={}/{}/{}",
                            session.string_or("target-prim", "?"),
                            session.string_or("target-trc", "?"),
                            session.string_or("target-peak", "?")
                        );
                    }
                    #[cfg(target_os = "macos")]
                    if diagnostics {
                        let counts = surface.as_ref().map(|surface| surface.counts());
                        eprintln!(
                            "Video: at={} layer={counts:?} hwdec={} vo-drops={} decoder-drops={} fps={}",
                            session.position_ms(),
                            session.string_or("hwdec-current", "no"),
                            session.string_or("frame-drop-count", "?"),
                            session.string_or("decoder-frame-drop-count", "?"),
                            session.string_or("estimated-vf-fps", "?")
                        );
                    }
                    // Query only the owning client thread and suppress unchanged watch updates.
                    let measured = video_diagnostics::VideoDiagnostics::read_mpv(|property| {
                        session.string_or(property, "")
                    });
                    let mut media = nuvio_core::player_media_info::mpv_media_info(|property| {
                        Some(session.string_or(property, "")).filter(|value| !value.is_empty())
                    });
                    let bitrate = media.video_bitrate.take();
                    output.send_if_modified(|out| {
                        let same = *out.media == media && out.video_bitrate == bitrate;
                        out.video_bitrate = bitrate;
                        if !same {
                            out.media = Arc::new(media);
                        }
                        if *out.video == measured {
                            return !same;
                        }
                        out.video = Arc::new(measured);
                        true
                    });
                    last_video_info = Some(Instant::now());
                }
                // A resize must wake the render thread even while paused. Never
                // hold a viewport or extent lock while asking libmpv to draw.
                let target = *viewport.borrow_and_update();
                let on_card = shared.load(Ordering::Acquire);
                if was_on_card != on_card {
                    was_on_card = on_card;
                    if !on_card {
                        // From here on GPUI fits the frames into the window.
                        resize_mode = None;
                        session.set_resize_mode(nuvio_core::ResizeMode::Fit);
                    }
                    output.send_modify(|out| {
                        out.shared = on_card;
                        out.surface = out.surface.filter(|_| on_card);
                    });
                }
                if windowed || on_card {
                    // libmpv fills the window. How it does that is its part, too.
                    if let Some(mode) = target.map(|target| target.mode())
                        && resize_mode.replace(mode) != Some(mode)
                    {
                        session.set_resize_mode(mode);
                    }
                }
                let extent = if windowed {
                    None
                } else if on_card && let Some(target) = target.filter(|_| display_size[0] > 0) {
                    Some(target.pixels())
                } else if visible_captions {
                    frame_extent_with_captions(display_size, target)
                } else {
                    frame_extent(display_size, target)
                }
                .unwrap_or([0; 2]);
                let changed = {
                    let mut previous = size.lock().unwrap();
                    let changed = *previous != Some(extent);
                    *previous = Some(extent);
                    changed
                };
                if changed {
                    let _ = wake.try_send(());
                }
                if refresh || last_update.elapsed() >= Duration::from_millis(250) {
                    let snapshot = Arc::new(session.snapshot());
                    if let Some(subtitles) = subtitles {
                        if last_loading.replace(snapshot.loading) != Some(snapshot.loading) {
                            subtitles.loading_changed(snapshot.loading);
                        }
                        let same = last_tracks.as_ref().is_some_and(|last| {
                            last.audio_tracks == snapshot.audio_tracks
                                && last.subtitle_tracks == snapshot.subtitle_tracks
                        });
                        if !same {
                            last_tracks = Some(snapshot.clone());
                            subtitles.tracks_changed(
                                &snapshot.audio_tracks,
                                &snapshot.subtitle_tracks,
                                snapshot.loading,
                            );
                        }
                    }
                    visible_captions = snapshot.subtitle_tracks.iter().any(|t| t.selected)
                        && session.flag_or("sub-visibility", true);
                    let ass = snapshot.subtitle_tracks.iter().any(|t| {
                        t.selected
                            && (t.codec.eq_ignore_ascii_case("ass") || t.codec.eq_ignore_ascii_case("ssa"))
                    });
                    if ass != ass_style {
                        ass_style = ass;
                        if let Some(prefs) = track_preferences.as_ref() {
                            prefs.style(&session, ass);
                        }
                    }

                    if !chapters.is_empty() && snapshot.duration_ms != chapter_duration {
                        chapter_duration = snapshot.duration_ms;
                        let intervals = chapter_skip_intervals(&chapters, chapter_duration);
                        output.send_if_modified(|out| {
                            if *out.skip_intervals == intervals {
                                return false;
                            }
                            out.skip_intervals = intervals.into();
                            true
                        });
                    }
                    output.send_if_modified(|out| {
                        if out.playback == snapshot {
                            return false;
                        }
                        if diagnostics && refresh {
                            eprintln!(
                                "position={} paused={} speed={} volume={:.0}%",
                                snapshot.position_ms,
                                snapshot.paused,
                                snapshot.speed,
                                snapshot.volume_level * 100.
                            );
                        }
                        out.playback = snapshot;
                        true
                    });
                    last_update = Instant::now();
                    refresh = false;
                }
            }
        })();
        *size.lock().unwrap() = None;
        let _ = wake.try_send(());
        if let Some(renderer) = renderer {
            renderer.join().map_err(|_| "The video thread stopped.")??;
        }
        if diagnostics {
            eprintln!("Renderer closed");
        }
        result
    });
    #[cfg(target_os = "macos")]
    if let Some(surface) = &surface {
        surface.detach();
        if diagnostics {
            let (drawn, skipped, depth) = surface.counts();
            eprintln!("Layer: drawn={drawn} skipped={skipped} depth={depth}");
        }
    }
    // Whatever else still knows the session finds it closed.
    let ending = Instant::now();
    let ended = session.terminate(Duration::from_secs(3));
    if diagnostics {
        eprintln!(
            "Session closed: {ended} after {} ms",
            ending.elapsed().as_millis()
        );
    }
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    if on_card {
        unsafe extern "C" {
            fn malloc_trim(pad: usize) -> std::ffi::c_int;
        }
        // The driver's threads spread what a video needs over most of the allocator's arenas, and each
        // keeps what it had.
        // SAFETY: glibc's own function for this, safe on any thread. It only gets a number.
        unsafe { malloc_trim(0) };
    }
    result
}

fn opaque_bgra(pixels: &mut [u8]) {
    for pixel in pixels.as_chunks_mut::<4>().0 {
        if cfg!(target_endian = "big") {
            pixel.reverse();
        }
        pixel[3] = 255;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restrict_sources_and_keep_credentials_out_of_window_text() {
        for bad in [
            "",
            "  ",
            "\0",
            "edl://foo",
            "memory://a",
            "//host/share",
            r"\\host\share",
            "file://host/a",
            "file:////host/share",
            "smb://host/share",
        ] {
            assert!(source(bad).is_err(), "{bad:?}");
        }
        let (file, title) = source("sample clip.mkv").unwrap();
        assert!(Path::new(&file).is_absolute());
        assert_eq!(title, "sample clip.mkv");
        let url = "https://example.invalid/video?token=private";
        assert_eq!(source(url).unwrap(), (url.into(), "Nuvio".into()));
    }

    #[test]
    fn atlas_pixels_have_blue_first_and_opaque_alpha() {
        let mut bytes = 0x7f123456_u32.to_ne_bytes();
        opaque_bgra(&mut bytes);
        assert_eq!(bytes, [0x56, 0x34, 0x12, 0xff]);
    }

    #[test]
    fn track_and_speed_navigation_wraps_and_handles_no_selection() {
        assert_eq!(step_index(None, 0, true), None);
        assert_eq!(step_index(None, 3, true), Some(0));
        assert_eq!(step_index(None, 3, false), Some(2));
        assert_eq!(step_index(Some(0), 3, false), Some(2));
        assert_eq!(step_index(Some(2), 3, true), Some(0));
        assert_eq!(step_index(Some(1), 3, false), Some(0));
    }

    fn wait_for(rx: &OutputReceiver, condition: impl Fn(&Output) -> bool) {
        let until = Instant::now() + Duration::from_secs(8);
        loop {
            let frame = rx.borrow().clone();
            assert!(frame.error.is_none(), "{:?}", frame.error);
            if condition(&frame) {
                return;
            }
            assert!(Instant::now() < until, "Playback timeout: {:?}", frame.playback);
            thread::sleep(Duration::from_millis(20));
        }
    }

    // Linux snapshot of this test process, after dropping the receiver's final
    // image. Allocator caches can retain memory, so a rise is not itself a leak.
    fn process_rss_bytes() -> Option<u64> {
        if !cfg!(target_os = "linux") {
            return None;
        }
        let status = std::fs::read_to_string("/proc/self/status").ok()?;
        status.lines().find_map(|line| {
            let value = line.strip_prefix("VmRSS:")?.split_whitespace().next()?;
            value.parse::<u64>().ok()?.checked_mul(1024)
        })
    }

    #[test]
    #[ignore = "offline timed fixture; run tools/profile-playback.py"]
    fn profile_portable_surface() {
        let path = std::env::var("NUVIO_TEST_PROFILE_CLIP").unwrap();
        let size: [u32; 2] = match std::env::var("NUVIO_TEST_PROFILE_SIZE").as_deref() {
            Ok("3840x2160") => [3840, 2160],
            Ok("1920x1080") => [1920, 1080],
            _ => panic!("unexpected fixture size"),
        };
        let cycles: usize = std::env::var("NUVIO_TEST_PROFILE_CYCLES")
            .unwrap()
            .parse()
            .unwrap();
        assert!((1..=5).contains(&cycles));
        let target = gpui::size(size[0].into(), size[1].into());
        for cycle in 1..=cycles {
            let start = Instant::now();
            let (commands, updates) = open(source(&path).unwrap().0).unwrap();
            commands.set_viewport(
                Viewport::new(size.map(|v| v as f32), 1., nuvio_core::ResizeMode::Fit).unwrap(),
            );
            let mut first = None;
            let mut last_image = None;
            let mut observed_images = Vec::new();
            loop {
                let (ended, next) = {
                    let output = updates.borrow();
                    assert!(output.error.is_none(), "{:?}", output.error);
                    (
                        output.playback.ended,
                        output.frame.as_ref().filter(|f| f.size(0) == target).cloned(),
                    )
                };
                if let Some(frame) = next
                    && last_image != Some(frame.id)
                {
                    first.get_or_insert_with(|| start.elapsed().as_millis());
                    last_image = Some(frame.id);
                    observed_images.push(Arc::downgrade(&frame));
                }
                if ended {
                    break;
                }
                assert!(
                    start.elapsed() < Duration::from_secs(40),
                    "fixture did not reach EOF"
                );
                thread::sleep(Duration::from_millis(5));
            }
            let played = start.elapsed().as_millis();
            drop(commands);
            let stop = Instant::now();
            while updates.has_changed().is_ok() {
                assert!(stop.elapsed() < Duration::from_secs(5), "renderer did not close");
                thread::sleep(Duration::from_millis(5));
            }
            drop(updates); // the last frame in the watch channel no longer has a receiver
            let observed = observed_images.len();
            assert!(
                observed_images.iter().all(|image| image.strong_count() == 0),
                "the released decoder retained an observed CPU image"
            );
            drop(observed_images);
            eprintln!("PROFILE_CLOSED_IMAGES cycle={cycle} observed={observed} retained=0");
            if let Some(bytes) = process_rss_bytes() {
                eprintln!("PROFILE_CLOSED_RSS cycle={cycle} bytes={bytes}");
            }
            assert!(observed > 1, "did not receive multiple full-sized frames");
            eprintln!(
                "PROFILE_CYCLE cycle={cycle} first_ms={} eof_ms={played} teardown_ms={} observed={observed}",
                first.unwrap(),
                stop.elapsed().as_millis()
            );
        }
    }

    #[test]
    #[ignore = "requires libmpv and generated local media from tools/test-playback.sh"]
    fn real_error_then_open_valid_source() {
        let clip = std::env::var("NUVIO_TEST_CLIP").unwrap();
        let missing = format!("{clip}.definitely-not-present");
        let (failed, updates) = open(source(&missing).unwrap().0).unwrap();
        let deadline = Instant::now() + Duration::from_secs(8);
        while updates.borrow().error.is_none() {
            assert!(
                Instant::now() < deadline,
                "missing media never produced a recoverable error"
            );
            thread::sleep(Duration::from_millis(10));
        }
        let message = updates.borrow().error.unwrap();
        assert!(!message.contains(&missing));
        assert_eq!(message, "Could not play this file or stream.");
        drop(failed);
        let (_next, valid) = open(source(&clip).unwrap().0).unwrap();
        wait_for(&valid, |o| o.frame.is_some() && o.playback.position_ms > 0);
    }

    #[test]
    #[ignore = "requires libmpv and generated local media from tools/test-playback.sh"]
    fn real_profile_uses_language_and_none_is_off() {
        let clip = std::env::var("NUVIO_TEST_CLIP").unwrap();
        for (language, secondary, use_forced, expected) in [
            ("en", Some("fr"), true, Some(("eng", false))),
            ("ja", Some("fr"), true, Some(("fra", false))),
            ("none", Some("fr"), true, None),
            ("forced", Some("fr"), false, Some(("fra", true))),
            ("fr", Some("en"), true, Some(("fra", true))),
            ("fr", Some("en"), false, Some(("fra", false))),
        ] {
            let cfg = PlayerInitConfig {
                source_url: source(&clip).unwrap().0,
                decoder_priority: nuvio_core::DecoderPriority::Software,
                ..Default::default()
            };
            let mut tracks =
                TrackPreferences::new("fr".into(), Some("en".into()), language.into(), secondary);
            tracks.use_forced = use_forced;
            let (connection, updates) = open_config_with_tracks(cfg, Some(tracks), None).unwrap();
            connection.set_viewport(Viewport::new([320., 180.], 1., nuvio_core::ResizeMode::Fit).unwrap());
            wait_for(&updates, |o| {
                o.playback
                    .audio_tracks
                    .iter()
                    .any(|t| t.selected && t.language == "fra")
                    && !o.playback.subtitle_tracks.is_empty()
                    && o.playback
                        .subtitle_tracks
                        .iter()
                        .find(|t| t.selected)
                        .map(|t| (t.language.as_str(), t.forced))
                        == expected
                    && o.playback.position_ms > 300
            });
            connection.tx.send(Command::Subtitle(1)).unwrap();
            wait_for(&updates, |o| {
                o.playback
                    .subtitle_tracks
                    .iter()
                    .any(|t| t.selected && t.id == "1")
            });
        }
    }

    #[test]
    #[ignore = "requires libmpv and generated local media from tools/test-playback.sh"]
    fn real_profile_strip_sdh_keeps_dialogue() {
        let clip = std::env::var("NUVIO_TEST_CLIP").unwrap();
        let db = Arc::new(nuvio_storage::Database::open_in_memory().unwrap());
        let data = crate::services::library::test_profile_data(db, 1).unwrap();
        let api = mpv_ffi::load_global(&mpv_ffi::library_candidates(
            mpv_ffi::libmpv_path_override().as_deref(),
            &[],
        ))
        .unwrap();
        let cfg = PlayerInitConfig {
            source_url: source(&clip).unwrap().0,
            ..Default::default()
        };
        let mut options = MpvOptionsProfile::default();
        options
            .extra_options
            .extend([("vo".into(), "null".into()), ("ao".into(), "null".into())]);
        for strip in [false, true] {
            data.set(crate::services::settings::SUBTITLE_STRIP_SDH, strip);
            let prefs = data.native_playback_settings().unwrap();
            let tracks = TrackPreferences::from_profile(prefs);
            let session = MpvSession::start(api, None, &cfg, &options).unwrap();
            tracks.style(&session, false);
            let until = Instant::now() + Duration::from_secs(8);
            let forced = loop {
                if let Some(track) = session.tracks("sub").into_iter().find(|t| t.forced) {
                    break track.id.parse().unwrap();
                }
                assert!(Instant::now() < until, "forced caption track never loaded");
                session.wait_event(0.05);
            };
            session.select_subtitle_track(forced);
            session.seek_to_ms(4_000);
            loop {
                let text = session.string_or("sub-text", "");
                if text.contains("Forced French fixture") {
                    assert_eq!(
                        text.contains("MUSIC"),
                        !strip,
                        "unexpected subtitle text {text:?}"
                    );
                    break;
                }
                assert!(Instant::now() < until, "dialogue did not reach libmpv sub-text");
                session.wait_event(0.05);
            }
        }
    }

    #[test]
    #[ignore = "requires libmpv and generated local media from tools/test-playback.sh"]
    fn real_profile_plain_subtitle_rendering_controls() {
        let clip = std::env::var("NUVIO_TEST_CLIP").unwrap();
        let db = Arc::new(nuvio_storage::Database::open_in_memory().unwrap());
        let data = crate::services::library::test_profile_data(db.clone(), 1).unwrap();
        let sibling = crate::services::library::test_profile_data(db, 2).unwrap();
        data.set(nuvio_core::subtitle_style::FONT_SIZE_SP_KEY, 28);
        data.set(nuvio_core::subtitle_style::BOLD_KEY, true);
        data.set(nuvio_core::subtitle_style::BOTTOM_OFFSET_KEY, 60);
        let prefs = data.native_playback_settings().unwrap();
        let unrelated = sibling.native_playback_settings().unwrap();
        assert_eq!(
            (
                unrelated.plain_subtitle_style.font_size_sp,
                unrelated.plain_subtitle_style.bold,
                unrelated.plain_subtitle_style.bottom_offset
            ),
            (18, false, 20)
        );
        assert_eq!(unrelated.ass_subtitle_style, prefs.ass_subtitle_style);
        let api = mpv_ffi::load_global(&mpv_ffi::library_candidates(
            mpv_ffi::libmpv_path_override().as_deref(),
            &[],
        ))
        .unwrap();
        let cfg = PlayerInitConfig {
            source_url: source(&clip).unwrap().0,
            ..Default::default()
        };
        let mut options = MpvOptionsProfile::default();
        options
            .extra_options
            .extend([("vo".into(), "null".into()), ("ao".into(), "null".into())]);
        let session = MpvSession::start(api, None, &cfg, &options).unwrap();
        let until = Instant::now() + Duration::from_secs(8);
        let plain_id = loop {
            let _event = session.wait_event(0.05);
            if let Some(track) = session
                .tracks("sub")
                .into_iter()
                .find(|t| t.codec == "subrip" && t.language == "eng" && !t.forced)
            {
                break track.id.parse().unwrap();
            }
            assert!(Instant::now() < until, "generated SRT track never loaded");
        };
        session.set_paused(true);
        session.select_subtitle_track(plain_id);
        session.seek_to_ms(4_000);
        let tracks = TrackPreferences::from_profile(prefs);
        tracks.style(&session, false);
        loop {
            let _event = session.wait_event(0.05);
            if session.string_or("sub-text", "").contains("Subtitle test") {
                break;
            }
            assert!(
                Instant::now() < until,
                "original subtitle dialogue did not reach libmpv"
            );
        }
        assert_eq!(session.f64_or("sub-font-size", -1.), 84.);
        assert!(session.flag_or("sub-bold", false));
        assert_eq!(session.f64_or("sub-pos", -1.), 70.);
    }

    #[test]
    #[ignore = "requires generated small/UHD video and local libmpv; tools/test-playback.sh"]
    fn real_decoder_stream_info_reports_small_and_uhd_software_samples() {
        use super::video_diagnostics::Decoder;
        for (root, expected) in [("NUVIO_TEST_CLIP", [480, 270]), ("NUVIO_TEST_UHD", [3840, 2160])] {
            let path = std::env::var(root).unwrap();
            let config = PlayerInitConfig {
                source_url: source(&path).unwrap().0,
                decoder_priority: nuvio_core::DecoderPriority::Software,
                ..Default::default()
            };
            let (connection, updates) = open_config(config).unwrap();
            wait_for(&updates, |o| {
                o.video.decoded_size == Some(expected)
                    && o.video.decoder == Decoder::Software
                    && o.video.pixel_format.as_deref() == Some("yuv420p")
                    && o.frame.is_some()
            });
            let snapshot = updates.borrow().video.clone();
            assert!(snapshot.codec.is_some());
            if let Some(expected_path) = std::env::var_os("NUVIO_TEST_EXPECT_LIBMPV") {
                let expected_path = Path::new(&expected_path);
                assert!(
                    expected_path.is_absolute(),
                    "expected an absolute test library path"
                );
                let api = mpv_ffi::global_api().expect("decoded frame without loaded libmpv");
                assert_eq!(
                    std::fs::canonicalize(api.path()).unwrap(),
                    std::fs::canonicalize(expected_path).unwrap(),
                    "decoder did not load the designated runner library"
                );
                println!("Verified libmpv client API {:?}", api.client_api_version());
            }
            drop(connection);
            drop(updates);
        }
    }

    #[test]
    #[ignore = "requires ffmpeg and libmpv; generates a local chaptered fixture"]
    fn real_media_chapter_skip() {
        let clip = std::env::var("NUVIO_TEST_CLIP").unwrap();
        let chapter_file = std::path::PathBuf::from(format!("{clip}.chapters.txt"));
        let target = std::path::PathBuf::from(format!("{clip}.chapters.mkv"));
        let _cleanup = TestFiles([chapter_file.clone(), target.clone()]);
        std::fs::write(
            &chapter_file,
            concat!(
                ";FFMETADATA1\n[CHAPTER]\nTIMEBASE=1/1000\nSTART=0\nEND=25000\ntitle=Opening\n",
                "[CHAPTER]\nTIMEBASE=1/1000\nSTART=25000\nEND=125000\ntitle=Episode\n"
            ),
        )
        .unwrap();
        assert!(
            std::process::Command::new("ffmpeg")
                .args([
                    "-y",
                    "-v",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    "color=c=red:size=64x64:rate=5",
                    "-i"
                ])
                .arg(&chapter_file)
                .args(["-map", "0:v", "-map_chapters", "1", "-t", "125", "-c:v", "mpeg4"])
                .arg(&target)
                .status()
                .unwrap()
                .success()
        );
        let (connection, updates) = open(source(target.to_str().unwrap()).unwrap().0).unwrap();
        connection.set_viewport(Viewport::new([320., 180.], 1., nuvio_core::ResizeMode::Fit).unwrap());
        wait_for(&updates, |o| {
            o.playback.position_ms > 200 && !o.skip_intervals.is_empty()
        });
        let output = updates.borrow().clone();
        let (segment, jump) = nuvio_player::skip_intro::active_skip_interval(
            &output.skip_intervals,
            output.playback.position_ms,
            output.playback.duration_ms,
        )
        .unwrap();
        assert_eq!(
            nuvio_player::skip_intro::skip_prompt_label(segment, jump),
            "Skip Intro"
        );
        assert_eq!(jump.target_ms, 25_000);
        connection.try_send(Command::SeekTo(jump.target_ms)).unwrap();
        wait_for(&updates, |o| o.playback.position_ms >= 25_000);
    }

    struct TestFiles<const N: usize>([std::path::PathBuf; N]);
    impl<const N: usize> Drop for TestFiles<N> {
        fn drop(&mut self) {
            for path in &self.0 {
                let _ = std::fs::remove_file(path);
            }
        }
    }

    #[test]
    #[ignore = "controlled real 4K CPU-render A/B; requires FFmpeg and libmpv"]
    fn real_uhd_unread_frame_backpressure() {
        use std::sync::atomic::Ordering;
        let temp = tempfile::tempdir().unwrap();
        let clip = temp.path().join("colors.mp4");
        assert!(
            std::process::Command::new("ffmpeg")
                .args([
                    "-y",
                    "-loglevel",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    "color=c=red:s=3840x2160:r=12:d=4,drawbox=x=1920:y=0:w=1920:h=2160:color=blue:t=fill",
                    "-c:v",
                    "mpeg4",
                    "-threads",
                    "2",
                ])
                .arg(&clip)
                .status()
                .unwrap()
                .success()
        );
        let run = |policy, label: &str| {
            let config = PlayerInitConfig {
                source_url: clip.to_str().unwrap().to_owned(),
                decoder_priority: nuvio_core::DecoderPriority::Software,
                ..Default::default()
            };
            let (commands, updates) = open_with_delivery(config, None, None, policy).unwrap();
            let uhd = gpui::size(3840_u32.into(), 2160_u32.into());
            commands.set_viewport(Viewport::new([3840., 2160.], 1., nuvio_core::ResizeMode::Fit).unwrap());
            wait_for(&updates, |out| {
                out.frame.as_ref().is_some_and(|frame| frame.size(0) == uhd)
            });
            let (first, first_position) = {
                let output = updates.borrow();
                (output.frame.as_ref().unwrap().id, output.playback.position_ms)
            };
            // Stop consuming images, not reading clock metadata. A continuing
            // playback clock with a stable prepared ID proves we're dropping
            // frame work, not just blocking the entire playback core.
            let wait_raw = |ready: &dyn Fn(&Output) -> bool| {
                let since = Instant::now();
                loop {
                    {
                        let out = updates.output.borrow();
                        assert!(out.error.is_none(), "{:?}", out.error);
                        if ready(&out) {
                            return;
                        }
                    }
                    assert!(since.elapsed() < Duration::from_secs(8), "stalled media");
                    thread::sleep(Duration::from_millis(10));
                }
            };
            wait_raw(&|out| {
                out.frame
                    .as_ref()
                    .is_some_and(|f| f.id != first && f.size(0) == uhd)
            });
            let unread = updates.output.borrow().frame.as_ref().unwrap().id;
            let prepared_before = updates.delivery.prepared.load(Ordering::Relaxed);
            let skipped_before = updates.delivery.skipped.load(Ordering::Relaxed);
            let since = Instant::now();
            wait_raw(&|out| out.playback.position_ms >= first_position + 1_500);
            let prepared = updates.delivery.prepared.load(Ordering::Relaxed) - prepared_before;
            let skipped = updates.delivery.skipped.load(Ordering::Relaxed) - skipped_before;
            let still_unread = updates.output.borrow().frame.as_ref().unwrap().id == unread;
            println!(
                "unread-{label}: prepared={prepared} skipped={skipped} wall-ms={}",
                since.elapsed().as_millis()
            );

            commands.try_send(Command::SetPaused(true)).unwrap();
            wait_raw(&|out| out.playback.paused);
            let paused_position = updates.output.borrow().playback.position_ms;
            commands.set_viewport(Viewport::new([640., 360.], 1., nuvio_core::ResizeMode::Fit).unwrap());
            // Acknowledging the unread UHD frame must not strand the smaller
            // target, even when mpv cannot issue a new playing-frame callback.
            wait_for(&updates, |out| {
                out.playback.paused
                    && out
                        .frame
                        .as_ref()
                        .is_some_and(|frame| frame.size(0) == gpui::size(640_u32.into(), 360_u32.into()))
            });
            let screen = updates.borrow().frame.clone().unwrap();
            let bytes = screen.as_bytes(0).unwrap();
            let red = &bytes[(180 * 640 + 160) * 4..][..4];
            let blue = &bytes[(180 * 640 + 480) * 4..][..4];
            assert!(red[2] > 170 && red[0] < 60 && red[3] == 255, "{red:?}");
            assert!(blue[0] > 170 && blue[2] < 60 && blue[3] == 255, "{blue:?}");
            assert!((updates.borrow().playback.position_ms - paused_position).abs() <= 150);
            let released = Arc::downgrade(&screen);
            drop(screen);
            drop(commands);
            let teardown = Instant::now();
            while updates.has_changed().is_ok() {
                assert!(
                    teardown.elapsed() < Duration::from_secs(8),
                    "decoder teardown timed out"
                );
                thread::sleep(Duration::from_millis(10));
            }
            drop(updates);
            assert!(
                released.upgrade().is_none(),
                "surface outlived its closed receiver"
            );
            (prepared, skipped, still_unread)
        };
        let eager = run(Policy::Eager, "eager");
        assert!(eager.0 >= 4 && eager.1 == 0 && !eager.2, "{eager:?}");
        for _ in 0..2 {
            let gated = run(Policy::Bounded, "bounded");
            assert!(gated.0 == 0 && gated.1 >= 4 && gated.2, "{gated:?}");
        }
    }

    #[test]
    #[ignore = "requires libmpv and the generated UHD clip from tools/test-playback.sh"]
    fn real_uhd_surface() {
        let clip = std::env::var("NUVIO_TEST_UHD").unwrap();
        let (connection, updates) = open(source(&clip).unwrap().0).unwrap();
        connection.set_viewport(Viewport::new([1920., 1080.], 2., nuvio_core::ResizeMode::Fit).unwrap());
        wait_for(&updates, |out| {
            out.frame.as_ref().is_some_and(|image| {
                image.size(0) == gpui::size(3840_u32.into(), 2160_u32.into())
                    && image
                        .as_bytes(0)
                        .is_some_and(|p| p.len() == 3840 * 2160 * 4 && p[2] > 170 && p[0] < 60 && p[3] == 255)
            })
        });
    }

    #[test]
    #[ignore = "requires libmpv and the generated clip from tools/test-playback.sh"]
    fn real_video_pause_seek_resume_and_close() {
        let clip = std::env::var("NUVIO_TEST_CLIP").unwrap();
        for _ in 0..2 {
            let (commands, updates) = open(source(&clip).unwrap().0).unwrap();
            wait_for(&updates, |out| {
                out.playback.position_ms > 100
                    && out.frame.as_ref().is_some_and(|frame| {
                        frame
                            .as_bytes(0)
                            .unwrap()
                            .as_chunks::<4>()
                            .0
                            .iter()
                            .any(|p| p[2] > 170 && p[0] < 60 && p[3] == 255)
                    })
            });
            commands.tx.send(Command::Toggle).unwrap();
            wait_for(&updates, |out| out.playback.paused);
            // Resize while paused, as when moving the same session into PiP.
            commands.set_viewport(Viewport::new([160., 90.], 1., nuvio_core::ResizeMode::Fit).unwrap());
            wait_for(&updates, |out| {
                out.frame
                    .as_ref()
                    .is_some_and(|im| im.size(0) == gpui::size(160_u32.into(), 90_u32.into()))
            });
            commands.set_viewport(Viewport::new([480., 270.], 1., nuvio_core::ResizeMode::Fit).unwrap());
            wait_for(&updates, |out| {
                out.frame
                    .as_ref()
                    .is_some_and(|im| im.size(0) == gpui::size(480_u32.into(), 270_u32.into()))
            });
            commands.tx.send(Command::Audio(1)).unwrap();
            commands.tx.send(Command::StepAudio(true)).unwrap();
            commands.tx.send(Command::Subtitle(1)).unwrap();
            wait_for(&updates, |out| {
                let state = &out.playback;
                state.audio_tracks.iter().any(|t| t.id == "2" && t.selected)
                    && state.subtitle_tracks.iter().any(|t| t.id == "1" && t.selected)
            });
            commands.tx.send(Command::ToggleSubtitleVisibility).unwrap();
            wait_for(&updates, |out| {
                out.subtitles_hidden
                    && out
                        .playback
                        .subtitle_tracks
                        .iter()
                        .any(|t| t.id == "1" && t.selected)
            });
            commands.tx.send(Command::ToggleSubtitleVisibility).unwrap();
            wait_for(&updates, |out| !out.subtitles_hidden);
            commands.tx.send(Command::SubtitleDelayBy(-100)).unwrap();
            wait_for(&updates, |out| out.subtitle_delay_ms == -100);
            commands.tx.send(Command::SubtitleDelayBy(100)).unwrap();
            wait_for(&updates, |out| out.subtitle_delay_ms == 0);
            commands.tx.send(Command::Subtitle(-1)).unwrap();
            wait_for(&updates, |out| {
                !out.playback.subtitle_tracks.iter().any(|t| t.selected)
            });
            commands.tx.send(Command::ToggleSubtitleVisibility).unwrap();
            wait_for(&updates, |out| {
                !out.subtitles_hidden
                    && out
                        .playback
                        .subtitle_tracks
                        .iter()
                        .any(|t| t.id == "1" && t.selected)
            });
            commands.tx.send(Command::Speed(2.)).unwrap();
            commands.tx.send(Command::Speed(0.25)).unwrap();
            wait_for(&updates, |out| out.playback.speed == 0.25);
            commands.tx.send(Command::SeekTo(5_000)).unwrap();
            wait_for(&updates, |out| {
                out.playback.paused && (out.playback.position_ms - 5_000).abs() < 200
            });
            commands.tx.send(Command::Speed(1.5)).unwrap();
            commands.tx.send(Command::Volume(0.42)).unwrap();
            commands.tx.send(Command::Toggle).unwrap();
            wait_for(&updates, |out| {
                !out.playback.paused
                    && out.playback.position_ms > 5_200
                    && out.playback.speed == 1.5
                    && (out.playback.volume_level - 0.42).abs() < 0.01
            });
            commands.tx.send(Command::Toggle).unwrap();
            wait_for(&updates, |out| out.playback.paused);
            drop(commands);
            let deadline = Instant::now() + Duration::from_secs(3);
            while updates.has_changed().is_ok() {
                assert!(
                    Instant::now() < deadline,
                    "Playback worker did not exit while paused"
                );
                thread::sleep(Duration::from_millis(10));
            }
        }
    }
}

#[cfg(test)]
mod mailbox_tests {
    use super::*;
    #[test]
    fn pressure_preserves_barriers_and_surfaces_capacity() {
        let (tx, rx) = mpsc::sync_channel(1);
        let (viewport, _) = watch::channel(None);
        let connection = Connection {
            tx,
            viewport,
            pending: Default::default(),
            captions: Default::default(),
            speed_hold: Default::default(),
            look: Default::default(),
        };
        connection.try_send(Command::Toggle).unwrap();
        for t in 0..100 {
            connection.try_send(Command::SeekTo(t)).unwrap()
        }
        connection.try_send(Command::Toggle).unwrap();
        connection.try_send(Command::SeekTo(120)).unwrap();
        assert!(matches!(rx.try_recv(), Ok(Command::Toggle)));
        {
            let p = connection.pending.lock().unwrap();
            assert_eq!(p.len(), 3);
            assert!(matches!(p[0], Command::SeekTo(99)));
            assert!(matches!(p[1], Command::Toggle));
            assert!(matches!(p[2], Command::SeekTo(120)))
        }
        for _ in 3..MAX_PENDING {
            connection.try_send(Command::Toggle).unwrap()
        }
        assert!(connection.try_send(Command::Toggle).is_err());
    }
}
