//! The Settings pages that lead to other ones (`SettingsView.svelte`).
use super::controls::{Dialog, Pick, Row, card, one_of, plain_card, say, section, titled, words};
use super::*;
use nuvio_core::settings::{DesktopNavigationLayout, NavBarStyle};

/// A row that opens another page.
fn opens(route: &'static str, title: &str, about: &str, cx: &gpui::App) -> Row {
    let run = move |v: &mut Player, cx: &mut Context<Player>| {
        v.open_setting(route, cx);
    };
    Row::open(route, say(cx, title), say(cx, about), run)
}

/// The rows of a category, on the first page.
pub(super) fn category(category: Category, a: &Desktop, cx: &Context<Player>) -> Div {
    let cloud = matches!(a.host, Some(Host::Cloud(..)));
    let rows = match category {
        Category::You => {
            let account = opens(
                "Account",
                "compose_settings_page_account",
                "compose_settings_root_account_description",
                cx,
            );
            let profiles = Row::open(
                "Switch Profile",
                say(cx, "compose_settings_root_switch_profile_title"),
                say(cx, "compose_settings_root_switch_profile_description"),
                |v, cx| v.open_profiles(cx),
            );
            let party = Row::open(
                "Watch party",
                say(cx, "party_title"),
                say(cx, "party_settings_description"),
                |v, cx| v.open_party(cx),
            );
            let mut rows = vec![account.icon("material:person")];
            if cloud {
                rows.push(profiles.icon("material:people"));
                rows.push(party.icon("material:groups"));
            }
            rows
        }
        Category::Look => vec![
            opens(
                "Appearance",
                "settings_appearance_title",
                "settings_appearance_description",
                cx,
            )
            .icon("material:palette"),
            opens(
                "Layout",
                "compose_settings_page_layout",
                "compose_settings_root_layout_description",
                cx,
            )
            .icon("material:grid"),
        ],
        Category::Watch => vec![
            opens(
                "Content discovery",
                "compose_settings_page_content_discovery",
                "compose_settings_root_content_discovery_description",
                cx,
            )
            .icon("material:explore"),
            opens(
                "Playback",
                "compose_settings_page_playback",
                "settings_playback_subtitle",
                cx,
            )
            .icon("material:play"),
        ],
        Category::Services => vec![
            opens(
                "Integrations",
                "compose_settings_page_integrations",
                "compose_settings_root_integrations_description",
                cx,
            )
            .icon("material:link"),
            opens(
                "Tracking",
                "compose_settings_page_tracking",
                "compose_settings_root_tracking_description",
                cx,
            )
            .icon("material:sync"),
        ],
        Category::System => vec![
            opens(
                "Advanced",
                "compose_settings_page_advanced",
                "compose_settings_root_advanced_description",
                cx,
            )
            .icon("material:build"),
            opens(
                "About",
                "compose_settings_category_about",
                "compose_settings_root_about_description",
                cx,
            )
            .icon("material:info"),
        ],
    };
    card(rows, a, cx)
}

/// `settingsFooterContent`: the brand, the credits and the version.
fn tier(a: &Desktop) -> Option<nuvio_sync::membership::MemberTier> {
    a.data.as_ref()?.member_access().tier
}
pub(super) fn footer(a: &Desktop, cx: &gpui::App) -> Div {
    let small = || {
        words(12., 16.)
            .text_color(rgb(dialog::MUTED))
            .text_align(gpui::TextAlign::Center)
    };
    div()
        .w_full()
        .p(px(20.))
        .flex()
        .flex_col()
        .items_center()
        .child(
            div()
                .mb(px(10.))
                .flex()
                .items_center()
                .child(crate::assets::wordmark(cx, a.brand_theme(), 30.))
                .children(member_badge::beside_name(tier(a), 30., cx)),
        )
        .child(small().child(say(cx, "compose_about_made_with")))
        .child(small().child(concat!("Version ", env!("CARGO_PKG_VERSION"))))
}

