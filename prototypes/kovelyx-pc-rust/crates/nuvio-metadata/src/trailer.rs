//! In-app trailer playback sources (`features/trailer`): `InAppYouTubeExtractor`, the desktop
//! `TrailerExtractionPlatform` (requests, reachability probes, source selection) and
//! `TrailerPlaybackResolver` (10-minute cache of resolved sources).
//!
//! The extractor reads the watch page for the InnerTube API key and visitor data, asks the
//! player API as the visionOS, Android and iOS clients, collects progressive, adaptive and HLS
//! candidates, and picks one playable source: separate video and audio, an HLS master playlist
//! or a progressive file, each probed for reachability first.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use futures::StreamExt;
use futures::stream::FuturesUnordered;
use nuvio_net::{HttpClient, NetConfig, RawResponse};
use regex::Regex;
use serde_json::{Map, Value, json};
use std::sync::LazyLock;
use tokio::sync::Mutex;

/// `TRAILER_REQUEST_TIMEOUT_MS`.
pub const TRAILER_REQUEST_TIMEOUT: Duration = Duration::from_millis(20_000);
/// `EXTRACTOR_TIMEOUT_MS`.
const EXTRACTOR_TIMEOUT: Duration = Duration::from_millis(30_000);
/// `PREFERRED_SEPARATE_CLIENT`.
const PREFERRED_SEPARATE_CLIENT: &str = "visionos";
/// `PlaybackCacheTtl`.
const PLAYBACK_CACHE_TTL: Duration = Duration::from_secs(10 * 60);
/// The race of the mirror hosts in `resolveReachableUrlOrNull`.
const PROBE_RACE_TIMEOUT: Duration = Duration::from_millis(4_000);
/// `probeClient`: 2 s connect and read timeouts.
const PROBE_TIMEOUT: Duration = Duration::from_secs(2);
const YOUTUBE_BASE: &str = "https://www.youtube.com";

static VIDEO_ID_REGEX: LazyLock<Regex> = LazyLock::new(|| Regex::new("^[a-zA-Z0-9_-]{11}$").unwrap());
static API_KEY_REGEX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#""INNERTUBE_API_KEY":"([^"]+)""#).unwrap());
static VISITOR_DATA_REGEX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#""VISITOR_DATA":"([^"]+)""#).unwrap());
static QUALITY_LABEL_REGEX: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(\d{2,4})p").unwrap());
static RR_HOST_REGEX: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^rr\d+---").unwrap());
static SN_HOST_REGEX: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"sn-[a-z0-9]+-[a-z0-9]+").unwrap());

/// `TrailerPlaybackSource`: a video URL and, for separate adaptive streams, the audio URL.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrailerPlaybackSource {
    pub video_url: String,
    pub audio_url: Option<String>,
}

/// `TrailerExtractionPlatform.defaultHeaders`.
fn default_headers() -> Vec<(String, String)> {
    vec![
        ("accept-language".into(), "en-US,en;q=0.9".into()),
        (
            "user-agent".into(),
            "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 \
             (KHTML, like Gecko) Chrome/133.0.0.0 Safari/537.36"
                .into(),
        ),
    ]
}

/// `diagnosticsEnabled`: `NUVIO_TRAILER_DEBUG` set to 1, true, yes or on.
fn diagnostics_enabled() -> bool {
    static ENABLED: LazyLock<bool> = LazyLock::new(|| {
        std::env::var("NUVIO_TRAILER_DEBUG")
            .map(|value| matches!(value.trim().to_lowercase().as_str(), "1" | "true" | "yes" | "on"))
            .unwrap_or(false)
    });
    *ENABLED
}

/// `TrailerExtractionPlatform.diagnostic`.
fn diagnostic(message: impl AsRef<str>) {
    if diagnostics_enabled() {
        log::info!("[TrailerDebug] {}", message.as_ref());
    }
}

struct YouTubeClient {
    key: &'static str,
    id: &'static str,
    version: &'static str,
    user_agent: &'static str,
    context: Value,
    priority: i32,
}

/// `CLIENTS`.
fn clients() -> Vec<YouTubeClient> {
    vec![
        YouTubeClient {
            key: "visionos",
            id: "101",
            version: "1.02",
            user_agent: "Mozilla/5.0 (Macintosh; Intel Mac OS X 15_7_3) AppleWebKit/605.1.15 \
                         (KHTML, like Gecko) Version/26.0 Safari/605.1.15",
            context: json!({
                "clientName": "VISIONOS",
                "clientVersion": "1.02",
                "deviceMake": "Apple",
                "deviceModel": "RealityDevice17,1",
                "osName": "visionOS",
                "osVersion": "26.5.23O471",
                "hl": "en",
                "gl": "US",
            }),
            priority: 0,
        },
        YouTubeClient {
            key: "android",
            id: "3",
            version: "20.10.35",
            user_agent: "com.google.android.youtube/20.10.35 (Linux; U; Android 14; en_US) gzip",
            context: json!({
                "clientName": "ANDROID",
                "clientVersion": "20.10.35",
                "osName": "Android",
                "osVersion": "14",
                "platform": "MOBILE",
                "androidSdkVersion": 34,
                "hl": "en",
                "gl": "US",
            }),
            priority: 1,
        },
        YouTubeClient {
            key: "ios",
            id: "5",
            version: "20.10.1",
            user_agent: "com.google.ios.youtube/20.10.1 (iPhone16,2; U; CPU iOS 17_4 like Mac OS X)",
            context: json!({
                "clientName": "IOS",
                "clientVersion": "20.10.1",
                "deviceModel": "iPhone16,2",
                "osName": "iPhone",
                "osVersion": "17.4.0.21E219",
                "platform": "MOBILE",
                "hl": "en",
                "gl": "US",
            }),
            priority: 2,
        },
    ]
}

