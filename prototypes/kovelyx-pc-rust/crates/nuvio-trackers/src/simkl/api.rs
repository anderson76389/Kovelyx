//! `SimklApiClient.kt` and `SimklApiMetadata.kt` at `upstream/Dev` @ `3bc13a527`: the request
//! model, the per-method pacing (GET 100 ms, POST/DELETE 1 s after the previous one), the retry
//! policies (transient failures with exponential backoff and `Retry-After`, the sync write lock
//! retry), the response classification and the error envelope.

use std::collections::HashMap;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;

pub const SIMKL_API_BASE_URL: &str = "https://api.simkl.com";
/// `SIMKL_MAX_RESPONSE_BODY_BYTES`.
pub const SIMKL_MAX_RESPONSE_BODY_BYTES: usize = 8 * 1024 * 1024;
/// The desktop addon HTTP client's read timeout (`httpRequestRaw`).
const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
const GET_INTERVAL_MS: i64 = 100;
const POST_INTERVAL_MS: i64 = 1_000;
const MAX_ATTEMPTS: usize = 5;
const SYNC_WRITE_LOCK_RETRY_DELAY_MS: i64 = 3_000;
const RETRY_JITTER_BOUND_MS: i64 = 1_000;

/// `SimklConfig`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SimklConfig {
    pub client_id: String,
    pub app_name: String,
    pub app_version: String,
}

impl SimklConfig {
    /// `simklAppVersion`: the version name, or `dev` when blank.
    pub fn new(client_id: impl Into<String>, app_name: impl Into<String>, app_version: &str) -> Self {
        Self {
            client_id: client_id.into(),
            app_name: app_name.into(),
            app_version: if app_version.trim().is_empty() {
                "dev".into()
            } else {
                app_version.to_string()
            },
        }
    }
}

/// `encodeURLParameter` (RFC 3986 unreserved characters kept).
pub fn encode_url_parameter(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// `buildSimklApiUrl`: the query first, then `client_id`, `app-name` and `app-version`.
pub fn build_simkl_api_url(config: &SimklConfig, path: &str, query: &[(String, String)]) -> String {
    let path = path.trim();
    let path = if path.starts_with('/') {
        path.to_string()
    } else {
        format!("/{path}")
    };
    let mut parameters: Vec<(String, String)> = Vec::new();
    for (key, value) in query.iter().cloned().chain([
        ("client_id".to_string(), config.client_id.clone()),
        ("app-name".to_string(), config.app_name.clone()),
        ("app-version".to_string(), config.app_version.clone()),
    ]) {
        // A `linkedMapOf` keeps the first position of a key and its last value.
        match parameters.iter_mut().find(|(existing, _)| *existing == key) {
            Some(entry) => entry.1 = value,
            None => parameters.push((key, value)),
        }
    }
    let query = parameters
        .iter()
        .map(|(key, value)| format!("{}={}", encode_url_parameter(key), encode_url_parameter(value)))
        .collect::<Vec<_>>()
        .join("&");
    format!("{SIMKL_API_BASE_URL}{path}?{query}")
}

/// `simklRequestHeaders`.
pub fn simkl_request_headers(
    config: &SimklConfig,
    access_token: Option<&str>,
    content_type_json: bool,
) -> Vec<(String, String)> {
    let mut headers = vec![
        (
            "User-Agent".to_string(),
            format!("{}/{}", config.app_name, config.app_version),
        ),
        ("Accept".to_string(), "application/json".to_string()),
    ];
    if let Some(token) = access_token.map(str::trim).filter(|token| !token.is_empty()) {
        headers.push(("Authorization".into(), format!("Bearer {token}")));
    }
    if content_type_json {
        headers.push(("Content-Type".into(), "application/json".into()));
    }
    headers
}

/// `SimklHttpMethod`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SimklHttpMethod {
    Get,
    Post,
    Delete,
}

impl SimklHttpMethod {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Delete => "DELETE",
        }
    }
}

/// `SimklRetryPolicy`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SimklRetryPolicy {
    TransientFailures,
    SyncWrite,
    Never,
}

