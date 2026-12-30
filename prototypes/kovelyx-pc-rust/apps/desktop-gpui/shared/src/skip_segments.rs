//! `SkipIntroRepository`, `SkipIntroApi` and `SimklIdResolver` (`features/player/skip` at
//! `upstream/Dev` @ `3bc13a527`): the skip segments of a playing title from IntroDB, AniSkip and
//! Anime-Skip, the Simkl id lookups that connect them, and the IntroDB submissions. The rules
//! live in `nuvio_player::skip_sources`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use nuvio_player::next_episode::SkipInterval;
use nuvio_player::skip_intro::{IntroDbSegmentsResponse, SkipSegmentsSettings, introdb_segments_url};
use nuvio_player::skip_sources::{
    ANIMESKIP_BASE, MovieSkipId, SimklEpisodeMapping, SimklResolvedIds, SkipIntervalLookup,
    SubmitIntroRequest, anime_skip_body, anime_skip_episode_intervals, anime_skip_episodes_query,
    anime_skip_show_ids, anime_skip_shows_query, aniskip_intervals, aniskip_url, introdb_key_valid_status,
    is_imdb_id, merge_by_priority, movie_skip_ids, simkl_details_ids, simkl_episode_mapping,
    simkl_mapped_seasons, simkl_search_match,
};
use nuvio_trackers::simkl::api::SIMKL_API_BASE_URL;

use crate::api::ApiState;

const WRITE_BODY_LIMIT: usize = 1024 * 1024;
const WRITE_TIMEOUT: Duration = Duration::from_secs(20);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The caches of `SkipIntroRepository` and `SimklIdResolver` for the process.
#[derive(Default)]
pub struct SkipSegments {
    intervals: Mutex<HashMap<String, Vec<SkipInterval>>>,
    /// `animeSkipShowIdCache`: `None` is `NO_ID`.
    anime_skip_shows: Mutex<HashMap<String, Option<String>>>,
    simkl_ids: Mutex<HashMap<String, SimklResolvedIds>>,
    simkl_episodes: Mutex<HashMap<i64, Vec<SimklEpisodeMapping>>>,
    anime_seasons: Mutex<HashMap<i64, Vec<(i64, i32)>>>,
}

/// What the lookups need from the profile and the build.
struct Context<'a> {
    api: &'a ApiState,
    settings: &'a SkipSegmentsSettings,
    introdb_url: Option<String>,
}

impl Context<'_> {
    async fn get_text(&self, url: &str) -> Option<String> {
        self.api
            .addon_client()
            .http()
            .get_text(url, &[], false)
            .await
            .ok()
    }

    async fn post(&self, url: &str, headers: &[(String, String)], body: &str) -> Option<(u16, String)> {
        let response = self
            .api
            .addon_client()
            .http()
            .request_limited(
                "POST",
                url,
                headers,
                Some(body.to_string()),
                WRITE_TIMEOUT,
                WRITE_BODY_LIMIT,
            )
            .await
            .ok()?;
        Some((response.status, response.body))
    }
}

impl SkipSegments {
    /// `SimklIdResolver.resolveIds` for other features (the built-in Usenet search maps an anime
    /// catalog's id to IMDb with it).
    pub(crate) async fn simkl_ids(&self, api: &ApiState, source: &str, id: &str) -> Option<SimklResolvedIds> {
        let settings = SkipSegmentsSettings::default();
        let context = Context {
            api,
            settings: &settings,
            introdb_url: None,
        };
        self.resolve_ids(&context, source, id).await
    }

    /// `SimklIdResolver.getEpisodeMapping` for other features.
    pub(crate) async fn simkl_episodes(
        &self,
        api: &ApiState,
        simkl_id: i64,
        kind: &str,
    ) -> Vec<SimklEpisodeMapping> {
        let settings = SkipSegmentsSettings::default();
        let context = Context {
            api,
            settings: &settings,
            introdb_url: None,
        };
        self.episode_mapping(&context, simkl_id, kind).await
    }

    // ---- `SimklIdResolver` ----

