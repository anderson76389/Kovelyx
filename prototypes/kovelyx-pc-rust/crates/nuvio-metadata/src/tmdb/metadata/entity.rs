//! `TmdbMetadataService.fetchEntityBrowse` and its models (`TmdbEntityBrowseData`): the header
//! and the discover rails of a production company or a TV network.

use std::collections::HashMap;

use futures::future::join_all;
use nuvio_core::meta::{MetaPreview, PosterShape};
use serde::{Deserialize, Serialize};

use super::{TmdbMetadataService, build_image_url, contains_cjk_or_hangul, resolve_person_name};
use crate::tmdb::settings::{TmdbSettings, normalize_tmdb_language};

/// `ENTITY_RAIL_MAX_ITEMS`.
const ENTITY_RAIL_MAX_ITEMS: usize = 20;
/// `ENTITY_TOP_RATED_VOTE_FLOOR`.
const ENTITY_TOP_RATED_VOTE_FLOOR: u32 = 200;

/// `TmdbEntityKind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TmdbEntityKind {
    Company,
    Network,
}

impl TmdbEntityKind {
    /// `routeValue`.
    pub fn route_value(self) -> &'static str {
        match self {
            Self::Company => "company",
            Self::Network => "network",
        }
    }

    /// `fromRouteValue`: `network`, anything else is a company.
    pub fn from_route_value(value: &str) -> Self {
        if value.trim().eq_ignore_ascii_case("network") {
            Self::Network
        } else {
            Self::Company
        }
    }
}

/// `TmdbEntityMediaType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TmdbEntityMediaType {
    Movie,
    Tv,
}

impl TmdbEntityMediaType {
    fn value(self) -> &'static str {
        match self {
            Self::Movie => "movie",
            Self::Tv => "tv",
        }
    }
}

/// `TmdbEntityRailType`, in the upstream `entries` order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TmdbEntityRailType {
    Popular,
    TopRated,
    Recent,
}

impl TmdbEntityRailType {
    const ENTRIES: [Self; 3] = [Self::Popular, Self::TopRated, Self::Recent];

    fn value(self) -> &'static str {
        match self {
            Self::Popular => "popular",
            Self::TopRated => "top_rated",
            Self::Recent => "recent",
        }
    }
}

/// `TmdbEntityHeader`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TmdbEntityHeader {
    pub id: i64,
    pub kind: TmdbEntityKind,
    pub name: String,
    pub logo: Option<String>,
    pub origin_country: Option<String>,
    pub secondary_label: Option<String>,
    pub description: Option<String>,
}

/// `TmdbEntityRail` (without the UI-only `isLoading`).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TmdbEntityRail {
    pub media_type: TmdbEntityMediaType,
    pub rail_type: TmdbEntityRailType,
    pub items: Vec<MetaPreview>,
    pub current_page: u32,
    pub has_more: bool,
}

/// `TmdbEntityBrowseData`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TmdbEntityBrowseData {
    pub header: TmdbEntityHeader,
    pub rails: Vec<TmdbEntityRail>,
}

/// `TmdbEntityRailPageResult`.
#[derive(Debug, Clone, PartialEq)]
pub struct TmdbEntityRailPageResult {
    pub items: Vec<MetaPreview>,
    pub has_more: bool,
}