/// `StreamCandidate`.
#[derive(Debug, Clone, PartialEq)]
pub struct StreamCandidate {
    pub client: String,
    pub priority: i32,
    pub url: String,
    pub score: f64,
    pub bitrate: i64,
    pub mime_type: String,
    pub has_n: bool,
    pub height: i32,
    pub fps: i32,
    pub ext: String,
    /// Only meaningful for audio: `false` marks an alternate-language dub track.
    pub is_default_audio_track: bool,
}

/// `ManifestCandidate`.
#[derive(Debug, Clone, PartialEq)]
pub struct ManifestCandidate {
    pub client: String,
    pub priority: i32,
    pub manifest_url: String,
    pub selected_variant_url: String,
    pub height: i32,
    pub bandwidth: i64,
}

#[derive(Debug, Clone, PartialEq)]
struct ManifestBestVariant {
    url: String,
    width: i32,
    height: i32,
    bandwidth: i64,
}

/// `ParsedUrl` / `parseUrl`: a lenient split of host, path segments and query values.
#[derive(Debug, PartialEq)]
struct ParsedUrl {
    host: String,
    path_segments: Vec<String>,
    query: HashMap<String, Vec<String>>,
}

fn substring_before<'a>(text: &'a str, delimiter: &str) -> &'a str {
    text.find(delimiter).map_or(text, |index| &text[..index])
}

fn substring_after<'a>(text: &'a str, delimiter: &str, missing: &'a str) -> &'a str {
    text.find(delimiter)
        .map_or(missing, |index| &text[index + delimiter.len()..])
}

fn parse_url(input: &str) -> Option<ParsedUrl> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    let normalized = if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        trimmed.to_owned()
    } else {
        format!("https://{trimmed}")
    };
    let without_fragment = substring_before(&normalized, "#");
    let without_scheme = substring_after(without_fragment, "://", without_fragment);
    let host = substring_before(substring_before(without_scheme, "/"), "?").to_lowercase();
    if host.trim().is_empty() {
        return None;
    }
    let path_and_query = without_scheme
        .strip_prefix(host.as_str())
        .unwrap_or(without_scheme);
    let path = if path_and_query.starts_with('/') {
        substring_before(path_and_query, "?").to_owned()
    } else if path_and_query.starts_with('?') || path_and_query.trim().is_empty() {
        "/".to_owned()
    } else {
        format!("/{}", substring_before(path_and_query, "?"))
    };
    let query_string = substring_after(without_fragment, "?", "");
    let mut query: HashMap<String, Vec<String>> = HashMap::new();
    for pair in query_string.split('&').filter(|pair| !pair.trim().is_empty()) {
        let key = substring_before(pair, "=").trim();
        if key.is_empty() {
            continue;
        }
        let value = substring_after(pair, "=", "");
        query.entry(key.to_owned()).or_default().push(value.to_owned());
    }
    Some(ParsedUrl {
        host,
        path_segments: path
            .trim_matches('/')
            .split('/')
            .filter(|segment| !segment.trim().is_empty())
            .map(str::to_owned)
            .collect(),
        query,
    })
}

impl ParsedUrl {
    fn first(&self, key: &str) -> Option<&str> {
        self.query
            .get(key)
            .and_then(|values| values.first())
            .map(String::as_str)
    }
}

/// `extractVideoId`: a bare 11-character id, `youtu.be/<id>`, `?v=<id>` or
/// `/embed|shorts|live/<id>`.
pub fn extract_video_id(input: &str) -> Option<String> {
    let trimmed = input.trim();
    if VIDEO_ID_REGEX.is_match(trimmed) {
        return Some(trimmed.to_owned());
    }
    let parsed = parse_url(trimmed)?;
    if parsed.host.ends_with("youtu.be")
        && let Some(id) = parsed.path_segments.first()
        && VIDEO_ID_REGEX.is_match(id)
    {
        return Some(id.clone());
    }
    if let Some(id) = parsed.first("v")
        && !id.trim().is_empty()
        && VIDEO_ID_REGEX.is_match(id)
    {
        return Some(id.to_owned());
    }
    if parsed.path_segments.len() >= 2 {
        let first = parsed.path_segments[0].as_str();
        let second = &parsed.path_segments[1];
        if matches!(first, "embed" | "shorts" | "live") && VIDEO_ID_REGEX.is_match(second) {
            return Some(second.clone());
        }
    }
    None
}

