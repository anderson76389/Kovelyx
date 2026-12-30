//! The upstream `DebridStreamPresentationTest` cases (addon names are generic here).

use nuvio_core::badges::StreamBadge;
use nuvio_core::streams::{
    StreamBehaviorHints, StreamClientResolve, StreamClientResolveParsed, StreamClientResolveRaw,
    StreamClientResolveStream, StreamDebridCacheState, StreamDebridCacheStatus, StreamItem,
};

use super::*;
use crate::debrid::models::{PREMIUMIZE_ID, TORBOX_ID};

fn settings(provider: &str) -> DebridSettings {
    let mut settings = DebridSettings {
        enabled: true,
        ..DebridSettings::default()
    };
    settings.provider_api_keys.insert(provider.into(), "key".into());
    settings
}

fn local_torbox(name: &str, filename: &str, size: i64, state: StreamDebridCacheState) -> StreamItem {
    StreamItem {
        name: Some(name.into()),
        info_hash: Some(format!("abcdef1234567890abcdef1234567890abcdef12{size}")[..40].to_owned()),
        addon_name: "Addon".into(),
        addon_id: "addon:test".into(),
        behavior_hints: StreamBehaviorHints {
            filename: Some(filename.into()),
            video_size: Some(size),
            ..StreamBehaviorHints::default()
        },
        debrid_cache_status: Some(StreamDebridCacheStatus {
            provider_id: TORBOX_ID.into(),
            provider_name: "Torbox".into(),
            state,
            cached_name: Some(filename.into()),
            cached_size: Some(size),
        }),
        ..StreamItem::default()
    }
}

fn cached(name: &str, filename: &str, size: i64) -> StreamItem {
    local_torbox(name, filename, size, StreamDebridCacheState::Cached)
}

fn premiumize_direct(name: &str, filename: &str, size: i64, title: Option<&str>) -> StreamItem {
    StreamItem {
        name: Some(name.into()),
        addon_name: "Addon".into(),
        addon_id: "addon:other".into(),
        client_resolve: Some(StreamClientResolve {
            kind: Some("debrid".into()),
            service: Some(PREMIUMIZE_ID.into()),
            filename: Some(filename.into()),
            title: title.map(str::to_owned),
            is_cached: Some(true),
            stream: Some(StreamClientResolveStream {
                raw: Some(StreamClientResolveRaw {
                    filename: Some(filename.into()),
                    size: Some(size),
                    parsed: Some(StreamClientResolveParsed {
                        resolution: Some("2160p".into()),
                        ..StreamClientResolveParsed::default()
                    }),
                    ..StreamClientResolveRaw::default()
                }),
            }),
            ..StreamClientResolve::default()
        }),
        ..StreamItem::default()
    }
}

fn names(streams: &[StreamItem]) -> Vec<&str> {
    streams
        .iter()
        .map(|stream| stream.name.as_deref().unwrap_or_default())
        .collect()
}

fn url_stream(name: &str, url: &str) -> StreamItem {
    StreamItem {
        name: Some(name.into()),
        url: Some(url.into()),
        addon_name: "Addon".into(),
        addon_id: "addon:test".into(),
        ..StreamItem::default()
    }
}

#[test]
fn formats_cached_addon_torrent_streams_with_custom_templates() {
    let stream = cached(
        "Torrent",
        "Lost.S01E01.2160p.WEB-DL.H265.AAC-NAKSU.mkv",
        8_589_934_592,
    );
    let settings = DebridSettings {
        stream_name_template:
            "{stream.resolution} {service.shortName} {service.cached::istrue[\"Ready\"||\"Not Ready\"]}"
                .into(),
        stream_description_template:
            "{stream.quality} {stream.encode}\n{stream.size::bytes}\n{stream.filename}".into(),
        ..settings(TORBOX_ID)
    };
    let formatted = format(&stream, &settings);
    assert_eq!(formatted.name.as_deref(), Some("2160p TB Ready"));
    let description = formatted.description.unwrap_or_default();
    assert!(description.contains("WEB-DL HEVC"));
    assert!(description.contains("8 GB"));
    assert!(description.contains("Lost.S01E01.2160p.WEB-DL.H265.AAC-NAKSU.mkv"));
}

