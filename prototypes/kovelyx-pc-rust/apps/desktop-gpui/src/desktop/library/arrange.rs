//! How the saved titles are sorted and which ones the filters leave (`LibraryDisplaySettings.kt`).
use crate::services::tracking::library::{LibrarySourceMode, Shelves};
use nuvio_core::library::LibraryItem;
use std::{
    cmp::Reverse,
    collections::{BTreeMap, HashMap, HashSet},
};

/// `LOCAL_LIBRARY_ALL_KEY`: every title of Nuvio's own library.
pub(super) const EVERY: &str = "local:all";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Sort {
    #[default]
    Service,
    AddedLast,
    AddedFirst,
    ReleasedLast,
    ReleasedFirst,
    Title,
    TitleBack,
}
impl Sort {
    const ALL: [Self; 7] = [
        Self::Service,
        Self::AddedLast,
        Self::AddedFirst,
        Self::ReleasedLast,
        Self::ReleasedFirst,
        Self::Title,
        Self::TitleBack,
    ];
    /// The name it is saved under.
    pub(super) fn key(self) -> &'static str {
        match self {
            Self::Service => "DEFAULT",
            Self::AddedLast => "ADDED_DESC",
            Self::AddedFirst => "ADDED_ASC",
            Self::ReleasedLast => "RELEASED_DESC",
            Self::ReleasedFirst => "RELEASED_ASC",
            Self::Title => "TITLE_ASC",
            Self::TitleBack => "TITLE_DESC",
        }
    }
    pub(super) fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|sort| sort.key() == key)
    }
    pub(super) fn label(self, cx: &gpui::App) -> &'static str {
        let (key, english) = match self {
            Self::Service => ("library_sort_provider_order", "Tracker Order"),
            Self::AddedLast => ("library_sort_added_desc", "Recently Added"),
            Self::AddedFirst => ("library_sort_added_asc", "Oldest Added"),
            Self::ReleasedLast => ("library_sort_released_desc", "Recently Released"),
            Self::ReleasedFirst => ("library_sort_released_asc", "Oldest Released"),
            Self::Title => ("library_sort_title_asc", "Title A–Z"),
            Self::TitleBack => ("library_sort_title_desc", "Title Z–A"),
        };
        crate::locale::tr(cx, key, english)
    }
    fn by_release(self) -> bool {
        matches!(self, Self::ReleasedLast | Self::ReleasedFirst)
    }
    /// `availableLibrarySortOptions`.
    pub(super) fn offered(source: LibrarySourceMode) -> Vec<Self> {
        let offers = |sort: &Self| match source {
            LibrarySourceMode::MdbList => true,
            LibrarySourceMode::Local => *sort != Self::Service && !sort.by_release(),
            _ => !sort.by_release(),
        };
        Self::ALL.into_iter().filter(offers).collect()
    }
    /// `effectiveLibrarySortOption`: another one than chosen when the source does not offer that.
    pub(super) fn on(self, source: LibrarySourceMode) -> Self {
        if Self::offered(source).contains(&self) {
            self
        } else if source == LibrarySourceMode::Local {
            Self::AddedLast
        } else {
            Self::Service
        }
    }
    /// Whether MDBList knows this order better than the titles do.
    pub(super) fn asks_service(self, source: LibrarySourceMode) -> bool {
        let known = !matches!(self, Self::Service | Self::Title | Self::TitleBack);
        source == LibrarySourceMode::MdbList && known
    }
}

/// The place of each title in a list, by [`item_key`].
pub(super) type Places = HashMap<String, usize>;
pub(super) fn places(keys: Vec<String>) -> Places {
    keys.into_iter().enumerate().map(|(n, key)| (key, n)).collect()
}

/// `libraryDisplayItemKey`.
pub(super) fn item_key(item: &LibraryItem) -> String {
    format!("{}:{}", item.kind.trim().to_lowercase(), item.id.trim())
}

