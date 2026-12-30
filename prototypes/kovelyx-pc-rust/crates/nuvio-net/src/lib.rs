//! HTTP client shared by the addon, metadata and image layers.
//!
//! Mirrors NuvioDesktop's desktop OkHttp client (`AddonPlatform.desktop.kt`): 60 s timeouts,
//! redirects followed, `Accept: application/json` for API calls, gzip/brotli/deflate. The
//! opt-in "Use IPv4 only" setting binds sockets to IPv4 so dual-stack hosts never race IPv6.
//! Names resolve IPv4 first, as `DesktopIPv4FirstDns` makes them for the upstream OkHttp client.

pub mod image_cache;
pub mod ipv4_first;
pub mod log_privacy;
pub mod log_releases;
pub mod media_download;
pub mod target_guard;

pub use image_cache::{
    CachedImage, DEFAULT_IMAGE_CACHE_BYTES, ImageCache, ImageFetchRequest, ImageRequestResolver,
    decode_argb_pixels, dominant_color_of,
};

use std::net::{IpAddr, Ipv4Addr};
use std::path::Path;
use std::time::Duration;

use reqwest::header::{ACCEPT, CACHE_CONTROL, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue};

/// Default request timeout (connect + read), as in NuvioDesktop.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(60);
/// Upper bound for text responses (catalogs, metas, streams).
pub const MAX_TEXT_BYTES: usize = 32 * 1024 * 1024;
/// Upper bound for binary responses (images).
pub const MAX_BINARY_BYTES: usize = 24 * 1024 * 1024;

#[derive(Debug)]
pub enum NetError {
    InvalidUrl(String),
    Status { status: u16, url: String },
    Timeout(String),
    TooLarge(String),
    Request(String),
}

/// Shows only scheme and host; paths, queries, fragments and credentials are never printed.
pub fn redact_url(url: &str) -> String {
    let Ok(parsed) = reqwest::Url::parse(url) else {
        return "<redacted>".to_string();
    };
    let mut host = parsed.host_str().unwrap_or("<redacted>").to_string();
    if let Some(port) = parsed.port() {
        host.push(':');
        host.push_str(&port.to_string());
    }
    if parsed.path() != "/" || parsed.query().is_some() || parsed.fragment().is_some() {
        format!("{}://{host}/<redacted>", parsed.scheme())
    } else {
        format!("{}://{host}", parsed.scheme())
    }
}

/// Redacts every URL embedded in free-form error text (for example reqwest errors). The scheme
/// matches in any case (`HTTPS://` too), as the player accepts it (fix review RSEC-02).
pub fn redact_text(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    let mut rest = text;
    while !rest.is_empty() {
        // ASCII lowercase keeps every byte offset of `rest`.
        let lower = rest.to_ascii_lowercase();
        let http = lower.find("http://");
        let https = lower.find("https://");
        let start = match (http, https) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };
        let Some(start) = start else {
            output.push_str(rest);
            break;
        };
        output.push_str(&rest[..start]);
        let after = &rest[start..];
        let end = after.find(char::is_whitespace).unwrap_or(after.len());
        output.push_str(&redact_url(&after[..end]));
        rest = &after[end..];
    }
    output
}

impl std::fmt::Display for NetError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidUrl(url) => write!(formatter, "invalid URL: {}", redact_url(url)),
            Self::Status { status, url } => {
                write!(formatter, "HTTP {status} for {}", redact_url(url))
            }
            Self::Timeout(url) => write!(formatter, "request timed out: {}", redact_url(url)),
            Self::TooLarge(url) => {
                write!(formatter, "response from {} is too large", redact_url(url))
            }
            Self::Request(message) => {
                write!(formatter, "request failed: {}", redact_text(message))
            }
        }
    }
}

impl std::error::Error for NetError {}

impl NetError {
    fn from_reqwest(error: reqwest::Error, url: &str) -> Self {
        if error.is_timeout() {
            NetError::Timeout(url.to_string())
        } else if error.is_builder() {
            NetError::InvalidUrl(url.to_string())
        } else if let Some(status) = error.status() {
            NetError::Status {
                status: status.as_u16(),
                url: url.to_string(),
            }
        } else {
            NetError::Request(error.to_string())
        }
    }
}

#[derive(Debug, Clone)]
pub struct NetConfig {
    pub ipv4_only: bool,
    pub timeout: Duration,
    pub user_agent: String,
}