#[test]
fn blank_templates_preserve_original_stream_name_and_description() {
    let mut stream = cached(
        "Original torrent",
        "Movie.2026.1080p.WEB-DL.H265-GRP.mkv",
        4_000_000_000,
    );
    stream.description = Some("Original addon details".into());
    let settings = DebridSettings {
        stream_name_template: String::new(),
        stream_description_template: String::new(),
        ..settings(TORBOX_ID)
    };
    let formatted = format(&stream, &settings);
    assert_eq!(formatted.name.as_deref(), Some("Original torrent"));
    assert_eq!(formatted.description.as_deref(), Some("Original addon details"));
}

#[test]
fn formats_existing_stream_badges_in_template_values() {
    let mut stream = cached(
        "Torrent",
        "Movie.2024.2160p.BluRay.REMUX.TrueHD.7.1-GRP.mkv",
        40_000_000_000,
    );
    stream.badges = vec![StreamBadge {
        name: "TRUEHD".into(),
        image_url: "https://example.test/truehd.png".into(),
        tag_color: String::new(),
        tag_style: String::new(),
        text_color: String::new(),
        border_color: String::new(),
    }];
    let settings = DebridSettings {
        stream_name_template: "{stream.rseMatched::join(' | ')}".into(),
        stream_description_template: "{stream.regexMatched::~TRUEHD[\"has-truehd\"||\"missing-truehd\"]}"
            .into(),
        ..settings(TORBOX_ID)
    };
    let formatted = format(&stream, &settings);
    assert_eq!(formatted.name.as_deref(), Some("TRUEHD"));
    assert_eq!(formatted.description.as_deref(), Some("has-truehd"));
    assert_eq!(formatted.badges.len(), 1);
}

#[test]
fn default_formatter_replaces_addon_source_labels_for_managed_streams() {
    let stream = premiumize_direct(
        "[P2P] Some Addon 2160p - PM Instant",
        "The.Boys.S03E01.Payback.2160p.WEB-DL.H265.mkv",
        12_000_000_000,
        None,
    );
    let presented = apply(vec![stream], &settings(PREMIUMIZE_ID));
    let name = presented[0].name.clone().unwrap_or_default();
    assert_eq!(name, "2160p PM Instant");
    assert!(!name.to_lowercase().contains("p2p"));
    assert!(!name.to_lowercase().contains("addon"));
}

fn three() -> Vec<StreamItem> {
    vec![
        cached("Low", "Movie.720p.BluRay.x264-GRP.mkv", 4_000_000_000),
        cached("Large", "Movie.2160p.BluRay.REMUX.HEVC-GRP.mkv", 40_000_000_000),
        cached("Mid", "Movie.1080p.WEB-DL.HEVC-GRP.mkv", 10_000_000_000),
    ]
}

#[test]
fn preserves_original_addon_order_by_default() {
    let presented = apply(three(), &settings(TORBOX_ID));
    assert_eq!(
        names(&presented),
        ["720p TB Instant", "2160p TB Instant", "1080p TB Instant"]
    );
}

#[test]
fn sorts_by_best_quality_when_quality_criteria_are_selected() {
    let settings = DebridSettings {
        stream_preferences: DebridStreamPreferences {
            sort_criteria: DebridStreamSortCriterion::default_order(),
            ..DebridStreamPreferences::default()
        },
        ..settings(TORBOX_ID)
    };
    let presented = apply(three(), &settings);
    assert_eq!(
        names(&presented),
        ["2160p TB Instant", "1080p TB Instant", "720p TB Instant"]
    );
}

#[test]
fn applies_debrid_sort_filters_and_limits_without_removing_normal_urls() {
    let mut streams = three();
    streams.push(url_stream(
        "Resolved addon URL",
        "https://example.test/video.m3u8",
    ));
    let settings = DebridSettings {
        stream_max_results: 2,
        stream_sort_mode: DebridStreamSortMode::QualityDesc,
        stream_minimum_quality: DebridStreamMinimumQuality::P1080,
        stream_codec_filter: DebridStreamCodecFilter::Hevc,
        ..settings(TORBOX_ID)
    };
    let presented = apply(streams, &settings);
    assert_eq!(
        names(&presented),
        ["2160p TB Instant", "1080p TB Instant", "Resolved addon URL"]
    );
}

