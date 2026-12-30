//! External ratings through MDBList (`MdbListSettings.kt`, `MdbListSettingsStorage.desktop.kt`,
//! `MdbListRatingsClient.kt`, `MdbListRatingsDecoder.kt`, `MdbListRatingsRepository.kt`,
//! `MdbListMetadataService.kt` and `RottenTomatoesRating.kt` at `upstream/Dev` @ `3bc13a527`).
//!
//! The settings are stored per profile under the upstream keys (booleans as `"true"` /
//! `"false"`); the API key is a credential and never goes into the settings blob. Ratings use the
//! API key when one is set, otherwise the connected account of the profile. Requests made within
//! 50 ms are sent together (up to 200 ids per request) and the answers are cached per credential.

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use indexmap::IndexMap;
use nuvio_core::meta::MetaExternalRating;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::watch;

use super::api::MdbListApiClient;
use super::auth::{MdbListAuthScope, MdbListAuthState, MdbListAuthStore};
use super::http::{
    MdbListError, MdbListHttpClient, MdbListHttpEngine, MdbListHttpMethod, MdbListHttpRequest,
};

pub const PROVIDER_IMDB: &str = "imdb";
pub const PROVIDER_TMDB: &str = "tmdb";
pub const PROVIDER_TOMATOES: &str = "tomatoes";
pub const PROVIDER_METACRITIC: &str = "metacritic";
pub const PROVIDER_TRAKT: &str = "trakt";
pub const PROVIDER_LETTERBOXD: &str = "letterboxd";
pub const PROVIDER_AUDIENCE: &str = "audience";
pub const PROVIDER_MAL: &str = "mal";

/// `PROVIDER_PRIORITY_ORDER`.
pub const PROVIDER_PRIORITY_ORDER: [&str; 8] = [
    PROVIDER_IMDB,
    PROVIDER_TMDB,
    PROVIDER_TOMATOES,
    PROVIDER_METACRITIC,
    PROVIDER_TRAKT,
    PROVIDER_LETTERBOXD,
    PROVIDER_AUDIENCE,
    PROVIDER_MAL,
];

pub const ENABLED_KEY: &str = "mdblist_enabled";
pub const API_KEY_KEY: &str = "mdblist_api_key";
pub const USE_IMDB_KEY: &str = "mdblist_use_imdb";
pub const USE_TMDB_KEY: &str = "mdblist_use_tmdb";
pub const USE_TOMATOES_KEY: &str = "mdblist_use_tomatoes";
pub const USE_METACRITIC_KEY: &str = "mdblist_use_metacritic";
pub const USE_TRAKT_KEY: &str = "mdblist_use_trakt";
pub const USE_LETTERBOXD_KEY: &str = "mdblist_use_letterboxd";
pub const USE_AUDIENCE_KEY: &str = "mdblist_use_audience";
pub const USE_MAL_KEY: &str = "mdblist_use_mal";
pub const SHOW_ON_HERO_KEY: &str = "mdblist_show_on_hero";
/// The providers' display order, comma separated (synced, as on the other apps).
pub const RATING_ORDER_KEY: &str = "mdblist_rating_order";

/// The boolean keys of the `mdblist_settings` blob section (`syncKeys` without the API key).
pub const SYNC_BOOLEAN_KEYS: [&str; 10] = [
    ENABLED_KEY,
    USE_IMDB_KEY,
    USE_TMDB_KEY,
    USE_TOMATOES_KEY,
    USE_METACRITIC_KEY,
    USE_TRAKT_KEY,
    USE_LETTERBOXD_KEY,
    USE_AUDIENCE_KEY,
    USE_MAL_KEY,
    SHOW_ON_HERO_KEY,
];

/// `MDBLIST_ENRICH_TIMEOUT_MS` / `RATINGS_TIMEOUT_MS`.
pub const ENRICH_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_BATCH_SIZE: usize = 200;
const BATCH_WINDOW: Duration = Duration::from_millis(50);

/// The storage key of a provider's switch.
pub fn provider_key(provider_id: &str) -> Option<&'static str> {
    Some(match provider_id {
        PROVIDER_IMDB => USE_IMDB_KEY,
        PROVIDER_TMDB => USE_TMDB_KEY,
        PROVIDER_TOMATOES => USE_TOMATOES_KEY,
        PROVIDER_METACRITIC => USE_METACRITIC_KEY,
        PROVIDER_TRAKT => USE_TRAKT_KEY,
        PROVIDER_LETTERBOXD => USE_LETTERBOXD_KEY,
        PROVIDER_AUDIENCE => USE_AUDIENCE_KEY,
        PROVIDER_MAL => USE_MAL_KEY,
        _ => return None,
    })
}

