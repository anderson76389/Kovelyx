//! A folder of a collection (`FolderDetailScreen`): a tab or a row for each of its sources, and
//! the page a row leads to, with all of its titles.
use super::super::{Lines, Reach, lines};
use super::*;
use crate::{
    desktop::{
        catalog, home,
        home_scroll::{HomeScroll, ShelfKey},
        poster_card,
        poster_grid::{self, Grid, Rows},
        poster_shelf::{self, Room, Shelf},
        scrollbar, settings, shell, toast,
    },
    locale::tr,
    locale_format::{Arg, text},
    services::library::{NO_ADDON, source_catalog},
};
use gpui::{ElementId, rgba};
use nuvio_core::{
    collections::{CollectionSource, CollectionSourceError, TmdbCollectionMediaType},
    meta::MetaPreview,
};
use std::{
    collections::HashSet,
    rc::Rc,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

const ERROR: u32 = 0xff6b6b;
/// The next page loads when at most this many rows are below the window.
const ROWS_LEFT: usize = 1;
/// A source ends after this many pages without a title that was not there yet.
const REPEATS: u8 = 3;

/// The folder that the titles come from. They are its own only while it is as it was.
#[derive(Clone)]
pub(in crate::desktop) struct Owner {
    collection: String,
    folder: String,
    expected: Arc<[CollectionSource]>,
    binding: (Arc<nuvio_storage::Database>, i32),
}
impl Owner {
    fn check_binding(&self, data: &services::Data) -> services::Result<()> {
        let (db, profile) = &self.binding;
        if *profile == data.profile && Arc::ptr_eq(db, &data.db) {
            return Ok(());
        }
        Err("This folder belongs to a different profile session. Reopen it.".into())
    }
    pub(in crate::desktop) fn check_card(&self, data: &services::Data) -> services::Result<()> {
        self.check_binding(data)?;
        data.check_tmdb_folder_item(&self.collection, &self.folder, &self.expected)
    }
    fn check_snapshot(&self, data: &services::Data) -> services::Result<()> {
        self.check_binding(data)?;
        data.check_folder_snapshot(&self.collection, &self.folder, &self.expected)
    }
}

/// `FolderTab`.
#[derive(Clone)]
struct Tab {
    source: CollectionSource,
    label: String,
    /// What kind of titles it has.
    kind: String,
    items: Vec<MetaPreview>,
    /// Where the next page begins.
    next: Option<u32>,
    loading: bool,
    /// Why the last page did not come. Choosing the tab again asks for it once more.
    error: Option<String>,
    repeats: u8,
}
impl Tab {
    fn new(source: CollectionSource, cx: &gpui::App) -> Self {
        let named = source.title.clone().filter(|title| !title.trim().is_empty());
        let (label, kind) = if source.is_tmdb() {
            (named.unwrap_or_else(|| "TMDB".into()), "TMDB".to_owned())
        } else if source.is_trakt() {
            let kind = match source.tmdb_media_type() {
                TmdbCollectionMediaType::Movie => {
                    tr(cx, "collections_folder_trakt_movie_list", "Trakt Movie List")
                }
                TmdbCollectionMediaType::Tv => {
                    tr(cx, "collections_folder_trakt_series_list", "Trakt Series List")
                }
            };
            (named.unwrap_or_else(|| "Trakt".into()), kind.to_owned())
        } else {
            let kind = source.kind.as_deref().unwrap_or_default();
            (
                source.catalog_id.clone().unwrap_or_default(),
                media_type(kind, cx),
            )
        };
        Self {
            source,
            label,
            kind,
            items: Vec::new(),
            next: Some(0),
            loading: false,
            error: None,
            repeats: 0,
        }
    }
    /// Whether another page may be asked for without the user doing so.
    fn more(&self) -> bool {
        self.next.is_some() && self.error.is_none()
    }
    fn add(&mut self, page: services::library::SourceTitles) {
        let mut seen: HashSet<_> = self.items.iter().map(MetaPreview::stable_key).collect();
        let before = self.items.len();
        let fresh = page.items.into_iter();
        self.items
            .extend(fresh.filter(|item| seen.insert(item.stable_key())));
        self.repeats = if self.items.len() > before {
            0
        } else {
            self.repeats + 1
        };
        self.next = page.next.filter(|_| self.repeats < REPEATS);
    }
}

#[derive(Clone)]
pub(in crate::desktop) struct Folder {
    title: String,
    /// What the titles are, on the page a row leads to.
    about: Option<String>,
    cover: Option<String>,
    owner: Owner,
    rows: bool,
    /// Whether the first tab has the titles of all the others.
    all: bool,
    active: usize,
    tabs: Vec<Tab>,
    /// The titles of that first tab.
    merged: Vec<MetaPreview>,
    scroll: ScrollHandle,
    grid: Rc<Rows>,
    shelves: Rc<HomeScroll>,
    run: u64,
}

/// What the chosen tab shows.
struct Shown<'a> {
    items: &'a [MetaPreview],
    loading: bool,
    /// Whether a page is on its way that comes after others.
    adding: bool,
    more: bool,
    error: Option<&'a str>,
}

