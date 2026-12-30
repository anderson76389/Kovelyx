//! `TraktPublicListSourceResolver` (`features/trakt/TraktPublicListSourceResolver.kt`): public
//! Trakt lists as collection folder sources, read with the app's client id only (no user token).

use std::sync::LazyLock;

use nuvio_core::collections::{
    CollectionSource, CollectionSourceError, CollectionSourcePage, TmdbCollectionMediaType,
    kotlin_double_string, normalize_trakt_list_sort, normalize_trakt_sort_how,
};
use nuvio_core::meta::{MetaPreview, PosterShape};
use nuvio_net::HttpClient;
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::trakt::TRAKT_API_VERSION;
use crate::trakt_ids::{TraktExternalIds, normalize_trakt_content_id};
use crate::trakt_library::{TraktImagesDto, to_trakt_image_url};

/// `PAGE_LIMIT`.
pub const PAGE_LIMIT: u32 = 50;
const MAX_RESPONSE_BYTES: usize = 8 * 1024 * 1024;

const CREDENTIALS_MISSING: &str = "collections_trakt_credentials_missing";
const MISSING_LIST_ID: &str = "collections_trakt_missing_list_id";
const INVALID_LIST_ID_OR_URL: &str = "collections_trakt_invalid_list_id_or_url";
const MISSING_NUMERIC_ID: &str = "collections_trakt_missing_numeric_id";
const NOT_FOUND_OR_PRIVATE: &str = "collections_trakt_list_not_found_or_private";
const RATE_LIMIT_REACHED: &str = "collections_trakt_rate_limit_reached";
const ERROR_WITH_CODE: &str = "collections_trakt_error_with_code";
const LOAD_FAILED: &str = "collections_editor_trakt_load_failed";
const REQUEST_FAILED: &str = "collections_trakt_request_failed";

/// `TraktPublicListImportMetadata`.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TraktPublicListImportMetadata {
    pub title: Option<String>,
    pub cover_image_url: Option<String>,
    pub trakt_list_id: Option<i64>,
}

/// `TraktPublicListSearchResult`, before its texts: the editor builds `title` (with
/// `collections_editor_trakt_fallback_title` when `name` is missing) and the subtitle from the
/// owner, `collections_trakt_list_items_count` and `collections_trakt_list_likes_count`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TraktPublicListSearchResult {
    pub trakt_list_id: i64,
    pub name: Option<String>,
    pub owner: Option<String>,
    pub item_count: Option<i64>,
    pub like_count: Option<i64>,
    pub cover_image_url: Option<String>,
    pub sort_by: Option<String>,
    pub sort_how: Option<String>,
}

#[derive(Deserialize)]
struct SearchResultDto {
    #[serde(default, rename = "type")]
    kind: Option<String>,
    #[serde(default)]
    list: Option<ListSummaryDto>,
}

#[derive(Deserialize)]
struct ProminentListDto {
    #[serde(default)]
    like_count: Option<i64>,
    #[serde(default)]
    list: Option<ListSummaryDto>,
}

#[derive(Deserialize)]
struct ListSummaryDto {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    sort_by: Option<String>,
    #[serde(default)]
    sort_how: Option<String>,
    #[serde(default)]
    item_count: Option<i64>,
    #[serde(default)]
    likes: Option<i64>,
    #[serde(default)]
    ids: Option<ListIdsDto>,
    #[serde(default)]
    user: Option<UserDto>,
    #[serde(default)]
    images: Option<ListImagesDto>,
}

