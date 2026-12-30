//! Posters from an address the user writes (`CustomPosterUrlResolver.kt`): the names in braces in it
//! are filled in for each title, and every screen can go without them.
use nuvio_core::meta::{MetaPreview, PosterShape};
use nuvio_storage::Database;
use nuvio_trackers::continue_watching::ContinueWatchingItem;
use std::sync::Arc;

/// `CustomPosterScreen`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Screen {
    Home,
    ContinueWatching,
    Collections,
    Library,
    Search,
    Details,
}
impl Screen {
    pub(crate) const ALL: [Self; 6] = [
        Self::Home,
        Self::ContinueWatching,
        Self::Collections,
        Self::Library,
        Self::Search,
        Self::Details,
    ];
    fn key(self) -> &'static str {
        match self {
            Self::Home => "home",
            Self::ContinueWatching => "continue_watching",
            Self::Collections => "collections",
            Self::Library => "library",
            Self::Search => "search",
            Self::Details => "details",
        }
    }
    fn known(keys: &str) -> Vec<Self> {
        let chosen = |screen: &Self| keys.split(',').any(|key| key.trim() == screen.key());
        Self::ALL
            .into_iter()
            .filter(|screen| keys.trim().is_empty() || chosen(screen))
            .collect()
    }
}

/// `CustomPosterUrlRepository`. A copy of it takes no copy of the address.
#[derive(Clone)]
pub(crate) struct OwnPosters {
    pattern: Option<Arc<Pattern>>,
    screens: Vec<Screen>,
}
impl OwnPosters {
    pub(crate) const PATTERN: &str = "custom_poster_url_pattern";
    pub(crate) const SCREENS: &str = "custom_poster_enabled_screens";

    pub(super) fn load(db: &Database, profile: i32) -> Self {
        let read = |key| {
            let saved = db.get_setting(&nuvio_storage::profile_setting_key(key, profile));
            saved.ok().flatten().unwrap_or_default()
        };
        Self {
            pattern: Pattern::of(&read(Self::PATTERN)),
            screens: Screen::known(&read(Self::SCREENS)),
        }
    }
    pub(crate) fn pattern(&self) -> &str {
        self.pattern.as_ref().map_or("", |pattern| &pattern.written)
    }
    pub(crate) fn set_pattern(&mut self, written: &str) {
        self.pattern = Pattern::of(written);
    }
    pub(crate) fn shown_on(&self, screen: Screen) -> bool {
        self.screens.contains(&screen)
    }
    /// Returns what is stored for the screens now.
    pub(crate) fn show_on(&mut self, screen: Screen, show: bool) -> String {
        let shown = |one: &Screen| {
            if *one == screen { show } else { self.shown_on(*one) }
        };
        self.screens = Screen::ALL.into_iter().filter(shown).collect();
        let keys: Vec<_> = self.screens.iter().map(|screen| screen.key()).collect();
        keys.join(",")
    }
    fn on(&self, screen: Screen) -> Option<&Pattern> {
        self.pattern.as_deref().filter(|_| self.shown_on(screen))
    }

