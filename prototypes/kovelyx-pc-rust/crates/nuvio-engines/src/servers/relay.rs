//! Decoder-facing media gateway. An app-approved provider route and its credentials are private;
//! the decoder receives only loopback URLs scoped to the playback lease.
use super::models::{ServerDownload, ServerPlayMethod, ServerPlaybackSession, is_same_server_origin};
use futures::stream;
use http_body_util::{BodyExt, Empty, StreamBody, combinators::UnsyncBoxBody};
use hyper::{
    Method, Request, Response, StatusCode,
    body::{Bytes, Frame, Incoming},
    header,
    server::conn::http1,
    service::service_fn,
};
use hyper_util::rt::{TokioIo, TokioTimer};
use nuvio_core::streams::StreamSubtitle;
use std::{
    collections::HashMap,
    convert::Infallible,
    io,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    net::TcpListener,
    task::{JoinHandle, JoinSet},
};

pub struct Lease {
    url: String,
    connection_id: String,
    subtitles: Vec<StreamSubtitle>,
    task: JoinHandle<()>,
}
impl Lease {
    pub fn url(&self) -> &str {
        &self.url
    }
    pub fn connection_id(&self) -> &str {
        &self.connection_id
    }
    pub fn subtitles(&self) -> &[StreamSubtitle] {
        &self.subtitles
    }
    pub fn revoke(&self) {
        self.task.abort();
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        self.task.abort();
    }
}

type Body = UnsyncBoxBody<Bytes, io::Error>;
struct Origin {
    client: reqwest::Client,
    url: reqwest::Url,
    headers: reqwest::header::HeaderMap,
}
pub type CloudAuthorization = Arc<dyn Fn() -> bool + Send + Sync>;

struct CloudFilePolicy {
    target_guard: Arc<nuvio_net::target_guard::LocalTargetGuard>,
    authorize: CloudAuthorization,
    expected_size: Option<u64>,
}

struct CloudIdentity {
    etag: header::HeaderValue,
    length: u64,
}

const MAX_HLS_PLAYLIST_BYTES: usize = 4 * 1024 * 1024;
// Limit the whole lease, including repeated live playlist updates. Never retire
// a URL that the decoder may still need for playback or seeking.
const MAX_HLS_ROUTE_BYTES: usize = 32 * 1024 * 1024;

#[derive(Default)]
struct HlsRoutes {
    paths: HashMap<(reqwest::Url, &'static str), String>,
    targets: HashMap<String, reqwest::Url>,
    bytes: usize,
}

impl HlsRoutes {
    fn register(&mut self, url: reqwest::Url, suffix: &'static str) -> Option<&str> {
        use std::collections::hash_map::Entry;
        match self.paths.entry((url, suffix)) {
            Entry::Occupied(entry) => Some(entry.into_mut()),
            Entry::Vacant(entry) => {
                // Charge both URL copies plus the paths and table entries.
                let url = &entry.key().0;
                let cost = 2 * url.as_str().len() + 512;
                if self.bytes + cost > MAX_HLS_ROUTE_BYTES {
                    return None;
                }
                self.bytes += cost;
                let path = format!("/media/{}{suffix}", uuid::Uuid::new_v4().simple());
                self.targets.insert(path.clone(), url.clone());
                Some(entry.insert(path))
            }
        }
    }
}

struct Route {
    host: String,
    path: String,
    origin: Origin,
    cloud: Option<CloudFilePolicy>,
    identity: Option<CloudIdentity>,
    subtitles: HashMap<String, (reqwest::Url, header::HeaderMap)>,
    hls: Option<Mutex<HlsRoutes>>,
}

pub async fn open(base: &str, media: &ServerPlaybackSession) -> io::Result<Lease> {
    if !is_same_server_origin(base, &media.url) {
        return Err(io::Error::other(
            "Only a direct media source on the selected server is supported.",
        ));
    }
    let upstream = reqwest::Url::parse(&media.url).map_err(|_| io::Error::other("Invalid media response"))?;
    let path_lower = upstream.path().to_ascii_lowercase();
    let hls = media.play_method != ServerPlayMethod::DirectPlay;
    if path_lower.ends_with(".mpd") || (!hls && path_lower.ends_with(".m3u8")) {
        return Err(io::Error::other(
            "Playlist playback is not available for protected media servers.",
        ));
    }
    let headers = server_headers(
        media
            .headers
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str())),
    )?;
    open_route(
        upstream,
        headers,
        media.target.item.connection_id.clone(),
        false,
        None,
        Some((base, media)),
    )
    .await
}

/// Downloads reuse the exact same restricted media gateway as playback, but obtain the
/// server provider's original-file endpoint, not a playback or transcoding session.
pub async fn open_original_download(
    base: &str,
    connection_id: String,
    download: &ServerDownload,
) -> io::Result<Lease> {
    if !is_same_server_origin(base, &download.url)
        || !nuvio_core::downloads::is_supported_download_url(&download.url)
    {
        return Err(io::Error::other(
            "The original file is not on the configured server.",
        ));
    }
    let upstream =
        reqwest::Url::parse(&download.url).map_err(|_| io::Error::other("Invalid original file address"))?;
    let headers = server_headers(
        download
            .headers
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str())),
    )?;
    open_route(upstream, headers, connection_id, false, None, None).await
}

fn server_headers<'a>(
    headers: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> io::Result<reqwest::header::HeaderMap> {
    let mut map = reqwest::header::HeaderMap::new();
    for (name, value) in headers {
        if matches!(
            name.to_ascii_lowercase().as_str(),
            "authorization"
                | "x-emby-authorization"
                | "x-emby-token"
                | "x-plex-token"
                | "x-plex-client-identifier"
                | "x-plex-product"
                | "x-plex-version"
                | "x-plex-device"
                | "x-plex-device-name"
                | "x-plex-platform"
                | "x-plex-provides"
                | "x-plex-session-identifier"
                | "x-plex-client-profile-extra"
                | "x-profile-id"
                | "x-profile-token"
        ) {
            let name = reqwest::header::HeaderName::from_bytes(name.as_bytes())
                .map_err(|_| io::Error::other("Invalid media header name"))?;
            let mut value = reqwest::header::HeaderValue::from_str(value)
                .map_err(|_| io::Error::other("Invalid media header value"))?;
            value.set_sensitive(true);
            map.insert(name, value);
        }
    }
    Ok(map)
}