/// `parseHlsAttributeList`: the comma-separated `KEY=VALUE` list after the tag's colon.
fn parse_hls_attribute_list(line: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let Some(index) = line.find(':') else {
        return out;
    };
    let mut key = String::new();
    let mut value = String::new();
    let mut in_key = true;
    let mut in_quote = false;
    for ch in line[index + 1..].chars() {
        if in_key {
            if ch == '=' {
                in_key = false;
            } else {
                key.push(ch);
            }
            continue;
        }
        if ch == '"' {
            in_quote = !in_quote;
            continue;
        }
        if ch == ',' && !in_quote {
            let parsed_key = key.trim();
            if !parsed_key.is_empty() {
                out.insert(parsed_key.to_owned(), value.trim().to_owned());
            }
            key.clear();
            value.clear();
            in_key = true;
            continue;
        }
        value.push(ch);
    }
    let last_key = key.trim();
    if !last_key.is_empty() {
        out.insert(last_key.to_owned(), value.trim().to_owned());
    }
    out
}

/// `parseResolution`: `WIDTHxHEIGHT`, zeros when malformed.
fn parse_resolution(raw: &str) -> (i32, i32) {
    let parts: Vec<_> = raw.split('x').collect();
    if parts.len() != 2 {
        return (0, 0);
    }
    (parts[0].parse().unwrap_or(0), parts[1].parse().unwrap_or(0))
}

/// `parseQualityLabel`: the number before `p` (`"1080p60"` → 1080).
fn parse_quality_label(label: Option<&str>) -> Option<i32> {
    let label = label.filter(|label| !label.trim().is_empty())?;
    QUALITY_LABEL_REGEX
        .captures(label)
        .and_then(|captures| captures.get(1))
        .and_then(|value| value.as_str().parse().ok())
}

/// `hasNParam`: the URL carries a non-blank `n` query value.
fn has_n_param(url: &str) -> bool {
    parse_url(url)
        .and_then(|parsed| parsed.first("n").map(|value| !value.trim().is_empty()))
        .unwrap_or(false)
}

fn video_score(height: i32, fps: i32, bitrate: f64) -> f64 {
    f64::from(height) * 1_000_000_000.0 + f64::from(fps) * 1_000_000.0 + bitrate
}

fn audio_score(bitrate: f64, audio_sample_rate: f64) -> f64 {
    bitrate * 1_000_000.0 + audio_sample_rate
}

fn container_preference(ext: &str) -> i32 {
    match ext.to_lowercase().as_str() {
        "mp4" | "m4a" => 0,
        "webm" => 1,
        _ => 2,
    }
}

/// `sortCandidates`: default audio first, then the highest score, no `n` parameter, MP4/M4A
/// before WebM, and the client priority.
pub fn sort_candidates(items: &[StreamCandidate]) -> Vec<StreamCandidate> {
    let mut sorted = items.to_vec();
    sorted.sort_by(|a, b| {
        (!a.is_default_audio_track)
            .cmp(&!b.is_default_audio_track)
            .then_with(|| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal))
            .then_with(|| a.has_n.cmp(&b.has_n))
            .then_with(|| container_preference(&a.ext).cmp(&container_preference(&b.ext)))
            .then_with(|| a.priority.cmp(&b.priority))
    });
    sorted
}

/// `pickBestForClient`: the best of the preferred client's candidates, else of all of them.
fn pick_best_for_client(items: &[StreamCandidate], client: &str) -> Option<StreamCandidate> {
    let same_client: Vec<_> = items
        .iter()
        .filter(|item| item.client == client)
        .cloned()
        .collect();
    if !same_client.is_empty() {
        return sort_candidates(&same_client).into_iter().next();
    }
    sort_candidates(items).into_iter().next()
}

/// `absolutizeUrl`.
fn absolutize_url(base_url: &str, maybe_relative: &str) -> String {
    if maybe_relative.starts_with("http://") || maybe_relative.starts_with("https://") {
        return maybe_relative.to_owned();
    }
    if maybe_relative.starts_with('/') {
        let scheme = if base_url.contains("://") {
            substring_before(base_url, "://")
        } else {
            "https"
        };
        let host = substring_before(substring_after(base_url, "://", ""), "/");
        return if host.trim().is_empty() {
            maybe_relative.to_owned()
        } else {
            format!("{scheme}://{host}{maybe_relative}")
        };
    }
    let base_dir = base_url.rfind('/').map_or(base_url, |index| &base_url[..index]);
    format!("{base_dir}/{maybe_relative}")
}

/// `encodeUrlComponent`.
fn encode_url_component(value: &str) -> String {
    value
        .replace('%', "%25")
        .replace('+', "%2B")
        .replace(' ', "%20")
        .replace('&', "%26")
        .replace('=', "%3D")
}

/// `stringValue`: a string's content, or any other primitive as text (`null` included).
fn string_value(object: &Map<String, Value>, key: &str) -> Option<String> {
    match object.get(key)? {
        Value::String(text) => Some(text.clone()),
        Value::Array(_) | Value::Object(_) => None,
        other => Some(other.to_string().trim_matches('"').to_owned()),
    }
}

/// `numberValue`: a number, or a numeric string.
fn number_value(object: &Map<String, Value>, key: &str) -> Option<f64> {
    match object.get(key)? {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => text.parse().ok(),
        _ => None,
    }
}

/// `booleanValue`: `true` or `false`, as a boolean or a string.
fn boolean_value(object: &Map<String, Value>, key: &str) -> Option<bool> {
    match object.get(key)? {
        Value::Bool(value) => Some(*value),
        Value::String(text) => match text.as_str() {
            "true" => Some(true),
            "false" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

fn object_value<'a>(object: &'a Map<String, Value>, key: &str) -> Option<&'a Map<String, Value>> {
    object.get(key).and_then(Value::as_object)
}

fn list_object_value<'a>(object: &'a Map<String, Value>, key: &str) -> Vec<&'a Map<String, Value>> {
    object
        .get(key)
        .and_then(Value::as_array)
        .map(|items| items.iter().filter_map(Value::as_object).collect())
        .unwrap_or_default()
}

