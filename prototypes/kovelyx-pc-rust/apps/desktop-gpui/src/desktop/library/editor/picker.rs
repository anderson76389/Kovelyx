//! The page that adds TMDB sources to a folder (`TmdbSourcePickerScreen`): ready-made ones, lists,
//! studios, networks, collections, people, and titles by filters.
use super::{
    parts::{chip, chips, field, labelled, note, option, panel, say, section},
    *,
};
use crate::desktop::Lines;
use crate::services::library::editor::source;
use nuvio_core::collections::{
    TmdbCollectionFilters, TmdbCollectionMediaType as MediaType, TmdbCollectionSourceType as Kind, tmdb_sort,
};
use nuvio_metadata::tmdb::collection_source::{
    TmdbCollectionSearchResult, TmdbCompanySearchResult, parse_tmdb_id, presets,
};

const INPUT: Field = Field::Form(7);
const NAME: Field = Field::Form(8);
/// Where the fields of the filters begin.
const FILTERS: u8 = 11;
const GENRES: usize = 0;

/// The filters in the order of the page: the start of their keys, and what can be picked instead
/// of typing (`TmdbQuickChips`): the title of the choices, and the key and value of each.
struct Filter {
    key: &'static str,
    helper: &'static str,
    quick: Option<(&'static str, &'static [(&'static str, &'static str)])>,
}
const fn filter(key: &'static str, helper: &'static str) -> Filter {
    Filter {
        key,
        helper,
        quick: None,
    }
}
const COUNT: usize = 18;
const FILTER: [Filter; COUNT] = [
    filter("genres", "genres"),
    filter("without_genres", "without_genres"),
    filter("date_from", "date"),
    filter("date_to", "date"),
    filter("rating_min", "rating"),
    filter("rating_max", "rating"),
    filter("votes_min", "votes"),
    Filter {
        quick: Some((
            "languages",
            &[
                ("language_english", "en"),
                ("language_korean", "ko"),
                ("language_japanese", "ja"),
                ("language_hindi", "hi"),
                ("language_spanish", "es"),
            ],
        )),
        ..filter("language", "language")
    },
    Filter {
        quick: Some((
            "countries",
            &[
                ("country_us", "US"),
                ("country_korea", "KR"),
                ("country_japan", "JP"),
                ("country_india", "IN"),
                ("country_uk", "GB"),
            ],
        )),
        ..filter("country", "country")
    },
    Filter {
        quick: Some((
            "keywords",
            &[
                ("keyword_superhero", "9715"),
                ("keyword_based_on_novel", "818"),
                ("keyword_time_travel", "4379"),
                ("keyword_space", "9882"),
            ],
        )),
        ..filter("keywords", "keywords")
    },
    filter("without_keywords", "without_keywords"),
    Filter {
        quick: Some((
            "studios",
            &[
                ("studio_marvel", "420"),
                ("studio_disney", "2"),
                ("studio_pixar", "3"),
                ("studio_lucasfilm", "1"),
                ("studio_warner", "174"),
            ],
        )),
        ..filter("companies", "companies")
    },
    filter("without_companies", "without_companies"),
    Filter {
        quick: Some((
            "networks",
            &[
                ("network_netflix", "213"),
                ("network_hbo", "49"),
                ("network_disney_plus", "2739"),
                ("network_prime_video", "1024"),
                ("network_hulu", "453"),
            ],
        )),
        ..filter("networks", "networks")
    },
    filter("year", "year"),
    Filter {
        quick: Some((
            "watch_providers",
            &[
                ("watch_provider_netflix", "8"),
                ("watch_provider_prime", "119"),
                ("watch_provider_disney", "337"),
                ("watch_provider_apple", "350"),
                ("watch_provider_hulu", "15"),
            ],
        )),
        ..filter("watch_providers", "watch_providers")
    },
    filter("without_watch_providers", "without_watch_providers"),
    Filter {
        quick: Some((
            "watch_regions",
            &[
                ("country_us", "US"),
                ("country_uk", "GB"),
                ("country_ca", "CA"),
                ("country_au", "AU"),
                ("country_de", "DE"),
            ],
        )),
        ..filter("watch_region", "watch_region")
    },
];
const MOVIE_GENRES: [(&str, &str); 6] = [
    ("genre_action", "28"),
    ("genre_adventure", "12"),
    ("genre_animation", "16"),
    ("genre_comedy", "35"),
    ("genre_horror", "27"),
    ("genre_scifi", "878"),
];
const SERIES_GENRES: [(&str, &str); 6] = [
    ("genre_drama", "18"),
    ("genre_comedy", "35"),
    ("genre_animation", "16"),
    ("genre_crime", "80"),
    ("genre_scifi", "10765"),
    ("genre_reality", "10764"),
];

