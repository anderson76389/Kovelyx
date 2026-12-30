use super::{Arc, AuthError, Client, Duration, Instant, Policy};
use reqwest::{Method, RequestBuilder, Response, header::RETRY_AFTER};
use serde_json::Value;
use std::{sync::Mutex, time::SystemTime};

#[derive(Clone)]
pub(super) struct Backend {
    client: Client,
    pub fallback: Option<String>,
    cooldown: Arc<Mutex<Instant>>,
    /// Answers for a Kovelyx account server, which does not speak this dialect.
    kovelyx: Arc<super::kovelyx::Kovelyx>,
}

fn delay(header: Option<&str>, default: Duration) -> Duration {
    let Some(value) = header.map(str::trim) else {
        return default;
    };
    if let Ok(seconds) = value.parse::<i64>() {
        return Duration::from_secs(seconds.max(0) as u64);
    }
    httpdate::parse_http_date(value)
        .map(|date| date.duration_since(SystemTime::now()).unwrap_or_default())
        .unwrap_or(default)
}

fn retry_after(response: &Response) -> Option<&str> {
    response
        .headers()
        .get(RETRY_AFTER)?
        .to_str()
        .ok()
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

fn is_retryable_backend_response(status: u16) -> bool {
    status == 429 || status == 503
}

fn should_apply_backend_cooldown(status: u16, retry: Option<&str>) -> bool {
    status == 429 || (status == 503 && retry.is_some())
}

fn is_safe_backend_retry_request(method: &str, path: &str) -> bool {
    if method.eq_ignore_ascii_case("GET") || method.eq_ignore_ascii_case("HEAD") {
        return true;
    }
    if !method.eq_ignore_ascii_case("POST") {
        return false;
    }
    let rpc = path
        .split_once("/rpc/")
        .map(|(_, rest)| rest)
        .unwrap_or("")
        .split(['/', '?'])
        .next()
        .unwrap_or("");
    rpc.starts_with("sync_pull_")
        || rpc.starts_with("sync_get_")
        || matches!(
            rpc,
            "get_avatar_catalog"
                | "get_member_profile_avatar_catalog"
                | "get_member_profile_background_catalog"
                | "get_my_member_access"
                | "get_my_membership_overview"
                | "get_sync_code"
                | "get_sync_overview"
                | "get_sync_owner"
        )
}

fn backend_retry_delay(retry_count: u32, retry_after_header: Option<&str>) -> Duration {
    let shift = retry_count.min(5);
    let exponential = Duration::from_millis(1_000u64 << shift).min(Duration::from_secs(30));
    let base = delay(retry_after_header, exponential);
    base + Duration::from_millis(rand::random_range(0..=1_000))
}

fn origin_failure(error: &reqwest::Error) -> bool {
    let mut text = String::new();
    let mut source: Option<&(dyn std::error::Error + 'static)> = Some(error);
    while let Some(current) = source {
        text.push_str(&current.to_string());
        text.push(' ');
        source = current.source();
    }
    let text = text.to_lowercase();
    [
        "ssl",
        "tls",
        "certificate",
        "certpath",
        "handshake",
        "timeout",
        "timed out",
        "connection reset",
        "failed to connect",
        "unable to resolve host",
        "network is unreachable",
        "closed",
    ]
    .iter()
    .any(|marker| text.contains(marker))
}

impl Backend {
    pub fn new() -> Result<Self, AuthError> {
        let client = Client::builder()
            .redirect(Policy::none())
            .timeout(Duration::from_secs(60))
            .user_agent(nuvio_core::app_user_agent::app_user_agent())
            .build()
            .map_err(|_| AuthError::Configuration)?;
        Ok(Self {
            client,
            fallback: None,
            cooldown: Arc::new(Mutex::new(Instant::now())),
            kovelyx: Arc::default(),
        })
    }

    pub fn post(&self, url: String) -> RequestBuilder {
        self.client.post(url)
    }

    async fn await_permission(&self) {
        loop {
            let until = *self.cooldown.lock().expect("backend cooldown");
            if until <= Instant::now() {
                return;
            }
            tokio::time::sleep_until(until).await;
        }
    }

    fn note_response(&self, response: &Response) {
        let retry = retry_after(response);
        let status = response.status().as_u16();
        if should_apply_backend_cooldown(status, retry) {
            let mut deadline = self.cooldown.lock().expect("backend cooldown");
            let now = Instant::now();
            let wait = delay(retry, Duration::from_secs(1));
            *deadline = (*deadline).max(
                now.checked_add(wait)
                    .unwrap_or(now + Duration::from_secs(365 * 24 * 60 * 60)),
            );
        }
    }

    async fn send_raw(&self, request: RequestBuilder) -> Result<Response, reqwest::Error> {
        self.await_permission().await;
        let request = request.build()?;
        if request
            .headers()
            .get("apikey")
            .is_some_and(|key| key == super::kovelyx::KEY)
        {
            return self.kovelyx.answer(&self.client, &request).await;
        }
        self.client.execute(request).await
    }

    fn transport_error(error: reqwest::Error) -> AuthError {
        if error.is_builder() {
            AuthError::Configuration
        } else {
            AuthError::Transport
        }
    }

    pub async fn send(&self, request: RequestBuilder) -> Result<Response, AuthError> {
        let response = self.send_raw(request).await.map_err(Self::transport_error)?;
        self.note_response(&response);
        Ok(response)
    }

    /// `SupabaseProvider`'s `HttpRequestRetry` + `BackendRateLimitPlugin` for authenticated
    /// requests: safe read requests retry once (falling back to the configured fallback origin
    /// for origin failures and gateway statuses); 429/503 record the cooldown.
    pub async fn send_authenticated(
        &self,
        method: Method,
        base: &str,
        path: &str,
        api_key: &str,
        token: &str,
        body: Option<&Value>,
    ) -> Result<Response, AuthError> {
        let build = |origin: &str| {
            let mut request = self
                .client
                .request(
                    method.clone(),
                    format!("{}{}", origin.trim_end_matches('/'), path),
                )
                .header("apikey", api_key)
                .bearer_auth(token);
            if let Some(body) = body {
                request = request.json(body);
            }
            request
        };
        let safe = is_safe_backend_retry_request(method.as_str(), path);
        let fallback = self.fallback.as_deref().filter(|value| {
            !value
                .trim_end_matches('/')
                .eq_ignore_ascii_case(base.trim_end_matches('/'))
        });
        let first = self.send_raw(build(base)).await;
        let response = match first {
            Ok(response) => response,
            Err(error) => {
                if safe
                    && !error.is_builder()
                    && origin_failure(&error)
                    && let Some(target) = fallback
                {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    let response = self
                        .send_raw(build(target))
                        .await
                        .map_err(Self::transport_error)?;
                    self.note_response(&response);
                    return Ok(response);
                }
                return Err(Self::transport_error(error));
            }
        };
        self.note_response(&response);
        if !safe {
            return Ok(response);
        }
        let status = response.status().as_u16();
        let header = retry_after(&response);
        let retryable = is_retryable_backend_response(status);
        let gateway = matches!(status, 502..=504 | 520..=526);
        if !retryable && !(gateway && fallback.is_some()) {
            return Ok(response);
        }
        let use_fallback =
            fallback.is_some() && !should_apply_backend_cooldown(status, header) && (retryable || gateway);
        let (target, wait) = if use_fallback {
            (
                fallback.expect("checked fallback"),
                if retryable {
                    backend_retry_delay(1, header)
                } else {
                    Duration::from_millis(100)
                },
            )
        } else if retryable {
            (base, backend_retry_delay(1, header))
        } else {
            return Ok(response);
        };
        drop(response);
        tokio::time::sleep(wait).await;
        let response = self
            .send_raw(build(target))
            .await
            .map_err(Self::transport_error)?;
        self.note_response(&response);
        Ok(response)
    }

    pub async fn user(&self, base: &str, key: &str, token: &str) -> Result<Response, AuthError> {
        self.send_authenticated(Method::GET, base, "/auth/v1/user", key, token, None)
            .await
    }
}