fn ext_of(mime_type: &str, fallback: &str) -> String {
    if mime_type.contains("webm") {
        "webm"
    } else {
        fallback
    }
    .to_owned()
}

/// `StreamCandidate.diagnosticSummary`.
fn stream_summary(candidate: Option<&StreamCandidate>) -> String {
    let Some(candidate) = candidate else {
        return "none".into();
    };
    let parsed = parse_url(&candidate.url);
    let itag = parsed
        .as_ref()
        .and_then(|parsed| parsed.first("itag").map(str::to_owned))
        .unwrap_or_else(|| "unknown".into());
    let media = if candidate.height > 0 {
        format!("{}p/{}fps", candidate.height, candidate.fps)
    } else {
        "audio".into()
    };
    let codec = substring_before(
        substring_after(&candidate.mime_type, "codecs=\"", "unknown"),
        "\"",
    );
    format!(
        "client={} itag={itag} media={media} container={} codec={codec} bitrate={}kbps host={} n={}",
        candidate.client,
        candidate.ext,
        candidate.bitrate / 1_000,
        parsed.map_or_else(|| "unknown".into(), |parsed| parsed.host),
        candidate.has_n
    )
}

/// `ManifestCandidate.diagnosticSummary`.
fn manifest_summary(candidate: Option<&ManifestCandidate>) -> String {
    let Some(candidate) = candidate else {
        return "none".into();
    };
    format!(
        "client={} media={}p container=hls bitrate={}kbps host={}",
        candidate.client,
        candidate.height,
        candidate.bandwidth / 1_000,
        parse_url(&candidate.selected_variant_url).map_or_else(|| "unknown".into(), |parsed| parsed.host)
    )
}

/// `selectSingleUrlManifest`: the master playlist (its variants carry video only).
pub fn select_single_url_manifest(best_manifest: Option<&ManifestCandidate>) -> Option<String> {
    best_manifest
        .map(|manifest| manifest.manifest_url.clone())
        .filter(|url| !url.trim().is_empty())
}

/// `InAppYouTubeExtractor` with the desktop `TrailerExtractionPlatform`.
#[derive(Clone)]
pub struct InAppYouTubeExtractor {
    client: HttpClient,
    probe: HttpClient,
    base: String,
}

impl InAppYouTubeExtractor {
    /// The extraction (`httpClient`) and probe (`probeClient`) clients. They do not follow the
    /// app's IPv4-only setting, as upstream builds its own clients; the system resolver already
    /// orders addresses like libmpv (`playerAlignedDns`).
    pub fn new() -> Result<Self, String> {
        let config = NetConfig {
            ipv4_only: false,
            timeout: TRAILER_REQUEST_TIMEOUT,
            user_agent: default_headers()[1].1.clone(),
        };
        let client = HttpClient::new(config.clone()).map_err(|error| error.to_string())?;
        let probe = HttpClient::with_read_timeout(config, PROBE_TIMEOUT, PROBE_TIMEOUT)
            .map_err(|error| error.to_string())?;
        Ok(Self {
            client,
            probe,
            base: YOUTUBE_BASE.into(),
        })
    }

    #[cfg(test)]
    fn with_base(base: &str) -> Self {
        let mut extractor = Self::new().unwrap();
        extractor.base = base.trim_end_matches('/').to_owned();
        extractor
    }

    /// `extractPlaybackSource`.
    pub async fn extract_playback_source(&self, youtube_url: &str) -> Option<TrailerPlaybackSource> {
        self.extract(youtube_url, false).await
    }

    /// `extractSingleUrl`: one URL with video and audio together.
    pub async fn extract_single_url(&self, youtube_url: &str) -> Option<String> {
        self.extract(youtube_url, true)
            .await
            .map(|source| source.video_url)
    }

    async fn extract(&self, youtube_url: &str, single_url: bool) -> Option<TrailerPlaybackSource> {
        if youtube_url.trim().is_empty() {
            diagnostic("blocked stage=input reason=blank_url");
            return None;
        }
        let result = tokio::time::timeout(EXTRACTOR_TIMEOUT, self.extract_internal(youtube_url, single_url))
            .await
            .unwrap_or_else(|_| Err("Timed out waiting for 30000 ms".into()));
        match result {
            Ok(source) => source,
            Err(message) => {
                diagnostic(format!("blocked stage=extraction message={message}"));
                log::warn!(
                    "Trailer extractor failed for {}: {}",
                    nuvio_net::redact_url(youtube_url),
                    nuvio_net::redact_text(&message)
                );
                None
            }
        }
    }

    /// `performRequest`.
    async fn perform_request(
        &self,
        url: &str,
        method: &str,
        headers: &[(String, String)],
        body: Option<String>,
    ) -> Result<RawResponse, String> {
        self.client
            .request(method, url, headers, body, TRAILER_REQUEST_TIMEOUT)
            .await
            .map_err(|error| error.to_string())
    }

