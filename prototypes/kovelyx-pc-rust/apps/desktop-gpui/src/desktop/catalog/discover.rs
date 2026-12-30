//! Discover, under the search field (`SearchDiscoverContent`): one catalog by type, name and genre,
//! whose next titles load as the page nears its end.
use super::{
    search::{kind_label, no_sources},
    *,
};
use crate::desktop::dropdown::{Dropdown, chip};
use crate::locale::tr;
use crate::locale_format::{Arg, text};
use crate::services::{addon_manifests::Installed, search::Source};
use gpui::{FontWeight, rgb};
use std::rc::Rc;

const SCALE: f32 = 1.08;
/// The next page loads when at most this many rows are below the window.
const ROWS_LEFT: usize = 3;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Nothing {
    NoAddons,
    NoCatalogs,
    NoResults,
    Failed,
}

/// The chosen catalog and its titles, which stay while other pages are open.
#[derive(Default)]
pub(super) struct Discover {
    pub(super) sources: Vec<Source>,
    /// What the sources were listed for.
    listed: Option<String>,
    pub(super) selected: Option<String>,
    pub(super) kind: Option<String>,
    pub(super) genre: Option<String>,
    result: Option<Arc<Rail>>,
    loading: bool,
    nothing: Option<Nothing>,
    duplicates: u8,
    run: u64,
    task: Option<tokio::task::AbortHandle>,
    rows: Rc<poster_grid::Rows>,
}
impl Discover {
    fn stop(&mut self) {
        self.run += 1;
        self.loading = false;
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
    pub(super) fn source(&self) -> Option<&Source> {
        self.sources
            .iter()
            .find(|source| Some(&source.key) == self.selected.as_ref())
    }
    fn select(&mut self, source: &Source, genre: Option<String>) {
        self.selected = Some(source.key.clone());
        self.kind = Some(source.kind.clone());
        self.genre = resolve_genre(&source.catalog, genre);
    }
    /// The types in the order their first catalogs have.
    pub(super) fn kinds(&self) -> Vec<&str> {
        let mut kinds: Vec<&str> = Vec::new();
        for source in &self.sources {
            if !kinds.contains(&source.kind.as_str()) {
                kinds.push(&source.kind);
            }
        }
        kinds
    }
    #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
    pub(super) fn settled(&self) -> bool {
        !self.loading && self.result.is_some()
    }
}
impl Drop for Discover {
    fn drop(&mut self) {
        self.stop();
    }
}

/// `DiscoverCatalogOption.resolveGenreSelection`.
fn resolve_genre(catalog: &Catalog, wanted: Option<String>) -> Option<String> {
    let genre = catalog.entry.extra("genre")?;
    let known = wanted.filter(|wanted| genre.options.contains(wanted));
    known.or_else(|| {
        genre
            .is_required
            .then(|| genre.options.first().cloned())
            .flatten()
    })
}

/// `resolveDiscoverCatalog`: the saved choice, then the one on screen, then the first.
fn resolve<'a>(sources: &'a [Source], saved: Option<&str>, shown: Option<&str>) -> Option<&'a Source> {
    let find = |key: Option<&str>| sources.iter().find(|source| Some(source.key.as_str()) == key);
    find(saved).or_else(|| find(shown)).or_else(|| sources.first())
}