/// Automatically open media only on the exact origin of the installed addon.
/// The same binary-only range relay drops redirects and prohibits decoder playlist hops.
pub async fn open_installed_addon(base: &str, media_url: &str) -> io::Result<Lease> {
    if !is_same_server_origin(base, media_url) {
        return Err(io::Error::other(
            "The media did not use the installed addon's origin.",
        ));
    }
    let upstream = reqwest::Url::parse(media_url).map_err(|_| io::Error::other("Invalid media response"))?;
    if upstream.path().to_ascii_lowercase().ends_with(".m3u8")
        || upstream.path().to_ascii_lowercase().ends_with(".mpd")
    {
        return Err(io::Error::other("Automatic selection does not open playlists."));
    }
    open_route(
        upstream,
        reqwest::header::HeaderMap::new(),
        String::new(),
        true,
        None,
        None,
    )
    .await
}

/// Decoder receives only a local capability, never the provider link or service key.
/// Production permits anonymous, public HTTPS media only. Literal 127.0.0.1 and the exact
/// injected port are accepted solely for a synthetic local fixture.
pub async fn open_cloud_file(
    raw: &str,
    fixture_origin: Option<&reqwest::Url>,
    expected_size: Option<u64>,
    authorize: CloudAuthorization,
) -> io::Result<Lease> {
    let bad = || io::Error::other("The cloud source did not provide a supported direct MP4 file.");
    let upstream = reqwest::Url::parse(raw).map_err(|_| bad())?;
    if raw.len() > 8192
        || !upstream.username().is_empty()
        || upstream.password().is_some()
        || upstream.fragment().is_some()
        || upstream.path().to_ascii_lowercase().ends_with(".m3u8")
        || upstream.path().to_ascii_lowercase().ends_with(".mpd")
    {
        return Err(bad());
    }
    let guard = if let Some(fixture) = fixture_origin {
        if fixture.scheme() != "http"
            || fixture.host_str() != Some("127.0.0.1")
            || fixture.port().is_none()
            || upstream.origin() != fixture.origin()
        {
            return Err(bad());
        }
        let localhost = fixture.origin().ascii_serialization();
        nuvio_net::target_guard::LocalTargetGuard::with_source(Arc::new(move || vec![localhost.clone()]))
    } else {
        if upstream.scheme() != "https"
            || upstream.port_or_known_default() != Some(443)
            || !matches!(upstream.host(), Some(url::Host::Domain(host)) if host.contains('.') && !host.ends_with(".local"))
        {
            return Err(bad());
        }
        nuvio_net::target_guard::LocalTargetGuard::new()
    };
    guard.check_url(&upstream).map_err(|_| bad())?;
    if !authorize() {
        return Err(io::Error::other("The cloud profile is no longer authorized."));
    }
    let policy = CloudFilePolicy {
        target_guard: guard,
        authorize,
        expected_size,
    };
    open_route(
        upstream,
        reqwest::header::HeaderMap::new(),
        String::new(),
        true,
        Some(policy),
        None,
    )
    .await
}

fn build_relay_client(cloud: Option<&CloudFilePolicy>) -> io::Result<reqwest::Client> {
    let mut builder = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .connect_timeout(Duration::from_secs(8))
        .read_timeout(Duration::from_secs(30));
    if let Some(policy) = cloud {
        builder = builder
            .dns_resolver(policy.target_guard.resolver())
            .no_gzip()
            .no_brotli()
            .no_deflate()
            .no_zstd();
    }
    builder
        .build()
        .map_err(|_| io::Error::other("Unable to initialize the server media client"))
}

async fn open_route(
    upstream: reqwest::Url,
    mut headers: reqwest::header::HeaderMap,
    connection_id: String,
    verify_media: bool,
    cloud: Option<CloudFilePolicy>,
    playback: Option<(&str, &ServerPlaybackSession)>,
) -> io::Result<Lease> {
    let client = build_relay_client(cloud.as_ref())?;
    headers.insert(
        reqwest::header::ACCEPT_ENCODING,
        reqwest::header::HeaderValue::from_static("identity"),
    );
    let identity = if let Some(policy) = &cloud {
        Some(
            tokio::time::timeout(Duration::from_secs(8), probe_cloud(&client, &upstream, &headers))
                .await
                .ok()
                .flatten()
                .filter(|identity| policy.expected_size.is_none_or(|size| size == identity.length))
                .ok_or_else(|| {
                    io::Error::other("The cloud source did not provide stable direct MP4 media.")
                })?,
        )
    } else {
        if verify_media
            && !tokio::time::timeout(
                Duration::from_secs(8),
                has_media_prefix(&client, &upstream, &headers),
            )
            .await
            .unwrap_or(false)
        {
            return Err(io::Error::other(
                "The automatic source did not return supported media.",
            ));
        }
        None
    };
    if cloud.as_ref().is_some_and(|c| !(c.authorize)()) {
        return Err(io::Error::other("The cloud profile is no longer authorized."));
    }
    let socket = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await?;
    let host = socket.local_addr()?.to_string();
    let mut path = format!(
        "/media/{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    );
    let mut sub_routes = HashMap::new();
    let mut subtitles = Vec::new();
    let mut hls = None;
    if let Some((base, media)) = playback {
        if media.play_method != ServerPlayMethod::DirectPlay {
            hls = Some(Mutex::default());
            if upstream.path().to_ascii_lowercase().ends_with(".m3u8") {
                path.push_str(".m3u8");
            }
        }
        for sub in &media.subtitles {
            if !is_same_server_origin(base, &sub.url) {
                continue;
            }
            let Ok(url) = reqwest::Url::parse(&sub.url) else {
                continue;
            };
            let mut sub_headers = headers.clone();
            if let Some(extra) = &sub.headers {
                let Ok(extra) = server_headers(extra.iter().map(|(k, v)| (k.as_str(), v.as_str()))) else {
                    continue;
                };
                sub_headers.extend(extra);
            }
            let sub_path = format!("/media/{}", uuid::Uuid::new_v4().simple());
            subtitles.push(StreamSubtitle {
                url: format!("http://{host}{sub_path}"),
                headers: None,
                ..sub.clone()
            });
            sub_routes.insert(sub_path, (url, sub_headers));
        }
    }
    let url = format!("http://{host}{path}");
    let route = Arc::new(Route {
        host,
        path,
        cloud,
        identity,
        hls,
        subtitles: sub_routes,
        origin: Origin {
            client,
            url: upstream,
            headers,
        },
    });
    let task = spawn_relay_server(socket, route);
    Ok(Lease {
        url,
        task,
        subtitles,
        connection_id,
    })
}

fn spawn_relay_server(socket: TcpListener, route: Arc<Route>) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut clients = JoinSet::new();
        let period = Duration::from_millis(500);
        let mut recheck = tokio::time::interval_at(tokio::time::Instant::now() + period, period);
        loop {
            tokio::select! {
                _ = recheck.tick(), if route.cloud.is_some() => {
                    if route.cloud.as_ref().is_some_and(|c| !(c.authorize)()) {
                        break;
                    }
                },
                _ = clients.join_next(), if !clients.is_empty() => {},
                listener = socket.accept() => {
                    let Ok((socket, address)) = listener else { break };
                    if !address.ip().is_loopback() || clients.len() >= 16 { continue }
                    let route = route.clone();
                    clients.spawn(async move {
                        let _ = http1::Builder::new().keep_alive(false).max_buf_size(16 * 1024)
                            .timer(TokioTimer::new()).header_read_timeout(Duration::from_secs(3))
                            .serve_connection(TokioIo::new(socket), service_fn(move |request| {
                                let route = route.clone();
                                async move { Ok::<_, Infallible>(serve(&route, request).await) }
                            })).await;
                    });
                }
            }
        }
        // Dropping JoinSet aborts all admitted connections when the lease ends.
    })
}