fn slot(filter: usize) -> Field {
    Field::Form(FILTERS + filter as u8)
}
fn tmdb(cx: &gpui::App, key: &str) -> &'static str {
    say(cx, &format!("collections_editor_tmdb_{key}"))
}

/// Films, series, or a source of each.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Media {
    #[default]
    Movies,
    Series,
    Both,
}
impl Media {
    pub(super) fn of(source: &CollectionSource) -> Self {
        match source.tmdb_media_type() {
            MediaType::Movie => Self::Movies,
            MediaType::Tv => Self::Series,
        }
    }
    pub(super) fn key(self) -> &'static str {
        if self == Self::Series { "TV" } else { "MOVIE" }
    }
    pub(super) fn each(self) -> &'static [Self] {
        match self {
            Self::Movies => &[Self::Movies],
            Self::Series => &[Self::Series],
            Self::Both => &[Self::Movies, Self::Series],
        }
    }
    pub(super) fn name(self, cx: &gpui::App) -> &'static str {
        match self {
            Self::Movies => say(cx, "collections_editor_tmdb_movies"),
            Self::Series => say(cx, "collections_editor_tmdb_series"),
            Self::Both => say(cx, "collections_editor_tmdb_both"),
        }
    }
}

/// `titleForMedia`: with what it lists behind it when the other half is a source of its own.
pub(super) fn titled(name: &str, media: Media, several: bool, [movies, series]: [&str; 2]) -> String {
    match media {
        _ if !several => name.to_owned(),
        Media::Series => format!("{name} {series}"),
        _ => format!("{name} {movies}"),
    }
}

/// `TmdbBuilderMode`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Mode {
    #[default]
    Presets,
    List,
    Production,
    Network,
    Collection,
    Person,
    Director,
    Discover,
}
impl Mode {
    const ALL: [Self; 8] = [
        Self::Presets,
        Self::List,
        Self::Production,
        Self::Network,
        Self::Collection,
        Self::Person,
        Self::Director,
        Self::Discover,
    ];
    /// The key of its name, and the end of its help's key.
    fn keys(self) -> (&'static str, &'static str) {
        match self {
            Self::Presets => ("presets", "presets"),
            Self::List => ("public_list_mode", "list"),
            Self::Production => ("production_mode", "production"),
            Self::Network => ("network_mode", "network"),
            Self::Collection => ("collection_mode", "collection"),
            Self::Person => ("person_mode", "person"),
            Self::Director => ("director_mode", "director"),
            Self::Discover => ("custom_mode", "discover"),
        }
    }
    fn kind(self) -> Kind {
        match self {
            Self::List => Kind::List,
            Self::Production => Kind::Company,
            Self::Network => Kind::Network,
            Self::Collection => Kind::Collection,
            Self::Person => Kind::Person,
            Self::Director => Kind::Director,
            Self::Presets | Self::Discover => Kind::Discover,
        }
    }
    /// Whether it is about one thing of TMDB's, whose number is asked for.
    fn asks_id(self) -> bool {
        self.kind() != Kind::Discover
    }
    fn has_media(self) -> bool {
        matches!(
            self,
            Self::Production | Self::Person | Self::Director | Self::Discover
        )
    }
    fn has_sort(self) -> bool {
        self.has_media() || self == Self::Network
    }
    /// The keys of the input's name, example and help, and of the example of a title.
    fn texts(self) -> [&'static str; 4] {
        match self {
            Self::List => [
                "public_list",
                "list_placeholder",
                "list_helper",
                "title_placeholder",
            ],
            Self::Network => [
                "network_id",
                "network_placeholder",
                "network_helper",
                "title_placeholder",
            ],
            Self::Collection => [
                "collection_id",
                "collection_placeholder",
                "collection_helper",
                "title_placeholder",
            ],
            Self::Production => [
                "company_search",
                "company_placeholder",
                "search_helper",
                "title_placeholder",
            ],
            Self::Person => [
                "person_id",
                "person_placeholder",
                "person_helper",
                "person_title_placeholder",
            ],
            Self::Director => [
                "person_id",
                "person_placeholder",
                "person_helper",
                "director_title_placeholder",
            ],
            _ => ["id_or_url", "id_or_url", "", "discover_title_placeholder"],
        }
    }
}

