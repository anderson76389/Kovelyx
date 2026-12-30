//! The Search tab (`SearchScreen`): what was typed is asked of every source, each of which has its
//! row as soon as it answers. Without a query the tab shows Discover.
use super::*;
use crate::locale::tr;
use crate::services::{
    addon_manifests::Installed,
    media_servers::{SearchSection, home::found},
};
use futures::StreamExt;
use gpui::{FontWeight, MouseButton, Role, Window, rgb};
use std::cell::Cell;
use tokio::sync::mpsc::unbounded_channel;

const TEXT: u32 = 0xf5f7f8;
const MUTED: u32 = 0x969ca3;
const SCALE: f32 = 1.08;
/// Typing has to pause this long before it is searched.
const PAUSE: Duration = Duration::from_millis(350);
const FADE: Duration = Duration::from_millis(220);
/// How much of the page's header there is to scroll past.
const HEADER: f32 = 132.;
/// Sources asked at the same time.
const AT_ONCE: usize = 8;

#[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
thread_local! {
    /// Where the first title that a media server found is.
    pub(in crate::desktop) static SEARCH_RESULT: Cell<Option<gpui::Bounds<gpui::Pixels>>> =
        const { Cell::new(None) };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::desktop) enum SearchCompletion {
    Results,
    Empty,
    NoAddons,
    NoSearchCatalogs,
    Failed,
}

/// The last search, which stays while other pages are open.
#[derive(Default)]
pub(super) struct Search {
    /// What was asked last, and the key of what is on screen for it.
    asked: Option<String>,
    key: Option<String>,
    /// One row for each addon's catalog, in their order, and then the servers'.
    rows: Vec<Option<Arc<Rail>>>,
    servers: Vec<Arc<Rail>>,
    failed: usize,
    loading: bool,
    pub(super) completion: Option<SearchCompletion>,
    /// Counts the edits, and the searches that began.
    edits: u64,
    run: u64,
    task: Option<tokio::task::AbortHandle>,
    shelves: home_scroll::HomeScroll,
    heights: near::Rows,
    title: Cell<Option<motion::Glide>>,
}
impl Search {
    fn stop(&mut self) {
        self.run += 1;
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
    fn clear(&mut self) {
        self.stop();
        self.asked = None;
        self.key = None;
        self.rows.clear();
        self.servers.clear();
        self.failed = 0;
        self.loading = false;
        self.completion = None;
    }
    fn finds(&self) -> bool {
        !self.servers.is_empty() || self.rows.iter().any(Option::is_some)
    }
    fn take(&mut self, answer: Answer, cx: &gpui::App) {
        match answer {
            Answer::Catalog(n, Ok(rail)) => {
                if let Some(row) = self.rows.get_mut(n) {
                    *row = (!rail.items.is_empty()).then_some(rail);
                }
            }
            Answer::Catalog(_, Err(_)) => self.failed += 1,
            Answer::Servers(sections, failed) => {
                self.failed += failed;
                let row = |section: SearchSection| {
                    let kind = kind_label(section.kind.content_type(), cx);
                    let title = format!("{} · {kind}", section.name);
                    Arc::new(found(section, title))
                };
                self.servers = sections.into_iter().map(row).collect();
            }
        }
    }
}
impl Drop for Search {
    fn drop(&mut self) {
        self.stop();
    }
}

enum Answer {
    Catalog(usize, Result<Arc<Rail>>),
    Servers(Vec<SearchSection>, usize),
}

fn complete(found: bool, failed: usize) -> SearchCompletion {
    if found {
        SearchCompletion::Results
    } else if failed > 0 {
        SearchCompletion::Failed
    } else {
        SearchCompletion::Empty
    }
}

impl Player {
    /// The tab is open: what it showed is still there, unless its sources changed.
    pub(in crate::desktop) fn resume_search(&mut self, cx: &mut Context<Self>) {
        self.read_searches(cx);
        self.refresh_discover(false, cx);
        self.wait_to_search(cx);
    }