    async fn extract_internal(
        &self,
        youtube_url: &str,
        single_url: bool,
    ) -> Result<Option<TrailerPlaybackSource>, String> {
        let Some(video_id) = extract_video_id(youtube_url) else {
            diagnostic("blocked stage=input reason=invalid_youtube_url");
            return Ok(None);
        };
        diagnostic(format!("extract start videoId={video_id}"));
        let watch_url = format!("{}/watch?v={video_id}&hl=en", self.base);
        let watch = self
            .perform_request(&watch_url, "GET", &default_headers(), None)
            .await?;
        if !watch.ok() {
            return Err(format!("Failed to fetch watch page ({})", watch.status));
        }
        diagnostic(format!(
            "watch ok status={} bytes={}",
            watch.status,
            watch.body.len()
        ));
        let api_key = API_KEY_REGEX
            .captures(&watch.body)
            .and_then(|captures| captures.get(1))
            .map(|value| value.as_str().to_owned())
            .ok_or("Unable to extract INNERTUBE_API_KEY")?;
        let visitor_data = VISITOR_DATA_REGEX
            .captures(&watch.body)
            .and_then(|captures| captures.get(1))
            .map(|value| value.as_str().to_owned());

        let mut progressive = Vec::new();
        let mut adaptive_video = Vec::new();
        let mut adaptive_audio = Vec::new();
        let mut manifest_urls: Vec<(String, i32, String)> = Vec::new();
        for client in clients() {
            let counts = (
                progressive.len(),
                adaptive_video.len(),
                adaptive_audio.len(),
                manifest_urls.len(),
            );
            let result = self
                .collect_client(
                    &api_key,
                    &video_id,
                    &client,
                    visitor_data.as_deref(),
                    &mut progressive,
                    &mut adaptive_video,
                    &mut adaptive_audio,
                    &mut manifest_urls,
                )
                .await;
            match result {
                Ok(()) => diagnostic(format!(
                    "client={} ok progressive={} video={} audio={} hls={}",
                    client.key,
                    progressive.len() - counts.0,
                    adaptive_video.len() - counts.1,
                    adaptive_audio.len() - counts.2,
                    manifest_urls.len() - counts.3
                )),
                Err(message) => diagnostic(format!(
                    "blocked stage=client client={} message={message}",
                    client.key
                )),
            }
        }
        if manifest_urls.is_empty()
            && progressive.is_empty()
            && adaptive_video.is_empty()
            && adaptive_audio.is_empty()
        {
            diagnostic("blocked stage=candidates reason=no_streams");
            return Ok(None);
        }

        let mut best_manifest: Option<ManifestCandidate> = None;
        for (client_key, priority, manifest_url) in &manifest_urls {
            match self.parse_hls_manifest(manifest_url).await {
                Ok(Some(variant)) => {
                    let candidate = ManifestCandidate {
                        client: client_key.clone(),
                        priority: *priority,
                        manifest_url: manifest_url.clone(),
                        selected_variant_url: variant.url,
                        height: variant.height,
                        bandwidth: variant.bandwidth,
                    };
                    let better = best_manifest.as_ref().is_none_or(|best| {
                        candidate.height > best.height
                            || (candidate.height == best.height && candidate.bandwidth > best.bandwidth)
                    });
                    if better {
                        best_manifest = Some(candidate);
                    }
                }
                Ok(None) => {}
                Err(message) => {
                    diagnostic(format!("blocked stage=hls client={client_key} message={message}"))
                }
            }
        }

        let best_progressive = sort_candidates(&progressive).into_iter().next();
        if single_url {
            if let Some(url) = select_single_url_manifest(best_manifest.as_ref()) {
                return Ok(Some(TrailerPlaybackSource {
                    video_url: url,
                    audio_url: None,
                }));
            }
            return Ok(self
                .build_playback_source(None, best_progressive.as_ref(), None, None)
                .await);
        }
        let supported_video: Vec<_> = adaptive_video
            .into_iter()
            .filter(supports_separate_video)
            .collect();
        let supported_audio: Vec<_> = adaptive_audio
            .into_iter()
            .filter(supports_separate_audio)
            .collect();
        let best_video = pick_best_for_client(&supported_video, PREFERRED_SEPARATE_CLIENT);
        let best_audio = pick_best_for_client(&supported_audio, PREFERRED_SEPARATE_CLIENT);
        diagnostic(format!(
            "candidates progressive={} hls={} supportedVideo={} supportedAudio={}",
            progressive.len(),
            manifest_urls.len(),
            supported_video.len(),
            supported_audio.len()
        ));
        diagnostic(format!("best video={}", stream_summary(best_video.as_ref())));
        diagnostic(format!("best audio={}", stream_summary(best_audio.as_ref())));
        diagnostic(format!(
            "best progressive={}",
            stream_summary(best_progressive.as_ref())
        ));
        diagnostic(format!("best hls={}", manifest_summary(best_manifest.as_ref())));
        Ok(self
            .build_playback_source(
                best_manifest.as_ref(),
                best_progressive.as_ref(),
                best_video.as_ref(),
                best_audio.as_ref(),
            )
            .await)
    }