/// `normalizeMdbListRatingOrder`: known providers once each, then the missing ones in the default
/// order.
pub fn normalize_rating_order<S: AsRef<str>>(order: impl IntoIterator<Item = S>) -> Vec<String> {
    let mut normalized: Vec<String> = Vec::with_capacity(PROVIDER_PRIORITY_ORDER.len());
    for raw in order {
        let provider = raw.as_ref().trim().to_lowercase();
        if PROVIDER_PRIORITY_ORDER.contains(&provider.as_str()) && !normalized.contains(&provider) {
            normalized.push(provider);
        }
    }
    for provider in PROVIDER_PRIORITY_ORDER {
        if !normalized.iter().any(|known| known == provider) {
            normalized.push(provider.to_string());
        }
    }
    normalized
}

/// `parseMdbListRatingOrder`.
pub fn parse_rating_order(raw: Option<&str>) -> Vec<String> {
    normalize_rating_order(raw.unwrap_or("").split(','))
}

/// `formatMdbListRatingOrder`.
pub fn format_rating_order(order: &[String]) -> String {
    normalize_rating_order(order).join(",")
}

/// `moveRatingProvider`: the order with `from` moved onto the place of `to`; `None` when nothing
/// moves.
pub fn move_rating_provider(order: &[String], from: &str, to: &str) -> Option<Vec<String>> {
    if from == to {
        return None;
    }
    let mut order = normalize_rating_order(order);
    let from = order.iter().position(|provider| provider == from)?;
    let to = order.iter().position(|provider| provider == to)?;
    let provider = order.remove(from);
    order.insert(to, provider);
    Some(order)
}

/// `MdbListSettings`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MdbListSettings {
    pub enabled: bool,
    pub api_key: String,
    pub use_imdb: bool,
    pub use_tmdb: bool,
    pub use_tomatoes: bool,
    pub use_metacritic: bool,
    pub use_trakt: bool,
    pub use_letterboxd: bool,
    pub use_audience: bool,
    pub use_mal: bool,
    pub show_on_hero: bool,
    /// The display order of the providers, all of them.
    pub rating_order: Vec<String>,
    pub account_scope: Option<MdbListAuthScope>,
}

impl Default for MdbListSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            api_key: String::new(),
            use_imdb: true,
            use_tmdb: true,
            use_tomatoes: true,
            use_metacritic: true,
            use_trakt: true,
            use_letterboxd: true,
            use_audience: true,
            use_mal: true,
            show_on_hero: false,
            rating_order: parse_rating_order(None),
            account_scope: None,
        }
    }
}

impl MdbListSettings {
    /// `loadFromDisk`: missing or unreadable values take the defaults.
    pub fn load(get: impl Fn(&str) -> Option<String>) -> Self {
        let boolean = |key: &str, default: bool| {
            get(key)
                .and_then(|value| value.trim().parse::<bool>().ok())
                .unwrap_or(default)
        };
        Self {
            enabled: boolean(ENABLED_KEY, false),
            api_key: get(API_KEY_KEY)
                .map(|key| key.trim().to_string())
                .unwrap_or_default(),
            use_imdb: boolean(USE_IMDB_KEY, true),
            use_tmdb: boolean(USE_TMDB_KEY, true),
            use_tomatoes: boolean(USE_TOMATOES_KEY, true),
            use_metacritic: boolean(USE_METACRITIC_KEY, true),
            use_trakt: boolean(USE_TRAKT_KEY, true),
            use_letterboxd: boolean(USE_LETTERBOXD_KEY, true),
            use_audience: boolean(USE_AUDIENCE_KEY, true),
            use_mal: boolean(USE_MAL_KEY, true),
            show_on_hero: boolean(SHOW_ON_HERO_KEY, false),
            rating_order: parse_rating_order(get(RATING_ORDER_KEY).as_deref()),
            account_scope: None,
        }
    }

    pub fn has_api_key(&self) -> bool {
        !self.api_key.trim().is_empty()
    }

    pub fn has_credentials(&self) -> bool {
        self.has_api_key() || self.account_scope.is_some()
    }

    pub fn is_active(&self) -> bool {
        self.enabled && self.has_credentials()
    }

    /// `credential`: the API key wins over the connected account.
    pub fn credential(&self) -> Option<MdbListRatingsCredential> {
        let key = self.api_key.trim();
        if !key.is_empty() {
            return Some(MdbListRatingsCredential::ApiKey(key.to_string()));
        }
        self.account_scope.map(MdbListRatingsCredential::Account)
    }

    /// `withAccount`: the connected account of `profile_id`, if any.
    pub fn with_account(mut self, state: &MdbListAuthState, profile_id: i32) -> Self {
        self.account_scope =
            Some(state.scope).filter(|scope| state.is_authenticated && scope.profile_id == profile_id);
        self
    }

    pub fn is_provider_enabled(&self, provider_id: &str) -> bool {
        match provider_id {
            PROVIDER_IMDB => self.use_imdb,
            PROVIDER_TMDB => self.use_tmdb,
            PROVIDER_TOMATOES => self.use_tomatoes,
            PROVIDER_METACRITIC => self.use_metacritic,
            PROVIDER_TRAKT => self.use_trakt,
            PROVIDER_LETTERBOXD => self.use_letterboxd,
            PROVIDER_AUDIENCE => self.use_audience,
            PROVIDER_MAL => self.use_mal,
            _ => false,
        }
    }