    fn read_searches(&mut self, cx: &mut Context<Self>) {
        let Some(data) = self.app().data.clone() else {
            return;
        };
        let read = rt().spawn(async move { data.search_history() });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(searches)) = read.await else { return };
            let _ = this.update(cx, |v, cx| {
                if let Some(a) = v.desktop.as_mut() {
                    a.searches = searches;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(in crate::desktop) fn on_query_edit(&mut self, cx: &mut Context<Self>) {
        let a = self.app();
        if !matches!(a.page, Page::Section(Section::Search)) {
            return;
        }
        a.dropdown.close();
        a.discovery.search.edits += 1;
        if a.fields.search.trim().is_empty() {
            a.discovery.search.clear();
        } else {
            self.wait_to_search(cx);
        }
        cx.notify();
    }

    fn wait_to_search(&mut self, cx: &mut Context<Self>) {
        let a = self.app();
        if a.fields.search.trim().is_empty() {
            return;
        }
        let edit = a.discovery.search.edits;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PAUSE).await;
            let _ = this.update(cx, |v, cx| {
                let current = v.desktop.as_ref().is_some_and(|a| {
                    matches!(a.page, Page::Section(Section::Search)) && a.discovery.search.edits == edit
                });
                if current {
                    v.search(cx);
                }
            });
        })
        .detach();
    }

    pub(in crate::desktop) fn search(&mut self, cx: &mut Context<Self>) {
        self.start_search(false, cx);
    }

    /// `SearchRepository.search`. The same search again keeps its results unless it is `forced`.
    pub(in crate::desktop) fn start_search(&mut self, forced: bool, cx: &mut Context<Self>) {
        let a = self.app();
        let Some(data) = a.data.clone() else { return };
        let query = a.fields.search.trim().to_owned();
        if a.fields.marked.is_some() || query.is_empty() {
            return;
        }
        let search = &mut a.discovery.search;
        // An edit that is waiting has nothing more to ask.
        search.edits += 1;
        let edit = search.edits;
        if forced {
            search.clear();
        }
        cx.notify();
        let (reader, asked) = (data.clone(), Some(query.clone()));
        let plan = rt().spawn(async move {
            let plan = reader.plan_search(&query)?;
            Result::Ok((plan, reader.installed_addons()?))
        });
        cx.spawn(async move |this, cx| {
            let plan = plan.await;
            let _ = this.update(cx, |v, cx| {
                let Some(a) = v.desktop.as_mut() else { return };
                let search = &mut a.discovery.search;
                if search.edits != edit {
                    return;
                }
                cx.notify();
                // Until now the page waits: what is there answers another text.
                let Ok(Ok((plan, installed))) = plan else {
                    search.clear();
                    search.asked = asked;
                    search.completion = Some(SearchCompletion::Failed);
                    return;
                };
                let key = plan.key();
                if search.key.as_ref() == Some(&key) {
                    search.asked = asked;
                    return;
                }
                search.clear();
                search.asked = asked;
                if plan.asks_nothing() {
                    search.completion = match installed {
                        Installed::Ready => Some(SearchCompletion::NoSearchCatalogs),
                        Installed::Nothing => Some(SearchCompletion::NoAddons),
                        Installed::Unreachable => Some(SearchCompletion::Failed),
                        // The search starts again with what they say.
                        Installed::Reading => None,
                    };
                    return;
                }
                search.key = Some(key);
                search.loading = true;
                search.rows = vec![None; plan.catalogs.len()];
                v.ask_sources(plan, data, cx);
            });
        })
        .detach();
    }

