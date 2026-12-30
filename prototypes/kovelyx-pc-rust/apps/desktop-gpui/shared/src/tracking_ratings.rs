//! `TrackingRatings` (`TrackingRatings.kt` at `upstream/Dev` @ `3bc13a527`): the user's own
//! rating of a title, read from and written to the chosen rating source (Trakt, Simkl or MDBList, while
//! connected and supporting the media). A rating just saved is shown until the provider's stored
//! value matches it (`recent`).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use nuvio_trackers::tracking::TrackingProviderId;
use nuvio_trackers::tracking_media::{
    TrackingExternalIds, TrackingMediaReference, build_tracking_media_reference,
};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};

use crate::api::ApiState;
use crate::auth::ActiveApi;

/// `TrackingRatings.MAX`.
pub const MAX: i32 = 10;

/// Sent when a rating may have changed (`TrackingRatingProvider.changes`).
pub const EVENT_TRACKING_RATINGS: &str = "tracking-ratings";

#[derive(Default)]
pub struct TrackingRatings {
    recent: Mutex<HashMap<String, Option<f64>>>,
}

/// What the UI rates: `MetaDetails.ratingReference(episode)`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RatingMedia {
    pub content_type: String,
    pub meta_id: String,
    pub title: Option<String>,
    pub release_info: Option<String>,
    pub imdb_id: Option<String>,
    pub video_id: Option<String>,
    pub season: Option<i32>,
    pub episode: Option<i32>,
    pub episode_title: Option<String>,
}

impl RatingMedia {
    pub(crate) fn reference(&self) -> TrackingMediaReference {
        let mut reference = build_tracking_media_reference(
            &self.content_type,
            &self.meta_id,
            self.video_id.as_deref(),
            self.title.as_deref(),
            self.release_info.as_deref(),
            self.season,
            self.episode,
            self.episode_title.as_deref(),
        );
        reference.ids = reference.ids.merge_missing(&TrackingExternalIds {
            imdb: self.imdb_id.clone(),
            ..TrackingExternalIds::default()
        });
        reference
    }
}

/// `TrackingRatingState`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackingRatingState {
    pub provider: Option<TrackingProviderId>,
    pub rating: Option<f64>,
}

fn supports(provider: TrackingProviderId, media: &TrackingMediaReference) -> bool {
    match provider {
        TrackingProviderId::Simkl => nuvio_trackers::simkl::ratings::supports(media),
        TrackingProviderId::MdbList => nuvio_trackers::mdblist::user_ratings::supports(media),
        TrackingProviderId::Trakt => nuvio_trackers::trakt_sync::ratings::supports(media),
    }
}

fn is_connected(api: &ApiState, provider: TrackingProviderId) -> bool {
    match provider {
        TrackingProviderId::Simkl => crate::simkl::is_connected(api),
        TrackingProviderId::MdbList => crate::mdblist::is_connected(api),
        TrackingProviderId::Trakt => crate::trakt::is_connected(api),
    }
}

/// `provider`: the rating source, when connected and supporting the media.
fn provider(api: &ApiState, media: &TrackingMediaReference) -> Option<TrackingProviderId> {
    let source = crate::tracking::load_settings(api).rating_source?;
    (is_connected(api, source) && supports(source, media)).then_some(source)
}

fn stored_rating(
    app: &AppHandle,
    api: &Arc<ApiState>,
    provider: TrackingProviderId,
    media: &TrackingMediaReference,
) -> Option<f64> {
    match provider {
        TrackingProviderId::Simkl => crate::simkl_tracking::rating(app, api, media),
        TrackingProviderId::MdbList => crate::mdblist_tracking::user_rating(app, api, media),
        TrackingProviderId::Trakt => crate::trakt_sync::rating(app, api, media),
    }
}

/// `ratingKey`.
fn rating_key(profile: i32, provider: TrackingProviderId, media: &TrackingMediaReference) -> String {
    let mut key = format!("{profile}:{}:{}", provider.storage_id(), media.stable_key());
    if let Some(episode) = &media.episode {
        key.push_str(&format!(":{}:{}", episode.season.unwrap_or(-1), episode.number));
    }
    key
}

/// `current`.
fn current(app: &AppHandle, api: &Arc<ApiState>, media: &TrackingMediaReference) -> TrackingRatingState {
    let Some(provider) = provider(api, media) else {
        return TrackingRatingState {
            provider: None,
            rating: None,
        };
    };
    let key = rating_key(api.profile(), provider, media);
    let stored = stored_rating(app, api, provider, media);
    let ratings = app.state::<TrackingRatings>();
    let mut recent = ratings.recent.lock().expect("tracking ratings");
    let rating = match recent.get(&key).copied() {
        Some(value) => {
            if value == stored {
                recent.remove(&key);
            }
            value
        }
        None => stored,
    };
    TrackingRatingState {
        provider: Some(provider),
        rating,
    }
}

#[tauri::command]
pub fn tracking_rating_state(app: AppHandle, state: ActiveApi, media: RatingMedia) -> TrackingRatingState {
    current(&app, &state.shared(), &media.reference())
}

/// `rate`: 1–10, or `None` to remove; `true` when the provider accepted it.
#[tauri::command]
pub async fn tracking_rate(
    app: AppHandle,
    state: ActiveApi,
    media: RatingMedia,
    rating: Option<i32>,
) -> Result<bool, String> {
    if rating.is_some_and(|value| !(1..=MAX).contains(&value)) {
        return Err(format!("rating must be between 1 and {MAX}"));
    }
    let api = state.shared();
    let reference = media.reference();
    let Some(provider) = provider(&api, &reference) else {
        return Ok(false);
    };
    let saved = match provider {
        TrackingProviderId::Simkl => crate::simkl_tracking::rate(&app, &api, &reference, rating).await,
        TrackingProviderId::MdbList => crate::mdblist_tracking::rate(&app, &api, &reference, rating).await,
        TrackingProviderId::Trakt => Ok(crate::trakt_sync::rate(&app, &api, &reference, rating).await),
    }
    .unwrap_or_else(|error| {
        log::warn!("rating not saved to {}: {error}", provider.storage_id());
        false
    });
    if saved {
        app.state::<TrackingRatings>()
            .recent
            .lock()
            .expect("tracking ratings")
            .insert(
                rating_key(api.profile(), provider, &reference),
                rating.map(f64::from),
            );
        let _ = app.emit(EVENT_TRACKING_RATINGS, ());
    }
    Ok(saved)
}

/// `setSource` → `onEnabled`: MDBList and Trakt refresh their ratings when they become the source.
pub(crate) fn on_source_changed(app: &AppHandle, api: &Arc<ApiState>, source: Option<TrackingProviderId>) {
    match source {
        Some(TrackingProviderId::MdbList) => crate::mdblist_tracking::spawn_ratings_refresh(app, api),
        Some(TrackingProviderId::Trakt) => crate::trakt_sync::spawn_refresh(
            &crate::trakt_sync::bound(app, api).sync,
            nuvio_trackers::tracking_media::TrackingRefreshIntent::Invalidated,
        ),
        Some(TrackingProviderId::Simkl) | None => {}
    }
    let _ = app.emit(EVENT_TRACKING_RATINGS, ());
}