fn next_run() -> u64 {
    static RUN: AtomicU64 = AtomicU64::new(1);
    RUN.fetch_add(1, Ordering::Relaxed)
}

/// Whether the sources are rows (`FolderViewMode`), and whether a tab with all comes first.
fn layout(collection: &Collection, sources: usize) -> (bool, bool) {
    let mode = collection.view_mode.to_uppercase();
    let rows = mode == "ROWS" || mode == "FOLLOW_LAYOUT";
    (rows, !rows && collection.show_all_tab && sources > 1)
}

/// `rebuildAllTab`: a title of each source in turn, without the ones that were there already.
fn round_robin(tabs: &[Tab]) -> Vec<MetaPreview> {
    let longest = tabs.iter().map(|tab| tab.items.len()).max().unwrap_or(0);
    let mut seen = HashSet::new();
    let turns = (0..longest).flat_map(|n| tabs.iter().filter_map(move |tab| tab.items.get(n)));
    turns
        .filter(|item| seen.insert(item.stable_key()))
        .cloned()
        .collect()
}

impl Folder {
    fn new(
        collection: &Collection,
        folder: &CollectionFolder,
        binding: (Arc<nuvio_storage::Database>, i32),
        cx: &gpui::App,
    ) -> Self {
        let sources = folder.resolved_sources();
        let (rows, all) = layout(collection, sources.len());
        let cover = folder.cover_image_url.clone();
        Self {
            title: folder.title.clone(),
            about: None,
            cover: cover.filter(|url| !url.trim().is_empty()),
            owner: Owner {
                collection: collection.id.clone(),
                folder: folder.id.clone(),
                expected: sources.clone().into(),
                binding,
            },
            rows,
            all,
            active: 0,
            tabs: sources.into_iter().map(|source| Tab::new(source, cx)).collect(),
            merged: Vec::new(),
            scroll: ScrollHandle::new(),
            grid: Default::default(),
            shelves: Default::default(),
            run: next_run(),
        }
    }

    /// The folder, when this card of its page is a title of TMDB's.
    pub(in crate::desktop) fn tmdb_card_owner(&self, kind: &str, id: &str) -> Option<Owner> {
        let mut tabs = self.tabs.iter().filter(|tab| tab.source.is_tmdb());
        let has = tabs.any(|tab| tab.items.iter().any(|item| item.kind == kind && item.id == id));
        has.then(|| self.owner.clone())
    }

    /// The source of the chosen tab, unless that is the one with all.
    fn chosen(&self) -> Option<usize> {
        self.active.checked_sub(usize::from(self.all))
    }

