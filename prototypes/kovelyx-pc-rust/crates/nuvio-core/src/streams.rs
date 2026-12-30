//! Stream models (`StreamModels.kt`).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::badges::StreamBadge;

#[derive(Clone, PartialEq, Eq)]
pub struct AddonSubtitle {
    pub id: String,
    pub url: String,
    pub language: String,
    /// `AddonSubtitle.display`: language label and addon name (or the stream subtitle name).
    pub display: String,
    pub source: String,
    pub label: Option<String>,
    pub title: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamSubtitle {
    pub url: String,
    pub language: String,
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headers: Option<BTreeMap<String, String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamProxyHeaders {
    pub request: Option<BTreeMap<String, String>>,
    pub response: Option<BTreeMap<String, String>>,
}

/// `toStreamClearKeys` (`StreamClearKeys.kt:16-44`): normalizes `behaviorHints.clearKeys`
/// (an object `{kid: key}`, an array `[{kid, k}]` or a `kid:key,kid:key` string) to lowercase
/// hex `kid:key` pairs, dropping invalid/duplicate pairs. The keys are secret: never log them.
pub fn normalize_stream_clear_keys_value(value: Option<&Value>) -> Option<String> {
    let mut raw_pairs: Vec<(String, Option<String>)> = Vec::new();
    match value {
        Some(Value::String(text)) => {
            for part in text.split([',', ';']) {
                let (kid, key) = part.split_once(':').unwrap_or((part, ""));
                raw_pairs.push((kid.to_owned(), Some(key.to_owned())));
            }
        }
        Some(Value::Object(map)) => {
            for (kid, key) in map {
                raw_pairs.push((
                    kid.clone(),
                    match key {
                        Value::String(text) => Some(text.clone()),
                        Value::Number(number) => Some(number.to_string()),
                        Value::Bool(value) => Some(value.to_string()),
                        _ => None,
                    },
                ));
            }
        }
        Some(Value::Array(entries)) => {
            for entry in entries {
                let Some(object) = entry.as_object() else {
                    continue;
                };
                let primitive = |name: &str| {
                    object.get(name).and_then(|value| match value {
                        Value::String(text) => Some(text.clone()),
                        Value::Number(number) => Some(number.to_string()),
                        Value::Bool(value) => Some(value.to_string()),
                        _ => None,
                    })
                };
                raw_pairs.push((primitive("kid").unwrap_or_default(), primitive("k")));
            }
        }
        _ => return None,
    }
    let mut pairs: Vec<String> = Vec::new();
    for (kid, key) in raw_pairs {
        if let (Some(kid), Some(key)) = (clear_key_hex(&kid), key.as_deref().and_then(clear_key_hex)) {
            let pair = format!("{kid}:{key}");
            if !pairs.contains(&pair) {
                pairs.push(pair);
            }
        }
    }
    (!pairs.is_empty()).then(|| pairs.join(","))
}

/// String-only `toStreamClearKeys` input (`kid:key,kid:key` / `;` separated).
pub fn normalize_stream_clear_keys(raw: &str) -> Option<String> {
    normalize_stream_clear_keys_value(Some(&Value::String(raw.to_owned())))
}

fn clear_key_hex(value: &str) -> Option<String> {
    use base64::Engine;

    let text = value.trim();
    let hex: String = text.chars().filter(|character| *character != '-').collect();
    if hex.len() == 32 && hex.chars().all(|character| character.is_ascii_hexdigit()) {
        return Some(hex.to_ascii_lowercase());
    }
    let normalized = text.replace('+', "-").replace('/', "_");
    let data = normalized.trim_end_matches('=');
    if data.contains('=') {
        return None;
    }
    let padding = normalized.len().saturating_sub(data.len());
    let canonical_padding = match data.len() % 4 {
        0 => 0,
        2 => 2,
        3 => 1,
        _ => return None,
    };
    if padding != 0 && padding != canonical_padding {
        return None;
    }
    let engine = base64::engine::GeneralPurpose::new(
        &base64::alphabet::URL_SAFE,
        base64::engine::GeneralPurposeConfig::new()
            .with_decode_padding_mode(base64::engine::DecodePaddingMode::Indifferent),
    );
    let bytes = engine.decode(normalized.as_bytes()).ok()?;
    (bytes.len() == 16).then(|| bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamBehaviorHints {
    pub binge_group: Option<String>,
    pub not_web_ready: bool,
    pub video_hash: Option<String>,
    pub video_size: Option<i64>,
    pub filename: Option<String>,
    pub proxy_headers: Option<StreamProxyHeaders>,
    /// ClearKey DRM pairs as `kid:key,kid:key` hex (upstream `StreamBehaviorHints.clearKeys`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clear_keys: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamServerItemRef {
    pub connection_id: String,
    pub item_id: String,
}

/// `ServerPlaybackTarget`: a media-server candidate that must be prepared before playback.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamServerTarget {
    pub item: StreamServerItemRef,
    pub media_source_id: Option<String>,
}

/// A stream returned by an addon (`StreamItem`). Debrid `clientResolve`, Usenet and server
/// targets are kept as raw data until their milestones (M3) wire them up.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct StreamItem {
    pub name: Option<String>,
    pub title: Option<String>,
    pub description: Option<String>,
    pub url: Option<String>,
    pub info_hash: Option<String>,
    pub file_idx: Option<i32>,
    pub external_url: Option<String>,
    pub yt_id: Option<String>,
    pub sources: Vec<String>,
    /// Set by scraper sources; addon streams leave it empty and group under the addon name.
    #[serde(default)]
    pub source_name: Option<String>,
    pub addon_name: String,
    pub addon_id: String,
    pub addon_logo: Option<String>,
    pub stream_type: Option<String>,
    pub behavior_hints: StreamBehaviorHints,
    pub external_subtitles: Vec<StreamSubtitle>,
    /// Badges from the addon plus the ones matched by the imported `StreamBadgeRules`.
    #[serde(default)]
    pub badges: Vec<StreamBadge>,
    /// An NZB to play through the Usenet engine, from an addon or the built-in indexer search.
    pub nzb_url: Option<String>,
    /// `nzbServers`: the NNTP servers the engine reads `nzb_url`'s articles from.
    #[serde(default)]
    pub nzb_servers: Vec<String>,
    /// `fileMustInclude`: selects the file of a multi-file NZB whose name contains this.
    #[serde(default)]
    pub file_must_include: Option<String>,
    /// `publishedAt`: when a built-in Usenet release was posted, in epoch ms, if its indexer said.
    #[serde(default)]
    pub published_at: Option<i64>,
    /// `usenetSeason` / `usenetEpisode`: the season and episode a built-in Usenet release was
    /// searched by, when the episode's own numbering differs (an anime catalog's); its file in a
    /// pack is chosen by these.
    #[serde(default)]
    pub usenet_season: Option<i32>,
    #[serde(default)]
    pub usenet_episode: Option<i32>,
    /// `clientResolve`.
    #[serde(default)]
    pub client_resolve: Option<StreamClientResolve>,
    /// `debridCacheStatus`: the local cache check of a torrent result.
    #[serde(default)]
    pub debrid_cache_status: Option<StreamDebridCacheStatus>,
    /// `debridResolved`: `url` came from Nuvio's own debrid resolver, not from the addon.
    #[serde(default)]
    pub debrid_resolved: bool,
    /// `serverTarget`: a media-server candidate prepared through `ServerPlayback`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_target: Option<StreamServerTarget>,
}

/// `StreamDebridCacheState`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum StreamDebridCacheState {
    Checking,
    Cached,
    NotCached,
    Unknown,
}

/// `StreamDebridCacheStatus`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamDebridCacheStatus {
    pub provider_id: String,
    pub provider_name: String,
    pub state: StreamDebridCacheState,
    #[serde(default)]
    pub cached_name: Option<String>,
    #[serde(default)]
    pub cached_size: Option<i64>,
}

