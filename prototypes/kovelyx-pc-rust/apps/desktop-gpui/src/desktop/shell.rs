//! MainTabsDestination/AppShellComponents (0.1.44-beta). A detail route covers the rail.
//! The adaptive rail overlays content when hovered; it does not push a mounted grid sideways.
use super::*;
use crate::services::Appearance;
use gpui::{AnimationExt, Div, FontWeight, Role, Stateful, div, px, rgb, svg};
use nuvio_core::settings::NavBarStyle;
// Use the original release's default palette instead of substituting a similar-looking tint.
pub(super) fn palette() -> &'static nuvio_core::theme::ThemePalette {
    static WHITE: std::sync::OnceLock<nuvio_core::theme::ThemePalette> = std::sync::OnceLock::new();
    WHITE.get_or_init(|| {
        nuvio_core::theme::palette_for(nuvio_core::theme::AppTheme::White, &Default::default())
    })
}
pub(super) fn colors(a: &Desktop) -> &nuvio_core::theme::ThemePalette {
    a.data
        .as_ref()
        .map(|d| &d.theme.palette)
        .unwrap_or_else(|| palette())
}
const TABS: [(Section, &str); 4] = [
    (Section::Home, "nav-home"),
    (Section::Search, "nav-search"),
    (Section::Library, "nav-library"),
    (Section::Settings, "nav-settings"),
];
pub(super) fn main_tab(p: &Page) -> Option<Section> {
    match p {
        Page::Calendar => Some(Section::Library),
        // These cover the window, with their own way back.
        Page::LibraryExtras(_) => None,
        Page::Setting(_) => Some(Section::Settings),
        Page::Section(s) => Some(match s {
            Section::Addons => Section::Settings,
            s => *s,
        }),
        _ => None,
    }
}
mod navigation_policy;

pub(super) fn uses_sidebar(a: &Desktop, outer_width: f32) -> bool {
    navigation_policy::sidebar_for_width(
        a.appearance.layout == nuvio_core::settings::DesktopNavigationLayout::Sidebar,
        outer_width,
    )
}

pub(super) fn reserved(a: &Desktop) -> f32 {
    if a.appearance.style == NavBarStyle::Expanded {
        192.
    } else {
        68.
    }
}
fn icon(path: &'static str, edge: f32) -> gpui::Svg {
    svg().path(path).size(px(edge)).flex_none()
}
/// What the sidebar is gliding between.
#[derive(Default)]
pub(super) struct Nav {
    width: std::cell::Cell<Option<motion::Glide>>,
    shade: std::cell::Cell<Option<motion::Glide>>,
    tabs: std::cell::Cell<Option<motion::Glide>>,
}

const COLLAPSED: f32 = 68.;
const EXPANDED: f32 = 192.;
const ITEM: f32 = 56.;
const PROFILE_TOP: f32 = 18.;
const GLIDE: Duration = Duration::from_millis(200);
const LABEL_FADE: Duration = Duration::from_millis(160);

/// How far the open list of profiles pushes the centred tabs down.
fn tabs_shift(height: f32, stack: Option<f32>) -> f32 {
    let tabs = ITEM * TABS.len() as f32;
    let centred = ((height - tabs) / 2.).max(0.);
    let top = stack.map_or(0., |stack| PROFILE_TOP + ITEM + 6. + stack + 12.);
    (top - centred).max(0.).min((height - tabs - centred).max(0.))
}

/// Nobody knows where the pointer is on Wayland until it comes over the window. GPUI takes the corner at the top
/// left for it, which is the sidebar's.
fn pointer_inside(window: &Window) -> bool {
    cfg!(any(not(target_os = "linux"), test)) || window.is_window_hovered()
}

