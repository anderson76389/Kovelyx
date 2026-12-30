//! Ported from `StreamAutoPlaySelectorTest` (addon names are generic; Usenet is off on desktop).

use super::*;
use crate::streams::{StreamBehaviorHints, StreamClientResolve, StreamDebridCacheStatus};

#[derive(Default)]
struct Spec<'a> {
    addon_name: &'a str,
    url: Option<&'a str>,
    external_url: Option<&'a str>,
    name: Option<&'a str>,
    binge_group: Option<&'a str>,
    direct_debrid: bool,
    direct_debrid_service: Option<&'a str>,
    info_hash: Option<&'a str>,
    cache_state: Option<StreamDebridCacheState>,
}

fn stream(spec: Spec) -> StreamItem {
    StreamItem {
        name: spec.name.map(str::to_owned),
        url: spec.url.map(str::to_owned),
        external_url: spec.external_url.map(str::to_owned),
        info_hash: spec.info_hash.map(str::to_owned),
        addon_name: spec.addon_name.to_owned(),
        addon_id: format!("addon:{}", spec.addon_name),
        client_resolve: spec.direct_debrid.then(|| StreamClientResolve {
            kind: Some("debrid".into()),
            service: Some(spec.direct_debrid_service.unwrap_or("torbox").into()),
            is_cached: Some(true),
            info_hash: Some("hash".into()),
            ..Default::default()
        }),
        debrid_cache_status: spec.cache_state.map(|state| StreamDebridCacheStatus {
            provider_id: "premiumize".into(),
            provider_name: "Premiumize".into(),
            state,
            cached_name: None,
            cached_size: None,
        }),
        behavior_hints: StreamBehaviorHints {
            binge_group: spec.binge_group.map(str::to_owned),
            ..Default::default()
        },
        ..Default::default()
    }
}

fn names(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).to_owned()).collect()
}

struct Args<'a> {
    mode: StreamAutoPlayMode,
    regex: &'a str,
    source: StreamAutoPlaySource,
    installed: Vec<String>,
    selected_addons: Vec<String>,
    selected_plugins: Vec<String>,
    preferred: Option<&'a str>,
    prefer: bool,
    resolver: Option<&'a str>,
}

impl Default for Args<'_> {
    fn default() -> Self {
        Self {
            mode: StreamAutoPlayMode::FirstStream,
            regex: "",
            source: StreamAutoPlaySource::AllSources,
            installed: Vec::new(),
            selected_addons: Vec::new(),
            selected_plugins: Vec::new(),
            preferred: None,
            prefer: false,
            resolver: None,
        }
    }
}

fn evaluate(streams: &[StreamItem], args: Args) -> StreamAutoPlayEvaluation {
    evaluate_auto_play_stream(
        streams,
        &AutoPlayRequest {
            mode: args.mode,
            regex_pattern: args.regex,
            source: args.source,
            installed_addon_names: &args.installed,
            selected_addons: &args.selected_addons,
            selected_plugins: &args.selected_plugins,
            preferred_binge_group: args.preferred,
            prefer_binge_group_in_selection: args.prefer,
            binge_group_only: false,
            debrid_enabled: true,
            active_resolver_provider_id: args.resolver,
        },
    )
}

#[test]
fn allowed_addons_scope_the_candidates_and_usenet_plays_unless_marked_unavailable() {
    // `StreamAutoPlaySelector.kt:215`: a release found unplayable with these providers is never
    // chosen automatically; any other Usenet release is (`841a190fb` turned Usenet on).
    let usenet = StreamItem {
        name: Some("1080p".into()),
        nzb_url: Some("https://indexer.test/getnzb/1.nzb".into()),
        addon_name: "Usenet".into(),
        addon_id: "usenet".into(),
        ..Default::default()
    };
    let addon = stream(Spec {
        addon_name: "AddonA",
        url: Some("https://example.com/a.m3u8"),
        name: Some("720p"),
        ..Default::default()
    });
    let select = |streams: &[StreamItem], selected: &[&str], source| {
        evaluate(
            streams,
            Args {
                source,
                installed: names(&["AddonA", "Usenet"]),
                selected_addons: names(selected),
                selected_plugins: names(&["Some plugin"]),
                ..Default::default()
            },
        )
        .stream
    };
    let streams = [usenet.clone(), addon.clone()];
    assert_eq!(
        select(&streams, &["Usenet"], StreamAutoPlaySource::AllSources),
        Some(usenet.clone())
    );
    assert_eq!(
        select(&streams, &[], StreamAutoPlaySource::InstalledAddonsOnly),
        Some(usenet.clone())
    );
    assert_eq!(
        select(&streams, &["AddonA"], StreamAutoPlaySource::AllSources),
        Some(addon.clone())
    );
    let unavailable = StreamItem {
        badges: vec![crate::badges::StreamBadge {
            name: "UNAVAILABLE".into(),
            tag_style: "label".into(),
            ..Default::default()
        }],
        ..usenet
    };
    let streams = [unavailable, addon.clone()];
    assert_eq!(
        select(&streams, &["Usenet"], StreamAutoPlaySource::AllSources),
        None
    );
    assert_eq!(
        select(&streams, &[], StreamAutoPlaySource::AllSources),
        Some(addon)
    );
}

