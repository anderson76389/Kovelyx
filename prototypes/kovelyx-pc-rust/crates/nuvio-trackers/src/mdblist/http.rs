//! `MdbListHttpModels.kt`, `MdbListHttpClient.kt` and `MdbListNetworkEngine.kt` at
//! `upstream/Dev` @ `3bc13a527`: the request and response models, the error kinds, the per-account
//! rate limit with bounded retries, and the network engine that sends a request.

use indexmap::IndexMap;
use std::collections::HashMap;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

pub const MDBLIST_BASE_URL: &str = "https://api.mdblist.com";
/// `API_RESPONSE_MAX_BYTES`.
pub const API_RESPONSE_MAX_BYTES: usize = 16 * 1024 * 1024;
/// `createApiHttpClient` (desktop): `requestTimeoutMillis = 30_000`.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// `MdbListConfiguration`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MdbListConfiguration {
    pub client_id: String,
    pub app_version: String,
    pub base_url: String,
}

impl MdbListConfiguration {
    pub fn new(client_id: impl Into<String>, app_version: impl Into<String>) -> Self {
        Self {
            client_id: client_id.into(),
            app_version: app_version.into(),
            base_url: MDBLIST_BASE_URL.to_string(),
        }
    }
}

/// `MdbListHttpMethod`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MdbListHttpMethod {
    Get,
    Post,
    Put,
    Delete,
}

impl MdbListHttpMethod {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Put => "PUT",
            Self::Delete => "DELETE",
        }
    }
}

/// `MdbListHttpRequest`. The query and form keep their insertion order, as Kotlin maps do.
#[derive(Clone)]
pub struct MdbListHttpRequest {
    pub method: MdbListHttpMethod,
    pub path: String,
    pub query: IndexMap<String, String>,
    pub body: String,
    pub form: Option<IndexMap<String, String>>,
    pub access_token: Option<String>,
    pub limit_key: String,
    pub retry_safe: bool,
}

impl MdbListHttpRequest {
    pub fn new(method: MdbListHttpMethod, path: impl Into<String>) -> Self {
        Self {
            method,
            path: path.into(),
            query: IndexMap::new(),
            body: String::new(),
            form: None,
            access_token: None,
            limit_key: "public".into(),
            retry_safe: method == MdbListHttpMethod::Get,
        }
    }
}

impl fmt::Debug for MdbListHttpRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "MdbListHttpRequest(method={})", self.method.as_str())
    }
}

/// `MdbListHttpResponse`.
#[derive(Clone)]
pub struct MdbListHttpResponse {
    pub status: u16,
    pub body: String,
    pub headers: Vec<(String, String)>,
}

impl MdbListHttpResponse {
    pub fn new(status: u16, body: impl Into<String>) -> Self {
        Self {
            status,
            body: body.into(),
            headers: Vec::new(),
        }
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    /// `errorCode`: the body's `error` string when it is a short snake_case code.
    pub fn error_code(&self) -> Option<String> {
        let value = serde_json::from_str::<serde_json::Value>(&self.body).ok()?;
        let error = value.as_object()?.get("error")?;
        let content = match error {
            serde_json::Value::String(text) => text.clone(),
            serde_json::Value::Number(number) => number.to_string(),
            serde_json::Value::Bool(flag) => flag.to_string(),
            _ => return None,
        };
        (1..=64)
            .contains(&content.len())
            .then_some(())
            .filter(|_| {
                content
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte == b'_')
            })
            .map(|_| content)
    }
}

impl fmt::Debug for MdbListHttpResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "MdbListHttpResponse(status={})", self.status)
    }
}

/// `MdbListAuthError`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum MdbListAuthError {
    MissingClientId,
    InvalidResponse,
    InsufficientScope,
    CodeExpired,
    AccessDenied,
    AuthorizationRevoked,
}

