//! `NewznabProtocol.kt`: search URLs, answers, release facts, matching and arranging. Protocol
//! functions are independent of the platform and never include credentials in errors.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{LazyLock, OnceLock};

use regex::Regex;
use serde::{Deserialize, Serialize};
use url::Url;

use super::dates;
use crate::usenet::labels::UsenetReleaseLabels;
use crate::usenet::model::{UsenetIndexer, UsenetSort, UsenetSourceConfiguration};
use crate::usenet::patterns::Fancy;
use crate::usenet::ranking::engine::{StreamRankingCandidate, StreamRankingFacts, engine_for, size_as_shown};
use crate::usenet::ranking::profile::StreamRankingField;
use crate::usenet::text::{composed, decomposed, is_combining_mark, is_latin_letter};
use crate::usenet::urls::{http_url_or_none, resolve_link};
use crate::usenet::xml::{self, XmlElement};

/// `UsenetSearchRequest`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UsenetSearchRequest {
    pub imdb_id: Option<String>,
    pub tmdb_id: Option<String>,
    pub tvdb_id: Option<String>,
    pub title: Option<String>,
    /// Set when it differs from `title`: releases of foreign titles are often posted under it.
    pub original_title: Option<String>,
    /// A movie's other names, its alternative titles and translations; `None` when unknown.
    pub other_titles: Option<Vec<String>>,
    pub year: Option<i32>,
    /// A series' searched season's first air year, and the year it last aired.
    pub season_year: Option<i32>,
    pub last_year: Option<i32>,
    /// A series' origin countries (US, GB), which some release names give.
    pub countries: BTreeSet<String>,
    /// Other series of its name; `None` when unknown.
    pub namesakes: Option<Vec<UsenetNamesake>>,
    /// A series' vote count, which a namesake's is weighed against.
    pub votes: Option<i32>,
    /// The searched episode's air day and name.
    pub episode_facts: Option<UsenetEpisodeFacts>,
    pub season: Option<i32>,
    pub episode: Option<i32>,
    pub series: bool,
}

/// `UsenetNamesake`: another series of a series' name.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UsenetNamesake {
    pub year: Option<i32>,
    pub countries: BTreeSet<String>,
    pub votes: i32,
    pub episode: Option<UsenetEpisodeFacts>,
}

/// `UsenetEpisodeFacts`: an episode's air day (its UTC start, in ms) and its name.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UsenetEpisodeFacts {
    pub aired: Option<i64>,
    pub name: Option<String>,
}

/// `NewznabCapabilities`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct NewznabCapabilities {
    pub movie_params: BTreeSet<String>,
    pub tv_params: BTreeSet<String>,
    pub search_available: bool,
    pub limit: i32,
}

impl Default for NewznabCapabilities {
    fn default() -> Self {
        Self {
            movie_params: BTreeSet::from(["imdbid".to_owned()]),
            tv_params: ["imdbid", "season", "ep"]
                .into_iter()
                .map(str::to_owned)
                .collect(),
            search_available: true,
            limit: 100,
        }
    }
}

/// Why a Newznab request failed, as upstream's exception types tell them apart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NewznabError {
    /// `NewznabQuotaException`: the indexer reported its quota as spent (Newznab 429/500/501).
    Quota,
    /// `NewznabUnsupportedSearchException`: parameters refused (Newznab 200-203).
    UnsupportedSearch,
    /// `NewznabAuthException`: key or account rejected (Newznab 100-102).
    Auth,
    /// `IndexerCooldownException`: paused until this time because it reported a limit.
    Cooldown(i64),
    /// `IndexerHttpException`: an HTTP error status with no Newznab error that says more.
    Http(u16),
    /// Could not reach the indexer (`IOException`).
    Unreachable,
    /// Any other failure; the message names no URL or key.
    Other(String),
}

impl std::fmt::Display for NewznabError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Quota => f.write_str("Indexer rate limit reached"),
            Self::UnsupportedSearch => f.write_str("Indexer does not support this search"),
            Self::Auth => f.write_str("Indexer authentication failed"),
            Self::Cooldown(_) => f.write_str("Indexer limit reached"),
            Self::Http(code) => write!(f, "Indexer HTTP {code}"),
            Self::Unreachable => f.write_str("Could not reach indexer"),
            Self::Other(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for NewznabError {}

impl NewznabError {
    /// `isSearchRejection`: the indexer refused the search itself, which asking again would not
    /// change.
    pub fn is_search_rejection(&self) -> bool {
        match self {
            Self::UnsupportedSearch => true,
            Self::Http(code) => (400..=499).contains(code) && ![401, 403, 408, 429].contains(code),
            _ => false,
        }
    }
}

struct ReleasePatterns {
    resolution: Fancy,
    four_k: Fancy,
    low_quality: Regex,
    full_disc: Regex,
    dvd: Regex,
    iso: Regex,
    uhd: Regex,
    not_disc: Regex,
}

static RELEASE: LazyLock<ReleasePatterns> = LazyLock::new(|| {
    ReleasePatterns {
    resolution: Fancy::new(r"(?i)(?<!\d)(2160|1080|720|480|360)p?(?!\d)"),
    four_k: Fancy::new(r"(?i)\b4k\b"),
    low_quality: Regex::new(r"(?i)(?:^|[ ._-])(?:cam|hdcam|telesync|telecine|hdts|ts|tc|scr|dvdscr)(?:$|[ ._-])")
        .expect("low quality"),
    full_disc: Regex::new(
        r"(?i)(?:^|[ ._(\[-])(?:complete[ ._-]+(?:uhd[ ._-]+)?(?:blu-?ray|bd|dvd|mpeg)|bd(?:25|50|66|100)|bdmv|dvd[59]|iso)(?:$|[ ._)\]-])",
    )
    .expect("full disc"),
    dvd: Regex::new(r"(?i)(?:^|[ ._(\[-])(?:dvd[59r]?|complete[ ._-]+dvd)(?:$|[ ._)\]-])").expect("dvd"),
    iso: Regex::new(r"(?i)(?:^|[ ._(\[-])iso(?:$|[ ._)\]-])").expect("iso"),
    uhd: Regex::new(r"(?i)(?:^|[ ._(\[-])uhd(?:$|[ ._)\]-])").expect("uhd"),
    not_disc: Regex::new(r"(?i)(?:^|[ ._-])(?:remux|[xh][ .]?26[45]|av1|re-?encode|[a-z]*rip|web-?dl)(?:$|[ ._-])")
        .expect("not disc"),
}
});

/// `UsenetRelease`: what an indexer lists. Its name's facts are read once.
#[derive(Debug, Clone)]
pub struct UsenetRelease {
    pub title: String,
    pub nzb_url: String,
    pub size: i64,
    pub published_at: i64,
    pub indexer_id: String,
    pub indexer_name: String,
    pub passworded: bool,
    pub resolution: i32,
    pub low_quality: bool,
    /// The seasons of a whole-season release (S01, Season 2, S01-S03); empty for an episode or a movie.
    pub pack_seasons: Vec<i32>,
    /// A whole Blu-ray or DVD (disc folder or ISO): the feature is one clip among many.
    pub full_disc: bool,
    /// A whole Blu-ray's label on its result; `None` for anything else, DVDs among them.
    pub bluray_label: Option<String>,
    ranking_facts: OnceLock<StreamRankingFacts>,
    labels: OnceLock<UsenetReleaseLabels>,
}

impl PartialEq for UsenetRelease {
    fn eq(&self, other: &Self) -> bool {
        self.title == other.title
            && self.nzb_url == other.nzb_url
            && self.size == other.size
            && self.published_at == other.published_at
            && self.indexer_id == other.indexer_id
            && self.indexer_name == other.indexer_name
            && self.passworded == other.passworded
    }
}

impl UsenetRelease {
    pub fn new(
        title: &str,
        nzb_url: &str,
        size: i64,
        published_at: i64,
        indexer_id: &str,
        indexer_name: &str,
        passworded: bool,
    ) -> Self {
        let patterns = &*RELEASE;
        let resolution = patterns
            .resolution
            .captures(title)
            .and_then(|captures| captures.get(1).and_then(|m| m.as_str().parse().ok()))
            .unwrap_or(if patterns.four_k.is_match(title) { 2160 } else { 0 });
        let full_disc = patterns.full_disc.is_match(title) && !patterns.not_disc.is_match(title);
        let bluray_label = if !full_disc || patterns.dvd.is_match(title) {
            None
        } else {
            let uhd = resolution >= 2160 || patterns.uhd.is_match(title);
            Some(format!(
                "{}{}",
                if uhd { "UHD BLU-RAY" } else { "BLU-RAY" },
                if patterns.iso.is_match(title) { " ISO" } else { "" }
            ))
        };
        Self {
            title: title.to_owned(),
            nzb_url: nzb_url.to_owned(),
            size,
            published_at,
            indexer_id: indexer_id.to_owned(),
            indexer_name: indexer_name.to_owned(),
            passworded,
            resolution,
            low_quality: patterns.low_quality.is_match(title),
            pack_seasons: pack_seasons(title),
            full_disc,
            bluray_label,
            ranking_facts: OnceLock::new(),
            labels: OnceLock::new(),
        }
    }

    /// `copy(indexerId = ..., indexerName = ...)`.
    pub fn with_indexer(&self, indexer_id: &str, indexer_name: &str) -> Self {
        Self {
            indexer_id: indexer_id.to_owned(),
            indexer_name: indexer_name.to_owned(),
            ..self.clone()
        }
    }

    /// Read from the title once: filtering and sorting read these thousands of times per search.
    pub fn ranking_facts(&self) -> &StreamRankingFacts {
        self.ranking_facts
            .get_or_init(|| StreamRankingFacts::parse(&self.title))
    }

    /// Its result's text, read once: the list is rebuilt as each indexer answers.
    pub fn labels(&self) -> &UsenetReleaseLabels {
        self.labels
            .get_or_init(|| UsenetReleaseLabels::parse(&self.title))
    }

    /// `episodeSize`: the size of one episode of a season pack, given each season's episode
    /// count; the release size otherwise, and when a season of the pack has no count.
    pub fn episode_size(&self, season_episodes: Option<&HashMap<i32, i32>>) -> i64 {
        let Some(counts) = season_episodes else {
            return self.size;
        };
        if self.pack_seasons.is_empty() || self.size <= 0 {
            return self.size;
        }
        let mut episodes: i64 = 0;
        for season in &self.pack_seasons {
            match counts.get(season).filter(|count| **count > 0) {
                Some(count) => episodes += i64::from(*count),
                None => return self.size,
            }
        }
        self.size / episodes
    }
}

/// `NewznabPage`: `items` counts the page's items, usable or not; `total` is `None` when the
/// indexer reports none.
#[derive(Debug, Clone)]
pub struct NewznabPage {
    pub releases: Vec<UsenetRelease>,
    pub total: Option<i32>,
    pub items: usize,
}

// ---- URLs ----

/// Ktor's `parameters[name] = value`: replaces the first value of `name` in place, or appends it.
pub fn set_query_parameter(url: &mut Url, name: &str, value: &str) {
    let mut pairs: Vec<(String, String)> = url
        .query_pairs()
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    match pairs.iter().position(|(key, _)| key == name) {
        Some(index) => {
            pairs[index].1 = value.to_owned();
            let mut seen = false;
            pairs.retain(|(key, _)| {
                if key != name {
                    return true;
                }
                let keep = !seen;
                seen = true;
                keep
            });
        }
        None => pairs.push((name.to_owned(), value.to_owned())),
    }
    url.query_pairs_mut().clear().extend_pairs(pairs);
}

/// `Url.queryParameter`.
pub fn query_parameter(url: &Url, name: &str) -> Option<String> {
    url.query_pairs()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.into_owned())
}

