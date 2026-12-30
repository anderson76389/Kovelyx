//! `TmdbCollectionSourceResolver` (`features/collection/TmdbCollectionSourceResolver.kt`): the
//! items of a TMDB collection folder source, the editor's metadata import and searches.

use std::sync::LazyLock;

use nuvio_core::collections::{
    CollectionSource, CollectionSourceError, CollectionSourcePage, TmdbCollectionFilters,
    TmdbCollectionMediaType, TmdbCollectionSourceType, kotlin_double_string, tmdb_sort,
};
use nuvio_core::meta::{MetaPreview, PosterShape};
use regex::Regex;
use serde::{Deserialize, Serialize};

use super::TmdbService;

const LIST_NOT_FOUND: &str = "collections_tmdb_list_not_found";
const COLLECTION_NOT_FOUND: &str = "collections_tmdb_collection_not_found";
const COMPANY_NOT_FOUND: &str = "collections_tmdb_company_not_found";
const NETWORK_NOT_FOUND: &str = "collections_tmdb_network_not_found";
const PERSON_NOT_FOUND: &str = "collections_tmdb_person_not_found";
const PERSON_CREDITS_NOT_FOUND: &str = "collections_tmdb_person_credits_not_found";
const DISCOVER_NO_DATA: &str = "collections_tmdb_discover_no_data";
const MISSING_LIST_ID: &str = "collections_tmdb_missing_list_id";
const MISSING_COLLECTION_ID: &str = "collections_tmdb_missing_collection_id";
const MISSING_PERSON_ID: &str = "collections_tmdb_missing_person_id";

/// `TmdbSourceImportMetadata`. `title` is `None` for DISCOVER: the editor puts its
/// `collections_editor_tmdb_discover` text there.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TmdbSourceImportMetadata {
    pub title: Option<String>,
    pub cover_image_url: Option<String>,
}

/// `TmdbCompanySearchResult`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TmdbCompanySearchResult {
    pub id: i64,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default, alias = "origin_country")]
    pub origin_country: Option<String>,
}

/// `TmdbCollectionSearchResult`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TmdbCollectionSearchResult {
    pub id: i64,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default, alias = "poster_path")]
    pub poster_path: Option<String>,
    #[serde(default, alias = "backdrop_path")]
    pub backdrop_path: Option<String>,
}

/// One item before it becomes a `MetaPreview`: `voteCount` sorts the list but is not shown.
struct Ranked {
    preview: MetaPreview,
    vote_count: Option<i64>,
}

#[derive(Deserialize)]
struct ListResponse {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    page: Option<i64>,
    #[serde(default)]
    total_pages: Option<i64>,
    #[serde(default)]
    items: Option<Vec<ListItem>>,
}

#[derive(Deserialize)]
struct CollectionResponse {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    poster_path: Option<String>,
    #[serde(default)]
    backdrop_path: Option<String>,
    #[serde(default)]
    parts: Option<Vec<ListItem>>,
}

#[derive(Deserialize)]
struct DiscoverResponse {
    #[serde(default)]
    page: Option<i64>,
    #[serde(default)]
    total_pages: Option<i64>,
    #[serde(default)]
    results: Option<Vec<ListItem>>,
}

#[derive(Deserialize)]
struct LogoResponse {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    logo_path: Option<String>,
}

#[derive(Deserialize)]
struct PersonResponse {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    profile_path: Option<String>,
}

#[derive(Deserialize)]
struct PersonCreditsResponse {
    #[serde(default)]
    cast: Option<Vec<ListItem>>,
    #[serde(default)]
    crew: Option<Vec<ListItem>>,
}

#[derive(Deserialize)]
struct SearchResponse<T> {
    #[serde(default = "Option::default")]
    results: Option<Vec<T>>,
}

/// `TmdbListItem`, `TmdbCollectionPart` and the person credit rows: the same fields (a
/// collection part only reads `title`, a crew row also has `job`).
#[derive(Deserialize)]
struct ListItem {
    id: i64,
    #[serde(default)]
    media_type: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    original_title: Option<String>,
    #[serde(default)]
    original_name: Option<String>,
    #[serde(default)]
    overview: Option<String>,
    #[serde(default)]
    poster_path: Option<String>,
    #[serde(default)]
    backdrop_path: Option<String>,
    #[serde(default)]
    release_date: Option<String>,
    #[serde(default)]
    first_air_date: Option<String>,
    #[serde(default)]
    job: Option<String>,
    #[serde(default)]
    vote_average: Option<f64>,
    #[serde(default)]
    vote_count: Option<i64>,
    #[serde(default)]
    popularity: Option<f64>,
}

