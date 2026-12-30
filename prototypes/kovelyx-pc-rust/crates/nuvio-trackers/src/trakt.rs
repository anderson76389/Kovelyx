//! Port of Trakt authentication (`TraktAuthRepository.kt`), scrobbling
//! (`TraktScrobbleRepository.kt`) and ID/comment models (`upstream/Dev` @ `3bc13a527`).

use crate::completion::TRACKING_COMPLETION_BAR_PERCENT;
use crate::tracking_media::{TrackingScrobbleAction, TrackingScrobbleEvent};
use crate::trakt_sync::models::{TraktSyncIds, TraktSyncMedia, TraktSyncPlayback, TraktSyncPlaybackEpisode};
use crate::trakt_sync::receipt::{TraktMutationReceipt, TraktReceiptShow};
use nuvio_net::HttpClient;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

pub const TRAKT_BASE_URL: &str = "https://api.trakt.tv";
pub const TRAKT_API_VERSION: &str = "2";
/// `TraktConfig.REDIRECT_URI` default used by the upstream desktop build.
pub const TRAKT_REDIRECT_URI: &str = "nuvio://auth/trakt";
/// `TraktConfig.DEVICE_ACTIVATE_URL`.
pub const TRAKT_DEVICE_ACTIVATE_URL: &str = "https://trakt.tv/activate";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
const MIN_SCROBBLE_INTERVAL_MS: i64 = 8_000;
const SCROBBLE_PROGRESS_WINDOW: f32 = 1.5;
/// `TraktScrobbleRepository`: `maxStopRetries`, `retryDelayMs` and `serverOverloadedRetryDelayMs`.
const MAX_STOP_RETRIES: u32 = 2;
const STOP_RETRY_DELAY_MS: u64 = 1_500;
const SERVER_OVERLOADED_RETRY_DELAY_MS: u64 = 5_000;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TraktCredentials {
    pub client_id: String,
    pub client_secret: String,
}

impl TraktCredentials {
    pub fn is_configured(&self) -> bool {
        !self.client_id.trim().is_empty() && !self.client_secret.trim().is_empty()
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum TraktConnectionMode {
    #[default]
    Disconnected,
    AwaitingApproval,
    Connected,
}

/// Persisted Trakt auth state per profile (`TraktAuthState`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TraktAuthState {
    pub access_token: Option<String>,
    pub refresh_token: Option<String>,
    pub token_type: Option<String>,
    pub created_at: Option<i64>,
    pub expires_in: Option<i64>,
    pub username: Option<String>,
    pub user_slug: Option<String>,
    pub pending_device_code: Option<String>,
    pub pending_device_user_code: Option<String>,
    pub pending_device_verification_url: Option<String>,
    pub pending_device_interval_seconds: Option<i64>,
    pub pending_device_expires_at_millis: Option<i64>,
}

impl TraktAuthState {
    pub fn is_authenticated(&self) -> bool {
        self.access_token.as_deref().is_some_and(|s| !s.trim().is_empty())
            && self
                .refresh_token
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty())
    }

    pub fn has_pending_device(&self) -> bool {
        self.pending_device_code
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
            && self
                .pending_device_user_code
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty())
            && self
                .pending_device_verification_url
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty())
    }

    pub fn token_expires_at_millis(&self) -> Option<i64> {
        let created = self.created_at?;
        let expires = self.expires_in?;
        Some((created + expires) * 1000)
    }

    pub fn clear_pending(&mut self) {
        self.pending_device_code = None;
        self.pending_device_user_code = None;
        self.pending_device_verification_url = None;
        self.pending_device_interval_seconds = None;
        self.pending_device_expires_at_millis = None;
    }

    pub fn to_ui_state(
        &self,
        credentials_configured: bool,
        is_loading: bool,
        status_message: Option<String>,
        error_message: Option<String>,
        comments_enabled: bool,
    ) -> TraktAuthUiState {
        let mode = if self.is_authenticated() {
            TraktConnectionMode::Connected
        } else if self.has_pending_device() {
            TraktConnectionMode::AwaitingApproval
        } else {
            TraktConnectionMode::Disconnected
        };
        TraktAuthUiState {
            mode,
            credentials_configured,
            is_loading,
            username: self.username.clone(),
            token_expires_at_millis: self.token_expires_at_millis(),
            pending_device_user_code: self.pending_device_user_code.clone(),
            pending_device_verification_url: self.pending_device_verification_url.clone(),
            pending_device_expires_at_millis: self.pending_device_expires_at_millis,
            status_message,
            error_message,
            comments_enabled,
            is_syncing: false,
            sync_error_message: None,
        }
    }
}

/// Safe UI projection of Trakt auth state (never exposes access or refresh tokens).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TraktAuthUiState {
    pub mode: TraktConnectionMode,
    pub credentials_configured: bool,
    pub is_loading: bool,
    pub username: Option<String>,
    pub token_expires_at_millis: Option<i64>,
    pub pending_device_user_code: Option<String>,
    pub pending_device_verification_url: Option<String>,
    pub pending_device_expires_at_millis: Option<i64>,
    pub status_message: Option<String>,
    pub error_message: Option<String>,
    pub comments_enabled: bool,
    /// The snapshot is syncing (`TraktSyncState.isLoading`).
    #[serde(default)]
    pub is_syncing: bool,
    /// `TraktSyncState.errorMessage`.
    #[serde(default)]
    pub sync_error_message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct DeviceCodeResponse {
    #[serde(default)]
    pub device_code: String,
    #[serde(default)]
    pub user_code: String,
    #[serde(default)]
    pub verification_url: Option<String>,
    #[serde(default)]
    pub verification_uri: Option<String>,
    #[serde(default)]
    pub expires_in: Option<i64>,
    #[serde(default)]
    pub interval: Option<i64>,
}

impl DeviceCodeResponse {
    /// `verificationUrl ?: verificationUri ?: DEVICE_ACTIVATE_URL` (`TraktAuthRepository.kt:308-311`).
    pub fn verification_url_or_default(&self) -> String {
        self.verification_url
            .as_deref()
            .filter(|value| !value.trim().is_empty())
            .or_else(|| {
                self.verification_uri
                    .as_deref()
                    .filter(|value| !value.trim().is_empty())
            })
            .unwrap_or(TRAKT_DEVICE_ACTIVATE_URL)
            .to_string()
    }

    /// `parsed.expiresIn?.coerceAtLeast(1) ?: 600` (`TraktAuthRepository.kt:320`).
    pub fn expires_in_seconds(&self) -> i64 {
        self.expires_in.unwrap_or(600).max(1)
    }