    /// One client of the `CLIENTS` loop: candidates are added as they are read, so a failure
    /// part-way keeps what came before it.
    #[allow(clippy::too_many_arguments)]
    async fn collect_client(
        &self,
        api_key: &str,
        video_id: &str,
        client: &YouTubeClient,
        visitor_data: Option<&str>,
        progressive: &mut Vec<StreamCandidate>,
        adaptive_video: &mut Vec<StreamCandidate>,
        adaptive_audio: &mut Vec<StreamCandidate>,
        manifest_urls: &mut Vec<(String, i32, String)>,
    ) -> Result<(), String> {
        let response = self
            .fetch_player_response(api_key, video_id, client, visitor_data)
            .await?;
        let streaming_data = object_value(&response, "streamingData").ok_or("missing streamingData")?;
        if let Some(hls) = string_value(streaming_data, "hlsManifestUrl").filter(|url| !url.trim().is_empty())
        {
            manifest_urls.push((client.key.into(), client.priority, hls));
        }
        let candidate = |format: &Map<String, Value>, url: String, mime_type: String| {
            let height = number_value(format, "height")
                .or_else(|| {
                    parse_quality_label(string_value(format, "qualityLabel").as_deref()).map(f64::from)
                })
                .unwrap_or(0.0) as i32;
            let fps = number_value(format, "fps").unwrap_or(0.0) as i32;
            let bitrate = number_value(format, "bitrate")
                .or_else(|| number_value(format, "averageBitrate"))
                .unwrap_or(0.0);
            StreamCandidate {
                client: client.key.into(),
                priority: client.priority,
                has_n: has_n_param(&url),
                url,
                score: video_score(height, fps, bitrate),
                bitrate: bitrate as i64,
                ext: ext_of(&mime_type, "mp4"),
                mime_type,
                height,
                fps,
                is_default_audio_track: true,
            }
        };
        for format in list_object_value(streaming_data, "formats") {
            let Some(url) = string_value(format, "url") else {
                continue;
            };
            let mime_type = string_value(format, "mimeType").unwrap_or_default();
            if !mime_type.contains("video/") && !mime_type.trim().is_empty() {
                continue;
            }
            progressive.push(candidate(format, url, mime_type));
        }
        for format in list_object_value(streaming_data, "adaptiveFormats") {
            let Some(url) = string_value(format, "url") else {
                continue;
            };
            let mime_type = string_value(format, "mimeType").unwrap_or_default();
            if mime_type.contains("video/") {
                adaptive_video.push(candidate(format, url, mime_type));
            } else if mime_type.contains("audio/") {
                let bitrate = number_value(format, "bitrate")
                    .or_else(|| number_value(format, "averageBitrate"))
                    .unwrap_or(0.0);
                let sample_rate = number_value(format, "audioSampleRate").unwrap_or(0.0);
                // Multi-language uploads expose each dub as its own entry with
                // `audioTrack.audioIsDefault`; entries without `audioTrack` are the only audio.
                let is_default = object_value(format, "audioTrack")
                    .and_then(|track| boolean_value(track, "audioIsDefault"))
                    .unwrap_or(true);
                adaptive_audio.push(StreamCandidate {
                    client: client.key.into(),
                    priority: client.priority,
                    has_n: has_n_param(&url),
                    url,
                    score: audio_score(bitrate, sample_rate),
                    bitrate: bitrate as i64,
                    ext: ext_of(&mime_type, "m4a"),
                    mime_type,
                    height: 0,
                    fps: 0,
                    is_default_audio_track: is_default,
                });
            }
        }
        Ok(())
    }

    /// `fetchPlayerResponse`.
    async fn fetch_player_response(
        &self,
        api_key: &str,
        video_id: &str,
        client: &YouTubeClient,
        visitor_data: Option<&str>,
    ) -> Result<Map<String, Value>, String> {
        let endpoint = format!(
            "{}/youtubei/v1/player?key={}",
            self.base,
            encode_url_component(api_key)
        );
        let mut headers = default_headers();
        headers.retain(|(name, _)| name != "user-agent");
        headers.extend([
            ("content-type".to_owned(), "application/json".to_owned()),
            ("origin".to_owned(), "https://www.youtube.com".to_owned()),
            ("x-youtube-client-name".to_owned(), client.id.to_owned()),
            ("x-youtube-client-version".to_owned(), client.version.to_owned()),
            ("user-agent".to_owned(), client.user_agent.to_owned()),
        ]);
        if let Some(visitor) = visitor_data.filter(|value| !value.trim().is_empty()) {
            headers.push(("x-goog-visitor-id".into(), visitor.into()));
        }
        let payload = json!({
            "videoId": video_id,
            "contentCheckOk": true,
            "racyCheckOk": true,
            "context": { "client": client.context },
            "playbackContext": {
                "contentPlaybackContext": { "html5Preference": "HTML5_PREF_WANTS" },
            },
        });
        let response = self
            .perform_request(&endpoint, "POST", &headers, Some(payload.to_string()))
            .await?;
        if !response.ok() {
            let preview: String = response.body.chars().take(200).collect();
            return Err(format!(
                "player API {} failed ({}): {preview}",
                client.key, response.status
            ));
        }
        let parsed: Value = serde_json::from_str(&response.body).map_err(|error| error.to_string())?;
        Ok(match parsed {
            Value::Object(object) => object,
            _ => Map::new(),
        })
    }

    /// `parseHlsManifest`: the highest variant (height, then bandwidth, then width).
    async fn parse_hls_manifest(&self, manifest_url: &str) -> Result<Option<ManifestBestVariant>, String> {
        let response = self
            .perform_request(manifest_url, "GET", &default_headers(), None)
            .await?;
        if !response.ok() {
            return Err(format!("Failed to fetch HLS manifest ({})", response.status));
        }
        Ok(best_hls_variant(manifest_url, &response.body))
    }