fn non_blank(value: &Option<String>) -> Option<String> {
    value.clone().filter(|value| !value.trim().is_empty())
}

/// `imageUrl`.
fn image_url(path: &Option<String>, size: &str) -> Option<String> {
    non_blank(path).map(|path| format!("https://image.tmdb.org/t/p/{size}{path}"))
}

/// `((voteAverage * 10).roundToInt() / 10.0).toString()`.
pub fn rating_text(vote_average: f64) -> String {
    kotlin_double_string((vote_average * 10.0 + 0.5).floor() / 10.0)
}

impl ListItem {
    /// `toPreview(mediaType)`; `parts_only` is `TmdbCollectionPart.toPreview` (title only).
    fn to_ranked(&self, media_type: TmdbCollectionMediaType, parts_only: bool) -> Option<Ranked> {
        let title = if parts_only {
            non_blank(&self.title)?
        } else {
            non_blank(&self.title)
                .or_else(|| non_blank(&self.name))
                .or_else(|| non_blank(&self.original_title))
                .or_else(|| non_blank(&self.original_name))?
        };
        let date = match media_type {
            _ if parts_only => self.release_date.clone(),
            TmdbCollectionMediaType::Movie => self.release_date.clone(),
            TmdbCollectionMediaType::Tv => self.first_air_date.clone(),
        };
        Some(Ranked {
            preview: MetaPreview {
                id: format!("tmdb:{}", self.id),
                kind: media_type.content_type().to_owned(),
                name: title,
                poster: image_url(&self.poster_path, "w500")
                    .or_else(|| image_url(&self.backdrop_path, "w780")),
                banner: image_url(&self.backdrop_path, "w1280"),
                poster_shape: PosterShape::Poster,
                description: non_blank(&self.overview),
                release_info: date.as_deref().map(|date| date.chars().take(4).collect()),
                raw_release_date: date,
                imdb_rating: self.vote_average.map(rating_text),
                popularity: self.popularity,
                ..MetaPreview::default()
            },
            vote_count: self.vote_count,
        })
    }

    /// `TmdbListItem.toPreview()`: `tv` items are series, everything else a movie.
    fn to_ranked_by_own_type(&self) -> Option<Ranked> {
        let media = self.media_type.as_deref().map(str::to_lowercase);
        let media_type = if media.as_deref() == Some("tv") {
            TmdbCollectionMediaType::Tv
        } else {
            TmdbCollectionMediaType::Movie
        };
        self.to_ranked(media_type, false)
    }

    /// `matchesMediaType`.
    fn matches(&self, expected: TmdbCollectionMediaType) -> bool {
        let actual = self.media_type.as_deref();
        match expected {
            TmdbCollectionMediaType::Movie => actual == Some("movie"),
            TmdbCollectionMediaType::Tv => actual == Some("tv"),
        }
    }
}

fn date_key(item: &MetaPreview) -> String {
    item.raw_release_date
        .clone()
        .or_else(|| item.release_info.clone())
        .unwrap_or_default()
}

/// `sortedFor`: stable sorts, like Kotlin's.
fn sorted_for(mut items: Vec<Ranked>, sort_by: Option<&str>) -> Vec<Ranked> {
    match sort_by {
        Some(tmdb_sort::VOTE_AVERAGE_DESC) => items.sort_by(|left, right| {
            let rating = |item: &Ranked| {
                item.preview
                    .imdb_rating
                    .as_deref()
                    .and_then(|rating| rating.parse::<f64>().ok())
                    .unwrap_or(-1.0)
            };
            rating(right)
                .total_cmp(&rating(left))
                .then_with(|| date_key(&right.preview).cmp(&date_key(&left.preview)))
        }),
        Some(tmdb_sort::VOTE_COUNT_DESC) => {
            items.sort_by_key(|item| std::cmp::Reverse(item.vote_count.unwrap_or(0)))
        }
        Some(tmdb_sort::RELEASE_DATE_DESC | tmdb_sort::FIRST_AIR_DATE_DESC) => {
            items.sort_by_key(|item| std::cmp::Reverse(date_key(&item.preview)))
        }
        _ => {}
    }
    items
}

/// `distinctBy`: the first item of each key.
fn distinct_by(items: Vec<Ranked>, key: impl Fn(&MetaPreview) -> String) -> Vec<Ranked> {
    let mut seen = std::collections::HashSet::new();
    items
        .into_iter()
        .filter(|item| seen.insert(key(&item.preview)))
        .collect()
}

fn previews(items: Vec<Ranked>) -> Vec<MetaPreview> {
    items.into_iter().map(|item| item.preview).collect()
}

