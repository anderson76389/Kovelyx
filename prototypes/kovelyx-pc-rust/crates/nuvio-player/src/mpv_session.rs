//! Platform-neutral libmpv session: options, playback state, tracks, subtitles, RTX filters.
//!
//! Ported from `WindowsMpvWebPlayer` in `windows/player_bridge.cpp` (`upstream/Dev` @
//! `3bc13a527`). Native hosts provide a window ID or a libmpv rendering surface, and the
//! overlay. Playback state is shared between both embedding methods.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::{Duration, Instant};

use nuvio_core::media_source::is_allowed_player_source_in;
use nuvio_core::player::events;
use nuvio_core::{
    DecoderPriority, MpvTrack, PLAYBACK_END_TOLERANCE_MS, PlayerError, PlayerEvent, PlayerInitConfig,
    PlayerPlaybackSnapshot, ResizeMode, SubtitleAppearance, SubtitleStyle, reached_position_ms,
};

use crate::mpv_ffi::{
    MPV_END_FILE_REASON_ERROR, MPV_ERROR_LOADING_FAILED, MPV_FORMAT_NONE, MPV_LOG_LEVEL_ERROR, MpvApi,
    MpvEvent, MpvHandle, MpvRenderContext,
};
use crate::tracks::format_track_title;

/// Maximum volume in percent (`volume-max`).
pub const MAX_VOLUME_PERCENT: f64 = 200.0;
/// Demuxer forward cache, as in NuvioDesktop's `player_bridge.cpp`. libmpv grows the cache on
/// demand, but its read-ahead is effectively unbounded in time, so long streams fill this cap.
pub const DEMUXER_MAX_BYTES: &str = "150MiB";
/// Demuxer back cache (already played data), as in NuvioDesktop's `player_bridge.cpp`.
pub const DEMUXER_MAX_BACK_BYTES: &str = "50MiB";
/// Reconnect policy for network streams (same as NuvioDesktop).
pub const STREAM_LAVF_OPTIONS: &str = "reconnect=1,reconnect_on_network_error=1,reconnect_on_http_error=%23%408,429,500,502,503,504,reconnect_delay_max=15";

const OBSERVED_PROPERTIES: [&str; 6] = [
    "pause",
    "paused-for-cache",
    "eof-reached",
    "core-idle",
    "track-list/count",
    "current-tracks/sub/codec",
];

/// Host-dependent inputs for [`build_mpv_options`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MpvOptionsProfile {
    /// The GPU shares memory with the CPU (iGPU): use mpv's `fast` profile.
    pub unified_memory_gpu: bool,
    /// Directory for `gpu-shader-cache-dir` (inside the isolated `Kovelyx-Essai` cache).
    pub shader_cache_dir: Option<String>,
    /// D3D11 is available (Windows): required for RTX Video filters.
    pub d3d11_available: bool,
    /// Extra `name=value` options applied last (overrides; e.g. `vo=null` for headless runs).
    pub extra_options: Vec<(String, String)>,
}

/// Builds the libmpv options applied before `mpv_initialize`, in order.
pub fn build_mpv_options(cfg: &PlayerInitConfig, profile: &MpvOptionsProfile) -> Vec<(&'static str, String)> {
    let rtx_super_resolution = cfg.nvidia_rtx_super_resolution && profile.d3d11_available;
    let rtx_hdr = cfg.nvidia_rtx_hdr && profile.d3d11_available;
    let rtx_video = rtx_super_resolution || rtx_hdr;
    let fast_profile = !rtx_video && profile.unified_memory_gpu;

    let mut options: Vec<(&'static str, String)> = vec![
        ("config", "no".into()),
        // SEC-05 (deliberate deviation; upstream only disables these in its helper players,
        // `LibmpvSpotReader.kt:130-131`): no youtube-dl hook and no user scripts.
        ("ytdl", "no".into()),
        ("load-scripts", "no".into()),
        ("osc", "no".into()),
        ("input-default-bindings", "yes".into()),
        ("input-vo-keyboard", "no".into()),
        ("keep-open", "yes".into()),
        ("sub-ass-override", "no".into()),
        ("stop-playback-on-init-failure", "no".into()),
        ("volume-max", "200".into()),
        ("vo", "gpu-next,gpu,".into()),
    ];
    let hwdec = match (cfg.decoder_priority, rtx_video) {
        (DecoderPriority::Software, _) => "no",
        (_, true) => "d3d11va",
        (_, false) => "auto",
    };
    if rtx_video {
        options.push(("gpu-api", "d3d11".into()));
        options.push(("hwdec", hwdec.into()));
        options.push(("d3d11-adapter", "NVIDIA".into()));
    } else {
        options.push(("gpu-api", "auto".into()));
        options.push(("hwdec", hwdec.into()));
    }
    options.push(("hwdec-codecs", "all".into()));
    let video_filter = rtx_video_filter(rtx_super_resolution, rtx_hdr, false);
    if !video_filter.is_empty() {
        options.push(("vf", video_filter.into()));
    }
    options.push(("target-colorspace-hint", "yes".into()));
    let software_fallback = match cfg.decoder_priority {
        DecoderPriority::HardwareOnly => "no",
        DecoderPriority::Auto | DecoderPriority::Software => "yes",
    };
    options.push(("vd-lavc-software-fallback", software_fallback.into()));
    options.push(("vd-lavc-threads", "4".into()));
    options.push(("tone-mapping", "bt.2390".into()));
    options.push(("dither-depth", "auto".into()));
    if fast_profile {
        options.push(("profile", "fast".into()));
    } else {
        options.push(("deband", "yes".into()));
        options.push(("scale", "spline36".into()));
        options.push(("cscale", "spline36".into()));
    }
    options.push(("demuxer-max-bytes", DEMUXER_MAX_BYTES.into()));
    options.push(("demuxer-max-back-bytes", DEMUXER_MAX_BACK_BYTES.into()));
    options.push(("demuxer-seekable-cache", "yes".into()));
    options.push(("stream-lavf-o", STREAM_LAVF_OPTIONS.into()));
    if let Some(dir) = profile.shader_cache_dir.as_ref().filter(|dir| !dir.is_empty()) {
        options.push(("gpu-shader-cache-dir", dir.clone()));
    }
    if !cfg.header_lines.is_empty() {
        options.push(("http-header-fields", escape_header_lines(&cfg.header_lines)));
    }
    if let Some(lavf) = cfg.lavf_options.as_ref().filter(|value| !value.is_empty()) {
        options.push(("demuxer-lavf-o", lavf.clone()));
    }
    options
}

/// All options for a session: [`build_mpv_options`] followed by the profile's overrides.
pub fn session_options(cfg: &PlayerInitConfig, profile: &MpvOptionsProfile) -> Vec<(String, String)> {
    build_mpv_options(cfg, profile)
        .into_iter()
        .map(|(name, value)| (name.to_string(), value))
        .chain(profile.extra_options.iter().cloned())
        .collect()
}

/// Joins header lines for `http-header-fields`, escaping `\` and `,` in each line.
pub fn escape_header_lines(lines: &[String]) -> String {
    let mut out = String::new();
    for (index, line) in lines.iter().filter(|line| !line.is_empty()).enumerate() {
        if index > 0 {
            out.push(',');
        }
        for ch in line.chars() {
            if ch == '\\' || ch == ',' {
                out.push('\\');
            }
            out.push(ch);
        }
    }
    out
}

/// `clearKeyLavfOptions` (`ClearKeyLavfOptions.kt`): libmpv's `demuxer-lavf-o` value for
/// ClearKey `kid:key,kid:key` hex pairs. Secrets: never log the result.
pub fn clear_key_lavf_options(clear_keys: &str) -> String {
    let pairs: Vec<&str> = clear_keys.split(',').collect();
    let keys = pairs
        .iter()
        .map(|pair| pair.replace(':', "="))
        .collect::<Vec<_>>()
        .join(":");
    let segment_options = format!("decryption_keys={}", keys.replace('=', "\\=").replace(':', "\\:"));
    let quoted = |value: &str| format!("%{}%{}", value.encode_utf16().count(), value);
    let single_key = if pairs.len() == 1 {
        let key = pairs[0].split_once(':').map(|(_, key)| key).unwrap_or(pairs[0]);
        format!(",cenc_decryption_key={key},decryption_key={key}")
    } else {
        String::new()
    };
    format!(
        "cenc_decryption_keys={},decryption_keys={},seg_format_options={}{}",
        quoted(&keys),
        quoted(&keys),
        quoted(&segment_options),
        single_key
    )
}

/// NVIDIA RTX Video `vf` chain (`rtxVideoFilter`). RTX HDR only applies to SDR sources.
pub fn rtx_video_filter(super_resolution: bool, rtx_hdr: bool, source_is_sdr: bool) -> &'static str {
    let hdr = rtx_hdr && source_is_sdr;
    match (super_resolution, hdr) {
        (true, true) => {
            "d3d11vpp=scale=2:scaling-mode=nvidia:format=x2bgr10:nvidia-true-hdr,format=x2bgr10:transfer=pq:primaries=bt.2020"
        }
        (true, false) => "d3d11vpp=scale=2:scaling-mode=nvidia",
        (false, true) => {
            "d3d11vpp=format=x2bgr10:nvidia-true-hdr,format=x2bgr10:transfer=pq:primaries=bt.2020"
        }
        (false, false) => "",
    }
}

