//! Port of `DirectDebridResolver.kt` (`DirectDebridPlaybackResolver`,
//! `LocalDebridAddonStreamResolver`), `LocalDebridService.kt`, `DebridMagnetBuilder.kt` and the
//! `resolveClientStream` side of `DebridProviderApis.kt`.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use futures::FutureExt;
use futures::future::{BoxFuture, Shared};
use nuvio_core::streams::{StreamClientResolve, StreamDebridCacheState, StreamItem};
use serde::Serialize;
use serde_json::Value;

use super::api::{
    DebridApiResponse, PremiumizeApiClient, RealDebridApiClient, TorboxApiClient, TorboxCreateTorrentDataDto,
    TorboxEnvelopeDto, encode_path_segment,
};
use super::file_selectors::{select_premiumize_file, select_real_debrid_file, select_torbox_file};
use super::models::{DebridProviderCapability, PREMIUMIZE_ID, REALDEBRID_ID, TORBOX_ID};
use super::provider_apis::DebridProviderApis;
use super::settings::{DebridServiceCredential, DebridSettings, provider_by_id};

/// `DEBRID_RESOLVE_CACHE_TTL_MS`.
const RESOLVE_CACHE_TTL: Duration = Duration::from_secs(15 * 60);

/// `DirectDebridResolveResult`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DirectDebridResolveResult {
    Success {
        url: String,
        filename: Option<String>,
        video_size: Option<i64>,
    },
    MissingApiKey,
    NotCached,
    Stale,
    Error,
}

/// `DirectDebridPlayableResult` (the stream with its resolved URL on success).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum DirectDebridPlayableResult {
    Success { stream: Box<StreamItem> },
    MissingApiKey,
    NotCached,
    Stale,
    Error,
}

impl DirectDebridPlayableResult {
    /// `toastMessage`.
    pub fn toast_message(&self) -> Option<&'static str> {
        match self {
            Self::Success { .. } => None,
            Self::MissingApiKey => Some("Connect an account in Settings."),
            Self::NotCached => Some("Not cached on Torbox."),
            Self::Stale => Some("This link expired. Refreshing results."),
            Self::Error => Some("Could not open this link."),
        }
    }

    /// The string resources of `toastMessage` (`DirectDebridResolver.kt:202-209`), for toasts the
    /// main UI shows in its language.
    pub fn toast_message_key(&self) -> Option<&'static str> {
        match self {
            Self::Success { .. } => None,
            Self::MissingApiKey => Some("debrid_missing_api_key"),
            Self::NotCached => Some("debrid_not_cached"),
            Self::Stale => Some("debrid_stream_stale"),
            Self::Error => Some("debrid_resolve_failed"),
        }
    }
}

// ---- LocalDebridService ---------------------------------------------------------------------

/// `LocalDebridCachedItem`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalDebridCachedItem {
    pub name: Option<String>,
    pub size: Option<i64>,
}

fn normalized_hashes(hashes: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for hash in hashes.iter().map(|hash| hash.trim().to_lowercase()) {
        if !hash.is_empty() && !out.contains(&hash) {
            out.push(hash);
        }
    }
    out
}

/// `resolveTorboxAliasMatches`: Torbox answers an alias hash with its canonical hash as key, so a
/// requested hash missing from the answer is asked alone.
pub async fn resolve_torbox_alias_matches<F, Fut>(
    cached: BTreeMap<String, LocalDebridCachedItem>,
    requested: &[String],
    fetch_cached: F,
) -> BTreeMap<String, LocalDebridCachedItem>
where
    F: Fn(String) -> Fut,
    Fut: std::future::Future<Output = Option<BTreeMap<String, LocalDebridCachedItem>>>,
{
    if cached.keys().all(|key| requested.contains(key)) {
        return cached;
    }
    if requested.len() == 1 {
        let Some(item) = cached.values().next().cloned() else {
            return cached;
        };
        return BTreeMap::from([(requested[0].clone(), item)]);
    }
    let mut resolved = cached;
    let missing: Vec<String> = requested
        .iter()
        .filter(|hash| !resolved.contains_key(*hash))
        .cloned()
        .collect();
    let matches = futures::future::join_all(missing.into_iter().map(|hash| {
        let request = fetch_cached(hash.clone());
        async move { (hash, request.await.and_then(|items| items.into_values().next())) }
    }))
    .await;
    for (hash, item) in matches {
        if let Some(item) = item {
            resolved.insert(hash, item);
        }
    }
    resolved
}

fn json_long(value: Option<&Value>) -> Option<i64> {
    match value? {
        Value::Number(number) => number.as_i64(),
        Value::String(text) => text.parse().ok(),
        _ => None,
    }
}

/// `LocalDebridService`.
pub struct LocalDebridService<'a> {
    pub apis: &'a DebridProviderApis,
}