    pub fn enabled_providers_in_priority_order(&self) -> Vec<String> {
        normalize_rating_order(&self.rating_order)
            .into_iter()
            .filter(|provider| self.is_provider_enabled(provider))
            .collect()
    }
}

/// `MdbListRatingsCredential`.
#[derive(Clone, PartialEq, Eq, Hash)]
pub enum MdbListRatingsCredential {
    ApiKey(String),
    Account(MdbListAuthScope),
}

impl fmt::Debug for MdbListRatingsCredential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ApiKey(_) => f.write_str("ApiKey()"),
            Self::Account(scope) => write!(f, "Account({scope:?})"),
        }
    }
}

// ---------------------------------------------------------------- decoder

#[derive(Deserialize)]
struct MediaRatings {
    #[serde(default)]
    imdb_id: Option<String>,
    #[serde(default)]
    imdbid: Option<String>,
    #[serde(default)]
    ids: Option<HashMap<String, Value>>,
    #[serde(default)]
    ratings: Option<Vec<SourceRating>>,
    #[serde(default)]
    keywords: Option<Vec<Value>>,
}

#[derive(Deserialize)]
struct SourceRating {
    source: String,
    #[serde(default)]
    value: Option<f64>,
    #[serde(default)]
    score: Option<f64>,
}

/// `contentOrNull` of a JSON primitive.
fn primitive_content(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(flag.to_string()),
        _ => None,
    }
}

impl MediaRatings {
    fn imdb(&self) -> Option<String> {
        self.imdb_id
            .clone()
            .or_else(|| self.imdbid.clone())
            .or_else(|| self.ids.as_ref()?.get("imdb").and_then(primitive_content))
    }

    fn to_ratings(&self) -> Vec<MetaExternalRating> {
        let keyword_names: std::collections::HashSet<String> = self
            .keywords
            .iter()
            .flatten()
            .filter_map(|keyword| {
                let name = match keyword {
                    Value::Object(object) => object
                        .get("name")
                        .filter(|name| !name.is_object() && !name.is_array())?,
                    other => other,
                };
                let content = primitive_content(name)?;
                Some(
                    content
                        .rsplit_once('.')
                        .map_or(content.clone(), |(_, last)| last.to_string()),
                )
            })
            .collect();
        let mut ratings: Vec<MetaExternalRating> = Vec::new();
        for rating in self.ratings.iter().flatten() {
            let source = match rating.source.as_str() {
                "popcorn" | "audience" | "tomatoesaudience" => PROVIDER_AUDIENCE,
                "myanimelist" | "mal" => PROVIDER_MAL,
                PROVIDER_IMDB => PROVIDER_IMDB,
                PROVIDER_TMDB => PROVIDER_TMDB,
                PROVIDER_TOMATOES => PROVIDER_TOMATOES,
                PROVIDER_METACRITIC => PROVIDER_METACRITIC,
                PROVIDER_TRAKT => PROVIDER_TRAKT,
                PROVIDER_LETTERBOXD => PROVIDER_LETTERBOXD,
                _ => continue,
            };
            let maximum = match source {
                PROVIDER_IMDB | PROVIDER_MAL => 10.0,
                PROVIDER_LETTERBOXD => 5.0,
                _ => 100.0,
            };
            let Some(raw_value) = rating.value.filter(|value| *value >= 0.0) else {
                continue;
            };
            let value = match (source, rating.score) {
                (PROVIDER_LETTERBOXD, Some(score)) => score / 20.0,
                _ => raw_value,
            };
            if !(0.0..=maximum).contains(&value) {
                continue;
            }
            if ratings.iter().any(|existing| existing.source == source) {
                continue;
            }
            ratings.push(MetaExternalRating {
                source: source.to_string(),
                value,
                is_certified: match source {
                    PROVIDER_TOMATOES => keyword_names.contains("certified-fresh"),
                    PROVIDER_AUDIENCE => keyword_names.contains("certified-hot"),
                    _ => false,
                },
            });
        }
        ratings
    }
}

/// `parseMdbListRatings`.
pub fn parse_ratings(payload: &str) -> Result<Vec<MetaExternalRating>, MdbListError> {
    serde_json::from_str::<MediaRatings>(payload)
        .map(|media| media.to_ratings())
        .map_err(|_| MdbListError::Decoding)
}

/// `parseMdbListRatingsBatch`.
pub fn parse_ratings_batch(payload: &str) -> Result<HashMap<String, Vec<MetaExternalRating>>, MdbListError> {
    let media = serde_json::from_str::<Vec<MediaRatings>>(payload).map_err(|_| MdbListError::Decoding)?;
    Ok(media
        .iter()
        .filter_map(|media| media.imdb().map(|imdb| (imdb, media.to_ratings())))
        .collect())
}

/// `RottenTomatoesStatus`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum RottenTomatoesStatus {
    Fresh,
    Rotten,
    CertifiedFresh,
    Hot,
    Stale,
    VerifiedHot,
}

