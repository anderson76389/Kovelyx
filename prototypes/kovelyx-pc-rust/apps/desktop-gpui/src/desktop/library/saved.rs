//! The Library tab (`LibraryScreen`): the saved titles in shelves or as a grid, the files of the
//! cloud accounts and the libraries of the media servers.
use super::{
    arrange::{self, EVERY, Filters, Grid, Places, Sort, Watched},
    cloud, servers,
};
use crate::{
    desktop::{
        dropdown::{Dropdown, chip},
        home_scroll::{HomeScroll, ShelfKey},
        poster_shelf::{self, Room, Shelf},
        *,
    },
    locale::tr,
    services::tracking::library::{LibrarySourceMode, List, Shelves},
};
use gpui::{Div, FontWeight, IntoElement, Role, Stateful, div, prelude::*, px, rgb, rgba, svg};
use serde_json::{Value, json};
use std::{collections::HashMap, rc::Rc};

/// `LIBRARY_SECTION_PREVIEW_LIMIT`.
const PREVIEW: usize = 18;
pub(super) const PAD: f32 = 16.;
/// Between the parts of the page.
const GAP: f32 = 12.;
const PREFS: &str = "nuvio.libraryDisplaySettings";
/// The addon id of a catalog that shows one of the library's lists.
const SOURCE: &str = "nuvio:library";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::desktop) enum Tab {
    #[default]
    Saved,
    Cloud,
    Servers,
}

/// What the profile keeps about the page (`LibraryDisplaySettingsStorage`).
#[derive(Clone, Default)]
struct Settings {
    vertical: bool,
    sort: Sort,
    list: Option<String>,
    kind: Option<String>,
}
impl Settings {
    fn read(d: &Data) -> Self {
        let saved =
            d.db.get_setting(&nuvio_storage::profile_setting_key(PREFS, d.profile));
        let saved: Value = saved
            .ok()
            .flatten()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default();
        let text = |key: &str| {
            let text = saved[key].as_str().filter(|text| !text.is_empty());
            text.map(str::to_owned)
        };
        Self {
            vertical: saved["layout_mode"] == "VERTICAL",
            sort: text("sort_option")
                .and_then(|key| Sort::from_key(&key))
                .unwrap_or_default(),
            list: text("selected_section_key"),
            kind: text("selected_type"),
        }
    }
    fn write(&self, d: &Data) -> Result<()> {
        let saved = json!({
            "layout_mode": if self.vertical { "VERTICAL" } else { "HORIZONTAL" },
            "sort_option": self.sort.key(),
            "selected_section_key": self.list,
            "selected_type": self.kind,
        });
        let key = nuvio_storage::profile_setting_key(PREFS, d.profile);
        d.db.set_setting(&key, &saved.to_string())
            .map_err(|e| e.to_string())
    }
}

/// A list as its shelf shows it.
struct Listed {
    key: Arc<str>,
    title: String,
    items: Vec<MetaPreview>,
}

/// The orders MDBList gives its lists.
#[derive(Default)]
struct Orders {
    sort: Option<Sort>,
    lists: HashMap<String, Places>,
    run: u64,
}

#[derive(Default)]
pub(in crate::desktop) struct Display {
    pub(super) tab: Tab,
    shelves: Shelves,
    /// None until the profile's were read. After that only this page changes them.
    settings: Option<Settings>,
    /// These last while the profile is open.
    genre: Option<String>,
    year: Option<String>,
    watched: Watched,
    orders: Orders,
    listed: Vec<Listed>,
    grid: Grid,
    titles: Vec<MetaPreview>,
    /// The list each title of Nuvio's own library is in, by its type and id.
    own: HashMap<(String, String), Arc<str>>,
    rows: Rc<poster_grid::Rows>,
    heights: near::Rows,
    pub(super) scrolls: HomeScroll,
    /// The last write of the settings, which the next one waits for.
    saving: Option<tokio::task::JoinHandle<()>>,
    pub(super) servers: servers::Servers,
    pub(super) cloud_view: cloud::View,
}

/// What is read again whenever the page may show something else.
pub(in crate::desktop) struct Fresh {
    shelves: Shelves,
    settings: Settings,
    servers: bool,
}
impl Fresh {
    pub(in crate::desktop) fn read(d: &Data) -> Self {
        let failed = |error| Shelves {
            loaded: true,
            error: Some(error),
            ..Shelves::default()
        };
        Self {
            shelves: d.shelves().unwrap_or_else(failed),
            settings: Settings::read(d),
            servers: d.has_servers(),
        }
    }
}

