//! `TmdbMetadataService`: TMDB enrichment of addon metadata (`enrichMeta`, `applyEnrichment`)
//! and the TMDB-only meta for `tmdb:` ids (`fetchStandaloneMeta`). Person pages, entity browse
//! and the localized rail backdrops arrive with their screens.

use indexmap::IndexMap;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Mutex;

use futures::future::join_all;
use nuvio_core::meta::{
    MetaCompany, MetaDetails, MetaPerson, MetaPreview, MetaTrailer, MoreLikeThisSource, PosterShape,
};
use serde::Deserialize;
use serde::de::DeserializeOwned;

use super::age_ratings::preferred_age_rating_regions;
use super::images::{TmdbImagesResponse, select_best_localized_image_path, tmdb_image_languages};
use super::service::{TmdbService, normalize_media_type};
use super::settings::{TmdbSettings, normalize_tmdb_language};

/// `Res.string.generic_trailer`.
const GENERIC_TRAILER: &str = "Trailer";
/// `Res.string.person_role_creator` / `_director` / `_writer`.
const PERSON_ROLE_CREATOR: &str = "Creator";
const PERSON_ROLE_DIRECTOR: &str = "Director";
const PERSON_ROLE_WRITER: &str = "Writer";

/// `Res.string.trailer_season_label` (`Season %1$d - %2$s`), as a `ui_text` marker the UI shows
/// in its language.
fn trailer_season_label(season: i32, name: &str) -> String {
    nuvio_core::ui_text::marker_with("trailer_season_label", &[&season.to_string(), name])
}

/// A collection's name and movies.
type Collection = (Option<String>, Vec<MetaPreview>);

/// Episode enrichment keyed by `(season, episode)`.
pub type EpisodeMap = HashMap<(i32, i32), TmdbEpisodeEnrichment>;

/// `TmdbEnrichment`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TmdbEnrichment {
    pub original_title: Option<String>,
    pub localized_title: Option<String>,
    pub description: Option<String>,
    pub genres: Vec<String>,
    pub backdrop: Option<String>,
    pub logo: Option<String>,
    pub poster: Option<String>,
    pub people: Vec<MetaPerson>,
    pub director: Vec<String>,
    pub writer: Vec<String>,
    pub release_info: Option<String>,
    pub last_air_date: Option<String>,
    pub rating: Option<f64>,
    pub runtime_minutes: Option<i32>,
    pub age_rating: Option<String>,
    pub status: Option<String>,
    pub countries: Vec<String>,
    pub language: Option<String>,
    pub production_companies: Vec<MetaCompany>,
    pub networks: Vec<MetaCompany>,
    pub collection_name: Option<String>,
    pub collection_items: Vec<MetaPreview>,
    pub more_like_this: Vec<MetaPreview>,
    pub trailers: Vec<MetaTrailer>,
}

impl TmdbEnrichment {
    /// `hasContent` (the original title and collection name alone do not count).
    pub fn has_content(&self) -> bool {
        self.localized_title.is_some()
            || self.description.is_some()
            || !self.genres.is_empty()
            || self.backdrop.is_some()
            || self.logo.is_some()
            || self.poster.is_some()
            || !self.people.is_empty()
            || !self.director.is_empty()
            || !self.writer.is_empty()
            || self.release_info.is_some()
            || self.last_air_date.is_some()
            || self.rating.is_some()
            || self.runtime_minutes.is_some()
            || self.age_rating.is_some()
            || self.status.is_some()
            || !self.countries.is_empty()
            || self.language.is_some()
            || !self.production_companies.is_empty()
            || !self.networks.is_empty()
            || !self.collection_items.is_empty()
            || !self.more_like_this.is_empty()
            || !self.trailers.is_empty()
    }
}

/// `TmdbEpisodeEnrichment`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TmdbEpisodeEnrichment {
    pub title: Option<String>,
    pub overview: Option<String>,
    pub thumbnail: Option<String>,
    pub season_poster: Option<String>,
    pub air_date: Option<String>,
    pub runtime_minutes: Option<i32>,
}

/// `TmdbMetadataService`. The caches live for the process, like the upstream object.
pub struct TmdbMetadataService {
    tmdb: TmdbService,
    enrichment_cache: Mutex<IndexMap<String, TmdbEnrichment>>,
    episode_cache: Mutex<HashMap<String, EpisodeMap>>,
    more_like_this_cache: Mutex<HashMap<String, Vec<MetaPreview>>>,
    collection_cache: Mutex<HashMap<String, Collection>>,
    trailer_cache: Mutex<HashMap<String, Vec<MetaTrailer>>>,
    /// `backdropCache`: insertion-ordered, the oldest entry dropped past 256.
    backdrop_cache: Mutex<BackdropCache>,
    /// `backdropRequests = Semaphore(4)`.
    backdrop_requests: tokio::sync::Semaphore,
    /// `personCache`.
    person_cache: Mutex<HashMap<String, person::PersonDetail>>,
    /// `entityBrowseCache`, `entityHeaderCache`, `entityRailCache`.
    entity_browse_cache: Mutex<HashMap<String, entity::TmdbEntityBrowseData>>,
    entity_header_cache: Mutex<HashMap<String, entity::TmdbEntityHeader>>,
    entity_rail_cache: Mutex<HashMap<String, Vec<MetaPreview>>>,
}

#[derive(Default)]
struct BackdropCache {
    entries: HashMap<String, Option<String>>,
    order: VecDeque<String>,
}

const BACKDROP_CACHE_LIMIT: usize = 256;
const BACKDROP_REQUEST_PERMITS: usize = 4;

impl TmdbMetadataService {
    pub fn new(tmdb: TmdbService) -> Self {
        Self {
            tmdb,
            enrichment_cache: Mutex::new(IndexMap::new()),
            episode_cache: Mutex::new(HashMap::new()),
            more_like_this_cache: Mutex::new(HashMap::new()),
            collection_cache: Mutex::new(HashMap::new()),
            trailer_cache: Mutex::new(HashMap::new()),
            backdrop_cache: Mutex::new(BackdropCache::default()),
            backdrop_requests: tokio::sync::Semaphore::new(BACKDROP_REQUEST_PERMITS),
            person_cache: Mutex::new(HashMap::new()),
            entity_browse_cache: Mutex::new(HashMap::new()),
            entity_header_cache: Mutex::new(HashMap::new()),
            entity_rail_cache: Mutex::new(HashMap::new()),
        }
    }