    /// `parsed.interval?.coerceAtLeast(1) ?: 5` (`TraktAuthRepository.kt:323`).
    pub fn interval_seconds(&self) -> i64 {
        self.interval.unwrap_or(5).max(1)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct TraktOAuthErrorResponse {
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default, rename = "error_description")]
    pub error_description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct TokenResponse {
    pub access_token: String,
    pub refresh_token: String,
    pub token_type: Option<String>,
    pub expires_in: i64,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeviceTokenPoll {
    Authorized(TokenResponse),
    Pending,
    SlowDown,
    Expired,
    Denied,
    Failed(Option<String>),
}

/// Outcome of a refresh-token request (`TraktTokenRefreshResponseAction`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TraktTokenRefreshFailure {
    /// HTTP 400: the refresh token is invalid; credentials must be cleared and the user asked
    /// to reconnect.
    InvalidCredentials,
    /// Transport, HTTP (other than 400) or body failure: no write is attempted and the stored
    /// token remains untouched.
    Transient(String),
}

impl std::fmt::Display for TraktTokenRefreshFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidCredentials => write!(formatter, "Trakt token refresh rejected (HTTP 400)"),
            Self::Transient(error) => formatter.write_str(error),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraktUserProfile {
    pub username: Option<String>,
    pub slug: Option<String>,
}

pub use crate::trakt_ids::{TraktExternalIds, parse_trakt_content_ids};

/// `TrackingScrobbleAction`, as the Trakt calls name it.
pub type TraktScrobbleAction = TrackingScrobbleAction;

/// A scrobble Trakt took.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraktScrobbleSent {
    pub status: u16,
    /// What Trakt did with it (`TraktScrobbleResultBody.action`): a stop becomes `scrobble` (one
    /// watch) or `pause`.
    pub action: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TraktScrobbleItem {
    Movie {
        title: Option<String>,
        year: Option<i32>,
        ids: TraktExternalIds,
    },
    Episode {
        show_title: Option<String>,
        show_year: Option<i32>,
        show_ids: TraktExternalIds,
        season: i32,
        number: i32,
        episode_title: Option<String>,
    },
}

impl TraktScrobbleItem {
    pub fn item_key(&self) -> String {
        match self {
            Self::Movie { title, year, ids } => format!(
                "movie:{}:{}",
                ids.imdb
                    .as_deref()
                    .map(ToString::to_string)
                    .or_else(|| ids.tmdb.map(|v| v.to_string()))
                    .or_else(|| ids.trakt.map(|v| v.to_string()))
                    .or_else(|| title.clone())
                    .unwrap_or_default(),
                year.unwrap_or(0)
            ),
            Self::Episode {
                show_title,
                show_ids,
                season,
                number,
                ..
            } => format!(
                "episode:{}:{season}:{number}",
                show_ids
                    .imdb
                    .as_deref()
                    .map(ToString::to_string)
                    .or_else(|| show_ids.tmdb.map(|v| v.to_string()))
                    .or_else(|| show_ids.trakt.map(|v| v.to_string()))
                    .or_else(|| show_title.clone())
                    .unwrap_or_default()
            ),
        }
    }

    /// `watchedReceipt` / `pausedReceipt` (`commitStop`): what a stop changed on Trakt, from its
    /// answer's `action`. The playback Trakt stored has no id here until the next sync.
    pub fn stop_receipt(
        &self,
        result_action: Option<&str>,
        progress_percent: f32,
        now_ms: i64,
    ) -> Option<TraktMutationReceipt> {
        let media = |ids: &TraktExternalIds, title: &Option<String>, year: Option<i32>| {
            Some(TraktSyncMedia {
                ids: TraktSyncIds::from(ids.clone()).cleaned()?,
                title: title.clone(),
                year,
                runtime_minutes: None,
            })
        };
        let paused = TraktSyncPlayback {
            id: -now_ms,
            progress: progress_percent,
            paused_at_ms: now_ms,
            ..TraktSyncPlayback::default()
        };
        match (result_action?, self) {
            ("scrobble", Self::Movie { title, year, ids }) => Some(TraktMutationReceipt::HistoryAdded {
                movies: vec![media(ids, title, *year)?],
                shows: Vec::new(),
                watched_at_ms: now_ms,
            }),
            (
                "scrobble",
                Self::Episode {
                    show_title,
                    show_year,
                    show_ids,
                    season,
                    number,
                    ..
                },
            ) => Some(TraktMutationReceipt::HistoryAdded {
                movies: Vec::new(),
                shows: vec![TraktReceiptShow {
                    media: media(show_ids, show_title, *show_year)?,
                    episodes: vec![(*season, *number)],
                }],
                watched_at_ms: now_ms,
            }),
            ("pause", Self::Movie { title, year, ids }) => {
                Some(TraktMutationReceipt::PlaybackPaused(TraktSyncPlayback {
                    movie: Some(media(ids, title, *year)?),
                    ..paused
                }))
            }
            (
                "pause",
                Self::Episode {
                    show_title,
                    show_year,
                    show_ids,
                    season,
                    number,
                    episode_title,
                },
            ) => Some(TraktMutationReceipt::PlaybackPaused(TraktSyncPlayback {
                show: Some(media(show_ids, show_title, *show_year)?),
                episode: Some(TraktSyncPlaybackEpisode {
                    season: *season,
                    number: *number,
                    title: episode_title.clone(),
                    trakt_id: None,
                }),
                ..paused
            })),
            _ => None,
        }
    }

    pub fn to_scrobble_payload(&self, progress_percent: f32) -> Value {
        let progress = progress_percent.clamp(0.0, 100.0);
        match self {
            Self::Movie { title, year, ids } => {
                let mut movie = serde_json::Map::new();
                if let Some(t) = title.as_deref().filter(|s| !s.trim().is_empty()) {
                    movie.insert("title".into(), json!(t));
                }
                if let Some(y) = year {
                    movie.insert("year".into(), json!(y));
                }
                movie.insert("ids".into(), json!(ids));
                json!({
                    "movie": movie,
                    "progress": progress,
                    "app_version": env!("CARGO_PKG_VERSION"),
                })
            }
            Self::Episode {
                show_title,
                show_year,
                show_ids,
                season,
                number,
                episode_title,
            } => {
                let mut show = serde_json::Map::new();
                if let Some(t) = show_title.as_deref().filter(|s| !s.trim().is_empty()) {
                    show.insert("title".into(), json!(t));
                }
                if let Some(y) = show_year {
                    show.insert("year".into(), json!(y));
                }
                show.insert("ids".into(), json!(show_ids));
                let mut episode = serde_json::Map::new();
                episode.insert("season".into(), json!(season));
                episode.insert("number".into(), json!(number));
                if let Some(t) = episode_title.as_deref().filter(|s| !s.trim().is_empty()) {
                    episode.insert("title".into(), json!(t));
                }
                json!({
                    "show": show,
                    "episode": episode,
                    "progress": progress,
                    "app_version": env!("CARGO_PKG_VERSION"),
                })
            }
        }
    }
}

/// `TraktScrobbleRepository.ScrobbleStamp` + `shouldSkip`: deduplicates repeated Trakt
/// scrobbles within 8 s and 1.5% progress, per profile and item. Only Trakt has this rule
/// upstream (Simkl and MDBList send every event).
#[derive(Debug, Clone)]
struct ScrobbleStamp {
    profile_id: i32,
    action: TraktScrobbleAction,
    item_key: String,
    progress: f32,
    timestamp_ms: i64,
}

#[derive(Debug, Default)]
pub struct ScrobbleDeduper {
    /// `lastCompletedPlaybackId`.
    last_completed_playback_id: i64,
    last: Option<ScrobbleStamp>,
}

/// A stop from the bar up of a playback the player identified.
fn completes_playback(action: TraktScrobbleAction, event: &TrackingScrobbleEvent) -> bool {
    action == TraktScrobbleAction::Stop
        && event.progress_percent >= TRACKING_COMPLETION_BAR_PERCENT
        && event.playback_id != 0
}

impl ScrobbleDeduper {
    /// `scrobble`'s gate: a start past the completion bar is no new viewing (Trakt would record the
    /// watch twice, through the start and through the stop that ends it), and one playback completes
    /// once.
    pub fn allows(&self, action: TraktScrobbleAction, event: &TrackingScrobbleEvent) -> bool {
        if action == TraktScrobbleAction::Start && event.progress_percent >= TRACKING_COMPLETION_BAR_PERCENT {
            return false;
        }
        !(completes_playback(action, event) && event.playback_id == self.last_completed_playback_id)
    }

    /// Records the completion of a stop that Trakt took.
    pub fn record_completion(&mut self, action: TraktScrobbleAction, event: &TrackingScrobbleEvent) {
        if completes_playback(action, event) {
            self.last_completed_playback_id = event.playback_id;
        }
    }

