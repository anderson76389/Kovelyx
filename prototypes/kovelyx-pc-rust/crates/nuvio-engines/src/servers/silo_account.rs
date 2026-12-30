//! Silo sign-in through its own API (`/api/v2`): the server at an address, a code approved in a
//! browser or the account's password, then a Silo profile; plus the user's libraries.
//!
//! Ported 1:1 from `SiloClient.kt`, the sign-in part of `SiloProvider.kt` and the sign-in models
//! of `SiloModels.kt` (`upstream/Dev` @ `3bc13a527`).

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use nuvio_net::HttpClient;
use serde::{Deserialize, Serialize};

use super::models::{ServerFailure, ServerLibrary, ServerMediaKind};

pub const API_MAJOR: i64 = 2;
const SYSTEM_INFO_PATH: &str = "/api/v2/system/info";
const IDENTITY_PATH: &str = "/api/v2/system/identity";
const PROVIDERS_PATH: &str = "/api/v2/auth/providers";
const BRANDING_PATH: &str = "/api/v2/theme/branding";
const DEVICE_CAPABILITY_PATH: &str = "/api/v2/auth/device/capability";
const DEVICE_START_PATH: &str = "/api/v2/auth/device/start";
const DEVICE_POLL_PATH: &str = "/api/v2/auth/device/poll";
const DEVICE_CANCEL_PATH: &str = "/api/v2/auth/device/cancel";
const LOGIN_PATH: &str = "/api/v2/auth/login";
const LOGOUT_PATH: &str = "/api/v2/auth/logout";
const PROFILES_PATH: &str = "/api/v2/profiles";
const USER_LIBRARIES_PATH: &str = "/api/v2/user/libraries";
const DEVICE_NAME_MAX: usize = 120;
const AUTHORIZATION: &str = "Authorization";
const PROFILE_ID: &str = "X-Profile-Id";
const PROFILE_TOKEN: &str = "X-Profile-Token";
pub const NOT_SILO: &str = "not_silo";
pub const PASSWORD_CHANGE_REQUIRED: &str = "password_change_required";
const MAX_HEADER: usize = 64;
const DISPLAY_NAME: &str = "Silo";
/// The request timeout of `createApiHttpClient`.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// A failed Silo request: the `ServerFailure` plus the HTTP status and Silo's problem code
/// (`SiloProblem`), when the server sent them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SiloError {
    pub failure: ServerFailure,
    pub status: Option<u16>,
    pub code: Option<String>,
}

impl SiloError {
    fn plain(failure: ServerFailure) -> Self {
        Self {
            failure,
            status: None,
            code: None,
        }
    }

    /// `SiloProblem.toServerException`.
    fn problem(status: u16, code: Option<String>) -> Self {
        let failure = match status {
            401 => ServerFailure::AuthRequired,
            403 => ServerFailure::Forbidden,
            404 => ServerFailure::NotFound,
            500..=599 => ServerFailure::Unreachable,
            _ => ServerFailure::Failed,
        };
        Self {
            failure,
            status: Some(status),
            code,
        }
    }

    fn not_silo() -> Self {
        Self::problem(0, Some(NOT_SILO.into()))
    }

    /// `SiloProvider.signInProblem`.
    pub fn sign_in_problem(&self) -> Option<SiloSignInProblem> {
        match self.code.as_deref() {
            Some(NOT_SILO) => Some(SiloSignInProblem::NotSilo),
            Some(PASSWORD_CHANGE_REQUIRED) => Some(SiloSignInProblem::TemporaryPassword),
            Some("local_login_disabled") => Some(SiloSignInProblem::PasswordSignInOff),
            Some("rate_limited") => Some(SiloSignInProblem::TooManyTries),
            _ => None,
        }
    }
}

/// Why a Silo sign-in was refused, when the server said so.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum SiloSignInProblem {
    NotSilo,
    TemporaryPassword,
    PasswordSignInOff,
    TooManyTries,
}

/// A Silo server found at an address, with the ways it lets a device sign in.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SiloServer {
    pub address: String,
    pub server_id: String,
    pub name: String,
    pub password_sign_in: bool,
    pub code_sign_in: bool,
    #[serde(skip)]
    pub cancels_codes: bool,
}

