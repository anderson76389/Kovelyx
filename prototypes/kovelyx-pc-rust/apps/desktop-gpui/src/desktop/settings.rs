//! Native Settings routes. Actions are limited to preferences consumed by this client and
//! account operations backed by the existing isolated Rust repositories.
use super::{
    view::{col, muted, row},
    *,
};
use crate::services::{
    Catalog,
    setting_values::Values,
    settings::{self as service, HomeSetting, StreamAppearance, StreamBadgePlacement},
    stream_policy::{Mode as SourceMode, Scope as SourceScope},
};
use gpui::{Div, ElementId, FocusHandle, FontWeight, Role, SharedString, Stateful, div, px, rgb};
use nuvio_core::{DecoderPriority, home_catalog::HomeCatalogSettings};
use nuvio_player::next_episode::NextEpisodeThresholdMode;
use nuvio_sync::User;
use std::cell::OnceCell;

pub(super) mod addons;
#[path = "attributions.rs"]
mod attributions;
mod badges;
mod captions;
#[path = "poster_style.rs"]
pub(super) mod cards;
mod catalogs;
pub(super) mod controls;
mod debrid;
#[path = "home_layout.rs"]
mod home_layout;
mod labels;
mod look;
mod menus;
#[path = "meta_layout.rs"]
mod meta_layout;
mod metadata;
mod older;
mod outside;
mod own_posters;
mod performance;
mod pieces;
mod playback;
pub(super) mod plugins;
#[path = "release_check.rs"]
mod release_check;
mod saved;
mod search;
pub(super) mod servers;
mod sign_in;
pub(super) mod supporters;
mod system;
pub(super) mod trackers;
pub(super) mod usenet;
mod watching;

#[derive(Default)]
pub(super) struct Screen {
    category: Category,
    category_focus: OnceCell<[FocusHandle; CATEGORIES.len()]>,
    content_focus: OnceCell<FocusHandle>,
    pub(super) plugins: plugins::Ui,
    pub(super) addons: addons::Ui,
    pub(super) stream_appearance: Option<StreamAppearance>,
    watching_cleared: bool,
    cache_sizes: Option<services::disk::Sizes>,
    older: older::Ui,
    /// The address of the user's posters as the page read it.
    own_posters: String,
    discord_allowed: Option<bool>,
    pub(super) trackers: trackers::Ui,
    pub(super) controls: controls::Ui,
    debrid: debrid::Ui,
    metadata: metadata::Ui,
    pub(super) servers: servers::Ui,
    pub(super) usenet: usenet::Ui,
    values: Option<Values>,
    /// How many changes were made to them.
    changes: u64,
    /// The same for the list of addons.
    addon_changes: u64,
    /// The last change that is being saved. The next one waits for it.
    saving: Option<tokio::task::JoinHandle<()>>,
    /// A dialog waits for an answer from outside.
    asking: bool,
    text_error: String,
    lists: playback::Lists,
    look: look::Ui,
    cards: cards::Ui,
    /// Whether series can be shuffled, for the page that says so.
    shuffles: Option<bool>,
    home: Option<HomeSettingsView>,
    catalogs: Option<crate::services::catalog_settings::Snapshot>,
    catalog_writer: Option<catalogs::WriteLane>,
    catalog_writer_seen: u64,
    catalog_scroll: gpui::ScrollHandle,
    catalog_drag: Option<catalogs::DragSession>,
    hero_sources_expanded: bool,
    pub(super) home_display_editor: Option<String>,
    continue_prefs: Option<nuvio_trackers::preferences::ContinueWatchingPreferences>,
    account: Option<(User, bool)>,
    pub(super) supporters: supporters::Ui,
}

impl Screen {
    fn category_focus(&self, cx: &gpui::App) -> &[FocusHandle; CATEGORIES.len()] {
        self.category_focus
            .get_or_init(|| std::array::from_fn(|_| cx.focus_handle().tab_index(0).tab_stop(true)))
    }
    fn content_focus(&self, cx: &gpui::App) -> &FocusHandle {
        self.content_focus
            .get_or_init(|| cx.focus_handle().tab_stop(false))
    }
    /// What is wrong with the text of the open dialog.
    pub(super) fn error(&self) -> &str {
        &self.text_error
    }
    pub(super) fn set_error(&mut self, why: String) {
        self.text_error = why;
    }
    pub(super) fn clear_error(&mut self) {
        self.text_error.clear();
    }
    pub(super) fn account_user(&self) -> Option<&User> {
        self.account.as_ref().map(|(user, _)| user)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Category {
    You,
    #[default]
    Look,
    Watch,
    Services,
    System,
}
const CATEGORIES: [(Category, &str, &str); 5] = [
    (Category::You, "You", "settings-person"),
    (Category::Look, "Look", "settings-palette"),
    (Category::Watch, "Watch", "settings-play"),
    (Category::Services, "Services", "settings-link"),
    (Category::System, "System", "settings-settings"),
];
impl Category {
    fn label(self) -> &'static str {
        CATEGORIES
            .into_iter()
            .find(|(c, _, _)| *c == self)
            .map_or("Look", |(_, label, _)| label)
    }
    fn caption(self, cx: &gpui::App) -> &'static str {
        let key = match self {
            Self::You => "settings_group_you",
            Self::Look => "settings_group_look",
            Self::Watch => "settings_group_watch",
            Self::Services => "settings_group_services",
            Self::System => "settings_group_system",
        };
        crate::locale::tr(cx, key, self.label())
    }
}
fn category_for(name: &str) -> Category {
    match name {
        "Account" | "Profiles" => Category::You,
        "Appearance"
        | "Detail Page"
        | "Streams"
        | "Poster customization"
        | "Hover preview"
        | "Layout"
        | "Home Layout"
        | "Continue Watching" => Category::Look,
        "Integrations" | "Tracking" | metadata::TMDB | metadata::RATINGS | usenet::ALL | debrid::ROUTE => {
            Category::Services
        }
        "About" | "Advanced" | "Gamepad" | "Licenses & attributions" | supporters::ROUTE => Category::System,
        _ => Category::Watch,
    }
}
pub(super) fn is_settings_page(page: &Page) -> bool {
    matches!(
        page,
        Page::Section(Section::Settings | Section::Addons) | Page::Setting(_)
    )
}
fn select_category(category: Category, v: &mut Player, cx: &mut Context<Player>) {
    let a = v.app();
    a.native_settings.category = category;
    a.fields.get_mut(Field::SettingsSearch).clear();
    if !matches!(a.page, Page::Section(Section::Settings)) {
        v.section(Section::Settings, cx)
    } else {
        a.fields.focus = None;
        cx.notify();
    }
}
pub(super) fn addons_back(v: &mut Player, cx: &mut Context<Player>) {
    // Section navigation clears the generic history stack. Return to the
    // real Media settings category, rather than back_screen's Home fallback.
    select_category(Category::Watch, v, cx);
}
/// Blend the release's white/default 7.5% indicator and 15% inner tint with the active theme.
fn tint(surface: u32, accent: u32, alpha: f32) -> u32 {
    [16, 8, 0].into_iter().fold(0, |result, shift| {
        let base = ((surface >> shift) & 255) as f32;
        let over = ((accent >> shift) & 255) as f32;
        result | (((base + (over - base) * alpha).round() as u32) << shift)
    })
}

fn category_keys(
    index: usize,
    event: &KeyDownEvent,
    v: &mut Player,
    w: &mut Window,
    cx: &mut Context<Player>,
) {
    if event.keystroke.modifiers.modified() {
        return;
    }
    if activate_key(event) {
        cx.stop_propagation();
        select_category(CATEGORIES[index].0, v, cx);
        return;
    }
    // The arrows lead along the column and to the page beside it (`spatial.rs`).
    let index = match event.keystroke.key.as_str() {
        "home" => 0,
        "end" => CATEGORIES.len() - 1,
        _ => return,
    };
    v.app().native_settings.category_focus(cx)[index].focus(w, cx);
    cx.stop_propagation();
    cx.notify();
}