fn endpoint_of(indexer: &UsenetIndexer) -> Result<Url, NewznabError> {
    http_url_or_none(&indexer.endpoint())
        .ok_or_else(|| NewznabError::Other("Invalid indexer endpoint".into()))
}

/// `apiUrl`.
pub fn api_url(indexer: &UsenetIndexer, action: &str) -> Result<Url, NewznabError> {
    let mut url = endpoint_of(indexer)?;
    set_query_parameter(&mut url, "apikey", &indexer.api_key);
    set_query_parameter(&mut url, "t", action);
    set_query_parameter(&mut url, "o", "xml");
    Ok(url)
}

static NON_WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[^\p{L}\p{N}]+").expect("non word"));
static APOSTROPHES: LazyLock<Regex> = LazyLock::new(|| Regex::new("['’‘`´ʼ]").expect("apostrophes"));

/// `searchUrl`: `whole_season` drops the episode from an ID search so one request covers a season.
pub fn search_url(
    indexer: &UsenetIndexer,
    request: &UsenetSearchRequest,
    caps: &NewznabCapabilities,
    offset: i32,
    whole_season: bool,
) -> Result<Option<Url>, NewznabError> {
    let params = if request.series {
        &caps.tv_params
    } else {
        &caps.movie_params
    };
    let mut builder = api_url(indexer, if request.series { "tvsearch" } else { "movie" })?;
    let has = |param: &str| params.contains(param);
    let id_param: Option<(&str, String)> = if request.series && !(has("season") && has("ep")) {
        None
    } else if let Some(imdb) = request.imdb_id.as_ref().filter(|_| has("imdbid")) {
        Some(("imdbid", imdb.strip_prefix("tt").unwrap_or(imdb).to_owned()))
    } else if let Some(tvdb) = request
        .tvdb_id
        .as_ref()
        .filter(|_| request.series && has("tvdbid"))
    {
        // TVDB is the TV identifier Newznab indexers support most widely.
        Some(("tvdbid", tvdb.clone()))
    } else {
        request
            .tmdb_id
            .as_ref()
            .filter(|_| has("tmdbid"))
            .map(|tmdb| ("tmdbid", tmdb.clone()))
    };
    // Season-wide text searches are too broad to share between episodes.
    if whole_season && (!request.series || id_param.is_none()) {
        return Ok(None);
    }
    if let Some((name, value)) = &id_param {
        set_query_parameter(&mut builder, name, value);
    } else {
        // Query the way release names are spelled: "Amélie" and "Marvel's" are posted as Amelie and Marvels.
        let Some(title) = request
            .title
            .as_ref()
            .map(|title| {
                NON_WORD
                    .replace_all(&release_spelling(title, true), " ")
                    .trim()
                    .to_owned()
            })
            .filter(|title| !title.trim().is_empty())
        else {
            return Ok(None);
        };
        if !has("q") {
            if !caps.search_available {
                return Ok(None);
            }
            set_query_parameter(&mut builder, "t", "search");
        }
        let query = if request.series {
            match (request.season, request.episode) {
                (Some(season), Some(episode)) => format!("{title} S{season:02}E{episode:02}"),
                _ => title,
            }
        } else {
            title
        };
        set_query_parameter(&mut builder, "q", &query);
        if !request.series
            && let Some(year) = request.year
            && has("year")
        {
            set_query_parameter(&mut builder, "year", &year.to_string());
        }
    }
    if request.series {
        // Never turn an episode lookup into an unbounded whole-series ID lookup.
        let (Some(season), Some(episode)) = (request.season, request.episode) else {
            return Ok(None);
        };
        if id_param.is_some() && !(has("season") && has("ep")) {
            return Ok(None);
        }
        if has("season") {
            set_query_parameter(&mut builder, "season", &season.to_string());
        }
        if has("ep") && !whole_season {
            set_query_parameter(&mut builder, "ep", &episode.to_string());
        }
    }
    set_query_parameter(&mut builder, "cat", if request.series { "5000" } else { "2000" });
    set_query_parameter(&mut builder, "limit", &caps.limit.clamp(1, 100).to_string());
    set_query_parameter(&mut builder, "offset", &offset.to_string());
    Ok(Some(builder))
}

