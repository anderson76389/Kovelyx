//! `PlayerMediaInfo.kt` and `PlaybackMatchText.kt`: the libmpv media facts and the
//! playback/meta text used to match player title badges.

use std::sync::LazyLock;

use regex::Regex;

use crate::badges::{StreamBadge, StreamBadgeSettings, compile, matched_player_badges};

/// `PlayerMediaInfo`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PlayerMediaInfo {
    pub video_codec: Option<String>,
    pub video_width: Option<i32>,
    pub video_height: Option<i32>,
    pub video_frame_rate: Option<f32>,
    pub video_bitrate: Option<i32>,
    pub audio_codec: Option<String>,
    pub audio_channels: Option<i32>,
    pub audio_sample_rate: Option<i32>,
    pub audio_profiles: Vec<String>,
    pub hdr: Vec<String>,
    pub bit_depth: Option<i32>,
}

/// `mpvMediaInfo(property)`: reads the libmpv properties of the active playback.
pub fn mpv_media_info(property: impl Fn(&str) -> Option<String>) -> PlayerMediaInfo {
    let positive_i32 = |name: &str| {
        property(name)
            .and_then(|value| value.parse::<i32>().ok())
            .filter(|value| *value > 0)
    };
    let video_codec = property("current-tracks/video/codec").and_then(|codec| mpv_codec_label(&codec));
    let audio_codec = property("current-tracks/audio/codec").and_then(|codec| mpv_codec_label(&codec));
    let video_frame_rate = property("container-fps")
        .and_then(|value| value.parse::<f32>().ok())
        .filter(|value| *value > 0.0);
    let video_bitrate = property("video-bitrate")
        .and_then(|value| value.parse::<f64>().ok())
        .map(|value| value as i32)
        .filter(|value| *value > 0);
    let audio_profiles = property("current-tracks/audio/codec-profile")
        .into_iter()
        .collect::<Vec<_>>();
    let mut hdr = Vec::new();
    if property("current-tracks/video/dolby-vision-profile").is_some_and(|value| !value.trim().is_empty()) {
        hdr.push("DV".to_string());
    }
    match property("video-params/gamma").as_deref() {
        Some("pq") => hdr.push("HDR10".to_string()),
        Some("hlg") => hdr.push("HLG".to_string()),
        _ => {}
    }
    let bit_depth = property("video-params/pixelformat").and_then(|format| mpv_bit_depth(&format));
    PlayerMediaInfo {
        video_codec,
        video_width: positive_i32("video-params/w"),
        video_height: positive_i32("video-params/h"),
        video_frame_rate,
        video_bitrate,
        audio_codec,
        audio_channels: positive_i32("audio-params/channel-count"),
        audio_sample_rate: positive_i32("audio-params/samplerate"),
        audio_profiles,
        hdr,
        bit_depth,
    }
}

fn mpv_bit_depth(pixel_format: &str) -> Option<i32> {
    if pixel_format.contains("12") {
        Some(12)
    } else if pixel_format.contains("10") {
        Some(10)
    } else {
        None
    }
}

/// `mpvCodecLabel`.
fn mpv_codec_label(codec: &str) -> Option<String> {
    let normalized = codec.trim().to_lowercase();
    match normalized.as_str() {
        "" => None,
        "h264" => Some("AVC".to_string()),
        "ac3" => Some("AC-3".to_string()),
        "eac3" => Some("E-AC-3".to_string()),
        "truehd" => Some("TrueHD".to_string()),
        "opus" => Some("Opus".to_string()),
        "vorbis" => Some("Vorbis".to_string()),
        "dts" => Some("DTS".to_string()),
        _ if normalized.starts_with("pcm") => Some("PCM".to_string()),
        _ => Some(codec.trim().to_uppercase()),
    }
}

/// `playbackMatchText`.
pub fn playback_match_text(info: &PlayerMediaInfo, languages: &[String]) -> String {
    let mut tokens: Vec<String> = Vec::new();
    let mut push = |token: &str| {
        if !tokens.iter().any(|existing| existing == token) {
            tokens.push(token.to_string());
        }
    };
    for token in resolution_tokens(info) {
        push(&token);
    }
    for token in video_codec_tokens(info.video_codec.as_deref()) {
        push(&token);
    }
    if info.hdr.iter().any(|value| value == "DV") {
        for token in ["DV", "DoVi", "Dolby Vision"] {
            push(token);
        }
    }
    if info.hdr.iter().any(|value| value == "HDR10") {
        for token in ["HDR", "HDR10"] {
            push(token);
        }
    }
    if info.hdr.iter().any(|value| value == "HLG") {
        for token in ["HDR", "HLG"] {
            push(token);
        }
    }
    if let Some(bit_depth) = info.bit_depth.or_else(|| (!info.hdr.is_empty()).then_some(10)) {
        push(&format!("{bit_depth}bit"));
    }
    for token in audio_tokens(info.audio_codec.as_deref(), &info.audio_profiles) {
        push(&token);
    }
    if let Some(token) = channels_token(info.audio_channels) {
        push(token);
    }
    for language in languages {
        push(language);
    }
    tokens.join(" ")
}