impl MdbListAuthError {
    /// `MdbListAuthError.messageResource` (`MdbListMessages.kt:8-15`): the i18n key.
    pub fn message_resource(self) -> &'static str {
        match self {
            Self::MissingClientId => "settings_mdblist_missing_credentials",
            Self::InvalidResponse => "settings_mdblist_invalid_response",
            Self::InsufficientScope => "settings_mdblist_write_required",
            Self::CodeExpired => "settings_mdblist_auth_expired",
            Self::AccessDenied => "settings_mdblist_auth_denied",
            Self::AuthorizationRevoked => "settings_mdblist_auth_revoked",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::MissingClientId => "MISSING_CLIENT_ID",
            Self::InvalidResponse => "INVALID_RESPONSE",
            Self::InsufficientScope => "INSUFFICIENT_SCOPE",
            Self::CodeExpired => "CODE_EXPIRED",
            Self::AccessDenied => "ACCESS_DENIED",
            Self::AuthorizationRevoked => "AUTHORIZATION_REVOKED",
        }
    }

    /// `MdbListAuthError.messageResource` (English strings).
    pub fn message(self) -> &'static str {
        match self {
            Self::MissingClientId => "MDBList connection is unavailable in this build.",
            Self::InvalidResponse => "MDBList returned an incomplete response. Please try again.",
            Self::InsufficientScope => {
                "MDBList did not grant permission to update watch history. Reconnect and allow write access."
            }
            Self::CodeExpired => "This code has expired. Try again to get a new code.",
            Self::AccessDenied => "Connection was declined. Try again to connect your account.",
            Self::AuthorizationRevoked => {
                "Your MDBList connection has expired or been revoked. Connect again to resume syncing."
            }
        }
    }
}

/// `MdbListSyncError`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum MdbListSyncError {
    Unavailable,
    InvalidResponse,
    RateLimit,
    AuthorizationRevoked,
}

impl MdbListSyncError {
    /// `MdbListSyncError.messageResource` (`MdbListMessages.kt:17-22`): the i18n key.
    pub fn message_resource(self) -> &'static str {
        match self {
            Self::RateLimit => "settings_mdblist_rate_limited",
            Self::AuthorizationRevoked => "settings_mdblist_auth_revoked",
            Self::InvalidResponse => "settings_mdblist_invalid_response",
            Self::Unavailable => "settings_mdblist_unavailable",
        }
    }

    /// `MdbListSyncError.messageResource` (English strings).
    pub fn message(self) -> &'static str {
        match self {
            Self::RateLimit => {
                "MDBList\u{2019}s request limit has been reached. Syncing will resume after the limit resets."
            }
            Self::AuthorizationRevoked => MdbListAuthError::AuthorizationRevoked.message(),
            Self::InvalidResponse => MdbListAuthError::InvalidResponse.message(),
            Self::Unavailable => "Could not sync with MDBList. Please try again.",
        }
    }
}

/// The exceptions the upstream MDBList code throws: `MdbListApiException`, `MdbListAuthException`,
/// `MdbListDecodingException`, the `CancellationException` of a changed account, the
/// `IOException` of a failed transport or storage write, and any other failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MdbListError {
    Api {
        status: Option<u16>,
        code: Option<String>,
        retry_at_epoch_ms: Option<i64>,
    },
    Auth(MdbListAuthError),
    Decoding,
    /// `CancellationException("MDBList account changed")`.
    Cancelled,
    /// An `IOException` from the engine; the HTTP client turns it into `transport_failure`.
    Transport,
    /// An `IOException` from durable storage.
    Storage(String),
    Other(String),
}

impl MdbListError {
    pub fn api(status: Option<u16>, code: Option<String>) -> Self {
        Self::Api {
            status,
            code,
            retry_at_epoch_ms: None,
        }
    }

    pub fn status(&self) -> Option<u16> {
        match self {
            Self::Api { status, .. } => *status,
            _ => None,
        }
    }

    pub fn retry_at_epoch_ms(&self) -> Option<i64> {
        match self {
            Self::Api {
                retry_at_epoch_ms, ..
            } => *retry_at_epoch_ms,
            _ => None,
        }
    }

    pub fn is_cancelled(&self) -> bool {
        matches!(self, Self::Cancelled)
    }

    /// `toMdbListSyncError`.
    pub fn to_sync_error(&self) -> MdbListSyncError {
        match self {
            Self::Auth(_) => MdbListSyncError::AuthorizationRevoked,
            Self::Decoding => MdbListSyncError::InvalidResponse,
            Self::Api {
                status: Some(429), ..
            } => MdbListSyncError::RateLimit,
            _ => MdbListSyncError::Unavailable,
        }
    }