    fn shown(&self) -> Option<Shown<'_>> {
        let Some(chosen) = self.chosen() else {
            let error = self.tabs.iter().find_map(|tab| tab.error.as_deref());
            return Some(Shown {
                items: &self.merged,
                loading: self.tabs.iter().any(|tab| tab.loading),
                adding: self.tabs.iter().any(|tab| tab.loading && !tab.items.is_empty()),
                more: self.tabs.iter().any(Tab::more),
                error: error.filter(|_| self.merged.is_empty()),
            });
        };
        let tab = self.tabs.get(chosen)?;
        Some(Shown {
            items: &tab.items,
            loading: tab.loading,
            adding: tab.loading && !tab.items.is_empty(),
            more: tab.more(),
            error: tab.error.as_deref(),
        })
    }

    /// The names of the addons' catalogs (`folderCatalogTabLabel`).
    fn name_catalogs(&mut self, catalogs: &[services::Catalog], show_type: bool, cx: &gpui::App) {
        for tab in &mut self.tabs {
            let Some(source) = tab.source.addon_catalog_source() else {
                continue;
            };
            let name = source_catalog(catalogs, &source).map(|catalog| catalog.entry.name.as_str());
            let name = name.filter(|name| !name.trim().is_empty());
            let name = name.unwrap_or(&source.catalog_id);
            let name = match &source.genre {
                Some(genre) => format!("{name} · {genre}"),
                None => name.to_owned(),
            };
            tab.label = if show_type && !tab.kind.trim().is_empty() {
                let words = [Arg::Text(&name), Arg::Text(&tab.kind)];
                text(cx, "home_catalog_default_title", "%1$s - %2$s", &words)
            } else {
                name
            };
        }
    }

    #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
    pub(in crate::desktop) fn fixture(&self) -> (&str, Vec<(&str, usize, bool)>) {
        let tabs = self.tabs.iter();
        let tabs = tabs.map(|tab| (tab.label.as_str(), tab.items.len(), tab.loading));
        (&self.title, tabs.collect())
    }
}

fn media_type(kind: &str, cx: &gpui::App) -> String {
    match kind {
        "movie" => tr(cx, "media_movies", "Movies").into(),
        "series" => tr(cx, "media_series", "Series").into(),
        "anime" => tr(cx, "media_anime", "Anime").into(),
        "channel" => tr(cx, "media_channels", "Channels").into(),
        "tv" => tr(cx, "media_tv", "TV").into(),
        _ => home::capitalized(kind),
    }
}

impl Desktop {
    /// The page of a folder, also while another page is over it.
    fn folder(&mut self, run: u64) -> Option<&mut Folder> {
        let pages = std::iter::once(&mut self.page).chain(&mut self.back);
        let mut folders = pages.filter_map(|page| match page {
            Page::LibraryExtras(Screen::Folder(folder)) if folder.run == run => Some(folder),
            _ => None,
        });
        folders.next().map(Rc::make_mut)
    }
}