    /// `buildPlaybackSource` (desktop).
    async fn build_playback_source(
        &self,
        best_manifest: Option<&ManifestCandidate>,
        best_progressive: Option<&StreamCandidate>,
        best_video: Option<&StreamCandidate>,
        best_audio: Option<&StreamCandidate>,
    ) -> Option<TrailerPlaybackSource> {
        let best_combined_is_manifest = best_manifest.is_some_and(|manifest| {
            best_progressive.is_none_or(|progressive| manifest.height > progressive.height)
        });
        let prefer_manifest_playback = best_manifest.is_some_and(|manifest| {
            best_video.is_none_or(|video| manifest.height >= video.height && !cfg!(windows))
        });
        let combined_url = if best_combined_is_manifest {
            best_manifest.map(|manifest| manifest.manifest_url.clone())
        } else {
            best_progressive.map(|progressive| progressive.url.clone())
        };
        let separated_video_url = if prefer_manifest_playback {
            None
        } else if let Some(video) = best_video {
            self.resolve_reachable_url(&video.url).await
        } else {
            None
        };
        if !prefer_manifest_playback && best_video.is_some() && separated_video_url.is_none() {
            diagnostic(format!(
                "blocked stage=video_probe candidate={}",
                stream_summary(best_video)
            ));
        }
        let separated_audio_url = match (&separated_video_url, best_audio) {
            (Some(url), Some(audio)) if !url.trim().is_empty() => {
                self.resolve_reachable_url(&audio.url).await
            }
            _ => None,
        };
        if separated_video_url.is_some() && best_audio.is_some() && separated_audio_url.is_none() {
            diagnostic(format!(
                "blocked stage=audio_probe candidate={}",
                stream_summary(best_audio)
            ));
        }
        let use_separated = separated_video_url.is_some() && separated_audio_url.is_some();
        let combined_candidate_url = match (&combined_url, use_separated) {
            (Some(url), false) => self.resolve_reachable_url(url).await,
            _ => None,
        };
        let video_url = if use_separated {
            separated_video_url.clone()
        } else {
            combined_candidate_url.clone().or(separated_video_url.clone())
        };
        let Some(video_url) = video_url else {
            diagnostic("blocked stage=source reason=no_reachable_video");
            return None;
        };
        let audio_url = separated_audio_url.filter(|_| use_separated);
        let mode = if use_separated {
            "adaptive_separate"
        } else if combined_candidate_url.is_some() && best_combined_is_manifest {
            "hls"
        } else if combined_candidate_url.is_some() {
            "combined_fallback"
        } else {
            "adaptive_video_only"
        };
        diagnostic(format!("selected mode={mode}"));
        diagnostic(format!("source videoUrl={video_url}"));
        diagnostic(format!(
            "source audioUrl={}",
            audio_url.as_deref().unwrap_or("none")
        ));
        Some(TrailerPlaybackSource { video_url, audio_url })
    }

    /// `resolveReachableUrlOrNull`: googlevideo URLs are probed, together with their mirror
    /// hosts from `mn` (the first reachable one within 4 s wins); other URLs pass as they are.
    async fn resolve_reachable_url(&self, url: &str) -> Option<String> {
        if !url.contains("googlevideo.com") {
            diagnostic("probe skipped reason=non_googlevideo");
            return Some(url.to_owned());
        }
        let candidates = mirror_candidates(url)?;
        if candidates.len() == 1 {
            let reachable = self.is_url_reachable(&candidates[0]).await;
            diagnostic(format!(
                "probe {} candidates=1",
                if reachable { "ok" } else { "failed" }
            ));
            return reachable.then(|| candidates[0].clone());
        }
        let mut probes: FuturesUnordered<_> = candidates
            .iter()
            .map(|candidate| async move { self.is_url_reachable(candidate).await.then(|| candidate.clone()) })
            .collect();
        let selected = tokio::time::timeout(PROBE_RACE_TIMEOUT, async {
            while let Some(result) = probes.next().await {
                if result.is_some() {
                    return result;
                }
            }
            // Every probe failed: wait out the race, as the deferred is never completed.
            std::future::pending::<Option<String>>().await
        })
        .await
        .ok()
        .flatten();
        diagnostic(format!(
            "probe {} candidates={}",
            if selected.is_some() { "ok" } else { "failed" },
            candidates.len()
        ));
        selected
    }

    /// `isUrlReachable`: the first and last 64 KiB (from `clen`) must answer 206; without a
    /// size, byte 0 may also answer 2xx.
    async fn is_url_reachable(&self, url: &str) -> bool {
        let source_size = reqwest_free_query(url, "clen")
            .and_then(|value| value.parse::<i64>().ok())
            .filter(|size| *size > 0);
        let ranges: Vec<(i64, i64)> = match source_size {
            Some(size) => {
                let mut ranges = vec![(0, 65_535.min(size - 1)), ((size - 65_536).max(0), size - 1)];
                ranges.dedup();
                ranges
            }
            None => vec![(0, 0)],
        };
        for (start, end) in ranges {
            let status = self
                .probe
                .range_status(url, &default_headers(), start as u64, end as u64)
                .await;
            let reachable = status.is_some_and(|status| {
                status == 206 || (source_size.is_none() && start == 0 && (200..=299).contains(&status))
            });
            if !reachable {
                diagnostic(format!(
                    "probe range rejected requested={start}-{end} status={status:?}"
                ));
                return false;
            }
        }
        true
    }
}