    fn simkl_query() -> Option<String> {
        let client_id = crate::simkl::client_id();
        (!client_id.trim().is_empty())
            .then(|| format!("client_id={client_id}&app-name=nuvio&app-version=1.0"))
    }

    /// `resolveIds`: `/search/id` and the title's extended details.
    async fn resolve_ids(&self, context: &Context<'_>, source: &str, id: &str) -> Option<SimklResolvedIds> {
        let key = format!("{source}:{id}");
        if let Some(ids) = lock(&self.simkl_ids).get(&key) {
            return Some(ids.clone());
        }
        let query = Self::simkl_query()?;
        let search = context
            .get_text(&format!("{SIMKL_API_BASE_URL}/search/id?{source}={id}&{query}"))
            .await?;
        let (simkl_id, kind) = simkl_search_match(&search, None)?;
        let details = context
            .get_text(&format!(
                "{SIMKL_API_BASE_URL}/{kind}/{simkl_id}?extended=full&{query}"
            ))
            .await?;
        let ids = simkl_details_ids(&details, simkl_id, &kind)?;
        lock(&self.simkl_ids).insert(key, ids.clone());
        Some(ids)
    }

    async fn resolve_ids_by_simkl_id(
        &self,
        context: &Context<'_>,
        simkl_id: i64,
        kind: &str,
    ) -> Option<SimklResolvedIds> {
        let key = format!("simkl:{simkl_id}");
        if let Some(ids) = lock(&self.simkl_ids).get(&key) {
            return Some(ids.clone());
        }
        let query = Self::simkl_query()?;
        let details = context
            .get_text(&format!(
                "{SIMKL_API_BASE_URL}/{kind}/{simkl_id}?extended=full&{query}"
            ))
            .await?;
        let ids = simkl_details_ids(&details, simkl_id, kind)?;
        lock(&self.simkl_ids).insert(key, ids.clone());
        Some(ids)
    }

    /// `getEpisodeMapping`.
    async fn episode_mapping(
        &self,
        context: &Context<'_>,
        simkl_id: i64,
        kind: &str,
    ) -> Vec<SimklEpisodeMapping> {
        if let Some(mapping) = lock(&self.simkl_episodes).get(&simkl_id) {
            return mapping.clone();
        }
        let Some(query) = Self::simkl_query() else {
            return Vec::new();
        };
        let Some(body) = context
            .get_text(&format!(
                "{SIMKL_API_BASE_URL}/{kind}/episodes/{simkl_id}?{query}"
            ))
            .await
        else {
            return Vec::new();
        };
        let mapping = simkl_episode_mapping(&body);
        lock(&self.simkl_episodes).insert(simkl_id, mapping.clone());
        mapping
    }

    /// `resolveEpisodeTvdb`.
    async fn resolve_episode_tvdb(
        &self,
        context: &Context<'_>,
        source: &str,
        id: &str,
        episode: i32,
    ) -> Option<(i32, i32)> {
        let ids = self.resolve_ids(context, source, id).await?;
        self.episode_mapping(context, ids.simkl_id, &ids.kind)
            .await
            .into_iter()
            .find(|entry| entry.anime_episode == episode)
            .map(|entry| (entry.tvdb_season, entry.tvdb_episode))
    }

    /// `resolveSeasonSimklId`: the per-season anime entry of a parent (`full_anime_seasons`).
    async fn resolve_season_simkl_id(
        &self,
        context: &Context<'_>,
        parent: i64,
        kind: &str,
        season: i32,
    ) -> Option<i64> {
        let cached = lock(&self.anime_seasons).get(&parent).cloned();
        let seasons = match cached {
            Some(seasons) => seasons,
            None => {
                let query = Self::simkl_query()?;
                let body = context
                    .get_text(&format!(
                        "{SIMKL_API_BASE_URL}/{kind}/{parent}?extended=full_anime_seasons&{query}"
                    ))
                    .await?;
                let seasons = simkl_mapped_seasons(&body)?;
                lock(&self.anime_seasons).insert(parent, seasons.clone());
                seasons
            }
        };
        seasons
            .into_iter()
            .find(|(_, tvdb_season)| *tvdb_season == season)
            .map(|(simkl_id, _)| simkl_id)
    }