/// `MetaExternalRating.rottenTomatoesStatus`.
pub fn rotten_tomatoes_status(rating: &MetaExternalRating) -> Option<RottenTomatoesStatus> {
    match rating.source.as_str() {
        PROVIDER_TOMATOES => Some(if rating.is_certified && rating.value >= 70.0 {
            RottenTomatoesStatus::CertifiedFresh
        } else if rating.value >= 60.0 {
            RottenTomatoesStatus::Fresh
        } else {
            RottenTomatoesStatus::Rotten
        }),
        PROVIDER_AUDIENCE => Some(if rating.is_certified && rating.value >= 80.0 {
            RottenTomatoesStatus::VerifiedHot
        } else if rating.value >= 60.0 {
            RottenTomatoesStatus::Hot
        } else {
            RottenTomatoesStatus::Stale
        }),
        _ => None,
    }
}

// ---------------------------------------------------------------- client

/// `MdbListRatingsClient`: the API key requests go straight to the engine (`httpGetText` /
/// `httpPostJson`); the account requests go through the authorized API client.
pub struct MdbListRatingsClient<E> {
    http: Arc<MdbListHttpClient<E>>,
    api: Arc<MdbListApiClient<E>>,
    store: Arc<MdbListAuthStore>,
}

impl<E: MdbListHttpEngine> MdbListRatingsClient<E> {
    pub fn new(
        http: Arc<MdbListHttpClient<E>>,
        api: Arc<MdbListApiClient<E>>,
        store: Arc<MdbListAuthStore>,
    ) -> Self {
        Self { http, api, store }
    }

    pub fn check_credential(&self, credential: &MdbListRatingsCredential) -> Result<(), MdbListError> {
        match credential {
            MdbListRatingsCredential::Account(scope) => self.store.check_scope(*scope),
            MdbListRatingsCredential::ApiKey(_) => Ok(()),
        }
    }

    async fn public(&self, request: MdbListHttpRequest) -> Result<String, MdbListError> {
        let response = self.http.engine().execute(&request).await?;
        if !(200..300).contains(&response.status) {
            return Err(MdbListError::api(Some(response.status), response.error_code()));
        }
        Ok(response.body)
    }

    /// `getMedia`.
    pub async fn get_media(
        &self,
        media_type: &str,
        imdb_id: &str,
        credential: &MdbListRatingsCredential,
    ) -> Result<String, MdbListError> {
        let path = format!("/imdb/{media_type}/{imdb_id}/");
        match credential {
            MdbListRatingsCredential::ApiKey(key) => {
                let mut request = MdbListHttpRequest::new(MdbListHttpMethod::Get, path);
                request.query.insert("apikey".into(), key.clone());
                request
                    .query
                    .insert("append_to_response".into(), "keyword".into());
                self.public(request).await
            }
            MdbListRatingsCredential::Account(scope) => {
                let mut query = IndexMap::new();
                query.insert("append_to_response".to_string(), "keyword".to_string());
                Ok(self.api.get(&path, query, *scope, &[]).await?.body)
            }
        }
    }

    /// `getMediaBatch`.
    pub async fn get_media_batch(
        &self,
        media_type: &str,
        imdb_ids: &[String],
        credential: &MdbListRatingsCredential,
    ) -> Result<String, MdbListError> {
        let body = serde_json::json!({ "ids": imdb_ids, "append_to_response": ["keyword"] }).to_string();
        let path = format!("/imdb/{media_type}/");
        match credential {
            MdbListRatingsCredential::ApiKey(key) => {
                let mut request = MdbListHttpRequest::new(MdbListHttpMethod::Post, path);
                request.query.insert("apikey".into(), key.clone());
                request.body = body;
                request.retry_safe = false;
                self.public(request).await
            }
            MdbListRatingsCredential::Account(scope) => {
                Ok(self.api.post(&path, body, *scope, IndexMap::new()).await?.body)
            }
        }
    }
}

// ---------------------------------------------------------------- repository

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct RequestKey {
    media_type: String,
    imdb_id: String,
    credential: MdbListRatingsCredential,
}

type Answer = Option<Result<Vec<MetaExternalRating>, MdbListError>>;

struct InFlight {
    id: u64,
    sender: watch::Sender<Answer>,
}

#[derive(Default)]
struct State {
    cache: HashMap<RequestKey, Vec<MetaExternalRating>>,
    in_flight: HashMap<RequestKey, InFlight>,
    pending: Vec<(RequestKey, u64)>,
    batch_scheduled: bool,
    next_id: u64,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `selectRatings`: the providers' ratings in the providers' order.
fn select_ratings(ratings: &[MetaExternalRating], providers: &[String]) -> Vec<MetaExternalRating> {
    providers
        .iter()
        .filter_map(|provider| ratings.iter().find(|rating| &rating.source == provider).cloned())
        .collect()
}

/// `MdbListRatingsRepository`.
pub struct MdbListRatingsRepository<E> {
    client: MdbListRatingsClient<E>,
    state: Mutex<State>,
}

impl<E: MdbListHttpEngine + 'static> MdbListRatingsRepository<E> {
    pub fn new(client: MdbListRatingsClient<E>) -> Self {
        Self {
            client,
            state: Mutex::new(State::default()),
        }
    }