impl LocalDebridService<'_> {
    /// `checkCached`: the cached hashes, `None` when the check failed or is unsupported.
    pub async fn check_cached(
        &self,
        account: &DebridServiceCredential,
        hashes: &[String],
    ) -> Option<BTreeMap<String, LocalDebridCachedItem>> {
        match account.provider.id {
            TORBOX_ID => self.check_torbox_cached(&account.api_key, hashes).await,
            PREMIUMIZE_ID => self.check_premiumize_cached(&account.api_key, hashes).await,
            _ => None,
        }
    }

    /// `isCached`.
    pub async fn is_cached(&self, account: &DebridServiceCredential, hash: &str) -> Option<bool> {
        let normalized = hash.trim().to_lowercase();
        if normalized.is_empty() {
            return None;
        }
        self.check_cached(account, std::slice::from_ref(&normalized))
            .await
            .map(|cached| cached.contains_key(&normalized))
    }

    async fn request_torbox_cached(
        &self,
        api_key: &str,
        hashes: &[String],
    ) -> Option<BTreeMap<String, LocalDebridCachedItem>> {
        let client = TorboxApiClient {
            http: self.apis.http(),
            base: &self.apis.bases().torbox,
        };
        let response = client.check_cached(api_key, hashes).await.ok()?;
        if !response.is_successful()
            || response
                .body
                .as_ref()
                .is_some_and(|body| body.success == Some(false))
        {
            return None;
        }
        Some(
            response
                .body
                .and_then(|body| body.data)
                .unwrap_or_default()
                .into_iter()
                .map(|(key, value)| {
                    (
                        key.to_lowercase(),
                        LocalDebridCachedItem {
                            name: value.name,
                            size: value.size,
                        },
                    )
                })
                .collect(),
        )
    }

    async fn check_torbox_cached(
        &self,
        api_key: &str,
        hashes: &[String],
    ) -> Option<BTreeMap<String, LocalDebridCachedItem>> {
        let normalized = normalized_hashes(hashes);
        if normalized.is_empty() {
            return Some(BTreeMap::new());
        }
        let cached = self.request_torbox_cached(api_key, &normalized).await?;
        Some(
            resolve_torbox_alias_matches(cached, &normalized, |hash| async move {
                self.request_torbox_cached(api_key, std::slice::from_ref(&hash))
                    .await
            })
            .await,
        )
    }

    async fn check_premiumize_cached(
        &self,
        api_key: &str,
        hashes: &[String],
    ) -> Option<BTreeMap<String, LocalDebridCachedItem>> {
        let normalized = normalized_hashes(hashes);
        if normalized.is_empty() {
            return Some(BTreeMap::new());
        }
        let sources: Vec<String> = normalized
            .iter()
            .map(|hash| format!("magnet:?xt=urn:btih:{hash}"))
            .collect();
        let client = PremiumizeApiClient {
            http: self.apis.http(),
            base: &self.apis.bases().premiumize,
        };
        let response = client.check_cache(api_key, &sources).await.ok()?;
        let body = response.body.clone();
        if !response.is_successful()
            || body
                .as_ref()
                .and_then(|body| body.status.as_deref())
                .is_some_and(|status| status.eq_ignore_ascii_case("error"))
        {
            return None;
        }
        let body = body.unwrap_or_default();
        Some(
            normalized
                .into_iter()
                .enumerate()
                .filter(|(index, _)| {
                    body.response
                        .as_ref()
                        .and_then(|response| response.get(*index))
                        .copied()
                        == Some(true)
                })
                .map(|(index, hash)| {
                    (
                        hash,
                        LocalDebridCachedItem {
                            name: body
                                .filename
                                .as_ref()
                                .and_then(|names| names.get(index).cloned().flatten()),
                            size: json_long(
                                body.filesize
                                    .as_ref()
                                    .and_then(|sizes| sizes.get(index))
                                    .and_then(Option::as_ref),
                            ),
                        },
                    )
                })
                .collect(),
        )
    }
}

// ---- Magnets --------------------------------------------------------------------------------

/// The tracker URL of a `sources` entry (`dht:` entries and blanks are skipped).
fn tracker_url(source: &str) -> Option<String> {
    let value = source.trim();
    if value.is_empty() || value.to_lowercase().starts_with("dht:") {
        return None;
    }
    let stripped = value.strip_prefix("tracker:").unwrap_or(value).trim();
    (!stripped.is_empty()).then(|| stripped.to_string())
}

fn distinct_trackers(sources: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for tracker in sources.iter().filter_map(|source| tracker_url(source)) {
        if !out.contains(&tracker) {
            out.push(tracker);
        }
    }
    out
}

/// `DebridMagnetBuilder.fromStream`.
pub fn magnet_from_stream(stream: &StreamItem) -> Option<String> {
    if let Some(magnet) = stream
        .torrent_magnet_uri()
        .filter(|magnet| !magnet.trim().is_empty())
    {
        return Some(magnet.to_string());
    }
    let hash = stream.p2p_info_hash()?;
    let mut out = format!("magnet:?xt=urn:btih:{hash}");
    if let Some(filename) = stream
        .behavior_hints
        .filename
        .as_deref()
        .map(str::trim)
        .filter(|filename| !filename.is_empty())
    {
        out.push_str("&dn=");
        out.push_str(&encode_path_segment(filename));
    }
    for tracker in distinct_trackers(&stream.sources) {
        out.push_str("&tr=");
        out.push_str(&encode_path_segment(&tracker));
    }
    Some(out)
}

