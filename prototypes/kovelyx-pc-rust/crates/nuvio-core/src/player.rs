//! Player contracts shared by the native player bridge and the UI shell.
//!
//! Mirrors the surface of NuvioDesktop's `NativePlayerBridge.kt` / `NativePlayerController.kt`
//! (`upstream/Dev` @ `3bc13a527`).

use serde::{Deserialize, Serialize};

/// Decoder preference. Numeric values match `decoderPriority` in `NativePlayerBridge.create`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DecoderPriority {
    /// Hardware decoding only (`vd-lavc-software-fallback=no`).
    HardwareOnly,
    /// Hardware decoding with software fallback.
    #[default]
    Auto,
    /// Software decoding only (`hwdec=no`).
    Software,
}

impl DecoderPriority {
    pub const fn as_i32(self) -> i32 {
        match self {
            Self::HardwareOnly => 0,
            Self::Auto => 1,
            Self::Software => 2,
        }
    }

    /// Converts the bridge's integer value; unknown values fall back to [`DecoderPriority::Auto`]
    /// exactly like `player_bridge.cpp`, which treats anything other than 0 and 2 as auto.
    pub const fn from_i32(value: i32) -> Self {
        match value {
            0 => Self::HardwareOnly,
            2 => Self::Software,
            _ => Self::Auto,
        }
    }
}

/// Video resize mode. Numeric values match `setResizeMode` in the native bridge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ResizeMode {
    #[default]
    Fit,
    Fill,
    Zoom,
    Stretch,
}

impl ResizeMode {
    pub const fn as_i32(self) -> i32 {
        match self {
            Self::Fit => 0,
            Self::Fill => 1,
            Self::Zoom => 2,
            Self::Stretch => 3,
        }
    }

    pub const fn from_i32(value: i32) -> Self {
        match value {
            1 => Self::Fill,
            2 => Self::Zoom,
            3 => Self::Stretch,
            _ => Self::Fit,
        }
    }

    /// Default English resize mode label.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Fit => "Fit",
            Self::Fill => "Fill",
            Self::Zoom => "Zoom",
            Self::Stretch => "Stretch",
        }
    }

    /// `PlayerResizeMode.name`: the value stored under `resize_mode` and synced.
    pub const fn storage_name(self) -> &'static str {
        match self {
            Self::Fit => "Fit",
            Self::Fill => "Fill",
            Self::Zoom => "Zoom",
            Self::Stretch => "Stretch",
        }
    }

    /// `PlayerResizeMode.valueOf(value)`; `None` for an unknown name (the caller falls back to Fit).
    pub fn from_storage_name(value: &str) -> Option<Self> {
        match value {
            "Fit" => Some(Self::Fit),
            "Fill" => Some(Self::Fill),
            "Zoom" => Some(Self::Zoom),
            "Stretch" => Some(Self::Stretch),
            _ => None,
        }
    }

    /// `PlayerResizeMode.supportedOnCurrentPlatform()` on desktop: Fill is not offered and Zoom
    /// takes its place.
    pub const fn supported_on_desktop(self) -> Self {
        match self {
            Self::Fill => Self::Zoom,
            other => other,
        }
    }

    /// `PlayerResizeMode.next()` on desktop: Fit → Zoom → Stretch → Fit.
    pub const fn next_on_desktop(self) -> Self {
        match self.supported_on_desktop() {
            Self::Fit => Self::Zoom,
            Self::Zoom => Self::Stretch,
            Self::Stretch => Self::Fit,
            Self::Fill => Self::Zoom,
        }
    }
}

/// One audio or subtitle track reported by libmpv.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MpvTrack {
    /// Logical index among tracks of the same type.
    pub index: i32,
    /// libmpv track id (as a string, like the native bridge).
    pub id: String,
    pub label: String,
    pub language: String,
    pub codec: String,
    pub selected: bool,
    pub forced: bool,
    #[serde(skip)]
    pub external: bool,
}

impl MpvTrack {
    /// The numeric libmpv track id, if valid.
    pub fn mpv_id(&self) -> Option<i64> {
        self.id.parse().ok()
    }
}

