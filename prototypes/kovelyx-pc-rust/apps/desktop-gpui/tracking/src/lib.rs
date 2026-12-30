//! Trakt, Simkl, MDBList and external players for the native app.
//!
//! The shared modules contain the original service implementations. `host.rs` supplies the
//! native profile, shared state, events and background tasks without a WebView runtime.
#![allow(dead_code, unused_imports, clippy::all)]
// The included files say `tauri::` for what `host.rs` provides.
#[cfg(target_os = "linux")]
extern crate self as gtk;
extern crate self as nuvio_platform;
extern crate self as rfd;
extern crate self as tauri;
#[cfg(target_os = "linux")]
pub use {gio, glib};

mod host;
pub use host::{
    ActiveApi, AppHandle, CalendarAccount, Emitter, Event, Host, Listener, Manager, Runtime, State,
    async_runtime,
};
mod library;
pub use library::{LISTS_CHANGED, Library, Lists, Saved, Section};
mod schedule;
pub use schedule::Schedule;
mod news;
pub use news::{
    Broke, FallbackReason, OpenFailure, Opened, TunePhase, TuneProgress, Usenet, end_usenet, install_usenet,
    release_usenet, stop_tuning, tuning, usenet_in_front, usenet_plays,
};
mod plugin;
pub use plugin::{AddPluginRepositoryResult, PluginRuntimeResult, PluginScraper, Plugins, PluginsUiState};
mod server;
pub(crate) use server::marks as servers_watched;
pub use server::{SERVER_REQUEST_CANCELLED, ServerSource};
mod title;
pub use nuvio_gpui_tracking_macros::command;
pub use title::{EpisodeRewatchOutcome, EpisodeScope, EpisodeWatched, RewatchAnswer, TitleWatched};
mod profile;
pub use profile::{
    ContinueWatching, MdbListLibraryListOption, Profile, REMOVAL_CONFIRMATION_REQUIRED, trakt_api,
    use_runtime,
};

