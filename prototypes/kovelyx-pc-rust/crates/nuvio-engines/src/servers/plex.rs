//! Plex Media Server (`PlexProvider.kt`, `PlexClient.kt`, `PlexMapper.kt`, `PlexModels.kt`,
//! `PlexArtwork.kt`). Sign-in through plex.tv stays in `plex_account.rs`; this module holds the
//! server provider, the artwork link signing and the narrow legacy shell helpers.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use futures::future::BoxFuture;
use nuvio_core::meta::{MetaDetails, MetaPerson, MetaPreview, MetaVideo, PosterShape};
use nuvio_core::streams::StreamSubtitle;
use nuvio_net::HttpClient;
use nuvio_trackers::tracking_media::TrackingExternalIds;
use regex::Regex;
use serde::Deserialize;

use super::matcher::verified_title_matches;
use super::mediabrowser::{build_url, path_segment};
use super::models::{
    ServerCandidate, ServerCapability, ServerDownload, ServerEpisode, ServerError, ServerFailure,
    ServerIndexEntry, ServerItemDetails, ServerLibrary, ServerMediaFacts, ServerMediaKind, ServerPage,
    ServerPlayMethod, ServerPlaybackEvent, ServerPlaybackEventType, ServerPlaybackRequest,
    ServerPlaybackSession, ServerPlaybackTarget, ServerPlayerCapabilities, ServerProviderInfo, ServerSession,
    ServerSignIn, ServerTitle, ServerTitleQuery, ServerTrack, ServerUserState,
};
use super::plex_account::{PlexAccount, PlexAccountClient, PlexClient as AccountPlexClient, PlexServer};
use super::provider::ServerProvider;

const TIMEOUT: Duration = Duration::from_secs(30);
const PRODUCT: &str = "Nuvio";
const TOKEN_HEADER: &str = "X-Plex-Token";
const MAX_HEADER: usize = 64;

pub const DEFAULT_PLEX_TV_BASE: &str = "https://plex.tv";
pub const IDENTITY_PATH: &str = "/identity";
pub const SECTIONS_PATH: &str = "/library/sections";
pub const METADATA_PATH: &str = "/library/metadata";
pub const PARTS_PATH: &str = "/library/parts";
pub const CONTINUE_WATCHING_PATH: &str = "/hubs/continueWatching/items";
pub const ON_DECK_PATH: &str = "/library/onDeck";
pub const SCROBBLE_PATH: &str = "/:/scrobble";
pub const UNSCROBBLE_PATH: &str = "/:/unscrobble";
pub const TIMELINE_PATH: &str = "/:/timeline";
pub const TRANSCODE_DECISION_PATH: &str = "/video/:/transcode/universal/decision";
pub const TRANSCODE_START_PATH: &str = "/video/:/transcode/universal/start.m3u8";
pub const TRANSCODE_STOP_PATH: &str = "/video/:/transcode/universal/stop";
pub const LIBRARY_IDENTIFIER: &str = "com.plexapp.plugins.library";
pub const SESSION_HEADER: &str = "X-Plex-Session-Identifier";
pub const PROFILE_EXTRA_HEADER: &str = "X-Plex-Client-Profile-Extra";
pub const PROFILE_EXTRA: &str = "add-transcode-target(type=videoProfile&context=streaming&protocol=hls&container=mpegts&videoCodec=h264,hevc&audioCodec=aac,ac3,eac3,mp3&replace=true)+add-transcode-target-audio-codec(type=videoProfile&context=streaming&protocol=hls&audioCodec=ac3,eac3)+add-direct-play-profile(type=videoProfile&container=mkv,mp4,mov,ts,avi,webm&videoCodec=*&audioCodec=*)";
const DECISION_FAILED_FROM: i64 = 2000;
const PLAY_EXPIRY_MS: i64 = 6 * 60 * 60 * 1000;
const ITEM_TTL_MS: i64 = 30_000;
const LEAVES_TTL_MS: i64 = 60_000;
const MAX_CACHED: usize = 32;
const TITLE_LOOKUP_LIMIT: usize = 50;
const LEAVES_EXCLUDED: &str =
    "Media,Genre,Country,Director,Writer,Role,Producer,Similar,Collection,Field,Mood,Style,Rating";
const STREAM_VIDEO: i32 = 1;
const STREAM_AUDIO: i32 = 2;
const STREAM_SUBTITLE: i32 = 3;
const PHOTO_PATH: &str = "/photo/:/transcode";

fn text_subtitles() -> &'static [&'static str] {
    &["srt", "ass", "ssa", "vtt", "webvtt", "smi"]
}

fn direct_containers() -> &'static [&'static str] {
    &["mp4", "m4v", "mkv", "webm", "mov"]
}

fn direct_video_codecs() -> &'static [&'static str] {
    &["h264", "hevc", "vp8", "vp9", "av1"]
}