    /// Isolation/diagnostics only: entry counts and serialized-size estimates for each map.
    pub fn memory_stats(&self) -> Vec<(&'static str, usize, usize)> {
        fn json_len<T: serde::Serialize>(value: &T) -> usize {
            serde_json::to_vec(value)
                .map(|bytes| bytes.len())
                .unwrap_or(std::mem::size_of::<T>())
        }
        fn text_len(value: &Option<String>) -> usize {
            value.as_ref().map_or(0, |text| text.len() + 24)
        }
        fn episode_len(map: &EpisodeMap) -> usize {
            map.iter()
                .map(|((_season, _episode), value)| {
                    16 + 24
                        + text_len(&value.title)
                        + text_len(&value.overview)
                        + text_len(&value.thumbnail)
                        + text_len(&value.season_poster)
                        + text_len(&value.air_date)
                        + 32
                })
                .sum()
        }
        fn enrichment_len(value: &TmdbEnrichment) -> usize {
            std::mem::size_of::<TmdbEnrichment>()
                + text_len(&value.original_title)
                + text_len(&value.localized_title)
                + text_len(&value.description)
                + text_len(&value.backdrop)
                + text_len(&value.logo)
                + text_len(&value.poster)
                + text_len(&value.release_info)
                + text_len(&value.last_air_date)
                + text_len(&value.age_rating)
                + text_len(&value.status)
                + text_len(&value.language)
                + value
                    .genres
                    .iter()
                    .chain(value.director.iter())
                    .chain(value.writer.iter())
                    .chain(value.countries.iter())
                    .map(|text| text.len() + 24)
                    .sum::<usize>()
                + json_len(&value.people)
                + json_len(&value.production_companies)
                + json_len(&value.networks)
                + json_len(&value.collection_items)
                + json_len(&value.more_like_this)
                + json_len(&value.trailers)
        }
        let mut stats = Vec::new();
        if let Ok(cache) = self.enrichment_cache.lock() {
            let entries = cache.len();
            let bytes = cache
                .iter()
                .map(|(key, value)| key.len() + 24 + enrichment_len(value))
                .sum();
            stats.push(("tmdb.enrichment", entries, bytes));
        }
        if let Ok(cache) = self.episode_cache.lock() {
            let entries = cache.len();
            let bytes = cache
                .iter()
                .map(|(key, value)| key.len() + 24 + episode_len(value))
                .sum();
            stats.push(("tmdb.episode", entries, bytes));
        }
        if let Ok(cache) = self.more_like_this_cache.lock() {
            let entries = cache.len();
            let bytes = cache
                .iter()
                .map(|(key, value)| key.len() + 24 + json_len(value))
                .sum();
            stats.push(("tmdb.more_like_this", entries, bytes));
        }
        if let Ok(cache) = self.collection_cache.lock() {
            let entries = cache.len();
            let bytes = cache
                .iter()
                .map(|(key, value)| {
                    key.len() + 24 + value.0.as_ref().map_or(0, |name| name.len() + 24) + json_len(&value.1)
                })
                .sum();
            stats.push(("tmdb.collection", entries, bytes));
        }
        if let Ok(cache) = self.trailer_cache.lock() {
            let entries = cache.len();
            let bytes = cache
                .iter()
                .map(|(key, value)| key.len() + 24 + json_len(value))
                .sum();
            stats.push(("tmdb.trailer", entries, bytes));
        }
        if let Ok(cache) = self.backdrop_cache.lock() {
            let entries = cache.entries.len();
            let bytes = cache
                .entries
                .iter()
                .map(|(key, value)| key.len() + 24 + value.as_ref().map_or(0, |url| url.len() + 24))
                .sum();
            stats.push(("tmdb.backdrop", entries, bytes));
        }
        if let Ok(cache) = self.person_cache.lock() {
            let entries = cache.len();
            let bytes = cache
                .iter()
                .map(|(key, value)| key.len() + 24 + json_len(value))
                .sum();
            stats.push(("tmdb.person", entries, bytes));
        }
        if let Ok(cache) = self.entity_browse_cache.lock() {
            let entries = cache.len();
            let bytes = cache
                .iter()
                .map(|(key, value)| key.len() + 24 + json_len(value))
                .sum();
            stats.push(("tmdb.entity_browse", entries, bytes));
        }
        if let Ok(cache) = self.entity_header_cache.lock() {
            let entries = cache.len();
            let bytes = cache
                .iter()
                .map(|(key, value)| key.len() + 24 + json_len(value))
                .sum();
            stats.push(("tmdb.entity_header", entries, bytes));
        }
        if let Ok(cache) = self.entity_rail_cache.lock() {
            let entries = cache.len();
            let bytes = cache
                .iter()
                .map(|(key, value)| key.len() + 24 + json_len(value))
                .sum();
            stats.push(("tmdb.entity_rail", entries, bytes));
        }
        stats
    }

    /// `fetchLocalizedBackdrop`: the best backdrop for `language` (`w1280`), for the landscape
    /// cards of the details poster rails. At most four requests at a time; the result (also
    /// `None`) is cached per TMDB id, media type and language.
    /// `cachedOriginalTitle`: the original title of a cached TMDB enrichment, if any.
    pub fn cached_original_title(&self, tmdb_id: &str, kind: &str) -> Option<String> {
        let media_type = normalize_media_type(kind);
        let prefix = format!("{tmdb_id}:{media_type}:");
        self.enrichment_cache
            .lock()
            .ok()?
            .iter()
            .find(|(key, _)| key.starts_with(&prefix))
            .and_then(|(_, enrichment)| enrichment.original_title.clone())
    }

    pub async fn fetch_localized_backdrop(
        &self,
        api_key: &str,
        id: &str,
        kind: &str,
        language: &str,
    ) -> Option<String> {
        let media_type = normalize_media_type(kind);
        if media_type != "movie" && media_type != "tv" {
            return None;
        }
        let language = normalize_tmdb_language(Some(language));
        let _permit = self.backdrop_requests.acquire().await.ok()?;
        let tmdb_id = self.tmdb.ensure_tmdb_id(api_key, id, &media_type, None).await?;
        let cache_key = format!("{tmdb_id}:{media_type}:{language}");
        if let Some(cached) = self
            .backdrop_cache
            .lock()
            .expect("tmdb cache")
            .entries
            .get(&cache_key)
        {
            return cached.clone();
        }
        let images: TmdbImagesResponse = self
            .fetch(
                api_key,
                &format!("{media_type}/{tmdb_id}/images"),
                &[("include_image_language", tmdb_image_languages(&language).as_str())],
            )
            .await?;
        let backdrop = build_image_url(
            select_best_localized_image_path(&images.backdrops, &language).as_deref(),
            "w1280",
        );
        let mut cache = self.backdrop_cache.lock().expect("tmdb cache");
        if cache
            .entries
            .insert(cache_key.clone(), backdrop.clone())
            .is_none()
        {
            cache.order.push_back(cache_key);
        }
        if cache.entries.len() > BACKDROP_CACHE_LIMIT
            && let Some(oldest) = cache.order.pop_front()
        {
            cache.entries.remove(&oldest);
        }
        backdrop
    }

    /// The `TmdbService` id resolution this service uses.
    pub fn ids(&self) -> &TmdbService {
        &self.tmdb
    }

    /// `fetch`: nothing without an API key.
    async fn fetch<T: DeserializeOwned>(
        &self,
        api_key: &str,
        endpoint: &str,
        query: &[(&str, &str)],
    ) -> Option<T> {
        if api_key.trim().is_empty() {
            return None;
        }
        self.tmdb.fetch(endpoint, api_key, query).await
    }