/// Subtitle rendering style (`applySubtitleStyle`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SubtitleStyle {
    /// `#AARRGGBB`.
    pub text_color: String,
    /// `#AARRGGBB`; a fully transparent background selects `outline-and-shadow` borders.
    pub background_color: String,
    /// `#AARRGGBB`.
    pub outline_color: String,
    pub outline_size: f64,
    pub bold: bool,
    /// libmpv `sub-font-size` (clamped to 18..=120).
    pub font_size: f64,
    /// libmpv `sub-pos` (clamped to 0..=150).
    pub sub_pos: i32,
    /// Render ASS/SSA with their own styles (`sub-ass-override=scale/no`) instead of forcing ours.
    pub use_libass: bool,
    /// Strip SDH annotations (`sub-filter-sdh`).
    pub strip_sdh: bool,
}

impl Default for SubtitleStyle {
    fn default() -> Self {
        Self {
            text_color: "#FFFFFFFF".into(),
            background_color: "#00000000".into(),
            outline_color: "#FF000000".into(),
            outline_size: 2.0,
            bold: false,
            font_size: 54.0,
            sub_pos: 90,
            use_libass: false,
            strip_sdh: false,
        }
    }
}

impl SubtitleStyle {
    pub const MIN_FONT_SIZE: f64 = 18.0;
    pub const MAX_FONT_SIZE: f64 = 120.0;
    pub const MAX_SUB_POS: i32 = 150;
    pub const MAX_OUTLINE_SIZE: f64 = 8.0;

    /// Applies the same clamps and colour defaults as `player_bridge.cpp`.
    pub fn normalized(&self) -> Self {
        let color = |value: &str, fallback: &str| {
            if value.trim().is_empty() {
                fallback.to_string()
            } else {
                value.to_string()
            }
        };
        Self {
            text_color: color(&self.text_color, "#FFFFFFFF"),
            background_color: color(&self.background_color, "#00000000"),
            outline_color: color(&self.outline_color, "#FF000000"),
            outline_size: clamp_f64(self.outline_size, 0.0, Self::MAX_OUTLINE_SIZE),
            bold: self.bold,
            font_size: clamp_f64(self.font_size, Self::MIN_FONT_SIZE, Self::MAX_FONT_SIZE),
            sub_pos: self.sub_pos.clamp(0, Self::MAX_SUB_POS),
            use_libass: self.use_libass,
            strip_sdh: self.strip_sdh,
        }
    }

    /// `sub-border-style` derived from the background colour (transparent → outline).
    pub fn border_style(&self) -> &'static str {
        if self.background_color.starts_with("#00") {
            "outline-and-shadow"
        } else {
            "background-box"
        }
    }
}

/// Font/shadow appearance (`setSubtitleAppearance`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SubtitleAppearance {
    pub font: String,
    /// Directory with user-imported fonts (`sub-fonts-dir`); empty keeps libmpv's default.
    pub fonts_dir: String,
    /// `#AARRGGBB`.
    pub shadow_color: String,
    pub shadow_offset: f64,
    pub shadow_blur: f64,
}

impl Default for SubtitleAppearance {
    fn default() -> Self {
        Self {
            font: "sans-serif".into(),
            fonts_dir: String::new(),
            shadow_color: "#00000000".into(),
            shadow_offset: 0.0,
            shadow_blur: 0.0,
        }
    }
}

/// Everything needed to start native playback (`NativePlayerBridge.create`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PlayerInitConfig {
    pub source_url: String,
    /// The sound of a source that comes apart from its picture, as trailers do.
    pub audio_url: Option<String>,
    /// The source is loaded later with `load_source` (a P2P torrent waiting on its local route),
    /// so `source_url` may be empty.
    pub deferred_source: bool,
    /// HTTP header lines (`Name: value`) forwarded through `http-header-fields`.
    pub header_lines: Vec<String>,
    /// libmpv `demuxer-lavf-o` value (ClearKey keys / extra lavf options). Never logged.
    pub lavf_options: Option<String>,
    pub play_when_ready: bool,
    pub initial_position_ms: i64,
    /// Resume by percentage (`initialProgressFraction`): without a position, mpv loads the file at
    /// `start=<percent>%` (`windows/player_bridge.cpp:1929-1938`).
    pub initial_progress_fraction: Option<f32>,
    pub decoder_priority: DecoderPriority,
    pub nvidia_rtx_super_resolution: bool,
    pub nvidia_rtx_hdr: bool,
    /// UNC roots whose files the player may open besides the SEC-05 allow-list: the app's data
    /// directory when folder redirection put it on a file server (fix review RSEC-01,
    /// [`crate::media_source::is_allowed_player_source_in`]).
    pub trusted_unc_roots: Vec<String>,
}