/// `TmdbCompanyDetailsResponse` / `TmdbNetworkDetailsResponse` (networks have no description).
#[derive(Debug, Default, Deserialize)]
struct EntityDetailsResponse {
    id: i64,
    name: Option<String>,
    description: Option<String>,
    headquarters: Option<String>,
    logo_path: Option<String>,
    origin_country: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct DiscoverResponse {
    #[serde(default)]
    results: Vec<DiscoverResult>,
    total_pages: Option<u32>,
}

/// `TmdbDiscoverResult`.
#[derive(Debug, Default, Deserialize)]
struct DiscoverResult {
    #[serde(default)]
    id: i64,
    title: Option<String>,
    name: Option<String>,
    original_title: Option<String>,
    original_name: Option<String>,
    poster_path: Option<String>,
    backdrop_path: Option<String>,
    overview: Option<String>,
    release_date: Option<String>,
    first_air_date: Option<String>,
}

/// `discoverResultsContainCjkTitles`.
fn discover_results_contain_cjk_titles(results: &[DiscoverResult]) -> bool {
    results.iter().any(|result| {
        result
            .title
            .as_deref()
            .or(result.name.as_deref())
            .is_some_and(contains_cjk_or_hangul)
    })
}

/// `englishDiscoverTitlesById`: the first non-CJK title or name per id.
fn english_discover_titles_by_id(results: &[DiscoverResult]) -> HashMap<i64, String> {
    let mut titles = HashMap::new();
    for result in results {
        let text = [result.title.as_deref(), result.name.as_deref()]
            .into_iter()
            .flatten()
            .map(str::trim)
            .find(|value| !value.is_empty());
        if let Some(text) = text
            && !contains_cjk_or_hangul(text)
        {
            titles.entry(result.id).or_insert_with(|| text.to_owned());
        }
    }
    titles
}

/// `mapEntityDiscoverResult`: titled results with a poster (or backdrop) only; the desktop
/// banner is the `w1280` backdrop.
fn map_entity_discover_result(
    result: &DiscoverResult,
    media_type: TmdbEntityMediaType,
    preferred_language: &str,
    english_titles: &HashMap<i64, String>,
) -> Option<MetaPreview> {
    let title = resolve_person_name(
        result.title.as_deref().or(result.name.as_deref()),
        result
            .original_title
            .as_deref()
            .or(result.original_name.as_deref()),
        english_titles.get(&result.id).map(String::as_str),
        preferred_language,
    )?;
    let poster = build_image_url(result.poster_path.as_deref(), "w500")
        .or_else(|| build_image_url(result.backdrop_path.as_deref(), "w780"))?;
    let date = match media_type {
        TmdbEntityMediaType::Movie => &result.release_date,
        TmdbEntityMediaType::Tv => &result.first_air_date,
    };
    Some(MetaPreview {
        id: format!("tmdb:{}", result.id),
        kind: match media_type {
            TmdbEntityMediaType::Tv => "series",
            TmdbEntityMediaType::Movie => "movie",
        }
        .to_owned(),
        name: title,
        poster: Some(poster),
        banner: build_image_url(result.backdrop_path.as_deref(), "w1280"),
        logo: None,
        poster_shape: PosterShape::default(),
        description: result.overview.clone().filter(|value| !value.trim().is_empty()),
        release_info: date.as_ref().map(|value| value.chars().take(4).collect()),
        ..MetaPreview::default()
    })
}

/// `buildEntityMediaOrder`: networks only have series; companies lead with the source type.
fn build_entity_media_order(kind: TmdbEntityKind, source_type: &str) -> Vec<TmdbEntityMediaType> {
    if kind == TmdbEntityKind::Network {
        return vec![TmdbEntityMediaType::Tv];
    }
    if source_type == "movie" {
        vec![TmdbEntityMediaType::Movie, TmdbEntityMediaType::Tv]
    } else {
        vec![TmdbEntityMediaType::Tv, TmdbEntityMediaType::Movie]
    }
}

/// `normalizeEntitySourceType`.
fn normalize_entity_source_type(source_type: &str) -> &'static str {
    match source_type.trim().to_lowercase().as_str() {
        "movie" => "movie",
        _ => "tv",
    }
}

fn non_blank(value: &Option<String>) -> Option<String> {
    value.clone().filter(|text| !text.trim().is_empty())
}