impl Default for NetConfig {
    fn default() -> Self {
        Self {
            ipv4_only: false,
            timeout: DEFAULT_TIMEOUT,
            user_agent: nuvio_core::app_user_agent::app_user_agent(),
        }
    }
}

/// A binary response body and its content type.
#[derive(Debug, Clone)]
pub struct BinaryResponse {
    pub bytes: Vec<u8>,
    pub content_type: Option<String>,
}

/// `DefaultRawHttpResponseMaxBytes`.
pub const DEFAULT_RAW_RESPONSE_MAX_BYTES: usize = 1024 * 1024;
/// The marker `httpRequestRaw` appends to a body cut at its size limit.
pub const RAW_TRUNCATION_SUFFIX: &str = "\n...[truncated]";

/// A response of [`HttpClient::request`]: status, final URL (after redirects) and text body.
#[derive(Debug, Clone)]
pub struct RawResponse {
    pub status: u16,
    pub url: String,
    pub body: String,
    /// The `Location` header, for clients that do not follow redirects ([`HttpClient::api`]).
    pub location: Option<String>,
    /// Every response header, names in lower case (`RawHttpResponse.headers`).
    pub headers: Vec<(String, String)>,
}

/// Raw body bytes read up to a limit, with whether one more byte was present.
#[derive(Debug, Clone)]
pub struct RawBytesResponse {
    pub status: u16,
    pub url: String,
    pub bytes: Vec<u8>,
    pub truncated: bool,
    pub headers: Vec<(String, String)>,
}

fn response_header_pairs(headers: &HeaderMap) -> Vec<(String, String)> {
    headers
        .iter()
        .filter_map(|(name, value)| {
            Some((
                name.as_str().to_ascii_lowercase(),
                value.to_str().ok()?.to_owned(),
            ))
        })
        .collect()
}

impl RawResponse {
    /// The first value of header `name` (any case).
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    /// `Response.isSuccessful`.
    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }
}

/// How long an idle connection stays in the pool, and how many per host: OkHttp's default
/// `ConnectionPool(5, 5, MINUTES)`, which upstream's desktop clients keep. reqwest closes idle
/// connections after 90 s, so a title opened a few minutes after the last one paid DNS, TCP and
/// TLS again for every addon (TST-18).
pub const POOL_IDLE_TIMEOUT: Duration = Duration::from_secs(5 * 60);
pub const POOL_MAX_IDLE_PER_HOST: usize = 5;

/// A client builder with the user agent and OkHttp's pool limits. Unlike reqwest, OkHttp adds no
/// `Referer` to a redirect: it would name the redirecting URL, an addon's configuration or an API
/// key included, to the host it leads to (TST-38).
fn okhttp_pool_builder(user_agent: &str) -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .referer(false)
        .user_agent(user_agent.to_owned())
        .pool_idle_timeout(POOL_IDLE_TIMEOUT)
        .pool_max_idle_per_host(POOL_MAX_IDLE_PER_HOST)
}

/// Cheap to clone (the connection pool is shared).
#[derive(Debug, Clone)]
pub struct HttpClient {
    inner: reqwest::Client,
    download: reqwest::Client,
    config: NetConfig,
}

impl HttpClient {
    fn build_download_client(config: &NetConfig) -> Result<reqwest::Client, NetError> {
        let mut builder = okhttp_pool_builder(&config.user_agent)
            .dns_resolver(ipv4_first::Ipv4FirstResolver::system())
            .connect_timeout(Duration::from_secs(15))
            .read_timeout(Duration::from_secs(30))
            .redirect(reqwest::redirect::Policy::none());
        if config.ipv4_only {
            builder = builder.local_address(IpAddr::V4(Ipv4Addr::UNSPECIFIED));
        }
        builder.build().map_err(|e| NetError::Request(e.to_string()))
    }

    pub fn new(config: NetConfig) -> Result<Self, NetError> {
        Self::with_resolver(config, ipv4_first::Ipv4FirstResolver::system())
    }

    /// [`HttpClient::new`] with the name resolver passed in (tests).
    pub fn with_resolver(
        config: NetConfig,
        resolver: std::sync::Arc<ipv4_first::Ipv4FirstResolver>,
    ) -> Result<Self, NetError> {
        let mut builder = okhttp_pool_builder(&config.user_agent)
            .dns_resolver(resolver)
            .connect_timeout(config.timeout)
            .timeout(config.timeout)
            .redirect(reqwest::redirect::Policy::limited(10));
        if config.ipv4_only {
            builder = builder.local_address(IpAddr::V4(Ipv4Addr::UNSPECIFIED));
        }
        let inner = builder.build().map_err(|e| NetError::Request(e.to_string()))?;
        let download = Self::build_download_client(&config)?;
        Ok(Self {
            inner,
            download,
            config,
        })
    }