    /// `Throwable.mdbListMessageResource` (`MdbListMessages.kt:24-25`): the i18n key of
    /// `localizedMdbListMessage`.
    pub fn message_resource(&self) -> &'static str {
        match self {
            Self::Auth(error) => error.message_resource(),
            other => other.to_sync_error().message_resource(),
        }
    }

    /// `localizedMdbListMessage`.
    pub fn message(&self) -> &'static str {
        match self {
            Self::Auth(error) => error.message(),
            other => other.to_sync_error().message(),
        }
    }
}

impl fmt::Display for MdbListError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Api {
                status: Some(status), ..
            } => write!(f, "MDBList request failed (HTTP {status})"),
            Self::Api { .. } => f.write_str("MDBList request failed"),
            Self::Auth(error) => f.write_str(error.name()),
            Self::Decoding => f.write_str("MDBList returned an incomplete response"),
            Self::Cancelled => f.write_str("MDBList account changed"),
            Self::Transport => f.write_str("MDBList transport failure"),
            Self::Storage(message) | Self::Other(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for MdbListError {}

/// `MdbListHttpEngine`.
pub trait MdbListHttpEngine: Send + Sync {
    fn execute(
        &self,
        request: &MdbListHttpRequest,
    ) -> impl Future<Output = Result<MdbListHttpResponse, MdbListError>> + Send;
}

pub type NowFn = Arc<dyn Fn() -> i64 + Send + Sync>;
pub type SleepFn = Arc<dyn Fn(i64) -> Pin<Box<dyn Future<Output = ()> + Send>> + Send + Sync>;

pub fn system_now() -> NowFn {
    Arc::new(nuvio_core::release_date::now_epoch_ms)
}

/// `delay(it)` on the Tokio timer.
pub fn tokio_sleep() -> SleepFn {
    Arc::new(|ms| Box::pin(tokio::time::sleep(Duration::from_millis(ms.max(0) as u64))))
}

/// `MdbListHttpClient`: one request at a time; a limited account fails fast until its reset;
/// reads retry transport failures and 5xx responses with a bounded backoff.
pub struct MdbListHttpClient<E> {
    engine: E,
    now: NowFn,
    sleep: SleepFn,
    blocked_until: tokio::sync::Mutex<HashMap<String, i64>>,
}

impl<E: MdbListHttpEngine> MdbListHttpClient<E> {
    pub fn new(engine: E, now: NowFn, sleep: SleepFn) -> Self {
        Self {
            engine,
            now,
            sleep,
            blocked_until: tokio::sync::Mutex::new(HashMap::new()),
        }
    }

    pub fn engine(&self) -> &E {
        &self.engine
    }

    pub async fn associate_account_limit(&self, previous_key: &str, account_key: &str) {
        let mut blocked = self.blocked_until.lock().await;
        if let Some(until) = blocked.remove(previous_key) {
            let current = blocked.get(account_key).copied().unwrap_or(0);
            blocked.insert(account_key.to_string(), until.max(current));
        }
    }

    pub async fn execute(
        &self,
        request: &MdbListHttpRequest,
        check_scope: &(dyn Fn() -> Result<(), MdbListError> + Send + Sync),
    ) -> Result<MdbListHttpResponse, MdbListError> {
        let mut blocked = self.blocked_until.lock().await;
        let attempts: u32 = if request.retry_safe { 3 } else { 1 };
        for attempt in 0..attempts {
            check_scope()?;
            let now = (self.now)();
            blocked.retain(|_, until| *until > now);
            if let Some(reset) = blocked.get(&request.limit_key) {
                return Err(MdbListError::Api {
                    status: Some(429),
                    code: Some("rate_limited".into()),
                    retry_at_epoch_ms: Some(*reset),
                });
            }
            let response = match self.engine.execute(request).await {
                Ok(response) => response,
                Err(MdbListError::Transport) => {
                    check_scope()?;
                    if attempt == attempts - 1 {
                        return Err(MdbListError::api(None, Some("transport_failure".into())));
                    }
                    (self.sleep)(1_000_i64 << attempt).await;
                    continue;
                }
                Err(error) => return Err(error),
            };
            check_scope()?;
            let retry_at = response
                .header("Retry-After")
                .and_then(|value| retry_after_epoch_ms(value, (self.now)()));
            let exhausted = response
                .header("X-RateLimit-Remaining")
                .and_then(|value| value.parse::<i64>().ok())
                == Some(0);
            if response.status == 429 || exhausted {
                let reset = response
                    .header("X-RateLimit-Reset")
                    .and_then(|value| value.parse::<i64>().ok())
                    .filter(|value| (1..=i64::MAX / 1_000).contains(value))
                    .map(|value| value * 1_000);
                let until = ((self.now)() + 1_000)
                    .max(retry_at.or(reset).unwrap_or_else(|| (self.now)() + 60_000))
                    .max(reset.unwrap_or(0));
                blocked.insert(request.limit_key.clone(), until);
            }
            if response.status == 429 {
                return Err(MdbListError::Api {
                    status: Some(429),
                    code: Some("rate_limited".into()),
                    retry_at_epoch_ms: blocked.get(&request.limit_key).copied(),
                });
            }
            if request.retry_safe
                && matches!(response.status, 500 | 502 | 503 | 504)
                && attempt < attempts - 1
            {
                let wait = (1_000_i64 << attempt).max(retry_at.unwrap_or(0) - (self.now)());
                if wait > 5_000 {
                    return Err(MdbListError::Api {
                        status: Some(response.status),
                        code: None,
                        retry_at_epoch_ms: retry_at,
                    });
                }
                (self.sleep)(wait).await;
            } else {
                return Ok(response);
            }
        }
        Err(MdbListError::api(None, Some("request_failed".into())))
    }
}

/// `retryAfterEpochMs`: delta seconds or an HTTP date.
pub fn retry_after_epoch_ms(value: &str, now: i64) -> Option<i64> {
    if let Ok(seconds) = value.trim().parse::<i64>() {
        return (seconds >= 0 && seconds <= (i64::MAX - now) / 1_000).then(|| now + seconds * 1_000);
    }
    http_date_epoch_ms(value)
}

/// `fromHttpToGmtDate().timestamp`.
pub fn http_date_epoch_ms(value: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc2822(value)
        .ok()
        .map(|date| date.timestamp_millis())
}

/// `mdbListRequestUrl`: the path and query cannot change the destination host.
pub fn mdblist_request_url(
    configuration: &MdbListConfiguration,
    request: &MdbListHttpRequest,
) -> Result<String, MdbListError> {
    let invalid = || MdbListError::Other("invalid MDBList request".into());
    if !request.path.starts_with('/') || request.path.starts_with("//") {
        return Err(invalid());
    }
    if request.path.chars().any(|c| matches!(c, '?' | '#' | '\\')) {
        return Err(invalid());
    }
    let mut url = url::Url::parse(&configuration.base_url).map_err(|_| invalid())?;
    let local = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "::1" | "[::1]"));
    if url.scheme() != "https" && !local {
        return Err(invalid());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(invalid());
    }
    url.set_path(&request.path);
    url.set_query(None);
    url.set_fragment(None);
    if !request.query.is_empty() {
        let mut pairs = url.query_pairs_mut();
        for (key, value) in &request.query {
            pairs.append_pair(key, value);
        }
    }
    Ok(url.to_string())
}

