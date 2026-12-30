//! Pure macOS player-bridge configuration and layout helpers, ported from
//! NuvioDesktop `macos/player_bridge.mm` @ 9419c682c.

/// Options applied after the shared defaults to match the macOS bridge 1:1
/// (`startMpvWithSource`).
pub fn render_option_overrides(decoder_priority: u8, stream_lavf_o: &str) -> Vec<(String, String)> {
    let mut options: Vec<(&str, String)> = vec![
        ("config", "no".into()),
        ("osc", "no".into()),
        ("input-default-bindings", "yes".into()),
        ("input-vo-keyboard", "no".into()),
        ("keep-open", "yes".into()),
        ("sub-ass-override", "no".into()),
        ("volume-max", "200".into()),
        ("vo", "libmpv".into()),
        ("ao", "avfoundation,coreaudio,".into()),
        ("audio-channels", "auto".into()),
        ("stop-playback-on-init-failure", "no".into()),
        ("hwdec", "auto".into()),
        ("gpu-hwdec-interop", "auto".into()),
    ];
    match decoder_priority {
        0 => options.push(("vd-lavc-software-fallback", "no".into())),
        2 => {
            options.push(("hwdec", "no".into()));
            options.push(("vd-lavc-software-fallback", "yes".into()));
        }
        _ => options.push(("vd-lavc-software-fallback", "yes".into())),
    }
    options.extend([
        ("vd-lavc-threads", "0".into()),
        ("target-colorspace-hint", "yes".into()),
        ("target-colorspace-hint-mode", "source".into()),
        ("target-colorspace-hint-strict", "no".into()),
        ("tone-mapping", "auto".into()),
        ("hdr-compute-peak", "no".into()),
        ("dither-depth", "auto".into()),
        ("demuxer-max-bytes", "150MiB".into()),
        ("stream-lavf-o", stream_lavf_o.to_string()),
    ]);
    options
        .into_iter()
        .map(|(name, value)| (name.to_string(), value))
        .collect()
}

/// Stream options applied by the macOS start path after the render overrides:
/// HTTP headers joined with the shared `\`-then-`,` escaping (`:1803-1812`) and
/// `demuxer-lavf-o` only when non-empty (ClearKey secrets are never logged, `:1813-1816`).
pub fn stream_option_overrides(
    header_lines: &[String],
    lavf_options: Option<&str>,
    decoder_priority: u8,
) -> Vec<(String, String)> {
    let mut options = render_option_overrides(decoder_priority, crate::mpv_session::STREAM_LAVF_OPTIONS);
    if !header_lines.is_empty() {
        let headers = crate::mpv_session::escape_header_lines(header_lines);
        if !headers.is_empty() {
            options.push(("http-header-fields".into(), headers));
        }
    }
    if let Some(lavf) = lavf_options.filter(|value| !value.is_empty()) {
        options.push(("demuxer-lavf-o".into(), lavf.to_string()));
    }
    options
}

/// `hdrMetadataMaxNits` and `normalizedHdrMetadataMaxNits`.
pub const HDR_METADATA_MAX_NITS: f64 = 1000.0;

pub fn normalized_hdr_metadata_max_nits(target_peak_nits: f64) -> f64 {
    if target_peak_nits.is_finite() && (100.0..=10000.0).contains(&target_peak_nits) {
        target_peak_nits
    } else {
        HDR_METADATA_MAX_NITS
    }
}

/// `edrMaxForScreen` normalization: non-finite/non-positive falls back to 1.0.
pub fn normalize_edr_max(raw: f64) -> f64 {
    if !raw.is_finite() || raw <= 0.0 { 1.0 } else { raw }
}

/// `hdrTargetPeakNitsForScreen` EDR fallback.
pub fn hdr_target_peak_from_edr(edr_max: f64) -> f64 {
    let edr_max = normalize_edr_max(edr_max);
    if edr_max > 1.0 {
        (edr_max * 100.0).clamp(100.0, 10000.0)
    } else {
        100.0
    }
}