    /// `withCustomPosterUrl`: the title with its own posters, when there are any for it. `imdb` is
    /// what it is known as there, for a title that has another name here.
    pub(crate) fn title(&self, m: &MetaPreview, imdb: Option<&str>, screen: Screen) -> Option<MetaPreview> {
        let pattern = self.on(screen)?;
        // Only an address that asks for the shape has pictures of another one.
        if !pattern.shaped && m.poster_shape != PosterShape::Poster {
            return None;
        }
        let shape = match m.poster_shape {
            PosterShape::Landscape => LANDSCAPE,
            PosterShape::Square => "square",
            PosterShape::Poster => POSTER,
        };
        let ids = Ids::of(&m.id, imdb);
        let kind = kind(&m.kind);
        let poster = pattern.fill(&ids, kind, shape);
        let wide = pattern
            .shaped
            .then(|| pattern.fill(&ids, kind, LANDSCAPE))
            .flatten();
        (poster.is_some() || wide.is_some()).then(|| MetaPreview {
            poster: poster.or_else(|| m.poster.clone()),
            landscape_poster: wide.or_else(|| m.landscape_poster.clone()),
            banner: m.banner.clone(),
            ..MetaPreview::default()
        })
    }
    /// `withCustomPosterContinueWatching`.
    pub(crate) fn watching(&self, item: &ContinueWatchingItem) -> Option<ContinueWatchingItem> {
        let pattern = self.on(Screen::ContinueWatching)?;
        let ids = Ids::of(&item.parent_meta_id, None);
        let kind = kind(&item.parent_meta_type);
        let poster = pattern.fill(&ids, kind, POSTER);
        let wide = pattern
            .shaped
            .then(|| pattern.fill(&ids, kind, LANDSCAPE))
            .flatten();
        (poster.is_some() || wide.is_some()).then(|| {
            let mut own = item.clone();
            if poster.is_some() {
                if own.image_url == own.poster {
                    own.image_url.clone_from(&poster);
                }
                own.poster = poster;
            }
            if wide.is_some() {
                own.background = wide;
            }
            own
        })
    }
    /// The poster of a download.
    pub(crate) fn poster(&self, id: &str, kind_of: &str, screen: Screen) -> Option<String> {
        self.on(screen)?.fill(&Ids::of(id, None), kind(kind_of), POSTER)
    }
}
const POSTER: &str = "poster";
const LANDSCAPE: &str = "landscape";
/// The services whose posters are found by one of several names of a title (`RPDB_DOMAINS`).
const RATED: [&str; 4] = [
    "ratingposterdb.com",
    "aioratings.com",
    "top-posters.com",
    "btttr.cc",
];

fn kind(kind: &str) -> &'static str {
    if kind.trim().eq_ignore_ascii_case("movie") {
        "movie"
    } else {
        "series"
    }
}

/// `ContentIds`.
#[derive(Default)]
struct Ids<'a> {
    id: &'a str,
    imdb: &'a str,
    tmdb: &'a str,
    tvdb: &'a str,
    kitsu: &'a str,
    anilist: &'a str,
    mal: &'a str,
    anidb: &'a str,
}
impl<'a> Ids<'a> {
    fn of(id: &'a str, imdb: Option<&'a str>) -> Self {
        let mut ids = Self {
            id,
            ..Self::default()
        };
        let named = [
            ("tmdb:", &mut ids.tmdb),
            ("tvdb:", &mut ids.tvdb),
            ("kitsu:", &mut ids.kitsu),
            ("anilist:", &mut ids.anilist),
            ("mal:", &mut ids.mal),
            ("anidb:", &mut ids.anidb),
        ];
        if id.starts_with("tt") {
            ids.imdb = id;
        } else {
            for (prefix, slot) in named {
                if let Some(rest) = id.strip_prefix(prefix) {
                    *slot = rest;
                }
            }
        }
        if let Some(imdb) = imdb.filter(|imdb| !imdb.trim().is_empty()) {
            ids.imdb = imdb;
        }
        ids
    }
    /// What stands for a name in braces; nothing for a name that is not known.
    fn named(&self, name: &str, kind: &str, shape: &str) -> Option<String> {
        let (source, own) = match self.id.split_once(':') {
            _ if self.id.starts_with("tt") => ("imdb", self.id),
            Some(parts) => parts,
            None => ("unknown", self.id),
        };
        Some(match name {
            "typed_id" if matches!(source, "tmdb" | "tvdb") => format!("{kind}-{own}"),
            "typed_id" => own.to_owned(),
            _ => match name {
                "id" => self.id,
                "id_type" => source,
                "type" => kind,
                "shape" => shape,
                "imdb_id" => self.imdb,
                "tmdb_id" => self.tmdb,
                "tvdb_id" => self.tvdb,
                "kitsu_id" => self.kitsu,
                "anilist_id" => self.anilist,
                "mal_id" => self.mal,
                "anidb_id" => self.anidb,
                _ => return None,
            }
            .to_owned(),
        })
    }
}