fn kind_key(kind: Kind) -> &'static str {
    match kind {
        Kind::List => "LIST",
        Kind::Collection => "COLLECTION",
        Kind::Company => "COMPANY",
        Kind::Network => "NETWORK",
        Kind::Discover => "DISCOVER",
        Kind::Person => "PERSON",
        Kind::Director => "DIRECTOR",
    }
}
/// `coverMetadataSourceTypes`: what has a picture for a folder's cover.
fn has_cover(kind: Kind) -> bool {
    !matches!(kind, Kind::List | Kind::Discover)
}

#[derive(Default)]
pub(super) struct Tmdb {
    mode: Mode,
    media: Media,
    sort: Option<&'static str>,
    companies: Vec<TmdbCompanySearchResult>,
    collections: Vec<TmdbCollectionSearchResult>,
    /// What went wrong, and the text it was about.
    error: Option<(String, String)>,
    run: u64,
}
impl Tmdb {
    fn sort(&self) -> &'static str {
        self.sort.unwrap_or(tmdb_sort::POPULAR_DESC)
    }
    /// `setTmdbBuilderMode`.
    fn switch(&mut self, mode: Mode) {
        self.mode = mode;
        self.sort = matches!(mode, Mode::List | Mode::Collection).then_some(tmdb_sort::ORIGINAL);
        self.media = match (mode, self.media) {
            (Mode::Network, _) => Media::Series,
            (Mode::List | Mode::Collection, Media::Both) => Media::Movies,
            (_, media) => media,
        };
        self.companies.clear();
        self.collections.clear();
        self.error = None;
        self.run += 1;
    }
}

pub(super) fn clear(fields: &mut crate::desktop::Fields) {
    for place in 1..FILTERS + COUNT as u8 {
        fields.get_mut(Field::Form(place)).clear();
    }
}

fn filters(fields: &crate::desktop::Fields) -> TmdbCollectionFilters {
    let words = |n: usize| {
        let text = fields.get(slot(n)).trim();
        (!text.is_empty()).then(|| text.to_owned())
    };
    let real = |n: usize| words(n)?.replace(',', ".").parse::<f64>().ok();
    let whole = |n: usize| words(n)?.parse::<i32>().ok();
    TmdbCollectionFilters {
        with_genres: words(0),
        without_genres: words(1),
        release_date_gte: words(2),
        release_date_lte: words(3),
        vote_average_gte: real(4),
        vote_average_lte: real(5),
        vote_count_gte: whole(6),
        with_original_language: words(7),
        with_origin_country: words(8),
        with_keywords: words(9),
        without_keywords: words(10),
        with_companies: words(11),
        without_companies: words(12),
        with_networks: words(13),
        year: whole(14),
        with_watch_providers: words(15),
        without_watch_providers: words(16),
        watch_region: words(17),
    }
}

fn sort_name(sort: &str, cx: &gpui::App) -> &'static str {
    match sort {
        tmdb_sort::ORIGINAL => say(cx, "collections_editor_tmdb_sort_original"),
        tmdb_sort::VOTE_AVERAGE_DESC => say(cx, "collections_editor_tmdb_sort_top_rated"),
        tmdb_sort::VOTE_COUNT_DESC => say(cx, "collections_editor_tmdb_sort_vote_count"),
        tmdb_sort::RELEASE_DATE_DESC | tmdb_sort::FIRST_AIR_DATE_DESC => {
            say(cx, "collections_editor_tmdb_sort_recent")
        }
        _ => say(cx, "collections_editor_tmdb_sort_popular"),
    }
}

