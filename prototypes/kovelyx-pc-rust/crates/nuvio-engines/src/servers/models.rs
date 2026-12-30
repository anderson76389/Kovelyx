//! Data models for Media Servers (Jellyfin, Emby, Plex, Silo).
//!
//! Mirrors `ServerModels.kt` in `NuvioDesktop`. Legacy connection/search structs remain until
//! `ServerRepository` replaces them with the credential-store model.

use std::sync::LazyLock;

use nuvio_core::meta::{MetaDetails, MetaPreview};
use nuvio_core::streams::StreamSubtitle;
use nuvio_trackers::tracking_media::TrackingExternalIds;
use regex::Regex;
use serde::{Deserialize, Serialize};

pub const JELLYFIN_ID: &str = "jellyfin";
pub const EMBY_ID: &str = "emby";
pub const PLEX_ID: &str = "plex";
pub const SILO_ID: &str = "silo";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ServerMediaKind {
    Movie,
    Series,
    Collection,
    Mixed,
}

/// Capabilities implemented by every registered provider (Jellyfin, Emby, Plex, Silo).
pub const ALL_SERVER_CAPABILITIES: &[ServerCapability] = &[
    ServerCapability::Search,
    ServerCapability::ExternalIdLookup,
    ServerCapability::UserStateRead,
    ServerCapability::UserStateWrite,
    ServerCapability::Transcoding,
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerProviderInfo {
    pub id: &'static str,
    pub display_name: &'static str,
    pub add_description: &'static str,
    pub supports_plex_pin: bool,
    pub minimum_version: &'static str,
    pub capabilities: &'static [ServerCapability],
}

pub const ALL_SERVER_PROVIDERS: &[ServerProviderInfo] = &[
    ServerProviderInfo {
        id: JELLYFIN_ID,
        display_name: "Jellyfin",
        add_description: "Connect your Jellyfin server.",
        supports_plex_pin: false,
        minimum_version: "10.9",
        capabilities: ALL_SERVER_CAPABILITIES,
    },
    ServerProviderInfo {
        id: EMBY_ID,
        display_name: "Emby",
        add_description: "Connect your Emby server.",
        supports_plex_pin: false,
        minimum_version: "4.7",
        capabilities: ALL_SERVER_CAPABILITIES,
    },
    ServerProviderInfo {
        id: PLEX_ID,
        display_name: "Plex",
        add_description: "Sign in with your Plex account or connect directly.",
        supports_plex_pin: true,
        minimum_version: "",
        capabilities: ALL_SERVER_CAPABILITIES,
    },
    ServerProviderInfo {
        id: SILO_ID,
        display_name: "Silo",
        add_description: "Connect your self-hosted Silo media server.",
        supports_plex_pin: false,
        minimum_version: "",
        capabilities: ALL_SERVER_CAPABILITIES,
    },
];

pub fn server_provider_by_id(id: &str) -> Option<&'static ServerProviderInfo> {
    let norm = id.trim().to_ascii_lowercase();
    ALL_SERVER_PROVIDERS.iter().find(|p| p.id == norm)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerLibrary {
    pub id: String,
    pub name: String,
    pub kind: ServerMediaKind,
    #[serde(default = "default_true")]
    pub selected: bool,
}

fn default_true() -> bool {
    true
}

impl ServerLibrary {
    pub fn holds(&self, kind: ServerMediaKind) -> bool {
        self.kind == kind || (self.kind == ServerMediaKind::Mixed && kind != ServerMediaKind::Collection)
    }
}

impl ServerMediaKind {
    pub fn from_content_type(value: Option<&str>) -> Option<Self> {
        match value?.trim().to_ascii_lowercase().as_str() {
            "movie" | "film" => Some(Self::Movie),
            "series" | "show" | "tv" => Some(Self::Series),
            _ => None,
        }
    }

    pub fn content_type(self) -> &'static str {
        match self {
            Self::Movie => "movie",
            Self::Series => "series",
            Self::Collection => "collection",
            Self::Mixed => "mixed",
        }
    }
}

/// Full connection record persisted in SQLite (includes secret `token`, never sent raw to UI).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerConnection {
    pub id: String,
    pub provider_id: String,
    pub name: String,
    pub address: String,
    pub remote_server_id: String,
    pub remote_user_id: String,
    pub user_name: String,
    pub credential_ref: String,
    #[serde(default)]
    pub libraries: Vec<ServerLibrary>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub use_catalog_metadata: bool,
    #[serde(default)]
    pub import_watch_state: bool,
}