    pub fn memory_stats(&self) -> (usize, usize) {
        let Ok(state) = self.state.lock() else {
            return (0, 0);
        };
        let entries = state.cache.len();
        let bytes = state
            .cache
            .iter()
            .map(|(key, ratings)| {
                let key_bytes = key.media_type.len() + key.imdb_id.len() + std::mem::size_of::<RequestKey>();
                key_bytes + 24 + serde_json::to_vec(ratings).map(|value| value.len()).unwrap_or(0)
            })
            .sum();
        (entries, bytes)
    }

    /// `getRatings`.
    pub async fn get_ratings(
        self: &Arc<Self>,
        media_type: &str,
        imdb_id: &str,
        credential: &MdbListRatingsCredential,
        providers: &[String],
    ) -> Result<Vec<MetaExternalRating>, MdbListError> {
        if providers.is_empty() {
            return Ok(Vec::new());
        }
        self.client.check_credential(credential)?;
        let key = RequestKey {
            media_type: media_type.to_string(),
            imdb_id: imdb_id.to_string(),
            credential: credential.clone(),
        };
        let mut receiver = {
            let mut state = lock(&self.state);
            if let Some(cached) = state.cache.get(&key) {
                return Ok(select_ratings(cached, providers));
            }
            if let Some(in_flight) = state.in_flight.get(&key) {
                in_flight.sender.subscribe()
            } else {
                let (sender, receiver) = watch::channel(None);
                state.next_id += 1;
                let id = state.next_id;
                state.in_flight.insert(key.clone(), InFlight { id, sender });
                state.pending.push((key.clone(), id));
                if !state.batch_scheduled {
                    state.batch_scheduled = true;
                    let this = Arc::clone(self);
                    tokio::spawn(async move {
                        tokio::time::sleep(BATCH_WINDOW).await;
                        this.flush_pending().await;
                    });
                }
                receiver
            }
        };
        let answer = receiver
            .wait_for(Option::is_some)
            .await
            .map_err(|_| MdbListError::Cancelled)?
            .clone();
        let ratings = answer.unwrap_or(Err(MdbListError::Cancelled))?;
        self.client.check_credential(credential)?;
        Ok(select_ratings(&ratings, providers))
    }

    /// `clearCache`: waiting requests end as cancelled.
    pub fn clear_cache(&self) {
        let mut state = lock(&self.state);
        state.cache.clear();
        state.pending.clear();
        state.in_flight.clear();
    }

    async fn flush_pending(&self) {
        let requests = {
            let mut state = lock(&self.state);
            state.batch_scheduled = false;
            std::mem::take(&mut state.pending)
        };
        let mut groups: IndexMap<(String, MdbListRatingsCredential), Vec<(RequestKey, u64)>> =
            IndexMap::new();
        for (key, id) in requests {
            groups
                .entry((key.media_type.clone(), key.credential.clone()))
                .or_default()
                .push((key, id));
        }
        for group in groups.into_values() {
            for chunk in group.chunks(MAX_BATCH_SIZE) {
                self.fetch_batch(chunk).await;
            }
        }
    }

    fn is_current(state: &State, key: &RequestKey, id: u64) -> bool {
        state
            .in_flight
            .get(key)
            .is_some_and(|in_flight| in_flight.id == id)
    }