/// `loadfile` arguments, with `start=` when resuming: seconds for a position, else the percentage
/// (`start=%.3f` / `start=%.4f%%`, `windows/player_bridge.cpp:1929-1938`).
pub fn loadfile_args(
    source_url: &str,
    start_seconds: Option<f64>,
    start_fraction: Option<f32>,
) -> Vec<String> {
    loadfile_args_for_version(source_url, start_seconds, start_fraction, true)
}

/// [`loadfile_args`] for a libmpv whose `loadfile` takes the playlist insertion index
/// (`has_index`, mpv 0.38+) or not (older system libmpv on Linux).
fn loadfile_args_for_version(
    source_url: &str,
    start_seconds: Option<f64>,
    start_fraction: Option<f32>,
    has_index: bool,
) -> Vec<String> {
    let mut args = vec!["loadfile".to_string(), source_url.to_string()];
    let start = match start_seconds.filter(|start| *start > 0.0) {
        Some(start) => Some(format!("start={start:.3}")),
        None => start_fraction
            .filter(|fraction| *fraction > 0.0 && *fraction < 1.0)
            .map(|fraction| format!("start={:.4}%", f64::from(fraction) * 100.0)),
    };
    if let Some(start) = start {
        args.push("replace".into());
        if has_index {
            args.push("-1".into());
        }
        args.push(start);
    }
    args
}

/// The same with sound from another address (`NativeMpvSurfacePlayer.loadCommand`). Its length in
/// bytes comes before it, so that nothing in it is taken for the next option.
fn with_sound(mut args: Vec<String>, audio_url: &str, has_index: bool) -> Vec<String> {
    let sound = format!("audio-files-append=%{}%{audio_url}", audio_url.len());
    if args.len() > 2 {
        let options = args.last_mut().expect("the options come last");
        options.push(',');
        options.push_str(&sound);
        return args;
    }
    args.push("replace".into());
    if has_index {
        args.push("-1".into());
    }
    args.push(sound);
    args
}

// Ubuntu 24.04 still ships mpv 0.37. The playlist insertion index moved the per-file
// options argument one place to the right in 0.38, independently of the libmpv ABI.
#[cfg(target_os = "linux")]
fn loadfile_has_index(version: &str) -> bool {
    let version = version
        .trim()
        .trim_start_matches("mpv")
        .trim()
        .trim_start_matches('v');
    let mut parts = version.split('.');
    !matches!(
        (
            parts.next(),
            parts.next().and_then(|part| part.parse::<u32>().ok())
        ),
        (Some("0"), Some(0..38))
    )
}

fn load_file(
    handle: &MpvHandle,
    source: &str,
    start: Option<f64>,
    start_fraction: Option<f32>,
    audio_url: Option<&str>,
) -> Result<(), PlayerError> {
    #[cfg(target_os = "linux")]
    let has_index = {
        let options = start.is_some_and(|value| value > 0.0)
            || start_fraction.is_some_and(|fraction| fraction > 0.0 && fraction < 1.0)
            || audio_url.is_some();
        !options
            || handle
                .get_string("mpv-version")
                .is_none_or(|s| loadfile_has_index(&s))
    };
    #[cfg(not(target_os = "linux"))]
    let has_index = true;
    let mut args = loadfile_args_for_version(source, start, start_fraction, has_index);
    if let Some(audio_url) = audio_url {
        args = with_sound(args, audio_url, has_index);
    }
    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    handle.check("mpv loadfile", handle.command(&arg_refs))
}

/// `keepaspect`, `panscan`, `video-unscaled` for a resize mode (`setResizeMode`).
pub fn resize_mode_properties(mode: ResizeMode) -> [(&'static str, &'static str); 3] {
    match mode {
        ResizeMode::Fill | ResizeMode::Zoom => [
            ("keepaspect", "yes"),
            ("panscan", "1.0"),
            ("video-unscaled", "no"),
        ],
        ResizeMode::Stretch => [("keepaspect", "no"), ("panscan", "0.0"), ("video-unscaled", "no")],
        ResizeMode::Fit => [
            ("keepaspect", "yes"),
            ("panscan", "0.0"),
            ("video-unscaled", "no"),
        ],
    }
}

/// Seconds of media buffered ahead of the playhead (`cacheAheadSeconds`). While a resumed
/// stream is still before its start offset, the offset is used as the effective position.
pub fn cache_ahead_seconds(
    raw_position: f64,
    initial_start: f64,
    cache_time: Option<f64>,
    cache_duration: Option<f64>,
) -> f64 {
    let raw_position = if raw_position.is_finite() {
        raw_position.max(0.0)
    } else {
        0.0
    };
    let effective = if initial_start > 0.0 && raw_position + 5.0 < initial_start {
        initial_start
    } else {
        raw_position
    };
    if let Some(cache_time) = cache_time.filter(|time| time.is_finite() && *time > 0.0) {
        if cache_time >= effective - 5.0 {
            return (cache_time - effective).max(0.0);
        }
        return (cache_time - raw_position).max(0.0);
    }
    cache_duration
        .filter(|duration| duration.is_finite() && *duration > 0.0)
        .unwrap_or(0.0)
}

/// Loading heuristic from `isLoading()` in the native bridge.
pub fn compute_is_loading(
    paused: bool,
    ended: bool,
    core_idle: bool,
    paused_for_cache: bool,
    duration: f64,
    track_count: i64,
) -> bool {
    let file_ready = duration > 0.0 || track_count > 0;
    !file_ready || (core_idle && !paused && !ended) || paused_for_cache
}

/// How long a seek may take to reach mpv's playback loop: until then mpv can still show the old
/// position.
const SEEK_SETTLE: Duration = Duration::from_secs(1);

/// How near the duration mpv's position is the end itself.
const VERY_END_MS: i64 = 500;

/// Where a file has played, to tell its real end from a read that failed for good (REV-05). mpv
/// reports the end of the file for both, and after a seek that never landed it gives the duration as
/// the position.
#[derive(Debug, Default)]
struct PlayedPosition {
    has_played: bool,
    /// The last position played, or the start of a file that has not played yet.
    position_ms: i64,
    /// The last seek, until it shows a frame.
    seek: Option<(i64, Instant)>,
}

impl PlayedPosition {
    fn starting_at(position_ms: i64) -> Self {
        Self {
            position_ms,
            ..Self::default()
        }
    }

    fn seek_to(&mut self, target_ms: i64, now: Instant) {
        self.seek = Some((target_ms, now));
        if !self.has_played {
            // It only moves the start.
            self.position_ms = target_ms;
        }
    }

    /// A frame is on screen at `position_ms`. Right after a seek that can still be the old place.
    fn showing_at(&mut self, position_ms: i64, now: Instant) {
        if let Some((target, at)) = self.seek {
            let is_old_place = (position_ms - self.position_ms).abs() < (position_ms - target).abs();
            if is_old_place && now.duration_since(at) < SEEK_SETTLE {
                return;
            }
        }
        self.seek = None;
        self.position_ms = position_ms;
    }

    /// Where the playback has got to while the last seek has shown nothing.
    fn unlanded_seek_from_ms(&self) -> Option<i64> {
        self.seek.map(|(target, _)| target.min(self.position_ms))
    }

    /// The position of a file that reports its end: the reported one only near the real end.
    fn end_position_ms(&self, reported_ms: i64, duration_ms: i64) -> i64 {
        let target = self.seek.map(|(target, _)| target);
        let reached = reached_position_ms(self.position_ms, target, duration_ms);
        if duration_ms - reached <= PLAYBACK_END_TOLERANCE_MS {
            reported_ms
        } else {
            reached
        }
    }
}

/// ASS/SSA override decision (`syncSubtitleTrackOverrideLocked`).
#[derive(Debug, Clone, PartialEq)]
pub struct AssOverride {
    pub mode: &'static str,
    pub style_override: &'static str,
    pub scale: f64,
    pub position: i64,
}

pub fn compute_ass_override(
    codec: &str,
    use_libass: bool,
    font_size: f64,
    bold: bool,
    raw_position: i64,
) -> AssOverride {
    let codec = codec.trim().to_lowercase();
    let is_ass = codec == "ass" || codec == "ssa";
    let ass_scale = font_size / 54.0;
    let mode = if !is_ass {
        "no"
    } else if !use_libass {
        "force"
    } else if (ass_scale - 1.0).abs() <= 0.001 {
        "no"
    } else {
        "scale"
    };
    AssOverride {
        mode,
        style_override: match (mode, bold) {
            ("force", true) => "Bold=1",
            ("force", false) => "Bold=0",
            _ => "",
        },
        scale: if mode == "scale" { ass_scale } else { 1.0 },
        position: if mode == "scale" { 100 } else { raw_position },
    }
}

#[derive(Debug)]
struct SubtitleState {
    has_applied: bool,
    use_libass: bool,
    text_color: String,
    background_color: String,
    outline_color: String,
    outline_size: f64,
    bold: bool,
    font_size: f64,
    raw_position: i64,
    position: i64,
    scale: f64,
    ass_override: String,
    ass_style_override: String,
    strip_sdh: bool,
}