fn category_button(index: usize, a: &Desktop, selected: bool, cx: &Context<Player>) -> Stateful<Div> {
    let (category, label, icon) = CATEGORIES[index];
    let caption = category.caption(cx);
    let theme = shell::colors(a);
    let accent = theme.secondary.to_rgb_u32();
    let indicator = tint(theme.background_elevated.to_rgb_u32(), accent, 0.075);
    let chip = tint(indicator, accent, 0.15);
    let button = div()
        .id(label)
        .role(Role::Tab)
        .aria_selected(selected)
        .aria_label(caption)
        .reach_as(
            format!("settings-category:{index}"),
            &a.native_settings.category_focus(cx)[index],
            spatial::Place::Column,
            cx,
        )
        .cursor_pointer()
        .flex()
        .when(crate::locale::is_rtl(cx), |s| {
            s.flex_row_reverse().text_align(gpui::TextAlign::Right)
        })
        .flex_none()
        .items_center()
        .gap_3()
        .mx_3()
        .my(px(2.))
        // With the border, 16 and 12.
        .px(px(15.))
        .py(px(11.))
        .border_1()
        .border_color(gpui::transparent_black())
        .rounded(px(10.))
        .font_weight(if selected {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::MEDIUM
        })
        .text_size(px(15. * dialog::SCALE))
        .line_height(px(22. * dialog::SCALE))
        .text_color(rgb(if selected { 0xf5f7f8 } else { 0x969ca3 }))
        .when(selected, |s| s.bg(rgb(indicator)))
        .hover(|s| s.bg(rgb(0x303030)))
        .focus_visible(|s| s.border_color(rgb(0xf5f5f5)))
        .child(
            div()
                .size(px(32.))
                .rounded(px(8.))
                .flex()
                .items_center()
                .justify_center()
                .when(selected, |s| s.bg(rgb(chip)))
                .child(gpui::svg().path(icon).size(px(24.)).text_color(rgb(if selected {
                    accent
                } else {
                    0x969ca3
                }))),
        )
        .child(caption)
        .on_click(cx.listener(move |v, _, _, cx| select_category(category, v, cx)))
        .on_key_down(cx.listener(move |v, event, w, cx| category_keys(index, event, v, w, cx)));
    #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
    let button = button.relative().child(
        gpui::canvas(
            |_, _, _| (),
            move |bounds, _, _, _| {
                fixture::capture(&caption.into(), bounds);
                // A translated category and a settings row may have the same caption.
                fixture::capture(&format!("category:{label}").into(), bounds);
            },
        )
        .absolute()
        .inset_0(),
    );
    button
}
/// Adapt release SettingsScreen.kt's TabletSettingsScreen geometry to the native shell.
pub(super) fn layout(
    content: Div,
    a: &Desktop,
    available_width: f32,
    sidebar: bool,
    cx: &Context<Player>,
) -> Div {
    let rtl = crate::locale::is_rtl(cx);
    let wide = available_width >= 960.;
    let selected = match &a.page {
        Page::Setting(name) => category_for(name),
        Page::Section(Section::Addons) => Category::Watch,
        _ => a.native_settings.category,
    };
    // `topOffset`: below the top bar, and as far down without one.
    let top = if wide {
        112.
    } else if sidebar {
        12.
    } else {
        super::topbar::CHROME + 12.
    };
    let inset = if wide { 40. } else { 16. };
    let external_header = matches!(&a.page,Page::Setting(name) if !handles(name));
    let scroll_id = match &a.page {
        Page::Setting(name) => format!("settings-scroll-{name}"),
        Page::Section(Section::Addons) => "settings-scroll-addons".into(),
        _ => format!("settings-scroll-{}", selected.label()),
    };
    // Catalogs scrolls its own pane while a row is dragged.
    let scroll = if matches!(&a.page, Page::Setting(name) if catalogs::on(name)) {
        a.native_settings.catalog_scroll.clone()
    } else {
        a.panes.handle(&scroll_id)
    };
    let pane = col()
        .id(scroll_id)
        .flex_1()
        .min_w_0()
        .min_h_0()
        .h_full()
        .gap(px(18.))
        .px(px(inset))
        .pt(px(top))
        .pb(px(40.))
        .overflow_y_scroll()
        .track_scroll(&scroll)
        .when(wide, |pane| {
            pane.tab_group()
                .tab_stop(false)
                .track_focus(a.native_settings.content_focus(cx))
        })
        .when(external_header && !a.back.is_empty(), |r| {
            r.child(back_button(cx))
        })
        .when(matches!(a.page, Page::Section(Section::Addons)), |r| {
            r.child(screen_heading(
                crate::locale::tr(cx, "addons_overview_addons", "Addons"),
                a,
                cx,
            ))
        })
        .child(content);
    let pane = if matches!(&a.page, Page::Setting(name) if catalogs::on(name)) {
        catalogs::drag_scroll_pane(pane, a, cx)
    } else {
        pane
    };
    let bar = super::scrollbar::vertical("settings-scrollbar", &scroll, super::scrollbar::Tone::themed(a));
    let pane = div()
        .relative()
        .flex()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .h_full()
        .child(pane)
        .child(bar.top(if wide { top } else { top - 4. }));
    if !wide {
        return div().size_full().min_h_0().flex().child(pane);
    }
    let mut tab_rows = div()
        .id("settings-categories")
        .role(Role::TabList)
        .flex()
        .flex_none()
        .flex_col()
        .gap_0();
    for (index, (category, _, _)) in CATEGORIES.into_iter().enumerate() {
        tab_rows = tab_rows.child(category_button(index, a, selected == category, cx));
    }
    let surface = rgb(shell::colors(a).background_elevated.to_rgb_u32());
    let sidebar = col()
        .id("settings-category-pane")
        .w(px(280.))
        .h_full()
        .min_h_0()
        .flex_none()
        .gap_0()
        .bg(surface)
        .overflow_y_scroll()
        .steer(gpui::Axis::Vertical, cx)
        .pt(px(top))
        .child(
            div()
                .px(px(24.))
                .lines(38. * dialog::SCALE, 42. * dialog::SCALE)
                .under(20.)
                .font_weight(FontWeight::BOLD)
                .when(rtl, |s| s.text_align(gpui::TextAlign::Right))
                .child(labels::page(cx, "Settings")),
        )
        .child(div().h(px(1.)).bg(rgb(0x49454f)))
        .child(div().pt(px(10.)).child(tab_rows));
    div()
        .flex()
        .flex_row()
        .when(rtl, |s| s.flex_row_reverse())
        .size_full()
        .min_h_0()
        .child(sidebar)
        .child(pane)
}
fn back_button(cx: &Context<Player>) -> Stateful<Div> {
    let caption = crate::locale::tr(cx, "action_back", "Back");
    let control = div()
        .id("settings-back")
        .role(Role::Button)
        .aria_label(caption)
        .reach(cx)
        .size(px(36.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .rounded(px(12.))
        .hover(|button| button.bg(gpui::rgba(0xf5f7f814)))
        .focus_visible(|button| button.border_1().border_color(rgb(0xf5f7f8)))
        .child(
            gpui::svg()
                .path(if crate::locale::is_rtl(cx) {
                    "settings-back-rtl"
                } else {
                    "settings-back"
                })
                .size(px(20.))
                .text_color(rgb(0xf5f7f8)),
        )
        .on_click(cx.listener(|v, _, _, cx| settings_header_back(v, cx)))
        .on_key_down(cx.listener(|v, event: &KeyDownEvent, _, cx| {
            if activate_key(event) {
                settings_header_back(v, cx);
                cx.stop_propagation();
            }
        }));
    #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
    let control = control.relative().child(
        gpui::canvas(
            |_, _, _| (),
            move |bounds, _, _, _| fixture::capture(&caption.into(), bounds),
        )
        .absolute()
        .inset_0(),
    );
    control
}

fn settings_header_back(v: &mut Player, cx: &mut Context<Player>) {
    if matches!(v.app().page, Page::Section(Section::Addons)) {
        addons_back(v, cx);
    } else {
        v.back_screen(cx);
    }
}

fn screen_heading(name: &str, a: &Desktop, cx: &Context<Player>) -> Div {
    let mut title = row().when(crate::locale::is_rtl(cx), |s| {
        s.flex_row_reverse().text_align(gpui::TextAlign::Right)
    });
    if !a.back.is_empty() || matches!(a.page, Page::Section(Section::Addons)) {
        title = title.child(back_button(cx))
    }
    title.gap(px(12.)).child(
        dialog::words(26., 30.)
            .font_weight(FontWeight::SEMIBOLD)
            .child(name.to_owned()),
    )
}

pub(super) fn handles(page: &str) -> bool {
    matches!(
        page,
        "Account"
            | "Home Layout"
            | "Poster customization"
            | "Hover preview"
            | catalogs::ROUTE
            | "Detail Page"
            | "Continue Watching"
            | "Layout"
            | "Streams"
            | "Appearance"
            | "P2P streaming"
            | usenet::ALL
            | usenet::SORTING
            | usenet::STATS
            | usenet::DIAGNOSTICS
            | servers::ALL
            | servers::ONE
            | "Tracking"
            | "Playback"
            | "Stream selection"
            | "Player"
            | "Player interface"
            | "Video"
            | "Audio"
            | "Subtitles"
            | "Up Next"
            | "Skip segments"
            | "Content discovery"
            | "Integrations"
            | debrid::ROUTE
            | metadata::TMDB
            | metadata::RATINGS
            | plugins::ROUTE
            | "Advanced"
            | "About"
            | "Licenses & attributions"
            | supporters::ROUTE
    )
}

type HomeSettingsView = (HomeCatalogSettings, Vec<Catalog>, Vec<String>);
fn load_home(data: &Data) -> Result<HomeSettingsView> {
    let settings = data.native_home_settings()?;
    let mut catalogs: Vec<_> = data
        .home_sources()?
        .into_iter()
        .filter(|c| c.entry.shows_on_home())
        .collect();
    let hero = data.native_home_hero_sources(&catalogs)?;
    service::order_catalogs(&settings, &mut catalogs);
    Ok((settings, catalogs, hero))
}

/// Who is signed in, and whether the last profile opens by itself.
async fn remembered_profile(accounts: &Accounts) -> Result<(User, bool)> {
    let user = accounts.current_user().await.ok_or("Sign in again.")?;
    let profiles = accounts
        .profile_state()
        .await
        .map_err(|_| "Could not load your profile preferences.")?;
    Ok((user, profiles.remember_last_profile_enabled))
}

pub(super) fn open(view: &mut Player, page: &str, cx: &mut Context<Player>) -> bool {
    if !handles(page) {
        return false;
    }
    let a = view.app();
    let Some(data) = a.data.clone() else { return true };
    let host = a.host.clone();
    a.native_settings.category = category_for(page);
    a.navigate(Page::Setting(page.into()), true);
    match page {
        plugins::ROUTE => plugins::load(view, cx),
        "Content discovery" => playback::load(view, cx),
        page if playback::is(page) => playback::load(view, cx),
        "Streams" => badges::load(view, cx),
        catalogs::ROUTE => catalogs::load(view, cx),
        "Home Layout" => {
            a.native_settings.home = None;
            a.native_settings.hero_sources_expanded = false;
            view.job(async move { load_home(&data) }, cx, |v, p, cx| {
                v.app().native_settings.home = Some(p);
                catalogs::load(v, cx);
            });
        }
        "Continue Watching" => {
            a.native_settings.continue_prefs = None;
            view.job(async move { data.continue_preferences() }, cx, |v, p, _| {
                v.app().native_settings.continue_prefs = Some(p)
            });
        }
        "Tracking" => view.load_trackers(cx),
        supporters::ROUTE => supporters::load(view, cx),
        debrid::ROUTE => view.load_debrid(cx),
        servers::ALL | servers::ONE => view.load_servers(cx),
        page if usenet::is(page) => usenet::load(view, page, cx),
        metadata::TMDB => metadata::load(view, metadata::TMDB, cx),
        metadata::RATINGS => metadata::load(view, metadata::RATINGS, cx),
        "Poster customization" => own_posters::opened(a),
        "Detail Page" => {
            view.job(async move { Ok(data.offers_shuffle()) }, cx, |v, offers, _| {
                v.app().native_settings.shuffles = Some(offers)
            });
        }
        "Advanced" => {
            a.native_settings.watching_cleared = false;
            a.native_settings.cache_sizes = None;
            a.native_settings.older.opened();
            a.native_settings.discord_allowed = None;
            view.job(
                async move {
                    // Without an account no profile is remembered, and the rest is still there.
                    let account = match host {
                        Some(Host::Cloud(accounts, _)) => remembered_profile(&accounts).await.ok(),
                        _ => None,
                    };
                    Ok((account, super::discord::allowed(&data)?, data.cache_sizes()))
                },
                cx,
                |v, (account, allowed, sizes), _| {
                    let ui = &mut v.app().native_settings;
                    ui.account = account;
                    ui.discord_allowed = Some(allowed);
                    ui.cache_sizes = Some(sizes);
                },
            );
        }
        "Account" => {
            a.native_settings.account = None;
            if let Some(Host::Cloud(accounts, _)) = host {
                view.job(
                    async move { remembered_profile(&accounts).await },
                    cx,
                    |v, p, _| v.app().native_settings.account = Some(p),
                )
            } else {
                cx.notify()
            }
        }
        _ => cx.notify(),
    }
    true
}

/// Reads the open page again after the account changed what it shows. A page that is being edited
/// stays as it is.
pub(super) fn reread(view: &mut Player, page: &str, cx: &mut Context<Player>) {
    let a = view.app();
    if a.native_settings.home_display_editor.is_some() {
        return;
    }
    let shown = page.to_owned();
    let here = move |page: &Page| matches!(page, Page::Setting(open) if *open == shown);
    match page {
        "Content discovery" => playback::load(view, cx),
        page if playback::is(page) => playback::load(view, cx),
        "Streams" => badges::load(view, cx),
        debrid::ROUTE => view.read_debrid(cx),
        page if usenet::is(page) => view.read_usenet(cx),
        metadata::TMDB => metadata::read(view, metadata::TMDB, cx),
        metadata::RATINGS => metadata::read(view, metadata::RATINGS, cx),
        "Poster customization" => own_posters::reread(a),
        "Continue Watching" => view.read_for_page(
            here,
            Data::continue_preferences,
            |v, p, _| v.app().native_settings.continue_prefs = Some(p),
            cx,
        ),
        "Home Layout" => view.read_for_page(
            here,
            load_home,
            |v, p, _| v.app().native_settings.home = Some(p),
            cx,
        ),
        catalogs::ROUTE if !a.loading => catalogs::load(view, cx),
        _ => {}
    }
}

impl Player {
    // Enter submits the current committed draft. Catalog title changes also persist
    // directly as the person types; no additional Save action is required.
    pub(super) fn save_home_display_name(&mut self, cx: &mut Context<Self>) {
        self.save_catalog_name(cx);
    }

    pub(super) fn cancel_home_display_name(&mut self, cx: &mut Context<Self>) {
        let a = self.app();
        a.native_settings.home_display_editor = None;
        a.fields.home_display_name.clear();
        if a.fields.focus == Some(Field::HomeDisplayName) {
            a.fields.focus = None;
            a.fields.marked = None;
        }
        cx.notify();
    }

    pub(super) fn home_setting(&mut self, change: HomeSetting, cx: &mut Context<Self>) {
        let refresh_home = matches!(&change, HomeSetting::HeroSource(..));
        if self.app().loading {
            return;
        }
        let Some(d) = self.app().data.clone() else { return };
        self.job(
            async move {
                d.set_native_home(change)?;
                load_home(&d)
            },
            cx,
            move |v, p, _| {
                let a = v.app();
                a.native_settings.home = Some(p);
                if refresh_home {
                    a.home.complete = false;
                }
            },
        )
    }

    fn remember_profile(&mut self, user: User, on: bool, cx: &mut Context<Self>) {
        if self.app().loading {
            return;
        }
        let Some(account) = self.cloud() else { return };
        self.job(
            async move {
                if account.current_user().await.as_ref() != Some(&user) {
                    return Err("Sign in again.".into());
                }
                let p = account
                    .set_remember_last_profile(on)
                    .await
                    .map_err(|_| "Could not save your profile preference.")?;
                Ok((user, p.remember_last_profile_enabled))
            },
            cx,
            |v, p, _| v.app().native_settings.account = Some(p),
        )
    }

    fn set_discord_presence(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.app().loading {
            return;
        }
        let Some(data) = self.app().data.clone() else {
            return;
        };
        // Apply revocation to the current session immediately even if disk persistence fails.
        if !enabled {
            self.app().presence.end();
        }
        self.job(
            async move { super::discord::set_allowed(&data, enabled) },
            cx,
            |v, saved, _| {
                v.app().native_settings.discord_allowed = Some(saved);
            },
        );
    }
}

pub(super) fn activate_key(event: &KeyDownEvent) -> bool {
    let mods = event.keystroke.modifiers;
    !event.is_held
        && !mods.platform
        && !mods.control
        && !mods.alt
        && !mods.shift
        && matches!(event.keystroke.key.as_str(), "enter" | "space")
}

pub(super) fn page_caption<'a>(page: &'a str, cx: &gpui::App) -> &'a str {
    labels::page(cx, page)
}

pub(super) fn settings_row(
    id: impl Into<ElementId>,
    title: impl Into<SharedString>,
    description: impl Into<SharedString>,
    trailing: impl Into<SharedString>,
    cx: &Context<Player>,
    action: impl Fn(&mut Player, &mut Context<Player>) + 'static,
) -> Stateful<Div> {
    let title = title.into();
    let description: SharedString = description.into();
    let trailing: SharedString = trailing.into();
    let action = std::rc::Rc::new(action);
    let rtl = crate::locale::is_rtl(cx);
    let click = action.clone();
    let button = div()
        .id(id)
        .role(Role::Button)
        .aria_label(title.clone())
        .aria_description(description.clone())
        .reach(cx)
        .cursor_pointer()
        .flex()
        .flex_none()
        .when(rtl, |s| s.flex_row_reverse().text_align(gpui::TextAlign::Right))
        .items_center()
        .justify_between()
        .gap_4()
        .w_full()
        .min_h(px(64.))
        // With the border, 16 and 8.
        .px(px(15.))
        .py(px(7.))
        .border_1()
        .border_color(gpui::transparent_black())
        .rounded(px(10.))
        .bg(rgb(shell::palette().background_card.to_rgb_u32()))
        .hover(|s| s.bg(rgb(0x303030)))
        .focus_visible(|s| s.border_color(rgb(0xf5f5f5)))
        .child(
            col()
                .gap_1()
                .child(div().font_weight(FontWeight::SEMIBOLD).child(title.clone()))
                .child(muted(description).text_sm()),
        )
        .child(div().flex_none().text_sm().text_color(rgb(0xbdbdbd)).child(
            if rtl && trailing.as_ref() == "›" {
                SharedString::from("‹")
            } else {
                trailing.clone()
            },
        ))
        .on_click(cx.listener(move |v, _, _, cx| click(v, cx)))
        .on_key_down(cx.listener(move |v, event: &KeyDownEvent, _, cx| {
            if activate_key(event) {
                cx.stop_propagation();
                action(v, cx);
            }
        }));
    #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
    let button = button.relative().child(
        gpui::canvas(
            |_, _, _| (),
            move |bounds, _, _, _| fixture::capture(&title, bounds),
        )
        .absolute()
        .inset_0(),
    );
    button
}
pub(super) fn root(a: &Desktop, available_width: f32, cx: &Context<Player>) -> Div {
    let wide = available_width >= 960.;
    let query = a.fields.get(Field::SettingsSearch);
    let title = if wide && query.trim().is_empty() {
        a.native_settings.category.caption(cx)
    } else {
        labels::page(cx, "Settings")
    };
    let head = if wide {
        screen_heading(title, a, cx)
    } else {
        div()
            .when(crate::locale::is_rtl(cx), |s| {
                s.text_align(gpui::TextAlign::Right)
            })
            .lines(38. * dialog::SCALE, 42. * dialog::SCALE)
            .font_weight(FontWeight::BOLD)
            .child(title)
    };
    let mut body = col()
        .gap(px(if wide { 18. } else { 12. }))
        .child(search::field(a, cx));
    if !query.trim().is_empty() {
        body = body.child(search::results(query, a, cx));
    } else if wide {
        body = body
            .child(menus::category(a.native_settings.category, a, cx))
            .child(menus::footer(a, cx));
    } else {
        for (category, _, _) in CATEGORIES {
            body = body.child(menus::category(category, a, cx));
        }
        body = body.child(menus::footer(a, cx));
    }
    col().w_full().gap(px(18.)).child(head).child(body)
}