/// `DesktopHoverSidebar`: over the page, so that opening it moves nothing.
pub(super) fn sidebar(
    a: &Desktop,
    selected: Section,
    height: f32,
    window: &Window,
    cx: &Context<Player>,
) -> Stateful<Div> {
    let stack = a.switcher.shows(profile_switcher::Place::Sidebar);
    let expanded = match a.appearance.style {
        NavBarStyle::Expanded => true,
        NavBarStyle::Compact => stack,
        _ => (a.nav_hovered && pointer_inside(window)) || stack,
    };
    let (width, widening) = motion::glide(
        &a.nav.width,
        if expanded { EXPANDED } else { COLLAPSED },
        GLIDE,
        motion::standard,
        cx,
    );
    // Only Home shows its artwork through the rail, and not through the opened one.
    let over_artwork = selected == Section::Home
        && matches!(a.page, Page::Section(Section::Home))
        && (a.appearance.style == NavBarStyle::Expanded || !expanded);
    let (shade, shading) = motion::glide(
        &a.nav.shade,
        if over_artwork { 0. } else { 1. },
        GLIDE,
        motion::standard,
        cx,
    );
    let (shift, shifting) = motion::glide(
        &a.nav.tabs,
        tabs_shift(height, stack.then(|| a.switcher.stack_height())),
        GLIDE,
        motion::standard,
        cx,
    );
    let ground = if a.appearance.amoled {
        0
    } else {
        colors(a).background.to_rgb_u32()
    };
    let label = |id: &'static str, text: String| {
        div()
            .ml(px(10.))
            .flex_none()
            .whitespace_nowrap()
            .text_size(px(17.28))
            .line_height(px(21.6))
            .font_weight(FontWeight::SEMIBOLD)
            .child(text)
            .with_animation(
                id,
                gpui::Animation::new(LABEL_FADE).with_easing(motion::ease_out),
                |label, t| label.opacity(t),
            )
    };
    let line = || {
        div()
            .h_full()
            .flex()
            .items_center()
            .pl(px(9.))
            .rounded(px(16.))
            .overflow_hidden()
    };
    let slot = || {
        div()
            .flex_none()
            .size(px(38.))
            .flex()
            .items_center()
            .justify_center()
    };
    let picture = match &a.topbar_profile {
        Some(profile) => profile_switcher::avatar(profile, false, 32., a).into_any_element(),
        None => icon("nav-profile", 32.)
            .text_color(rgb(a.local_profile_color.unwrap_or(0xf5f5f5)))
            .into_any_element(),
    };
    let name = if a.profile_name.trim().is_empty() {
        crate::locale::tr(cx, "compose_nav_profile", "Profile").to_owned()
    } else {
        a.profile_name.clone()
    };
    let account = matches!(&a.host, Some(Host::Cloud(..))) || !a.switcher.profiles.is_empty();
    let profile = div()
        .id("sidebar-profile")
        .absolute()
        .top(px(PROFILE_TOP))
        .left_0()
        .right_0()
        .h(px(ITEM))
        .py(px(4.))
        .px(px(6.))
        .child(
            line()
                .child(slot().child(picture))
                .when(expanded, |line| line.child(label("profile-label", name.clone()))),
        )
        .when(account, |profile| {
            profile
                .role(Role::Button)
                .aria_label(name)
                .aria_expanded(stack)
                .reach_in(super::spatial::Place::Rail { chosen: false }, cx)
                .cursor_pointer()
                .focus_visible(|s| s.border_2().rounded(px(16.)).border_color(rgb(0xf5f7f8)))
                .on_click(cx.listener(|v, _, _, cx| {
                    let switcher = &mut v.app().switcher;
                    if switcher.shows(profile_switcher::Place::Sidebar) {
                        switcher.close();
                    } else if switcher.profiles.is_empty() {
                        return v.open_profiles(cx);
                    } else {
                        switcher.open(profile_switcher::Place::Sidebar);
                    }
                    cx.notify();
                }))
        });
    let mut rows = div()
        .id("shell-nav-tabs")
        .role(Role::TabList)
        .absolute()
        .left_0()
        .right_0()
        .top(px((height - ITEM * TABS.len() as f32) / 2. + shift))
        .flex()
        .flex_col();
    for (i, (tab, asset)) in TABS.into_iter().enumerate() {
        let active = selected == tab;
        let ink = if active { 0xf5f7f8 } else { 0x969ca3 };
        let item = div()
            .id(("tab", i))
            .role(Role::Tab)
            .aria_selected(active)
            .aria_label(tab.caption(cx))
            .h(px(ITEM))
            .py(px(4.))
            .px(px(6.))
            .cursor_pointer()
            .text_color(rgb(ink))
            .focus_visible(|s| s.border_2().rounded(px(16.)).border_color(rgb(0xf5f7f8)))
            .on_click(cx.listener(move |v, _, _, cx| {
                v.app().switcher.close();
                v.tab_click(tab, cx)
            }))
            .child(
                line()
                    .child(
                        slot()
                            .rounded(px(14.))
                            .when(active, |s| s.bg(rgb(colors(a).secondary.to_rgb_u32())))
                            .child(icon(asset, 24.).text_color(rgb(if active {
                                colors(a).on_secondary.to_rgb_u32()
                            } else {
                                ink
                            }))),
                    )
                    .when(expanded, |line| {
                        line.child(label(asset, tab.caption(cx).to_owned()))
                    }),
            );
        rows = rows.child(super::spatial::place_target(
            item,
            format!("nav:{i}"),
            super::spatial::Place::Rail { chosen: active },
            a,
            cx,
            move |v, cx| v.tab_click(tab, cx),
        ))
    }
    div()
        .id("side-navigation")
        .absolute()
        .top_0()
        .bottom_0()
        .left_0()
        .w(px(width))
        .overflow_hidden()
        .occlude()
        .bg(gpui::rgba(ground << 8 | (shade * 255.).round() as u32))
        .on_hover(cx.listener(|v, hovered: &bool, _, cx| {
            v.app().nav_hovered = *hovered;
            cx.notify()
        }))
        .children(motion::next_frame(widening || shading || shifting))
        .child(rows)
        .child(profile)
        .when(stack, |bar| {
            bar.child(
                div()
                    .absolute()
                    .top(px(PROFILE_TOP + ITEM + 6.))
                    .left(px((EXPANDED - 156.) / 2.))
                    .child(profile_switcher::stack(a, cx)),
            )
        })
}