/// `buildMagnetUri(resolve)` of `DebridProviderApis.kt` (no `dn`).
fn magnet_from_resolve(resolve: &StreamClientResolve) -> Option<String> {
    let hash = resolve
        .info_hash
        .as_deref()
        .filter(|hash| !hash.trim().is_empty())?;
    let mut out = format!("magnet:?xt=urn:btih:{hash}");
    for tracker in distinct_trackers(&resolve.sources) {
        out.push_str("&tr=");
        out.push_str(&encode_path_segment(&tracker));
    }
    Some(out)
}

// ---- Provider resolving ---------------------------------------------------------------------

fn success(url: String, filename: Option<String>, video_size: Option<i64>) -> DirectDebridResolveResult {
    DirectDebridResolveResult::Success {
        url,
        filename,
        video_size,
    }
}

fn non_blank(value: String) -> Option<String> {
    (!value.trim().is_empty()).then_some(value)
}

/// `toFailureForCreate`.
fn torbox_create_failure(
    response: &DebridApiResponse<TorboxEnvelopeDto<TorboxCreateTorrentDataDto>>,
) -> DirectDebridResolveResult {
    match response.status {
        401 | 403 => DirectDebridResolveResult::Error,
        409 => DirectDebridResolveResult::NotCached,
        _ => DirectDebridResolveResult::Stale,
    }
}

/// The Torbox create → list → request-link sequence shared by the client and local resolvers.
#[allow(clippy::too_many_arguments)]
async fn resolve_torbox(
    apis: &DebridProviderApis,
    api_key: &str,
    magnet: &str,
    resolve: &StreamClientResolve,
    season: Option<i32>,
    episode: Option<i32>,
    fallback_filename: Option<&str>,
    fallback_size: Option<i64>,
) -> Result<DirectDebridResolveResult, nuvio_net::NetError> {
    let client = TorboxApiClient {
        http: apis.http(),
        base: &apis.bases().torbox,
    };
    let create = client.create_torrent(api_key, magnet).await?;
    let Some(torrent_id) = create
        .body
        .as_ref()
        .filter(|body| body.success != Some(false))
        .and_then(|body| body.data.as_ref())
        .and_then(TorboxCreateTorrentDataDto::resolved_torrent_id)
    else {
        return Ok(torbox_create_failure(&create));
    };
    let torrent = client.get_torrent(api_key, torrent_id).await?;
    if !torrent.is_successful() {
        return Ok(DirectDebridResolveResult::Stale);
    }
    let files = torrent
        .body
        .and_then(|body| body.data)
        .and_then(|data| data.files)
        .unwrap_or_default();
    let Some(file) = select_torbox_file(&files, resolve, season, episode) else {
        return Ok(DirectDebridResolveResult::Stale);
    };
    let Some(file_id) = file.id else {
        return Ok(DirectDebridResolveResult::Stale);
    };
    let link = client
        .request_download_link(api_key, torrent_id, Some(file_id))
        .await?;
    if !link.is_successful() {
        return Ok(DirectDebridResolveResult::Stale);
    }
    let Some(url) = link.body.and_then(|body| body.data).and_then(non_blank) else {
        return Ok(DirectDebridResolveResult::Stale);
    };
    let filename =
        non_blank(file.display_name()).or_else(|| fallback_filename.map(str::to_string).and_then(non_blank));
    Ok(success(url, filename, file.size.or(fallback_size)))
}

/// `resolvePremiumizeDirectDownload`.
#[allow(clippy::too_many_arguments)]
pub async fn resolve_premiumize_direct_download(
    apis: &DebridProviderApis,
    api_key: &str,
    source: &str,
    resolve: &StreamClientResolve,
    season: Option<i32>,
    episode: Option<i32>,
    fallback_filename: Option<&str>,
    fallback_size: Option<i64>,
) -> DirectDebridResolveResult {
    let source = source.trim();
    if source.is_empty() {
        return DirectDebridResolveResult::Stale;
    }
    let client = PremiumizeApiClient {
        http: apis.http(),
        base: &apis.bases().premiumize,
    };
    let Ok(response) = client.direct_download(api_key, source).await else {
        return DirectDebridResolveResult::Error;
    };
    if !response.is_successful() {
        return match response.status {
            401 | 403 => DirectDebridResolveResult::Error,
            _ => DirectDebridResolveResult::Stale,
        };
    }
    let Some(body) = response.body else {
        return DirectDebridResolveResult::Stale;
    };
    if body
        .status
        .as_deref()
        .is_some_and(|status| status.eq_ignore_ascii_case("error"))
    {
        let message = [body.message.clone(), body.code.clone()]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase();
        return if message.contains("cache") || message.contains("not found") {
            DirectDebridResolveResult::NotCached
        } else {
            DirectDebridResolveResult::Stale
        };
    }
    let files = body.content.unwrap_or_default();
    let Some(file) = select_premiumize_file(&files, resolve, season, episode) else {
        return DirectDebridResolveResult::Stale;
    };
    let Some(url) = file.link.clone().and_then(non_blank) else {
        return DirectDebridResolveResult::Stale;
    };
    success(
        url,
        non_blank(file.display_name()).or_else(|| fallback_filename.map(str::to_string)),
        file.size.or(fallback_size),
    )
}