fn resolution_tokens(info: &PlayerMediaInfo) -> Vec<String> {
    let Some(width) = info.video_width else {
        return Vec::new();
    };
    let Some(height) = info.video_height else {
        return Vec::new();
    };
    let tokens = if width >= 3800 || height >= 2100 {
        vec!["2160p", "4K", "UHD"]
    } else if width >= 2500 || height >= 1400 {
        vec!["1440p", "2K"]
    } else if width >= 1900 || height >= 1000 {
        vec!["1080p", "FHD"]
    } else if width >= 1260 || height >= 700 {
        vec!["720p"]
    } else {
        return vec![format!("{height}p"), "SD".to_string()];
    };
    tokens.into_iter().map(str::to_string).collect()
}

fn video_codec_tokens(codec: Option<&str>) -> Vec<String> {
    let Some(codec) = codec else {
        return Vec::new();
    };
    match codec.to_uppercase().as_str() {
        "HEVC" => ["HEVC", "H.265", "H265", "x265"]
            .into_iter()
            .map(str::to_string)
            .collect(),
        "AVC" => ["AVC", "H.264", "H264", "x264"]
            .into_iter()
            .map(str::to_string)
            .collect(),
        _ => vec![codec.to_string()],
    }
}

fn audio_tokens(codec: Option<&str>, profiles: &[String]) -> Vec<String> {
    let Some(codec) = codec else {
        return Vec::new();
    };
    let label = codec.to_uppercase();
    let profile_labels: Vec<String> = profiles.iter().map(|profile| profile.to_uppercase()).collect();
    let mut tokens = Vec::new();
    if label.starts_with("E-AC-3") {
        tokens.extend(["DD+", "DDP", "EAC3"].into_iter().map(str::to_string));
    } else if label == "AC-3" {
        tokens.extend(["DD", "AC3"].into_iter().map(str::to_string));
    } else if label == "AC-4" {
        tokens.extend(["AC-4", "AC4"].into_iter().map(str::to_string));
    } else if label.starts_with("DTS") {
        tokens.push("DTS".to_string());
        if label.contains("HD") || profile_labels.iter().any(|profile| profile.contains("DTS-HD")) {
            tokens.push("DTS-HD".to_string());
        }
        if profile_labels.iter().any(|profile| profile.contains("MA")) {
            tokens.push("DTS-HD MA".to_string());
        }
        if profile_labels.iter().any(|profile| profile.contains("DTS:X")) {
            tokens.push("DTS:X".to_string());
        }
    } else {
        tokens.push(codec.to_string());
    }
    if label.ends_with("JOC") || profile_labels.iter().any(|profile| profile.contains("ATMOS")) {
        tokens.push("Atmos".to_string());
    }
    tokens
}

fn channels_token(channels: Option<i32>) -> Option<&'static str> {
    match channels {
        Some(1) => Some("1.0"),
        Some(2) => Some("2.0"),
        Some(6) => Some("5.1"),
        Some(8) => Some("7.1"),
        _ => None,
    }
}

/// `refinePlaybackText`: adds details the decoder cannot report when the filename/track label
/// confirms them while the decoder already confirms the base format.
pub fn refine_playback_text(decoder_text: &str, metadata: &[String]) -> String {
    if decoder_text.trim().is_empty() || metadata.is_empty() {
        return decoder_text.to_string();
    }
    let joined = metadata.join(" ");
    let meta_lower = joined.to_lowercase();
    let mut extra: Vec<&str> = Vec::new();
    let has_eac3_or_truehd = decoder_text.contains("DD+")
        || decoder_text.contains("DDP")
        || decoder_text.contains("EAC3")
        || decoder_text.contains("TrueHD");
    if has_eac3_or_truehd && !decoder_text.contains("Atmos") && meta_lower.contains("atmos") {
        extra.push("Atmos");
    }
    if decoder_text.contains("DTS-HD")
        && !decoder_text.contains("DTS-HD MA")
        && DTS_HD_MA_RE.is_match(&joined)
    {
        extra.push("DTS-HD MA");
    }
    if decoder_text.contains("DTS") && !decoder_text.contains("DTS:X") && DTS_X_RE.is_match(&joined) {
        extra.push("DTS:X");
    }
    if decoder_text.contains("HDR10") && !decoder_text.contains("HDR10+") && HDR10_PLUS_RE.is_match(&joined) {
        extra.push("HDR10+");
    }
    if extra.is_empty() {
        return decoder_text.to_string();
    }
    format!("{decoder_text} {}", extra.join(" "))
}