/// `StreamClientResolve`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct StreamClientResolve {
    #[serde(rename = "type")]
    pub kind: Option<String>,
    pub info_hash: Option<String>,
    pub file_idx: Option<i32>,
    pub magnet_uri: Option<String>,
    pub sources: Vec<String>,
    pub torrent_name: Option<String>,
    pub filename: Option<String>,
    pub media_type: Option<String>,
    pub media_id: Option<String>,
    pub media_only_id: Option<String>,
    pub title: Option<String>,
    pub season: Option<i32>,
    pub episode: Option<i32>,
    pub service: Option<String>,
    pub service_index: Option<i32>,
    pub service_extension: Option<String>,
    pub is_cached: Option<bool>,
    pub stream: Option<StreamClientResolveStream>,
}

impl StreamClientResolve {
    /// `isDirectDebridCandidate`: a cached `debrid` result naming its service.
    pub fn is_direct_debrid_candidate(&self) -> bool {
        self.kind
            .as_deref()
            .is_some_and(|kind| kind.eq_ignore_ascii_case("debrid"))
            && self
                .service
                .as_deref()
                .is_some_and(|service| !service.trim().is_empty())
            && self.is_cached == Some(true)
    }
}

/// `StreamClientResolveStream`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct StreamClientResolveStream {
    pub raw: Option<StreamClientResolveRaw>,
}

