//! What the native app calls. Commands of the included modules take [`Profile::app`] and
//! [`Profile::api`]; the functions here reach what those modules keep to themselves.
use crate::{
    AppHandle, Host, Manager,
    host::{ActiveApi, ApiState, Shell},
};
use nuvio_addons::{AddonClient, events::AddonPlayerEvent};
use nuvio_core::{PlayerPlaybackSnapshot, library::LibraryItem};
use nuvio_metadata::tmdb::{TmdbMetadataService, TmdbService};
use nuvio_net::HttpClient;
use nuvio_storage::Database;
use nuvio_trackers::{
    WatchProgressEntry, WatchProgressPlaybackSession, WatchedState,
    shuffle::{EpisodeShuffle, EpisodeShuffleProfile, EpisodeShuffleSettings},
    tracking::{LibrarySourceMode, TrackingSettings, WatchProgressSource},
    tracking_media::{TrackingMediaReference, TrackingScrobbleAction, TrackingScrobbleEvent},
    watched::WatchedItem,
};
use std::sync::{
    Arc, Mutex, OnceLock, PoisonError,
    atomic::{AtomicBool, Ordering},
};

pub use crate::api::REMOVAL_CONFIRMATION_REQUIRED;
pub use nuvio_trackers::mdblist::library::MdbListLibraryListOption;

/// Where Trakt answers, and what this app is called there. Its public lists need no sign-in.
pub fn trakt_api() -> (String, String) {
    (crate::trakt::base_url(), crate::trakt::credentials().client_id)
}

/// The runtime the tracking services work on. Call it once, before opening a profile.
pub fn use_runtime(runtime: tokio::runtime::Handle) {
    crate::async_runtime::set(runtime);
}

/// The two rows of Continue Watching; the second one only when the profile splits them.
#[derive(Default, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ContinueWatching {
    pub items: Vec<nuvio_trackers::ContinueWatchingItem>,
    pub upcoming: Vec<nuvio_trackers::ContinueWatchingItem>,
}

/// The tracking services of one open profile. They stop when it is dropped.
pub struct Profile {
    pub(crate) app: AppHandle,
    pub(crate) api: Arc<ApiState>,
    /// The same on the plugin repositories in use, which can be another profile's.
    pub(crate) plugins: OnceLock<Arc<ApiState>>,
    background: Mutex<Vec<tokio::task::AbortHandle>>,
    /// Nuvio's own history is all here. A profile of an account has to read it first.
    history_read: AtomicBool,
}
impl Drop for Profile {
    fn drop(&mut self) {
        let background = self.background.get_mut();
        for task in background.unwrap_or_else(PoisonError::into_inner) {
            task.abort();
        }
        crate::trakt::clear_local_state(&self.app);
        crate::news::leave(self);
        self.app.state::<Shell>().open(None);
    }
}

impl Profile {
    pub fn open(
        database: Arc<Database>,
        profile: i32,
        addon_profile: i32,
        client: AddonClient,
        http: HttpClient,
        host: Arc<dyn Host>,
    ) -> Self {
        let app = AppHandle::new(host.clone());
        let tmdb = Arc::new(TmdbMetadataService::new(TmdbService::new(http)));
        let api = Arc::new(ApiState::new(
            database,
            profile,
            addon_profile,
            client,
            tmdb,
            host,
        ));
        app.state::<Shell>().open(Some(api.clone()));
        Self {
            app,
            api,
            plugins: OnceLock::new(),
            background: Mutex::default(),
            history_read: AtomicBool::new(false),
        }
    }

    pub fn app(&self) -> AppHandle {
        self.app.clone()
    }
    pub fn api(&self) -> ActiveApi {
        ActiveApi::from_shared(self.api.clone())
    }