fn empty(status: StatusCode) -> Response<Body> {
    Response::builder()
        .status(status)
        .body(
            Empty::<Bytes>::new()
                .map_err(|never| match never {})
                .boxed_unsync(),
        )
        .expect("static response")
}

fn single_range(header: &hyper::header::HeaderValue) -> Option<(&str, bool)> {
    let value = header.to_str().ok()?;
    if value.len() > 64 {
        return None;
    }
    let (first, last) = value.strip_prefix("bytes=")?.split_once('-')?;
    if (first.is_empty() && last.is_empty())
        || !first.bytes().all(|b| b.is_ascii_digit())
        || !last.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    Some((value, !first.is_empty() && first.parse::<u64>().ok() == Some(0)))
}

fn supported_content(value: &hyper::header::HeaderValue) -> bool {
    let value = value
        .to_str()
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    value.starts_with("video/") || value.starts_with("audio/") || value == "application/octet-stream"
}

fn container_prefix(bytes: &[u8]) -> bool {
    bytes.starts_with(b"\x1a\x45\xdf\xa3") // Matroska/WebM (EBML)
        || bytes.get(4..8)==Some(b"ftyp")
        || bytes.get(4..8)==Some(b"moov")
        || bytes.get(4..8)==Some(b"mdat")
        || bytes.starts_with(b"RIFF")
        || bytes.starts_with(b"OggS")
        || bytes.starts_with(b"fLaC")
        || bytes.starts_with(b"ID3")
        || bytes.starts_with(&[0x47])
        || bytes.starts_with(&[0xff,0xfb])
}

const CLOUD_HEADER_LIMIT: usize = 1024 * 1024;

// Native cloud replay accepts ordinary, non-fragmented, fast-start ISO BMFF only. Inspect
// the complete movie metadata before the first media extent. Unknown/truncated structures
// and protection or external-reference indicators are denied, never interpreted as an
// instruction to configure a key, license service or another URL.
fn inspect_cloud_header(bytes: &[u8]) -> Option<bool> {
    let mut offset = 0_usize;
    loop {
        let header = bytes.get(offset..offset + 8)?;
        let size = u32::from_be_bytes(header[..4].try_into().ok()?) as usize;
        let kind = &header[4..8];
        if size < 8 || size > CLOUD_HEADER_LIMIT.saturating_sub(offset) {
            return Some(false);
        }
        let end = offset + size;
        if offset == 0 && kind != b"ftyp" {
            return Some(false);
        }
        if !matches!(kind, b"ftyp" | b"moov" | b"free" | b"skip" | b"wide") {
            return Some(false);
        }
        let atom = bytes.get(offset + 8..end)?;
        if kind == b"ftyp"
            && atom
                .windows(4)
                .any(|tag| matches!(tag, b"piff" | b"drmi" | b"drms"))
        {
            return Some(false);
        }
        if kind == b"moov" {
            let prohibited = atom.windows(4).any(|tag| {
                matches!(
                    tag,
                    b"pssh"
                        | b"sinf"
                        | b"schm"
                        | b"schi"
                        | b"tenc"
                        | b"enca"
                        | b"encv"
                        | b"drmi"
                        | b"drms"
                        | b"mvex"
                        | b"styp"
                        | b"urn "
                )
            });
            let has_video = atom
                .windows(16)
                .any(|record| &record[..4] == b"hdlr" && &record[12..] == b"vide");
            return Some(!prohibited && has_video);
        }
        offset = end;
    }
}

async fn has_media_prefix(
    client: &reqwest::Client,
    url: &reqwest::Url,
    headers: &reqwest::header::HeaderMap,
) -> bool {
    let range = "bytes=0-31";
    let Ok(mut response) = client
        .get(url.clone())
        .headers(headers.clone())
        .header(reqwest::header::RANGE, range)
        .send()
        .await
    else {
        return false;
    };
    if !matches!(response.status(), StatusCode::OK | StatusCode::PARTIAL_CONTENT)
        || response
            .headers()
            .get(header::CONTENT_TYPE)
            .is_none_or(|value| !supported_content(value))
    {
        return false;
    }
    let mut prefix = Vec::with_capacity(12);
    while prefix.len() < 12 {
        let Ok(Some(chunk)) = response.chunk().await else {
            return false;
        };
        prefix.extend_from_slice(&chunk[..chunk.len().min(12 - prefix.len())]);
    }
    container_prefix(&prefix)
}

const CLOUD_PROBE_RANGE: &str = "bytes=0-1048575";

async fn probe_cloud(
    client: &reqwest::Client,
    url: &reqwest::Url,
    headers: &reqwest::header::HeaderMap,
) -> Option<CloudIdentity> {
    let mut response = client
        .get(url.clone())
        .headers(headers.clone())
        .header(header::RANGE, CLOUD_PROBE_RANGE)
        .send()
        .await
        .ok()?;
    if response.status() != StatusCode::PARTIAL_CONTENT || !cloud_content_headers(response.headers()) {
        return None;
    }
    let identity = CloudIdentity {
        etag: strong_etag(response.headers())?.clone(),
        length: matching_cloud_range(CLOUD_PROBE_RANGE, response.headers())?,
    };
    let mut prefix = Vec::new();
    while prefix.len() < CLOUD_HEADER_LIMIT {
        let chunk = response.chunk().await.ok()??;
        prefix.extend_from_slice(&chunk[..chunk.len().min(CLOUD_HEADER_LIMIT - prefix.len())]);
        if let Some(admitted) = inspect_cloud_header(&prefix) {
            return admitted.then_some(identity);
        }
    }
    None
}