/// `StreamClientResolveRaw`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct StreamClientResolveRaw {
    pub torrent_name: Option<String>,
    pub filename: Option<String>,
    pub size: Option<i64>,
    pub folder_size: Option<i64>,
    pub tracker: Option<String>,
    pub indexer: Option<String>,
    pub network: Option<String>,
    pub parsed: Option<StreamClientResolveParsed>,
}

/// `StreamClientResolveParsed`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct StreamClientResolveParsed {
    pub raw_title: Option<String>,
    pub parsed_title: Option<String>,
    pub year: Option<i32>,
    pub resolution: Option<String>,
    pub seasons: Vec<i32>,
    pub episodes: Vec<i32>,
    pub quality: Option<String>,
    pub hdr: Vec<String>,
    pub codec: Option<String>,
    pub audio: Vec<String>,
    pub channels: Vec<String>,
    pub languages: Vec<String>,
    pub group: Option<String>,
    pub network: Option<String>,
    pub edition: Option<String>,
    pub duration: Option<i64>,
    pub bit_depth: Option<String>,
    pub extended: Option<bool>,
    pub theatrical: Option<bool>,
    pub remastered: Option<bool>,
    pub unrated: Option<bool>,
}

fn is_magnet(value: &str) -> bool {
    value.trim_start().to_ascii_lowercase().starts_with("magnet:")
}

fn is_torrent_scheme(value: &str) -> bool {
    value.trim_start().to_ascii_lowercase().starts_with("torrent://")
}

/// `normalizedInfoHash`.
fn normalized_info_hash(value: Option<&str>) -> Option<String> {
    value.map(str::trim).filter(|v| !v.is_empty()).map(str::to_string)
}

/// `isValidInfoHash`: 40 hex or 32 base32 characters.
fn is_valid_info_hash(value: &str) -> bool {
    (value.len() == 40 && value.chars().all(|c| c.is_ascii_hexdigit()))
        || (value.len() == 32
            && value
                .chars()
                .all(|c| ('2'..='7').contains(&c) || c.to_ascii_lowercase().is_ascii_lowercase()))
}

/// `extractBtihInfoHash`.
fn extract_btih_info_hash(value: Option<&str>) -> Option<String> {
    let raw = value?.trim();
    if !raw.to_ascii_lowercase().starts_with("magnet:") {
        return None;
    }
    let start = raw.to_ascii_lowercase().find("btih:")? + "btih:".len();
    let end = raw[start..].find('&').map_or(raw.len(), |i| start + i);
    normalized_info_hash(Some(&raw[start..end]))
}

/// `extractTorrentSchemeInfoHash`.
fn extract_torrent_scheme_info_hash(value: Option<&str>) -> Option<String> {
    let raw = value?.trim_start();
    let rest = raw.get("torrent://".len()..)?;
    let hash = rest.split('/').next()?.split('?').next()?.trim();
    is_valid_info_hash(hash).then(|| hash.to_string())
}

/// `extractTorrentSchemeFileIdx`.
fn extract_torrent_scheme_file_idx(value: Option<&str>) -> Option<i32> {
    let raw = value?.trim_start();
    let path = raw.get("torrent://".len()..)?.split('?').next()?;
    let (_, segment) = path.split_once('/')?;
    let segment = segment.trim();
    if segment.is_empty() || !segment.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    segment.parse().ok()
}