impl Display {
    fn settings(&self) -> Settings {
        self.settings.clone().unwrap_or_default()
    }
    fn local(&self) -> bool {
        self.shelves.source == LibrarySourceMode::Local
    }
    fn sort(&self) -> Sort {
        self.settings().sort.on(self.shelves.source)
    }
    /// How many titles the lists have together.
    #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
    pub(in crate::desktop) fn count(&self) -> usize {
        self.shelves.lists.iter().map(|list| list.items.len()).sum()
    }
    /// The entry of the library a card stands for.
    pub(in crate::desktop) fn entry(&self, kind: &str, id: &str) -> Option<&LibraryItem> {
        let mut titles = self.shelves.lists.iter().flat_map(|list| &list.items);
        titles.find(|item| item.id == id && item.kind == kind)
    }

    /// Sorts and filters what the layout shows now.
    fn arrange(&mut self, data: &Data) {
        fn previews(items: Vec<LibraryItem>) -> Vec<MetaPreview> {
            items.iter().map(LibraryItem::to_preview).collect()
        }
        let settings = self.settings();
        let sort = self.sort();
        self.titles.clear();
        self.own.clear();
        if !settings.vertical {
            self.grid = Grid::default();
            let sorted = |list: &List| {
                let order = self.orders.lists.get(&list.key);
                let items = arrange::sorted(list.items.iter().cloned(), sort, Some(&list.key), order);
                Listed {
                    key: list.key.as_str().into(),
                    title: list.title.clone(),
                    items: previews(items),
                }
            };
            self.listed = self.shelves.lists.iter().map(sorted).collect();
            return;
        }
        self.listed.clear();
        let filters = Filters {
            list: settings.list,
            kind: settings.kind,
            genre: self.genre.clone(),
            year: self.year.clone(),
            watched: self.watched,
        };
        let seen = |item: &LibraryItem| data.poster_watched(&item.kind, &item.id);
        self.grid = arrange::grid(&self.shelves, &filters, sort, &self.orders.lists, seen);
        self.titles = previews(std::mem::take(&mut self.grid.items));
        if !self.local() {
            return;
        }
        for list in &self.shelves.lists {
            let key: Arc<str> = list.key.as_str().into();
            for item in &list.items {
                self.own.insert((item.kind.clone(), item.id.clone()), key.clone());
            }
        }
    }

    /// The titles of one list, for its own page.
    fn list(&self, key: &str) -> Vec<MetaPreview> {
        let Some(list) = self.shelves.lists.iter().find(|list| list.key == key) else {
            return Vec::new();
        };
        let order = self.orders.lists.get(key);
        let items = arrange::sorted(list.items.iter().cloned(), self.sort(), Some(key), order);
        items.iter().map(LibraryItem::to_preview).collect()
    }

    /// The files of a cloud entry close before the page does.
    pub(in crate::desktop) fn close_files(&mut self) -> bool {
        self.tab == Tab::Cloud && self.cloud_view.dismiss_files()
    }
}

/// The list of the library that a catalog's page shows.
pub(in crate::desktop) fn list_of(rail: &Rail) -> Option<Arc<str>> {
    (rail.catalog.manifest.id == SOURCE).then(|| rail.catalog.entry.id.as_str().into())
}

/// Whether the page shows titles of the library.
pub(in crate::desktop) fn shown_on(page: &Page) -> bool {
    match page {
        Page::Section(Section::Library) => true,
        Page::Catalog(rail) => list_of(rail).is_some(),
        _ => false,
    }
}

impl Player {
    pub(in crate::desktop) fn refresh_library(&mut self, cx: &mut Context<Self>) {
        let read = |data: &Data| Ok(Fresh::read(data));
        self.read_for_page(shown_on, read, |v, fresh, cx| v.show_library(fresh, cx), cx);
        let a = self.app();
        if !matches!(a.page, Page::Section(Section::Library)) {
            return;
        }
        match a.library_display.tab {
            Tab::Saved => {}
            Tab::Cloud => self.open_cloud_library(cx),
            Tab::Servers => self.load_server_shelves(false, cx),
        }
    }

