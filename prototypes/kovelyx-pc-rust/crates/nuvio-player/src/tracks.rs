//! Track label formatting, ported 1:1 from `formatTrackTitle`, `channelLayoutName` and
//! `codecDisplayName` in `windows/player_bridge.cpp` (`upstream/Dev` @ `3bc13a527`).

/// Builds the label shown in the audio/subtitle panels, e.g. `English (5.1, E-AC-3)`.
#[allow(clippy::too_many_arguments)]
pub fn format_track_title(
    track_type: &str,
    index: i32,
    title: &str,
    language: &str,
    codec: &str,
    decoder_description: &str,
    channels: &str,
    channel_count: i64,
) -> String {
    let title = title.trim();
    let language = language.trim();
    let base = if !title.is_empty() {
        title.to_string()
    } else if !language.is_empty() {
        language.to_string()
    } else if track_type == "sub" {
        format!("Subtitle {}", index + 1)
    } else {
        format!("Track {}", index + 1)
    };

    let mut codec_name = if track_type == "sub" {
        String::new()
    } else {
        codec_display_name(codec)
    };
    if track_type != "sub" && codec_name.is_empty() {
        codec_name = codec_display_name(decoder_description);
    }
    let channel_name = if track_type == "audio" {
        channel_layout_name(channels, channel_count)
    } else {
        String::new()
    };

    let details: Vec<&str> = [channel_name.as_str(), codec_name.as_str()]
        .into_iter()
        .filter(|detail| !detail.is_empty() && !contains_case_insensitive(&base, detail))
        .collect();
    if details.is_empty() {
        base
    } else {
        format!("{base} ({})", details.join(", "))
    }
}

/// `Mono`, `Stereo`, `5.1`, `7.1`, `<n>ch` or the demuxer's own layout name.
pub fn channel_layout_name(channels: &str, channel_count: i64) -> String {
    let normalized = channels.trim();
    if !normalized.is_empty() && !normalized.to_lowercase().starts_with("unknown") {
        return match normalized.to_lowercase().as_str() {
            "mono" => "Mono".into(),
            "stereo" => "Stereo".into(),
            _ => normalized.to_string(),
        };
    }
    match channel_count {
        1 => "Mono".into(),
        2 => "Stereo".into(),
        6 => "5.1".into(),
        8 => "7.1".into(),
        count if count > 0 => format!("{count}ch"),
        _ => String::new(),
    }
}

/// Human codec name for a libmpv codec id or decoder description.
pub fn codec_display_name(value: &str) -> String {
    let raw = value.trim();
    if raw.is_empty() {
        return String::new();
    }
    let codec = raw.to_lowercase();
    let has = |needle: &str| codec.contains(needle);
    let name = if has("eac3") || has("e-ac-3") || has("e ac-3") {
        if has("joc") || has("atmos") {
            "E-AC-3-JOC"
        } else {
            "E-AC-3"
        }
    } else if has("truehd") || has("true hd") {
        "TrueHD"
    } else if has("ac3") || has("ac-3") {
        "AC-3"
    } else if has("dts-hd") || has("dtshd") || has("dts hd") {
        "DTS-HD"
    } else if has("dts") || codec == "dca" {
        "DTS"
    } else if has("aac") {
        "AAC"
    } else if has("mp3") || has("mpeg audio") {
        "MP3"
    } else if has("mp2") {
        "MP2"
    } else if has("opus") {
        "Opus"
    } else if has("vorbis") {
        "Vorbis"
    } else if has("flac") {
        "FLAC"
    } else if has("alac") {
        "ALAC"
    } else if has("pcm") || has("wav") {
        "WAV"
    } else if has("pgs") || has("hdmv") {
        "PGS"
    } else if has("subrip") || codec == "srt" {
        "SRT"
    } else if has("ass") || has("ssa") {
        "SSA"
    } else if has("webvtt") || codec == "vtt" {
        "VTT"
    } else if has("ttml") {
        "TTML"
    } else if has("mov_text") || has("tx3g") {
        "TX3G"
    } else if has("dvb") {
        "DVB"
    } else {
        return raw.to_string();
    };
    name.to_string()
}

fn contains_case_insensitive(haystack: &str, needle: &str) -> bool {
    haystack.to_lowercase().contains(&needle.to_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_label_combines_title_channels_and_codec() {
        assert_eq!(
            format_track_title("audio", 0, "English", "eng", "eac3", "", "5.1(side)", 6),
            "English (5.1(side), E-AC-3)"
        );
        assert_eq!(
            format_track_title("audio", 1, "", "jpn", "aac", "", "", 2),
            "jpn (Stereo, AAC)"
        );
    }

    #[test]
    fn details_already_in_title_are_not_repeated() {
        assert_eq!(
            format_track_title("audio", 0, "English TrueHD 7.1", "", "truehd", "", "7.1", 8),
            "English TrueHD 7.1"
        );
    }

    #[test]
    fn subtitles_never_show_codec_and_fall_back_to_numbering() {
        assert_eq!(
            format_track_title("sub", 2, "", "", "subrip", "", "", 0),
            "Subtitle 3"
        );
        assert_eq!(
            format_track_title("sub", 0, "Forced", "eng", "ass", "", "", 0),
            "Forced"
        );
        assert_eq!(format_track_title("audio", 4, "", "", "", "", "", 0), "Track 5");
    }

    #[test]
    fn decoder_description_is_used_when_codec_is_missing() {
        assert_eq!(
            format_track_title(
                "audio",
                0,
                "Main",
                "",
                "",
                "Dolby Digital Plus + Dolby Atmos (eac3 joc)",
                "",
                0
            ),
            "Main (E-AC-3-JOC)"
        );
    }

    #[test]
    fn channel_layouts() {
        assert_eq!(channel_layout_name("mono", 1), "Mono");
        assert_eq!(channel_layout_name("STEREO", 2), "Stereo");
        assert_eq!(channel_layout_name("unknown6", 6), "5.1");
        assert_eq!(channel_layout_name("", 8), "7.1");
        assert_eq!(channel_layout_name("", 3), "3ch");
        assert_eq!(channel_layout_name("", 0), "");
    }

    #[test]
    fn codec_names() {
        for (input, expected) in [
            ("ac3", "AC-3"),
            ("dts-hd ma", "DTS-HD"),
            ("dca", "DTS"),
            ("hdmv_pgs_subtitle", "PGS"),
            ("webvtt", "VTT"),
            ("mov_text", "TX3G"),
            ("pcm_s24le", "WAV"),
            ("some-new-codec", "some-new-codec"),
            ("  ", ""),
        ] {
            assert_eq!(codec_display_name(input), expected, "{input}");
        }
    }
}
