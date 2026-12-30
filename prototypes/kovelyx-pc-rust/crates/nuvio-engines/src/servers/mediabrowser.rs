//! Jellyfin/Emby (`MediaBrowserProvider.kt`, `MediaBrowserClient/Mapper/Models.kt`).
//!
//! Includes the `MediaBrowserProvider` trait implementation and the narrow legacy
//! `search_streams` helper still used by the settings/streams shell command until the
//! catalog/matcher slice takes over.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::time::Duration;

use futures::future::BoxFuture;
use nuvio_core::meta::{MetaDetails, MetaPerson, MetaPreview, MetaVideo, PosterShape};
use nuvio_core::streams::StreamSubtitle;
use nuvio_net::HttpClient;
use nuvio_trackers::tracking_media::{TrackingExternalIds, parse_tracking_external_ids};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::matcher::verified_title_matches;
use super::models::{
    ServerCandidate, ServerCapability, ServerDownload, ServerEpisode, ServerError, ServerFailure,
    ServerIndexEntry, ServerItemDetails, ServerLibrary, ServerMediaFacts, ServerMediaKind, ServerPage,
    ServerPlayMethod, ServerPlaybackEvent, ServerPlaybackEventType, ServerPlaybackRequest,
    ServerPlaybackSession, ServerPlaybackTarget, ServerPlayerCapabilities, ServerSession, ServerSignIn,
    ServerTitle, ServerTitleQuery, ServerTrack, ServerUserState,
};
use super::provider::ServerProvider;

const TIMEOUT: Duration = Duration::from_secs(30);
const TICKS_PER_MS: i64 = 10_000;
const API_KEY: &str = "api_key";
const MAX_STREAMING_BITRATE: i64 = 1_000_000_000;
const TITLE_LOOKUP_LIMIT: usize = 20;
const LIST_FIELDS: &str = "Overview,Genres,ProviderIds,PremiereDate";
const DETAIL_FIELDS: &str = "Overview,Genres,ProviderIds,People,Studios,PremiereDate,EndDate";
const TEXT_SUBTITLES: &[&str] = &["srt", "subrip", "ass", "ssa", "vtt", "webvtt"];
const IMAGE_SUBTITLES: &[&str] = &["pgssub", "dvdsub", "dvbsub"];
const EMBEDDED_SUBTITLES: &[&str] = &[
    "srt", "subrip", "ass", "ssa", "vtt", "webvtt", "mov_text", "pgssub", "dvdsub", "dvbsub",
];

fn unsupported<T>(failure: ServerFailure) -> Result<T, ServerError> {
    Err(ServerError::Failure(failure))
}