impl ServerConnection {
    /// `ServerConnection.selectedLibraries`.
    pub fn selected_libraries(&self) -> Vec<ServerLibrary> {
        self.libraries
            .iter()
            .filter(|library| library.selected)
            .cloned()
            .collect()
    }

    /// `ServerConnection.selectedLibraries(kind)`.
    pub fn selected_libraries_for(&self, kind: ServerMediaKind) -> Vec<ServerLibrary> {
        self.selected_libraries()
            .into_iter()
            .filter(|library| library.holds(kind))
            .collect()
    }
}

impl std::fmt::Debug for ServerConnection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ServerConnection")
            .field("id", &self.id)
            .field("provider_id", &self.provider_id)
            .field("name", &self.name)
            .field("address", &self.address)
            .field("remote_server_id", &self.remote_server_id)
            .field("remote_user_id", &self.remote_user_id)
            .field("user_name", &self.user_name)
            .field("credential_ref", &self.credential_ref)
            .field("libraries", &self.libraries)
            .field("enabled", &self.enabled)
            .field("use_catalog_metadata", &self.use_catalog_metadata)
            .field("import_watch_state", &self.import_watch_state)
            .finish()
    }
}

/// Safe projection sent to the frontend (omits `token`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerConnectionView {
    pub id: String,
    pub provider_id: String,
    pub provider_name: String,
    pub name: String,
    pub address: String,
    pub remote_server_id: String,
    pub user_name: String,
    pub libraries: Vec<ServerLibrary>,
    pub enabled: bool,
    pub use_catalog_metadata: bool,
    pub import_watch_state: bool,
}

impl From<&ServerConnection> for ServerConnectionView {
    fn from(c: &ServerConnection) -> Self {
        let provider_name = server_provider_by_id(&c.provider_id)
            .map(|p| p.display_name.to_string())
            .unwrap_or_else(|| c.provider_id.clone());
        Self {
            id: c.id.clone(),
            provider_id: c.provider_id.clone(),
            provider_name,
            name: c.name.clone(),
            address: c.address.clone(),
            remote_server_id: c.remote_server_id.clone(),
            user_name: c.user_name.clone(),
            libraries: c.libraries.clone(),
            enabled: c.enabled,
            use_catalog_metadata: c.use_catalog_metadata,
            import_watch_state: c.import_watch_state,
        }
    }
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerSignInInput {
    pub provider_id: String,
    pub address: String,
    pub username: Option<String>,
    pub password: Option<String>,
    pub token: Option<String>,
    pub server_name: Option<String>,
    pub remote_server_id: Option<String>,
}

impl std::fmt::Debug for ServerSignInInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ServerSignInInput")
            .field("provider_id", &self.provider_id)
            .field("address", &self.address)
            .field("username", &self.username)
            .field("password", &self.password.as_ref().map(|_| "<redacted>"))
            .field("token", &self.token.as_ref().map(|_| "<redacted>"))
            .field("server_name", &self.server_name)
            .field("remote_server_id", &self.remote_server_id)
            .finish()
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlexDiscoveredServer {
    pub name: String,
    pub client_identifier: String,
    pub address: String,
    pub local: bool,
    pub access_token: String,
}

impl std::fmt::Debug for PlexDiscoveredServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PlexDiscoveredServer")
            .field("name", &self.name)
            .field("client_identifier", &self.client_identifier)
            .field("address", &self.address)
            .field("local", &self.local)
            .field("access_token", &"<redacted>")
            .finish()
    }
}

/// `ServerItemRef`: opaque `srv1:<connection>:<item>` id used for media-server streams
/// and details without carrying external identities.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerItemRef {
    pub connection_id: String,
    pub item_id: String,
}

use nuvio_core::library::SERVER_ITEM_PREFIX;

fn replace_ascii_case_insensitive(value: &str, needle: &str, replacement: &str) -> String {
    let mut result = String::with_capacity(value.len());
    let mut index = 0;
    while index < value.len() {
        let rest = &value[index..];
        if rest.len() >= needle.len()
            && rest.as_bytes()[..needle.len()].eq_ignore_ascii_case(needle.as_bytes())
        {
            result.push_str(replacement);
            index += needle.len();
        } else {
            let ch = rest.chars().next().expect("non-empty rest");
            result.push(ch);
            index += ch.len_utf8();
        }
    }
    result
}