    /// `enrichMeta`. `tmdb_preferred_more_like_this` is `TrackingSettingsRepository`'s
    /// `moreLikeThisSource == TMDB`.
    pub async fn enrich_meta(
        &self,
        meta: MetaDetails,
        fallback_item_id: &str,
        settings: &TmdbSettings,
        api_key: &str,
        tmdb_preferred_more_like_this: bool,
    ) -> MetaDetails {
        if !settings.enabled {
            return meta;
        }
        let tmdb_type = normalize_meta_type(&meta.kind);
        let imdb_id = meta.imdb_id.as_deref();
        let tmdb_id = match self
            .tmdb
            .ensure_tmdb_id(api_key, &meta.id, tmdb_type, imdb_id)
            .await
        {
            Some(id) => id,
            None => match self
                .tmdb
                .ensure_tmdb_id(api_key, fallback_item_id, tmdb_type, imdb_id)
                .await
            {
                Some(id) => id,
                None => return meta,
            },
        };

        let needs_episodes = (settings.use_episodes || settings.use_season_posters) && tmdb_type == "tv";
        let mut seasons: Vec<i32> = Vec::new();
        for season in meta.videos.iter().filter_map(|video| video.season) {
            if !seasons.contains(&season) {
                seasons.push(season);
            }
        }
        let (enrichment, episodes) = futures::join!(
            self.fetch_enrichment(api_key, &tmdb_id, tmdb_type, &settings.language, settings),
            async {
                if needs_episodes {
                    self.fetch_episode_enrichment(api_key, &tmdb_id, &seasons, &settings.language)
                        .await
                } else {
                    EpisodeMap::new()
                }
            },
        );

        apply_enrichment(
            meta,
            enrichment.as_ref(),
            &episodes,
            settings,
            tmdb_preferred_more_like_this,
        )
    }

    /// `fetchStandaloneMeta`: a meta built from TMDB alone for a `tmdb:` id.
    pub async fn fetch_standalone_meta(
        &self,
        kind: &str,
        id: &str,
        settings: &TmdbSettings,
        api_key: &str,
    ) -> Option<MetaDetails> {
        let tmdb_id = tmdb_numeric_id(id)?;
        let tmdb_type = normalize_meta_type(kind);
        let enrichment = self
            .fetch_enrichment(
                api_key,
                &tmdb_id.to_string(),
                tmdb_type,
                &settings.language,
                settings,
            )
            .await?;
        Some(build_standalone_meta(kind, id, tmdb_id, &enrichment))
    }

    async fn fetch_enrichment(
        &self,
        api_key: &str,
        tmdb_id: &str,
        media_type: &str,
        language: &str,
        settings: &TmdbSettings,
    ) -> Option<TmdbEnrichment> {
        let language = normalize_tmdb_language(Some(language));
        let cache_key = format!("{tmdb_id}:{media_type}:{language}");
        if let Some(cached) = self.enrichment_cache.lock().expect("tmdb cache").get(&cache_key) {
            return Some(cached.clone());
        }
        let numeric_id: i64 = tmdb_id.parse().ok()?;
        let include_image_language = tmdb_image_languages(&language);
        let lang = language.as_str();
        let movie_or_tv = media_type == "movie" || media_type == "tv";
        let details_endpoint = format!("{media_type}/{numeric_id}");
        let images_endpoint = format!("{media_type}/{numeric_id}/images");

        let (details, credits, images, age_rating, more_like_this, trailers) = futures::join!(
            async {
                self.fetch::<DetailsResponse>(api_key, &details_endpoint, &[("language", lang)])
                    .await
            },
            async {
                if media_type == "tv" {
                    self.fetch::<AggregateCreditsResponse>(
                        api_key,
                        &format!("tv/{numeric_id}/aggregate_credits"),
                        &[("language", lang)],
                    )
                    .await
                    .map(AggregateCreditsResponse::into_standard)
                } else {
                    self.fetch::<CreditsResponse>(
                        api_key,
                        &format!("movie/{numeric_id}/credits"),
                        &[("language", lang)],
                    )
                    .await
                }
            },
            async {
                self.fetch::<TmdbImagesResponse>(
                    api_key,
                    &images_endpoint,
                    &[("include_image_language", include_image_language.as_str())],
                )
                .await
            },
            async {
                if media_type == "tv" {
                    self.fetch::<TvContentRatingsResponse>(
                        api_key,
                        &format!("tv/{numeric_id}/content_ratings"),
                        &[],
                    )
                    .await
                    .and_then(|response| select_tv_age_rating(&response.results, lang))
                } else {
                    self.fetch::<MovieReleaseDatesResponse>(
                        api_key,
                        &format!("movie/{numeric_id}/release_dates"),
                        &[],
                    )
                    .await
                    .and_then(|response| select_movie_age_rating(&response.results, lang))
                }
            },
            async {
                if settings.use_more_like_this && movie_or_tv {
                    self.fetch_more_like_this(api_key, numeric_id, media_type, lang)
                        .await
                } else {
                    Vec::new()
                }
            },
            async {
                if settings.use_trailers && movie_or_tv {
                    self.fetch_trailers(api_key, numeric_id, media_type, lang).await
                } else {
                    Vec::new()
                }
            },
        );

        let details = details?;
        let english_fallback_names = self
            .fetch_english_fallback_names(api_key, numeric_id, media_type, lang, &details, credits.as_ref())
            .await;

        let genres = details
            .genres
            .iter()
            .filter_map(|genre| non_blank(genre.name.as_deref()))
            .collect();
        let localized_title =
            non_blank(details.title.as_deref()).or_else(|| non_blank(details.name.as_deref()));
        let people = build_people(
            &details,
            credits.as_ref(),
            media_type,
            lang,
            &english_fallback_names,
        );
        let directors = build_directors(
            &details,
            credits.as_ref(),
            media_type,
            lang,
            &english_fallback_names,
        );
        let writers = build_writers(
            credits.as_ref(),
            !directors.is_empty(),
            lang,
            &english_fallback_names,
        );
        let last_air_date = non_blank(details.last_air_date.as_deref()).filter(|_| media_type == "tv");
        let mut countries: Vec<String> = details
            .production_countries
            .iter()
            .filter_map(|country| non_blank(country.iso_3166_1.as_deref()))
            .collect();
        if countries.is_empty() {
            countries = details
                .origin_country
                .iter()
                .filter(|country| !country.trim().is_empty())
                .cloned()
                .collect();
        }
        let collection_items = match details.belongs_to_collection.as_ref().and_then(|c| c.id) {
            Some(collection_id) if settings.use_collections => {
                self.fetch_collection(api_key, collection_id, lang).await.1
            }
            _ => Vec::new(),
        };
        let logo_path = images
            .as_ref()
            .and_then(|images| select_best_localized_image_path(&images.logos, lang));
        let enrichment = TmdbEnrichment {
            localized_title,
            original_title: details
                .original_title
                .clone()
                .or_else(|| details.original_name.clone()),
            description: non_blank(details.overview.as_deref()),
            genres,
            backdrop: build_image_url(details.backdrop_path.as_deref(), "w1280"),
            logo: build_image_url(logo_path.as_deref(), "w500"),
            poster: build_image_url(details.poster_path.as_deref(), "w500"),
            people,
            director: directors,
            writer: writers,
            release_info: details
                .release_date
                .clone()
                .or_else(|| details.first_air_date.clone()),
            last_air_date,
            rating: details.vote_average,
            runtime_minutes: details
                .runtime
                .or_else(|| details.episode_run_time.first().copied()),
            age_rating,
            status: non_blank(details.status.as_deref()),
            countries,
            language: non_blank(details.original_language.as_deref()),
            production_companies: details
                .production_companies
                .iter()
                .filter_map(to_meta_company)
                .collect(),
            networks: details.networks.iter().filter_map(to_meta_company).collect(),
            collection_name: details
                .belongs_to_collection
                .as_ref()
                .and_then(|collection| non_blank(collection.name.as_deref())),
            collection_items,
            more_like_this,
            trailers,
        };

        if !enrichment.has_content() {
            return None;
        }
        self.enrichment_cache
            .lock()
            .expect("tmdb cache")
            .insert(cache_key, enrichment.clone());
        Some(enrichment)
    }