// ---------------------------------------------------------------------------------------------
// Models (`MediaBrowserModels.kt`)
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct PublicInfo {
    #[serde(default)]
    pub server_name: Option<String>,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub product_name: Option<String>,
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default, rename = "aiostreams")]
    pub aio_streams: Option<Value>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct AuthRequest {
    pub username: String,
    pub pw: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct AuthResult {
    #[serde(default)]
    pub user: Option<UserInfo>,
    #[serde(default)]
    pub access_token: Option<String>,
    #[serde(default)]
    pub server_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct UserInfo {
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct ItemsResult {
    #[serde(default)]
    pub items: Vec<BaseItem>,
    #[serde(default)]
    pub total_record_count: Option<i64>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct BaseItem {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default, rename = "Type")]
    pub kind: Option<String>,
    #[serde(default)]
    pub collection_type: Option<String>,
    #[serde(default)]
    pub overview: Option<String>,
    #[serde(default)]
    pub production_year: Option<i32>,
    #[serde(default)]
    pub premiere_date: Option<String>,
    #[serde(default)]
    pub end_date: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub community_rating: Option<f64>,
    #[serde(default)]
    pub official_rating: Option<String>,
    #[serde(default)]
    pub run_time_ticks: Option<i64>,
    #[serde(default)]
    pub genres: Vec<String>,
    #[serde(default)]
    pub studios: Vec<NamedItem>,
    #[serde(default)]
    pub people: Vec<PersonInfo>,
    #[serde(default)]
    pub provider_ids: HashMap<String, Option<String>>,
    #[serde(default)]
    pub image_tags: HashMap<String, String>,
    #[serde(default)]
    pub backdrop_image_tags: Vec<String>,
    #[serde(default)]
    pub parent_backdrop_item_id: Option<String>,
    #[serde(default)]
    pub parent_backdrop_image_tags: Vec<String>,
    #[serde(default)]
    pub parent_logo_item_id: Option<String>,
    #[serde(default)]
    pub parent_logo_image_tag: Option<String>,
    #[serde(default)]
    pub series_id: Option<String>,
    #[serde(default)]
    pub series_name: Option<String>,
    #[serde(default)]
    pub series_primary_image_tag: Option<String>,
    #[serde(default)]
    pub index_number: Option<i32>,
    #[serde(default)]
    pub index_number_end: Option<i32>,
    #[serde(default)]
    pub parent_index_number: Option<i32>,
    #[serde(default)]
    pub location_type: Option<String>,
    #[serde(default)]
    pub user_data: Option<UserItemData>,
    #[serde(default)]
    pub media_sources: Vec<MediaSource>,
}

impl BaseItem {
    pub fn is_missing(&self) -> bool {
        self.location_type
            .as_deref()
            .is_some_and(|value| value.eq_ignore_ascii_case("Virtual"))
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct NamedItem {
    #[serde(default)]
    pub name: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct PersonInfo {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default, rename = "Type")]
    pub kind: Option<String>,
    #[serde(default)]
    pub primary_image_tag: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct UserItemData {
    #[serde(default)]
    pub playback_position_ticks: Option<i64>,
    #[serde(default)]
    pub played: bool,
    #[serde(default)]
    pub last_played_date: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct MediaSource {
    #[serde(default)]
    pub id: String,
    #[serde(default, rename = "Type")]
    pub kind: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub container: Option<String>,
    #[serde(default)]
    pub size: Option<i64>,
    /// Bits per second.
    #[serde(default)]
    pub bitrate: Option<i64>,
    #[serde(default)]
    pub e_tag: Option<String>,
    #[serde(default)]
    pub supports_direct_play: bool,
    #[serde(default)]
    pub supports_direct_stream: bool,
    #[serde(default)]
    pub transcoding_url: Option<String>,
    #[serde(default)]
    pub default_audio_stream_index: Option<i32>,
    #[serde(default)]
    pub media_streams: Vec<MediaStream>,
}

impl MediaSource {
    pub fn is_placeholder(&self) -> bool {
        self.kind
            .as_deref()
            .is_some_and(|value| value.eq_ignore_ascii_case("Placeholder"))
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct MediaStream {
    #[serde(default, rename = "Type")]
    pub kind: Option<String>,
    #[serde(default)]
    pub index: Option<i32>,
    #[serde(default)]
    pub codec: Option<String>,
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default)]
    pub display_title: Option<String>,
    /// The track's own title, free text its owner sets; `DisplayTitle` starts with it when set.
    #[serde(default)]
    pub title: Option<String>,
    /// An audio track's format in full: "Dolby TrueHD + Dolby Atmos", "DTS-HD MA".
    #[serde(default)]
    pub profile: Option<String>,
    #[serde(default)]
    pub channel_layout: Option<String>,
    #[serde(default)]
    pub width: Option<i32>,
    #[serde(default)]
    pub height: Option<i32>,
    #[serde(default)]
    pub is_external: bool,
    #[serde(default)]
    pub delivery_method: Option<String>,
    #[serde(default)]
    pub delivery_url: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct PlaybackInfoRequest {
    pub user_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub media_source_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio_stream_index: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subtitle_stream_index: Option<i32>,
    pub max_streaming_bitrate: i64,
    pub enable_direct_play: bool,
    pub enable_direct_stream: bool,
    pub enable_transcoding: bool,
    pub allow_video_stream_copy: bool,
    pub allow_audio_stream_copy: bool,
    pub auto_open_live_stream: bool,
    pub is_playback: bool,
    pub device_profile: DeviceProfile,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct DeviceProfile {
    pub name: String,
    pub max_streaming_bitrate: i64,
    pub direct_play_profiles: Vec<DirectPlayProfile>,
    pub transcoding_profiles: Vec<TranscodingProfile>,
    pub subtitle_profiles: Vec<SubtitleProfile>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct DirectPlayProfile {
    #[serde(rename = "Type")]
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub container: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub video_codec: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio_codec: Option<String>,
}

impl Default for DirectPlayProfile {
    fn default() -> Self {
        Self {
            kind: "Video".into(),
            container: None,
            video_codec: None,
            audio_codec: None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct TranscodingProfile {
    #[serde(rename = "Type")]
    pub kind: String,
    pub container: String,
    pub video_codec: String,
    pub audio_codec: String,
    pub protocol: String,
    pub context: String,
    pub max_audio_channels: String,
    pub min_segments: i32,
    pub break_on_non_key_frames: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct SubtitleProfile {
    pub format: String,
    pub method: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct PlaybackInfoResult {
    #[serde(default)]
    pub media_sources: Vec<MediaSource>,
    #[serde(default)]
    pub play_session_id: Option<String>,
    #[serde(default)]
    pub error_code: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct PlaybackReport {
    pub item_id: String,
    pub media_source_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub play_session_id: Option<String>,
    pub position_ticks: i64,
    pub is_paused: bool,
    pub play_method: String,
    pub can_seek: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_name: Option<String>,
}

// ---------------------------------------------------------------------------------------------
// URLs, client and mapper (`MediaBrowserClient.kt`, `MediaBrowserMapper.kt`)
// ---------------------------------------------------------------------------------------------

pub fn build_url(
    base_url: &str,
    path: &str,
    query: &[(String, Option<String>)],
) -> Result<String, ServerError> {
    if !path.starts_with('/') {
        return Err(ServerError::Failure(ServerFailure::Unreachable));
    }
    let url = url::Url::parse(base_url).map_err(|_| ServerError::Failure(ServerFailure::Unreachable))?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return Err(ServerError::Failure(ServerFailure::Unreachable));
    }
    let origin = url.origin().ascii_serialization();
    let mut joined = url.path().trim_end_matches('/').to_string();
    joined.push_str(path);
    let mut serializer = url::form_urlencoded::Serializer::new(String::new());
    for (key, value) in query {
        if let Some(value) = value {
            serializer.append_pair(key, value);
        }
    }
    let query = serializer.finish();
    if query.is_empty() {
        Ok(format!("{origin}{joined}"))
    } else {
        Ok(format!("{origin}{joined}?{query}"))
    }
}

const PATH_SEGMENT_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~')
    .remove(b'!')
    .remove(b'$')
    .remove(b'&')
    .remove(b'\'')
    .remove(b'(')
    .remove(b')')
    .remove(b'*')
    .remove(b'+')
    .remove(b',')
    .remove(b';')
    .remove(b'=')
    .remove(b':')
    .remove(b'@');

pub fn path_segment(value: &str) -> String {
    utf8_percent_encode(value, PATH_SEGMENT_SET).to_string()
}

fn platform_name() -> String {
    let os = match nuvio_core::paths::HostOs::current() {
        nuvio_core::paths::HostOs::Windows => "Windows",
        nuvio_core::paths::HostOs::MacOs => "macOS",
        nuvio_core::paths::HostOs::Linux => "Linux",
    };
    format!("Desktop {os}")
}

fn header_value(value: &str) -> String {
    value
        .chars()
        .filter(|ch| !matches!(ch, '"' | '\r' | '\n'))
        .collect()
}

/// `normalizeServerAddress` (`MediaBrowserClient.kt`): strips `/web`, api base paths and
/// userinfo; returns `None` for an invalid/unsupported address.
pub fn normalize_server_address(input: &str, api_path: &str) -> Option<String> {
    let mut value = input.trim().trim_end_matches('/').to_string();
    if value.is_empty() {
        return None;
    }
    if !value.contains("://") {
        value = format!("http://{value}");
    }
    let url = url::Url::parse(&value).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    if url.host_str().is_none_or(str::is_empty) || !url.username().is_empty() || url.password().is_some() {
        return None;
    }
    let mut path = url.path().trim_end_matches('/').to_string();
    for suffix in ["/web/index.html", "/web"] {
        if path.ends_with(suffix) {
            path.truncate(path.len() - suffix.len());
        }
    }
    path = path.trim_end_matches('/').to_string();
    if !api_path.is_empty()
        && path
            .to_ascii_lowercase()
            .ends_with(&api_path.to_ascii_lowercase())
    {
        path.truncate(path.len() - api_path.len());
    }
    let mut normalized = url;
    normalized.set_path(&path);
    normalized.set_query(None);
    normalized.set_fragment(None);
    Some(normalized.to_string().trim_end_matches('/').to_string())
}

#[derive(Debug, Clone)]
struct ApiResponse {
    status: u16,
    body: String,
    location: Option<String>,
}

impl std::fmt::Display for ApiResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ApiResponse(status={})", self.status)
    }
}

#[derive(Clone)]
struct MediaBrowserClient {
    http: HttpClient,
    authorization_header: &'static str,
    device_id: String,
}

impl MediaBrowserClient {
    fn authorization_headers(&self, token: &str) -> Vec<(String, String)> {
        vec![(
            self.authorization_header.to_string(),
            self.authorization_value(Some(token)),
        )]
    }

    fn authorization_value(&self, token: Option<&str>) -> String {
        let mut value = format!(
            "MediaBrowser Client=\"Nuvio\", Device=\"{}\", DeviceId=\"{}\", Version=\"{}\"",
            header_value(&platform_name()),
            header_value(&self.device_id),
            header_value(env!("CARGO_PKG_VERSION"))
        );
        if let Some(token) = token {
            value.push_str(", Token=\"");
            value.push_str(&header_value(token));
            value.push('"');
        }
        value
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute(
        &self,
        method: &str,
        base_url: &str,
        path: &str,
        token: Option<&str>,
        query: &[(String, Option<String>)],
        body: Option<String>,
        allow_redirect: bool,
    ) -> Result<ApiResponse, ServerError> {
        let url = build_url(base_url, path, query)?;
        let mut headers = vec![
            ("Accept".to_string(), "application/json".to_string()),
            (
                self.authorization_header.to_string(),
                self.authorization_value(token),
            ),
        ];
        if body.is_some() {
            headers.push(("Content-Type".to_string(), "application/json".to_string()));
        }
        let response = self
            .http
            .request(method, &url, &headers, body, TIMEOUT)
            .await
            .map_err(|_| ServerError::Failure(ServerFailure::Unreachable))?;
        let response = ApiResponse {
            status: response.status,
            body: response.body,
            location: response.location,
        };
        if allow_redirect && (300..=399).contains(&response.status) {
            return Ok(response);
        }
        if (200..=299).contains(&response.status) {
            return Ok(response);
        }
        let failure = match response.status {
            401 => ServerFailure::AuthRequired,
            403 => ServerFailure::Forbidden,
            404 => ServerFailure::NotFound,
            500..=599 => ServerFailure::Unreachable,
            _ => ServerFailure::Failed,
        };
        Err(ServerError::Failure(failure))
    }

    async fn get<T: serde::de::DeserializeOwned>(
        &self,
        base_url: &str,
        path: &str,
        token: Option<&str>,
        query: &[(String, Option<String>)],
    ) -> Result<T, ServerError> {
        let response = self
            .execute("GET", base_url, path, token, query, None, false)
            .await?;
        serde_json::from_str(&response.body).map_err(|error| ServerError::Parse(error.to_string()))
    }
}

fn own_query(items: &[(&str, Option<String>)]) -> Vec<(String, Option<String>)> {
    items
        .iter()
        .map(|(key, value)| ((*key).to_string(), value.clone()))
        .collect()
}

struct MediaBrowserMapper {
    base_url: String,
    connection_id: String,
}

impl MediaBrowserMapper {
    fn new(base_url: &str, connection_id: &str) -> Self {
        Self {
            base_url: base_url.to_string(),
            connection_id: connection_id.to_string(),
        }
    }

    fn reference(&self, item_id: &str) -> String {
        super::models::ServerItemRef {
            connection_id: self.connection_id.clone(),
            item_id: item_id.to_string(),
        }
        .encode()
    }

    fn preview(&self, item: &BaseItem) -> Option<MetaPreview> {
        let kind = media_kind(item)?;
        Some(MetaPreview {
            id: self.reference(&item.id),
            kind: kind.content_type().to_string(),
            name: item.name.clone().unwrap_or_default(),
            poster: self.primary_image(item),
            banner: self.backdrop_image(item),
            logo: self.logo_image(item),
            poster_shape: PosterShape::Poster,
            description: item.overview.clone(),
            release_info: item.production_year.map(|year| year.to_string()),
            raw_release_date: item
                .premiere_date
                .as_deref()
                .map(|date| date.chars().take(10).collect()),
            imdb_rating: item.community_rating.map(format_rating),
            genres: item.genres.clone(),
            ..MetaPreview::default()
        })
    }

    fn title(&self, item: &BaseItem) -> Option<ServerTitle> {
        self.preview(item).map(|preview| ServerTitle {
            preview,
            external_ids: external_ids(item),
        })
    }

    fn resume_title(&self, item: &BaseItem) -> Option<ServerTitle> {
        let preview = self.resume_preview(item)?;
        let is_episode = item
            .kind
            .as_deref()
            .is_some_and(|kind| kind.eq_ignore_ascii_case("Episode"));
        Some(ServerTitle {
            preview,
            external_ids: if is_episode {
                TrackingExternalIds::default()
            } else {
                external_ids(item)
            },
        })
    }

    fn resume_preview(&self, item: &BaseItem) -> Option<MetaPreview> {
        let is_episode = item
            .kind
            .as_deref()
            .is_some_and(|kind| kind.eq_ignore_ascii_case("Episode"));
        if !is_episode {
            return self.preview(item);
        }
        let series_id = item.series_id.as_deref()?;
        Some(MetaPreview {
            id: self.reference(series_id),
            kind: ServerMediaKind::Series.content_type().to_string(),
            name: item
                .series_name
                .clone()
                .or_else(|| item.name.clone())
                .unwrap_or_default(),
            poster: item
                .series_primary_image_tag
                .as_deref()
                .map(|tag| self.image(series_id, "Primary", tag, None, Some(600))),
            banner: self.backdrop_image(item),
            logo: self.logo_image(item),
            description: item.overview.clone(),
            ..MetaPreview::default()
        })
    }

    fn details(&self, item: &BaseItem, episodes: &[BaseItem]) -> MetaDetails {
        let kind = media_kind(item).unwrap_or(ServerMediaKind::Movie);
        let ids = external_ids(item);
        MetaDetails {
            id: self.reference(&item.id),
            kind: kind.content_type().to_string(),
            name: item.name.clone().unwrap_or_default(),
            imdb_id: ids.imdb.clone(),
            poster: self.primary_image(item),
            background: self.backdrop_image(item),
            logo: self.logo_image(item),
            description: item.overview.clone(),
            release_info: item.release_info(kind),
            status: item.status.clone(),
            imdb_rating: item.community_rating.map(format_rating),
            age_rating: item.official_rating.clone(),
            runtime: item
                .run_time_ticks
                .map(|ticks| format!("{} min", ticks_to_minutes(ticks))),
            genres: item.genres.clone(),
            director: item
                .people
                .iter()
                .filter(|person| {
                    person
                        .kind
                        .as_deref()
                        .is_some_and(|kind| kind.eq_ignore_ascii_case("Director"))
                })
                .filter_map(|person| person.name.clone())
                .collect(),
            writer: item
                .people
                .iter()
                .filter(|person| {
                    person
                        .kind
                        .as_deref()
                        .is_some_and(|kind| kind.eq_ignore_ascii_case("Writer"))
                })
                .filter_map(|person| person.name.clone())
                .collect(),
            cast: item
                .people
                .iter()
                .filter(|person| {
                    person
                        .kind
                        .as_deref()
                        .is_some_and(|kind| kind.eq_ignore_ascii_case("Actor"))
                        && person.name.as_deref().is_some_and(|name| !name.trim().is_empty())
                })
                .map(|person| MetaPerson {
                    name: person.name.clone().unwrap_or_default(),
                    role: person.role.clone(),
                    photo: person.id.as_deref().and_then(|id| {
                        person
                            .primary_image_tag
                            .as_deref()
                            .map(|tag| self.image(id, "Primary", tag, None, Some(300)))
                    }),
                    tmdb_id: None,
                })
                .collect(),
            videos: episodes.iter().map(|episode| self.video(episode)).collect(),
            ..MetaDetails::default()
        }
    }

    fn user_state(&self, item: &BaseItem) -> Option<ServerUserState> {
        let data = item.user_data.as_ref()?;
        Some(ServerUserState {
            video_id: self.reference(&item.id),
            position_ms: data.playback_position_ticks.unwrap_or(0) / TICKS_PER_MS,
            duration_ms: item.run_time_ticks.unwrap_or(0) / TICKS_PER_MS,
            played: data.played,
            last_played_epoch_ms: data.last_played_date.as_deref().and_then(parse_instant_ms),
            season: item.parent_index_number,
            episode: item.index_number,
            title: item.name.clone(),
        })
    }

    fn video(&self, item: &BaseItem) -> MetaVideo {
        MetaVideo {
            id: self.reference(&item.id),
            title: item.name.clone().unwrap_or_default(),
            released: item.premiere_date.clone(),
            available: !item.is_missing(),
            thumbnail: item
                .image_tags
                .get("Primary")
                .map(|tag| self.image(&item.id, "Primary", tag, Some(640), None)),
            season: item.parent_index_number,
            episode: item.index_number,
            overview: item.overview.clone(),
            runtime: item.run_time_ticks.map(ticks_to_minutes),
            rating: item.community_rating,
            ..MetaVideo::default()
        }
    }

    fn candidates(&self, item: &BaseItem) -> Vec<ServerCandidate> {
        if item.is_missing() {
            return Vec::new();
        }
        let item_ref = super::models::ServerItemRef {
            connection_id: self.connection_id.clone(),
            item_id: item.id.clone(),
        };
        let sources: Vec<&MediaSource> = item
            .media_sources
            .iter()
            .filter(|source| !source.is_placeholder())
            .collect();
        sources
            .iter()
            .map(|source| {
                let video = source.media_streams.iter().find(|stream| {
                    stream
                        .kind
                        .as_deref()
                        .is_some_and(|kind| kind.eq_ignore_ascii_case("Video"))
                });
                let audios: Vec<&MediaStream> = source
                    .media_streams
                    .iter()
                    .filter(|stream| {
                        stream
                            .kind
                            .as_deref()
                            .is_some_and(|kind| kind.eq_ignore_ascii_case("Audio"))
                    })
                    .collect();
                let audio = audios.first().copied();
                let source_name = source.name.clone().unwrap_or_default();
                let title = if !source_name.trim().is_empty() && sources.len() > 1 {
                    source_name.clone()
                } else if let Some(resolution) = video.and_then(resolution_label) {
                    resolution
                } else {
                    source_name
                };
                let mut parts = Vec::new();
                if let Some(title) = video.and_then(|stream| stream.display_title.clone()) {
                    parts.push(title);
                }
                if let Some(title) = audio.and_then(|stream| stream.display_title.clone()) {
                    parts.push(title);
                }
                if let Some(container) = source.container.as_deref() {
                    parts.push(container.to_ascii_uppercase());
                }
                let description = parts
                    .into_iter()
                    .filter(|part| !part.is_empty())
                    .collect::<Vec<_>>()
                    .join(" • ");
                ServerCandidate {
                    target: ServerPlaybackTarget {
                        item: item_ref.clone(),
                        media_source_id: Some(source.id.clone()),
                    },
                    title,
                    description: (!description.trim().is_empty()).then_some(description),
                    filename: source.path.as_deref().map(|path| {
                        let after_slash = path.rsplit('/').next().unwrap_or(path);
                        after_slash.rsplit('\\').next().unwrap_or(after_slash).to_string()
                    }),
                    size_bytes: source.size,
                    media: media_facts(source, video, &audios),
                }
            })
            .collect()
    }

    fn image(
        &self,
        item_id: &str,
        image_type: &str,
        tag: &str,
        max_width: Option<i32>,
        max_height: Option<i32>,
    ) -> String {
        build_url(
            &self.base_url,
            &format!("/Items/{}/Images/{image_type}", path_segment(item_id)),
            &[
                ("tag".into(), Some(tag.to_string())),
                ("maxWidth".into(), max_width.map(|value| value.to_string())),
                ("maxHeight".into(), max_height.map(|value| value.to_string())),
                ("quality".into(), Some("90".into())),
            ],
        )
        .unwrap_or_default()
    }

    fn primary_image(&self, item: &BaseItem) -> Option<String> {
        item.image_tags
            .get("Primary")
            .map(|tag| self.image(&item.id, "Primary", tag, None, Some(600)))
    }

    fn backdrop_image(&self, item: &BaseItem) -> Option<String> {
        if let Some(tag) = item.backdrop_image_tags.first() {
            return Some(self.image(&item.id, "Backdrop/0", tag, Some(1920), None));
        }
        let parent_id = item.parent_backdrop_item_id.as_deref()?;
        let tag = item.parent_backdrop_image_tags.first()?;
        Some(self.image(parent_id, "Backdrop/0", tag, Some(1920), None))
    }

    fn logo_image(&self, item: &BaseItem) -> Option<String> {
        if let Some(tag) = item.image_tags.get("Logo") {
            return Some(self.image(&item.id, "Logo", tag, Some(800), None));
        }
        let parent_id = item.parent_logo_item_id.as_deref()?;
        let tag = item.parent_logo_image_tag.as_deref()?;
        Some(self.image(parent_id, "Logo", tag, Some(800), None))
    }
}

impl BaseItem {
    fn release_info(&self, kind: ServerMediaKind) -> Option<String> {
        let start = self.production_year?;
        if kind != ServerMediaKind::Series {
            return Some(start.to_string());
        }
        let end = self
            .end_date
            .as_deref()
            .and_then(|date| date.get(..4))
            .and_then(|year| year.parse::<i32>().ok());
        if self
            .status
            .as_deref()
            .is_some_and(|status| status.eq_ignore_ascii_case("Continuing"))
        {
            return Some(format!("{start}–"));
        }
        match end {
            Some(end) if end != start => Some(format!("{start}–{end}")),
            _ => Some(start.to_string()),
        }
    }
}

pub fn media_kind(item: &BaseItem) -> Option<ServerMediaKind> {
    let kind = item.kind.as_deref()?;
    if kind.eq_ignore_ascii_case("Movie") {
        Some(ServerMediaKind::Movie)
    } else if kind.eq_ignore_ascii_case("Series") {
        Some(ServerMediaKind::Series)
    } else if kind.eq_ignore_ascii_case("BoxSet") || kind.eq_ignore_ascii_case("Folder") {
        Some(ServerMediaKind::Collection)
    } else {
        None
    }
}

pub fn external_ids(item: &BaseItem) -> TrackingExternalIds {
    let mut ids = TrackingExternalIds::default();
    for (key, value) in &item.provider_ids {
        let Some(id) = value.as_deref().map(str::trim).filter(|id| !id.is_empty()) else {
            continue;
        };
        let namespace = match key.trim().to_ascii_lowercase().as_str() {
            "myanimelist" => "mal".to_string(),
            _ => key.trim().to_ascii_lowercase(),
        };
        ids = ids.merge_missing(&parse_tracking_external_ids(Some(&format!("{namespace}:{id}"))));
    }
    if !ids.imdb.as_deref().is_some_and(|imdb| imdb.starts_with("tt")) {
        ids.imdb = None;
    }
    ids
}

pub fn library_kind(collection_type: Option<&str>, item_type: Option<&str>) -> Option<ServerMediaKind> {
    let normalized = collection_type.map(|value| value.to_ascii_lowercase());
    match normalized.as_deref() {
        Some("movies") => Some(ServerMediaKind::Movie),
        Some("tvshows") => Some(ServerMediaKind::Series),
        Some("boxsets") => Some(ServerMediaKind::Collection),
        None | Some("" | "mixed") => item_type
            .is_some_and(|kind| kind.eq_ignore_ascii_case("CollectionFolder"))
            .then_some(ServerMediaKind::Mixed),
        _ => None,
    }
}

fn ticks_to_minutes(ticks: i64) -> i32 {
    (ticks / TICKS_PER_MS / 60_000) as i32
}

fn format_rating(rating: f64) -> String {
    format!("{:.1}", (rating * 10.0).round() / 10.0)
}

fn parse_instant_ms(value: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|date| date.timestamp_millis())
}

fn resolution_label(stream: &MediaStream) -> Option<String> {
    let width = stream.width.unwrap_or(0);
    let height = stream.height.unwrap_or(0);
    if width >= 3200 || height >= 2000 {
        Some("4K".into())
    } else if width >= 1800 || height >= 1000 {
        Some("1080p".into())
    } else if width >= 1200 || height >= 700 {
        Some("720p".into())
    } else if height > 0 {
        Some(format!("{height}p"))
    } else {
        None
    }
}

fn query_value(url: &str, name: &str) -> Option<String> {
    let query = url.split_once('?').map(|(_, query)| query).unwrap_or("");
    query.split('&').find_map(|pair| {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        key.eq_ignore_ascii_case(name).then(|| value.to_string())
    })
}

fn percent_decode(value: &str) -> String {
    url::form_urlencoded::parse(format!("v={value}").as_bytes())
        .next()
        .map(|(_, value)| value.into_owned())
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------------------------
// Provider (`MediaBrowserProvider.kt`, `JellyfinProvider.kt`, `EmbyProvider.kt`)
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct Endpoint {
    pub path: String,
    pub query: Vec<(String, String)>,
}

impl Endpoint {
    fn new(path: &str, query: &[(&str, &str)]) -> Self {
        Self {
            path: path.to_string(),
            query: query
                .iter()
                .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
                .collect(),
        }
    }
}

pub struct MediaBrowserProvider<const EMBY: bool> {
    client: MediaBrowserClient,
    aio_streams_servers: Mutex<HashMap<String, bool>>,
    library_genres: Mutex<HashMap<String, String>>,
}

pub type JellyfinProvider = MediaBrowserProvider<false>;
pub type EmbyProvider = MediaBrowserProvider<true>;

impl<const EMBY: bool> MediaBrowserProvider<EMBY> {
    pub fn new(http: HttpClient, device_id: String) -> Self {
        Self {
            client: MediaBrowserClient {
                http,
                authorization_header: if EMBY {
                    "X-Emby-Authorization"
                } else {
                    "Authorization"
                },
                device_id,
            },
            aio_streams_servers: Mutex::new(HashMap::new()),
            library_genres: Mutex::new(HashMap::new()),
        }
    }

    fn api_path(&self) -> &'static str {
        if EMBY { "/emby" } else { "" }
    }

    fn api_root(&self, session: &ServerSession) -> String {
        format!("{}{}", session.connection.address, self.api_path())
    }

    fn resolve(&self, session: &ServerSession, server_url: &str) -> String {
        let api_path = self.api_path();
        if !api_path.is_empty() && server_url.to_ascii_lowercase().starts_with(api_path) {
            format!("{}{}", session.connection.address, server_url)
        } else {
            format!("{}{}", self.api_root(session), server_url)
        }
    }

    fn views_endpoint(&self, user_id: &str) -> Endpoint {
        if EMBY {
            Endpoint::new(&format!("/Users/{}/Views", path_segment(user_id)), &[])
        } else {
            Endpoint::new("/UserViews", &[("userId", user_id)])
        }
    }

    fn items_endpoint(&self, user_id: &str) -> Endpoint {
        if EMBY {
            Endpoint::new(&format!("/Users/{}/Items", path_segment(user_id)), &[])
        } else {
            Endpoint::new("/Items", &[("userId", user_id)])
        }
    }

    fn item_endpoint(&self, user_id: &str, item_id: &str) -> Endpoint {
        if EMBY {
            Endpoint::new(
                &format!("/Users/{}/Items/{}", path_segment(user_id), path_segment(item_id)),
                &[],
            )
        } else {
            Endpoint::new(
                &format!("/Items/{}", path_segment(item_id)),
                &[("userId", user_id)],
            )
        }
    }

    fn resume_endpoint(&self, user_id: &str) -> Endpoint {
        if EMBY {
            Endpoint::new(&format!("/Users/{}/Items/Resume", path_segment(user_id)), &[])
        } else {
            Endpoint::new("/UserItems/Resume", &[("userId", user_id)])
        }
    }

    fn download_endpoint(&self, item_id: &str, media_source_id: Option<&str>) -> Endpoint {
        if EMBY {
            Endpoint::new(&format!("/Items/{}/Download", path_segment(item_id)), &[])
        } else {
            Endpoint::new(
                &format!(
                    "/Items/{}/Download",
                    path_segment(media_source_id.unwrap_or(item_id))
                ),
                &[],
            )
        }
    }

    fn played_endpoint(&self, user_id: &str, item_id: &str) -> Endpoint {
        if EMBY {
            Endpoint::new(
                &format!(
                    "/Users/{}/PlayedItems/{}",
                    path_segment(user_id),
                    path_segment(item_id)
                ),
                &[],
            )
        } else {
            Endpoint::new(
                &format!("/UserPlayedItems/{}", path_segment(item_id)),
                &[("userId", user_id)],
            )
        }
    }

    fn mapper(&self, session: &ServerSession) -> MediaBrowserMapper {
        MediaBrowserMapper::new(&self.api_root(session), &session.connection.id)
    }

    fn endpoint_query(
        endpoint: &Endpoint,
        extra: &[(&str, Option<String>)],
    ) -> Vec<(String, Option<String>)> {
        let mut query: Vec<(String, Option<String>)> = endpoint
            .query
            .iter()
            .map(|(key, value)| (key.clone(), Some(value.clone())))
            .collect();
        query.extend(own_query(extra));
        query
    }

    async fn get<T: serde::de::DeserializeOwned>(
        &self,
        session: &ServerSession,
        endpoint: &Endpoint,
        query: &[(&str, Option<String>)],
    ) -> Result<T, ServerError> {
        self.client
            .get(
                &self.api_root(session),
                &endpoint.path,
                Some(&session.token),
                &Self::endpoint_query(endpoint, query),
            )
            .await
    }

    async fn public_info(&self, base_url: &str) -> Result<(String, PublicInfo), ServerError> {
        let path = "/System/Info/Public";
        let api_path = self.api_path();
        let root = format!("{base_url}{api_path}");
        let response = self
            .client
            .execute("GET", &root, path, None, &[], None, true)
            .await?;
        if (300..=399).contains(&response.status) {
            let redirected = response
                .location
                .as_deref()
                .map(|location| {
                    location
                        .split_once(&format!("{api_path}{path}"))
                        .map(|(before, _)| before.to_string())
                        .unwrap_or_else(|| location.to_string())
                })
                .and_then(|location| normalize_server_address(&location, api_path))
                .filter(|redirected| {
                    redirected != base_url && super::models::is_same_server_origin(base_url, redirected)
                })
                .filter(|redirected| url::Url::parse(redirected).is_ok_and(|url| url.query().is_none()))
                .ok_or(ServerError::Failure(ServerFailure::Failed))?;
            let retried = self
                .client
                .execute(
                    "GET",
                    &format!("{redirected}{api_path}"),
                    path,
                    None,
                    &[],
                    None,
                    false,
                )
                .await?;
            let info =
                serde_json::from_str(&retried.body).map_err(|error| ServerError::Parse(error.to_string()))?;
            return Ok((redirected, info));
        }
        let info =
            serde_json::from_str(&response.body).map_err(|error| ServerError::Parse(error.to_string()))?;
        Ok((base_url.to_string(), info))
    }

    fn is_supported(&self, info: &PublicInfo) -> bool {
        if EMBY
            && info
                .product_name
                .as_deref()
                .is_some_and(|name| name.to_ascii_lowercase().contains("jellyfin"))
        {
            return false;
        }
        self.is_supported_version(info.version.as_deref())
    }

    fn is_supported_version(&self, version: Option<&str>) -> bool {
        let Some(version) = version else {
            return false;
        };
        let actual: Vec<Option<i64>> = version
            .split('.')
            .map(|part| {
                let digits: String = part.chars().take_while(char::is_ascii_digit).collect();
                digits.parse::<i64>().ok()
            })
            .collect();
        if actual.first().copied().flatten().is_none() {
            return false;
        }
        let minimum = self.minimum_version();
        for (index, part) in minimum.split('.').enumerate() {
            let Ok(minimum) = part.parse::<i64>() else {
                return false;
            };
            let actual = actual.get(index).copied().flatten().unwrap_or(0);
            if actual != minimum {
                return actual > minimum;
            }
        }
        true
    }

    async fn item(
        &self,
        session: &ServerSession,
        item_id: &str,
        fields: &str,
    ) -> Result<BaseItem, ServerError> {
        let endpoint = self.item_endpoint(&session.connection.remote_user_id, item_id);
        self.get(session, &endpoint, &[("fields", Some(fields.to_string()))])
            .await
    }

    async fn first_genre(&self, session: &ServerSession, library: &ServerLibrary) -> Option<String> {
        let endpoint = Endpoint::new("/Genres", &[]);
        let result: ItemsResult = self
            .get(
                session,
                &endpoint,
                &[
                    ("parentId", Some(library.id.clone())),
                    ("userId", Some(session.connection.remote_user_id.clone())),
                    ("limit", Some("1".into())),
                ],
            )
            .await
            .ok()?;
        result.items.first().map(|item| item.id.clone())
    }

    async fn library_items(
        &self,
        session: &ServerSession,
        library: &ServerLibrary,
        start: usize,
        limit: usize,
        genre_id: Option<&str>,
    ) -> Result<ItemsResult, ServerError> {
        let kind = library.kind;
        let endpoint = self.items_endpoint(&session.connection.remote_user_id);
        let include_types = if kind == ServerMediaKind::Collection {
            None
        } else {
            Some(kind.item_type().to_string())
        };
        self.get(
            session,
            &endpoint,
            &[
                ("parentId", Some(library.id.clone())),
                (
                    "recursive",
                    Some((kind != ServerMediaKind::Collection).to_string()),
                ),
                ("includeItemTypes", include_types),
                ("fields", Some(LIST_FIELDS.to_string())),
                ("imageTypeLimit", Some("1".into())),
                ("enableImageTypes", Some("Primary,Backdrop,Logo".into())),
                (
                    "genreIds",
                    genre_id.filter(|id| !id.is_empty()).map(str::to_string),
                ),
                (
                    "sortBy",
                    Some(if kind == ServerMediaKind::Collection {
                        "SortName".into()
                    } else {
                        "DateCreated,SortName".into()
                    }),
                ),
                (
                    "sortOrder",
                    Some(if kind == ServerMediaKind::Collection {
                        "Ascending".into()
                    } else {
                        "Descending".into()
                    }),
                ),
                ("startIndex", Some(start.to_string())),
                ("limit", Some(limit.to_string())),
                ("enableTotalRecordCount", Some("true".into())),
            ],
        )
        .await
    }

    async fn is_aio_streams(&self, session: &ServerSession) -> bool {
        let api_root = self.api_root(session);
        if let Some(cached) = self
            .aio_streams_servers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&api_root)
            .copied()
        {
            return cached;
        }
        let detected = match self.public_info(&session.connection.address).await {
            Ok((_, info)) => info.aio_streams.is_some(),
            Err(_) => return false,
        };
        self.aio_streams_servers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(api_root, detected);
        detected
    }

    fn title_lookup_query(&self, query: &ServerTitleQuery) -> Option<(String, String)> {
        if EMBY {
            let mut ids = Vec::new();
            if let Some(imdb) = &query.ids.imdb {
                ids.push(format!("imdb.{imdb}"));
            }
            if let Some(tmdb) = query.ids.tmdb {
                ids.push(format!("tmdb.{tmdb}"));
            }
            if let Some(tvdb) = &query.ids.tvdb {
                ids.push(format!("tvdb.{tvdb}"));
            }
            (!ids.is_empty()).then(|| ("anyProviderIdEquals".into(), ids.join(",")))
        } else {
            query
                .name
                .as_deref()
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .map(|name| ("searchTerm".to_string(), name.to_string()))
        }
    }

    fn title_retry_query(&self, query: &ServerTitleQuery) -> Option<(String, String)> {
        if EMBY {
            return None;
        }
        query
            .original_name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .filter(|name| !name.eq_ignore_ascii_case(query.name.as_deref().unwrap_or("").trim()))
            .map(|name| ("searchTerm".to_string(), name.to_string()))
    }

    async fn title_entries(
        &self,
        session: &ServerSession,
        library: &ServerLibrary,
        filter: &(String, String),
    ) -> Result<Vec<ServerIndexEntry>, ServerError> {
        let endpoint = self.items_endpoint(&session.connection.remote_user_id);
        let result: ItemsResult = self
            .get(
                session,
                &endpoint,
                &[
                    ("parentId", Some(library.id.clone())),
                    ("recursive", Some("true".into())),
                    ("includeItemTypes", Some(library.kind.item_type().to_string())),
                    ("fields", Some("ProviderIds,ProductionYear".into())),
                    ("enableImages", Some("false".into())),
                    ("enableUserData", Some("false".into())),
                    ("limit", Some(TITLE_LOOKUP_LIMIT.to_string())),
                    (&filter.0, Some(filter.1.clone())),
                ],
            )
            .await?;
        Ok(result
            .items
            .iter()
            .map(|item| ServerIndexEntry {
                item_id: item.id.clone(),
                ids: external_ids(item),
                year: item.production_year,
            })
            .collect())
    }

    fn playback_session(
        &self,
        session: &ServerSession,
        request: &ServerPlaybackRequest,
        info: PlaybackInfoResult,
        device_id: &str,
    ) -> Result<ServerPlaybackSession, ServerError> {
        if let Some(code) = info.error_code.as_deref() {
            return match code {
                "NotAllowed" => unsupported(ServerFailure::Forbidden),
                _ => Err(ServerError::Failure(ServerFailure::Unsupported)),
            };
        }
        let item_id = &request.target.item.item_id;
        let source = info
            .media_sources
            .iter()
            .find(|source| Some(source.id.as_str()) == request.target.media_source_id.as_deref())
            .or_else(|| info.media_sources.iter().find(|source| !source.is_placeholder()))
            .ok_or(ServerError::Failure(ServerFailure::NotFound))?;
        let (url, method) = if source.supports_direct_play && request.capabilities.allow_direct_play {
            (
                build_url(
                    &self.api_root(session),
                    &format!("/Videos/{}/stream", path_segment(item_id)),
                    &[
                        ("static".into(), Some("true".into())),
                        ("mediaSourceId".into(), Some(source.id.clone())),
                        ("playSessionId".into(), info.play_session_id.clone()),
                        ("deviceId".into(), Some(device_id.to_string())),
                        ("tag".into(), source.e_tag.clone()),
                        (API_KEY.into(), Some(session.token.clone())),
                    ],
                )?,
                ServerPlayMethod::DirectPlay,
            )
        } else if let Some(transcoding_url) = source.transcoding_url.as_deref() {
            let resolved = self.resolve(session, transcoding_url);
            (
                with_api_key(&resolved, &session.token),
                if source.supports_direct_stream {
                    ServerPlayMethod::DirectStream
                } else {
                    ServerPlayMethod::Transcode
                },
            )
        } else {
            return unsupported(ServerFailure::Unsupported);
        };
        let subtitles = source
            .media_streams
            .iter()
            .filter(|stream| {
                stream
                    .kind
                    .as_deref()
                    .is_some_and(|kind| kind.eq_ignore_ascii_case("Subtitle"))
                    && stream
                        .delivery_method
                        .as_deref()
                        .is_some_and(|method| method.eq_ignore_ascii_case("External"))
            })
            .filter_map(|stream| {
                let delivery_url = stream.delivery_url.as_deref()?;
                Some(StreamSubtitle {
                    url: with_api_key(&self.resolve(session, delivery_url), &session.token),
                    language: stream.language.clone().unwrap_or_else(|| "und".into()),
                    name: stream.display_title.clone(),
                    headers: None,
                })
            })
            .collect();
        let audio_tracks = audio_tracks(source, &url, request.audio_stream_index);
        let burn_in_subtitles = burn_in_subtitles(source, &url);
        let reasons = transcode_reasons(&url);
        Ok(ServerPlaybackSession {
            target: request.target.clone(),
            media_source_id: source.id.clone(),
            url,
            headers: Default::default(),
            subtitles,
            play_session_id: info.play_session_id,
            play_method: method,
            audio_tracks,
            burn_in_subtitles,
            transcode_reasons: reasons,
        })
    }
}

fn with_api_key(url: &str, token: &str) -> String {
    if query_value(url, API_KEY).is_some() || query_value(url, "ApiKey").is_some() {
        return url.to_string();
    }
    format!(
        "{url}{}{API_KEY}={token}",
        if url.contains('?') { '&' } else { '?' }
    )
}

fn audio_tracks(source: &MediaSource, url: &str, requested: Option<i32>) -> Vec<ServerTrack> {
    let selected = query_value(url, "AudioStreamIndex")
        .and_then(|value| value.parse::<i32>().ok())
        .or(requested)
        .or(source.default_audio_stream_index);
    source
        .media_streams
        .iter()
        .filter(|stream| {
            stream
                .kind
                .as_deref()
                .is_some_and(|kind| kind.eq_ignore_ascii_case("Audio"))
        })
        .filter_map(|stream| stream.track(selected))
        .collect()
}

fn burn_in_subtitles(source: &MediaSource, url: &str) -> Vec<ServerTrack> {
    let selected = query_value(url, "SubtitleStreamIndex").and_then(|value| value.parse::<i32>().ok());
    source
        .media_streams
        .iter()
        .filter(|stream| {
            stream
                .kind
                .as_deref()
                .is_some_and(|kind| kind.eq_ignore_ascii_case("Subtitle"))
                && stream
                    .delivery_method
                    .as_deref()
                    .is_some_and(|method| method.eq_ignore_ascii_case("Encode"))
        })
        .filter_map(|stream| stream.track(selected))
        .collect()
}

impl MediaStream {
    fn track(&self, selected: Option<i32>) -> Option<ServerTrack> {
        let index = self.index?;
        Some(ServerTrack {
            index,
            label: self
                .display_title
                .clone()
                .or_else(|| self.language.clone())
                .unwrap_or_else(|| index.to_string()),
            language: self.language.clone(),
            selected: Some(index) == selected,
        })
    }
}

fn transcode_reasons(url: &str) -> Vec<String> {
    query_value(url, "TranscodeReasons")
        .map(|value| percent_decode(&value))
        .map(|value| {
            value
                .split(',')
                .map(str::trim)
                .filter(|part| !part.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

impl ServerMediaKind {
    fn item_type(self) -> &'static str {
        match self {
            Self::Movie => "Movie",
            Self::Series => "Series",
            Self::Collection => "BoxSet",
            Self::Mixed => "Movie,Series",
        }
    }
}

fn device_profile(capabilities: ServerPlayerCapabilities) -> DeviceProfile {
    let direct = if capabilities.direct_play_all && capabilities.allow_direct_play {
        vec![DirectPlayProfile::default()]
    } else {
        vec![DirectPlayProfile {
            kind: "Video".into(),
            container: Some("mp4,m4v,mkv,webm,mov".into()),
            video_codec: Some("h264,hevc,vp8,vp9,av1".into()),
            audio_codec: Some("aac,mp3,ac3,eac3,flac,opus,vorbis".into()),
        }]
    };
    let mut subtitles: Vec<SubtitleProfile> = EMBEDDED_SUBTITLES
        .iter()
        .map(|format| SubtitleProfile {
            format: (*format).to_string(),
            method: "Embed".into(),
        })
        .collect();
    subtitles.extend(TEXT_SUBTITLES.iter().map(|format| SubtitleProfile {
        format: (*format).to_string(),
        method: "External".into(),
    }));
    subtitles.extend(IMAGE_SUBTITLES.iter().map(|format| SubtitleProfile {
        format: (*format).to_string(),
        method: "Encode".into(),
    }));
    DeviceProfile {
        name: "Nuvio".into(),
        max_streaming_bitrate: MAX_STREAMING_BITRATE,
        direct_play_profiles: direct,
        transcoding_profiles: vec![TranscodingProfile {
            kind: "Video".into(),
            container: "ts".into(),
            video_codec: "hevc,h264".into(),
            audio_codec: "aac,mp3,ac3".into(),
            protocol: "hls".into(),
            context: "Streaming".into(),
            max_audio_channels: "6".into(),
            min_segments: 1,
            break_on_non_key_frames: false,
        }],
        subtitle_profiles: subtitles,
    }
}

impl<const EMBY: bool> ServerProvider for MediaBrowserProvider<EMBY> {
    fn download<'a>(
        &'a self,
        session: &'a ServerSession,
        target: ServerPlaybackTarget,
    ) -> BoxFuture<'a, Result<ServerDownload, ServerError>> {
        Box::pin(async move {
            let endpoint = self.download_endpoint(&target.item.item_id, target.media_source_id.as_deref());
            let query = Self::endpoint_query(&endpoint, &[]);
            let url = build_url(&self.api_root(session), &endpoint.path, &query)?;
            let headers = self
                .client
                .authorization_headers(&session.token)
                .into_iter()
                .collect();
            Ok(ServerDownload {
                url,
                headers,
                subtitles: Vec::new(),
            })
        })
    }

    fn id(&self) -> &'static str {
        if EMBY { "emby" } else { "jellyfin" }
    }

    fn display_name(&self) -> &'static str {
        if EMBY { "Emby" } else { "Jellyfin" }
    }

    fn capabilities(&self) -> &'static [ServerCapability] {
        &[
            ServerCapability::Search,
            ServerCapability::ExternalIdLookup,
            ServerCapability::UserStateRead,
            ServerCapability::UserStateWrite,
            ServerCapability::Transcoding,
        ]
    }

    fn minimum_version(&self) -> &'static str {
        if EMBY { "4.7" } else { "10.9" }
    }

    fn sign_in<'a>(
        &'a self,
        address: &'a str,
        username: &'a str,
        password: &'a str,
    ) -> BoxFuture<'a, Result<ServerSignIn, ServerError>> {
        Box::pin(async move {
            let normalized = normalize_server_address(address, self.api_path())
                .ok_or(ServerError::Failure(ServerFailure::NotFound))?;
            if !super::models::is_same_server_origin(&normalized, &normalized) {
                return Err(ServerError::InvalidAddress(
                    "Enter the direct server URL without embedded credentials.".into(),
                ));
            }
            let (base_url, info) = self.public_info(&normalized).await?;
            if !self.is_supported(&info) {
                return unsupported(ServerFailure::Unsupported);
            }
            let body = serde_json::to_string(&AuthRequest {
                username: username.to_string(),
                pw: password.to_string(),
            })
            .map_err(|error| ServerError::Parse(error.to_string()))?;
            let response = self
                .client
                .execute(
                    "POST",
                    &format!("{base_url}{}", self.api_path()),
                    "/Users/AuthenticateByName",
                    None,
                    &[],
                    Some(body),
                    false,
                )
                .await?;
            let result: AuthResult = serde_json::from_str(&response.body)
                .map_err(|error| ServerError::Parse(error.to_string()))?;
            let user = result
                .user
                .ok_or(ServerError::Failure(ServerFailure::AuthRequired))?;
            let token = result
                .access_token
                .filter(|token| !token.trim().is_empty())
                .ok_or(ServerError::Failure(ServerFailure::AuthRequired))?;
            let server_id = result
                .server_id
                .or(info.id)
                .ok_or(ServerError::Failure(ServerFailure::Failed))?;
            let server_name = info
                .server_name
                .filter(|name| !name.trim().is_empty())
                .or_else(|| {
                    url::Url::parse(&base_url)
                        .ok()
                        .and_then(|url| url.host_str().map(str::to_string))
                })
                .unwrap_or_else(|| base_url.clone());
            Ok(ServerSignIn {
                address: base_url,
                server_name,
                server_id,
                user_id: user.id,
                user_name: user.name.unwrap_or_else(|| username.to_string()),
                token,
            })
        })
    }

    fn libraries<'a>(
        &'a self,
        session: &'a ServerSession,
    ) -> BoxFuture<'a, Result<Vec<ServerLibrary>, ServerError>> {
        Box::pin(async move {
            let endpoint = self.views_endpoint(&session.connection.remote_user_id);
            let result: ItemsResult = self.get(session, &endpoint, &[]).await?;
            Ok(result
                .items
                .into_iter()
                .filter_map(|view| {
                    let kind = library_kind(view.collection_type.as_deref(), view.kind.as_deref())?;
                    Some(ServerLibrary {
                        id: view.id,
                        name: view.name.unwrap_or_default(),
                        kind,
                        selected: true,
                    })
                })
                .collect())
        })
    }

    fn library_page<'a>(
        &'a self,
        session: &'a ServerSession,
        library: &'a ServerLibrary,
        start: usize,
        limit: usize,
    ) -> BoxFuture<'a, Result<ServerPage<ServerTitle>, ServerError>> {
        Box::pin(async move {
            let key = format!("{}:{}", session.connection.id, library.id);
            let known = self
                .library_genres
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(&key)
                .cloned();
            let mut result = self
                .library_items(session, library, start, limit, known.as_deref())
                .await?;
            if result.items.is_empty()
                && start == 0
                && known.is_none()
                && library.kind != ServerMediaKind::Collection
            {
                let genre = self.first_genre(session, library).await.unwrap_or_default();
                self.library_genres
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(key, genre.clone());
                if !genre.is_empty() {
                    result = self
                        .library_items(session, library, start, limit, Some(&genre))
                        .await?;
                }
            }
            let mapper = self.mapper(session);
            Ok(ServerPage {
                items: result
                    .items
                    .iter()
                    .filter_map(|item| mapper.title(item))
                    .collect(),
                total_count: result.total_record_count,
            })
        })
    }

    fn collection_page<'a>(
        &'a self,
        session: &'a ServerSession,
        collection_id: &'a str,
        start: usize,
        limit: usize,
    ) -> BoxFuture<'a, Result<ServerPage<ServerTitle>, ServerError>> {
        Box::pin(async move {
            let endpoint = self.items_endpoint(&session.connection.remote_user_id);
            let result: ItemsResult = self
                .get(
                    session,
                    &endpoint,
                    &[
                        ("parentId", Some(collection_id.to_string())),
                        ("fields", Some(LIST_FIELDS.to_string())),
                        ("imageTypeLimit", Some("1".into())),
                        ("enableImageTypes", Some("Primary,Backdrop,Logo".into())),
                        ("startIndex", Some(start.to_string())),
                        ("limit", Some(limit.to_string())),
                        ("enableTotalRecordCount", Some("true".into())),
                    ],
                )
                .await?;
            let mapper = self.mapper(session);
            Ok(ServerPage {
                items: result
                    .items
                    .iter()
                    .filter_map(|item| mapper.title(item))
                    .collect(),
                total_count: result.total_record_count,
            })
        })
    }

    fn search<'a>(
        &'a self,
        session: &'a ServerSession,
        kind: ServerMediaKind,
        libraries: &'a [ServerLibrary],
        query: &'a str,
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<ServerTitle>, ServerError>> {
        Box::pin(async move {
            let aio = self.is_aio_streams(session).await;
            let scopes: Vec<Option<ServerLibrary>> = if aio {
                vec![None]
            } else {
                libraries.iter().cloned().map(Some).collect()
            };
            let mut all_items = Vec::new();
            for scope in scopes {
                let endpoint = self.items_endpoint(&session.connection.remote_user_id);
                let result: ItemsResult = self
                    .get(
                        session,
                        &endpoint,
                        &[
                            ("parentId", scope.map(|library| library.id)),
                            ("recursive", Some("true".into())),
                            ("includeItemTypes", Some(kind.item_type().to_string())),
                            ("searchTerm", Some(query.to_string())),
                            ("limit", Some(limit.to_string())),
                            ("fields", Some(LIST_FIELDS.to_string())),
                            ("imageTypeLimit", Some("1".into())),
                            ("enableImageTypes", Some("Primary,Backdrop,Logo".into())),
                        ],
                    )
                    .await?;
                all_items.extend(result.items);
            }
            let mapper = self.mapper(session);
            let mut seen = HashSet::new();
            Ok(all_items
                .iter()
                .filter_map(|item| mapper.title(item))
                .filter(|title| seen.insert(title.preview.id.clone()))
                .take(limit)
                .collect())
        })
    }

    fn resume_items<'a>(
        &'a self,
        session: &'a ServerSession,
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<ServerTitle>, ServerError>> {
        Box::pin(async move {
            let endpoint = self.resume_endpoint(&session.connection.remote_user_id);
            let result: ItemsResult = self
                .get(
                    session,
                    &endpoint,
                    &[
                        ("limit", Some(limit.to_string())),
                        ("mediaTypes", Some("Video".into())),
                        ("fields", Some(LIST_FIELDS.to_string())),
                        ("imageTypeLimit", Some("1".into())),
                        ("enableImageTypes", Some("Primary,Backdrop,Logo,Thumb".into())),
                    ],
                )
                .await?;
            let mapper = self.mapper(session);
            let libraries = session.connection.selected_libraries();
            let mut seen = HashSet::new();
            Ok(result
                .items
                .iter()
                .filter_map(|item| mapper.resume_title(item))
                .filter(|title| {
                    let kind = ServerMediaKind::from_content_type(Some(&title.preview.kind));
                    kind.is_some_and(|kind| libraries.iter().any(|library| library.holds(kind)))
                })
                .filter(|title| seen.insert(title.preview.id.clone()))
                .collect())
        })
    }

    fn details<'a>(
        &'a self,
        session: &'a ServerSession,
        item_id: &'a str,
    ) -> BoxFuture<'a, Result<ServerItemDetails, ServerError>> {
        Box::pin(async move {
            let item = self.item(session, item_id, DETAIL_FIELDS).await?;
            let episodes: Vec<BaseItem> = if media_kind(&item) == Some(ServerMediaKind::Series) {
                let endpoint = Endpoint::new(&format!("/Shows/{}/Episodes", path_segment(item_id)), &[]);
                let result: ItemsResult = self
                    .get(
                        session,
                        &endpoint,
                        &[
                            ("userId", Some(session.connection.remote_user_id.clone())),
                            ("fields", Some("Overview,ProviderIds".into())),
                            ("enableUserData", Some("true".into())),
                        ],
                    )
                    .await?;
                result.items
            } else {
                Vec::new()
            };
            let mapper = self.mapper(session);
            let states_source: Vec<&BaseItem> = if episodes.is_empty() {
                vec![&item]
            } else {
                episodes.iter().collect()
            };
            Ok(ServerItemDetails {
                meta: mapper.details(&item, &episodes),
                external_ids: external_ids(&item),
                user_states: states_source
                    .into_iter()
                    .filter_map(|item| mapper.user_state(item))
                    .collect(),
            })
        })
    }

    fn candidates<'a>(
        &'a self,
        session: &'a ServerSession,
        item_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<ServerCandidate>, ServerError>> {
        Box::pin(async move {
            let item = self.item(session, item_id, "MediaSources").await?;
            Ok(self.mapper(session).candidates(&item))
        })
    }

    fn set_played<'a>(
        &'a self,
        session: &'a ServerSession,
        item_id: &'a str,
        played: bool,
    ) -> BoxFuture<'a, Result<(), ServerError>> {
        Box::pin(async move {
            let endpoint = self.played_endpoint(&session.connection.remote_user_id, item_id);
            let query: Vec<(String, Option<String>)> = endpoint
                .query
                .iter()
                .map(|(key, value)| (key.clone(), Some(value.clone())))
                .collect();
            let method = if played { "POST" } else { "DELETE" };
            self.client
                .execute(
                    method,
                    &self.api_root(session),
                    &endpoint.path,
                    Some(&session.token),
                    &query,
                    None,
                    false,
                )
                .await?;
            Ok(())
        })
    }

    fn external_id_index<'a>(
        &'a self,
        session: &'a ServerSession,
        library: &'a ServerLibrary,
        start: usize,
        limit: usize,
    ) -> BoxFuture<'a, Result<ServerPage<ServerIndexEntry>, ServerError>> {
        Box::pin(async move {
            let endpoint = self.items_endpoint(&session.connection.remote_user_id);
            let result: ItemsResult = self
                .get(
                    session,
                    &endpoint,
                    &[
                        ("parentId", Some(library.id.clone())),
                        ("recursive", Some("true".into())),
                        ("includeItemTypes", Some(library.kind.item_type().to_string())),
                        ("fields", Some("ProviderIds".into())),
                        ("enableImages", Some("false".into())),
                        ("enableUserData", Some("false".into())),
                        ("startIndex", Some(start.to_string())),
                        ("limit", Some(limit.to_string())),
                        ("enableTotalRecordCount", Some("true".into())),
                    ],
                )
                .await?;
            Ok(ServerPage {
                items: result
                    .items
                    .iter()
                    .map(|item| ServerIndexEntry {
                        item_id: item.id.clone(),
                        ids: external_ids(item),
                        year: None,
                    })
                    .collect(),
                total_count: result.total_record_count,
            })
        })
    }

    fn lookup_title<'a>(
        &'a self,
        session: &'a ServerSession,
        library: &'a ServerLibrary,
        query: ServerTitleQuery,
    ) -> BoxFuture<'a, Result<Option<Vec<ServerIndexEntry>>, ServerError>> {
        Box::pin(async move {
            let Some(filter) = self.title_lookup_query(&query) else {
                return Ok(None);
            };
            let found = self.title_entries(session, library, &filter).await?;
            if !verified_title_matches(&found, &query).is_empty() {
                return Ok(Some(found));
            }
            let Some(retry) = self.title_retry_query(&query) else {
                return Ok(Some(found));
            };
            let mut all = found;
            all.extend(self.title_entries(session, library, &retry).await?);
            Ok(Some(all))
        })
    }

    fn find_episode<'a>(
        &'a self,
        session: &'a ServerSession,
        series_item_id: &'a str,
        season: i32,
        episode: i32,
    ) -> BoxFuture<'a, Result<Option<ServerEpisode>, ServerError>> {
        Box::pin(async move {
            let endpoint = Endpoint::new(&format!("/Shows/{}/Episodes", path_segment(series_item_id)), &[]);
            let result: ItemsResult = self
                .get(
                    session,
                    &endpoint,
                    &[
                        ("userId", Some(session.connection.remote_user_id.clone())),
                        ("season", Some(season.to_string())),
                        ("fields", Some("PremiereDate".into())),
                        ("enableImages", Some("false".into())),
                        ("enableUserData", Some("false".into())),
                    ],
                )
                .await?;
            let matches: Vec<&BaseItem> = result
                .items
                .iter()
                .filter(|item| {
                    item.parent_index_number == Some(season)
                        && item.index_number == Some(episode)
                        && item.index_number_end.is_none_or(|end| end == episode)
                        && !item.is_missing()
                })
                .collect();
            Ok((matches.len() == 1).then(|| ServerEpisode {
                item_id: matches[0].id.clone(),
                premiere_date: matches[0].premiere_date.clone(),
            }))
        })
    }

    fn prepare_playback<'a>(
        &'a self,
        session: &'a ServerSession,
        request: ServerPlaybackRequest,
    ) -> BoxFuture<'a, Result<ServerPlaybackSession, ServerError>> {
        Box::pin(async move {
            let item_id = request.target.item.item_id.clone();
            let body = PlaybackInfoRequest {
                user_id: session.connection.remote_user_id.clone(),
                media_source_id: request.target.media_source_id.clone(),
                audio_stream_index: request.audio_stream_index,
                subtitle_stream_index: request.subtitle_stream_index,
                max_streaming_bitrate: MAX_STREAMING_BITRATE,
                enable_direct_play: request.capabilities.allow_direct_play,
                enable_direct_stream: true,
                enable_transcoding: true,
                allow_video_stream_copy: true,
                allow_audio_stream_copy: true,
                auto_open_live_stream: false,
                is_playback: true,
                device_profile: device_profile(request.capabilities),
            };
            let serialized =
                serde_json::to_string(&body).map_err(|error| ServerError::Parse(error.to_string()))?;
            let query = vec![
                (
                    "userId".to_string(),
                    Some(session.connection.remote_user_id.clone()),
                ),
                ("mediaSourceId".to_string(), body.media_source_id.clone()),
                (
                    "audioStreamIndex".to_string(),
                    body.audio_stream_index.map(|value| value.to_string()),
                ),
                (
                    "subtitleStreamIndex".to_string(),
                    body.subtitle_stream_index.map(|value| value.to_string()),
                ),
                (
                    "maxStreamingBitrate".to_string(),
                    Some(body.max_streaming_bitrate.to_string()),
                ),
                (
                    "enableDirectPlay".to_string(),
                    Some(body.enable_direct_play.to_string()),
                ),
            ];
            let response = self
                .client
                .execute(
                    "POST",
                    &self.api_root(session),
                    &format!("/Items/{}/PlaybackInfo", path_segment(&item_id)),
                    Some(&session.token),
                    &query,
                    Some(serialized),
                    false,
                )
                .await?;
            let info: PlaybackInfoResult = serde_json::from_str(&response.body)
                .map_err(|error| ServerError::Parse(error.to_string()))?;
            let device_id = self.client.device_id.clone();
            self.playback_session(session, &request, info, &device_id)
        })
    }

    fn report<'a>(
        &'a self,
        session: &'a ServerSession,
        playback: &'a ServerPlaybackSession,
        event: ServerPlaybackEvent,
    ) -> BoxFuture<'a, Result<(), ServerError>> {
        Box::pin(async move {
            let path = match event.event_type {
                ServerPlaybackEventType::Start => "/Sessions/Playing",
                ServerPlaybackEventType::Stop => "/Sessions/Playing/Stopped",
                _ => "/Sessions/Playing/Progress",
            };
            let event_name = match event.event_type {
                ServerPlaybackEventType::Pause => Some("Pause".to_string()),
                ServerPlaybackEventType::Resume => Some("Unpause".to_string()),
                ServerPlaybackEventType::Progress => Some("TimeUpdate".to_string()),
                _ => None,
            };
            let report = PlaybackReport {
                item_id: playback.target.item.item_id.clone(),
                media_source_id: playback.media_source_id.clone(),
                play_session_id: playback.play_session_id.clone(),
                position_ticks: event.position_ms.max(0) * TICKS_PER_MS,
                is_paused: event.is_paused,
                play_method: playback.play_method.wire_name().to_string(),
                can_seek: true,
                event_name,
            };
            let body =
                serde_json::to_string(&report).map_err(|error| ServerError::Parse(error.to_string()))?;
            self.client
                .execute(
                    "POST",
                    &self.api_root(session),
                    path,
                    Some(&session.token),
                    &[],
                    Some(body),
                    false,
                )
                .await?;
            Ok(())
        })
    }

    fn sign_out<'a>(&'a self, session: &'a ServerSession) -> BoxFuture<'a, Result<(), ServerError>> {
        Box::pin(async move {
            self.client
                .execute(
                    "POST",
                    &self.api_root(session),
                    "/Sessions/Logout",
                    Some(&session.token),
                    &[],
                    None,
                    false,
                )
                .await?;
            Ok(())
        })
    }
}