/// `isPq` / `isHlg` in `configureHdrForCurrentScreenWithReason` (`player_bridge.mm:1947-1954`).
pub fn is_pq_gamma(gamma: &str) -> bool {
    let gamma = gamma.to_ascii_lowercase();
    gamma.contains("pq") || gamma.contains("2084") || gamma.contains("st2084")
}

pub fn is_hlg_gamma(gamma: &str) -> bool {
    gamma.to_ascii_lowercase().contains("hlg")
}

/// `hdrDetected = (isPq || isHlg) && edrMax > 1.0`.
pub fn hdr_detected(gamma: &str, edr_max: f64) -> bool {
    (is_pq_gamma(gamma) || is_hlg_gamma(gamma)) && normalize_edr_max(edr_max) > 1.0
}

/// `targetPrimaries = hdrDetected && primaries.length > 0 ? primaries : "auto"`.
pub fn hdr_target_primaries(hdr_detected: bool, primaries: &str) -> String {
    let primaries = primaries.trim().to_ascii_lowercase();
    if hdr_detected && !primaries.is_empty() {
        primaries
    } else {
        "auto".to_string()
    }
}

/// State key guarding HDR reconfiguration (`player_bridge.mm:1958-1967`).
pub fn hdr_state_key(
    hdr_detected: bool,
    gamma: &str,
    target_primaries: &str,
    edr_max: f64,
    screen_peak: f64,
) -> String {
    format!(
        "{}:{}:{}:{:.2}:{:.0}",
        if hdr_detected { "native-opengl-edr" } else { "sdr" },
        gamma.to_ascii_lowercase(),
        target_primaries,
        edr_max,
        screen_peak
    )
}

/// `applyHdrForPolledGamma` mpv property writes (`player_bridge.mm:2008-2024`).
pub fn hdr_target_options(
    hdr_detected: bool,
    target_primaries: &str,
    screen_peak: f64,
) -> Vec<(&'static str, String)> {
    let target_peak_nits = normalized_hdr_metadata_max_nits(screen_peak);
    vec![
        ("target-colorspace-hint", "yes".into()),
        (
            "target-colorspace-hint-mode",
            if hdr_detected { "source" } else { "target" }.into(),
        ),
        ("target-colorspace-hint-strict", "no".into()),
        ("tone-mapping", if hdr_detected { "" } else { "auto" }.into()),
        ("hdr-compute-peak", "no".into()),
        ("target-prim", target_primaries.to_string()),
        ("target-trc", if hdr_detected { "pq" } else { "auto" }.into()),
        (
            "target-peak",
            if hdr_detected {
                format!("{target_peak_nits:.0}")
            } else {
                "auto".into()
            },
        ),
    ]
}

/// `refreshMetalLayerEdrState` state key (`player_bridge.mm:933-938`).
pub fn edr_layer_key(enabled: bool, primaries: Option<&str>, metadata_max_nits: f64) -> String {
    format!(
        "{}:{}:{:.0}",
        if enabled { "hdr" } else { "sdr" },
        primaries.unwrap_or("auto"),
        normalized_hdr_metadata_max_nits(metadata_max_nits)
    )
}

/// `fixedPointNitsFromRegistryValue`.
pub fn fixed_point_nits(raw: f64) -> f64 {
    if !raw.is_finite() || raw <= 0.0 {
        return 0.0;
    }
    let nits = raw / 65536.0;
    if !nits.is_finite() || !(100.0..=10000.0).contains(&nits) {
        0.0
    } else {
        nits
    }
}

/// `hdrTargetPeakNitsForScreen`: CoreDisplay peak, then IORegistry peak, then EDR fallback.
pub fn hdr_target_peak_from_candidates(core_display_peak: f64, registry_peak: f64, edr_max: f64) -> f64 {
    if core_display_peak > 0.0 {
        return core_display_peak;
    }
    if registry_peak > 0.0 {
        return registry_peak;
    }
    hdr_target_peak_from_edr(edr_max)
}