    async fn fetch_english_fallback_names(
        &self,
        api_key: &str,
        numeric_id: i64,
        media_type: &str,
        language: &str,
        details: &DetailsResponse,
        credits: Option<&CreditsResponse>,
    ) -> HashMap<i64, String> {
        if ["en", "ja", "ko", "zh"]
            .iter()
            .any(|prefix| language.starts_with(prefix))
        {
            return HashMap::new();
        }
        let needs_fallback = credits.is_some_and(|credits| {
            credits.cast.iter().any(|member| {
                person_name_needs_english_fallback(member.name.as_deref(), member.original_name.as_deref())
            }) || credits.crew.iter().any(|member| {
                person_name_needs_english_fallback(member.name.as_deref(), member.original_name.as_deref())
            })
        }) || details.created_by.iter().any(|creator| {
            person_name_needs_english_fallback(creator.name.as_deref(), creator.original_name.as_deref())
        });
        if !needs_fallback {
            return HashMap::new();
        }

        let english_credits: Option<CreditsResponse> = self
            .fetch(
                api_key,
                &format!("{media_type}/{numeric_id}/credits"),
                &[("language", "en-US")],
            )
            .await;
        let english_tv_details: Option<DetailsResponse> =
            if media_type == "tv" && !details.created_by.is_empty() {
                self.fetch(api_key, &format!("tv/{numeric_id}"), &[("language", "en-US")])
                    .await
            } else {
                None
            };
        let mut names = HashMap::new();
        let mut put = |id: Option<i64>, name: Option<&str>| {
            if let (Some(id), Some(name)) = (id, non_blank(name)) {
                names.insert(id, name);
            }
        };
        if let Some(credits) = &english_credits {
            credits
                .cast
                .iter()
                .for_each(|member| put(member.id, member.name.as_deref()));
            credits
                .crew
                .iter()
                .for_each(|member| put(member.id, member.name.as_deref()));
        }
        if let Some(details) = &english_tv_details {
            details
                .created_by
                .iter()
                .for_each(|creator| put(creator.id, creator.name.as_deref()));
        }
        names
    }

    async fn fetch_episode_enrichment(
        &self,
        api_key: &str,
        tmdb_id: &str,
        season_numbers: &[i32],
        language: &str,
    ) -> EpisodeMap {
        let language = normalize_tmdb_language(Some(language));
        let Ok(numeric_id) = tmdb_id.parse::<i64>() else {
            return EpisodeMap::new();
        };
        let mut seasons = season_numbers.to_vec();
        seasons.sort_unstable();
        seasons.dedup();
        if seasons.is_empty() {
            return EpisodeMap::new();
        }
        let seasons_key = seasons.iter().map(i32::to_string).collect::<Vec<_>>().join(",");
        let cache_key = format!("{numeric_id}:{seasons_key}:{language}");
        if let Some(cached) = self.episode_cache.lock().expect("tmdb cache").get(&cache_key) {
            return cached.clone();
        }

        let per_season = join_all(seasons.iter().map(|&season| {
            let language = language.as_str();
            async move {
                let Some(details) = self
                    .fetch::<SeasonDetailsResponse>(
                        api_key,
                        &format!("tv/{numeric_id}/season/{season}"),
                        &[("language", language)],
                    )
                    .await
                else {
                    return Vec::new();
                };
                let season_poster = build_image_url(details.poster_path.as_deref(), "w500");
                details
                    .episodes
                    .iter()
                    .filter_map(|episode| {
                        let number = episode.episode_number?;
                        Some((
                            (season, number),
                            TmdbEpisodeEnrichment {
                                title: non_blank(episode.name.as_deref()),
                                overview: non_blank(episode.overview.as_deref()),
                                thumbnail: build_image_url(episode.still_path.as_deref(), "w500"),
                                season_poster: season_poster.clone(),
                                air_date: non_blank(episode.air_date.as_deref()),
                                runtime_minutes: episode.runtime,
                            },
                        ))
                    })
                    .collect::<Vec<_>>()
            }
        }))
        .await;

        let merged: EpisodeMap = per_season.into_iter().flatten().collect();
        if !merged.is_empty() {
            self.episode_cache
                .lock()
                .expect("tmdb cache")
                .insert(cache_key, merged.clone());
        }
        merged
    }

    async fn fetch_more_like_this(
        &self,
        api_key: &str,
        tmdb_id: i64,
        media_type: &str,
        language: &str,
    ) -> Vec<MetaPreview> {
        let cache_key = format!("{tmdb_id}:{media_type}:{language}:recommendations");
        if let Some(cached) = self
            .more_like_this_cache
            .lock()
            .expect("tmdb cache")
            .get(&cache_key)
        {
            return cached.clone();
        }
        let Some(response) = self
            .fetch::<RecommendationResponse>(
                api_key,
                &format!("{media_type}/{tmdb_id}/recommendations"),
                &[("language", language)],
            )
            .await
        else {
            return Vec::new();
        };

        let items: Vec<MetaPreview> = response
            .results
            .iter()
            .filter(|item| item.id > 0)
            .filter_map(|item| {
                let kind = match item.media_type.as_deref().map(str::to_lowercase).as_deref() {
                    Some("tv") => "series",
                    Some("movie") => "movie",
                    _ if media_type == "tv" => "series",
                    _ => "movie",
                };
                let name = non_blank(item.title.as_deref())
                    .or_else(|| non_blank(item.name.as_deref()))
                    .or_else(|| non_blank(item.original_title.as_deref()))
                    .or_else(|| non_blank(item.original_name.as_deref()))?;
                let raw_release_date = item.release_date.clone().or_else(|| item.first_air_date.clone());
                Some(MetaPreview {
                    id: format!("tmdb:{}", item.id),
                    kind: kind.into(),
                    name,
                    poster: build_image_url(item.poster_path.as_deref(), "w500")
                        .or_else(|| build_image_url(item.backdrop_path.as_deref(), "w780")),
                    banner: build_image_url(item.backdrop_path.as_deref(), "w1280"),
                    poster_shape: PosterShape::Poster,
                    description: non_blank(item.overview.as_deref()),
                    release_info: raw_release_date
                        .as_deref()
                        .map(|date| date.chars().take(4).collect()),
                    raw_release_date,
                    imdb_rating: item.vote_average.map(format_rating),
                    ..MetaPreview::default()
                })
            })
            .take(12)
            .collect();

        self.more_like_this_cache
            .lock()
            .expect("tmdb cache")
            .insert(cache_key, items.clone());
        items
    }