/// The name in small letters; the title itself when it has none.
fn name_key(item: &LibraryItem) -> String {
    let name = if item.name.trim().is_empty() {
        &item.id
    } else {
        &item.name
    };
    name.to_lowercase()
}
/// The same without the article it begins with.
fn title_key(name: &str) -> &str {
    let name = name.trim();
    ["the", "an", "a"]
        .iter()
        .find_map(|article| {
            let rest = name.strip_prefix(article)?;
            rest.starts_with(char::is_whitespace).then(|| rest.trim_start())
        })
        .unwrap_or(name)
}
/// The first four digits in a row.
fn year(item: &LibraryItem) -> Option<&str> {
    let raw = item.release_info.as_deref()?;
    let at = raw
        .as_bytes()
        .windows(4)
        .position(|four| four.iter().all(u8::is_ascii_digit))?;
    Some(&raw[at..at + 4])
}

/// `sortLibraryItems`. `list` is the one the titles are shown in, and `order` how the service
/// itself would sort it.
pub(super) fn sorted(
    items: impl Iterator<Item = LibraryItem>,
    sort: Sort,
    list: Option<&str>,
    order: Option<&Places>,
) -> Vec<LibraryItem> {
    struct Row {
        name: String,
        year: Option<u32>,
        place: usize,
        item: LibraryItem,
    }
    let ranked = |item: &LibraryItem| {
        let own = list.and_then(|list| item.list_ranks.get(list).copied());
        own.or(item.trakt_rank)
            .map_or(usize::MAX, |rank| rank.max(0) as usize)
    };
    let mut rows: Vec<Row> = items
        .map(|item| Row {
            name: name_key(&item),
            year: year(&item).and_then(|year| year.parse().ok()),
            place: match order {
                Some(order) => order.get(&item_key(&item)).copied().unwrap_or(usize::MAX),
                None => ranked(&item),
            },
            item,
        })
        .collect();
    let by_name = |a: &Row, b: &Row| a.name.cmp(&b.name).then_with(|| a.item.id.cmp(&b.item.id));
    let by_year = |a: &Row, b: &Row, last: bool| match (a.year, b.year) {
        (Some(a), Some(b)) if last => b.cmp(&a),
        (Some(a), Some(b)) => a.cmp(&b),
        // What has no year comes last either way.
        (a, b) => b.is_some().cmp(&a.is_some()),
    };
    let asks = !matches!(sort, Sort::Service | Sort::Title | Sort::TitleBack);
    let added = |row: &Row| row.item.saved_at_epoch_ms;
    rows.sort_by(|a, b| {
        if order.is_some() && asks {
            return a.place.cmp(&b.place).then_with(|| a.item.id.cmp(&b.item.id));
        }
        match sort {
            Sort::Service => a
                .place
                .cmp(&b.place)
                .then_with(|| added(b).cmp(&added(a)))
                .then_with(|| by_name(a, b)),
            Sort::AddedLast => added(b).cmp(&added(a)).then_with(|| by_name(a, b)),
            Sort::AddedFirst => added(a).cmp(&added(b)).then_with(|| by_name(a, b)),
            Sort::ReleasedLast => by_year(a, b, true).then_with(|| by_name(a, b)),
            Sort::ReleasedFirst => by_year(a, b, false).then_with(|| by_name(a, b)),
            Sort::Title => title_key(&a.name)
                .cmp(title_key(&b.name))
                .then_with(|| a.item.id.cmp(&b.item.id)),
            Sort::TitleBack => title_key(&b.name)
                .cmp(title_key(&a.name))
                .then_with(|| a.item.id.cmp(&b.item.id)),
        }
    });
    rows.into_iter().map(|row| row.item).collect()
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Watched {
    #[default]
    All,
    Seen,
    Unseen,
}
impl Watched {
    pub(super) const ALL: [Self; 3] = [Self::All, Self::Seen, Self::Unseen];
    pub(super) fn label(self, cx: &gpui::App) -> &'static str {
        let (key, english) = match self {
            Self::All => ("library_watched_filter_all", "All"),
            Self::Seen => ("library_watched_filter_watched", "Watched"),
            Self::Unseen => ("library_watched_filter_unwatched", "Unwatched"),
        };
        crate::locale::tr(cx, key, english)
    }
}