fn unescape_segment(value: &str) -> Option<String> {
    if value.contains(':') {
        return None;
    }
    let decoded = replace_ascii_case_insensitive(value, "%3A", ":");
    Some(decoded.replace("%25", "%"))
}

impl ServerItemRef {
    pub fn encode(&self) -> String {
        let escaped = self.item_id.replace('%', "%25").replace(':', "%3A");
        format!("{SERVER_ITEM_PREFIX}{}:{escaped}", self.connection_id)
    }

    pub fn is_server_id(id: Option<&str>) -> bool {
        nuvio_core::library::is_server_item_id(id)
    }

    pub fn parse(id: Option<&str>) -> Option<Self> {
        let body = id?.strip_prefix(SERVER_ITEM_PREFIX)?;
        let (connection_id, item_part) = body.split_once(':')?;
        if connection_id.is_empty() || item_part.is_empty() {
            return None;
        }
        let item_id = unescape_segment(item_part)?;
        Some(Self {
            connection_id: connection_id.to_string(),
            item_id,
        })
    }
}

/// `ServerSession` (connection + credential token kept out of the connection record).
#[derive(Clone, PartialEq, Eq)]
pub struct ServerSession {
    pub connection: ServerConnection,
    pub token: String,
}

impl std::fmt::Debug for ServerSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ServerSession(connection={})", self.connection.id)
    }
}

/// `ServerSignIn` result before the repository creates the connection and credential reference.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct ServerSignIn {
    pub address: String,
    pub server_name: String,
    pub server_id: String,
    pub user_id: String,
    pub user_name: String,
    pub token: String,
}