    async fn fetch_batch(&self, requests: &[(RequestKey, u64)]) {
        let batch: Vec<(RequestKey, u64)> = {
            let state = lock(&self.state);
            requests
                .iter()
                .filter(|(key, id)| Self::is_current(&state, key, *id))
                .cloned()
                .collect()
        };
        let Some((first, _)) = batch.first() else {
            return;
        };
        let result: Result<HashMap<String, Vec<MetaExternalRating>>, MdbListError> = async {
            self.client.check_credential(&first.credential)?;
            let ratings = if batch.len() == 1 {
                let body = self
                    .client
                    .get_media(&first.media_type, &first.imdb_id, &first.credential)
                    .await?;
                HashMap::from([(first.imdb_id.clone(), parse_ratings(&body)?)])
            } else {
                let ids: Vec<String> = batch.iter().map(|(key, _)| key.imdb_id.clone()).collect();
                let body = self
                    .client
                    .get_media_batch(&first.media_type, &ids, &first.credential)
                    .await?;
                parse_ratings_batch(&body)?
            };
            self.client.check_credential(&first.credential)?;
            Ok(ratings)
        }
        .await;
        let mut state = lock(&self.state);
        match result {
            Ok(ratings) => {
                for (key, id) in &batch {
                    if Self::is_current(&state, key, *id) {
                        let result = ratings.get(&key.imdb_id).cloned().unwrap_or_default();
                        state.cache.insert(key.clone(), result.clone());
                        if let Some(in_flight) = state.in_flight.remove(key) {
                            in_flight.sender.send_replace(Some(Ok(result)));
                        }
                    }
                }
            }
            Err(error) => {
                if !error.is_cancelled() {
                    log::warn!("MDBList ratings request failed for {} items", batch.len());
                }
                for (key, id) in &batch {
                    if Self::is_current(&state, key, *id)
                        && let Some(in_flight) = state.in_flight.remove(key)
                    {
                        let answer = if error.is_cancelled() {
                            Err(MdbListError::Cancelled)
                        } else {
                            Ok(Vec::new())
                        };
                        in_flight.sender.send_replace(Some(answer));
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------- metadata service

/// `extractImdbId`: the first match of `tt\d+`.
pub fn extract_imdb_id(value: Option<&str>) -> Option<String> {
    static IMDB: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let value = value.filter(|value| !value.trim().is_empty())?;
    IMDB.get_or_init(|| regex::Regex::new(r"tt\d+").expect("valid IMDb id pattern"))
        .find(value)
        .map(|found| found.as_str().to_string())
}

/// `toMdbListMediaType`.
pub fn media_type(meta_type: &str) -> &'static str {
    if meta_type.trim().eq_ignore_ascii_case("movie") {
        "movie"
    } else {
        "show"
    }
}

/// The IMDb id of a title: its id, the fallback id, then its IMDb id.
fn meta_imdb_id(meta_id: &str, fallback_item_id: &str, meta_imdb_id: Option<&str>) -> Option<String> {
    extract_imdb_id(Some(meta_id))
        .or_else(|| extract_imdb_id(Some(fallback_item_id)))
        .or_else(|| extract_imdb_id(meta_imdb_id))
}

/// `shouldFetchForMeta`.
pub fn should_fetch_for_meta(
    meta_id: &str,
    fallback_item_id: &str,
    meta_imdb: Option<&str>,
    settings: &MdbListSettings,
) -> bool {
    settings.is_active()
        && !settings.enabled_providers_in_priority_order().is_empty()
        && meta_imdb_id(meta_id, fallback_item_id, meta_imdb).is_some()
}

/// `enrichMeta(...).externalRatings`.
pub async fn external_ratings<E: MdbListHttpEngine + 'static>(
    repository: &Arc<MdbListRatingsRepository<E>>,
    meta_id: &str,
    meta_type: &str,
    fallback_item_id: &str,
    meta_imdb: Option<&str>,
    settings: &MdbListSettings,
) -> Result<Vec<MetaExternalRating>, MdbListError> {
    if !should_fetch_for_meta(meta_id, fallback_item_id, meta_imdb, settings) {
        return Ok(Vec::new());
    }
    let Some(credential) = settings.credential() else {
        return Ok(Vec::new());
    };
    let Some(imdb_id) = meta_imdb_id(meta_id, fallback_item_id, meta_imdb) else {
        return Ok(Vec::new());
    };
    repository
        .get_ratings(
            media_type(meta_type),
            &imdb_id,
            &credential,
            &settings.enabled_providers_in_priority_order(),
        )
        .await
}

#[cfg(test)]
mod tests {
    use super::super::auth::test_support::Harness;
    use super::*;

    #[test]
    fn rating_order_drops_unknown_and_repeated_providers_and_adds_the_missing() {
        assert_eq!(
            normalize_rating_order(["audience", "imdb", "unknown", "imdb", "metacritic"]),
            [
                "audience",
                "imdb",
                "metacritic",
                "tmdb",
                "tomatoes",
                "trakt",
                "letterboxd",
                "mal"
            ]
        );
        assert_eq!(
            parse_rating_order(Some("audience, imdb, metacritic, tomatoes")),
            [
                "audience",
                "imdb",
                "metacritic",
                "tomatoes",
                "tmdb",
                "trakt",
                "letterboxd",
                "mal"
            ]
        );
        assert_eq!(parse_rating_order(None), PROVIDER_PRIORITY_ORDER);
        assert_eq!(parse_rating_order(Some("  ")), PROVIDER_PRIORITY_ORDER);
    }

    #[test]
    fn enabled_providers_follow_the_custom_order() {
        let stored = [
            (RATING_ORDER_KEY, "imdb,metacritic,tomatoes"),
            (USE_TMDB_KEY, "false"),
            (USE_TRAKT_KEY, "false"),
            (USE_LETTERBOXD_KEY, "false"),
            (USE_AUDIENCE_KEY, "false"),
            (USE_MAL_KEY, "false"),
        ];
        let settings = MdbListSettings::load(|key| {
            stored
                .iter()
                .find(|(stored, _)| *stored == key)
                .map(|(_, value)| value.to_string())
        });
        assert_eq!(
            settings.enabled_providers_in_priority_order(),
            ["imdb", "metacritic", "tomatoes"]
        );
    }

    #[test]
    fn moving_a_provider_takes_the_place_of_the_other() {
        let order = parse_rating_order(None);
        let first = move_rating_provider(&order, PROVIDER_AUDIENCE, PROVIDER_IMDB).unwrap();
        assert_eq!(
            format_rating_order(&first),
            "audience,imdb,tmdb,tomatoes,metacritic,trakt,letterboxd,mal"
        );
        let down = move_rating_provider(&order, PROVIDER_IMDB, PROVIDER_TOMATOES).unwrap();
        assert_eq!(down[..3], ["tmdb", "tomatoes", "imdb"]);
        assert!(move_rating_provider(&order, PROVIDER_IMDB, PROVIDER_IMDB).is_none());
        assert!(move_rating_provider(&order, "unknown", PROVIDER_IMDB).is_none());
    }

    fn rating(source: &str, value: f64, is_certified: bool) -> MetaExternalRating {
        MetaExternalRating {
            source: source.into(),
            value,
            is_certified,
        }
    }

    #[test]
    fn decodes_supported_sources_with_their_scales_and_certification() {
        let payload = r#"{
            "imdb_id": "tt0111161",
            "ratings": [
                {"source": "imdb", "value": 9.3},
                {"source": "tmdb", "value": 87},
                {"source": "tomatoes", "value": 89},
                {"source": "popcorn", "value": 98},
                {"source": "letterboxd", "value": 4.6, "score": 92},
                {"source": "myanimelist", "value": 11},
                {"source": "metacritic", "value": -1},
                {"source": "rogerebert", "value": 4},
                {"source": "imdb", "value": 1.0}
            ],
            "keywords": [{"name": "rt.certified-fresh"}, "certified-hot"]
        }"#;
        assert_eq!(
            parse_ratings(payload).unwrap(),
            vec![
                rating(PROVIDER_IMDB, 9.3, false),
                rating(PROVIDER_TMDB, 87.0, false),
                rating(PROVIDER_TOMATOES, 89.0, true),
                rating(PROVIDER_AUDIENCE, 98.0, true),
                rating(PROVIDER_LETTERBOXD, 4.6, false),
            ]
        );
    }

    #[test]
    fn batch_reads_the_imdb_id_from_any_field() {
        let payload = r#"[
            {"imdb_id": "tt1", "ratings": [{"source": "imdb", "value": 7}]},
            {"imdbid": "tt2", "ratings": []},
            {"ids": {"imdb": "tt3"}, "ratings": [{"source": "trakt", "value": 80}]},
            {"ratings": [{"source": "imdb", "value": 5}]}
        ]"#;
        let batch = parse_ratings_batch(payload).unwrap();
        assert_eq!(batch.len(), 3);
        assert_eq!(batch["tt3"], vec![rating(PROVIDER_TRAKT, 80.0, false)]);
        assert!(parse_ratings("not json").is_err());
    }

    #[test]
    fn rotten_tomatoes_status_follows_the_thresholds() {
        let status = |source, value, certified| rotten_tomatoes_status(&rating(source, value, certified));
        assert_eq!(
            status(PROVIDER_TOMATOES, 70.0, true),
            Some(RottenTomatoesStatus::CertifiedFresh)
        );
        assert_eq!(
            status(PROVIDER_TOMATOES, 69.0, true),
            Some(RottenTomatoesStatus::Fresh)
        );
        assert_eq!(
            status(PROVIDER_TOMATOES, 59.0, false),
            Some(RottenTomatoesStatus::Rotten)
        );
        assert_eq!(
            status(PROVIDER_AUDIENCE, 80.0, true),
            Some(RottenTomatoesStatus::VerifiedHot)
        );
        assert_eq!(
            status(PROVIDER_AUDIENCE, 60.0, false),
            Some(RottenTomatoesStatus::Hot)
        );
        assert_eq!(
            status(PROVIDER_AUDIENCE, 10.0, true),
            Some(RottenTomatoesStatus::Stale)
        );
        assert_eq!(status(PROVIDER_IMDB, 10.0, true), None);
    }

    #[test]
    fn settings_load_defaults_credentials_and_provider_order() {
        let stored: HashMap<&str, &str> = HashMap::from([
            (ENABLED_KEY, "true"),
            (API_KEY_KEY, "  key  "),
            (USE_TMDB_KEY, "false"),
            (USE_MAL_KEY, "nope"),
        ]);
        let settings = MdbListSettings::load(|key| stored.get(key).map(|value| value.to_string()));
        assert!(settings.is_active());
        assert_eq!(settings.api_key, "key");
        assert_eq!(
            settings.credential(),
            Some(MdbListRatingsCredential::ApiKey("key".into()))
        );
        assert_eq!(
            settings.enabled_providers_in_priority_order(),
            vec![
                "imdb",
                "tomatoes",
                "metacritic",
                "trakt",
                "letterboxd",
                "audience",
                "mal"
            ]
        );
        let defaults = MdbListSettings::load(|_| None);
        assert!(!defaults.enabled && !defaults.show_on_hero && !defaults.has_credentials());
        assert_eq!(format!("{:?}", settings.credential().unwrap()), "ApiKey()");
    }

    #[test]
    fn imdb_ids_and_media_types() {
        assert_eq!(
            extract_imdb_id(Some("tmdb:1|tt0111161:1:2")),
            Some("tt0111161".into())
        );
        assert_eq!(extract_imdb_id(Some("attack")), None);
        assert_eq!(extract_imdb_id(Some("  ")), None);
        assert_eq!(media_type(" Movie "), "movie");
        assert_eq!(media_type("series"), "show");
    }

    fn repository(
        harness: &Harness,
    ) -> Arc<MdbListRatingsRepository<super::super::http::test_support::TestEngine>> {
        let api = Arc::new(MdbListApiClient::new(
            Arc::clone(&harness.http),
            Arc::clone(&harness.auth),
            Arc::clone(&harness.store),
        ));
        Arc::new(MdbListRatingsRepository::new(MdbListRatingsClient::new(
            Arc::clone(&harness.http),
            api,
            Arc::clone(&harness.store),
        )))
    }

    #[tokio::test]
    async fn concurrent_requests_share_one_batch_and_the_cache() {
        let harness = Harness::new();
        harness.reply(
            200,
            r#"[{"imdb_id":"tt1","ratings":[{"source":"imdb","value":7},{"source":"tmdb","value":70}]},{"imdb_id":"tt2","ratings":[{"source":"tmdb","value":50}]}]"#,
        );
        let repository = repository(&harness);
        let credential = MdbListRatingsCredential::ApiKey("key".into());
        let providers = vec![PROVIDER_TMDB.to_string(), PROVIDER_IMDB.to_string()];
        let (first, second) = tokio::join!(
            repository.get_ratings("movie", "tt1", &credential, &providers),
            repository.get_ratings("movie", "tt2", &credential, &providers),
        );
        assert_eq!(
            first.unwrap(),
            vec![
                rating(PROVIDER_TMDB, 70.0, false),
                rating(PROVIDER_IMDB, 7.0, false)
            ]
        );
        assert_eq!(second.unwrap(), vec![rating(PROVIDER_TMDB, 50.0, false)]);
        let cached = repository
            .get_ratings("movie", "tt1", &credential, &[PROVIDER_IMDB.to_string()])
            .await
            .unwrap();
        assert_eq!(cached, vec![rating(PROVIDER_IMDB, 7.0, false)]);
        let requests = harness.engine.0.requests.lock().unwrap().clone();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].method, MdbListHttpMethod::Post);
        assert_eq!(requests[0].path, "/imdb/movie/");
        assert_eq!(requests[0].query.get("apikey").map(String::as_str), Some("key"));
        assert!(requests[0].access_token.is_none());
        assert_eq!(
            serde_json::from_str::<Value>(&requests[0].body).unwrap(),
            serde_json::json!({"ids": ["tt1", "tt2"], "append_to_response": ["keyword"]})
        );
    }