static DTS_HD_MA_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)dts-?hd[ ._-]?ma\b|master[ ._-]?audio").expect("static regex"));
static DTS_X_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\bdts[ ._:-]?x\b").expect("static regex"));
static HDR10_PLUS_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\bhdr10\+").expect("static regex"));

/// `PlayerScreenRuntime.rememberPlayerBadges`: the image badges for the playing video/audio,
/// matched against the decoder text refined by the filename/stream title.
pub fn player_title_badges(
    settings: &StreamBadgeSettings,
    info: &PlayerMediaInfo,
    languages: &[String],
    meta_candidates: &[String],
) -> Vec<StreamBadge> {
    if !settings.show_in_player {
        return Vec::new();
    }
    let rules = settings.rules.for_player(&settings.player_badge_source);
    let filters = compile(&rules);
    player_title_badges_with_filters(
        settings.show_in_player,
        &filters,
        info,
        languages,
        meta_candidates,
    )
}

/// Player badges from filters already compiled off the event handler (PlayerBadges.kt).
pub fn player_title_badges_with_filters(
    show_in_player: bool,
    filters: &[crate::badges::CompiledStreamBadgeFilter],
    info: &PlayerMediaInfo,
    languages: &[String],
    meta_candidates: &[String],
) -> Vec<StreamBadge> {
    if !show_in_player {
        return Vec::new();
    }
    let text = playback_match_text(info, languages);
    let refined = refine_playback_text(&text, meta_candidates);
    let playback_candidate = (!refined.trim().is_empty()).then_some(refined);
    matched_player_badges(playback_candidate.as_deref(), meta_candidates, filters)
        .into_iter()
        .filter(|badge| !badge.image_url.trim().is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::badges::{
        StreamBadgeFilter, StreamBadgeImport, StreamBadgeRules, compile, matched_badges_from_candidates,
        matched_player_badges,
    };

    fn upstream_filters() -> Vec<crate::badges::CompiledStreamBadgeFilter> {
        compile(&StreamBadgeRules {
            imports: vec![StreamBadgeImport {
                source_url: "https://example.com/badges.json".into(),
                filters: vec![
                    test_filter("4K", r"(?i)\b(2160p|4k)\b"),
                    test_filter("WebDL", r"(?i)\bweb[-. ]?dl\b"),
                    test_filter("Vision", r"(?i)\b(dv|dovi|dolby[ .]?vision)\b"),
                    test_filter("HDR", r"(?i)\bhdr(10)?\b"),
                    test_filter("10bit", r"(?i)\b10[ -]?bit\b"),
                    test_filter("HEVC", r"(?i)\b(hevc|[xh][ .]?265)\b"),
                    test_filter("Atmos", r"(?i)\batmos\b"),
                    test_filter("English", r"(?i)\b(eng|english)\b"),
                ],
                ..Default::default()
            }],
        })
    }

    fn test_filter(name: &str, pattern: &str) -> StreamBadgeFilter {
        StreamBadgeFilter {
            name: name.into(),
            pattern: pattern.into(),
            image_url: format!("https://example.com/{name}.png"),
            ..Default::default()
        }
    }

    fn upstream_names(info: &PlayerMediaInfo, languages: &[String]) -> Vec<String> {
        let text = playback_match_text(info, languages);
        matched_badges_from_candidates(&[text], &upstream_filters())
            .into_iter()
            .map(|badge| badge.name)
            .collect()
    }

    #[test]
    fn matches_what_is_playing() {
        let info = PlayerMediaInfo {
            video_codec: Some("HEVC".into()),
            video_width: Some(3840),
            video_height: Some(1600),
            audio_codec: Some("E-AC-3-JOC".into()),
            audio_channels: Some(6),
            hdr: vec!["DV".into(), "HDR10".into()],
            bit_depth: Some(10),
            ..Default::default()
        };
        assert_eq!(
            upstream_names(&info, &["eng".into()]),
            vec!["4K", "Vision", "HDR", "10bit", "HEVC", "Atmos", "English"]
        );
    }

    #[test]
    fn skips_badges_the_playback_does_not_have() {
        let info = PlayerMediaInfo {
            video_codec: Some("AVC".into()),
            video_width: Some(1920),
            video_height: Some(1080),
            audio_codec: Some("AAC".into()),
            audio_channels: Some(2),
            ..Default::default()
        };
        assert!(upstream_names(&info, &[]).is_empty());
    }

    #[test]
    fn reads_atmos_from_mpv_audio_profile() {
        let info = PlayerMediaInfo {
            audio_codec: Some("TrueHD".into()),
            audio_profiles: vec!["Dolby TrueHD + Dolby Atmos".into()],
            ..Default::default()
        };
        assert_eq!(upstream_names(&info, &[]), vec!["Atmos"]);
    }

    #[test]
    fn uses_the_pack_chosen_for_the_player() {
        let stream_pack = StreamBadgeImport {
            source_url: "https://example.com/stream.json".into(),
            filters: vec![test_filter("Stream4K", "\u{2063}\u{200b}\u{2063}")],
            ..Default::default()
        };
        let player_pack = StreamBadgeImport {
            source_url: "https://example.com/player.json".into(),
            filters: vec![test_filter("Player4K", r"(?i)\b2160p\b")],
            ..Default::default()
        };
        let rules = StreamBadgeRules {
            imports: vec![stream_pack, player_pack],
        }
        .normalized();
        let text = playback_match_text(
            &PlayerMediaInfo {
                video_width: Some(3840),
                video_height: Some(2160),
                ..Default::default()
            },
            &[],
        );
        let names_for = |source: &str| -> Vec<String> {
            let filters = compile(&rules.for_player(source));
            matched_badges_from_candidates(std::slice::from_ref(&text), &filters)
                .into_iter()
                .map(|badge| badge.name)
                .collect()
        };
        assert!(names_for("").is_empty());
        assert_eq!(names_for("https://example.com/player.json"), vec!["Player4K"]);
        assert!(names_for("https://example.com/removed.json").is_empty());
    }

    #[test]
    fn shows_nothing_before_playback_info_loads() {
        assert!(upstream_names(&PlayerMediaInfo::default(), &[]).is_empty());
    }

    #[test]
    fn dts_hd_ma_not_triggered_by_german_label() {
        let info = mpv_media_info(|name| match name {
            "current-tracks/audio/codec" => Some("dts".into()),
            "current-tracks/audio/codec-profile" => Some("DTS-HD HRA".into()),
            "audio-params/channel-count" => Some("8".into()),
            _ => None,
        });
        let text = playback_match_text(&info, &["ger".into(), "German".into()]);
        assert!(
            !text.contains("DTS-HD MA"),
            "DTS-HD MA should not appear for German DTS-HD HRA"
        );
        assert!(text.contains("DTS-HD"), "DTS-HD should still appear");
    }

    #[test]
    fn dts_hd_ma_and_dts_x_both_appear() {
        let info = PlayerMediaInfo {
            audio_codec: Some("DTS".into()),
            audio_profiles: vec!["DTS-HD MA".into(), "DTS:X".into()],
            audio_channels: Some(8),
            ..Default::default()
        };
        let text = playback_match_text(&info, &[]);
        assert!(text.contains("DTS-HD MA"));
        assert!(text.contains("DTS:X"));
    }

    #[test]
    fn pcm_variants_map_to_pcm_via_mpv() {
        let info = mpv_media_info(|name| match name {
            "current-tracks/audio/codec" => Some("pcm_s24le".into()),
            _ => None,
        });
        assert_eq!(info.audio_codec.as_deref(), Some("PCM"));
    }

    #[test]
    fn group_exclusion_skips_filename_lang_when_decoder_matches() {
        let filters = compile(&StreamBadgeRules {
            imports: vec![StreamBadgeImport {
                source_url: "https://example.com/badges.json".into(),
                filters: vec![
                    StreamBadgeFilter {
                        group_id: "Language".into(),
                        ..test_filter("English", r"(?i)\benglish\b")
                    },
                    StreamBadgeFilter {
                        group_id: "Language".into(),
                        ..test_filter("Polish", r"(?i)\bpol\b")
                    },
                    StreamBadgeFilter {
                        group_id: "Source".into(),
                        ..test_filter("WebDL", r"(?i)\bweb[-.]?dl\b")
                    },
                ],
                ..Default::default()
            }],
        });
        let badges: Vec<String> = matched_player_badges(
            Some("DD+ 5.1 English"),
            &["Movie.POL.ENG.WebDL.mkv".into()],
            &filters,
        )
        .into_iter()
        .map(|badge| badge.name)
        .collect();
        assert!(badges.contains(&"English".to_string()));
        assert!(!badges.contains(&"Polish".to_string()));
        assert!(badges.contains(&"WebDL".to_string()));
    }

    #[test]
    fn refine_adds_atmos_from_filename_when_decoder_has_eac3() {
        let refined = refine_playback_text("DD+ DDP EAC3 5.1", &["Movie.2160p.DDP5.1.Atmos.mkv".into()]);
        assert!(refined.contains("Atmos"));
    }

    #[test]
    fn refine_adds_dts_x_from_filename_when_decoder_has_dts_hd() {
        let refined = refine_playback_text("DTS DTS-HD 7.1", &["Movie.2160p.DTS-X.mkv".into()]);
        assert!(refined.contains("DTS:X"));
    }

    #[test]
    fn refine_does_not_add_atmos_without_matching_base_codec() {
        let refined = refine_playback_text("AAC 2.0", &["Movie.Atmos.mkv".into()]);
        assert!(!refined.contains("Atmos"));
    }

    #[test]
    fn order_restored_to_pack_filter_order_with_shared_image_url() {
        let filters = compile(&StreamBadgeRules {
            imports: vec![StreamBadgeImport {
                source_url: "https://example.com/badges.json".into(),
                filters: vec![
                    test_filter("Remux", r"(?i)\bremux\b"),
                    test_filter("HEVC", r"(?i)\bhevc\b"),
                    StreamBadgeFilter {
                        image_url: "hevc.png".into(),
                        ..test_filter("HEVC-alt", r"(?i)\bh\.?265\b")
                    },
                ],
                ..Default::default()
            }],
        });
        let badges = matched_player_badges(Some("HEVC 2160p"), &["Movie.Remux.mkv".into()], &filters);
        assert_eq!(badges[0].name, "Remux");
        assert_eq!(badges[1].name, "HEVC");
    }

    #[test]
    fn decoder_info_maps_to_upstream_tokens() {
        let info = PlayerMediaInfo {
            video_codec: Some("HEVC".into()),
            video_width: Some(3840),
            video_height: Some(2160),
            video_frame_rate: Some(23.976),
            video_bitrate: None,
            audio_codec: Some("E-AC-3".into()),
            audio_channels: Some(6),
            audio_sample_rate: Some(48000),
            audio_profiles: vec!["Dolby Digital Plus with Dolby Atmos".into()],
            hdr: vec!["HDR10".into()],
            bit_depth: Some(10),
        };
        let text = playback_match_text(&info, &["English".into()]);
        assert_eq!(
            text,
            "2160p 4K UHD HEVC H.265 H265 x265 HDR HDR10 10bit DD+ DDP EAC3 Atmos 5.1 English"
        );
        let refined = refine_playback_text("2160p HEVC HDR10 DDP 5.1", &["Movie.2024.HDR10+.mkv".into()]);
        assert_eq!(refined, "2160p HEVC HDR10 DDP 5.1 HDR10+");
    }

    #[test]
    fn mpv_property_mapping_matches_player_media_info() {
        let properties = |name: &str| match name {
            "current-tracks/video/codec" => Some("h264".into()),
            "video-params/w" => Some("1920".into()),
            "video-params/h" => Some("1080".into()),
            "audio-params/channel-count" => Some("2".into()),
            "current-tracks/audio/codec" => Some("dts".into()),
            "current-tracks/video/dolby-vision-profile" => Some("8".into()),
            "video-params/gamma" => Some("pq".into()),
            "video-params/pixelformat" => Some("yuv420p10le".into()),
            _ => None,
        };
        let info = mpv_media_info(properties);
        assert_eq!(info.video_codec.as_deref(), Some("AVC"));
        assert_eq!(info.audio_codec.as_deref(), Some("DTS"));
        assert_eq!(info.hdr, vec!["DV".to_string(), "HDR10".to_string()]);
        assert_eq!(info.bit_depth, Some(10));
        let text = playback_match_text(&info, &[]);
        assert!(text.contains("1080p FHD"));
        assert!(text.contains("DV DoVi Dolby Vision HDR HDR10 10bit DTS 2.0"));
    }
}