/// `RealDebridProviderApi.resolveClientStream` (the torrent is deleted unless a link came out).
async fn resolve_real_debrid(
    apis: &DebridProviderApis,
    api_key: &str,
    magnet: &str,
    resolve: &StreamClientResolve,
    season: Option<i32>,
    episode: Option<i32>,
) -> Result<DirectDebridResolveResult, nuvio_net::NetError> {
    let client = RealDebridApiClient {
        http: apis.http(),
        base: &apis.bases().real_debrid,
    };
    let add = client.add_magnet(api_key, magnet).await?;
    let Some(torrent_id) = add
        .body
        .as_ref()
        .filter(|_| add.is_successful())
        .and_then(|body| body.id.clone())
        .and_then(non_blank)
    else {
        return Ok(match add.status {
            401 | 403 => DirectDebridResolveResult::Error,
            _ => DirectDebridResolveResult::Stale,
        });
    };
    let result =
        real_debrid_select_and_unrestrict(&client, api_key, &torrent_id, resolve, season, episode).await;
    if !matches!(result, Ok(DirectDebridResolveResult::Success { .. })) {
        let _ = client.delete_torrent(api_key, &torrent_id).await;
    }
    result
}

async fn real_debrid_select_and_unrestrict(
    client: &RealDebridApiClient<'_>,
    api_key: &str,
    torrent_id: &str,
    resolve: &StreamClientResolve,
    season: Option<i32>,
    episode: Option<i32>,
) -> Result<DirectDebridResolveResult, nuvio_net::NetError> {
    let before = client.get_torrent_info(api_key, torrent_id).await?;
    if !before.is_successful() {
        return Ok(DirectDebridResolveResult::Stale);
    }
    let files = before.body.and_then(|body| body.files).unwrap_or_default();
    let Some(file) = select_real_debrid_file(&files, resolve, season, episode) else {
        return Ok(DirectDebridResolveResult::Stale);
    };
    let Some(file_id) = file.id else {
        return Ok(DirectDebridResolveResult::Stale);
    };
    let select = client
        .select_files(api_key, torrent_id, &file_id.to_string())
        .await?;
    if !select.is_successful() && select.status != 202 {
        return Ok(DirectDebridResolveResult::Stale);
    }
    let after = client.get_torrent_info(api_key, torrent_id).await?;
    if !after.is_successful() {
        return Ok(DirectDebridResolveResult::Stale);
    }
    let Some(link) = after.body.and_then(|body| body.first_download_link()) else {
        return Ok(DirectDebridResolveResult::Stale);
    };
    let unrestrict = client.unrestrict_link(api_key, &link).await?;
    if !unrestrict.is_successful() {
        return Ok(DirectDebridResolveResult::Stale);
    }
    let Some(body) = unrestrict.body else {
        return Ok(DirectDebridResolveResult::Stale);
    };
    let Some(url) = body.download.clone().and_then(non_blank) else {
        return Ok(DirectDebridResolveResult::Stale);
    };
    Ok(success(
        url,
        body.filename
            .clone()
            .and_then(non_blank)
            .or_else(|| non_blank(file.display_name())),
        body.filesize.or(file.bytes),
    ))
}

/// `DebridProviderApi.resolveClientStream`.
pub async fn resolve_client_stream(
    apis: &DebridProviderApis,
    provider_id: &str,
    stream: &StreamItem,
    api_key: &str,
    season: Option<i32>,
    episode: Option<i32>,
) -> DirectDebridResolveResult {
    let Some(resolve) = stream.client_resolve.as_ref() else {
        return DirectDebridResolveResult::Error;
    };
    let magnet = resolve
        .magnet_uri
        .clone()
        .filter(|magnet| !magnet.trim().is_empty())
        .or_else(|| magnet_from_resolve(resolve));
    match provider_id {
        TORBOX_ID => {
            let Some(magnet) = magnet else {
                return DirectDebridResolveResult::Stale;
            };
            resolve_torbox(apis, api_key, &magnet, resolve, season, episode, None, None)
                .await
                .unwrap_or(DirectDebridResolveResult::Error)
        }
        PREMIUMIZE_ID => {
            let Some(source) = magnet.or_else(|| {
                stream
                    .playable_direct_url()
                    .map(str::to_string)
                    .filter(|url| !url.trim().is_empty())
            }) else {
                return DirectDebridResolveResult::Stale;
            };
            resolve_premiumize_direct_download(
                apis,
                api_key,
                &source,
                resolve,
                season,
                episode,
                stream.behavior_hints.filename.as_deref(),
                stream.behavior_hints.video_size,
            )
            .await
        }
        REALDEBRID_ID => {
            let Some(magnet) = magnet else {
                return DirectDebridResolveResult::Stale;
            };
            resolve_real_debrid(apis, api_key, &magnet, resolve, season, episode)
                .await
                .unwrap_or(DirectDebridResolveResult::Error)
        }
        _ => DirectDebridResolveResult::Error,
    }
}

// ---- DirectDebridPlaybackResolver -----------------------------------------------------------