/// `tmdbSourceSubtitle`.
pub(super) fn about(source: &CollectionSource, cx: &gpui::App) -> String {
    let sort = sort_name(source.sort_by.as_deref().unwrap_or_default(), cx);
    let media = Media::of(source).name(cx);
    let of = |kind| [kind, media, sort].join(" • ");
    match source.tmdb_type() {
        Kind::List => say(cx, "collections_editor_tmdb_subtitle_list").into(),
        Kind::Collection => say(cx, "collections_editor_tmdb_subtitle_movie_collection").into(),
        Kind::Company => of(say(cx, "collections_editor_tmdb_subtitle_production")),
        Kind::Network => {
            let network = say(cx, "collections_editor_tmdb_subtitle_network");
            [network, Media::Series.name(cx), sort].join(" • ")
        }
        Kind::Person => of(say(cx, "collections_editor_tmdb_subtitle_person")),
        Kind::Director => of(say(cx, "collections_editor_tmdb_subtitle_director")),
        Kind::Discover => of(say(cx, "collections_editor_tmdb_subtitle_discover")),
    }
}

/// `tmdbInputBaseTitle`, for a source without a title of its own.
fn default_title(kind: Kind, id: i64, cx: &gpui::App) -> String {
    let (key, english) = match kind {
        Kind::List => ("collections_editor_tmdb_list_title_format", "TMDB List %1$s"),
        Kind::Collection => (
            "collections_editor_tmdb_collection_title_format",
            "TMDB Collection %1$s",
        ),
        Kind::Company => (
            "collections_editor_tmdb_production_title_format",
            "TMDB Production %1$s",
        ),
        Kind::Network => (
            "collections_editor_tmdb_network_title_format",
            "TMDB Network %1$s",
        ),
        Kind::Person => ("collections_editor_tmdb_person_title_format", "TMDB Person %1$s"),
        Kind::Director => (
            "collections_editor_tmdb_director_title_format",
            "TMDB Director %1$s",
        ),
        Kind::Discover => return say(cx, "collections_editor_tmdb_discover").into(),
    };
    text(cx, key, english, &[Arg::Text(&id.to_string())])
}

impl Player {
    pub(super) fn open_tmdb_picker(&mut self, cx: &mut Context<Self>) {
        if let Some(session) = self.app().editing() {
            session.tmdb.error = None;
            session.show(Sheet::Tmdb);
        }
        cx.notify();
    }

    /// The TMDB page, unless it asked for something else since.
    fn tmdb_page(&mut self, run: u64) -> Option<&mut Tmdb> {
        let session = self.desktop.as_mut()?.editing()?;
        Some(&mut session.tmdb).filter(|tmdb| tmdb.run == run)
    }
    fn change_tmdb(&mut self, change: impl FnOnce(&mut Tmdb), cx: &mut Context<Self>) {
        if let Some(session) = self.app().editing() {
            change(&mut session.tmdb);
        }
        cx.notify();
    }
    fn tmdb_failed(&mut self, why: String, cx: &mut Context<Self>) {
        let about = self.app().fields.get(INPUT).to_owned();
        self.change_tmdb(|tmdb| tmdb.error = Some((why, about)), cx);
    }

    /// `searchTmdbCompanies` and `searchTmdbCollections`.
    fn search_tmdb(&mut self, cx: &mut Context<Self>) {
        let a = self.app();
        let Some(data) = a.data.clone() else { return };
        let query = a.fields.get(INPUT).trim().to_owned();
        let Some(session) = a.editing().filter(|_| !query.is_empty()) else {
            return;
        };
        session.tmdb.run += 1;
        let (run, companies) = (session.tmdb.run, session.tmdb.mode == Mode::Production);
        let work = rt().spawn(async move {
            Result::Ok(if companies {
                (data.tmdb_companies(&query).await?, Vec::new())
            } else {
                (Vec::new(), data.tmdb_collections(&query).await?)
            })
        });
        cx.spawn(async move |this, cx| {
            let Ok(found) = work.await else { return };
            let _ = this.update(cx, |v, cx| {
                let Some(tmdb) = v.tmdb_page(run) else { return };
                match found {
                    Ok(found) => {
                        (tmdb.companies, tmdb.collections) = found;
                        tmdb.error = None;
                        cx.notify();
                    }
                    Err(why) => v.tmdb_failed(why, cx),
                }
            });
        })
        .detach();
    }