/// `SimklApiRequest`.
#[derive(Debug, Clone)]
pub struct SimklApiRequest {
    pub method: SimklHttpMethod,
    pub path: String,
    pub query: Vec<(String, String)>,
    pub body: String,
    pub requires_authentication: bool,
    pub retry_policy: SimklRetryPolicy,
    pub scrobble_stop_conflict_is_success: bool,
}

impl SimklApiRequest {
    /// An authenticated request with the transient failure retries.
    pub fn new(method: SimklHttpMethod, path: impl Into<String>) -> Self {
        Self {
            method,
            path: path.into(),
            query: Vec::new(),
            body: String::new(),
            requires_authentication: true,
            retry_policy: SimklRetryPolicy::TransientFailures,
            scrobble_stop_conflict_is_success: false,
        }
    }
}

/// `RawHttpResponse`.
#[derive(Clone)]
pub struct SimklRawResponse {
    pub status: u16,
    pub body: String,
    pub headers: Vec<(String, String)>,
}

impl fmt::Debug for SimklRawResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SimklRawResponse(status={})", self.status)
    }
}

impl SimklRawResponse {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

/// `SimklApiResponse`.
#[derive(Debug, Clone)]
pub struct SimklApiResponse {
    pub status: u16,
    pub body: String,
    pub headers: Vec<(String, String)>,
    pub is_soft_success: bool,
}

/// `SimklApiException`; `Cancelled` is the `CancellationException` of a changed account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SimklApiError {
    Api {
        status: Option<u16>,
        error_code: Option<String>,
        message: String,
    },
    Cancelled,
}

impl SimklApiError {
    pub fn status(&self) -> Option<u16> {
        match self {
            Self::Api { status, .. } => *status,
            Self::Cancelled => None,
        }
    }

    pub fn error_code(&self) -> Option<&str> {
        match self {
            Self::Api { error_code, .. } => error_code.as_deref(),
            Self::Cancelled => None,
        }
    }

    pub fn is_cancelled(&self) -> bool {
        matches!(self, Self::Cancelled)
    }
}

impl fmt::Display for SimklApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Api { message, .. } => f.write_str(message),
            Self::Cancelled => f.write_str("Simkl account changed"),
        }
    }
}

impl std::error::Error for SimklApiError {}

/// `SimklHttpEngine`: one HTTP exchange; a transport failure is `Err`.
pub trait SimklHttpEngine: Send + Sync {
    fn execute(
        &self,
        method: &str,
        url: &str,
        headers: &[(String, String)],
        body: &str,
    ) -> impl Future<Output = Result<SimklRawResponse, String>> + Send;
}

/// `httpRequestRaw` on the app HTTP client with the 8 MiB body limit.
#[derive(Clone)]
pub struct SimklNetworkEngine {
    http: nuvio_net::HttpClient,
}

impl SimklNetworkEngine {
    pub fn new(http: nuvio_net::HttpClient) -> Self {
        Self { http }
    }
}

impl SimklHttpEngine for SimklNetworkEngine {
    async fn execute(
        &self,
        method: &str,
        url: &str,
        headers: &[(String, String)],
        body: &str,
    ) -> Result<SimklRawResponse, String> {
        let body = matches!(method, "POST" | "PUT").then(|| body.to_string());
        let response = self
            .http
            .request_limited(
                method,
                url,
                headers,
                body,
                REQUEST_TIMEOUT,
                SIMKL_MAX_RESPONSE_BODY_BYTES,
            )
            .await
            .map_err(|error| error.to_string())?;
        Ok(SimklRawResponse {
            status: response.status,
            body: response.body,
            headers: response.headers,
        })
    }
}

/// `SimklResponseAction`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SimklResponseAction {
    Success,
    SoftSuccess,
    Reauthenticate,
    Retry,
    Fail,
}

/// `classifySimklResponse`.
pub fn classify_simkl_response(status: u16, scrobble_stop_conflict_is_success: bool) -> SimklResponseAction {
    match status {
        200..=299 => SimklResponseAction::Success,
        409 if scrobble_stop_conflict_is_success => SimklResponseAction::SoftSuccess,
        401 => SimklResponseAction::Reauthenticate,
        429 | 500 | 502 | 503 => SimklResponseAction::Retry,
        _ => SimklResponseAction::Fail,
    }
}