/// `isIdSearch`: whether `url` names the content by id rather than by title.
pub fn is_id_search(url: &Url) -> bool {
    ["imdbid", "tvdbid", "tmdbid"]
        .iter()
        .any(|name| query_parameter(url, name).is_some())
}

// ---- Answers ----

fn document(xml_text: &str) -> Result<XmlElement, NewznabError> {
    let lower = xml_text.to_lowercase();
    if lower.contains("<!doctype") || lower.contains("<!entity") {
        return Err(NewznabError::Other("Invalid indexer XML".into()));
    }
    let root = xml::parse(xml_text).map_err(|_| NewznabError::Other("Invalid indexer XML".into()))?;
    if root.local_name() == "error" {
        let code = root.attribute("code");
        if ["429", "500", "501"].contains(&code) {
            return Err(NewznabError::Quota);
        }
        if ["100", "101", "102"].contains(&code) {
            return Err(NewznabError::Auth);
        }
        if ["200", "201", "202", "203"].contains(&code) {
            return Err(NewznabError::UnsupportedSearch);
        }
        return Err(NewznabError::Other("Indexer returned an API error".into()));
    }
    Ok(root)
}

/// `capabilities`.
pub fn capabilities(xml_text: &str) -> Result<NewznabCapabilities, NewznabError> {
    let root = document(xml_text)?;
    if root.local_name() != "caps" {
        return Err(NewznabError::Other(
            "Invalid indexer capabilities response".into(),
        ));
    }
    let params = |tag: &str| -> BTreeSet<String> {
        let Some(element) = root.elements_named(tag).into_iter().next() else {
            return BTreeSet::new();
        };
        if element.attribute("available") != "yes" {
            return BTreeSet::new();
        }
        element
            .attribute("supportedParams")
            .split(',')
            .map(|param| param.trim().to_lowercase())
            .collect()
    };
    let limits = root.elements_named("limits").into_iter().next();
    let search = root.elements_named("search").into_iter().next();
    Ok(NewznabCapabilities {
        movie_params: params("movie-search"),
        tv_params: params("tv-search"),
        search_available: search.is_some_and(|search| search.attribute("available") == "yes"),
        limit: limits
            .and_then(|limits| limits.attribute("max").parse::<i32>().ok())
            .map_or(100, |max| max.clamp(1, 100)),
    })
}

/// `releases`: one page of a search answer.
pub fn releases(xml_text: &str, indexer: &UsenetIndexer) -> Result<NewznabPage, NewznabError> {
    let root = document(xml_text)?;
    if root.local_name() != "rss" {
        return Err(NewznabError::Other("Invalid indexer search response".into()));
    }
    let items = root.elements_named("item");
    let endpoint = endpoint_of(indexer)?;
    let results = items
        .iter()
        .filter_map(|item| {
            let text = |tag: &str| {
                item.elements_named(tag)
                    .into_iter()
                    .next()
                    .map(|element| element.text_content().trim().to_owned())
                    .unwrap_or_default()
            };
            let attributes: HashMap<String, String> = item
                .elements_locally_named("attr")
                .into_iter()
                .map(|attr| {
                    (
                        attr.attribute("name").to_lowercase(),
                        attr.attribute("value").to_owned(),
                    )
                })
                .collect();
            let enclosures = item.elements_named("enclosure");
            let enclosure = enclosures
                .iter()
                .find(|enclosure| enclosure.attribute("type").to_lowercase().contains("nzb"));
            let link = text("link");
            let download = enclosure
                .map(|enclosure| enclosure.attribute("url"))
                .filter(|url| !url.trim().is_empty())
                .map(str::to_owned)
                .or_else(|| (!link.trim().is_empty() && enclosures.is_empty()).then(|| link.clone()))?;
            let url = resolve_link(&endpoint, &download)?;
            let title = Some(text("title")).filter(|title| !title.trim().is_empty())?;
            let pub_date = text("pubDate");
            let published = [
                attributes.get("usenetdate").map(String::as_str),
                Some(pub_date.as_str()),
            ]
            .into_iter()
            .flatten()
            .find_map(dates::parse)
            .unwrap_or(0);
            let size = attributes
                .get("size")
                .and_then(|size| size.parse::<i64>().ok())
                .or_else(|| enclosure.and_then(|enclosure| enclosure.attribute("length").parse::<i64>().ok()))
                .unwrap_or(0)
                .max(0);
            let passworded = attributes
                .get("password")
                .is_some_and(|value| ["1", "2", "true", "yes"].contains(&value.to_lowercase().as_str()));
            Some(UsenetRelease::new(
                &title,
                &url,
                size,
                published,
                &indexer.id,
                &indexer.name,
                passworded,
            ))
        })
        .collect();
    let response = root.elements_locally_named("response").into_iter().next();
    Ok(NewznabPage {
        releases: results,
        total: response.and_then(|response| response.attribute("total").parse().ok()),
        items: items.len(),
    })
}

/// `requireSearchAnswer`: results accept the key, and so does a search refused only for its
/// parameters (Newznab 200-203). Anything else, such as a login page, fails.
pub fn require_search_answer(xml_text: &str) -> Result<(), NewznabError> {
    match document(xml_text) {
        Err(NewznabError::UnsupportedSearch) => Ok(()),
        Err(error) => Err(error),
        Ok(root) if root.local_name() == "rss" => Ok(()),
        Ok(_) => Err(NewznabError::Other("Invalid indexer search response".into())),
    }
}

/// `throwIfKnownError`: some indexers pair an HTTP error status with a Newznab quota or
/// authentication error document.
pub fn known_error(xml_text: &str) -> Option<NewznabError> {
    match document(xml_text) {
        Err(error @ (NewznabError::Quota | NewznabError::Auth)) => Some(error),
        _ => None,
    }
}

// ---- Matching ----

struct MatchPatterns {
    release_year: Fancy,
    episodes: [Fancy; 2],
    release_tag: Fancy,
    next_episode: Regex,
    clock_name: Fancy,
    season: Fancy,
    season_range: Fancy,
    year: Regex,
    episode_number: Regex,
    resolution_word: Regex,
    day_or_month: Regex,
    placeholder_episode: Regex,
    release_marker: Regex,
}

/// `MORE_EPISODES`: the episodes after the first — E02E03 lists them, -E03 or -03 spans a range.
const MORE_EPISODES: &str = r"((?:(?:[ ._]*E|[ ._]*-[ ._]*E?)\d{1,3})+(?=$|[ ._-]))?";
const MAX_SEASON_SPAN: i32 = 50;