    /// `resolveIdsForImdbEpisode`: the anime entry of the right season when the parent does not
    /// own it.
    async fn resolve_ids_for_imdb_episode(
        &self,
        context: &Context<'_>,
        imdb_id: &str,
        season: i32,
    ) -> Option<SimklResolvedIds> {
        let base = self.resolve_ids(context, "imdb", imdb_id).await?;
        if base.kind != "anime" || base.tvdb_season == Some(season) {
            return Some(base);
        }
        if let Some(season_id) = self
            .resolve_season_simkl_id(context, base.simkl_id, &base.kind, season)
            .await
            && season_id != base.simkl_id
            && let Some(sibling) = self.resolve_ids_by_simkl_id(context, season_id, &base.kind).await
        {
            return Some(sibling);
        }
        Some(base)
    }

    // ---- Providers ----

    async fn fetch_from_introdb(
        &self,
        context: &Context<'_>,
        imdb_id: &str,
        season: i32,
        episode: i32,
    ) -> Vec<SkipInterval> {
        let Some(url) = context
            .introdb_url
            .as_deref()
            .and_then(|base| introdb_segments_url(base, imdb_id, Some((season, episode))))
        else {
            return Vec::new();
        };
        context
            .get_text(&url)
            .await
            .and_then(|text| serde_json::from_str::<IntroDbSegmentsResponse>(&text).ok())
            .map(|response| response.episode_intervals())
            .unwrap_or_default()
    }

    async fn fetch_from_aniskip(
        &self,
        context: &Context<'_>,
        mal_id: &str,
        episode: i32,
    ) -> Vec<SkipInterval> {
        context
            .get_text(&aniskip_url(mal_id, episode))
            .await
            .map(|body| aniskip_intervals(&body))
            .unwrap_or_default()
    }

    async fn query_anime_skip(&self, context: &Context<'_>, client_id: &str, query: &str) -> Option<String> {
        let headers = [
            ("X-Client-ID".to_string(), client_id.to_string()),
            ("Content-Type".to_string(), "application/json".to_string()),
        ];
        let (status, body) = context
            .post(
                &format!("{ANIMESKIP_BASE}graphql"),
                &headers,
                &anime_skip_body(query),
            )
            .await?;
        (200..300).contains(&status).then_some(body)
    }

    /// `fetchFromAnimeSkip`: only with Anime-Skip on and a client id.
    async fn fetch_from_anime_skip(
        &self,
        context: &Context<'_>,
        anilist_id: &str,
        episode: i32,
    ) -> Vec<SkipInterval> {
        let client_id = context.settings.anime_skip_client_id.trim().to_string();
        if client_id.is_empty() || !context.settings.anime_skip_enabled {
            return Vec::new();
        }
        let cached = lock(&self.anime_skip_shows).get(anilist_id).cloned();
        let show_ids = match cached {
            Some(Some(show_id)) => vec![show_id],
            Some(None) => Vec::new(),
            None => {
                let ids = self
                    .query_anime_skip(context, &client_id, &anime_skip_shows_query(anilist_id))
                    .await
                    .map(|body| anime_skip_show_ids(&body))
                    .unwrap_or_default();
                match ids.len() {
                    0 => {
                        lock(&self.anime_skip_shows).insert(anilist_id.to_string(), None);
                    }
                    1 => {
                        lock(&self.anime_skip_shows).insert(anilist_id.to_string(), Some(ids[0].clone()));
                    }
                    _ => {}
                }
                ids
            }
        };
        for show_id in show_ids {
            let Some(body) = self
                .query_anime_skip(context, &client_id, &anime_skip_episodes_query(&show_id))
                .await
            else {
                continue;
            };
            if let Some(intervals) = anime_skip_episode_intervals(&body, episode, None)
                && !intervals.is_empty()
            {
                return intervals;
            }
        }
        Vec::new()
    }