/// `retryDelayMs`: `1 s << attempt` or `Retry-After`, whichever is longer, plus up to 1 s of
/// jitter, at most 60 s.
pub fn retry_delay_ms(attempt: usize, retry_after_header: Option<&str>, jitter_ms: i64) -> i64 {
    debug_assert!(attempt <= 4, "Retry attempt must be between 0 and 4");
    let exponential = 1_000_i64 << attempt.min(4);
    let retry_after = retry_after_header
        .and_then(|value| value.split(',').next())
        .and_then(|value| value.trim().parse::<i64>().ok())
        .map(|seconds| seconds.max(0).saturating_mul(1_000))
        .unwrap_or(0);
    (exponential.max(retry_after) + jitter_ms.clamp(0, 1_000)).min(60_000)
}

#[derive(Deserialize, Default)]
struct SimklErrorEnvelope {
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    message: Option<String>,
    #[serde(default)]
    error_description: Option<String>,
}

fn error_envelope(body: &str) -> Option<SimklErrorEnvelope> {
    (!body.trim().is_empty())
        .then(|| serde_json::from_str::<SimklErrorEnvelope>(body).ok())
        .flatten()
}

fn not_blank(value: &Option<String>) -> Option<String> {
    value.clone().filter(|text| !text.trim().is_empty())
}

/// `toApiException`.
fn api_error(response: &SimklRawResponse) -> SimklApiError {
    let envelope = error_envelope(&response.body).unwrap_or_default();
    SimklApiError::Api {
        status: Some(response.status),
        error_code: envelope.error.clone(),
        message: not_blank(&envelope.message)
            .or_else(|| not_blank(&envelope.error_description))
            .or_else(|| not_blank(&envelope.error))
            .unwrap_or_else(|| format!("Simkl request failed with HTTP {}", response.status)),
    }
}

pub type SimklNowFn = Arc<dyn Fn() -> i64 + Send + Sync>;
pub type SimklSleepFn = Arc<dyn Fn(i64) -> Pin<Box<dyn Future<Output = ()> + Send>> + Send + Sync>;
pub type SimklJitterFn = Arc<dyn Fn() -> i64 + Send + Sync>;

/// The access token of the current account, and the 401 callback.
pub trait SimklCredentialSource: Send + Sync {
    /// `authorizedAccessToken`.
    fn access_token(&self) -> Option<String>;
    /// `onUnauthorizedResponse`.
    fn on_unauthorized(&self);
}

#[derive(Default)]
struct Pacing {
    next_get_at_epoch_ms: i64,
    next_post_at_epoch_ms: i64,
}

/// `SimklApiClient`: one request at a time.
pub struct SimklApiClient<E> {
    engine: E,
    config: SimklConfig,
    credentials: Arc<dyn SimklCredentialSource>,
    now: SimklNowFn,
    sleep: SimklSleepFn,
    jitter: SimklJitterFn,
    pacing: tokio::sync::Mutex<Pacing>,
}

/// `Random.nextLong(RETRY_JITTER_BOUND_MS + 1)` from the clock's sub-second noise.
pub fn system_jitter() -> SimklJitterFn {
    Arc::new(|| {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.subsec_nanos());
        i64::from(nanos) % (RETRY_JITTER_BOUND_MS + 1)
    })
}

impl<E: SimklHttpEngine> SimklApiClient<E> {
    pub fn new(
        engine: E,
        config: SimklConfig,
        credentials: Arc<dyn SimklCredentialSource>,
        now: SimklNowFn,
        sleep: SimklSleepFn,
        jitter: SimklJitterFn,
    ) -> Self {
        Self {
            engine,
            config,
            credentials,
            now,
            sleep,
            jitter,
            pacing: tokio::sync::Mutex::new(Pacing::default()),
        }
    }

    pub fn config(&self) -> &SimklConfig {
        &self.config
    }