static MATCH: LazyLock<MatchPatterns> = LazyLock::new(|| {
    MatchPatterns {
    release_year: Fancy::new(r"(?<![\p{L}\p{N}])((?:19|20)\d{2})(?![\p{L}\p{N}])"),
    episodes: [
        Fancy::new(&format!(r"(?i)S(\d{{1,3}})[ ._-]*E(\d{{1,3}})(?!\d){MORE_EPISODES}")),
        Fancy::new(&format!(r"(?i)(?<!\d)(\d{{1,2}})x(\d{{1,3}})(?!\d){MORE_EPISODES}")),
    ],
    release_tag: Fancy::new(
        r"(?i)(?:^|[ ._-])(?:(?:2160|1080|720|576|480)[pi]|4k|uhd|web-?dl|web-?rip|blu-?ray|bdrip|hdtv|remux|[xh][ .]?26[45]|hevc|proper|repack)(?=$|[ ._-])",
    ),
    next_episode: Regex::new(r"(?i)([ ._]*-[ ._]*E?|[ ._]*E)(\d{1,3})").expect("next episode"),
    clock_name: Fancy::new(r"(?i)^[ ._-]*\d{1,2}[ ._:-]\d{2}[ ._-]*[AP]\.?M(?![A-Z])"),
    season: Fancy::new(r"(?i)(?:^|[ ._-])(?:S|Season[ ._-]*)(\d{1,3})(?=$|[ ._-])"),
    season_range: Fancy::new(
        r"(?i)(?:^|[ ._-])(?:S|Season[ ._-]*)(\d{1,3})[ ._]*-[ ._]*(?:S|Season[ ._-]*)?(\d{1,3})(?=$|[ ._-])",
    ),
    year: Regex::new(r"^(?:19|20)\d{2}$").expect("year"),
    episode_number: Regex::new(r"^(?:s\d{1,3}(?:e\d{1,4})*|e\d{1,4}|ep\d{1,4}|\d{1,2}x\d{1,3})$").expect("episode"),
    resolution_word: Regex::new(r"^(?:\d{3,4}[pi]|[48]k)$").expect("resolution word"),
    day_or_month: Regex::new(r"^\d{1,2}$").expect("day or month"),
    placeholder_episode: Regex::new(r"^episode \d+$").expect("placeholder"),
    release_marker: Regex::new(
        r"^(?:(?:19|20)\d{2}|s\d{1,3}(?:e\d{1,4})*|e\d{1,4}|\d{1,2}x\d{1,3}|\d{3,4}[pi]|[48]k|\d{1,2}bit|season|complete)$",
    )
    .expect("release marker"),
}
});

const ARTICLES: [&str; 3] = ["the", "a", "an"];
/// How many votes an older series of a name needs for its releases to be thought posted.
pub const MIN_NAMESAKE_VOTES: i32 = 10;
/// How many times the votes of a newer series of its name an older one needs for bare names to be its.
pub const NAMESAKE_VOTE_RATIO: i64 = 10;
const LATER_NAMESAKE_VOTE_RATIO: i64 = 2;
const NEW_RELEASES_MS: i64 = 90 * 24 * 60 * 60 * 1000;
const BETTER_KNOWN_LATER_RATIO: i64 = 2;
const AIR_DAY_MARGIN_MS: i64 = 2 * 24 * 60 * 60 * 1000;

/// `RELEASE_TAGS`: words that start the tags of a release name.
const RELEASE_TAGS: &[&str] = &[
    "german",
    "french",
    "truefrench",
    "vostfr",
    "ita",
    "italian",
    "spanish",
    "castellano",
    "latino",
    "multi",
    "dl",
    "dual",
    "dubbed",
    "subbed",
    "nordic",
    "dutch",
    "polish",
    "russian",
    "hindi",
    "korean",
    "japanese",
    "bluray",
    "bdrip",
    "brrip",
    "webrip",
    "web",
    "webdl",
    "hdtv",
    "hdrip",
    "dvdrip",
    "dvd",
    "remux",
    "uhd",
    "hdr",
    "hdr10",
    "dv",
    "dovi",
    "sdr",
    "x264",
    "x265",
    "h264",
    "h265",
    "hevc",
    "avc",
    "xvid",
    "av1",
    "imax",
    "extended",
    "unrated",
    "remastered",
    "proper",
    "repack",
    "internal",
    "limited",
    "directors",
    "uncut",
    "theatrical",
    "cam",
    "ts",
    "telesync",
    "hdcam",
    "dvdscr",
    "screener",
    "3d",
    "amzn",
    "nf",
    "dsnp",
    "hmax",
    "atvp",
    "us",
    "uk",
    "au",
    "ca",
    "nz",
];

fn is_release_tag(word: &str) -> bool {
    RELEASE_TAGS.contains(&word)
}

fn country_tag(word: &str) -> Option<&'static str> {
    match word {
        "us" => Some("US"),
        "uk" => Some("GB"),
        "au" => Some("AU"),
        "ca" => Some("CA"),
        "nz" => Some("NZ"),
        _ => None,
    }
}

/// `releaseSpelling`: spells `value` the way release names do — Latin letters without accents and
/// no apostrophes. `umlauts` writes ä, ö, ü and ø as ae, oe, ue and oe; otherwise as a, o, u, o.
pub fn release_spelling(value: &str, umlauts: bool) -> String {
    let mut letters = String::with_capacity(value.len());
    for c in value.chars() {
        let lower = c.to_lowercase().next().unwrap_or(c);
        let umlaut = if umlauts {
            match lower {
                'ä' => Some("ae"),
                'ö' => Some("oe"),
                'ü' => Some("ue"),
                'ø' => Some("oe"),
                _ => None,
            }
        } else {
            None
        };
        let spelled = umlaut.or(match lower {
            'ß' => Some("ss"),
            'æ' => Some("ae"),
            'œ' => Some("oe"),
            'ø' => Some("o"),
            'đ' => Some("d"),
            'ð' => Some("d"),
            'ł' => Some("l"),
            'þ' => Some("th"),
            'ı' => Some("i"),
            _ => None,
        });
        match spelled {
            None => letters.push(c),
            Some(spelled) if c.is_uppercase() => {
                let mut chars = spelled.chars();
                if let Some(first) = chars.next() {
                    letters.extend(first.to_uppercase());
                    letters.push_str(chars.as_str());
                }
            }
            Some(spelled) => letters.push_str(spelled),
        }
    }
    // Only marks on Latin letters: in other scripts (kana voicing) they are part of the letter.
    let unaccented = without_latin_marks(&decomposed(&letters));
    APOSTROPHES.replace_all(&composed(&unaccented), "").into_owned()
}

fn without_latin_marks(decomposed: &str) -> String {
    let mut out = String::with_capacity(decomposed.len());
    let mut after_latin = false;
    for c in decomposed.chars() {
        if is_combining_mark(c) {
            if !after_latin {
                out.push(c);
            }
        } else {
            after_latin = is_latin_letter(c);
            out.push(c);
        }
    }
    out
}

/// `words`: lowercase words of a title or release name, for comparing one with the other.
fn words(value: &str, umlauts: bool) -> String {
    let spelled = release_spelling(value, umlauts)
        .to_lowercase()
        .replace('&', " and ");
    NON_WORD.replace_all(&spelled, " ").trim().to_owned()
}

/// `hasLatinLetter`: whether `value` has a Latin letter, the script indexers search and name
/// releases in.
pub fn has_latin_letter(value: &str) -> bool {
    value.chars().any(is_latin_letter)
}

fn split_words(value: &str) -> Vec<String> {
    value.split(' ').map(str::to_owned).collect()
}

/// `contradictsYear`: whether `release` names only years more than one from `year`. Year-like
/// `title_words` (Blade Runner 2049, 1917) are not release years.
fn contradicts_year(release: &str, year: i32, title_words: &[String]) -> bool {
    let years: Vec<String> = MATCH
        .release_year
        .captures_iter(release)
        .into_iter()
        .filter_map(|captures| captures.get(1).map(|m| m.as_str().to_owned()))
        .collect();
    !years.iter().any(|found| {
        found
            .parse::<i32>()
            .is_ok_and(|found| (year - 1..=year + 1).contains(&found))
    }) && years.iter().any(|found| !title_words.contains(found))
}

fn title_variants(request: &UsenetSearchRequest) -> Vec<Vec<String>> {
    let mut variants: Vec<String> = Vec::new();
    for title in [&request.title, &request.original_title].into_iter().flatten() {
        for spelled in [words(title, true), words(title, false)] {
            if !spelled.is_empty() && !variants.contains(&spelled) {
                variants.push(spelled);
            }
        }
    }
    variants.iter().map(|title| split_words(title)).collect()
}