    pub fn should_skip(
        &self,
        profile_id: i32,
        action: TraktScrobbleAction,
        item_key: &str,
        progress: f32,
        now_ms: i64,
    ) -> bool {
        let Some(last) = &self.last else {
            return false;
        };
        let is_same_window = now_ms - last.timestamp_ms < MIN_SCROBBLE_INTERVAL_MS;
        let is_same_profile = last.profile_id == profile_id;
        let is_same_action = last.action == action;
        let is_same_item = last.item_key == item_key;
        let is_near_progress = (last.progress - progress).abs() <= SCROBBLE_PROGRESS_WINDOW;
        if action == TraktScrobbleAction::Stop
            && last.action == TraktScrobbleAction::Start
            && is_same_item
            && is_same_profile
        {
            return false;
        }
        is_same_window && is_same_profile && is_same_action && is_same_item && is_near_progress
    }

    /// `lastScrobbleStamp = ScrobbleStamp(...)`: recorded only after a successful send.
    pub fn record(
        &mut self,
        profile_id: i32,
        action: TraktScrobbleAction,
        item_key: String,
        progress: f32,
        timestamp_ms: i64,
    ) {
        self.last = Some(ScrobbleStamp {
            profile_id,
            action,
            item_key,
            progress,
            timestamp_ms,
        });
    }
}

/// Trakt HTTP API client (`https://api.trakt.tv` by default; overridable for mock tests).
#[derive(Debug, Clone)]
pub struct TraktClient {
    base_url: String,
    credentials: TraktCredentials,
    shared_comments_cache: bool,
}

impl TraktClient {
    pub fn new(credentials: TraktCredentials) -> Self {
        Self::with_base_url(TRAKT_BASE_URL, credentials)
    }

    pub fn with_base_url(base_url: impl Into<String>, credentials: TraktCredentials) -> Self {
        Self {
            base_url: base_url.into().trim_end_matches('/').to_string(),
            credentials,
            shared_comments_cache: true,
        }
    }

    /// Keep comments out of the process-wide title cache when consuming them from a revocable
    /// profile session. The caller retains only the results owned by that live session.
    pub fn without_shared_comments_cache(mut self) -> Self {
        self.shared_comments_cache = false;
        self
    }

    fn base_headers(&self, access_token: Option<&str>) -> Vec<(String, String)> {
        let mut headers = vec![
            ("Accept".into(), "application/json".into()),
            ("Content-Type".into(), "application/json".into()),
            ("trakt-api-version".into(), TRAKT_API_VERSION.into()),
            ("trakt-api-key".into(), self.credentials.client_id.clone()),
        ];
        if let Some(token) = access_token.filter(|s| !s.trim().is_empty()) {
            headers.push(("Authorization".into(), format!("Bearer {token}")));
        }
        headers
    }

    /// `httpRequestRaw` with the Trakt headers: status, body and headers, never an error for a
    /// non-2xx status. `path` is relative to the API base URL.
    pub async fn send_raw(
        &self,
        http: &HttpClient,
        access_token: &str,
        method: &str,
        path: &str,
        max_bytes: usize,
    ) -> Result<crate::trakt_progress::TraktRawResponse, String> {
        self.send_raw_body(http, access_token, method, path, "", max_bytes)
            .await
    }

    /// `send_raw` with a JSON body (`httpRequestRaw` with `body`).
    pub async fn send_raw_body(
        &self,
        http: &HttpClient,
        access_token: &str,
        method: &str,
        path: &str,
        body: &str,
        max_bytes: usize,
    ) -> Result<crate::trakt_progress::TraktRawResponse, String> {
        let url = format!("{}{}", self.base_url, path);
        let response = http
            .request_raw(
                method,
                &url,
                &self.base_headers(Some(access_token)),
                body,
                max_bytes,
            )
            .await
            .map_err(|e| e.to_string())?;
        Ok(crate::trakt_progress::TraktRawResponse {
            status: response.status,
            body: response.body,
            headers: response.headers.into_iter().collect(),
        })
    }

    pub async fn request_device_code(&self, http: &HttpClient) -> Result<DeviceCodeResponse, String> {
        let url = format!("{}/oauth/device/code", self.base_url);
        let body = json!({ "client_id": self.credentials.client_id }).to_string();
        let response = http
            .request(
                "POST",
                &url,
                &self.base_headers(None),
                Some(body),
                REQUEST_TIMEOUT,
            )
            .await
            .map_err(|e| e.to_string())?;
        if !(200..300).contains(&response.status) {
            return Err(format!(
                "Trakt device code request failed (HTTP {})",
                response.status
            ));
        }
        serde_json::from_str(&response.body).map_err(|e| e.to_string())
    }

    pub async fn poll_device_token(
        &self,
        http: &HttpClient,
        device_code: &str,
    ) -> Result<DeviceTokenPoll, String> {
        let url = format!("{}/oauth/device/token", self.base_url);
        let body = json!({
            "code": device_code,
            "client_id": self.credentials.client_id,
            "client_secret": self.credentials.client_secret,
        })
        .to_string();
        let response = http
            .request(
                "POST",
                &url,
                &self.base_headers(None),
                Some(body),
                REQUEST_TIMEOUT,
            )
            .await
            .map_err(|e| e.to_string())?;
        if (200..300).contains(&response.status) {
            let token: TokenResponse = serde_json::from_str(&response.body).map_err(|e| e.to_string())?;
            return Ok(DeviceTokenPoll::Authorized(token));
        }
        Ok(match response.status {
            400 => DeviceTokenPoll::Pending,
            410 => DeviceTokenPoll::Expired,
            418 => DeviceTokenPoll::Denied,
            429 => DeviceTokenPoll::SlowDown,
            _ => {
                let error: Option<TraktOAuthErrorResponse> = serde_json::from_str(&response.body).ok();
                let message = error.and_then(|error| {
                    error
                        .error_description
                        .filter(|value| !value.trim().is_empty())
                        .or_else(|| error.error.filter(|value| !value.trim().is_empty()))
                });
                DeviceTokenPoll::Failed(message)
            }
        })
    }

    pub async fn refresh_token(
        &self,
        http: &HttpClient,
        refresh_token: &str,
    ) -> Result<TokenResponse, String> {
        self.refresh_token_outcome(http, refresh_token)
            .await
            .map_err(|error| error.to_string())
    }

    /// Refresh-token request with the upstream body (`redirect_uri` included) and only
    /// `Accept`/`Content-Type` headers (`TraktAuthRepository.kt:657-675, 926-932`), preserving
    /// HTTP 400 as [`TraktTokenRefreshFailure::InvalidCredentials`].
    pub async fn refresh_token_outcome(
        &self,
        http: &HttpClient,
        refresh_token: &str,
    ) -> Result<TokenResponse, TraktTokenRefreshFailure> {
        let url = format!("{}/oauth/token", self.base_url);
        let body = json!({
            "refresh_token": refresh_token,
            "client_id": self.credentials.client_id,
            "client_secret": self.credentials.client_secret,
            "redirect_uri": TRAKT_REDIRECT_URI,
            "grant_type": "refresh_token",
        })
        .to_string();
        let headers = vec![
            ("Accept".to_string(), "application/json".to_string()),
            ("Content-Type".to_string(), "application/json".to_string()),
        ];
        let response = http
            .request("POST", &url, &headers, Some(body), REQUEST_TIMEOUT)
            .await
            .map_err(|e| TraktTokenRefreshFailure::Transient(e.to_string()))?;
        if response.status == 400 {
            return Err(TraktTokenRefreshFailure::InvalidCredentials);
        }
        if !(200..300).contains(&response.status) {
            return Err(TraktTokenRefreshFailure::Transient(format!(
                "Trakt token refresh failed (HTTP {})",
                response.status
            )));
        }
        serde_json::from_str(&response.body).map_err(|e| TraktTokenRefreshFailure::Transient(e.to_string()))
    }