    /// `addTmdbSourceFromInput`.
    fn add_typed_tmdb_source(&mut self, cx: &mut Context<Self>) {
        let a = self.app();
        let Some(session) = a.collection_draft.as_ref() else {
            return;
        };
        let tmdb = &session.tmdb;
        let kind = tmdb.mode.kind();
        let id = parse_tmdb_id(a.fields.get(INPUT)).map(i64::from);
        if kind != Kind::Discover && id.is_none() {
            let why = say(cx, "collections_editor_tmdb_invalid_id_error");
            return self.tmdb_failed(why.into(), cx);
        }
        let own = a.fields.get(NAME).to_owned();
        let named = !own.trim().is_empty();
        let title = if named {
            own
        } else {
            default_title(kind, id.unwrap_or_default(), cx)
        };
        let media = match kind {
            Kind::Network => Media::Series,
            Kind::Collection | Kind::List => Media::Movies,
            _ => tmdb.media,
        };
        let suffixes = [
            say(cx, "collections_editor_media_movies_suffix"),
            say(cx, "collections_editor_media_series_suffix"),
        ];
        let sources = self.tmdb_sources(kind, id, &title, media, suffixes);
        // A list is called as TMDB calls it.
        let looks_up_title = matches!(kind, Kind::List | Kind::Collection);
        self.add_tmdb_sources(sources, looks_up_title && !named, looks_up_title, cx);
    }

    fn tmdb_sources(
        &mut self,
        kind: Kind,
        id: Option<i64>,
        title: &str,
        media: Media,
        suffixes: [&str; 2],
    ) -> Vec<CollectionSource> {
        let a = self.app();
        let filters = serde_json::to_value(filters(&a.fields)).ok();
        let sort = a
            .editing()
            .map_or(tmdb_sort::POPULAR_DESC, |session| session.tmdb.sort());
        let several = media == Media::Both;
        let sources = media.each().iter().map(|media| CollectionSource {
            tmdb_source_type: Some(kind_key(kind).into()),
            title: Some(titled(title, *media, several, suffixes)),
            tmdb_id: id,
            media_type: Some(media.key().into()),
            sort_by: Some(sort.into()),
            filters: filters.clone(),
            ..source("tmdb")
        });
        sources.collect()
    }

    /// Asks TMDB for the cover, and for the name when the sources take it from there. A source
    /// that `must` be known is not added when TMDB does not answer.
    fn add_tmdb_sources(
        &mut self,
        mut sources: Vec<CollectionSource>,
        named_there: bool,
        must: bool,
        cx: &mut Context<Self>,
    ) {
        let a = self.app();
        let Some(data) = a.data.clone() else { return };
        let Some(session) = a.editing() else { return };
        let Some(folder) = session.folder_id() else {
            return;
        };
        session.tmdb.run += 1;
        let run = session.tmdb.run;
        let asked = sources
            .iter()
            .find(|source| must || has_cover(source.tmdb_type()));
        let asked = asked.and_then(|source| Some((source.tmdb_type(), source.tmdb_id?)));
        let work = rt().spawn(async move {
            match asked {
                Some((kind, id)) => data.tmdb_source_about(kind, id).await.map(Some),
                None => Ok(None),
            }
        });
        cx.spawn(async move |this, cx| {
            let Ok(about) = work.await else { return };
            let _ = this.update(cx, |v, cx| {
                if v.tmdb_page(run).is_none() {
                    return;
                }
                let about = match about {
                    Ok(about) => about.unwrap_or_default(),
                    Err(why) if must => {
                        let why = source_failure(&why, "collections_editor_tmdb_load_error", cx);
                        return v.tmdb_failed(why, cx);
                    }
                    Err(_) => Default::default(),
                };
                if let Some(title) = about.title.filter(|_| named_there) {
                    for source in &mut sources {
                        source.title = Some(title.clone());
                    }
                }
                let covered = sources.iter().any(|source| has_cover(source.tmdb_type()));
                let cover = about.cover_image_url.filter(|_| covered);
                if v.add_sources(&folder, sources, cover, None) {
                    let a = v.app();
                    a.fields.get_mut(INPUT).clear();
                    a.fields.get_mut(NAME).clear();
                    v.change_tmdb(
                        |tmdb| {
                            tmdb.companies.clear();
                            tmdb.collections.clear();
                            tmdb.error = None;
                        },
                        cx,
                    );
                    v.editor_back(cx);
                }
            });
        })
        .detach();
    }