/// `localTorrentResolveCredential`.
pub fn local_torrent_resolve_credential(settings: &DebridSettings) -> Option<DebridServiceCredential> {
    settings.active_resolver_credential().filter(|credential| {
        credential
            .provider
            .supports(DebridProviderCapability::LocalTorrentResolve)
    })
}

/// `String.stableFingerprint` (JVM `Long` arithmetic over UTF-16 units, as unsigned hex).
fn stable_fingerprint(value: &str) -> String {
    let hash = value.encode_utf16().fold(1_125_899_906_842_597i64, |acc, unit| {
        acc.wrapping_mul(31).wrapping_add(i64::from(unit))
    });
    format!("{:x}", hash as u64)
}

fn opt_text(value: Option<impl ToString>) -> String {
    value.map(|value| value.to_string()).unwrap_or_default()
}

/// `debridResolveCacheKey`.
fn debrid_resolve_cache_key(
    settings: &DebridSettings,
    stream: &StreamItem,
    season: Option<i32>,
    episode: Option<i32>,
) -> Option<String> {
    let Some(resolve) = stream.client_resolve.as_ref() else {
        if !stream.needs_local_debrid_resolve() {
            return None;
        }
        let account = local_torrent_resolve_credential(settings)?;
        let api_key = account.api_key.trim();
        if api_key.is_empty() {
            return None;
        }
        let identity = stream
            .info_hash
            .clone()
            .or_else(|| stream.torrent_magnet_uri().map(str::to_string))
            .or_else(|| stream.behavior_hints.filename.clone())?;
        return Some(
            [
                account.provider.id.to_string(),
                stable_fingerprint(api_key),
                identity.trim().to_lowercase(),
                opt_text(stream.file_idx),
                stream
                    .behavior_hints
                    .filename
                    .clone()
                    .unwrap_or_default()
                    .trim()
                    .to_lowercase(),
                opt_text(season),
                opt_text(episode),
            ]
            .join("|"),
        );
    };
    let provider_id = provider_by_id(resolve.service.as_deref().unwrap_or_default())?.id;
    if Some(provider_id) != settings.active_resolver_provider_id() {
        return None;
    }
    let api_key = settings.api_key_for(provider_id);
    let api_key = api_key.trim();
    if api_key.is_empty() {
        return None;
    }
    let identity = resolve
        .info_hash
        .clone()
        .or_else(|| resolve.magnet_uri.clone())
        .or_else(|| resolve.torrent_name.clone())
        .or_else(|| resolve.filename.clone())?;
    Some(
        [
            provider_id.to_string(),
            stable_fingerprint(api_key),
            identity.trim().to_lowercase(),
            opt_text(resolve.file_idx),
            resolve
                .filename
                .clone()
                .or_else(|| stream.behavior_hints.filename.clone())
                .unwrap_or_default()
                .trim()
                .to_lowercase(),
            opt_text(season.or(resolve.season)),
            opt_text(episode.or(resolve.episode)),
        ]
        .join("|"),
    )
}

/// `withResolvedDebridUrl`.
pub fn with_resolved_debrid_url(
    stream: &StreamItem,
    url: &str,
    filename: Option<&str>,
    video_size: Option<i64>,
) -> StreamItem {
    let mut out = stream.clone();
    out.url = Some(url.to_string());
    out.external_url = None;
    if let Some(filename) = filename {
        out.behavior_hints.filename = Some(filename.to_string());
    }
    if let Some(size) = video_size {
        out.behavior_hints.video_size = Some(size);
    }
    out.debrid_resolved = true;
    out
}

/// `toResolveMetadata`.
fn to_resolve_metadata(
    stream: &StreamItem,
    season: Option<i32>,
    episode: Option<i32>,
    provider_id: &str,
) -> StreamClientResolve {
    StreamClientResolve {
        kind: Some("torrent".into()),
        info_hash: stream.info_hash.clone(),
        file_idx: stream.file_idx,
        magnet_uri: stream.torrent_magnet_uri().map(str::to_string),
        sources: stream.sources.clone(),
        filename: stream.behavior_hints.filename.clone(),
        season,
        episode,
        service: Some(provider_id.to_string()),
        is_cached: Some(
            stream
                .debrid_cache_status
                .as_ref()
                .is_some_and(|status| status.state == StreamDebridCacheState::Cached),
        ),
        ..StreamClientResolve::default()
    }
}

type SharedResolve = Shared<BoxFuture<'static, DirectDebridResolveResult>>;

#[derive(Default)]
struct ResolverState {
    resolved: HashMap<String, (DirectDebridResolveResult, Instant)>,
    in_flight: HashMap<String, (u64, SharedResolve)>,
    next_id: u64,
}

/// `DirectDebridPlaybackResolver`: resolved links are kept 15 minutes, and concurrent resolves of
/// the same stream share one request.
pub struct DirectDebridPlaybackResolver {
    apis: Arc<DebridProviderApis>,
    state: Mutex<ResolverState>,
}

fn lock(state: &Mutex<ResolverState>) -> MutexGuard<'_, ResolverState> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

impl DirectDebridPlaybackResolver {
    pub fn new(apis: Arc<DebridProviderApis>) -> Self {
        Self {
            apis,
            state: Mutex::new(ResolverState::default()),
        }
    }