/// `nextSkip`: the next page when TMDB has one and this page had items.
fn next_page(body_page: Option<i64>, total_pages: Option<i64>, page: u32, has_items: bool) -> Option<usize> {
    let page = i64::from(page);
    (body_page.unwrap_or(page) < total_pages.unwrap_or(page) && has_items).then(|| (page + 1) as usize)
}

fn page_of(items: Vec<MetaPreview>, next_skip: Option<usize>) -> CollectionSourcePage {
    CollectionSourcePage {
        raw_item_count: items.len(),
        items,
        next_skip,
    }
}

/// `movieSort`.
fn movie_sort(sort_by: Option<&str>) -> String {
    match sort_by {
        Some(tmdb_sort::FIRST_AIR_DATE_DESC) => tmdb_sort::RELEASE_DATE_DESC.into(),
        Some(tmdb_sort::ORIGINAL) | None | Some("") => tmdb_sort::POPULAR_DESC.into(),
        Some(other) => other.into(),
    }
}

/// `tvSort`.
fn tv_sort(sort_by: Option<&str>) -> String {
    match sort_by {
        Some(tmdb_sort::RELEASE_DATE_DESC) => tmdb_sort::FIRST_AIR_DATE_DESC.into(),
        Some(tmdb_sort::ORIGINAL) | None | Some("") => tmdb_sort::POPULAR_DESC.into(),
        Some(other) => other.into(),
    }
}

/// `buildDiscoverQuery`: the `discover/{movie,tv}` parameters, in upstream's insertion order.
pub fn build_discover_query(
    source: &CollectionSource,
    source_type: TmdbCollectionSourceType,
    media_type: TmdbCollectionMediaType,
    language: &str,
    page: u32,
    filters: &TmdbCollectionFilters,
) -> Vec<(String, String)> {
    let mut query: Vec<(String, String)> = Vec::new();
    let mut put = |key: &str, value: String| {
        query.retain(|(existing, _)| existing != key);
        query.push((key.to_owned(), value));
    };
    let sort_by = match media_type {
        TmdbCollectionMediaType::Movie => movie_sort(source.sort_by.as_deref()),
        TmdbCollectionMediaType::Tv => tv_sort(source.sort_by.as_deref()),
    };
    put("language", language.to_owned());
    put("page", page.to_string());
    put("sort_by", sort_by);
    let mut put_if_not_blank = |key: &str, value: Option<String>| {
        if let Some(value) = value.filter(|value| !value.trim().is_empty()) {
            put(key, value);
        }
    };
    let company_id = source
        .tmdb_id
        .filter(|_| source_type == TmdbCollectionSourceType::Company)
        .map(|id| id.to_string());
    let network_id = source
        .tmdb_id
        .filter(|_| source_type == TmdbCollectionSourceType::Network)
        .map(|id| id.to_string());
    put_if_not_blank(
        "with_companies",
        company_id.or_else(|| filters.with_companies.clone()),
    );
    put_if_not_blank("without_companies", filters.without_companies.clone());
    put_if_not_blank(
        "with_networks",
        network_id.or_else(|| filters.with_networks.clone()),
    );
    put_if_not_blank("with_genres", filters.with_genres.clone());
    put_if_not_blank("without_genres", filters.without_genres.clone());
    put_if_not_blank(
        "vote_count.gte",
        filters.vote_count_gte.map(|value| value.to_string()),
    );
    put_if_not_blank(
        "vote_average.gte",
        filters.vote_average_gte.map(kotlin_double_string),
    );
    put_if_not_blank(
        "vote_average.lte",
        filters.vote_average_lte.map(kotlin_double_string),
    );
    put_if_not_blank("with_original_language", filters.with_original_language.clone());
    put_if_not_blank("with_origin_country", filters.with_origin_country.clone());
    put_if_not_blank("with_keywords", filters.with_keywords.clone());
    put_if_not_blank("without_keywords", filters.without_keywords.clone());
    let with_providers = filters
        .with_watch_providers
        .clone()
        .filter(|value| !value.trim().is_empty());
    let without_providers = filters
        .without_watch_providers
        .clone()
        .filter(|value| !value.trim().is_empty());
    if with_providers.is_some() || without_providers.is_some() {
        let has_with = with_providers.is_some();
        put_if_not_blank("with_watch_providers", with_providers);
        put_if_not_blank("without_watch_providers", without_providers);
        put_if_not_blank(
            "watch_region",
            Some(
                filters
                    .watch_region
                    .clone()
                    .filter(|value| !value.trim().is_empty())
                    .unwrap_or_else(|| "US".into()),
            ),
        );
        if has_with {
            put_if_not_blank(
                "with_watch_monetization_types",
                Some("flatrate|free|ads|rent|buy".into()),
            );
        }
    }
    let year = filters.year.map(|year| year.to_string());
    let is_movie = media_type == TmdbCollectionMediaType::Movie;
    put_if_not_blank("year", year.clone().filter(|_| is_movie));
    put_if_not_blank("first_air_date_year", year.filter(|_| !is_movie));
    put_if_not_blank(
        if is_movie {
            "primary_release_date.gte"
        } else {
            "first_air_date.gte"
        },
        filters.release_date_gte.clone(),
    );
    put_if_not_blank(
        if is_movie {
            "primary_release_date.lte"
        } else {
            "first_air_date.lte"
        },
        filters.release_date_lte.clone(),
    );
    query
}