pub(super) fn layout(p: Div, a: &Desktop, cx: &Context<Player>) -> Div {
    let home = vec![
        opens(
            "Home Layout",
            "compose_settings_page_homescreen",
            "settings_content_discovery_homescreen_description",
            cx,
        ),
        opens(
            "Continue Watching",
            "compose_settings_page_continue_watching",
            "settings_appearance_continue_watching_description",
            cx,
        ),
        opens(
            "Poster customization",
            "compose_settings_page_poster_customization",
            "settings_appearance_poster_customization_description",
            cx,
        ),
        opens(
            "Hover preview",
            "compose_settings_page_hover_preview",
            "settings_appearance_hover_preview_description",
            cx,
        ),
    ];
    let streams = vec![opens(
        "Streams",
        "compose_settings_page_streams",
        "compose_settings_root_streams_description",
        cx,
    )];
    let details = vec![opens(
        "Detail Page",
        "compose_settings_page_meta_screen",
        "settings_content_discovery_meta_screen_description",
        cx,
    )];
    let navigation = vec![
        Row::open(
            "navigation-layout",
            say(cx, "settings_appearance_desktop_navigation"),
            say(cx, layout_name(a.appearance.layout)),
            |v, cx| v.ask_setting(navigation_layouts, cx),
        ),
        Row::open(
            "navigation-style",
            say(cx, style_title(a)),
            say(cx, style_name(a.appearance.style)),
            |v, cx| v.ask_setting(navigation_styles, cx),
        ),
    ];
    p.child(section(say(cx, "settings_appearance_section_home"), home, a, cx))
        .child(section(
            say(cx, "settings_appearance_section_streams"),
            streams,
            a,
            cx,
        ))
        .child(section(
            say(cx, "settings_appearance_section_detail_page"),
            details,
            a,
            cx,
        ))
        .child(section(
            say(cx, "settings_appearance_nav_bar_style"),
            navigation,
            a,
            cx,
        ))
}
fn style_title(a: &Desktop) -> &'static str {
    match a.appearance.layout {
        DesktopNavigationLayout::Sidebar => "settings_appearance_sidebar_style",
        DesktopNavigationLayout::TopBar => "settings_appearance_top_bar_style",
    }
}
fn layout_name(layout: DesktopNavigationLayout) -> &'static str {
    match layout {
        DesktopNavigationLayout::Sidebar => "settings_appearance_desktop_navigation_sidebar",
        DesktopNavigationLayout::TopBar => "settings_appearance_desktop_navigation_top_bar",
    }
}
fn style_name(style: NavBarStyle) -> &'static str {
    match style {
        NavBarStyle::Adaptive => "settings_nav_bar_style_adaptive",
        NavBarStyle::Expanded => "settings_nav_bar_style_expanded",
        NavBarStyle::Compact => "settings_nav_bar_style_compact",
        NavBarStyle::Classic => "settings_nav_bar_style_classic",
    }
}
fn navigation_layouts(a: &Desktop, cx: &Context<Player>) -> Dialog {
    let pick = |layout: DesktopNavigationLayout| {
        let name = say(cx, layout_name(layout));
        Pick::new(name, a.appearance.layout == layout, move |v, cx| {
            v.set_appearance("desktop_navigation_layout", layout.name(), cx)
        })
    };
    Dialog {
        sheet: true,
        ..one_of(
            say(cx, "settings_appearance_desktop_navigation_sheet_title"),
            DesktopNavigationLayout::ALL.map(pick).into(),
        )
    }
}
fn navigation_styles(a: &Desktop, cx: &Context<Player>) -> Dialog {
    let pick = |style: NavBarStyle| {
        let name = say(cx, style_name(style));
        Pick::new(name, a.appearance.style == style, move |v, cx| {
            v.set_appearance("nav_bar_style", style.key(), cx)
        })
    };
    Dialog {
        sheet: true,
        ..one_of(say(cx, style_title(a)), NavBarStyle::DESKTOP.map(pick).into())
    }
}