    fn ask_sources(&mut self, plan: services::search::Search, data: Data, cx: &mut Context<Self>) {
        let (send, mut answers) = unbounded_channel();
        let query: Arc<str> = plan.query.into();
        let (servers, asked, answer) = (data.clone(), query.clone(), send.clone());
        let servers = async move {
            let found = servers.search_media_servers(&asked).await;
            let (sections, failed) = found.unwrap_or((Vec::new(), 1));
            let _ = answer.send(Answer::Servers(sections, failed));
        };
        let catalogs = plan.catalogs.into_iter().enumerate().map(move |(n, catalog)| {
            let (data, query, send) = (data.clone(), query.clone(), send.clone());
            async move {
                let found = data.search_catalog(catalog, &query).await;
                let _ = send.send(Answer::Catalog(n, found.map(Arc::new)));
            }
        });
        let catalogs = futures::stream::iter(catalogs).buffer_unordered(AT_ONCE);
        let work = rt().spawn(async move {
            tokio::join!(servers, catalogs.for_each(|()| async {}));
        });
        let search = &mut self.app().discovery.search;
        search.task = Some(work.abort_handle());
        let run = search.run;
        cx.spawn(async move |this, cx| {
            while let Some(answer) = answers.recv().await {
                let current = this.update(cx, |v, cx| {
                    let search = v.desktop.as_mut().map(|a| &mut a.discovery.search);
                    let Some(search) = search.filter(|search| search.run == run) else {
                        return false;
                    };
                    search.take(answer, cx);
                    cx.notify();
                    true
                });
                if !current.unwrap_or(false) {
                    return;
                }
            }
            let _ = this.update(cx, |v, cx| v.search_done(run, cx));
        })
        .detach();
    }

    fn search_done(&mut self, run: u64, cx: &mut Context<Self>) {
        let Some(a) = self.desktop.as_mut() else { return };
        let search = &mut a.discovery.search;
        if search.run != run {
            return;
        }
        search.loading = false;
        search.task = None;
        search.completion = Some(complete(search.finds(), search.failed));
        cx.notify();
        // Only what found something is worth offering again.
        let query = a.fields.search.trim().to_owned();
        if !search.finds() || search.asked.as_ref() != Some(&query) {
            return;
        }
        let Some(data) = a.data.clone() else { return };
        self.change_searches(async move { data.remember_search(&query) }, cx);
    }

    pub(in crate::desktop) fn remove_recent(&mut self, query: String, cx: &mut Context<Self>) {
        let a = self.app();
        let Some(data) = a.data.clone() else { return };
        a.searches.retain(|kept| *kept != query);
        cx.notify();
        let gone = async move {
            data.db
                .remove_search_query(data.profile, &query)
                .map_err(|e| e.to_string())
        };
        self.change_searches(gone, cx);
    }