    async fn fetch_collection(&self, api_key: &str, collection_id: i64, language: &str) -> Collection {
        let cache_key = format!("{collection_id}:{language}:collection");
        if let Some(cached) = self.collection_cache.lock().expect("tmdb cache").get(&cache_key) {
            return cached.clone();
        }
        let Some(response) = self
            .fetch::<CollectionResponse>(
                api_key,
                &format!("collection/{collection_id}"),
                &[("language", language)],
            )
            .await
        else {
            return (None, Vec::new());
        };

        let mut parts: Vec<&CollectionPart> = response.parts.iter().collect();
        parts.sort_by(|a, b| sort_date(a).cmp(sort_date(b)));
        let items = parts
            .into_iter()
            .filter_map(|part| {
                let name = non_blank(part.title.as_deref())?;
                Some(MetaPreview {
                    id: format!("tmdb:{}", part.id),
                    kind: "movie".into(),
                    name,
                    poster: build_image_url(part.backdrop_path.as_deref(), "w780")
                        .or_else(|| build_image_url(part.poster_path.as_deref(), "w500")),
                    banner: build_image_url(part.backdrop_path.as_deref(), "w1280"),
                    poster_shape: PosterShape::Landscape,
                    description: non_blank(part.overview.as_deref()),
                    release_info: part
                        .release_date
                        .as_deref()
                        .map(|date| date.chars().take(4).collect()),
                    raw_release_date: part.release_date.clone(),
                    imdb_rating: part.vote_average.map(format_rating),
                    ..MetaPreview::default()
                })
            })
            .collect();

        let result = (non_blank(response.name.as_deref()), items);
        self.collection_cache
            .lock()
            .expect("tmdb cache")
            .insert(cache_key, result.clone());
        result
    }

    async fn fetch_trailers(
        &self,
        api_key: &str,
        tmdb_id: i64,
        media_type: &str,
        language: &str,
    ) -> Vec<MetaTrailer> {
        let cache_key = format!("{tmdb_id}:{media_type}:{language}:trailers");
        if let Some(cached) = self.trailer_cache.lock().expect("tmdb cache").get(&cache_key) {
            return cached.clone();
        }

        let mut all_videos: Vec<MetaTrailer> = self
            .fetch_tmdb_videos(api_key, &format!("{media_type}/{tmdb_id}/videos"), language)
            .await
            .into_iter()
            .map(|video| {
                let display_name = video.name.clone();
                video.into_meta_trailer(None, display_name)
            })
            .collect();

        if media_type == "tv" {
            let details: Option<DetailsResponse> = self
                .fetch(api_key, &format!("tv/{tmdb_id}"), &[("language", language)])
                .await;
            let season_count = details.and_then(|d| d.number_of_seasons).unwrap_or(0).max(0);
            if season_count > 0 {
                let season_videos = join_all((1..=season_count).map(|season| async move {
                    (
                        season,
                        self.fetch_tmdb_videos(
                            api_key,
                            &format!("tv/{tmdb_id}/season/{season}/videos"),
                            language,
                        )
                        .await,
                    )
                }))
                .await;
                for (season, videos) in season_videos {
                    for video in videos {
                        let label = trailer_season_label(season, video.name.as_deref().unwrap_or_default());
                        all_videos.push(video.into_meta_trailer(Some(season), Some(label)));
                    }
                }
            }
        }

        let preferred_language = language.split('-').next().unwrap_or_default().to_lowercase();
        let mut seen_keys = HashSet::new();
        let mut categories: Vec<(String, Vec<MetaTrailer>)> = Vec::new();
        for trailer in all_videos {
            if !trailer.site.eq_ignore_ascii_case("YouTube") || trailer.key.trim().is_empty() {
                continue;
            }
            if !seen_keys.insert(trailer.key.clone()) {
                continue;
            }
            let category = if trailer.kind.trim().is_empty() {
                GENERIC_TRAILER.to_owned()
            } else {
                trailer.kind.clone()
            };
            match categories.iter_mut().find(|(name, _)| *name == category) {
                Some((_, list)) => list.push(trailer),
                None => categories.push((category, vec![trailer])),
            }
        }

        let language_rank = |trailer: &MetaTrailer| -> u8 {
            match trailer
                .iso_639_1
                .as_deref()
                .map(|lang| lang.trim().to_lowercase())
            {
                Some(lang) if lang == preferred_language => 0,
                Some(lang) if lang == "en" => 1,
                _ => 2,
            }
        };
        for (_, trailers) in &mut categories {
            trailers.sort_by(|a, b| {
                u8::from(a.season_number.is_none())
                    .cmp(&u8::from(b.season_number.is_none()))
                    .then_with(|| {
                        b.season_number
                            .unwrap_or(i32::MIN)
                            .cmp(&a.season_number.unwrap_or(i32::MIN))
                    })
                    .then_with(|| language_rank(a).cmp(&language_rank(b)))
                    .then_with(|| b.official.cmp(&a.official))
                    .then_with(|| {
                        b.published_at
                            .as_deref()
                            .unwrap_or_default()
                            .cmp(a.published_at.as_deref().unwrap_or_default())
                    })
            });
        }
        let category_rank = |(name, trailers): &(String, Vec<MetaTrailer>)| -> u8 {
            if name.to_lowercase() == GENERIC_TRAILER.to_lowercase() {
                0
            } else if trailers.iter().any(|trailer| trailer.official) {
                1
            } else {
                2
            }
        };
        categories.sort_by(|a, b| {
            category_rank(a)
                .cmp(&category_rank(b))
                .then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase()))
        });

        let result: Vec<MetaTrailer> = categories.into_iter().flat_map(|(_, list)| list).collect();
        self.trailer_cache
            .lock()
            .expect("tmdb cache")
            .insert(cache_key, result.clone());
        result
    }

    async fn fetch_tmdb_videos(&self, api_key: &str, endpoint: &str, language: &str) -> Vec<VideoResult> {
        self.fetch::<VideosResponse>(api_key, endpoint, &[("language", language)])
            .await
            .map(|response| response.results)
            .unwrap_or_default()
    }
}

/// `buildStandaloneMeta`.
pub fn build_standalone_meta(kind: &str, id: &str, tmdb_id: i64, enrichment: &TmdbEnrichment) -> MetaDetails {
    let enrichment = enrichment.clone();
    MetaDetails {
        id: id.to_owned(),
        kind: kind.to_owned(),
        name: enrichment
            .localized_title
            .unwrap_or_else(|| format!("TMDB {tmdb_id}")),
        poster: enrichment.poster,
        background: enrichment.backdrop,
        logo: enrichment.logo,
        description: enrichment.description,
        release_info: enrichment.release_info,
        last_air_date: enrichment.last_air_date,
        status: enrichment.status,
        imdb_rating: enrichment.rating.map(format_rating),
        age_rating: enrichment.age_rating,
        runtime: enrichment.runtime_minutes.map(format_runtime),
        genres: enrichment.genres,
        director: enrichment.director,
        writer: enrichment.writer,
        cast: enrichment.people,
        production_companies: enrichment.production_companies,
        networks: enrichment.networks,
        country: (!enrichment.countries.is_empty()).then(|| enrichment.countries.join(", ")),
        language: enrichment.language,
        more_like_this_source: (!enrichment.more_like_this.is_empty()).then_some(MoreLikeThisSource::Tmdb),
        more_like_this: enrichment.more_like_this,
        collection_name: enrichment.collection_name,
        collection_items: enrichment.collection_items,
        trailers: enrichment.trailers,
        ..MetaDetails::default()
    }
}

