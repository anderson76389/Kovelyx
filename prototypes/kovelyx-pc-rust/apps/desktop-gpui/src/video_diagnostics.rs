//! Read only decoder-reported properties. No source/title/track labels, I/O, or logging.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VideoDiagnostics {
    pub codec: Option<String>,
    pub decoded_size: Option<[u32; 2]>,
    pub pixel_format: Option<String>,
    pub hardware_pixel_format: Option<String>,
    pub transfer: Option<String>,
    pub primaries: Option<String>,
    pub matrix: Option<String>,
    pub range: Option<String>,
    pub decoder: Decoder,
    pub audio_codec: Option<String>,
    pub audio_channels: Option<u32>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Decoder {
    #[default]
    Unknown,
    Software,
    Hardware(String),
}

impl VideoDiagnostics {
    pub(super) fn read_mpv(read: impl Fn(&str) -> String) -> Self {
        // Decoder properties are enums/identifiers, not free-text metadata. Keep
        // unsupported or malformed values unavailable rather than echoing them.
        let token = |name| {
            let value = read(name);
            let value = value.trim();
            (!value.is_empty()
                && value.len() <= 32
                && value
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
                && ![
                    "unknown",
                    "none",
                    "auto",
                    "auto-copy",
                    "undefined",
                    "unspecified",
                    "n-a",
                ]
                .iter()
                .any(|unknown| value.eq_ignore_ascii_case(unknown)))
            .then(|| value.to_ascii_lowercase())
        };
        let dimension = |name| {
            read(name)
                .trim()
                .parse::<u32>()
                .ok()
                .filter(|n| *n > 0 && *n <= 65_536)
        };
        let width = dimension("video-dec-params/w");
        let height = dimension("video-dec-params/h");
        let decoded_size = width.zip(height).map(|(width, height)| [width, height]);
        if decoded_size.is_none() {
            return Self::default();
        }
        let decoder = match token("hwdec-current").as_deref() {
            Some("no") => Decoder::Software,
            Some(name)
                if [
                    "videotoolbox",
                    "d3d11va",
                    "dxva2",
                    "vaapi",
                    "vdpau",
                    "nvdec",
                    "cuda",
                    "vulkan",
                    "drm",
                    "mediacodec",
                    "rkmpp",
                    "d3d12va",
                    "mmal",
                ]
                .contains(&name.strip_suffix("-copy").unwrap_or(name)) =>
            {
                Decoder::Hardware(name.into())
            }
            _ => Decoder::Unknown,
        };
        Self {
            codec: token("video-format"),
            decoded_size,
            pixel_format: token("video-dec-params/pixelformat"),
            hardware_pixel_format: token("video-dec-params/hw-pixelformat"),
            transfer: token("video-params/gamma"),
            primaries: token("video-params/primaries"),
            matrix: token("video-params/colormatrix"),
            range: token("video-params/colorlevels"),
            decoder,
            audio_codec: token("audio-codec-name"),
            audio_channels: dimension("audio-params/channel-count").filter(|n| *n <= 64),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinguishes_unknown_software_and_reported_hardware_from_preferences() {
        let properties = |backend: &str, width: &str, format: &str| {
            VideoDiagnostics::read_mpv(|name| {
                match name {
                    "video-dec-params/w" => width,
                    "video-dec-params/h" => "2160",
                    "video-dec-params/pixelformat" => format,
                    "video-params/gamma" => "unknown",
                    "video-params/primaries" => "bt.709",
                    "hwdec-current" => backend,
                    _ => "",
                }
                .into()
            })
        };
        assert_eq!(properties("no", "", "yuv420p"), VideoDiagnostics::default());
        let sw = properties("no", "3840", "yuv420p");
        assert_eq!(sw.decoded_size, Some([3840, 2160]));
        assert_eq!(sw.decoder, Decoder::Software);
        assert!(sw.transfer.is_none());
        assert_eq!(sw.primaries.as_deref(), Some("bt.709"));
        assert_eq!(
            properties("auto-copy", "3840", "yuv420p").decoder,
            Decoder::Unknown
        );
        assert_eq!(properties("", "3840", "yuv420p").decoder, Decoder::Unknown);
        let hw = properties("d3d11va-copy", "3840", "https://fixture.invalid/token");
        assert_eq!(hw.decoder, Decoder::Hardware("d3d11va-copy".into()));
        assert!(hw.pixel_format.is_none());
    }
}