    fn cached(&self, key: &str) -> Option<Vec<SkipInterval>> {
        lock(&self.intervals).get(key).cloned()
    }

    fn store(&self, key: String, intervals: Vec<SkipInterval>) -> Vec<SkipInterval> {
        lock(&self.intervals).insert(key, intervals.clone());
        intervals
    }

    // ---- `SkipIntroRepository` ----

    /// `getMovieSkipIntervals`: IntroDB by the movie's IMDb id (resolved from TMDB, MAL or Kitsu
    /// when needed).
    async fn movie_intervals(
        &self,
        context: &Context<'_>,
        content_id: &str,
        video_id: &str,
    ) -> Vec<SkipInterval> {
        let Some(base_url) = context.introdb_url.clone() else {
            return Vec::new();
        };
        let mut imdb_id = None;
        for candidate in movie_skip_ids(Some(content_id), Some(video_id)) {
            let resolved = match candidate {
                MovieSkipId::Imdb(id) => Some(id),
                MovieSkipId::Tmdb(tmdb_id) => {
                    let settings = crate::tmdb::load(context.api);
                    let api_key = settings
                        .effective_api_key(crate::tmdb::bundled_api_key())
                        .to_owned();
                    context
                        .api
                        .tmdb
                        .ids()
                        .tmdb_to_imdb(&api_key, tmdb_id, "movie")
                        .await
                }
                MovieSkipId::Anime(source, id) => self
                    .resolve_ids(context, &source, &id)
                    .await
                    .and_then(|ids| ids.imdb),
            };
            if let Some(id) = resolved
                .map(|id| id.trim().to_string())
                .filter(|id| is_imdb_id(id))
            {
                imdb_id = Some(id);
                break;
            }
        }
        let Some(imdb_id) = imdb_id else {
            return Vec::new();
        };
        let key = format!("movie:{imdb_id}");
        if let Some(intervals) = self.cached(&key) {
            return intervals;
        }
        let Some(url) = introdb_segments_url(&base_url, &imdb_id, None) else {
            return Vec::new();
        };
        let Some(response) = context
            .get_text(&url)
            .await
            .and_then(|text| serde_json::from_str::<IntroDbSegmentsResponse>(&text).ok())
        else {
            return Vec::new();
        };
        self.store(key, response.movie_intervals())
    }

    /// `getSkipIntervals`: IntroDB, then AniSkip and Anime-Skip through the season's anime entry.
    async fn imdb_intervals(
        &self,
        context: &Context<'_>,
        imdb_id: &str,
        season: i32,
        episode: i32,
    ) -> Vec<SkipInterval> {
        let key = format!("{imdb_id}:{season}:{episode}");
        if let Some(intervals) = self.cached(&key) {
            return intervals;
        }
        let introdb = async {
            if context.introdb_url.is_some() {
                self.fetch_from_introdb(context, imdb_id, season, episode).await
            } else {
                Vec::new()
            }
        };
        let anime = async {
            let ids = self.resolve_ids_for_imdb_episode(context, imdb_id, season).await;
            let anime_episode = match &ids {
                Some(ids) => self
                    .episode_mapping(context, ids.simkl_id, &ids.kind)
                    .await
                    .into_iter()
                    .find(|entry| entry.tvdb_season == season && entry.tvdb_episode == episode)
                    .map_or(episode, |entry| entry.anime_episode),
                None => episode,
            };
            let mal = ids.as_ref().and_then(|ids| ids.mal.clone());
            let anilist = ids.as_ref().and_then(|ids| ids.anilist.clone());
            futures::join!(
                async {
                    match &mal {
                        Some(mal) => self.fetch_from_aniskip(context, mal, anime_episode).await,
                        None => Vec::new(),
                    }
                },
                async {
                    match &anilist {
                        Some(anilist) => self.fetch_from_anime_skip(context, anilist, anime_episode).await,
                        None => Vec::new(),
                    }
                }
            )
        };
        let (introdb, (aniskip, anime_skip)) = futures::join!(introdb, anime);
        self.store(key, merge_by_priority(&[introdb, aniskip, anime_skip]))
    }