    /// Goes on with a sign-in that was waiting for its code when the app closed, and reads the
    /// service that keeps this profile's progress (`WatchProgressSourceCoordinator.ensureStarted`).
    pub async fn start(&self) {
        // The schedules in memory are known by the profile's number, which another account has too.
        crate::calendar::clear_runtime();
        self.start_background();
        crate::trakt::on_profile_changed(&self.app, &self.api);
        crate::simkl::simkl_auth_state(self.app(), self.api());
        crate::mdblist::mdblist_auth_state(self.app(), self.api());
        self.follow_source().await;
    }
    /// The minute's look at Trakt, and Nuvio's own lists following what is watched.
    fn start_background(&self) {
        let mut background = self.background.lock().unwrap_or_else(PoisonError::into_inner);
        if !background.is_empty() {
            return;
        }
        *background = crate::async_runtime::kept(|| {
            crate::trakt_sync::start_periodic(&self.app);
            crate::library_status::library_status_ensure_started(self.app());
            crate::calendar::start_release_alert_refresh(&self.app);
        });
    }
    /// Reads the source in use once per change of source.
    pub async fn follow_source(&self) {
        let _ = crate::source_coordinator::watch_source_ensure_started(self.app(), self.api()).await;
    }

    /// Lets Continue Watching ask again for the details it keeps (`invalidateMetadata`).
    pub fn forget_row_details(&self) {
        crate::watch_progress::clear_enrichment_cache(&self.app, &self.api, self.api.profile());
    }

    pub fn settings(&self) -> TrackingSettings {
        crate::tracking::load_settings(&self.api)
    }
    /// Lets sources that changed outside the settings page take effect (`applyRemoteBlob`).
    pub fn settings_changed(&self, before: &TrackingSettings) {
        let now = self.settings();
        if now != *before {
            crate::tracking::apply_tracking_change(&self.app, &self.api, before, &now);
        }
    }

    pub fn progress_source(&self) -> WatchProgressSource {
        crate::tracking::progress_source(&self.api)
    }
    /// The rows of the source in use, newest first.
    pub fn progress(&self) -> Vec<WatchProgressEntry> {
        crate::watch_progress::current_entries(&self.app, &self.api)
    }
    /// The history of the source in use.
    pub fn watched(&self) -> WatchedState {
        crate::watched::load(&self.api, self.api.profile())
    }
    pub fn mark(&self, items: &[WatchedItem]) {
        crate::watched::mark(&self.app, &self.api, self.api.profile(), items);
    }
    pub fn unmark(&self, items: &[WatchedItem]) {
        crate::watched::unmark(&self.app, &self.api, self.api.profile(), items);
    }

    /// The progress and the history of the account were read, or the profile has none.
    pub fn history_read(&self) {
        self.history_read.store(true, Ordering::Relaxed);
    }
    /// Nuvio's library was read from the account, or could not be, or the profile has no account.
    /// Until then nothing in it follows what is watched: a title removed on another device would
    /// come back.
    pub fn library_read(&self) {
        self.app
            .state::<crate::cloud::CloudSync>()
            .library_answered(&self.app);
    }
    pub fn has_read_history(&self) -> bool {
        self.history_read.load(Ordering::Relaxed)
    }
    /// The account brought other titles, progress or marks.
    pub fn account_changed(&self) {
        self.app.tell("cloud-sync");
    }
    /// Progress that came from the account: its rows have no titles or artwork yet.
    pub fn progress_pulled(&self) {
        crate::watch_progress::on_provider_changed(&self.app, &self.api);
    }
    /// Addons that can name titles may be there now.
    pub fn addons_changed(&self) {
        crate::watch_progress::on_addons_changed(&self.app);
    }