fn one_header(
    headers: &reqwest::header::HeaderMap,
    name: header::HeaderName,
) -> Option<&header::HeaderValue> {
    let values = headers.get_all(name);
    let mut entries = values.iter();
    let value = entries.next()?;
    entries.next().is_none().then_some(value)
}

fn strong_etag(headers: &reqwest::header::HeaderMap) -> Option<&header::HeaderValue> {
    let tag = one_header(headers, header::ETAG)?;
    let bytes = tag.as_bytes();
    (bytes.len() >= 2
        && bytes.len() <= 256
        && bytes[0] == b'"'
        && bytes[bytes.len() - 1] == b'"'
        && bytes[1..bytes.len() - 1]
            .iter()
            .all(|b| *b == 0x21 || (0x23..=0x7e).contains(b) || *b >= 0x80))
    .then_some(tag)
}

fn content_length(headers: &reqwest::header::HeaderMap) -> Option<u64> {
    one_header(headers, header::CONTENT_LENGTH)?
        .to_str()
        .ok()?
        .parse()
        .ok()
}

fn cloud_content_headers(headers: &reqwest::header::HeaderMap) -> bool {
    one_header(headers, header::CONTENT_TYPE).is_some_and(|v| allows_content(v, true))
        && (!headers.contains_key(header::CONTENT_ENCODING)
            || one_header(headers, header::CONTENT_ENCODING)
                .is_some_and(|value| value.as_bytes().eq_ignore_ascii_case(b"identity")))
}

fn cloud_representation_matches(
    identity: &CloudIdentity,
    request: Option<(&str, bool)>,
    status: StatusCode,
    headers: &reqwest::header::HeaderMap,
) -> bool {
    if !cloud_content_headers(headers) || strong_etag(headers) != Some(&identity.etag) {
        return false;
    }
    match (request, status) {
        (Some((range, _)), StatusCode::PARTIAL_CONTENT) => {
            matching_cloud_range(range, headers) == Some(identity.length)
        }
        (None, StatusCode::OK) => {
            !headers.contains_key(header::CONTENT_RANGE) && content_length(headers) == Some(identity.length)
        }
        _ => false,
    }
}

fn matching_cloud_range(request: &str, headers: &reqwest::header::HeaderMap) -> Option<u64> {
    let (first, last) = request.strip_prefix("bytes=")?.split_once('-')?;
    let (actual, total) = one_header(headers, header::CONTENT_RANGE)?
        .to_str()
        .ok()?
        .strip_prefix("bytes ")?
        .split_once('/')?;
    let (start, end) = actual.split_once('-')?;
    let (start, end, total) = (
        start.parse::<u64>().ok()?,
        end.parse::<u64>().ok()?,
        total.parse::<u64>().ok()?,
    );
    if end < start || end >= total || content_length(headers) != Some(end - start + 1) {
        return None;
    }
    let exact = match (first.parse::<u64>(), last.parse::<u64>()) {
        (Ok(a), Ok(b)) => start == a && end == b.min(total - 1),
        (Ok(a), Err(_)) if last.is_empty() => start == a && end == total - 1,
        (Err(_), Ok(suffix)) if first.is_empty() && suffix > 0 => {
            start == total.saturating_sub(suffix) && end == total - 1
        }
        _ => false,
    };
    exact.then_some(total)
}

fn allows_content(value: &hyper::header::HeaderValue, cloud: bool) -> bool {
    if !cloud {
        return supported_content(value);
    }
    value
        .to_str()
        .ok()
        .and_then(|v| v.split(';').next())
        .is_some_and(|v| {
            ["video/mp4", "video/quicktime", "application/octet-stream"]
                .iter()
                .any(|allowed| v.trim().eq_ignore_ascii_case(allowed))
        })
}

fn content_mime(value: Option<&hyper::header::HeaderValue>) -> Option<String> {
    Some(
        value?
            .to_str()
            .ok()?
            .split(';')
            .next()?
            .trim()
            .to_ascii_lowercase(),
    )
}

fn is_hls_media_content_type(value: Option<&hyper::header::HeaderValue>) -> bool {
    let Some(mime) = content_mime(value) else {
        return false;
    };
    mime.starts_with("video/")
        || mime.starts_with("audio/")
        || matches!(
            mime.as_str(),
            "application/octet-stream" | "binary/octet-stream" | "application/mp4" | "text/vtt"
        )
}

fn is_subtitle_content_type(value: Option<&hyper::header::HeaderValue>) -> bool {
    let Some(mime) = content_mime(value) else {
        return true;
    };
    matches!(
        mime.as_str(),
        "text/plain"
            | "text/vtt"
            | "text/srt"
            | "application/srt"
            | "application/x-subrip"
            | "text/x-ssa"
            | "text/x-ass"
            | "application/ttml+xml"
            | "application/octet-stream"
    )
}

fn valid_prefix(bytes: &[u8], cloud: bool) -> bool {
    if !cloud {
        return container_prefix(bytes);
    }
    // Restrict this untrusted provider route to standalone MP4/QuickTime; no
    // manifests, transport streams, linked MKV chapters, or audio-only routes.
    bytes.get(4..8) == Some(b"ftyp")
}

fn valid_request_envelope(route: &Route, request: &Request<Incoming>) -> bool {
    let head = request.method() == Method::HEAD;
    request.uri().query().is_none()
        && request.uri().authority().is_none()
        && !request.headers().contains_key(header::ORIGIN)
        && request
            .headers()
            .get(header::HOST)
            .is_some_and(|value| value.as_bytes() == route.host.as_bytes())
        && (head || request.method() == Method::GET)
}

fn sniff_prefix(bytes: &[u8]) -> &[u8] {
    bytes
        .strip_prefix(b"\xef\xbb\xbf")
        .unwrap_or(bytes)
        .trim_ascii_start()
}