    pub(in crate::desktop) fn show_library(&mut self, fresh: Fresh, cx: &mut Context<Self>) {
        let a = self.app();
        let Some(data) = a.data.clone() else { return };
        let display = &mut a.library_display;
        display.shelves = fresh.shelves;
        display.settings.get_or_insert(fresh.settings);
        display.servers.any = fresh.servers;
        display.arrange(&data);
        if display.tab == Tab::Servers && !display.servers.any {
            display.tab = Tab::Saved;
        }
        if let Page::Catalog(rail) = &a.page
            && let Some(key) = list_of(rail)
        {
            let items = a.library_display.list(&key);
            a.show_static(items);
        }
        self.ask_list_orders(cx);
        cx.notify();
    }

    /// A choice of this page that the profile keeps.
    fn change_library_settings(&mut self, change: impl FnOnce(&mut Settings), cx: &mut Context<Self>) {
        let a = self.app();
        let Some(data) = a.data.clone() else { return };
        let display = &mut a.library_display;
        let mut settings = display.settings();
        change(&mut settings);
        display.settings = Some(settings.clone());
        display.arrange(&data);
        let before = display.saving.take();
        display.saving = Some(rt().spawn(async move {
            if let Some(before) = before {
                let _ = before.await;
            }
            // The page keeps the choice until the app closes; there is nothing to say about it.
            let _ = settings.write(&data);
        }));
        self.ask_list_orders(cx);
        cx.notify();
    }

    fn filter_library(&mut self, change: impl FnOnce(&mut Display), cx: &mut Context<Self>) {
        let a = self.app();
        let Some(data) = a.data.clone() else { return };
        change(&mut a.library_display);
        a.library_display.arrange(&data);
        cx.notify();
    }

    /// `observeLibraryProviderOrders`: MDBList sorts by date itself.
    fn ask_list_orders(&mut self, cx: &mut Context<Self>) {
        let a = self.app();
        let Some(data) = a.data.clone() else { return };
        let display = &mut a.library_display;
        let (sort, settings) = (display.sort(), display.settings());
        let asked = arrange::asked_lists(&display.shelves, settings.vertical, settings.list.as_deref());
        display.orders.run += 1;
        let run = display.orders.run;
        let asks = display.tab == Tab::Saved && sort.asks_service(display.shelves.source);
        if !asks || asked.is_empty() {
            if display.orders.sort.take().is_some() {
                display.orders.lists.clear();
                display.arrange(&data);
            }
            return;
        }
        // The titles wait in their own order for the new one.
        if display.orders.sort != Some(sort) {
            display.orders.sort = Some(sort);
            display.orders.lists.clear();
            display.arrange(&data);
        }
        let work = rt().spawn(async move {
            let tracking = data.tracking();
            let asked = asked.into_iter().map(|key| async {
                let order = tracking.list_order(&key, sort.key()).await?;
                Result::Ok((key, order))
            });
            futures::future::try_join_all(asked).await
        });
        cx.spawn(async move |this, cx| {
            let done = work.await;
            let _ = this.update(cx, |v, cx| {
                let Some(a) = v.desktop.as_mut() else { return };
                let display = &mut a.library_display;
                if display.orders.run != run {
                    return;
                }
                if let Ok(Ok(orders)) = done {
                    let known = orders.into_iter();
                    let known = known.filter_map(|(key, order)| Some((key, arrange::places(order?))));
                    display.orders.lists = known.collect();
                    if let Some(data) = &a.data {
                        display.arrange(data);
                    }
                    cx.notify();
                    return;
                }
                let failed = "Couldn't load sort order. Showing provider order.";
                a.notify(tr(cx, "library_error_sort_failed", failed).into());
                v.change_library_settings(|settings| settings.sort = Sort::Service, cx);
            });
        })
        .detach();
    }