    /// A client with separate connect and read (inactivity) timeouts and no total timeout,
    /// like an OkHttp client built with `connectTimeout` / `readTimeout`.
    pub fn with_read_timeout(config: NetConfig, connect: Duration, read: Duration) -> Result<Self, NetError> {
        let mut builder = okhttp_pool_builder(&config.user_agent)
            .dns_resolver(ipv4_first::Ipv4FirstResolver::system())
            .connect_timeout(connect)
            .read_timeout(read)
            .redirect(reqwest::redirect::Policy::limited(10));
        if config.ipv4_only {
            builder = builder.local_address(IpAddr::V4(Ipv4Addr::UNSPECIFIED));
        }
        let inner = builder.build().map_err(|e| NetError::Request(e.to_string()))?;
        let download = Self::build_download_client(&config)?;
        Ok(Self {
            inner,
            download,
            config,
        })
    }

    /// `createApiHttpClient` (desktop): redirects are not followed, 15 s to connect, 30 s for
    /// the request.
    pub fn api(config: NetConfig) -> Result<Self, NetError> {
        let mut builder = okhttp_pool_builder(&config.user_agent)
            .dns_resolver(ipv4_first::Ipv4FirstResolver::system())
            .connect_timeout(Duration::from_secs(15))
            .read_timeout(Duration::from_secs(30))
            .timeout(Duration::from_secs(30))
            .redirect(reqwest::redirect::Policy::none());
        if config.ipv4_only {
            builder = builder.local_address(IpAddr::V4(Ipv4Addr::UNSPECIFIED));
        }
        let inner = builder.build().map_err(|e| NetError::Request(e.to_string()))?;
        let download = Self::build_download_client(&config)?;
        Ok(Self {
            inner,
            download,
            config,
        })
    }

    /// The default client ([`HttpClient::new`]: 60 s, up to 10 redirects) behind a
    /// [`target_guard::LocalTargetGuard`]: names resolve through
    /// [`target_guard::GuardedResolver`] and every redirect hop is checked (SEC-04). Callers still
    /// check the first URL with [`target_guard::LocalTargetGuard::check_url`], because a literal IP
    /// is never resolved.
    pub fn guarded(
        config: NetConfig,
        guard: &std::sync::Arc<target_guard::LocalTargetGuard>,
    ) -> Result<Self, NetError> {
        Self::guarded_with_policy(config, guard, guard.redirect_policy(), false)
    }

    /// The guarded resolver with redirects disabled for ordinary requests, for origin-bound media.
    pub fn guarded_no_redirect(
        config: NetConfig,
        guard: &std::sync::Arc<target_guard::LocalTargetGuard>,
    ) -> Result<Self, NetError> {
        Self::guarded_with_policy(config, guard, reqwest::redirect::Policy::none(), false)
    }

    /// Direct delivery with strict origin control. An environment proxy must
    /// not observe or route these requests, and a redirect must not follow.
    pub fn guarded_direct_no_redirect(
        config: NetConfig,
        guard: &std::sync::Arc<target_guard::LocalTargetGuard>,
    ) -> Result<Self, NetError> {
        Self::guarded_with_policy(config, guard, reqwest::redirect::Policy::none(), true)
    }

    fn guarded_with_policy(
        config: NetConfig,
        guard: &std::sync::Arc<target_guard::LocalTargetGuard>,
        redirect: reqwest::redirect::Policy,
        direct: bool,
    ) -> Result<Self, NetError> {
        let mut builder = okhttp_pool_builder(&config.user_agent)
            .connect_timeout(config.timeout)
            .timeout(config.timeout)
            .redirect(redirect)
            .dns_resolver(guard.resolver());
        if direct {
            builder = builder.no_proxy();
        }
        if config.ipv4_only {
            builder = builder.local_address(IpAddr::V4(Ipv4Addr::UNSPECIFIED));
        }
        let inner = builder.build().map_err(|e| NetError::Request(e.to_string()))?;
        let mut download = okhttp_pool_builder(&config.user_agent)
            .connect_timeout(Duration::from_secs(15))
            .read_timeout(Duration::from_secs(30))
            .redirect(reqwest::redirect::Policy::none())
            .dns_resolver(guard.resolver());
        if config.ipv4_only {
            download = download.local_address(IpAddr::V4(Ipv4Addr::UNSPECIFIED));
        }
        let download = download.build().map_err(|e| NetError::Request(e.to_string()))?;
        Ok(Self {
            inner,
            download,
            config,
        })
    }