/// `matches`: aggregators may fall back to text search; contradictory filename metadata is
/// rejected. `require_numbering` rejects unnumbered series releases, which only an episode search
/// vouches for.
pub fn matches(
    release: &UsenetRelease,
    request: &UsenetSearchRequest,
    id_search: bool,
    require_numbering: bool,
) -> bool {
    // Umlauts are posted both ways: König as Koenig or Konig.
    let titles = title_variants(request);
    if !id_search {
        let name = split_words(&words(&release.title, true));
        let Some(title) = titles
            .iter()
            .find(|title| is_named_as(&name, title, request.series))
        else {
            return false;
        };
        if !request.series
            && let Some(year) = request.year
            && contradicts_year(&release.title, year, title)
        {
            return false;
        }
    } else if !request.series
        && let Some(year) = request.year
    {
        // Indexers mis-tag IDs too: a 2011 sequel filed under the 2001 film. The name's year decides.
        let all: Vec<String> = titles.iter().flatten().cloned().collect();
        if contradicts_year(&release.title, year, &all) {
            return false;
        }
    }
    if request.series {
        let episodes: Vec<fancy_regex::Captures<'_>> = MATCH
            .episodes
            .iter()
            .flat_map(|pattern| pattern.captures_iter(&release.title))
            .collect();
        if !episodes.is_empty() {
            return episodes.iter().any(|captures| {
                captures[1].parse::<i32>().ok() == request.season
                    && request
                        .episode
                        .is_some_and(|episode| names(episode, captures, &release.title))
            });
        }
        // A pack's seasons, ranges spanned (S01-S10 holds S05), as its size per episode counts them.
        if !release.pack_seasons.is_empty() {
            return request
                .season
                .is_some_and(|season| release.pack_seasons.contains(&season));
        }
        // Obfuscated ID-matched releases rely on the engine's file selection.
        return id_search && !require_numbering;
    }
    true
}

/// `idResultsOf`: the `releases` of a movie's ID search that are of `movie`, by the year and the
/// title their names give.
pub fn id_results_of(movie: &UsenetSearchRequest, releases: Vec<UsenetRelease>) -> Vec<UsenetRelease> {
    let of_year: Vec<UsenetRelease> = releases
        .into_iter()
        .filter(|release| matches(release, movie, true, false))
        .collect();
    let Some(others) = &movie.other_titles else {
        return of_year;
    };
    let own_names: Vec<String> = [&movie.title, &movie.original_title]
        .into_iter()
        .flatten()
        .cloned()
        .collect();
    let own = name_words(&own_names);
    if own.is_empty() {
        return of_year;
    }
    let mut names = own.clone();
    for name in name_words(others) {
        if !names.contains(&name) {
            names.push(name);
        }
    }
    of_year
        .into_iter()
        .filter(|release| {
            let title = title_words(&release.title);
            title.is_empty()
                || names
                    .iter()
                    .any(|name| title.iter().filter(|word| name.contains(*word)).count() * 2 > name.len())
                || own
                    .iter()
                    .any(|name| title.iter().filter(|word| name.contains(*word)).count() * 2 > title.len())
        })
        .collect()
}

/// `seriesResultsOf`: the `releases` of a series' episode that its name does not give to another
/// series of its name. Every name passes when its year is unknown.
pub fn series_results_of(show: &UsenetSearchRequest, releases: Vec<UsenetRelease>) -> Vec<UsenetRelease> {
    if show.year.is_none() {
        return releases;
    }
    let titles = series_titles(show);
    releases
        .into_iter()
        .filter(|release| series_name(release, show, &titles) != SeriesName::Another)
        .collect()
}

/// `withoutNamesakeReleases`: when `show` is the newer of two series of its name and the older one
/// is by far the better known, the bare names are the older one's. Never empties the list.
pub fn without_namesake_releases(
    show: &UsenetSearchRequest,
    releases: Vec<UsenetRelease>,
) -> Vec<UsenetRelease> {
    let (Some(year), Some(votes)) = (show.year, show.votes) else {
        return releases;
    };
    let newer = show.namesakes.iter().flatten().any(|namesake| {
        namesake.year.is_some_and(|older| older < year)
            && namesake.votes >= MIN_NAMESAKE_VOTES
            && i64::from(namesake.votes) >= i64::from(votes) * NAMESAKE_VOTE_RATIO
    });
    if !newer {
        return releases;
    }
    let titles = series_titles(show);
    let names: HashMap<String, SeriesName> = releases
        .iter()
        .map(|release| (release.nzb_url.clone(), series_name(release, show, &titles)))
        .collect();
    if !names.values().any(|name| *name == SeriesName::Own) {
        return releases;
    }
    releases
        .into_iter()
        .filter(|release| names.get(&release.nzb_url) != Some(&SeriesName::Bare))
        .collect()
}