/// `applyEnrichment`: each enabled settings group replaces its fields. Release dates always stay
/// the addon's.
pub fn apply_enrichment(
    meta: MetaDetails,
    enrichment: Option<&TmdbEnrichment>,
    episode_map: &EpisodeMap,
    settings: &TmdbSettings,
    tmdb_preferred_more_like_this: bool,
) -> MetaDetails {
    if enrichment.is_none() && episode_map.is_empty() {
        return meta;
    }
    let mut updated = meta;

    if let Some(enrichment) = enrichment {
        if settings.use_artwork {
            updated.background = enrichment.backdrop.clone().or(updated.background);
            updated.poster = enrichment.poster.clone().or(updated.poster);
            updated.logo = enrichment.logo.clone().or(updated.logo);
        }
        if settings.use_basic_info {
            updated.name = enrichment.localized_title.clone().unwrap_or(updated.name);
            updated.description = enrichment.description.clone().or(updated.description);
            updated.imdb_rating = updated
                .imdb_rating
                .filter(|rating| !rating.trim().is_empty())
                .or_else(|| enrichment.rating.map(format_rating));
            if !enrichment.genres.is_empty() {
                updated.genres = enrichment.genres.clone();
            }
        }
        if settings.use_details {
            updated.status = enrichment.status.clone().or(updated.status);
            updated.age_rating = enrichment.age_rating.clone().or(updated.age_rating);
            updated.runtime = enrichment.runtime_minutes.map(format_runtime).or(updated.runtime);
            if !enrichment.countries.is_empty() {
                updated.country = Some(enrichment.countries.join(", "));
            }
            updated.language = enrichment.language.clone().or(updated.language);
        }
        if settings.use_credits {
            if !enrichment.director.is_empty() {
                updated.director = enrichment.director.clone();
            }
            if !enrichment.writer.is_empty() {
                updated.writer = enrichment.writer.clone();
            }
            if !enrichment.people.is_empty() {
                updated.cast = enrichment.people.clone();
            }
        }
        if settings.use_productions && !enrichment.production_companies.is_empty() {
            updated.production_companies = enrichment.production_companies.clone();
        }
        if settings.use_networks && !enrichment.networks.is_empty() {
            updated.networks = enrichment.networks.clone();
        }
    }

    if !episode_map.is_empty() {
        for video in &mut updated.videos {
            let (Some(season), Some(episode)) = (video.season, video.episode) else {
                continue;
            };
            let Some(episode) = episode_map.get(&(season, episode)) else {
                continue;
            };
            if settings.use_episodes {
                if let Some(title) = &episode.title {
                    video.title = title.clone();
                }
                video.overview = episode.overview.clone().or(video.overview.take());
                video.thumbnail = episode.thumbnail.clone().or(video.thumbnail.take());
                video.runtime = episode.runtime_minutes.or(video.runtime);
            }
            if settings.use_season_posters {
                video.season_poster = episode.season_poster.clone().or(video.season_poster.take());
            }
        }
    }

    if let Some(enrichment) = enrichment {
        if settings.use_more_like_this && (tmdb_preferred_more_like_this || updated.more_like_this.is_empty())
        {
            updated.more_like_this = enrichment.more_like_this.clone();
            updated.more_like_this_source =
                (!enrichment.more_like_this.is_empty()).then_some(MoreLikeThisSource::Tmdb);
        }
        if settings.use_collections {
            updated.collection_name = enrichment.collection_name.clone();
            updated.collection_items = enrichment.collection_items.clone();
        }
        if settings.use_trailers && !enrichment.trailers.is_empty() {
            let mut seen = HashSet::new();
            updated.trailers = enrichment
                .trailers
                .iter()
                .cloned()
                .chain(std::mem::take(&mut updated.trailers))
                .filter(|trailer| seen.insert(trailer.key.clone()))
                .collect();
        }
    }

    updated
}

/// The numeric id of a `tmdb:<id>[:…]` meta id (`resolveMetaLookupId`, `fetchStandaloneMeta`).
pub fn tmdb_numeric_id(id: &str) -> Option<i64> {
    let prefix = id.get(..5)?;
    if !prefix.eq_ignore_ascii_case("tmdb:") {
        return None;
    }
    id[5..].split(':').next()?.parse().ok()
}

/// `normalizeMetaType`.
fn normalize_meta_type(kind: &str) -> &'static str {
    match kind.trim().to_lowercase().as_str() {
        "series" | "tv" | "show" | "tvshow" => "tv",
        _ => "movie",
    }
}

/// `containsCjkOrHangul`.
pub fn contains_cjk_or_hangul(text: &str) -> bool {
    text.chars().any(|ch| {
        ('\u{3040}'..='\u{30FF}').contains(&ch)
            || ('\u{4E00}'..='\u{9FFF}').contains(&ch)
            || ('\u{3400}'..='\u{4DBF}').contains(&ch)
            || ('\u{AC00}'..='\u{D7AF}').contains(&ch)
            || ('\u{1100}'..='\u{11FF}').contains(&ch)
            || ('\u{3130}'..='\u{318F}').contains(&ch)
    })
}

/// `resolvePersonName`: a CJK or Hangul name falls back to a Latin original or English name
/// unless the user's language is Japanese, Korean or Chinese.
pub fn resolve_person_name(
    localized_name: Option<&str>,
    original_name: Option<&str>,
    fallback_english_name: Option<&str>,
    preferred_language: &str,
) -> Option<String> {
    let name = non_blank(localized_name);
    let original = non_blank(original_name);
    let fallback = non_blank(fallback_english_name);
    let Some(name) = name else {
        return original.or(fallback);
    };
    let lang = preferred_language.to_lowercase();
    if lang.starts_with("ja") || lang.starts_with("ko") || lang.starts_with("zh") {
        return Some(name);
    }
    if !contains_cjk_or_hangul(&name) {
        return Some(name);
    }
    if let Some(original) = original
        .as_ref()
        .filter(|original| !contains_cjk_or_hangul(original))
    {
        return Some(original.clone());
    }
    if let Some(fallback) = fallback
        .as_ref()
        .filter(|fallback| !contains_cjk_or_hangul(fallback))
    {
        return Some(fallback.clone());
    }
    Some(fallback.or(original).unwrap_or(name))
}

fn person_name_needs_english_fallback(name: Option<&str>, original_name: Option<&str>) -> bool {
    name.is_some_and(|name| !name.trim().is_empty() && contains_cjk_or_hangul(name))
        && original_name.is_none_or(|original| original.trim().is_empty() || contains_cjk_or_hangul(original))
}

fn resolved_person_display_name(
    localized_name: Option<&str>,
    original_name: Option<&str>,
    person_id: Option<i64>,
    preferred_language: &str,
    english_fallback_names: &HashMap<i64, String>,
) -> Option<String> {
    resolve_person_name(
        localized_name,
        original_name,
        person_id
            .and_then(|id| english_fallback_names.get(&id))
            .map(String::as_str),
        preferred_language,
    )
    .filter(|name| !name.trim().is_empty())
}