static ID_IN_PATH: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:list|collection|company|network|person)/(\d+)").unwrap());
static ID_IN_QUERY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[?&]id=(\d+)").unwrap());

/// `parseTmdbId`: a number, or the id after `list/`, `collection/`, `company/`, `network/`,
/// `person/`, or an `id=` parameter.
pub fn parse_tmdb_id(input: &str) -> Option<i32> {
    let trimmed = input.trim();
    if let Ok(id) = trimmed.parse::<i32>() {
        return Some(id);
    }
    let captured = |regex: &Regex| {
        regex
            .captures(trimmed)
            .and_then(|captures| captures.get(1))
            .and_then(|id| id.as_str().parse::<i32>().ok())
    };
    captured(&ID_IN_PATH).or_else(|| captured(&ID_IN_QUERY))
}

/// `TmdbCollectionSourceResolver`, against `service`'s API root with the effective key and
/// the profile's normalized TMDB language.
pub struct TmdbCollectionSourceResolver<'a> {
    pub service: &'a TmdbService,
    pub api_key: &'a str,
    pub language: &'a str,
}

impl TmdbCollectionSourceResolver<'_> {
    async fn fetch<T: serde::de::DeserializeOwned>(
        &self,
        endpoint: &str,
        query: &[(&str, &str)],
    ) -> Option<T> {
        self.service.fetch(endpoint, self.api_key, query).await
    }

    /// `resolve`.
    pub async fn resolve(
        &self,
        source: &CollectionSource,
        page: u32,
    ) -> Result<CollectionSourcePage, CollectionSourceError> {
        match source.tmdb_type() {
            TmdbCollectionSourceType::List => self.resolve_list(source, page).await,
            TmdbCollectionSourceType::Collection => self.resolve_collection(source).await,
            TmdbCollectionSourceType::Person | TmdbCollectionSourceType::Director => {
                self.resolve_person_credits(source).await
            }
            TmdbCollectionSourceType::Company
            | TmdbCollectionSourceType::Network
            | TmdbCollectionSourceType::Discover => self.resolve_discover(source, page).await,
        }
    }

    async fn resolve_list(
        &self,
        source: &CollectionSource,
        page: u32,
    ) -> Result<CollectionSourcePage, CollectionSourceError> {
        let id = source
            .tmdb_id
            .ok_or_else(|| CollectionSourceError::key(MISSING_LIST_ID))?;
        let page_text = page.to_string();
        let body: ListResponse = self
            .fetch(
                &format!("list/{id}"),
                &[("language", self.language), ("page", &page_text)],
            )
            .await
            .ok_or_else(|| CollectionSourceError::key(LIST_NOT_FOUND))?;
        let items = body
            .items
            .iter()
            .flatten()
            .filter_map(ListItem::to_ranked_by_own_type)
            .collect();
        let items = distinct_by(
            sorted_for(items, source.sort_by.as_deref()),
            MetaPreview::stable_key,
        );
        let next = next_page(body.page, body.total_pages, page, !items.is_empty());
        Ok(page_of(previews(items), next))
    }

    async fn resolve_collection(
        &self,
        source: &CollectionSource,
    ) -> Result<CollectionSourcePage, CollectionSourceError> {
        let id = source
            .tmdb_id
            .ok_or_else(|| CollectionSourceError::key(MISSING_COLLECTION_ID))?;
        let body: CollectionResponse = self
            .fetch(&format!("collection/{id}"), &[("language", self.language)])
            .await
            .ok_or_else(|| CollectionSourceError::key(COLLECTION_NOT_FOUND))?;
        let items = body
            .parts
            .iter()
            .flatten()
            .filter_map(|part| part.to_ranked(TmdbCollectionMediaType::Movie, true))
            .collect();
        let items = distinct_by(sorted_for(items, source.sort_by.as_deref()), |item| {
            item.id.clone()
        });
        Ok(page_of(previews(items), None))
    }

    async fn resolve_person_credits(
        &self,
        source: &CollectionSource,
    ) -> Result<CollectionSourcePage, CollectionSourceError> {
        let id = source
            .tmdb_id
            .ok_or_else(|| CollectionSourceError::key(MISSING_PERSON_ID))?;
        let media_type = source.tmdb_media_type();
        let body: PersonCreditsResponse = self
            .fetch(
                &format!("person/{id}/combined_credits"),
                &[("language", self.language)],
            )
            .await
            .ok_or_else(|| CollectionSourceError::key(PERSON_CREDITS_NOT_FOUND))?;
        let rows: Vec<Ranked> = if source.tmdb_type() == TmdbCollectionSourceType::Director {
            body.crew
                .iter()
                .flatten()
                .filter(|row| {
                    row.job
                        .as_deref()
                        .is_some_and(|job| job.eq_ignore_ascii_case("Director"))
                })
                .filter(|row| row.matches(media_type))
                .filter_map(|row| row.to_ranked(media_type, false))
                .collect()
        } else {
            body.cast
                .iter()
                .flatten()
                .filter(|row| row.matches(media_type))
                .filter_map(|row| row.to_ranked(media_type, false))
                .collect()
        };
        let items = sorted_for(
            distinct_by(rows, MetaPreview::stable_key),
            source.sort_by.as_deref(),
        );
        Ok(page_of(previews(items), None))
    }

    async fn resolve_discover(
        &self,
        source: &CollectionSource,
        page: u32,
    ) -> Result<CollectionSourcePage, CollectionSourceError> {
        let source_type = source.tmdb_type();
        let media_type = if source_type == TmdbCollectionSourceType::Network {
            TmdbCollectionMediaType::Tv
        } else {
            source.tmdb_media_type()
        };
        let filters = source.tmdb_filters().unwrap_or_default();
        let query = build_discover_query(source, source_type, media_type, self.language, page, &filters);
        let query: Vec<(&str, &str)> = query
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str()))
            .collect();
        let endpoint = match media_type {
            TmdbCollectionMediaType::Movie => "discover/movie",
            TmdbCollectionMediaType::Tv => "discover/tv",
        };
        let body: DiscoverResponse = self
            .fetch(endpoint, &query)
            .await
            .ok_or_else(|| CollectionSourceError::key(DISCOVER_NO_DATA))?;
        let items = body
            .results
            .iter()
            .flatten()
            .filter_map(|item| item.to_ranked(media_type, false))
            .collect();
        let items = distinct_by(items, |item| item.id.clone());
        let next = next_page(body.page, body.total_pages, page, !items.is_empty());
        Ok(page_of(previews(items), next))
    }

    /// `importMetadata`: the source's title and cover image (DISCOVER asks nothing).
    pub async fn import_metadata(
        &self,
        source_type: TmdbCollectionSourceType,
        id: i64,
    ) -> Result<TmdbSourceImportMetadata, CollectionSourceError> {
        let title = |name: &Option<String>| non_blank(name);
        Ok(match source_type {
            TmdbCollectionSourceType::List => {
                let body: ListResponse = self
                    .fetch(
                        &format!("list/{id}"),
                        &[("language", self.language), ("page", "1")],
                    )
                    .await
                    .ok_or_else(|| CollectionSourceError::key(LIST_NOT_FOUND))?;
                TmdbSourceImportMetadata {
                    title: title(&body.name),
                    cover_image_url: None,
                }
            }
            TmdbCollectionSourceType::Collection => {
                let body: CollectionResponse = self
                    .fetch(&format!("collection/{id}"), &[("language", self.language)])
                    .await
                    .ok_or_else(|| CollectionSourceError::key(COLLECTION_NOT_FOUND))?;
                TmdbSourceImportMetadata {
                    title: title(&body.name),
                    cover_image_url: image_url(&body.poster_path, "w500")
                        .or_else(|| image_url(&body.backdrop_path, "w1280")),
                }
            }
            TmdbCollectionSourceType::Company | TmdbCollectionSourceType::Network => {
                let (endpoint, missing) = if source_type == TmdbCollectionSourceType::Company {
                    (format!("company/{id}"), COMPANY_NOT_FOUND)
                } else {
                    (format!("network/{id}"), NETWORK_NOT_FOUND)
                };
                let body: LogoResponse = self
                    .fetch(&endpoint, &[])
                    .await
                    .ok_or_else(|| CollectionSourceError::key(missing))?;
                TmdbSourceImportMetadata {
                    title: title(&body.name),
                    cover_image_url: image_url(&body.logo_path, "w500"),
                }
            }
            TmdbCollectionSourceType::Person | TmdbCollectionSourceType::Director => {
                let body: PersonResponse = self
                    .fetch(&format!("person/{id}"), &[("language", self.language)])
                    .await
                    .ok_or_else(|| CollectionSourceError::key(PERSON_NOT_FOUND))?;
                TmdbSourceImportMetadata {
                    title: title(&body.name),
                    cover_image_url: image_url(&body.profile_path, "w500"),
                }
            }
            TmdbCollectionSourceType::Discover => TmdbSourceImportMetadata::default(),
        })
    }

    /// `searchCompanies`: `search/company` results; none for a blank query or a failure.
    pub async fn search_companies(&self, query: &str) -> Vec<TmdbCompanySearchResult> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Vec::new();
        }
        self.fetch::<SearchResponse<TmdbCompanySearchResult>>("search/company", &[("query", trimmed)])
            .await
            .and_then(|body| body.results)
            .unwrap_or_default()
    }

    /// `searchCollections`: `search/collection` results in the TMDB language.
    pub async fn search_collections(&self, query: &str) -> Vec<TmdbCollectionSearchResult> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Vec::new();
        }
        self.fetch::<SearchResponse<TmdbCollectionSearchResult>>(
            "search/collection",
            &[("query", trimmed), ("language", self.language)],
        )
        .await
        .and_then(|body| body.results)
        .unwrap_or_default()
    }
}