impl Default for SubtitleState {
    fn default() -> Self {
        Self {
            has_applied: false,
            use_libass: false,
            text_color: String::new(),
            background_color: String::new(),
            outline_color: String::new(),
            outline_size: 0.0,
            bold: false,
            font_size: 0.0,
            raw_position: 90,
            position: 0,
            scale: 1.0,
            ass_override: String::new(),
            ass_style_override: String::new(),
            strip_sdh: false,
        }
    }
}

/// Thread-bound libmpv software surface. Draw and drop on the render thread.
/// The client handle stays alive until after the update callback is unregistered.
pub struct SoftwareRenderer(crate::mpv_ffi::render::Context);

impl SoftwareRenderer {
    /// Attach to a prepared session. A capacity-one channel coalesces redraw requests.
    pub fn attach(session: &MpvSession, wake: tokio::sync::mpsc::Sender<()>) -> Result<Self, PlayerError> {
        crate::mpv_ffi::render::Context::software(session.render_handle()?, wake).map(Self)
    }

    /// Acknowledge a redraw while the video has no display dimensions.
    pub fn skip(&self) -> Result<(), PlayerError> {
        self.0.skip()
    }

    /// Write native-endian 0xXXRRGGBB pixels. The unused byte is unspecified.
    pub fn draw_rgb(&self, size: [i32; 2], stride: usize, pixels: &mut [u8]) -> Result<(), PlayerError> {
        self.0.draw_rgb(size, stride, pixels)
    }
}

/// Thread-bound libmpv OpenGL surface, for a host that draws into textures of its own. Draw and drop
/// it with the same context current.
#[cfg(target_os = "linux")]
pub struct OpenGlRenderer {
    context: crate::mpv_ffi::render::Context,
    // libmpv keeps the pointer it was given.
    _device: Box<crate::mpv_ffi::DrmParams>,
}

/// How libmpv finds an OpenGL function by its name.
#[cfg(target_os = "linux")]
pub type OpenGlResolver =
    unsafe extern "C" fn(*mut std::ffi::c_void, *const std::ffi::c_char) -> *mut std::ffi::c_void;

#[cfg(target_os = "linux")]
impl OpenGlRenderer {
    /// Attach to a prepared session. `render_node` is the graphics card that the context is on, for
    /// hardware decoding.
    ///
    /// # Safety
    ///
    /// An OpenGL context is current on this thread for every call, the drop included. `resolve` gives
    /// its functions, and `render_node` stays open for as long as the renderer.
    pub unsafe fn attach(
        session: &MpvSession,
        wake: tokio::sync::mpsc::Sender<()>,
        resolve: OpenGlResolver,
        render_node: std::os::fd::BorrowedFd<'_>,
    ) -> Result<Self, PlayerError> {
        use crate::mpv_ffi::{DrmParams, RenderDisplay, render::Context};
        use std::os::fd::AsRawFd;
        let mut device = Box::new(DrmParams::render_node(render_node.as_raw_fd()));
        let pointer = std::ptr::NonNull::from(&mut *device).cast();
        let display = Some((RenderDisplay::Drm, pointer));
        let context = Context::opengl(session.render_handle()?, wake, resolve, display)?;
        Ok(Self {
            context,
            _device: device,
        })
    }

    /// Acknowledge a redraw without drawing.
    pub fn skip(&self) -> Result<(), PlayerError> {
        self.context.skip()
    }

    /// Draw into a framebuffer whose first row is the picture's.
    pub fn draw(&self, framebuffer: i32, size: [i32; 2], internal_format: i32) -> Result<(), PlayerError> {
        self.context.draw_gl_as(framebuffer, size, internal_format, false)
    }
}

/// libmpv's OpenGL renderer for a layer of the host's on macOS.
#[cfg(target_os = "macos")]
pub struct LayerRenderer {
    // Goes before the client that it belongs to.
    context: crate::mpv_ffi::MpvRenderContext,
    _handle: Arc<MpvHandle>,
}

#[cfg(target_os = "macos")]
impl LayerRenderer {
    /// # Safety
    ///
    /// The layer's OpenGL context is current here, in `draw`, `skip` and when this is dropped, and
    /// those never overlap. `wake` may be called on any thread until `silence`, with `host`.
    pub unsafe fn attach(
        session: &MpvSession,
        resolve: unsafe extern "C" fn(
            *mut std::ffi::c_void,
            *const std::ffi::c_char,
        ) -> *mut std::ffi::c_void,
        wake: unsafe extern "C" fn(*mut std::ffi::c_void),
        host: *mut std::ffi::c_void,
    ) -> Result<Self, PlayerError> {
        let handle = session.render_handle()?;
        let context =
            crate::mpv_ffi::MpvRenderContext::create_opengl(&handle, resolve, std::ptr::null_mut())?;
        context.set_update_callback(Some(wake), host);
        Ok(Self {
            context,
            _handle: handle,
        })
    }

    pub fn draw(&self, framebuffer: i32, [width, height]: [i32; 2], depth: i32) {
        let _ = self.context.render(framebuffer, width, height, depth);
        self.context.report_swap();
    }

    /// Acknowledge a picture without drawing it.
    pub fn skip(&self) {
        let _ = self.context.skip();
    }

    /// No more calls to `wake`.
    pub fn silence(&self) {
        self.context.set_update_callback(None, std::ptr::null_mut());
    }
}

/// One libmpv playback session.
pub struct MpvSession {
    // The Linux render context must keep its mpv_handle alive even if the host times out
    // waiting for GTK to disconnect the surface. Other session calls retain the read lock.
    handle: RwLock<Option<Arc<MpvHandle>>>,
    initial_start_seconds: f64,
    rtx_super_resolution: bool,
    rtx_hdr: bool,
    applied_video_filter: Mutex<String>,
    subtitle: Mutex<SubtitleState>,
    audio_error_seen: AtomicBool,
    played: Mutex<PlayedPosition>,
    tracks: Mutex<TrackList>,
    /// `PlayerInitConfig::trusted_unc_roots` (fix review RSEC-01).
    trusted_unc_roots: Vec<String>,
}

/// What `track-list` said last, and the tracks in it.
#[derive(Default)]
struct TrackList {
    said: String,
    audio: Vec<MpvTrack>,
    subtitles: Vec<MpvTrack>,
}

/// A track as mpv lists it. It leaves out what it does not know.
#[derive(Debug, Default, PartialEq, serde::Deserialize)]
#[serde(default, rename_all = "kebab-case")]
struct ListedTrack {
    #[serde(rename = "type")]
    kind: String,
    id: i64,
    title: String,
    lang: String,
    codec: String,
    decoder_desc: String,
    demux_channels: String,
    demux_channel_count: i64,
    selected: bool,
    forced: bool,
    external: bool,
}

/// The tracks of one kind, in their order.
fn labelled(kind: &str, listed: &[ListedTrack]) -> Vec<MpvTrack> {
    let mine = listed.iter().filter(|track| track.kind == kind);
    let track = |(index, track): (i32, &ListedTrack)| {
        let (language, codec) = (track.lang.trim(), track.codec.trim());
        MpvTrack {
            index,
            id: track.id.to_string(),
            label: format_track_title(
                kind,
                index,
                track.title.trim(),
                language,
                codec,
                track.decoder_desc.trim(),
                track.demux_channels.trim(),
                track.demux_channel_count,
            ),
            language: language.to_owned(),
            codec: codec.to_owned(),
            selected: track.selected,
            forced: track.forced,
            external: track.external,
        }
    };
    (0..).zip(mine).map(track).collect()
}

impl std::fmt::Debug for MpvSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MpvSession").finish_non_exhaustive()
    }
}