/// `formUrlEncode`.
pub fn form_url_encode(form: &IndexMap<String, String>) -> String {
    fn encode(input: &str) -> String {
        let mut out = String::with_capacity(input.len());
        for byte in input.bytes() {
            match byte {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => out.push(byte as char),
                b' ' => out.push('+'),
                other => out.push_str(&format!("%{other:02X}")),
            }
        }
        out
    }
    form.iter()
        .map(|(key, value)| format!("{}={}", encode(key), encode(value)))
        .collect::<Vec<_>>()
        .join("&")
}

/// `MdbListNetworkEngine` on the app's API HTTP client (no redirects).
#[derive(Clone)]
pub struct MdbListNetworkEngine {
    configuration: MdbListConfiguration,
    http: nuvio_net::HttpClient,
}

impl MdbListNetworkEngine {
    pub fn new(configuration: MdbListConfiguration, http: nuvio_net::HttpClient) -> Self {
        Self { configuration, http }
    }

    pub fn configuration(&self) -> &MdbListConfiguration {
        &self.configuration
    }
}

impl MdbListHttpEngine for MdbListNetworkEngine {
    async fn execute(&self, request: &MdbListHttpRequest) -> Result<MdbListHttpResponse, MdbListError> {
        let url = mdblist_request_url(&self.configuration, request)?;
        let mut headers = vec![
            ("Accept".to_string(), "application/json".to_string()),
            (
                "User-Agent".to_string(),
                nuvio_core::app_user_agent::app_user_agent(),
            ),
        ];
        if let Some(token) = &request.access_token {
            headers.push(("Authorization".into(), format!("Bearer {token}")));
        }
        let body = if matches!(request.method, MdbListHttpMethod::Post | MdbListHttpMethod::Put) {
            let content_type = if request.form.is_none() {
                "application/json"
            } else {
                "application/x-www-form-urlencoded"
            };
            headers.push(("Content-Type".into(), content_type.into()));
            Some(
                request
                    .form
                    .as_ref()
                    .map(form_url_encode)
                    .unwrap_or_else(|| request.body.clone()),
            )
        } else {
            None
        };
        let response = self
            .http
            .request_limited(
                request.method.as_str(),
                &url,
                &headers,
                body,
                REQUEST_TIMEOUT,
                API_RESPONSE_MAX_BYTES,
            )
            .await
            .map_err(|error| match error {
                nuvio_net::NetError::InvalidUrl(_) => MdbListError::Other("invalid MDBList request".into()),
                _ => MdbListError::Transport,
            })?;
        Ok(MdbListHttpResponse {
            status: response.status,
            body: response.body,
            headers: response.headers,
        })
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicI64, Ordering};