impl Default for PlayerInitConfig {
    fn default() -> Self {
        Self {
            source_url: String::new(),
            audio_url: None,
            deferred_source: false,
            header_lines: Vec::new(),
            lavf_options: None,
            play_when_ready: true,
            initial_position_ms: 0,
            initial_progress_fraction: None,
            decoder_priority: DecoderPriority::Auto,
            nvidia_rtx_super_resolution: false,
            nvidia_rtx_hdr: false,
            trusted_unc_roots: Vec::new(),
        }
    }
}

impl PlayerInitConfig {
    /// Validates the config before any native resource is created.
    pub fn validate(&self) -> Result<(), crate::PlayerError> {
        if self.source_url.trim().is_empty() && !self.deferred_source {
            return Err(crate::PlayerError::InvalidHost("source URL is empty".into()));
        }
        Ok(())
    }

    /// Builds clean `Name: value` header lines from pairs, dropping blank names or values
    /// (same rule as `Map<String, String>.toHeaderLines()` in `NativePlayerController.kt`).
    pub fn header_lines_from_pairs<'a>(pairs: impl IntoIterator<Item = (&'a str, &'a str)>) -> Vec<String> {
        pairs
            .into_iter()
            .filter_map(|(key, value)| {
                let key = key.trim();
                let value = value.trim();
                (!key.is_empty() && !value.is_empty()).then(|| format!("{key}: {value}"))
            })
            .collect()
    }

    /// Initial position in seconds, or `None` when playback starts at the beginning.
    pub fn start_seconds(&self) -> Option<f64> {
        (self.initial_position_ms > 0).then(|| self.initial_position_ms as f64 / 1000.0)
    }

    /// The percentage mpv starts at (`resumeStartFraction`), only without a start position.
    pub fn start_fraction(&self) -> Option<f32> {
        resume_start_fraction(self.initial_progress_fraction, self.initial_position_ms)
    }
}

/// `resumeStartFraction` (`PlayerPercentResume.kt:35-36`): the fraction a player loads at, only
/// without a start position and strictly between 0 and 1.
pub fn resume_start_fraction(fraction: Option<f32>, start_position_ms: i64) -> Option<f32> {
    fraction.filter(|fraction| start_position_ms <= 0 && *fraction > 0.0 && *fraction < 1.0)
}

/// How far from the duration an engine may stop at the real end of a file.
pub const PLAYBACK_END_TOLERANCE_MS: i64 = 5_000;

/// Where a playback got to when its file ends (REV-05): the last position it played. A later seek that
/// never played counts when it went back, or onto the last seconds, which can end before a position is
/// read there. One that went forward on a dead link does not, however often it is tried.
pub fn reached_position_ms(played_ms: i64, seek_target_ms: Option<i64>, duration_ms: i64) -> i64 {
    match seek_target_ms {
        Some(target) if duration_ms - target > PLAYBACK_END_TOLERANCE_MS => target.min(played_ms),
        Some(target) => target,
        None => played_ms,
    }
}

/// Point-in-time playback state read from libmpv.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PlayerPlaybackSnapshot {
    pub duration_ms: i64,
    /// At an end, where the playback got to: an engine that cannot read on also reports the end, with
    /// the duration as its position (REV-05).
    pub position_ms: i64,
    pub buffered_position_ms: i64,
    /// 0.0..=2.0 (200 %).
    pub volume_level: f64,
    pub paused: bool,
    pub loading: bool,
    pub ended: bool,
    /// The file has played at some point since it opened. One that has not is never watched,
    /// wherever it would have started.
    pub has_played: bool,
    /// Until the last seek shows a frame, where the playback has got to without it: a dead link may
    /// never show one, and `position_ms` is the target meanwhile.
    pub unlanded_seek_from_ms: Option<i64>,
    pub speed: f32,
    pub audio_tracks: Vec<MpvTrack>,
    pub subtitle_tracks: Vec<MpvTrack>,
}

impl Default for PlayerPlaybackSnapshot {
    fn default() -> Self {
        Self {
            duration_ms: 0,
            position_ms: 0,
            buffered_position_ms: 0,
            volume_level: 1.0,
            paused: true,
            loading: true,
            ended: false,
            has_played: false,
            unlanded_seek_from_ms: None,
            speed: 1.0,
            audio_tracks: Vec::new(),
            subtitle_tracks: Vec::new(),
        }
    }
}