macro_rules! shared_service {
    ($($name:ident $file:literal),* $(,)?) => {
        $(#[path = $file] pub mod $name;)*
    };
}
shared_service! {
    addon_events "../../shared/src/addon_events.rs",
    audiosync "../../shared/src/audiosync.rs",
    calendar "../../shared/src/calendar.rs",
    controller_sound "../../shared/src/controller_sound.rs",
    debrid "../../shared/src/debrid.rs",
    external_player "../../shared/src/external_player.rs",
    library_membership "../../shared/src/library_membership.rs",
    library_status "../../shared/src/library_status.rs",
    logging "../../shared/src/logging.rs",
    mdblist "../../shared/src/mdblist.rs",
    mdblist_library "../../shared/src/mdblist_library.rs",
    mdblist_ratings "../../shared/src/mdblist_ratings.rs",
    mdblist_tracking "../../shared/src/mdblist_tracking.rs",
    media_roots "../../shared/src/media_roots.rs",
    plugins "../../shared/src/plugins.rs",
    related "../../shared/src/related.rs",
    server_marks "../../shared/src/servers_watched.rs",
    servers "../../shared/src/servers.rs",
    servers_matcher "../../shared/src/servers_matcher.rs",
    servers_plex "../../shared/src/servers_plex.rs",
    servers_silo "../../shared/src/servers_silo.rs",
    servers_streams "../../shared/src/servers_streams.rs",
    shuffle "../../shared/src/shuffle.rs",
    simkl "../../shared/src/simkl.rs",
    simkl_library "../../shared/src/simkl_library.rs",
    simkl_tracking "../../shared/src/simkl_tracking.rs",
    skip_segments "../../shared/src/skip_segments.rs",
    source_coordinator "../../shared/src/source_coordinator.rs",
    tracking "../../shared/src/tracking.rs",
    tracking_ratings "../../shared/src/tracking_ratings.rs",
    tracking_scrobble "../../shared/src/tracking_scrobble.rs",
    trakt "../../shared/src/trakt.rs",
    trakt_episode_mapping "../../shared/src/trakt_episode_mapping.rs",
    trakt_library "../../shared/src/trakt_library.rs",
    trakt_progress "../../shared/src/trakt_progress.rs",
    trakt_sync "../../shared/src/trakt_sync.rs",
    trakt_watched "../../shared/src/trakt_watched.rs",
    usenet "../../shared/src/usenet.rs",
    usenet_platform "../../shared/src/usenet_platform.rs",
    usenet_storage "../../shared/src/usenet_storage.rs",
    watch_progress "../../shared/src/watch_progress.rs",
    watched "../../shared/src/watched.rs",
}

pub(crate) mod auth {
    pub use crate::host::{ActiveApi, Shell};
    /// The native sync ends a session that ran out, so the calendar does not.
    pub(crate) async fn sign_out_if_session_invalid(_: &crate::AppHandle, _: &nuvio_sync::AuthError) {}
}

pub(crate) mod api {
    pub use crate::host::ApiState;
    use nuvio_core::{library::LibraryItem, meta::MetaDetails};

    /// What the fallback app sends to the account after a change.
    pub enum Change {
        Addons,
        Library,
        HomeCatalog,
        ProfileSettings,
        ProviderCredentials,
        MediaServers,
        Collections,
    }

    /// `LibraryRemovalConfirmationRequiredException`, as `api.rs` marks it.
    pub const REMOVAL_CONFIRMATION_REQUIRED: &str = "removal-confirmation-required:";

    /// `api.rs`: whether results carry their size as a badge.
    pub(crate) struct StreamBadgeSettings {
        pub show_file_size_badges: bool,
    }
    pub(crate) fn load_stream_badge_settings(state: &ApiState) -> StreamBadgeSettings {
        let saved = state.get_setting("show_file_size_badges").ok().flatten();
        StreamBadgeSettings {
            show_file_size_badges: saved.and_then(|on| on.trim().parse().ok()).unwrap_or(true),
        }
    }

    /// `api.rs`: how subtitles are chosen.
    pub(crate) struct SubtitleSettings {
        pub preferred_language: String,
        pub secondary_language: Option<String>,
        pub strip_sdh: bool,
        pub use_forced_subtitles: bool,
        pub show_only_preferred_languages: bool,
        pub has_preferred_language: bool,
    }
    /// `api.rs`: only the languages of its rows matter here.
    pub(crate) struct AudioSettings {
        pub preferred_language: String,
        pub secondary_language: Option<String>,
    }
    impl AudioSettings {
        pub fn with_languages(preferred_language: String, secondary_language: Option<String>) -> Self {
            Self {
                preferred_language,
                secondary_language,
            }
        }
    }
    /// A saved language, or one of the options that stand for no language of their own.
    fn language(state: &ApiState, key: &str, options: &[&str]) -> Result<Option<String>, String> {
        let saved = state.get_setting(key).map_err(|error| error.to_string())?;
        let Some(saved) = saved.as_deref().map(str::trim) else {
            return Ok(None);
        };
        if options.iter().any(|option| saved.eq_ignore_ascii_case(option)) {
            return Ok(Some(saved.to_ascii_lowercase()));
        }
        Ok(nuvio_player::languages::normalize_language_code(saved))
    }
    pub(crate) fn load_audio_settings(state: &ApiState) -> Result<AudioSettings, String> {
        use nuvio_player::languages::audio_option::{DEFAULT, DEVICE, ORIGINAL};
        let read = |key| language(state, key, &[DEFAULT, DEVICE, ORIGINAL]);
        Ok(AudioSettings::with_languages(
            read("preferred_audio_language")?.unwrap_or_else(|| DEVICE.into()),
            read("secondary_preferred_audio_language")?,
        ))
    }
    pub(crate) fn load_autosync_preferences(
        state: &ApiState,
    ) -> Result<nuvio_player::autosync::Preferences, String> {
        use nuvio_player::autosync::Preferences;
        let read = |key| state.get_setting(key).map_err(|error| error.to_string());
        Ok(Preferences::from_stored(
            read(Preferences::ENABLED_KEY)?.as_deref(),
            read(Preferences::AGGRESSIVE_KEY)?.as_deref(),
            read(Preferences::TOLERANCE_KEY)?.as_deref(),
        ))
    }
    pub(crate) fn load_skip_segments_settings(
        state: &ApiState,
    ) -> Result<nuvio_player::skip_intro::SkipSegmentsSettings, String> {
        Ok(crate::skip_settings(|key| state.get_setting(key).ok().flatten()))
    }
    /// Where IntroDB answers.
    pub(crate) fn introdb_base_url() -> Option<String> {
        if let Some(stand_in) = crate::INTRODB.lock().ok()?.clone() {
            return Some(stand_in);
        }
        crate::build_env::runtime_override("INTRODB_API_URL")
            .or_else(|| option_env!("INTRODB_API_URL").map(ToString::to_string))
            .or_else(|| Some("https://api.introdb.app".to_string()))
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    }
    /// `resolveParentalGuideImdbId`: from the title's or the video's id, its details or TMDB.
    pub(crate) async fn parental_guide_imdb_id(
        state: &ApiState,
        kind: &str,
        parent_meta_id: &str,
        video_id: &str,
    ) -> Option<String> {
        use nuvio_metadata::parental_guide::{extract_imdb_id, extract_tmdb_id};
        if let Some(imdb_id) = extract_imdb_id(parent_meta_id).or_else(|| extract_imdb_id(video_id)) {
            return Some(imdb_id);
        }
        if let Some(imdb_id) = playing_meta_imdb_id(state, kind, parent_meta_id).await {
            return Some(imdb_id);
        }
        let tmdb_id = extract_tmdb_id(parent_meta_id).or_else(|| extract_tmdb_id(video_id))?;
        let settings = crate::tmdb::load(state);
        let api_key = settings.effective_api_key(crate::tmdb::bundled_api_key());
        state.tmdb.ids().tmdb_to_imdb(api_key, tmdb_id, kind).await
    }
    /// The IMDb id the details of a title name, for one whose own id is another service's.
    pub(crate) async fn playing_meta_imdb_id(
        state: &ApiState,
        kind: &str,
        parent_meta_id: &str,
    ) -> Option<String> {
        let meta = fetch_meta(state, kind, parent_meta_id).await.ok();
        meta.filter(|meta| meta.id == parent_meta_id)
            .and_then(|meta| meta.imdb_id)
            .filter(|imdb_id| imdb_id.starts_with("tt"))
    }

    pub(crate) fn load_subtitle_settings(state: &ApiState) -> Result<SubtitleSettings, String> {
        use nuvio_player::languages::subtitle_option::{DEVICE, FORCED, NONE};
        let read = |key| language(state, key, &[NONE, DEVICE, FORCED]);
        let flag = |key: &str, default: bool| {
            let saved = state.get_setting(key).map_err(|error| error.to_string())?;
            Ok::<_, String>(saved.and_then(|value| value.parse().ok()).unwrap_or(default))
        };
        let preferred_language = read("preferred_subtitle_language")?.unwrap_or_else(|| NONE.into());
        let secondary_language = read("secondary_preferred_subtitle_language")?;
        Ok(SubtitleSettings {
            has_preferred_language: nuvio_player::languages::has_preferred_subtitle_language(
                &preferred_language,
                secondary_language.as_deref(),
                &crate::device_language_tags(),
            ),
            preferred_language,
            secondary_language,
            strip_sdh: flag("subtitle_strip_sdh", false)?,
            use_forced_subtitles: flag("subtitle_use_forced_subtitles", true)?,
            show_only_preferred_languages: flag("subtitle_show_only_preferred_languages", false)?,
        })
    }

    pub async fn fetch_meta(state: &ApiState, kind: &str, id: &str) -> Result<MetaDetails, String> {
        use nuvio_engines::servers::models::ServerItemRef;
        if let Some(item) = ServerItemRef::parse(Some(id)) {
            let asked = crate::servers::call(state, &item.connection_id, |provider, session| {
                let item = item.item_id.clone();
                async move { provider.details(&session, &item).await }
            });
            let details = asked
                .await
                .map_err(|error| crate::servers::server_error_code(&error))?;
            return Ok(details.meta);
        }
        state.host.details(kind.to_owned(), id.to_owned()).await
    }
    /// The dates of a series are read past every cache.
    pub async fn fetch_meta_uncached(state: &ApiState, kind: &str, id: &str) -> Result<MetaDetails, String> {
        fetch_meta(state, kind, id).await
    }
    pub(crate) fn emit_library_changed(app: &crate::AppHandle) {
        use crate::Emitter;
        let _ = app.emit("library-changed", ());
    }
    /// The titles of the library in use, `api.rs::library_items`.
    pub(crate) fn library_items(
        app: &crate::AppHandle,
        state: &crate::auth::ActiveApi,
    ) -> Result<Vec<LibraryItem>, String> {
        if crate::trakt_library::is_active(state) {
            use crate::Manager;
            let trakt = app.state::<crate::trakt_library::TraktLibrary>();
            return Ok(trakt.snapshot(&state.shared()).all_items);
        }
        if crate::mdblist_library::is_active(state) {
            crate::mdblist_library::spawn_refresh(app, false);
            return Ok(crate::mdblist_library::snapshot(app, &state.shared()).items);
        }
        if crate::simkl_library::is_active(state) {
            let simkl = crate::simkl_library::snapshot(app, &state.shared());
            return Ok(simkl.projection.items.clone());
        }
        state
            .database()
            .load_library(state.profile())
            .map_err(|error| error.to_string())
    }
}

pub(crate) mod cloud {
    use crate::{Emitter, api::ApiState};
    use std::sync::atomic::{AtomicBool, Ordering};

    /// The profile's Nuvio library has been read from the account, or will not be.
    pub(crate) const EVENT_LIBRARY_PULLED: &str = "library-pulled";

    /// The native account sync finds changes by itself (`services/sync.rs`).
    #[derive(Default)]
    pub(crate) struct CloudSync(AtomicBool);
    impl CloudSync {
        pub(crate) fn changed(&self, _: &crate::AppHandle, _: crate::api::Change) {}
        pub(crate) fn library_answered(&self, app: &crate::AppHandle) {
            if !self.0.swap(true, Ordering::SeqCst) {
                let _ = app.emit(EVENT_LIBRARY_PULLED, ());
            }
        }
        /// The library of a service is never read into Nuvio's, so nothing is waited for then.
        pub(crate) fn library_awaited(&self, api: &ApiState) -> bool {
            !self.0.load(Ordering::SeqCst)
                && !crate::trakt_library::is_active(api)
                && !crate::mdblist_library::is_active(api)
                && !crate::simkl_library::is_active(api)
        }
    }
}

/// `api.rs::load_skip_segments_settings`, from saved settings.
pub fn skip_settings(
    read: impl Fn(&str) -> Option<String>,
) -> nuvio_player::skip_intro::SkipSegmentsSettings {
    use nuvio_player::skip_intro::{AutoSkipSegmentType, SkipSegmentsSettings};
    let flag = |key: &str| read(key).and_then(|on| on.trim().parse::<bool>().ok());
    let credits = flag("auto_skip_movie_credits").unwrap_or(false);
    SkipSegmentsSettings {
        skip_intro_enabled: flag("skip_intro_enabled")
            .unwrap_or(SkipSegmentsSettings::default().skip_intro_enabled),
        auto_skip_segment_types: match read("auto_skip_segment_types") {
            Some(saved) => SkipSegmentsSettings::decode_auto_skip_csv(Some(&saved)),
            // What was saved before there was more than one to choose from.
            None if credits => vec![AutoSkipSegmentType::MovieCredits],
            None => Vec::new(),
        },
        anime_skip_enabled: flag("animeskip_enabled").unwrap_or(false),
        anime_skip_client_id: read("animeskip_client_id").unwrap_or_default(),
        intro_submit_enabled: flag("intro_submit_enabled").unwrap_or(false),
        intro_db_api_key: read("introdb_api_key").unwrap_or_default(),
    }
}

/// A test's own server in the place of IntroDB.
static INTRODB: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
pub fn stand_in_for_introdb(address: Option<String>) {
    *INTRODB.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = address;
}
pub fn introdb_has_stand_in() -> bool {
    INTRODB
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .is_some()
}

pub mod player_host;
pub use player_host::{
    Playing, SpeechModelState, SubtitleLanguage, SubtitleLine, SubtitleOption, SubtitlePanel, Subtitles,
};

pub(crate) mod stream_auto_play {
    use nuvio_core::stream_auto_play::cache;

    /// The native app keeps the last link itself (`services/last_link.rs`): it is left here.
    #[derive(Clone, Default, serde::Deserialize)]
    pub struct LinkCacheTarget {
        #[serde(skip)]
        pub kept: std::sync::Arc<std::sync::Mutex<Option<cache::CachedStreamLink>>>,
    }
    pub(crate) fn save_link(
        _: &crate::api::ApiState,
        target: &LinkCacheTarget,
        link: cache::CachedStreamLink,
    ) -> Result<(), String> {
        *target
            .kept
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(link);
        Ok(())
    }

    /// `BingeGroupCacheRepository.save`.
    pub(crate) fn save_binge_group(
        state: &crate::api::ApiState,
        content_id: &str,
        binge_group: &str,
        filename: Option<&str>,
        info_hash: Option<&str>,
    ) {
        let [group_key, filename_key, info_hash_key] = cache::binge_group_keys(content_id);
        let _ = state.set_setting(&group_key, binge_group);
        for (key, value) in [(filename_key, filename), (info_hash_key, info_hash)] {
            let _ = match value.filter(|value| !value.trim().is_empty()) {
                Some(value) => state.set_setting(&key, value),
                None => state.remove_setting(&key),
            };
        }
    }
}

pub(crate) mod downloads {
    /// The native app keeps no subtitles next to its downloads.
    pub(crate) fn local_subtitles_for_uri(_: &str) -> Vec<nuvio_core::streams::StreamSubtitle> {
        Vec::new()
    }
}

/// The languages of the device, `nuvio-platform`'s function of that name.
pub fn device_language_tags() -> Vec<String> {
    sys_locale::get_locales().take(16).collect()
}

/// `local_data_subdir`: what may be deleted at any time.
pub(crate) fn local_data_subdir(app: &AppHandle, name: &str) -> Option<std::path::PathBuf> {
    app.host().cache_dir().map(|dir| dir.join(name))
}

/// The native app asks for the file itself and leaves it here, for the included module that would
/// ask with `rfd`.
#[derive(Clone, Default)]
pub struct FileDialog;
static PICKED: std::sync::Mutex<Option<std::path::PathBuf>> = std::sync::Mutex::new(None);
pub fn picked(file: std::path::PathBuf) {
    *PICKED.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(file);
}
impl FileDialog {
    pub fn new() -> Self {
        Self
    }
    pub fn add_filter(self, _: &str, _: &[&str]) -> Self {
        self
    }
    pub fn pick_file(&self) -> Option<std::path::PathBuf> {
        PICKED
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
    }
    pub fn pick_folder(&self) -> Option<std::path::PathBuf> {
        None
    }
}

pub(crate) mod build_env {
    /// As in the fallback app: only debug builds listen to the environment.
    pub(crate) fn runtime_override(name: &str) -> Option<String> {
        if cfg!(debug_assertions) {
            std::env::var(name).ok()
        } else {
            None
        }
    }
}

pub(crate) mod tmdb {
    use nuvio_metadata::tmdb::TmdbSettings;

    pub fn bundled_api_key() -> &'static str {
        option_env!("TMDB_API_KEY").unwrap_or_default().trim()
    }
    pub fn load(api: &crate::api::ApiState) -> TmdbSettings {
        TmdbSettings::load(|key| api.get_setting(key).ok().flatten())
    }
}