    /// A company that was found, with the page's types, order and filters.
    fn add_tmdb_company(&mut self, id: i64, name: String, cx: &mut Context<Self>) {
        let Some(media) = self.app().editing().map(|session| session.tmdb.media) else {
            return;
        };
        let suffixes = [Media::Movies.name(cx), Media::Series.name(cx)];
        let sources = self.tmdb_sources(Kind::Company, Some(id), &name, media, suffixes);
        self.add_tmdb_sources(sources, false, false, cx);
    }
}

/// `MediaChips`.
pub(super) fn media_chips(
    id: &'static str,
    now: Media,
    a: &Desktop,
    cx: &Context<Player>,
    choose: impl Fn(&mut Player, Media, &mut Context<Player>) + Copy + 'static,
) -> Div {
    let each = [Media::Movies, Media::Series, Media::Both];
    chips().children(each.into_iter().enumerate().map(|(n, media)| {
        let choose = move |v: &mut Player, cx: &mut Context<Player>| choose(v, media, cx);
        chip((id, n), media.name(cx), media == now, false, a, cx, choose)
    }))
}

/// `PickerActionBar`.
pub(super) fn action_bar(
    search: Option<fn(&mut Player, &mut Context<Player>)>,
    add: gpui::Stateful<Div>,
    a: &Desktop,
    cx: &Context<Player>,
) -> Div {
    let label = say(cx, "collections_editor_tmdb_search");
    let search = search.map(|run| parts::text_button("source-search", label, Some("nav-search"), a, cx, run));
    div()
        .flex()
        .items_center()
        .gap(px(10.))
        .children(search)
        .child(add.flex_1())
}

fn texts(tmdb_page: &Tmdb, a: &Desktop, cx: &Context<Player>) -> Div {
    let [name, example, helper, title] = tmdb_page.mode.texts();
    let error = tmdb_page.error.as_ref();
    let error = error.filter(|(_, about)| about == a.fields.get(INPUT));
    let error = error.map(|(why, _)| note(why.clone()).text_color(rgb(parts::ERROR)));
    let input = tmdb_page.mode.asks_id().then(|| {
        let input = field(INPUT, "tmdb-input", tmdb(cx, example), a, cx);
        labelled(tmdb(cx, name), input, tmdb(cx, helper))
    });
    let title = field(NAME, "tmdb-title", tmdb(cx, title), a, cx);
    let title = labelled(tmdb(cx, "display_title"), title, tmdb(cx, "title_helper"));
    parts::card(a).children(input).child(title).children(error)
}

fn sorting(page: &Tmdb, a: &Desktop, cx: &Context<Player>) -> Div {
    let recent = if page.media == Media::Series {
        tmdb_sort::FIRST_AIR_DATE_DESC
    } else {
        tmdb_sort::RELEASE_DATE_DESC
    };
    let sorts = [
        tmdb_sort::POPULAR_DESC,
        tmdb_sort::VOTE_AVERAGE_DESC,
        tmdb_sort::VOTE_COUNT_DESC,
        recent,
    ];
    let sorts = sorts.into_iter().enumerate().map(|(n, sort)| {
        let choose =
            move |v: &mut Player, cx: &mut Context<Player>| v.change_tmdb(|tmdb| tmdb.sort = Some(sort), cx);
        let chosen = page.sort() == sort;
        chip(
            ("tmdb-sort", n),
            sort_name(sort, cx),
            chosen,
            false,
            a,
            cx,
            choose,
        )
    });
    panel(say(cx, "collections_editor_tmdb_sort"), None, a).child(chips().children(sorts))
}