pub(super) fn discovery(p: Div, a: &Desktop, cx: &Context<Player>) -> Div {
    let remembers = playback::read(a).is_none_or(|values| {
        // Anything but a plain "false" counts as on, as in the search itself.
        values.raw(RECENT_SEARCHES).as_deref() != Some("false")
    });
    let searches = vec![Row::switch(
        RECENT_SEARCHES,
        say(cx, "settings_content_discovery_recent_searches"),
        say(cx, "settings_content_discovery_recent_searches_description"),
        remembers,
        |on, v, cx| v.save_settings(vec![(RECENT_SEARCHES, Some(on.to_string()))], cx),
    )];
    let sources = vec![
        Row::open(
            "Addons",
            say(cx, "compose_settings_page_addons"),
            say(cx, "settings_content_discovery_addons_description"),
            |v, cx| v.section(Section::Addons, cx),
        ),
        opens(
            "Media servers",
            "compose_settings_page_media_servers",
            "settings_content_discovery_media_servers_description",
            cx,
        ),
        opens(
            "Plugins",
            "compose_settings_page_plugins",
            "settings_content_discovery_plugins_description",
            cx,
        ),
    ];
    let home = vec![
        opens(
            catalogs::ROUTE,
            "compose_settings_page_catalogs",
            "settings_content_discovery_catalogs_description",
            cx,
        ),
        Row::open(
            "Collections",
            say(cx, "collections_header"),
            say(cx, "settings_content_discovery_collections_description"),
            |v, cx| v.open_collections(cx),
        ),
    ];
    let group = |title: &str, rows: Vec<Row>| titled(say(cx, title)).child(plain_card(rows, a, cx));
    p.child(group("settings_content_discovery_section_search", searches))
        .child(group("settings_content_discovery_section_sources", sources))
        .child(group("settings_content_discovery_section_home", home))
}
pub(super) const RECENT_SEARCHES: &str = "recent_searches_enabled";

pub(super) fn integrations(p: Div, a: &Desktop, cx: &Context<Player>) -> Div {
    let mut rows = vec![
        opens(
            metadata::TMDB,
            "compose_settings_page_tmdb_enrichment",
            "settings_integrations_tmdb_description",
            cx,
        )
        .logo("rating-tmdb.png"),
        opens(
            metadata::RATINGS,
            "compose_settings_page_mdblist_ratings",
            "settings_integrations_mdblist_description",
            cx,
        )
        .logo("tracking/mdblist.svg"),
        opens(
            debrid::ROUTE,
            "compose_settings_page_debrid",
            "settings_integrations_debrid_description",
            cx,
        ),
    ];
    if a.data
        .as_ref()
        .is_some_and(|data| data.engines.usenet.installed())
    {
        rows.push(opens(
            "Usenet",
            "compose_settings_page_usenet",
            "settings_integrations_usenet_description",
            cx,
        ));
    }
    p.child(section(
        say(cx, "settings_integrations_section_title"),
        rows,
        a,
        cx,
    ))
}

pub(super) fn about(p: Div, a: &Desktop, cx: &Context<Player>) -> Div {
    let policy = Row::open(
        "privacy-policy",
        say(cx, "compose_settings_page_privacy_policy"),
        say(cx, "compose_settings_root_privacy_policy_description"),
        |_, cx| cx.open_url("https://nuvio.tv/privacy-policy"),
    );
    let rows = vec![
        opens(
            supporters::ROUTE,
            "compose_settings_page_supporters_contributors",
            "about_supporters_contributors_subtitle",
            cx,
        )
        .icon("material:favorite"),
        policy.icon("material:policy"),
        opens(
            "Licenses & attributions",
            "compose_settings_page_licenses_attributions",
            "about_licenses_attributions_subtitle",
            cx,
        )
        .icon("material:info"),
    ];
    p.child(section(
        say(cx, "compose_settings_root_about_section"),
        rows,
        a,
        cx,
    ))
    .children(release_check::rows(a, cx))
    .child(footer(a, cx))
}