async fn serve(route: &Route, request: Request<Incoming>) -> Response<Body> {
    if !valid_request_envelope(route, &request) {
        return empty(StatusCode::NOT_FOUND);
    }
    if route.cloud.as_ref().is_some_and(|c| !(c.authorize)()) {
        return empty(StatusCode::NOT_FOUND);
    }

    let path = request.uri().path();
    let origin = &route.origin;
    let subtitle = route.subtitles.get(path);
    let (url, headers) = if let Some((url, headers)) = subtitle {
        (url.clone(), headers)
    } else if path == route.path {
        (origin.url.clone(), &origin.headers)
    } else if let Some(hls) = &route.hls {
        let routes = hls.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(url) = routes.targets.get(path) else {
            return empty(StatusCode::NOT_FOUND);
        };
        (url.clone(), &origin.headers)
    } else {
        return empty(StatusCode::NOT_FOUND);
    };

    let head = request.method() == Method::HEAD;
    let playlist = path.ends_with(".m3u8");
    let range = match request.headers().get(header::RANGE) {
        Some(value) if !playlist => match single_range(value) {
            Some(range) => Some(range),
            None => return empty(StatusCode::RANGE_NOT_SATISFIABLE),
        },
        _ => None,
    };
    // A rewritten playlist has its own length and cannot use upstream byte ranges.
    let method = if head && !playlist {
        Method::HEAD
    } else {
        Method::GET
    };
    let mut upstream_req = origin
        .client
        .request(method, url.clone())
        .headers(headers.clone());
    if let Some((value, _)) = range {
        upstream_req = upstream_req.header(header::RANGE, value);
    }
    if let Some(identity) = &route.identity {
        upstream_req = upstream_req.header(header::IF_MATCH, &identity.etag);
    }
    let Ok(mut response) = upstream_req.send().await else {
        return empty(StatusCode::BAD_GATEWAY);
    };
    let status = response.status();
    if status == StatusCode::RANGE_NOT_SATISFIABLE {
        return empty(status);
    }
    if !matches!(status, StatusCode::OK | StatusCode::PARTIAL_CONTENT)
        || route
            .identity
            .as_ref()
            .is_some_and(|id| !cloud_representation_matches(id, range, status, response.headers()))
    {
        return empty(StatusCode::BAD_GATEWAY);
    }
    if route.cloud.as_ref().is_some_and(|c| !(c.authorize)()) {
        return empty(StatusCode::NOT_FOUND);
    }
    let out = copy_media_headers(Response::builder().status(status), response.headers());
    let mut prefix = Vec::new();
    if !head && !playlist {
        while prefix.len() < 16 || sniff_prefix(&prefix).len() < 10 {
            if prefix.len() >= 1024 {
                return empty(StatusCode::BAD_GATEWAY);
            }
            match response.chunk().await {
                Ok(Some(chunk)) => prefix.extend_from_slice(&chunk),
                Ok(None) => break,
                Err(_) => return empty(StatusCode::BAD_GATEWAY),
            }
        }
    }
    let content_type = response.headers().get(header::CONTENT_TYPE);
    let sniff = sniff_prefix(&prefix);
    let manifest = sniff
        .get(..7)
        .is_some_and(|tag| tag.eq_ignore_ascii_case(b"#EXTM3U"))
        || matches!(
            content_mime(content_type).as_deref(),
            Some(
                "application/vnd.apple.mpegurl"
                    | "application/x-mpegurl"
                    | "audio/mpegurl"
                    | "audio/x-mpegurl"
            )
        );
    let zero = status == StatusCode::OK || range.is_none_or(|(_, zero)| zero);
    if playlist || manifest {
        if subtitle.is_some() || route.hls.is_none() || !zero {
            return empty(StatusCode::BAD_GATEWAY);
        }
        return serve_hls_playlist(route, &url, response, prefix, head).await;
    }

    let allowed = if subtitle.is_some() {
        let start = sniff[..sniff.len().min(10)].to_ascii_lowercase();
        is_subtitle_content_type(content_type)
            && !start.starts_with(b"<!doctype")
            && !start.starts_with(b"<html")
    } else if route.hls.is_some() {
        is_hls_media_content_type(content_type)
            && (head || !zero || path != route.path || container_prefix(&prefix))
    } else {
        let cloud = route.cloud.is_some();
        content_type.is_some_and(|value| allows_content(value, cloud))
            && (head || !zero || (prefix.len() >= 12 && valid_prefix(&prefix, cloud)))
    };
    if !allowed {
        return empty(StatusCode::BAD_GATEWAY);
    }
    if head {
        return empty_with_headers(out);
    }
    stream_response(out, prefix, response)
}

async fn serve_hls_playlist(
    route: &Route,
    url: &reqwest::Url,
    mut response: reqwest::Response,
    mut bytes: Vec<u8>,
    head: bool,
) -> Response<Body> {
    if response
        .content_length()
        .is_some_and(|len| len > MAX_HLS_PLAYLIST_BYTES as u64)
    {
        return empty(StatusCode::BAD_GATEWAY);
    }
    loop {
        if bytes.len() > MAX_HLS_PLAYLIST_BYTES {
            return empty(StatusCode::BAD_GATEWAY);
        }
        match response.chunk().await {
            Ok(Some(chunk)) => bytes.extend_from_slice(&chunk),
            Ok(None) => break,
            Err(_) => return empty(StatusCode::BAD_GATEWAY),
        }
    }
    let Ok(body) = std::str::from_utf8(&bytes) else {
        return empty(StatusCode::BAD_GATEWAY);
    };
    let Some(hls) = &route.hls else {
        return empty(StatusCode::BAD_GATEWAY);
    };
    let mut routes = hls.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(rewritten) = rewrite_playlist(body, url, &route.host, &mut routes) else {
        return empty(StatusCode::BAD_GATEWAY);
    };
    let builder = Response::builder()
        .header(header::CONTENT_TYPE, "application/vnd.apple.mpegurl")
        .header(header::CONTENT_LENGTH, rewritten.len());
    if head {
        return empty_with_headers(builder);
    }
    let body = http_body_util::Full::new(Bytes::from(rewritten)).map_err(|never| match never {});
    builder.body(body.boxed_unsync()).expect("static response")
}