    fn change_searches(
        &mut self,
        change: impl Future<Output = Result<()>> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let change = rt().spawn(change);
        cx.spawn(async move |this, cx| {
            let _ = change.await;
            let _ = this.update(cx, |v, cx| {
                if v.desktop.is_some() {
                    v.read_searches(cx);
                }
            });
        })
        .detach();
    }
}

/// `localizedMediaTypeLabel`.
pub(in crate::desktop) fn kind_label(kind: &str, cx: &gpui::App) -> String {
    match kind.trim().to_lowercase().as_str() {
        "movie" => tr(cx, "media_movies", "Movies").into(),
        "series" => tr(cx, "media_series", "Series").into(),
        "anime" => tr(cx, "media_anime", "Anime").into(),
        "channel" => tr(cx, "media_channels", "Channels").into(),
        "tv" => tr(cx, "media_tv", "TV").into(),
        _ => home::capitalized(kind),
    }
}

pub(super) fn no_sources(a: &Desktop, cx: &Context<Player>) -> Div {
    let title = tr(cx, "home_empty_no_sources_title", "No content sources");
    let message = tr(
        cx,
        "search_empty_no_sources_message",
        "Add an addon or connect a media server to search.",
    );
    state_card::card(title, message, a)
}

fn outcome_card(outcome: SearchCompletion, a: &Desktop, cx: &Context<Player>) -> Div {
    let (title, message) = match outcome {
        SearchCompletion::NoAddons => return no_sources(a, cx),
        SearchCompletion::NoSearchCatalogs => (
            tr(
                cx,
                "compose_search_empty_no_search_catalogs_title",
                "No searchable catalogs",
            ),
            tr(
                cx,
                "compose_search_empty_no_search_catalogs_message",
                "Your enabled addons do not support catalog search.",
            ),
        ),
        SearchCompletion::Failed => (
            tr(cx, "compose_search_empty_failed_title", "Search failed"),
            tr(
                cx,
                "compose_search_empty_failed_message",
                "Installed addons failed to return valid search results.",
            ),
        ),
        SearchCompletion::Empty | SearchCompletion::Results => (
            tr(cx, "compose_search_empty_no_results_title", "No results found"),
            tr(
                cx,
                "compose_search_empty_no_results_message",
                "Installed searchable catalogs did not return any matches for this query.",
            ),
        ),
    };
    let missing = network::missing(a, cx).filter(|_| outcome == SearchCompletion::Failed);
    let (title, message) = missing.unwrap_or((title, message));
    let card = state_card::card(title, message, a);
    if outcome != SearchCompletion::Failed {
        return card;
    }
    let again = |v: &mut Player, cx: &mut Context<Player>| {
        v.look_at_network(false, cx);
        v.ask_addons_again();
        v.start_search(true, cx);
    };
    state_card::with_retry(card, "search-retry", a, cx, again)
}

fn icon_button(id: impl Into<gpui::ElementId>, label: String, icon: &'static str) -> gpui::Stateful<Div> {
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .cursor_pointer()
        .flex_none()
        .size(px(48.))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .hover(|s| s.bg(gpui::rgba(0xf5f7f814)))
        .child(gpui::svg().path(icon).size(px(24.)).text_color(rgb(MUTED)))
}

/// `SearchRecentSection`. A press on it leaves the keyboard with the text field, without which it
/// is not shown.
fn recent(a: &Desktop, cx: &Context<Player>) -> Div {
    let line = |n: usize, query: &String| {
        let (again, gone) = (query.clone(), query.clone());
        let remove = tr(cx, "compose_search_remove_recent_search", "Remove recent search");
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .my(px(2.))
            .py(px(4.))
            .pr(px(4.))
            .pl(px(2.))
            .child(
                div()
                    .id(("query", n))
                    .role(Role::Button)
                    .aria_label(query.clone())
                    .cursor_pointer()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .lines(15. * SCALE, 22. * SCALE)
                    .text_color(rgb(TEXT))
                    .child(query.clone())
                    .on_click(cx.listener(move |v, _, _, cx| {
                        v.app().fields.search = again.clone();
                        v.app().fields.focus_on(Field::Search);
                        v.on_query_edit(cx);
                    })),
            )
            .child(
                icon_button(("remove-query", n), format!("{remove}: {query}"), "nav-close")
                    .on_click(cx.listener(move |v, _, _, cx| v.remove_recent(gone.clone(), cx))),
            )
    };
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .px(px(16.))
        .pt(px(4.))
        .pb(px(14.))
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        .child(
            div()
                .lines(16. * SCALE, 20. * SCALE)
                .under(4.)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(TEXT))
                .child(tr(cx, "compose_search_recent_searches", "Recent Searches")),
        )
        .children(a.searches.iter().enumerate().map(|(n, query)| line(n, query)))
}

/// The name of the tab turns into Discover's once that has gone past the top.
fn title(a: &Desktop, cx: &Context<Player>) -> Div {
    let scrolled = -f32::from(a.search_scroll.offset().y);
    let discover = a.fields.search.trim().is_empty() && scrolled > HEADER;
    let goal = if discover { 1. } else { 0. };
    let (share, moving) = motion::glide(&a.discovery.search.title, goal, FADE, motion::standard, cx);
    let name = |label: &'static str, share: f32| {
        div()
            .absolute()
            .left_0()
            .bottom_0()
            .text_size(px(38. * SCALE))
            .line_height(px(42. * SCALE))
            .font_weight(FontWeight::BOLD)
            .text_color(rgb(TEXT))
            .whitespace_nowrap()
            .opacity(share)
            .child(label)
    };
    let own = tr(cx, "compose_nav_search", "Search");
    let other = tr(cx, "compose_search_discover_title", "Discover");
    div()
        .relative()
        .flex_1()
        .min_w_0()
        .h(px(42. * SCALE))
        .children((share < 1.).then(|| name(own, 1. - share)))
        .children((share > 0.).then(|| name(other, share)))
        .children(motion::next_frame(moving))
}