struct Pattern {
    /// As the user wrote it.
    written: String,
    /// With its braces.
    text: String,
    shaped: bool,
    rated: bool,
}
impl Pattern {
    fn of(written: &str) -> Option<Arc<Self>> {
        let written = written.trim();
        if written.is_empty() {
            return None;
        }
        let mut text = written.to_owned();
        for (code, sign) in [
            ("%7B", "{"),
            ("%7b", "{"),
            ("%7D", "}"),
            ("%7d", "}"),
            ("%7C", "|"),
            ("%7c", "|"),
        ] {
            text = text.replace(code, sign);
        }
        Some(Arc::new(Self {
            shaped: written.contains("{shape}"),
            rated: RATED.iter().any(|host| text.contains(host)),
            written: written.to_owned(),
            text,
        }))
    }
    /// `resolveCustomPoster`. The titles of a media server have no name that others know.
    fn fill(&self, ids: &Ids<'_>, kind: &str, shape: &str) -> Option<String> {
        if ids.id.starts_with("srv1:") {
            return None;
        }
        fill(&self.text, ids, kind, shape).or_else(|| {
            let others = if self.rated {
                self.by_other_names(ids, kind)
            } else {
                Vec::new()
            };
            others.iter().find_map(|text| fill(text, ids, kind, shape))
        })
    }
    /// `resolveRpdbWithFallback`: the same poster by the title's other names.
    fn by_other_names(&self, ids: &Ids<'_>, kind: &str) -> Vec<String> {
        let text = &self.text;
        let typed = |id: &str| format!("{kind}-{id}");
        let by = |from: &str, to: &str, name: &str, id: &str| {
            text.replace(&format!("/{from}/"), &format!("/{to}/"))
                .replace(name, id)
        };
        let given = |id: &str| !id.trim().is_empty();
        let mut found = Vec::new();
        if text.contains("{imdb_id}") {
            for (to, id) in [("tmdb", ids.tmdb), ("tvdb", ids.tvdb)] {
                if given(id) {
                    found.push(by("imdb", to, "{imdb_id}", &typed(id)));
                }
            }
            return found;
        }
        for (from, other, id) in [("tmdb", "tvdb", ids.tvdb), ("tvdb", "tmdb", ids.tmdb)] {
            let name = format!("{{{from}_id}}");
            if !text.contains(&name) {
                continue;
            }
            if given(ids.imdb) {
                let whole = by(from, "imdb", &typed(&name), ids.imdb);
                found.push(whole.replace(&name, ids.imdb));
            }
            if given(id) {
                found.push(by(from, other, &name, id));
            }
            return found;
        }
        found
    }
}