// Re-exported input aliases for the shell compatibility wrapper.
impl<const EMBY: bool> MediaBrowserProvider<EMBY> {
    pub fn supported_version(&self, version: Option<&str>) -> bool {
        self.is_supported_version(version)
    }

    pub fn supported_info(&self, info: &PublicInfo) -> bool {
        self.is_supported(info)
    }
}

/// The version's facts for the stream formatter.
fn media_facts(
    source: &MediaSource,
    video: Option<&MediaStream>,
    audios: &[&MediaStream],
) -> ServerMediaFacts {
    // DisplayTitle starts with the track's title, its owner's free text, when it has one; what that
    // title already says is left out of the rest, so the format comes from the standard fields too.
    let display = |stream: &MediaStream| {
        ServerMediaFacts::without_title(stream.display_title.as_deref(), stream.title.as_deref())
    };
    let mut labels: Vec<String> = video.and_then(display).into_iter().collect();
    for audio in audios {
        labels.extend(
            [
                display(audio),
                audio.codec.clone(),
                audio.profile.clone(),
                audio.channel_layout.clone(),
                audio.language.clone(),
            ]
            .into_iter()
            .flatten(),
        );
    }
    ServerMediaFacts {
        resolution: video.and_then(|stream| ServerMediaFacts::lines(stream.width, stream.height)),
        video_codec: ServerMediaFacts::codec_label(video.and_then(|stream| stream.codec.as_deref())),
        labels,
        bitrate_kbps: source
            .bitrate
            .filter(|bitrate| *bitrate > 0)
            .map(|bitrate| bitrate / 1000),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn provider<const EMBY: bool>() -> MediaBrowserProvider<EMBY> {
        MediaBrowserProvider::new(
            HttpClient::new(nuvio_net::NetConfig::default()).unwrap(),
            "d1".into(),
        )
    }

    #[test]
    fn normalizes_addresses_and_strips_api_path() {
        assert_eq!(
            normalize_server_address("192.168.1.10:8096", "").as_deref(),
            Some("http://192.168.1.10:8096")
        );
        assert_eq!(
            normalize_server_address(" https://media.example.com/jellyfin/ ", "").as_deref(),
            Some("https://media.example.com/jellyfin")
        );
        assert_eq!(
            normalize_server_address("https://media.example.com/jellyfin/web/index.html", "").as_deref(),
            Some("https://media.example.com/jellyfin")
        );
        assert_eq!(
            normalize_server_address("http://host:8096/web/?x=1#/home", "").as_deref(),
            Some("http://host:8096")
        );
        assert_eq!(
            normalize_server_address("https://media.example.com/emby/web/index.html", "/emby").as_deref(),
            Some("https://media.example.com")
        );
        assert_eq!(
            normalize_server_address("http://host:8096/EMBY/", "/emby").as_deref(),
            Some("http://host:8096")
        );
        assert_eq!(
            normalize_server_address("https://media.example.com/emby", "/emby").as_deref(),
            Some("https://media.example.com")
        );
        assert_eq!(normalize_server_address("", ""), None);
        assert_eq!(normalize_server_address("ftp://host", ""), None);
        assert_eq!(normalize_server_address("https://user:secret@host", ""), None);
    }

    #[test]
    fn builds_urls_and_supports_versions() {
        assert_eq!(
            build_url(
                "https://media.example.com/jellyfin",
                &format!("/Items/{}", path_segment("abc")),
                &[("userId".into(), Some("u1".into())), ("skip".into(), None),],
            )
            .unwrap(),
            "https://media.example.com/jellyfin/Items/abc?userId=u1"
        );
        let jellyfin = provider::<false>();
        for version in ["10.9.0", "10.10.7", "10.11.0-rc1", "11.0.0"] {
            assert!(jellyfin.is_supported_version(Some(version)));
        }
        for version in ["10.8.13", "4.8.10.0", ""] {
            assert!(!jellyfin.is_supported_version(Some(version)));
        }
        assert!(!jellyfin.is_supported_version(None));
        let emby = provider::<true>();
        for version in ["4.7.0.0", "4.8.10.0", "4.9.1.2"] {
            assert!(emby.is_supported_version(Some(version)));
        }
        assert!(!emby.is_supported_version(Some("4.6.7.0")));
        let jellyfin_info = PublicInfo {
            version: Some("10.10.7".into()),
            product_name: Some("Jellyfin Server".into()),
            ..PublicInfo::default()
        };
        assert!(!emby.is_supported(&jellyfin_info));
    }

    #[test]
    fn maps_media_browser_items_like_upstream() {
        let json = r#"{
          "Id": "f1c9a0",
          "Name": "Director's Cut",
          "Type": "Movie",
          "ProductionYear": 2007,
          "CommunityRating": 7.84,
          "RunTimeTicks": 72000000000,
          "ProviderIds": {"Imdb": "tt0111161", "Tmdb": "278", "Tvdb": null},
          "ImageTags": {"Primary": "p1"},
          "BackdropImageTags": ["b1"],
          "MediaSources": [
            {"Id": "ms1", "Name": "4K Remux", "Path": "/media/movie.mkv", "Container": "mkv", "Size": 50000000000,
             "Bitrate": 60000000,
             "MediaStreams": [{"Type": "Video", "Codec": "hevc", "Width": 3840, "Height": 1600, "DisplayTitle": "4K HEVC HDR"},
               {"Type": "Audio", "Codec": "truehd", "Language": "eng", "DisplayTitle": "English - Dolby TrueHD + Dolby Atmos - 7.1"}]},
            {"Id": "ms2", "Name": "1080p", "Path": "/media/movie-1080p.mp4", "Container": "mp4"}
          ]
        }"#;
        let movie: BaseItem = serde_json::from_str(json).unwrap();
        let mapper = MediaBrowserMapper::new("https://media.example.com/jellyfin", "cabc");
        let preview = mapper.preview(&movie).unwrap();
        assert_eq!(
            super::super::models::ServerItemRef::parse(Some(&preview.id)),
            Some(super::super::models::ServerItemRef {
                connection_id: "cabc".into(),
                item_id: "f1c9a0".into(),
            })
        );
        assert_eq!(preview.kind, "movie");
        assert_eq!(preview.name, "Director's Cut");
        assert_eq!(preview.release_info.as_deref(), Some("2007"));
        assert_eq!(preview.imdb_rating.as_deref(), Some("7.8"));
        let poster = preview.poster.unwrap();
        assert!(poster.starts_with("https://media.example.com/jellyfin/Items/f1c9a0/Images/Primary?tag=p1"));
        assert!(!poster.contains("api_key"));
        let ids = external_ids(&movie);
        assert_eq!(ids.imdb.as_deref(), Some("tt0111161"));
        assert_eq!(ids.tmdb, Some(278));
        assert_eq!(ids.tvdb, None);
        assert_eq!(mapper.details(&movie, &[]).imdb_id.as_deref(), Some("tt0111161"));
        let candidates = mapper.candidates(&movie);
        assert_eq!(
            candidates
                .iter()
                .filter_map(|c| c.target.media_source_id.clone())
                .collect::<Vec<_>>(),
            vec!["ms1", "ms2"]
        );
        assert_eq!(candidates[0].title, "4K Remux");
        assert_eq!(candidates[0].filename.as_deref(), Some("movie.mkv"));
        let media = &candidates[0].media;
        assert_eq!(media.resolution, Some(2160));
        assert_eq!(media.video_codec.as_deref(), Some("HEVC"));
        assert_eq!(media.bitrate_kbps, Some(60_000));
        assert_eq!(
            media.labels,
            vec![
                "4K HEVC HDR",
                "English - Dolby TrueHD + Dolby Atmos - 7.1",
                "truehd",
                "eng"
            ]
        );
        assert_eq!(candidates[1].media, ServerMediaFacts::default());
        // DisplayTitle starts with the track's own title, free text its owner sets.
        let titled: MediaSource = serde_json::from_str(
            r#"{"Id": "ms3", "Path": "/media/movie.mkv",
             "MediaStreams": [{"Type": "Video", "Codec": "h264", "Width": 1920, "Height": 1080,
                 "Title": "Extended commentary cut", "DisplayTitle": "Extended commentary cut - 1080p H264 SDR"},
               {"Type": "Audio", "Codec": "ac3", "Language": "eng", "Title": "Commentary with Stan Lee",
                 "ChannelLayout": "stereo", "DisplayTitle": "Commentary with Stan Lee - English - Dolby Digital - Stereo"}]}"#,
        )
        .unwrap();
        let mut commented = movie.clone();
        commented.media_sources = vec![titled];
        assert_eq!(
            mapper.candidates(&commented)[0].media.labels,
            vec![
                "1080p H264 SDR",
                "English - Dolby Digital - Stereo",
                "ac3",
                "stereo",
                "eng"
            ]
        );
        let notice = MediaSource {
            id: "notice".into(),
            kind: Some("Placeholder".into()),
            ..MediaSource::default()
        };
        let mut with_notice = movie.clone();
        with_notice.media_sources.push(notice.clone());
        assert_eq!(mapper.candidates(&with_notice).len(), 2);
        with_notice.media_sources = vec![notice];
        assert!(mapper.candidates(&with_notice).is_empty());
        let mut missing = movie.clone();
        missing.location_type = Some("Virtual".into());
        assert!(mapper.candidates(&missing).is_empty());

        let episode: BaseItem = serde_json::from_str(
            r#"{"Id": "e42", "Name": "Pilot", "Type": "Episode", "ParentIndexNumber": 0, "IndexNumber": 1, "LocationType": "Virtual"}"#,
        )
        .unwrap();
        let video = mapper.video(&episode);
        assert_eq!(video.id, "srv1:cabc:e42");
        assert_eq!(video.season, Some(0));
        assert_eq!(video.episode, Some(1));
        assert!(!video.available);

        let mut boxset = movie.clone();
        boxset.kind = Some("BoxSet".into());
        assert_eq!(mapper.preview(&boxset).unwrap().kind, "collection");
        boxset.kind = Some("Folder".into());
        assert_eq!(mapper.preview(&boxset).unwrap().kind, "collection");
        assert_eq!(
            library_kind(Some("boxsets"), None),
            Some(ServerMediaKind::Collection)
        );
        assert_eq!(library_kind(Some("music"), None), None);
        assert_eq!(
            library_kind(None, Some("CollectionFolder")),
            Some(ServerMediaKind::Mixed)
        );
        assert_eq!(
            library_kind(Some("mixed"), Some("CollectionFolder")),
            Some(ServerMediaKind::Mixed)
        );
        assert_eq!(library_kind(None, Some("UserView")), None);

        let mut ids_item = movie.clone();
        ids_item.provider_ids = [
            ("Imdb".to_string(), Some("tt1".to_string())),
            ("AniList".to_string(), Some("21".to_string())),
            ("Kitsu".to_string(), Some("7442".to_string())),
            ("MyAnimeList".to_string(), Some("5114".to_string())),
            ("Zap2It".to_string(), Some("EP1".to_string())),
        ]
        .into_iter()
        .collect();
        let ids = external_ids(&ids_item);
        assert_eq!(ids.imdb.as_deref(), Some("tt1"));
        assert_eq!(ids.anilist, Some(21));
        assert_eq!(ids.kitsu, Some(7442));
        assert_eq!(ids.mal, Some(5114));
        assert_eq!(ids.trakt, None);
        let mut album = movie;
        album.kind = Some("MusicAlbum".into());
        assert!(mapper.preview(&album).is_none());
    }

    fn session(provider_id: &str, address: &str) -> ServerSession {
        ServerSession {
            connection: super::super::models::ServerConnection {
                id: "cabc".into(),
                provider_id: provider_id.into(),
                name: "Home".into(),
                address: address.into(),
                remote_server_id: "s1".into(),
                remote_user_id: "u1".into(),
                user_name: "viewer".into(),
                credential_ref: "k1".into(),
                libraries: vec![ServerLibrary {
                    id: "lib1".into(),
                    name: "Movies".into(),
                    kind: ServerMediaKind::Movie,
                    selected: true,
                }],
                enabled: true,
                use_catalog_metadata: false,
                import_watch_state: false,
            },
            token: "secret".into(),
        }
    }

    #[test]
    fn playback_session_handles_direct_play_transcode_tracks_and_reasons() {
        let jellyfin = provider::<false>();
        let session = session("jellyfin", "https://media.example.com/jellyfin");
        let request = ServerPlaybackRequest {
            target: ServerPlaybackTarget {
                item: super::super::models::ServerItemRef {
                    connection_id: "cabc".into(),
                    item_id: "item1".into(),
                },
                media_source_id: Some("ms1".into()),
            },
            capabilities: ServerPlayerCapabilities {
                direct_play_all: true,
                allow_direct_play: true,
            },
            audio_stream_index: None,
            subtitle_stream_index: None,
        };
        let info: PlaybackInfoResult = serde_json::from_str(
            r#"{"PlaySessionId": "ps1", "MediaSources": [{"Id": "ms1", "SupportsDirectPlay": true, "ETag": "e1",
               "MediaStreams": [{"Type": "Subtitle", "Language": "eng", "DisplayTitle": "English", "DeliveryMethod": "External",
                                 "DeliveryUrl": "/Videos/item1/ms1/Subtitles/3/0/Stream.srt"}]}]}"#,
        )
        .unwrap();
        let playback = jellyfin.playback_session(&session, &request, info, "d1").unwrap();
        assert_eq!(playback.play_method, ServerPlayMethod::DirectPlay);
        assert!(playback.url.starts_with(
            "https://media.example.com/jellyfin/Videos/item1/stream?static=true&mediaSourceId=ms1&playSessionId=ps1"
        ));
        assert_eq!(playback.play_session_id.as_deref(), Some("ps1"));
        assert_eq!(
            playback.subtitles[0].url,
            "https://media.example.com/jellyfin/Videos/item1/ms1/Subtitles/3/0/Stream.srt?api_key=secret"
        );
        assert_eq!(playback.subtitles[0].language, "eng");

        let transcode_request = ServerPlaybackRequest {
            capabilities: ServerPlayerCapabilities {
                direct_play_all: false,
                allow_direct_play: false,
            },
            ..request.clone()
        };
        let info: PlaybackInfoResult = serde_json::from_str(
            r#"{"Id": "ms1", "MediaSources": [{"Id": "ms1", "SupportsDirectPlay": true, "TranscodingUrl": "/videos/item1/master.m3u8?MediaSourceId=ms1&ApiKey=secret"}]}"#,
        )
        .unwrap_or_default();
        // The source is nested in MediaSources in the real payload; build it directly.
        let info = PlaybackInfoResult {
            media_sources: vec![MediaSource {
                id: "ms1".into(),
                supports_direct_play: true,
                transcoding_url: Some("/videos/item1/master.m3u8?MediaSourceId=ms1&ApiKey=secret".into()),
                ..MediaSource::default()
            }],
            ..info
        };
        let playback = jellyfin
            .playback_session(&session, &transcode_request, info, "d1")
            .unwrap();
        assert_eq!(playback.play_method, ServerPlayMethod::Transcode);
        assert_eq!(
            playback.url,
            "https://media.example.com/jellyfin/videos/item1/master.m3u8?MediaSourceId=ms1&ApiKey=secret"
        );

        let info = PlaybackInfoResult {
            media_sources: vec![MediaSource {
                id: "ms1".into(),
                supports_direct_stream: true,
                transcoding_url: Some("/videos/item1/master.m3u8?MediaSourceId=ms1".into()),
                ..MediaSource::default()
            }],
            ..PlaybackInfoResult::default()
        };
        let playback = jellyfin.playback_session(&session, &request, info, "d1").unwrap();
        assert_eq!(playback.play_method, ServerPlayMethod::DirectStream);
        assert!(playback.url.ends_with("&api_key=secret"));

        let denied = jellyfin.playback_session(
            &session,
            &request,
            PlaybackInfoResult {
                error_code: Some("NotAllowed".into()),
                ..PlaybackInfoResult::default()
            },
            "d1",
        );
        assert_eq!(denied.unwrap_err().failure(), ServerFailure::Forbidden);
        let unsupported = jellyfin.playback_session(
            &session,
            &request,
            PlaybackInfoResult {
                media_sources: vec![MediaSource {
                    id: "ms1".into(),
                    ..MediaSource::default()
                }],
                ..PlaybackInfoResult::default()
            },
            "d1",
        );
        assert_eq!(unsupported.unwrap_err().failure(), ServerFailure::Unsupported);

        let info = PlaybackInfoResult {
            media_sources: vec![MediaSource {
                id: "ms1".into(),
                default_audio_stream_index: Some(1),
                media_streams: vec![
                    MediaStream {
                        kind: Some("Video".into()),
                        index: Some(0),
                        ..MediaStream::default()
                    },
                    MediaStream {
                        kind: Some("Audio".into()),
                        index: Some(1),
                        language: Some("eng".into()),
                        display_title: Some("English - AC3 - 5.1 - Default".into()),
                        ..MediaStream::default()
                    },
                    MediaStream {
                        kind: Some("Audio".into()),
                        index: Some(2),
                        language: Some("jpn".into()),
                        display_title: Some("Japanese - AAC - Stereo".into()),
                        ..MediaStream::default()
                    },
                ],
                transcoding_url: Some(
                    "/videos/item1/master.m3u8?MediaSourceId=ms1&AudioStreamIndex=2".into(),
                ),
                ..MediaSource::default()
            }],
            ..PlaybackInfoResult::default()
        };
        let playback = jellyfin
            .playback_session(&session, &transcode_request, info, "d1")
            .unwrap();
        assert_eq!(playback.audio_tracks.len(), 2);
        assert!(!playback.audio_tracks[0].selected);
        assert!(playback.audio_tracks[1].selected);
        assert_eq!(playback.audio_tracks[1].label, "Japanese - AAC - Stereo");

        let info = PlaybackInfoResult {
            media_sources: vec![MediaSource {
                id: "ms1".into(),
                media_streams: vec![
                    MediaStream {
                        kind: Some("Subtitle".into()),
                        index: Some(3),
                        codec: Some("PGSSUB".into()),
                        language: Some("eng".into()),
                        display_title: Some("English - PGSSUB".into()),
                        delivery_method: Some("Encode".into()),
                        ..MediaStream::default()
                    },
                    MediaStream {
                        kind: Some("Subtitle".into()),
                        index: Some(4),
                        codec: Some("subrip".into()),
                        language: Some("spa".into()),
                        delivery_method: Some("External".into()),
                        delivery_url: Some("/Videos/item1/ms1/Subtitles/4/0/Stream.srt".into()),
                        ..MediaStream::default()
                    },
                ],
                transcoding_url: Some("/videos/item1/master.m3u8?SubtitleStreamIndex=3&SubtitleMethod=Encode&TranscodeReasons=AudioCodecNotSupported%2C%20SubtitleCodecNotSupported".into()),
                ..MediaSource::default()
            }],
            ..PlaybackInfoResult::default()
        };
        let playback = jellyfin
            .playback_session(
                &session,
                &ServerPlaybackRequest {
                    capabilities: ServerPlayerCapabilities {
                        direct_play_all: true,
                        allow_direct_play: false,
                    },
                    ..request
                },
                info,
                "d1",
            )
            .unwrap();
        assert_eq!(playback.burn_in_subtitles.len(), 1);
        assert_eq!(playback.burn_in_subtitles[0].index, 3);
        assert!(playback.burn_in_subtitles[0].selected);
        assert_eq!(playback.subtitles.len(), 1);
        assert_eq!(playback.subtitles[0].language, "spa");
        assert_eq!(
            playback.transcode_reasons,
            vec!["AudioCodecNotSupported", "SubtitleCodecNotSupported"]
        );
        assert_eq!(
            super::super::messages::readable_transcode_reason(&playback.transcode_reasons[0]),
            "Audio codec not supported"
        );
    }

    #[test]
    fn emby_resolves_relative_transcode_urls_once() {
        let emby = provider::<true>();
        let session = session("emby", "https://media.example.com");
        let request = ServerPlaybackRequest {
            target: ServerPlaybackTarget {
                item: super::super::models::ServerItemRef {
                    connection_id: "cabc".into(),
                    item_id: "item1".into(),
                },
                media_source_id: Some("ms1".into()),
            },
            capabilities: ServerPlayerCapabilities {
                direct_play_all: false,
                allow_direct_play: false,
            },
            audio_stream_index: None,
            subtitle_stream_index: None,
        };
        let relative = emby
            .playback_session(
                &session,
                &request,
                PlaybackInfoResult {
                    media_sources: vec![MediaSource {
                        id: "ms1".into(),
                        transcoding_url: Some(
                            "/videos/item1/master.m3u8?MediaSourceId=ms1&api_key=secret".into(),
                        ),
                        ..MediaSource::default()
                    }],
                    ..PlaybackInfoResult::default()
                },
                "d1",
            )
            .unwrap();
        assert_eq!(
            relative.url,
            "https://media.example.com/emby/videos/item1/master.m3u8?MediaSourceId=ms1&api_key=secret"
        );
        let prefixed = emby
            .playback_session(
                &session,
                &request,
                PlaybackInfoResult {
                    media_sources: vec![MediaSource {
                        id: "ms1".into(),
                        transcoding_url: Some("/emby/videos/item1/master.m3u8?MediaSourceId=ms1".into()),
                        ..MediaSource::default()
                    }],
                    ..PlaybackInfoResult::default()
                },
                "d1",
            )
            .unwrap();
        assert_eq!(
            prefixed.url,
            "https://media.example.com/emby/videos/item1/master.m3u8?MediaSourceId=ms1&api_key=secret"
        );
    }

    fn serve_http(responses: Vec<(u16, String)>) -> (String, std::thread::JoinHandle<Vec<String>>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let mut seen = Vec::new();
            for (status, body) in responses {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buf = Vec::new();
                let mut tmp = [0u8; 4096];
                loop {
                    let n = stream.read(&mut tmp).unwrap();
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                    if let Some(marker) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&buf[..marker]);
                        let content_length = head
                            .lines()
                            .find_map(|line| {
                                let lower = line.to_ascii_lowercase();
                                lower
                                    .strip_prefix("content-length:")
                                    .and_then(|value| value.trim().parse::<usize>().ok())
                            })
                            .unwrap_or(0);
                        if buf.len() >= marker + 4 + content_length {
                            break;
                        }
                    }
                }
                seen.push(String::from_utf8_lossy(&buf).into_owned());
                let response = format!(
                    "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(response.as_bytes()).unwrap();
            }
            seen
        });
        (base, handle)
    }

    fn request_line(request: &str) -> &str {
        request.lines().next().unwrap_or("")
    }

    fn request_body(request: &str) -> &str {
        request.split_once("\r\n\r\n").map(|(_, body)| body).unwrap_or("")
    }

    fn header_value(request: &str, name: &str) -> Option<String> {
        request.lines().find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.eq_ignore_ascii_case(name).then(|| value.trim().to_string())
        })
    }

    #[tokio::test]
    async fn emby_sign_in_uses_api_root_and_header() {
        let (base, server) = serve_http(vec![
            (
                200,
                r#"{"ServerName": "Den", "Version": "4.8.10.0", "Id": "srv"}"#.into(),
            ),
            (
                200,
                r#"{"User": {"Id": "u1", "Name": "viewer"}, "AccessToken": "tok", "ServerId": "srv"}"#.into(),
            ),
        ]);
        let emby = provider::<true>();
        let sign_in = ServerProvider::sign_in(&emby, &format!("{base}/emby/web/index.html"), "viewer", "pw")
            .await
            .unwrap();
        assert_eq!(sign_in.address, base);
        assert_eq!(sign_in.server_name, "Den");
        assert_eq!(sign_in.server_id, "srv");
        assert_eq!(sign_in.user_id, "u1");
        assert_eq!(sign_in.token, "tok");
        let requests = server.join().unwrap();
        assert_eq!(requests.len(), 2);
        assert!(request_line(&requests[0]).starts_with("GET /emby/System/Info/Public "));
        assert!(request_line(&requests[1]).starts_with("POST /emby/Users/AuthenticateByName "));
        assert!(request_body(&requests[1]).contains("\"Pw\":\"pw\""));
        let header = header_value(&requests[1], "X-Emby-Authorization").unwrap();
        assert!(header.starts_with("MediaBrowser Client=\"Nuvio\""));
        assert!(!header.contains("Token="));
        assert!(header_value(&requests[1], "Authorization").is_none());
    }

    #[tokio::test]
    async fn emby_rejects_jellyfin_servers() {
        let (base, server) = serve_http(vec![(
            200,
            r#"{"ServerName": "Den", "Version": "10.10.7", "ProductName": "Jellyfin Server", "Id": "srv"}"#
                .into(),
        )]);
        let error = ServerProvider::sign_in(&provider::<true>(), &base, "viewer", "pw")
            .await
            .unwrap_err();
        assert_eq!(error.failure(), ServerFailure::Unsupported);
        assert_eq!(server.join().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn jellyfin_lookup_tries_original_title_once() {
        let (base, server) = serve_http(vec![
            (
                200,
                r#"{"Items": [{"Id": "m9", "ProductionYear": 2011, "ProviderIds": {"Imdb": "tt0000009"}}]}"#
                    .into(),
            ),
            (
                200,
                r#"{"Items": [{"Id": "m1", "ProductionYear": 2011, "ProviderIds": {"Imdb": "tt1675434"}}]}"#
                    .into(),
            ),
        ]);
        let jellyfin = provider::<false>();
        let session = session("jellyfin", &base);
        let library = ServerLibrary {
            id: "lib1".into(),
            name: "Movies".into(),
            kind: ServerMediaKind::Movie,
            selected: true,
        };
        let query = ServerTitleQuery {
            ids: TrackingExternalIds {
                imdb: Some("tt1675434".into()),
                ..Default::default()
            },
            name: Some("The Intouchables".into()),
            year: Some(2011),
            original_name: Some("Intouchables".into()),
        };
        let found = ServerProvider::lookup_title(&jellyfin, &session, &library, query)
            .await
            .unwrap()
            .unwrap();
        assert!(
            found.iter().any(|entry| entry.item_id == "m1"),
            "original title match should be found"
        );
        let requests = server.join().unwrap();
        assert_eq!(requests.len(), 2);
        assert!(request_line(&requests[0]).contains("searchTerm=The+Intouchables"));
        assert!(request_line(&requests[1]).contains("searchTerm=Intouchables"));
        let header = header_value(&requests[0], "Authorization").unwrap();
        assert!(header.ends_with("Token=\"secret\""));
    }

    #[tokio::test]
    async fn emby_lookup_uses_one_provider_id_request() {
        let (base, server) = serve_http(vec![(200, r#"{"Items": []}"#.into())]);
        let emby = provider::<true>();
        let session = session("emby", &base);
        let library = ServerLibrary {
            id: "lib1".into(),
            name: "Movies".into(),
            kind: ServerMediaKind::Movie,
            selected: true,
        };
        let query = ServerTitleQuery {
            ids: TrackingExternalIds {
                imdb: Some("tt0078788".into()),
                tmdb: Some(28),
                ..Default::default()
            },
            name: Some("Apocalypse Now".into()),
            year: Some(1979),
            original_name: Some("Apocalypse Now Redux".into()),
        };
        let found = ServerProvider::lookup_title(&emby, &session, &library, query)
            .await
            .unwrap()
            .unwrap();
        assert!(found.is_empty());
        let requests = server.join().unwrap();
        assert_eq!(requests.len(), 1);
        let line = request_line(&requests[0]);
        assert!(line.starts_with("GET /emby/Users/u1/Items?"));
        assert!(line.contains("parentId=lib1"));
        assert!(line.contains("includeItemTypes=Movie"));
        assert!(line.contains("recursive=true"));
        assert!(line.contains("fields=ProviderIds%2CProductionYear"));
        assert!(line.contains("anyProviderIdEquals=imdb.tt0078788%2Ctmdb.28"));
        assert!(!line.contains("searchTerm"));
    }

    #[tokio::test]
    async fn emby_uses_user_scoped_routes() {
        let (base, server) = serve_http(vec![
            (
                200,
                r#"{"Items": [{"Id": "lib1", "Name": "Movies", "CollectionType": "movies"}, {"Id": "m", "Name": "Music", "CollectionType": "music"}]}"#.into(),
            ),
            (200, r#"{"Items": []}"#.into()),
            (200, "".into()),
            (200, "".into()),
        ]);
        let emby = provider::<true>();
        let session = session("emby", &base);
        let libraries = ServerProvider::libraries(&emby, &session).await.unwrap();
        ServerProvider::resume_items(&emby, &session, 10).await.unwrap();
        ServerProvider::set_played(&emby, &session, "i1", true)
            .await
            .unwrap();
        ServerProvider::set_played(&emby, &session, "i1", false)
            .await
            .unwrap();
        assert_eq!(
            libraries,
            vec![ServerLibrary {
                id: "lib1".into(),
                name: "Movies".into(),
                kind: ServerMediaKind::Movie,
                selected: true,
            }]
        );
        let requests = server.join().unwrap();
        let lines: Vec<&str> = requests.iter().map(|request| request_line(request)).collect();
        assert!(lines[0].starts_with("GET /emby/Users/u1/Views "));
        assert!(lines[1].starts_with("GET /emby/Users/u1/Items/Resume"));
        assert!(lines[2].starts_with("POST /emby/Users/u1/PlayedItems/i1 "));
        assert!(lines[3].starts_with("DELETE /emby/Users/u1/PlayedItems/i1 "));
        for request in &requests {
            assert!(request_line(request).contains("/emby/"));
            let header = header_value(request, "X-Emby-Authorization").unwrap();
            assert!(header.ends_with("Token=\"secret\""));
        }
    }

    #[tokio::test]
    async fn collection_page_reads_items_by_parent_id() {
        let (base, server) = serve_http(vec![
            (
                200,
                r#"{"Items":[{"Id":"m1","Name":"Collection Movie","Type":"Movie","ProductionYear":2024,"ProviderIds":{"Tmdb":"278"}}],"TotalRecordCount":3}"#.into(),
            ),
            (200, r#"{"Items":[],"TotalRecordCount":0}"#.into()),
        ]);
        let emby = provider::<true>();
        let session = session("emby", &base);
        let page = ServerProvider::collection_page(&emby, &session, "col1", 10, 5)
            .await
            .unwrap();
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].preview.name, "Collection Movie");
        assert_eq!(page.items[0].external_ids.tmdb, Some(278));
        assert_eq!(page.total_count, Some(3));
        let jellyfin = provider::<false>();
        let empty = ServerProvider::collection_page(&jellyfin, &session, "col2", 0, 5)
            .await
            .unwrap();
        assert!(empty.items.is_empty());
        let requests = server.join().unwrap();
        let lines: Vec<&str> = requests.iter().map(|request| request_line(request)).collect();
        assert!(lines[0].starts_with("GET /emby/Users/u1/Items?"));
        assert!(lines[0].contains("parentId=col1"));
        assert!(lines[0].contains("startIndex=10"));
        assert!(lines[0].contains("limit=5"));
        assert!(lines[1].starts_with("GET /Items?"));
        assert!(lines[1].contains("userId=u1"));
        assert!(lines[1].contains("parentId=col2"));
    }
    #[tokio::test]
    async fn jellyfin_downloads_chosen_version_with_token() {
        let jellyfin = provider::<false>();
        let session = session("jellyfin", "https://media.example.com/jellyfin");
        let target = ServerPlaybackTarget {
            item: super::super::models::ServerItemRef {
                connection_id: "cabc".into(),
                item_id: "item1".into(),
            },
            media_source_id: Some("ms1".into()),
        };
        let download = jellyfin.download(&session, target).await.unwrap();
        assert_eq!(
            download.url,
            "https://media.example.com/jellyfin/Items/ms1/Download"
        );
        let value = download.headers.get("Authorization").expect("Authorization");
        assert!(value.contains("Token=\"secret\""), "{value}");
    }

    #[tokio::test]
    async fn emby_downloads_the_item_with_emby_header() {
        let emby = provider::<true>();
        let session = session("emby", "https://media.example.com/emby");
        let target = ServerPlaybackTarget {
            item: super::super::models::ServerItemRef {
                connection_id: "cabc".into(),
                item_id: "item1".into(),
            },
            media_source_id: Some("ms1".into()),
        };
        let download = emby.download(&session, target).await.unwrap();
        assert!(
            download.url.ends_with("/Items/item1/Download"),
            "{}",
            download.url
        );
        let value = download
            .headers
            .get("X-Emby-Authorization")
            .expect("X-Emby-Authorization");
        assert!(value.contains("Token=\"secret\""), "{value}");
    }

    /// SEC-02 regression (proof `audit_sec_party_shares_jellyfin_api_key_in_url`, security audit
    /// 2026-12-17): Jellyfin/Emby sessions on a LAN server carry the account token in the URL
    /// query and no headers, so the upstream guard (refuse only a media-server stream with
    /// headers) let the Watch Party host publish the token. The host guard now refuses both the
    /// direct-play and the transcode URL, even before it looks at the server target.
    #[test]
    fn party_host_never_shares_jellyfin_urls_with_the_account_token() {
        let jellyfin = provider::<false>();
        let session = session("jellyfin", "http://192.168.1.20:8096");
        let request = ServerPlaybackRequest {
            target: ServerPlaybackTarget {
                item: super::super::models::ServerItemRef {
                    connection_id: "cabc".into(),
                    item_id: "item1".into(),
                },
                media_source_id: Some("ms1".into()),
            },
            capabilities: ServerPlayerCapabilities {
                direct_play_all: false,
                allow_direct_play: true,
            },
            audio_stream_index: None,
            subtitle_stream_index: None,
        };
        let direct = jellyfin
            .playback_session(
                &session,
                &request,
                PlaybackInfoResult {
                    media_sources: vec![MediaSource {
                        id: "ms1".into(),
                        supports_direct_play: true,
                        ..MediaSource::default()
                    }],
                    ..PlaybackInfoResult::default()
                },
                "d1",
            )
            .unwrap();
        assert_eq!(direct.play_method, ServerPlayMethod::DirectPlay);
        let transcode = jellyfin
            .playback_session(
                &session,
                &ServerPlaybackRequest {
                    capabilities: ServerPlayerCapabilities {
                        direct_play_all: false,
                        allow_direct_play: false,
                    },
                    ..request.clone()
                },
                PlaybackInfoResult {
                    media_sources: vec![MediaSource {
                        id: "ms1".into(),
                        transcoding_url: Some("/videos/item1/master.m3u8?MediaSourceId=ms1".into()),
                        ..MediaSource::default()
                    }],
                    ..PlaybackInfoResult::default()
                },
                "d1",
            )
            .unwrap();
        assert_eq!(transcode.play_method, ServerPlayMethod::Transcode);
        for playback in [&direct, &transcode] {
            // The token is in the URL and there are no headers to trip the upstream guard.
            assert!(
                playback.url.contains(&format!("api_key={}", session.token)),
                "{}",
                playback.url
            );
            assert!(playback.headers.is_empty());
            assert!(nuvio_party::is_shareable_stream_url(&playback.url));
            assert!(!nuvio_party::can_share_stream(&playback.url, true));
            assert!(!nuvio_party::can_share_stream(&playback.url, false));
        }
    }
}
#[cfg(test)]
#[path = "mediabrowser_extra_tests.rs"]
mod extra_tests;