fn header(a: &Desktop, window: &Window, cx: &Context<Player>) -> Div {
    let side = shell::uses_sidebar(a, f32::from(window.viewport_size().width));
    let palette = shell::colors(a);
    let filled = !a.fields.search.is_empty();
    let (label, icon) = if window.is_fullscreen() {
        let label = tr(cx, "action_exit_fullscreen", "Exit fullscreen");
        (label, "icon-fullscreen-exit")
    } else {
        (tr(cx, "action_fullscreen", "Fullscreen"), "icon-fullscreen")
    };
    let fullscreen = div()
        .id("search-fullscreen")
        .reach_in(spatial::Place::Aside, cx)
        .role(Role::Button)
        .aria_label(label)
        .cursor_pointer()
        .flex_none()
        .size(px(48.))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .focus_visible(|button| button.border_2().border_color(rgb(TEXT)))
        .child(gpui::svg().path(icon).size(px(24.)).text_color(rgb(TEXT)))
        .on_click(|_, window, _| window.toggle_fullscreen());
    let input = super::super::view::input(
        Field::Search,
        "search-query",
        tr(cx, "compose_search_placeholder", "Search movies, shows..."),
        a,
        cx,
    )
    .flex_1()
    .max_w_full()
    .h(px(56.))
    .py(px(if a.fields.focus == Some(Field::Search) {
        14.
    } else {
        15.
    }))
    .when(filled, |input| input.pr(px(48.)))
    .rounded(px(16.))
    .bg(rgb(palette.background_card.to_rgb_u32()))
    .when(a.fields.focus == Some(Field::Search), |input| {
        input
            .border_2()
            .border_color(rgb(palette.focus_ring.to_rgb_u32()))
    });
    let clear = filled.then(|| {
        let label = tr(cx, "compose_search_clear", "Clear search");
        icon_button("clear-query", label.into(), "nav-close")
            .reach(cx)
            .absolute()
            .right_0()
            .top(px(2.))
            .focus_visible(|s| s.border_2().border_color(rgb(palette.focus_ring.to_rgb_u32())))
            .on_click(cx.listener(|v, _, _, cx| {
                v.app().fields.search.clear();
                v.app().fields.focus_on(Field::Search);
                v.on_query_edit(cx)
            }))
    });
    div()
        .flex_none()
        .flex()
        .flex_col()
        .pt(px(if side { 10. } else { 0. }))
        .pb(px(14.))
        .child(
            div()
                .flex()
                .items_end()
                .justify_between()
                .px(px(16.))
                .pb(px(4.))
                .child(title(a, cx))
                .child(fullscreen),
        )
        .child(
            div()
                .relative()
                .mt(px(6.))
                .mx(px(16.))
                .flex()
                .items_center()
                .child(input)
                .children(clear),
        )
}