impl Player {
    /// `refreshDiscover`: the same sources keep what is on screen unless it is `forced`.
    pub(in crate::desktop) fn refresh_discover(&mut self, forced: bool, cx: &mut Context<Self>) {
        let Some(data) = self.app().data.clone() else {
            return;
        };
        let read = rt().spawn(async move {
            let sources = data.discover_sources()?;
            let hidden = data.native_home_settings()?.hide_unreleased_content;
            let mut listed = hidden.to_string();
            for source in &sources {
                // An addon can change its genres and its name.
                let entry = &source.catalog.entry;
                listed.push_str(&format!(
                    "|{}{}{}{}{:?}{:?}",
                    source.key,
                    source.catalog.manifest.transport_url,
                    source.provider,
                    entry.name,
                    entry.extra,
                    entry.extra_required
                ));
            }
            let installed = data.installed_addons()?;
            if sources.is_empty() {
                listed.push_str(&format!("{installed:?}"));
            }
            Result::Ok((sources, listed, data.discover_choice()?, installed))
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok((sources, listed, saved, installed))) = read.await else {
                return;
            };
            let _ = this.update(cx, |v, cx| {
                let Some(a) = v.desktop.as_mut() else { return };
                let discover = &mut a.discovery.discover;
                if !forced && discover.listed.as_ref() == Some(&listed) {
                    return;
                }
                cx.notify();
                discover.stop();
                discover.listed = Some(listed);
                discover.sources = sources;
                discover.result = None;
                discover.nothing = None;
                let shown = discover.selected.clone();
                let Some(source) = resolve(&discover.sources, saved.as_deref(), shown.as_deref()).cloned()
                else {
                    discover.selected = None;
                    discover.kind = None;
                    discover.genre = None;
                    discover.nothing = match installed {
                        Installed::Ready => Some(Nothing::NoCatalogs),
                        Installed::Nothing => Some(Nothing::NoAddons),
                        Installed::Unreachable => Some(Nothing::Failed),
                        Installed::Reading => None,
                    };
                    return;
                };
                let genre = discover.genre.clone();
                discover.select(&source, genre);
                v.load_discover(false, cx);
            });
        })
        .detach();
    }

    /// The user chose a catalog, which is the one shown from now on.
    pub(super) fn choose_discover(&mut self, key: &str, cx: &mut Context<Self>) {
        let a = self.app();
        let discover = &mut a.discovery.discover;
        let Some(source) = discover.sources.iter().find(|source| source.key == key).cloned() else {
            return;
        };
        if discover.selected.as_ref() == Some(&source.key) {
            return;
        }
        discover.select(&source, None);
        if let Some(data) = a.data.clone() {
            rt().spawn(async move { data.choose_discover(&source.key) });
        }
        self.load_discover(false, cx);
    }

    pub(super) fn choose_discover_kind(&mut self, kind: &str, cx: &mut Context<Self>) {
        let discover = &self.app().discovery.discover;
        let first = discover.sources.iter().find(|source| source.kind == kind);
        if let Some(key) = first.map(|source| source.key.clone()) {
            self.choose_discover(&key, cx);
        }
    }

    pub(super) fn choose_discover_genre(&mut self, genre: Option<String>, cx: &mut Context<Self>) {
        let discover = &mut self.app().discovery.discover;
        let Some(source) = discover.source() else { return };
        let genre = resolve_genre(&source.catalog, genre);
        if genre != discover.genre {
            discover.genre = genre;
            self.load_discover(false, cx);
        }
    }

    /// `loadDiscoverFeed`: the first titles of the choice, or the ones after those on screen.
    fn load_discover(&mut self, more: bool, cx: &mut Context<Self>) {
        let a = self.app();
        let Some(data) = a.data.clone() else { return };
        let discover = &mut a.discovery.discover;
        let Some(catalog) = discover.source().map(|source| source.catalog.clone()) else {
            return;
        };
        let old = discover.result.clone().filter(|_| more);
        if more && (discover.loading || old.as_ref().is_none_or(|rail| !rail.more)) {
            return;
        }
        discover.stop();
        if !more {
            discover.result = None;
            discover.duplicates = 0;
            discover.rows = Default::default();
        }
        discover.nothing = None;
        discover.loading = true;
        let run = discover.run;
        let genre = discover.genre.clone();
        let skip = old.as_ref().map_or(0, |rail| rail.skip);
        let work = rt().spawn(async move {
            let page = data.discover_page(catalog, genre, skip).await?;
            let Some(old) = old else {
                return Result::Ok((page, true));
            };
            let mut all = Arc::unwrap_or_clone(old);
            let before = all.items.len();
            all.append(page);
            let grew = all.items.len() > before;
            Ok((all, grew))
        });
        discover.task = Some(work.abort_handle());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let answer = work.await;
            let _ = this.update(cx, |v, cx| {
                let Some(a) = v.desktop.as_mut() else { return };
                let discover = &mut a.discovery.discover;
                if discover.run != run {
                    return;
                }
                discover.loading = false;
                discover.task = None;
                cx.notify();
                let Ok(Ok((mut rail, grew))) = answer else {
                    discover.nothing = Some(Nothing::Failed);
                    // What is on screen stays, and nothing asks for more of it.
                    if let Some(rail) = discover.result.as_mut() {
                        Arc::make_mut(rail).more = false;
                    }
                    return;
                };
                // Titles that are not out yet may be all of a page.
                let grew = grew && !rail.items.is_empty();
                discover.duplicates = if grew { 0 } else { discover.duplicates + 1 };
                rail.more &= discover.duplicates < 3;
                let next = rail.items.is_empty() && rail.more;
                discover.nothing = (rail.items.is_empty() && !next).then_some(Nothing::NoResults);
                discover.result = Some(Arc::new(rail));
                if next {
                    v.load_discover(true, cx);
                }
            });
        })
        .detach();
    }

    #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
    pub(in crate::desktop) fn discover_genre(&mut self, genre: Option<&str>, cx: &mut Context<Self>) {
        match genre {
            Some(genre) => self.choose_discover_genre(Some(genre.into()), cx),
            None => self.load_discover(true, cx),
        }
    }
}