    #[tokio::test]
    async fn a_single_request_uses_the_media_endpoint_and_failures_are_not_cached() {
        let harness = Harness::new();
        harness.reply(500, "");
        harness.reply(200, r#"{"ratings":[{"source":"imdb","value":8}]}"#);
        let repository = repository(&harness);
        let credential = MdbListRatingsCredential::ApiKey("key".into());
        let providers = vec![PROVIDER_IMDB.to_string()];
        assert_eq!(
            repository
                .get_ratings("show", "tt9", &credential, &providers)
                .await
                .unwrap(),
            Vec::new()
        );
        assert_eq!(
            repository
                .get_ratings("show", "tt9", &credential, &providers)
                .await
                .unwrap(),
            vec![rating(PROVIDER_IMDB, 8.0, false)]
        );
        let requests = harness.engine.0.requests.lock().unwrap().clone();
        let last = requests.last().unwrap();
        assert_eq!(last.method, MdbListHttpMethod::Get);
        assert_eq!(last.path, "/imdb/show/tt9/");
        assert_eq!(
            last.query.get("append_to_response").map(String::as_str),
            Some("keyword")
        );
    }

    #[tokio::test]
    async fn account_ratings_are_cancelled_after_the_account_changes() {
        let harness = Harness::new();
        harness.connected();
        let repository = repository(&harness);
        let scope = harness.store.scope();
        let credential = MdbListRatingsCredential::Account(scope);
        harness.reply(200, r#"{"ratings":[{"source":"imdb","value":8}]}"#);
        let ratings = repository
            .get_ratings("movie", "tt1", &credential, &[PROVIDER_IMDB.to_string()])
            .await
            .unwrap();
        assert_eq!(ratings, vec![rating(PROVIDER_IMDB, 8.0, false)]);
        let requests = harness.engine.0.requests.lock().unwrap().clone();
        assert!(requests.last().unwrap().access_token.is_some());
        harness.store.select_profile(2);
        assert_eq!(
            repository
                .get_ratings("movie", "tt1", &credential, &[PROVIDER_IMDB.to_string()])
                .await,
            Err(MdbListError::Cancelled)
        );
    }

    #[tokio::test]
    async fn no_providers_means_no_request() {
        let harness = Harness::new();
        let repository = repository(&harness);
        let credential = MdbListRatingsCredential::ApiKey("key".into());
        assert_eq!(
            repository
                .get_ratings("movie", "tt1", &credential, &[])
                .await
                .unwrap(),
            Vec::new()
        );
        assert!(harness.engine.0.requests.lock().unwrap().is_empty());
    }
}