    /// `execute`.
    pub async fn execute(&self, request: &SimklApiRequest) -> Result<SimklApiResponse, SimklApiError> {
        let mut pacing = self.pacing.lock().await;
        let token = if request.requires_authentication {
            Some(
                self.credentials
                    .access_token()
                    .filter(|token| !token.trim().is_empty())
                    .ok_or_else(|| SimklApiError::Api {
                        status: Some(401),
                        error_code: Some("authentication_required".into()),
                        message: "Simkl authentication is required".into(),
                    })?,
            )
        } else {
            None
        };
        let max_attempts = match request.retry_policy {
            SimklRetryPolicy::TransientFailures | SimklRetryPolicy::SyncWrite => MAX_ATTEMPTS,
            SimklRetryPolicy::Never => 1,
        };
        let url = build_simkl_api_url(&self.config, &request.path, &request.query);
        let headers = simkl_request_headers(
            &self.config,
            token.as_deref(),
            request.method == SimklHttpMethod::Post,
        );
        let mut sync_write_lock_retried = false;
        for attempt in 0..max_attempts {
            self.await_rate_limit(&pacing, request.method).await;
            let result = self
                .engine
                .execute(request.method.as_str(), &url, &headers, &request.body)
                .await;
            self.record_rate_limit_completion(&mut pacing, request.method);
            let response = match result {
                Ok(response) => response,
                Err(_) => {
                    if attempt == max_attempts - 1 {
                        return Err(SimklApiError::Api {
                            status: None,
                            error_code: Some("transport_failure".into()),
                            message: "Simkl request failed".into(),
                        });
                    }
                    (self.sleep)(retry_delay_ms(attempt, None, (self.jitter)())).await;
                    continue;
                }
            };
            if request.method == SimklHttpMethod::Get && request.path.starts_with("/sync/") {
                log::debug!(
                    "{}",
                    simkl_sync_response_log_message(request, &response, attempt + 1)
                );
            }
            if request.retry_policy == SimklRetryPolicy::SyncWrite
                && response.status == 400
                && !sync_write_lock_retried
                // Simkl names the per-user write lock RATE_LIMIT and the per-second burst in lower case.
                && error_envelope(&response.body)
                    .and_then(|envelope| envelope.error)
                    .is_some_and(|error| error.eq_ignore_ascii_case("rate_limit"))
                && attempt < max_attempts - 1
            {
                sync_write_lock_retried = true;
                (self.sleep)(SYNC_WRITE_LOCK_RETRY_DELAY_MS).await;
                continue;
            }
            match classify_simkl_response(response.status, request.scrobble_stop_conflict_is_success) {
                SimklResponseAction::Success => return Ok(to_api_response(response, false)),
                SimklResponseAction::SoftSuccess => return Ok(to_api_response(response, true)),
                SimklResponseAction::Reauthenticate => {
                    if request.requires_authentication {
                        self.credentials.on_unauthorized();
                    }
                    return Err(api_error(&response));
                }
                SimklResponseAction::Fail => return Err(api_error(&response)),
                SimklResponseAction::Retry => {
                    // The spent daily allowance is not a burst that clears in a second.
                    if attempt == max_attempts - 1 || is_daily_quota_exceeded(&response) {
                        return Err(api_error(&response));
                    }
                    let delay = retry_delay_ms(attempt, response.header("retry-after"), (self.jitter)());
                    (self.sleep)(delay).await;
                }
            }
        }
        Err(SimklApiError::Api {
            status: None,
            error_code: None,
            message: "Simkl request loop completed without a response".into(),
        })
    }

    async fn await_rate_limit(&self, pacing: &Pacing, method: SimklHttpMethod) {
        let now = (self.now)();
        let scheduled_at = match method {
            SimklHttpMethod::Get => pacing.next_get_at_epoch_ms,
            SimklHttpMethod::Post | SimklHttpMethod::Delete => pacing.next_post_at_epoch_ms,
        };
        if scheduled_at > now {
            (self.sleep)(scheduled_at - now).await;
        }
    }

