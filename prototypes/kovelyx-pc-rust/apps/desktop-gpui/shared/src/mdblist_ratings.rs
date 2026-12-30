//! `MdbListSettingsRepository` and `MdbListMetadataService` for the active profile: Settings →
//! Integrations → MDBList Ratings, and the external ratings of the details screen
//! (`MetaDetailsRepository.enrichForMetaScreen`) and the home hero
//! (`HomeHeroMetaRepository.fetchRatings`). The rules live in
//! `nuvio_trackers::mdblist::ratings`.

use std::sync::Arc;

use nuvio_core::meta::{MetaDetails, MetaExternalRating};
use nuvio_trackers::mdblist::ratings::{
    API_KEY_KEY, ENABLED_KEY, ENRICH_TIMEOUT, MdbListSettings, RATING_ORDER_KEY, SHOW_ON_HERO_KEY,
    external_ratings, format_rating_order, move_rating_provider, provider_key, should_fetch_for_meta,
};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};

use crate::api::{ApiState, Change};
use crate::auth::ActiveApi;
use crate::mdblist::MdbListTracker;

/// `snapshot`: the stored values with the profile's connected account (`withAccount`).
pub(crate) fn load(app: &AppHandle, api: &Arc<ApiState>) -> MdbListSettings {
    let bound = app.state::<MdbListTracker>().bound(app, api);
    MdbListSettings::load(|key| api.get_setting(key).ok().flatten())
        .with_account(&bound.store.state(), api.profile())
}

#[tauri::command]
pub async fn mdblist_settings_get(app: AppHandle, api: ActiveApi) -> MdbListSettings {
    load(&app, &api.shared())
}

/// The `set*` setters of the fields in the patch.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MdbListSettingsPatch {
    enabled: Option<bool>,
    api_key: Option<String>,
    show_on_hero: Option<bool>,
    /// `setProviderEnabled(providerId, value)`.
    provider: Option<(String, bool)>,
    /// `moveRatingProvider(fromProviderId, toProviderId)`.
    move_rating_provider: Option<(String, String)>,
}

#[tauri::command]
pub async fn mdblist_settings_update(
    app: AppHandle,
    api: ActiveApi,
    patch: MdbListSettingsPatch,
) -> Result<MdbListSettings, String> {
    let api = api.shared();
    let current = load(&app, &api);
    let mut writes: Vec<(&str, String)> = Vec::new();
    if let Some(enabled) = patch.enabled.filter(|value| *value != current.enabled) {
        writes.push((ENABLED_KEY, enabled.to_string()));
    }
    if let Some(show_on_hero) = patch.show_on_hero.filter(|value| *value != current.show_on_hero) {
        writes.push((SHOW_ON_HERO_KEY, show_on_hero.to_string()));
    }
    if let Some((provider, value)) = patch.provider
        && let Some(key) = provider_key(&provider)
        && current.is_provider_enabled(&provider) != value
    {
        writes.push((key, value.to_string()));
    }
    if let Some((from, to)) = patch.move_rating_provider
        && let Some(order) = move_rating_provider(&current.rating_order, &from, &to)
    {
        writes.push((RATING_ORDER_KEY, format_rating_order(&order)));
    }
    let api_key = patch
        .api_key
        .map(|key| key.trim().to_string())
        .filter(|key| *key != current.api_key);
    if let Some(key) = &api_key {
        writes.push((API_KEY_KEY, key.clone()));
    }
    if writes.is_empty() {
        return Ok(current);
    }
    for (key, value) in &writes {
        api.set_setting(key, value).map_err(|error| error.to_string())?;
    }
    if api_key.is_some() {
        // `MdbListMetadataService.clearCache`.
        app.state::<MdbListTracker>()
            .bound(&app, &api)
            .ratings
            .clear_cache();
        api.notify(Change::ProviderCredentials);
    }
    api.notify(Change::ProfileSettings);
    Ok(load(&app, &api))
}

/// The ratings row of the details screen: whether MDBList ratings replace the overall rating
/// (`isMdbListActive`) and the ratings of the enabled providers.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MdbListMetaRatings {
    pub is_active: bool,
    pub ratings: Vec<MetaExternalRating>,
}

/// `enrichForMetaScreen`: the MDBList ratings within 5 s, else none.
#[tauri::command]
pub async fn mdblist_meta_ratings(
    app: AppHandle,
    api: ActiveApi,
    id: String,
    kind: String,
    fallback_id: String,
    imdb_id: Option<String>,
) -> MdbListMetaRatings {
    let api = api.shared();
    let settings = load(&app, &api);
    let ratings = app.state::<MdbListTracker>().bound(&app, &api).ratings;
    let fetched = tokio::time::timeout(
        ENRICH_TIMEOUT,
        external_ratings(&ratings, &id, &kind, &fallback_id, imdb_id.as_deref(), &settings),
    )
    .await;
    MdbListMetaRatings {
        is_active: settings.is_active(),
        ratings: match fetched {
            Ok(Ok(ratings)) => ratings,
            Ok(Err(error)) => {
                if !error.is_cancelled() {
                    log::warn!("MDBList ratings failed: {error}");
                }
                Vec::new()
            }
            Err(_) => Vec::new(),
        },
    }
}