#[test]
fn usenet_is_not_auto_playable_where_usenet_is_not_supported() {
    // `StreamAutoPlaySelector.kt:215` needs `UsenetRepository.isSupported`, which in the port also
    // needs the engine file in this build (RUS-02).
    let usenet = StreamItem {
        name: Some("1080p".into()),
        nzb_url: Some("https://indexer.test/getnzb/1.nzb".into()),
        addon_name: "Usenet".into(),
        addon_id: "usenet".into(),
        ..Default::default()
    };
    let installed = names(&["Usenet"]);
    let none: Vec<String> = Vec::new();
    let request = AutoPlayRequest {
        mode: StreamAutoPlayMode::FirstStream,
        regex_pattern: "",
        source: StreamAutoPlaySource::AllSources,
        installed_addon_names: &installed,
        selected_addons: &none,
        selected_plugins: &none,
        preferred_binge_group: None,
        prefer_binge_group_in_selection: false,
        binge_group_only: false,
        debrid_enabled: false,
        active_resolver_provider_id: None,
    };
    assert!(super::is_auto_playable_with(&usenet, &request, true));
    assert!(!super::is_auto_playable_with(&usenet, &request, false));
}

#[test]
fn binge_group_first_selects_matching_stream_before_first_stream_mode() {
    let first = stream(Spec {
        addon_name: "AddonA",
        url: Some("https://example.com/first.m3u8"),
        name: Some("1080p"),
        binge_group: Some("other-group"),
        ..Default::default()
    });
    let preferred = stream(Spec {
        addon_name: "AddonB",
        url: Some("https://example.com/preferred.m3u8"),
        name: Some("720p"),
        binge_group: Some("same-group"),
        ..Default::default()
    });
    let selected = evaluate(
        &[first, preferred.clone()],
        Args {
            installed: names(&["AddonA", "AddonB"]),
            preferred: Some("same-group"),
            prefer: true,
            ..Default::default()
        },
    );
    assert_eq!(selected.stream, Some(preferred));
}

#[test]
fn falls_back_to_normal_mode_when_no_binge_group_match_exists() {
    let first = stream(Spec {
        addon_name: "AddonA",
        url: Some("https://example.com/first.m3u8"),
        binge_group: Some("group-a"),
        ..Default::default()
    });
    let second = stream(Spec {
        addon_name: "AddonB",
        url: Some("https://example.com/second.m3u8"),
        binge_group: Some("group-b"),
        ..Default::default()
    });
    for preferred in ["missing-group", "   "] {
        let selected = evaluate(
            &[first.clone(), second.clone()],
            Args {
                installed: names(&["AddonA", "AddonB"]),
                preferred: Some(preferred),
                prefer: true,
                ..Default::default()
            },
        );
        assert_eq!(selected.stream.as_ref(), Some(&first));
    }
}

#[test]
fn binge_group_first_respects_source_and_addon_plugin_filters() {
    let filtered_out = stream(Spec {
        addon_name: "AddonFilteredOut",
        url: Some("https://example.com/addon-match.m3u8"),
        binge_group: Some("same-group"),
        ..Default::default()
    });
    let allowed = stream(Spec {
        addon_name: "PluginAllowed",
        url: Some("https://example.com/plugin-match.m3u8"),
        binge_group: Some("same-group"),
        ..Default::default()
    });
    let selected = evaluate(
        &[filtered_out, allowed.clone()],
        Args {
            source: StreamAutoPlaySource::EnabledPluginsOnly,
            installed: names(&["AddonFilteredOut"]),
            selected_plugins: names(&["PluginAllowed"]),
            preferred: Some("same-group"),
            prefer: true,
            ..Default::default()
        },
    );
    assert_eq!(selected.stream, Some(allowed));
}

#[test]
fn manual_mode_remains_manual_even_with_matching_binge_group() {
    let matched = stream(Spec {
        addon_name: "AddonA",
        url: Some("https://example.com/match.m3u8"),
        binge_group: Some("same-group"),
        ..Default::default()
    });
    let selected = evaluate(
        &[matched],
        Args {
            mode: StreamAutoPlayMode::Manual,
            installed: names(&["AddonA"]),
            preferred: Some("same-group"),
            prefer: true,
            ..Default::default()
        },
    );
    assert_eq!(selected.stream, None);
}

#[test]
fn first_stream_mode_can_select_direct_debrid_candidate_without_resolved_url() {
    let direct = stream(Spec {
        addon_name: "Instant Addon",
        name: Some("Instant"),
        direct_debrid: true,
        ..Default::default()
    });
    let selected = evaluate(std::slice::from_ref(&direct), Args::default());
    assert_eq!(selected.stream, Some(direct));
}

#[test]
fn first_stream_mode_does_not_auto_select_external_url_browser_link() {
    let external = stream(Spec {
        addon_name: "External Addon",
        external_url: Some("https://example.com/watch"),
        name: Some("Watch on site"),
        ..Default::default()
    });
    let selected = evaluate(
        &[external],
        Args {
            installed: names(&["External Addon"]),
            ..Default::default()
        },
    );
    assert_eq!(selected.stream, None);
}

