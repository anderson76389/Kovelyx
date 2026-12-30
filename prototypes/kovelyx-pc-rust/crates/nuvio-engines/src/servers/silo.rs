//! Silo provider (`SiloProvider.kt`, `SiloClient.kt`, `SiloMapper.kt`, `SiloModels.kt`,
//! `SiloPlayback.kt`, `SiloArtwork.kt`). Sign-in helpers delegate to the earlier
//! `silo_account` port; provider calls use the v2 API client below.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::future::BoxFuture;
use nuvio_core::meta::{MetaDetails, MetaPerson, MetaPreview, MetaVideo, PosterShape};
use nuvio_core::streams::StreamSubtitle;
use nuvio_net::HttpClient;
use nuvio_trackers::tracking_media::TrackingExternalIds;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::mediabrowser::{build_url, path_segment};
use super::models::{
    ServerCandidate, ServerCapability, ServerDownload, ServerEpisode, ServerError, ServerFailure,
    ServerIndexEntry, ServerItemDetails, ServerLibrary, ServerMediaFacts, ServerMediaKind, ServerPage,
    ServerPlayMethod, ServerPlaybackEvent, ServerPlaybackEventType, ServerPlaybackRequest,
    ServerPlaybackSession, ServerPlaybackTarget, ServerSession, ServerSignIn, ServerTitle, ServerTitleQuery,
    ServerTrack, ServerUserState,
};
use super::provider::ServerProvider;
use super::silo_account::{
    SiloAccountClient, SiloCode, SiloCodeStatus, SiloCredential, SiloError, SiloProfile, SiloServer,
    SiloSignIn, SiloTokens,
};

const TIMEOUT: Duration = Duration::from_secs(30);
const MAX_HEADER: usize = 64;
const DISPLAY_NAME: &str = "Silo";
pub const API_MAJOR: i64 = 2;
const REFRESH_PATH: &str = "/api/v2/auth/refresh";
const LOGOUT_PATH: &str = "/api/v2/auth/logout";
const USER_LIBRARIES_PATH: &str = "/api/v2/user/libraries";
const CATALOG_PATH: &str = "/api/v2/catalog";
const CATALOG_ITEMS_PATH: &str = "/api/v2/catalog/items";
const SERIES_PATH: &str = "/api/v2/catalog/series";
const WATCHED_PATH: &str = "/api/v2/watched";
const HOME_LAYOUT_PATH: &str = "/api/v2/home/layout";
const HOME_SECTIONS_PATH: &str = "/api/v2/home/sections";
const WATCH_PATH: &str = "/api/v2/watch";
const PLAYBACK_PATH: &str = "/api/v2/playback";
const PLAYBACK_START_PATH: &str = "/api/v2/playback/start";
const PLAYBACK_CAPABILITIES_PATH: &str = "/api/v2/playback/capabilities";
const PLAYBACK_PROTOCOL: i64 = 3;
const CAPABILITIES_TTL_MS: i64 = 10 * 60_000;
const STOP_TRIES: usize = 3;
const STOP_RETRY_MS: u64 = 250;
const MAX_REPLANS: usize = 3;
const CATALOG_MAX: usize = 200;
const SEARCH_MAX: usize = 100;
const TITLE_LOOKUP_LIMIT: usize = 10;
const SEASONS_AT_ONCE: usize = 4;
const MAX_TRAVERSALS: usize = 32;
const TRAVERSAL_TTL_MS: i64 = 2 * 60 * 60_000;
const RENEW_BEFORE_MS: i64 = 60_000;
const ACCOUNT_REFRESH_MS: i64 = 7 * 24 * 60 * 60_000;
const SESSION_ENDED_STATUS: u16 = 410;
const AUTHORIZATION: &str = "Authorization";
const PROFILE_ID: &str = "X-Profile-Id";
const PROFILE_TOKEN: &str = "X-Profile-Token";
const PROFILE_VERIFICATION: &str = "profile_verification_required";
const INSTALLATION_CHANGED: &str = "installation_changed";
const VALIDATION_FAILED: &str = "validation_failed";

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

fn failure(kind: ServerFailure) -> ServerError {
    ServerError::Failure(kind)
}

fn map_error(error: SiloError) -> ServerError {
    if error.code.as_deref() == Some(PROFILE_VERIFICATION) && error.failure != ServerFailure::AuthRequired {
        return ServerError::Auth("profile verification required".into());
    }
    match error.status {
        Some(status) => ServerError::problem(error.failure, status, error.code),
        None => ServerError::Failure(error.failure),
    }
}

impl From<SiloError> for ServerError {
    fn from(error: SiloError) -> Self {
        map_error(error)
    }
}

fn profile_locked(error: ServerError) -> ServerError {
    if error.problem_code() == Some(PROFILE_VERIFICATION) && error.failure() != ServerFailure::AuthRequired {
        return ServerError::Auth("profile verification required".into());
    }
    error
}