impl std::fmt::Debug for ServerSignIn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ServerSignIn(serverId={})", self.server_id)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerPlaybackTarget {
    pub item: ServerItemRef,
    pub media_source_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerPage<T> {
    pub items: Vec<T>,
    pub total_count: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerTitle {
    pub preview: MetaPreview,
    #[serde(default)]
    pub external_ids: TrackingExternalIds,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerItemDetails {
    pub meta: MetaDetails,
    #[serde(default)]
    pub external_ids: TrackingExternalIds,
    #[serde(default)]
    pub user_states: Vec<ServerUserState>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerUserState {
    pub video_id: String,
    pub position_ms: i64,
    pub duration_ms: i64,
    pub played: bool,
    pub last_played_epoch_ms: Option<i64>,
    pub season: Option<i32>,
    pub episode: Option<i32>,
    pub title: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerCandidate {
    pub target: ServerPlaybackTarget,
    pub title: String,
    pub description: Option<String>,
    pub filename: Option<String>,
    pub size_bytes: Option<i64>,
    #[serde(default)]
    pub media: ServerMediaFacts,
}

/// `ServerMediaFacts`: what a server knows of a version's streams, for the stream formatter.
/// `labels` are the server's own standard words for the video and audio ("4K DoVi/HDR10 (HEVC Main
/// 10)", "English - Dolby TrueHD + Dolby Atmos - 7.1", "eng"), read the way a release name's tags
/// are, so a renamed file still shows its formats; the titles a server's owner gives the tracks are
/// left out ([`Self::without_title`]). `resolution` is in lines, 2160 for 4K.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ServerMediaFacts {
    pub resolution: Option<i32>,
    pub video_codec: Option<String>,
    pub labels: Vec<String>,
    pub bitrate_kbps: Option<i64>,
}

impl ServerMediaFacts {
    const STANDARD_LINES: [i32; 7] = [4320, 2160, 1440, 1080, 720, 576, 480];

    /// The standard height of a picture, letterboxing aside: 3840×1600 is 2160, 1920×800 is 1080.
    pub fn lines(width: Option<i32>, height: Option<i32>) -> Option<i32> {
        let lines = i64::from(height.unwrap_or(0)).max(i64::from(width.unwrap_or(0)) * 9 / 16);
        if lines <= 0 {
            return None;
        }
        let lines = i32::try_from(lines).unwrap_or(i32::MAX);
        Some(
            Self::STANDARD_LINES
                .into_iter()
                .find(|standard| lines >= standard * 9 / 10)
                .unwrap_or(lines),
        )
    }

    /// Lines from a server's resolution label: "4k", "1080", "720p", "sd".
    pub fn lines_of(label: &str) -> Option<i32> {
        static FOUR_K: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"(?i)(?:^|[^0-9a-z])(?:4k|uhd)(?:$|[^0-9a-z])").expect("4k"));
        static LINES: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"(?i)(?:^|[^0-9])([0-9]{3,4})p?(?:$|[^0-9])").expect("lines"));
        if label.trim().is_empty() {
            None
        } else if FOUR_K.is_match(label) {
            Some(2160)
        } else if label.eq_ignore_ascii_case("sd") {
            Some(480)
        } else {
            LINES
                .captures(label)
                .and_then(|captures| captures.get(1))
                .and_then(|lines| lines.as_str().parse().ok())
        }
    }

    /// A server's description of a stream without the stream's own title. The title is free text
    /// its owner sets ("Commentary with Stan Lee", "Extended commentary"), which servers put in
    /// front of their standard words: "Commentary with Stan Lee - English - AC3", "Commentary
    /// (English AC3 Stereo)". Read as tags, it would name a service or an edition the file does not
    /// have. `None` when nothing else is left.
    pub fn without_title(display: Option<&str>, title: Option<&str>) -> Option<String> {
        let text = display.map(str::trim).filter(|text| !text.is_empty())?;
        let Some(own) = title.map(str::trim).filter(|title| !title.is_empty()) else {
            return Some(text.to_owned());
        };
        let own = Regex::new(&format!("(?i){}", regex::escape(own))).ok()?;
        let rest = own.replace_all(text, " ");
        let rest = rest.split_whitespace().collect::<Vec<_>>().join(" ");
        let rest = rest.trim_matches([' ', '-', '(', ')', ',', '·', '•']);
        (!rest.is_empty()).then(|| rest.to_owned())
    }

    /// A video codec under the labels release names give: hevc and h265 are HEVC, h264 is AVC.
    pub fn codec_label(codec: Option<&str>) -> Option<String> {
        let codec = codec.map(str::trim).filter(|codec| !codec.is_empty())?;
        Some(match codec.to_lowercase().as_str() {
            "hevc" | "h265" | "x265" => "HEVC".into(),
            "h264" | "avc" | "x264" => "AVC".into(),
            "av1" => "AV1".into(),
            _ => codec.to_uppercase(),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerPlaybackRequest {
    pub target: ServerPlaybackTarget,
    pub capabilities: ServerPlayerCapabilities,
    pub audio_stream_index: Option<i32>,
    pub subtitle_stream_index: Option<i32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerPlayerCapabilities {
    pub direct_play_all: bool,
    #[serde(default = "default_true")]
    pub allow_direct_play: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ServerPlayMethod {
    DirectPlay,
    DirectStream,
    Transcode,
}

impl ServerPlayMethod {
    pub fn wire_name(self) -> &'static str {
        match self {
            Self::DirectPlay => "DirectPlay",
            Self::DirectStream => "DirectStream",
            Self::Transcode => "Transcode",
        }
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerDownload {
    pub url: String,
    #[serde(default)]
    pub headers: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    pub subtitles: Vec<StreamSubtitle>,
}

impl std::fmt::Debug for ServerDownload {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "ServerDownload(headers={}, subtitles={})",
            self.headers.len(),
            self.subtitles.len()
        )
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerPlaybackSession {
    pub target: ServerPlaybackTarget,
    pub media_source_id: String,
    pub url: String,
    #[serde(default)]
    pub headers: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    pub subtitles: Vec<StreamSubtitle>,
    pub play_session_id: Option<String>,
    pub play_method: ServerPlayMethod,
    #[serde(default)]
    pub audio_tracks: Vec<ServerTrack>,
    #[serde(default)]
    pub burn_in_subtitles: Vec<ServerTrack>,
    #[serde(default)]
    pub transcode_reasons: Vec<String>,
}

impl std::fmt::Debug for ServerPlaybackSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "ServerPlaybackSession(item={}, method={:?})",
            self.target.item.item_id, self.play_method
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerTrack {
    pub index: i32,
    pub label: String,
    pub language: Option<String>,
    pub selected: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ServerPlaybackEventType {
    Start,
    Progress,
    Pause,
    Resume,
    Stop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerPlaybackEvent {
    #[serde(rename = "type")]
    pub event_type: ServerPlaybackEventType,
    pub position_ms: i64,
    pub is_paused: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerIndexEntry {
    pub item_id: String,
    pub ids: TrackingExternalIds,
    pub year: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerTitleQuery {
    pub ids: TrackingExternalIds,
    pub name: Option<String>,
    pub year: Option<i32>,
    pub original_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerEpisode {
    pub item_id: String,
    pub premiere_date: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ServerCapability {
    Search,
    ExternalIdLookup,
    UserStateRead,
    UserStateWrite,
    Transcoding,
}

/// `profileScopedDeviceId`: profile 1 uses the installation id; other profiles get `-pN`.
pub fn profile_scoped_device_id(client_id: &str, profile_id: i32) -> String {
    if profile_id == 1 {
        client_id.to_string()
    } else {
        format!("{client_id}-p{profile_id}")
    }
}

/// `ServerFailure` (`ServerModels.kt`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ServerFailure {
    AuthRequired,
    Unreachable,
    NotFound,
    Incomplete,
    Forbidden,
    Unsupported,
    RemotePlaybackBlocked,
    Failed,
}

impl std::fmt::Display for ServerFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ServerError {
    #[error("unsupported server provider: {0}")]
    UnsupportedProvider(String),
    #[error("invalid server address: {0}")]
    InvalidAddress(String),
    #[error("authentication failed: {0}")]
    Auth(String),
    #[error("network error: {0}")]
    Network(#[from] nuvio_net::NetError),
    #[error("HTTP {status}: {message}")]
    Http { status: u16, message: String },
    #[error("invalid server response: {0}")]
    Parse(String),
    #[error("server failure: {0}")]
    Failure(ServerFailure),
    #[error("server scope changed")]
    Cancelled,
    /// A provider problem reply (Silo keeps its HTTP status and RFC 9457 problem code).
    #[error("server problem: {failure} ({status} {code})", code = code.as_deref().unwrap_or(""))]
    Problem {
        failure: ServerFailure,
        status: u16,
        code: Option<String>,
    },
}

impl ServerError {
    /// The `ServerFailure` a `ServerException` would carry for this error.
    pub fn failure(&self) -> ServerFailure {
        match self {
            Self::InvalidAddress(_) => ServerFailure::NotFound,
            Self::Auth(_) => ServerFailure::AuthRequired,
            Self::Network(_) => ServerFailure::Unreachable,
            Self::Http { status: 401, .. } => ServerFailure::AuthRequired,
            Self::Http { status: 403, .. } => ServerFailure::Forbidden,
            Self::Http { status: 404, .. } => ServerFailure::NotFound,
            Self::Http {
                status: 500..=599, ..
            } => ServerFailure::Unreachable,
            Self::Failure(failure) => *failure,
            Self::Problem { failure, .. } => *failure,
            Self::Cancelled => ServerFailure::Failed,
            _ => ServerFailure::Failed,
        }
    }

    pub(crate) fn problem(failure: ServerFailure, status: u16, code: Option<String>) -> Self {
        Self::Problem {
            failure,
            status,
            code,
        }
    }

    pub(crate) fn problem_status(&self) -> Option<u16> {
        match self {
            Self::Problem { status, .. } => Some(*status),
            _ => None,
        }
    }

    pub(crate) fn problem_code(&self) -> Option<&str> {
        match self {
            Self::Problem { code, .. } => code.as_deref(),
            _ => None,
        }
    }
}

/// Compare two validated media-server endpoints without sending credentials to a different
/// origin. The configured base never contains userinfo, query tokens or fragments.
pub fn is_same_server_origin(base: &str, resource: &str) -> bool {
    let (Ok(base), Ok(resource)) = (url::Url::parse(base), url::Url::parse(resource)) else {
        return false;
    };
    matches!(base.scheme(), "http" | "https")
        && base.has_host()
        && base.username().is_empty()
        && base.password().is_none()
        && base.query().is_none()
        && base.fragment().is_none()
        && resource.has_host()
        && resource.username().is_empty()
        && resource.password().is_none()
        && resource.fragment().is_none()
        && base.origin() == resource.origin()
}

/// Normalizes a user-entered server URL (`http://` or `https://`, strips trailing slashes).
pub fn normalize_server_address(raw: &str) -> Result<String, ServerError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ServerError::InvalidAddress("Address cannot be empty.".into()));
    }
    let with_scheme = if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        trimmed.to_string()
    } else {
        format!("http://{trimmed}")
    };
    let parsed = url::Url::parse(&with_scheme)
        .map_err(|_| ServerError::InvalidAddress(format!("Invalid URL: {raw}")))?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return Err(ServerError::InvalidAddress(format!("Invalid URL: {raw}")));
    }
    Ok(parsed.as_str().trim_end_matches('/').to_string())
}