    pub(super) fn library_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        let a = self.app();
        a.dropdown.close();
        a.fields.blur_cloud_library_search();
        if a.library_display.tab == tab {
            return;
        }
        a.library_display.tab = tab;
        a.library_scroll = gpui::ScrollHandle::new();
        match tab {
            Tab::Saved => self.ask_list_orders(cx),
            Tab::Cloud => self.open_cloud_library(cx),
            Tab::Servers => self.load_server_shelves(true, cx),
        }
        cx.notify();
    }

    /// `retryLibraryLoad`.
    pub(in crate::desktop) fn retry_library(&mut self, cx: &mut Context<Self>) {
        let a = self.app();
        let Some(data) = a.data.clone() else { return };
        if let Some(sync) = &a.sync {
            sync.foreground();
        }
        a.library_display.shelves = Shelves {
            source: a.library_display.shelves.source,
            ..Shelves::default()
        };
        let asked = rt().spawn(async move { data.tracking().refresh_sources().await });
        cx.spawn(async move |this, cx| {
            let _ = asked.await;
            let _ = this.update(cx, |v, cx| {
                if v.desktop.is_some() {
                    v.refresh_library(cx);
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// `onSectionViewAll`: every title of a list on a page of its own.
    fn open_library_list(&mut self, key: &str, cx: &mut Context<Self>) {
        let display = &self.app().library_display;
        let Some(list) = display.listed.iter().find(|list| &*list.key == key) else {
            return;
        };
        let title = library_lists::list_title(&list.key, &list.title, cx);
        let subtitle = match display.shelves.source {
            LibrarySourceMode::Local => tr(cx, "compose_catalog_subtitle_library", "Library"),
            LibrarySourceMode::Trakt => tr(cx, "compose_catalog_subtitle_trakt_library", "Trakt Library"),
            LibrarySourceMode::Simkl => tr(cx, "compose_catalog_subtitle_simkl_library", "Simkl Watchlist"),
            LibrarySourceMode::MdbList => tr(cx, "library_mdblist_title", "MDBList Library"),
        };
        let items = list.items.clone();
        self.open_static_catalog((SOURCE, subtitle), (key, title), items, cx);
    }
}

fn words(size: f32, line: f32) -> Div {
    div().lines(size * 1.08, line * 1.08)
}

/// An icon of the page's header.
pub(in crate::desktop) fn icon_button(
    id: &'static str,
    label: &'static str,
    icon: impl IntoElement,
    a: &Desktop,
    cx: &Context<Player>,
    run: impl Fn(&mut Player, &mut Context<Player>) + Clone + 'static,
) -> Stateful<Div> {
    let clicked = run.clone();
    let button = div()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .cursor_pointer()
        .size(px(48.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .hover(|button| button.bg(rgba(0xf5f7f814)))
        .on_click(cx.listener(move |v, _, _, cx| clicked(v, cx)))
        .child(icon);
    spatial::target(button, id.into(), a, cx, run)
}
pub(in crate::desktop) fn icon(path: &'static str, color: u32) -> gpui::Svg {
    svg().path(path).size(px(24.)).text_color(rgb(color))
}

fn header(a: &Desktop, window: &Window, cx: &Context<Player>) -> Div {
    let display = &a.library_display;
    let saved = display.tab == Tab::Saved;
    let title = match display.shelves.source {
        LibrarySourceMode::Trakt if saved => tr(cx, "library_trakt_title", "Trakt Library"),
        LibrarySourceMode::Simkl if saved => tr(cx, "library_simkl_title", "Simkl Watchlist"),
        LibrarySourceMode::MdbList if saved => tr(cx, "library_mdblist_title", "MDBList Library"),
        _ => tr(cx, "library_title", "Library"),
    };
    let muted = |path| icon(path, dialog::MUTED);
    let (label, path) = if window.is_fullscreen() {
        let label = tr(cx, "action_exit_fullscreen", "Exit fullscreen");
        (label, "icon-fullscreen-exit")
    } else {
        (tr(cx, "action_fullscreen", "Fullscreen"), "icon-fullscreen")
    };
    let fullscreen = icon_button(
        "library-fullscreen",
        label,
        icon(path, dialog::TEXT),
        a,
        cx,
        |v, cx| {
            let window = v.main_window;
            cx.defer(move |cx| {
                let _ = window.update(cx, |_, window, _| window.toggle_fullscreen());
            });
        },
    );
    let create = (saved && display.shelves.source == LibrarySourceMode::MdbList).then(|| {
        icon_button(
            "library-create-list",
            tr(cx, "library_create_list", "Create List"),
            muted("material:roundedAdd"),
            a,
            cx,
            Player::open_list_manager,
        )
    });
    let layout = saved.then(|| {
        let (label, path) = if display.settings().vertical {
            let label = tr(cx, "library_layout_show_horizontal", "Show horizontal shelves");
            (label, "material:viewAgenda")
        } else {
            let label = tr(cx, "library_layout_show_vertical", "Show vertical grid");
            (label, "nav-grid-view")
        };
        let toggle = |v: &mut Player, cx: &mut Context<Player>| {
            v.change_library_settings(|settings| settings.vertical = !settings.vertical, cx)
        };
        icon_button("library-layout", label, muted(path), a, cx, toggle)
    });
    let calendar = icon_button(
        "library-calendar",
        tr(cx, "calendar_title", "Calendar"),
        muted("material:calendarMonth"),
        a,
        cx,
        Player::open_calendar,
    );
    let title = words(38., 42.)
        .flex_1()
        .min_w_0()
        .truncate()
        .font_weight(FontWeight::BOLD)
        .text_color(rgb(dialog::TEXT))
        .child(title);
    let actions = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(2.))
        .child(fullscreen)
        .children(create)
        .children(layout)
        .child(calendar)
        .child(super::downloads_button::button(a, cx));
    div()
        .flex()
        .items_end()
        .justify_between()
        .px(px(PAD))
        .pb(px(4.))
        .child(title)
        .child(actions)
}

/// `LibrarySourceSwitch`.
fn tabs(a: &Desktop, cx: &Context<Player>) -> Stateful<Div> {
    let palette = shell::colors(a);
    let accent = palette.secondary.to_rgb_u32();
    let servers = a.library_display.servers.any.then(|| {
        let label = tr(cx, "library_source_servers", "Servers");
        (Tab::Servers, "library-servers", label)
    });
    let tabs = [
        (
            Tab::Saved,
            "library-saved",
            tr(cx, "library_source_saved", "Saved"),
        ),
        (
            Tab::Cloud,
            "library-cloud",
            tr(cx, "library_source_cloud", "Cloud"),
        ),
    ];
    let chips = tabs.into_iter().chain(servers).map(|(tab, id, label)| {
        let chosen = a.library_display.tab == tab;
        let chip = div()
            .id(id)
            .role(Role::Tab)
            .aria_label(label)
            .aria_selected(chosen)
            .cursor_pointer()
            .flex_none()
            .px(px(13.))
            .py(px(7.))
            .rounded(px(18.))
            .border_1()
            .one_line(12.96, 15.12);
        let chip = if chosen {
            chip.bg(rgb(palette.focus_background.to_rgb_u32()))
                .border_color(rgba(accent << 8 | 0x73))
                .text_color(rgb(dialog::TEXT))
                .font_weight(FontWeight::SEMIBOLD)
        } else {
            chip.bg(rgb(0x1d1b20))
                .border_color(rgb(0x1d1b20))
                .text_color(rgb(dialog::MUTED))
        };
        let chip = chip
            .on_click(cx.listener(move |v, _, _, cx| v.library_tab(tab, cx)))
            .child(label);
        spatial::target(chip, id.into(), a, cx, move |v, cx| v.library_tab(tab, cx))
    });
    div()
        .id("library-source-tabs")
        .role(Role::TabList)
        .flex()
        .gap(px(8.))
        .px(px(PAD))
        .children(chips)
}

/// `width` is the page's, beside the sidebar.
pub(in crate::desktop) fn render(
    a: &Desktop,
    width: f32,
    height: f32,
    window: &Window,
    cx: &Context<Player>,
) -> Div {
    let scroll = &a.library_scroll;
    let list = div().flex().flex_col().gap(px(GAP)).pt(px(12.)).pb(px(18.));
    let list = match a.library_display.tab {
        Tab::Saved => list.children(titles(a, width, height, cx)),
        Tab::Cloud => list.child(cloud::view(&a.library_display.cloud_view, a, cx)),
        Tab::Servers => list.children(servers::shelves(a, width, cx)),
    };
    let player = cx.weak_entity();
    let mover = a.page_mover.area(scroll, gpui::Axis::Vertical, move |_, cx| {
        let _ = player.update(cx, |v, cx| {
            v.app().hold = None;
            v.app().preview.clear();
            cx.notify();
        });
    });
    let content = div()
        .id("library-page")
        .size_full()
        .overflow_y_scroll()
        .restrict_scroll_to_axis()
        .track_scroll(scroll)
        .on_scroll(cx.listener(|v, event, _, cx| {
            let a = v.app();
            a.library_display.scrolls.observe_page_scroll(event);
            // A menu belongs to where its button was.
            a.dropdown.close();
            cx.notify();
        }))
        .child(list);
    let bar = scrollbar::vertical("library-bar", scroll, scrollbar::Tone::themed(a));
    let sidebar = super::super::shell::uses_sidebar(a, f32::from(window.viewport_size().width));
    let head = div()
        .flex_none()
        .pt(px(if sidebar { 10. } else { 0. }))
        .pb(px(6.))
        .child(header(a, window, cx))
        .child(tabs(a, cx));
    let body = div()
        .relative()
        .flex_1()
        .min_h_0()
        .child(mover)
        .child(content)
        .child(bar);
    div().h_full().flex().flex_col().child(head).child(body)
}

/// The placeholders of a library that is being read.
fn waiting(a: &Desktop, width: f32, height: f32, cx: &Context<Player>) -> Vec<Div> {
    if !a.library_display.settings().vertical {
        return (0..3).map(|_| home::skeleton_row(a, width, PAD, cx)).collect();
    }
    let columns = poster_grid::viewport_columns(width, height, poster_shelf::poster_look(a).width);
    let edge = poster_grid::edge(width, columns);
    let grid = poster_grid::skeleton(2, columns, edge, a, cx);
    vec![div().px(px(PAD)).child(grid)]
}

fn failed_card(error: &str, a: &Desktop, cx: &Context<Player>) -> Div {
    let title = match a.library_display.shelves.source {
        LibrarySourceMode::Local => tr(cx, "library_load_failed", "Couldn't load library"),
        LibrarySourceMode::Trakt => tr(cx, "library_trakt_load_failed", "Couldn't load Trakt library"),
        LibrarySourceMode::Simkl => tr(cx, "library_simkl_load_failed", "Couldn’t load Simkl watchlist"),
        LibrarySourceMode::MdbList => tr(
            cx,
            "library_mdblist_load_failed",
            "Could not load your MDBList library",
        ),
    };
    let card = match network::missing(a, cx) {
        Some((title, message)) => state_card::card(title, message, a),
        None => state_card::card(title, settings::trackers::message(error.trim(), cx), a),
    };
    state_card::with_retry(card, "library-retry", a, cx, Player::retry_library)
}

fn empty_card(a: &Desktop, cx: &Context<Player>) -> Div {
    let (title, message) = match a.library_display.shelves.source {
        LibrarySourceMode::Local => (
            tr(cx, "library_empty_title", "Your library is empty"),
            tr(
                cx,
                "library_empty_message",
                "Saved titles will appear here after you tap Save on a details screen.",
            ),
        ),
        LibrarySourceMode::Trakt => (
            tr(cx, "library_trakt_empty_title", "Your Trakt library is empty"),
            tr(
                cx,
                "library_trakt_empty_message",
                "Connect Trakt and save titles to your watchlist or personal lists.",
            ),
        ),
        LibrarySourceMode::Simkl => (
            tr(cx, "library_simkl_empty_title", "Your Simkl watchlist is empty"),
            tr(
                cx,
                "library_simkl_empty_message",
                "Add titles to your Simkl plan-to-watch list to see them here.",
            ),
        ),
        LibrarySourceMode::MdbList => (
            tr(cx, "library_mdblist_empty_title", "Your MDBList library is empty"),
            tr(
                cx,
                "library_mdblist_empty_message",
                "Add movies and shows to your watchlist or create a static list.",
            ),
        ),
    };
    state_card::card(title, message, a)
}

fn titles(a: &Desktop, width: f32, height: f32, cx: &Context<Player>) -> Vec<Div> {
    let display = &a.library_display;
    let shelves = &display.shelves;
    if !shelves.loaded || shelves.loading && shelves.lists.is_empty() {
        return waiting(a, width, height, cx);
    }
    if !a.home.feed.loading {
        a.home.skeleton_since.set(None);
    }
    if shelves.lists.is_empty() {
        let card = match &shelves.error {
            Some(error) => failed_card(error, a, cx),
            None => empty_card(a, cx),
        };
        return vec![div().px(px(PAD)).child(card)];
    }
    let mut page = vec![controls(a, cx)];
    if display.settings().vertical {
        page.push(div().px(px(PAD)).child(grid(a, width, height, cx)));
        return page;
    }
    let ahead = a.spatial.page_ahead();
    let mut walk = display
        .heights
        .walk(&a.library_scroll, ahead, poster_shelf::measures(a), GAP);
    for (index, list) in display.listed.iter().enumerate() {
        let shelf = Shelf {
            key: ShelfKey::Collection(format!("library:{:?}:{}", shelves.source, list.key)),
            index,
            items: &list.items[..list.items.len().min(PREVIEW)],
            list: Some(list.key.clone()),
        };
        let key = list.key.clone();
        let all = move |v: &mut Player, cx: &mut Context<Player>| v.open_library_list(&key, cx);
        let all = (list.items.len() > PREVIEW).then_some(all);
        let room = Room {
            width,
            pad: PAD,
            scrolls: &display.scrolls,
            page: &a.library_scroll,
        };
        let title = library_lists::list_title(&list.key, &list.title, cx);
        let place = (list.items.as_ptr() as usize, list.items.len());
        page.extend(walk.row(place, || {
            Some(poster_shelf::listed(shelf, title, all, room, a, cx))
        }));
    }
    page
}

fn grid(a: &Desktop, width: f32, height: f32, cx: &Context<Player>) -> Div {
    let display = &a.library_display;
    let place = poster_grid::Place {
        id: "library-grid",
        columns: poster_grid::viewport_columns(width, height, poster_shelf::poster_look(a).width),
        width,
        page: &a.library_scroll,
    };
    let shown: Option<Arc<str>> = display.grid.list.as_deref().map(Arc::from);
    let shown = shown.filter(|_| !display.local());
    let list = |item: &MetaPreview| {
        let own = || display.own.get(&(item.kind.clone(), item.id.clone())).cloned();
        shown.clone().or_else(own)
    };
    display.rows.titles(place, &display.titles, list, a, cx).0
}

/// `LibrarySavedControls`.
fn controls(a: &Desktop, cx: &Context<Player>) -> Div {
    let display = &a.library_display;
    let row = |id| {
        let row = div().id(id).flex().gap(px(8.));
        row.overflow_x_scroll()
            .restrict_scroll_to_axis()
            .steer(gpui::Axis::Horizontal, cx)
    };
    let vertical = display.settings().vertical;
    let sorts = Sort::offered(display.shelves.source);
    let now = display.sort();
    let named = |sort: &Sort| (sort.label(cx).to_owned(), *sort == now);
    let sort = Dropdown {
        id: "library-sort",
        name: tr(cx, "library_filter_sort", "Sort Library"),
        label: now.label(cx).into(),
        options: sorts.iter().map(named).collect(),
        enabled: true,
        fill: false,
    };
    let first = row("library-chips")
        .children(vertical.then(|| list_chip(a, cx)))
        .children(vertical.then(|| kind_chip(a, cx)))
        .child(chip(sort, a, cx, move |v, n, cx| {
            let sort = sorts[n];
            v.change_library_settings(|settings| settings.sort = sort, cx)
        }));
    let second = vertical.then(|| row("library-filters").children(filter_chips(a, cx)));
    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .px(px(PAD))
        .child(first)
        .children(second)
}

fn list_chip(a: &Desktop, cx: &Context<Player>) -> Div {
    let grid = &a.library_display.grid;
    let named = |key: &str, own: &str| {
        if key == EVERY {
            tr(cx, "library_type_all", "All").into()
        } else {
            library_lists::list_title(key, own, cx)
        }
    };
    let options: Vec<(String, bool)> = grid
        .lists
        .iter()
        .map(|(key, own)| (named(key, own), grid.list.as_ref() == Some(key)))
        .collect();
    let now = options.iter().find(|(_, chosen)| *chosen);
    let keys: Vec<String> = grid.lists.iter().map(|(key, _)| key.clone()).collect();
    let list = Dropdown {
        id: "library-list",
        name: tr(cx, "library_filter_list", "Select List"),
        label: now.map(|(name, _)| name.clone()).unwrap_or_default(),
        enabled: options.len() > 1,
        options,
        fill: false,
    };
    chip(list, a, cx, move |v, n, cx| {
        let key = keys[n].clone();
        // `selectSection`: the types of another list are other ones.
        let choose = |settings: &mut Settings| (settings.list, settings.kind) = (Some(key), None);
        v.change_library_settings(choose, cx)
    })
}

fn kind_chip(a: &Desktop, cx: &Context<Player>) -> Div {
    let grid = &a.library_display.grid;
    let every = tr(cx, "library_filter_all_types", "All Types");
    let mut options = vec![(format!("{every} ({})", grid.of_any_kind), grid.kind.is_none())];
    let mut kinds = vec![None];
    for (kind, count) in &grid.kinds {
        let label = format!("{} ({count})", catalog::kind_label(kind, cx));
        options.push((label, grid.kind.as_ref() == Some(kind)));
        kinds.push(Some(kind.clone()));
    }
    let now = grid.kind.as_ref().map(|kind| catalog::kind_label(kind, cx));
    let kind = Dropdown {
        id: "library-type",
        name: tr(cx, "library_filter_type", "Select Type"),
        label: now.unwrap_or_else(|| every.into()),
        enabled: options.len() > 1,
        options,
        fill: false,
    };
    chip(kind, a, cx, move |v, n, cx| {
        let kind = kinds[n].clone();
        v.change_library_settings(|settings| settings.kind = kind, cx)
    })
}

/// Genre, year and whether it was watched, each with an equal share of the width.
fn filter_chips(a: &Desktop, cx: &Context<Player>) -> Vec<Div> {
    let grid = &a.library_display.grid;
    let facet = |id, name: &'static str, found: &[(String, usize)], now: Option<&String>| {
        let every = tr(cx, "library_type_all", "All");
        let counted = |(value, count): &(String, usize)| (format!("{value} ({count})"), now == Some(value));
        let mut options = vec![(every.to_owned(), now.is_none())];
        options.extend(found.iter().map(counted));
        Dropdown {
            id,
            name,
            label: format!("{name}: {}", now.map_or(every, String::as_str)),
            options,
            enabled: true,
            fill: true,
        }
    };
    let values = |found: &[(String, usize)]| -> Vec<Option<String>> {
        let values = found.iter().map(|(value, _)| Some(value.clone()));
        std::iter::once(None).chain(values).collect()
    };
    let mut chips = Vec::new();
    if !grid.genres.is_empty() {
        let name = tr(cx, "library_filter_genre", "Genre");
        let genre = facet("library-genre", name, &grid.genres, grid.genre.as_ref());
        let genres = values(&grid.genres);
        chips.push(chip(genre, a, cx, move |v, n, cx| {
            v.filter_library(|display| display.genre = genres[n].clone(), cx)
        }));
    }
    if !grid.years.is_empty() {
        let name = tr(cx, "library_filter_year", "Year");
        let year = facet("library-year", name, &grid.years, grid.year.as_ref());
        let years = values(&grid.years);
        chips.push(chip(year, a, cx, move |v, n, cx| {
            v.filter_library(|display| display.year = years[n].clone(), cx)
        }));
    }
    let now = a.library_display.watched;
    let name = tr(cx, "library_filter_watched", "Watched");
    let watched = Dropdown {
        id: "library-watched-filter",
        name,
        label: format!("{name}: {}", now.label(cx)),
        options: Watched::ALL
            .iter()
            .map(|one| (one.label(cx).to_owned(), *one == now))
            .collect(),
        enabled: true,
        fill: true,
    };
    chips.push(chip(watched, a, cx, |v, n, cx| {
        v.filter_library(|display| display.watched = Watched::ALL[n], cx)
    }));
    chips
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_is_kept_per_profile_as_the_release_names_it() {
        let db = nuvio_storage::Database::open_in_memory().unwrap();
        let data = services::library::test_profile_data(Arc::new(db), 2).unwrap();
        let first = Settings::read(&data);
        assert!(!first.vertical && first.sort == Sort::Service && first.list.is_none());
        let kept = Settings {
            vertical: true,
            sort: Sort::Title,
            list: Some("local:status:hold".into()),
            kind: None,
        };
        kept.write(&data).unwrap();
        let key = nuvio_storage::profile_setting_key(PREFS, 2);
        let raw: Value = serde_json::from_str(&data.db.get_setting(&key).unwrap().unwrap()).unwrap();
        assert_eq!(raw["layout_mode"], "VERTICAL");
        assert_eq!(raw["sort_option"], "TITLE_ASC");
        let again = Settings::read(&data);
        assert_eq!(again.list.as_deref(), Some("local:status:hold"));
        assert!(again.vertical && again.sort == Sort::Title && again.kind.is_none());
    }
}