#[test]
fn hides_addon_torrent_streams_that_are_not_cached() {
    let streams = vec![
        cached("Cached", "Movie.1080p.WEB-DL.HEVC-GRP.mkv", 10_000_000_000),
        local_torbox(
            "Uncached",
            "Movie.2160p.WEB-DL.HEVC-GRP.mkv",
            20_000_000_000,
            StreamDebridCacheState::NotCached,
        ),
    ];
    assert_eq!(names(&apply(streams, &settings(TORBOX_ID))), ["1080p TB Instant"]);
}

#[test]
fn leaves_cloud_service_results_untouched_when_link_resolving_is_off() {
    let streams = vec![local_torbox(
        "Uncached",
        "Movie.2160p.WEB-DL.HEVC-GRP.mkv",
        20_000_000_000,
        StreamDebridCacheState::NotCached,
    )];
    let settings = DebridSettings {
        enabled: false,
        ..settings(TORBOX_ID)
    };
    assert_eq!(names(&apply(streams, &settings)), ["Uncached"]);
}

#[test]
fn formats_filtered_debrid_streams_with_the_facts_computed_while_filtering() {
    let settings = DebridSettings {
        stream_preferences: DebridStreamPreferences {
            excluded_encodes: vec![DebridStreamEncode::Avc],
            ..DebridStreamPreferences::default()
        },
        stream_name_template: "{stream.resolution} {stream.quality} {stream.encode}".into(),
        stream_description_template: "{stream.filename}".into(),
        ..settings(TORBOX_ID)
    };
    let passthrough = url_stream("Regular", "https://example.com/movie.mkv");
    let debrid = vec![
        cached(
            "Torrent",
            "Movie.2023.1080p.WEB-DL.DDP5.1.x265-GRP.mkv",
            4_000_000_000,
        ),
        cached(
            "Torrent",
            "Movie.2023.2160p.BluRay.Remux.DV.HDR.HEVC.DTS-HD.MA-SGF.mkv",
            40_000_000_000,
        ),
        cached(
            "Torrent",
            "Movie.2023.720p.WEBRip.AAC.x264-GRP.mkv",
            1_000_000_000,
        ),
        cached("Torrent", "Movie.2023.1440p.HDTV.HDR.AV1.mkv", 6_000_000_000),
    ];
    let mut streams = debrid.clone();
    streams.push(passthrough.clone());
    let presented = apply(streams, &settings);
    let mut expected: Vec<StreamItem> = apply_preferences(debrid, &settings)
        .iter()
        .map(|stream| format(stream, &settings))
        .collect();
    expected.push(passthrough);
    assert_eq!(presented, expected);
    assert_eq!(
        names(&presented[..3]),
        ["1080p WEB-DL HEVC", "2160p BluRay REMUX HEVC", "1440p HDTV AV1"]
    );
}

fn languages_of(filename: &str) -> Vec<DebridStreamLanguage> {
    facts(
        &cached("Torrent", filename, 1_000_000_000),
        &DebridStreamPreferences::default(),
    )
    .languages
}

#[test]
fn reads_languages_from_release_name_words_when_the_stream_has_no_parsed_languages() {
    use DebridStreamLanguage::*;
    assert_eq!(
        languages_of("Movie.2023.1080p.WEB-DL.ITA.ENG.x264-GRP.mkv"),
        [En, It]
    );
    assert_eq!(
        languages_of("Movie.2023.TRUEFRENCH.1080p.WEB-DL.x265-GRP.mkv"),
        [Fr]
    );
    assert_eq!(languages_of("Movie.2023.FRENCH.1080p.WEB-DL.x265-GRP.mkv"), [Fr]);
    assert_eq!(
        languages_of("Movie.2023.German.DL.1080p.BluRay.x264-GRP.mkv"),
        [De]
    );
    assert_eq!(languages_of("Movie (2023) [BluRay][Castellano].mkv"), [Es]);
    assert_eq!(
        languages_of("Movie.2023.MULTI.1080p.BluRay.x264-GRP.mkv"),
        [Multi]
    );
    assert!(languages_of("Por.Siempre.2023.1080p.WEB-DL.x264-GRP.mkv").is_empty());
    assert!(languages_of("Movie.2023.1080p.WEB-DL.x264-GRP.mkv").is_empty());
}