/// `normalizeStreamType`.
pub fn normalize_stream_type(raw: Option<&str>) -> Option<String> {
    raw.map(|value| value.trim().to_lowercase())
        .filter(|value| !value.is_empty())
}

impl StreamItem {
    /// `streamLabel`.
    pub fn label(&self) -> &str {
        self.name
            .as_deref()
            .filter(|name| !name.trim().is_empty())
            .unwrap_or("Stream")
    }

    /// `directPlaybackUrl`.
    pub fn direct_playback_url(&self) -> Option<&str> {
        self.url.as_deref().map(str::trim).filter(|url| !url.is_empty())
    }

    /// `playableDirectUrl`: a URL a player can open (no magnet or `torrent://`).
    pub fn playable_direct_url(&self) -> Option<&str> {
        self.direct_playback_url()
            .filter(|url| !is_magnet(url) && !is_torrent_scheme(url))
    }

    /// `externalOpenUrl`.
    pub fn external_open_url(&self) -> Option<&str> {
        self.external_url
            .as_deref()
            .map(str::trim)
            .filter(|url| !url.is_empty() && !is_magnet(url) && !is_torrent_scheme(url))
    }

    /// `isUsenet`: an NZB with no direct URL yet.
    pub fn is_usenet(&self) -> bool {
        self.nzb_url.as_deref().is_some_and(|nzb| !nzb.trim().is_empty())
            && self.url.as_deref().is_none_or(|url| url.trim().is_empty())
    }

    /// `shouldOpenExternally`.
    pub fn should_open_externally(&self) -> bool {
        !self.is_usenet()
            && self.url.as_deref().is_none_or(|u| u.trim().is_empty())
            && self.info_hash.as_deref().is_none_or(|h| h.trim().is_empty())
            && self.client_resolve.is_none()
            && self.external_open_url().is_some()
    }

    /// `isDirectDebridStream`.
    pub fn is_direct_debrid_stream(&self) -> bool {
        self.client_resolve
            .as_ref()
            .is_some_and(StreamClientResolve::is_direct_debrid_candidate)
    }

    /// `isInstalledAddonStream`: the `addon:` instance id of an installed addon.
    pub fn is_installed_addon_stream(&self) -> bool {
        self.addon_id.starts_with("addon:")
    }

    /// `isTorrentStream`: an info hash, magnet or `torrent://` that is not Usenet or direct debrid.
    pub fn is_torrent(&self) -> bool {
        !self.is_usenet()
            && !self.is_direct_debrid_stream()
            && (self.info_hash.as_deref().is_some_and(|h| !h.trim().is_empty())
                || [self.url.as_deref(), self.external_url.as_deref()]
                    .into_iter()
                    .flatten()
                    .any(|value| is_magnet(value) || is_torrent_scheme(value)))
    }

    /// `isCachedDebridTorrentStream`.
    pub fn is_cached_debrid_torrent_stream(&self) -> bool {
        self.is_torrent()
            && self
                .debrid_cache_status
                .as_ref()
                .is_some_and(|status| status.state == StreamDebridCacheState::Cached)
    }

    /// `needsLocalDebridResolve`: a torrent without a playable URL.
    pub fn needs_local_debrid_resolve(&self) -> bool {
        self.is_torrent() && self.playable_direct_url().is_none()
    }

    /// `isAddonDebridCandidate`.
    pub fn is_addon_debrid_candidate(&self) -> bool {
        self.is_installed_addon_stream()
            && (self.needs_local_debrid_resolve() || self.is_direct_debrid_stream())
    }

    /// `hasPlayableSource`.
    pub fn has_playable_source(&self) -> bool {
        self.url.is_some()
            || self.info_hash.is_some()
            || self.external_url.is_some()
            || self.client_resolve.is_some()
            || self.yt_id.is_some()
            || self.server_target.is_some()
            || self.is_usenet()
    }

    /// `needsServerPreparation`.
    pub fn needs_server_preparation(&self) -> bool {
        self.server_target.is_some() && self.playable_direct_url().is_none()
    }