impl Player {
    pub(in crate::desktop) fn open_collection_folder(
        &mut self,
        collection: &Collection,
        folder: &CollectionFolder,
        cx: &mut Context<Self>,
    ) {
        let a = self.app();
        let Some(data) = a.data.clone() else { return };
        let binding = (data.db.clone(), data.profile);
        let page = Folder::new(collection, folder, binding, cx);
        let (run, sources) = (page.run, page.tabs.len());
        a.navigate(Page::LibraryExtras(Screen::Folder(Rc::new(page))), true);
        let names = rt().spawn(async move {
            let settings = data.native_home_settings()?;
            services::Result::Ok((data.catalogs()?, settings.show_catalog_type))
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok((catalogs, show_type))) = names.await else {
                return;
            };
            let _ = this.update(cx, |v, cx| {
                let a = v.desktop.as_mut();
                if let Some(folder) = a.and_then(|a| a.folder(run)) {
                    folder.name_catalogs(&catalogs, show_type, cx);
                    cx.notify();
                }
            });
        })
        .detach();
        for source in 0..sources {
            self.load_folder_source(run, source, cx);
        }
        cx.notify();
    }

    /// `loadTabPage`: the next page of a source, which is the first one at first.
    fn load_folder_source(&mut self, run: u64, source: usize, cx: &mut Context<Self>) {
        let a = self.app();
        let Some(data) = a.data.clone() else { return };
        let Some(folder) = a.folder(run) else { return };
        let owner = folder.owner.clone();
        let Some(tab) = folder.tabs.get_mut(source).filter(|tab| !tab.loading) else {
            return;
        };
        let Some(next) = tab.next else { return };
        tab.loading = true;
        tab.error = None;
        let asked = tab.source.clone();
        let work = rt().spawn(async move {
            owner
                .check_binding(&data)
                .map_err(CollectionSourceError::message)?;
            let (collection, folder) = (&owner.collection, &owner.folder);
            data.folder_source(collection, folder, &owner.expected, &asked, next)
                .await
        });
        cx.spawn(async move |this, cx| {
            let answer = work.await;
            let _ = this.update(cx, |v, cx| {
                let a = v.desktop.as_mut();
                let Some(folder) = a.and_then(|a| a.folder(run)) else {
                    return;
                };
                let Some(tab) = folder.tabs.get_mut(source) else {
                    return;
                };
                tab.loading = false;
                match answer {
                    Ok(Ok(page)) => tab.add(page),
                    Ok(Err(why)) if why.key == NO_ADDON => {
                        let addon = tab.source.addon_id.clone().unwrap_or_default();
                        let words = [Arg::Text(&addon)];
                        tab.error = Some(text(cx, NO_ADDON, "Addon not found: %1$s", &words));
                    }
                    Ok(Err(why)) => tab.error = Some(source_failure(&why, "catalog_load_failed", cx)),
                    Err(_) => {
                        tab.error =
                            Some(tr(cx, "catalog_load_failed", "Unable to load catalog items.").into())
                    }
                }
                if folder.all {
                    folder.merged = round_robin(&folder.tabs);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// `loadMoreSelectedTab`: the tab with all goes on in every source that has more.
    fn more_folder_titles(&mut self, run: u64, cx: &mut Context<Self>) {
        let Some(folder) = self.app().folder(run) else {
            return;
        };
        let sources: Vec<usize> = match folder.chosen() {
            Some(source) => vec![source],
            None => (0..folder.tabs.len()).collect(),
        };
        let more = |source: &usize| folder.tabs.get(*source).is_some_and(Tab::more);
        let sources: Vec<usize> = sources.into_iter().filter(more).collect();
        for source in sources {
            self.load_folder_source(run, source, cx);
        }
        cx.notify();
    }

    fn select_folder_tab(&mut self, run: u64, tab: usize, cx: &mut Context<Self>) {
        let Some(folder) = self.app().folder(run) else {
            return;
        };
        let again = folder.active == tab;
        folder.active = tab;
        folder.scroll.set_offset(Default::default());
        let sources = match folder.chosen() {
            Some(source) => source..source + 1,
            None => 0..folder.tabs.len(),
        };
        let failed = |source: &usize| folder.tabs[*source].error.is_some();
        let failed: Vec<usize> = sources.filter(|source| again && failed(source)).collect();
        for source in failed {
            self.load_folder_source(run, source, cx);
        }
        cx.notify();
    }

    /// The page with all the titles of a row.
    pub(super) fn open_folder_row(&mut self, source: usize, cx: &mut Context<Self>) {
        let a = self.app();
        let Some(data) = a.data.as_ref() else { return };
        let Page::LibraryExtras(Screen::Folder(folder)) = &a.page else {
            return;
        };
        if let Err(why) = folder.owner.check_snapshot(data) {
            a.notify(why);
            return cx.notify();
        }
        let Some(tab) = folder.tabs.get(source) else {
            return;
        };
        let tab = Tab {
            loading: false,
            ..tab.clone()
        };
        let page = Folder {
            title: tab.label.clone(),
            about: Some(tab.kind.clone()),
            cover: None,
            owner: folder.owner.clone(),
            rows: false,
            all: false,
            active: 0,
            tabs: vec![tab],
            merged: Vec::new(),
            scroll: ScrollHandle::new(),
            grid: Default::default(),
            shelves: Default::default(),
            run: next_run(),
        };
        a.navigate(Page::LibraryExtras(Screen::Folder(Rc::new(page))), true);
        cx.notify();
    }
}

/// `collectionSourceErrorText`.
pub(super) fn source_failure(why: &CollectionSourceError, otherwise: &str, cx: &gpui::App) -> String {
    if let Some(message) = why.message.as_ref().filter(|message| !message.trim().is_empty()) {
        return message.clone();
    }
    if let (Some(reason), Some(code)) = (why.fallback_key, why.code) {
        let words = [Arg::Text(tr(cx, reason, "")), Arg::Number(code.into())];
        return text(cx, "collections_trakt_error_with_code", "%1$s (%2$d)", &words);
    }
    let said = tr(cx, why.key, "");
    if said.is_empty() {
        tr(cx, otherwise, "")
    } else {
        said
    }
    .into()
}

/// The folder's cover behind the whole page.
fn backdrop(folder: &Folder, a: &Desktop) -> Option<Div> {
    let cache = a.data.as_ref()?.images.clone()?;
    let picture = a
        .artwork
        .spoiler_panel(cache, folder.cover.clone()?, 384, 0.)
        .size_full();
    let ground = shell::colors(a).background.to_rgb_u32();
    Some(
        div()
            .absolute()
            .inset_0()
            .overflow_hidden()
            .child(div().absolute().inset_0().opacity(0.72).child(picture))
            .child(super::super::shade::down(
                ground,
                &[(0., 0.5), (0.42, 0.72), (1., 0.88)],
                0.,
            )),
    )
}

/// `ScrollableTabRow`.
fn tab_row(folder: &Folder, pad: f32, a: &Desktop, cx: &Context<Player>) -> gpui::Stateful<Div> {
    let accent = shell::colors(a).secondary.to_rgb_u32();
    let all = folder
        .all
        .then(|| tr(cx, "collections_tab_all", "All").to_owned());
    let labels = folder.tabs.iter().map(|tab| tab.label.clone());
    let run = folder.run;
    let tabs = all.into_iter().chain(labels).enumerate().map(|(n, label)| {
        let chosen = n == folder.active;
        div()
            .id(("folder-tab", n))
            .role(Role::Tab)
            .aria_label(label.clone())
            .aria_selected(chosen)
            .reach(cx)
            .cursor_pointer()
            .relative()
            .flex_none()
            .min_w(px(90.))
            .h(px(48.))
            .px(px(16.))
            .flex()
            .items_center()
            .justify_center()
            .whitespace_nowrap()
            .text_size(px(15.12))
            .line_height(px(21.6))
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(rgb(0xf5f7f8))
            .rounded(px(4.))
            .focus_visible(|tab| tab.bg(rgba(0xf5f7f829)))
            .on_click(cx.listener(move |v, _, _, cx| v.select_folder_tab(run, n, cx)))
            .on_key_down(cx.listener(move |v, event: &gpui::KeyDownEvent, _, cx| {
                if settings::activate_key(event) {
                    cx.stop_propagation();
                    v.select_folder_tab(run, n, cx);
                }
            }))
            .child(label)
            .when(chosen, |tab| {
                let line = div().absolute().left_0().bottom_0().w_full().h(px(2.));
                tab.child(line.bg(rgb(accent)))
            })
    });
    let row = div().id("folder-tabs").role(Role::TabList);
    row.flex()
        .flex_none()
        .overflow_x_scroll()
        .steer(gpui::Axis::Horizontal, cx)
        .px(px(pad))
        .children(tabs)
}

fn grid(folder: &Folder, shown: &Shown<'_>, width: f32, pad: f32, a: &Desktop, cx: &Context<Player>) -> Div {
    // `GridCells.FixedSize`, with 12 dp between the cells and 18 dp between their rows.
    let look = poster_shelf::poster_look(a);
    let room = (width - pad * 2.).max(0.);
    let columns = (((room + poster_grid::GAP) / (look.width + poster_grid::GAP)) as usize).max(1);
    let named = !a.data.as_ref().is_some_and(|d| d.poster.hide_labels_enabled);
    let words = 12. + lines::height(15.12, 21.6) + lines::height(11.88, 17.28);
    let words = if named { words } else { 0. };
    let place = Grid {
        id: "folder-grid",
        count: shown.items.len(),
        columns,
        width,
        estimate: look.height + words + 6.,
        page: &folder.scroll,
    };
    let cell = |n: usize| {
        let card = poster_card::card(("collection-item", n), &shown.items[n], look, a, cx);
        #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
        let card = tmdb_fixture_probe(card, &format!("item-{n}"));
        div().pb(px(6.)).child(card).into_any_element()
    };
    let (list, below) = folder.grid.draw(place, cell, cx);
    if shown.more && !shown.loading && below <= ROWS_LEFT {
        let (player, run) = (cx.weak_entity(), folder.run);
        cx.spawn(async move |_, cx| {
            let _ = player.update(cx, |v, cx| v.more_folder_titles(run, cx));
        })
        .detach();
    }
    let footer = shown.adding.then(|| {
        let ring = toast::indicator("folder-more", 28., Duration::ZERO, a);
        div().flex().justify_center().py(px(16.)).child(ring)
    });
    div()
        .px(px(pad))
        .pt(px(8.))
        .pb(px(18.))
        .child(list)
        .children(footer)
}

/// `RowsContent`: a row for each source that has titles.
fn rows(folder: &Folder, width: f32, pad: f32, a: &Desktop, cx: &Context<Player>) -> Div {
    let room = Room {
        width,
        pad,
        scrolls: &folder.shelves,
        page: &folder.scroll,
    };
    let filled = folder.tabs.iter().enumerate();
    let filled = filled.filter(|(_, tab)| !tab.items.is_empty());
    let rows = filled.map(|(n, tab)| {
        let leads_on = poster_shelf::leads_on(tab.items.len(), tab.next.is_some(), room, a);
        let all =
            leads_on.then_some(move |v: &mut Player, cx: &mut Context<Player>| v.open_folder_row(n, cx));
        let shelf = Shelf {
            key: ShelfKey::Catalog {
                provider: "collection-folder".into(),
                kind: folder.owner.folder.clone(),
                id: n.to_string(),
            },
            index: n,
            items: &tab.items,
            list: None,
        };
        poster_shelf::listed(shelf, tab.label.clone(), all, room, a, cx)
    });
    div().flex().flex_col().gap(px(16.)).pb(px(18.)).children(rows)
}

pub(super) fn view(folder: &Folder, a: &Desktop, width: f32, cx: &Context<Player>) -> Div {
    let pad = home::padding(width);
    let middle = |content: gpui::AnyElement| {
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .px(px(24.))
            .child(content)
    };
    let said = |words: String, color: u32| {
        div()
            .text_center()
            .lines(16.2, 23.76)
            .text_color(rgb(color))
            .child(words)
            .into_any_element()
    };
    let waiting = || toast::indicator("folder-wait", 32., Duration::ZERO, a).into_any_element();
    let empty = || {
        let words = tr(cx, "collections_folder_empty_items", "No items found");
        said(words.into(), 0x969ca3)
    };
    let titles = if folder.rows {
        if folder.tabs.iter().any(|tab| !tab.items.is_empty()) {
            Ok(rows(folder, width, pad, a, cx))
        } else if folder.tabs.iter().any(|tab| tab.loading) {
            Err(waiting())
        } else {
            Err(empty())
        }
    } else {
        match folder.shown() {
            Some(shown) if !shown.items.is_empty() => Ok(grid(folder, &shown, width, pad, a, cx)),
            Some(shown) if shown.loading => Err(waiting()),
            Some(Shown { error: Some(why), .. }) => Err(said(why.to_owned(), ERROR)),
            _ => Err(empty()),
        }
    };
    let body = match titles {
        Err(state) => middle(state),
        Ok(titles) => {
            let player = cx.weak_entity();
            let drag = a.page_mover.area_under(
                &folder.scroll,
                gpui::Axis::Vertical,
                None,
                move |_, cx: &mut gpui::App| {
                    let _ = player.update(cx, |v, cx| {
                        v.app().hold = None;
                        v.app().preview.clear();
                        cx.notify();
                    });
                },
            );
            let page = div()
                .id(ElementId::Name(format!("folder-page-{}", folder.run).into()))
                .size_full()
                .overflow_y_scroll()
                .restrict_scroll_to_axis()
                .track_scroll(&folder.scroll)
                .child(titles);
            let tone = scrollbar::Tone::themed(a);
            let bar = scrollbar::vertical("folder-bar", &folder.scroll, tone);
            let layer = div().relative().size_full();
            layer.child(drag).child(page).child(bar)
        }
    };
    let head = match &folder.about {
        Some(about) => {
            let head = catalog::header(folder.title.clone(), Some(about.clone()), cx);
            div().flex_none().px(px(pad)).child(head)
        }
        None => shell::page_header(Some(folder.title.clone()), None, a, pad, cx),
    };
    let tabs = (!folder.rows && folder.about.is_none()).then(|| {
        let tabs = (usize::from(folder.all) + folder.tabs.len() > 1).then(|| tab_row(folder, pad, a, cx));
        div().flex_none().w_full().pb(px(8.)).children(tabs)
    });
    div().relative().size_full().children(backdrop(folder, a)).child(
        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .child(head)
            .children(tabs)
            .child(div().flex_1().min_h_0().w_full().child(body)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use services::library::SourceTitles;

    fn tab(items: &[&str]) -> Tab {
        let title = |id: &&str| MetaPreview {
            id: id.to_string(),
            kind: "movie".into(),
            ..Default::default()
        };
        Tab {
            source: crate::services::library::editor::source("trakt"),
            label: String::new(),
            kind: String::new(),
            items: items.iter().map(title).collect(),
            next: Some(2),
            loading: false,
            error: None,
            repeats: 0,
        }
    }

    #[test]
    fn the_first_tab_takes_a_title_of_each_source_in_turn() {
        let merged = round_robin(&[tab(&["a", "b", "c"]), tab(&["b", "d"]), tab(&[])]);
        let ids: Vec<&str> = merged.iter().map(|item| item.id.as_str()).collect();
        assert_eq!(ids, ["a", "b", "d", "c"]);
    }

    #[test]
    fn a_source_that_only_repeats_itself_ends() {
        let mut source = tab(&["a"]);
        for page in 3..6 {
            assert!(source.more());
            source.add(SourceTitles {
                items: tab(&["a"]).items,
                next: Some(page),
            });
        }
        assert!(!source.more());
        let mut source = tab(&["a"]);
        source.add(SourceTitles {
            items: tab(&["a", "b"]).items,
            next: None,
        });
        assert_eq!((source.items.len(), source.next), (2, None));
    }

    #[test]
    fn the_saved_view_and_the_tab_with_all_are_followed() {
        let saved = |mode: &str, all: bool| -> Collection {
            let saved = serde_json::json!({
                "id": "c", "title": "Folder layouts", "viewMode": mode, "showAllTab": all, "folders": [],
            });
            serde_json::from_value(saved).unwrap()
        };
        assert_eq!(layout(&saved("TABBED_GRID", true), 2), (false, true));
        assert_eq!(layout(&saved("TABBED_GRID", true), 1), (false, false));
        assert_eq!(layout(&saved("TABBED_GRID", false), 2), (false, false));
        assert_eq!(layout(&saved("ROWS", true), 2), (true, false));
    }
}