#[test]
fn first_stream_mode_auto_selects_nuvio_app_link() {
    let link = stream(Spec {
        addon_name: "Link Addon",
        external_url: Some("nuvio://tmdb/movie/603"),
        name: Some("Open details"),
        ..Default::default()
    });
    let selected = evaluate(
        std::slice::from_ref(&link),
        Args {
            installed: names(&["Link Addon"]),
            ..Default::default()
        },
    );
    assert_eq!(selected.stream, Some(link));
}

#[test]
fn timeout_evaluation_keeps_pending_regex_debrid_candidate_open() {
    let pending = stream(Spec {
        addon_name: "Torrent Addon",
        name: Some("The Show 1080p"),
        info_hash: Some("hash-pending"),
        cache_state: Some(StreamDebridCacheState::Checking),
        ..Default::default()
    });
    let evaluation = evaluate(
        &[pending],
        Args {
            mode: StreamAutoPlayMode::RegexMatch,
            regex: "1080p",
            installed: names(&["Torrent Addon"]),
            resolver: Some("premiumize"),
            ..Default::default()
        },
    );
    assert_eq!(evaluation.stream, None);
    assert!(evaluation.has_pending_debrid_candidate);
}

#[test]
fn timeout_evaluation_still_selects_direct_link_while_debrid_candidate_is_pending() {
    let pending = stream(Spec {
        addon_name: "Torrent Addon",
        name: Some("The Show 1080p"),
        info_hash: Some("hash-pending"),
        cache_state: Some(StreamDebridCacheState::Checking),
        ..Default::default()
    });
    let direct = stream(Spec {
        addon_name: "Direct Addon",
        url: Some("https://example.com/video.mp4"),
        name: Some("The Show 1080p"),
        ..Default::default()
    });
    let evaluation = evaluate(
        &[pending, direct.clone()],
        Args {
            mode: StreamAutoPlayMode::RegexMatch,
            regex: "1080p",
            installed: names(&["Torrent Addon", "Direct Addon"]),
            resolver: Some("premiumize"),
            ..Default::default()
        },
    );
    assert_eq!(evaluation.stream, Some(direct));
    assert!(!evaluation.has_pending_debrid_candidate);
}

#[test]
fn direct_debrid_candidate_must_match_active_resolver() {
    let other = stream(Spec {
        addon_name: "Instant Addon",
        name: Some("Instant"),
        direct_debrid: true,
        direct_debrid_service: Some("torbox"),
        ..Default::default()
    });
    let evaluation = evaluate(
        &[other],
        Args {
            installed: names(&["Instant Addon"]),
            resolver: Some("premiumize"),
            ..Default::default()
        },
    );
    assert_eq!(evaluation.stream, None);
    assert!(!evaluation.has_pending_debrid_candidate);
}

#[test]
fn nested_exclusions_do_not_crash_regex_selection() {
    let item = stream(Spec {
        addon_name: "Direct Addon",
        url: Some("https://example.com/video.mp4"),
        name: Some("Movie 1080p WEB"),
        ..Default::default()
    });
    let selected = evaluate(
        std::slice::from_ref(&item),
        Args {
            mode: StreamAutoPlayMode::RegexMatch,
            regex: r"^(?!.*\b(CAM(?!RIP)|TS)\b).*1080p",
            installed: names(&["Direct Addon"]),
            ..Default::default()
        },
    );
    assert_eq!(selected.stream, Some(item));
}

#[test]
fn negative_lookahead_words_exclude_streams() {
    let cam = stream(Spec {
        addon_name: "A",
        url: Some("https://x/1.mkv"),
        name: Some("1080p CAM"),
        ..Default::default()
    });
    let web = stream(Spec {
        addon_name: "A",
        url: Some("https://x/2.mkv"),
        name: Some("1080p WEB"),
        ..Default::default()
    });
    let selected = evaluate(
        &[cam, web.clone()],
        Args {
            mode: StreamAutoPlayMode::RegexMatch,
            regex: "1080p(?!.*(CAM|TS))",
            installed: names(&["A"]),
            ..Default::default()
        },
    );
    assert_eq!(selected.stream, Some(web));
    assert!(is_regex_selection_configured("1080p(?!.*(CAM|TS))"));
    assert!(!is_regex_selection_configured("(("));
    assert!(!is_regex_selection_configured(".*"));
}

#[test]
fn timeouts_snap_to_the_allowed_values() {
    assert_eq!(snap_to_allowed_timeout(-3), 0);
    assert_eq!(snap_to_allowed_timeout(12), 10);
    assert_eq!(snap_to_allowed_timeout(13), 15);
    assert_eq!(snap_to_allowed_timeout(40), 30);
    let (settings, migrations) =
        StreamAutoPlaySettings::load(|key| (key == keys::TIMEOUT_SECONDS).then(|| "11".into()));
    assert_eq!(settings.timeout_seconds, i32::MAX);
    assert_eq!(migrations, [(keys::TIMEOUT_SECONDS, i32::MAX.to_string())]);
}