impl PlayerPlaybackSnapshot {
    pub fn is_playing(&self) -> bool {
        !self.paused && !self.loading && !self.ended
    }

    /// The position to store and to report: what was played, never a place only sought.
    pub fn reached_ms(&self) -> i64 {
        self.unlanded_seek_from_ms.unwrap_or(self.position_ms)
    }
}

/// Events delivered by the native player to the shell.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum PlayerEvent {
    /// A named native event such as `mpvEndFileError`.
    Control { name: String, value: f64 },
    /// A libmpv log line (`info` level and above).
    Log {
        prefix: String,
        level: i32,
        text: String,
    },
    /// Emitted by the polling thread whenever paused/loading/ended changes.
    PlaybackState {
        paused: bool,
        loading: bool,
        ended: bool,
    },
    /// Emitted by the polling thread whenever the audio/subtitle track lists or their
    /// selection change, so the shell can rebuild selection menus (e.g. the subtitle modal).
    #[serde(rename_all = "camelCase")]
    TracksChanged {
        audio_tracks: Vec<MpvTrack>,
        subtitle_tracks: Vec<MpvTrack>,
    },
}

impl PlayerEvent {
    pub fn control(name: impl Into<String>, value: f64) -> Self {
        Self::Control {
            name: name.into(),
            value,
        }
    }

    /// The control event name, if this is a control event.
    pub fn control_name(&self) -> Option<&str> {
        match self {
            Self::Control { name, .. } => Some(name),
            _ => None,
        }
    }
}

/// Playback errors reported by the libmpv session.
pub mod events {
    pub const MPV_END_FILE_ERROR: &str = "mpvEndFileError";
    pub const MPV_END_FILE_AUDIO_ERROR: &str = "mpvEndFileAudioError";
}