fn filter_fields(media: Media, a: &Desktop, cx: &Context<Player>) -> Div {
    let quick = |n: usize, title: &'static str, choices: &'static [(&'static str, &'static str)]| {
        let choices = choices.iter().enumerate().map(|(i, (name, value))| {
            let fill = move |v: &mut Player, cx: &mut Context<Player>| {
                *v.app().fields.get_mut(slot(n)) = (*value).to_owned();
                cx.notify();
            };
            chip(
                ("tmdb-quick", n * 10 + i),
                tmdb(cx, name),
                false,
                false,
                a,
                cx,
                fill,
            )
        });
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(note(title).font_weight(gpui::FontWeight::MEDIUM))
            .child(chips().children(choices))
    };
    let mut fields = div().flex().flex_col().gap(px(10.));
    for (n, filter) in FILTER.iter().enumerate() {
        let choices = match filter.quick {
            _ if n == GENRES && media == Media::Series => Some(("genres", &SERIES_GENRES[..])),
            _ if n == GENRES => Some(("genres", &MOVIE_GENRES[..])),
            other => other,
        };
        if let Some((title, choices)) = choices {
            fields = fields.child(quick(n, tmdb(cx, &format!("quick_{title}")), choices));
        }
        let example = match filter.key {
            "genres" if media == Media::Series => tmdb(cx, "genres_series_placeholder"),
            "genres" => tmdb(cx, "genres_movie_placeholder"),
            // The region TMDB takes without one.
            "watch_region" => "US",
            key => tmdb(cx, &format!("{key}_placeholder")),
        };
        const IDS: [&str; COUNT] = [
            "f0", "f1", "f2", "f3", "f4", "f5", "f6", "f7", "f8", "f9", "f10", "f11", "f12", "f13", "f14",
            "f15", "f16", "f17",
        ];
        let input = field(slot(n), IDS[n], example, a, cx);
        let helper = tmdb(cx, &format!("{}_helper", filter.helper));
        fields = fields.child(labelled(tmdb(cx, filter.key), input, helper));
    }
    let about = say(cx, "collections_editor_tmdb_filters_helper");
    panel(say(cx, "collections_editor_tmdb_filters"), Some(about.into()), a).child(fields)
}