fn seconds_to_ms(seconds: f64) -> i64 {
    (seconds * 1000.0).round() as i64
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl MpvSession {
    /// Creates libmpv, applies options (and `wid` when embedding), initializes it, loads the
    /// source and applies `play_when_ready`.
    pub fn start(
        api: &'static MpvApi,
        wid: Option<i64>,
        cfg: &PlayerInitConfig,
        profile: &MpvOptionsProfile,
    ) -> Result<Self, PlayerError> {
        let session = Self::prepare(api, wid, cfg, profile, false)?;
        session.start_prepared(cfg)?;
        Ok(session)
    }

    /// Create an idle player. Attach the renderer before calling `start_prepared`,
    /// otherwise libmpv can disable video for the file.
    pub fn prepare_render(
        api: &'static MpvApi,
        cfg: &PlayerInitConfig,
        profile: &MpvOptionsProfile,
    ) -> Result<Self, PlayerError> {
        Self::prepare(api, None, cfg, profile, true)
    }

    /// Create an idle player that draws into a window of the host's (`wid`), for a host that has
    /// more to set before `start_prepared`.
    pub fn prepare_window(
        api: &'static MpvApi,
        wid: i64,
        cfg: &PlayerInitConfig,
        profile: &MpvOptionsProfile,
    ) -> Result<Self, PlayerError> {
        Self::prepare(api, Some(wid), cfg, profile, false)
    }

    fn prepare(
        api: &'static MpvApi,
        wid: Option<i64>,
        cfg: &PlayerInitConfig,
        profile: &MpvOptionsProfile,
        render: bool,
    ) -> Result<Self, PlayerError> {
        // SEC-05: never hand libmpv a network share or another protocol (the app refuses these
        // first, in `normalize_source`).
        if !cfg.source_url.is_empty() && !is_allowed_player_source_in(&cfg.source_url, &cfg.trusted_unc_roots)
        {
            return Err(PlayerError::Mpv {
                operation: "mpv loadfile".into(),
                code: MPV_ERROR_LOADING_FAILED,
                message: api.error_text(MPV_ERROR_LOADING_FAILED),
            });
        }
        let handle = MpvHandle::create(api)?;
        let _ = handle.request_log_messages("info");
        for (name, value) in session_options(cfg, profile) {
            if let Err(code) = handle.set_option_string(&name, &value) {
                // Same as the native bridge: individual option failures are not fatal.
                log::debug!("mpv option {name} rejected: {}", api.error_text(code));
            }
        }
        if let Some(wid) = wid {
            handle.check("mpv wid option", handle.set_option_i64("wid", wid))?;
        }
        if render {
            handle.check("mpv video output", handle.set_option_string("vo", "libmpv"))?;
            // GTK presents on its own frame clock. Don't block the UI thread waiting for
            // the audio clock or render far ahead when BLOCK_FOR_TARGET_TIME is disabled.
            let _ = handle.set_option_string("video-timing-offset", "0");
        }
        handle.initialize()?;
        for (index, name) in OBSERVED_PROPERTIES.iter().enumerate() {
            let _ = handle.observe_property(index as u64 + 1, name, MPV_FORMAT_NONE);
        }
        #[cfg(target_os = "macos")]
        {
            let _ = handle.observe_property(100, "current-ao", MPV_FORMAT_NONE);
            let _ = handle.observe_property(101, "speed", MPV_FORMAT_NONE);
        }
        let rtx_super_resolution = cfg.nvidia_rtx_super_resolution && profile.d3d11_available;
        let rtx_hdr = cfg.nvidia_rtx_hdr && profile.d3d11_available;
        Ok(Self {
            handle: RwLock::new(Some(Arc::new(handle))),
            initial_start_seconds: cfg.start_seconds().unwrap_or(0.0),
            rtx_super_resolution,
            rtx_hdr,
            applied_video_filter: Mutex::new(
                rtx_video_filter(rtx_super_resolution, rtx_hdr, false).to_string(),
            ),
            subtitle: Mutex::new(SubtitleState::default()),
            audio_error_seen: AtomicBool::new(false),
            played: Mutex::new(PlayedPosition::starting_at(seconds_to_ms(
                cfg.start_seconds().unwrap_or(0.0),
            ))),
            tracks: Mutex::default(),
            trusted_unc_roots: cfg.trusted_unc_roots.clone(),
        })
    }

    /// Start loading on the client thread once the render thread has attached.
    pub fn start_prepared(&self, cfg: &PlayerInitConfig) -> Result<(), PlayerError> {
        self.with(|handle| {
            // A P2P player opens without a source; `load_source` loads the route once it is ready.
            if !cfg.source_url.is_empty() {
                // SEC-05: `prepare` refused this source already; the Linux host calls this
                // separately once its surface is ready, so check again before `loadfile`.
                if !is_allowed_player_source_in(&cfg.source_url, &self.trusted_unc_roots) {
                    return Err(PlayerError::Mpv {
                        operation: "mpv loadfile".into(),
                        code: MPV_ERROR_LOADING_FAILED,
                        message: handle.api().error_text(MPV_ERROR_LOADING_FAILED),
                    });
                }
                let trusted = |url: &&str| is_allowed_player_source_in(url, &self.trusted_unc_roots);
                let sound = cfg.audio_url.as_deref().filter(trusted);
                load_file(
                    handle,
                    &cfg.source_url,
                    cfg.start_seconds(),
                    cfg.start_fraction(),
                    sound,
                )?;
            }
            let _ = handle.set_property_flag("pause", !cfg.play_when_ready);
            Ok(())
        })
        .ok_or(PlayerError::Disposed)?
    }

    pub(crate) fn render_handle(&self) -> Result<Arc<MpvHandle>, PlayerError> {
        self.handle
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .ok_or(PlayerError::Disposed)
    }

    fn with<T>(&self, read: impl FnOnce(&MpvHandle) -> T) -> Option<T> {
        let guard = self.handle.read().unwrap_or_else(PoisonError::into_inner);
        guard.as_deref().map(read)
    }

    /// Whether the libmpv handle is still alive.
    pub fn is_alive(&self) -> bool {
        self.with(|_| ()).is_some()
    }

    /// Destroys the libmpv handle (`mpv_terminate_destroy`). Waits at most `timeout` for
    /// in-flight calls; on timeout the handle is intentionally leaked rather than hanging.
    pub fn terminate(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            match self.handle.try_write() {
                Ok(mut guard) => {
                    drop(guard.take());
                    return true;
                }
                Err(std::sync::TryLockError::Poisoned(poisoned)) => {
                    drop(poisoned.into_inner().take());
                    return true;
                }
                Err(std::sync::TryLockError::WouldBlock) => {
                    if Instant::now() >= deadline {
                        log::warn!("libmpv handle still busy after {timeout:?}; leaking it to avoid a hang");
                        return false;
                    }
                    self.wakeup();
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
        }
    }

    /// Waits for the next libmpv event (only from the single event thread).
    pub fn wait_event(&self, timeout_seconds: f64) -> Option<MpvEvent> {
        self.with(|handle| handle.wait_event(timeout_seconds))
    }

    pub fn wakeup(&self) {
        self.with(MpvHandle::wakeup);
    }

    /// Converts a libmpv event into a shell event, updating internal state (audio error
    /// detection, RTX HDR filter on video reconfig).
    pub fn handle_event(&self, event: &MpvEvent) -> Option<PlayerEvent> {
        match event {
            MpvEvent::LogMessage {
                prefix,
                text,
                log_level,
                ..
            } => {
                if *log_level <= MPV_LOG_LEVEL_ERROR {
                    let lower = text.to_lowercase();
                    if prefix.starts_with("ad")
                        || prefix.starts_with("ao")
                        || lower.contains("audio decoder")
                        || lower.contains("audio output")
                    {
                        self.audio_error_seen.store(true, Ordering::SeqCst);
                    }
                }
                Some(PlayerEvent::Log {
                    prefix: prefix.clone(),
                    level: *log_level,
                    text: text.trim_end().to_string(),
                })
            }
            MpvEvent::VideoReconfig => {
                self.update_rtx_video_filter();
                None
            }
            MpvEvent::EndFile { reason, error } if *reason == MPV_END_FILE_REASON_ERROR => {
                let name = if self.audio_error_seen.load(Ordering::SeqCst) {
                    events::MPV_END_FILE_AUDIO_ERROR
                } else {
                    events::MPV_END_FILE_ERROR
                };
                Some(PlayerEvent::control(name, f64::from(*error)))
            }
            _ => None,
        }
    }

    fn update_rtx_video_filter(&self) {
        if !self.rtx_hdr {
            return;
        }
        let gamma = self.string_or("video-params/gamma", "");
        if gamma.is_empty() {
            return;
        }
        let source_is_sdr = gamma != "pq" && gamma != "hlg";
        let wanted = rtx_video_filter(self.rtx_super_resolution, self.rtx_hdr, source_is_sdr);
        let mut applied = lock(&self.applied_video_filter);
        if *applied == wanted {
            return;
        }
        if self
            .with(|handle| handle.set_property_string("vf", wanted))
            .is_some()
        {
            *applied = wanted.to_string();
        }
    }

    // ---- property helpers ---------------------------------------------------------------

    pub fn f64_or(&self, name: &str, fallback: f64) -> f64 {
        self.with(|handle| handle.get_f64(name))
            .flatten()
            .unwrap_or(fallback)
    }

    pub fn i64_or(&self, name: &str, fallback: i64) -> i64 {
        self.with(|handle| handle.get_i64(name))
            .flatten()
            .unwrap_or(fallback)
    }

    pub fn flag_or(&self, name: &str, fallback: bool) -> bool {
        self.with(|handle| handle.get_flag(name))
            .flatten()
            .unwrap_or(fallback)
    }

    /// `desktopMpvVideoSize` on this session.
    pub fn video_size(&self) -> (i32, i32) {
        mpv_video_size(|name| self.string_or(name, ""))
    }

    /// Creates the OpenGL render context for the macOS `CAOpenGLLayer` host
    /// (`player_bridge.mm:998-1036` `createMpvRenderContext`). The caller must have the
    /// matching OpenGL context current on this thread (upstream `lockAndSetContext`).
    pub fn create_render_context_opengl(
        &self,
        get_proc_address: unsafe extern "C" fn(
            ctx: *mut std::ffi::c_void,
            name: *const std::ffi::c_char,
        ) -> *mut std::ffi::c_void,
        get_proc_address_ctx: *mut std::ffi::c_void,
    ) -> Result<MpvRenderContext, PlayerError> {
        let guard = self.handle.read().unwrap_or_else(PoisonError::into_inner);
        let handle = guard.as_ref().ok_or_else(|| {
            PlayerError::Platform("player is disposed; cannot create render context".into())
        })?;
        MpvRenderContext::create_opengl(handle, get_proc_address, get_proc_address_ctx)
    }

    pub fn string_or(&self, name: &str, fallback: &str) -> String {
        self.with(|handle| handle.get_string(name))
            .flatten()
            .unwrap_or_else(|| fallback.to_string())
    }

    pub fn set_string(&self, name: &str, value: &str) {
        self.with(|handle| handle.set_property_string(name, value));
    }

    pub fn command(&self, args: &[&str]) {
        self.with(|handle| handle.command(args));
    }

    /// Async mpv command (macOS speed-change audio flush, player_bridge.mm:2243).
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub fn command_async(&self, args: &[&str]) {
        self.with(|handle| {
            let _ = handle.command_async(0, args);
        });
    }

    // ---- playback ----------------------------------------------------------------------

    pub fn set_paused(&self, paused: bool) {
        self.with(|handle| handle.set_property_flag("pause", paused));
    }

    pub fn is_paused(&self) -> bool {
        self.flag_or("pause", true)
    }

    pub fn is_ended(&self) -> bool {
        self.flag_or("eof-reached", false)
    }

    pub fn seek_to_ms(&self, position_ms: i64) {
        let position_ms = position_ms.max(0);
        lock(&self.played).seek_to(position_ms, Instant::now());
        let seconds = format!("{:.6}", position_ms as f64 / 1000.0);
        self.command(&["seek", &seconds, "absolute+exact"]);
    }

    pub fn seek_by_ms(&self, offset_ms: i64) {
        if self.is_ended() {
            // mpv would step from the position it claims, which can be the end of a file it lost.
            return self.seek_to_ms(self.playback_position().0 + offset_ms);
        }
        let position_ms = self.position_ms();
        {
            // Steps in quick succession add up, in mpv as here.
            let mut played = lock(&self.played);
            let from_ms = played.seek.map_or(position_ms, |(target, _)| target);
            played.seek_to((from_ms + offset_ms).max(0), Instant::now());
        }
        let seconds = format!("{:.6}", offset_ms as f64 / 1000.0);
        self.command(&["seek", &seconds, "relative+exact"]);
    }

    pub fn set_speed(&self, speed: f64) {
        let clamped = if speed.is_finite() {
            speed.clamp(0.25, 4.0)
        } else {
            1.0
        };
        self.with(|handle| handle.set_property_f64("speed", clamped));
    }

    /// Returns whether `speed` was accepted by mpv (macOS 374327d43 needs the result
    /// before deciding whether to flush buffered audio).
    #[cfg(target_os = "macos")]
    pub fn set_speed_checked(&self, speed: f64) -> bool {
        let clamped = if speed.is_finite() {
            speed.clamp(0.25, 4.0)
        } else {
            1.0
        };
        self.with(|handle| handle.set_property_f64("speed", clamped).is_ok())
            .unwrap_or(false)
    }

    pub fn speed(&self) -> f64 {
        self.f64_or("speed", 1.0)
    }

    /// `delta` in percent points.
    pub fn adjust_volume(&self, delta: f64) {
        let current = self.f64_or("volume", 100.0);
        let next = (current + delta).clamp(0.0, MAX_VOLUME_PERCENT);
        self.with(|handle| handle.set_property_f64("volume", next));
    }

    /// `level` in 0.0..=2.0.
    pub fn set_volume(&self, level: f64) {
        let level = if level.is_finite() { level } else { 1.0 };
        let next = (level * 100.0).clamp(0.0, MAX_VOLUME_PERCENT);
        self.with(|handle| handle.set_property_f64("volume", next));
    }

    /// 0.0..=2.0.
    pub fn volume(&self) -> f64 {
        self.f64_or("volume", 100.0).clamp(0.0, MAX_VOLUME_PERCENT) / 100.0
    }

    pub fn set_resize_mode(&self, mode: ResizeMode) {
        for (name, value) in resize_mode_properties(mode) {
            self.set_string(name, value);
        }
    }

    pub fn duration_ms(&self) -> i64 {
        seconds_to_ms(self.f64_or("duration", 0.0))
    }

    /// mpv's own position.
    pub fn position_ms(&self) -> i64 {
        seconds_to_ms(self.f64_or("time-pos", 0.0))
    }

    /// Records where the file plays, and gives its position and whether it ended. At an end that is
    /// where the playback got to. Both come from one reading: mpv's position of an ended file must
    /// never pass for a played one.
    fn playback_position(&self) -> (i64, bool) {
        let position_ms = self.position_ms();
        // In this order: a seek is over when it shows a frame or finds none, and then the file ended. An
        // end that came after the position was read has not moved it yet.
        let is_seeking = self.flag_or("seeking", true);
        let is_ended = self.is_ended();
        let mut played = lock(&self.played);
        if is_ended {
            return (played.end_position_ms(position_ms, self.duration_ms()), true);
        }
        if !is_seeking {
            played.showing_at(position_ms, Instant::now());
        }
        if !self.flag_or("core-idle", true) {
            played.has_played = true;
            return (position_ms, false);
        }
        // mpv can be at the end of a file it lost before it says that the file ended.
        let duration_ms = self.duration_ms();
        if duration_ms > 0 && duration_ms - position_ms <= VERY_END_MS {
            return (played.end_position_ms(position_ms, duration_ms), false);
        }
        (position_ms, false)
    }

    pub fn buffered_position_ms(&self) -> i64 {
        let raw = self.f64_or("time-pos", 0.0);
        let cache_time = self.with(|handle| handle.get_f64("demuxer-cache-time")).flatten();
        let cache_duration = self
            .with(|handle| handle.get_f64("demuxer-cache-duration"))
            .flatten();
        let ahead = cache_ahead_seconds(raw, self.initial_start_seconds, cache_time, cache_duration);
        let raw = if raw.is_finite() { raw.max(0.0) } else { 0.0 };
        ((raw + ahead).max(0.0) * 1000.0).round() as i64
    }

    pub fn is_loading(&self) -> bool {
        compute_is_loading(
            self.is_paused(),
            self.is_ended(),
            self.flag_or("core-idle", true),
            self.flag_or("paused-for-cache", false),
            self.f64_or("duration", 0.0),
            self.i64_or("track-list/count", 0),
        )
    }

    /// Tracks of `kind` (`"audio"` or `"sub"`), labelled like the native bridge.
    pub fn tracks(&self, kind: &str) -> Vec<MpvTrack> {
        let (audio, subtitles) = self.all_tracks();
        if kind == "audio" { audio } else { subtitles }
    }

    /// The audio and the subtitle tracks. Hosts ask four times a second, and each property waits for
    /// the player: the whole list is one of them, and is only taken apart when it says something new.
    fn all_tracks(&self) -> (Vec<MpvTrack>, Vec<MpvTrack>) {
        let said = self.string_or("track-list", "");
        let mut known = lock(&self.tracks);
        if known.said != said {
            let listed = serde_json::from_str(&said).unwrap_or_else(|_| self.listed_tracks());
            *known = TrackList {
                audio: labelled("audio", &listed),
                subtitles: labelled("sub", &listed),
                said,
            };
        }
        (known.audio.clone(), known.subtitles.clone())
    }

    /// The list one property at a time, for when it cannot be read as a whole.
    fn listed_tracks(&self) -> Vec<ListedTrack> {
        let count = self.i64_or("track-list/count", 0);
        let track = |index: i64| {
            let text = |name: &str| self.string_or(&format!("track-list/{index}/{name}"), "");
            let number = |name: &str| self.i64_or(&format!("track-list/{index}/{name}"), 0);
            let flag = |name: &str| self.flag_or(&format!("track-list/{index}/{name}"), false);
            ListedTrack {
                kind: text("type"),
                id: number("id"),
                title: text("title"),
                lang: text("lang"),
                codec: text("codec"),
                decoder_desc: text("decoder-desc"),
                demux_channels: text("demux-channels"),
                demux_channel_count: number("demux-channel-count"),
                selected: flag("selected"),
                forced: flag("forced"),
                external: flag("external"),
            }
        };
        (0..count.max(0)).map(track).collect()
    }

    pub fn snapshot(&self) -> PlayerPlaybackSnapshot {
        if !self.is_alive() {
            return PlayerPlaybackSnapshot::default();
        }
        let (position_ms, ended) = self.playback_position();
        let (has_played, unlanded_seek_from_ms) = {
            let played = lock(&self.played);
            (played.has_played, played.unlanded_seek_from_ms())
        };
        let (audio_tracks, subtitle_tracks) = self.all_tracks();
        PlayerPlaybackSnapshot {
            duration_ms: self.duration_ms(),
            position_ms,
            has_played,
            unlanded_seek_from_ms: unlanded_seek_from_ms.filter(|_| !ended),
            buffered_position_ms: self.buffered_position_ms(),
            volume_level: self.volume(),
            paused: self.is_paused(),
            loading: self.is_loading(),
            ended,
            speed: self.speed() as f32,
            audio_tracks,
            subtitle_tracks,
        }
    }

    // ---- tracks ------------------------------------------------------------------------

    pub fn select_audio_track(&self, track_id: i32) {
        // libmpv 0.37 never reads again when the audio changes after it has read a file to its end and
        // before the first picture, as a small one can. A seek to where it is makes it read. Windows has a
        // newer one of its own.
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let stops = self.is_loading() && self.flag_or("demuxer-cache-idle", false);
        self.with(|handle| {
            if track_id < 0 {
                handle.set_property_string("aid", "no")
            } else {
                handle.set_property_i64("aid", i64::from(track_id))
            }
        });
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        if stops {
            self.command_async(&["seek", "0", "relative+exact"]);
        }
    }

    pub fn set_audio_languages(&self, languages_csv: &str) {
        self.set_string("alang", languages_csv);
        self.set_string("aid", "auto");
    }

    pub fn select_subtitle_track(&self, track_id: i32) {
        self.with(|handle| {
            if track_id < 0 {
                handle.set_property_string("sid", "no")
            } else {
                handle.set_property_i64("sid", i64::from(track_id))
            }
        });
    }

    /// What the next [`Self::load_source`] sends with its requests.
    pub fn set_headers(&self, lines: &[String]) {
        let lines = escape_header_lines(lines);
        self.with(|handle| {
            let _ = handle.set_property_string("http-header-fields", &lines);
        });
    }

    /// `loadfile` for a player that opened without a source, at `start_ms` or else at
    /// `start_fraction` of the duration.
    pub fn load_source(&self, url: &str, start_ms: i64, start_fraction: Option<f32>) {
        if !is_allowed_player_source_in(url, &self.trusted_unc_roots) {
            log::warn!("mpv source refused: not http(s) or a local path");
            return;
        }
        *lock(&self.played) = PlayedPosition::starting_at(start_ms.max(0));
        let start = (start_ms > 0).then(|| start_ms as f64 / 1000.0);
        if let Some(Err(error)) = self.with(|handle| load_file(handle, url, start, start_fraction, None)) {
            log::warn!("{error}");
        }
    }

    pub fn add_subtitle_url(&self, url: &str) {
        if url.is_empty() {
            return;
        }
        // SEC-05: same allow-list as the stream; a refused subtitle is skipped like one mpv
        // cannot load.
        if !is_allowed_player_source_in(url, &self.trusted_unc_roots) {
            log::warn!("mpv subtitle refused: not http(s) or a local path");
            return;
        }
        self.command(&["sub-add", url, "select"]);
    }

    fn remove_external_subtitle_tracks(&self) {
        let count = self.i64_or("track-list/count", 0);
        for index in (0..count.max(0)).rev() {
            let prefix = format!("track-list/{index}");
            let is_sub = self.string_or(&format!("{prefix}/type"), "") == "sub";
            if is_sub && self.flag_or(&format!("{prefix}/external"), false) {
                let id = self.i64_or(&format!("{prefix}/id"), -1);
                if id >= 0 {
                    self.command(&["sub-remove", &id.to_string()]);
                }
            }
        }
    }

    pub fn clear_external_subtitles(&self, select_track_id: Option<i32>) {
        self.remove_external_subtitle_tracks();
        match select_track_id {
            Some(id) if id >= 0 => self.select_subtitle_track(id),
            _ => self.set_string("sid", "no"),
        }
    }

    pub fn set_subtitle_visible(&self, visible: bool) {
        self.set_string("sub-visibility", if visible { "yes" } else { "no" });
    }

    pub fn set_subtitle_delay_ms(&self, delay_ms: i32) {
        let seconds = f64::from(delay_ms.clamp(-60_000, 60_000)) / 1000.0;
        self.with(|handle| handle.set_property_f64("sub-delay", seconds));
    }

    pub fn apply_subtitle_appearance(&self, appearance: &SubtitleAppearance) {
        if !appearance.fonts_dir.is_empty() {
            self.set_string("sub-fonts-dir", &appearance.fonts_dir);
        }
        self.set_string("sub-font", &appearance.font);
        self.set_string("sub-shadow-color", &appearance.shadow_color);
        self.with(|handle| {
            let _ = handle.set_property_f64("sub-shadow-offset", appearance.shadow_offset);
            let _ = handle.set_property_f64("sub-blur", appearance.shadow_blur);
        });
    }

    pub fn apply_subtitle_style(&self, style: &SubtitleStyle) {
        let style = style.normalized();
        let mut state = lock(&self.subtitle);
        let first = !state.has_applied;
        let mode_changed = first || state.use_libass != style.use_libass;
        let size_changed = first || state.font_size != style.font_size;
        let bold_changed = first || state.bold != style.bold;
        let text_changed = first || state.text_color != style.text_color;
        let background_changed = first || state.background_color != style.background_color;
        let outline_color_changed = first || state.outline_color != style.outline_color;
        let outline_size_changed = first || state.outline_size != style.outline_size;
        let strip_changed = first || state.strip_sdh != style.strip_sdh;

        state.use_libass = style.use_libass;
        state.bold = style.bold;
        state.font_size = style.font_size;
        state.raw_position = i64::from(style.sub_pos);
        state.has_applied = true;

        let ass_changed = self.sync_subtitle_override_locked(&mut state, first);
        let restyle = mode_changed || ass_changed;
        if size_changed || ass_changed {
            self.with(|handle| handle.set_property_f64("sub-font-size", style.font_size));
        }
        if restyle || text_changed {
            self.set_string("sub-color", &style.text_color);
        }
        if restyle || background_changed {
            self.set_string("sub-back-color", &style.background_color);
            self.set_string("sub-border-style", style.border_style());
        }
        if restyle || outline_color_changed {
            self.set_string("sub-outline-color", &style.outline_color);
        }
        if restyle || bold_changed {
            self.set_string("sub-bold", if style.bold { "yes" } else { "no" });
        }
        if restyle || outline_size_changed {
            self.with(|handle| handle.set_property_f64("sub-outline-size", style.outline_size));
        }
        if strip_changed {
            let value = if style.strip_sdh { "yes" } else { "no" };
            self.set_string("sub-filter-sdh", value);
            self.set_string("sub-filter-sdh-harder", value);
        }
        state.text_color = style.text_color;
        state.background_color = style.background_color;
        state.outline_color = style.outline_color;
        state.outline_size = style.outline_size;
        state.strip_sdh = style.strip_sdh;
    }

    /// Re-evaluates the ASS override for the current subtitle track (called on each poll).
    pub fn sync_subtitle_track_override(&self) {
        let mut state = lock(&self.subtitle);
        if state.has_applied {
            self.sync_subtitle_override_locked(&mut state, false);
        }
    }

    fn sync_subtitle_override_locked(&self, state: &mut SubtitleState, force: bool) -> bool {
        let codec = self.string_or("current-tracks/sub/codec", "");
        let wanted = compute_ass_override(
            &codec,
            state.use_libass,
            state.font_size,
            state.bold,
            state.raw_position,
        );
        let override_changed = force || state.ass_override != wanted.mode;
        let style_changed = force || override_changed || state.ass_style_override != wanted.style_override;
        let scale_changed = force || state.scale != wanted.scale;
        let position_changed = force || state.position != wanted.position;
        if override_changed {
            self.set_string("sub-ass-override", wanted.mode);
        }
        if style_changed {
            if wanted.style_override.is_empty() {
                self.command(&["change-list", "sub-ass-style-overrides", "clr", ""]);
            } else {
                self.command(&[
                    "change-list",
                    "sub-ass-style-overrides",
                    "set",
                    wanted.style_override,
                ]);
            }
        }
        if scale_changed {
            self.with(|handle| handle.set_property_f64("sub-scale", wanted.scale));
        }
        if position_changed {
            self.with(|handle| handle.set_property_i64("sub-pos", wanted.position));
        }
        state.ass_override = wanted.mode.to_string();
        state.ass_style_override = wanted.style_override.to_string();
        state.scale = wanted.scale;
        state.position = wanted.position;
        override_changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn option<'a>(options: &'a [(&'static str, String)], name: &str) -> Option<&'a str> {
        options
            .iter()
            .rev()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| value.as_str())
    }

    fn config() -> PlayerInitConfig {
        PlayerInitConfig {
            source_url: "https://example.invalid/movie.mkv".into(),
            ..PlayerInitConfig::default()
        }
    }

    #[test]
    fn sound_from_another_address_is_an_option_of_the_file() {
        let sound = "https://a.invalid/s?x=1,2;3";
        let option = "audio-files-append=%27%https://a.invalid/s?x=1,2;3";
        let load = |start, has_index| {
            let args = loadfile_args_for_version("v.mp4", start, None, has_index);
            with_sound(args, sound, has_index)
        };
        assert_eq!(load(None, true), ["loadfile", "v.mp4", "replace", "-1", option]);
        assert_eq!(load(None, false), ["loadfile", "v.mp4", "replace", option]);
        let both = format!("start=2.000,{option}");
        assert_eq!(
            load(Some(2.), true),
            ["loadfile", "v.mp4", "replace", "-1", both.as_str()]
        );
    }

    #[test]
    fn a_track_list_is_read_as_a_whole() {
        let listed: Vec<ListedTrack> = serde_json::from_str(
            r#"[{"id":1,"type":"video","codec":"h264","demux-fps":30.000000,"metadata":{"DURATION":"1"}},
                {"id":1,"type":"audio","title":" Commentary ","lang":"eng","codec":"ac3","selected":true,
                 "decoder-desc":"ATSC A/52A (AC-3)","demux-channels":"5.1(side)","demux-channel-count":6},
                {"id":1,"type":"sub","codec":"subrip","external":false},
                {"id":2,"type":"sub","lang":"por","codec":"ass","forced":true,"external":true}]"#,
        )
        .unwrap();
        let [audio] = &labelled("audio", &listed)[..] else {
            panic!("one audio track");
        };
        assert_eq!((audio.index, audio.id.as_str(), audio.selected), (0, "1", true));
        assert_eq!(audio.label, "Commentary (5.1(side), AC-3)");
        let subtitles = labelled("sub", &listed);
        assert_eq!(subtitles[0].label, "Subtitle 1");
        assert_eq!((subtitles[1].index, subtitles[1].id.as_str()), (1, "2"));
        assert!(subtitles[1].forced && subtitles[1].external && !subtitles[1].selected);
    }

    #[test]
    fn default_options_match_milestone_spec() {
        let options = build_mpv_options(&config(), &MpvOptionsProfile::default());
        assert_eq!(option(&options, "vo"), Some("gpu-next,gpu,"));
        assert_eq!(option(&options, "target-colorspace-hint"), Some("yes"));
        assert_eq!(option(&options, "hwdec"), Some("auto"));
        assert_eq!(option(&options, "vd-lavc-software-fallback"), Some("yes"));
        assert_eq!(option(&options, "demuxer-max-bytes"), Some("150MiB"));
        assert_eq!(option(&options, "demuxer-max-back-bytes"), Some("50MiB"));
        assert_eq!(option(&options, "cache-secs"), None);
        // Audit PRG-09: no `hr-seek=no`, so `start=` lands on the exact saved position like upstream
        // (removed in `f751b04a2`, "resume at the exact saved position on windows and macos").
        assert_eq!(option(&options, "hr-seek"), None);
        assert_eq!(option(&options, "volume-max"), Some("200"));
        assert_eq!(option(&options, "input-vo-keyboard"), Some("no"));
        assert_eq!(option(&options, "osc"), Some("no"));
        assert_eq!(option(&options, "keep-open"), Some("yes"));
        assert_eq!(option(&options, "config"), Some("no"));
        assert_eq!(option(&options, "ytdl"), Some("no"));
        assert_eq!(option(&options, "load-scripts"), Some("no"));
        assert_eq!(option(&options, "deband"), Some("yes"));
        assert_eq!(option(&options, "vf"), None);
        assert_eq!(option(&options, "http-header-fields"), None);
        assert_eq!(option(&options, "demuxer-lavf-o"), None);
        let names: Vec<_> = options.iter().map(|(name, _)| *name).collect();
        let unique: std::collections::HashSet<_> = names.iter().collect();
        assert_eq!(unique.len(), names.len(), "options must not repeat");
    }

    #[test]
    fn decoder_priorities_map_to_hwdec_and_fallback() {
        let mut cfg = config();
        cfg.decoder_priority = DecoderPriority::HardwareOnly;
        let options = build_mpv_options(&cfg, &MpvOptionsProfile::default());
        assert_eq!(option(&options, "hwdec"), Some("auto"));
        assert_eq!(option(&options, "vd-lavc-software-fallback"), Some("no"));

        cfg.decoder_priority = DecoderPriority::Software;
        let options = build_mpv_options(&cfg, &MpvOptionsProfile::default());
        assert_eq!(option(&options, "hwdec"), Some("no"));
        assert_eq!(option(&options, "vd-lavc-software-fallback"), Some("yes"));
    }

    #[test]
    fn rtx_options_require_d3d11() {
        let mut cfg = config();
        cfg.nvidia_rtx_super_resolution = true;
        let without = build_mpv_options(&cfg, &MpvOptionsProfile::default());
        assert_eq!(option(&without, "gpu-api"), Some("auto"));
        assert_eq!(option(&without, "vf"), None);

        let profile = MpvOptionsProfile {
            d3d11_available: true,
            unified_memory_gpu: true,
            ..MpvOptionsProfile::default()
        };
        let with = build_mpv_options(&cfg, &profile);
        assert_eq!(option(&with, "gpu-api"), Some("d3d11"));
        assert_eq!(option(&with, "hwdec"), Some("d3d11va"));
        assert_eq!(option(&with, "d3d11-adapter"), Some("NVIDIA"));
        assert_eq!(option(&with, "vf"), Some("d3d11vpp=scale=2:scaling-mode=nvidia"));
        assert_eq!(option(&with, "profile"), None, "RTX disables the fast profile");
    }

    #[test]
    fn unified_memory_uses_fast_profile() {
        let profile = MpvOptionsProfile {
            unified_memory_gpu: true,
            shader_cache_dir: Some("C:/cache/mpv-shaders".into()),
            d3d11_available: true,
            extra_options: vec![("vo".into(), "null".into())],
        };
        let options = build_mpv_options(&config(), &profile);
        assert_eq!(option(&options, "profile"), Some("fast"));
        assert_eq!(option(&options, "deband"), None);
        assert_eq!(
            option(&options, "gpu-shader-cache-dir"),
            Some("C:/cache/mpv-shaders")
        );
        let all = session_options(&config(), &profile);
        assert_eq!(all.last(), Some(&("vo".to_string(), "null".to_string())));
    }

    #[test]
    fn headers_and_lavf_options_are_forwarded() {
        let mut cfg = config();
        cfg.header_lines = vec!["User-Agent: Nuvio, test".into(), "X-Path: a\\b".into()];
        cfg.lavf_options = Some("decryption_key=00".into());
        let options = build_mpv_options(&cfg, &MpvOptionsProfile::default());
        assert_eq!(
            option(&options, "http-header-fields"),
            Some("User-Agent: Nuvio\\, test,X-Path: a\\\\b")
        );
        assert_eq!(option(&options, "demuxer-lavf-o"), Some("decryption_key=00"));
    }

    #[test]
    fn clear_key_lavf_options_matches_upstream_quoting() {
        let kid = "00112233445566778899aabbccddeeff";
        let key = "ffeeddccbbaa99887766554433221100";
        let dict = format!("{kid}={key}:{key}={kid}");
        let segment = format!("decryption_keys={kid}\\={key}\\:{key}\\={kid}");
        assert_eq!(
            clear_key_lavf_options(&format!("{kid}:{key},{key}:{kid}")),
            format!(
                "cenc_decryption_keys=%{}%{},decryption_keys=%{}%{},seg_format_options=%{}%{}",
                dict.len(),
                dict,
                dict.len(),
                dict,
                segment.len(),
                segment
            )
        );
    }

    #[test]
    fn clear_key_lavf_options_adds_legacy_keys_for_single_pair() {
        let kid = "00112233445566778899aabbccddeeff";
        let key = "ffeeddccbbaa99887766554433221100";
        let options = clear_key_lavf_options(&format!("{kid}:{key}"));
        assert!(options.ends_with(&format!(",cenc_decryption_key={key},decryption_key={key}")));
        assert!(!clear_key_lavf_options(&format!("{kid}:{key},{key}:{kid}")).contains("decryption_key="));
    }

    #[test]
    fn rtx_filters_match_native_bridge() {
        assert_eq!(rtx_video_filter(false, false, true), "");
        assert_eq!(
            rtx_video_filter(true, false, true),
            "d3d11vpp=scale=2:scaling-mode=nvidia"
        );
        assert_eq!(
            rtx_video_filter(false, true, false),
            "",
            "RTX HDR never applies to HDR sources"
        );
        assert!(rtx_video_filter(false, true, true).contains("nvidia-true-hdr"));
        assert!(
            rtx_video_filter(true, true, true)
                .starts_with("d3d11vpp=scale=2:scaling-mode=nvidia:format=x2bgr10")
        );
    }

    #[test]
    fn loadfile_adds_start_only_when_resuming() {
        assert_eq!(loadfile_args("a.mkv", None, None), vec!["loadfile", "a.mkv"]);
        assert_eq!(loadfile_args("a.mkv", Some(0.0), None), vec!["loadfile", "a.mkv"]);
        assert_eq!(
            loadfile_args("a.mkv", Some(61.25), None),
            vec!["loadfile", "a.mkv", "replace", "-1", "start=61.250"]
        );
        // Audit PRG-03: a resume by percentage loads the file at the percentage
        // (`windows/player_bridge.cpp:1929-1938`); a position wins over it.
        assert_eq!(
            loadfile_args("a.mkv", None, Some(0.4)),
            vec!["loadfile", "a.mkv", "replace", "-1", "start=40.0000%"]
        );
        assert_eq!(
            loadfile_args("a.mkv", Some(61.25), Some(0.4)),
            vec!["loadfile", "a.mkv", "replace", "-1", "start=61.250"]
        );
        assert_eq!(loadfile_args("a.mkv", None, Some(1.0)), vec!["loadfile", "a.mkv"]);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn resume_on_older_system_libmpv_uses_legacy_options_position() {
        for version in ["mpv 0.35.1", "mpv v0.37.0", "0.37.0-1ubuntu4"] {
            assert!(!loadfile_has_index(version));
        }
        for version in ["mpv 0.38.0", "mpv v0.40.0", "mpv 1.0.0", "unknown"] {
            assert!(loadfile_has_index(version));
        }
        assert_eq!(
            loadfile_args_for_version("a.mkv", Some(61.25), None, false),
            vec!["loadfile", "a.mkv", "replace", "start=61.250"]
        );
        assert_eq!(
            loadfile_args_for_version("a.mkv", None, Some(0.5), false),
            vec!["loadfile", "a.mkv", "replace", "start=50.0000%"]
        );
        assert_eq!(
            loadfile_args_for_version("a.mkv", None, None, false),
            vec!["loadfile", "a.mkv"]
        );
    }

    #[test]
    fn resize_modes() {
        assert_eq!(resize_mode_properties(ResizeMode::Fit)[1], ("panscan", "0.0"));
        assert_eq!(resize_mode_properties(ResizeMode::Zoom)[1], ("panscan", "1.0"));
        assert_eq!(
            resize_mode_properties(ResizeMode::Stretch)[0],
            ("keepaspect", "no")
        );
    }

    /// REV-05: an end is judged by what was played, or by the seek that was to follow it.
    #[test]
    fn an_end_is_where_the_file_played_or_was_sent() {
        const DURATION: i64 = 600_000;
        let opened = Instant::now();
        let at = |ms: u64| opened + Duration::from_millis(ms);
        let mut played = PlayedPosition::starting_at(120_000);
        assert_eq!(played.end_position_ms(DURATION, DURATION), 120_000);
        played.showing_at(121_000, at(1_000));
        played.has_played = true;
        assert_eq!(played.end_position_ms(DURATION, DURATION), 121_000);

        // Skipping ahead on a dead link reaches nothing, however far or often: only the last seconds
        // may end before a position is read there.
        for (step, target) in [300_000, 510_000, 570_000, 594_999].into_iter().enumerate() {
            played.seek_to(target, at(2_000 + step as u64));
            assert_eq!(played.end_position_ms(DURATION, DURATION), 121_000, "{target}");
            assert_eq!(played.unlanded_seek_from_ms(), Some(121_000), "{target}");
        }
        played.seek_to(595_000, at(2_010));
        assert_eq!(played.end_position_ms(DURATION, DURATION), DURATION);
        // Before the end is reported, not even those.
        assert_eq!(played.unlanded_seek_from_ms(), Some(121_000));
        // Going back, the target is where it is, also when read just before the seek ran.
        played.seek_to(60_000, at(2_020));
        played.showing_at(121_100, at(2_050));
        assert_eq!(played.end_position_ms(DURATION, DURATION), 60_000);

        // A seek that lands is over at once, and the file plays on from there.
        played.seek_to(300_000, at(2_100));
        played.showing_at(121_200, at(2_150));
        assert_eq!(played.unlanded_seek_from_ms(), Some(121_000));
        played.showing_at(300_040, at(2_300));
        assert_eq!(played.unlanded_seek_from_ms(), None);
        assert_eq!(played.end_position_ms(DURATION, DURATION), 300_040);
        // One that lands far from its target took a moment.
        played.seek_to(500_000, at(3_000));
        played.showing_at(310_000, at(4_500));
        assert_eq!(played.end_position_ms(DURATION, DURATION), 310_000);

        // The real end keeps the position mpv gives.
        played.showing_at(599_000, at(300_000));
        assert_eq!(played.end_position_ms(600_021, DURATION), 600_021);
        // So does a seek onto the last seconds that ends at once.
        played.seek_to(10_000, at(301_000));
        played.seek_to(598_000, at(302_000));
        assert_eq!(played.end_position_ms(600_021, DURATION), 600_021);

        // Before it plays, a seek only moves the start.
        let mut resumed = PlayedPosition::starting_at(540_000);
        resumed.seek_to(570_000, at(0));
        assert_eq!(resumed.end_position_ms(DURATION, DURATION), 570_000);
        assert!(!resumed.has_played);
    }

    #[test]
    fn cache_ahead_uses_start_offset_while_seeking_to_resume_point() {
        assert_eq!(cache_ahead_seconds(10.0, 0.0, Some(40.0), None), 30.0);
        // Resumed at 600 s, playhead still reports 0 while the cache already covers 610 s.
        assert_eq!(cache_ahead_seconds(0.0, 600.0, Some(610.0), None), 10.0);
        assert_eq!(cache_ahead_seconds(0.0, 600.0, Some(20.0), None), 20.0);
        assert_eq!(cache_ahead_seconds(5.0, 0.0, None, Some(12.0)), 12.0);
        assert_eq!(cache_ahead_seconds(f64::NAN, 0.0, None, None), 0.0);
        assert_eq!(cache_ahead_seconds(50.0, 0.0, Some(40.0), None), 0.0);
    }

    #[test]
    fn loading_heuristic() {
        assert!(
            compute_is_loading(false, false, false, false, 0.0, 0),
            "nothing loaded yet"
        );
        assert!(!compute_is_loading(false, false, false, false, 120.0, 2));
        assert!(
            compute_is_loading(false, false, true, false, 120.0, 2),
            "idle while playing"
        );
        assert!(
            !compute_is_loading(true, false, true, false, 120.0, 2),
            "idle because paused"
        );
        assert!(
            !compute_is_loading(false, true, true, false, 120.0, 2),
            "idle because ended"
        );
        assert!(
            compute_is_loading(true, false, false, true, 120.0, 2),
            "buffering"
        );
    }

    #[test]
    fn ass_override_decisions() {
        let srt = compute_ass_override("subrip", false, 54.0, true, 90);
        assert_eq!(
            (srt.mode, srt.style_override, srt.scale, srt.position),
            ("no", "", 1.0, 90)
        );
        let forced = compute_ass_override(" ASS ", false, 54.0, true, 80);
        assert_eq!((forced.mode, forced.style_override), ("force", "Bold=1"));
        let native = compute_ass_override("ssa", true, 54.0, false, 80);
        assert_eq!((native.mode, native.position), ("no", 80));
        let scaled = compute_ass_override("ass", true, 81.0, false, 80);
        assert_eq!(scaled.mode, "scale");
        assert!((scaled.scale - 1.5).abs() < 1e-9);
        assert_eq!(scaled.position, 100);
    }

    #[test]
    fn header_escaping_skips_empty_lines() {
        assert_eq!(escape_header_lines(&["".into(), "A: 1".into()]), "A: 1");
    }
}

/// `desktopMpvVideoSize`: the display size of `video-out-params`, else of `video-params`, as a
/// pair; `(0, 0)` when neither is known.
pub fn mpv_video_size(property: impl Fn(&str) -> String) -> (i32, i32) {
    let dimensions = |prefix: &str| {
        let width = property(&format!("{prefix}/dw")).trim().parse::<i32>().ok()?;
        let height = property(&format!("{prefix}/dh")).trim().parse::<i32>().ok()?;
        (width > 0 && height > 0).then_some((width, height))
    };
    dimensions("video-out-params")
        .or_else(|| dimensions("video-params"))
        .unwrap_or((0, 0))
}

/// `desktopEffectiveResizeMode`: PiP always fits the video, without changing the inline choice.
pub fn effective_resize_mode(
    mode: nuvio_core::ResizeMode,
    in_picture_in_picture: bool,
) -> nuvio_core::ResizeMode {
    if in_picture_in_picture {
        nuvio_core::ResizeMode::Fit
    } else {
        mode
    }
}

#[cfg(test)]
mod pip_sizing_tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;

    /// `DesktopPlayerPipSizingTest`.
    #[test]
    fn uses_display_dimensions_and_falls_back_as_a_pair() {
        let properties = RefCell::new(HashMap::from([
            ("video-out-params/dw".to_string(), "1920".to_string()),
            ("video-out-params/dh".to_string(), "804".to_string()),
            ("video-params/dw".to_string(), "720".to_string()),
            ("video-params/dh".to_string(), "576".to_string()),
        ]));
        let size = || mpv_video_size(|name| properties.borrow().get(name).cloned().unwrap_or_default());
        assert_eq!(size(), (1920, 804));
        properties
            .borrow_mut()
            .insert("video-out-params/dh".into(), "0".into());
        assert_eq!(size(), (720, 576));
        properties
            .borrow_mut()
            .insert("video-params/dw".into(), String::new());
        assert_eq!(size(), (0, 0));
    }

    #[test]
    fn pip_fits_video_without_changing_inline_resize_selection() {
        use nuvio_core::ResizeMode;
        for mode in [
            ResizeMode::Fit,
            ResizeMode::Fill,
            ResizeMode::Zoom,
            ResizeMode::Stretch,
        ] {
            assert_eq!(effective_resize_mode(mode, true), ResizeMode::Fit);
            assert_eq!(effective_resize_mode(mode, false), mode);
        }
    }

    #[test]
    fn stream_lavf_options_do_not_reconnect_finished_hls_streams() {
        assert!(!STREAM_LAVF_OPTIONS.contains("reconnect_streamed"));
        assert!(STREAM_LAVF_OPTIONS.contains("reconnect=1"));
        assert!(STREAM_LAVF_OPTIONS.contains("reconnect_on_network_error=1"));
        assert!(STREAM_LAVF_OPTIONS.contains("reconnect_on_http_error=%23%408,429,500,502,503,504"));
        assert!(STREAM_LAVF_OPTIONS.contains("reconnect_delay_max=15"));
    }
}