/// `scanTokens`: the names between two braces, of which the first that is known for a title counts,
/// and whether the address does without them.
fn names(inside: &str) -> Option<(Vec<&str>, bool)> {
    let (inside, optional) = match inside.strip_suffix('?') {
        Some(inside) => (inside, true),
        None => (inside, false),
    };
    let names: Vec<_> = inside.split('|').collect();
    let good = |name: &&str| !name.is_empty() && name.bytes().all(|c| c.is_ascii_lowercase() || c == b'_');
    names.iter().all(good).then_some((names, optional))
}
/// Fills the names in. There is no address without one it needs.
fn fill(text: &str, ids: &Ids<'_>, kind: &str, shape: &str) -> Option<String> {
    let (mut address, mut rest) = (String::new(), text);
    while let Some(open) = rest.find('{') {
        let Some(length) = rest[open + 1..].find('}') else {
            break;
        };
        let after = open + length + 2;
        let Some((names, optional)) = names(&rest[open + 1..after - 1]) else {
            address.push_str(&rest[..=open]);
            rest = &rest[open + 1..];
            continue;
        };
        address.push_str(&rest[..open]);
        let known = |name: &&str| ids.named(name, kind, shape);
        match names[..] {
            [name] => match known(&name) {
                None => address.push_str(&rest[open..after]),
                Some(value) if value.is_empty() && !optional => return None,
                Some(value) => address.push_str(&value),
            },
            _ => {
                let first = names.iter().filter_map(known).find(|value| !value.is_empty());
                address.push_str(&first?);
            }
        }
        rest = &rest[after..];
    }
    address.push_str(rest);
    Some(address)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filled(pattern: &str, id: &str, kind: &str) -> Option<String> {
        Pattern::of(pattern)
            .unwrap()
            .fill(&Ids::of(id, None), kind, POSTER)
    }

    #[test]
    fn the_names_in_an_address_are_filled_in() {
        let to = |pattern, id| filled(pattern, id, "movie");
        let some = |text: &str| Some(text.to_owned());
        assert_eq!(
            to("https://p.test/{imdb_id}.jpg", "tt1"),
            some("https://p.test/tt1.jpg")
        );
        assert_eq!(to("https://p.test/{imdb_id}.jpg", "tmdb:5"), None);
        assert_eq!(
            to("https://p.test/{imdb_id?}.jpg", "tmdb:5"),
            some("https://p.test/.jpg")
        );
        assert_eq!(to("p/{imdb_id|typed_id}", "tmdb:5"), some("p/movie-5"));
        assert_eq!(to("p/%7Bid_type%7D/%7bid%7d", "kitsu:9"), some("p/kitsu/kitsu:9"));
        assert_eq!(to("p/{shape}/{type}/{mal_id}", "mal:3"), some("p/poster/movie/3"));
        // What is not a name stays as it is.
        assert_eq!(to("p/{Id}/{nothing}/{", "tt1"), some("p/{Id}/{nothing}/{"));
        assert_eq!(to("p/{nothing|kitsu_id}", "tt1"), None);
        assert_eq!(to("p/same.jpg", "tt1"), some("p/same.jpg"));
        assert_eq!(to("p/same.jpg", "srv1:x:movie:1"), None);
    }

    #[test]
    fn a_service_of_rated_posters_is_asked_by_another_name() {
        let imdb = "https://api.ratingposterdb.com/key/imdb/poster/{imdb_id}.jpg";
        let there = |rest: &str| Some(format!("https://api.ratingposterdb.com/key/{rest}.jpg"));
        assert_eq!(filled(imdb, "tt1", "movie"), there("imdb/poster/tt1"));
        assert_eq!(filled(imdb, "tmdb:5", "series"), there("tmdb/poster/series-5"));
        let tmdb = "https://api.ratingposterdb.com/key/tmdb/poster/movie-{tmdb_id}.jpg";
        assert_eq!(filled(tmdb, "tt1", "movie"), there("imdb/poster/tt1"));
        assert_eq!(
            filled("https://p.test/imdb/{imdb_id}.jpg", "tmdb:5", "movie"),
            None
        );
    }

    #[test]
    fn a_card_keeps_what_the_address_has_nothing_for() {
        let db = Database::open_in_memory().unwrap();
        db.set_setting(OwnPosters::PATTERN, " p/{shape}/{imdb_id} ")
            .unwrap();
        db.set_setting(OwnPosters::SCREENS, "home,continue_watching")
            .unwrap();
        let mut own = OwnPosters::load(&db, 1);
        assert_eq!(own.pattern(), "p/{shape}/{imdb_id}");
        let film = MetaPreview {
            id: "tt1".into(),
            kind: "movie".into(),
            poster: Some("poster".into()),
            ..Default::default()
        };
        let shown = own.title(&film, None, Screen::Home).unwrap();
        assert_eq!(shown.poster.as_deref(), Some("p/poster/tt1"));
        assert_eq!(shown.landscape_poster.as_deref(), Some("p/landscape/tt1"));
        assert!(own.title(&film, None, Screen::Search).is_none());
        let other = MetaPreview {
            id: "tmdb:1".into(),
            ..film.clone()
        };
        assert!(own.title(&other, None, Screen::Home).is_none());
        assert!(own.title(&other, Some("tt7"), Screen::Home).is_some());

        let entry = nuvio_trackers::WatchProgressEntry::new("series", "tt1", "series", "tt1:1:1", "Series");
        let watching = ContinueWatchingItem {
            poster: Some("poster".into()),
            image_url: Some("poster".into()),
            background: Some("wide".into()),
            ..entry.to_continue_watching_item()
        };
        let shown = own.watching(&watching).unwrap();
        assert_eq!(shown.image_url, shown.poster);
        assert_eq!(shown.background.as_deref(), Some("p/landscape/tt1"));

        assert_eq!(own.show_on(Screen::Search, true), "home,continue_watching,search");
        own.set_pattern("p/{imdb_id}");
        let wide = MetaPreview {
            poster_shape: PosterShape::Landscape,
            ..film
        };
        assert!(own.title(&wide, None, Screen::Search).is_none());
        assert_eq!(Screen::known(" "), Screen::ALL);
    }
}