/// The page, and the bar under it.
pub(super) fn page(session: &Session, a: &Desktop, cx: &Context<Player>) -> (Div, Option<Div>) {
    let page = &session.tmdb;
    let mode = page.mode;
    let modes = Mode::ALL.into_iter().enumerate().map(|(n, one)| {
        let choose =
            move |v: &mut Player, cx: &mut Context<Player>| v.change_tmdb(|tmdb| tmdb.switch(one), cx);
        let name = tmdb(cx, one.keys().0);
        chip(("tmdb-mode", n), name, mode == one, true, a, cx, choose)
    });
    let help = tmdb(cx, &format!("help_{}", mode.keys().1));
    let mut content = div()
        .flex()
        .flex_col()
        .gap(px(14.))
        .child(chips().children(modes))
        .child(parts::card(a).child(note(help)));
    let heading = |name: &str| section(name.to_uppercase()).down(4.).under(2.);
    if mode == Mode::Presets {
        content = content.child(heading(say(cx, "collections_editor_tmdb_presets")));
        for (n, preset) in presets().into_iter().enumerate() {
            let (name, about) = (preset.title.clone().unwrap_or_default(), about(&preset, cx));
            let add = move |v: &mut Player, cx: &mut Context<Player>| {
                v.add_tmdb_sources(vec![preset.clone()], false, false, cx)
            };
            let row = option(("tmdb-preset", n), name, Some(about), false, a, cx, add);
            content = content.child(row);
        }
        return (content, None);
    }
    content = content.child(texts(page, a, cx));
    if !page.companies.is_empty() || !page.collections.is_empty() {
        content = content.child(heading(say(cx, "collections_editor_tmdb_search_results")));
    }
    for (n, found) in page.companies.iter().enumerate() {
        let id = found.id;
        let nameless = || {
            let key = "collections_editor_tmdb_company_fallback";
            text(cx, key, "TMDB Company %1$d", &[Arg::Number(id as i32)])
        };
        let name = found.name.clone().unwrap_or_else(nameless);
        let kind = say(cx, "collections_editor_tmdb_subtitle_production");
        let about = match &found.origin_country {
            Some(country) => format!("{kind} • {country}"),
            None => kind.into(),
        };
        let given = name.clone();
        let add = move |v: &mut Player, cx: &mut Context<Player>| v.add_tmdb_company(id, given.clone(), cx);
        content = content.child(option(("tmdb-company", n), name, Some(about), false, a, cx, add));
    }
    for (n, found) in page.collections.iter().enumerate() {
        let id = found.id;
        let nameless = || {
            let key = "collections_editor_tmdb_collection_fallback";
            text(cx, key, "TMDB Collection %1$d", &[Arg::Number(id as i32)])
        };
        let name = found.name.clone().unwrap_or_else(nameless);
        let chosen = CollectionSource {
            tmdb_source_type: Some(kind_key(Kind::Collection).into()),
            title: Some(name.clone()),
            tmdb_id: Some(id),
            media_type: Some(Media::Movies.key().into()),
            sort_by: Some(page.sort().into()),
            ..source("tmdb")
        };
        let add = move |v: &mut Player, cx: &mut Context<Player>| {
            v.add_tmdb_sources(vec![chosen.clone()], false, false, cx)
        };
        let about = Some(say(cx, "collections_editor_tmdb_collection").to_owned());
        content = content.child(option(("tmdb-collection", n), name, about, false, a, cx, add));
    }
    if mode.has_media() {
        let media = media_chips("tmdb-media", page.media, a, cx, |v, media, cx| {
            v.change_tmdb(|tmdb| tmdb.media = media, cx)
        });
        content = content.child(panel(say(cx, "collections_editor_tmdb_type"), None, a).child(media));
    }
    if mode.has_sort() {
        content = content.child(sorting(page, a, cx));
    }
    if mode == Mode::Discover {
        content = content.child(filter_fields(page.media, a, cx));
    }
    let ready = !mode.asks_id() || !a.fields.get(INPUT).trim().is_empty();
    let label = say(cx, "collections_editor_add_source");
    let add = parts::primary("source-add", label, ready, a, cx, Player::add_typed_tmdb_source);
    let searches = matches!(mode, Mode::Production | Mode::Collection);
    let search: Option<fn(&mut Player, &mut Context<Player>)> = searches.then_some(Player::search_tmdb);
    (content, Some(action_bar(search, add, a, cx)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mode_brings_its_own_type_and_order() {
        let mut page = Tmdb {
            media: Media::Both,
            ..Tmdb::default()
        };
        page.switch(Mode::Discover);
        assert_eq!((page.media, page.sort()), (Media::Both, tmdb_sort::POPULAR_DESC));
        page.switch(Mode::List);
        assert_eq!((page.media, page.sort()), (Media::Movies, tmdb_sort::ORIGINAL));
        page.switch(Mode::Network);
        assert_eq!(page.media, Media::Series);
        page.switch(Mode::Person);
        assert_eq!(
            (page.media, page.sort()),
            (Media::Series, tmdb_sort::POPULAR_DESC)
        );
    }

    #[test]
    fn two_sources_of_one_thing_say_what_they_list() {
        let suffixes = ["Movies", "Series"];
        assert_eq!(titled("Noir", Media::Movies, false, suffixes), "Noir");
        assert_eq!(titled("Noir", Media::Movies, true, suffixes), "Noir Movies");
        assert_eq!(titled("Noir", Media::Series, true, suffixes), "Noir Series");
    }

    #[test]
    fn filters_that_are_no_numbers_are_left_out() {
        let mut fields = crate::desktop::Fields::default();
        for (n, value) in [(0, " 28,12 "), (4, "7,5"), (5, "ten"), (6, "100"), (17, "PT")] {
            *fields.get_mut(slot(n)) = value.into();
        }
        let filters = filters(&fields);
        assert_eq!(filters.with_genres.as_deref(), Some("28,12"));
        assert_eq!(
            (filters.vote_average_gte, filters.vote_average_lte),
            (Some(7.5), None)
        );
        assert_eq!((filters.vote_count_gte, filters.year), (Some(100), None));
        assert_eq!(filters.watch_region.as_deref(), Some("PT"));
        clear(&mut fields);
        assert!(fields.get(slot(17)).is_empty());
    }
}