/// `NuvioScreenHeader` of a page that covers the tabs: back, its title and full screen. It stays
/// above the page's scroll.
/// The header of a page, with what it adds at the end.
pub(super) fn page_header(
    title: Option<String>,
    end: Option<[Stateful<Div>; 2]>,
    a: &Desktop,
    pad: f32,
    cx: &Context<Player>,
) -> Div {
    let text = 0xf5f7f8;
    let control = |id: &'static str, label: &'static str, icon: &'static str| {
        div()
            .id(id)
            .role(Role::Button)
            .aria_label(label)
            .flex_none()
            .size(px(48.))
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .cursor_pointer()
            .hover(|s| s.bg(gpui::rgba(text << 8 | 20)))
            .focus_visible(|s| s.border_2().border_color(rgb(text)))
            .child(svg().path(icon).size(px(24.)).text_color(rgb(text)))
    };
    let rtl = crate::locale::is_rtl(cx);
    let back = control(
        "page-back",
        crate::locale::tr(cx, "action_back", "Back"),
        if rtl { "settings-back-rtl" } else { "nav-back" },
    )
    .on_click(cx.listener(|v, _, _, cx| v.back_screen(cx)));
    #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
    let back = library::tmdb_fixture_probe(back, "expanded-back");
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(8.))
        .when(rtl, |r| r.flex_row_reverse())
        .pt(px(32.))
        .px(px(pad))
        .pb(px(4.))
        .child(super::spatial::target(
            back,
            "page:back".into(),
            a,
            cx,
            |v, cx| v.back_screen(cx),
        ))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .lines(41.04, 45.36)
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(text))
                .children(title),
        )
        .child(
            control(
                "page-fullscreen",
                crate::locale::tr(cx, "action_fullscreen", "Fullscreen"),
                "icon-fullscreen",
            )
            .reach(cx)
            .on_click(|_, w, _| w.toggle_fullscreen()),
        )
        .children(end.into_iter().flatten())
}

impl Player {
    pub(super) fn set_appearance(&mut self, key: &'static str, val: &'static str, cx: &mut Context<Self>) {
        let Some(d) = self.app().data.clone() else { return };
        self.job(
            async move { d.set_appearance(key, val) },
            cx,
            |v, p: Appearance, _| v.app().appearance = p,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn an_open_profile_list_pushes_the_tabs_only_as_far_as_they_fit() {
        assert_eq!(tabs_shift(900., None), 0.);
        // Three rows end above the centred tabs.
        assert_eq!(tabs_shift(900., Some(140.)), 0.);
        assert_eq!(tabs_shift(700., Some(236.)), 90.);
        assert_eq!(tabs_shift(400., Some(236.)), 88.);
        assert_eq!(tabs_shift(200., Some(236.)), 0.);
    }
}