/// `drawableSize` for the OpenGL layer: bounds * contents scale rounded.
pub fn drawable_size(bounds_width: f64, bounds_height: f64, contents_scale: f64) -> (i32, i32) {
    let scale = if contents_scale > 0.0 { contents_scale } else { 1.0 };
    (
        (bounds_width * scale).round() as i32,
        (bounds_height * scale).round() as i32,
    )
}

/// `createPlayerOpenGLPixelFormat`: HDR float format requests 64-bit color
/// (16 bits per channel, `kCAContentsFormatRGBA16Float`); fallback requests 32-bit.
pub fn layer_buffer_depth(color_size: i32, color_float: bool) -> i32 {
    if color_float && color_size >= 64 { 16 } else { 8 }
}

// Core OpenGL pixel-format attribute constants used by createPlayerOpenGLPixelFormat
// (`player_bridge.mm:498-551`).
pub const K_CGL_PFA_OPENGL_PROFILE: i32 = 99;
pub const K_CGL_OGL_VERSION_3_2_CORE: i32 = 0x3200;
pub const K_CGL_PFA_ACCELERATED: i32 = 73;
pub const K_CGL_PFA_DOUBLE_BUFFER: i32 = 5;
pub const K_CGL_PFA_COLOR_SIZE: i32 = 8;
pub const K_CGL_PFA_COLOR_FLOAT: i32 = 58;
pub const K_CGL_PFA_NO_RECOVERY: i32 = 72;
pub const K_CGL_PFA_ALLOW_OFFLINE_RENDERERS: i32 = 96;

/// HDR first attempt: OpenGL 3.2 core, accelerated, double buffered, 64-bit float color.
pub const HDR_PIXEL_FORMAT_ATTRIBUTES: &[i32] = &[
    K_CGL_PFA_OPENGL_PROFILE,
    K_CGL_OGL_VERSION_3_2_CORE,
    K_CGL_PFA_ACCELERATED,
    K_CGL_PFA_DOUBLE_BUFFER,
    K_CGL_PFA_COLOR_SIZE,
    64,
    K_CGL_PFA_COLOR_FLOAT,
    K_CGL_PFA_NO_RECOVERY,
    K_CGL_PFA_ALLOW_OFFLINE_RENDERERS,
    0,
];

/// Fallback when the float pixel format is unavailable: 32-bit color.
pub const FALLBACK_PIXEL_FORMAT_ATTRIBUTES: &[i32] = &[
    K_CGL_PFA_OPENGL_PROFILE,
    K_CGL_OGL_VERSION_3_2_CORE,
    K_CGL_PFA_ACCELERATED,
    K_CGL_PFA_DOUBLE_BUFFER,
    K_CGL_PFA_COLOR_SIZE,
    32,
    K_CGL_PFA_NO_RECOVERY,
    K_CGL_PFA_ALLOW_OFFLINE_RENDERERS,
    0,
];

/// Port of `NuvioMainThreadPriorityLock` (`player_bridge.mm:568-604`): when the main
/// thread needs the layer lock, render-queue threads wait briefly so AppKit layout wins.
pub struct MainThreadPriorityLock {
    state: std::sync::Mutex<bool>,
    condition: std::sync::Condvar,
}

impl MainThreadPriorityLock {
    pub fn new() -> Self {
        Self {
            state: std::sync::Mutex::new(false),
            condition: std::sync::Condvar::new(),
        }
    }

    pub fn before_locking(&self, is_main_thread: bool) {
        let mut main_thread_needs_lock = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if is_main_thread {
            *main_thread_needs_lock = true;
        } else {
            while *main_thread_needs_lock {
                main_thread_needs_lock = self
                    .condition
                    .wait(main_thread_needs_lock)
                    .unwrap_or_else(|e| e.into_inner());
            }
        }
    }