/// `AudioSyncShell` is asked for like every other state, which has no arguments. Speech models are
/// the computer's, not a profile's, and lie where the fallback app keeps them.
static SPEECH: std::sync::OnceLock<(std::path::PathBuf, std::path::PathBuf)> = std::sync::OnceLock::new();
/// Where speech models are kept, and what may be deleted at any time. Call it before the first video.
pub fn keep_speech_models_in(data: std::path::PathBuf, cache: std::path::PathBuf) {
    let _ = SPEECH.set((data, cache));
}
impl Default for audiosync::AudioSyncShell {
    fn default() -> Self {
        let (data, cache) = SPEECH.get().cloned().unwrap_or_else(|| {
            let nowhere = std::env::temp_dir().join("nuvio-gpui-speech");
            (nowhere.join("data"), nowhere.join("cache"))
        });
        Self::new(data, cache)
    }
}

pub(crate) mod stream_search {
    pub(crate) const LOG: &str = "nuvio::streams";
}

/// Playing from a server and downloading from it are the native app's (`services/media_servers.rs`).
pub(crate) mod servers_playback {
    use nuvio_core::streams::StreamItem;
    use nuvio_engines::servers::{ServerError, ServerFailure};
    use std::sync::Arc;
    pub(crate) struct Track {
        pub selected: bool,
    }
    /// The native app does not ask a media server to draw subtitles into the picture.
    pub(crate) fn burn_in_subtitles(_: Option<&str>) -> Vec<Track> {
        Vec::new()
    }
    pub(crate) async fn prepare(
        _: &Arc<crate::api::ApiState>,
        _: StreamItem,
    ) -> Result<StreamItem, ServerError> {
        Err(ServerError::Failure(ServerFailure::Unsupported))
    }
    pub(crate) use prepare as prepare_download;
}

/// Whether another device of the account asked for alerts of new episodes. The calendar then keeps
/// its dates fresh although it is closed, as it does in the fallback app.
pub(crate) mod notifications {
    pub(crate) fn alerts_enabled(api: &crate::api::ApiState) -> bool {
        let saved = api.get_setting("episode_release_alerts_enabled").ok().flatten();
        saved.is_some_and(|value| value.trim().eq_ignore_ascii_case("true"))
    }
}