    pub async fn revoke_token(&self, http: &HttpClient, access_token: &str) -> Result<(), String> {
        let url = format!("{}/oauth/revoke", self.base_url);
        let body = json!({
            "token": access_token,
            "client_id": self.credentials.client_id,
            "client_secret": self.credentials.client_secret,
        })
        .to_string();
        let _ = http
            .request(
                "POST",
                &url,
                &self.base_headers(None),
                Some(body),
                REQUEST_TIMEOUT,
            )
            .await
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub async fn fetch_user_profile(
        &self,
        http: &HttpClient,
        access_token: &str,
    ) -> Result<TraktUserProfile, String> {
        let url = format!("{}/users/settings", self.base_url);
        let response = http
            .request(
                "GET",
                &url,
                &self.base_headers(Some(access_token)),
                None,
                REQUEST_TIMEOUT,
            )
            .await
            .map_err(|e| e.to_string())?;
        if !(200..300).contains(&response.status) {
            return Err(format!("Trakt user settings failed (HTTP {})", response.status));
        }
        let value: Value = serde_json::from_str(&response.body).map_err(|e| e.to_string())?;
        let user = value.get("user");
        let username = user
            .and_then(|u| u.get("username"))
            .and_then(Value::as_str)
            .map(ToString::to_string);
        let slug = user
            .and_then(|u| u.get("ids"))
            .and_then(|ids| ids.get("slug"))
            .and_then(Value::as_str)
            .map(ToString::to_string);
        Ok(TraktUserProfile { username, slug })
    }

    /// One attempt for durable outbox callers who re-check account and consent before
    /// retrying later. Keep the provider's 409-as-acknowledgement semantics.
    pub async fn send_scrobble_once(
        &self,
        http: &HttpClient,
        access_token: &str,
        action: TraktScrobbleAction,
        item: &TraktScrobbleItem,
        progress_percent: f32,
    ) -> Result<u16, String> {
        let response = http
            .request(
                "POST",
                &format!("{}/scrobble/{}", self.base_url, action.wire_value()),
                &self.base_headers(Some(access_token)),
                Some(item.to_scrobble_payload(progress_percent).to_string()),
                REQUEST_TIMEOUT,
            )
            .await
            .map_err(|error| error.to_string())?;
        if (200..300).contains(&response.status) || response.status == 409 {
            Ok(response.status)
        } else {
            Err(format!("Trakt scrobble returned HTTP {}", response.status))
        }
    }

    pub async fn send_scrobble(
        &self,
        http: &HttpClient,
        access_token: &str,
        action: TraktScrobbleAction,
        item: &TraktScrobbleItem,
        progress_percent: f32,
    ) -> Result<TraktScrobbleSent, String> {
        let url = format!("{}/scrobble/{}", self.base_url, action.wire_value());
        let body = item.to_scrobble_payload(progress_percent).to_string();
        // `TraktScrobbleRepository.sendScrobble`: stops are retried twice; transport failures
        // wait `retryDelayMs * attempt`, 5xx responses wait 5 s on 502-504 and the same backoff
        // otherwise; 2xx and 409 count as sent.
        let attempts = if action == TraktScrobbleAction::Stop {
            MAX_STOP_RETRIES + 1
        } else {
            1
        };
        let mut last_error = String::new();
        for attempt in 1..=attempts {
            let response = match http
                .request(
                    "POST",
                    &url,
                    &self.base_headers(Some(access_token)),
                    Some(body.clone()),
                    REQUEST_TIMEOUT,
                )
                .await
            {
                Ok(response) => response,
                Err(error) => {
                    last_error = error.to_string();
                    if attempt < attempts {
                        tokio::time::sleep(Duration::from_millis(STOP_RETRY_DELAY_MS * u64::from(attempt)))
                            .await;
                        continue;
                    }
                    return Err(last_error);
                }
            };
            if (200..300).contains(&response.status) || response.status == 409 {
                let action = serde_json::from_str::<Value>(&response.body)
                    .ok()
                    .and_then(|body| Some(body.get("action")?.as_str()?.to_owned()));
                return Ok(TraktScrobbleSent {
                    status: response.status,
                    action,
                });
            }
            if (500..600).contains(&response.status) && attempt < attempts {
                let delay = if (502..=504).contains(&response.status) {
                    SERVER_OVERLOADED_RETRY_DELAY_MS
                } else {
                    STOP_RETRY_DELAY_MS * u64::from(attempt)
                };
                tokio::time::sleep(Duration::from_millis(delay)).await;
                continue;
            }
            return Err(format!(
                "Trakt scrobble {} failed (HTTP {})",
                action.wire_value(),
                response.status
            ));
        }
        Err(last_error)
    }

    /// Port of `TraktCommentsRepository.getCommentsPage`: loads sorted comments for a movie
    /// or show, resolving `tmdb:` IDs through `/search/tmdb/{id}` when no IMDb ID is present.
    /// Pages stay cached for 10 minutes per title; `force_refresh` (Retry) drops the title's
    /// cache first.
    pub async fn fetch_comments_page(
        &self,
        http: &HttpClient,
        access_token: &str,
        kind: &str,
        content_id: &str,
        page: u32,
        force_refresh: bool,
    ) -> Result<TraktCommentsPage, String> {
        let page = page.max(1);
        let (endpoint, search_type) = match kind.trim().to_ascii_lowercase().as_str() {
            "movie" => ("movies", "movie"),
            "series" | "show" | "tv" => ("shows", "show"),
            _ => return Ok(TraktCommentsPage::empty(page)),
        };
        let path_id = match resolve_comments_path_id(content_id) {
            Some(id) => id,
            None => match resolve_tmdb_candidate(content_id) {
                Some(tmdb_id) => {
                    let search_url = format!("{}/search/tmdb/{tmdb_id}?type={search_type}", self.base_url);
                    let resp = http
                        .request(
                            "GET",
                            &search_url,
                            &self.base_headers(Some(access_token)),
                            None,
                            REQUEST_TIMEOUT,
                        )
                        .await
                        .map_err(|e| e.to_string())?;
                    if !(200..300).contains(&resp.status) {
                        return Ok(TraktCommentsPage::empty(page));
                    }
                    let results: Vec<Value> = serde_json::from_str(&resp.body).unwrap_or_default();
                    let found = results.into_iter().find_map(|entry| {
                        let t = entry.get("type")?.as_str()?;
                        if !t.eq_ignore_ascii_case(search_type) {
                            return None;
                        }
                        let ids = entry.get(search_type)?.get("ids")?;
                        ids.get("imdb")
                            .and_then(Value::as_str)
                            .filter(|s| !s.trim().is_empty())
                            .map(ToString::to_string)
                            .or_else(|| ids.get("trakt").and_then(Value::as_i64).map(|v| v.to_string()))
                            .or_else(|| {
                                ids.get("slug")
                                    .and_then(Value::as_str)
                                    .filter(|s| !s.trim().is_empty())
                                    .map(ToString::to_string)
                            })
                    });
                    match found {
                        Some(id) => id,
                        None => return Ok(TraktCommentsPage::empty(page)),
                    }
                }
                None => return Ok(TraktCommentsPage::empty(page)),
            },
        };

        // The uncached, profile-scoped consumer accepts only canonical provider path segments.
        // This also validates IDs returned by the provider's TMDB lookup before sending another
        // authenticated request, without changing the existing Tauri cache contract.
        if !self.shared_comments_cache
            && !(path_id.bytes().all(|b| b.is_ascii_digit())
                || path_id
                    .strip_prefix("tt")
                    .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())))
        {
            return Ok(TraktCommentsPage::empty(page));
        }

        // `"${target.type.apiValue}|${target.pathId}"` (`TraktCommentsRepository.kt:44-66`).
        let cache_key = format!("{search_type}|{path_id}");
        if self.shared_comments_cache && force_refresh {
            comments_cache().remove(&cache_key);
        } else if self.shared_comments_cache
            && let Some(cached) = comments_cache().get(&cache_key)
            && cached.updated_at.elapsed() <= COMMENTS_CACHE_TTL
            && let Some(items) = cached.pages.get(&page)
        {
            return Ok(TraktCommentsPage {
                items: items.clone(),
                current_page: page,
                page_count: cached.page_count,
                item_count: cached.item_count,
            });
        }