fn nothing_card(nothing: Nothing, a: &Desktop, cx: &Context<Player>) -> Div {
    let (title, message) = match nothing {
        Nothing::NoAddons => return no_sources(a, cx),
        Nothing::NoCatalogs => (
            tr(cx, "discover_empty_no_catalogs_title", "No discover catalogs"),
            tr(
                cx,
                "discover_empty_no_catalogs_message",
                "Your enabled addons do not provide catalogs that can be shown in Discover.",
            ),
        ),
        Nothing::NoResults => (
            tr(cx, "discover_empty_no_results_title", "No titles found"),
            tr(
                cx,
                "discover_empty_no_results_message",
                "The selected catalog and filters did not return any items.",
            ),
        ),
        Nothing::Failed => (
            tr(cx, "discover_empty_load_failed_title", "Could not load discover"),
            tr(
                cx,
                "discover_empty_load_failed_message",
                "The selected catalog failed to return discover items.",
            ),
        ),
    };
    let missing = network::missing(a, cx).filter(|_| nothing == Nothing::Failed);
    let (title, message) = missing.unwrap_or((title, message));
    let card = state_card::card(title, message, a);
    if nothing != Nothing::Failed {
        return card;
    }
    let again = |v: &mut Player, cx: &mut Context<Player>| {
        v.look_at_network(false, cx);
        v.ask_addons_again();
        v.refresh_discover(true, cx);
    };
    state_card::with_retry(card, "discover-retry", a, cx, again)
}

/// The titles, of which `width` is the room.
fn titles(a: &Desktop, width: f32, cx: &Context<Player>) -> Div {
    let discover = &a.discovery.discover;
    let columns = poster_grid::columns(width, poster_shelf::poster_look(a).width);
    let edge = poster_grid::edge(width, columns);
    let shown = discover.result.as_ref().filter(|rail| !rail.items.is_empty());
    let Some(rail) = shown else {
        if let Some(nothing) = discover.nothing.filter(|_| !discover.loading) {
            return nothing_card(nothing, a, cx);
        }
        return poster_grid::skeleton(2, columns, edge, a, cx);
    };
    if !a.home.feed.loading {
        a.home.skeleton_since.set(None);
    }
    let place = poster_grid::Place {
        id: "discover-grid",
        columns,
        width,
        page: &a.search_scroll,
    };
    let (grid, below) = discover.rows.titles(place, &rail.items, |_| None, a, cx);
    if rail.more && !discover.loading && below <= ROWS_LEFT {
        let player = cx.weak_entity();
        let run = discover.run;
        cx.spawn(async move |_, cx| {
            let _ = player.update(cx, |v, cx| {
                if v.app().discovery.discover.run == run {
                    v.load_discover(true, cx);
                }
            });
        })
        .detach();
    }
    let footer = discover.loading.then(|| {
        div().flex().justify_center().py(px(8.)).child(toast::indicator(
            "discover-more",
            22.,
            Duration::ZERO,
            a,
        ))
    });
    div().flex().flex_col().gap(px(12.)).child(grid).children(footer)
}

/// The three chips over the titles: what kind, which of its catalogs and the genre.
fn choices(a: &Desktop, cx: &Context<Player>) -> gpui::Stateful<Div> {
    let discover = &a.discovery.discover;
    let source = discover.source();
    let kinds: Vec<String> = discover.kinds().into_iter().map(str::to_owned).collect();
    let kind = discover.kind.as_deref();
    let kind_chip = Dropdown {
        id: "discover-kind",
        name: tr(cx, "discover_select_type", "Select Type"),
        label: kind.map_or_else(
            || tr(cx, "discover_type", "Type").into(),
            |kind| kind_label(kind, cx),
        ),
        options: kinds
            .iter()
            .map(|one| (kind_label(one, cx), kind == Some(one)))
            .collect(),
        enabled: !kinds.is_empty(),
        fill: false,
    };
    let sources: Vec<_> = discover
        .sources
        .iter()
        .filter(|source| Some(source.kind.as_str()) == kind)
        .map(|source| (source.key.clone(), source.catalog.entry.name.clone()))
        .collect();
    let catalog_chip = Dropdown {
        id: "discover-catalog",
        name: tr(cx, "discover_select_catalog", "Select Catalog"),
        label: source.map_or_else(
            || tr(cx, "discover_catalog", "Catalog").into(),
            |source| source.catalog.entry.name.clone(),
        ),
        options: sources
            .iter()
            .map(|(key, name)| (name.clone(), discover.selected.as_ref() == Some(key)))
            .collect(),
        enabled: !sources.is_empty(),
        fill: false,
    };
    let mut genres: Vec<Option<String>> = Vec::new();
    if let Some(extra) = source.and_then(|source| source.catalog.entry.extra("genre")) {
        genres.extend((!extra.is_required).then_some(None));
        genres.extend(extra.options.iter().cloned().map(Some));
    }
    let named = |genre: &Option<String>| {
        let every = || tr(cx, "discover_all_genres", "All Genres").into();
        genre.clone().unwrap_or_else(every)
    };
    let genre_chip = Dropdown {
        id: "discover-genre",
        name: tr(cx, "discover_select_genre", "Select Genre"),
        label: named(&discover.genre),
        options: genres
            .iter()
            .map(|genre| (named(genre), *genre == discover.genre))
            .collect(),
        enabled: !genres.is_empty(),
        fill: false,
    };
    let sources: Vec<String> = sources.into_iter().map(|(key, _)| key).collect();
    div()
        .id("discover-filters")
        .w_full()
        .flex()
        .gap(px(8.))
        .px(px(16.))
        .overflow_x_scroll()
        .steer(gpui::Axis::Horizontal, cx)
        .restrict_scroll_to_axis()
        .child(chip(kind_chip, a, cx, move |v, n, cx| {
            v.choose_discover_kind(&kinds[n], cx)
        }))
        .child(chip(catalog_chip, a, cx, move |v, n, cx| {
            v.choose_discover(&sources[n], cx)
        }))
        .child(chip(genre_chip, a, cx, move |v, n, cx| {
            v.choose_discover_genre(genres[n].clone(), cx)
        }))
}

