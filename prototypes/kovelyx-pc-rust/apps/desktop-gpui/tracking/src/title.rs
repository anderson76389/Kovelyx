//! What a title's page shows and changes of its watched state.
use crate::{Manager, Profile, watched};
use futures::FutureExt;
use nuvio_core::meta::{MetaDetails, MetaExternalRating, MetaPreview, MoreLikeThisSource};
use nuvio_trackers::{
    mdblist::ratings::MdbListSettings,
    tracking::{TrackingProviderId, WatchProgressSource},
};
use serde::Deserialize;

pub use watched::EpisodeScope;

/// `DetailsWatchedState`.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TitleWatched {
    pub poster_watched: bool,
    /// One for each of the title's videos, in their order.
    pub episodes: Vec<EpisodeWatched>,
    /// The title has a running rewatch, so its watched episodes offer to be watched again.
    pub has_active_rewatch: bool,
}
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EpisodeWatched {
    pub watched: bool,
    pub progress_fraction: Option<f32>,
    pub rewatched: bool,
}

/// What became of writing or removing the rewatch of an episode.
pub use crate::simkl_tracking::EpisodeRewatchOutcome;
/// The answer to "start a rewatch?".
pub use nuvio_trackers::simkl::rewatch::RewatchAnswer;

/// Rewatches, which only Simkl keeps.
impl Profile {
    /// The running rewatch of a title.
    pub fn rewatch_of(&self, title: &str) -> Option<nuvio_trackers::rewatch::RewatchRunPosition> {
        crate::simkl_tracking::rewatch_of(&self.app, &self.api, title).map(|(run, _)| run)
    }
    /// Writes an episode into the running rewatch, or takes it out. The original watch stays.
    pub async fn set_episode_rewatched(
        &self,
        meta: &MetaDetails,
        episode: &nuvio_core::meta::MetaVideo,
        rewatched: bool,
    ) -> EpisodeRewatchOutcome {
        use crate::simkl_tracking::{episode_mark_rewatched, episode_unmark_rewatched};
        let media = crate::tracking_ratings::RatingMedia {
            video_id: Some(episode.id.clone()),
            season: episode.season,
            episode: episode.episode,
            episode_title: Some(episode.title.clone()),
            ..Self::rated(meta)
        };
        let done = if rewatched {
            episode_mark_rewatched(self.app(), self.api(), media).await
        } else {
            episode_unmark_rewatched(self.app(), self.api(), media).await
        };
        done.unwrap_or(EpisodeRewatchOutcome::Failed)
    }
    /// Waits for the answer to "start a rewatch?" when a title finished a while ago is opened again,
    /// `percent` in. It returns at once when there is nothing to ask.
    pub async fn prepare_playback(
        &self,
        playing: &nuvio_trackers::WatchProgressPlaybackSession,
        percent: f64,
    ) {
        crate::simkl_tracking::prepare_playback(&self.app, &self.api, &self.playing(playing), percent).await;
    }
    pub fn rewatch_question_open(&self) -> bool {
        crate::simkl_tracking::rewatch_question_open(self.app(), self.api())
    }
    pub fn rewatch_question_shown(&self) {
        crate::simkl_tracking::rewatch_question_shown(self.app(), self.api());
    }
    pub fn answer_rewatch(&self, answer: RewatchAnswer) {
        crate::simkl_tracking::rewatch_question_answer(self.app(), self.api(), answer);
    }
}

impl Profile {
    /// Read from the source in use. With a service, opening a series also asks it for that series.
    pub fn title_watched(&self, meta: &MetaDetails) -> TitleWatched {
        watched::details_watched_state(self.app(), self.api(), meta.clone())
            .now_or_never()
            .and_then(|state| serde_json::to_value(state).ok())
            .and_then(|state| serde_json::from_value(state).ok())
            .unwrap_or_default()
    }

    /// Marks a title and all its released episodes, or takes those marks away.
    pub fn toggle_title(&self, meta: &MetaDetails) {
        let _ = watched::details_toggle_watched(self.app(), self.api(), meta.clone()).now_or_never();
    }
    /// The same from a poster, which reads the episodes of a series first.
    pub async fn toggle_poster(&self, item: &MetaPreview) -> Result<(), String> {
        let preview = serde_json::json!({
            "id": item.id, "type": item.kind, "name": item.name,
            "poster": item.poster, "releaseInfo": item.release_info,
        });
        let preview = serde_json::from_value(preview).map_err(|error| error.to_string())?;
        watched::poster_toggle_watched(self.app(), self.api(), preview).await;
        Ok(())
    }
    /// `watched` is what the action's label said.
    pub fn toggle_episodes(
        &self,
        meta: &MetaDetails,
        scope: EpisodeScope,
        watched: bool,
    ) -> Result<(), String> {
        watched::details_toggle_episodes(self.app(), self.api(), meta.clone(), scope, watched)
            .now_or_never()
            .unwrap_or(Ok(()))
    }