impl Player {
    fn apply_native_theme(&mut self, theme: nuvio_core::theme::AppTheme, cx: &mut Context<Self>) {
        if self.app().loading {
            return;
        }
        let Some(data) = self.app().data.clone() else {
            return;
        };
        self.job(async move { data.set_native_theme(theme) }, cx, |v, theme, _| {
            if let Some(data) = v.app().data.as_mut() {
                data.theme = theme;
            }
        })
    }
}
pub(super) fn render(page: &str, a: &Desktop, available_width: f32, cx: &Context<Player>) -> Div {
    let title = labels::page(cx, page);
    let p = col()
        .w_full()
        .min_w_0()
        .gap(px(18.))
        .child(screen_heading(title, a, cx));
    match page {
        "Account" => system::account(p, a, cx),
        "Home Layout" => home_layout::screen(p, a, cx),
        "Poster customization" => cards::screen(p, a, cx),
        "Hover preview" => cards::hover(p, a, cx),
        catalogs::ROUTE => catalogs::screen(p, a, cx),
        "Continue Watching" => watching::screen(p, a, cx),
        "Detail Page" => meta_layout::screen(p, a, cx),
        "Streams" => badges::screen(p, a, cx),
        "Appearance" => {
            // The pane without the categories beside it and its padding.
            let around = if available_width >= 960. { 360. } else { 32. };
            look::screen(p, a, available_width - around, cx)
        }
        "Layout" => menus::layout(p, a, cx),
        page if usenet::is(page) => usenet::screen(page, p, a, cx),
        servers::ALL => servers::all(p, a, cx),
        servers::ONE => servers::one(p, a, cx),
        "Tracking" => trackers::screen(p, a, cx),

        "Content discovery" => menus::discovery(p, a, cx),
        "Playback" => p.child(playback::root(a, cx)),
        page if playback::is(page) => playback::screen(page, p, a, cx),
        "Advanced" => system::advanced(p, a, cx),
        plugins::ROUTE => plugins::screen(p, a, cx),
        "Integrations" => menus::integrations(p, a, cx),
        debrid::ROUTE => debrid::screen(p, a, cx),
        metadata::TMDB => metadata::tmdb(p, a, cx),
        metadata::RATINGS => metadata::ratings(p, a, cx),
        "About" => menus::about(p, a, cx),
        supporters::ROUTE => supporters::screen(p, a, cx),
        "Licenses & attributions" => attributions::screen(p, a, cx),

        _ => p,
    }
}