pub(super) fn view(a: &Desktop, width: f32, cx: &Context<Player>) -> Div {
    let discover = &a.discovery.discover;
    let source = discover.source();
    let kind = discover.kind.as_deref().map(|kind| kind_label(kind, cx));
    let context = source.zip(kind).map(|(source, kind)| {
        let args = [source.provider.as_str(), &kind].map(Arg::Text);
        div()
            .px(px(16.))
            .lines(14. * SCALE, 20. * SCALE)
            .font_weight(FontWeight::MEDIUM)
            .text_color(rgb(0x969ca3))
            .child(text(cx, "discover_catalog_context", "%1$s • %2$s", &args))
    });
    div()
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(
            div()
                .px(px(16.))
                .lines(36. * SCALE, 44. * SCALE)
                .text_color(rgb(0xf5f7f8))
                .child(tr(cx, "compose_search_discover_title", "Discover")),
        )
        .child(choices(a, cx))
        .children(context)
        .child(div().px(px(16.)).child(titles(a, width, cx)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(id: &str, kind: &str, genre: Option<bool>) -> Source {
        let extra = genre.map(|required| {
            serde_json::json!([{"name": "genre", "isRequired": required, "options": ["Drama", "Comedy"]}])
        });
        let raw = serde_json::json!({
            "id": "a", "name": "Addon", "version": "1.0.0", "resources": ["catalog"], "types": [kind],
            "catalogs": [{"type": kind, "id": id, "name": id, "extra": extra.unwrap_or_default()}],
        });
        let manifest =
            nuvio_addons::parse_manifest("http://127.0.0.1:9/manifest.json", &raw.to_string()).unwrap();
        let entry = manifest.catalogs[0].clone();
        Source {
            key: format!("a:{kind}:{id}"),
            kind: kind.into(),
            provider: "Addon".into(),
            catalog: Catalog {
                manifest: manifest.into(),
                entry,
            },
        }
    }

    #[test]
    fn the_saved_catalog_comes_before_the_one_on_screen() {
        let sources = [
            source("one", "movie", None),
            source("two", "series", None),
            source("three", "movie", None),
        ];
        let key = |saved, shown| resolve(&sources, saved, shown).unwrap().catalog.entry.id.clone();
        assert_eq!(key(Some("a:series:two"), Some("a:movie:three")), "two");
        assert_eq!(key(Some("gone"), Some("a:movie:three")), "three");
        assert_eq!(key(None, None), "one");
        assert!(resolve(&[], Some("gone"), None).is_none());
        let mut discover = Discover::default();
        discover.sources.extend(sources);
        assert_eq!(discover.kinds(), ["movie", "series"]);
    }

    #[test]
    fn a_genre_is_one_the_catalog_has() {
        let required = source("one", "movie", Some(true)).catalog;
        let optional = source("one", "movie", Some(false)).catalog;
        let comedy = || Some("Comedy".to_owned());
        assert_eq!(resolve_genre(&required, comedy()), comedy());
        assert_eq!(resolve_genre(&required, None).as_deref(), Some("Drama"));
        assert_eq!(resolve_genre(&optional, Some("Gone".into())), None);
        assert_eq!(
            resolve_genre(&source("one", "movie", None).catalog, comedy()),
            None
        );
    }
}