#[derive(Deserialize)]
struct ListImagesDto {
    #[serde(default)]
    posters: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct ListIdsDto {
    #[serde(default)]
    trakt: Option<i64>,
}

#[derive(Deserialize)]
struct UserDto {
    #[serde(default)]
    username: Option<String>,
}

#[derive(Deserialize)]
struct ListItemDto {
    #[serde(default)]
    movie: Option<MediaDto>,
    #[serde(default)]
    show: Option<MediaDto>,
}

/// `PublicTraktMovieDto` / `PublicTraktShowDto` (`released` or `first_aired`).
#[derive(Deserialize)]
struct MediaDto {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    year: Option<i32>,
    #[serde(default)]
    ids: Option<TraktExternalIds>,
    #[serde(default)]
    overview: Option<String>,
    #[serde(default)]
    released: Option<String>,
    #[serde(default)]
    first_aired: Option<String>,
    #[serde(default)]
    rating: Option<f64>,
    #[serde(default)]
    genres: Option<Vec<String>>,
    #[serde(default)]
    images: Option<TraktImagesDto>,
}

fn non_blank(value: &Option<String>) -> Option<String> {
    value.clone().filter(|value| !value.trim().is_empty())
}

/// `firstTraktImageUrl`.
fn first_image(list: &Option<Vec<String>>) -> Option<String> {
    list.as_ref()?
        .iter()
        .find(|url| !url.trim().is_empty())
        .map(|url| to_trakt_image_url(url))
}

impl MediaDto {
    /// `PublicTraktMovieDto.toPreview` / `PublicTraktShowDto.toPreview`.
    fn to_preview(&self, media_type: TmdbCollectionMediaType) -> Option<MetaPreview> {
        let title = non_blank(&self.title)?;
        let is_movie = media_type == TmdbCollectionMediaType::Movie;
        let fallback = match &self.ids {
            Some(TraktExternalIds {
                trakt: Some(trakt), ..
            }) => Some(format!("trakt:{trakt}")),
            Some(TraktExternalIds { slug: Some(slug), .. }) if !slug.trim().is_empty() => {
                Some(format!("{}:{slug}", if is_movie { "movie" } else { "series" }))
            }
            _ => None,
        };
        let id = normalize_trakt_content_id(self.ids.as_ref(), fallback.as_deref());
        if id.trim().is_empty() {
            return None;
        }
        let date = if is_movie {
            self.released.clone()
        } else {
            self.first_aired.clone()
        };
        let images = self.images.clone().unwrap_or_default();
        Some(MetaPreview {
            id,
            kind: media_type.content_type().to_owned(),
            name: title,
            poster: images.best_poster(),
            banner: images.best_backdrop(),
            logo: images.best_logo(),
            poster_shape: PosterShape::Poster,
            description: non_blank(&self.overview),
            release_info: self
                .year
                .map(|year| year.to_string())
                .or_else(|| date.as_deref().map(|date| date.chars().take(4).collect())),
            raw_release_date: date,
            imdb_rating: self
                .rating
                .map(|rating| kotlin_double_string((rating * 10.0 + 0.5).floor() / 10.0)),
            genres: self.genres.clone().unwrap_or_default(),
            ..MetaPreview::default()
        })
    }
}

impl ListSummaryDto {
    /// `toPublicListResult`: lists without a numeric id are skipped.
    fn to_result(&self, like_count: Option<i64>) -> Option<TraktPublicListSearchResult> {
        Some(TraktPublicListSearchResult {
            trakt_list_id: self.ids.as_ref()?.trakt?,
            name: non_blank(&self.name),
            owner: self.user.as_ref().and_then(|user| non_blank(&user.username)),
            item_count: self.item_count,
            like_count: like_count.or(self.likes),
            cover_image_url: self
                .images
                .as_ref()
                .and_then(|images| first_image(&images.posters)),
            sort_by: self.sort_by.clone(),
            sort_how: self.sort_how.clone(),
        })
    }
}

static ID_PARAMETER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[?&]id=([^&#/]+)").unwrap());
static LIST_URL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)trakt\.tv/lists/([^/?#]+)").unwrap());
static USER_LIST_URL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)trakt\.tv/users/[^/]+/lists/([^/?#]+)").unwrap());
static SLUG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z0-9_-]+$").unwrap());

/// `parseTraktListPath`: a numeric id, an `id=` parameter, a `trakt.tv/lists/` or
/// `trakt.tv/users/<user>/lists/` URL, or a bare slug.
pub fn parse_trakt_list_path(input: &str) -> Option<String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(id) = trimmed.parse::<i64>() {
        return Some(id.to_string());
    }
    for regex in [&*ID_PARAMETER, &*LIST_URL, &*USER_LIST_URL] {
        if let Some(found) = regex
            .captures(trimmed)
            .and_then(|captures| captures.get(1))
            .map(|found| found.as_str())
            .filter(|found| !found.trim().is_empty())
        {
            return Some(found.to_owned());
        }
    }
    SLUG.is_match(trimmed).then(|| trimmed.to_owned())
}

/// `encodeURLParameter`: everything but `A-Z a-z 0-9 - . _ ~` percent-encoded.
fn encode_parameter(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// `errorMessageFor`.
fn error_for(code: u16, fallback: &'static str) -> CollectionSourceError {
    match code {
        401 | 403 | 404 => CollectionSourceError::key(NOT_FOUND_OR_PRIVATE),
        429 => CollectionSourceError::key(RATE_LIMIT_REACHED),
        _ => CollectionSourceError {
            key: ERROR_WITH_CODE,
            fallback_key: Some(fallback),
            code: Some(code),
            message: None,
        },
    }
}

struct RawResponse {
    status: u16,
    body: String,
    page_count: Option<i64>,
}

/// `TraktPublicListSourceResolver` against `base_url` (the Trakt API root) with `client_id`.
pub struct TraktPublicListResolver<'a> {
    pub http: &'a HttpClient,
    pub base_url: &'a str,
    pub client_id: &'a str,
}

impl TraktPublicListResolver<'_> {
    /// `buildTraktUrl`.
    fn url(&self, endpoint: &str, query: &[(&str, &str)]) -> String {
        let endpoint = endpoint.trim().trim_matches('/');
        let query = query
            .iter()
            .filter(|(_, value)| !value.trim().is_empty())
            .map(|(key, value)| format!("{}={}", encode_parameter(key), encode_parameter(value)))
            .collect::<Vec<_>>()
            .join("&");
        let base = self.base_url.trim_end_matches('/');
        if query.is_empty() {
            format!("{base}/{endpoint}")
        } else {
            format!("{base}/{endpoint}?{query}")
        }
    }

    /// `requestRaw`: the public request with the client id; never an error for a status.
    async fn request_raw(
        &self,
        endpoint: &str,
        query: &[(&str, &str)],
    ) -> Result<RawResponse, CollectionSourceError> {
        if self.client_id.trim().is_empty() {
            return Err(CollectionSourceError::key(CREDENTIALS_MISSING));
        }
        let headers = [
            ("Accept".to_owned(), "application/json".to_owned()),
            ("trakt-api-version".to_owned(), TRAKT_API_VERSION.to_owned()),
            ("trakt-api-key".to_owned(), self.client_id.to_owned()),
        ];
        let response = self
            .http
            .request_raw(
                "GET",
                &self.url(endpoint, query),
                &headers,
                "",
                MAX_RESPONSE_BYTES,
            )
            .await
            .map_err(|error| {
                log::warn!("Trakt public list request failed for {endpoint}: {error}");
                CollectionSourceError::message(error.to_string())
            })?;
        let page_count = response
            .headers
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case("x-pagination-page-count"))
            .and_then(|(_, value)| value.split(',').next()?.trim().parse().ok());
        Ok(RawResponse {
            status: response.status,
            body: response.body,
            page_count,
        })
    }

    /// `requestJson`: a non-2xx status is `errorMessageFor(code, request_failed)`.
    async fn request_json<T: serde::de::DeserializeOwned>(
        &self,
        endpoint: &str,
        query: &[(&str, &str)],
    ) -> Result<T, CollectionSourceError> {
        let response = self.request_raw(endpoint, query).await?;
        if !(200..300).contains(&response.status) {
            return Err(error_for(response.status, REQUEST_FAILED));
        }
        serde_json::from_str(&response.body).map_err(|error| {
            log::warn!("Failed to parse Trakt response for {endpoint}: {error}");
            CollectionSourceError::message(error.to_string())
        })
    }

    /// `resolve`: one page (`PAGE_LIMIT` items) of `lists/<id>/items/<movie|show>`.
    pub async fn resolve(
        &self,
        source: &CollectionSource,
        page: u32,
    ) -> Result<CollectionSourcePage, CollectionSourceError> {
        let list_id = source
            .trakt_list_id
            .filter(|id| *id > 0)
            .ok_or_else(|| CollectionSourceError::key(MISSING_LIST_ID))?;
        let media_type = source.tmdb_media_type();
        let kind = match media_type {
            TmdbCollectionMediaType::Movie => "movie",
            TmdbCollectionMediaType::Tv => "show",
        };
        let page_text = page.to_string();
        let limit = PAGE_LIMIT.to_string();
        let response = self
            .request_raw(
                &format!("lists/{list_id}/items/{kind}"),
                &[
                    ("extended", "full,images"),
                    ("page", &page_text),
                    ("limit", &limit),
                    ("sort_by", normalize_trakt_list_sort(source.sort_by.as_deref())),
                    ("sort_how", normalize_trakt_sort_how(source.sort_how.as_deref())),
                ],
            )
            .await?;
        if !(200..300).contains(&response.status) {
            return Err(error_for(response.status, LOAD_FAILED));
        }
        let raw: Vec<ListItemDto> = serde_json::from_str(&response.body)
            .map_err(|error| CollectionSourceError::message(error.to_string()))?;
        let mut seen = std::collections::HashSet::new();
        let items: Vec<MetaPreview> = raw
            .iter()
            .filter_map(|item| match media_type {
                TmdbCollectionMediaType::Movie => item.movie.as_ref()?.to_preview(media_type),
                TmdbCollectionMediaType::Tv => item.show.as_ref()?.to_preview(media_type),
            })
            .filter(|item| seen.insert(item.stable_key()))
            .collect();
        let page_count = response.page_count.unwrap_or(i64::from(page));
        let next_skip = (i64::from(page) < page_count && !items.is_empty()).then(|| page as usize + 1);
        Ok(CollectionSourcePage {
            raw_item_count: items.len(),
            items,
            next_skip,
        })
    }

    /// `listImportMetadata`: the list's title, first poster and numeric id.
    pub async fn list_import_metadata(
        &self,
        input: &str,
    ) -> Result<TraktPublicListImportMetadata, CollectionSourceError> {
        let id_path =
            parse_trakt_list_path(input).ok_or_else(|| CollectionSourceError::key(INVALID_LIST_ID_OR_URL))?;
        let list: ListSummaryDto = self
            .request_json(&format!("lists/{id_path}"), &[("extended", "full,images")])
            .await?;
        let id = list
            .ids
            .as_ref()
            .and_then(|ids| ids.trakt)
            .or_else(|| id_path.parse().ok())
            .ok_or_else(|| CollectionSourceError::key(MISSING_NUMERIC_ID))?;
        Ok(TraktPublicListImportMetadata {
            title: non_blank(&list.name),
            cover_image_url: list
                .images
                .as_ref()
                .and_then(|images| first_image(&images.posters)),
            trakt_list_id: Some(id),
        })
    }

    /// `searchPublicLists`: the first 20 `search/list` results.
    pub async fn search_public_lists(
        &self,
        query: &str,
    ) -> Result<Vec<TraktPublicListSearchResult>, CollectionSourceError> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Ok(Vec::new());
        }
        let results: Vec<SearchResultDto> = self
            .request_json(
                "search/list",
                &[
                    ("query", trimmed),
                    ("extended", "full,images"),
                    ("page", "1"),
                    ("limit", "20"),
                ],
            )
            .await?;
        Ok(results
            .iter()
            .filter(|result| {
                result
                    .kind
                    .as_deref()
                    .is_some_and(|kind| kind.eq_ignore_ascii_case("list"))
            })
            .filter_map(|result| result.list.as_ref()?.to_result(None))
            .collect())
    }

    /// `trendingPublicLists` (`lists/trending`) / `popularPublicLists` (`lists/popular`).
    pub async fn prominent_lists(
        &self,
        trending: bool,
    ) -> Result<Vec<TraktPublicListSearchResult>, CollectionSourceError> {
        let endpoint = if trending {
            "lists/trending"
        } else {
            "lists/popular"
        };
        let lists: Vec<ProminentListDto> = self
            .request_json(
                endpoint,
                &[("extended", "full,images"), ("page", "1"), ("limit", "20")],
            )
            .await?;
        Ok(lists
            .iter()
            .filter_map(|item| item.list.as_ref()?.to_result(item.like_count))
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nuvio_net::NetConfig;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    /// A local Trakt stand-in: one canned answer (status, extra headers, body) per request.
    fn serve(responses: Vec<(u16, &'static str, String)>) -> (String, std::thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let mut requests = Vec::new();
            for (status, headers, body) in responses {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buffer = [0u8; 8192];
                let read = stream.read(&mut buffer).unwrap();
                let request = String::from_utf8_lossy(&buffer[..read]).into_owned();
                let mut lines = request.lines();
                let mut record = lines.next().unwrap_or_default().to_owned();
                for line in lines {
                    let lower = line.to_ascii_lowercase();
                    if lower.starts_with("trakt-api-key:") || lower.starts_with("authorization:") {
                        record.push_str(&format!(" | {line}"));
                    }
                }
                requests.push(record);
                let response = format!(
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(response.as_bytes()).unwrap();
            }
            requests
        });
        (base, handle)
    }

    fn source(json: serde_json::Value) -> CollectionSource {
        serde_json::from_value(json).unwrap()
    }

    #[test]
    fn list_paths_come_from_ids_urls_and_slugs() {
        assert_eq!(parse_trakt_list_path(" 123 ").as_deref(), Some("123"));
        assert_eq!(
            parse_trakt_list_path("https://trakt.tv/users/someone/lists/best-of?sort=rank").as_deref(),
            Some("best-of")
        );
        assert_eq!(
            parse_trakt_list_path("https://TRAKT.tv/lists/987").as_deref(),
            Some("987")
        );
        assert_eq!(
            parse_trakt_list_path("https://x.invalid/?id=55").as_deref(),
            Some("55")
        );
        assert_eq!(parse_trakt_list_path("my_list-2").as_deref(), Some("my_list-2"));
        assert_eq!(parse_trakt_list_path("two words"), None);
        assert_eq!(parse_trakt_list_path("  "), None);
    }

    #[test]
    fn parameters_are_encoded_like_ktor() {
        assert_eq!(encode_parameter("full,images"), "full%2Cimages");
        assert_eq!(encode_parameter("a b&c~"), "a%20b%26c~");
    }

    #[tokio::test]
    async fn list_items_page_with_the_client_id_only() {
        let body = serde_json::json!([
            {"show": {"title": "Show", "year": 2019, "ids": {"trakt": 1, "imdb": "tt1", "tmdb": 2},
                "rating": 8.26, "genres": ["drama"], "first_aired": "2019-04-01T00:00:00.000Z",
                "images": {"poster": ["media.trakt.tv/p.jpg"], "fanart": ["//media.trakt.tv/f.jpg"]}}},
            {"show": {"title": "Slug only", "ids": {"slug": "slug-only"}}},
            {"show": {"title": "Again", "ids": {"imdb": "tt1"}}},
            {"movie": {"title": "Not a show", "ids": {"trakt": 9}}},
            {"show": {"title": "", "ids": {"trakt": 3}}}
        ])
        .to_string();
        let (base, server) = serve(vec![(200, "X-Pagination-Page-Count: 2\r\n", body)]);
        let http = HttpClient::new(NetConfig::default()).unwrap();
        let resolver = TraktPublicListResolver {
            http: &http,
            base_url: &base,
            client_id: "cid",
        };
        let list = source(
            serde_json::json!({"provider": "trakt", "traktListId": 42, "mediaType": "TV",
            "sortBy": "Added", "sortHow": "sideways"}),
        );
        let page = resolver.resolve(&list, 1).await.unwrap();
        let ids: Vec<String> = page.items.iter().map(MetaPreview::stable_key).collect();
        assert_eq!(ids, ["series:tt1", "series:series:slug-only"]);
        assert_eq!(page.next_skip, Some(2));
        let show = &page.items[0];
        assert_eq!(show.release_info.as_deref(), Some("2019"));
        assert_eq!(show.imdb_rating.as_deref(), Some("8.3"));
        assert_eq!(show.poster.as_deref(), Some("https://media.trakt.tv/p.jpg"));
        assert_eq!(show.banner.as_deref(), Some("https://media.trakt.tv/f.jpg"));
        assert_eq!(show.genres, ["drama"]);
        assert_eq!(
            server.join().unwrap(),
            [
                "GET /lists/42/items/show?extended=full%2Cimages&page=1&limit=50&sort_by=added&sort_how=asc HTTP/1.1 | trakt-api-key: cid"
            ]
        );
    }

    #[tokio::test]
    async fn statuses_map_to_the_upstream_messages() {
        let (base, server) = serve(vec![
            (404, "", "[]".into()),
            (429, "", "[]".into()),
            (502, "", "[]".into()),
            (500, "", "[]".into()),
        ]);
        let http = HttpClient::new(NetConfig::default()).unwrap();
        let resolver = TraktPublicListResolver {
            http: &http,
            base_url: &base,
            client_id: "cid",
        };
        let list = source(serde_json::json!({"provider": "trakt", "traktListId": 7}));
        assert_eq!(
            resolver.resolve(&list, 1).await.unwrap_err().key,
            NOT_FOUND_OR_PRIVATE
        );
        assert_eq!(
            resolver.resolve(&list, 1).await.unwrap_err().key,
            RATE_LIMIT_REACHED
        );
        let error = resolver.resolve(&list, 1).await.unwrap_err();
        assert_eq!(
            (error.key, error.fallback_key, error.code),
            (ERROR_WITH_CODE, Some(LOAD_FAILED), Some(502))
        );
        let error = resolver.search_public_lists("x").await.unwrap_err();
        assert_eq!(
            (error.fallback_key, error.code),
            (Some(REQUEST_FAILED), Some(500))
        );
        server.join().unwrap();
        let missing = source(serde_json::json!({"provider": "trakt", "traktListId": 0}));
        assert_eq!(
            resolver.resolve(&missing, 1).await.unwrap_err().key,
            MISSING_LIST_ID
        );
        let no_client = TraktPublicListResolver {
            http: &http,
            base_url: &base,
            client_id: " ",
        };
        assert_eq!(
            no_client.resolve(&list, 1).await.unwrap_err().key,
            CREDENTIALS_MISSING
        );
    }

    #[tokio::test]
    async fn import_search_and_prominent_lists() {
        let (base, server) = serve(vec![
            (200, "", r#"{"name":"Best","ids":{"trakt":555,"slug":"best"},"images":{"posters":["","media.trakt.tv/x.jpg"]}}"#.into()),
            (200, "", r#"[{"type":"list","list":{"name":"Found","item_count":12,"likes":3,"ids":{"trakt":1},"user":{"username":"owner"},"sort_by":"rank","sort_how":"asc"}},{"type":"user"},{"type":"list","list":{"ids":{}}}]"#.into()),
            (200, "", r#"[{"like_count":40,"list":{"name":"Hot","likes":2,"ids":{"trakt":2}}}]"#.into()),
        ]);
        let http = HttpClient::new(NetConfig::default()).unwrap();
        let resolver = TraktPublicListResolver {
            http: &http,
            base_url: &base,
            client_id: "cid",
        };
        let metadata = resolver
            .list_import_metadata("https://trakt.tv/users/owner/lists/best")
            .await
            .unwrap();
        assert_eq!(metadata.title.as_deref(), Some("Best"));
        assert_eq!(metadata.trakt_list_id, Some(555));
        assert_eq!(
            metadata.cover_image_url.as_deref(),
            Some("https://media.trakt.tv/x.jpg")
        );
        let found = resolver.search_public_lists(" found lists ").await.unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].owner.as_deref(), Some("owner"));
        assert_eq!((found[0].item_count, found[0].like_count), (Some(12), Some(3)));
        let trending = resolver.prominent_lists(true).await.unwrap();
        assert_eq!(trending[0].like_count, Some(40));
        let requests = server.join().unwrap();
        assert!(requests[0].starts_with("GET /lists/best?extended=full%2Cimages "));
        assert!(
            requests[1]
                .starts_with("GET /search/list?query=found%20lists&extended=full%2Cimages&page=1&limit=20 ")
        );
        assert!(requests[2].starts_with("GET /lists/trending?"));
        assert_eq!(
            resolver.list_import_metadata("two words").await.unwrap_err().key,
            INVALID_LIST_ID_OR_URL
        );
    }
}