// FFmpeg checks the local path suffix against the demuxer. Never copy a
// provider's filename or query into that path.
fn media_suffix(url: &reqwest::Url, fallback: &'static str) -> &'static str {
    let path = url.path().to_ascii_lowercase();
    [
        ".m3u8", ".ts", ".m4s", ".mp4", ".aac", ".ac3", ".eac3", ".mp3", ".vtt", ".webvtt", ".m4a", ".m4v",
    ]
    .into_iter()
    .find(|suffix| path.ends_with(suffix))
    .unwrap_or(fallback)
}

fn rewrite_playlist(
    body: &str,
    current: &reqwest::Url,
    host: &str,
    routes: &mut HlsRoutes,
) -> Option<String> {
    let body = body.trim_start_matches('\u{feff}').trim_start();
    if body.lines().next()?.trim_end() != "#EXTM3U" {
        return None;
    }
    let mut out = String::with_capacity(body.len());
    let mut local = |raw: &str, fallback| {
        let url = current.join(raw.trim()).ok()?;
        if raw.trim().is_empty()
            || url.scheme() != current.scheme()
            || url.origin() != current.origin()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.fragment().is_some()
        {
            return None;
        }
        let suffix = if fallback == ".m3u8" {
            fallback
        } else {
            media_suffix(&url, fallback)
        };
        let path = routes.register(url, suffix)?;
        Some(format!("http://{host}{path}"))
    };
    static URI: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"(?i)\bURI\s*=\s*").expect("URI attribute"));
    let mut variant = false;
    let mut segment = ".ts";
    for line in body.lines().map(str::trim).filter(|line| !line.is_empty()) {
        if !line.starts_with('#') {
            out.push_str(&local(line, if variant { ".m3u8" } else { segment })?);
            variant = false;
        } else if line.starts_with("#EXT") {
            let tag = line.split(':').next()?;
            let suffix = match tag {
                "#EXT-X-STREAM-INF" => {
                    variant = true;
                    ".m3u8"
                }
                "#EXT-X-MEDIA" | "#EXT-X-I-FRAME-STREAM-INF" | "#EXT-X-RENDITION-REPORT" => ".m3u8",
                "#EXT-X-MAP" => {
                    segment = ".m4s";
                    ".mp4"
                }
                "#EXT-X-KEY" | "#EXT-X-SESSION-KEY" => ".key",
                _ => segment,
            };
            let mut rest = line;
            while let Some(attr) = URI.find(rest) {
                let before = &rest[..attr.start()];
                let value = &rest[attr.end()..];
                let (raw, after) = value.strip_prefix('"')?.split_once('"')?;
                if before.contains("://") {
                    return None;
                }
                out.push_str(before);
                out.push_str("URI=\"");
                out.push_str(&local(raw, suffix)?);
                out.push('"');
                rest = after;
            }
            if rest.contains("://") {
                return None;
            }
            out.push_str(rest);
        } else {
            continue;
        }
        out.push('\n');
        if out.len() > MAX_HLS_PLAYLIST_BYTES * 4 {
            return None;
        }
    }
    Some(out)
}

fn copy_media_headers(
    mut builder: hyper::http::response::Builder,
    headers: &reqwest::header::HeaderMap,
) -> hyper::http::response::Builder {
    for name in [
        header::CONTENT_TYPE,
        header::CONTENT_RANGE,
        header::CONTENT_LENGTH,
        header::ACCEPT_RANGES,
    ] {
        if let Some(value) = headers.get(&name) {
            builder = builder.header(name, value.clone());
        }
    }
    builder
}

fn empty_with_headers(builder: hyper::http::response::Builder) -> Response<Body> {
    builder
        .body(
            Empty::<Bytes>::new()
                .map_err(|never| match never {})
                .boxed_unsync(),
        )
        .unwrap_or_else(|_| empty(StatusCode::BAD_GATEWAY))
}