impl std::fmt::Debug for SiloServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "SiloServer(serverId={})", self.server_id)
    }
}

/// A sign-in code, approved on another device at `link`.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SiloCode {
    pub device_code: String,
    pub user_code: String,
    pub link: String,
    pub link_with_code: String,
    pub expires_at_ms: i64,
    pub server_expires_at: Option<String>,
    pub poll_every_ms: i64,
}

impl std::fmt::Debug for SiloCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "SiloCode(expiresAtMs={})", self.expires_at_ms)
    }
}

impl SiloCode {
    /// Silo's eight digit codes read best in two groups of four.
    pub fn shown_code(&self) -> String {
        let digits: String = self.user_code.chars().filter(char::is_ascii_digit).collect();
        if digits.len() == 8 {
            format!("{} {}", &digits[..4], &digits[4..])
        } else {
            self.user_code.clone()
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum SiloCodeEnd {
    Expired,
    Denied,
    Canceled,
    Used,
}

pub enum SiloCodeStatus {
    /// `expires_at_ms` moves later while someone has the code open.
    Waiting {
        opened: bool,
        expires_at_ms: i64,
        poll_after_ms: i64,
    },
    Approved(SiloTokens),
    Ended(SiloCodeEnd),
}

#[derive(Clone)]
pub struct SiloTokens {
    pub access: String,
    pub refresh: String,
    pub issued_at_ms: i64,
    pub access_expires_at_ms: i64,
    pub user_id: String,
    pub user_name: String,
    pub password_change_needed: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SiloProfile {
    pub id: String,
    pub name: String,
    pub has_pin: bool,
    pub is_child: bool,
    pub is_primary: bool,
}

/// What a Silo connection keeps as its token: the token pair and the chosen profile.
#[derive(Clone, Serialize, Deserialize)]
pub struct SiloCredential {
    #[serde(default)]
    pub access: String,
    pub refresh: String,
    #[serde(default)]
    pub issued_at_ms: i64,
    #[serde(default, rename = "expires_at_ms")]
    pub access_expires_at_ms: i64,
    pub profile_id: String,
    #[serde(default)]
    pub profile_token: Option<String>,
    #[serde(default)]
    pub sign_in_id: String,
    #[serde(default)]
    pub synced_at_ms: i64,
}

/// `ServerSignIn` for a Silo profile.
pub struct SiloSignIn {
    pub address: String,
    pub server_name: String,
    pub server_id: String,
    pub user_id: String,
    pub user_name: String,
    pub token: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ProblemWire {
    r#type: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct SystemInfoWire {
    api_major: Option<i64>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct IdentityWire {
    server_id: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct BrandingWire {
    server_name: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ProvidersWire {
    items: Vec<ProviderWire>,
    password_login: bool,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ProviderWire {
    mode: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct DeviceCapabilityWire {
    state: String,
    cancel: bool,
}

#[derive(Serialize)]
struct DeviceStartBody<'a> {
    device_name: &'a str,
    device_platform: &'a str,
}

#[derive(Deserialize)]
#[serde(default)]
struct DeviceStartWire {
    device_code: String,
    user_code: String,
    verification_uri: String,
    verification_uri_complete: String,
    expires_at: Option<String>,
    expires_in: i64,
    interval: i64,
}

impl Default for DeviceStartWire {
    fn default() -> Self {
        Self {
            device_code: String::new(),
            user_code: String::new(),
            verification_uri: String::new(),
            verification_uri_complete: String::new(),
            expires_at: None,
            expires_in: 900,
            interval: 3,
        }
    }
}

#[derive(Serialize)]
struct DeviceCodeBody<'a> {
    device_code: &'a str,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct DevicePollWire {
    status: String,
    poll_after: Option<i64>,
    opened: bool,
    expires_at: Option<String>,
    tokens: Option<TokenPairWire>,
}

#[derive(Serialize)]
struct LoginBody<'a> {
    username: &'a str,
    password: &'a str,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct TokenPairWire {
    access_token: String,
    refresh_token: String,
    expires_in: i64,
    user: Option<AccountWire>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct AccountWire {
    id: String,
    username: String,
    password_change_required: bool,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ProfilesWire {
    items: Vec<ProfileWire>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ProfileWire {
    id: String,
    name: String,
    has_pin: bool,
    is_child: bool,
    is_primary: bool,
}

#[derive(Serialize)]
struct PinBody<'a> {
    pin: &'a str,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct PinWire {
    valid: bool,
    profile_token: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct UserLibrariesWire {
    items: Vec<UserLibraryWire>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct UserLibraryWire {
    id: String,
    name: String,
    r#type: String,
    sort_order: i64,
}

struct SiloResponse {
    status: u16,
    body: String,
    location: Option<String>,
}

impl std::fmt::Debug for SiloResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "SiloResponse(status={})", self.status)
    }
}

fn header_value(value: &str) -> String {
    value.chars().filter(|c| (' '..='~').contains(c)).collect()
}

/// `normalizeServerAddress` (`MediaBrowserClient.kt`) without an API path.
pub fn normalize_server_address(input: &str) -> Option<String> {
    let mut value = input.trim().trim_end_matches('/').to_string();
    if value.is_empty() {
        return None;
    }
    if !value.contains("://") {
        value = format!("http://{value}");
    }
    let mut url = url::Url::parse(&value).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    if url.host_str().is_none_or(str::is_empty) || !url.username().is_empty() || url.password().is_some() {
        return None;
    }
    let path = url.path().trim_end_matches('/').to_string();
    let path = path.strip_suffix("/web/index.html").unwrap_or(&path).to_string();
    let path = path
        .strip_suffix("/web")
        .unwrap_or(&path)
        .trim_end_matches('/')
        .to_string();
    url.set_path(&path);
    url.set_query(None);
    url.set_fragment(None);
    Some(url.to_string().trim_end_matches('/').to_string())
}

/// `buildUrl` (`MediaBrowserClient.kt`).
fn build_url(base: &str, path: &str, query: &[(&str, Option<String>)]) -> Option<String> {
    if !path.starts_with('/') {
        return None;
    }
    let mut url = url::Url::parse(base).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let joined = format!("{}{}", url.path().trim_end_matches('/'), path);
    url.set_path(&joined);
    url.set_query(None);
    url.set_fragment(None);
    let present: Vec<_> = query
        .iter()
        .filter_map(|(k, v)| v.as_ref().map(|v| (*k, v.as_str())))
        .collect();
    if !present.is_empty() {
        url.query_pairs_mut().extend_pairs(present);
    }
    Some(url.to_string())
}

/// `SiloClient` plus the sign-in calls of `SiloProvider`.
#[derive(Clone)]
pub struct SiloAccountClient {
    http: HttpClient,
    device_id: String,
    app_version: String,
    now: Arc<dyn Fn() -> i64 + Send + Sync>,
}

impl SiloAccountClient {
    pub fn new(http: HttpClient, device_id: String, app_version: &str) -> Self {
        Self::with_clock(http, device_id, app_version, now_ms)
    }

    pub fn with_clock(
        http: HttpClient,
        device_id: String,
        app_version: &str,
        now: impl Fn() -> i64 + Send + Sync + 'static,
    ) -> Self {
        Self {
            http,
            device_id,
            app_version: app_version.to_string(),
            now: Arc::new(now),
        }
    }

    fn now_ms(&self) -> i64 {
        (self.now)()
    }

    /// `SiloClient.deviceName`: upstream says "iOS" on iOS and "Android" everywhere else.
    pub fn device_name(&self) -> String {
        "Nuvio on Android".to_string()
    }

    /// `SiloClient.deviceHeaders` (sent with playback calls).
    pub fn device_headers(&self) -> Vec<(String, String)> {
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

    /// `SiloClient.execute`. Upstream passes the device headers only where a call asks for them;
    /// the sign-in calls here send just the auth headers given.
    async fn execute(
        &self,
        method: &str,
        base: &str,
        path: &str,
        headers: &[(String, String)],
        body: Option<String>,
        allow_redirect: bool,
    ) -> Result<SiloResponse, SiloError> {
        let url = build_url(base, path, &[]).ok_or(SiloError::plain(ServerFailure::NotFound))?;
        let mut all = vec![
            ("Accept".to_string(), "application/json".to_string()),
            ("User-Agent".to_string(), header_value(&self.device_name())),
        ];
        all.extend(
            headers
                .iter()
                .map(|(name, value)| (name.clone(), header_value(value))),
        );
        if body.is_some() {
            all.push(("Content-Type".into(), "application/json".into()));
        }
        let response = self
            .http
            .request(method, &url, &all, body, REQUEST_TIMEOUT)
            .await
            .map_err(|_| SiloError::plain(ServerFailure::Unreachable))?;
        let status = response.status;
        if (200..300).contains(&status) || (allow_redirect && (300..400).contains(&status)) {
            return Ok(SiloResponse {
                status,
                body: response.body,
                location: response.location,
            });
        }
        // `SiloProblem.from`: Silo names the error in the last part of its RFC 9457 type.
        let code = serde_json::from_str::<ProblemWire>(&response.body)
            .ok()
            .and_then(|p| p.r#type)
            .and_then(|t| t.rsplit('/').next().map(str::to_string))
            .filter(|c| !c.trim().is_empty());
        Err(SiloError::problem(status, code))
    }

    async fn get<T: for<'de> Deserialize<'de>>(
        &self,
        address: &str,
        path: &str,
        headers: &[(String, String)],
    ) -> Result<T, SiloError> {
        let response = self.execute("GET", address, path, headers, None, false).await?;
        decode(&response.body)
    }

    async fn post<B: Serialize, T: for<'de> Deserialize<'de>>(
        &self,
        address: &str,
        path: &str,
        body: &B,
        headers: &[(String, String)],
    ) -> Result<T, SiloError> {
        let raw = serde_json::to_string(body).map_err(|_| SiloError::plain(ServerFailure::Failed))?;
        let response = self
            .execute("POST", address, path, headers, Some(raw), false)
            .await?;
        decode(&response.body)
    }

    /// `findServer`.
    pub async fn find_server(&self, typed: &str) -> Result<SiloServer, SiloError> {
        let address = self.silo_address(typed).await?;
        let (server_id, providers, branding, codes) = tokio::join!(
            self.server_id(&address),
            self.get::<ProvidersWire>(&address, PROVIDERS_PATH, &[]),
            self.get::<BrandingWire>(&address, BRANDING_PATH, &[]),
            self.get::<DeviceCapabilityWire>(&address, DEVICE_CAPABILITY_PATH, &[]),
        );
        let methods = providers?;
        let capability = codes.ok();
        let name = branding
            .ok()
            .and_then(|b| b.server_name)
            .filter(|n| !n.trim().is_empty())
            .unwrap_or_else(|| DISPLAY_NAME.to_string());
        Ok(SiloServer {
            address,
            server_id: server_id?,
            name,
            password_sign_in: methods.password_login || methods.items.iter().any(|i| i.mode == "credentials"),
            code_sign_in: capability.as_ref().is_none_or(|c| c.state == "available"),
            cancels_codes: capability.as_ref().is_none_or(|c| c.cancel),
        })
    }

    /// `startCode`.
    pub async fn start_code(&self, server: &SiloServer) -> Result<SiloCode, SiloError> {
        let started_at = self.now_ms();
        let name: String = self.device_name().chars().take(DEVICE_NAME_MAX).collect();
        let reply: DeviceStartWire = self
            .post(
                &server.address,
                DEVICE_START_PATH,
                &DeviceStartBody {
                    device_name: &name,
                    device_platform: "android-tv",
                },
                &[],
            )
            .await?;
        if reply.device_code.trim().is_empty() || reply.user_code.trim().is_empty() {
            return Err(SiloError::plain(ServerFailure::Failed));
        }
        let link_with_code = if reply.verification_uri_complete.trim().is_empty() {
            reply.verification_uri.clone()
        } else {
            reply.verification_uri_complete
        };
        Ok(SiloCode {
            device_code: reply.device_code,
            user_code: reply.user_code,
            link: reply.verification_uri,
            link_with_code,
            expires_at_ms: started_at + reply.expires_in.max(1) * 1_000,
            server_expires_at: reply.expires_at,
            poll_every_ms: reply.interval.max(1) * 1_000,
        })
    }

    /// `pollCode`.
    pub async fn poll_code(&self, server: &SiloServer, code: &SiloCode) -> Result<SiloCodeStatus, SiloError> {
        let reply: DevicePollWire = match self
            .post(
                &server.address,
                DEVICE_POLL_PATH,
                &DeviceCodeBody {
                    device_code: &code.device_code,
                },
                &[],
            )
            .await
        {
            Ok(reply) => reply,
            Err(error) if error.failure == ServerFailure::NotFound => {
                return Ok(SiloCodeStatus::Ended(SiloCodeEnd::Expired));
            }
            Err(error) => return Err(error),
        };
        let poll_after_ms = reply
            .poll_after
            .unwrap_or(0)
            .saturating_mul(1_000)
            .max(code.poll_every_ms);
        Ok(match reply.status.as_str() {
            "pending" => SiloCodeStatus::Waiting {
                opened: reply.opened,
                expires_at_ms: moved_expiry(code, reply.expires_at.as_deref()),
                poll_after_ms,
            },
            "approved" => match reply.tokens {
                Some(tokens) => SiloCodeStatus::Approved(to_tokens(tokens, self.now_ms())?),
                None => SiloCodeStatus::Ended(SiloCodeEnd::Used),
            },
            "denied" => SiloCodeStatus::Ended(SiloCodeEnd::Denied),
            "canceled" => SiloCodeStatus::Ended(SiloCodeEnd::Canceled),
            "consumed" => SiloCodeStatus::Ended(SiloCodeEnd::Used),
            "expired" => SiloCodeStatus::Ended(SiloCodeEnd::Expired),
            _ => SiloCodeStatus::Waiting {
                opened: reply.opened,
                expires_at_ms: code.expires_at_ms,
                poll_after_ms,
            },
        })
    }

    /// `cancelCode`: an abandoned code can't be approved later.
    pub async fn cancel_code(&self, server: &SiloServer, code: &SiloCode) {
        if !server.cancels_codes {
            return;
        }
        let body = serde_json::to_string(&DeviceCodeBody {
            device_code: &code.device_code,
        })
        .unwrap_or_default();
        let _ = self
            .execute(
                "POST",
                &server.address,
                DEVICE_CANCEL_PATH,
                &[],
                Some(body),
                false,
            )
            .await;
    }

    /// `passwordSignIn`.
    pub async fn password_sign_in(
        &self,
        server: &SiloServer,
        username: &str,
        password: &str,
    ) -> Result<SiloTokens, SiloError> {
        let reply: TokenPairWire = self
            .post(
                &server.address,
                LOGIN_PATH,
                &LoginBody {
                    username: username.trim(),
                    password,
                },
                &[],
            )
            .await?;
        let tokens = to_tokens(reply, self.now_ms())?;
        self.check_usable(server, &tokens).await?;
        Ok(tokens)
    }

    /// `checkUsable`: a temporary password has to be changed in Silo's web app first.
    pub async fn check_usable(&self, server: &SiloServer, tokens: &SiloTokens) -> Result<(), SiloError> {
        if !tokens.password_change_needed {
            return Ok(());
        }
        self.abandon(server, tokens).await;
        Err(SiloError::problem(403, Some(PASSWORD_CHANGE_REQUIRED.into())))
    }

    /// `profiles`.
    pub async fn profiles(
        &self,
        server: &SiloServer,
        tokens: &SiloTokens,
    ) -> Result<Vec<SiloProfile>, SiloError> {
        let reply: ProfilesWire = self
            .get(&server.address, PROFILES_PATH, &bearer(&tokens.access))
            .await?;
        Ok(reply
            .items
            .into_iter()
            .filter(|p| !p.id.trim().is_empty())
            .map(|p| SiloProfile {
                name: if p.name.trim().is_empty() {
                    p.id.clone()
                } else {
                    p.name
                },
                id: p.id,
                has_pin: p.has_pin,
                is_child: p.is_child,
                is_primary: p.is_primary,
            })
            .collect())
    }

    /// `verifyPin`: the profile's token, or `None` when the PIN is wrong.
    pub async fn verify_pin(
        &self,
        server: &SiloServer,
        tokens: &SiloTokens,
        profile: &SiloProfile,
        pin: &str,
    ) -> Result<Option<String>, SiloError> {
        if pin.trim().is_empty() {
            return Ok(None);
        }
        let path = format!("{PROFILES_PATH}/{}/verify-pin", path_segment(&profile.id));
        let reply: PinWire = self
            .post(&server.address, &path, &PinBody { pin }, &bearer(&tokens.access))
            .await?;
        Ok(reply
            .profile_token
            .filter(|t| reply.valid && !t.trim().is_empty()))
    }

    /// `signIn`: the connection's details, with the credential as its token.
    pub fn sign_in(
        &self,
        server: &SiloServer,
        tokens: &SiloTokens,
        profile: &SiloProfile,
        profile_token: Option<String>,
        profile_count: usize,
    ) -> SiloSignIn {
        let credential = SiloCredential {
            access: tokens.access.clone(),
            refresh: tokens.refresh.clone(),
            issued_at_ms: tokens.issued_at_ms,
            access_expires_at_ms: tokens.access_expires_at_ms,
            profile_id: profile.id.clone(),
            profile_token: profile_token.filter(|_| profile.has_pin),
            sign_in_id: random_id(),
            synced_at_ms: tokens.issued_at_ms,
        };
        SiloSignIn {
            address: server.address.clone(),
            server_name: server.name.clone(),
            server_id: server.server_id.clone(),
            user_id: format!("{}/{}", tokens.user_id, profile.id),
            user_name: if profile_count > 1 {
                format!("{} · {}", tokens.user_name, profile.name)
            } else {
                tokens.user_name.clone()
            },
            token: serde_json::to_string(&credential).unwrap_or_default(),
        }
    }

    /// `abandon`: ends a sign-in that was never saved, so it doesn't stay in the server's list of
    /// devices.
    pub async fn abandon(&self, server: &SiloServer, tokens: &SiloTokens) {
        let _ = self
            .execute(
                "POST",
                &server.address,
                LOGOUT_PATH,
                &bearer(&tokens.access),
                None,
                false,
            )
            .await;
    }

    /// `SiloProvider.libraries` for a saved connection.
    pub async fn libraries(&self, address: &str, token: &str) -> Result<Vec<ServerLibrary>, SiloError> {
        let headers = auth_headers(token);
        let mut items = self
            .get::<UserLibrariesWire>(address, USER_LIBRARIES_PATH, &headers)
            .await?
            .items;
        items.sort_by_key(|l| l.sort_order);
        Ok(items
            .into_iter()
            .filter_map(|library| {
                let kind = library_kind(&library.r#type)?;
                Some(ServerLibrary {
                    name: if library.name.trim().is_empty() {
                        library.id.clone()
                    } else {
                        library.name
                    },
                    id: library.id,
                    kind,
                    selected: true,
                })
            })
            .collect())
    }

    /// Silo's own id for the server; a Silo too old for the identity document is known by its
    /// address.
    async fn server_id(&self, address: &str) -> Result<String, SiloError> {
        match self.get::<IdentityWire>(address, IDENTITY_PATH, &[]).await {
            Ok(identity) if !identity.server_id.trim().is_empty() => Ok(identity.server_id),
            Ok(_) => Err(SiloError::not_silo()),
            Err(error) if error.failure == ServerFailure::NotFound => Ok(address.to_string()),
            Err(error) => Err(error),
        }
    }

    /// The address once it answers as Silo's own API, following a move from http to https on the
    /// same host.
    async fn silo_address(&self, typed: &str) -> Result<String, SiloError> {
        let mut site = normalize_server_address(typed).ok_or(SiloError::plain(ServerFailure::NotFound))?;
        for _ in 0..2 {
            let reply = match self
                .execute("GET", &site, SYSTEM_INFO_PATH, &[], None, true)
                .await
            {
                Ok(reply) => reply,
                Err(error) if error.failure == ServerFailure::Unreachable || error.status.is_none() => {
                    return Err(error);
                }
                Err(_) => return Err(SiloError::not_silo()),
            };
            if !(300..400).contains(&reply.status) {
                let info = serde_json::from_str::<SystemInfoWire>(&reply.body).ok();
                if info.and_then(|i| i.api_major) == Some(API_MAJOR) {
                    return Ok(site);
                }
                return Err(SiloError::not_silo());
            }
            let current = url::Url::parse(&site).ok();
            let moved = reply
                .location
                .as_deref()
                .map(|l| l.split(SYSTEM_INFO_PATH).next().unwrap_or(l))
                .and_then(normalize_server_address)
                .filter(|moved| {
                    let next = url::Url::parse(moved).ok();
                    moved != &site
                        && next.as_ref().and_then(|n| n.host_str().map(str::to_string))
                            == current.as_ref().and_then(|c| c.host_str().map(str::to_string))
                        && !(current.as_ref().is_some_and(|c| c.scheme() == "https")
                            && next.as_ref().is_some_and(|n| n.scheme() == "http"))
                });
            site = moved.ok_or_else(SiloError::not_silo)?;
        }
        Err(SiloError::not_silo())
    }
}

fn decode<T: for<'de> Deserialize<'de>>(body: &str) -> Result<T, SiloError> {
    serde_json::from_str(body).map_err(|_| SiloError::plain(ServerFailure::Failed))
}

fn bearer(access: &str) -> Vec<(String, String)> {
    vec![(AUTHORIZATION.into(), format!("Bearer {access}"))]
}

/// `authHeaders`: the bearer token and the chosen profile from a saved credential.
fn auth_headers(token: &str) -> Vec<(String, String)> {
    let Ok(credential) = serde_json::from_str::<SiloCredential>(token) else {
        return Vec::new();
    };
    let mut headers = vec![
        (AUTHORIZATION.to_string(), format!("Bearer {}", credential.access)),
        (PROFILE_ID.to_string(), credential.profile_id),
    ];
    if let Some(profile_token) = credential.profile_token {
        headers.push((PROFILE_TOKEN.to_string(), profile_token));
    }
    headers
}

fn path_segment(value: &str) -> String {
    url::form_urlencoded::byte_serialize(value.as_bytes())
        .collect::<String>()
        .replace('+', "%20")
}

fn to_tokens(wire: TokenPairWire, issued_at: i64) -> Result<SiloTokens, SiloError> {
    if wire.access_token.trim().is_empty() || wire.refresh_token.trim().is_empty() {
        return Err(SiloError::plain(ServerFailure::Failed));
    }
    let account = wire.user.ok_or(SiloError::plain(ServerFailure::Failed))?;
    Ok(SiloTokens {
        access: wire.access_token,
        refresh: wire.refresh_token,
        issued_at_ms: issued_at,
        access_expires_at_ms: issued_at + wire.expires_in * 1_000,
        user_id: account.id,
        user_name: account.username,
        password_change_needed: account.password_change_required,
    })
}

/// Silo pushes the end of a code back while someone has it open; the local deadline moves by the
/// same amount.
fn moved_expiry(code: &SiloCode, server_expires_at: Option<&str>) -> i64 {
    let Some(moved) = parse_instant(server_expires_at) else {
        return code.expires_at_ms;
    };
    let Some(original) = parse_instant(code.server_expires_at.as_deref()) else {
        return code.expires_at_ms;
    };
    code.expires_at_ms.max(code.expires_at_ms + (moved - original))
}

/// An ISO-8601 instant in epoch milliseconds (`Instant.parse`).
fn parse_instant(value: Option<&str>) -> Option<i64> {
    let value = value?.trim();
    let (date, time) = value.split_once(['T', 't'])?;
    let mut parts = date.split('-');
    let year: i64 = parts.next()?.parse().ok()?;
    let month: i64 = parts.next()?.parse().ok()?;
    let day: i64 = parts.next()?.parse().ok()?;
    let (clock, offset_ms) = if let Some(stripped) = time.strip_suffix(['Z', 'z']) {
        (stripped, 0)
    } else {
        let at = time.rfind(['+', '-'])?;
        let (clock, offset) = time.split_at(at);
        let sign = if offset.starts_with('-') { -1 } else { 1 };
        let mut hm = offset[1..].split(':');
        let hours: i64 = hm.next()?.parse().ok()?;
        let minutes: i64 = hm.next().unwrap_or("0").parse().ok()?;
        (clock, sign * (hours * 60 + minutes) * 60_000)
    };
    let mut hms = clock.split(':');
    let hour: i64 = hms.next()?.parse().ok()?;
    let minute: i64 = hms.next()?.parse().ok()?;
    let seconds: f64 = hms.next().unwrap_or("0").parse().ok()?;
    // Days from civil (Howard Hinnant).
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let ms = days * 86_400_000 + hour * 3_600_000 + minute * 60_000 + (seconds * 1_000.0).round() as i64;
    Some(ms - offset_ms)
}

/// `SiloProvider.libraryKind`.
pub fn library_kind(kind: &str) -> Option<ServerMediaKind> {
    match kind.trim().to_lowercase().as_str() {
        "movies" | "movie" => Some(ServerMediaKind::Movie),
        "series" | "shows" | "tv" | "tvshows" => Some(ServerMediaKind::Series),
        "mixed" | "video" => Some(ServerMediaKind::Mixed),
        _ => None,
    }
}

fn random_id() -> String {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};
    let mut out = String::with_capacity(32);
    while out.len() < 32 {
        let mut hasher = RandomState::new().build_hasher();
        hasher.write_i64(now_ms());
        out.push_str(&format!("{:016x}", hasher.finish()));
    }
    out.truncate(32);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shown_code_groups_eight_digits() {
        let code = SiloCode {
            device_code: String::new(),
            user_code: "1234-5678".into(),
            link: String::new(),
            link_with_code: String::new(),
            expires_at_ms: 0,
            server_expires_at: None,
            poll_every_ms: 0,
        };
        assert_eq!(code.shown_code(), "1234 5678");
    }

    #[test]
    fn normalizes_addresses_like_upstream() {
        assert_eq!(
            normalize_server_address(" silo.example.com/ ").as_deref(),
            Some("http://silo.example.com")
        );
        assert_eq!(
            normalize_server_address("https://h:8080/web/index.html").as_deref(),
            Some("https://h:8080")
        );
        assert_eq!(normalize_server_address("ftp://h"), None);
        assert_eq!(normalize_server_address("http://u:p@h"), None);
    }

    #[test]
    fn expiry_moves_with_the_server() {
        let code = SiloCode {
            device_code: String::new(),
            user_code: String::new(),
            link: String::new(),
            link_with_code: String::new(),
            expires_at_ms: 1_000_000,
            server_expires_at: Some("2026-01-01T00:10:00Z".into()),
            poll_every_ms: 3_000,
        };
        assert_eq!(moved_expiry(&code, Some("2026-01-01T00:12:00Z")), 1_120_000);
        assert_eq!(moved_expiry(&code, Some("2026-01-01T00:09:00Z")), 1_000_000);
        assert_eq!(parse_instant(Some("1970-01-01T00:00:01.5+00:00")), Some(1_500));
    }

    #[test]
    fn problem_codes_map_to_sign_in_problems() {
        let error = SiloError::problem(429, Some("rate_limited".into()));
        assert_eq!(error.failure, ServerFailure::Failed);
        assert_eq!(error.sign_in_problem(), Some(SiloSignInProblem::TooManyTries));
        assert_eq!(
            SiloError::not_silo().sign_in_problem(),
            Some(SiloSignInProblem::NotSilo)
        );
    }
}