    /// `isSelectableForPlayback` (desktop feature policy: P2P on, Usenet off).
    pub fn is_selectable_for_playback(&self, debrid_enabled: bool) -> bool {
        let policy = crate::app_feature_policy::DESKTOP;
        if self.is_usenet() && !policy.usenet_enabled {
            return false;
        }
        self.playable_direct_url().is_some()
            || self.server_target.is_some()
            || self.should_open_externally()
            || self.yt_id.as_deref().is_some_and(|id| !id.trim().is_empty())
            || (policy.p2p_enabled && self.needs_local_debrid_resolve() && self.p2p_info_hash().is_some())
            || (debrid_enabled && self.is_addon_debrid_candidate())
    }

    /// `torrentMagnetUri`.
    pub fn torrent_magnet_uri(&self) -> Option<&str> {
        [self.url.as_deref(), self.external_url.as_deref()]
            .into_iter()
            .flatten()
            .find(|value| is_magnet(value))
    }

    /// `torrentSchemeUri`.
    fn torrent_scheme_uri(&self) -> Option<&str> {
        [self.url.as_deref(), self.external_url.as_deref()]
            .into_iter()
            .flatten()
            .find(|value| is_torrent_scheme(value))
    }

    /// `p2pInfoHash`: `infoHash`, `clientResolve.infoHash`, the magnet's `btih`, then the
    /// `torrent://` hash.
    pub fn p2p_info_hash(&self) -> Option<String> {
        normalized_info_hash(self.info_hash.as_deref())
            .or_else(|| {
                normalized_info_hash(
                    self.client_resolve
                        .as_ref()
                        .and_then(|resolve| resolve.info_hash.as_deref()),
                )
            })
            .or_else(|| extract_btih_info_hash(self.torrent_magnet_uri()))
            .or_else(|| extract_torrent_scheme_info_hash(self.torrent_scheme_uri()))
    }

    /// `p2pFileIdx`.
    pub fn p2p_file_idx(&self) -> Option<i32> {
        self.file_idx
            .or_else(|| extract_torrent_scheme_file_idx(self.torrent_scheme_uri()))
    }

    /// `p2pTrackers`: the `tracker:` sources, trimmed and distinct.
    pub fn p2p_trackers(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for source in &self.sources {
            if let Some(tracker) = source.strip_prefix("tracker:").map(str::trim)
                && !tracker.is_empty()
                && !out.iter().any(|t| t == tracker)
            {
                out.push(tracker.to_string());
            }
        }
        out
    }