// ---------------------------------------------------------------------------------------------
// Wire models (`SiloModels.kt`, `SiloPlayback.kt`)
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct CatalogPageWire {
    items: Vec<CatalogItemWire>,
    page: Option<PageWire>,
    total: Option<i64>,
    total_exact: bool,
    window_cursor: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct PageWire {
    has_more: bool,
    next_cursor: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct CatalogItemWire {
    content_id: String,
    r#type: String,
    title: String,
    year: Option<i32>,
    release_date: Option<String>,
    first_air_date: Option<String>,
    last_air_date: Option<String>,
    show_status: Option<String>,
    runtime: Option<i32>,
    duration_seconds: Option<f64>,
    overview: Option<String>,
    content_rating: Option<String>,
    rating_imdb: Option<f64>,
    poster_url: Option<String>,
    backdrop_url: Option<String>,
    logo_url: Option<String>,
    series_poster_url: Option<String>,
    series_backdrop_url: Option<String>,
    genres: Vec<String>,
    countries: Vec<String>,
    user_state: Option<UserStateWire>,
    user_data: Option<UserDataWire>,
    position_seconds: Option<f64>,
    progress_updated_at: Option<String>,
    item_source: Option<String>,
    series_id: Option<String>,
    series_title: Option<String>,
    season_number: Option<i32>,
    episode_number: Option<i32>,
    air_date: Option<String>,
    imdb_id: Option<String>,
    tmdb_id: Option<String>,
    tvdb_id: Option<String>,
    cast: Vec<PersonWire>,
    crew: Vec<PersonWire>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct UserStateWire {
    played: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct UserDataWire {
    played: bool,
    position_seconds: Option<f64>,
    duration_seconds: Option<f64>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct PersonWire {
    name: String,
    character: Option<String>,
    job: Option<String>,
    photo_url: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct SeasonsWire {
    items: Vec<SeasonWire>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct SeasonWire {
    season_number: i32,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct EpisodesWire {
    items: Vec<EpisodeWire>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct EpisodeWire {
    content_id: String,
    season_number: i32,
    episode_number: i32,
    title: String,
    runtime: Option<i32>,
    air_date: Option<String>,
    overview: Option<String>,
    still_url: Option<String>,
    user_data: Option<UserDataWire>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct HomeLayoutWire {
    sections: Vec<HomeSectionWire>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct HomeSectionWire {
    id: String,
    section_type: String,
    items: Vec<CatalogItemWire>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct WatchStateWire {
    content_id: String,
    versions: Vec<WatchVersionWire>,
    user_data: Option<WatchUserDataWire>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct WatchUserDataWire {
    last_file_id: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct WatchVersionWire {
    file_id: String,
    resolution: String,
    codec_video: String,
    codec_audio: String,
    container: String,
    hdr: bool,
    file_size: Option<i64>,
    bitrate: Option<i64>,
    duration_seconds: Option<i64>,
    file_name: Option<String>,
    edition_raw: Option<String>,
    video_tracks: Vec<VideoTrackWire>,
    audio_tracks: Vec<AudioTrackWire>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct VideoTrackWire {
    codec: Option<String>,
    video_range_type: Option<String>,
    dv_profile: Option<i32>,
    dv_bl_compat_id: Option<i32>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct AudioTrackWire {
    codec: Option<String>,
    profile: Option<String>,
    layout: Option<String>,
    channels: Option<i32>,
    language: Option<String>,
    title: Option<String>,
    default: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct DecisionWire {
    outcome: String,
    session_id: Option<String>,
    terminal: Option<TerminalWire>,
    playback_plan: Option<PlanWire>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct TerminalWire {
    reason: String,
    message: String,
    retryable: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct PlanWire {
    plan_id: String,
    plan_attempt_key: String,
    delivery: String,
    stream: StreamWire,
    timeline: TimelineWire,
    selected_tracks: SelectedTracksWire,
    subtitle: PlanSubtitleWire,
    degradation_warnings: Vec<WarningWire>,
    decision_reason: Option<String>,
    effective_media_file_id: Option<String>,
    source: PlanSourceWire,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct PlanSourceWire {
    duration_seconds: Option<f64>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct StreamWire {
    url: String,
    protocol: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
struct TimelineWire {
    timeline_offset_seconds: f64,
    can_seek_anywhere: bool,
}
impl Default for TimelineWire {
    fn default() -> Self {
        Self {
            timeline_offset_seconds: 0.0,
            can_seek_anywhere: true,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct SelectedTracksWire {
    audio: Option<SelectedTrackWire>,
    subtitle: Option<SelectedTrackWire>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct SelectedTrackWire {
    id: String,
    index: Option<i32>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct PlanSubtitleWire {
    inventory: Vec<SubtitleEntryWire>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct SubtitleEntryWire {
    track_id: String,
    combined_index: i32,
    source: String,
    codec: Option<String>,
    language: Option<String>,
    label: Option<String>,
    forced: bool,
    delivery: String,
    url: Option<String>,
    unplayable: bool,
}

impl SubtitleEntryWire {
    fn unplayable(&self) -> bool {
        self.unplayable
            || (self.source == "embedded" && self.codec.as_deref().is_none_or(|c| c.trim().is_empty()))
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct WarningWire {
    code: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct PlaybackCapabilitiesWire {
    installation_id: Option<String>,
    state: String,
    allowed: bool,
    protocol_versions: Vec<i64>,
    features: Vec<String>,
    deliveries: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct UserLibrariesWire {
    items: Vec<UserLibraryWire>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct UserLibraryWire {
    id: String,
    name: String,
    r#type: String,
    sort_order: i64,
}

#[derive(Clone, Default, Deserialize)]
#[serde(default)]
struct TokenPairWire {
    access_token: String,
    refresh_token: String,
    expires_in: i64,
    user: Option<AccountWire>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct AccountWire {
    id: String,
    username: String,
    password_change_required: bool,
}

#[derive(Serialize)]
struct RefreshBody<'a> {
    refresh_token: &'a str,
}

fn library_kind(kind: &str) -> Option<ServerMediaKind> {
    match kind.trim().to_ascii_lowercase().as_str() {
        "movies" | "movie" => Some(ServerMediaKind::Movie),
        "series" | "shows" | "tv" | "tvshows" => Some(ServerMediaKind::Series),
        "mixed" | "video" => Some(ServerMediaKind::Mixed),
        _ => None,
    }
}

// ---------------------------------------------------------------------------------------------
// Client (`SiloClient.kt`)
// ---------------------------------------------------------------------------------------------

struct SiloResponse {
    #[allow(dead_code)]
    status: u16,
    body: String,
    #[allow(dead_code)]
    location: Option<String>,
}

impl std::fmt::Debug for SiloResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "SiloResponse(status={})", self.status)
    }
}

struct SiloClient {
    http: HttpClient,
    device_id: String,
    app_version: String,
}

impl SiloClient {
    fn new(http: HttpClient, device_id: String) -> Self {
        Self {
            http,
            device_id,
            app_version: env!("CARGO_PKG_VERSION").to_string(),
        }
    }

    fn device_name(&self) -> String {
        "Nuvio on Android".to_string()
    }

    fn platform(&self) -> &'static str {
        "android"
    }

    fn device_headers(&self) -> Vec<(String, String)> {
        vec![
            ("X-Device-ID".into(), self.device_id.clone()),
            ("X-Silo-Device-Id".into(), self.device_id.clone()),
            ("X-Client-Name".into(), "Nuvio".into()),
            (
                "X-Client-Version".into(),
                self.app_version.chars().take(MAX_HEADER).collect(),
            ),
        ]
    }

    fn header_value(value: &str) -> String {
        value.chars().filter(|ch| (' '..='~').contains(ch)).collect()
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute(
        &self,
        method: &str,
        base: &str,
        path: &str,
        headers: &[(String, String)],
        query: &[(String, Option<String>)],
        body: Option<String>,
        allow_redirect: bool,
    ) -> Result<SiloResponse, ServerError> {
        let url = build_url(base, path, query).map_err(|_| self.problem_error(404, None))?;
        let mut all = vec![
            ("Accept".to_string(), "application/json".to_string()),
            ("User-Agent".to_string(), Self::header_value(&self.device_name())),
        ];
        all.extend(
            headers
                .iter()
                .map(|(name, value)| (name.clone(), Self::header_value(value))),
        );
        if body.is_some() {
            all.push(("Content-Type".into(), "application/json".into()));
        }
        let response = self
            .http
            .request(method, &url, &all, body, TIMEOUT)
            .await
            .map_err(|_| failure(ServerFailure::Unreachable))?;
        let status = response.status;
        if (200..300).contains(&status) || (allow_redirect && (300..400).contains(&status)) {
            return Ok(SiloResponse {
                status,
                body: response.body,
                location: response.location,
            });
        }
        let code = serde_json::from_str::<Value>(&response.body)
            .ok()
            .and_then(|value| {
                value
                    .get("type")
                    .and_then(Value::as_str)
                    .map(|kind| kind.rsplit('/').next().unwrap_or(kind).to_string())
            })
            .filter(|kind| !kind.trim().is_empty());
        Err(self.problem_error(status, code))
    }

    fn problem_error(&self, status: u16, code: Option<String>) -> ServerError {
        let failure = match status {
            401 => ServerFailure::AuthRequired,
            403 => ServerFailure::Forbidden,
            404 => ServerFailure::NotFound,
            500..=599 => ServerFailure::Unreachable,
            _ => ServerFailure::Failed,
        };
        ServerError::problem(failure, status, code)
    }

    fn decode<T: serde::de::DeserializeOwned>(&self, body: &str) -> Result<T, ServerError> {
        serde_json::from_str(body).map_err(|_| failure(ServerFailure::Failed))
    }

    async fn get<T: serde::de::DeserializeOwned>(
        &self,
        address: &str,
        path: &str,
        headers: &[(String, String)],
        query: &[(String, Option<String>)],
    ) -> Result<T, ServerError> {
        let response = self
            .execute("GET", address, path, headers, query, None, false)
            .await?;
        self.decode(&response.body)
    }

    #[allow(clippy::too_many_arguments)]
    async fn send<B: Serialize, T: serde::de::DeserializeOwned>(
        &self,
        method: &str,
        address: &str,
        path: &str,
        body: Option<&B>,
        headers: &[(String, String)],
        query: &[(String, Option<String>)],
    ) -> Result<T, ServerError> {
        let raw = body
            .map(serde_json::to_string)
            .transpose()
            .map_err(|_| failure(ServerFailure::Failed))?;
        let response = self
            .execute(method, address, path, headers, query, raw, false)
            .await?;
        self.decode(&response.body)
    }
}

// ---------------------------------------------------------------------------------------------
// Mapper (`SiloMapper.kt`)
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SiloArtworkKind {
    Poster,
    Background,
    Logo,
}

impl SiloArtworkKind {
    fn name(self) -> &'static str {
        match self {
            Self::Poster => "poster",
            Self::Background => "background",
            Self::Logo => "logo",
        }
    }
    fn from_name(value: &str) -> Option<Self> {
        match value.to_ascii_lowercase().as_str() {
            "poster" => Some(Self::Poster),
            "background" => Some(Self::Background),
            "logo" => Some(Self::Logo),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SiloArtworkMark {
    pub connection_id: String,
    pub content_id: String,
    pub kind: SiloArtworkKind,
}

pub mod artwork_link {
    use super::{SiloArtworkKind, SiloArtworkMark};
    const MARK: &str = "nuvio-silo=";

    fn encode(value: &str) -> String {
        let encoded: String = url::form_urlencoded::byte_serialize(value.as_bytes()).collect();
        encoded.replace('.', "%2E")
    }

    fn decode(value: &str) -> Option<String> {
        url::form_urlencoded::parse(format!("v={value}").as_bytes())
            .next()
            .map(|(_, value)| value.into_owned())
    }

    pub fn mark(url: &str, connection_id: &str, content_id: &str, kind: SiloArtworkKind) -> String {
        if url.contains('#') || content_id.trim().is_empty() {
            return url.to_string();
        }
        format!(
            "{url}#{MARK}{}.{}.{}",
            encode(connection_id),
            encode(content_id),
            kind.name()
        )
    }

    pub fn parse(url: &str) -> Option<SiloArtworkMark> {
        let fragment = url.split_once('#').map(|(_, fragment)| fragment).unwrap_or("");
        let value = fragment.split('&').find_map(|part| part.strip_prefix(MARK))?;
        let parts: Vec<&str> = value.split('.').collect();
        if parts.len() != 3 {
            return None;
        }
        let kind = SiloArtworkKind::from_name(parts[2])?;
        let connection_id = decode(parts[0]).filter(|value| !value.trim().is_empty())?;
        let content_id = decode(parts[1]).filter(|value| !value.trim().is_empty())?;
        Some(SiloArtworkMark {
            connection_id,
            content_id,
            kind,
        })
    }

    pub fn expires_at(url: &str) -> Option<i64> {
        let link = url.split('#').next().unwrap_or(url);
        let parsed = url::Url::parse(link).ok()?;
        parsed
            .query_pairs()
            .find_map(|(name, value)| (name == "exp").then(|| value.parse::<i64>().ok()).flatten())
    }

    pub fn without_mark(url: &str) -> String {
        url.split('#').next().unwrap_or(url).to_string()
    }
}

type ArtworkLinks = HashMap<SiloArtworkKind, String>;
type ArtworkFetch = Arc<
    dyn Fn(SiloArtworkMark) -> BoxFuture<'static, Result<Option<ArtworkLinks>, ServerError>> + Send + Sync,
>;

pub struct SiloArtworkRefresher {
    fetch: ArtworkFetch,
    now: Arc<dyn Fn() -> i64 + Send + Sync>,
    entries: Mutex<HashMap<String, (Option<ArtworkLinks>, i64)>>,
    locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    paused_until: Mutex<HashMap<String, i64>>,
    permits: Arc<tokio::sync::Semaphore>,
    pace: tokio::sync::Mutex<i64>,
}

impl SiloArtworkRefresher {
    pub fn new<F>(fetch: F, now: impl Fn() -> i64 + Send + Sync + 'static) -> Self
    where
        F: Fn(SiloArtworkMark) -> BoxFuture<'static, Result<Option<ArtworkLinks>, ServerError>>
            + Send
            + Sync
            + 'static,
    {
        Self {
            fetch: Arc::new(fetch),
            now: Arc::new(now),
            entries: Mutex::new(HashMap::new()),
            locks: Mutex::new(HashMap::new()),
            paused_until: Mutex::new(HashMap::new()),
            permits: Arc::new(tokio::sync::Semaphore::new(3)),
            pace: tokio::sync::Mutex::new(0),
        }
    }

    fn now(&self) -> i64 {
        (self.now)()
    }

    pub async fn fresh(&self, mark: SiloArtworkMark, stale: &str) -> Option<String> {
        let title = format!("{}|{}", mark.connection_id, mark.content_id);
        let title_lock = {
            let mut locks = self.locks.lock().unwrap_or_else(|e| e.into_inner());
            locks
                .entry(title.clone())
                .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
                .clone()
        };
        let entry = {
            let _guard = title_lock.lock().await;
            let cached = {
                let entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
                entries
                    .get(&title)
                    .filter(|(_, until)| self.now() < *until)
                    .cloned()
            };
            match cached {
                Some(entry) => entry,
                None => {
                    if let Some(until) = {
                        let paused = self.paused_until.lock().unwrap_or_else(|e| e.into_inner());
                        paused
                            .get(&mark.connection_id)
                            .copied()
                            .filter(|until| self.now() < *until)
                    } {
                        (None, until)
                    } else {
                        let loaded = self.load(&mark).await;
                        self.entries
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .insert(title, loaded.clone());
                        loaded
                    }
                }
            }
        };
        let fresh = entry.0.as_ref()?.get(&mark.kind)?.clone();
        (fresh != artwork_link::without_mark(stale)).then_some(fresh)
    }

    async fn load(&self, mark: &SiloArtworkMark) -> (Option<ArtworkLinks>, i64) {
        {
            let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
            if entries.len() >= 512 {
                entries.clear();
                self.locks.lock().unwrap_or_else(|e| e.into_inner()).clear();
            }
        }
        if let Some(until) = {
            let paused = self.paused_until.lock().unwrap_or_else(|e| e.into_inner());
            paused.get(&mark.connection_id).copied()
        } && self.now() < until
        {
            return (None, until);
        }
        let mut unreachable = true;
        let fetch = self.fetch.clone();
        let mark_owned = mark.clone();
        let links = tokio::time::timeout(Duration::from_secs(6), async {
            let Ok(_permit) = self.permits.acquire().await else {
                return None;
            };
            let wait = {
                let mut next = self.pace.lock().await;
                let start = self.now().max(*next);
                *next = start + 200;
                start - self.now()
            };
            if wait > 0 {
                tokio::time::sleep(Duration::from_millis(wait as u64)).await;
            }
            match fetch(mark_owned).await {
                Ok(links) => {
                    unreachable = false;
                    links
                }
                Err(error) => {
                    unreachable = error.failure() == ServerFailure::Unreachable
                        || error.problem_code() == Some("rate_limited");
                    None
                }
            }
        })
        .await
        .ok()
        .flatten();
        let now = self.now();
        if let Some(links) = links {
            let expiry = links
                .values()
                .filter_map(|url| artwork_link::expires_at(url))
                .min();
            let mut until = expiry
                .map(|expiry| expiry * 1_000 - 5 * 60_000)
                .unwrap_or(now + 60 * 60_000);
            until = until.clamp(now + 60_000, now + 60 * 60_000);
            return (Some(links), until);
        }
        let until = now + 60_000;
        if unreachable {
            self.paused_until
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(mark.connection_id.clone(), until);
        }
        (None, until)
    }
}

pub fn parse_instant(value: Option<&str>) -> Option<i64> {
    value.and_then(|value| {
        chrono::DateTime::parse_from_rfc3339(value)
            .ok()
            .map(|date| date.timestamp_millis())
    })
}

fn regex(pattern: &str) -> &'static regex::Regex {
    static CACHE: std::sync::OnceLock<Mutex<HashMap<&'static str, &'static regex::Regex>>> =
        std::sync::OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let pattern: &'static str = Box::leak(pattern.to_string().into_boxed_str());
    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(regex) = guard.get(pattern) {
        return regex;
    }
    let compiled: &'static regex::Regex =
        Box::leak(Box::new(regex::Regex::new(pattern).expect("silo regex")));
    guard.insert(pattern, compiled);
    compiled
}

fn imdb_valid(value: &str) -> bool {
    regex(r"^tt\d+$").is_match(value)
}

fn content_id_regex() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(r"(movie|series)-(tmdb|tvdb|imdb)-([A-Za-z0-9]+)").expect("content id")
    })
}

pub fn content_id_external_ids(content_id: &str) -> TrackingExternalIds {
    let Some(captures) = content_id_regex().captures(content_id.trim()) else {
        return TrackingExternalIds::default();
    };
    let source = captures.get(2).map(|m| m.as_str()).unwrap_or("");
    let id = captures.get(3).map(|m| m.as_str()).unwrap_or("");
    match source {
        "tmdb" => TrackingExternalIds {
            tmdb: id.parse().ok(),
            ..Default::default()
        },
        "tvdb" => TrackingExternalIds {
            tvdb: Some(id.to_string()),
            ..Default::default()
        },
        "imdb" => TrackingExternalIds {
            imdb: imdb_valid(id).then(|| id.to_string()),
            ..Default::default()
        },
        _ => TrackingExternalIds::default(),
    }
}

pub fn content_id_candidates(kind: ServerMediaKind, ids: &TrackingExternalIds) -> Vec<String> {
    let tmdb = ids.tmdb.map(|id| format!("tmdb-{id}"));
    let imdb = ids
        .imdb
        .as_deref()
        .map(|id| id.trim().to_ascii_lowercase())
        .filter(|id| imdb_valid(id))
        .map(|id| format!("imdb-{id}"));
    let tvdb = ids
        .tvdb
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty() && id.chars().all(|ch| ch.is_ascii_digit()))
        .map(|id| format!("tvdb-{id}"));
    match kind {
        ServerMediaKind::Movie => [tmdb, imdb, tvdb]
            .into_iter()
            .flatten()
            .map(|id| format!("movie-{id}"))
            .collect(),
        ServerMediaKind::Series => [tvdb, tmdb, imdb]
            .into_iter()
            .flatten()
            .map(|id| format!("series-{id}"))
            .collect(),
        ServerMediaKind::Collection | ServerMediaKind::Mixed => Vec::new(),
    }
}

pub fn episode_content_id(series_id: &str, season: i32, episode: i32) -> Option<String> {
    if !series_id.starts_with("series-") || !content_id_regex().is_match(series_id) {
        return None;
    }
    Some(format!(
        "episode-{}-{season}-{episode}",
        series_id.strip_prefix("series-")?
    ))
}

pub fn silo_kind(kind: &str) -> Option<ServerMediaKind> {
    match kind.trim().to_ascii_lowercase().as_str() {
        "movie" => Some(ServerMediaKind::Movie),
        "series" => Some(ServerMediaKind::Series),
        _ => None,
    }
}

impl CatalogItemWire {
    fn external_ids(&self) -> TrackingExternalIds {
        let from_detail = TrackingExternalIds {
            imdb: self
                .imdb_id
                .as_deref()
                .map(|id| id.trim().to_ascii_lowercase())
                .filter(|id| imdb_valid(id)),
            tmdb: self
                .tmdb_id
                .as_deref()
                .and_then(|value| regex(r"^\d+").find(value).map(|m| m.as_str()))
                .and_then(|digits| digits.parse().ok()),
            tvdb: self
                .tvdb_id
                .as_deref()
                .and_then(|value| regex(r"^\d+").find(value).map(|m| m.as_str().to_string())),
            ..Default::default()
        };
        from_detail.merge_missing(&content_id_external_ids(&self.content_id))
    }
}

fn one_decimal(value: f64) -> String {
    format!("{:.1}", (value * 10.0).round() / 10.0)
}

fn seconds_to_ms(value: Option<f64>) -> i64 {
    value
        .filter(|value| *value > 0.0)
        .map(|value| (value * 1_000.0).round() as i64)
        .unwrap_or(0)
}

struct SiloMapper {
    origin: String,
    connection_id: String,
}

impl SiloMapper {
    fn new(address: &str, connection_id: &str) -> Self {
        let origin = url::Url::parse(address)
            .map(|url| url.origin().ascii_serialization())
            .unwrap_or_else(|_| address.trim_end_matches('/').to_string());
        Self {
            origin,
            connection_id: connection_id.to_string(),
        }
    }

    fn reference(&self, content_id: &str) -> String {
        super::models::ServerItemRef {
            connection_id: self.connection_id.clone(),
            item_id: content_id.to_string(),
        }
        .encode()
    }

    fn artwork(&self, url: Option<&str>) -> Option<String> {
        let value = url?.trim();
        if value.is_empty() {
            return None;
        }
        let lower = value.to_ascii_lowercase();
        if lower.starts_with("http://") || lower.starts_with("https://") {
            Some(value.to_string())
        } else if value.starts_with('/') {
            Some(format!("{}{value}", self.origin))
        } else {
            None
        }
    }

    fn marked_artwork(&self, url: Option<&str>, content_id: &str, kind: SiloArtworkKind) -> Option<String> {
        self.artwork(url)
            .map(|url| artwork_link::mark(&url, &self.connection_id, content_id, kind))
    }

    fn preview(&self, item: &CatalogItemWire) -> Option<MetaPreview> {
        let kind = silo_kind(&item.r#type)?;
        if item.content_id.trim().is_empty() {
            return None;
        }
        Some(MetaPreview {
            id: self.reference(&item.content_id),
            kind: kind.content_type().to_string(),
            name: item.title.clone(),
            poster: self.marked_artwork(
                item.poster_url.as_deref(),
                &item.content_id,
                SiloArtworkKind::Poster,
            ),
            banner: self.marked_artwork(
                item.backdrop_url.as_deref(),
                &item.content_id,
                SiloArtworkKind::Background,
            ),
            logo: self.marked_artwork(item.logo_url.as_deref(), &item.content_id, SiloArtworkKind::Logo),
            poster_shape: PosterShape::Poster,
            description: item.overview.clone(),
            release_info: item.year.map(|year| year.to_string()),
            raw_release_date: item
                .release_date
                .as_deref()
                .or(item.first_air_date.as_deref())
                .map(|date| date.chars().take(10).collect()),
            imdb_rating: item.rating_imdb.map(one_decimal),
            genres: item.genres.clone(),
            ..MetaPreview::default()
        })
    }

    fn title(&self, item: &CatalogItemWire) -> Option<ServerTitle> {
        self.preview(item).map(|preview| ServerTitle {
            preview,
            external_ids: item.external_ids(),
        })
    }

    fn release_info(item: &CatalogItemWire, kind: ServerMediaKind) -> Option<String> {
        let start = item.year.or_else(|| {
            item.release_date
                .as_deref()
                .or(item.first_air_date.as_deref())
                .and_then(|date| date.get(..4))
                .and_then(|year| year.parse().ok())
        })?;
        if kind != ServerMediaKind::Series {
            return Some(start.to_string());
        }
        let end = item
            .last_air_date
            .as_deref()
            .and_then(|date| date.get(..4))
            .and_then(|year| year.parse::<i32>().ok());
        let running = item.show_status.as_deref().is_some_and(|status| {
            status.eq_ignore_ascii_case("Continuing") || status.eq_ignore_ascii_case("Returning Series")
        });
        Some(if running {
            format!("{start}–")
        } else if let Some(end) = end.filter(|end| *end != start) {
            format!("{start}–{end}")
        } else {
            start.to_string()
        })
    }

    fn details(&self, item: &CatalogItemWire, episodes: &[EpisodeWire]) -> MetaDetails {
        let kind = silo_kind(&item.r#type).unwrap_or(ServerMediaKind::Movie);
        MetaDetails {
            id: self.reference(&item.content_id),
            kind: kind.content_type().to_string(),
            name: item.title.clone(),
            imdb_id: item.external_ids().imdb,
            poster: self.marked_artwork(
                item.poster_url.as_deref(),
                &item.content_id,
                SiloArtworkKind::Poster,
            ),
            background: self.marked_artwork(
                item.backdrop_url.as_deref(),
                &item.content_id,
                SiloArtworkKind::Background,
            ),
            logo: self.marked_artwork(item.logo_url.as_deref(), &item.content_id, SiloArtworkKind::Logo),
            description: item.overview.clone(),
            release_info: Self::release_info(item, kind),
            last_air_date: item.last_air_date.clone(),
            status: item.show_status.clone(),
            imdb_rating: item.rating_imdb.map(one_decimal),
            age_rating: item.content_rating.clone(),
            runtime: item
                .runtime
                .filter(|runtime| *runtime > 0)
                .map(|runtime| format!("{runtime} min")),
            genres: item.genres.clone(),
            director: item
                .crew
                .iter()
                .filter(|person| {
                    person
                        .job
                        .as_deref()
                        .is_some_and(|job| job.eq_ignore_ascii_case("Director"))
                })
                .map(|person| person.name.clone())
                .collect(),
            writer: {
                let mut seen = HashSet::new();
                item.crew
                    .iter()
                    .filter(|person| {
                        person
                            .job
                            .as_deref()
                            .is_some_and(|job| job.to_ascii_lowercase().contains("writ"))
                    })
                    .filter(|person| seen.insert(person.name.clone()))
                    .map(|person| person.name.clone())
                    .collect()
            },
            cast: item
                .cast
                .iter()
                .filter(|person| !person.name.trim().is_empty())
                .map(|person| MetaPerson {
                    name: person.name.clone(),
                    role: person.character.clone(),
                    photo: self.artwork(person.photo_url.as_deref()),
                    tmdb_id: None,
                })
                .collect(),
            country: item.countries.first().cloned(),
            videos: episodes.iter().map(|episode| self.video(episode)).collect(),
            ..MetaDetails::default()
        }
    }

    fn video(&self, episode: &EpisodeWire) -> MetaVideo {
        MetaVideo {
            id: self.reference(&episode.content_id),
            title: episode.title.clone(),
            released: episode.air_date.clone(),
            thumbnail: self.artwork(episode.still_url.as_deref()),
            season: Some(episode.season_number),
            episode: Some(episode.episode_number),
            overview: episode.overview.clone(),
            runtime: episode.runtime.filter(|runtime| *runtime > 0),
            ..MetaVideo::default()
        }
    }

    fn user_state(&self, item: &CatalogItemWire) -> Option<ServerUserState> {
        let data = item.user_data.as_ref();
        let played = match data {
            Some(data) => data.played,
            None => match item.user_state.as_ref() {
                Some(state) => state.played,
                None => {
                    item.position_seconds?;
                    false
                }
            },
        };
        let runtime_ms = item.runtime.map(|runtime| i64::from(runtime) * 60_000);
        let duration = data
            .and_then(|data| data.duration_seconds)
            .or(item.duration_seconds)
            .map(|value| seconds_to_ms(Some(value)))
            .filter(|value| *value > 0)
            .or(runtime_ms)
            .unwrap_or(0);
        Some(ServerUserState {
            video_id: self.reference(&item.content_id),
            position_ms: seconds_to_ms(
                data.and_then(|data| data.position_seconds)
                    .or(item.position_seconds),
            ),
            duration_ms: duration,
            played,
            last_played_epoch_ms: parse_instant(item.progress_updated_at.as_deref()),
            season: item.season_number,
            episode: item.episode_number,
            title: Some(item.title.clone()),
        })
    }

    fn episode_user_state(&self, episode: &EpisodeWire) -> Option<ServerUserState> {
        let data = episode.user_data.as_ref()?;
        Some(ServerUserState {
            video_id: self.reference(&episode.content_id),
            position_ms: seconds_to_ms(data.position_seconds),
            duration_ms: seconds_to_ms(data.duration_seconds).max(
                episode
                    .runtime
                    .map(|runtime| i64::from(runtime) * 60_000)
                    .unwrap_or(0),
            ),
            played: data.played,
            last_played_epoch_ms: None,
            season: Some(episode.season_number),
            episode: Some(episode.episode_number),
            title: Some(episode.title.clone()),
        })
    }

    fn resume_title(&self, item: &CatalogItemWire) -> Option<ServerTitle> {
        let part_of_series =
            item.r#type.eq_ignore_ascii_case("episode") || item.r#type.eq_ignore_ascii_case("season");
        if !part_of_series {
            return self.title(item);
        }
        let series_id = item.series_id.as_deref().filter(|id| !id.trim().is_empty())?;
        let preview = MetaPreview {
            id: self.reference(series_id),
            kind: ServerMediaKind::Series.content_type().to_string(),
            name: item.series_title.clone().unwrap_or_else(|| item.title.clone()),
            poster: self.marked_artwork(
                item.series_poster_url.as_deref().or(item.poster_url.as_deref()),
                series_id,
                SiloArtworkKind::Poster,
            ),
            banner: self.marked_artwork(
                item.series_backdrop_url
                    .as_deref()
                    .or(item.backdrop_url.as_deref()),
                series_id,
                SiloArtworkKind::Background,
            ),
            logo: self.marked_artwork(item.logo_url.as_deref(), series_id, SiloArtworkKind::Logo),
            poster_shape: PosterShape::Poster,
            description: item.overview.clone(),
            ..MetaPreview::default()
        };
        Some(ServerTitle {
            preview,
            external_ids: content_id_external_ids(series_id),
        })
    }

    fn candidates(&self, content_id: &str, versions: &[WatchVersionWire]) -> Vec<ServerCandidate> {
        let reference = super::models::ServerItemRef {
            connection_id: self.connection_id.clone(),
            item_id: content_id.to_string(),
        };
        let usable: Vec<&WatchVersionWire> =
            versions.iter().filter(|v| !v.file_id.trim().is_empty()).collect();
        usable
            .iter()
            .map(|version| {
                let edition = version
                    .edition_raw
                    .as_deref()
                    .map(str::trim)
                    .filter(|value| !value.is_empty());
                let title = if usable.len() > 1 {
                    edition.map(str::to_string)
                } else {
                    None
                }
                .unwrap_or_else(|| {
                    if !version.resolution.trim().is_empty() {
                        version.resolution.clone()
                    } else {
                        version.container.to_ascii_uppercase()
                    }
                });
                let mut parts: Vec<String> = Vec::new();
                if let Some(label) = version.video_label() {
                    parts.push(label);
                }
                if let Some(track) = version
                    .audio_tracks
                    .iter()
                    .find(|track| track.default)
                    .or_else(|| version.audio_tracks.first())
                {
                    parts.push(track.label());
                }
                if !version.container.trim().is_empty() {
                    let upper = version.container.to_ascii_uppercase();
                    parts.push(if upper == "MATROSKA" { "MKV".into() } else { upper });
                }
                let description = parts.join(" • ");
                ServerCandidate {
                    target: ServerPlaybackTarget {
                        item: reference.clone(),
                        media_source_id: Some(version.file_id.clone()),
                    },
                    title,
                    description: (!description.trim().is_empty()).then_some(description),
                    filename: version.file_name.clone(),
                    size_bytes: version.file_size.filter(|size| *size > 0),
                    media: version.media_facts(),
                }
            })
            .collect()
    }

    fn index_entry(&self, item: &CatalogItemWire) -> ServerIndexEntry {
        ServerIndexEntry {
            item_id: item.content_id.clone(),
            ids: item.external_ids(),
            year: item.year,
        }
    }
}

impl WatchVersionWire {
    /// The version's facts for the stream formatter.
    fn media_facts(&self) -> ServerMediaFacts {
        let mut labels: Vec<String> = self.video_label().into_iter().collect();
        for track in &self.audio_tracks {
            // A track's title is its owner's free text: `label` falls back to it when nothing else
            // is known.
            let label = Some(track.label()).filter(|label| track.title.as_ref() != Some(label));
            labels.extend(
                [label, track.profile.clone(), track.language.clone()]
                    .into_iter()
                    .flatten(),
            );
        }
        ServerMediaFacts {
            resolution: ServerMediaFacts::lines_of(&self.resolution),
            video_codec: ServerMediaFacts::codec_label(Some(&self.codec_video)),
            labels,
            bitrate_kbps: self.bitrate.filter(|bitrate| *bitrate > 0),
        }
    }

    fn video_label(&self) -> Option<String> {
        let track = self.video_tracks.first();
        let codec = match self.codec_video.to_ascii_lowercase().as_str() {
            "hevc" | "h265" => Some("HEVC".to_string()),
            "h264" | "avc" => Some("AVC".to_string()),
            "" => None,
            other => Some(other.to_ascii_uppercase()),
        };
        let range = if let Some(profile) = track.and_then(|track| track.dv_profile) {
            let compat = track.and_then(|track| track.dv_bl_compat_id).filter(|id| *id > 0);
            Some(match compat {
                Some(compat) => format!("DV P{profile}.{compat}"),
                None => format!("DV P{profile}"),
            })
        } else if track
            .and_then(|track| track.video_range_type.as_deref())
            .is_some_and(|value| value.to_ascii_lowercase().contains("hdr10plus"))
        {
            Some("HDR10+".into())
        } else if track
            .and_then(|track| track.video_range_type.as_deref())
            .is_some_and(|value| value.eq_ignore_ascii_case("HLG"))
        {
            Some("HLG".into())
        } else if self.hdr {
            Some("HDR10".into())
        } else {
            None
        };
        let joined = [codec, range]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" • ");
        (!joined.is_empty()).then_some(joined)
    }
}

impl AudioTrackWire {
    fn label(&self) -> String {
        let name = match self.codec.as_deref().unwrap_or("").to_ascii_lowercase().as_str() {
            "truehd" => Some("TrueHD".to_string()),
            "eac3" => Some("EAC3".to_string()),
            "ac3" => Some("AC3".to_string()),
            "dts" => Some(
                if self
                    .profile
                    .as_deref()
                    .is_some_and(|profile| profile.to_ascii_lowercase().contains("ma"))
                {
                    "DTS-HD MA".into()
                } else {
                    "DTS".into()
                },
            ),
            "aac" => Some("AAC".to_string()),
            "flac" => Some("FLAC".to_string()),
            "" => None,
            other => Some(other.to_ascii_uppercase()),
        };
        let atmos = self
            .profile
            .as_deref()
            .into_iter()
            .chain(self.title.as_deref())
            .any(|value| value.to_ascii_lowercase().contains("atmos"));
        let channels = self
            .layout
            .as_deref()
            .map(|layout| {
                layout
                    .split_once('(')
                    .map(|(before, _)| before.to_string())
                    .unwrap_or_else(|| layout.to_string())
            })
            .filter(|layout| !layout.trim().is_empty() && layout != "stereo")
            .or_else(|| (self.layout.as_deref() == Some("stereo")).then(|| "2.0".to_string()));
        let language = self.language.as_deref().filter(|language| {
            !language.trim().is_empty()
                && !["und", "mul", "zxx", "mis"].contains(&language.to_ascii_lowercase().as_str())
        });
        let mut parts = Vec::new();
        if let Some(language) = language {
            parts.push(language.to_string());
        }
        if let Some(name) = name {
            parts.push(if atmos { format!("{name} Atmos") } else { name });
        }
        if let Some(channels) = channels {
            parts.push(channels);
        }
        if parts.is_empty() {
            self.title.clone().unwrap_or_else(|| "Audio".into())
        } else {
            parts.join(" ")
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Playback bodies (`SiloPlayback.kt`)
// ---------------------------------------------------------------------------------------------

fn string_array(values: &[impl ToString]) -> Value {
    Value::Array(
        values
            .iter()
            .map(|value| Value::String(value.to_string()))
            .collect(),
    )
}

fn delivery(containers: &[&str], video: &[&str], audio: &[&str], direct: bool) -> Value {
    json!({
        "enabled": true,
        "supported_on_device": true,
        "containers": string_array(containers),
        "video_codecs": string_array(video),
        "audio_decode_codecs": string_array(audio),
        "audio_passthrough_codecs": string_array(&[] as &[&str]),
        "subtitles": {
            "embedded_text": direct,
            "sidecar_text": true,
            "ass_styling": direct,
            "embedded_bitmap": direct,
            "sidecar_bitmap": false,
            "font_attachments": false
        },
        "features": string_array(if direct { &[] } else { &["hls"] }),
        "auth_header_refresh": false,
        "validated_claims": string_array(if direct {
            &["client_managed_dynamic_range_v1", "client_selected_audio_track_v1"]
        } else {
            &[]
        }),
        "transformations": []
    })
}

fn hdr_details(supported: bool, dolby_vision: &[i32]) -> Value {
    json!({
        "hdr10": supported,
        "hdr10_plus": supported,
        "hlg": supported,
        "dolby_vision_profiles": dolby_vision
    })
}

const DIRECT_VIDEO: &[&str] = &["h264", "hevc", "av1", "vp9", "vp8", "mpeg2video", "mpeg4", "vc1"];
const HLS_VIDEO: &[&str] = &["h264", "hevc"];
const DIRECT_AUDIO: &[&str] = &[
    "aac",
    "ac3",
    "eac3",
    "truehd",
    "mlp",
    "dts",
    "flac",
    "alac",
    "opus",
    "vorbis",
    "mp3",
    "mp2",
    "pcm_s16le",
    "pcm_s24le",
    "pcm_s16be",
    "pcm_s24be",
    "pcm_bluray",
    "pcm_dvd",
];
const HLS_AUDIO: &[&str] = &["aac", "ac3", "eac3"];
const DIRECT_CONTAINERS: &[&str] = &[
    "mkv", "matroska", "mp4", "m4v", "mov", "webm", "avi", "ts", "mpegts", "m2ts", "wmv", "asf", "flv", "ogg",
];
const HLS_CONTAINERS: &[&str] = &["m3u8", "hls", "ts", "mp4"];
const EXO_CONTAINERS: &[&str] = &["mp4", "m4v", "mkv", "matroska", "webm", "mov"];
const EXO_VIDEO: &[&str] = &["h264", "hevc", "vp8", "vp9", "av1"];
const EXO_AUDIO: &[&str] = &["aac", "mp3", "ac3", "eac3", "flac", "opus", "vorbis"];

#[derive(Clone, Copy)]
struct DirectSupport {
    containers: &'static [&'static str],
    video: &'static [&'static str],
    audio: &'static [&'static str],
    dolby_vision: &'static [i32],
}

const SUPPORT_ANY: DirectSupport = DirectSupport {
    containers: DIRECT_CONTAINERS,
    video: DIRECT_VIDEO,
    audio: DIRECT_AUDIO,
    dolby_vision: &[4, 5, 7, 8],
};
const SUPPORT_EXO: DirectSupport = DirectSupport {
    containers: EXO_CONTAINERS,
    video: EXO_VIDEO,
    audio: EXO_AUDIO,
    dolby_vision: &[8],
};

#[allow(clippy::too_many_arguments)]
fn silo_start_body(
    installation_id: &str,
    file_id: &str,
    profile_id: &str,
    attempt_id: &str,
    direct: bool,
    audio_index: Option<i32>,
    subtitle_index: Option<i32>,
    platform: &str,
    app_version: &str,
    support: DirectSupport,
    legacy_quality: bool,
) -> Value {
    let video = if direct { support.video } else { HLS_VIDEO };
    let audio = if direct { support.audio } else { HLS_AUDIO };
    let dolby = if direct { support.dolby_vision } else { &[] };
    let hdr = hdr_details(direct, dolby);
    let mut video_claim: Vec<&str> = video.to_vec();
    if !dolby.is_empty() {
        video_claim.push("dolby_vision");
    }
    let mut body = Map::new();
    body.insert("installation_id".into(), json!(installation_id));
    body.insert("protocol_version".into(), json!(3));
    let context_version: String = if app_version.trim().is_empty() {
        "1".into()
    } else {
        app_version.chars().take(64).collect()
    };
    body.insert(
        "client_features".into(),
        string_array(&["playback_plan_v3", "direct_stream_resume_v1"]),
    );
    body.insert("file_id".into(), json!(file_id));
    body.insert("profile_id".into(), json!(profile_id));
    body.insert("playback_attempt_id".into(), json!(attempt_id));
    body.insert(
        "quality_preference".into(),
        json!(if legacy_quality { "original" } else { "auto" }),
    );
    body.insert(
        "subtitle_fidelity_preference".into(),
        json!(if direct { "preserve" } else { "compatible" }),
    );
    if legacy_quality {
        body.insert("metered".into(), json!(false));
    }
    body.insert("start_position".into(), json!(0));
    if let Some(index) = audio_index {
        body.insert("audio_track_index".into(), json!(index));
    }
    if let Some(index) = subtitle_index {
        body.insert("subtitle_track_index".into(), json!(index));
    }
    body.insert(
        "client_capabilities".into(),
        json!({
            "video_evidence": "exact",
            "audio_evidence": "exact",
            "codecs_video": string_array(&video_claim),
            "codecs_video_hardware": string_array(&video_claim),
            "codecs_audio": string_array(audio),
            "containers": string_array(if direct { support.containers } else { HLS_CONTAINERS }),
            "max_resolution": "2160p",
            "hdr": direct,
            "hdr_details": hdr,
            "video_decode": video.iter().map(|codec| json!({
                "codec": codec,
                "hardware": true,
                "bit_depths": [8, 10, 12]
            })).collect::<Vec<_>>()
        }),
    );
    let mut deliveries = Map::new();
    if direct {
        deliveries.insert(
            "original_http".into(),
            delivery(support.containers, video, audio, true),
        );
    }
    deliveries.insert(
        "hls".into(),
        delivery(HLS_CONTAINERS, HLS_VIDEO, HLS_AUDIO, false),
    );
    body.insert(
        "client_playback_context".into(),
        json!({
            "protocol_version": 3,
            "form_factor": "mobile",
            "app_version": context_version,
            "device": { "platform": platform },
            "output": { "hdr_details": hdr, "output_context_id": "1" },
            "deliveries": Value::Object(deliveries)
        }),
    );
    Value::Object(body)
}

fn selected_track_json(track: &SelectedTrackWire) -> Value {
    let mut map = Map::new();
    map.insert("id".into(), json!(track.id));
    if let Some(index) = track.index {
        map.insert("index".into(), json!(index));
    }
    Value::Object(map)
}

fn silo_replan_body(start: &Value, plan: &PlanWire, attempted: &[String], replan_id: &str) -> Value {
    let mut map = Map::new();
    if let Some(start_map) = start.as_object() {
        for key in [
            "installation_id",
            "protocol_version",
            "client_features",
            "playback_attempt_id",
            "quality_preference",
            "metered",
        ] {
            if let Some(value) = start_map.get(key) {
                map.insert(key.into(), value.clone());
            }
        }
        for key in ["client_capabilities", "client_playback_context"] {
            if let Some(value) = start_map.get(key) {
                map.insert(key.into(), value.clone());
            }
        }
    }
    map.insert("operation".into(), json!("failure_recovery"));
    map.insert("replan_request_id".into(), json!(replan_id));
    map.insert("failed_plan_id".into(), json!(plan.plan_id));
    map.insert("plan_attempt_id".into(), json!(replan_id));
    map.insert("plan_attempt_key".into(), json!(plan.plan_attempt_key));
    let tail: Vec<String> = attempted.iter().rev().take(16).rev().cloned().collect();
    map.insert("attempted_plan_keys".into(), string_array(&tail));
    map.insert("attempt_count".into(), json!(attempted.len().clamp(1, 8)));
    map.insert("position_seconds".into(), json!(0));
    let mut tracks = Map::new();
    if let Some(audio) = &plan.selected_tracks.audio {
        tracks.insert("audio".into(), selected_track_json(audio));
    }
    if let Some(subtitle) = &plan.selected_tracks.subtitle {
        tracks.insert("subtitle".into(), selected_track_json(subtitle));
    }
    map.insert("selected_tracks".into(), Value::Object(tracks));
    map.insert("failure".into(), json!({ "classification": "player_failure" }));
    Value::Object(map)
}

fn silo_stop_body(installation_id: &str, stop_id: &str, sequence: i64, position_seconds: f64) -> Value {
    json!({
        "installation_id": installation_id,
        "stop_id": stop_id,
        "sequence": sequence,
        "position": position_seconds,
        "is_paused": true
    })
}

fn silo_progress_body(installation_id: &str, sequence: i64, position_seconds: f64, paused: bool) -> Value {
    json!({
        "installation_id": installation_id,
        "sequence": sequence,
        "position": position_seconds,
        "is_paused": paused
    })
}

// ---------------------------------------------------------------------------------------------
// Provider (`SiloProvider.kt`)
// ---------------------------------------------------------------------------------------------

struct SiloPlayState {
    installation_id: String,
    item_id: String,
    timeline_offset_seconds: f64,
    sequence: AtomicI64,
}

impl SiloPlayState {
    fn next_sequence(&self) -> i64 {
        self.sequence.fetch_add(1, Ordering::SeqCst) + 1
    }
}

struct Traversal {
    created_at_ms: i64,
    cursors: HashMap<usize, String>,
    window: Option<String>,
}

#[derive(Default)]
struct SiloState {
    plays: HashMap<String, Arc<SiloPlayState>>,
    installations: HashMap<String, String>,
    capability_cache: HashMap<String, (i64, PlaybackCapabilitiesWire)>,
    legacy_quality: HashSet<String>,
    traversals: HashMap<String, Traversal>,
    traversal_order: VecDeque<String>,
}

pub struct SiloProvider {
    client: SiloClient,
    account: SiloAccountClient,
    now: Arc<dyn Fn() -> i64 + Send + Sync>,
    lock: Mutex<SiloState>,
}

impl SiloProvider {
    pub fn new(http: HttpClient, device_id: String) -> Self {
        Self::with_now(http, device_id, now_ms)
    }

    pub fn with_now(
        http: HttpClient,
        device_id: String,
        now: impl Fn() -> i64 + Send + Sync + 'static,
    ) -> Self {
        let now = Arc::new(now);
        let account_now = {
            let now = now.clone();
            move || now()
        };
        Self {
            account: SiloAccountClient::with_clock(
                http.clone(),
                device_id.clone(),
                env!("CARGO_PKG_VERSION"),
                account_now,
            ),
            client: SiloClient::new(http, device_id),
            now,
            lock: Mutex::new(SiloState::default()),
        }
    }

    fn now_ms(&self) -> i64 {
        (self.now)()
    }

    pub async fn find_server(&self, typed: &str) -> Result<SiloServer, SiloError> {
        self.account.find_server(typed).await
    }

    pub async fn start_code(&self, server: &SiloServer) -> Result<SiloCode, SiloError> {
        self.account.start_code(server).await
    }

    pub async fn poll_code(&self, server: &SiloServer, code: &SiloCode) -> Result<SiloCodeStatus, SiloError> {
        self.account.poll_code(server, code).await
    }

    pub async fn cancel_code(&self, server: &SiloServer, code: &SiloCode) {
        self.account.cancel_code(server, code).await
    }

    pub async fn password_sign_in(
        &self,
        server: &SiloServer,
        username: &str,
        password: &str,
    ) -> Result<SiloTokens, SiloError> {
        self.account.password_sign_in(server, username, password).await
    }

    pub async fn profiles(
        &self,
        server: &SiloServer,
        tokens: &SiloTokens,
    ) -> Result<Vec<SiloProfile>, SiloError> {
        self.account.profiles(server, tokens).await
    }

    pub async fn verify_pin(
        &self,
        server: &SiloServer,
        tokens: &SiloTokens,
        profile: &SiloProfile,
        pin: &str,
    ) -> Result<Option<String>, SiloError> {
        self.account.verify_pin(server, tokens, profile, pin).await
    }

    pub fn sign_in(
        &self,
        server: &SiloServer,
        tokens: &SiloTokens,
        profile: &SiloProfile,
        profile_token: Option<String>,
        profile_count: usize,
    ) -> ServerSignIn {
        let sign_in = self
            .account
            .sign_in(server, tokens, profile, profile_token, profile_count);
        let SiloSignIn {
            address,
            server_name,
            server_id,
            user_id,
            user_name,
            token,
        } = sign_in;
        ServerSignIn {
            address,
            server_name,
            server_id,
            user_id,
            user_name,
            token,
        }
    }

    pub async fn abandon(&self, server: &SiloServer, tokens: &SiloTokens) {
        self.account.abandon(server, tokens).await;
    }

    pub fn credential_or_null(&self, token: &str) -> Option<SiloCredential> {
        serde_json::from_str(token).ok()
    }

    fn credential(&self, session: &ServerSession) -> Result<SiloCredential, ServerError> {
        self.credential_or_null(&session.token)
            .ok_or_else(|| failure(ServerFailure::AuthRequired))
    }

    fn profile_id(&self, session: &ServerSession) -> String {
        self.credential_or_null(&session.token)
            .map(|credential| credential.profile_id)
            .unwrap_or_default()
    }

    fn auth_headers(&self, session: &ServerSession) -> Vec<(String, String)> {
        let Some(credential) = self.credential_or_null(&session.token) else {
            return Vec::new();
        };
        let mut headers = vec![
            (AUTHORIZATION.into(), format!("Bearer {}", credential.access)),
            (PROFILE_ID.into(), credential.profile_id),
        ];
        if let Some(profile_token) = credential.profile_token {
            headers.push((PROFILE_TOKEN.into(), profile_token));
        }
        headers
    }

    fn mapper(&self, session: &ServerSession) -> SiloMapper {
        SiloMapper::new(&session.connection.address, &session.connection.id)
    }

    fn cache_key(&self, session: &ServerSession) -> String {
        format!("{}|{}", session.connection.address, self.profile_id(session))
    }

    fn random_id() -> String {
        let value = uuid::Uuid::new_v4().simple().to_string();
        value.chars().take(32).collect()
    }

    async fn get<T: serde::de::DeserializeOwned>(
        &self,
        session: &ServerSession,
        path: &str,
        query: &[(String, Option<String>)],
    ) -> Result<T, ServerError> {
        self.client
            .get(
                &session.connection.address,
                path,
                &self.auth_headers(session),
                query,
            )
            .await
            .map_err(profile_locked)
    }

    fn library_query(
        library: &ServerLibrary,
        kind: ServerMediaKind,
        sort: Option<&str>,
        image_size: &str,
    ) -> Vec<(String, Option<String>)> {
        vec![
            ("source".into(), Some("query".into())),
            ("library_id".into(), Some(library.id.clone())),
            (
                "type".into(),
                matches!(kind, ServerMediaKind::Movie | ServerMediaKind::Series)
                    .then(|| kind.content_type().to_string()),
            ),
            ("sort".into(), sort.map(str::to_string)),
            ("image_size".into(), Some(image_size.into())),
        ]
    }

    async fn item(
        &self,
        session: &ServerSession,
        content_id: &str,
        image_size: &str,
    ) -> Result<CatalogItemWire, ServerError> {
        self.get(
            session,
            &format!("{CATALOG_ITEMS_PATH}/{}", path_segment(content_id)),
            &[("image_size".into(), Some(image_size.into()))],
        )
        .await
    }

    async fn season_episodes(
        &self,
        session: &ServerSession,
        series_id: &str,
        season: i32,
    ) -> Result<Vec<EpisodeWire>, ServerError> {
        let reply: EpisodesWire = self
            .get(
                session,
                &format!(
                    "{SERIES_PATH}/{}/seasons/{season}/episodes",
                    path_segment(series_id)
                ),
                &[("image_size".into(), Some("small".into()))],
            )
            .await?;
        Ok(reply
            .items
            .into_iter()
            .filter(|episode| !episode.content_id.trim().is_empty())
            .collect())
    }

    async fn episodes(
        &self,
        session: &ServerSession,
        series_id: &str,
    ) -> Result<Vec<EpisodeWire>, ServerError> {
        let seasons: SeasonsWire = self
            .get(
                session,
                &format!("{SERIES_PATH}/{}/seasons", path_segment(series_id)),
                &[("include_artwork".into(), Some("false".into()))],
            )
            .await?;
        let mut numbers: Vec<i32> = seasons.items.iter().map(|season| season.season_number).collect();
        numbers.sort_unstable();
        numbers.dedup();
        let mut all = Vec::new();
        for chunk in numbers.chunks(SEASONS_AT_ONCE) {
            let futures = chunk
                .iter()
                .map(|season| self.season_episodes(session, series_id, *season));
            let results = futures::future::join_all(futures).await;
            for result in results {
                all.extend(result?);
            }
        }
        Ok(all)
    }

    fn traversal_in(&self, state: &mut SiloState, key: &str) -> Traversal {
        let now = self.now_ms();
        let kept = state
            .traversals
            .remove(key)
            .filter(|traversal| now - traversal.created_at_ms < TRAVERSAL_TTL_MS)
            .unwrap_or(Traversal {
                created_at_ms: now,
                cursors: HashMap::new(),
                window: None,
            });
        state.traversal_order.retain(|existing| existing != key);
        state.traversal_order.push_back(key.to_string());
        while state.traversal_order.len() > MAX_TRAVERSALS {
            if let Some(oldest) = state.traversal_order.pop_front() {
                state.traversals.remove(&oldest);
            }
        }
        kept
    }

    async fn catalog_page(
        &self,
        session: &ServerSession,
        purpose: &str,
        query: &[(String, Option<String>)],
        start: usize,
        limit: usize,
    ) -> Result<CatalogPageWire, ServerError> {
        let query_key = format!("{query:?}");
        let key = format!(
            "{}|{}|{}|{}|{}",
            session.connection.id,
            self.profile_id(session),
            purpose,
            query_key,
            limit
        );
        let mut page_query = query.to_vec();
        page_query.push(("limit".into(), Some(limit.to_string())));
        for attempt in 0..2 {
            let position = {
                let mut state = self.lock.lock().unwrap_or_else(|e| e.into_inner());
                let traversal = self.traversal_in(&mut state, &key);
                let window = traversal.window.clone();
                let position = if start == 0 {
                    Vec::new()
                } else if let Some(cursor) = traversal.cursors.get(&start) {
                    vec![("cursor".to_string(), Some(cursor.clone()))]
                } else {
                    match &window {
                        Some(window) => vec![
                            ("cursor".to_string(), Some(window.clone())),
                            ("seek".to_string(), Some(start.to_string())),
                        ],
                        None => {
                            // The first-page fetch happens below; keep the marker to fill after it.
                            vec![("__seek_without_window__".to_string(), Some(start.to_string()))]
                        }
                    }
                };
                state.traversals.insert(key.clone(), traversal);
                position
            };
            let position = if position
                .first()
                .is_some_and(|(name, _)| name == "__seek_without_window__")
            {
                let first = Box::pin(self.catalog_page(session, purpose, query, 0, limit)).await?;
                let window = {
                    let state = self.lock.lock().unwrap_or_else(|e| e.into_inner());
                    state
                        .traversals
                        .get(&key)
                        .and_then(|traversal| traversal.window.clone())
                }
                .or(first.window_cursor);
                vec![
                    (
                        "cursor".to_string(),
                        Some(window.ok_or_else(|| failure(ServerFailure::Failed))?),
                    ),
                    ("seek".to_string(), Some(start.to_string())),
                ]
            } else {
                position
            };
            let mut request_query = page_query.clone();
            request_query.extend(position);
            let reply: CatalogPageWire = match self.get(session, CATALOG_PATH, &request_query).await {
                Ok(reply) => reply,
                Err(error) => {
                    if error.problem_code() != Some("invalid_cursor") || attempt > 0 {
                        return Err(error);
                    }
                    let mut state = self.lock.lock().unwrap_or_else(|e| e.into_inner());
                    state.traversals.remove(&key);
                    continue;
                }
            };
            let mut state = self.lock.lock().unwrap_or_else(|e| e.into_inner());
            let mut traversal = state.traversals.remove(&key).unwrap_or(Traversal {
                created_at_ms: self.now_ms(),
                cursors: HashMap::new(),
                window: None,
            });
            if let Some(window) = reply.window_cursor.clone().filter(|w| !w.trim().is_empty()) {
                traversal.window = Some(window);
            }
            if let Some(page) = &reply.page
                && page.has_more
                && let Some(next) = page.next_cursor.clone().filter(|c| !c.trim().is_empty())
            {
                traversal.cursors.insert(start + limit, next);
            }
            state.traversals.insert(key.clone(), traversal);
            return Ok(reply);
        }
        Err(failure(ServerFailure::Failed))
    }

    pub async fn fresh_artwork(
        &self,
        session: &ServerSession,
        content_id: &str,
    ) -> Result<HashMap<SiloArtworkKind, String>, ServerError> {
        let item = self.item(session, content_id, "medium").await?;
        let mapper = self.mapper(session);
        let mut links = HashMap::new();
        if let Some(url) = mapper.artwork(item.poster_url.as_deref()) {
            links.insert(SiloArtworkKind::Poster, url);
        }
        if let Some(url) = mapper.artwork(item.backdrop_url.as_deref()) {
            links.insert(SiloArtworkKind::Background, url);
        }
        if let Some(url) = mapper.artwork(item.logo_url.as_deref()) {
            links.insert(SiloArtworkKind::Logo, url);
        }
        Ok(links)
    }

    async fn watch_state(
        &self,
        session: &ServerSession,
        item_id: &str,
    ) -> Result<WatchStateWire, ServerError> {
        let mut headers = self.auth_headers(session);
        headers.extend(self.client.device_headers());
        self.client
            .get(
                &session.connection.address,
                &format!("{WATCH_PATH}/{}", path_segment(item_id)),
                &headers,
                &[],
            )
            .await
            .map_err(profile_locked)
    }

    async fn installation_id(&self, session: &ServerSession) -> Result<String, ServerError> {
        let key = self.cache_key(session);
        {
            let state = self.lock.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(id) = state.installations.get(&key) {
                return Ok(id.clone());
            }
        }
        let cached = {
            let state = self.lock.lock().unwrap_or_else(|e| e.into_inner());
            state
                .capability_cache
                .get(&key)
                .filter(|(at, _)| self.now_ms() - *at < CAPABILITIES_TTL_MS)
                .map(|(_, wire)| wire.clone())
        };
        let document = match cached {
            Some(document) => document,
            None => {
                let document: PlaybackCapabilitiesWire =
                    self.get(session, PLAYBACK_CAPABILITIES_PATH, &[]).await?;
                let mut state = self.lock.lock().unwrap_or_else(|e| e.into_inner());
                state
                    .capability_cache
                    .insert(key.clone(), (self.now_ms(), document.clone()));
                document
            }
        };
        let usable = document.state == "available"
            && document.allowed
            && document.protocol_versions.contains(&PLAYBACK_PROTOCOL)
            && document
                .features
                .iter()
                .any(|feature| feature == "sequenced_progress_v1");
        let id = document
            .installation_id
            .filter(|id| usable && !id.trim().is_empty())
            .ok_or_else(|| failure(ServerFailure::Unsupported))?;
        let mut state = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        state.installations.insert(key, id.clone());
        Ok(id)
    }

    async fn send_playback<T: serde::de::DeserializeOwned>(
        &self,
        session: &ServerSession,
        method: &str,
        path: &str,
        body: &Value,
    ) -> Result<T, ServerError> {
        let mut headers = self.auth_headers(session);
        headers.extend(self.client.device_headers());
        let raw = serde_json::to_string(body).map_err(|_| failure(ServerFailure::Failed))?;
        let response = self
            .client
            .execute(
                method,
                &session.connection.address,
                path,
                &headers,
                &[],
                Some(raw),
                false,
            )
            .await
            .map_err(|error| {
                if error.problem_code() == Some(INSTALLATION_CHANGED) {
                    let key = self.cache_key(session);
                    self.lock
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .installations
                        .remove(&key);
                }
                profile_locked(error)
            })?;
        self.client.decode(&response.body)
    }

    async fn send_playback_no_content(
        &self,
        session: &ServerSession,
        method: &str,
        path: &str,
        body: &Value,
    ) -> Result<(), ServerError> {
        let mut headers = self.auth_headers(session);
        headers.extend(self.client.device_headers());
        let raw = serde_json::to_string(body).map_err(|_| failure(ServerFailure::Failed))?;
        self.client
            .execute(
                method,
                &session.connection.address,
                path,
                &headers,
                &[],
                Some(raw),
                false,
            )
            .await
            .map_err(profile_locked)?;
        Ok(())
    }

    fn playback_url(&self, session: &ServerSession, url: Option<&str>) -> Option<String> {
        let value = url?.trim();
        if value.is_empty() {
            return None;
        }
        let lower = value.to_ascii_lowercase();
        if lower.starts_with("http://") || lower.starts_with("https://") {
            Some(value.to_string())
        } else if value.starts_with('/') {
            Some(format!(
                "{}{value}",
                session.connection.address.trim_end_matches('/')
            ))
        } else {
            None
        }
    }

    async fn stop_with_retries(
        &self,
        session: &ServerSession,
        path: &str,
        body: &Value,
    ) -> Result<(), ServerError> {
        for attempt in 0..STOP_TRIES {
            match self.send_playback_no_content(session, "DELETE", path, body).await {
                Ok(()) => return Ok(()),
                Err(error) => {
                    if error.failure() != ServerFailure::Unreachable || attempt == STOP_TRIES - 1 {
                        return Err(error);
                    }
                    tokio::time::sleep(Duration::from_millis(STOP_RETRY_MS * (attempt as u64 + 1))).await;
                }
            }
        }
        Ok(())
    }

    async fn seekable_plan(
        &self,
        session: &ServerSession,
        start: &Value,
        session_id: &str,
        started: PlanWire,
    ) -> (String, PlanWire) {
        let mut current = (session_id.to_string(), started);
        let mut attempted: Vec<String> = Vec::new();
        while current.1.needs_seekable_route() && attempted.len() < MAX_REPLANS {
            let plan = current.1.clone();
            attempted.push(plan.plan_attempt_key.clone());
            let body = silo_replan_body(start, &plan, &attempted, &Self::random_id());
            let path = format!("{PLAYBACK_PATH}/{}/replan", path_segment(&current.0));
            let next: Result<DecisionWire, ServerError> =
                self.send_playback(session, "POST", &path, &body).await;
            let Ok(next) = next else { break };
            let Some(next_plan) = next
                .playback_plan
                .filter(|plan| next.outcome == "playable" && !plan.stream.url.trim().is_empty())
            else {
                break;
            };
            let next_session = next
                .session_id
                .filter(|id| !id.trim().is_empty())
                .unwrap_or_else(|| current.0.clone());
            current = (next_session, next_plan);
        }
        current
    }

    fn logout_headers(access: &str) -> Vec<(String, String)> {
        vec![(AUTHORIZATION.into(), format!("Bearer {access}"))]
    }

    async fn logout(&self, address: &str, access: &str) {
        let _ = self
            .client
            .execute(
                "POST",
                address,
                LOGOUT_PATH,
                &Self::logout_headers(access),
                &[],
                None,
                false,
            )
            .await;
    }
}

impl PlanWire {
    fn needs_seekable_route(&self) -> bool {
        !self.timeline.can_seek_anywhere
            && self.delivery.starts_with("server_remux")
            && self.source.duration_seconds.unwrap_or(0.0) > 0.0
            && !self.plan_id.trim().is_empty()
            && !self.plan_attempt_key.trim().is_empty()
    }
}

impl ServerProvider for SiloProvider {
    fn download<'a>(
        &'a self,
        session: &'a ServerSession,
        target: ServerPlaybackTarget,
    ) -> BoxFuture<'a, Result<ServerDownload, ServerError>> {
        Box::pin(async move {
            self.credential(session)?;
            let file_id = match target.media_source_id {
                Some(id) => id,
                None => self
                    .watch_state(session, &target.item.item_id)
                    .await?
                    .versions
                    .first()
                    .map(|version| version.file_id.clone())
                    .ok_or_else(|| failure(ServerFailure::NotFound))?,
            };
            let url = build_url(
                &session.connection.address,
                "/api/v2/direct-download",
                &[("file_id".into(), Some(file_id))],
            )?;
            let headers = self.auth_headers(session).into_iter().collect();
            Ok(ServerDownload {
                url,
                headers,
                subtitles: Vec::new(),
            })
        })
    }

    fn id(&self) -> &'static str {
        "silo"
    }

    fn display_name(&self) -> &'static str {
        DISPLAY_NAME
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
            let reply: UserLibrariesWire = self.get(session, USER_LIBRARIES_PATH, &[]).await?;
            let mut items = reply.items;
            items.sort_by_key(|library| library.sort_order);
            Ok(items
                .into_iter()
                .filter_map(|library| {
                    let kind = library_kind(&library.r#type)?;
                    Some(ServerLibrary {
                        id: library.id.clone(),
                        name: if library.name.trim().is_empty() {
                            library.id
                        } else {
                            library.name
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
            let page = self
                .catalog_page(
                    session,
                    "library",
                    &Self::library_query(library, library.kind, Some("-added_at"), "medium"),
                    start,
                    limit,
                )
                .await?;
            let mapper = self.mapper(session);
            Ok(ServerPage {
                items: page.items.iter().filter_map(|item| mapper.title(item)).collect(),
                total_count: page.total.filter(|_| page.total_exact),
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
            let scopes: Vec<&ServerLibrary> =
                libraries.iter().filter(|library| library.holds(kind)).collect();
            let futures = scopes.iter().map(|library| {
                let mut params = Self::library_query(library, kind, None, "medium");
                params.push(("q".into(), Some(query.trim().to_string())));
                params.push(("limit".into(), Some(limit.clamp(1, SEARCH_MAX).to_string())));
                async move { self.get::<CatalogPageWire>(session, CATALOG_PATH, &params).await }
            });
            let results = futures::future::join_all(futures).await;
            let mut all = Vec::new();
            for result in results {
                all.extend(result?.items);
            }
            let mapper = self.mapper(session);
            let mut seen = HashSet::new();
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
            let item = self.item(session, item_id, "large").await?;
            let episodes = if silo_kind(&item.r#type) == Some(ServerMediaKind::Series) {
                self.episodes(session, item_id).await?
            } else {
                Vec::new()
            };
            let mapper = self.mapper(session);
            let states = if episodes.is_empty() {
                mapper.user_state(&item).into_iter().collect()
            } else {
                episodes
                    .iter()
                    .filter_map(|episode| mapper.episode_user_state(episode))
                    .collect()
            };
            Ok(ServerItemDetails {
                meta: mapper.details(&item, &episodes),
                external_ids: item.external_ids(),
                user_states: states,
            })
        })
    }

    fn set_played<'a>(
        &'a self,
        session: &'a ServerSession,
        item_id: &'a str,
        played: bool,
    ) -> BoxFuture<'a, Result<(), ServerError>> {
        Box::pin(async move {
            let method = if played { "POST" } else { "DELETE" };
            self.client
                .execute(
                    method,
                    &session.connection.address,
                    &format!("{WATCHED_PATH}/{}", path_segment(item_id)),
                    &self.auth_headers(session),
                    &[],
                    None,
                    false,
                )
                .await
                .map_err(profile_locked)?;
            Ok(())
        })
    }

    fn resume_items<'a>(
        &'a self,
        session: &'a ServerSession,
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<ServerTitle>, ServerError>> {
        Box::pin(async move {
            let layout: HomeLayoutWire = self.get(session, HOME_LAYOUT_PATH, &[]).await?;
            let Some(section) = layout
                .sections
                .into_iter()
                .find(|section| section.section_type == "continue_watching")
            else {
                return Ok(Vec::new());
            };
            let section: HomeSectionWire = self
                .get(
                    session,
                    &format!("{HOME_SECTIONS_PATH}/{}/items", path_segment(&section.id)),
                    &[("image_size".into(), Some("medium".into()))],
                )
                .await?;
            let libraries = session.connection.selected_libraries();
            let mapper = self.mapper(session);
            let mut seen = HashSet::new();
            Ok(section
                .items
                .iter()
                .filter(|item| item.item_source.as_deref() != Some("next_up"))
                .filter(|item| item.position_seconds.unwrap_or(0.0) > 0.0)
                .filter_map(|item| mapper.resume_title(item))
                .filter(|title| {
                    ServerMediaKind::from_content_type(Some(&title.preview.kind))
                        .is_some_and(|kind| libraries.iter().any(|library| library.holds(kind)))
                })
                .filter(|title| seen.insert(title.preview.id.clone()))
                .take(limit)
                .collect())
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
            let mapper = self.mapper(session);
            let mut entries = Vec::new();
            let mut total = None;
            while entries.len() < limit {
                let size = CATALOG_MAX.min(limit - entries.len());
                let page = self
                    .catalog_page(
                        session,
                        "index",
                        &Self::library_query(library, library.kind, Some("title"), "small"),
                        start + entries.len(),
                        size,
                    )
                    .await?;
                entries.extend(page.items.iter().map(|item| mapper.index_entry(item)));
                total = page.total.filter(|_| page.total_exact);
                if page.items.len() < size || !page.page.as_ref().is_some_and(|page| page.has_more) {
                    break;
                }
            }
            Ok(ServerPage {
                items: entries,
                total_count: total,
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
            let kinds: Vec<ServerMediaKind> = if library.kind == ServerMediaKind::Mixed {
                vec![ServerMediaKind::Movie, ServerMediaKind::Series]
            } else {
                vec![library.kind]
            };
            for content_id in kinds
                .iter()
                .flat_map(|kind| content_id_candidates(*kind, &query.ids))
            {
                let item = match self.item(session, &content_id, "small").await {
                    Ok(item) => item,
                    Err(error) if error.failure() == ServerFailure::NotFound => continue,
                    Err(error) => return Err(error),
                };
                let kind = silo_kind(&item.r#type);
                if kind.is_some_and(|kind| library.holds(kind)) {
                    let mapper = self.mapper(session);
                    return Ok(Some(vec![mapper.index_entry(&item)]));
                }
            }
            let Some(name) = query
                .name
                .as_deref()
                .map(str::trim)
                .filter(|name| !name.is_empty())
            else {
                return Ok(Some(Vec::new()));
            };
            let mut params = Self::library_query(library, library.kind, None, "small");
            params.push((
                "q".into(),
                Some(
                    query
                        .year
                        .map(|year| format!("{name} {year}"))
                        .unwrap_or_else(|| name.to_string()),
                ),
            ));
            params.push(("limit".into(), Some(TITLE_LOOKUP_LIMIT.to_string())));
            let reply: CatalogPageWire = self.get(session, CATALOG_PATH, &params).await?;
            let mapper = self.mapper(session);
            Ok(Some(
                reply
                    .items
                    .iter()
                    .filter(|item| silo_kind(&item.r#type).is_some_and(|kind| library.holds(kind)))
                    .map(|item| mapper.index_entry(item))
                    .collect(),
            ))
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
            if let Some(content_id) = episode_content_id(series_item_id, season, episode) {
                match self.item(session, &content_id, "small").await {
                    Ok(item)
                        if item.r#type.eq_ignore_ascii_case("episode")
                            && item.season_number == Some(season)
                            && item.episode_number == Some(episode) =>
                    {
                        return Ok(Some(ServerEpisode {
                            item_id: item.content_id,
                            premiere_date: item.air_date,
                        }));
                    }
                    Ok(_) => {}
                    Err(error) if error.failure() != ServerFailure::NotFound => return Err(error),
                    Err(_) => {}
                }
            }
            let matches = match self.season_episodes(session, series_item_id, season).await {
                Ok(episodes) => episodes
                    .into_iter()
                    .filter(|candidate| candidate.episode_number == episode)
                    .collect::<Vec<_>>(),
                Err(error) if error.failure() == ServerFailure::NotFound => return Ok(None),
                Err(error) => return Err(error),
            };
            Ok((matches.len() == 1).then(|| ServerEpisode {
                item_id: matches[0].content_id.clone(),
                premiere_date: matches[0].air_date.clone(),
            }))
        })
    }

    fn candidates<'a>(
        &'a self,
        session: &'a ServerSession,
        item_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<ServerCandidate>, ServerError>> {
        Box::pin(async move {
            let state = self.watch_state(session, item_id).await?;
            Ok(self.mapper(session).candidates(item_id, &state.versions))
        })
    }

    fn prepare_playback<'a>(
        &'a self,
        session: &'a ServerSession,
        request: ServerPlaybackRequest,
    ) -> BoxFuture<'a, Result<ServerPlaybackSession, ServerError>> {
        Box::pin(async move {
            let credential = self.credential(session)?;
            let item_id = request.target.item.item_id.clone();
            let installation_id = self.installation_id(session).await?;
            let state = self.watch_state(session, &item_id).await?;
            let file_id = request
                .target
                .media_source_id
                .clone()
                .or_else(|| {
                    state
                        .user_data
                        .as_ref()
                        .and_then(|data| data.last_file_id.clone())
                        .filter(|last| state.versions.iter().any(|version| version.file_id == *last))
                })
                .or_else(|| state.versions.first().map(|version| version.file_id.clone()))
                .ok_or_else(|| failure(ServerFailure::NotFound))?;
            let attempt_id = Self::random_id();
            let support = if request.capabilities.direct_play_all {
                SUPPORT_ANY
            } else {
                SUPPORT_EXO
            };
            let app_version = self.client.app_version.clone();
            let platform = self.client.platform();
            let start_body = |legacy: bool| {
                silo_start_body(
                    &installation_id,
                    &file_id,
                    &credential.profile_id,
                    &attempt_id,
                    request.capabilities.allow_direct_play,
                    request.audio_stream_index,
                    request.subtitle_stream_index,
                    platform,
                    &app_version,
                    support,
                    legacy,
                )
            };
            let key = self.cache_key(session);
            let legacy = {
                let state = self.lock.lock().unwrap_or_else(|e| e.into_inner());
                state.legacy_quality.contains(&key)
            };
            let mut body = start_body(legacy);
            let decision = match self
                .send_playback::<DecisionWire>(session, "POST", PLAYBACK_START_PATH, &body)
                .await
            {
                Ok(decision) => decision,
                Err(error) => {
                    if error.problem_status() != Some(422) && error.problem_code() != Some(VALIDATION_FAILED)
                    {
                        return Err(error);
                    }
                    let removed = {
                        let mut state = self.lock.lock().unwrap_or_else(|e| e.into_inner());
                        state.legacy_quality.remove(&key)
                    };
                    if removed {
                        return Err(error);
                    }
                    body = start_body(true);
                    let decision = self
                        .send_playback::<DecisionWire>(session, "POST", PLAYBACK_START_PATH, &body)
                        .await?;
                    let mut state = self.lock.lock().unwrap_or_else(|e| e.into_inner());
                    state.legacy_quality.insert(key.clone());
                    decision
                }
            };
            let started = decision.playback_plan;
            let started_session = decision.session_id;
            let Some(started) = started else {
                return Err(failure(ServerFailure::Unsupported));
            };
            let Some(started_session) = started_session.filter(|id| !id.trim().is_empty()) else {
                return Err(failure(ServerFailure::Unsupported));
            };
            if decision.outcome != "playable" || started.stream.url.trim().is_empty() {
                if decision
                    .terminal
                    .as_ref()
                    .is_some_and(|terminal| terminal.reason == INSTALLATION_CHANGED)
                {
                    self.lock
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .installations
                        .remove(&key);
                }
                return Err(failure(ServerFailure::Unsupported));
            }
            let (session_id, plan) = self
                .seekable_plan(session, &body, &started_session, started)
                .await;
            let effective_file = plan
                .effective_media_file_id
                .clone()
                .filter(|file| !file.trim().is_empty())
                .unwrap_or(file_id);
            let version = state
                .versions
                .iter()
                .find(|version| version.file_id == effective_file);
            let method = if plan.delivery == "original_http" {
                ServerPlayMethod::DirectPlay
            } else if plan.delivery.starts_with("server_remux") {
                ServerPlayMethod::DirectStream
            } else {
                ServerPlayMethod::Transcode
            };
            let headers = self.auth_headers(session);
            let header_map: BTreeMap<String, String> = headers.iter().cloned().collect();
            let subtitles = plan
                .subtitle
                .inventory
                .iter()
                .filter(|entry| {
                    entry.delivery == "sidecar"
                        && entry.url.as_deref().is_some_and(|url| !url.trim().is_empty())
                })
                .filter(|entry| method != ServerPlayMethod::DirectPlay || entry.source != "embedded")
                .filter_map(|entry| {
                    let url = self.playback_url(session, entry.url.as_deref())?;
                    Some(StreamSubtitle {
                        url,
                        language: entry
                            .language
                            .clone()
                            .filter(|value| !value.trim().is_empty())
                            .unwrap_or_else(|| "und".into()),
                        name: entry
                            .label
                            .clone()
                            .filter(|value| !value.trim().is_empty())
                            .or_else(|| Some(DISPLAY_NAME.into())),
                        headers: Some(header_map.clone()),
                    })
                })
                .collect();
            let selected_audio = plan.selected_tracks.audio.as_ref().and_then(|track| track.index);
            let selected_subtitle = plan
                .selected_tracks
                .subtitle
                .as_ref()
                .and_then(|track| track.index);
            let audio_tracks = version
                .map(|version| {
                    version
                        .audio_tracks
                        .iter()
                        .enumerate()
                        .map(|(index, track)| ServerTrack {
                            index: index as i32,
                            label: track.label(),
                            language: track.language.clone(),
                            selected: Some(index as i32) == selected_audio,
                        })
                        .collect()
                })
                .unwrap_or_default();
            let burn_in: Vec<ServerTrack> = plan
                .subtitle
                .inventory
                .iter()
                .filter(|entry| entry.delivery == "burn_in_only" && !entry.unplayable())
                .map(|entry| ServerTrack {
                    index: entry.combined_index,
                    label: entry
                        .label
                        .clone()
                        .or_else(|| entry.language.clone())
                        .unwrap_or_else(|| entry.combined_index.to_string()),
                    language: entry.language.clone(),
                    selected: Some(entry.combined_index) == selected_subtitle,
                })
                .collect();
            let transcode_reasons = if method == ServerPlayMethod::DirectPlay {
                Vec::new()
            } else {
                let mut reasons = Vec::new();
                if let Some(reason) = plan.decision_reason.clone() {
                    reasons.push(reason);
                }
                reasons.extend(
                    plan.degradation_warnings
                        .iter()
                        .map(|warning| warning.code.clone()),
                );
                reasons
            };
            let url = self
                .playback_url(session, Some(&plan.stream.url))
                .ok_or_else(|| failure(ServerFailure::Failed))?;
            let play_state = Arc::new(SiloPlayState {
                installation_id: installation_id.clone(),
                item_id: item_id.clone(),
                timeline_offset_seconds: plan.timeline.timeline_offset_seconds,
                sequence: AtomicI64::new(0),
            });
            self.lock
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .plays
                .insert(session_id.clone(), play_state);
            Ok(ServerPlaybackSession {
                target: ServerPlaybackTarget {
                    item: request.target.item.clone(),
                    media_source_id: Some(effective_file.clone()),
                },
                media_source_id: effective_file,
                url,
                headers: header_map,
                subtitles,
                play_session_id: Some(session_id),
                play_method: method,
                audio_tracks,
                burn_in_subtitles: burn_in,
                transcode_reasons,
            })
        })
    }

    fn report<'a>(
        &'a self,
        session: &'a ServerSession,
        playback: &'a ServerPlaybackSession,
        event: ServerPlaybackEvent,
    ) -> BoxFuture<'a, Result<(), ServerError>> {
        Box::pin(async move {
            let Some(session_id) = playback.play_session_id.clone() else {
                return Ok(());
            };
            let Some(state) = self
                .lock
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .plays
                .get(&session_id)
                .cloned()
            else {
                return Ok(());
            };
            let position = event.position_ms.max(0) as f64 / 1_000.0 + state.timeline_offset_seconds;
            let path = format!("{PLAYBACK_PATH}/{}", path_segment(&session_id));
            let result = match event.event_type {
                ServerPlaybackEventType::Start => Ok(()),
                ServerPlaybackEventType::Stop => {
                    let body = silo_stop_body(
                        &state.installation_id,
                        &Self::random_id(),
                        state.next_sequence(),
                        position,
                    );
                    match self.stop_with_retries(session, &path, &body).await {
                        Ok(()) => {
                            self.lock
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .plays
                                .remove(&session_id);
                            Ok(())
                        }
                        Err(error) => {
                            if error.failure() != ServerFailure::AuthRequired {
                                self.lock
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner())
                                    .plays
                                    .remove(&session_id);
                            }
                            Err(error)
                        }
                    }
                }
                _ => {
                    let body = silo_progress_body(
                        &state.installation_id,
                        state.next_sequence(),
                        position,
                        event.is_paused,
                    );
                    self.send_playback_no_content(session, "POST", &format!("{path}/progress"), &body)
                        .await
                }
            };
            if let Err(error) = result {
                if error.failure() != ServerFailure::NotFound
                    && error.problem_status() != Some(SESSION_ENDED_STATUS)
                {
                    return Err(error);
                }
                self.lock
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .plays
                    .remove(&session_id);
            }
            let _ = state.item_id;
            Ok(())
        })
    }

    fn sign_out<'a>(&'a self, session: &'a ServerSession) -> BoxFuture<'a, Result<(), ServerError>> {
        Box::pin(async move {
            let Some(credential) = self.credential_or_null(&session.token) else {
                return Ok(());
            };
            self.logout(&session.connection.address, &credential.access).await;
            Ok(())
        })
    }

    fn renewal_due(&self, session: &ServerSession) -> bool {
        let Some(credential) = self.credential_or_null(&session.token) else {
            return false;
        };
        let half_life = if credential.issued_at_ms > 0 {
            (credential.access_expires_at_ms - credential.issued_at_ms) / 2
        } else {
            RENEW_BEFORE_MS
        };
        self.now_ms() >= credential.access_expires_at_ms - half_life.max(RENEW_BEFORE_MS)
    }

    fn renew_token<'a>(
        &'a self,
        session: &'a ServerSession,
        refresh_failure: Option<&'a ServerError>,
    ) -> BoxFuture<'a, Result<Option<String>, ServerError>> {
        Box::pin(async move {
            if refresh_failure.and_then(ServerError::problem_code) == Some(PROFILE_VERIFICATION) {
                return Ok(None);
            }
            let Some(credential) = self.credential_or_null(&session.token) else {
                return Ok(None);
            };
            let started_at = self.now_ms();
            let reply: TokenPairWire = match self
                .client
                .send(
                    "POST",
                    &session.connection.address,
                    REFRESH_PATH,
                    Some(&RefreshBody {
                        refresh_token: &credential.refresh,
                    }),
                    &[],
                    &[],
                )
                .await
            {
                Ok(reply) => reply,
                Err(error) => {
                    if error
                        .problem_status()
                        .is_some_and(|status| [400, 401, 403].contains(&status))
                    {
                        let status = error.problem_status().unwrap_or(401);
                        return Err(ServerError::problem(
                            ServerFailure::AuthRequired,
                            status,
                            error.problem_code().map(str::to_string),
                        ));
                    }
                    return Err(error);
                }
            };
            if reply.access_token.trim().is_empty() {
                return Err(failure(ServerFailure::Failed));
            }
            let renewed = SiloCredential {
                access: reply.access_token,
                refresh: if reply.refresh_token.trim().is_empty() {
                    credential.refresh
                } else {
                    reply.refresh_token
                },
                issued_at_ms: started_at,
                access_expires_at_ms: started_at + reply.expires_in * 1_000,
                profile_id: credential.profile_id,
                profile_token: credential.profile_token,
                sign_in_id: credential.sign_in_id,
                synced_at_ms: if started_at - credential.synced_at_ms >= ACCOUNT_REFRESH_MS {
                    started_at
                } else {
                    credential.synced_at_ms
                },
            };
            Ok(Some(serde_json::to_string(&renewed).unwrap_or_default()))
        })
    }

    fn token_for_account(&self, token: &str) -> String {
        let Some(mut credential) = self.credential_or_null(token) else {
            return token.to_string();
        };
        credential.access.clear();
        credential.issued_at_ms = 0;
        credential.access_expires_at_ms = 0;
        serde_json::to_string(&credential).unwrap_or_else(|_| token.to_string())
    }

    fn keeps_local_token(&self, local: &str, from_account: &str) -> bool {
        let local_sign_in = self
            .credential_or_null(local)
            .map(|credential| credential.sign_in_id)
            .unwrap_or_default();
        !local_sign_in.is_empty()
            && Some(local_sign_in)
                == self
                    .credential_or_null(from_account)
                    .map(|credential| credential.sign_in_id)
    }

    fn renewal_changes_account(&self, previous: &str, renewed: &str) -> bool {
        self.credential_or_null(previous)
            .map(|credential| credential.synced_at_ms)
            != self
                .credential_or_null(renewed)
                .map(|credential| credential.synced_at_ms)
    }
}

pub fn sign_in_problem(error: &SiloError) -> Option<super::silo_account::SiloSignInProblem> {
    error.sign_in_problem()
}

#[cfg(test)]
#[path = "silo_tests.rs"]
mod tests;