    pub fn apis(&self) -> &Arc<DebridProviderApis> {
        &self.apis
    }

    /// Drops every resolved link (settings or account changed).
    pub fn clear(&self) {
        lock(&self.state).resolved.clear();
    }

    /// `shouldResolveToPlayableStream`.
    pub fn should_resolve_to_playable_stream(settings: &DebridSettings, stream: &StreamItem) -> bool {
        if !settings.can_resolve_playable_links() {
            return false;
        }
        if stream.needs_local_debrid_resolve() {
            return stream.is_installed_addon_stream()
                && local_torrent_resolve_credential(settings).is_some();
        }
        if !stream.is_installed_addon_stream()
            || !stream.is_direct_debrid_stream()
            || stream.playable_direct_url().is_some()
        {
            return false;
        }
        let Some(provider) = stream
            .client_resolve
            .as_ref()
            .and_then(|resolve| resolve.service.as_deref())
            .and_then(provider_by_id)
        else {
            return false;
        };
        Some(provider.id) == settings.active_resolver_provider_id()
            && !settings.api_key_for(provider.id).trim().is_empty()
            && matches!(provider.id, TORBOX_ID | PREMIUMIZE_ID | REALDEBRID_ID)
    }

    fn cached(&self, key: &str) -> Option<DirectDebridResolveResult> {
        let mut state = lock(&self.state);
        let (result, at) = state.resolved.get(key)?.clone();
        if at.elapsed() <= RESOLVE_CACHE_TTL {
            Some(result)
        } else {
            state.resolved.remove(key);
            None
        }
    }

    /// `resolve`; `force_refresh` drops the cached link first.
    pub async fn resolve(
        &self,
        settings: &DebridSettings,
        stream: &StreamItem,
        season: Option<i32>,
        episode: Option<i32>,
        force_refresh: bool,
    ) -> DirectDebridResolveResult {
        if !Self::should_resolve_to_playable_stream(settings, stream) {
            return DirectDebridResolveResult::Stale;
        }
        let Some(key) = debrid_resolve_cache_key(settings, stream, season, episode) else {
            return resolve_uncached(
                self.apis.clone(),
                settings.clone(),
                stream.clone(),
                season,
                episode,
            )
            .await;
        };
        if force_refresh {
            lock(&self.state).resolved.remove(&key);
        }
        if let Some(result) = self.cached(&key) {
            return result;
        }
        let (id, shared, owns) = {
            let mut state = lock(&self.state);
            if let Some((result, at)) = state.resolved.get(&key).cloned()
                && at.elapsed() <= RESOLVE_CACHE_TTL
            {
                return result;
            }
            if let Some((id, existing)) = state.in_flight.get(&key) {
                (*id, existing.clone(), false)
            } else {
                state.next_id += 1;
                let id = state.next_id;
                let future = resolve_uncached(
                    self.apis.clone(),
                    settings.clone(),
                    stream.clone(),
                    season,
                    episode,
                )
                .boxed()
                .shared();
                state.in_flight.insert(key.clone(), (id, future.clone()));
                (id, future, true)
            }
        };
        let result = shared.await;
        if owns {
            let mut state = lock(&self.state);
            if matches!(result, DirectDebridResolveResult::Success { .. }) {
                state
                    .resolved
                    .insert(key.clone(), (result.clone(), Instant::now()));
            }
            if state
                .in_flight
                .get(&key)
                .is_some_and(|(current, _)| *current == id)
            {
                state.in_flight.remove(&key);
            }
        }
        result
    }

    /// `cachedPlayableStream`.
    pub fn cached_playable_stream(
        &self,
        settings: &DebridSettings,
        stream: &StreamItem,
        season: Option<i32>,
        episode: Option<i32>,
    ) -> Option<StreamItem> {
        if !Self::should_resolve_to_playable_stream(settings, stream) {
            return None;
        }
        let key = debrid_resolve_cache_key(settings, stream, season, episode)?;
        match self.cached(&key)? {
            DirectDebridResolveResult::Success {
                url,
                filename,
                video_size,
            } => Some(with_resolved_debrid_url(
                stream,
                &url,
                filename.as_deref(),
                video_size,
            )),
            _ => None,
        }
    }

    /// `resolveToPlayableStream`.
    pub async fn resolve_to_playable_stream(
        &self,
        settings: &DebridSettings,
        stream: &StreamItem,
        season: Option<i32>,
        episode: Option<i32>,
        force_refresh: bool,
    ) -> DirectDebridPlayableResult {
        if !Self::should_resolve_to_playable_stream(settings, stream) {
            return DirectDebridPlayableResult::Success {
                stream: Box::new(stream.clone()),
            };
        }
        match self
            .resolve(settings, stream, season, episode, force_refresh)
            .await
        {
            DirectDebridResolveResult::Success {
                url,
                filename,
                video_size,
            } => DirectDebridPlayableResult::Success {
                stream: Box::new(with_resolved_debrid_url(
                    stream,
                    &url,
                    filename.as_deref(),
                    video_size,
                )),
            },
            DirectDebridResolveResult::MissingApiKey => DirectDebridPlayableResult::MissingApiKey,
            DirectDebridResolveResult::NotCached => DirectDebridPlayableResult::NotCached,
            DirectDebridResolveResult::Stale => DirectDebridPlayableResult::Stale,
            DirectDebridResolveResult::Error => DirectDebridPlayableResult::Error,
        }
    }
}