/// What the grid leaves out. A choice that nothing answers any more is ignored, not forgotten.
#[derive(Clone, Default)]
pub(super) struct Filters {
    pub(super) list: Option<String>,
    pub(super) kind: Option<String>,
    pub(super) genre: Option<String>,
    pub(super) year: Option<String>,
    pub(super) watched: Watched,
}

/// `LibraryVerticalProjection`.
#[derive(Default)]
pub(super) struct Grid {
    /// The key and the service's name of each list to choose from.
    pub(super) lists: Vec<(String, String)>,
    pub(super) list: Option<String>,
    /// With how many titles each option would leave.
    pub(super) kinds: Vec<(String, usize)>,
    pub(super) of_any_kind: usize,
    pub(super) kind: Option<String>,
    pub(super) genres: Vec<(String, usize)>,
    pub(super) genre: Option<String>,
    pub(super) years: Vec<(String, usize)>,
    pub(super) year: Option<String>,
    pub(super) items: Vec<LibraryItem>,
}

/// `libraryItemCategory`: what the service calls the title, like anime, or its type.
fn category(item: &LibraryItem) -> String {
    let own = item.media_category.as_deref();
    own.unwrap_or(&item.kind).trim().to_lowercase()
}
fn has_genre(item: &LibraryItem, genre: &str) -> bool {
    let wanted = genre.to_lowercase();
    item.genres.iter().any(|own| own.trim().to_lowercase() == wanted)
}

/// `buildLibraryVerticalProjection`.
pub(super) fn grid(
    shelves: &Shelves,
    filters: &Filters,
    sort: Sort,
    orders: &HashMap<String, Places>,
    seen: impl Fn(&LibraryItem) -> bool,
) -> Grid {
    let local = shelves.source == LibrarySourceMode::Local;
    let wanted = filters.list.as_deref();
    let chosen = shelves
        .lists
        .iter()
        .find(|list| Some(list.key.as_str()) == wanted);
    let chosen = chosen.or_else(|| shelves.lists.first().filter(|_| !local));
    let mut known = HashSet::new();
    let titles: Vec<&LibraryItem> = match chosen {
        Some(list) => list.items.iter().collect(),
        None => shelves.lists.iter().flat_map(|list| &list.items).collect(),
    };
    let titles: Vec<&LibraryItem> = titles
        .into_iter()
        .filter(|item| known.insert(item_key(item)))
        .collect();

    let mut kinds: Vec<String> = titles.iter().map(|item| category(item)).collect();
    let rank = |kind: &str| {
        let first = ["movie", "series", "tv", "show", "anime"];
        first.iter().position(|one| *one == kind).unwrap_or(first.len())
    };
    kinds.retain(|kind| !kind.is_empty());
    kinds.sort_by(|a, b| rank(a).cmp(&rank(b)).then_with(|| a.cmp(b)));
    kinds.dedup();
    let kind = filters.kind.as_deref().map(|kind| kind.trim().to_lowercase());
    let kind = kind.filter(|kind| kinds.contains(kind));
    let of_kind: Vec<&LibraryItem> = titles
        .iter()
        .copied()
        .filter(|item| kind.as_ref().is_none_or(|kind| category(item) == *kind))
        .collect();
    let genre = filters
        .genre
        .clone()
        .filter(|genre| of_kind.iter().any(|item| has_genre(item, genre)));
    let wanted = filters
        .year
        .clone()
        .filter(|wanted| of_kind.iter().any(|item| year(item) == Some(wanted)));
    let in_genre = |item: &LibraryItem| genre.as_ref().is_none_or(|genre| has_genre(item, genre));
    let in_year = |item: &LibraryItem| wanted.is_none() || year(item) == wanted.as_deref();

    let mut genres: BTreeMap<(String, String), usize> = BTreeMap::new();
    for item in of_kind.iter().filter(|item| in_year(item)) {
        for own in item
            .genres
            .iter()
            .map(|own| own.trim())
            .filter(|own| !own.is_empty())
        {
            *genres.entry((own.to_lowercase(), own.to_owned())).or_default() += 1;
        }
    }
    let mut years: BTreeMap<Reverse<String>, usize> = BTreeMap::new();
    for item in of_kind.iter().filter(|item| in_genre(item)) {
        if let Some(year) = year(item) {
            *years.entry(Reverse(year.to_owned())).or_default() += 1;
        }
    }
    let mut of_each: HashMap<String, usize> = HashMap::new();
    let mut of_any_kind = 0;
    for item in titles.iter().filter(|item| in_genre(item) && in_year(item)) {
        *of_each.entry(category(item)).or_default() += 1;
        of_any_kind += 1;
    }
    let shown = of_kind.into_iter().filter(|item| {
        let watched = match filters.watched {
            Watched::All => true,
            Watched::Seen => seen(item),
            Watched::Unseen => !seen(item),
        };
        in_genre(item) && in_year(item) && watched
    });
    let list = chosen.map(|list| list.key.as_str());
    let order = list.and_then(|list| orders.get(list));
    let items = sorted(shown.cloned(), sort, list, order);
    let every = local.then(|| (EVERY.to_owned(), String::new()));
    let lists = shelves
        .lists
        .iter()
        .map(|list| (list.key.clone(), list.title.clone()));
    let named = |kind: String| {
        let count = of_each.get(&kind).copied().unwrap_or_default();
        (kind, count)
    };
    Grid {
        lists: every.into_iter().chain(lists).collect(),
        list: list.or(local.then_some(EVERY)).map(str::to_owned),
        kinds: kinds.into_iter().map(named).collect(),
        of_any_kind,
        kind,
        genres: genres.into_iter().map(|((_, own), count)| (own, count)).collect(),
        years: years.into_iter().map(|(year, count)| (year.0, count)).collect(),
        genre: genre.clone(),
        year: wanted.clone(),
        items,
    }
}