    pub fn config(&self) -> &NetConfig {
        &self.config
    }

    /// `GET` returning text, with `Accept: application/json`. `force_refresh` adds
    /// `Cache-Control: no-cache` like `fetchAddonResponseText(forceRefresh = true)`.
    pub async fn get_text(
        &self,
        url: &str,
        extra_headers: &[(String, String)],
        force_refresh: bool,
    ) -> Result<String, NetError> {
        let mut headers = HeaderMap::new();
        headers.insert(ACCEPT, HeaderValue::from_static("application/json"));
        if force_refresh {
            headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-cache"));
        }
        append_headers(&mut headers, extra_headers);
        let bytes = self.get_limited(url, headers, MAX_TEXT_BYTES).await?.bytes;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    /// `NetworkStatusRepository.probeReachable`: a `GET` that counts any HTTP status (100–599)
    /// within `timeout` as reachable, and a failure or timeout as unreachable.
    pub async fn probe_reachable(&self, url: &str, timeout: Duration) -> bool {
        let Ok(parsed) = reqwest::Url::parse(url) else {
            return false;
        };
        match self.inner.get(parsed).timeout(timeout).send().await {
            Ok(response) => (100..=599).contains(&response.status().as_u16()),
            Err(_) => false,
        }
    }

    /// A request whose status is returned rather than turned into an error (the trailer
    /// extractor's `performRequest`): `method` with the given headers (they replace the client's
    /// defaults, the user agent included), an optional body and a per-request timeout.
    pub async fn request(
        &self,
        method: &str,
        url: &str,
        headers: &[(String, String)],
        body: Option<String>,
        timeout: Duration,
    ) -> Result<RawResponse, NetError> {
        self.request_limited(method, url, headers, body, timeout, MAX_TEXT_BYTES)
            .await
    }

    /// [`HttpClient::request`] with a body limit of `max_bytes` (`readBoundedResponseBody`): a
    /// longer body fails with [`NetError::TooLarge`].
    pub async fn request_limited(
        &self,
        method: &str,
        url: &str,
        headers: &[(String, String)],
        body: Option<String>,
        timeout: Duration,
        max_bytes: usize,
    ) -> Result<RawResponse, NetError> {
        let parsed = reqwest::Url::parse(url).map_err(|_| NetError::InvalidUrl(url.to_string()))?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(NetError::InvalidUrl(url.to_string()));
        }
        let method = match method.to_ascii_uppercase().as_str() {
            "POST" => reqwest::Method::POST,
            "PUT" => reqwest::Method::PUT,
            "DELETE" => reqwest::Method::DELETE,
            _ => reqwest::Method::GET,
        };
        let mut header_map = HeaderMap::new();
        append_headers(&mut header_map, headers);
        let mut builder = self
            .inner
            .request(method.clone(), parsed)
            .headers(header_map)
            .timeout(timeout);
        if !matches!(method, reqwest::Method::GET | reqwest::Method::HEAD) {
            builder = builder.body(body.unwrap_or_default());
        }
        let mut response = builder.send().await.map_err(|e| NetError::from_reqwest(e, url))?;
        let status = response.status().as_u16();
        let final_url = response.url().to_string();
        let location = response
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|value| value.to_str().ok())
            .map(str::to_string);
        let response_headers = response_header_pairs(response.headers());
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|e| NetError::from_reqwest(e, url))?
        {
            if bytes.len() + chunk.len() > max_bytes {
                return Err(NetError::TooLarge(url.to_string()));
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(RawResponse {
            status,
            url: final_url,
            body: String::from_utf8_lossy(&bytes).into_owned(),
            location,
            headers: response_headers,
        })
    }

    /// `httpRequestRaw` (desktop): `method` with the given headers and body on this client (its
    /// redirect policy and timeouts apply); the body is read up to `max_bytes`, and a longer one
    /// is cut there and ends with [`RAW_TRUNCATION_SUFFIX`].
    pub async fn request_raw(
        &self,
        method: &str,
        url: &str,
        headers: &[(String, String)],
        body: &str,
        max_bytes: usize,
    ) -> Result<RawResponse, NetError> {
        let parsed = reqwest::Url::parse(url).map_err(|_| NetError::InvalidUrl(url.to_string()))?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(NetError::InvalidUrl(url.to_string()));
        }
        let method = reqwest::Method::from_bytes(method.to_ascii_uppercase().as_bytes())
            .map_err(|_| NetError::Request(format!("invalid method {method}")))?;
        let mut header_map = HeaderMap::new();
        append_headers(&mut header_map, headers);
        let mut builder = self.inner.request(method.clone(), parsed).headers(header_map);
        // `buildDesktopRequest` sends a body only for methods that permit one.
        if !matches!(method, reqwest::Method::GET | reqwest::Method::HEAD) {
            builder = builder.body(body.to_string());
        }
        let mut response = builder.send().await.map_err(|e| NetError::from_reqwest(e, url))?;
        let status = response.status().as_u16();
        let final_url = response.url().to_string();
        let location = response
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|value| value.to_str().ok())
            .map(str::to_string);
        let response_headers = response_header_pairs(response.headers());
        let mut bytes = Vec::new();
        let mut truncated = false;
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|e| NetError::from_reqwest(e, url))?
        {
            let room = max_bytes.saturating_sub(bytes.len());
            if chunk.len() > room {
                bytes.extend_from_slice(&chunk[..room]);
                truncated = true;
                break;
            }
            bytes.extend_from_slice(&chunk);
        }
        let mut text = String::from_utf8_lossy(&bytes).into_owned();
        if truncated {
            text.push_str(RAW_TRUNCATION_SUFFIX);
        }
        Ok(RawResponse {
            status,
            url: final_url,
            body: text,
            location,
            headers: response_headers,
        })
    }

    /// `AutoSyncSubtitleHttp.get` raw read: bytes up to `max_bytes`, probing one more byte to
    /// decide `truncated`, with an optional whole-request timeout.
    pub async fn request_raw_bytes(
        &self,
        method: &str,
        url: &str,
        headers: &[(String, String)],
        body: &str,
        max_bytes: usize,
        timeout: Option<Duration>,
    ) -> Result<RawBytesResponse, NetError> {
        let parsed = reqwest::Url::parse(url).map_err(|_| NetError::InvalidUrl(url.to_string()))?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(NetError::InvalidUrl(url.to_string()));
        }
        let method = reqwest::Method::from_bytes(method.to_ascii_uppercase().as_bytes())
            .map_err(|_| NetError::Request(format!("invalid method {method}")))?;
        let mut header_map = HeaderMap::new();
        append_headers(&mut header_map, headers);
        let mut builder = self.inner.request(method.clone(), parsed).headers(header_map);
        if let Some(timeout) = timeout {
            builder = builder.timeout(timeout);
        }
        if !matches!(method, reqwest::Method::GET | reqwest::Method::HEAD) {
            builder = builder.body(body.to_string());
        }
        let mut response = builder.send().await.map_err(|e| NetError::from_reqwest(e, url))?;
        let status = response.status().as_u16();
        let final_url = response.url().to_string();
        let response_headers = response_header_pairs(response.headers());
        let mut bytes = Vec::new();
        let mut truncated = false;
        while bytes.len() < max_bytes {
            let Some(chunk) = response
                .chunk()
                .await
                .map_err(|e| NetError::from_reqwest(e, url))?
            else {
                break;
            };
            if chunk.is_empty() {
                continue;
            }
            let room = max_bytes - bytes.len();
            if chunk.len() > room {
                bytes.extend_from_slice(&chunk[..room]);
                truncated = true;
                break;
            }
            bytes.extend_from_slice(&chunk);
        }
        if !truncated
            && bytes.len() == max_bytes
            && let Some(chunk) = response
                .chunk()
                .await
                .map_err(|e| NetError::from_reqwest(e, url))?
            && !chunk.is_empty()
        {
            truncated = true;
        }
        Ok(RawBytesResponse {
            status,
            url: final_url,
            bytes,
            truncated,
            headers: response_headers,
        })
    }

    /// Streaming download to a file with a hard byte limit, used for the pinned speech model assets.
    /// Mirrors `DesktopAsrModel.fetch`/`saveVerified`: at most 5 manual redirects, only HTTP 200
    /// accepted, no total timeout and exact user-visible failure strings.
    pub async fn download_to_file(
        &self,
        url: &str,
        path: &Path,
        max_bytes: usize,
        mut on_bytes: impl FnMut(u64),
    ) -> Result<u64, String> {
        use std::io::Write;
        let mut location = reqwest::Url::parse(url).map_err(|error| error.to_string())?;
        let mut redirects = 0;
        let mut response = loop {
            let current = self
                .download
                .get(location.clone())
                .send()
                .await
                .map_err(|error| error.to_string())?;
            let status = current.status().as_u16();
            if !(300..=399).contains(&status) {
                break current;
            }
            redirects += 1;
            if redirects > 5 {
                return Err("too many redirects".to_string());
            }
            let next = current
                .headers()
                .get("location")
                .and_then(|value| value.to_str().ok())
                .ok_or_else(|| "missing redirect location".to_string())?;
            location = location.join(next).map_err(|error| error.to_string())?;
        };
        if response.status().as_u16() != 200 {
            return Err(format!("HTTP {}", response.status().as_u16()));
        }
        let mut file = std::fs::File::create(path).map_err(|error| error.to_string())?;
        let mut written = 0u64;
        while let Some(chunk) = response.chunk().await.map_err(|error| error.to_string())? {
            written += chunk.len() as u64;
            if written > max_bytes as u64 {
                return Err("Model file exceeds expected size".to_string());
            }
            file.write_all(&chunk).map_err(|error| error.to_string())?;
            on_bytes(written);
        }
        file.flush().map_err(|error| error.to_string())?;
        Ok(written)
    }

    /// The status of a `GET` with `Range: bytes=start-end` (the body is not read), or `None`
    /// when the request fails or times out (the client's own timeouts apply).
    pub async fn range_status(
        &self,
        url: &str,
        headers: &[(String, String)],
        start: u64,
        end: u64,
    ) -> Option<u16> {
        let parsed = reqwest::Url::parse(url).ok()?;
        let mut header_map = HeaderMap::new();
        append_headers(&mut header_map, headers);
        header_map.insert(
            reqwest::header::RANGE,
            HeaderValue::try_from(format!("bytes={start}-{end}")).ok()?,
        );
        let response = self.inner.get(parsed).headers(header_map).send().await.ok()?;
        Some(response.status().as_u16())
    }

    /// `GET` returning raw bytes (images).
    pub async fn get_binary(
        &self,
        url: &str,
        extra_headers: &[(String, String)],
    ) -> Result<BinaryResponse, NetError> {
        let mut headers = HeaderMap::new();
        append_headers(&mut headers, extra_headers);
        self.get_limited(url, headers, MAX_BINARY_BYTES).await
    }

    async fn get_limited(
        &self,
        url: &str,
        headers: HeaderMap,
        limit: usize,
    ) -> Result<BinaryResponse, NetError> {
        self.get_limited_timed(url, headers, limit)
            .await
            .map(|(response, _)| response)
    }

    /// [`HttpClient::get_text`] with how long the answer took (stream search diagnostics).
    pub async fn get_text_timed(
        &self,
        url: &str,
        extra_headers: &[(String, String)],
        force_refresh: bool,
    ) -> Result<(String, RequestTiming), NetError> {
        let mut headers = HeaderMap::new();
        headers.insert(ACCEPT, HeaderValue::from_static("application/json"));
        if force_refresh {
            headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-cache"));
        }
        append_headers(&mut headers, extra_headers);
        let (response, timing) = self.get_limited_timed(url, headers, MAX_TEXT_BYTES).await?;
        Ok((String::from_utf8_lossy(&response.bytes).into_owned(), timing))
    }

    async fn get_limited_timed(
        &self,
        url: &str,
        headers: HeaderMap,
        limit: usize,
    ) -> Result<(BinaryResponse, RequestTiming), NetError> {
        let started = std::time::Instant::now();
        let parsed = reqwest::Url::parse(url).map_err(|_| NetError::InvalidUrl(url.to_string()))?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(NetError::InvalidUrl(url.to_string()));
        }
        let mut response = self
            .inner
            .get(parsed)
            .headers(headers)
            .send()
            .await
            .map_err(|e| NetError::from_reqwest(e, url))?;
        let headers_after = started.elapsed();
        let version = response.version();
        let remote_ipv6 = response.remote_addr().map(|addr| addr.is_ipv6());
        let status = response.status();
        if !status.is_success() {
            return Err(NetError::Status {
                status: status.as_u16(),
                url: url.to_string(),
            });
        }
        if response.content_length().is_some_and(|len| len as usize > limit) {
            return Err(NetError::TooLarge(url.to_string()));
        }
        let content_type = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .map(str::to_string);
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|e| NetError::from_reqwest(e, url))?
        {
            if bytes.len() + chunk.len() > limit {
                return Err(NetError::TooLarge(url.to_string()));
            }
            bytes.extend_from_slice(&chunk);
        }
        let timing = RequestTiming {
            headers: headers_after,
            total: started.elapsed(),
            bytes: bytes.len(),
            http_version: format!("{version:?}"),
            remote_ipv6,
        };
        Ok((BinaryResponse { bytes, content_type }, timing))
    }
}

