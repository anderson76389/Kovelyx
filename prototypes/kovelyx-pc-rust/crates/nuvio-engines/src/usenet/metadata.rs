//! The data `UsenetMetadata.kt` reads from TMDB, and the lookups a built-in search makes
//! (`UsenetMetadataSource`, `UsenetCatalogSource` of `BuiltInUsenetService.kt`). The app provides
//! them; tests replace them.

use std::collections::{BTreeSet, HashMap};

use futures::future::BoxFuture;
use nuvio_core::meta::MetaDetails;

/// `UsenetTitleMetadata`: what a title search needs from TMDB.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UsenetTitleMetadata {
    pub imdb_id: Option<String>,
    pub tmdb_id: Option<String>,
    pub tvdb_id: Option<String>,
    pub title: Option<String>,
    /// Set when it differs from `title`.
    pub original_title: Option<String>,
    /// A movie's alternative titles and translations; `None` unless both lists came.
    pub other_titles: Option<Vec<String>>,
    pub year: Option<i32>,
    /// The year a series last aired.
    pub last_year: Option<i32>,
    pub countries: BTreeSet<String>,
    pub votes: Option<i32>,
    /// The series TMDB finds by a series' title, itself among them; `None` when TMDB did not answer.
    pub same_title_series: Option<Vec<UsenetTitledSeries>>,
}

/// `UsenetTitledSeries`: a series TMDB found by a title.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UsenetTitledSeries {
    pub tmdb_id: String,
    pub name: Option<String>,
    pub original_name: Option<String>,
    pub year: Option<i32>,
    pub countries: BTreeSet<String>,
    pub votes: i32,
}

/// `UsenetSeriesDetails`: a series' TMDB id and details, read once per search.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UsenetSeriesDetails {
    pub tmdb_id: String,
    pub name: Option<String>,
    pub original_name: Option<String>,
    pub first_air_date: Option<String>,
    pub last_air_date: Option<String>,
    pub countries: BTreeSet<String>,
    pub votes: Option<i32>,
    pub seasons: Vec<UsenetSeasonSummary>,
}

impl UsenetSeriesDetails {
    /// `episodeCounts`: each season's episode count; `None` when unknown.
    pub fn episode_counts(&self) -> Option<HashMap<i32, i32>> {
        let counts: HashMap<i32, i32> = self
            .seasons
            .iter()
            .filter_map(|season| {
                season
                    .episodes
                    .filter(|count| *count > 0)
                    .map(|count| (season.number, count))
            })
            .collect();
        (!counts.is_empty()).then_some(counts)
    }

    /// `seasonYear`: the year `season` first aired; `None` when unknown.
    pub fn season_year(&self, season: Option<i32>) -> Option<i32> {
        let season = season?;
        self.seasons
            .iter()
            .find(|known| known.number == season)?
            .air_date
            .as_deref()
            .and_then(year_of)
    }
}

/// `take(4).toIntOrNull()` of a date.
pub fn year_of(date: &str) -> Option<i32> {
    date.chars().take(4).collect::<String>().parse().ok()
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct UsenetSeasonSummary {
    pub number: i32,
    pub episodes: Option<i32>,
    pub air_date: Option<String>,
}

/// `UsenetEpisodeSummary`: an episode's air day (yyyy-MM-dd) and name.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UsenetEpisodeSummary {
    pub air_date: Option<String>,
    pub name: Option<String>,
}

/// `UsenetMetadataSource`: the TMDB lookups a search makes. Failures read as unknown.
pub trait UsenetMetadataSource: Send + Sync {
    /// `details`, a series', give its names and years; a movie's are looked up here.
    fn title(
        &self,
        imdb_id: Option<String>,
        tmdb_id: Option<String>,
        video_id: String,
        series: bool,
        details: Option<UsenetSeriesDetails>,
    ) -> BoxFuture<'static, Result<UsenetTitleMetadata, String>>;

    /// A series' TMDB id and details.
    fn series(
        &self,
        tmdb_id: Option<String>,
        video_id: String,
    ) -> BoxFuture<'static, Option<UsenetSeriesDetails>>;

    /// Episode `season`x`episode` of series `tmdb_id`; `None` when it has none or TMDB did not answer.
    fn episode(
        &self,
        tmdb_id: String,
        season: i32,
        episode: i32,
    ) -> BoxFuture<'static, Option<UsenetEpisodeSummary>>;
}

/// `SimklIdResolver.ResolvedIds`, as a search uses it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SimklIds {
    pub simkl_id: i64,
    pub kind: String,
    pub imdb: Option<String>,
}

/// `SimklIdResolver.EpisodeMapping`, as a search uses it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SimklEpisodeMapping {
    pub anime_episode: i32,
    pub tvdb_season: Option<i32>,
    pub tvdb_episode: Option<i32>,
}

/// `UsenetCatalogSource`: the metas and Simkl mapping that give an anime catalog's ids their IMDb
/// equivalent.
pub trait UsenetCatalogSource: Send + Sync {
    /// The meta the details page holds under `id`; nothing is fetched.
    fn held_meta(&self, content_type: String, id: String) -> BoxFuture<'static, Option<MetaDetails>>;
    /// The meta of `id` from the addons that serve it.
    fn fetched_meta(&self, content_type: String, id: String) -> BoxFuture<'static, Option<MetaDetails>>;
    /// Simkl's ids for an anime catalog's `source` id; `None` when Simkl is not set up or does not
    /// know it.
    fn simkl_ids(&self, source: String, id: String) -> BoxFuture<'static, Option<SimklIds>>;
    fn simkl_episodes(&self, simkl_id: i64, kind: String) -> BoxFuture<'static, Vec<SimklEpisodeMapping>>;
}