fn is_writer_job(job: Option<&str>) -> bool {
    let job = job.unwrap_or_default().to_lowercase();
    job.contains("writer") || job.contains("screenplay")
}

fn is_director_job(job: Option<&str>) -> bool {
    job.is_some_and(|job| job.eq_ignore_ascii_case("Director"))
}

fn build_people(
    details: &DetailsResponse,
    credits: Option<&CreditsResponse>,
    media_type: &str,
    language: &str,
    english: &HashMap<i64, String>,
) -> Vec<MetaPerson> {
    let crew_person = |member: &CrewMember, role: &str| {
        let name = resolved_person_display_name(
            member.name.as_deref(),
            member.original_name.as_deref(),
            member.id,
            language,
            english,
        )?;
        Some(MetaPerson {
            name,
            role: Some(role.to_owned()),
            photo: build_image_url(member.profile_path.as_deref(), "w500"),
            tmdb_id: member.id,
        })
    };
    let creators: Vec<MetaPerson> = if media_type == "tv" {
        details
            .created_by
            .iter()
            .filter_map(|creator| {
                let name = resolved_person_display_name(
                    creator.name.as_deref(),
                    creator.original_name.as_deref(),
                    creator.id,
                    language,
                    english,
                )?;
                Some(MetaPerson {
                    name,
                    role: Some(PERSON_ROLE_CREATOR.to_owned()),
                    photo: build_image_url(creator.profile_path.as_deref(), "w500"),
                    tmdb_id: creator.id,
                })
            })
            .collect()
    } else {
        Vec::new()
    };
    let crew = credits.map(|credits| credits.crew.as_slice()).unwrap_or_default();
    let directors: Vec<MetaPerson> = crew
        .iter()
        .filter(|member| is_director_job(member.job.as_deref()))
        .filter_map(|member| crew_person(member, PERSON_ROLE_DIRECTOR))
        .collect();
    let writers: Vec<MetaPerson> = crew
        .iter()
        .filter(|member| is_writer_job(member.job.as_deref()))
        .filter_map(|member| crew_person(member, PERSON_ROLE_WRITER))
        .collect();
    let cast = credits
        .map(|credits| credits.cast.as_slice())
        .unwrap_or_default()
        .iter()
        .filter_map(|member| {
            let name = resolved_person_display_name(
                member.name.as_deref(),
                member.original_name.as_deref(),
                member.id,
                language,
                english,
            )?;
            Some(MetaPerson {
                name,
                role: non_blank(member.character.as_deref()),
                photo: build_image_url(member.profile_path.as_deref(), "w500"),
                tmdb_id: member.id,
            })
        });

    let primary_crew = if media_type == "tv" && !creators.is_empty() {
        creators
    } else if media_type != "tv" && !directors.is_empty() {
        directors
    } else {
        writers
    };
    dedupe_people(primary_crew.into_iter().chain(cast))
}

fn build_directors(
    details: &DetailsResponse,
    credits: Option<&CreditsResponse>,
    media_type: &str,
    language: &str,
    english: &HashMap<i64, String>,
) -> Vec<String> {
    let names: Vec<String> = if media_type == "tv" {
        details
            .created_by
            .iter()
            .filter_map(|creator| {
                resolved_person_display_name(
                    creator.name.as_deref(),
                    creator.original_name.as_deref(),
                    creator.id,
                    language,
                    english,
                )
            })
            .collect()
    } else {
        credits
            .map(|credits| credits.crew.as_slice())
            .unwrap_or_default()
            .iter()
            .filter(|member| is_director_job(member.job.as_deref()))
            .filter_map(|member| {
                resolved_person_display_name(
                    member.name.as_deref(),
                    member.original_name.as_deref(),
                    member.id,
                    language,
                    english,
                )
            })
            .collect()
    };
    distinct(names)
}

fn build_writers(
    credits: Option<&CreditsResponse>,
    has_directors: bool,
    language: &str,
    english: &HashMap<i64, String>,
) -> Vec<String> {
    if has_directors {
        return Vec::new();
    }
    distinct(
        credits
            .map(|credits| credits.crew.as_slice())
            .unwrap_or_default()
            .iter()
            .filter(|member| is_writer_job(member.job.as_deref()))
            .filter_map(|member| {
                resolved_person_display_name(
                    member.name.as_deref(),
                    member.original_name.as_deref(),
                    member.id,
                    language,
                    english,
                )
            })
            .collect(),
    )
}

fn distinct(values: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    values
        .into_iter()
        .filter(|value| seen.insert(value.clone()))
        .collect()
}

/// `dedupePeople`: one entry per name and role, keeping the first photo.
fn dedupe_people(people: impl Iterator<Item = MetaPerson>) -> Vec<MetaPerson> {
    let mut merged: Vec<MetaPerson> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    for person in people {
        let key = format!(
            "{}|{}",
            person.name.to_lowercase(),
            person.role.as_deref().unwrap_or_default().to_lowercase()
        );
        match index.get(&key) {
            Some(&position) => {
                let existing = &mut merged[position];
                if existing.photo.is_none() {
                    existing.photo = person.photo;
                }
            }
            None => {
                index.insert(key, merged.len());
                merged.push(person);
            }
        }
    }
    merged
}

/// `buildImageUrl`.
fn build_image_url(path: Option<&str>, size: &str) -> Option<String> {
    let clean = path?.trim();
    (!clean.is_empty()).then(|| format!("https://image.tmdb.org/t/p/{size}{clean}"))
}

/// `Double.formatRating`: one decimal (ties to even, as `kotlin.math.round`), printed like a
/// Kotlin `Double`.
pub fn format_rating(value: f64) -> String {
    if value == 0.0 {
        return "0.0".into();
    }
    let rounded = (value * 10.0).round_ties_even() / 10.0;
    if rounded.fract() == 0.0 {
        format!("{rounded:.1}")
    } else {
        format!("{rounded}")
    }
}

/// `Int.formatRuntime`.
fn format_runtime(minutes: i32) -> String {
    format!("{minutes}m")
}