    pub fn after_locked(&self, is_main_thread: bool) {
        if !is_main_thread {
            return;
        }
        let mut main_thread_needs_lock = self.state.lock().unwrap_or_else(|e| e.into_inner());
        *main_thread_needs_lock = false;
        self.condition.notify_all();
    }
}

impl Default for MainThreadPriorityLock {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn macos_render_options_match_upstream_order_and_values() {
        let options = render_option_overrides(1, crate::mpv_session::STREAM_LAVF_OPTIONS);
        let names: Vec<&str> = options.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "config",
                "osc",
                "input-default-bindings",
                "input-vo-keyboard",
                "keep-open",
                "sub-ass-override",
                "volume-max",
                "vo",
                "ao",
                "audio-channels",
                "stop-playback-on-init-failure",
                "hwdec",
                "gpu-hwdec-interop",
                "vd-lavc-software-fallback",
                "vd-lavc-threads",
                "target-colorspace-hint",
                "target-colorspace-hint-mode",
                "target-colorspace-hint-strict",
                "tone-mapping",
                "hdr-compute-peak",
                "dither-depth",
                "demuxer-max-bytes",
                "stream-lavf-o",
            ]
        );
        assert!(
            options
                .iter()
                .any(|(name, value)| name == "vo" && value == "libmpv")
        );
        assert!(
            options
                .iter()
                .any(|(name, value)| name == "ao" && value == "avfoundation,coreaudio,")
        );
    }

    #[test]
    fn decoder_priority_overrides_match_upstream() {
        assert!(render_option_overrides(2, "x").contains(&("hwdec".to_string(), "no".to_string())));
        assert!(
            render_option_overrides(0, "x")
                .contains(&("vd-lavc-software-fallback".to_string(), "no".to_string()))
        );
    }

    #[test]
    fn hdr_and_drawable_math_match_upstream() {
        assert_eq!(normalized_hdr_metadata_max_nits(f64::NAN), 1000.0);
        assert_eq!(normalized_hdr_metadata_max_nits(50.0), 1000.0);
        assert_eq!(normalized_hdr_metadata_max_nits(1600.0), 1600.0);
        assert_eq!(normalize_edr_max(0.0), 1.0);
        assert_eq!(hdr_target_peak_from_edr(1.0), 100.0);
        assert_eq!(hdr_target_peak_from_edr(1.6), 160.0);
        assert_eq!(hdr_target_peak_from_edr(200.0), 10000.0);
        assert_eq!(drawable_size(640.0, 360.0, 2.0), (1280, 720));
        assert_eq!(drawable_size(640.5, 360.5, 2.0), (1281, 721));
        assert_eq!(layer_buffer_depth(64, true), 16);
        assert_eq!(layer_buffer_depth(32, false), 8);
    }

    #[test]
    fn stream_options_apply_headers_and_clearkey_like_upstream() {
        let headers = vec!["User-Agent: Nuvio Test".to_string(), "X-Test: a,b\\c".to_string()];
        let clear_key = crate::mpv_session::clear_key_lavf_options(
            "00112233445566778899aabbccddeeff:ffeeddccbbaa99887766554433221100",
        );
        let options = stream_option_overrides(&headers, Some(&clear_key), 1);
        assert!(options.contains(&(
            "http-header-fields".to_string(),
            "User-Agent: Nuvio Test,X-Test: a\\,b\\\\c".to_string()
        )));
        assert!(options.contains(&("demuxer-lavf-o".to_string(), clear_key)));
        let none = stream_option_overrides(&[], Some(""), 1);
        assert!(!none.iter().any(|(name, _)| name == "http-header-fields"));
        assert!(!none.iter().any(|(name, _)| name == "demuxer-lavf-o"));
    }

    #[test]
    fn cgl_pixel_format_attributes_match_upstream() {
        assert_eq!(
            HDR_PIXEL_FORMAT_ATTRIBUTES,
            &[99, 0x3200, 73, 5, 8, 64, 58, 72, 96, 0]
        );
        assert_eq!(
            FALLBACK_PIXEL_FORMAT_ATTRIBUTES,
            &[99, 0x3200, 73, 5, 8, 32, 72, 96, 0]
        );
    }

    #[test]
    fn main_thread_priority_lock_blocks_background_until_main_releases() {
        use std::sync::Arc;
        use std::time::{Duration, Instant};
        let lock = Arc::new(MainThreadPriorityLock::new());
        lock.before_locking(true);
        let worker = {
            let lock = lock.clone();
            std::thread::spawn(move || {
                lock.before_locking(false);
                lock.after_locked(false);
            })
        };
        std::thread::sleep(Duration::from_millis(30));
        assert!(!worker.is_finished());
        lock.after_locked(true);
        let deadline = Instant::now() + Duration::from_secs(2);
        while !worker.is_finished() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(worker.is_finished());
        worker.join().unwrap();
    }

    #[test]
    fn hdr_detection_and_state_keys_match_upstream() {
        assert!(is_pq_gamma("pq"));
        assert!(is_pq_gamma("ST2084"));
        assert!(is_pq_gamma("smpte2084"));
        assert!(is_hlg_gamma("hlg"));
        assert!(!is_pq_gamma("bt.1886"));
        assert!(hdr_detected("pq", 1.6));
        assert!(hdr_detected("hlg", 2.0));
        assert!(!hdr_detected("pq", 1.0));
        assert!(!hdr_detected("gamma2.2", 2.0));
        assert_eq!(hdr_target_primaries(true, " Display-P3 "), "display-p3");
        assert_eq!(hdr_target_primaries(true, ""), "auto");
        assert_eq!(hdr_target_primaries(false, "bt.2020"), "auto");
        assert_eq!(
            hdr_state_key(true, "PQ", "display-p3", 1.6, 1600.0),
            "native-opengl-edr:pq:display-p3:1.60:1600"
        );
        assert_eq!(edr_layer_key(true, Some("bt.2020"), 1600.0), "hdr:bt.2020:1600");
        assert_eq!(edr_layer_key(false, None, 1.0), "sdr:auto:1000");
    }

    #[test]
    fn hdr_target_options_and_peak_candidates_match_upstream() {
        let hdr = hdr_target_options(true, "display-p3", 1600.0);
        assert_eq!(
            hdr,
            vec![
                ("target-colorspace-hint", "yes".to_string()),
                ("target-colorspace-hint-mode", "source".to_string()),
                ("target-colorspace-hint-strict", "no".to_string()),
                ("tone-mapping", "".to_string()),
                ("hdr-compute-peak", "no".to_string()),
                ("target-prim", "display-p3".to_string()),
                ("target-trc", "pq".to_string()),
                ("target-peak", "1600".to_string()),
            ]
        );
        let sdr = hdr_target_options(false, "auto", 1600.0);
        assert_eq!(sdr[1], ("target-colorspace-hint-mode", "target".to_string()));
        assert_eq!(sdr[3], ("tone-mapping", "auto".to_string()));
        assert_eq!(sdr[6], ("target-trc", "auto".to_string()));
        assert_eq!(sdr[7], ("target-peak", "auto".to_string()));
        assert_eq!(fixed_point_nits(65536.0 * 1600.0), 1600.0);
        assert_eq!(fixed_point_nits(65536.0 * 50.0), 0.0);
        assert_eq!(fixed_point_nits(-1.0), 0.0);
        assert_eq!(hdr_target_peak_from_candidates(1200.0, 900.0, 1.5), 1200.0);
        assert_eq!(hdr_target_peak_from_candidates(0.0, 900.0, 1.5), 900.0);
        assert_eq!(hdr_target_peak_from_candidates(0.0, 0.0, 1.6), 160.0);
    }
}