    /// `getSkipIntervalsForMal` / `getSkipIntervalsForKitsu`: AniSkip (MAL), Anime-Skip (AniList)
    /// and IntroDB through the IMDb id and the TVDB coordinates of the anime episode.
    async fn anime_intervals(
        &self,
        context: &Context<'_>,
        source: &str,
        id: &str,
        episode: i32,
        imdb: (Option<String>, Option<i32>, Option<i32>),
    ) -> Vec<SkipInterval> {
        let key = format!("{source}:{id}:{episode}");
        if let Some(intervals) = self.cached(&key) {
            return intervals;
        }
        let (imdb_id, imdb_season, imdb_episode) = imdb;
        let ids = self.resolve_ids(context, source, id).await;
        let mal = if source == "mal" {
            Some(id.to_string())
        } else {
            ids.as_ref().and_then(|ids| ids.mal.clone())
        };
        let resolved_imdb = imdb_id.or_else(|| ids.as_ref().and_then(|ids| ids.imdb.clone()));
        let anilist = ids.as_ref().and_then(|ids| ids.anilist.clone());
        let introdb = async {
            let Some(imdb) = resolved_imdb.as_deref().filter(|_| context.introdb_url.is_some()) else {
                return Vec::new();
            };
            let tvdb = if imdb_season.is_none() && ids.is_some() {
                self.resolve_episode_tvdb(context, source, id, episode).await
            } else {
                None
            };
            let Some(season) = imdb_season.or(tvdb.map(|(season, _)| season)) else {
                return Vec::new();
            };
            let introdb_episode = imdb_episode
                .or(tvdb.map(|(_, episode)| episode))
                .unwrap_or(episode);
            self.fetch_from_introdb(context, imdb, season, introdb_episode)
                .await
        };
        let aniskip = async {
            match &mal {
                Some(mal) => self.fetch_from_aniskip(context, mal, episode).await,
                None => Vec::new(),
            }
        };
        let anime_skip = async {
            match &anilist {
                Some(anilist) => self.fetch_from_anime_skip(context, anilist, episode).await,
                None => Vec::new(),
            }
        };
        let (introdb, aniskip, anime_skip) = futures::join!(introdb, aniskip, anime_skip);
        self.store(key, merge_by_priority(&[introdb, aniskip, anime_skip]))
    }

    /// The player's lookup (`PlayerScreenRuntimeEffects`): a movie by its ids, an episode by its
    /// video id. `requireSkipIntroEnabled = false`: the caller shows skip buttons only while they
    /// are on.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn intervals_for(
        &self,
        api: &Arc<ApiState>,
        settings: &SkipSegmentsSettings,
        is_movie: bool,
        parent_meta_id: &str,
        video_id: &str,
        season: Option<i32>,
        episode: Option<i32>,
        imdb_from_content: Option<String>,
    ) -> Vec<SkipInterval> {
        let context = Context {
            api,
            settings,
            introdb_url: crate::api::introdb_base_url(),
        };
        let lookup_future = async {
            if is_movie {
                return self.movie_intervals(&context, parent_meta_id, video_id).await;
            }
            let Some(lookup) =
                nuvio_player::skip_sources::resolve_skip_interval_lookup(Some(video_id), season, episode)
            else {
                return Vec::new();
            };
            match lookup {
                SkipIntervalLookup::Imdb {
                    imdb_id,
                    season,
                    episode,
                } => self.imdb_intervals(&context, &imdb_id, season, episode).await,
                SkipIntervalLookup::Mal {
                    mal_id,
                    episode: number,
                } => {
                    self.anime_intervals(
                        &context,
                        "mal",
                        &mal_id,
                        number,
                        (imdb_from_content, season, episode.or(Some(number))),
                    )
                    .await
                }
                SkipIntervalLookup::Kitsu {
                    kitsu_id,
                    episode: number,
                } => {
                    self.anime_intervals(
                        &context,
                        "kitsu",
                        &kitsu_id,
                        number,
                        (imdb_from_content, season, episode.or(Some(number))),
                    )
                    .await
                }
            }
        };
        tokio::time::timeout(
            Duration::from_millis(nuvio_player::skip_sources::SKIP_INTERVAL_RESOLVE_TIMEOUT_MS),
            lookup_future,
        )
        .await
        .unwrap_or_default()
    }
}