impl TmdbMetadataService {
    /// `fetchEntityBrowse`: the header and the Popular / Top Rated / Recent rails per media
    /// type (empty rails dropped). `None` when TMDB is off or neither the header nor a rail
    /// loads. Cached per entity, source type and language.
    pub async fn fetch_entity_browse(
        &self,
        settings: &TmdbSettings,
        api_key: &str,
        kind: TmdbEntityKind,
        entity_id: i64,
        source_type: &str,
        fallback_name: Option<&str>,
    ) -> Option<TmdbEntityBrowseData> {
        if !settings.enabled {
            return None;
        }
        let language = normalize_tmdb_language(Some(&settings.language));
        let source_type = normalize_entity_source_type(source_type);
        let cache_key = format!("{}:{entity_id}:{source_type}:{language}", kind.route_value());
        if let Some(cached) = self
            .entity_browse_cache
            .lock()
            .expect("tmdb cache")
            .get(&cache_key)
        {
            return Some(cached.clone());
        }

        let rail_specs: Vec<(TmdbEntityMediaType, TmdbEntityRailType)> =
            build_entity_media_order(kind, source_type)
                .into_iter()
                .flat_map(|media_type| {
                    TmdbEntityRailType::ENTRIES
                        .into_iter()
                        .map(move |rail_type| (media_type, rail_type))
                })
                .collect();
        let (header, rails) = futures::join!(
            self.fetch_entity_header(api_key, kind, entity_id, fallback_name, &language),
            join_all(rail_specs.iter().map(|&(media_type, rail_type)| {
                let language = language.as_str();
                async move {
                    let page = self
                        .fetch_entity_rail_page(api_key, kind, entity_id, media_type, rail_type, language, 1)
                        .await;
                    (!page.items.is_empty()).then_some(TmdbEntityRail {
                        media_type,
                        rail_type,
                        items: page.items,
                        current_page: 1,
                        has_more: page.has_more,
                    })
                }
            })),
        );
        let rails: Vec<TmdbEntityRail> = rails.into_iter().flatten().collect();
        if header.is_none() && rails.is_empty() {
            return None;
        }

        let data = TmdbEntityBrowseData {
            header: header.unwrap_or_else(|| TmdbEntityHeader {
                id: entity_id,
                kind,
                name: fallback_name
                    .filter(|name| !name.trim().is_empty())
                    .unwrap_or("Unknown")
                    .to_owned(),
                logo: None,
                origin_country: None,
                secondary_label: None,
                description: None,
            }),
            rails,
        };
        self.entity_browse_cache
            .lock()
            .expect("tmdb cache")
            .insert(cache_key, data.clone());
        Some(data)
    }

    /// `fetchEntityRailPage`: one `discover/movie` or `discover/tv` page for the rail, at most
    /// 20 items; Top Rated needs 200 votes. Non-CJK languages fall back to the English titles
    /// when a localized title is CJK. Networks have no movie rails.
    #[allow(clippy::too_many_arguments)]
    pub async fn fetch_entity_rail_page(
        &self,
        api_key: &str,
        kind: TmdbEntityKind,
        entity_id: i64,
        media_type: TmdbEntityMediaType,
        rail_type: TmdbEntityRailType,
        language: &str,
        page: u32,
    ) -> TmdbEntityRailPageResult {
        if kind == TmdbEntityKind::Network && media_type == TmdbEntityMediaType::Movie {
            return TmdbEntityRailPageResult {
                items: Vec::new(),
                has_more: false,
            };
        }
        let cache_key = format!(
            "{}:{entity_id}:{}:{}:{language}:page:{page}",
            kind.route_value(),
            media_type.value(),
            rail_type.value()
        );
        if let Some(cached) = self.entity_rail_cache.lock().expect("tmdb cache").get(&cache_key) {
            return TmdbEntityRailPageResult {
                items: cached.clone(),
                has_more: !cached.is_empty(),
            };
        }

        let sort_by = match (media_type, rail_type) {
            (_, TmdbEntityRailType::Popular) => "popularity.desc",
            (_, TmdbEntityRailType::TopRated) => "vote_average.desc",
            (TmdbEntityMediaType::Movie, TmdbEntityRailType::Recent) => "primary_release_date.desc",
            (TmdbEntityMediaType::Tv, TmdbEntityRailType::Recent) => "first_air_date.desc",
        };
        let endpoint = format!("discover/{}", media_type.value());
        let entity = entity_id.to_string();
        let page_text = page.to_string();
        let vote_floor = ENTITY_TOP_RATED_VOTE_FLOOR.to_string();
        let filter = match (media_type, kind) {
            (TmdbEntityMediaType::Tv, TmdbEntityKind::Network) => "with_networks",
            _ => "with_companies",
        };
        let mut query = vec![
            ("language", language),
            ("page", page_text.as_str()),
            ("sort_by", sort_by),
            (filter, entity.as_str()),
        ];
        if rail_type == TmdbEntityRailType::TopRated {
            query.push(("vote_count.gte", vote_floor.as_str()));
        }

        let response = self.fetch::<DiscoverResponse>(api_key, &endpoint, &query).await;
        let total_pages = response
            .as_ref()
            .and_then(|response| response.total_pages)
            .unwrap_or(page);
        let results = response.map(|response| response.results).unwrap_or_default();

        let is_cjk_language =
            language.starts_with("ja") || language.starts_with("ko") || language.starts_with("zh");
        let english_titles =
            if language != "en" && !is_cjk_language && discover_results_contain_cjk_titles(&results) {
                query[0] = ("language", "en");
                english_discover_titles_by_id(
                    &self
                        .fetch::<DiscoverResponse>(api_key, &endpoint, &query)
                        .await
                        .map(|response| response.results)
                        .unwrap_or_default(),
                )
            } else {
                HashMap::new()
            };

        let items: Vec<MetaPreview> = results
            .iter()
            .filter(|result| result.id > 0)
            .filter_map(|result| map_entity_discover_result(result, media_type, language, &english_titles))
            .take(ENTITY_RAIL_MAX_ITEMS)
            .collect();
        let has_more = page < total_pages && !items.is_empty();

        if !items.is_empty() {
            self.entity_rail_cache
                .lock()
                .expect("tmdb cache")
                .insert(cache_key, items.clone());
        }
        TmdbEntityRailPageResult { items, has_more }
    }