    /// `reconcileSeriesWatchedState`: a series is watched once all its released episodes are, and no
    /// longer when one that aired since is not. It takes the whole history, so it waits until that
    /// was read.
    pub fn settle_series(&self, meta: &MetaDetails) {
        let (app, api, profile) = (&self.app, &self.api, self.api.profile());
        let progress = match self.progress_source() {
            WatchProgressSource::NuvioSync => self.has_read_history(),
            WatchProgressSource::Trakt => {
                let trakt = app.state::<crate::trakt_progress::TraktProgress>();
                trakt.view(app, api).has_loaded_remote
            }
            WatchProgressSource::MdbList => {
                crate::mdblist_tracking::snapshot(app, api).has_loaded_remote_progress
            }
            WatchProgressSource::Simkl => {
                crate::simkl_tracking::snapshot(app, api).has_loaded_remote_progress
            }
        };
        if progress && watched::has_loaded_remote_items(app, api, profile, false) {
            watched::reconcile_series(app, api, profile, meta);
        }
    }
}

impl Profile {
    fn rated(meta: &MetaDetails) -> crate::tracking_ratings::RatingMedia {
        crate::tracking_ratings::RatingMedia {
            content_type: meta.kind.clone(),
            meta_id: meta.id.clone(),
            title: Some(meta.name.clone()),
            release_info: meta.release_info.clone(),
            imdb_id: meta.imdb_id.clone(),
            video_id: None,
            season: None,
            episode: None,
            episode_title: None,
        }
    }
    /// The service that keeps the user's ratings, when it can rate this title, and the rating the
    /// title has there.
    pub fn rating(&self, meta: &MetaDetails) -> Option<(TrackingProviderId, Option<f64>)> {
        let state = crate::tracking_ratings::tracking_rating_state(self.app(), self.api(), Self::rated(meta));
        Some((state.provider?, state.rating))
    }
    /// Rates a title from 1 to 10, or takes its rating away. Answers whether the service took it.
    pub async fn rate(&self, meta: &MetaDetails, rating: Option<i32>) -> Result<bool, String> {
        crate::tracking_ratings::tracking_rate(self.app(), self.api(), Self::rated(meta), rating).await
    }

    /// The titles like this one, from the service the profile chose for them.
    pub async fn related(&self, meta: MetaDetails) -> (Vec<MetaPreview>, Option<MoreLikeThisSource>) {
        let (kind, id) = (meta.kind.clone(), meta.id.clone());
        let related = crate::related::apply(&self.api, meta, &kind, &id).await;
        (related.more_like_this, related.more_like_this_source)
    }

    /// What the profile chose for the ratings of other services. A connected MDBList account works
    /// like a key.
    pub fn ratings_settings(&self) -> MdbListSettings {
        crate::mdblist_ratings::load(&self.app, &self.api)
    }
    pub async fn change_ratings_settings(
        &self,
        patch: crate::mdblist_ratings::MdbListSettingsPatch,
    ) -> Result<MdbListSettings, String> {
        crate::mdblist_ratings::mdblist_settings_update(self.app(), self.api(), patch).await
    }
    pub fn clear_external_ratings(&self) {
        self.app
            .state::<crate::mdblist::MdbListTracker>()
            .bound(&self.app, &self.api)
            .ratings
            .clear_cache();
    }
    /// Those ratings for one title, or none when they take too long.
    pub async fn ratings(
        &self,
        id: &str,
        kind: &str,
        asked: &str,
        imdb: Option<&str>,
    ) -> Vec<MetaExternalRating> {
        let (id, kind, asked) = (id.to_owned(), kind.to_owned(), asked.to_owned());
        let imdb = imdb.map(str::to_owned);
        crate::mdblist_ratings::mdblist_meta_ratings(self.app(), self.api(), id, kind, asked, imdb)
            .await
            .ratings
    }
}