    fn record_rate_limit_completion(&self, pacing: &mut Pacing, method: SimklHttpMethod) {
        let completed_at = (self.now)();
        match method {
            SimklHttpMethod::Get => {
                pacing.next_get_at_epoch_ms = pacing.next_get_at_epoch_ms.max(completed_at + GET_INTERVAL_MS);
            }
            SimklHttpMethod::Post | SimklHttpMethod::Delete => {
                pacing.next_post_at_epoch_ms =
                    pacing.next_post_at_epoch_ms.max(completed_at + POST_INTERVAL_MS);
            }
        }
    }
}

/// `isDailyQuotaExceeded`: the two 429 bodies that name the daily allowance.
fn is_daily_quota_exceeded(response: &SimklRawResponse) -> bool {
    response.status == 429
        && error_envelope(&response.body)
            .and_then(|envelope| envelope.error)
            .is_some_and(|error| matches!(error.as_str(), "user_limit_exceeded" | "app_limit_exceeded"))
}

fn to_api_response(response: SimklRawResponse, is_soft_success: bool) -> SimklApiResponse {
    SimklApiResponse {
        status: response.status,
        body: response.body,
        headers: response.headers,
        is_soft_success,
    }
}

/// `simklSyncResponseLogMessage`.
pub fn simkl_sync_response_log_message(
    request: &SimklApiRequest,
    response: &SimklRawResponse,
    attempt: usize,
) -> String {
    let mut keys: Vec<&str> = request.query.iter().map(|(key, _)| key.as_str()).collect();
    keys.sort_unstable();
    keys.dedup();
    format!(
        "Simkl HTTP response: method={} path={} queryKeys=[{}] status={} attempt={attempt} contentType={} bodyChars={}",
        request.method.as_str(),
        request.path,
        keys.join(", "),
        response.status,
        response.header("content-type").unwrap_or("<missing>"),
        response.body.chars().count(),
    )
}