fn with_parsed(mut stream: StreamItem, change: impl FnOnce(&mut StreamClientResolveParsed)) -> StreamItem {
    let parsed = stream
        .client_resolve
        .as_mut()
        .and_then(|resolve| resolve.stream.as_mut())
        .and_then(|inner| inner.raw.as_mut())
        .and_then(|raw| raw.parsed.as_mut())
        .expect("parsed");
    change(parsed);
    stream
}

#[test]
fn accepts_release_name_words_in_parsed_languages() {
    let stream = with_parsed(
        premiumize_direct(
            "PM Instant",
            "Movie.2023.2160p.WEB-DL.H265.mkv",
            12_000_000_000,
            None,
        ),
        |parsed| parsed.languages = vec!["ita".into(), "Eng".into(), "klingon".into()],
    );
    assert_eq!(
        facts(&stream, &DebridStreamPreferences::default()).languages,
        [DebridStreamLanguage::It, DebridStreamLanguage::En]
    );
}

#[test]
fn required_language_keeps_streams_whose_release_name_only_has_the_language_word() {
    let streams = vec![
        cached("First", "Movie.2023.1080p.WEB-DL.ITA.x264-GRP.mkv", 1_000_000_000),
        cached(
            "Second",
            "Movie.2023.1080p.WEB-DL.ENG.x264-GRP.mkv",
            2_000_000_000,
        ),
    ];
    let settings = DebridSettings {
        stream_preferences: DebridStreamPreferences {
            required_languages: vec![DebridStreamLanguage::It],
            ..DebridStreamPreferences::default()
        },
        ..settings(TORBOX_ID)
    };
    assert_eq!(names(&apply_preferences(streams, &settings)), ["First"]);
}

#[test]
fn does_not_read_title_words_as_the_stream_language() {
    let languages = |filename: &str, title: &str| {
        facts(
            &premiumize_direct("PM Instant", filename, 1_000_000_000, Some(title)),
            &DebridStreamPreferences::default(),
        )
        .languages
    };
    assert!(
        languages(
            "The.French.Dispatch.2021.1080p.BluRay.x264-GRP.mkv",
            "The French Dispatch"
        )
        .is_empty()
    );
    assert_eq!(
        languages(
            "The.Italian.Job.2003.1080p.BluRay.ENG.x264-GRP.mkv",
            "The Italian Job"
        ),
        [DebridStreamLanguage::En]
    );
    assert_eq!(
        languages(
            "The Italian Job (2003) 1080p BluRay ITA AC3.mkv",
            "The Italian Job"
        ),
        [DebridStreamLanguage::It]
    );
    assert_eq!(
        languages("French.2020.FRENCH.1080p.WEB-DL.x264-GRP.mkv", "French"),
        [DebridStreamLanguage::Fr]
    );
}

#[test]
fn does_not_read_the_parsed_title_as_the_stream_language() {
    let stream = with_parsed(
        premiumize_direct(
            "PM Instant",
            "The.French.Dispatch.2021.1080p.BluRay.ITA.x264-GRP.mkv",
            1_000_000_000,
            None,
        ),
        |parsed| parsed.parsed_title = Some("The French Dispatch".into()),
    );
    assert_eq!(
        facts(&stream, &DebridStreamPreferences::default()).languages,
        [DebridStreamLanguage::It]
    );
}

#[test]
fn required_language_hides_streams_whose_title_only_has_the_language_word() {
    let streams = vec![
        premiumize_direct(
            "First",
            "The.Italian.Job.2003.1080p.BluRay.ENG.x264-GRP.mkv",
            1_000_000_000,
            Some("The Italian Job"),
        ),
        premiumize_direct(
            "Second",
            "The.Italian.Job.2003.1080p.BluRay.ITA.x264-GRP.mkv",
            2_000_000_000,
            Some("The Italian Job"),
        ),
    ];
    let settings = DebridSettings {
        stream_preferences: DebridStreamPreferences {
            required_languages: vec![DebridStreamLanguage::It],
            ..DebridStreamPreferences::default()
        },
        ..settings(PREMIUMIZE_ID)
    };
    assert_eq!(names(&apply_preferences(streams, &settings)), ["Second"]);
}