/// `sameName`: whether `name` is `title` as release names spell both.
pub fn same_name(name: Option<&str>, title: &str) -> bool {
    name.is_some_and(|name| {
        let spelled = words(name, true);
        !spelled.is_empty() && spelled == words(title, true)
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SeriesName {
    Own,
    Dated,
    Bare,
    Another,
    Unknown,
}

fn series_titles(show: &UsenetSearchRequest) -> Vec<Vec<String>> {
    title_variants(&UsenetSearchRequest {
        title: show.title.clone(),
        original_title: show.original_title.clone(),
        ..Default::default()
    })
}

fn series_name(release: &UsenetRelease, show: &UsenetSearchRequest, titles: &[Vec<String>]) -> SeriesName {
    let name: Vec<String> = split_words(&words(&release.title, true))
        .into_iter()
        .filter(|word| !word.is_empty())
        .collect();
    let own: HashSet<&str> = titles.iter().flatten().map(String::as_str).collect();
    let marker = name
        .iter()
        .position(|word| MATCH.episode_number.is_match(word) || word == "season");
    let head: Vec<&String> = match marker {
        Some(marker) => name[..marker].iter().collect(),
        None => name
            .iter()
            .take_while(|word| !is_release_tag(word) && !MATCH.resolution_word.is_match(word))
            .collect(),
    };
    let year_at = |i: usize| -> Option<i32> {
        let word = name
            .get(i)
            .filter(|word| MATCH.year.is_match(word) && !own.contains(word.as_str()))?;
        let next = name.get(i + 1);
        if next.is_some_and(|next| MATCH.year.is_match(next)) {
            return None;
        }
        if i > 0 && MATCH.year.is_match(&name[i - 1]) && !own.contains(name[i - 1].as_str()) {
            return None;
        }
        let date = next.is_some_and(|next| MATCH.day_or_month.is_match(next))
            && name
                .get(i + 2)
                .is_some_and(|word| MATCH.day_or_month.is_match(word));
        if date { None } else { word.parse().ok() }
    };
    let title_years: Vec<i32> = (0..head.len()).filter_map(year_at).collect();
    let mut years = title_years.clone();
    if let Some(marker) = marker {
        let mut next = marker;
        while next < name.len() && MATCH.episode_number.is_match(&name[next]) {
            next += 1;
        }
        if let Some(year) = year_at(next) {
            years.push(year);
        }
    }
    let countries: Vec<&str> = head
        .iter()
        .filter(|word| !own.contains(word.as_str()))
        .filter_map(|word| country_tag(word))
        .collect();
    let first = show.year;
    let fits = |year: i32| match first {
        None => true,
        Some(first) => match show.season_year {
            Some(season_year) => [first, season_year].iter().any(|known| (year - known).abs() <= 1),
            None => year >= first - 1 && show.last_year.is_none_or(|last| year <= last.max(first) + 1),
        },
    };
    let country_own = countries.iter().any(|country| show.countries.contains(*country));
    let another_year =
        !years.is_empty() && !years.iter().any(|year| fits(*year)) && release.pack_seasons.len() <= 1;
    let another_country = !countries.is_empty()
        && !country_own
        && !show.countries.is_empty()
        && show
            .namesakes
            .as_ref()
            .is_some_and(|namesakes| !namesakes.is_empty());
    if another_year || another_country {
        SeriesName::Another
    } else if !titles.iter().any(|title| is_named_as(&name, title, true)) {
        SeriesName::Unknown
    } else if title_years.iter().any(|year| fits(*year)) || country_own {
        SeriesName::Own
    } else if !years.is_empty() {
        SeriesName::Dated
    } else {
        bare_name(release, show, &name, marker)
    }
}

/// `bareName`: whose a bare name is when a series of its name has the searched episode too.
fn bare_name(
    release: &UsenetRelease,
    show: &UsenetSearchRequest,
    name: &[String],
    marker: Option<usize>,
) -> SeriesName {
    let Some(own) = &show.episode_facts else {
        return SeriesName::Bare;
    };
    let namesakes: Vec<&UsenetNamesake> = show
        .namesakes
        .iter()
        .flatten()
        .filter(|namesake| namesake.episode.is_some())
        .collect();
    let others: Vec<&UsenetEpisodeFacts> = namesakes
        .iter()
        .filter_map(|namesake| namesake.episode.as_ref())
        .collect();
    if others.is_empty() {
        return SeriesName::Bare;
    }
    // Release names give the episode's name right after its number.
    let after: Vec<&String> = match marker {
        Some(marker) if release.pack_seasons.is_empty() => name[marker..]
            .iter()
            .skip_while(|word| MATCH.episode_number.is_match(word))
            .collect(),
        _ => Vec::new(),
    };
    let named = |episode: &UsenetEpisodeFacts| -> bool {
        let Some(title) = episode
            .name
            .as_ref()
            .map(|name| words(name, true))
            .filter(|name| !name.is_empty() && !MATCH.placeholder_episode.is_match(name))
        else {
            return false;
        };
        let title = split_words(&title);
        after.len() >= title.len() && after[..title.len()].iter().zip(&title).all(|(a, b)| *a == b)
    };
    let own_name = named(own);
    if own_name != others.iter().any(|other| named(other)) {
        return if own_name {
            SeriesName::Own
        } else {
            SeriesName::Another
        };
    }
    let Some(aired) = own.aired else {
        return SeriesName::Bare;
    };
    let posted = release.published_at;
    if posted <= 0 {
        return SeriesName::Bare;
    }
    if release.pack_seasons.len() > 1 {
        return SeriesName::Bare;
    }
    let votes = show.votes;
    let another = namesakes.iter().any(|other| {
        let Some(other_aired) = other.episode.as_ref().and_then(|episode| episode.aired) else {
            return false;
        };
        if other_aired - aired > AIR_DAY_MARGIN_MS {
            posted >= other_aired - AIR_DAY_MARGIN_MS
                && votes.is_some_and(|votes| {
                    i64::from(other.votes) >= i64::from(votes) * BETTER_KNOWN_LATER_RATIO
                        || posted < other_aired + NEW_RELEASES_MS
                            && i64::from(other.votes) * LATER_NAMESAKE_VOTE_RATIO >= i64::from(votes)
                })
        } else if aired - other_aired > AIR_DAY_MARGIN_MS {
            posted < aired - AIR_DAY_MARGIN_MS
        } else {
            false
        }
    });
    if another {
        SeriesName::Another
    } else {
        SeriesName::Bare
    }
}

/// `nameWords`: the words of each of `names` as releases spell them, articles left out.
fn name_words(names: &[String]) -> Vec<BTreeSet<String>> {
    let mut out: Vec<BTreeSet<String>> = Vec::new();
    for name in names {
        let ascii: String = name
            .chars()
            .filter(|c| (*c as u32) < 128 || !c.is_alphabetic())
            .collect();
        for spelled in [words(name, true), words(name, false), words(&ascii, true)] {
            let set: BTreeSet<String> = spelled
                .split(' ')
                .filter(|word| !word.is_empty() && !ARTICLES.contains(word))
                .map(str::to_owned)
                .collect();
            if set.iter().any(|word| word.chars().any(char::is_alphabetic)) && !out.contains(&set) {
                out.push(set);
            }
        }
    }
    out
}

/// `titleWords`: the words of the title a release name gives before its year or first tag,
/// articles left out. None when the name gives no year, as obfuscated names do.
fn title_words(release: &str) -> BTreeSet<String> {
    if !MATCH.release_year.is_match(release) {
        return BTreeSet::new();
    }
    words(release, true)
        .split(' ')
        .take_while(|word| !word.is_empty() && !is_release_tag(word) && !MATCH.release_marker.is_match(word))
        .filter(|word| !ARTICLES.contains(word))
        .map(str::to_owned)
        .collect()
}

/// `isNamedAs`: whether release `name` is named after `title` rather than after another title that
/// contains it.
fn is_named_as(name: &[String], title: &[String], series: bool) -> bool {
    if title.len() > name.len() {
        return false;
    }
    (0..=name.len() - title.len()).any(|i| {
        if name[i..i + title.len()] != *title {
            return false;
        }
        let before = &name[..i];
        if series && title.len() == 1 {
            let prefix: Vec<&String> = before
                .iter()
                .filter(|word| !word.chars().all(|c| c.is_ascii_digit()))
                .collect();
            if prefix.len() > 1 || prefix.len() == 1 && ARTICLES.contains(&prefix[0].as_str()) {
                return false;
            }
        }
        let leading = if series {
            !before.iter().any(|word| MATCH.episode_number.is_match(word))
                && (title.len() > 1
                    || before.is_empty()
                    || before.iter().any(|word| !ARTICLES.contains(&word.as_str())))
        } else {
            before.iter().all(|word| ARTICLES.contains(&word.as_str()))
        };
        let after = &name[i + title.len()..];
        let marker = after
            .iter()
            .position(|word| is_release_tag(word) || MATCH.release_marker.is_match(word));
        let trailing = marker == Some(0)
            || after.is_empty()
            || (!series && marker.is_some_and(|marker| marker > 0 && MATCH.year.is_match(&after[marker])));
        leading && trailing
    })
}

/// `episodeTemplate`: a one-episode title with its episode left out, and that episode: an
/// upload's other episodes share the first. Titles naming several episodes, or none, have none.
pub fn episode_template(title: &str) -> Option<(String, i32)> {
    let matches: Vec<fancy_regex::Captures<'_>> = MATCH
        .episodes
        .iter()
        .flat_map(|pattern| pattern.captures_iter(title))
        .collect();
    if matches.len() != 1 {
        return None;
    }
    let captures = &matches[0];
    if !more_episodes(captures, title).is_empty() {
        return None;
    }
    let whole = captures.get(0)?;
    // The episode's own name, between its number and the first technical tag, differs per episode.
    let rest = &title[whole.end()..];
    let tags = MATCH
        .release_tag
        .find(rest)
        .map_or(rest, |tag| &rest[tag.start()..]);
    let season: i32 = captures[1].parse().ok()?;
    let episode: i32 = captures[2].parse().ok()?;
    Some((format!("{}S{season}E?{tags}", &title[..whole.start()]), episode))
}

/// `packSeasons`: the seasons a release title names without naming an episode — a season pack.
pub fn pack_seasons(title: &str) -> Vec<i32> {
    if MATCH.episodes.iter().any(|pattern| pattern.is_match(title)) {
        return Vec::new();
    }
    let mut seasons: Vec<i32> = Vec::new();
    let mut add = |season: i32| {
        if !seasons.contains(&season) {
            seasons.push(season);
        }
    };
    for captures in MATCH.season_range.captures_iter(title) {
        let (Ok(first), Ok(last)) = (captures[1].parse::<i32>(), captures[2].parse::<i32>()) else {
            continue;
        };
        if last > first && last - first < MAX_SEASON_SPAN {
            (first..=last).for_each(&mut add);
        } else {
            add(first);
            add(last);
        }
    }
    for captures in MATCH.season.captures_iter(title) {
        if let Ok(season) = captures[1].parse::<i32>() {
            add(season);
        }
    }
    seasons
}

/// `names`: whether a release numbered by `captures` in `title` holds `episode`.
fn names(episode: i32, captures: &fancy_regex::Captures<'_>, title: &str) -> bool {
    let Ok(mut previous) = captures[2].parse::<i32>() else {
        return false;
    };
    if episode == previous {
        return true;
    }
    for (number, ranged) in more_episodes(captures, title) {
        if episode == number || ranged && (previous..=number).contains(&episode) {
            return true;
        }
        previous = number;
    }
    false
}

/// `moreEpisodes`: the episodes `captures` numbers after its first, and whether a hyphen spans to
/// each.
fn more_episodes(captures: &fancy_regex::Captures<'_>, title: &str) -> Vec<(i32, bool)> {
    let first = captures.get(2).map_or("", |m| m.as_str());
    let more = captures.get(3).map_or("", |m| m.as_str());
    let Some(whole) = captures.get(0) else {
        return Vec::new();
    };
    // The first episode's number ends where the further ones begin, at the end of the match.
    let first_end = whole.end() - more.len();
    if MATCH.clock_name.is_match(&title[first_end..]) {
        return Vec::new();
    }
    let Ok(mut previous) = first.parse::<i32>() else {
        return Vec::new();
    };
    let mut episodes = Vec::new();
    for next in MATCH.next_episode.captures_iter(more) {
        let separator = &next[1];
        let Ok(number) = next[2].parse::<i32>() else {
            break;
        };
        let marked = separator.to_lowercase().contains('e');
        if number <= previous || !marked && next[2].len() < first.len() {
            break;
        }
        episodes.push((number, separator.contains('-')));
        previous = number;
    }
    episodes
}

// ---- Arranging ----

fn duplicate_name(release: &UsenetRelease) -> String {
    NON_WORD
        .replace_all(&release.title.to_lowercase(), " ")
        .trim()
        .to_owned()
}

/// `withoutDuplicates`: keeps one copy of a release found by several indexers — the one from the
/// highest indexer priority (then list order) that passes the filters.
pub fn without_duplicates(
    releases: Vec<UsenetRelease>,
    config: &UsenetSourceConfiguration,
    now: i64,
    season_episodes: Option<&HashMap<i32, i32>>,
    series: bool,
) -> Vec<UsenetRelease> {
    let order: HashMap<&str, usize> = config
        .indexers
        .iter()
        .enumerate()
        .map(|(index, indexer)| (indexer.id.as_str(), index))
        .collect();
    let mut groups: Vec<(String, Vec<UsenetRelease>)> = Vec::new();
    for release in releases {
        let name = duplicate_name(&release);
        match groups.iter_mut().find(|(known, _)| *known == name) {
            Some((_, copies)) => copies.push(release),
            None => groups.push((name, vec![release])),
        }
    }
    groups
        .into_iter()
        .filter_map(|(_, copies)| {
            // A preferred copy hidden by a filter (no size, passworded) must not hide the others.
            let passing: Vec<&UsenetRelease> = copies
                .iter()
                .filter(|copy| {
                    !arrange(
                        vec![(*copy).clone()],
                        config,
                        now,
                        season_episodes,
                        series,
                        &|_| 0,
                    )
                    .is_empty()
                })
                .collect();
            let pool: Vec<&UsenetRelease> = if passing.is_empty() {
                copies.iter().collect()
            } else {
                passing
            };
            pool.into_iter()
                .min_by_key(|copy| order.get(copy.indexer_id.as_str()).copied().unwrap_or(usize::MAX))
                .cloned()
        })
        .collect()
}

/// `arrange`: filters, then sorts by the profile or the sort setting. `rank` orders before the
/// sort and before the result limit, so releases known to play are never the ones cut.
pub fn arrange(
    releases: Vec<UsenetRelease>,
    config: &UsenetSourceConfiguration,
    now: i64,
    season_episodes: Option<&HashMap<i32, i32>>,
    series: bool,
    rank: &dyn Fn(&UsenetRelease) -> i32,
) -> Vec<UsenetRelease> {
    // Indexers of equal priority tie, so their results mix.
    let priority: HashMap<&str, i32> = config
        .indexers
        .iter()
        .map(|indexer| (indexer.id.as_str(), indexer.priority))
        .collect();
    let priority_of = |release: &UsenetRelease| {
        priority
            .get(release.indexer_id.as_str())
            .copied()
            .unwrap_or(i32::MAX)
    };
    let max_bytes = i64::from(config.max_size_gb) * 1024 * 1024 * 1024;
    let filtered: Vec<UsenetRelease> = releases
        .into_iter()
        .filter(|release| {
            let size = release.episode_size(season_episodes);
            !release.passworded
                && (!config.exclude_low_quality || !release.low_quality)
                && (!config.exclude_full_disc || !release.full_disc)
                && (config.min_resolution == 0 || release.resolution >= config.min_resolution)
                && (config.max_size_gb == 0 || (1..=max_bytes).contains(&size))
                && (config.max_age_days == 0
                    || release.published_at > 0
                        && now - release.published_at <= i64::from(config.max_age_days) * 86_400_000)
        })
        .collect();
    if let Some(profile) = config.ranking.profile()
        && let Ok(engine) = engine_for(&profile)
    {
        let use_languages = !profile.preferred_languages.is_empty()
            || profile.rules.iter().any(|rule| {
                rule.enabled
                    && rule
                        .conditions
                        .iter()
                        .any(|condition| condition.field == StreamRankingField::Language)
            });
        let mut seen = HashSet::new();
        let candidates = filtered
            .into_iter()
            .filter(|release| seen.insert(release.nzb_url.clone()))
            .map(|release| {
                let per_episode_known = release.pack_seasons.is_empty()
                    || release.pack_seasons.iter().all(|season| {
                        season_episodes
                            .and_then(|counts| counts.get(season))
                            .copied()
                            .unwrap_or(0)
                            > 0
                    });
                let size = release.episode_size(season_episodes);
                let facts = release.ranking_facts().with_search_facts(
                    use_languages.then(|| release.ranking_facts().languages().to_vec()),
                    (size > 0 && per_episode_known).then_some(size),
                    (release.published_at > 0).then_some(release.published_at),
                    &release.indexer_name,
                    if series { "series" } else { "movie" },
                );
                StreamRankingCandidate {
                    key: release.nzb_url.clone(),
                    reliability: rank(&release),
                    indexer_order: priority_of(&release),
                    facts,
                    value: release,
                }
            })
            .collect();
        return engine
            .rank(candidates, now)
            .into_iter()
            .take(config.result_limit())
            .map(|result| result.candidate.value)
            .collect();
    }
    let shown = |release: &UsenetRelease| size_as_shown(release.episode_size(season_episodes));
    let mut sorted = filtered;
    sorted.sort_by(|a, b| {
        let primary = match config.sort {
            // Within a resolution the larger release first, as with Largest first; indexer
            // priority only breaks ties.
            UsenetSort::Quality => b.resolution.cmp(&a.resolution).then(shown(b).cmp(&shown(a))),
            UsenetSort::Largest => shown(b).cmp(&shown(a)),
            UsenetSort::Smallest => {
                let key = |release: &UsenetRelease| {
                    if release.episode_size(season_episodes) > 0 {
                        shown(release)
                    } else {
                        i64::MAX
                    }
                };
                key(a).cmp(&key(b))
            }
            UsenetSort::Newest => b.published_at.cmp(&a.published_at),
            UsenetSort::Indexer => priority_of(a).cmp(&priority_of(b)),
        };
        rank(a)
            .cmp(&rank(b))
            .then(primary)
            .then(priority_of(a).cmp(&priority_of(b)))
            .then(b.resolution.cmp(&a.resolution))
            .then(
                b.episode_size(season_episodes)
                    .cmp(&a.episode_size(season_episodes)),
            )
            .then(a.title.cmp(&b.title))
            .then(a.nzb_url.cmp(&b.nzb_url))
    });
    let mut seen = HashSet::new();
    sorted
        .into_iter()
        .filter(|release| seen.insert(release.nzb_url.clone()))
        .take(config.result_limit())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn indexer() -> UsenetIndexer {
        UsenetIndexer {
            id: "i1".into(),
            name: "Indexer".into(),
            api_url: "https://indexer.example".into(),
            api_key: "KEY".into(),
            api_path: "/api".into(),
            ..Default::default()
        }
    }

    fn release(title: &str) -> UsenetRelease {
        UsenetRelease::new(
            title,
            &format!("https://indexer.example/get/{title}"),
            1,
            0,
            "i1",
            "Indexer",
            false,
        )
    }

    fn movie() -> UsenetSearchRequest {
        UsenetSearchRequest {
            imdb_id: Some("tt0816692".into()),
            title: Some("Interstellar".into()),
            year: Some(2014),
            ..Default::default()
        }
    }

    // `NewznabProtocolTest`.
    #[test]
    fn search_urls_prefer_ids_and_number_episodes() {
        let caps = NewznabCapabilities::default();
        let url = search_url(&indexer(), &movie(), &caps, 0, false)
            .unwrap()
            .unwrap();
        assert_eq!(query_parameter(&url, "t").as_deref(), Some("movie"));
        assert_eq!(query_parameter(&url, "imdbid").as_deref(), Some("0816692"));
        assert_eq!(query_parameter(&url, "apikey").as_deref(), Some("KEY"));
        assert_eq!(query_parameter(&url, "cat").as_deref(), Some("2000"));
        assert!(is_id_search(&url));
        let show = UsenetSearchRequest {
            title: Some("Marvel's Daredevil".into()),
            season: Some(1),
            episode: Some(2),
            series: true,
            ..Default::default()
        };
        let text_caps = NewznabCapabilities {
            tv_params: ["q", "season", "ep"].into_iter().map(str::to_owned).collect(),
            ..Default::default()
        };
        let url = search_url(&indexer(), &show, &text_caps, 100, false)
            .unwrap()
            .unwrap();
        assert_eq!(
            query_parameter(&url, "q").as_deref(),
            Some("Marvels Daredevil S01E02")
        );
        assert_eq!(query_parameter(&url, "offset").as_deref(), Some("100"));
        assert!(!is_id_search(&url));
        // Season-wide text searches are too broad to share.
        assert!(
            search_url(&indexer(), &show, &text_caps, 0, true)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn answers_parse_into_releases() {
        let caps = capabilities(
            r#"<caps><limits max="50"/><searching><search available="yes"/><tv-search available="yes" supportedParams="q,season,ep,tvdbid"/><movie-search available="no" supportedParams="q"/></searching></caps>"#,
        )
        .unwrap();
        assert_eq!(caps.limit, 50);
        assert!(caps.tv_params.contains("tvdbid"));
        assert!(caps.movie_params.is_empty());
        let page = releases(
            r#"<rss xmlns:newznab="urn:x-newznab"><channel>
            <newznab:response offset="0" total="2"/>
            <item><title>Interstellar.2014.1080p.BluRay.x264-GRP</title><link>https://indexer.example/getnzb?id=1&amp;apikey=KEY</link>
            <pubDate>Sat, 01 Feb 2025 10:00:00 +0000</pubDate><newznab:attr name="size" value="1073741824"/></item>
            <item><title>No link</title></item></channel></rss>"#,
            &indexer(),
        )
        .unwrap();
        assert_eq!(page.items, 2);
        assert_eq!(page.total, Some(2));
        assert_eq!(page.releases.len(), 1);
        assert_eq!(page.releases[0].size, 1_073_741_824);
        assert_eq!(page.releases[0].resolution, 1080);
        assert_eq!(
            page.releases[0].nzb_url,
            "https://indexer.example/getnzb?id=1&apikey=KEY"
        );
        assert_eq!(
            capabilities("<error code=\"100\" description=\"x\"/>").unwrap_err(),
            NewznabError::Auth
        );
        assert_eq!(
            capabilities("<error code=\"429\"/>").unwrap_err(),
            NewznabError::Quota
        );
        assert!(require_search_answer("<error code=\"201\"/>").is_ok());
        assert!(require_search_answer("<html><body>login</body></html>").is_err());
    }

    #[test]
    fn text_results_must_be_named_after_the_title() {
        let request = movie();
        assert!(matches(
            &release("Interstellar.2014.1080p.BluRay-GRP"),
            &request,
            false,
            false
        ));
        assert!(!matches(
            &release("The.Science.of.Interstellar.2014.1080p-GRP"),
            &request,
            false,
            false
        ));
        assert!(!matches(
            &release("Interstellar.1999.1080p-GRP"),
            &request,
            false,
            false
        ));
        assert!(matches(
            &release("Interstellar.2015.1080p-GRP"),
            &request,
            false,
            false
        ));
        // An ID search trusts the ID, but not a contradicting year.
        assert!(matches(&release("abc123obfuscated"), &request, true, false));
        assert!(!matches(
            &release("Something.2001.1080p-GRP"),
            &request,
            true,
            false
        ));
    }

    #[test]
    fn episodes_ranges_and_packs() {
        let show = UsenetSearchRequest {
            title: Some("Show".into()),
            season: Some(1),
            episode: Some(3),
            series: true,
            ..Default::default()
        };
        assert!(matches(&release("Show.S01E01-E05.1080p"), &show, true, false));
        assert!(!matches(&release("Show.S01E01E05.1080p"), &show, true, false));
        assert!(matches(&release("Show.S01.1080p.WEB"), &show, true, false));
        assert!(!matches(&release("Show.S02.1080p.WEB"), &show, true, false));
        assert!(matches(
            &release("Show.S01-S03.1080p"),
            &UsenetSearchRequest {
                season: Some(2),
                ..show.clone()
            },
            true,
            false
        ));
        assert!(!matches(&release("obfuscated"), &show, true, true));
        assert_eq!(pack_seasons("Show.Season 1-3.1080p"), [1, 2, 3]);
        assert_eq!(pack_seasons("Show.S01E01.1080p"), Vec::<i32>::new());
        assert_eq!(
            episode_template("Show.S01E02.The.Name.1080p.WEB-DL-GRP"),
            Some(("Show.S1E?.1080p.WEB-DL-GRP".to_owned(), 2))
        );
        assert_eq!(episode_template("Show.S01E02E03.1080p"), None);
    }

    #[test]
    fn release_spelling_drops_accents_and_apostrophes() {
        assert_eq!(release_spelling("Amélie", true), "Amelie");
        assert_eq!(release_spelling("Marvel’s König", true), "Marvels Koenig");
        assert_eq!(release_spelling("König", false), "Konig");
        assert_eq!(release_spelling("Straße", true), "Strasse");
        assert!(same_name(Some("Marvel's Daredevil"), "Marvels Daredevil"));
    }

    #[test]
    fn arrange_filters_and_sorts_by_quality() {
        let config = UsenetSourceConfiguration {
            indexers: vec![indexer()],
            ..Default::default()
        };
        let mut big = release("Movie.2020.2160p.WEB-DL-A");
        big.size = 20 << 30;
        let mut small = release("Movie.2020.1080p.WEB-DL-B");
        small.size = 2 << 30;
        let cam = release("Movie.2020.CAM-C");
        let mut locked = release("Movie.2020.1080p.WEB-DL-D");
        locked.passworded = true;
        let arranged = arrange(
            vec![small.clone(), cam, big.clone(), locked],
            &config,
            0,
            None,
            false,
            &|_| 0,
        );
        let titles: Vec<&str> = arranged.iter().map(|release| release.title.as_str()).collect();
        assert_eq!(titles, ["Movie.2020.2160p.WEB-DL-A", "Movie.2020.1080p.WEB-DL-B"]);
        // A known-failed release goes last whatever the sort.
        let arranged = arrange(
            vec![big.clone(), small.clone()],
            &config,
            0,
            None,
            false,
            &|release| i32::from(release.title.contains("2160p")),
        );
        assert_eq!(arranged[0].title, small.title);
    }
}