/// `HomeHeroMeta`: the details and optional MDBList ratings of one hero item.
#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HomeHeroMetaResult {
    pub details: Option<MetaDetails>,
    pub ratings: Vec<MetaExternalRating>,
}

async fn hero_ratings<E: nuvio_trackers::mdblist::MdbListHttpEngine + 'static>(
    ratings: &Arc<nuvio_trackers::mdblist::ratings::MdbListRatingsRepository<E>>,
    id: &str,
    kind: &str,
    details: Option<&MetaDetails>,
    settings: &MdbListSettings,
) -> Vec<MetaExternalRating> {
    if should_fetch_for_meta(id, id, None, settings) {
        let fetched = tokio::time::timeout(
            ENRICH_TIMEOUT,
            external_ratings(ratings, id, kind, id, None, settings),
        )
        .await;
        return record_hero_ratings(fetched);
    }
    let Some(details) = details else {
        return Vec::new();
    };
    let fetched = tokio::time::timeout(
        ENRICH_TIMEOUT,
        external_ratings(
            ratings,
            &details.id,
            &details.kind,
            id,
            details.imdb_id.as_deref(),
            settings,
        ),
    )
    .await;
    record_hero_ratings(fetched)
}

fn record_hero_ratings(
    fetched: Result<
        Result<Vec<MetaExternalRating>, nuvio_trackers::mdblist::MdbListError>,
        tokio::time::error::Elapsed,
    >,
) -> Vec<MetaExternalRating> {
    match fetched {
        Ok(Ok(ratings)) => ratings,
        Ok(Err(error)) => {
            if !error.is_cancelled() {
                log::warn!("MDBList hero ratings failed: {error}");
            }
            Vec::new()
        }
        Err(_) => Vec::new(),
    }
}

/// `HomeHeroMetaRepository.loadItem`: the details of a hero item (for genres, rating, runtime,
/// status, age rating and language) and, while MDBList ratings are active and shown on the hero,
/// its ratings. An item whose id carries no IMDb id resolves its ratings through the details.
#[tauri::command]
pub async fn home_hero_meta(app: AppHandle, api: ActiveApi, id: String, kind: String) -> HomeHeroMetaResult {
    let api = api.shared();
    let settings = load(&app, &api);
    let show_ratings = settings.is_active() && settings.show_on_hero;
    let ratings = app.state::<MdbListTracker>().bound(&app, &api).ratings;
    if show_ratings && should_fetch_for_meta(&id, &id, None, &settings) {
        let details_future = crate::api::fetch_meta(&api, &kind, &id);
        let ratings_future = hero_ratings(&ratings, &id, &kind, None, &settings);
        let (details, ratings) = tokio::join!(details_future, ratings_future);
        return HomeHeroMetaResult {
            details: details.ok(),
            ratings,
        };
    }
    let details = crate::api::fetch_meta(&api, &kind, &id).await.ok();
    let ratings = if show_ratings {
        hero_ratings(&ratings, &id, &kind, details.as_ref(), &settings).await
    } else {
        Vec::new()
    };
    HomeHeroMetaResult { details, ratings }
}

/// `HomeHeroMetaRepository.fetchRatings`: the ratings of a hero item while MDBList ratings are
/// active and shown on the hero. An item whose id carries no IMDb id is looked up through its
/// details first; anything that fails or takes over 5 s shows no ratings.
#[tauri::command]
pub async fn mdblist_hero_ratings(
    app: AppHandle,
    api: ActiveApi,
    id: String,
    kind: String,
) -> Vec<MetaExternalRating> {
    let api = api.shared();
    let settings = load(&app, &api);
    if !(settings.is_active() && settings.show_on_hero) {
        return Vec::new();
    }
    let ratings = app.state::<MdbListTracker>().bound(&app, &api).ratings;
    let fetched = tokio::time::timeout(ENRICH_TIMEOUT, async {
        if should_fetch_for_meta(&id, &id, None, &settings) {
            return external_ratings(&ratings, &id, &kind, &id, None, &settings).await;
        }
        let Ok(details) = crate::api::fetch_meta(&api, &kind, &id).await else {
            return Ok(Vec::new());
        };
        external_ratings(
            &ratings,
            &details.id,
            &details.kind,
            &id,
            details.imdb_id.as_deref(),
            &settings,
        )
        .await
    })
    .await;
    match fetched {
        Ok(Ok(ratings)) => ratings,
        _ => Vec::new(),
    }
}