    /// `fetchEntityHeader`: `company/{id}` or `network/{id}` (no language), else a header with
    /// only the fallback name.
    async fn fetch_entity_header(
        &self,
        api_key: &str,
        kind: TmdbEntityKind,
        entity_id: i64,
        fallback_name: Option<&str>,
        language: &str,
    ) -> Option<TmdbEntityHeader> {
        let cache_key = format!("{}:{entity_id}:{language}:header", kind.route_value());
        if let Some(cached) = self
            .entity_header_cache
            .lock()
            .expect("tmdb cache")
            .get(&cache_key)
        {
            return Some(cached.clone());
        }
        let fallback_name = fallback_name.filter(|name| !name.trim().is_empty());
        let header = self
            .fetch::<EntityDetailsResponse>(api_key, &format!("{}/{entity_id}", kind.route_value()), &[])
            .await
            .map(|body| TmdbEntityHeader {
                id: body.id,
                kind,
                name: non_blank(&body.name)
                    .or_else(|| fallback_name.map(str::to_owned))
                    .unwrap_or_else(|| "Unknown".to_owned()),
                logo: build_image_url(body.logo_path.as_deref(), "w500"),
                origin_country: non_blank(&body.origin_country),
                secondary_label: non_blank(&body.headquarters),
                description: match kind {
                    TmdbEntityKind::Company => non_blank(&body.description),
                    TmdbEntityKind::Network => None,
                },
            })
            .or_else(|| {
                fallback_name.map(|name| TmdbEntityHeader {
                    id: entity_id,
                    kind,
                    name: name.to_owned(),
                    logo: None,
                    origin_country: None,
                    secondary_label: None,
                    description: None,
                })
            });
        if let Some(header) = &header {
            self.entity_header_cache
                .lock()
                .expect("tmdb cache")
                .insert(cache_key, header.clone());
        }
        header
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entity_kind_and_source_type_normalize_like_the_routes() {
        assert_eq!(
            TmdbEntityKind::from_route_value(" Network "),
            TmdbEntityKind::Network
        );
        assert_eq!(
            TmdbEntityKind::from_route_value("studio"),
            TmdbEntityKind::Company
        );
        assert_eq!(normalize_entity_source_type("Movie"), "movie");
        assert_eq!(normalize_entity_source_type("series"), "tv");
        assert_eq!(normalize_entity_source_type(""), "tv");
        assert_eq!(
            build_entity_media_order(TmdbEntityKind::Network, "movie"),
            vec![TmdbEntityMediaType::Tv]
        );
        assert_eq!(
            build_entity_media_order(TmdbEntityKind::Company, "movie"),
            vec![TmdbEntityMediaType::Movie, TmdbEntityMediaType::Tv]
        );
        assert_eq!(
            build_entity_media_order(TmdbEntityKind::Company, "tv"),
            vec![TmdbEntityMediaType::Tv, TmdbEntityMediaType::Movie]
        );
    }
}