fn direct_audio_codecs() -> &'static [&'static str] {
    &["aac", "mp3", "ac3", "eac3", "flac", "opus", "vorbis"]
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

fn failure(failure: ServerFailure) -> ServerError {
    ServerError::Failure(failure)
}

// ---------------------------------------------------------------------------------------------
// Wire models (`PlexModels.kt`)
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct ContainerReply {
    #[serde(rename = "MediaContainer")]
    container: MediaContainerWire,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct MediaContainerWire {
    #[serde(rename = "totalSize")]
    total_size: Option<i64>,
    #[serde(rename = "machineIdentifier")]
    machine_identifier: Option<String>,
    #[serde(rename = "generalDecisionCode")]
    general_decision_code: Option<i64>,
    #[serde(rename = "generalDecisionText")]
    general_decision_text: Option<String>,
    #[serde(rename = "transcodeDecisionText")]
    transcode_decision_text: Option<String>,
    #[serde(rename = "directPlayDecisionText")]
    direct_play_decision_text: Option<String>,
    #[serde(rename = "Directory")]
    directories: Vec<DirectoryWire>,
    #[serde(rename = "Metadata")]
    metadata: Vec<MetadataWire>,
    #[serde(rename = "Hub")]
    hubs: Vec<HubWire>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct DirectoryWire {
    key: String,
    title: String,
    #[serde(rename = "type")]
    kind: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct HubWire {
    #[serde(rename = "Metadata")]
    metadata: Vec<MetadataWire>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct MetadataWire {
    #[serde(rename = "ratingKey")]
    rating_key: String,
    key: String,
    #[serde(rename = "type")]
    kind: String,
    title: String,
    year: Option<i32>,
    #[serde(rename = "editionTitle")]
    edition_title: Option<String>,
    summary: Option<String>,
    thumb: Option<String>,
    art: Option<String>,
    #[serde(rename = "grandparentThumb")]
    grandparent_thumb: Option<String>,
    #[serde(rename = "grandparentArt")]
    grandparent_art: Option<String>,
    #[serde(rename = "grandparentTitle")]
    grandparent_title: Option<String>,
    #[serde(rename = "grandparentRatingKey")]
    grandparent_rating_key: Option<String>,
    #[serde(rename = "parentIndex")]
    parent_index: Option<i32>,
    index: Option<i32>,
    duration: Option<i64>,
    #[serde(rename = "viewOffset")]
    view_offset: Option<i64>,
    #[serde(rename = "viewCount")]
    view_count: Option<i32>,
    #[serde(rename = "lastViewedAt")]
    last_viewed_at: Option<i64>,
    #[serde(rename = "originallyAvailableAt")]
    originally_available_at: Option<String>,
    #[serde(rename = "contentRating")]
    content_rating: Option<String>,
    #[serde(rename = "audienceRating")]
    audience_rating: Option<f64>,
    rating: Option<f64>,
    #[serde(rename = "librarySectionID")]
    library_section_id: Option<i64>,
    guid: Option<String>,
    #[serde(rename = "Guid")]
    guids: Vec<TagWire>,
    #[serde(rename = "Genre")]
    genres: Vec<TagWire>,
    #[serde(rename = "Country")]
    countries: Vec<TagWire>,
    #[serde(rename = "Director")]
    directors: Vec<TagWire>,
    #[serde(rename = "Writer")]
    writers: Vec<TagWire>,
    #[serde(rename = "Role")]
    roles: Vec<RoleWire>,
    #[serde(rename = "Image")]
    images: Vec<ImageWire>,
    #[serde(rename = "Media")]
    media: Vec<MediaWire>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct TagWire {
    #[serde(deserialize_with = "deserialize_string_or_number")]
    id: Option<String>,
    tag: Option<String>,
}

fn deserialize_string_or_number<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    Ok(match value {
        Some(serde_json::Value::String(value)) => Some(value),
        Some(serde_json::Value::Number(value)) => Some(value.to_string()),
        _ => None,
    })
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct RoleWire {
    tag: String,
    role: Option<String>,
    thumb: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct ImageWire {
    #[serde(rename = "type")]
    kind: String,
    url: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct MediaWire {
    id: i64,
    duration: Option<i64>,
    #[serde(rename = "videoResolution")]
    video_resolution: Option<String>,
    #[serde(rename = "videoCodec")]
    video_codec: Option<String>,
    #[serde(rename = "audioCodec")]
    audio_codec: Option<String>,
    #[serde(rename = "audioChannels")]
    audio_channels: Option<i32>,
    /// Kilobits per second.
    bitrate: Option<i64>,
    container: Option<String>,
    title: Option<String>,
    #[serde(rename = "Part")]
    parts: Vec<PartWire>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct PartWire {
    id: i64,
    key: String,
    file: Option<String>,
    size: Option<i64>,
    #[serde(rename = "Stream")]
    streams: Vec<StreamWire>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct StreamWire {
    id: i64,
    #[serde(rename = "streamType")]
    stream_type: i32,
    codec: Option<String>,
    key: Option<String>,
    language: Option<String>,
    #[serde(rename = "languageCode")]
    language_code: Option<String>,
    #[serde(rename = "displayTitle")]
    display_title: Option<String>,
    #[serde(rename = "extendedDisplayTitle")]
    extended_display_title: Option<String>,
    title: Option<String>,
    selected: bool,
    decision: Option<String>,
}

impl StreamWire {
    fn label(&self) -> String {
        self.extended_display_title
            .as_deref()
            .filter(|value| !value.trim().is_empty())
            .or_else(|| {
                self.display_title
                    .as_deref()
                    .filter(|value| !value.trim().is_empty())
            })
            .or_else(|| self.title.as_deref().filter(|value| !value.trim().is_empty()))
            .or_else(|| self.language.as_deref().filter(|value| !value.trim().is_empty()))
            .map(str::to_string)
            .or_else(|| self.codec.as_deref().map(str::to_ascii_uppercase))
            .unwrap_or_else(|| self.id.to_string())
    }
}

// ---------------------------------------------------------------------------------------------
// PlexClient (`PlexClient.kt`)
// ---------------------------------------------------------------------------------------------

struct PlexResponse {
    status: u16,
    body: String,
}

impl std::fmt::Debug for PlexResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "PlexResponse(status={})", self.status)
    }
}

impl std::fmt::Display for PlexResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "PlexResponse(status={})", self.status)
    }
}

fn header_value(value: &str) -> String {
    value.chars().filter(|ch| (' '..='~').contains(ch)).collect()
}

#[derive(Clone)]
struct PlexHttpClient {
    http: HttpClient,
    client_id: String,
}

impl PlexHttpClient {
    fn new(http: HttpClient, client_id: String) -> Self {
        Self { http, client_id }
    }

    fn headers(&self) -> Vec<(String, String)> {
        let platform = "Android";
        vec![
            ("X-Plex-Product".into(), PRODUCT.into()),
            (
                "X-Plex-Version".into(),
                env!("CARGO_PKG_VERSION").chars().take(MAX_HEADER).collect(),
            ),
            ("X-Plex-Client-Identifier".into(), self.client_id.clone()),
            ("X-Plex-Platform".into(), platform.into()),
            ("X-Plex-Device".into(), platform.into()),
            ("X-Plex-Device-Name".into(), format!("{PRODUCT} on {platform}")),
            ("X-Plex-Provides".into(), "player".into()),
        ]
        .into_iter()
        .map(|(name, value)| (name, header_value(&value)))
        .collect()
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute(
        &self,
        method: &str,
        base_url: &str,
        path: &str,
        token: Option<&str>,
        query: &[(String, Option<String>)],
        extra_headers: &[(String, String)],
        range: Option<(u64, u64)>,
        accepted: &[u16],
    ) -> Result<PlexResponse, ServerError> {
        let url = build_url(base_url, path, query).map_err(|_| failure(ServerFailure::NotFound))?;
        let mut headers = vec![("Accept".to_string(), "application/json".to_string())];
        headers.extend(self.headers());
        headers.extend(
            extra_headers
                .iter()
                .map(|(name, value)| (name.clone(), header_value(value))),
        );
        if let Some(token) = token {
            headers.push((TOKEN_HEADER.to_string(), header_value(token)));
        }
        if let Some((start, end)) = range {
            headers.push(("Range".to_string(), format!("bytes={start}-{end}")));
        }
        let response = self
            .http
            .request(method, &url, &headers, None, TIMEOUT)
            .await
            .map_err(|_| failure(ServerFailure::Unreachable))?;
        let response = PlexResponse {
            status: response.status,
            body: if range.is_some() {
                String::new()
            } else {
                response.body
            },
        };
        if (200..300).contains(&response.status) || accepted.contains(&response.status) {
            return Ok(response);
        }
        let failure_kind = match response.status {
            401 => ServerFailure::AuthRequired,
            403 => ServerFailure::Forbidden,
            404 => ServerFailure::NotFound,
            500..=599 => ServerFailure::Unreachable,
            _ => ServerFailure::Failed,
        };
        Err(failure(failure_kind))
    }
}

// ---------------------------------------------------------------------------------------------
// Artwork (`PlexArtwork.kt`)
// ---------------------------------------------------------------------------------------------

pub mod artwork {
    use super::{PHOTO_PATH, TOKEN_HEADER};

    const MARK: &str = "nuvio-plex=";

    pub fn picture(
        address: &str,
        connection_id: &str,
        path: &str,
        width: i32,
        height: i32,
    ) -> Option<String> {
        if path.to_ascii_lowercase().starts_with("http://")
            || path.to_ascii_lowercase().starts_with("https://")
        {
            return Some(path.to_string());
        }
        if !path.starts_with('/') {
            return None;
        }
        let query = vec![
            ("width".to_string(), Some(width.to_string())),
            ("height".to_string(), Some(height.to_string())),
            ("minSize".to_string(), Some("1".into())),
            ("upscale".to_string(), Some("1".into())),
            ("url".to_string(), Some(path.to_string())),
        ];
        let url = super::build_url(address, PHOTO_PATH, &query).ok()?;
        let encoded: String = url::form_urlencoded::byte_serialize(connection_id.as_bytes()).collect();
        Some(format!("{url}#{MARK}{encoded}"))
    }

    pub fn connection_id(url: &str) -> Option<String> {
        let (base, fragment) = url.split_once('#')?;
        let value = fragment.strip_prefix(MARK)?;
        if fragment.contains(['&', '#']) || !url::Url::parse(base).ok()?.path().ends_with(PHOTO_PATH) {
            return None;
        }
        let decoded = url::form_urlencoded::parse(format!("v={value}").as_bytes())
            .next()
            .map(|(_, value)| value.into_owned())?;
        (!decoded.trim().is_empty()).then_some(decoded)
    }

    /// Resolve an unsigned image against the current connection. Only accept
    /// the local artwork paths and sizing parameters emitted by picture().
    pub fn request_url(url: &str, address: &str) -> Option<url::Url> {
        let link = url::Url::parse(url).ok()?;
        if !link.path().ends_with(PHOTO_PATH) {
            return None;
        }
        let mut target = url::Url::parse(address).ok()?;
        target.set_path(&format!("{}{PHOTO_PATH}", target.path().trim_end_matches('/')));
        target.set_query(None);
        target.set_fragment(None);
        let mut picture = false;
        for (name, value) in link.query_pairs() {
            match name.as_ref() {
                "url"
                    if !picture
                        && value.starts_with('/')
                        && !value.starts_with("//")
                        && !value.contains('\\') =>
                {
                    picture = true
                }
                "width" | "height" | "minSize" | "upscale" if value.parse::<u32>().is_ok() => {}
                _ => return None,
            }
            target.query_pairs_mut().append_pair(&name, &value);
        }
        picture.then_some(target)
    }

    pub fn signed(url: &str, address: &str, token: &str) -> Option<String> {
        let mut target = request_url(url, address)?;
        target.query_pairs_mut().append_pair(TOKEN_HEADER, token);
        Some(target.to_string())
    }
}

pub struct PlexArtworkAccess {
    pub address: String,
    pub token: String,
}

impl std::fmt::Debug for PlexArtworkAccess {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "PlexArtworkAccess(address={})", self.address)
    }
}

// ---------------------------------------------------------------------------------------------
// Mapper (`PlexMapper.kt`)
// ---------------------------------------------------------------------------------------------

pub fn plex_kind(kind: &str) -> Option<ServerMediaKind> {
    match kind.trim().to_ascii_lowercase().as_str() {
        "movie" => Some(ServerMediaKind::Movie),
        "show" => Some(ServerMediaKind::Series),
        _ => None,
    }
}

pub fn plex_type_number(kind: ServerMediaKind) -> Option<&'static str> {
    match kind {
        ServerMediaKind::Movie => Some("1"),
        ServerMediaKind::Series => Some("2"),
        _ => None,
    }
}

fn legacy_regex(pattern: &'static str) -> &'static Regex {
    // Patterns are tiny constants; compile once per call through a small cache keyed by pattern.
    static CACHE: OnceLock<Mutex<HashMap<&'static str, &'static Regex>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(regex) = guard.get(pattern) {
        return regex;
    }
    let compiled: &'static Regex = Box::leak(Box::new(Regex::new(pattern).expect("plex regex")));
    guard.insert(pattern, compiled);
    compiled
}

fn leading_digits(value: &str) -> Option<String> {
    legacy_regex(r"^\d+")
        .find(value)
        .map(|mat| mat.as_str().to_string())
}

fn imdb_id(value: &str) -> Option<String> {
    let lower = value.to_ascii_lowercase();
    legacy_regex(r"^tt\d+$").is_match(&lower).then_some(lower)
}

/// `legacyGuidIds` (`PlexMapper.kt`).
pub fn legacy_guid_ids(guid: Option<&str>) -> TrackingExternalIds {
    let input = guid.map(str::trim).unwrap_or("");
    let lowered = input.to_ascii_lowercase();
    let Some(captures) = legacy_regex(r"^com\.plexapp\.agents\.([a-z0-9]+)://([^/?]+)").captures(&lowered)
    else {
        return TrackingExternalIds::default();
    };
    let agent = captures
        .get(1)
        .map(|m| m.as_str().to_string())
        .unwrap_or_default();
    let value = captures
        .get(2)
        .map(|m| m.as_str().to_string())
        .unwrap_or_default();
    match agent.as_str() {
        "imdb" => TrackingExternalIds {
            imdb: imdb_id(&value),
            ..Default::default()
        },
        "themoviedb" | "tmdb" => TrackingExternalIds {
            tmdb: leading_digits(&value).and_then(|digits| digits.parse().ok()),
            ..Default::default()
        },
        "thetvdb" | "tvdb" | "thetvdbdvdorder" => TrackingExternalIds {
            tvdb: leading_digits(&value),
            ..Default::default()
        },
        "hama" => {
            let source = value
                .split_once('-')
                .map(|(source, _)| source.to_ascii_lowercase())
                .unwrap_or_else(|| value.to_ascii_lowercase());
            let id = value.split_once('-').map(|(_, id)| id).unwrap_or("");
            match source.as_str() {
                "anidb" | "anidb2" => TrackingExternalIds {
                    anidb: leading_digits(id).and_then(|digits| digits.parse().ok()),
                    ..Default::default()
                },
                source if source.starts_with("tvdb") => TrackingExternalIds {
                    tvdb: leading_digits(id),
                    ..Default::default()
                },
                "tmdb" => TrackingExternalIds {
                    tmdb: leading_digits(id).and_then(|digits| digits.parse().ok()),
                    ..Default::default()
                },
                "imdb" => TrackingExternalIds {
                    imdb: imdb_id(id),
                    ..Default::default()
                },
                _ => TrackingExternalIds::default(),
            }
        }
        _ => TrackingExternalIds::default(),
    }
}

impl MetadataWire {
    fn external_ids(&self) -> TrackingExternalIds {
        fn id(guids: &[TagWire], scheme: &str) -> Option<String> {
            guids.iter().find_map(|guid| {
                let value = guid.id.as_deref()?;
                let prefix = format!("{scheme}://");
                value
                    .to_ascii_lowercase()
                    .starts_with(&prefix)
                    .then(|| {
                        value
                            .split_once("://")
                            .map(|(_, rest)| rest.trim().to_string())
                            .filter(|rest| !rest.is_empty())
                    })
                    .flatten()
            })
        }
        let from_list = TrackingExternalIds {
            imdb: id(&self.guids, "imdb").and_then(|value| imdb_id(&value)),
            tmdb: id(&self.guids, "tmdb")
                .and_then(|value| leading_digits(&value))
                .and_then(|digits| digits.parse().ok()),
            tvdb: id(&self.guids, "tvdb").and_then(|value| leading_digits(&value)),
            ..Default::default()
        };
        from_list.merge_missing(&legacy_guid_ids(self.guid.as_deref()))
    }

    fn logo(&self) -> Option<&str> {
        self.images
            .iter()
            .find(|image| image.kind == "clearLogo")
            .map(|image| image.url.as_str())
    }

    fn rating(&self) -> Option<String> {
        self.audience_rating
            .or(self.rating)
            .map(|rating| format!("{:.1}", (rating * 10.0).round() / 10.0))
    }
}

fn audio_codec_label(codec: &str) -> String {
    match codec.to_ascii_lowercase().as_str() {
        "dca" => "DTS".into(),
        "dca-ma" => "DTS-HD MA".into(),
        "truehd" => "TrueHD".into(),
        "eac3" => "E-AC-3".into(),
        "ac3" => "AC-3".into(),
        _ => codec.to_ascii_uppercase(),
    }
}

fn channel_label(channels: i32) -> String {
    match channels {
        1 => "1.0".into(),
        2 => "2.0".into(),
        6 => "5.1".into(),
        8 => "7.1".into(),
        other => format!("{other}ch"),
    }
}

/// The version's facts for the stream formatter.
fn media_facts(media: &MediaWire, part: &PartWire) -> ServerMediaFacts {
    let mut labels = Vec::new();
    for stream in part
        .streams
        .iter()
        .filter(|stream| stream.stream_type == STREAM_VIDEO || stream.stream_type == STREAM_AUDIO)
    {
        // A track's title is its owner's free text; Plex also puts it in front of
        // extendedDisplayTitle.
        let without_title = |display: &Option<String>| {
            ServerMediaFacts::without_title(display.as_deref(), stream.title.as_deref())
        };
        labels.extend(
            [
                without_title(&stream.display_title),
                without_title(&stream.extended_display_title),
                stream.language_code.clone(),
                stream
                    .codec
                    .as_deref()
                    .filter(|_| stream.stream_type == STREAM_AUDIO)
                    .map(audio_codec_label),
            ]
            .into_iter()
            .flatten(),
        );
    }
    labels.extend(media.audio_codec.as_deref().map(audio_codec_label));
    labels.extend(media.audio_channels.map(channel_label));
    ServerMediaFacts {
        resolution: media
            .video_resolution
            .as_deref()
            .and_then(ServerMediaFacts::lines_of),
        video_codec: ServerMediaFacts::codec_label(media.video_codec.as_deref()),
        labels,
        bitrate_kbps: media.bitrate.filter(|bitrate| *bitrate > 0),
    }
}

impl MediaWire {
    fn label(&self) -> String {
        if let Some(resolution) = self
            .video_resolution
            .as_deref()
            .filter(|value| !value.trim().is_empty())
        {
            let upper = resolution.to_ascii_uppercase();
            if upper.chars().all(|ch| ch.is_ascii_digit()) {
                return format!("{upper}p");
            }
            return upper;
        }
        if let Some(container) = self.container.as_deref().filter(|value| !value.trim().is_empty()) {
            return container.to_ascii_uppercase();
        }
        "Plex".into()
    }
}

struct PlexMapper {
    address: String,
    connection_id: String,
}

impl PlexMapper {
    fn new(address: &str, connection_id: &str) -> Self {
        Self {
            address: address.to_string(),
            connection_id: connection_id.to_string(),
        }
    }

    fn reference(&self, rating_key: &str) -> String {
        super::models::ServerItemRef {
            connection_id: self.connection_id.clone(),
            item_id: rating_key.to_string(),
        }
        .encode()
    }

    fn artwork(&self, path: Option<&str>, width: i32, height: i32) -> Option<String> {
        let value = path?.trim();
        if value.is_empty() {
            return None;
        }
        artwork::picture(&self.address, &self.connection_id, value, width, height)
    }

    fn preview(&self, item: &MetadataWire) -> Option<MetaPreview> {
        let kind = plex_kind(&item.kind)?;
        if item.rating_key.trim().is_empty() {
            return None;
        }
        Some(MetaPreview {
            id: self.reference(&item.rating_key),
            kind: kind.content_type().to_string(),
            name: item.title.clone(),
            poster: self.artwork(item.thumb.as_deref(), 400, 600),
            banner: self.artwork(item.art.as_deref(), 1920, 1080),
            logo: self.artwork(item.logo(), 800, 310),
            poster_shape: PosterShape::Poster,
            description: item.summary.clone(),
            release_info: item.year.map(|year| year.to_string()),
            raw_release_date: item
                .originally_available_at
                .as_deref()
                .map(|date| date.chars().take(10).collect()),
            imdb_rating: item.rating(),
            genres: item.genres.iter().filter_map(|tag| tag.tag.clone()).collect(),
            ..MetaPreview::default()
        })
    }

    fn title(&self, item: &MetadataWire) -> Option<ServerTitle> {
        self.preview(item).map(|preview| ServerTitle {
            preview,
            external_ids: item.external_ids(),
        })
    }

    fn resume_title(&self, item: &MetadataWire) -> Option<ServerTitle> {
        if item.kind != "episode" {
            return self.title(item);
        }
        let show_key = item
            .grandparent_rating_key
            .as_deref()
            .filter(|key| !key.trim().is_empty())?;
        let preview = MetaPreview {
            id: self.reference(show_key),
            kind: ServerMediaKind::Series.content_type().to_string(),
            name: item
                .grandparent_title
                .clone()
                .unwrap_or_else(|| item.title.clone()),
            poster: self.artwork(
                item.grandparent_thumb.as_deref().or(item.thumb.as_deref()),
                400,
                600,
            ),
            banner: self.artwork(
                item.grandparent_art.as_deref().or(item.art.as_deref()),
                1920,
                1080,
            ),
            poster_shape: PosterShape::Poster,
            description: item.summary.clone(),
            ..MetaPreview::default()
        };
        Some(ServerTitle {
            preview,
            external_ids: TrackingExternalIds::default(),
        })
    }

    fn details(&self, item: &MetadataWire, episodes: &[MetadataWire]) -> MetaDetails {
        let kind = plex_kind(&item.kind).unwrap_or(ServerMediaKind::Movie);
        MetaDetails {
            id: self.reference(&item.rating_key),
            kind: kind.content_type().to_string(),
            name: item.title.clone(),
            imdb_id: item.external_ids().imdb,
            poster: self.artwork(item.thumb.as_deref(), 400, 600),
            background: self.artwork(item.art.as_deref(), 1920, 1080),
            logo: self.artwork(item.logo(), 800, 310),
            description: item.summary.clone(),
            release_info: item.year.map(|year| year.to_string()),
            imdb_rating: item.rating(),
            age_rating: item.content_rating.clone(),
            runtime: item
                .duration
                .filter(|duration| *duration > 0)
                .map(|duration| format!("{} min", (duration / 60_000).max(1))),
            genres: item.genres.iter().filter_map(|tag| tag.tag.clone()).collect(),
            director: item.directors.iter().filter_map(|tag| tag.tag.clone()).collect(),
            writer: item.writers.iter().filter_map(|tag| tag.tag.clone()).collect(),
            cast: item
                .roles
                .iter()
                .filter(|role| !role.tag.trim().is_empty())
                .map(|role| MetaPerson {
                    name: role.tag.clone(),
                    role: role.role.clone(),
                    photo: role.thumb.clone().filter(|thumb| thumb.starts_with("http")),
                    tmdb_id: None,
                })
                .collect(),
            country: item.countries.first().and_then(|tag| tag.tag.clone()),
            videos: episodes
                .iter()
                .filter_map(|episode| self.video(episode))
                .collect(),
            ..MetaDetails::default()
        }
    }

    fn video(&self, episode: &MetadataWire) -> Option<MetaVideo> {
        if episode.rating_key.trim().is_empty() {
            return None;
        }
        Some(MetaVideo {
            id: self.reference(&episode.rating_key),
            title: episode.title.clone(),
            released: episode.originally_available_at.clone(),
            thumbnail: self.artwork(episode.thumb.as_deref(), 640, 360),
            season: episode.parent_index,
            episode: episode.index,
            overview: episode.summary.clone(),
            runtime: episode
                .duration
                .filter(|duration| *duration > 0)
                .map(|duration| (duration / 60_000).max(1) as i32),
            ..MetaVideo::default()
        })
    }

    fn user_state(&self, item: &MetadataWire) -> ServerUserState {
        let duration = item
            .duration
            .or_else(|| item.media.first().and_then(|media| media.duration))
            .unwrap_or(0);
        let position = item.view_offset.unwrap_or(0).max(0);
        let is_episode = item.kind == "episode";
        ServerUserState {
            video_id: self.reference(&item.rating_key),
            position_ms: position,
            duration_ms: duration.max(0),
            played: item.view_count.unwrap_or(0) > 0 && position == 0,
            last_played_epoch_ms: item
                .last_viewed_at
                .filter(|value| *value > 0)
                .map(|value| value * 1000),
            season: item.parent_index.filter(|_| is_episode),
            episode: item.index.filter(|_| is_episode),
            title: Some(item.title.clone()),
        }
    }

    fn candidates(&self, item: &MetadataWire) -> Vec<ServerCandidate> {
        let reference = super::models::ServerItemRef {
            connection_id: self.connection_id.clone(),
            item_id: item.rating_key.clone(),
        };
        let several = item.media.len() > 1;
        item.media
            .iter()
            .filter_map(|media| {
                let part = media.parts.first()?;
                let version = media
                    .title
                    .as_deref()
                    .filter(|value| !value.trim().is_empty())
                    .or_else(|| {
                        item.edition_title
                            .as_deref()
                            .filter(|value| !value.trim().is_empty())
                    });
                let title = version
                    .filter(|_| several)
                    .map(str::to_string)
                    .unwrap_or_else(|| media.label());
                let video = part
                    .streams
                    .iter()
                    .find(|stream| stream.stream_type == STREAM_VIDEO)
                    .and_then(|stream| {
                        stream
                            .display_title
                            .as_deref()
                            .filter(|value| !value.trim().is_empty())
                            .map(str::to_string)
                    })
                    .or_else(|| media.video_codec.as_deref().map(str::to_ascii_uppercase));
                let audio = media.audio_codec.as_deref().map(audio_codec_label).map(|codec| {
                    media
                        .audio_channels
                        .map(|channels| format!("{codec} {}", channel_label(channels)))
                        .unwrap_or(codec)
                });
                let container = media.container.as_deref().map(|container| {
                    let upper = container.to_ascii_uppercase();
                    if upper == "MATROSKA" {
                        "MKV".to_string()
                    } else {
                        upper
                    }
                });
                let description = [video, audio, container]
                    .into_iter()
                    .flatten()
                    .filter(|part| !part.is_empty())
                    .collect::<Vec<_>>()
                    .join(" • ");
                let filename = part.file.as_deref().map(|file| {
                    let slash = file.rsplit('/').next().unwrap_or(file);
                    slash.rsplit('\\').next().unwrap_or(slash).to_string()
                });
                Some(ServerCandidate {
                    target: ServerPlaybackTarget {
                        item: reference.clone(),
                        media_source_id: Some(part.id.to_string()),
                    },
                    title,
                    description: (!description.trim().is_empty()).then_some(description),
                    filename,
                    size_bytes: part.size.filter(|size| *size > 0),
                    media: media_facts(media, part),
                })
            })
            .collect()
    }

    fn index_entry(&self, item: &MetadataWire) -> ServerIndexEntry {
        ServerIndexEntry {
            item_id: item.rating_key.clone(),
            ids: item.external_ids(),
            year: item.year,
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Provider (`PlexProvider.kt`)
// ---------------------------------------------------------------------------------------------

#[derive(Clone)]
struct Cached<T> {
    at_ms: i64,
    value: T,
}

#[derive(Clone)]
struct PlexPlay {
    rating_key: String,
    key: String,
    duration_ms: i64,
    transcoded: bool,
    prepared_at_ms: i64,
    playing: bool,
}

pub struct PlexProvider {
    client: PlexHttpClient,
    pub account: PlexAccountClient,
    now: Arc<dyn Fn() -> i64 + Send + Sync>,
    lock: Mutex<PlexState>,
}

#[derive(Default)]
struct PlexState {
    plays: HashMap<String, PlexPlay>,
    items: HashMap<String, Cached<MetadataWire>>,
    leaves: HashMap<String, Cached<Vec<MetadataWire>>>,
}

impl PlexProvider {
    pub fn new(http: HttpClient, client_id: String) -> Self {
        Self::with_now(http, client_id, now_ms)
    }

    pub fn with_now(
        http: HttpClient,
        client_id: String,
        now: impl Fn() -> i64 + Send + Sync + 'static,
    ) -> Self {
        let account_client =
            AccountPlexClient::new(http.clone(), client_id.clone(), env!("CARGO_PKG_VERSION"));
        Self {
            client: PlexHttpClient::new(http, client_id),
            account: PlexAccountClient::new(account_client),
            now: Arc::new(now),
            lock: Mutex::new(PlexState::default()),
        }
    }

    fn now_ms(&self) -> i64 {
        (self.now)()
    }

    /// `PlexProvider.machineId`.
    pub async fn machine_id(&self, address: &str) -> Option<String> {
        self.account.machine_id(address).await
    }

    /// `PlexProvider.reach`.
    pub async fn reach(&self, server: &PlexServer) -> PlexServer {
        self.account.reach(server).await
    }

    /// `PlexProvider.signIn` (pure connection conversion; sign-in state lives in the shell).
    pub fn sign_in(&self, server: &PlexServer, user: &PlexAccount) -> Result<ServerSignIn, ServerError> {
        let address = server
            .address
            .clone()
            .ok_or_else(|| failure(ServerFailure::Unreachable))?;
        Ok(ServerSignIn {
            address,
            server_name: server.name.clone(),
            server_id: server.machine_id.clone(),
            user_id: user.id.clone(),
            user_name: user.name.clone(),
            token: server.access_token.clone(),
        })
    }

    /// `PlexProvider.serverFor`.
    pub async fn server_for(
        &self,
        user: &PlexAccount,
        owner: &PlexAccount,
        server: &PlexServer,
    ) -> Result<PlexServer, ServerError> {
        self.account
            .server_for(user, owner, server)
            .await
            .map_err(failure)
    }

    fn mapper(&self, session: &ServerSession) -> PlexMapper {
        PlexMapper::new(&session.connection.address, &session.connection.id)
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute(
        &self,
        session: &ServerSession,
        method: &str,
        path: &str,
        query: &[(String, Option<String>)],
        extra_headers: &[(String, String)],
        range: Option<(u64, u64)>,
        accepted: &[u16],
    ) -> Result<PlexResponse, ServerError> {
        self.client
            .execute(
                method,
                &session.connection.address,
                path,
                Some(&session.token),
                query,
                extra_headers,
                range,
                accepted,
            )
            .await
    }

    async fn get(
        &self,
        session: &ServerSession,
        path: &str,
        query: &[(String, Option<String>)],
        decode: bool,
    ) -> Result<MediaContainerWire, ServerError> {
        let reply = self.execute(session, "GET", path, query, &[], None, &[]).await?;
        if !decode {
            return Ok(MediaContainerWire::default());
        }
        self.decode(&reply.body)
            .ok_or_else(|| failure(ServerFailure::Failed))
    }

    fn decode(&self, body: &str) -> Option<MediaContainerWire> {
        serde_json::from_str::<ContainerReply>(body)
            .ok()
            .map(|reply| reply.container)
    }

    fn section_path(library: &ServerLibrary) -> String {
        format!("{SECTIONS_PATH}/{}/all", path_segment(&library.id))
    }

    fn section_query(library: &ServerLibrary) -> Vec<(String, Option<String>)> {
        vec![
            ("type".into(), plex_type_number(library.kind).map(str::to_string)),
            ("includeGuids".into(), Some("1".into())),
        ]
    }

    fn page_query(start: i64, size: i64) -> Vec<(String, Option<String>)> {
        vec![
            ("X-Plex-Container-Start".into(), Some(start.max(0).to_string())),
            ("X-Plex-Container-Size".into(), Some(size.max(1).to_string())),
        ]
    }

    fn query(items: &[(&str, Option<String>)]) -> Vec<(String, Option<String>)> {
        items
            .iter()
            .map(|(key, value)| ((*key).to_string(), value.clone()))
            .collect()
    }

    async fn item(
        &self,
        session: &ServerSession,
        rating_key: &str,
        fresh: bool,
    ) -> Result<MetadataWire, ServerError> {
        let key = format!("{}|{rating_key}", session.connection.id);
        if !fresh {
            let cached = {
                let state = self.lock.lock().unwrap_or_else(|e| e.into_inner());
                state
                    .items
                    .get(&key)
                    .filter(|cached| self.now_ms() - cached.at_ms < ITEM_TTL_MS)
                    .map(|cached| cached.value.clone())
            };
            if let Some(item) = cached {
                return Ok(item);
            }
        }
        let container = self
            .get(
                session,
                &format!("{METADATA_PATH}/{}", path_segment(rating_key)),
                &Self::query(&[
                    ("includeGuids", Some("1".into())),
                    ("includeExtras", Some("0".into())),
                ]),
                true,
            )
            .await?;
        let item = container
            .metadata
            .into_iter()
            .next()
            .ok_or_else(|| failure(ServerFailure::NotFound))?;
        {
            let mut state = self.lock.lock().unwrap_or_else(|e| e.into_inner());
            if state.items.len() >= MAX_CACHED {
                state.items.clear();
            }
            state.items.insert(
                key,
                Cached {
                    at_ms: self.now_ms(),
                    value: item.clone(),
                },
            );
        }
        Ok(item)
    }

    async fn all_leaves(
        &self,
        session: &ServerSession,
        show_key: &str,
        fresh: bool,
    ) -> Result<Vec<MetadataWire>, ServerError> {
        let key = format!("{}|{show_key}", session.connection.id);
        if !fresh {
            let cached = {
                let state = self.lock.lock().unwrap_or_else(|e| e.into_inner());
                state
                    .leaves
                    .get(&key)
                    .filter(|cached| self.now_ms() - cached.at_ms < LEAVES_TTL_MS)
                    .map(|cached| cached.value.clone())
            };
            if let Some(leaves) = cached {
                return Ok(leaves);
            }
        }
        let container = self
            .get(
                session,
                &format!("{METADATA_PATH}/{}/allLeaves", path_segment(show_key)),
                &Self::query(&[
                    ("excludeElements", Some(LEAVES_EXCLUDED.into())),
                    ("excludeFields", Some("tagline".into())),
                ]),
                true,
            )
            .await?;
        let episodes: Vec<MetadataWire> = container
            .metadata
            .into_iter()
            .filter(|item| !item.rating_key.trim().is_empty())
            .collect();
        {
            let mut state = self.lock.lock().unwrap_or_else(|e| e.into_inner());
            if state.leaves.len() >= MAX_CACHED {
                state.leaves.clear();
            }
            state.leaves.insert(
                key,
                Cached {
                    at_ms: self.now_ms(),
                    value: episodes.clone(),
                },
            );
        }
        Ok(episodes)
    }

    fn forget(&self, session: &ServerSession) {
        let prefix = format!("{}|", session.connection.id);
        let mut state = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        state.items.retain(|key, _| !key.starts_with(&prefix));
        state.leaves.retain(|key, _| !key.starts_with(&prefix));
    }

    fn can_direct_play(media: &MediaWire, capabilities: ServerPlayerCapabilities) -> bool {
        if capabilities.direct_play_all {
            return true;
        }
        fn fits(value: Option<&str>, supported: impl Fn(&str) -> bool) -> bool {
            match value.map(str::trim).filter(|value| !value.is_empty()) {
                None => true,
                Some(value) => value
                    .split(',')
                    .all(|part| supported(&part.trim().to_ascii_lowercase())),
            }
        }
        fits(media.container.as_deref(), |value| {
            direct_containers().contains(&value)
        }) && fits(media.video_codec.as_deref(), |value| {
            direct_video_codecs().contains(&value)
        }) && fits(media.audio_codec.as_deref(), |value| {
            direct_audio_codecs().contains(&value)
        })
    }

    async fn check_readable(&self, session: &ServerSession, path: &str) -> Result<(), ServerError> {
        match self
            .execute(session, "GET", path, &[], &[], Some((0, 0)), &[])
            .await
        {
            Ok(_) => Ok(()),
            Err(error) if error.failure() == ServerFailure::Forbidden => {
                Err(failure(ServerFailure::RemotePlaybackBlocked))
            }
            Err(error) => Err(error),
        }
    }

    async fn decide(
        &self,
        session: &ServerSession,
        query: &[(String, Option<String>)],
    ) -> Result<MediaContainerWire, ServerError> {
        let reply = match self
            .execute(
                session,
                "GET",
                TRANSCODE_DECISION_PATH,
                query,
                &[(PROFILE_EXTRA_HEADER.into(), PROFILE_EXTRA.into())],
                None,
                &[],
            )
            .await
        {
            Ok(reply) => reply,
            Err(error) if error.failure() == ServerFailure::Forbidden => {
                return Err(failure(ServerFailure::RemotePlaybackBlocked));
            }
            Err(error) => return Err(error),
        };
        let container = self.decode(&reply.body).unwrap_or_default();
        if container.general_decision_code.unwrap_or(0) >= DECISION_FAILED_FROM {
            return Err(failure(ServerFailure::Unsupported));
        }
        Ok(container)
    }

    fn transcode_query(
        item: &MetadataWire,
        media_index: usize,
        play_session: &str,
        burn_subtitles: bool,
    ) -> Vec<(String, Option<String>)> {
        let key = if item.key.trim().is_empty() {
            format!("{METADATA_PATH}/{}", item.rating_key)
        } else {
            item.key.clone()
        };
        vec![
            ("path".into(), Some(key)),
            ("mediaIndex".into(), Some(media_index.to_string())),
            ("partIndex".into(), Some("0".into())),
            ("protocol".into(), Some("hls".into())),
            ("fastSeek".into(), Some("1".into())),
            ("directPlay".into(), Some("0".into())),
            ("directStream".into(), Some("1".into())),
            ("directStreamAudio".into(), Some("1".into())),
            ("subtitleSize".into(), Some("100".into())),
            ("audioBoost".into(), Some("100".into())),
            (
                "subtitles".into(),
                Some(if burn_subtitles { "burn" } else { "none" }.into()),
            ),
            ("session".into(), Some(play_session.to_string())),
            (SESSION_HEADER.into(), Some(play_session.to_string())),
            ("copyts".into(), Some("1".into())),
            ("hasMDE".into(), Some("1".into())),
        ]
    }

    async fn choose_streams(
        &self,
        session: &ServerSession,
        part_id: i64,
        audio: Option<i32>,
        subtitle: Option<i32>,
    ) -> Result<(), ServerError> {
        self.execute(
            session,
            "PUT",
            &format!("{PARTS_PATH}/{part_id}"),
            &Self::query(&[
                ("audioStreamID", audio.map(|value| value.to_string())),
                ("subtitleStreamID", subtitle.map(|value| value.to_string())),
                ("allParts", Some("1".into())),
            ]),
            &[],
            None,
            &[],
        )
        .await?;
        Ok(())
    }

    fn external_subtitles(&self, session: &ServerSession, part: &PartWire) -> Vec<StreamSubtitle> {
        part.streams
            .iter()
            .filter(|stream| {
                stream.stream_type == STREAM_SUBTITLE
                    && stream.key.as_deref().is_some_and(|key| key.starts_with('/'))
                    && stream
                        .codec
                        .as_deref()
                        .is_some_and(|codec| text_subtitles().contains(&codec.to_ascii_lowercase().as_str()))
            })
            .filter_map(|stream| {
                let key = stream.key.as_deref()?;
                let url = build_url(&session.connection.address, key, &[]).ok()?;
                let language = stream
                    .language_code
                    .clone()
                    .filter(|language| !language.trim().is_empty())
                    .unwrap_or_else(|| "und".into());
                let mut headers = BTreeMap::new();
                headers.insert(TOKEN_HEADER.to_string(), session.token.clone());
                Some(StreamSubtitle {
                    url,
                    language,
                    name: Some(stream.label()),
                    headers: Some(headers),
                })
            })
            .collect()
    }

    fn new_play_session() -> String {
        uuid::Uuid::new_v4().simple().to_string()
    }
}

impl ServerProvider for PlexProvider {
    fn download<'a>(
        &'a self,
        session: &'a ServerSession,
        target: ServerPlaybackTarget,
    ) -> BoxFuture<'a, Result<ServerDownload, ServerError>> {
        Box::pin(async move {
            let item = self.item(session, &target.item.item_id, true).await?;
            let part = item
                .media
                .iter()
                .flat_map(|media| media.parts.iter())
                .find(|part| target.media_source_id.as_deref() == Some(part.id.to_string().as_str()))
                .or_else(|| item.media.first().and_then(|media| media.parts.first()))
                .ok_or_else(|| failure(ServerFailure::NotFound))?;
            let path = if part.key.starts_with('/') {
                part.key.clone()
            } else {
                format!("{PARTS_PATH}/{}/file", part.id)
            };
            let url = build_url(
                &session.connection.address,
                &path,
                &[("download".into(), Some("1".into()))],
            )?;
            let mut headers: std::collections::BTreeMap<String, String> =
                self.client.headers().into_iter().collect();
            headers.insert(TOKEN_HEADER.to_string(), session.token.clone());
            Ok(ServerDownload {
                url,
                headers,
                subtitles: self.external_subtitles(session, part),
            })
        })
    }

    fn id(&self) -> &'static str {
        "plex"
    }

    fn display_name(&self) -> &'static str {
        "Plex"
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
        ""
    }

    fn libraries<'a>(
        &'a self,
        session: &'a ServerSession,
    ) -> BoxFuture<'a, Result<Vec<ServerLibrary>, ServerError>> {
        Box::pin(async move {
            let reply = self.get(session, SECTIONS_PATH, &[], true).await?;
            Ok(reply
                .directories
                .into_iter()
                .filter_map(|section| {
                    let kind = plex_kind(&section.kind)?;
                    if section.key.trim().is_empty() {
                        return None;
                    }
                    Some(ServerLibrary {
                        id: section.key.clone(),
                        name: if section.title.trim().is_empty() {
                            section.key
                        } else {
                            section.title
                        },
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
            let mut query = Self::section_query(library);
            query.extend(Self::page_query(start as i64, limit as i64));
            query.push(("sort".into(), Some("addedAt:desc".into())));
            let reply = self
                .get(session, &Self::section_path(library), &query, true)
                .await?;
            let mapper = self.mapper(session);
            Ok(ServerPage {
                items: reply
                    .metadata
                    .iter()
                    .filter_map(|item| mapper.title(item))
                    .collect(),
                total_count: reply.total_size,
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
            let matching: Vec<&ServerLibrary> =
                libraries.iter().filter(|library| library.holds(kind)).collect();
            let futures = matching.iter().map(|library| {
                let mut items = Self::section_query(library);
                items.extend(Self::page_query(0, limit as i64));
                items.push(("title".into(), Some(query.trim().to_string())));
                let path = Self::section_path(library);
                async move { self.get(session, &path, &items, true).await }
            });
            let results = futures::future::join_all(futures).await;
            let mut all = Vec::new();
            for result in results {
                all.extend(result?.metadata);
            }
            let mapper = self.mapper(session);
            let mut seen = std::collections::HashSet::new();
            Ok(all
                .iter()
                .filter_map(|item| mapper.title(item))
                .filter(|title| seen.insert(title.preview.id.clone()))
                .take(limit)
                .collect())
        })
    }

    fn details<'a>(
        &'a self,
        session: &'a ServerSession,
        item_id: &'a str,
    ) -> BoxFuture<'a, Result<ServerItemDetails, ServerError>> {
        Box::pin(async move {
            let item = self.item(session, item_id, true).await?;
            let mapper = self.mapper(session);
            let episodes = if item.kind == "show" {
                self.all_leaves(session, item_id, true).await?
            } else {
                Vec::new()
            };
            let states = if item.kind == "show" {
                episodes.clone()
            } else {
                vec![item.clone()]
            };
            Ok(ServerItemDetails {
                meta: mapper.details(&item, &episodes),
                external_ids: item.external_ids(),
                user_states: states.iter().map(|entry| mapper.user_state(entry)).collect(),
            })
        })
    }

    fn resume_items<'a>(
        &'a self,
        session: &'a ServerSession,
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<ServerTitle>, ServerError>> {
        Box::pin(async move {
            let mut query = Self::page_query(0, (limit * 2) as i64);
            query.push(("includeGuids".into(), Some("1".into())));
            let reply = match self.get(session, CONTINUE_WATCHING_PATH, &query, true).await {
                Ok(reply) => reply,
                Err(error) if error.failure() == ServerFailure::NotFound => {
                    self.get(session, ON_DECK_PATH, &query, true).await?
                }
                Err(error) => return Err(error),
            };
            let sections: std::collections::HashSet<String> = session
                .connection
                .selected_libraries()
                .into_iter()
                .map(|library| library.id)
                .collect();
            let mapper = self.mapper(session);
            let mut metadata = reply.metadata;
            if metadata.is_empty() {
                metadata = reply.hubs.into_iter().flat_map(|hub| hub.metadata).collect();
            }
            let mut seen = std::collections::HashSet::new();
            Ok(metadata
                .iter()
                .filter(|item| item.view_offset.unwrap_or(0) > 0)
                .filter(|item| {
                    item.library_section_id
                        .is_none_or(|section| sections.contains(&section.to_string()))
                })
                .filter_map(|item| mapper.resume_title(item))
                .filter(|title| seen.insert(title.preview.id.clone()))
                .take(limit)
                .collect())
        })
    }

    fn set_played<'a>(
        &'a self,
        session: &'a ServerSession,
        item_id: &'a str,
        played: bool,
    ) -> BoxFuture<'a, Result<(), ServerError>> {
        Box::pin(async move {
            self.get(
                session,
                if played { SCROBBLE_PATH } else { UNSCROBBLE_PATH },
                &Self::query(&[
                    ("key", Some(item_id.to_string())),
                    ("identifier", Some(LIBRARY_IDENTIFIER.into())),
                ]),
                false,
            )
            .await?;
            self.forget(session);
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
            let mut query = Self::section_query(library);
            query.extend(Self::page_query(start as i64, limit as i64));
            query.push(("sort".into(), Some("titleSort".into())));
            let reply = self
                .get(session, &Self::section_path(library), &query, true)
                .await?;
            let mapper = self.mapper(session);
            Ok(ServerPage {
                items: reply
                    .metadata
                    .iter()
                    .map(|item| mapper.index_entry(item))
                    .collect(),
                total_count: reply.total_size,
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
            let mut names: Vec<String> = [query.name.clone(), query.original_name.clone()]
                .into_iter()
                .flatten()
                .map(|name| name.trim().to_string())
                .filter(|name| !name.is_empty())
                .collect();
            names.dedup();
            if names.is_empty() {
                return Ok(None);
            }
            let mapper = self.mapper(session);
            let mut found: Vec<ServerIndexEntry> = Vec::new();
            let years: Vec<Option<String>> = vec![query.year.map(|year| year.to_string()), None];
            for name in names {
                for year in &years {
                    let mut items = Self::section_query(library);
                    items.extend(Self::page_query(0, TITLE_LOOKUP_LIMIT as i64));
                    items.push(("title".into(), Some(name.clone())));
                    items.push(("year".into(), year.clone()));
                    let reply = self
                        .get(session, &Self::section_path(library), &items, true)
                        .await?;
                    found.extend(
                        reply
                            .metadata
                            .iter()
                            .filter(|item| plex_kind(&item.kind) == Some(library.kind))
                            .map(|item| mapper.index_entry(item)),
                    );
                    let mut distinct: Vec<ServerIndexEntry> = Vec::new();
                    for entry in &found {
                        if !distinct.iter().any(|existing| existing.item_id == entry.item_id) {
                            distinct.push(entry.clone());
                        }
                    }
                    if !verified_title_matches(&distinct, &query).is_empty() {
                        return Ok(Some(distinct));
                    }
                }
            }
            let mut distinct: Vec<ServerIndexEntry> = Vec::new();
            for entry in found {
                if !distinct.iter().any(|existing| existing.item_id == entry.item_id) {
                    distinct.push(entry);
                }
            }
            Ok(Some(distinct))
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
            let leaves = self.all_leaves(session, series_item_id, false).await?;
            let matches: Vec<&MetadataWire> = leaves
                .iter()
                .filter(|item| item.parent_index == Some(season) && item.index == Some(episode))
                .collect();
            Ok((matches.len() == 1).then(|| ServerEpisode {
                item_id: matches[0].rating_key.clone(),
                premiere_date: matches[0].originally_available_at.clone(),
            }))
        })
    }

    fn candidates<'a>(
        &'a self,
        session: &'a ServerSession,
        item_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<ServerCandidate>, ServerError>> {
        Box::pin(async move {
            let item = self.item(session, item_id, false).await?;
            Ok(self.mapper(session).candidates(&item))
        })
    }

    fn prepare_playback<'a>(
        &'a self,
        session: &'a ServerSession,
        request: ServerPlaybackRequest,
    ) -> BoxFuture<'a, Result<ServerPlaybackSession, ServerError>> {
        Box::pin(async move {
            let rating_key = request.target.item.item_id.clone();
            let item = self.item(session, &rating_key, true).await?;
            // Candidates expose only the first file of each edition. A
            // stale selected edition must not silently open another file.
            let media_index = match request.target.media_source_id.as_deref() {
                Some(selected) => item
                    .media
                    .iter()
                    .position(|media| {
                        media
                            .parts
                            .first()
                            .is_some_and(|part| part.id.to_string() == selected)
                    })
                    .ok_or_else(|| failure(ServerFailure::NotFound))?,
                None => 0,
            };
            let media = item
                .media
                .get(media_index)
                .cloned()
                .ok_or_else(|| failure(ServerFailure::NotFound))?;
            let part = media
                .parts
                .first()
                .cloned()
                .ok_or_else(|| failure(ServerFailure::NotFound))?;
            if request.audio_stream_index.is_some() || request.subtitle_stream_index.is_some() {
                self.choose_streams(
                    session,
                    part.id,
                    request.audio_stream_index,
                    request.subtitle_stream_index,
                )
                .await?;
            }
            let play_session = Self::new_play_session();
            let mut headers: BTreeMap<String, String> = self.client.headers().into_iter().collect();
            headers.insert(TOKEN_HEADER.into(), session.token.clone());
            headers.insert(SESSION_HEADER.into(), play_session.clone());
            let audio_tracks: Vec<ServerTrack> = part
                .streams
                .iter()
                .filter(|stream| stream.stream_type == STREAM_AUDIO)
                .map(|stream| ServerTrack {
                    index: stream.id as i32,
                    label: stream.label(),
                    language: stream.language_code.clone(),
                    selected: request
                        .audio_stream_index
                        .map(|index| i64::from(index) == stream.id)
                        .unwrap_or(stream.selected),
                })
                .collect();
            let target = ServerPlaybackTarget {
                item: request.target.item.clone(),
                media_source_id: Some(part.id.to_string()),
            };
            let playback = if request.capabilities.allow_direct_play
                && Self::can_direct_play(&media, request.capabilities)
            {
                let path = if part.key.starts_with('/') {
                    part.key.clone()
                } else {
                    format!("{PARTS_PATH}/{}/file", part.id)
                };
                self.check_readable(session, &path).await?;
                let url = build_url(
                    &session.connection.address,
                    &path,
                    &Self::query(&[(SESSION_HEADER, Some(play_session.clone()))]),
                )?;
                ServerPlaybackSession {
                    target,
                    media_source_id: part.id.to_string(),
                    url,
                    headers,
                    subtitles: self.external_subtitles(session, &part),
                    play_session_id: Some(play_session.clone()),
                    play_method: ServerPlayMethod::DirectPlay,
                    audio_tracks,
                    burn_in_subtitles: Vec::new(),
                    transcode_reasons: Vec::new(),
                }
            } else {
                let query = Self::transcode_query(
                    &item,
                    media_index,
                    &play_session,
                    request.subtitle_stream_index.is_some(),
                );
                let decision = self.decide(session, &query).await?;
                let decided: Vec<StreamWire> = decision
                    .metadata
                    .first()
                    .and_then(|metadata| metadata.media.first())
                    .and_then(|media| media.parts.first())
                    .map(|part| part.streams.clone())
                    .unwrap_or_default();
                let video: Vec<&StreamWire> = decided
                    .iter()
                    .filter(|stream| stream.stream_type == STREAM_VIDEO)
                    .collect();
                let method = if !video.is_empty()
                    && video
                        .iter()
                        .all(|stream| stream.decision.as_deref() == Some("copy"))
                {
                    ServerPlayMethod::DirectStream
                } else {
                    ServerPlayMethod::Transcode
                };
                let url = build_url(&session.connection.address, TRANSCODE_START_PATH, &query)?;
                let mut transcode_headers = headers.clone();
                transcode_headers.insert(PROFILE_EXTRA_HEADER.into(), PROFILE_EXTRA.into());
                let burn_in: Vec<ServerTrack> = part
                    .streams
                    .iter()
                    .filter(|stream| stream.stream_type == STREAM_SUBTITLE)
                    .map(|stream| ServerTrack {
                        index: stream.id as i32,
                        label: stream.label(),
                        language: stream.language_code.clone(),
                        selected: request
                            .subtitle_stream_index
                            .map(|index| i64::from(index) == stream.id)
                            .unwrap_or(false),
                    })
                    .collect();
                let reasons = if method == ServerPlayMethod::DirectStream {
                    Vec::new()
                } else {
                    decision
                        .transcode_decision_text
                        .filter(|text| !text.trim().is_empty())
                        .into_iter()
                        .collect()
                };
                ServerPlaybackSession {
                    target,
                    media_source_id: part.id.to_string(),
                    url,
                    headers: transcode_headers,
                    subtitles: self.external_subtitles(session, &part),
                    play_session_id: Some(play_session.clone()),
                    play_method: method,
                    audio_tracks,
                    burn_in_subtitles: burn_in,
                    transcode_reasons: reasons,
                }
            };
            let play = PlexPlay {
                rating_key,
                key: if item.key.trim().is_empty() {
                    format!("{METADATA_PATH}/{}", item.rating_key)
                } else {
                    item.key.clone()
                },
                duration_ms: item.duration.or(media.duration).unwrap_or(0),
                transcoded: playback.play_method != ServerPlayMethod::DirectPlay,
                prepared_at_ms: self.now_ms(),
                playing: false,
            };
            {
                let mut state = self.lock.lock().unwrap_or_else(|e| e.into_inner());
                state.plays.insert(play_session, play);
                let now = self.now_ms();
                state
                    .plays
                    .retain(|_, entry| now - entry.prepared_at_ms <= PLAY_EXPIRY_MS);
            }
            Ok(playback)
        })
    }

    fn report<'a>(
        &'a self,
        session: &'a ServerSession,
        playback: &'a ServerPlaybackSession,
        event: ServerPlaybackEvent,
    ) -> BoxFuture<'a, Result<(), ServerError>> {
        Box::pin(async move {
            let Some(play_session) = playback.play_session_id.clone() else {
                return Ok(());
            };
            let stopping = event.event_type == ServerPlaybackEventType::Stop;
            let play = {
                let mut state = self.lock.lock().unwrap_or_else(|e| e.into_inner());
                if stopping {
                    state.plays.remove(&play_session)
                } else {
                    state.plays.get_mut(&play_session).map(|play| {
                        play.playing = true;
                        play.clone()
                    })
                }
            };
            let Some(play) = play else { return Ok(()) };
            let session_header = [(SESSION_HEADER.to_string(), play_session.clone())];
            let timeline = async {
                if !play.playing {
                    return Ok(());
                }
                let state = if stopping {
                    "stopped"
                } else if event.is_paused || event.event_type == ServerPlaybackEventType::Pause {
                    "paused"
                } else {
                    "playing"
                };
                self.execute(
                    session,
                    "GET",
                    TIMELINE_PATH,
                    &Self::query(&[
                        ("ratingKey", Some(play.rating_key)),
                        ("key", Some(play.key)),
                        ("state", Some(state.to_string())),
                        ("time", Some(event.position_ms.max(0).to_string())),
                        (
                            "duration",
                            (play.duration_ms > 0).then(|| play.duration_ms.to_string()),
                        ),
                        ("hasMDE", Some("1".into())),
                    ]),
                    &session_header,
                    None,
                    &[],
                )
                .await
                .map(|_| ())
            };
            if !stopping {
                return timeline.await;
            }
            self.forget(session);
            if !play.transcoded {
                return timeline.await;
            }
            // A slow or failed timeline update must not prevent transcode cleanup.
            let query = Self::query(&[("session", Some(play_session))]);
            let stop = self.execute(
                session,
                "GET",
                TRANSCODE_STOP_PATH,
                &query,
                &session_header,
                None,
                &[],
            );
            let (reported, stopped) = tokio::join!(timeline, stop);
            reported.and(stopped.map(|_| ()))
        })
    }
}

/// `PlexProvider` logo path (kept for API parity; providers use the upstream logo assets).
pub fn provider_info() -> ServerProviderInfo {
    ServerProviderInfo {
        id: "plex",
        display_name: "Plex",
        add_description: "Sign in with your Plex account or connect directly.",
        supports_plex_pin: true,
        minimum_version: "",
        capabilities: crate::servers::models::ALL_SERVER_CAPABILITIES,
    }
}

#[cfg(test)]
#[path = "plex_tests.rs"]
mod tests;