/// `supportsSeparateVideo`: every container on Windows, MP4 elsewhere.
fn supports_separate_video(candidate: &StreamCandidate) -> bool {
    cfg!(windows) || candidate.ext == "mp4"
}

/// `supportsSeparateAudio`: every container on Windows, M4A elsewhere.
fn supports_separate_audio(candidate: &StreamCandidate) -> bool {
    cfg!(windows) || candidate.ext == "m4a"
}

/// A decoded query value of a well-formed URL (`HttpUrl.queryParameter`).
fn reqwest_free_query(url: &str, key: &str) -> Option<String> {
    let parsed = url::Url::parse(url).ok()?;
    parsed
        .query_pairs()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value.into_owned())
}

/// The URL and its mirror hosts: `rrN---` takes the mirror's index and the `sn-…` label the
/// mirror's name, for every `mn` entry that changes the host.
fn mirror_candidates(url: &str) -> Option<Vec<String>> {
    let parsed = url::Url::parse(url).ok()?;
    let host = parsed.host_str()?.to_owned();
    let servers: Vec<String> = reqwest_free_query(url, "mn")
        .map(|value| {
            value
                .split(',')
                .map(str::trim)
                .filter(|server| !server.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let mut candidates = vec![url.to_owned()];
    for (index, server) in servers.iter().enumerate() {
        let alternate = RR_HOST_REGEX.replace(&host, format!("rr{}---", index + 1).as_str());
        let alternate = SN_HOST_REGEX.replace(&alternate, server.as_str()).into_owned();
        if alternate != host {
            let mut mirror = parsed.clone();
            if mirror.set_host(Some(&alternate)).is_ok() {
                let mirror = mirror.to_string();
                if !candidates.contains(&mirror) {
                    candidates.push(mirror);
                }
            }
        }
    }
    Some(candidates)
}

/// The variant `parseHlsManifest` keeps from a playlist body.
fn best_hls_variant(manifest_url: &str, body: &str) -> Option<ManifestBestVariant> {
    let lines: Vec<&str> = body
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    let mut best: Option<ManifestBestVariant> = None;
    for (index, line) in lines.iter().enumerate() {
        if !line.starts_with("#EXT-X-STREAM-INF:") {
            continue;
        }
        let attrs = parse_hls_attribute_list(line);
        let Some(next) = lines.get(index + 1) else {
            continue;
        };
        if next.starts_with('#') {
            continue;
        }
        let (width, height) = parse_resolution(attrs.get("RESOLUTION").map_or("", String::as_str));
        let bandwidth = attrs
            .get("BANDWIDTH")
            .and_then(|value| value.parse().ok())
            .unwrap_or(0);
        let candidate = ManifestBestVariant {
            url: absolutize_url(manifest_url, next),
            width,
            height,
            bandwidth,
        };
        let better = best.as_ref().is_none_or(|best| {
            candidate.height > best.height
                || (candidate.height == best.height && candidate.bandwidth > best.bandwidth)
                || (candidate.height == best.height
                    && candidate.bandwidth == best.bandwidth
                    && candidate.width > best.width)
        });
        if better {
            best = Some(candidate);
        }
    }
    best
}

struct CachedPlaybackSource {
    source: TrailerPlaybackSource,
    cached_at: Instant,
}

/// `TrailerPlaybackResolver`: resolved sources stay cached for 10 minutes per YouTube URL.
pub struct TrailerPlaybackResolver {
    extractor: InAppYouTubeExtractor,
    cache: Mutex<HashMap<String, CachedPlaybackSource>>,
}

impl TrailerPlaybackResolver {
    pub fn new() -> Result<Self, String> {
        Ok(Self {
            extractor: InAppYouTubeExtractor::new()?,
            cache: Mutex::new(HashMap::new()),
        })
    }

    /// `resolveFromYouTubeUrl`.
    pub async fn resolve_from_youtube_url(&self, youtube_url: &str) -> Option<TrailerPlaybackSource> {
        if youtube_url.trim().is_empty() {
            return None;
        }
        {
            let mut cache = self.cache.lock().await;
            cache.retain(|_, entry| entry.cached_at.elapsed() < PLAYBACK_CACHE_TTL);
            if let Some(cached) = cache.get(youtube_url) {
                diagnostic(format!(
                    "cache hit ageMs={}",
                    cached.cached_at.elapsed().as_millis()
                ));
                return Some(cached.source.clone());
            }
        }
        let source = self.extractor.extract_playback_source(youtube_url).await?;
        self.cache.lock().await.insert(
            youtube_url.to_owned(),
            CachedPlaybackSource {
                source: source.clone(),
                cached_at: Instant::now(),
            },
        );
        Some(source)
    }

    /// `resolveSingleUrlFromYouTubeUrl`: not cached.
    pub async fn resolve_single_url_from_youtube_url(&self, youtube_url: &str) -> Option<String> {
        if youtube_url.trim().is_empty() {
            return None;
        }
        self.extractor.extract_single_url(youtube_url).await
    }
}

#[cfg(test)]
mod tests;