        let url = format!(
            "{}/{endpoint}/{path_id}/comments/likes?page={page}&limit=100",
            self.base_url
        );
        let response = http
            .request(
                "GET",
                &url,
                &self.base_headers(Some(access_token)),
                None,
                REQUEST_TIMEOUT,
            )
            .await
            .map_err(|e| e.to_string())?;
        if response.status == 404 {
            return Ok(TraktCommentsPage::empty(page));
        }
        if !(200..300).contains(&response.status) {
            // `details_comments_trakt_load_failed_with_code`, as a `ui_text` marker.
            return Err(nuvio_core::ui_text::marker_with(
                "details_comments_trakt_load_failed_with_code",
                &[&response.status.to_string()],
            ));
        }
        let dtos: Vec<TraktCommentDto> = serde_json::from_str(&response.body).map_err(|e| e.to_string())?;
        // `X-Pagination-Page-Count` / `X-Pagination-Item-Count`, else this page and the raw
        // count (`TraktCommentsRepository.kt:96-101`).
        let header = |name: &str| {
            response
                .headers
                .iter()
                .find(|(key, _)| key.eq_ignore_ascii_case(name))
                .map(|(_, value)| value.as_str())
        };
        let page_count = header("x-pagination-page-count")
            .and_then(|value| value.parse::<u32>().ok())
            .unwrap_or(page);
        let item_count = header("x-pagination-item-count")
            .and_then(|value| value.parse::<usize>().ok())
            .unwrap_or(dtos.len());
        let items: Vec<TraktCommentReview> = dtos
            .into_iter()
            .filter(|dto| dto.comment.as_deref().is_some_and(|s| !s.trim().is_empty()))
            .map(TraktCommentDto::into_review)
            .collect();
        if self.shared_comments_cache {
            let mut cache = comments_cache();
            let mut pages = cache
                .remove(&cache_key)
                .map(|cached| cached.pages)
                .unwrap_or_default();
            pages.insert(page, items.clone());
            cache.insert(
                cache_key,
                CachedComments {
                    pages,
                    page_count,
                    item_count,
                    updated_at: Instant::now(),
                },
            );
        }
        Ok(TraktCommentsPage {
            items,
            current_page: page,
            page_count,
            item_count,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TraktCommentReview {
    pub id: i64,
    pub author_display_name: String,
    pub author_username: Option<String>,
    pub comment: String,
    pub spoiler: bool,
    pub contains_inline_spoilers: bool,
    pub has_spoiler_content: bool,
    pub review: bool,
    pub likes: i32,
    pub rating: Option<i32>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
}

/// `COMMENTS_CACHE_TTL_MS`.
const COMMENTS_CACHE_TTL: Duration = Duration::from_secs(10 * 60);

/// `TraktCommentsRepository.TimedCache`: the pages loaded for one title.
struct CachedComments {
    pages: HashMap<u32, Vec<TraktCommentReview>>,
    page_count: u32,
    item_count: usize,
    updated_at: Instant,
}

/// The process-wide cache of `TraktCommentsRepository` (an `object`), by type and path id.
static COMMENTS_CACHE: LazyLock<Mutex<HashMap<String, CachedComments>>> = LazyLock::new(Default::default);

fn comments_cache() -> std::sync::MutexGuard<'static, HashMap<String, CachedComments>> {
    COMMENTS_CACHE.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TraktCommentsPage {
    pub items: Vec<TraktCommentReview>,
    pub current_page: u32,
    pub page_count: u32,
    pub item_count: usize,
}

impl TraktCommentsPage {
    pub fn empty(page: u32) -> Self {
        Self {
            items: Vec::new(),
            current_page: page,
            page_count: 0,
            item_count: 0,
        }
    }
}

#[derive(Debug, Deserialize)]
struct TraktCommentDto {
    #[serde(default)]
    id: i64,
    comment: Option<String>,
    spoiler: Option<bool>,
    review: Option<bool>,
    likes: Option<i32>,
    created_at: Option<String>,
    updated_at: Option<String>,
    user_stats: Option<TraktCommentUserStatsDto>,
    user: Option<TraktCommentUserDto>,
}

#[derive(Debug, Deserialize)]
struct TraktCommentUserDto {
    username: Option<String>,
    name: Option<String>,
}

#[derive(Debug, Deserialize)]
struct TraktCommentUserStatsDto {
    rating: Option<i32>,
}

impl TraktCommentDto {
    fn into_review(self) -> TraktCommentReview {
        let raw = self.comment.unwrap_or_default();
        let contains_inline_spoilers = contains_inline_spoiler_tag(&raw);
        let spoiler = self.spoiler.unwrap_or(false);
        let author_username = self
            .user
            .as_ref()
            .and_then(|u| u.username.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        let author_display_name = self
            .user
            .as_ref()
            .and_then(|u| u.name.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .or_else(|| author_username.clone())
            // `trakt_user_fallback`, as a `ui_text` marker.
            .unwrap_or_else(|| nuvio_core::ui_text::marker("trakt_user_fallback"));
        TraktCommentReview {
            id: self.id,
            author_display_name,
            author_username,
            comment: strip_inline_spoiler_markup(&raw),
            spoiler,
            contains_inline_spoilers,
            has_spoiler_content: spoiler || contains_inline_spoilers,
            review: self.review.unwrap_or(false),
            likes: self.likes.unwrap_or(0),
            rating: self.user_stats.and_then(|s| s.rating),
            created_at: self.created_at,
            updated_at: self.updated_at,
        }
    }
}

fn resolve_comments_path_id(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.starts_with("tt") && trimmed.len() >= 7 {
        return Some(trimmed.to_string());
    }
    for part in trimmed.split(':') {
        let p = part.trim();
        if p.starts_with("tt") && p.len() >= 7 {
            return Some(p.to_string());
        }
    }
    None
}

fn resolve_tmdb_candidate(raw: &str) -> Option<i64> {
    for part in raw.trim().split(':') {
        let p = part.trim();
        if !p.starts_with("tt") && !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()) {
            return p.parse::<i64>().ok();
        }
    }
    None
}

fn contains_inline_spoiler_tag(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    if let Some(start) = lower.find("[spoiler]") {
        lower[start + 9..].contains("[/spoiler]")
    } else {
        false
    }
}

fn strip_inline_spoiler_markup(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let lower = text.to_ascii_lowercase();
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if lower[i..].starts_with("[spoiler]") {
            i += 9;
        } else if lower[i..].starts_with("[/spoiler]") {
            i += 10;
        } else {
            let ch = text[i..].chars().next().unwrap();
            result.push(ch);
            i += ch.len_utf8();
        }
    }
    result.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    async fn start_mock_server<F>(handler: F) -> String
    where
        F: Fn(&str, &str) -> (u16, String) + Send + Sync + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handler = Arc::new(handler);
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let handler = Arc::clone(&handler);
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 8192];
                    let n = socket.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first_line = req.lines().next().unwrap_or("");
                    let path = first_line.split_whitespace().nth(1).unwrap_or("/");
                    let body = req.split("\r\n\r\n").nth(1).unwrap_or("");
                    let (status, resp_body) = handler(path, body);
                    let resp = format!(
                        "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp_body}",
                        resp_body.len()
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                });
            }
        });
        format!("http://127.0.0.1:{}", addr.port())
    }

    #[test]
    fn parses_content_ids_and_deduplicates_scrobbles() {
        assert_eq!(
            parse_trakt_content_ids("tt0816692:1:2").imdb.as_deref(),
            Some("tt0816692")
        );
        assert_eq!(parse_trakt_content_ids("tmdb:157336").tmdb, Some(157336));
        assert_eq!(parse_trakt_content_ids("trakt:42").trakt, Some(42));
        assert!(!parse_trakt_content_ids("custom-id").has_any());

        let mut deduper = ScrobbleDeduper::default();
        assert!(!deduper.should_skip(1, TraktScrobbleAction::Start, "movie:tt1:0", 10.0, 1_000));
        deduper.record(1, TraktScrobbleAction::Start, "movie:tt1:0".into(), 10.0, 1_000);
        assert!(deduper.should_skip(1, TraktScrobbleAction::Start, "movie:tt1:0", 11.0, 5_000));
        assert!(!deduper.should_skip(1, TraktScrobbleAction::Start, "movie:tt1:0", 15.0, 5_000));
        assert!(!deduper.should_skip(1, TraktScrobbleAction::Stop, "movie:tt1:0", 11.0, 5_000));
        // `shouldSkip`: the stamp is per profile.
        assert!(!deduper.should_skip(2, TraktScrobbleAction::Start, "movie:tt1:0", 11.0, 5_000));
        // A stop right after a start on the same item and profile is never skipped.
        deduper.record(1, TraktScrobbleAction::Start, "movie:tt1:0".into(), 10.0, 1_000);
        assert!(!deduper.should_skip(1, TraktScrobbleAction::Stop, "movie:tt1:0", 10.0, 2_000));
    }

    #[test]
    fn a_start_past_the_bar_and_a_second_completion_of_one_playback_are_not_sent() {
        let event = |progress_percent, playback_id| TrackingScrobbleEvent {
            playback_id,
            ..TrackingScrobbleEvent::new(
                crate::tracking_media::build_tracking_media_reference(
                    "movie", "tt1", None, None, None, None, None, None,
                ),
                progress_percent,
            )
        };
        let mut deduper = ScrobbleDeduper::default();
        assert!(deduper.allows(TraktScrobbleAction::Start, &event(79.9, 5)));
        assert!(!deduper.allows(TraktScrobbleAction::Start, &event(80.0, 5)));

        assert!(deduper.allows(TraktScrobbleAction::Stop, &event(96.0, 5)));
        // Not sent (Trakt was unreachable): the next stop still goes out.
        assert!(deduper.allows(TraktScrobbleAction::Stop, &event(96.0, 5)));
        deduper.record_completion(TraktScrobbleAction::Stop, &event(96.0, 5));
        assert!(!deduper.allows(TraktScrobbleAction::Stop, &event(100.0, 5)));
        assert!(deduper.allows(TraktScrobbleAction::Stop, &event(100.0, 6)));
        // A stop under the bar is only a position, and an unknown playback is never collapsed.
        assert!(deduper.allows(TraktScrobbleAction::Stop, &event(40.0, 5)));
        assert!(deduper.allows(TraktScrobbleAction::Stop, &event(100.0, 0)));
        deduper.record_completion(TraktScrobbleAction::Stop, &event(40.0, 6));
        assert!(deduper.allows(TraktScrobbleAction::Stop, &event(100.0, 6)));
    }

    #[tokio::test]
    async fn refresh_token_request_and_400_outcome_match_upstream() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = Vec::new();
            let mut tmp = [0u8; 4096];
            loop {
                let n = socket.read(&mut tmp).await.unwrap();
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&tmp[..n]);
                if let Some(marker) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&buf[..marker]);
                    let content_length = head
                        .lines()
                        .find_map(|line| {
                            line.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .and_then(|value| value.trim().parse::<usize>().ok())
                        })
                        .unwrap_or(0);
                    if buf.len() >= marker + 4 + content_length {
                        break;
                    }
                }
            }
            let request = String::from_utf8_lossy(&buf).to_string();
            let head = request.split("\r\n\r\n").next().unwrap_or("");
            let mut lines = head.lines();
            assert!(lines.next().unwrap_or("").starts_with("POST /oauth/token "));
            let header_names: Vec<String> = lines
                .filter_map(|line| {
                    line.split_once(':')
                        .map(|(name, _)| name.trim().to_ascii_lowercase())
                })
                .collect();
            assert!(header_names.contains(&"accept".to_string()));
            assert!(header_names.contains(&"content-type".to_string()));
            assert!(!header_names.iter().any(|name| name.starts_with("trakt-api-")));
            let body: Value = serde_json::from_str(request.split("\r\n\r\n").nth(1).unwrap_or("")).unwrap();
            let mut keys: Vec<&str> = body.as_object().unwrap().keys().map(String::as_str).collect();
            keys.sort_unstable();
            assert_eq!(
                keys,
                vec![
                    "client_id",
                    "client_secret",
                    "grant_type",
                    "redirect_uri",
                    "refresh_token"
                ]
            );
            assert_eq!(body["redirect_uri"], TRAKT_REDIRECT_URI);
            let reply = r#"{"access_token":"acc","refresh_token":"ref","token_type":"bearer","expires_in":7776000,"created_at":1765900000}"#;
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                reply.len()
            );
            socket.write_all(response.as_bytes()).await.unwrap();
        });
        let http = HttpClient::new(Default::default()).unwrap();
        let client = TraktClient::with_base_url(
            format!("http://127.0.0.1:{}", addr.port()),
            TraktCredentials {
                client_id: "client-id-placeholder".into(),
                client_secret: "client-secret-placeholder".into(),
            },
        );
        let refreshed = client.refresh_token(&http, "refresh-placeholder").await.unwrap();
        assert_eq!(refreshed.access_token, "acc");
        server.await.unwrap();

        let rejected = start_mock_server(|path, _| match path {
            "/oauth/token" => (400, "{}".into()),
            _ => (404, "{}".into()),
        })
        .await;
        let client = TraktClient::with_base_url(
            rejected,
            TraktCredentials {
                client_id: "client-id-placeholder".into(),
                client_secret: "client-secret-placeholder".into(),
            },
        );
        assert_eq!(
            client.refresh_token_outcome(&http, "refresh-placeholder").await,
            Err(TraktTokenRefreshFailure::InvalidCredentials)
        );
    }

    #[test]
    fn trakt_scrobble_body_includes_app_version() {
        let movie = TraktScrobbleItem::Movie {
            title: Some("Example Movie".into()),
            year: None,
            ids: TraktExternalIds {
                imdb: Some("tt0000001".into()),
                ..TraktExternalIds::default()
            },
        };
        let body = movie.to_scrobble_payload(42.5);
        assert_eq!(body["app_version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(
            body,
            json!({
                "movie": {"title": "Example Movie", "ids": {"imdb": "tt0000001"}},
                "progress": 42.5,
                "app_version": env!("CARGO_PKG_VERSION"),
            })
        );
        let episode = TraktScrobbleItem::Episode {
            show_title: Some("Example Show".into()),
            show_year: None,
            show_ids: TraktExternalIds {
                tmdb: Some(1399),
                ..TraktExternalIds::default()
            },
            season: 2,
            number: 3,
            episode_title: Some("Pilot".into()),
        };
        let body = episode.to_scrobble_payload(120.0);
        assert_eq!(body["app_version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(
            body["episode"],
            json!({"title": "Pilot", "season": 2, "number": 3})
        );
    }

    #[tokio::test]
    async fn device_oauth_and_scrobble_work_against_mock_http() {
        let polls = Arc::new(AtomicUsize::new(0));
        let polls_clone = Arc::clone(&polls);
        let base = start_mock_server(move |path, _body| match path {
            "/oauth/device/code" => (
                200,
                r#"{"device_code":"dev-1","user_code":"ABCD-1234","verification_url":"https://trakt.tv/activate","expires_in":600,"interval":5}"#.into(),
            ),
            "/oauth/device/token" => {
                let n = polls_clone.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    (400, "{}".into())
                } else {
                    (
                        200,
                        r#"{"access_token":"acc-1","refresh_token":"ref-1","token_type":"bearer","expires_in":7776000,"created_at":1700000000}"#.into(),
                    )
                }
            }
            "/users/settings" => (
                200,
                r#"{"user":{"username":"alice","ids":{"slug":"alice-slug"}}}"#.into(),
            ),
            "/scrobble/start" | "/scrobble/stop" => (201, r#"{"id":1}"#.into()),
            _ => (404, "{}".into()),
        })
        .await;

        let http = HttpClient::new(Default::default()).unwrap();
        let client = TraktClient::with_base_url(
            base,
            TraktCredentials {
                client_id: "cid".into(),
                client_secret: "csec".into(),
            },
        );
        let code = client.request_device_code(&http).await.unwrap();
        assert_eq!(code.user_code, "ABCD-1234");
        assert_eq!(
            client.poll_device_token(&http, &code.device_code).await.unwrap(),
            DeviceTokenPoll::Pending
        );
        let DeviceTokenPoll::Authorized(token) =
            client.poll_device_token(&http, &code.device_code).await.unwrap()
        else {
            panic!("expected authorized");
        };
        assert_eq!(token.access_token, "acc-1");
        let profile = client
            .fetch_user_profile(&http, &token.access_token)
            .await
            .unwrap();
        assert_eq!(profile.username.as_deref(), Some("alice"));
        let item = TraktScrobbleItem::Movie {
            title: Some("Film".into()),
            year: Some(2024),
            ids: parse_trakt_content_ids("tt0816692"),
        };
        let sent = client
            .send_scrobble(
                &http,
                &token.access_token,
                TraktScrobbleAction::Start,
                &item,
                12.5,
            )
            .await
            .unwrap();
        assert_eq!(sent.status, 201);
    }

    /// TRR-04: only `device_code` and `user_code` are required; `verification_url`,
    /// `expires_in` and `interval` are optional with upstream defaults
    /// (`TraktAuthRepository.kt:296-323, 902-910`).
    #[test]
    fn device_code_without_optional_fields_uses_upstream_defaults() {
        let body = r#"{"device_code":"device-a","user_code":"ABCD-1234","verification_uri":"https://trakt.tv/activate"}"#;
        let parsed: DeviceCodeResponse = serde_json::from_str(body).unwrap();
        assert_eq!(parsed.verification_url_or_default(), "https://trakt.tv/activate");
        assert_eq!(parsed.expires_in_seconds(), 600);
        assert_eq!(parsed.interval_seconds(), 5);

        let minimal: DeviceCodeResponse =
            serde_json::from_str(r#"{"device_code":"d","user_code":"U"}"#).unwrap();
        assert_eq!(minimal.verification_url_or_default(), TRAKT_DEVICE_ACTIVATE_URL);
        assert_eq!(minimal.expires_in_seconds(), 600);
        assert_eq!(minimal.interval_seconds(), 5);

        let complete: DeviceCodeResponse = serde_json::from_str(
            r#"{"device_code":"device-a","user_code":"ABCD-1234","verification_url":"https://trakt.tv/activate","verification_uri":"https://other.invalid","expires_in":600,"interval":5}"#,
        )
        .unwrap();
        assert_eq!(
            complete.verification_url_or_default(),
            "https://trakt.tv/activate"
        );
        assert_eq!(complete.expires_in_seconds(), 600);
        assert_eq!(complete.interval_seconds(), 5);

        let clamped: DeviceCodeResponse =
            serde_json::from_str(r#"{"device_code":"d","user_code":"U","expires_in":0,"interval":0}"#)
                .unwrap();
        assert_eq!(clamped.expires_in_seconds(), 1);
        assert_eq!(clamped.interval_seconds(), 1);
    }

    /// TRR-04: `redeemDeviceAuthorization` maps 400 -> Pending, 410 -> Expired, 418 -> Denied,
    /// 429 -> SlowDown and every other status -> Failed with the body's error description or
    /// code (`TraktAuthRepository.kt:468-479`).
    #[tokio::test]
    async fn device_token_poll_maps_statuses_like_upstream() {
        let base = start_mock_server(|_path, body| {
            if body.contains("\"code\":\"ok\"") {
                return (
                    200,
                    r#"{"access_token":"acc","refresh_token":"ref","token_type":"bearer","expires_in":600,"created_at":1700000000}"#.into(),
                );
            }
            let status = if body.contains("\"code\":\"pending\"") {
                400
            } else if body.contains("\"code\":\"expired\"") {
                410
            } else if body.contains("\"code\":\"denied\"") {
                418
            } else if body.contains("\"code\":\"slow\"") {
                429
            } else if body.contains("\"code\":\"notfound\"") {
                404
            } else if body.contains("\"code\":\"conflict\"") {
                409
            } else if body.contains("\"code\":\"server\"") {
                500
            } else {
                502
            };
            let response = match status {
                404 => r#"{"error":"not_found","error_description":"No such device"}"#,
                409 => r#"{"error":"conflict"}"#,
                500 => r#"{"error_description":"  ","error":"server_error"}"#,
                _ => "not json",
            };
            (status, response.into())
        })
        .await;
        let http = HttpClient::new(nuvio_net::NetConfig::default()).unwrap();
        let client = TraktClient::with_base_url(
            base,
            TraktCredentials {
                client_id: "client-id-placeholder".into(),
                client_secret: "client-secret-placeholder".into(),
            },
        );
        assert_eq!(
            client.poll_device_token(&http, "pending").await.unwrap(),
            DeviceTokenPoll::Pending
        );
        assert_eq!(
            client.poll_device_token(&http, "expired").await.unwrap(),
            DeviceTokenPoll::Expired
        );
        assert_eq!(
            client.poll_device_token(&http, "denied").await.unwrap(),
            DeviceTokenPoll::Denied
        );
        assert_eq!(
            client.poll_device_token(&http, "slow").await.unwrap(),
            DeviceTokenPoll::SlowDown
        );
        assert_eq!(
            client.poll_device_token(&http, "notfound").await.unwrap(),
            DeviceTokenPoll::Failed(Some("No such device".into()))
        );
        assert_eq!(
            client.poll_device_token(&http, "conflict").await.unwrap(),
            DeviceTokenPoll::Failed(Some("conflict".into()))
        );
        assert_eq!(
            client.poll_device_token(&http, "server").await.unwrap(),
            DeviceTokenPoll::Failed(Some("server_error".into()))
        );
        assert_eq!(
            client.poll_device_token(&http, "empty").await.unwrap(),
            DeviceTokenPoll::Failed(None)
        );
        assert!(matches!(
            client.poll_device_token(&http, "ok").await.unwrap(),
            DeviceTokenPoll::Authorized(_)
        ));
    }

    #[tokio::test]
    async fn stop_scrobble_retries_twice_on_server_errors_and_start_does_not() {
        let stops = Arc::new(AtomicUsize::new(0));
        let starts = Arc::new(AtomicUsize::new(0));
        let stops_clone = Arc::clone(&stops);
        let starts_clone = Arc::clone(&starts);
        let base = start_mock_server(move |path, _body| match path {
            "/scrobble/stop" => {
                let n = stops_clone.fetch_add(1, Ordering::SeqCst);
                if n < 2 {
                    (500, "{}".into())
                } else {
                    (201, r#"{"id":1,"action":"pause","progress":50}"#.into())
                }
            }
            "/scrobble/start" => {
                starts_clone.fetch_add(1, Ordering::SeqCst);
                (500, "{}".into())
            }
            _ => (404, "{}".into()),
        })
        .await;
        let http = HttpClient::new(Default::default()).unwrap();
        let client = TraktClient::with_base_url(
            base,
            TraktCredentials {
                client_id: "cid".into(),
                client_secret: "csec".into(),
            },
        );
        let item = TraktScrobbleItem::Movie {
            title: Some("Film".into()),
            year: None,
            ids: parse_trakt_content_ids("tt0816692"),
        };
        let sent = client
            .send_scrobble(&http, "tok", TraktScrobbleAction::Stop, &item, 50.0)
            .await
            .unwrap();
        assert_eq!((sent.status, sent.action.as_deref()), (201, Some("pause")));
        assert_eq!(stops.load(Ordering::SeqCst), 3);
        assert!(
            client
                .send_scrobble(&http, "tok", TraktScrobbleAction::Start, &item, 50.0)
                .await
                .is_err()
        );
        assert_eq!(starts.load(Ordering::SeqCst), 1);
    }

    /// `commitStop`: a stop Trakt counted adds one watch, one it kept as a pause replaces the
    /// playback, anything else (a 409, an unreadable answer) leaves it to the sync.
    #[test]
    fn a_stop_is_applied_as_trakt_answered_it() {
        let now = 1_796_810_400_000;
        let movie = TraktScrobbleItem::Movie {
            title: Some("Film".into()),
            year: Some(2014),
            ids: parse_trakt_content_ids("tt0816692"),
        };
        let episode = TraktScrobbleItem::Episode {
            show_title: Some("Show".into()),
            show_year: None,
            show_ids: parse_trakt_content_ids("tmdb:42"),
            season: 2,
            number: 5,
            episode_title: Some("Fifth".into()),
        };
        let Some(TraktMutationReceipt::HistoryAdded {
            movies,
            shows,
            watched_at_ms,
        }) = movie.stop_receipt(Some("scrobble"), 95.0, now)
        else {
            panic!("a watch");
        };
        assert_eq!(movies[0].ids.imdb.as_deref(), Some("tt0816692"));
        assert_eq!((movies[0].year, shows.len(), watched_at_ms), (Some(2014), 0, now));
        let Some(TraktMutationReceipt::HistoryAdded { shows, .. }) =
            episode.stop_receipt(Some("scrobble"), 95.0, now)
        else {
            panic!("a watch");
        };
        assert_eq!(shows[0].media.ids.tmdb, Some(42));
        assert_eq!(shows[0].episodes, [(2, 5)]);
        let Some(TraktMutationReceipt::PlaybackPaused(paused)) =
            episode.stop_receipt(Some("pause"), 40.0, now)
        else {
            panic!("a pause");
        };
        assert_eq!(
            (paused.id, paused.progress, paused.paused_at_ms),
            (-now, 40.0, now)
        );
        assert_eq!(paused.episode.unwrap().number, 5);
        assert_eq!(movie.stop_receipt(None, 40.0, now), None);
        assert_eq!(movie.stop_receipt(Some("start"), 40.0, now), None);
        let unknown = TraktScrobbleItem::Movie {
            title: Some("Film".into()),
            year: None,
            ids: TraktExternalIds::default(),
        };
        assert_eq!(unknown.stop_receipt(Some("scrobble"), 95.0, now), None);
    }

    #[tokio::test]
    async fn fetches_comments_and_strips_inline_spoiler_tags() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 4096];
            let n = socket.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..n]);
            assert!(req.starts_with("GET /movies/tt0816692/comments/likes?page=1&limit=100 "));
            let body = r#"[
                {"id":1,"comment":"Great [spoiler]ending twist[/spoiler]!","spoiler":false,"review":true,"likes":15,"user_stats":{"rating":9},"user":{"username":"bob","name":"Bob"}},
                {"id":2,"comment":"   ","spoiler":false}
            ]"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            socket.write_all(resp.as_bytes()).await.unwrap();
        });

        let http = HttpClient::new(nuvio_net::NetConfig::default()).unwrap();
        let client = TraktClient::with_base_url(
            format!("http://{addr}"),
            TraktCredentials {
                client_id: "cid".into(),
                client_secret: "sec".into(),
            },
        );
        let page = client
            .fetch_comments_page(&http, "tok-1", "movie", "tt0816692", 1, false)
            .await
            .unwrap();
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].author_display_name, "Bob");
        assert_eq!(page.items[0].comment, "Great ending twist!");
        assert!(page.items[0].contains_inline_spoilers);
        assert!(page.items[0].has_spoiler_content);
        assert_eq!(page.items[0].rating, Some(9));
        server.await.unwrap();
    }

    /// Serves `body` with `headers` and counts the requests.
    async fn start_comments_server(
        headers: Vec<(String, String)>,
        body: String,
    ) -> (String, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let count = Arc::new(AtomicUsize::new(0));
        let served = Arc::clone(&count);
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut buf = vec![0u8; 4096];
                let _ = socket.read(&mut buf).await;
                served.fetch_add(1, Ordering::SeqCst);
                let extra: String = headers.iter().map(|(k, v)| format!("{k}: {v}\r\n")).collect();
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(resp.as_bytes()).await;
            }
        });
        (format!("http://{addr}"), count)
    }

    fn comments_client(base: String) -> TraktClient {
        TraktClient::with_base_url(
            base,
            TraktCredentials {
                client_id: "cid".into(),
                client_secret: "sec".into(),
            },
        )
    }

    /// RDC-01: the page count and item count come from `X-Pagination-Page-Count` /
    /// `X-Pagination-Item-Count` (`TraktCommentsRepository.kt:96-101`).
    #[tokio::test]
    async fn comments_pages_follow_the_shared_vector() {
        let vector: Value =
            serde_json::from_str(include_str!("../../../tools/trakt-comments-page-vector.json")).unwrap();
        let http = HttpClient::new(nuvio_net::NetConfig::default()).unwrap();
        for case in vector["cases"].as_array().unwrap() {
            let headers = case["headers"]
                .as_object()
                .unwrap()
                .iter()
                .map(|(k, v)| (k.clone(), v.as_str().unwrap().to_string()))
                .collect();
            let (base, _) = start_comments_server(headers, case["body"].to_string()).await;
            let page = comments_client(base)
                .fetch_comments_page(
                    &http,
                    "tok-1",
                    "movie",
                    case["contentId"].as_str().unwrap(),
                    case["page"].as_u64().unwrap() as u32,
                    false,
                )
                .await
                .unwrap();
            let expected = &case["expected"];
            let wire = serde_json::to_value(&page).unwrap();
            assert_eq!(wire["currentPage"], expected["currentPage"], "{}", case["name"]);
            assert_eq!(wire["pageCount"], expected["pageCount"], "{}", case["name"]);
            assert_eq!(wire["itemCount"], expected["itemCount"], "{}", case["name"]);
            let ids: Vec<Value> = page.items.iter().map(|item| json!(item.id)).collect();
            assert_eq!(Value::Array(ids), expected["itemIds"], "{}", case["name"]);
        }
    }

    /// RDC-02: pages stay cached for the title (`COMMENTS_CACHE_TTL_MS`), and Retry's
    /// `forceRefresh` drops the cache and asks Trakt again.
    #[tokio::test]
    async fn comments_pages_are_cached_until_a_forced_refresh() {
        let body = r#"[{"id":51,"comment":"Cached","spoiler":false,"user":{"username":"d","name":"D"}}]"#;
        let headers = vec![("X-Pagination-Page-Count".to_string(), "2".to_string())];
        let (base, count) = start_comments_server(headers, body.to_string()).await;
        let http = HttpClient::new(nuvio_net::NetConfig::default()).unwrap();
        let client = comments_client(base);
        let first = client
            .fetch_comments_page(&http, "tok-1", "series", "tt9900005", 1, false)
            .await
            .unwrap();
        let cached = client
            .fetch_comments_page(&http, "tok-1", "series", "tt9900005", 1, false)
            .await
            .unwrap();
        assert_eq!(first, cached);
        assert_eq!(cached.page_count, 2);
        assert_eq!(count.load(Ordering::SeqCst), 1);
        client
            .fetch_comments_page(&http, "tok-1", "series", "tt9900005", 2, false)
            .await
            .unwrap();
        assert_eq!(count.load(Ordering::SeqCst), 2, "an uncached page is fetched");
        client
            .fetch_comments_page(&http, "tok-1", "series", "tt9900005", 1, true)
            .await
            .unwrap();
        assert_eq!(
            count.load(Ordering::SeqCst),
            3,
            "a forced refresh asks Trakt again"
        );
    }
}