    /// Request headers to pass to the player (`behaviorHints.proxyHeaders.request`).
    pub fn request_headers(&self) -> Vec<(String, String)> {
        self.behavior_hints
            .proxy_headers
            .as_ref()
            .and_then(|headers| headers.request.as_ref())
            .map(|headers| headers.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
            .unwrap_or_default()
    }
}

/// `sanitizePlaybackHeaders` (`PlayerEngine.kt:437-450`): trimmed keys and values, no blank key
/// or value and no `Range`, in the given order (a repeated key keeps its place, last value wins).
pub fn sanitize_playback_headers<K: AsRef<str>, V: AsRef<str>>(
    headers: impl IntoIterator<Item = (K, V)>,
) -> Vec<(String, String)> {
    sanitized_headers(headers, true)
}

/// `sanitizePlaybackResponseHeaders` (`PlayerEngine.kt:452-463`): as the request headers, but
/// `Range` stays.
pub fn sanitize_playback_response_headers<K: AsRef<str>, V: AsRef<str>>(
    headers: impl IntoIterator<Item = (K, V)>,
) -> Vec<(String, String)> {
    sanitized_headers(headers, false)
}

fn sanitized_headers<K: AsRef<str>, V: AsRef<str>>(
    headers: impl IntoIterator<Item = (K, V)>,
    drop_range: bool,
) -> Vec<(String, String)> {
    let mut sanitized: Vec<(String, String)> = Vec::new();
    for (raw_key, raw_value) in headers {
        let key = raw_key.as_ref().trim();
        let value = raw_value.as_ref().trim();
        if key.is_empty() || value.is_empty() || (drop_range && key.eq_ignore_ascii_case("Range")) {
            continue;
        }
        match sanitized.iter_mut().find(|(existing, _)| existing == key) {
            Some(entry) => entry.1 = value.to_owned(),
            None => sanitized.push((key.to_owned(), value.to_owned())),
        }
    }
    sanitized
}

/// Port of PlaybackUrlCredentials.kt hasLikelyExpiringPlaybackCredentials.
pub fn has_likely_expiring_playback_credentials(url: &str) -> bool {
    const KEYS: &[&str] = &[
        "accesskey",
        "accesssignature",
        "accesssig",
        "access_token",
        "accesstoken",
        "auth",
        "authkey",
        "authsig",
        "authsignature",
        "auth_token",
        "authtoken",
        "e",
        "exp",
        "expiration",
        "expire",
        "expires",
        "expiresat",
        "expiresin",
        "expires_in",
        "expiry",
        "hmac",
        "jwt",
        "keypairid",
        "policy",
        "sig",
        "signature",
        "signed",
        "st",
        "t",
        "token",
    ];
    const FRAGMENTS: &[&str] = &["token", "signature", "expires", "expiry"];
    let Some((_, after)) = url.split_once('?') else {
        return false;
    };
    let query = after.split('#').next().unwrap_or_default();
    if query.trim().is_empty() {
        return false;
    }
    query.split('&').flat_map(|part| part.split(';')).any(|raw| {
        let raw_key = raw
            .split_once('=')
            .map(|(key, _)| key)
            .unwrap_or(raw)
            .trim()
            .to_ascii_lowercase();
        if raw_key.is_empty() {
            return false;
        }
        let compact: String = raw_key
            .chars()
            .filter(|c| !matches!(c, '-' | '_' | '.'))
            .collect();
        KEYS.contains(&raw_key.as_str())
            || KEYS.contains(&compact.as_str())
            || FRAGMENTS
                .iter()
                .any(|fragment| raw_key.contains(fragment) || compact.contains(fragment))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playable_urls_exclude_torrents() {
        let mut stream = StreamItem {
            url: Some(" https://cdn.invalid/a.mkv ".into()),
            ..StreamItem::default()
        };
        assert_eq!(stream.playable_direct_url(), Some("https://cdn.invalid/a.mkv"));
        assert!(!stream.is_torrent());
        stream.url = Some("magnet:?xt=urn:btih:abc".into());
        assert_eq!(stream.playable_direct_url(), None);
        assert!(stream.is_torrent());
        stream.url = None;
        stream.info_hash = Some("abc".into());
        assert!(stream.is_torrent());
        assert_eq!(stream.label(), "Stream");
    }

    #[test]
    fn external_and_usenet_detection() {
        let external = StreamItem {
            external_url: Some("https://site.invalid/watch".into()),
            ..StreamItem::default()
        };
        assert!(external.should_open_externally());
        let usenet = StreamItem {
            nzb_url: Some("https://indexer.invalid/a.nzb".into()),
            ..StreamItem::default()
        };
        assert!(usenet.is_usenet());
        assert!(!usenet.should_open_externally());
        assert_eq!(normalize_stream_type(Some(" HTTP ")), Some("http".into()));
        assert_eq!(normalize_stream_type(Some("  ")), None);
    }

    #[test]
    fn request_headers_come_from_proxy_headers() {
        let mut request = BTreeMap::new();
        request.insert("Referer".to_string(), "https://site.invalid/".to_string());
        let stream = StreamItem {
            behavior_hints: StreamBehaviorHints {
                proxy_headers: Some(StreamProxyHeaders {
                    request: Some(request),
                    response: None,
                }),
                ..StreamBehaviorHints::default()
            },
            ..StreamItem::default()
        };
        assert_eq!(
            stream.request_headers(),
            vec![("Referer".to_string(), "https://site.invalid/".to_string())]
        );
    }

    #[test]
    fn clear_keys_accept_object_array_and_string_shapes() {
        let kid = "00112233445566778899aabbccddeeff";
        let key = "ffeeddccbbaa99887766554433221100";
        let object = serde_json::json!({ kid.to_uppercase(): key });
        assert_eq!(
            normalize_stream_clear_keys_value(Some(&object)).as_deref(),
            Some(format!("{kid}:{key}").as_str())
        );
        let array = serde_json::json!([
            {"kid": "ABEiM0RVZneImaq7zN3u_w", "k": "_-7dzLuqmYh3ZlVEMyIRAA"},
            {"kid": "broken", "k": key}
        ]);
        assert_eq!(
            normalize_stream_clear_keys_value(Some(&array)),
            Some(format!("{kid}:{key}"))
        );
        let string = serde_json::json!("00112233-4455-6677-8899-aabbccddeeff:/+7dzLuqmYh3ZlVEMyIRAA==");
        assert_eq!(
            normalize_stream_clear_keys_value(Some(&string)),
            Some(format!("{kid}:{key}"))
        );
        assert_eq!(normalize_stream_clear_keys_value(None), None);
    }

    #[test]
    fn clear_keys_drop_invalid_and_duplicate_pairs() {
        let kid = "00112233445566778899aabbccddeeff";
        let key = "ffeeddccbbaa99887766554433221100";
        assert_eq!(
            normalize_stream_clear_keys(&format!(" {kid}:{key} , {kid}:{key};nokey ")).as_deref(),
            Some(format!("{kid}:{key}").as_str())
        );
        assert_eq!(
            normalize_stream_clear_keys_value(Some(&serde_json::json!({ kid: "0011" }))),
            None
        );
        assert_eq!(
            normalize_stream_clear_keys_value(Some(&serde_json::json!(42))),
            None
        );
    }

    #[test]
    fn clear_keys_validate_base64_canonical_padding_and_trailing_bits() {
        let kid = "00112233445566778899aabbccddeeff";
        let key = "ffeeddccbbaa99887766554433221100";
        let encoded = "_-7dzLuqmYh3ZlVEMyIRAA";
        for variant in [encoded.to_owned(), format!("{encoded}==")] {
            assert_eq!(
                normalize_stream_clear_keys(&format!("{kid}:{variant}")),
                Some(format!("{kid}:{key}")),
                "variant {variant} should be canonical"
            );
        }
        for variant in [
            format!("{encoded}="),
            format!("{encoded}==="),
            "_-7dzLuqmYh3ZlVEMyIRAB".to_owned(),
            format!("{encoded}====="),
        ] {
            assert_eq!(
                normalize_stream_clear_keys(&format!("{kid}:{variant}")),
                None,
                "variant {variant} should be rejected"
            );
        }
    }
}

#[cfg(test)]
mod playback_header_tests {
    use super::{sanitize_playback_headers, sanitize_playback_response_headers};

    // STR-15: blank keys and values and `Range` never reach the player or the link cache.
    #[test]
    fn playback_headers_drop_blank_entries_and_range() {
        let raw = [
            (" User-Agent ", " Test/1.0 "),
            ("Range", "bytes=0-"),
            ("range", "bytes=10-"),
            ("", "orphan"),
            ("Referer", "   "),
            ("Origin", "http://127.0.0.1:9"),
        ];
        assert_eq!(
            sanitize_playback_headers(raw),
            vec![
                ("User-Agent".to_string(), "Test/1.0".to_string()),
                ("Origin".to_string(), "http://127.0.0.1:9".to_string()),
            ]
        );
        assert_eq!(
            sanitize_playback_response_headers(raw),
            vec![
                ("User-Agent".to_string(), "Test/1.0".to_string()),
                ("Range".to_string(), "bytes=0-".to_string()),
                ("range".to_string(), "bytes=10-".to_string()),
                ("Origin".to_string(), "http://127.0.0.1:9".to_string()),
            ]
        );
    }
}

#[cfg(test)]
mod playback_url_credential_tests {
    use super::has_likely_expiring_playback_credentials as expiring;

    #[test]
    fn credential_query_hints_match_upstream_rules() {
        assert!(!expiring("https://example.invalid/video.mp4"));
        assert!(!expiring("https://example.invalid/video.mp4?quality=hd&part=4"));
        assert!(expiring("https://example.invalid/video.mp4?token=abc"));
        assert!(expiring("https://example.invalid/video.mp4?X-Amz-Signature=abc"));
        assert!(expiring("https://example.invalid/video.mp4?AccessKey=abc"));
        assert!(expiring(
            "https://example.invalid/video.mp4?a=1;expires_in=60#frag"
        ));
        assert!(expiring("https://example.invalid/video.mp4?keypair-id=abc"));
        assert!(!expiring(
            "https://example.invalid/video.mp4?quality=hd#frag?exp=1"
        ));
    }
}