fn stream_response(
    builder: hyper::http::response::Builder,
    prefix: Vec<u8>,
    response: reqwest::Response,
) -> Response<Body> {
    let first =
        stream::iter((!prefix.is_empty()).then(|| Ok::<_, io::Error>(Frame::data(Bytes::from(prefix)))));
    let rest = stream::unfold(Some(response), |response| async move {
        let mut response = response?;
        match response.chunk().await {
            Ok(Some(chunk)) => Some((Ok(Frame::data(chunk)), Some(response))),
            Ok(None) => None,
            Err(_) => Some((Err(io::Error::other("Media response ended unexpectedly")), None)),
        }
    });
    builder
        .body(StreamBody::new(futures::StreamExt::chain(first, rest)).boxed_unsync())
        .unwrap_or_else(|_| empty(StatusCode::BAD_GATEWAY))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::servers::models::{ServerItemRef, ServerPlaybackTarget};

    #[test]
    fn cloud_representation_binds_exact_byte_ranges_to_admitted_version() {
        let tag = header::HeaderValue::from_static(r#""approved-v1""#);
        let identity = CloudIdentity {
            etag: tag.clone(),
            length: 1_000,
        };
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(header::ETAG, tag);
        headers.insert(
            header::CONTENT_TYPE,
            header::HeaderValue::from_static("video/mp4"),
        );
        headers.insert(header::CONTENT_LENGTH, header::HeaderValue::from_static("600"));
        headers.insert(
            header::CONTENT_RANGE,
            header::HeaderValue::from_static("bytes 400-999/1000"),
        );
        let range = Some(("bytes=400-", false));
        assert!(cloud_representation_matches(
            &identity,
            range,
            StatusCode::PARTIAL_CONTENT,
            &headers
        ));
        assert!(!cloud_representation_matches(
            &identity,
            range,
            StatusCode::OK,
            &headers
        ));
        headers.insert(header::CONTENT_LENGTH, header::HeaderValue::from_static("599"));
        assert!(!cloud_representation_matches(
            &identity,
            range,
            StatusCode::PARTIAL_CONTENT,
            &headers
        ));
        headers.insert(header::CONTENT_LENGTH, header::HeaderValue::from_static("600"));
        headers.insert(header::ETAG, header::HeaderValue::from_static(r#""approved-v2""#));
        assert!(!cloud_representation_matches(
            &identity,
            range,
            StatusCode::PARTIAL_CONTENT,
            &headers
        ));
        headers.insert(
            header::ETAG,
            header::HeaderValue::from_static(r#"W/"approved-v1""#),
        );
        assert!(strong_etag(&headers).is_none());
    }

    #[test]
    fn cloud_video_header_requires_plain_fast_start_video_metadata() {
        fn atom(tag: &[u8; 4], bytes: &[u8]) -> Vec<u8> {
            [&((8 + bytes.len()) as u32).to_be_bytes()[..], tag, bytes].concat()
        }
        let head = atom(b"ftyp", b"isom\0\0\0\0");
        let vide = atom(b"hdlr", b"\0\0\0\0\0\0\0\0vide");
        let good = [&head[..], &atom(b"moov", &vide)].concat();
        assert_eq!(inspect_cloud_header(&good), Some(true));
        for tag in [b"pssh", b"sinf", b"encv", b"mvex"] {
            let protected = [&vide[..], &atom(tag, b"")].concat();
            assert_eq!(
                inspect_cloud_header(&[&head[..], &atom(b"moov", &protected)].concat()),
                Some(false)
            );
        }
        assert_eq!(
            inspect_cloud_header(&[&head[..], &atom(b"mdat", b"")].concat()),
            Some(false)
        );
        assert_eq!(inspect_cloud_header(&good[..good.len() - 1]), None);
        assert_eq!(
            inspect_cloud_header(&[&head[..], &atom(b"moov", b"soun")].concat()),
            Some(false)
        );
    }

    #[tokio::test]
    async fn only_direct_media_at_the_exact_configured_origin_can_open_a_relay() {
        let base = "https://server.invalid:8920/base";
        assert!(is_same_server_origin(
            base,
            "https://server.invalid:8920/base/film.mkv?api_key=synthetic"
        ));
        for invalid in [
            "https://server.invalid:8096/base/film.mkv",
            "http://server.invalid:8920/base/film.mkv",
            "https://foreign.invalid:8920/base/film.mkv",
            "https://user:password@server.invalid:8920/base/film.mkv",
            "file:///local/film.mkv",
        ] {
            assert!(!is_same_server_origin(base, invalid));
        }
        let mut media = ServerPlaybackSession {
            target: ServerPlaybackTarget {
                item: ServerItemRef {
                    connection_id: "fixture".into(),
                    item_id: "video".into(),
                },
                media_source_id: None,
            },
            media_source_id: "media".into(),
            url: "https://server.invalid:8920/base/playlist.m3u8".into(),
            headers: Default::default(),
            subtitles: vec![],
            play_session_id: None,
            play_method: ServerPlayMethod::DirectPlay,
            audio_tracks: vec![],
            burn_in_subtitles: vec![],
            transcode_reasons: vec![],
        };
        assert!(open(base, &media).await.is_err());
        media.url = "https://foreign.invalid:8920/film.mkv".into();
        assert!(open(base, &media).await.is_err());
    }

    #[tokio::test]
    async fn original_download_rejects_other_origins_credentials_and_playlists() {
        let base = "http://127.0.0.1:8438";
        for url in [
            "http://127.0.0.1:8439/Items/source/Download",
            "http://user:password@127.0.0.1:8438/Items/source/Download",
            "http://127.0.0.1:8438/playlist.m3u8?temporary=1",
            "http://127.0.0.1:8438/manifest.mpd",
        ] {
            let item = ServerDownload {
                url: url.into(),
                headers: [("Authorization".into(), "fixture-header".into())].into(),
                subtitles: vec![],
            };
            assert!(
                open_original_download(base, "private-fixture".into(), &item)
                    .await
                    .is_err()
            );
        }
    }

    #[test]
    fn long_playlists_keep_every_route_and_reuse_them_on_refresh() {
        use std::fmt::Write;
        let base = reqwest::Url::parse("https://server.invalid/index").unwrap();
        let mut routes = HlsRoutes::default();
        let mut body = String::from("#EXTM3U\n");
        for i in 0..5000 {
            writeln!(body, "#EXTINF:4,\nchunk/{i}?token=private").unwrap();
        }
        let result = rewrite_playlist(&body, &base, "localhost", &mut routes).unwrap();
        assert_eq!(
            rewrite_playlist(&body, &base, "localhost", &mut routes).unwrap(),
            result
        );
        assert_eq!(routes.targets.len(), 5000);
        for (i, path) in result
            .lines()
            .filter_map(|line| line.strip_prefix("http://localhost"))
            .enumerate()
        {
            assert!(path.ends_with(".ts") && !path.contains("private"));
            assert_eq!(routes.targets[path].path(), format!("/chunk/{i}"));
        }
    }

    #[test]
    fn playlist_attributes_and_extensionless_fragments_stay_local() {
        let base = reqwest::Url::parse("https://server.invalid/index").unwrap();
        let mut routes = HlsRoutes::default();
        let body = "#EXTM3U\n#EXT-X-MAP:URI=\"init?token=x\"\n#EXT-X-KEY:METHOD=AES-128,uri=\"key\"\n#EXTINF:3,\nchunk\n";
        let result = rewrite_playlist(body, &base, "localhost", &mut routes).unwrap();
        assert!(result.contains(".mp4\"") && result.contains(".key\"") && result.ends_with(".m4s\n"));
        assert!(!result.contains("token"));
        for bad in [
            "URI=\"//evil.invalid/key\"",
            "uri = \"https://evil.invalid/key\"",
            "URI=https://server.invalid/raw",
            "URI=\"http://user@server.invalid/key\"",
            "URI=\"file:///key\"",
        ] {
            let body = format!("#EXTM3U\n#EXT-X-KEY:METHOD=AES-128,{bad}\n");
            assert!(rewrite_playlist(&body, &base, "localhost", &mut routes).is_none());
        }
    }

    #[tokio::test]
    async fn cloud_rechecks_wait_between_ticks_and_revoke_the_listener() {
        let socket = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let host = socket.local_addr().unwrap().to_string();
        let start = tokio::time::Instant::now();
        let route = Route {
            host: host.clone(),
            path: "/media/test".into(),
            origin: Origin {
                client: build_relay_client(None).unwrap(),
                url: "https://server.invalid/video.mp4".parse().unwrap(),
                headers: header::HeaderMap::new(),
            },
            cloud: Some(CloudFilePolicy {
                target_guard: nuvio_net::target_guard::LocalTargetGuard::new(),
                authorize: Arc::new(|| false),
                expected_size: None,
            }),
            identity: None,
            subtitles: HashMap::new(),
            hls: None,
        };
        let task = spawn_relay_server(socket, Arc::new(route));
        tokio::time::timeout(Duration::from_secs(3), task)
            .await
            .unwrap()
            .unwrap();
        assert!(start.elapsed() >= Duration::from_millis(490));
        assert!(tokio::net::TcpStream::connect(&host).await.is_err());
    }

    #[tokio::test]
    async fn hls_transcode_relay_rewrites_playlists_isolates_headers_and_relays_subtitles() {
        use std::io::{BufRead, BufReader, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let finished = stop.clone();
        let requests = Arc::new(Mutex::new(Vec::<String>::new()));
        let recorded = requests.clone();
        let worker = std::thread::spawn(move || {
            while !finished.load(std::sync::atomic::Ordering::Relaxed) {
                let Ok((mut stream, _)) = listener.accept() else {
                    std::thread::sleep(Duration::from_millis(4));
                    continue;
                };
                stream.set_nonblocking(false).unwrap();
                let mut reader = BufReader::new(&stream);
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or_default() == 0 {
                    continue;
                }
                let target = line.split_whitespace().nth(1).unwrap_or("/");
                let mut has_token = false;
                let mut has_profile = false;
                loop {
                    let mut h = String::new();
                    if reader.read_line(&mut h).unwrap_or_default() == 0 || h.trim().is_empty() {
                        break;
                    }
                    let lower = h.to_ascii_lowercase();
                    if lower.starts_with("x-plex-token: secret-plex-token") {
                        has_token = true;
                    }
                    if lower.starts_with("x-plex-client-profile-extra:") {
                        has_profile = true;
                    }
                }
                recorded.lock().unwrap().push(target.to_owned());
                if !has_token {
                    let _ = write!(
                        stream,
                        "HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    );
                    continue;
                }
                let (ct, body): (&str, &[u8]) = match target {
                    "/video/:/transcode/universal/start?session=abc" => {
                        assert!(has_profile);
                        (
                            "application/octet-stream",
                            b"#EXTM3U\n#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"a\",NAME=\"Eng\",URI=\"audio/index.m3u8\"\n#EXT-X-STREAM-INF:BANDWIDTH=2000000\nvideo/1080.m3u8?q=1\n",
                        )
                    }
                    "/video/:/transcode/universal/video/1080.m3u8?q=1" => (
                        "application/vnd.apple.mpegurl",
                        b"#EXTM3U\n#EXT-X-KEY:METHOD=AES-128,URI=\"/keys/k1.bin\"\n#EXT-X-MAP:URI=\"init.mp4\"\n#EXTINF:4.0,\nseg0.m4s\n#EXTINF:4.0,\nsecond\n#EXT-X-ENDLIST\n",
                    ),
                    "/video/:/transcode/universal/audio/index.m3u8" => (
                        "application/vnd.apple.mpegurl",
                        b"#EXTM3U\n#EXTINF:4.0,\na0.aac\n#EXT-X-ENDLIST\n",
                    ),
                    "/video/:/transcode/universal/video/second" => (
                        "audio/x-mpegurl", b"#EXTM3U\n#EXTINF:1,\nsecret.ts?token=hidden\n#EXT-X-ENDLIST\n",
                    ),
                    "/keys/k1.bin" => ("application/octet-stream", b"0123456789abcdef"),
                    "/video/:/transcode/universal/video/init.mp4" => ("video/mp4", b"\x00\x00\x00\x18ftypmp42"),
                    "/video/:/transcode/universal/video/seg0.m4s" => ("video/mp4", b"\x00\x00\x00\x18stypmsdh"),
                    "/video/:/transcode/universal/audio/a0.aac" => ("audio/aac", b"\xff\xf1\x50\x80\x00\x1f\xfc"),
                    "/library/streams/55" => ("text/plain", b"1\n00:00:01,000 --> 00:00:02,000\nHello\n"),
                    _ => ("text/html", b"<html>404</html>"),
                };
                let status = if ct == "text/html" {
                    "404 Not Found"
                } else {
                    "200 OK"
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(body);
            }
        });

        let mut headers = std::collections::BTreeMap::new();
        headers.insert("X-Plex-Token".into(), "secret-plex-token".into());
        headers.insert(
            "X-Plex-Client-Profile-Extra".into(),
            "add-transcode-target(...)".into(),
        );
        let media = ServerPlaybackSession {
            target: ServerPlaybackTarget {
                item: ServerItemRef {
                    connection_id: "c1".into(),
                    item_id: "10".into(),
                },
                media_source_id: Some("5".into()),
            },
            media_source_id: "5".into(),
            url: format!("{base}/video/:/transcode/universal/start?session=abc"),
            headers,
            subtitles: vec![StreamSubtitle {
                url: format!("{base}/library/streams/55"),
                language: "en".into(),
                name: Some("English".into()),
                headers: None,
            }],
            play_session_id: Some("abc".into()),
            play_method: ServerPlayMethod::Transcode,
            audio_tracks: vec![],
            burn_in_subtitles: vec![],
            transcode_reasons: vec!["Video is transcoding".into()],
        };

        let lease = open(&base, &media).await.unwrap();
        assert!(!lease.url().contains("secret-plex-token"));
        assert!(!lease.url().contains("start.m3u8"));
        assert_eq!(lease.subtitles().len(), 1);
        assert!(lease.subtitles()[0].headers.is_none());
        assert!(!lease.subtitles()[0].url.contains("/library/streams/55"));

        let client = reqwest::Client::new();
        let master = client
            .get(lease.url())
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        assert!(master.starts_with("#EXTM3U"));
        assert!(!master.contains("video/1080.m3u8"));
        assert!(!master.contains("audio/index.m3u8"));
        let variant_url = master.lines().find(|l| l.starts_with("http://")).unwrap();
        let variant = client
            .get(variant_url)
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        assert!(!variant.contains("/keys/k1.bin"));
        assert!(!variant.contains("seg0.m4s"));

        let seg_url = variant.lines().find(|l| l.starts_with("http://")).unwrap();
        assert!(seg_url.ends_with(".m4s"));
        let second = variant
            .lines()
            .filter(|l| l.starts_with("http://"))
            .nth(1)
            .unwrap();
        let nested = client.get(second).send().await.unwrap().text().await.unwrap();
        assert!(nested.starts_with("#EXTM3U") && !nested.contains("secret") && !nested.contains("hidden"));
        let seg = client.get(seg_url).send().await.unwrap().bytes().await.unwrap();
        assert_eq!(seg.as_ref(), b"\x00\x00\x00\x18stypmsdh");

        let sub = client
            .get(&lease.subtitles()[0].url)
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        assert!(sub.contains("Hello"));

        drop(lease);
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        worker.join().unwrap();
    }

    #[tokio::test]
    async fn hls_relay_rejects_cross_origin_playlist_references() {
        use std::io::{BufRead, BufReader, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let worker = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(&stream);
            let mut line = String::new();
            let _ = reader.read_line(&mut line);
            let body = b"#EXTM3U\n#EXTINF:4.0,\nhttps://evil.invalid/leak.ts\n";
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: application/vnd.apple.mpegurl\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(body);
        });
        let media = ServerPlaybackSession {
            target: ServerPlaybackTarget {
                item: ServerItemRef {
                    connection_id: "c1".into(),
                    item_id: "10".into(),
                },
                media_source_id: Some("5".into()),
            },
            media_source_id: "5".into(),
            url: format!("{base}/master.m3u8"),
            headers: Default::default(),
            subtitles: vec![],
            play_session_id: None,
            play_method: ServerPlayMethod::Transcode,
            audio_tracks: vec![],
            burn_in_subtitles: vec![],
            transcode_reasons: vec![],
        };
        let lease = open(&base, &media).await.unwrap();
        let status = reqwest::Client::new()
            .get(lease.url())
            .send()
            .await
            .unwrap()
            .status();
        assert_eq!(status, StatusCode::BAD_GATEWAY);
        worker.join().unwrap();
    }
}