#[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
pub(super) mod fixture {
    use super::*;
    use gpui::{Bounds, HeadlessAppContext, Pixels, SharedString, WindowHandle, point, size};
    use std::{cell::RefCell, collections::BTreeMap, path::PathBuf};
    thread_local! {
        static POSITIONS: RefCell<BTreeMap<String, Bounds<Pixels>>> = const { RefCell::new(BTreeMap::new()) };
    }
    /// Tells where its parent is, by a name.
    pub(in crate::desktop) fn marked(name: &'static str) -> gpui::Canvas<()> {
        let mark = gpui::canvas(|_, _, _| (), move |bounds, _, _, _| capture(&name.into(), bounds));
        mark.absolute().inset_0()
    }
    pub(in crate::desktop) fn capture(label: &SharedString, bounds: Bounds<Pixels>) {
        POSITIONS.with_borrow_mut(|seen| {
            seen.insert(label.to_string(), bounds);
        });
    }
    fn update<R>(
        app: &mut HeadlessAppContext,
        win: WindowHandle<Player>,
        action: impl FnOnce(&mut Player, &mut Context<Player>) -> R,
    ) -> R {
        app.update_window(win.into(), |root, _, cx| {
            root.downcast::<Player>().ok().unwrap().update(cx, action)
        })
        .unwrap()
    }
    fn wait(app: &mut HeadlessAppContext, win: WindowHandle<Player>, wanted: impl Fn(&Desktop) -> bool) {
        let start = Instant::now();
        loop {
            app.run_until_parked();
            if update(app, win, |v, _| wanted(v.app())) {
                return;
            }
            assert!(
                start.elapsed() < Duration::from_secs(8),
                "Settings operation timed out"
            );
            std::thread::sleep(Duration::from_millis(8));
        }
    }
    fn draw(app: &mut HeadlessAppContext, win: WindowHandle<Player>) {
        POSITIONS.with_borrow_mut(BTreeMap::clear);
        super::catalogs::clear_observed_bounds();
        app.update_window(win.into(), |_, w, cx| w.draw(cx).clear(cx))
            .unwrap();
    }
    /// A page that is still read shows its rows a little later.
    fn await_row(app: &mut HeadlessAppContext, win: WindowHandle<Player>, label: &str) {
        let start = Instant::now();
        loop {
            app.run_until_parked();
            draw(app, win);
            if POSITIONS.with_borrow(|seen| seen.contains_key(label)) {
                return;
            }
            assert!(start.elapsed() < Duration::from_secs(8), "{label} was not shown");
            std::thread::sleep(Duration::from_millis(8));
        }
    }
    pub(in crate::desktop) fn press(app: &mut HeadlessAppContext, win: WindowHandle<Player>, label: &str) {
        let viewport = app
            .update_window(win.into(), |_, w, _| w.viewport_size())
            .unwrap();
        let mut retries = 0;
        let position = loop {
            draw(app, win);
            let b = POSITIONS
                .with_borrow(|seen| seen.get(label).copied())
                .or_else(|| super::catalogs::observed_bounds(label))
                .unwrap_or_else(|| panic!("Missing settings row: {label}"));
            let center = point(b.left() + b.size.width * 0.5, b.top() + b.size.height * 0.5);
            if center.y > px(4.) && center.y < viewport.height - px(4.) {
                break center;
            }
            assert!(
                retries < 10,
                "{label} remained outside the scrollable Settings viewport at {center:?}"
            );
            retries += 1;
            app.update_window(win.into(), |_, w, cx| {
                let pointer = point(
                    center.x.max(px(4.)).min(viewport.width - px(4.)),
                    viewport.height * 0.72,
                );
                let delta = (viewport.height * 0.5 - center.y)
                    .max(-viewport.height * 0.70)
                    .min(viewport.height * 0.70);
                w.simulate_mouse_move(pointer, cx);
                w.draw(cx).clear(cx);
                w.dispatch_event(
                    gpui::PlatformInput::Scroll(gpui::ScrollEvent {
                        position: pointer,
                        delta: gpui::ScrollDelta::Pixels(point(px(0.), delta)),
                        modifiers: Default::default(),
                        source: gpui::ScrollSource::Pointer,
                        touch_phase: gpui::TouchPhase::Moved,
                    }),
                    cx,
                );
            })
            .unwrap();
            app.run_until_parked();
        };
        app.update_window(win.into(), |_, w, cx| {
            w.simulate_mouse_move(position, cx);
            w.draw(cx).clear(cx);
            w.dispatch_event(
                gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                    button: gpui::MouseButton::Left,
                    position,
                    modifiers: Default::default(),
                    click_count: 1,
                    first_mouse: false,
                }),
                cx,
            );
            w.dispatch_event(
                gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                    button: gpui::MouseButton::Left,
                    position,
                    modifiers: Default::default(),
                    click_count: 1,
                }),
                cx,
            );
        })
        .unwrap();
    }

    #[test]
    #[ignore = "run tools/verify-desktop.sh with native fonts and isolated storage"]
    fn real_desktop_usenet_statistics_filters_resets_and_shows_measured_diagnostics() {
        use nuvio_engines::usenet::model::{UsenetIndexer, UsenetProvider, UsenetSourceConfiguration};
        use nuvio_storage::secrets::{AesGcmCipher, SecretProtection};
        let scratch = PathBuf::from(std::env::var_os("NUVIO_APP_SMOKE_DIR").expect("Use verify-desktop.sh"));
        let db = nuvio_storage::Database::open_in_memory_with_protection(SecretProtection::required(Some(
            Arc::new(AesGcmCipher::new(&[0x5a; 32])),
        )))
        .unwrap();
        let host = Host::Local(Arc::new(db));
        let mut app = HeadlessAppContext::with_platform(
            gpui_platform::current_platform(true).text_system(),
            Arc::new(crate::assets::Assets),
            gpui_platform::current_headless_renderer,
        );
        app.update(|cx| crate::assets::load_fonts(cx));
        let win = app
            .open_window(size(px(1100.), px(860.)), move |w, cx| {
                cx.new(|cx| {
                    let mut v = Player::new(w, cx);
                    v.start_host(move || Ok(host), cx);
                    v
                })
            })
            .unwrap();
        app.simulate_window_scale_factor_change(win.into(), 1.0);
        wait(&mut app, win, |a| !a.loading && a.data.is_some());
        let config = UsenetSourceConfiguration {
            indexers: vec![UsenetIndexer {
                name: "Synthetic only".into(),
                api_url: "http://127.0.0.1:8000".into(),
                api_key: "fixture-private".into(),
                ..Default::default()
            }],
            providers: vec![UsenetProvider {
                name: "Synthetic only".into(),
                host: "127.0.0.1".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        use crate::services::usenet::measurements;
        measurements::fixture_engine();
        let here = |a: &Desktop, page: &str| matches!(&a.page, Page::Setting(open) if open == page);
        update(&mut app, win, |v, cx| {
            let data = v.app().data.as_ref().unwrap();
            data.save_usenet_profile_config(&config).unwrap();
            measurements::fixture_sample(data);
            v.open_setting(usenet::ALL, cx);
        });
        await_row(&mut app, win, "usenet-statistics");
        press(&mut app, win, "usenet-statistics");
        wait(&mut app, win, |a| here(a, usenet::STATS));
        let read = |a: &Desktop| a.data.as_ref().unwrap().usenet_counts().unwrap().unwrap();
        let (indexer, provider) = (&config.indexers[0].id, &config.providers[0].id);
        let searches = |a: &Desktop| read(a).indexers[indexer].counts.map(|counts| counts.searches);
        wait(&mut app, win, |a| {
            read(a).providers[provider]
                .counts
                .is_some_and(|counts| counts.bytes == 4096)
        });
        draw(&mut app, win);
        app.capture_screenshot(win.into())
            .unwrap()
            .save(scratch.join("usenet-statistics-native.png"))
            .unwrap();
        press(&mut app, win, "usenet-content");
        press(&mut app, win, "Shows");
        wait(&mut app, win, |a| searches(a).is_none());
        press(&mut app, win, "usenet-content");
        press(&mut app, win, "Movies");
        wait(&mut app, win, |a| searches(a) == Some(1));
        press(&mut app, win, "usenet-reset");
        assert!(update(&mut app, win, |v, cx| {
            let asks = v.app().native_settings.controls.modal();
            v.drop_setting_dialog(cx);
            asks
        }));
        assert!(update(&mut app, win, |v, _| searches(v.app()) == Some(1)));
        update(&mut app, win, |v, _| {
            v.app().data.as_ref().unwrap().reset_usenet_counts()
        });
        wait(&mut app, win, |a| searches(a).is_none());
        update(&mut app, win, |v, cx| v.back_screen(cx));
        wait(&mut app, win, |a| here(a, usenet::ALL));
        press(&mut app, win, "usenet-last-startup");
        wait(&mut app, win, |a| here(a, usenet::DIAGNOSTICS));
        draw(&mut app, win);
        app.capture_screenshot(win.into())
            .unwrap()
            .save(scratch.join("usenet-diagnostics-native.png"))
            .unwrap();
    }

    #[test]
    #[ignore = "run tools/verify-desktop.sh with native fonts and isolated storage"]
    fn real_desktop_usenet_sorting_reorders_preview_and_persists_only_after_save() {
        let scratch = PathBuf::from(std::env::var_os("NUVIO_APP_SMOKE_DIR").expect("Use verify-desktop.sh"));
        use nuvio_storage::secrets::{AesGcmCipher, SecretProtection};
        let store = nuvio_storage::Database::open_in_memory_with_protection(SecretProtection::required(
            Some(Arc::new(AesGcmCipher::new(&[0x49; 32]))),
        ))
        .unwrap();
        let host = Host::Local(Arc::new(store));
        let mut app = HeadlessAppContext::with_platform(
            gpui_platform::current_platform(true).text_system(),
            Arc::new(crate::assets::Assets),
            gpui_platform::current_headless_renderer,
        );
        app.update(|cx| crate::assets::load_fonts(cx));
        let win = app
            .open_window(size(px(1100.), px(860.)), move |w, cx| {
                cx.new(|cx| {
                    let mut v = Player::new(w, cx);
                    v.start_host(move || Ok(host), cx);
                    v
                })
            })
            .unwrap();
        app.simulate_window_scale_factor_change(win.into(), 1.0);
        wait(&mut app, win, |a| !a.loading && a.data.is_some());
        use nuvio_engines::usenet::ranking::{editing::starting_draft, profile::StreamRankingKey};
        update(&mut app, win, |v, cx| v.open_setting(usenet::ALL, cx));
        await_row(&mut app, win, "usenet-customize");
        press(&mut app, win, "usenet-customize");
        wait(
            &mut app,
            win,
            |a| matches!(&a.page, Page::Setting(open) if open == usenet::SORTING),
        );
        let read = |a: &Desktop| a.data.as_ref().unwrap().usenet_profile_config().unwrap();
        let initial = update(&mut app, win, |v, _| read(v.app()));
        let order = |config: &nuvio_engines::usenet::model::UsenetSourceConfiguration| {
            starting_draft(&config.ranking, config.sort).sort
        };
        let before = order(&initial);
        let at = before
            .iter()
            .position(|one| one.key == StreamRankingKey::Size)
            .unwrap();
        let up = format!("usenet-priority-up-{at}");
        press(&mut app, win, &up);
        assert_eq!(update(&mut app, win, |v, _| read(v.app())), initial);
        press(&mut app, win, "Discard changes");
        press(&mut app, win, &up);
        press(&mut app, win, "Save");
        wait(&mut app, win, |a| read(a) != initial);
        let after = order(&update(&mut app, win, |v, _| read(v.app())));
        assert_eq!((after[at - 1], after[at]), (before[at], before[at - 1]));
        press(&mut app, win, "Preview sorting");
        draw(&mut app, win);
        app.capture_screenshot(win.into())
            .unwrap()
            .save(scratch.join("usenet-sorting-native.png"))
            .unwrap();
    }

    #[test]
    #[ignore = "run tools/verify-desktop.sh with native fonts and isolated storage"]
    fn real_desktop_plugins_are_installed_tested_and_switched_off() {
        let scratch = PathBuf::from(std::env::var_os("NUVIO_APP_SMOKE_DIR").expect("Use verify-desktop.sh"));
        let port = crate::services::plugins::fixture_repository();
        let host = Host::Local(Arc::new(nuvio_storage::Database::open_in_memory().unwrap()));
        let mut app = HeadlessAppContext::with_platform(
            gpui_platform::current_platform(true).text_system(),
            Arc::new(crate::assets::Assets),
            gpui_platform::current_headless_renderer,
        );
        app.update(|cx| crate::assets::load_fonts(cx));
        let win = app
            .open_window(size(px(1100.), px(860.)), move |w, cx| {
                cx.new(|cx| {
                    let mut v = Player::new(w, cx);
                    v.start_host(move || Ok(host), cx);
                    v
                })
            })
            .unwrap();
        app.simulate_window_scale_factor_change(win.into(), 1.0);
        wait(&mut app, win, |a| !a.loading && a.data.is_some());
        update(&mut app, win, |v, cx| v.open_setting(plugins::ROUTE, cx));
        wait(&mut app, win, |a| a.native_settings.plugins.shown().is_some());
        update(&mut app, win, |v, cx| {
            *v.app().fields.get_mut(Field::PluginRepository) = format!("http://127.0.0.1:{port}");
            cx.notify();
        });
        press(&mut app, win, "Install Plugin Repository");
        let shown = |a: &Desktop| {
            let state = a.native_settings.plugins.shown()?;
            state.scrapers.first().map(|one| one.enabled)
        };
        wait(&mut app, win, |a| shown(a) == Some(true));
        press(&mut app, win, "Test Provider");
        wait(&mut app, win, |a| a.native_settings.plugins.tested() == Some(1));
        draw(&mut app, win);
        app.capture_screenshot(win.into())
            .unwrap()
            .save(scratch.join("plugins-native.png"))
            .unwrap();
        press(&mut app, win, "Demo provider");
        wait(&mut app, win, |a| shown(a) == Some(false));
    }

    #[test]
    #[ignore = "run tools/verify-desktop.sh with Vulkan/real fonts"]
    fn real_desktop_dutch_settings_search_routes() {
        let scratch = PathBuf::from(std::env::var_os("NUVIO_APP_SMOKE_DIR").expect("Use verify-desktop.sh"));
        let root = scratch.join("dutch-settings-ui");
        std::fs::create_dir_all(&root).unwrap();
        let locale = crate::locale::Locale::load(root.join("fixture-language"), "en".into())
            .save("nl")
            .unwrap();
        let mut app = HeadlessAppContext::with_platform(
            gpui_platform::current_platform(true).text_system(),
            Arc::new(crate::assets::Assets),
            gpui_platform::current_headless_renderer,
        );
        app.update(|cx| {
            crate::assets::load_fonts(cx);
            cx.set_global(locale);
        });
        let win = app
            .open_window(size(px(1100.), px(860.)), |w, cx| {
                cx.new(|cx| {
                    let mut player = Player::new(w, cx);
                    player.start_host(move || Host::configured(&root, "", ""), cx);
                    player
                })
            })
            .unwrap();
        app.simulate_window_scale_factor_change(win.into(), 1.0);
        wait(&mut app, win, |a| !a.loading && a.data.is_some());
        update(&mut app, win, |v, cx| v.section(Section::Settings, cx));
        press(&mut app, win, "Diensten");
        assert!(update(&mut app, win, |v, _| v.app().native_settings.category
            == Category::Services));
        draw(&mut app, win);
        assert!(POSITIONS.with_borrow(|seen| seen.contains_key("Integraties")));
        app.capture_screenshot(win.into())
            .unwrap()
            .save(scratch.join("settings-dutch-services.png"))
            .unwrap();

        // The text enters through the native field, and what it finds opens the canonical route,
        // not a second ad-hoc translated page ID.
        press(&mut app, win, "Search settings");
        draw(&mut app, win);
        app.update_window(win.into(), |_, w, cx| {
            for key in ["g", "e", "a", "v", "a", "n", "c", "e", "e", "r", "d"] {
                w.dispatch_keystroke(gpui::Keystroke::parse(key).unwrap(), cx);
            }
        })
        .unwrap();
        press(&mut app, win, "Geavanceerd");
        wait(&mut app, win, |a| {
            matches!(&a.page,Page::Setting(s) if s=="Advanced") && !a.loading
        });
        assert_eq!(
            update(&mut app, win, |_, cx| labels::page(cx, "Advanced")),
            "Geavanceerd"
        );

        press(&mut app, win, "Systeem");
        press(&mut app, win, "Search settings");
        draw(&mut app, win);
        app.update_window(win.into(), |_, w, cx| {
            for key in ["g", "a", "m", "e", "p", "a", "d"] {
                w.dispatch_keystroke(gpui::Keystroke::parse(key).unwrap(), cx);
            }
        })
        .unwrap();
        assert_eq!(
            update(&mut app, win, |_, cx| labels::page(cx, "Gamepad")),
            "Controller Input"
        );
        press(&mut app, win, "Controller Input");
        wait(&mut app, win, |a| {
            matches!(&a.page,Page::Setting(s) if s=="Advanced") && !a.loading
        });
        // It only leads there: the gamepad works until it is turned off.
        assert!(update(&mut app, win, |v, _| v
            .app()
            .data
            .as_ref()
            .unwrap()
            .controller_enabled));
        draw(&mut app, win);
        app.capture_screenshot(win.into())
            .unwrap()
            .save(scratch.join("settings-dutch-english-fallback.png"))
            .unwrap();
    }
    #[test]
    #[ignore = "run tools/verify-desktop.sh with Vulkan/real fonts"]
    fn real_desktop_advanced_cache_controls() {
        let scratch = PathBuf::from(std::env::var_os("NUVIO_APP_SMOKE_DIR").expect("Use verify-desktop.sh"));
        let root = scratch.join("cache-profile-ui");
        let mut app = HeadlessAppContext::with_platform(
            gpui_platform::current_platform(true).text_system(),
            Arc::new(crate::assets::Assets),
            gpui_platform::current_headless_renderer,
        );
        app.update(|cx| crate::assets::load_fonts(cx));
        let win = app
            .open_window(size(px(1100.), px(860.)), |w, cx| {
                cx.new(|cx| {
                    let mut v = Player::new(w, cx);
                    v.start_host(move || Host::configured(&root, "", ""), cx);
                    v
                })
            })
            .unwrap();
        app.simulate_window_scale_factor_change(win.into(), 1.);
        wait(&mut app, win, |a| !a.loading && a.data.is_some());
        update(&mut app, win, |v, cx| v.open_setting("Advanced", cx));
        wait(&mut app, win, |a| {
            a.native_settings.discord_allowed == Some(false)
        });
        press(&mut app, win, "Instant Home");
        wait(&mut app, win, |a| {
            !a.loading && a.data.as_ref().unwrap().performance.instant
        });
        await_row(&mut app, win, "Catalog refresh");
        draw(&mut app, win);
        app.capture_screenshot(win.into())
            .unwrap()
            .save(scratch.join("performance-settings.png"))
            .unwrap();
        press(&mut app, win, "Clear all caches");
        wait(&mut app, win, |a| {
            !a.loading && a.native_settings.cache_sizes.is_some()
        });
        assert!(update(&mut app, win, |v, _| v
            .app()
            .data
            .as_ref()
            .unwrap()
            .performance
            .instant));
        press(&mut app, win, "Restore performance defaults");
        wait(&mut app, win, |a| {
            !a.loading
                && a.data.as_ref().unwrap().performance == services::performance::Performance::default()
        });
    }

    #[test]
    #[ignore = "run tools/verify-desktop.sh with Vulkan/real fonts"]
    fn real_desktop_discord_profile_consent_advanced_route() {
        let scratch = PathBuf::from(std::env::var_os("NUVIO_APP_SMOKE_DIR").expect("Use verify-desktop.sh"));
        let root = scratch.join("discord-profile-ui");
        let mut app = HeadlessAppContext::with_platform(
            gpui_platform::current_platform(true).text_system(),
            Arc::new(crate::assets::Assets),
            gpui_platform::current_headless_renderer,
        );
        app.update(|cx| crate::assets::load_fonts(cx));
        let win = app
            .open_window(size(px(1100.), px(860.)), |w, cx| {
                cx.new(|cx| {
                    let mut v = Player::new(w, cx);
                    v.start_host(move || Host::configured(&root, "", ""), cx);
                    v
                })
            })
            .unwrap();
        app.simulate_window_scale_factor_change(win.into(), 1.);
        wait(&mut app, win, |a| !a.loading && a.data.is_some());
        update(&mut app, win, |v, cx| v.open_setting("Advanced", cx));
        wait(&mut app, win, |a| {
            a.native_settings.discord_allowed == Some(false)
        });
        press(&mut app, win, "Discord Rich Presence");
        wait(&mut app, win, |a| a.native_settings.discord_allowed == Some(true));
        assert!(update(&mut app, win, |v, _| super::super::discord::allowed(
            v.app().data.as_ref().unwrap()
        )
        .unwrap()));
        draw(&mut app, win);
        app.capture_screenshot(win.into())
            .unwrap()
            .save(scratch.join("discord-advanced-opted-in.png"))
            .unwrap();
        press(&mut app, win, "Discord Rich Presence");
        wait(&mut app, win, |a| {
            a.native_settings.discord_allowed == Some(false)
        });
        assert!(!update(&mut app, win, |v, _| super::super::discord::allowed(
            v.app().data.as_ref().unwrap()
        )
        .unwrap()));
        // Merely opting in without decoded public playback never constructs the IPC worker.
    }

    #[test]
    #[ignore = "run tools/verify-desktop.sh with Vulkan/real fonts"]
    fn real_desktop_stream_appearance_settings() {
        let scratch = PathBuf::from(std::env::var_os("NUVIO_APP_SMOKE_DIR").expect("Use verify-desktop.sh"));
        let root = scratch.join("stream-display-ui");
        let data = rt()
            .block_on(Host::configured(&root, "", "").unwrap().select(1, ""))
            .unwrap();
        let mut app = HeadlessAppContext::with_platform(
            gpui_platform::current_platform(true).text_system(),
            Arc::new(crate::assets::Assets),
            gpui_platform::current_headless_renderer,
        );
        app.update(|cx| crate::assets::load_fonts(cx));
        let win = app
            .open_window(size(px(1100.), px(860.)), |w, cx| {
                cx.new(|cx| {
                    let mut v = Player::new(w, cx);
                    v.start_host(move || Host::configured(&root, "", ""), cx);
                    v
                })
            })
            .unwrap();
        app.simulate_window_scale_factor_change(win.into(), 1.0);
        wait(&mut app, win, |a| !a.loading && a.data.is_some());
        update(&mut app, win, |v, cx| v.section(Section::Settings, cx));
        press(&mut app, win, "Look");
        press(&mut app, win, "Layout");
        press(&mut app, win, "Streams");
        let look = |app: &mut HeadlessAppContext, sizes, placement, logos| {
            press(app, win, "Size badges");
            press(app, win, "Badge position");
            press(
                app,
                win,
                if placement == StreamBadgePlacement::Top {
                    "Top"
                } else {
                    "Bottom"
                },
            );
            press(app, win, "Addon logo");
            wait(app, win, |_| {
                let saved = data.stream_appearance();
                saved.sizes == sizes && saved.placement == placement && saved.logos == logos
            });
        };
        wait(&mut app, win, |a| a.setting_values().is_some());
        look(&mut app, false, StreamBadgePlacement::Top, true);
        draw(&mut app, win);
        app.capture_screenshot(win.into())
            .unwrap()
            .save(scratch.join("stream-appearance.png"))
            .unwrap();
        let meta = Arc::new(MetaDetails {
            kind: "movie".into(),
            id: "fixture:display".into(),
            name: "Stream display fixture".into(),
            ..Default::default()
        });
        let stream = StreamItem {
            name: Some("Synthetic 1080p source".into()),
            addon_name: "Fixture provider".into(),
            behavior_hints: nuvio_core::streams::StreamBehaviorHints {
                video_size: Some(1_610_612_736),
                ..Default::default()
            },
            badges: vec![nuvio_core::badges::StreamBadge {
                name: "1080p".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let open_streams = |v: &mut Player, _: &mut Context<Player>| {
            v.app().native_settings.stream_appearance = Some(data.stream_appearance());
            v.app().navigate(
                Page::Streams {
                    meta: meta.clone(),
                    video: meta.id.clone(),
                    rows: vec![stream.clone().into()],
                },
                true,
            );
        };
        update(&mut app, win, open_streams);
        draw(&mut app, win);
        let customized = app.capture_screenshot(win.into()).unwrap();
        customized
            .save(scratch.join("stream-results-customized.png"))
            .unwrap();
        update(&mut app, win, |v, cx| v.open_setting("Streams", cx));
        wait(&mut app, win, |a| a.setting_values().is_some());
        look(&mut app, true, StreamBadgePlacement::Bottom, false);
        update(&mut app, win, open_streams);
        draw(&mut app, win);
        let reset = app.capture_screenshot(win.into()).unwrap();
        assert!(
            customized.as_raw() != reset.as_raw(),
            "saved settings must change native stream rendering"
        );
        reset.save(scratch.join("stream-results-default.png")).unwrap();
    }

    #[test]
    #[ignore = "run tools/verify-desktop.sh with Vulkan/real fonts"]
    fn real_desktop_tracking_page_offers_the_three_services() {
        let scratch = PathBuf::from(std::env::var_os("NUVIO_APP_SMOKE_DIR").expect("Use verify-desktop.sh"));
        let root = scratch.join("tracking-ui");
        let mut app = HeadlessAppContext::with_platform(
            gpui_platform::current_platform(true).text_system(),
            Arc::new(crate::assets::Assets),
            gpui_platform::current_headless_renderer,
        );
        app.update(|cx| crate::assets::load_fonts(cx));
        let win = app
            .open_window(size(px(1100.), px(900.)), |w, cx| {
                cx.new(|cx| {
                    let mut v = Player::new(w, cx);
                    v.start_host(move || Host::configured(&root, "", ""), cx);
                    v
                })
            })
            .unwrap();
        app.simulate_window_scale_factor_change(win.into(), 1.0);
        wait(&mut app, win, |a| !a.loading && a.data.is_some());
        update(&mut app, win, |v, cx| v.open_setting("Tracking", cx));
        wait(&mut app, win, |a| a.native_settings.trackers.loaded());
        draw(&mut app, win);
        app.capture_screenshot(win.into())
            .unwrap()
            .save(scratch.join("tracking.png"))
            .unwrap();
    }
    #[test]
    #[ignore = "run tools/verify-desktop.sh with native fonts and isolated storage"]
    fn real_desktop_local_profile_edit_restarts_and_does_not_mutate_sibling() {
        let scratch = PathBuf::from(std::env::var_os("NUVIO_APP_SMOKE_DIR").expect("Use verify-desktop.sh"));
        let root = scratch.join("local-profile-edit");
        let mut app = HeadlessAppContext::with_platform(
            gpui_platform::current_platform(true).text_system(),
            Arc::new(crate::assets::Assets),
            gpui_platform::current_headless_renderer,
        );
        app.update(|cx| crate::assets::load_fonts(cx));
        let open = |app: &mut HeadlessAppContext| {
            let root = root.clone();
            let win = app
                .open_window(size(px(1100.), px(860.)), move |w, cx| {
                    cx.new(|cx| {
                        let mut view = Player::new(w, cx);
                        view.start_host(move || Host::configured(&root, "", ""), cx);
                        view
                    })
                })
                .unwrap();
            app.simulate_window_scale_factor_change(win.into(), 1.0);
            wait(app, win, |a| a.data.is_some() && !a.loading);
            win
        };
        let open_edit = |app: &mut HeadlessAppContext, win| {
            press(app, win, "Edit Profile");
            wait(app, win, |a| matches!(a.page, Page::EditProfile(_)) && !a.loading);
        };
        let enter = |app: &mut HeadlessAppContext, win: WindowHandle<Player>, keys: &[&'static str]| {
            app.update_window(win.into(), |_, w, cx| {
                for key in keys {
                    w.dispatch_keystroke(gpui::Keystroke::parse(key).unwrap(), cx);
                }
            })
            .unwrap();
            app.run_until_parked();
        };
        let win = open(&mut app);
        let data = update(&mut app, win, |v, cx| {
            assert_eq!(v.app().profile_name, "Local");
            v.section(Section::Settings, cx);
            v.app().data.clone().unwrap()
        });
        let sibling = crate::services::library::test_profile_data(data.db.clone(), 2).unwrap();
        let scoped_key = nuvio_storage::profile_setting_key("native_standalone_profile_identity", 2);
        sibling.db.set_setting(&scoped_key, "sibling-sentinel").unwrap();
        press(&mut app, win, "You");
        press(&mut app, win, "Account");
        open_edit(&mut app, win);
        press(&mut app, win, "#43A047");
        press(&mut app, win, "Cancel local profile");
        assert_eq!(data.local_profile_identity().unwrap().color_rgb(), None);
        open_edit(&mut app, win);
        press(&mut app, win, "#43A047");
        press(&mut app, win, "Local profile name");
        enter(&mut app, win, &["ctrl-a", "c", "i", "n", "e"]);
        assert_eq!(update(&mut app, win, |v, _| v.app().fields.name.clone()), "cine");
        draw(&mut app, win);
        app.capture_screenshot(win.into())
            .unwrap()
            .save(scratch.join("local-profile-edit-native.png"))
            .unwrap();
        enter(&mut app, win, &["enter"]);
        wait(&mut app, win, |a| {
            !a.loading && a.profile_name == "cine" && matches!(&a.page, Page::Setting(s) if s == "Account")
        });
        assert_eq!(data.local_profile_identity().unwrap().color_rgb(), Some(0x43a047));
        assert_eq!(
            sibling.db.get_setting(&scoped_key).unwrap().as_deref(),
            Some("sibling-sentinel")
        );
        assert!(
            sibling
                .save_local_profile_identity("cannot-write", "#43A047")
                .is_err()
        );
        let restarted = open(&mut app);
        assert!(update(&mut app, restarted, |v, _| {
            let a = v.app();
            a.profile_name == "cine" && a.local_profile_color == Some(0x43a047)
        }));
    }

    #[test]
    #[ignore = "run tools/verify-desktop.sh with native fonts and isolated storage"]
    fn real_desktop_arabic_settings_switches_split_geometry_and_focus_direction() {
        let scratch = PathBuf::from(std::env::var_os("NUVIO_APP_SMOKE_DIR").expect("Use verify-desktop.sh"));
        let root = scratch.join("arabic-settings-native");
        std::fs::create_dir_all(&root).unwrap();
        let preferences = root.join("language-fixture");
        let locale = crate::locale::Locale::load(preferences.clone(), "en-US".into());
        let mut app = HeadlessAppContext::with_platform(
            gpui_platform::current_platform(true).text_system(),
            Arc::new(crate::assets::Assets),
            gpui_platform::current_headless_renderer,
        );
        app.update(|cx| {
            crate::assets::load_fonts(cx);
            cx.set_global(locale);
        });
        let win = app
            .open_window(size(px(1100.), px(860.)), move |w, cx| {
                cx.new(|cx| {
                    let mut v = Player::new(w, cx);
                    v.start_host(move || Host::configured(&root, "", ""), cx);
                    v
                })
            })
            .unwrap();
        app.simulate_window_scale_factor_change(win.into(), 1.);
        wait(&mut app, win, |a| !a.loading && a.data.is_some());
        // Only the active window tells its fields about the focus.
        app.update_window(win.into(), |_, w, _| w.activate_window())
            .unwrap();
        update(&mut app, win, |v, cx| v.section(Section::Settings, cx));
        draw(&mut app, win);
        POSITIONS.with_borrow(|seen| {
            assert!(seen["category:Look"].right() < seen["Search settings"].left());
        });

        update(&mut app, win, |v, cx| v.open_setting("Appearance", cx));
        press(&mut app, win, "App Language");
        let arabic = update(&mut app, win, |_, cx| {
            crate::locale::resource(cx, "lang_arabic", "").to_owned()
        });
        press(&mut app, win, &arabic);
        wait(&mut app, win, |a| {
            !a.loading && nuvio_storage::app_language::load(&preferences).as_deref() == Some("ar")
        });
        let look = update(&mut app, win, |v, cx| {
            assert!(crate::locale::is_rtl(cx));
            v.section(Section::Settings, cx);
            Category::Look.caption(cx)
        });
        assert_ne!(look, "Look");
        draw(&mut app, win);
        POSITIONS.with_borrow(|seen| {
            let category = seen["category:Look"];
            let search = seen["Search settings"];
            assert!(
                search.right() < category.left(),
                "Arabic Search field {search:?} should be left of the visible Look category {category:?}"
            );
            assert_ne!(
                seen[look], category,
                "the Arabic Appearance row and Look category share a caption but are distinct controls"
            );
        });
        press(&mut app, win, "category:Look");
        app.update_window(win.into(), |entity, w, cx| {
            entity.downcast::<Player>().ok().unwrap().update(cx, |v, cx| {
                v.app().native_settings.category_focus(cx)[1].focus(w, cx);
            });
            w.draw(cx).clear(cx);
            w.dispatch_keystroke(gpui::Keystroke::parse("left").unwrap(), cx);
        })
        .unwrap();
        // The field hears that it has the focus with the next frame.
        draw(&mut app, win);
        assert!(
            app.update_window(win.into(), |entity, w, cx| {
                entity.downcast::<Player>().ok().unwrap().update(cx, |v, _| {
                    let a = v.app();
                    a.fields.focus == Some(Field::SettingsSearch)
                        && a.input_handles
                            .as_ref()
                            .and_then(|handles| handles.handle(Field::SettingsSearch))
                            .is_some_and(|handle| handle.is_focused(w))
                })
            })
            .unwrap()
        );

        draw(&mut app, win);
        app.capture_screenshot(win.into())
            .unwrap()
            .save(scratch.join("arabic-settings-native.png"))
            .unwrap();
    }

    #[test]
    #[ignore = "real native Settings, guarded loopback artwork and Home; use verify-desktop.sh"]
    fn real_desktop_home_background_modes_change_visible_home_and_reopen_scoped() {
        use std::{
            io::{BufRead, BufReader, Write},
            net::TcpListener,
            sync::atomic::{AtomicBool, Ordering},
        };
        let base = PathBuf::from(std::env::var_os("NUVIO_APP_SMOKE_DIR").expect("Use verify-desktop.sh"));
        let root = base.join("home-backdrop-modes");
        std::fs::create_dir_all(&root).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let background = format!("{origin}/backdrop.png");
        let body = format!(
            r#"{{"metas":[{{"id":"tt0000011","type":"movie","name":"Backdrop movie","background":"{background}","poster":"{background}"}}]}}"#
        );
        let mut png = Vec::new();
        let mut art = image::RgbaImage::from_pixel(320, 180, image::Rgba([90, 140, 214, 255]));
        for y in 0..180 {
            for x in 0..80 {
                art.put_pixel(x, y, image::Rgba([203, 125, 75, 255]));
            }
        }
        art.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let finished = Arc::new(AtomicBool::new(false));
        let stop = finished.clone();
        let worker = std::thread::spawn(move || {
            let since = Instant::now();
            while !stop.load(Ordering::Acquire) && since.elapsed() < Duration::from_secs(30) {
                let Ok((mut stream, _)) = listener.accept() else {
                    std::thread::sleep(Duration::from_millis(5));
                    continue;
                };
                stream.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
                let mut reader = BufReader::new(&stream);
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or_default() == 0 {
                    continue;
                }
                let route = line.split_whitespace().nth(1).unwrap_or_default().to_owned();
                while {
                    line.clear();
                    reader.read_line(&mut line).unwrap_or_default() != 0 && !line.trim().is_empty()
                } {}
                let (status, kind, data): (&str, &str, &[u8]) = match route.as_str() {
                    "/backdrop.png" => ("200 OK", "image/png", &png),
                    "/catalog/movie/fixture.json" => ("200 OK", "application/json", body.as_bytes()),
                    _ => ("404 Not Found", "application/json", b"{}"),
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    data.len()
                );
                let _ = stream.write_all(data);
            }
        });
        let store = || Host::configured(&root, "", "").unwrap();
        let host = store();
        let Host::Local(db) = &host else {
            panic!("Expected an isolated local storage fixture")
        };
        let owning = rt().block_on(host.select(1, "")).unwrap();
        let sibling = crate::services::library::test_profile_data(db.clone(), 2).unwrap();
        let key = nuvio_storage::profile_setting_key("poster_card_style", 1);
        owning
            .db
            .set_setting(&key, r#"{"unknownFutureFlag":42}"#)
            .unwrap();
        let addon = nuvio_addons::parse_manifest(&format!("{origin}/manifest.json"),
            r#"{"id":"fixture.backdrop","name":"Backdrop fixture","version":"1.0.0","types":["movie"],"resources":["catalog"],"catalogs":[{"type":"movie","id":"fixture","name":"Backdrop"}]}"#).unwrap();
        owning.addons().install_inspected(addon, true).unwrap();

        let mut app = HeadlessAppContext::with_platform(
            gpui_platform::current_platform(true).text_system(),
            Arc::new(crate::assets::Assets),
            gpui_platform::current_headless_renderer,
        );
        app.update(|cx| crate::assets::load_fonts(cx));
        let open = |app: &mut HeadlessAppContext| {
            let root = root.clone();
            let win = app
                .open_window(size(px(1100.), px(860.)), move |w, cx| {
                    cx.new(|cx| {
                        let mut view = Player::new(w, cx);
                        view.start_host(move || Host::configured(&root, "", ""), cx);
                        view
                    })
                })
                .unwrap();
            app.simulate_window_scale_factor_change(win.into(), 1.);
            wait(app, win, |a| {
                !a.loading && a.home.complete && !a.home.slides.is_empty()
            });
            win
        };
        let win = open(&mut app);
        let shot = |app: &mut HeadlessAppContext, win: WindowHandle<Player>, file: &str| {
            draw(app, win);
            let path = root.join(file);
            app.capture_screenshot(win.into()).unwrap().save(&path).unwrap();
            image::open(path).unwrap().to_rgb8()
        };
        let wait_on_art = |app: &mut HeadlessAppContext, win, variant| {
            let started = Instant::now();
            loop {
                draw(app, win);
                if update(app, win, |v, _| v.app().artwork.has_variant(&background, variant)) {
                    break;
                }
                app.run_until_parked();
                assert!(
                    started.elapsed() < Duration::from_secs(8),
                    "No guarded native artwork at edge {variant}"
                );
                std::thread::sleep(Duration::from_millis(8));
            }
        };
        let choose = |app: &mut HeadlessAppContext, id, mode| {
            update(app, win, |v, cx| v.open_setting("Home Layout", cx));
            wait(app, win, |a| !a.loading && a.native_settings.home.is_some());
            press(app, win, id);
            wait(app, win, |a| {
                !a.loading
                    && a.data
                        .as_ref()
                        .is_some_and(|d| d.poster.home_background_mode == mode)
            });
            update(app, win, |v, cx| v.back_screen(cx));
            wait(app, win, |a| {
                !a.loading && matches!(a.page, Page::Section(Section::Home))
            });
        };
        wait_on_art(&mut app, win, 1920);
        let normal = shot(&mut app, win, "home-backdrop-normal-native.png");

        // A scrolled banner extends past its clip. At fractional scale its last
        // visible row can land a pixel below the gradient. Sample across the
        // boundary, clear of the fixture's single poster and the scrollbar.
        let scroll = update(&mut app, win, |v, _| v.app().home.scroll.clone());
        let scale = 1.18;
        app.simulate_window_scale_factor_change(win.into(), scale);
        for offset in [12., 32.] {
            scroll.set_offset(point(px(0.), px(-offset)));
            let frame = shot(&mut app, win, &format!("home-hero-scroll-{offset}.png"));
            assert_eq!(scroll.offset().y, px(-offset));
            let edge = frame.height() - (offset * scale).round() as u32;
            for y in edge - 2..=edge + 2 {
                let pixel = frame.get_pixel(frame.width() * 9 / 10, y);
                assert!(
                    pixel.0.iter().all(|c| c.abs_diff(13) <= 3),
                    "Home hero stripe at scroll {offset}, row {y}: {pixel:?}"
                );
            }
        }
        scroll.set_offset(point(px(0.), px(0.)));
        app.simulate_window_scale_factor_change(win.into(), 1.);

        choose(&mut app, "Dominant Color", "DominantColor");
        let dominant = shot(&mut app, win, "home-backdrop-dominant-native.png");
        let rgb = update(&mut app, win, |v, _| {
            super::super::home::hero_background_color(v.app())
        });
        assert_ne!(rgb, 0x0d0d0d);
        assert_ne!(normal.get_pixel(1080, 845), dominant.get_pixel(1080, 845));
        choose(&mut app, "Cinematic", "Cinematic");
        // Paint both native layers; the blur has its own existing guarded cache variant.
        let started = Instant::now();
        loop {
            draw(&mut app, win);
            let cinematic = shot(&mut app, win, "home-backdrop-cinematic-native.png");
            let blurred = update(&mut app, win, |v, _| {
                v.app().artwork.has_cinematic_backdrop(&background)
            });
            let changed = (800..850).step_by(4).any(|y| {
                (950..1090)
                    .step_by(4)
                    .any(|x| dominant.get_pixel(x, y) != cinematic.get_pixel(x, y))
            });
            if blurred && changed {
                break;
            }
            app.run_until_parked();
            assert!(
                started.elapsed() < Duration::from_secs(8),
                "Cinematic did not change the actual frame"
            );
            std::thread::sleep(Duration::from_millis(8));
        }
        let reloaded = open(&mut app);
        assert_eq!(
            update(&mut app, reloaded, |v, _| v
                .app()
                .data
                .as_ref()
                .unwrap()
                .poster
                .home_background_mode
                .clone()),
            "Cinematic"
        );
        assert_eq!(sibling.poster.home_background_mode, "Normal");
        let doc: serde_json::Value =
            serde_json::from_str(&owning.db.get_setting(&key).unwrap().unwrap()).unwrap();
        assert_eq!(doc["unknownFutureFlag"], 42);
        assert_eq!(doc["homeBackgroundMode"], "Cinematic");
        finished.store(true, Ordering::Release);
        worker.join().unwrap();
    }

    #[test]
    #[ignore = "real native Settings/picker, FFmpeg and libmpv; use tools/verify-desktop.sh"]
    fn real_desktop_preferred_captions_filter_embedded_picker_after_reopen() {
        nuvio_player::mpv_ffi::init_linux_locale();
        let root = PathBuf::from(std::env::var_os("NUVIO_APP_SMOKE_DIR").expect("Use verify-desktop.sh"))
            .join("preferred-captions-picker");
        std::fs::create_dir_all(&root).unwrap();
        let clip = root.join("three-captions.mkv");
        let srt = root.join("caption.srt");
        std::fs::write(&srt, "1\n00:00:00,000 --> 00:00:10,000\nFixture dialogue\n").unwrap();
        assert!(
            std::process::Command::new("ffmpeg")
                .args([
                    "-y",
                    "-loglevel",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    "color=black:s=128x72:r=5:d=12"
                ])
                .arg("-i")
                .arg(&srt)
                .args([
                    "-map",
                    "0:v",
                    "-map",
                    "1:s",
                    "-map",
                    "1:s",
                    "-map",
                    "1:s",
                    "-c:v",
                    "mpeg4",
                    "-c:s",
                    "srt",
                    "-metadata:s:s:0",
                    "language=eng",
                    "-metadata:s:s:0",
                    "title=English fixture",
                    "-metadata:s:s:1",
                    "language=fra",
                    "-metadata:s:s:1",
                    "title=French fixture",
                    "-metadata:s:s:2",
                    "language=und",
                    "-metadata:s:s:2",
                    "title=Unknown fixture"
                ])
                .arg(&clip)
                .status()
                .unwrap()
                .success()
        );
        let load = || Host::configured(&root, "", "").unwrap();
        let host = load();
        let Host::Local(db) = &host else {
            panic!("Expected an isolated local storage fixture")
        };
        let data = rt().block_on(host.select(1, "")).unwrap();
        let sibling = crate::services::library::test_profile_data(db.clone(), 2).unwrap();
        data.set(crate::services::settings::SUBTITLE, "en");
        let mut app = HeadlessAppContext::with_platform(
            gpui_platform::current_platform(true).text_system(),
            Arc::new(crate::assets::Assets),
            gpui_platform::current_headless_renderer,
        );
        app.update(|cx| crate::assets::load_fonts(cx));
        let open = |app: &mut HeadlessAppContext| {
            let root = root.clone();
            let win = app
                .open_window(size(px(1024.), px(576.)), move |w, cx| {
                    cx.new(|cx| {
                        let mut view = Player::new(w, cx);
                        view.start_host(move || Host::configured(&root, "", ""), cx);
                        view
                    })
                })
                .unwrap();
            app.simulate_window_scale_factor_change(win.into(), 1.);
            app.update_window(win.into(), |_, w, _| w.activate_window())
                .unwrap();
            wait(app, win, |a| a.data.is_some() && !a.loading);
            win
        };
        let settings = open(&mut app);
        update(&mut app, settings, |v, cx| v.open_setting("Subtitles", cx));
        wait(&mut app, settings, |a| a.setting_values().is_some());
        let caption = update(&mut app, settings, |_, cx| {
            crate::locale::tr(
                cx,
                "settings_playback_subtitle_show_preferred_only",
                "Show Only Preferred Languages",
            )
            .to_owned()
        });
        press(&mut app, settings, &caption);
        let saved = rt().block_on(load().select(1, "")).unwrap();
        let shows = |data: &Data| {
            let saved = data.preference(crate::services::settings::SUBTITLE_SHOW_PREFERRED);
            saved.unwrap().as_deref() == Some("true")
        };
        wait(&mut app, settings, |_| shows(&saved));
        assert!(!shows(&sibling));

        let player = open(&mut app);
        update(&mut app, player, |v, cx| v.open(clip.to_str().unwrap(), cx));
        let until = |app: &mut HeadlessAppContext, wanted: fn(&Player) -> bool| {
            let start = Instant::now();
            while !update(app, player, |v, _| wanted(v)) {
                app.run_until_parked();
                assert!(
                    start.elapsed() < Duration::from_secs(8),
                    "Timed out waiting for real libmpv subtitle state"
                );
                std::thread::sleep(Duration::from_millis(8));
            }
        };
        until(&mut app, |v| {
            v.output.frame.is_some() && v.output.playback.subtitle_tracks.len() == 3
        });
        let show = |app: &mut HeadlessAppContext| {
            draw(app, player);
            app.update_window(player.into(), |_, w, cx| {
                w.dispatch_keystroke(gpui::Keystroke::parse("s").unwrap(), cx);
            })
            .unwrap();
        };
        let labels = |app: &mut HeadlessAppContext| {
            Player::subtitle_picker_bounds(true);
            draw(app, player);
            Player::subtitle_picker_bounds(false)
        };
        let tap = |app: &mut HeadlessAppContext, section: &str, label: &str| {
            let choices = labels(app);
            let mut matching = choices
                .iter()
                .filter(|((group, name), _)| group == section && name.contains(label));
            let (key, bounds) = matching
                .next()
                .unwrap_or_else(|| panic!("Missing {section}/{label}: {choices:?}"));
            assert!(matching.next().is_none(), "Ambiguous native control {key:?}");
            let p = bounds.center();
            app.update_window(player.into(), |_, w, cx| {
                w.simulate_mouse_move(p, cx);
                w.draw(cx).clear(cx);
                w.dispatch_event(
                    gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                        button: gpui::MouseButton::Left,
                        position: p,
                        modifiers: Default::default(),
                        click_count: 1,
                        first_mouse: false,
                    }),
                    cx,
                );
                w.dispatch_event(
                    gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                        button: gpui::MouseButton::Left,
                        position: p,
                        modifiers: Default::default(),
                        click_count: 1,
                    }),
                    cx,
                );
            })
            .unwrap();
        };
        show(&mut app);
        let keys = labels(&mut app);
        let language = |name| ("Languages".to_owned(), name);
        assert!(keys.contains_key(&language("None".to_owned())));
        assert!(keys.contains_key(&language("English".to_owned())));
        assert!(keys.contains_key(&language("Unknown".to_owned())));
        assert!(
            !keys
                .keys()
                .any(|(section, name)| section == "Languages" && (name == "French" || name == "fr"))
        );
        app.capture_screenshot(player.into())
            .unwrap()
            .save(root.join("preferred-captions-picker-native.png"))
            .unwrap();
        tap(&mut app, "Languages", "Unknown");
        tap(&mut app, "Subtitles", "Unknown fixture");
        until(&mut app, |v| {
            v.output
                .playback
                .subtitle_tracks
                .iter()
                .any(|r| r.selected && r.label.contains("Unknown fixture"))
        });
        // The panel stays open after a choice.
        tap(&mut app, "Languages", "None");
        until(&mut app, |v| {
            v.output.playback.subtitle_tracks.iter().all(|r| !r.selected)
        });
    }

    #[test]
    #[ignore = "run tools/verify-desktop.sh with native fonts and isolated storage"]
    fn real_desktop_home_hero_picker_changes_and_clears_actual_home_sources() {
        use std::{
            io::{BufRead, BufReader, Write},
            net::TcpListener,
            sync::atomic::{AtomicBool, Ordering},
        };
        let base = PathBuf::from(std::env::var_os("NUVIO_APP_SMOKE_DIR").expect("Use verify-desktop.sh"));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let finished = Arc::new(AtomicBool::new(false));
        let stopped = finished.clone();
        let server = std::thread::spawn(move || {
            let at = Instant::now();
            while !stopped.load(Ordering::Acquire) && at.elapsed() < Duration::from_secs(30) {
                let Ok((mut stream, _)) = listener.accept() else {
                    std::thread::sleep(Duration::from_millis(5));
                    continue;
                };
                stream.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
                let mut reader = BufReader::new(&stream);
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or_default() == 0 {
                    continue;
                }
                let route = line.split_whitespace().nth(1).unwrap_or_default().to_owned();
                while {
                    line.clear();
                    reader.read_line(&mut line).unwrap_or_default() != 0 && !line.trim().is_empty()
                } {}
                let (status, body) = match route.as_str() {
                    "/catalog/movie/first.json" => (
                        "200 OK",
                        r#"{"metas":[{"id":"tt0000011","type":"movie","name":"First fixture movie"}]}"#,
                    ),
                    "/catalog/movie/second.json" => (
                        "200 OK",
                        r#"{"metas":[{"id":"tt0000022","type":"movie","name":"Second fixture movie"}]}"#,
                    ),
                    "/catalog/movie/third.json" => (
                        "200 OK",
                        r#"{"metas":[{"id":"tt0000033","type":"movie","name":"Third fixture movie"}]}"#,
                    ),
                    _ => ("404 Not Found", "{}"),
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        let mut app = HeadlessAppContext::with_platform(
            gpui_platform::current_platform(true).text_system(),
            Arc::new(crate::assets::Assets),
            gpui_platform::current_headless_renderer,
        );
        app.update(|cx| crate::assets::load_fonts(cx));
        let open = |app: &mut HeadlessAppContext, host: &Host, width, height| {
            let host = host.clone();
            let win = app
                .open_window(size(px(width), px(height)), move |w, cx| {
                    cx.new(|cx| {
                        let mut v = Player::new(w, cx);
                        v.start_host(move || Ok(host), cx);
                        v
                    })
                })
                .unwrap();
            app.simulate_window_scale_factor_change(win.into(), 1.);
            wait(app, win, |a| !a.loading && a.home.complete);
            win
        };
        let current = |app: &mut HeadlessAppContext, win: WindowHandle<Player>| {
            update(app, win, |v, _| {
                v.app()
                    .home
                    .slides
                    .iter()
                    .map(|m| m.id.clone())
                    .collect::<std::collections::BTreeSet<_>>()
            })
        };
        let expected = |ids: &[&str]| {
            ids.iter()
                .map(|id| (*id).into())
                .collect::<std::collections::BTreeSet<String>>()
        };
        let current_shelves = |app: &mut HeadlessAppContext, win: WindowHandle<Player>| {
            update(app, win, |v, _| {
                v.app()
                    .rails
                    .iter()
                    .map(|r| r.catalog.entry.id.clone())
                    .collect::<Vec<_>>()
            })
        };
        let picker = |app: &mut HeadlessAppContext, win: WindowHandle<Player>| {
            update(app, win, |v, cx| v.open_setting("Home Layout", cx));
            wait(app, win, |a| !a.loading && a.native_settings.home.is_some());
        };
        // Match the reference gesture: scroll down in the Settings content pane
        // before capturing the collapsed/expanded states. Never assign scroll
        // offsets, transfer pixels, or change live layout for the fixture.
        let wheel = |app: &mut HeadlessAppContext, win: WindowHandle<Player>, delta: Pixels| {
            draw(app, win);
            app.update_window(win.into(), |_, w, cx| {
                let viewport = w.viewport_size();
                let pointer = point(viewport.width - px(120.), viewport.height - px(60.));
                w.simulate_mouse_move(pointer, cx);
                w.draw(cx).clear(cx);
                w.dispatch_event(
                    gpui::PlatformInput::Scroll(gpui::ScrollEvent {
                        position: pointer,
                        delta: gpui::ScrollDelta::Pixels(point(px(0.), delta)),
                        modifiers: Default::default(),
                        source: gpui::ScrollSource::Pointer,
                        touch_phase: gpui::TouchPhase::Moved,
                    }),
                    cx,
                );
                w.simulate_mouse_move(point(viewport.width - px(8.), px(30.)), cx);
            })
            .unwrap();
            app.run_until_parked();
            draw(app, win);
        };
        let reveal = |app: &mut HeadlessAppContext, win, viewport, expanded| {
            wheel(app, win, px(-850.));
            // GPUI and Compose have a different count/height of neighboring
            // sections. Use ordinary wheel input to inspect the same content
            // at the same useful viewport band instead of assuming their
            // absolute scroll positions are comparable.
            let expected = match (viewport, expanded) {
                ("wide", false) => 640.,
                ("wide", true) => 512.,
                ("narrow", false) => 491.,
                ("narrow", true) => 262.,
                _ => unreachable!(),
            };
            for _ in 0..3 {
                let row_top = POSITIONS.with_borrow(|seen| seen["hero-source-expander"].top());
                let delta = px(expected) - row_top;
                if delta >= px(-1.) && delta <= px(1.) {
                    break;
                }
                wheel(app, win, delta);
            }
            let actual_top = POSITIONS.with_borrow(|seen| seen["hero-source-expander"].top());
            eprintln!("{viewport} expanded={expanded}: actual expander top {actual_top:?}");
        };
        let save = |app: &mut HeadlessAppContext, win: WindowHandle<Player>, file: &str| {
            app.update_window(win.into(), |_, w, cx| {
                let viewport = w.viewport_size();
                w.simulate_mouse_move(point(viewport.width - px(8.), px(30.)), cx);
            })
            .unwrap();
            draw(app, win);
            app.capture_screenshot(win.into())
                .unwrap()
                .save(base.join(file))
                .unwrap();
        };

        for (viewport, width, height) in [("wide", 1100., 860.), ("narrow", 1024., 576.)] {
            let db = Arc::new(nuvio_storage::Database::open_in_memory().unwrap());
            let host = Host::Local(db.clone());
            let data = rt().block_on(host.select(1, "")).unwrap();
            let sibling = crate::services::library::test_profile_data(db, 2).unwrap();
            let manifest = nuvio_addons::parse_manifest(&format!("{origin}/manifest.json"),
                r#"{"id":"fixture.hero","name":"Hero fixture","version":"1.0.0","types":["movie"],"resources":["catalog"],"catalogs":[{"type":"movie","id":"first","name":"First catalog"},{"type":"movie","id":"second","name":"Second catalog"},{"type":"movie","id":"third","name":"Third catalog"}]}"#).unwrap();
            data.addons().install_inspected(manifest, true).unwrap();
            data.db.set_setting("home_catalog_settings",
                r#"{"items":[{"key":"fixture.hero:movie:first","enabled":false,"heroSourceEnabled":true,"order":0}]}"#).unwrap();
            let win = open(&mut app, &host, width, height);
            assert_eq!(current(&mut app, win), expected(&["tt0000011", "tt0000022"]));
            assert_eq!(current_shelves(&mut app, win), ["second", "third"]);
            let selected = |expected: &[&str]| {
                assert_eq!(
                    data.native_home_hero_sources(&data.catalogs().unwrap()).unwrap(),
                    expected
                        .iter()
                        .map(|id| format!("fixture.hero:movie:{id}"))
                        .collect::<Vec<_>>(),
                );
            };
            let capture = |app: &mut HeadlessAppContext, phase| {
                save(app, win, &format!("hero-sources-{viewport}-{phase}-native.png"));
            };
            let set = |app: &mut HeadlessAppContext, id, count| {
                press(app, win, id);
                wait(app, win, |a| {
                    !a.loading
                        && a.native_settings
                            .home
                            .as_ref()
                            .is_some_and(|p| p.2.len() == count)
                });
            };
            picker(&mut app, win);
            reveal(&mut app, win, viewport, false);
            selected(&["first", "second"]);
            capture(&mut app, "collapsed");

            press(&mut app, win, "hero-source-expander");
            reveal(&mut app, win, viewport, true);
            press(&mut app, win, "hero-source:fixture.hero:movie:third");
            selected(&["first", "second"]);
            capture(&mut app, "capped");

            set(&mut app, "hero-source:fixture.hero:movie:first", 1);
            set(&mut app, "hero-source:fixture.hero:movie:third", 2);
            selected(&["second", "third"]);
            capture(&mut app, "replaced");

            set(&mut app, "hero-source:fixture.hero:movie:second", 1);
            set(&mut app, "hero-source:fixture.hero:movie:third", 0);
            selected(&[]);
            capture(&mut app, "cleared");

            // Check the perturbed native content and reload separately from
            // Settings photography, then restore the replacement for Home.
            update(&mut app, win, |v, cx| v.back_screen(cx));
            wait(&mut app, win, |a| {
                !a.loading && a.home.complete && matches!(a.page, Page::Section(Section::Home))
            });
            assert!(current(&mut app, win).is_empty());
            assert_eq!(current_shelves(&mut app, win), ["second", "third"]);
            assert!(sibling.native_home_settings().unwrap().items.is_empty());
            let reopened = open(&mut app, &host, width, height);
            assert!(current(&mut app, reopened).is_empty());
            picker(&mut app, reopened);
            reveal(&mut app, reopened, viewport, false);
            press(&mut app, reopened, "hero-source-expander");
            reveal(&mut app, reopened, viewport, true);
            for (id, count) in [
                ("hero-source:fixture.hero:movie:second", 1),
                ("hero-source:fixture.hero:movie:third", 2),
            ] {
                press(&mut app, reopened, id);
                wait(&mut app, reopened, |a| {
                    !a.loading
                        && a.native_settings
                            .home
                            .as_ref()
                            .is_some_and(|p| p.2.len() == count)
                });
            }
            selected(&["second", "third"]);
            update(&mut app, reopened, |v, cx| v.back_screen(cx));
            wait(&mut app, reopened, |a| {
                !a.loading && a.home.complete && matches!(a.page, Page::Section(Section::Home))
            });
            assert_eq!(current(&mut app, reopened), expected(&["tt0000022", "tt0000033"]));
            assert_eq!(current_shelves(&mut app, reopened), ["second", "third"]);
            save(
                &mut app,
                reopened,
                &format!("hero-sources-{viewport}-selected-home-native.png"),
            );
        }
        finished.store(true, Ordering::Release);
        server.join().unwrap();
    }

    #[test]
    #[ignore = "run tools/verify-desktop.sh with Vulkan/real fonts"]
    fn real_desktop_settings_category_navigation() {
        let scratch = PathBuf::from(std::env::var_os("NUVIO_APP_SMOKE_DIR").expect("Use verify-desktop.sh"));
        let root = scratch.join("settings-navigation-local");
        std::fs::create_dir_all(&root).unwrap();
        let mut app = HeadlessAppContext::with_platform(
            gpui_platform::current_platform(true).text_system(),
            Arc::new(crate::assets::Assets),
            gpui_platform::current_headless_renderer,
        );
        app.update(|cx| crate::assets::load_fonts(cx));
        let open = |app: &mut HeadlessAppContext, width, height| {
            let root = root.clone();
            let win = app
                .open_window(size(px(width), px(height)), move |w, cx| {
                    cx.new(|cx| {
                        let mut view = Player::new(w, cx);
                        view.start_host(move || Host::configured(&root, "", ""), cx);
                        view
                    })
                })
                .unwrap();
            app.simulate_window_scale_factor_change(win.into(), 1.0);
            wait(app, win, |a| a.data.is_some() && !a.loading);
            update(app, win, |v, cx| v.section(Section::Settings, cx));
            win
        };
        let wide = open(&mut app, 1100., 860.);
        // Only the active window tells its fields about the focus.
        app.update_window(wide.into(), |_, w, _| w.activate_window())
            .unwrap();
        let key = |app: &mut HeadlessAppContext, win: WindowHandle<Player>, key: &'static str| {
            draw(app, win);
            app.update_window(win.into(), |_, w, cx| {
                w.dispatch_keystroke(gpui::Keystroke::parse(key).unwrap(), cx);
            })
            .unwrap();
            app.run_until_parked();
        };
        press(&mut app, wide, "Look");
        key(&mut app, wide, "up");
        key(&mut app, wide, "up");
        draw(&mut app, wide);
        assert!(
            app.update_window(wide.into(), |entity, w, cx| {
                entity.downcast::<Player>().ok().unwrap().update(cx, |v, cx| {
                    v.app().native_settings.category_focus(cx)[0].is_focused(w)
                        && v.app().native_settings.category == Category::Look
                })
            })
            .unwrap(),
            "category arrows should move focus, stop at the edge, and not apply selection"
        );
        key(&mut app, wide, "down");
        key(&mut app, wide, "down");
        key(&mut app, wide, "enter");
        assert!(update(&mut app, wide, |v, _| v.app().native_settings.category
            == Category::Watch));
        key(&mut app, wide, "right");
        // The field hears that it has the focus with the next frame.
        draw(&mut app, wide);
        assert!(update(&mut app, wide, |v, _| v.app().fields.focus
            == Some(Field::SettingsSearch)));
        press(&mut app, wide, "Watch");
        app.update_window(wide.into(), |entity, w, cx| {
            entity.downcast::<Player>().ok().unwrap().update(cx, |v, cx| {
                v.focus.clone().focus(w, cx);
                w.simulate_mouse_move(point(px(1060.), px(840.)), cx);
            });
        })
        .unwrap();
        draw(&mut app, wide);
        app.capture_screenshot(wide.into())
            .unwrap()
            .save(scratch.join("settings-watch-native.png"))
            .unwrap();
        press(&mut app, wide, "Playback");
        wait(&mut app, wide, |a| {
            matches!(&a.page,Page::Setting(s) if s=="Playback") && !a.loading
        });
        key(&mut app, wide, "escape");
        assert!(update(&mut app, wide, |v, _| matches!(
            v.app().page,
            Page::Section(Section::Settings)
        ) && v
            .app()
            .native_settings
            .category
            == Category::Watch));
        press(&mut app, wide, "System");
        assert!(update(&mut app, wide, |v, _| v.app().native_settings.category
            == Category::System));

        let narrow = open(&mut app, 1024., 576.);
        draw(&mut app, narrow);
        assert!(POSITIONS.with_borrow(|seen| !seen.contains_key("Look")
            && !seen.contains_key("Watch")
            && seen["Account"].top() < seen["Appearance"].top()
            && seen["Appearance"].top() < seen["Layout"].top()));
        app.capture_screenshot(narrow.into())
            .unwrap()
            .save(scratch.join("settings-root-narrow-native.png"))
            .unwrap();
        press(&mut app, narrow, "Appearance");
        wait(
            &mut app,
            narrow,
            |a| matches!(&a.page,Page::Setting(s) if s=="Appearance"),
        );
        key(&mut app, narrow, "escape");
        assert!(update(&mut app, narrow, |v, _| matches!(
            v.app().page,
            Page::Section(Section::Settings)
        )));
    }

    #[test]
    #[ignore = "run tools/verify-desktop.sh with Vulkan/real fonts"]
    fn real_desktop_settings_persist_native_actions() {
        let scratch = PathBuf::from(std::env::var_os("NUVIO_APP_SMOKE_DIR").expect("Use verify-desktop.sh"));
        let root = scratch.join("settings-fixture");
        std::fs::create_dir_all(&root).unwrap();
        let data = rt()
            .block_on(Host::configured(&root, "", "").unwrap().select(1, ""))
            .unwrap();
        let mut app = HeadlessAppContext::with_platform(
            gpui_platform::current_platform(true).text_system(),
            Arc::new(crate::assets::Assets),
            gpui_platform::current_headless_renderer,
        );
        app.update(|cx| crate::assets::load_fonts(cx));
        let wide_root = root.clone();
        let win = app
            .open_window(size(px(1100.), px(860.)), |w, cx| {
                cx.new(|cx| {
                    let mut v = Player::new(w, cx);
                    v.start_host(move || Host::configured(&wide_root, "", ""), cx);
                    v
                })
            })
            .unwrap();
        app.simulate_window_scale_factor_change(win.into(), 1.0);
        wait(&mut app, win, |a| !a.loading && a.data.is_some());
        app.update_window(win.into(), |_, w, cx| {
            w.simulate_mouse_move(point(px(1060.), px(840.)), cx)
        })
        .unwrap();
        // Installing locally through the actual repository does not contact the synthetic URL.
        let manifest=nuvio_addons::parse_manifest("https://fixture.invalid/manifest.json",
              r#"{"id":"test.setting","name":"Settings fixture","version":"1.0.0","resources":["catalog"],"types":["movie"],"catalogs":[{"type":"movie","id":"one","name":"Fixture catalog"}]}"#)
            .unwrap();
        data.addons().install_inspected(manifest, true).unwrap();
        update(&mut app, win, |v, cx| v.section(Section::Settings, cx));
        draw(&mut app, win);
        let first = POSITIONS.with_borrow(|seen| seen["You"]);
        // Source-derived viewport anchors, not a screenshot comparison: 68 px app rail,
        // Release divider y=180, then 1 px divider + 10 px gap + 2 px row inset.
        assert!((f32::from(first.left()) - 80.).abs() <= 2.);
        assert!((f32::from(first.top()) - 193.).abs() <= 2.);
        assert!((f32::from(first.size.height) - 56.).abs() <= 2.);
        let img = app.capture_screenshot(win.into()).unwrap();
        assert_eq!(img.dimensions(), (1100, 860));
        img.save(scratch.join("settings-root-full.png")).unwrap();
        press(&mut app, win, "Watch");
        press(&mut app, win, "Playback");
        draw(&mut app, win);
        let titles = update(&mut app, win, |_, cx| {
            [
                "Player",
                "Stream selection",
                "Up Next",
                "Skip segments",
                "Player interface",
                "Audio",
                "Subtitles",
                "Video",
                "P2P streaming",
            ]
            .map(|route| labels::page(cx, route))
        });
        POSITIONS.with_borrow(|seen| {
            assert!(
                titles
                    .windows(2)
                    .all(|pair| seen[pair[0]].top() < seen[pair[1]].top())
            );
        });
        app.capture_screenshot(win.into())
            .unwrap()
            .save(scratch.join("settings-playback-root-native.png"))
            .unwrap();
        press(&mut app, win, "Video");
        wait(&mut app, win, |a| a.setting_values().is_some());
        press(&mut app, win, "Decoder Priority");
        press(&mut app, win, "Prefer app decoders (FFmpeg)");
        wait(&mut app, win, |a| {
            assert!(!a.native_settings.controls.modal(), "a choice closes its dialog");
            data.native_playback_settings().unwrap().decoder_priority == DecoderPriority::Software
        });
        draw(&mut app, win);
        app.capture_screenshot(win.into())
            .unwrap()
            .save(scratch.join("settings-playback.png"))
            .unwrap();
        let back_at = |app: &mut HeadlessAppContext| {
            draw(app, win);
            POSITIONS.with_borrow(|seen| seen["Back"])
        };
        let video_back = back_at(&mut app);
        assert_eq!(video_back.size.width, px(36.));
        assert_eq!(video_back.size.height, px(36.));
        press(&mut app, win, "Back");
        wait(
            &mut app,
            win,
            |a| matches!(&a.page, Page::Setting(s) if s == "Playback"),
        );
        press(&mut app, win, "Audio");
        wait(&mut app, win, |a| {
            matches!(&a.page, Page::Setting(s) if s == "Audio") && !a.loading
        });
        let audio_back = back_at(&mut app);
        assert_eq!(
            audio_back, video_back,
            "child routes use the same Back control geometry"
        );
        press(&mut app, win, "Back");
        wait(
            &mut app,
            win,
            |a| matches!(&a.page, Page::Setting(s) if s == "Playback"),
        );
        press(&mut app, win, "Back");
        wait(&mut app, win, |a| {
            matches!(a.page, Page::Section(Section::Settings))
        });
        update(&mut app, win, |v, cx| v.section(Section::Settings, cx));
        press(&mut app, win, "Look");
        press(&mut app, win, "Layout");
        press(&mut app, win, "Home Layout");
        wait(&mut app, win, |a| !a.loading && a.native_settings.home.is_some());
        draw(&mut app, win);
        app.capture_screenshot(win.into())
            .unwrap()
            .save(scratch.join("settings-home.png"))
            .unwrap();
        update(&mut app, win, |v, cx| v.section(Section::Settings, cx));
        press(&mut app, win, "Watch");
        press(&mut app, win, "Content & Discovery");
        press(&mut app, win, "Catalogs");
        wait(&mut app, win, |a| !a.loading && a.native_settings.catalogs.is_some());
        press(&mut app, win, "visibility:test.setting:movie:one");
        wait(&mut app, win, |a| {
            a.native_settings.catalogs.as_ref().is_some_and(|s| {
                s.projection.rows.iter().any(|r| r.definition.key == "test.setting:movie:one" && !r.enabled)
            })
        });
        assert!(data.home_catalogs(data.catalogs().unwrap()).unwrap().is_empty());
        draw(&mut app, win);
        app.capture_screenshot(win.into())
            .unwrap()
            .save(scratch.join("settings-catalogs.png"))
            .unwrap();
        press(&mut app, win, "title:test.setting:movie:one");
        draw(&mut app, win);
        app.update_window(win.into(), |_, w, cx| {
            for key in ["f", "i", "l", "m"] {
                w.dispatch_keystroke(gpui::Keystroke::parse(key).unwrap(), cx);
            }
        })
        .unwrap();
        wait(&mut app, win, |a| {
            a.native_settings.catalogs.as_ref().is_some_and(|s| {
                s.projection.rows.iter().any(|r| {
                    r.definition.key == "test.setting:movie:one" && r.custom_title == "film" && !r.enabled
                })
            })
        });
        assert!(
            data.native_home_settings()
                .unwrap()
                .items
                .iter()
                .any(|row| row.key == "test.setting:movie:one" && row.custom_title == "film" && !row.enabled)
        );

        update(&mut app, win, |v, cx| v.section(Section::Settings, cx));
        press(&mut app, win, "Search settings");
        draw(&mut app, win);
        app.update_window(win.into(), |_, w, cx| {
            for key in ["a", "u", "d", "i", "o"] {
                w.dispatch_keystroke(gpui::Keystroke::parse(key).unwrap(), cx);
            }
        })
        .unwrap();
        press(&mut app, win, "Audio");
        wait(&mut app, win, |a| {
            matches!(&a.page,Page::Setting(s) if s=="Audio") && !a.loading
        });
        assert_eq!(
            update(&mut app, win, |v, _| v
                .app()
                .fields
                .get(Field::SettingsSearch)
                .to_owned()),
            "audio"
        );
        draw(&mut app, win);
        app.capture_screenshot(win.into())
            .unwrap()
            .save(scratch.join("settings-audio.png"))
            .unwrap();
        update(&mut app, win, |v, cx| v.open_setting("Layout", cx));
        press(&mut app, win, "Detail Page");
        wait(
            &mut app,
            win,
            |a| matches!(&a.page,Page::Setting(s) if s=="Detail Page"),
        );
        press(&mut app, win, "Overall Ratings");
        wait(&mut app, win, |a| {
            !a.loading
                && a.data
                    .as_ref()
                    .is_some_and(|d| !d.meta_screen.show_overall_ratings)
        });
        let stored = data
            .db
            .get_setting(&nuvio_storage::profile_setting_key(
                nuvio_core::meta_screen::STORAGE_KEY,
                data.profile,
            ))
            .unwrap();
        assert!(!nuvio_core::meta_screen::MetaScreenSettings::decode(stored.as_deref()).show_overall_ratings);
        draw(&mut app, win);
        app.capture_screenshot(win.into())
            .unwrap()
            .save(scratch.join("native-detail-preferences.png"))
            .unwrap();
        update(&mut app, win, |v, cx| v.open_setting("About", cx));
        press(&mut app, win, "Licenses & attributions");
        wait(
            &mut app,
            win,
            |a| matches!(&a.page,Page::Setting(s) if s=="Licenses & attributions"),
        );
        draw(&mut app, win);
        app.capture_screenshot(win.into())
            .unwrap()
            .save(scratch.join("native-attributions.png"))
            .unwrap();
        update(&mut app, win, |v, cx| v.back_screen(cx));
        wait(
            &mut app,
            win,
            |a| matches!(&a.page,Page::Setting(s) if s=="About"),
        );
        update(&mut app, win, |v, cx| v.open_setting("Appearance", cx));
        press(&mut app, win, "Ocean theme");
        wait(&mut app, win, |a| {
            a.data
                .as_ref()
                .is_some_and(|d| d.theme.selected == nuvio_core::theme::AppTheme::Ocean)
        });
        assert_eq!(
            service::ThemeProfile::load(&data.db, data.profile)
                .unwrap()
                .selected,
            nuvio_core::theme::AppTheme::Ocean
        );
        press(&mut app, win, "Custom theme");
        draw(&mut app, win);
        assert!(update(&mut app, win, |v, _| v
            .app()
            .native_settings
            .controls
            .modal()));
        press(&mut app, win, "Hex color");
        draw(&mut app, win);
        app.update_window(win.into(), |_, w, cx| {
            for key in ["ctrl-a", "1", "2", "3", "a", "b", "c", "enter"] {
                w.dispatch_keystroke(gpui::Keystroke::parse(key).unwrap(), cx);
            }
        })
        .unwrap();
        wait(&mut app, win, |a| {
            a.data
                .as_ref()
                .is_some_and(|d| d.theme.selected == nuvio_core::theme::AppTheme::Custom)
        });
        assert_eq!(
            service::ThemeProfile::load(&data.db, data.profile)
                .unwrap()
                .custom
                .second,
            0x123abc
        );
        // Keep the compact capture in the same default palette as the packaged reference.
        data.set_native_theme(nuvio_core::theme::AppTheme::White).unwrap();
        let win = app
            .open_window(size(px(1024.), px(576.)), |w, cx| {
                cx.new(|cx| {
                    let mut v = Player::new(w, cx);
                    v.start_host(move || Host::configured(&root, "", ""), cx);
                    v
                })
            })
            .unwrap();
        app.simulate_window_scale_factor_change(win.into(), 1.0);
        wait(&mut app, win, |a| !a.loading && a.data.is_some());
        app.update_window(win.into(), |_, w, cx| {
            w.simulate_mouse_move(point(px(990.), px(551.)), cx)
        })
        .unwrap();
        update(&mut app, win, |v, cx| v.section(Section::Settings, cx));
        draw(&mut app, win);
        let (account, appearance) = POSITIONS.with_borrow(|seen| (seen["Account"], seen["Appearance"]));
        assert_eq!(
            account.left(),
            appearance.left(),
            "Compact Settings stacks categories in one full-width list"
        );
        assert!(
            appearance.top() > account.top(),
            "Appearance occurs after Account in compact form"
        );
        let shot = app.capture_screenshot(win.into()).unwrap();
        assert_eq!(shot.dimensions(), (1024, 576));
        shot.save(scratch.join("settings-compact.png")).unwrap();
    }
}