/// `imdbFromContent` (`PlayerScreenRuntimeEffects.kt:714-719`): the title's IMDb id, else the one its
/// meta names, which only the MAL and Kitsu lookups use (KEY-03).
pub(crate) async fn imdb_from_content(
    api: &ApiState,
    parent_meta_type: &str,
    parent_meta_id: &str,
    video_id: &str,
    season: Option<i32>,
    episode: Option<i32>,
) -> Option<String> {
    if parent_meta_id.starts_with("tt") {
        return Some(parent_meta_id.to_string());
    }
    let lookup = nuvio_player::skip_sources::resolve_skip_interval_lookup(Some(video_id), season, episode)?;
    if matches!(lookup, SkipIntervalLookup::Imdb { .. }) {
        return None;
    }
    tokio::time::timeout(
        Duration::from_millis(nuvio_player::skip_sources::SKIP_INTERVAL_RESOLVE_TIMEOUT_MS),
        crate::api::playing_meta_imdb_id(api, parent_meta_type, parent_meta_id),
    )
    .await
    .ok()
    .flatten()
}

/// `SkipIntroApi.submitIntro`: only with submissions on and an API key.
pub(crate) async fn submit_intro(
    api: &ApiState,
    settings: &SkipSegmentsSettings,
    request: &SubmitIntroRequest,
) -> bool {
    let key = settings.intro_db_api_key.trim();
    let Some(base_url) = crate::api::introdb_base_url() else {
        return false;
    };
    if !settings.intro_submit_enabled || key.is_empty() {
        return false;
    }
    let Ok(body) = serde_json::to_string(request) else {
        return false;
    };
    let context = Context {
        api,
        settings,
        introdb_url: Some(base_url.clone()),
    };
    matches!(
        context
            .post(
                &format!("{}/submit", base_url.trim_end_matches('/')),
                &introdb_headers(key),
                &body
            )
            .await,
        Some((200 | 201, _))
    )
}

fn introdb_headers(key: &str) -> [(String, String); 2] {
    [
        ("Authorization".to_string(), format!("Bearer {key}")),
        ("Content-Type".to_string(), "application/json".to_string()),
    ]
}

/// `SkipIntroApi.verifyIntroDbApiKey`: an empty submission the server rejects for its payload.
pub(crate) async fn verify_introdb_api_key(api: &ApiState, key: &str) -> bool {
    let key = key.trim();
    let Some(base_url) = crate::api::introdb_base_url() else {
        return false;
    };
    if key.is_empty() {
        return false;
    }
    let settings = SkipSegmentsSettings::default();
    let context = Context {
        api,
        settings: &settings,
        introdb_url: Some(base_url.clone()),
    };
    context
        .post(
            &format!("{}/submit", base_url.trim_end_matches('/')),
            &introdb_headers(key),
            "{}",
        )
        .await
        .is_some_and(|(status, _)| introdb_key_valid_status(status))
}

/// The IntroDB API key dialog's check (`SkipIntroRepository.verifyIntroDbApiKey`).
#[tauri::command]
pub async fn introdb_api_key_verify(state: crate::auth::ActiveApi, key: String) -> bool {
    verify_introdb_api_key(&state, &key).await
}

/// The submit dialog's `SkipIntroRepository.submitIntro` (`segmentType` is `intro`, `recap` or
/// `outro`).
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn introdb_submit_segment(
    state: crate::auth::ActiveApi,
    imdb_id: String,
    season: i32,
    episode: i32,
    start_sec: f64,
    end_sec: f64,
    segment_type: String,
) -> Result<bool, String> {
    let settings = crate::api::load_skip_segments_settings(&state)?;
    let request = SubmitIntroRequest::new(&imdb_id, season, episode, start_sec, end_sec, &segment_type);
    Ok(submit_intro(&state, &settings, &request).await)
}