/// `presets()`: the ready-made sources (label, company or network, TMDB id).
pub fn presets() -> Vec<CollectionSource> {
    let preset = |source_type: &str, title: &str, id: i64, media_type: &str| CollectionSource {
        provider: "tmdb".into(),
        addon_id: None,
        kind: None,
        catalog_id: None,
        genre: None,
        tmdb_source_type: Some(source_type.into()),
        title: Some(title.into()),
        tmdb_id: Some(id),
        trakt_list_id: None,
        media_type: Some(media_type.into()),
        sort_by: Some(tmdb_sort::POPULAR_DESC.into()),
        sort_how: None,
        filters: None,
    };
    let company = |title: &str, id: i64| preset("COMPANY", title, id, "MOVIE");
    let network = |title: &str, id: i64| preset("NETWORK", title, id, "TV");
    vec![
        company("Marvel Studios", 420),
        company("Walt Disney Pictures", 2),
        company("Pixar", 3),
        company("Lucasfilm", 1),
        company("Warner Bros.", 174),
        network("Netflix", 213),
        network("HBO", 49),
        network("Disney+", 2739),
        network("Prime Video", 1024),
        network("Hulu", 453),
        network("Apple TV+", 2552),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use nuvio_net::{HttpClient, NetConfig};
    use std::io::{Read, Write};
    use std::net::TcpListener;

    /// A local TMDB stand-in: one canned answer per request, returning the request lines.
    fn serve(responses: Vec<(u16, String)>) -> (String, std::thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/3/", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let mut requests = Vec::new();
            for (status, body) in responses {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buffer = [0u8; 8192];
                let read = stream.read(&mut buffer).unwrap();
                let request = String::from_utf8_lossy(&buffer[..read]).into_owned();
                requests.push(request.lines().next().unwrap_or_default().to_owned());
                let response = format!(
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(response.as_bytes()).unwrap();
            }
            requests
        });
        (base, handle)
    }

    fn service(base: &str) -> TmdbService {
        TmdbService::with_base(HttpClient::new(NetConfig::default()).unwrap(), base)
    }

    fn source(json: serde_json::Value) -> CollectionSource {
        serde_json::from_value(json).unwrap()
    }

    #[test]
    fn tmdb_ids_come_from_numbers_urls_and_id_parameters() {
        assert_eq!(parse_tmdb_id(" 420 "), Some(420));
        assert_eq!(
            parse_tmdb_id("https://www.themoviedb.org/list/8504994"),
            Some(8504994)
        );
        assert_eq!(
            parse_tmdb_id("https://www.themoviedb.org/person/31-tom-hanks"),
            Some(31)
        );
        assert_eq!(parse_tmdb_id("https://x.invalid/?a=1&id=77"), Some(77));
        assert_eq!(parse_tmdb_id("Marvel Studios"), None);
    }

    #[test]
    fn discover_query_follows_upstream_order_and_rules() {
        let network = source(
            serde_json::json!({"provider": "tmdb", "tmdbSourceType": "NETWORK",
            "tmdbId": 213, "mediaType": "TV", "sortBy": "primary_release_date.desc"}),
        );
        let filters = TmdbCollectionFilters {
            with_networks: Some("49".into()),
            with_genres: Some("18".into()),
            vote_average_gte: Some(7.0),
            vote_count_gte: Some(100),
            year: Some(2024),
            without_watch_providers: Some("8".into()),
            release_date_gte: Some("2020-01-01".into()),
            ..Default::default()
        };
        let query = build_discover_query(
            &network,
            TmdbCollectionSourceType::Network,
            TmdbCollectionMediaType::Tv,
            "en-US",
            2,
            &filters,
        );
        let text: Vec<String> = query
            .iter()
            .map(|(key, value)| format!("{key}={value}"))
            .collect();
        assert_eq!(
            text,
            [
                "language=en-US",
                "page=2",
                "sort_by=first_air_date.desc",
                "with_networks=213",
                "with_genres=18",
                "vote_count.gte=100",
                "vote_average.gte=7.0",
                "without_watch_providers=8",
                "watch_region=US",
                "first_air_date_year=2024",
                "first_air_date.gte=2020-01-01",
            ]
        );
        let company = source(
            serde_json::json!({"provider": "tmdb", "tmdbSourceType": "COMPANY",
            "tmdbId": 420, "mediaType": "MOVIE", "sortBy": "original"}),
        );
        let filters = TmdbCollectionFilters {
            with_companies: Some("2".into()),
            with_watch_providers: Some("8|337".into()),
            watch_region: Some("GB".into()),
            year: Some(1999),
            ..Default::default()
        };
        let query = build_discover_query(
            &company,
            TmdbCollectionSourceType::Company,
            TmdbCollectionMediaType::Movie,
            "pt-PT",
            1,
            &filters,
        );
        let text: Vec<String> = query
            .iter()
            .map(|(key, value)| format!("{key}={value}"))
            .collect();
        assert_eq!(
            text,
            [
                "language=pt-PT",
                "page=1",
                "sort_by=popularity.desc",
                "with_companies=420",
                "with_watch_providers=8|337",
                "watch_region=GB",
                "with_watch_monetization_types=flatrate|free|ads|rent|buy",
                "year=1999",
            ]
        );
    }

    #[test]
    fn ratings_keep_one_decimal_like_kotlin() {
        assert_eq!(rating_text(7.25), "7.3");
        assert_eq!(rating_text(8.0), "8.0");
        assert_eq!(rating_text(6.04), "6.0");
    }

    #[tokio::test]
    async fn list_sources_page_sort_and_drop_duplicates() {
        let body = serde_json::json!({"name": "Picks", "page": 1, "total_pages": 3, "items": [
            {"id": 1, "media_type": "movie", "title": "Old", "release_date": "1999-01-01", "vote_average": 7.0, "vote_count": 10},
            {"id": 2, "media_type": "tv", "name": "Show", "first_air_date": "2020-05-01", "poster_path": "/p.jpg", "vote_average": 8.26},
            {"id": 1, "media_type": "movie", "title": "Old again"},
            {"id": 3, "media_type": "movie", "original_title": "Orig", "backdrop_path": "/b.jpg"},
            {"id": 4, "media_type": "movie", "title": "  "}
        ]});
        let (base, server) = serve(vec![(200, body.to_string())]);
        let service = service(&base);
        let resolver = TmdbCollectionSourceResolver {
            service: &service,
            api_key: "k",
            language: "en-US",
        };
        let list = source(
            serde_json::json!({"provider": "tmdb", "tmdbSourceType": "list", "tmdbId": 77,
            "mediaType": "MOVIE", "sortBy": "primary_release_date.desc"}),
        );
        let page = resolver.resolve(&list, 1).await.unwrap();
        let ids: Vec<String> = page.items.iter().map(MetaPreview::stable_key).collect();
        // Release date descending (blank dates last), then distinct by type:id.
        assert_eq!(ids, ["series:tmdb:2", "movie:tmdb:1", "movie:tmdb:3"]);
        assert_eq!(page.raw_item_count, 3);
        assert_eq!(page.next_skip, Some(2));
        let show = &page.items[0];
        assert_eq!(show.name, "Show");
        assert_eq!(show.release_info.as_deref(), Some("2020"));
        assert_eq!(show.imdb_rating.as_deref(), Some("8.3"));
        assert_eq!(
            show.poster.as_deref(),
            Some("https://image.tmdb.org/t/p/w500/p.jpg")
        );
        assert_eq!(
            page.items[2].poster.as_deref(),
            Some("https://image.tmdb.org/t/p/w780/b.jpg")
        );
        assert_eq!(
            page.items[2].banner.as_deref(),
            Some("https://image.tmdb.org/t/p/w1280/b.jpg")
        );
        let requests = server.join().unwrap();
        assert_eq!(
            requests,
            ["GET /3/list/77?api_key=k&language=en-US&page=1 HTTP/1.1"]
        );
    }

    #[tokio::test]
    async fn person_and_director_sources_filter_credits() {
        let credits = serde_json::json!({
            "cast": [
                {"id": 10, "media_type": "movie", "title": "A", "vote_count": 5},
                {"id": 11, "media_type": "tv", "name": "B"},
                {"id": 12, "media_type": "movie", "title": "C", "vote_count": 50},
                {"id": 10, "media_type": "movie", "title": "A again"}
            ],
            "crew": [
                {"id": 20, "media_type": "movie", "title": "D", "job": "director"},
                {"id": 21, "media_type": "movie", "title": "E", "job": "Writer"}
            ]
        })
        .to_string();
        let (base, server) = serve(vec![(200, credits.clone()), (200, credits)]);
        let service = service(&base);
        let resolver = TmdbCollectionSourceResolver {
            service: &service,
            api_key: "k",
            language: "en-US",
        };
        let person = source(
            serde_json::json!({"provider": "tmdb", "tmdbSourceType": "PERSON", "tmdbId": 31,
            "mediaType": "MOVIE", "sortBy": "vote_count.desc"}),
        );
        let page = resolver.resolve(&person, 1).await.unwrap();
        let names: Vec<&str> = page.items.iter().map(|item| item.name.as_str()).collect();
        assert_eq!(names, ["C", "A"]);
        assert_eq!(page.next_skip, None);
        let director =
            source(serde_json::json!({"provider": "tmdb", "tmdbSourceType": "DIRECTOR", "tmdbId": 31}));
        let page = resolver.resolve(&director, 1).await.unwrap();
        let names: Vec<&str> = page.items.iter().map(|item| item.name.as_str()).collect();
        assert_eq!(names, ["D"]);
        assert_eq!(
            server.join().unwrap()[0],
            "GET /3/person/31/combined_credits?api_key=k&language=en-US HTTP/1.1"
        );
    }

    #[tokio::test]
    async fn failures_and_missing_ids_give_the_upstream_messages() {
        let (base, server) = serve(vec![(404, r#"{"status_code":34}"#.into())]);
        let service = service(&base);
        let resolver = TmdbCollectionSourceResolver {
            service: &service,
            api_key: "k",
            language: "en-US",
        };
        let missing = source(serde_json::json!({"provider": "tmdb", "tmdbSourceType": "COLLECTION"}));
        assert_eq!(
            resolver.resolve(&missing, 1).await.unwrap_err().key,
            MISSING_COLLECTION_ID
        );
        let discover = source(serde_json::json!({"provider": "tmdb", "mediaType": "series"}));
        assert_eq!(
            resolver.resolve(&discover, 1).await.unwrap_err().key,
            DISCOVER_NO_DATA
        );
        assert!(
            server.join().unwrap()[0]
                .starts_with("GET /3/discover/tv?api_key=k&language=en-US&page=1&sort_by=popularity.desc ")
        );
    }

    #[tokio::test]
    async fn import_metadata_reads_title_and_cover() {
        let (base, server) = serve(vec![
            (200, r#"{"name":"Studio","logo_path":"/l.png"}"#.into()),
            (
                200,
                r#"{"name":"Saga","backdrop_path":"/s.jpg","parts":[]}"#.into(),
            ),
        ]);
        let service = service(&base);
        let resolver = TmdbCollectionSourceResolver {
            service: &service,
            api_key: "k",
            language: "en-US",
        };
        let company = resolver
            .import_metadata(TmdbCollectionSourceType::Company, 420)
            .await
            .unwrap();
        assert_eq!(company.title.as_deref(), Some("Studio"));
        assert_eq!(
            company.cover_image_url.as_deref(),
            Some("https://image.tmdb.org/t/p/w500/l.png")
        );
        let saga = resolver
            .import_metadata(TmdbCollectionSourceType::Collection, 10)
            .await
            .unwrap();
        assert_eq!(
            saga.cover_image_url.as_deref(),
            Some("https://image.tmdb.org/t/p/w1280/s.jpg")
        );
        assert_eq!(
            server.join().unwrap(),
            [
                "GET /3/company/420?api_key=k HTTP/1.1",
                "GET /3/collection/10?api_key=k&language=en-US HTTP/1.1"
            ]
        );
    }
}