/// Response headers as a map (test helpers and decoders).
pub fn header_map(headers: &[(String, String)]) -> HashMap<String, String> {
    headers.iter().cloned().collect()
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicI64, Ordering};

    #[derive(Debug, Clone)]
    pub struct SentRequest {
        pub method: String,
        pub url: String,
        pub headers: Vec<(String, String)>,
        pub body: String,
    }

    #[derive(Default)]
    pub struct EngineState {
        pub sent: Mutex<Vec<SentRequest>>,
        pub responses: Mutex<VecDeque<Result<SimklRawResponse, String>>>,
    }

    #[derive(Clone, Default)]
    pub struct TestEngine(pub Arc<EngineState>);

    impl TestEngine {
        pub fn reply(&self, status: u16, body: &str) {
            self.reply_with(status, body, &[]);
        }

        pub fn reply_with(&self, status: u16, body: &str, headers: &[(&str, &str)]) {
            self.0.responses.lock().unwrap().push_back(Ok(SimklRawResponse {
                status,
                body: body.into(),
                headers: headers
                    .iter()
                    .map(|(key, value)| (key.to_string(), value.to_string()))
                    .collect(),
            }));
        }

        pub fn fail(&self) {
            self.0.responses.lock().unwrap().push_back(Err("offline".into()));
        }

        pub fn sent(&self) -> Vec<SentRequest> {
            self.0.sent.lock().unwrap().clone()
        }
    }

    impl SimklHttpEngine for TestEngine {
        async fn execute(
            &self,
            method: &str,
            url: &str,
            headers: &[(String, String)],
            body: &str,
        ) -> Result<SimklRawResponse, String> {
            self.0.sent.lock().unwrap().push(SentRequest {
                method: method.into(),
                url: url.into(),
                headers: headers.to_vec(),
                body: body.into(),
            });
            self.0
                .responses
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_else(|| Err("no response queued".into()))
        }
    }

    /// A fake clock whose sleeps advance time and are recorded.
    #[derive(Clone, Default)]
    pub struct Clock {
        pub now: Arc<AtomicI64>,
        pub sleeps: Arc<Mutex<Vec<i64>>>,
    }

    impl Clock {
        pub fn new() -> Self {
            let clock = Self::default();
            clock.now.store(1_000_000, Ordering::SeqCst);
            clock
        }

        pub fn now_fn(&self) -> SimklNowFn {
            let now = Arc::clone(&self.now);
            Arc::new(move || now.load(Ordering::SeqCst))
        }

        pub fn sleep_fn(&self) -> SimklSleepFn {
            let now = Arc::clone(&self.now);
            let sleeps = Arc::clone(&self.sleeps);
            Arc::new(move |ms| {
                sleeps.lock().unwrap().push(ms);
                now.fetch_add(ms, Ordering::SeqCst);
                Box::pin(async {})
            })
        }

        pub fn advance(&self, ms: i64) {
            self.now.fetch_add(ms, Ordering::SeqCst);
        }
    }

    #[derive(Default)]
    pub struct StaticCredentials {
        pub token: Mutex<Option<String>>,
        pub unauthorized: AtomicI64,
    }

    impl SimklCredentialSource for StaticCredentials {
        fn access_token(&self) -> Option<String> {
            self.token.lock().unwrap().clone()
        }

        fn on_unauthorized(&self) {
            self.unauthorized.fetch_add(1, Ordering::SeqCst);
        }
    }

    pub fn config() -> SimklConfig {
        SimklConfig::new("client", "nuvio", "1.2.3")
    }

    pub fn client(
        engine: &TestEngine,
        clock: &Clock,
        credentials: Arc<dyn SimklCredentialSource>,
    ) -> SimklApiClient<TestEngine> {
        SimklApiClient::new(
            engine.clone(),
            config(),
            credentials,
            clock.now_fn(),
            clock.sleep_fn(),
            Arc::new(|| 0),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::*;
    use super::*;
    use std::sync::atomic::Ordering;

    fn credentials(token: Option<&str>) -> Arc<StaticCredentials> {
        let credentials = Arc::new(StaticCredentials::default());
        *credentials.token.lock().unwrap() = token.map(str::to_string);
        credentials
    }

    #[test]
    fn urls_carry_the_query_then_the_client_parameters() {
        let url = build_simkl_api_url(
            &config(),
            "sync/all-items",
            &[("date_from".into(), "2026-01-01T00:00:00Z".into())],
        );
        assert_eq!(
            url,
            "https://api.simkl.com/sync/all-items?date_from=2026-01-01T00%3A00%3A00Z&client_id=client&app-name=nuvio&app-version=1.2.3"
        );
        assert_eq!(SimklConfig::new("c", "n", " ").app_version, "dev");
    }

    #[test]
    fn classification_and_retry_delays() {
        assert_eq!(classify_simkl_response(204, false), SimklResponseAction::Success);
        assert_eq!(
            classify_simkl_response(409, true),
            SimklResponseAction::SoftSuccess
        );
        assert_eq!(classify_simkl_response(409, false), SimklResponseAction::Fail);
        assert_eq!(
            classify_simkl_response(401, false),
            SimklResponseAction::Reauthenticate
        );
        for status in [429, 500, 502, 503] {
            assert_eq!(classify_simkl_response(status, false), SimklResponseAction::Retry);
        }
        assert_eq!(classify_simkl_response(504, false), SimklResponseAction::Fail);
        assert_eq!(retry_delay_ms(0, None, 250), 1_250);
        assert_eq!(retry_delay_ms(2, Some("7, 9"), 5_000), 8_000);
        assert_eq!(retry_delay_ms(4, Some("600"), 0), 60_000);
    }

    #[tokio::test]
    async fn authenticated_requests_need_a_token() {
        let engine = TestEngine::default();
        let clock = Clock::new();
        let api = client(&engine, &clock, credentials(None));
        let error = api
            .execute(&SimklApiRequest::new(SimklHttpMethod::Get, "/sync/activities"))
            .await
            .unwrap_err();
        assert_eq!(error.status(), Some(401));
        assert_eq!(error.error_code(), Some("authentication_required"));
        assert!(engine.sent().is_empty());
    }

    #[tokio::test]
    async fn transient_failures_retry_with_retry_after_and_headers_are_sent() {
        let engine = TestEngine::default();
        engine.reply_with(429, "", &[("Retry-After", "3")]);
        engine.fail();
        engine.reply(200, "{}");
        let clock = Clock::new();
        let api = client(&engine, &clock, credentials(Some("token")));
        let mut request = SimklApiRequest::new(SimklHttpMethod::Post, "/sync/history");
        request.body = "{}".into();
        let response = api.execute(&request).await.unwrap();
        assert_eq!(response.status, 200);
        let sent = engine.sent();
        assert_eq!(sent.len(), 3);
        assert_eq!(sent[0].body, "{}");
        assert!(
            sent[0]
                .headers
                .contains(&("Authorization".into(), "Bearer token".into()))
        );
        assert!(
            sent[0]
                .headers
                .contains(&("Content-Type".into(), "application/json".into()))
        );
        assert!(
            sent[0]
                .headers
                .contains(&("User-Agent".into(), "nuvio/1.2.3".into()))
        );
        // Retry-After 3 s, then backoff 2 s; each POST waits 1 s after the previous one.
        let sleeps = clock.sleeps.lock().unwrap().clone();
        assert_eq!(sleeps, vec![3_000, 2_000]);
    }

    #[tokio::test]
    async fn unauthorized_reports_and_never_retries() {
        let engine = TestEngine::default();
        engine.reply(401, r#"{"error":"user_token_failed","message":"Token expired"}"#);
        let clock = Clock::new();
        let creds = credentials(Some("token"));
        let api = client(&engine, &clock, creds.clone());
        let error = api
            .execute(&SimklApiRequest::new(SimklHttpMethod::Get, "/users/settings"))
            .await
            .unwrap_err();
        assert_eq!(error.to_string(), "Token expired");
        assert_eq!(error.error_code(), Some("user_token_failed"));
        assert_eq!(creds.unauthorized.load(Ordering::SeqCst), 1);
        assert_eq!(engine.sent().len(), 1);
    }

    #[tokio::test]
    async fn sync_writes_wait_once_for_the_write_lock() {
        let engine = TestEngine::default();
        engine.reply(400, r#"{"error":"rate_limit"}"#);
        engine.reply(400, r#"{"error":"rate_limit"}"#);
        let clock = Clock::new();
        let api = client(&engine, &clock, credentials(Some("token")));
        let mut request = SimklApiRequest::new(SimklHttpMethod::Post, "/sync/history");
        request.retry_policy = SimklRetryPolicy::SyncWrite;
        let error = api.execute(&request).await.unwrap_err();
        assert_eq!(error.status(), Some(400));
        assert_eq!(engine.sent().len(), 2);
        assert_eq!(clock.sleeps.lock().unwrap().clone(), vec![3_000]);
    }

    #[tokio::test]
    async fn requests_are_paced_per_method_and_never_policy_runs_once() {
        let engine = TestEngine::default();
        engine.reply(200, "{}");
        engine.reply(200, "{}");
        engine.reply(503, "");
        let clock = Clock::new();
        let api = client(&engine, &clock, credentials(Some("token")));
        api.execute(&SimklApiRequest::new(SimklHttpMethod::Get, "/a"))
            .await
            .unwrap();
        clock.advance(40);
        api.execute(&SimklApiRequest::new(SimklHttpMethod::Get, "/b"))
            .await
            .unwrap();
        let mut once = SimklApiRequest::new(SimklHttpMethod::Get, "/c");
        once.retry_policy = SimklRetryPolicy::Never;
        once.requires_authentication = false;
        let error = api.execute(&once).await.unwrap_err();
        assert_eq!(error.status(), Some(503));
        assert_eq!(clock.sleeps.lock().unwrap().clone(), vec![60, 100]);
        assert!(
            !engine.sent()[2]
                .headers
                .iter()
                .any(|(key, _)| key == "Authorization")
        );
    }

    #[tokio::test]
    async fn scrobble_stop_conflict_is_a_soft_success() {
        let engine = TestEngine::default();
        engine.reply(409, "");
        let clock = Clock::new();
        let api = client(&engine, &clock, credentials(Some("token")));
        let mut request = SimklApiRequest::new(SimklHttpMethod::Post, "/scrobble/stop");
        request.scrobble_stop_conflict_is_success = true;
        assert!(api.execute(&request).await.unwrap().is_soft_success);
    }
}