/// `resolveUncached`.
async fn resolve_uncached(
    apis: Arc<DebridProviderApis>,
    settings: DebridSettings,
    stream: StreamItem,
    season: Option<i32>,
    episode: Option<i32>,
) -> DirectDebridResolveResult {
    if stream.needs_local_debrid_resolve() {
        return resolve_local_addon_stream(&apis, &settings, &stream, season, episode).await;
    }
    let Some(provider) = stream
        .client_resolve
        .as_ref()
        .and_then(|resolve| resolve.service.as_deref())
        .and_then(provider_by_id)
    else {
        return DirectDebridResolveResult::Error;
    };
    if Some(provider.id) != settings.active_resolver_provider_id() {
        return DirectDebridResolveResult::Stale;
    }
    let api_key = settings.api_key_for(provider.id);
    let api_key = api_key.trim();
    if api_key.is_empty() {
        return DirectDebridResolveResult::MissingApiKey;
    }
    resolve_client_stream(&apis, provider.id, &stream, api_key, season, episode).await
}

/// `LocalDebridAddonStreamResolver.resolve`.
async fn resolve_local_addon_stream(
    apis: &DebridProviderApis,
    settings: &DebridSettings,
    stream: &StreamItem,
    season: Option<i32>,
    episode: Option<i32>,
) -> DirectDebridResolveResult {
    let Some(account) = local_torrent_resolve_credential(settings) else {
        return DirectDebridResolveResult::MissingApiKey;
    };
    let api_key = account.api_key.trim().to_string();
    let cache_state = stream.debrid_cache_status.as_ref().map(|status| status.state);
    if cache_state == Some(StreamDebridCacheState::NotCached) {
        return DirectDebridResolveResult::NotCached;
    }
    let hash = stream.info_hash.as_deref().map(|hash| hash.trim().to_lowercase());
    if let Some(hash) = hash.filter(|hash| !hash.is_empty())
        && cache_state != Some(StreamDebridCacheState::Cached)
        && account
            .provider
            .supports(DebridProviderCapability::LocalTorrentCacheCheck)
        && (LocalDebridService { apis }).is_cached(&account, &hash).await == Some(false)
    {
        return DirectDebridResolveResult::NotCached;
    }
    let Some(magnet) = magnet_from_stream(stream) else {
        return DirectDebridResolveResult::Stale;
    };
    let resolve = to_resolve_metadata(stream, season, episode, account.provider.id);
    match account.provider.id {
        TORBOX_ID => resolve_torbox(
            apis,
            &api_key,
            &magnet,
            &resolve,
            season,
            episode,
            stream.behavior_hints.filename.as_deref(),
            stream.behavior_hints.video_size,
        )
        .await
        .unwrap_or(DirectDebridResolveResult::Error),
        PREMIUMIZE_ID => {
            resolve_premiumize_direct_download(
                apis,
                &api_key,
                &magnet,
                &resolve,
                season,
                episode,
                stream.behavior_hints.filename.as_deref(),
                stream.behavior_hints.video_size,
            )
            .await
        }
        _ => DirectDebridResolveResult::Error,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nuvio_net::{HttpClient, NetConfig};

    // STR-13: the next-episode toast uses the upstream string resources of `toastMessage`.
    #[test]
    fn toast_message_keys_name_the_upstream_string_resources() {
        let en = include_str!("../../../../assets/i18n/en.json");
        let strings: serde_json::Value = serde_json::from_str(en).unwrap();
        for result in [
            DirectDebridPlayableResult::MissingApiKey,
            DirectDebridPlayableResult::NotCached,
            DirectDebridPlayableResult::Stale,
            DirectDebridPlayableResult::Error,
        ] {
            let key = result.toast_message_key().unwrap();
            assert_eq!(strings[key].as_str(), result.toast_message(), "{key}");
        }
        assert_eq!(
            DirectDebridPlayableResult::Success {
                stream: Box::default()
            }
            .toast_message_key(),
            None
        );
    }
    use std::io::{Read, Write};
    use std::net::TcpListener;

    /// A one-shot HTTP server answering each request with the next response; returns the requests.
    fn serve(responses: Vec<(u16, String)>) -> (String, std::thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let mut seen = Vec::new();
            for (status, body) in responses {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buf = [0u8; 16384];
                let n = stream.read(&mut buf).unwrap();
                seen.push(String::from_utf8_lossy(&buf[..n]).into_owned());
                let resp = format!(
                    "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(resp.as_bytes()).unwrap();
            }
            seen
        });
        (base, handle)
    }

    #[tokio::test]
    async fn torbox_local_resolve_checks_cache_then_creates_and_links() {
        let (base, server) = serve(vec![
            (200, r#"{"success":true,"data":{"abcdef":{"name":"Movie","size":5}}}"#.into()),
            (200, r#"{"success":true,"data":{"torrent_id":42}}"#.into()),
            (
                200,
                r#"{"success":true,"data":{"id":42,"files":[{"id":7,"name":"Movie.2160p.mkv","size":123,"mimetype":"video/x-matroska"}]}}"#.into(),
            ),
            (200, r#"{"success":true,"data":"https://cdn.invalid/movie.mkv"}"#.into()),
        ]);
        let apis = Arc::new(DebridProviderApis::new(
            HttpClient::new(NetConfig::default()).unwrap(),
            super::super::api::DebridApiBases {
                torbox: base,
                ..Default::default()
            },
        ));
        let resolver = DirectDebridPlaybackResolver::new(apis);
        let mut settings = DebridSettings {
            enabled: true,
            ..DebridSettings::default()
        };
        settings
            .provider_api_keys
            .insert(TORBOX_ID.into(), "secret".into());
        let stream = StreamItem {
            info_hash: Some("ABCDEF".into()),
            addon_id: "addon:a:https://a.invalid/manifest.json".into(),
            ..StreamItem::default()
        };
        let result = resolver
            .resolve_to_playable_stream(&settings, &stream, None, None, false)
            .await;
        let DirectDebridPlayableResult::Success { stream: resolved } = result else {
            panic!("expected success, got {result:?}");
        };
        assert_eq!(resolved.url.as_deref(), Some("https://cdn.invalid/movie.mkv"));
        assert_eq!(
            resolved.behavior_hints.filename.as_deref(),
            Some("Movie.2160p.mkv")
        );
        assert!(resolved.debrid_resolved);
        // Cached for 15 minutes: no new requests.
        assert!(
            resolver
                .cached_playable_stream(&settings, &stream, None, None)
                .is_some()
        );
        let requests = server.join().unwrap();
        assert_eq!(requests.len(), 4);
        assert!(requests[0].starts_with("POST /v1/api/torrents/checkcached?format=object"));
        assert!(requests[1].contains("name=\"add_only_if_cached\"\r\n\r\ntrue"));
        assert!(requests[3].contains("token=secret&torrent_id=42&file_id=7&zip_link=false"));
    }

    #[test]
    fn stable_fingerprint_matches_jvm_long_math() {
        // fold(1125899906842597L) { acc, c -> acc * 31 + c } for "ab", as unsigned hex.
        let expected = 1_125_899_906_842_597i64
            .wrapping_mul(31)
            .wrapping_add(97)
            .wrapping_mul(31)
            .wrapping_add(98);
        assert_eq!(stable_fingerprint("ab"), format!("{:x}", expected as u64));
    }

    #[test]
    fn magnet_from_stream_adds_name_and_trackers() {
        let stream = StreamItem {
            info_hash: Some("ABCDEF0123456789ABCDEF0123456789ABCDEF01".into()),
            sources: vec![
                "tracker:udp://t.invalid:1/a".into(),
                "dht:x".into(),
                "udp://t.invalid:1/a".into(),
            ],
            behavior_hints: nuvio_core::streams::StreamBehaviorHints {
                filename: Some("A B.mkv".into()),
                ..Default::default()
            },
            ..StreamItem::default()
        };
        assert_eq!(
            magnet_from_stream(&stream).unwrap(),
            "magnet:?xt=urn:btih:ABCDEF0123456789ABCDEF0123456789ABCDEF01&dn=A%20B.mkv&tr=udp%3A%2F%2Ft.invalid%3A1%2Fa"
        );
    }

    #[tokio::test]
    async fn torbox_alias_single_request_maps_to_requested_hash() {
        let cached = BTreeMap::from([(
            "canonical".to_string(),
            LocalDebridCachedItem {
                name: Some("n".into()),
                size: Some(1),
            },
        )]);
        let resolved = resolve_torbox_alias_matches(cached, &["alias".to_string()], |_| async { None }).await;
        assert!(resolved.contains_key("alias"));
    }

    #[test]
    fn local_torrents_need_an_installed_addon_and_a_local_resolver() {
        let mut settings = DebridSettings {
            enabled: true,
            ..DebridSettings::default()
        };
        settings.provider_api_keys.insert(TORBOX_ID.into(), "k".into());
        let mut stream = StreamItem {
            info_hash: Some("abc".into()),
            addon_id: "addon:x:https://a.invalid/manifest.json".into(),
            ..StreamItem::default()
        };
        assert!(DirectDebridPlaybackResolver::should_resolve_to_playable_stream(
            &settings, &stream
        ));
        stream.addon_id = "x".into();
        assert!(!DirectDebridPlaybackResolver::should_resolve_to_playable_stream(
            &settings, &stream
        ));
        let direct = StreamItem {
            addon_id: "addon:x:u".into(),
            client_resolve: Some(StreamClientResolve {
                kind: Some("debrid".into()),
                service: Some("realdebrid".into()),
                is_cached: Some(true),
                ..StreamClientResolve::default()
            }),
            ..StreamItem::default()
        };
        // Real-Debrid is hidden, so it is never the active resolver.
        assert!(!DirectDebridPlaybackResolver::should_resolve_to_playable_stream(
            &settings, &direct
        ));
    }
}