fn non_blank(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

fn sort_date(part: &CollectionPart) -> &str {
    part.release_date
        .as_deref()
        .filter(|date| !date.trim().is_empty())
        .unwrap_or("9999")
}

fn select_movie_age_rating(results: &[MovieReleaseDateCountry], language: &str) -> Option<String> {
    let by_region: HashMap<Option<String>, &MovieReleaseDateCountry> = results
        .iter()
        .map(|entry| (entry.iso_3166_1.as_deref().map(str::to_uppercase), entry))
        .collect();
    let first_certification = |entry: &MovieReleaseDateCountry| {
        entry
            .release_dates
            .iter()
            .filter_map(|date| date.certification.as_deref().map(str::trim))
            .find(|certification| !certification.is_empty())
            .map(str::to_owned)
    };
    for region in preferred_age_rating_regions(language) {
        if let Some(rating) = by_region
            .get(&Some(region))
            .and_then(|entry| first_certification(entry))
        {
            return Some(rating);
        }
    }
    results.iter().find_map(first_certification)
}

fn select_tv_age_rating(results: &[TvContentRating], language: &str) -> Option<String> {
    let by_region: HashMap<Option<String>, &TvContentRating> = results
        .iter()
        .map(|entry| (entry.iso_3166_1.as_deref().map(str::to_uppercase), entry))
        .collect();
    for region in preferred_age_rating_regions(language) {
        if let Some(rating) = by_region
            .get(&Some(region))
            .and_then(|entry| non_blank(entry.rating.as_deref()))
        {
            return Some(rating);
        }
    }
    results
        .iter()
        .find_map(|entry| non_blank(entry.rating.as_deref()))
}

fn to_meta_company(company: &Company) -> Option<MetaCompany> {
    Some(MetaCompany {
        name: non_blank(company.name.as_deref())?,
        logo: build_image_url(company.logo_path.as_deref(), "w300"),
        tmdb_id: company.id,
    })
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct DetailsResponse {
    original_title: Option<String>,
    original_name: Option<String>,
    title: Option<String>,
    name: Option<String>,
    overview: Option<String>,
    release_date: Option<String>,
    first_air_date: Option<String>,
    last_air_date: Option<String>,
    status: Option<String>,
    vote_average: Option<f64>,
    runtime: Option<i32>,
    episode_run_time: Vec<i32>,
    production_countries: Vec<ProductionCountry>,
    origin_country: Vec<String>,
    original_language: Option<String>,
    poster_path: Option<String>,
    backdrop_path: Option<String>,
    created_by: Vec<Creator>,
    genres: Vec<NamedItem>,
    production_companies: Vec<Company>,
    networks: Vec<Company>,
    belongs_to_collection: Option<CollectionRef>,
    number_of_seasons: Option<i32>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct VideosResponse {
    results: Vec<VideoResult>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct VideoResult {
    id: Option<String>,
    key: Option<String>,
    name: Option<String>,
    site: Option<String>,
    size: Option<i64>,
    #[serde(rename = "type")]
    kind: Option<String>,
    official: Option<bool>,
    published_at: Option<String>,
    iso_639_1: Option<String>,
}

impl VideoResult {
    /// `TmdbVideoResult.toMetaTrailer`.
    fn into_meta_trailer(self, season_number: Option<i32>, display_name: Option<String>) -> MetaTrailer {
        let key = self.key.as_deref().map(str::trim).unwrap_or_default().to_owned();
        let present = |value: Option<&str>| {
            value
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
        };
        MetaTrailer {
            id: present(self.id.as_deref()).unwrap_or_else(|| key.clone()),
            name: present(self.name.as_deref()).unwrap_or_else(|| GENERIC_TRAILER.to_owned()),
            site: present(self.site.as_deref()).unwrap_or_else(|| "YouTube".to_owned()),
            size: self.size,
            kind: present(self.kind.as_deref()).unwrap_or_else(|| GENERIC_TRAILER.to_owned()),
            official: self.official == Some(true),
            published_at: self.published_at,
            season_number,
            display_name,
            iso_639_1: non_blank(self.iso_639_1.as_deref()),
            from_tmdb: true,
            key,
            ..MetaTrailer::default()
        }
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct NamedItem {
    name: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ProductionCountry {
    iso_3166_1: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Creator {
    name: Option<String>,
    original_name: Option<String>,
    id: Option<i64>,
    profile_path: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct CreditsResponse {
    cast: Vec<CastMember>,
    crew: Vec<CrewMember>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct AggregateCreditsResponse {
    cast: Vec<AggregateCastMember>,
    crew: Vec<AggregateCrewMember>,
}

impl AggregateCreditsResponse {
    /// `toStandard`: the first role's character, one crew entry per job.
    fn into_standard(self) -> CreditsResponse {
        CreditsResponse {
            cast: self
                .cast
                .into_iter()
                .map(|member| CastMember {
                    id: member.id,
                    character: member.roles.into_iter().next().and_then(|role| role.character),
                    name: member.name,
                    original_name: None,
                    profile_path: member.profile_path,
                })
                .collect(),
            crew: self
                .crew
                .into_iter()
                .flat_map(|member| {
                    member.jobs.into_iter().map(move |job| CrewMember {
                        id: member.id,
                        name: member.name.clone(),
                        original_name: None,
                        job: job.job,
                        profile_path: member.profile_path.clone(),
                    })
                })
                .collect(),
        }
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct AggregateCastMember {
    id: Option<i64>,
    name: Option<String>,
    roles: Vec<AggregateRole>,
    profile_path: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct AggregateRole {
    character: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct AggregateCrewMember {
    id: Option<i64>,
    name: Option<String>,
    jobs: Vec<AggregateJob>,
    profile_path: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct AggregateJob {
    job: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct CastMember {
    id: Option<i64>,
    name: Option<String>,
    original_name: Option<String>,
    character: Option<String>,
    profile_path: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct CrewMember {
    id: Option<i64>,
    name: Option<String>,
    original_name: Option<String>,
    job: Option<String>,
    profile_path: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct MovieReleaseDatesResponse {
    results: Vec<MovieReleaseDateCountry>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct MovieReleaseDateCountry {
    iso_3166_1: Option<String>,
    release_dates: Vec<ReleaseDate>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ReleaseDate {
    certification: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct TvContentRatingsResponse {
    results: Vec<TvContentRating>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct TvContentRating {
    iso_3166_1: Option<String>,
    rating: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Company {
    id: Option<i64>,
    name: Option<String>,
    logo_path: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct CollectionRef {
    id: Option<i64>,
    name: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RecommendationResponse {
    results: Vec<RecommendationItem>,
}

/// `id` is required, as in the upstream model: an item without one fails the whole response.
#[derive(Deserialize)]
struct RecommendationItem {
    id: i64,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    original_title: Option<String>,
    #[serde(default)]
    original_name: Option<String>,
    #[serde(default)]
    poster_path: Option<String>,
    #[serde(default)]
    backdrop_path: Option<String>,
    #[serde(default)]
    overview: Option<String>,
    #[serde(default)]
    release_date: Option<String>,
    #[serde(default)]
    first_air_date: Option<String>,
    #[serde(default)]
    vote_average: Option<f64>,
    #[serde(default)]
    media_type: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct CollectionResponse {
    name: Option<String>,
    parts: Vec<CollectionPart>,
}

/// `id` is required, as in the upstream model.
#[derive(Deserialize)]
struct CollectionPart {
    id: i64,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    poster_path: Option<String>,
    #[serde(default)]
    backdrop_path: Option<String>,
    #[serde(default)]
    overview: Option<String>,
    #[serde(default)]
    release_date: Option<String>,
    #[serde(default)]
    vote_average: Option<f64>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct SeasonDetailsResponse {
    poster_path: Option<String>,
    episodes: Vec<EpisodeResponse>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct EpisodeResponse {
    name: Option<String>,
    overview: Option<String>,
    still_path: Option<String>,
    air_date: Option<String>,
    runtime: Option<i32>,
    episode_number: Option<i32>,
}

mod entity;
mod person;
pub use entity::{
    TmdbEntityBrowseData, TmdbEntityHeader, TmdbEntityKind, TmdbEntityMediaType, TmdbEntityRail,
    TmdbEntityRailPageResult, TmdbEntityRailType,
};
pub use person::PersonDetail;

#[cfg(test)]
mod tests;