    pub type Intercept = Box<dyn Fn(&MdbListHttpRequest) -> Result<(), MdbListError> + Send + Sync>;

    #[derive(Default)]
    pub struct TestEngineState {
        pub requests: Mutex<Vec<MdbListHttpRequest>>,
        pub responses: Mutex<VecDeque<MdbListHttpResponse>>,
        pub intercept: Mutex<Option<Intercept>>,
    }

    #[derive(Clone, Default)]
    pub struct TestEngine(pub Arc<TestEngineState>);

    impl MdbListHttpEngine for TestEngine {
        async fn execute(&self, request: &MdbListHttpRequest) -> Result<MdbListHttpResponse, MdbListError> {
            self.0.requests.lock().unwrap().push(request.clone());
            if let Some(intercept) = self.0.intercept.lock().unwrap().as_ref() {
                intercept(request)?;
            }
            Ok(self
                .0
                .responses
                .lock()
                .unwrap()
                .pop_front()
                .expect("queued response"))
        }
    }

    pub struct Clock {
        pub now: Arc<AtomicI64>,
        pub sleeps: Arc<Mutex<Vec<i64>>>,
    }

    impl Clock {
        pub fn new() -> Self {
            Self {
                now: Arc::new(AtomicI64::new(1_700_000_000_000)),
                sleeps: Arc::default(),
            }
        }

        pub fn get(&self) -> i64 {
            self.now.load(Ordering::SeqCst)
        }

        pub fn advance(&self, ms: i64) {
            self.now.fetch_add(ms, Ordering::SeqCst);
        }

        pub fn now_fn(&self) -> NowFn {
            let now = Arc::clone(&self.now);
            Arc::new(move || now.load(Ordering::SeqCst))
        }