    /// The rows of Continue Watching. What they miss is looked up and announced as new progress.
    /// `refresh` asks again for series that had no next episode.
    pub fn continue_watching(&self, refresh: bool) -> ContinueWatching {
        let rows =
            crate::watch_progress::continue_watching_items(self.app(), self.api(), refresh, true, None);
        futures::FutureExt::now_or_never(rows)
            .and_then(|rows| serde_json::to_value(rows).ok())
            .and_then(|rows| serde_json::from_value(rows).ok())
            .unwrap_or_default()
    }
    /// `watchProgressClearCache`: what was looked up for the cards goes, and the service that keeps
    /// the progress is read again in full.
    pub async fn clear_watching_cache(&self) -> Result<(), String> {
        crate::watch_progress::watch_progress_clear_cache(self.app(), self.api()).await?;
        if crate::trakt_progress::is_active(&self.api) {
            crate::trakt_progress::refresh(&self.app, &self.api, true).await;
        } else {
            crate::watch_progress::refresh_provider_source(&self.app, &self.api, true).await;
        }
        Ok(())
    }
    /// The parts of what plays that can be skipped, from the services that know them. They are read
    /// with skipping off too: where the credits start says how much of it was watched.
    pub async fn skip_intervals(
        &self,
        playing: &WatchProgressPlaybackSession,
        settings: &nuvio_player::skip_intro::SkipSegmentsSettings,
    ) -> Vec<nuvio_player::next_episode::SkipInterval> {
        let (season, episode) = (playing.season_number, playing.episode_number);
        let movie = if playing.content_type.trim().is_empty() {
            &playing.parent_meta_type
        } else {
            &playing.content_type
        };
        let imdb = crate::skip_segments::imdb_from_content(
            &self.api,
            &playing.parent_meta_type,
            &playing.parent_meta_id,
            &playing.video_id,
            season,
            episode,
        );
        let imdb = imdb.await;
        let segments = self.app.state::<crate::skip_segments::SkipSegments>();
        let intervals = segments.intervals_for(
            &self.api,
            settings,
            movie.eq_ignore_ascii_case("movie"),
            &playing.parent_meta_id,
            &playing.video_id,
            season,
            episode,
            imdb,
        );
        intervals.await
    }
    /// What the title is to be warned of (`load_parental_guide`).
    pub async fn content_warnings(
        &self,
        playing: &WatchProgressPlaybackSession,
    ) -> Vec<nuvio_metadata::parental_guide::ParentalWarning> {
        use nuvio_metadata::parental_guide as guide;
        let kind = if playing.content_type.trim().is_empty() {
            &playing.parent_meta_type
        } else {
            &playing.content_type
        };
        let title = playing.parent_meta_id.trim();
        let Some(imdb) = crate::api::parental_guide_imdb_id(&self.api, kind, title, &playing.video_id).await
        else {
            return Vec::new();
        };
        // `ParentalGuideRepository.cache`: they do not change from one episode to the next.
        static KNOWN: Mutex<Vec<(String, Vec<guide::ParentalWarning>)>> = Mutex::new(Vec::new());
        let known = || KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, warnings)) = known().iter().find(|(title, _)| *title == imdb) {
            return warnings.clone();
        }
        let base = crate::build_env::runtime_override("PARENTAL_GUIDE_API_BASE")
            .map(|base| base.trim().to_owned())
            .filter(|base| !base.is_empty());
        let base = base.unwrap_or_else(|| guide::PARENTAL_GUIDE_BASE_URL.to_owned());
        let found = guide::fetch_parental_guide(self.api.addon_client().http(), &base, &imdb).await;
        if let Some(found) = &found {
            let mut known = known();
            if known.len() >= 64 {
                known.remove(0);
            }
            known.push((imdb, found.clone()));
        }
        found.unwrap_or_default()
    }
    /// Whether IntroDB knows this key.
    pub async fn introdb_knows(&self, key: &str) -> bool {
        crate::skip_segments::verify_introdb_api_key(&self.api, key).await
    }
    /// Tells IntroDB where a part of an episode starts and ends.
    pub async fn submit_segment(&self, request: &nuvio_player::skip_sources::SubmitIntroRequest) -> bool {
        match crate::api::load_skip_segments_settings(&self.api) {
            Ok(settings) => crate::skip_segments::submit_intro(&self.api, &settings, request).await,
            Err(_) => false,
        }
    }

    /// Which series of the profile are shuffled.
    pub fn shuffles(&self) -> EpisodeShuffleProfile {
        crate::shuffle::load_profile(&self.api)
    }
    /// Whether series offer to be shuffled.
    pub fn offer_shuffles(&self, available: bool) {
        crate::shuffle::shuffle_set_available(self.api(), available);
    }
    /// Saves how a series is shuffled, and lets go of what was picked for it.
    pub fn save_shuffle(&self, title: &str, settings: EpisodeShuffleSettings) -> bool {
        crate::shuffle::shuffle_save(self.api(), title.to_owned(), settings, None)
    }
    /// The episodes picked while the app runs, for Continue Watching and the titles' pages alike.
    pub fn with_shuffled<T>(&self, use_it: impl FnOnce(&mut EpisodeShuffle) -> T) -> T {
        crate::shuffle::with_shuffle(use_it)
    }
    /// Marks a card of Continue Watching as watched.
    pub async fn mark_card_watched(&self, title: &str, video: &str) -> Result<(), String> {
        let (title, video) = (title.to_owned(), video.to_owned());
        crate::watched::continue_watching_mark_watched(self.app(), self.api(), title, video).await
    }
    /// Takes a title out of Continue Watching. `follows` is the episode a next-up card comes after,
    /// which tells the card of a rewatch: its session closes then.
    pub async fn remove_card(
        &self,
        title: &str,
        next_up: bool,
        follows: (Option<i32>, Option<i32>),
    ) -> Result<(), String> {
        let title = title.to_owned();
        crate::watch_progress::watch_progress_remove(
            self.app(),
            self.api(),
            title,
            next_up,
            follows.0,
            follows.1,
        )
        .await
    }

    /// `upsertPlaybackProgress`, and `flushPlaybackProgress` when `flush` says so.
    pub fn record_playback(
        &self,
        session: &WatchProgressPlaybackSession,
        snapshot: &PlayerPlaybackSnapshot,
        flush: bool,
        content_end_percent: Option<f64>,
    ) {
        crate::watch_progress::record_playback(&self.app, session, snapshot, flush, content_end_percent);
    }
    /// Tells the addons that follow what is played (`emitAddonPlayerEvent`).
    pub fn tell_addons(&self, event: &AddonPlayerEvent, at: &PlayerPlaybackSnapshot) {
        crate::addon_events::dispatch_player(
            &self.app,
            &event.content_type,
            &event.video_id,
            event.action,
            at.reached_ms(),
            at.duration_ms,
        );
    }
    /// How the trackers know what a playback plays.
    pub fn playing(&self, session: &WatchProgressPlaybackSession) -> TrackingMediaReference {
        crate::mdblist_tracking::playback_reference(session)
    }
    /// Tells every connected tracker, and waits for them.
    pub async fn scrobble(&self, action: TrackingScrobbleAction, event: &TrackingScrobbleEvent) {
        crate::tracking_scrobble::dispatch(&self.app, self.api.profile(), action, event).await;
    }
    /// The same for the trackers that want to know about a seek.
    pub async fn scrobble_seek(&self, action: TrackingScrobbleAction, event: &TrackingScrobbleEvent) {
        crate::tracking_scrobble::scrobble_seek(&self.app, self.api.profile(), action, event).await;
    }

    /// The lists MDBList can show in the library, and whether they are still being read.
    pub fn mdblist_lists(&self) -> (Vec<MdbListLibraryListOption>, bool) {
        if !crate::mdblist::is_connected(&self.api) {
            return (Vec::new(), false);
        }
        crate::mdblist_library::list_options(&self.app, &self.api)
    }
    pub fn mdblist_prepare(&self) {
        crate::mdblist_library::prepare(&self.app, &self.api);
    }
    pub async fn mdblist_show_list(&self, key: &str, shown: bool) -> Result<(), String> {
        crate::mdblist_library::set_list_visible(&self.app, &self.api, key, shown).await
    }

    pub fn library_source(&self) -> LibrarySourceMode {
        let connected = |provider| match provider {
            nuvio_trackers::tracking::TrackingProviderId::Trakt => crate::trakt::is_connected(&self.api),
            nuvio_trackers::tracking::TrackingProviderId::Simkl => crate::simkl::is_connected(&self.api),
            nuvio_trackers::tracking::TrackingProviderId::MdbList => crate::mdblist::is_connected(&self.api),
        };
        nuvio_trackers::tracking::effective_library_source_mode(
            self.settings().library_source_mode,
            connected,
        )
    }
    /// The titles of the library in use.
    pub fn library(&self) -> Result<Vec<LibraryItem>, String> {
        crate::api::library_items(&self.app, &self.api())
    }
}