/// The lists whose order the service is asked for: every shelf, or the one the grid shows.
pub(super) fn asked_lists(shelves: &Shelves, vertical: bool, chosen: Option<&str>) -> Vec<String> {
    let mut keys = shelves.lists.iter().map(|list| list.key.clone());
    if !vertical {
        return keys.collect();
    }
    let chosen = shelves
        .lists
        .iter()
        .find(|list| Some(list.key.as_str()) == chosen);
    let chosen = chosen.map(|list| list.key.clone()).or_else(|| keys.next());
    chosen.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::tracking::library::List;

    fn item(id: &str, name: &str, added: i64, released: &str) -> LibraryItem {
        LibraryItem {
            id: id.into(),
            kind: "movie".into(),
            name: name.into(),
            saved_at_epoch_ms: added,
            release_info: Some(released.into()).filter(|raw: &String| !raw.is_empty()),
            ..LibraryItem::default()
        }
    }
    fn ids(items: &[LibraryItem]) -> Vec<&str> {
        items.iter().map(|item| item.id.as_str()).collect()
    }
    fn library() -> Vec<LibraryItem> {
        vec![
            item("b", "The Birch", 3, "2001-04-02"),
            item("a", "an Acorn", 1, ""),
            item("c", "Cedar", 2, "around 1999"),
        ]
    }

    #[test]
    fn titles_are_sorted_without_their_article_and_without_a_year_last() {
        let by = |sort| {
            let rows = sorted(library().into_iter(), sort, None, None);
            ids(&rows).join("")
        };
        assert_eq!(by(Sort::Title), "abc");
        assert_eq!(by(Sort::TitleBack), "cba");
        assert_eq!(by(Sort::AddedLast), "bca");
        assert_eq!(by(Sort::AddedFirst), "acb");
        assert_eq!(by(Sort::ReleasedLast), "bca");
        assert_eq!(by(Sort::ReleasedFirst), "cba");
        assert_eq!(title_key("another day"), "another day");
    }

    #[test]
    fn a_service_ranks_its_own_lists() {
        let mut titles = library();
        titles[0].list_ranks.insert("one".into(), 2);
        titles[1].list_ranks.insert("one".into(), 1);
        titles[2].trakt_rank = Some(3);
        let ranked = |list, order| {
            let rows = sorted(titles.clone().into_iter(), Sort::Service, list, order);
            ids(&rows).join("")
        };
        assert_eq!(ranked(Some("one"), None), "abc");
        assert_eq!(ranked(Some("two"), None), "cba");
        let order = places(vec!["movie:c".into(), "movie:a".into()]);
        let rows = sorted(
            titles.clone().into_iter(),
            Sort::AddedLast,
            Some("one"),
            Some(&order),
        );
        assert_eq!(ids(&rows), ["c", "a", "b"]);
    }

    #[test]
    fn each_source_offers_the_orders_it_has() {
        use LibrarySourceMode::*;
        assert_eq!(Sort::offered(Local).len(), 4);
        assert_eq!(Sort::offered(Simkl).len(), 5);
        assert_eq!(Sort::offered(MdbList).len(), 7);
        assert_eq!(Sort::Service.on(Local), Sort::AddedLast);
        assert_eq!(Sort::ReleasedLast.on(Trakt), Sort::Service);
        assert_eq!(Sort::Title.on(Trakt), Sort::Title);
        assert!(Sort::AddedLast.asks_service(MdbList) && !Sort::Title.asks_service(MdbList));
    }

    #[test]
    fn the_filters_count_what_the_others_leave() {
        let mut film = item("f", "Film", 1, "2001");
        film.genres = vec!["Drama".into(), "Noir".into()];
        let mut show = item("s", "Show", 2, "2002");
        (show.kind, show.genres) = ("series".into(), vec!["drama".into()]);
        show.media_category = Some("Anime".into());
        let list = |key: &str, items: Vec<LibraryItem>| List {
            key: key.into(),
            title: key.into(),
            items,
        };
        let mut shelves = Shelves {
            lists: vec![
                list("local:status:watching", vec![film]),
                list("local:status:hold", vec![show]),
            ],
            loaded: true,
            ..Shelves::default()
        };
        let show = |shelves: &Shelves, filters: &Filters| {
            grid(shelves, filters, Sort::Title, &HashMap::new(), |item| {
                item.id == "f"
            })
        };
        let all = show(&shelves, &Filters::default());
        assert_eq!(ids(&all.items), ["f", "s"]);
        assert_eq!((all.list.as_deref(), all.lists.len()), (Some(EVERY), 3));
        assert_eq!(all.kinds, [("movie".into(), 1), ("anime".into(), 1)]);
        assert_eq!(all.years, [("2002".into(), 1), ("2001".into(), 1)]);
        let filters = Filters {
            genre: Some("Drama".into()),
            year: Some("2001".into()),
            kind: Some("gone".into()),
            ..Filters::default()
        };
        let some = show(&shelves, &filters);
        assert_eq!(ids(&some.items), ["f"]);
        assert_eq!((some.kind, some.of_any_kind), (None, 1));
        assert_eq!(some.years.len(), 2);
        let unseen = Filters {
            watched: Watched::Unseen,
            list: Some("local:status:hold".into()),
            ..Filters::default()
        };
        assert_eq!(ids(&show(&shelves, &unseen).items), ["s"]);
        // A service shows one list at a time.
        shelves.source = LibrarySourceMode::Trakt;
        let first = show(&shelves, &Filters::default());
        assert_eq!((ids(&first.items), first.lists.len()), (vec!["f"], 2));
        assert_eq!(asked_lists(&shelves, true, None), ["local:status:watching"]);
        assert_eq!(asked_lists(&shelves, false, None).len(), 2);
    }
}