        pub fn sleep_fn(&self) -> SleepFn {
            let now = Arc::clone(&self.now);
            let sleeps = Arc::clone(&self.sleeps);
            Arc::new(move |ms| {
                sleeps.lock().unwrap().push(ms);
                now.fetch_add(ms, Ordering::SeqCst);
                Box::pin(async {})
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::*;
    use super::*;

    fn harness() -> (MdbListHttpClient<TestEngine>, TestEngine, Clock) {
        let engine = TestEngine::default();
        let clock = Clock::new();
        let http = MdbListHttpClient::new(engine.clone(), clock.now_fn(), clock.sleep_fn());
        (http, engine, clock)
    }

    fn reply(engine: &TestEngine, status: u16, headers: &[(&str, &str)], body: &str) {
        engine.0.responses.lock().unwrap().push_back(MdbListHttpResponse {
            status,
            body: body.into(),
            headers: headers
                .iter()
                .map(|(key, value)| (key.to_string(), value.to_string()))
                .collect(),
        });
    }

    fn get(limit_key: &str) -> MdbListHttpRequest {
        let mut request = MdbListHttpRequest::new(MdbListHttpMethod::Get, "/sync/playback");
        request.limit_key = limit_key.into();
        request
    }

    fn post() -> MdbListHttpRequest {
        MdbListHttpRequest::new(MdbListHttpMethod::Post, "/scrobble/stop")
    }

    fn any_scope() -> Result<(), MdbListError> {
        Ok(())
    }

    fn requests(engine: &TestEngine) -> usize {
        engine.0.requests.lock().unwrap().len()
    }

    #[tokio::test]
    async fn read_retries_transient_failures_with_bounded_backoff() {
        let (http, engine, clock) = harness();
        reply(&engine, 503, &[], "{}");
        reply(&engine, 502, &[], "{}");
        reply(&engine, 200, &[], "response");

        let result = http.execute(&get("account"), &any_scope).await.unwrap();

        assert_eq!(result.body, "response");
        assert_eq!(*clock.sleeps.lock().unwrap(), vec![1_000, 2_000]);
        assert_eq!(requests(&engine), 3);
    }

    #[tokio::test]
    async fn write_failures_never_retry_uncertain_mutations() {
        let (http, engine, clock) = harness();
        reply(&engine, 503, &[], "{}");

        assert_eq!(http.execute(&post(), &any_scope).await.unwrap().status, 503);
        assert_eq!(requests(&engine), 1);
        assert!(clock.sleeps.lock().unwrap().is_empty());

        *engine.0.intercept.lock().unwrap() = Some(Box::new(|_| Err(MdbListError::Transport)));
        let error = http.execute(&post(), &any_scope).await.unwrap_err();

        assert_eq!(requests(&engine), 2);
        assert_eq!(error, MdbListError::api(None, Some("transport_failure".into())));
    }

    #[tokio::test]
    async fn daily_quota_blocks_subsequent_calls_without_waiting() {
        let (http, engine, clock) = harness();
        reply(&engine, 429, &[("Retry-After", "3600")], "{}");

        let first = http.execute(&get("account"), &any_scope).await.unwrap_err();
        let second = http.execute(&get("account"), &any_scope).await.unwrap_err();

        assert_eq!(first.retry_at_epoch_ms(), Some(clock.get() + 3_600_000));
        assert_eq!(first.retry_at_epoch_ms(), second.retry_at_epoch_ms());
        assert_eq!(requests(&engine), 1);
        assert!(clock.sleeps.lock().unwrap().is_empty());
        clock.advance(3_600_000);
        reply(&engine, 200, &[], "{}");
        assert_eq!(
            http.execute(&get("account"), &any_scope).await.unwrap().status,
            200
        );
    }

    #[tokio::test]
    async fn successful_last_allowed_request_blocks_later_reads_until_reset() {
        let (http, engine, clock) = harness();
        let reset = ((clock.get() + 60_000) / 1_000).to_string();
        reply(
            &engine,
            200,
            &[("x-ratelimit-remaining", "0"), ("x-ratelimit-reset", &reset)],
            "{}",
        );

        assert_eq!(
            http.execute(&get("account"), &any_scope).await.unwrap().status,
            200
        );
        assert!(http.execute(&get("account"), &any_scope).await.is_err());
        assert_eq!(requests(&engine), 1);
    }

    #[tokio::test]
    async fn one_account_rate_limit_does_not_prevent_another_account_request() {
        let (http, engine, _clock) = harness();
        reply(&engine, 429, &[], "{}");
        assert!(http.execute(&get("first"), &any_scope).await.is_err());
        reply(&engine, 200, &[], "{}");

        assert_eq!(
            http.execute(&get("second"), &any_scope).await.unwrap().status,
            200
        );
    }

    #[tokio::test]
    async fn long_server_retry_after_returns_immediately() {
        let (http, engine, clock) = harness();
        reply(&engine, 503, &[("Retry-After", "120")], "{}");

        let error = http.execute(&get("account"), &any_scope).await.unwrap_err();

        assert_eq!(error.retry_at_epoch_ms(), Some(clock.get() + 120_000));
        assert!(clock.sleeps.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn cancellation_is_propagated_without_retry() {
        let (http, engine, clock) = harness();
        *engine.0.intercept.lock().unwrap() = Some(Box::new(|_| Err(MdbListError::Cancelled)));

        assert_eq!(
            http.execute(&get("account"), &any_scope).await.unwrap_err(),
            MdbListError::Cancelled
        );
        assert_eq!(requests(&engine), 1);
        assert!(clock.sleeps.lock().unwrap().is_empty());
    }

    #[test]
    fn response_and_request_diagnostics_redact_credentials_and_body() {
        let mut request = MdbListHttpRequest::new(MdbListHttpMethod::Post, "/oauth/token/");
        request.body = "private-body".into();
        request.access_token = Some("private-token".into());
        request.form = Some(IndexMap::from([(
            "device_code".to_string(),
            "private-code".to_string(),
        )]));
        let response = MdbListHttpResponse {
            status: 400,
            body: "private-body".into(),
            headers: vec![("Authorization".into(), "private-token".into())],
        };

        assert!(!format!("{request:?}").contains("private"));
        assert!(!format!("{response:?}").contains("private"));
    }

    #[test]
    fn retry_after_supports_http_dates_and_rejects_invalid_or_overflowing_values() {
        assert_eq!(retry_after_epoch_ms("1", 0), Some(1_000));
        assert_eq!(
            retry_after_epoch_ms("Wed, 21 Oct 2015 07:28:00 GMT", 0),
            Some(1_445_412_480_000)
        );
        assert_eq!(retry_after_epoch_ms("-1", 0), None);
        assert_eq!(retry_after_epoch_ms(&i64::MAX.to_string(), 0), None);
        assert_eq!(retry_after_epoch_ms("invalid", 0), None);
    }

    #[test]
    fn query_values_cannot_change_request_destination() {
        let configuration = MdbListConfiguration::new("client", "test");
        let mut request = MdbListHttpRequest::new(MdbListHttpMethod::Get, "/lists/user");
        request.query.insert("cursor".into(), "a&b=#雪".into());
        let url = url::Url::parse(&mdblist_request_url(&configuration, &request).unwrap()).unwrap();
        assert_eq!(url.host_str(), Some("api.mdblist.com"));
        assert_eq!(
            url.query_pairs()
                .find(|(key, _)| key == "cursor")
                .map(|(_, value)| value.into_owned()),
            Some("a&b=#雪".to_string())
        );
        for path in [
            "//other.test/path",
            "/path?secret",
            "/path#fragment",
            "/path\\other",
        ] {
            let request = MdbListHttpRequest::new(MdbListHttpMethod::Get, path);
            assert!(mdblist_request_url(&configuration, &request).is_err());
        }
    }

    #[test]
    fn error_code_accepts_only_short_snake_case_codes() {
        assert_eq!(
            MdbListHttpResponse::new(400, r#"{"error":"slow_down"}"#).error_code(),
            Some("slow_down".into())
        );
        assert_eq!(
            MdbListHttpResponse::new(400, r#"{"error":"Bad Thing"}"#).error_code(),
            None
        );
        assert_eq!(MdbListHttpResponse::new(400, "not-json").error_code(), None);
    }

    /// LST-08: `mdbListMessageResource` keys, as `MdbListMessages.kt:8-25`.
    #[test]
    fn message_resource_matches_mdblist_messages() {
        assert_eq!(
            MdbListError::Auth(MdbListAuthError::InsufficientScope).message_resource(),
            "settings_mdblist_write_required"
        );
        assert_eq!(
            MdbListError::api(Some(429), None).message_resource(),
            "settings_mdblist_rate_limited"
        );
        assert_eq!(
            MdbListError::Decoding.message_resource(),
            "settings_mdblist_invalid_response"
        );
        assert_eq!(
            MdbListError::Transport.message_resource(),
            "settings_mdblist_unavailable"
        );
        assert_eq!(
            MdbListError::Other("This static list is no longer available".into()).message_resource(),
            "settings_mdblist_unavailable"
        );
    }
}