fn results(a: &Desktop, width: f32, cx: &Context<Player>) -> Div {
    let search = &a.discovery.search;
    let pad = home::padding(width);
    const GAP: f32 = 12.;
    let mut list = div().flex().flex_col().gap(px(GAP));
    let waiting = search.asked.as_deref() != Some(a.fields.search.trim());
    if waiting || (!search.finds() && search.completion.is_none()) {
        for _ in 0..2 {
            list = list.child(home::skeleton_row(a, width, pad, cx));
        }
        return list;
    }
    if !search.loading {
        a.home.skeleton_since.set(None);
    }
    if let Some(outcome) = search.completion.filter(|_| !search.finds()) {
        return list.child(div().px(px(pad)).child(outcome_card(outcome, a, cx)));
    }
    let room = poster_shelf::Room {
        width,
        pad,
        scrolls: &search.shelves,
        page: &a.search_scroll,
    };
    let own = search.rows.iter().flatten().map(|rail| {
        let kind = kind_label(&rail.catalog.entry.kind, cx);
        (rail, format!("{} • {kind}", rail.catalog.entry.name))
    });
    let servers = search.servers.iter();
    let servers = servers.map(|rail| (rail, rail.catalog.entry.name.clone()));
    #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
    let first = search.rows.iter().flatten().count();
    let ahead = a.spatial.page_ahead();
    let mut walk = search
        .heights
        .walk(&a.search_scroll, ahead, poster_shelf::measures(a), GAP);
    for (n, (rail, title)) in own.chain(servers).enumerate() {
        let row = walk.row((Arc::as_ptr(rail) as usize, usize::MAX), || {
            Some(poster_shelf::found(rail, n, title, room, a, cx))
        });
        #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
        let row = if n == first {
            let look = poster_shelf::look(a);
            let mark = move |bounds: gpui::Bounds<gpui::Pixels>, _: (), _: &mut Window, _: &mut gpui::App| {
                SEARCH_RESULT.set(Some(gpui::Bounds::new(
                    bounds.origin + gpui::point(px(pad), px(42.)),
                    gpui::size(px(look.width), px(look.height)),
                )))
            };
            row.map(|row| row.child(gpui::canvas(|_, _, _| (), mark).absolute().inset_0()))
        } else {
            row
        };
        list = list.children(row);
    }
    if search.loading {
        list = list.child(home::skeleton_row(a, width, pad, cx));
    }
    list
}

/// `width` is the page's, beside the sidebar.
pub(in crate::desktop) fn search_view(a: &Desktop, width: f32, window: &Window, cx: &Context<Player>) -> Div {
    let scroll = &a.search_scroll;
    // Who moves with the keyboard goes on from the tab instead.
    if a.discovery.opened.replace(false) && !window.last_input_was_keyboard() {
        cx.spawn(async move |this, cx| {
            let _ = this.update(cx, |v, cx| {
                if matches!(v.app().page, Page::Section(Section::Search)) {
                    v.app().fields.focus_on(Field::Search);
                    cx.notify();
                }
            });
        })
        .detach();
    }
    let mut list = div().flex().flex_col().gap(px(12.)).pt(px(12.)).pb(px(18.));
    if a.fields.search.trim().is_empty() {
        let typing = a.fields.focus == Some(Field::Search);
        if typing && !a.searches.is_empty() {
            list = list.child(recent(a, cx));
        }
        list = list.child(discover::view(a, width, cx));
    } else {
        list = list.child(results(a, width, cx));
    }
    let player = cx.weak_entity();
    let mover = a.page_mover.area(scroll, gpui::Axis::Vertical, move |_, cx| {
        let _ = player.update(cx, |v, cx| {
            v.app().hold = None;
            v.app().preview.clear();
            cx.notify();
        });
    });
    let content = div()
        .id("search-page")
        .size_full()
        .overflow_y_scroll()
        .restrict_scroll_to_axis()
        .track_scroll(scroll)
        .on_scroll(cx.listener(|v, event, _, cx| {
            let a = v.app();
            a.discovery.search.shelves.observe_page_scroll(event);
            // A menu belongs to where its button was.
            a.dropdown.close();
            cx.notify();
        }))
        .child(list);
    div()
        .h_full()
        .flex()
        .flex_col()
        .child(header(a, window, cx))
        .child(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(mover)
                .child(content)
                .child(scrollbar::vertical(
                    "search-bar",
                    scroll,
                    scrollbar::Tone::themed(a),
                )),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_search_that_found_nothing_says_whether_it_was_answered() {
        assert_eq!(complete(true, 3), SearchCompletion::Results);
        assert_eq!(complete(false, 0), SearchCompletion::Empty);
        assert_eq!(complete(false, 1), SearchCompletion::Failed);
    }

    #[test]
    fn a_new_search_lets_the_last_one_go() {
        let mut search = Search::default();
        search.asked = Some("owl".into());
        search.rows.push(None);
        search.loading = true;
        let run = search.run;
        search.clear();
        assert!(search.run > run && !search.loading && search.asked.is_none());
        assert!(!search.finds());
    }
}