/// How a request went, for diagnostics logs: no URL, no address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestTiming {
    /// From the start of the request to the response headers (DNS, connect, TLS, server time).
    pub headers: Duration,
    /// Until the whole body was read.
    pub total: Duration,
    pub bytes: usize,
    /// `HTTP/1.1`, `HTTP/2.0`.
    pub http_version: String,
    /// Whether the connection went over IPv6 (`None` behind a proxy or when unknown).
    pub remote_ipv6: Option<bool>,
}

impl RequestTiming {
    /// `IPv4` / `IPv6` / `?` for log lines.
    pub fn family(&self) -> &'static str {
        match self.remote_ipv6 {
            Some(true) => "IPv6",
            Some(false) => "IPv4",
            None => "?",
        }
    }
}

fn append_headers(headers: &mut HeaderMap, extra: &[(String, String)]) {
    for (name, value) in extra {
        match (
            HeaderName::try_from(name.as_str()),
            HeaderValue::try_from(value.as_str()),
        ) {
            (Ok(name), Ok(value)) => {
                headers.insert(name, value);
            }
            _ => log::debug!("skipping invalid request header {name:?}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    /// Serves `count` canned responses on 127.0.0.1 and returns the base URL.
    fn serve(responses: Vec<(u16, &'static str)>) -> (String, std::thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let mut requests = Vec::new();
            for (status, body) in responses {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buffer = [0u8; 4096];
                let read = stream.read(&mut buffer).unwrap();
                requests.push(String::from_utf8_lossy(&buffer[..read]).into_owned());
                let response = format!(
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(response.as_bytes()).unwrap();
            }
            requests
        });
        (base, handle)
    }

    // TST-38: an addon's URL carries its configuration; the host it redirects to must not get it.
    #[tokio::test]
    async fn a_redirect_does_not_name_the_page_it_came_from() {
        let (target, target_server) = serve(vec![(200, "{}")]);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addon = format!("http://{}", listener.local_addr().unwrap());
        let redirect = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buffer = [0u8; 4096];
            let _ = stream.read(&mut buffer).unwrap();
            let response = format!(
                "HTTP/1.1 302 Found\r\nLocation: {target}/streams.json\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            stream.write_all(response.as_bytes()).unwrap();
        });
        let client = HttpClient::new(NetConfig::default()).unwrap();
        client
            .get_text(&format!("{addon}/key=secret/stream/movie/1.json"), &[], false)
            .await
            .unwrap();
        redirect.join().unwrap();
        let request = target_server.join().unwrap().remove(0).to_lowercase();
        assert!(request.starts_with("get /streams.json "), "{request}");
        assert!(!request.contains("referer:"), "{request}");
        assert!(!request.contains("secret"), "{request}");
    }

    #[tokio::test]
    async fn get_text_sends_accept_and_extra_headers() {
        let (base, server) = serve(vec![(200, r#"{"ok":true}"#), (404, "missing")]);
        let client = HttpClient::new(NetConfig::default()).unwrap();
        let body = client
            .get_text(&format!("{base}/a.json"), &[("X-Test".into(), "1".into())], true)
            .await
            .unwrap();
        assert_eq!(body, r#"{"ok":true}"#);
        let error = client
            .get_text(&format!("{base}/b.json"), &[], false)
            .await
            .unwrap_err();
        assert!(matches!(error, NetError::Status { status: 404, .. }), "{error}");
        let requests = server.join().unwrap();
        let first = requests[0].to_ascii_lowercase();
        assert!(first.contains("accept: application/json"));
        assert!(first.contains("cache-control: no-cache"));
        assert!(first.contains("x-test: 1"));
        assert!(first.contains("user-agent: nuviodesktop/"));
        assert!(!requests[1].to_ascii_lowercase().contains("cache-control"));
    }

    // `AddonUserAgentTest` (upstream PR #1517): addon requests name the desktop app and keep an
    // explicit User-Agent.
    #[tokio::test]
    async fn addon_requests_name_the_app_and_keep_an_explicit_user_agent() {
        let (base, server) = serve(vec![(200, "{}"), (200, "{}")]);
        let client = HttpClient::new(NetConfig::default()).unwrap();
        let url = format!("{base}/manifest.json");
        client.get_text(&url, &[], false).await.unwrap();
        client
            .get_text(&url, &[("User-Agent".into(), "Custom/1.0".into())], false)
            .await
            .unwrap();
        let agents: Vec<Vec<String>> = server
            .join()
            .unwrap()
            .iter()
            .map(|request| {
                request
                    .lines()
                    .filter_map(|line| line.split_once(": "))
                    .filter(|(name, _)| name.eq_ignore_ascii_case("user-agent"))
                    .map(|(_, value)| value.to_owned())
                    .collect()
            })
            .collect();
        assert_eq!(
            agents,
            [
                vec![nuvio_core::app_user_agent::app_user_agent()],
                vec!["Custom/1.0".to_owned()],
            ]
        );
    }

    #[tokio::test]
    async fn probe_counts_any_status_as_reachable() {
        let (base, server) = serve(vec![(204, ""), (503, "down")]);
        let client = HttpClient::new(NetConfig::default()).unwrap();
        let timeout = Duration::from_millis(4_500);
        assert!(
            client
                .probe_reachable(&format!("{base}/generate_204"), timeout)
                .await
        );
        assert!(client.probe_reachable(&format!("{base}/trace"), timeout).await);
        server.join().unwrap();
        let closed = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", closed.local_addr().unwrap());
        drop(closed);
        assert!(!client.probe_reachable(&url, timeout).await);
        assert!(!client.probe_reachable("not a url", timeout).await);
    }

    #[tokio::test]
    async fn rejects_non_http_urls_and_works_ipv4_only() {
        let client = HttpClient::new(NetConfig::default()).unwrap();
        assert!(matches!(
            client.get_text("file:///etc/passwd", &[], false).await,
            Err(NetError::InvalidUrl(_))
        ));
        assert!(matches!(
            client.get_text("not a url", &[], false).await,
            Err(NetError::InvalidUrl(_))
        ));
        let (base, server) = serve(vec![(200, "[]")]);
        let ipv4 = HttpClient::new(NetConfig {
            ipv4_only: true,
            ..NetConfig::default()
        })
        .unwrap();
        assert_eq!(ipv4.get_text(&base, &[], false).await.unwrap(), "[]");
        server.join().unwrap();
    }

    #[test]
    fn net_error_display_redacts_url_paths_and_queries() {
        let url = "https://addon.example/secret-token/config?auth=supersecret#frag";
        let errors = [
            NetError::Status {
                status: 404,
                url: url.to_string(),
            },
            NetError::InvalidUrl(url.to_string()),
            NetError::Timeout(url.to_string()),
            NetError::TooLarge(url.to_string()),
            NetError::Request(format!("error sending request for url ({url}): closed")),
        ];
        for error in errors {
            let text = error.to_string();
            assert!(!text.contains("secret"), "{text}");
            assert!(!text.contains("config"), "{text}");
            assert!(!text.contains("auth="), "{text}");
            assert!(!text.contains("supersecret"), "{text}");
            assert!(!text.contains("#frag"), "{text}");
            assert!(text.contains("addon.example"), "{text}");
        }
        assert_eq!(redact_url("not a url"), "<redacted>");
        assert_eq!(redact_url("https://example.com"), "https://example.com");
        assert_eq!(
            redact_url("http://example.com:8080/a?b=c"),
            "http://example.com:8080/<redacted>"
        );
    }
}

#[cfg(test)]
mod scheme_tests {
    use super::{HttpClient, NetConfig};
    use std::io::{Read, Write};
    use std::net::TcpListener;

    /// SEC-04: the user-entered URLs (addon manifest, badge rules import) are fetched only over
    /// http(s), and a redirect never leaves http(s).
    #[tokio::test]
    async fn requests_and_redirects_stay_on_http() {
        let client = HttpClient::new(NetConfig::default()).unwrap();
        for url in [
            "file:///C:/Windows/win.ini",
            "ftp://example.org/x",
            "smb://host/share",
        ] {
            assert!(client.get_text(url, &[], false).await.is_err(), "{url}");
        }
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buffer = [0u8; 4096];
            let _ = stream.read(&mut buffer);
            let _ = stream.write_all(
                b"HTTP/1.1 302 Found\r\nLocation: file:///C:/Windows/win.ini\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            );
        });
        assert!(
            client
                .get_text(&format!("{base}/manifest.json"), &[], false)
                .await
                .is_err()
        );
        server.join().unwrap();
    }
}