fn clamp_f64(value: f64, min: f64, max: f64) -> f64 {
    if value.is_nan() {
        min
    } else {
        value.clamp(min, max)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decoder_priority_round_trips_bridge_values() {
        for priority in [
            DecoderPriority::HardwareOnly,
            DecoderPriority::Auto,
            DecoderPriority::Software,
        ] {
            assert_eq!(DecoderPriority::from_i32(priority.as_i32()), priority);
        }
        assert_eq!(DecoderPriority::from_i32(7), DecoderPriority::Auto);
        assert_eq!(DecoderPriority::from_i32(-1), DecoderPriority::Auto);
    }

    #[test]
    fn resize_mode_round_trips_bridge_values() {
        for mode in [
            ResizeMode::Fit,
            ResizeMode::Fill,
            ResizeMode::Zoom,
            ResizeMode::Stretch,
        ] {
            assert_eq!(ResizeMode::from_i32(mode.as_i32()), mode);
        }
        assert_eq!(ResizeMode::from_i32(99), ResizeMode::Fit);
    }

    #[test]
    fn desktop_resize_mode_replaces_fill_with_zoom_and_cycles() {
        assert_eq!(ResizeMode::Fill.supported_on_desktop(), ResizeMode::Zoom);
        assert_eq!(ResizeMode::Fit.supported_on_desktop(), ResizeMode::Fit);
        assert_eq!(ResizeMode::Zoom.supported_on_desktop(), ResizeMode::Zoom);
        assert_eq!(ResizeMode::Stretch.supported_on_desktop(), ResizeMode::Stretch);
        assert_eq!(ResizeMode::Fit.next_on_desktop(), ResizeMode::Zoom);
        // `supportedOnCurrentPlatform()` maps Fill to Zoom first, so `next()` takes Zoom's arm.
        assert_eq!(ResizeMode::Fill.next_on_desktop(), ResizeMode::Stretch);
        assert_eq!(ResizeMode::Zoom.next_on_desktop(), ResizeMode::Stretch);
        assert_eq!(ResizeMode::Stretch.next_on_desktop(), ResizeMode::Fit);
    }

    #[test]
    fn init_config_deserializes_from_camel_case_with_defaults() {
        let config: PlayerInitConfig = serde_json::from_str(
            r#"{"sourceUrl":"https://example.invalid/video.mkv","decoderPriority":"software","nvidiaRtxHdr":true}"#,
        )
        .unwrap();
        assert_eq!(config.source_url, "https://example.invalid/video.mkv");
        assert_eq!(config.decoder_priority, DecoderPriority::Software);
        assert!(config.nvidia_rtx_hdr);
        assert!(!config.nvidia_rtx_super_resolution);
        assert!(config.play_when_ready);
        assert!(config.header_lines.is_empty());
    }

    #[test]
    fn init_config_requires_a_source_unless_deferred() {
        let mut config = PlayerInitConfig::default();
        assert!(config.validate().is_err());
        config.source_url = "C:/video.mkv".into();
        assert!(config.validate().is_ok());
        config.source_url.clear();
        assert!(config.validate().is_err());
        config.deferred_source = true;
        assert!(config.validate().is_ok());
    }

    #[test]
    fn header_lines_drop_blank_entries() {
        let lines = PlayerInitConfig::header_lines_from_pairs([
            (" User-Agent ", " Nuvio "),
            ("", "x"),
            ("Referer", "  "),
        ]);
        assert_eq!(lines, vec!["User-Agent: Nuvio".to_string()]);
    }

    #[test]
    fn start_seconds_only_for_positive_positions() {
        let mut config = PlayerInitConfig::default();
        assert_eq!(config.start_seconds(), None);
        config.initial_position_ms = 90_500;
        assert_eq!(config.start_seconds(), Some(90.5));
    }

    /// `resumeStartFraction`: a fraction only without a position, and only inside (0, 1).
    #[test]
    fn start_fraction_only_without_a_position() {
        let mut config = PlayerInitConfig {
            initial_progress_fraction: Some(0.4),
            ..PlayerInitConfig::default()
        };
        assert_eq!(config.start_fraction(), Some(0.4));
        config.initial_position_ms = 1_000;
        assert_eq!(config.start_fraction(), None);
        assert_eq!(resume_start_fraction(Some(0.0), 0), None);
        assert_eq!(resume_start_fraction(Some(1.0), 0), None);
        assert_eq!(resume_start_fraction(None, 0), None);
    }

    #[test]
    fn subtitle_style_normalization_matches_bridge_clamps() {
        let style = SubtitleStyle {
            text_color: String::new(),
            background_color: " ".into(),
            outline_color: String::new(),
            outline_size: 12.0,
            font_size: 4.0,
            sub_pos: 400,
            ..SubtitleStyle::default()
        }
        .normalized();
        assert_eq!(style.text_color, "#FFFFFFFF");
        assert_eq!(style.background_color, "#00000000");
        assert_eq!(style.outline_color, "#FF000000");
        assert_eq!(style.outline_size, 8.0);
        assert_eq!(style.font_size, 18.0);
        assert_eq!(style.sub_pos, 150);
        assert_eq!(style.border_style(), "outline-and-shadow");
        let boxed = SubtitleStyle {
            background_color: "#80000000".into(),
            ..SubtitleStyle::default()
        };
        assert_eq!(boxed.border_style(), "background-box");
    }

    #[test]
    fn track_serializes_with_controls_js_keys() {
        let track = MpvTrack {
            index: 0,
            id: "2".into(),
            label: "English (5.1, E-AC-3)".into(),
            language: "eng".into(),
            codec: "eac3".into(),
            selected: true,
            forced: false,
            external: false,
        };
        let json = serde_json::to_value(&track).unwrap();
        assert_eq!(json["id"], "2");
        assert_eq!(json["selected"], true);
        assert_eq!(track.mpv_id(), Some(2));
    }

    #[test]
    fn player_event_serializes_with_type_tag() {
        let json = serde_json::to_value(PlayerEvent::control("back", 0.0)).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"type": "control", "name": "back", "value": 0.0})
        );
        let state = serde_json::to_value(PlayerEvent::PlaybackState {
            paused: false,
            loading: true,
            ended: false,
        })
        .unwrap();
        assert_eq!(state["type"], "playbackState");
        let tracks = serde_json::to_value(PlayerEvent::TracksChanged {
            audio_tracks: vec![MpvTrack::default()],
            subtitle_tracks: Vec::new(),
        })
        .unwrap();
        assert_eq!(tracks["type"], "tracksChanged");
        assert_eq!(tracks["audioTracks"].as_array().map(Vec::len), Some(1));
        assert_eq!(tracks["subtitleTracks"], serde_json::json!([]));
    }

    #[test]
    fn snapshot_playing_requires_ready_unpaused_not_ended() {
        let mut snapshot = PlayerPlaybackSnapshot::default();
        assert!(!snapshot.is_playing());
        snapshot.paused = false;
        snapshot.loading = false;
        assert!(snapshot.is_playing());
        snapshot.ended = true;
        assert!(!snapshot.is_playing());
    }
}
