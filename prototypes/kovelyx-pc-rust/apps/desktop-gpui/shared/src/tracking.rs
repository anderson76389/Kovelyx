//! Shell-side tracking source selection (`TraktSettingsRepository`, `TrackingSettings.kt`,
//! `TrackingSources.kt` at `upstream/Dev` @ `3bc13a527`), stored in the profile's
//! `trakt_settings` payload.

use crate::api::ApiState;
use crate::auth::ActiveApi;
use nuvio_trackers::tracking::{
    LibrarySourceMode, MoreLikeThisSource, PENDING_WATCH_PROGRESS_SOURCE_KEY,
    PendingWatchProgressSourceChange, SimklAnimeIdPreference, SimklRewatchMode, TRAKT_SETTINGS_STORAGE_KEY,
    TrackingProviderId, TrackingSettings, TrackingSettingsPatch, WatchProgressSource,
    effective_library_source_mode, effective_watch_progress_source,
};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};

/// The port's earlier key (whole-struct JSON); read once into `trakt_settings`.
const LEGACY_TRACKING_SETTINGS_KEY: &str = "tracking_settings";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackingSettingsUiState {
    pub watch_progress_source: WatchProgressSource,
    pub effective_watch_progress_source: WatchProgressSource,
    pub library_source_mode: LibrarySourceMode,
    pub effective_library_source_mode: LibrarySourceMode,
    pub more_like_this_source: MoreLikeThisSource,
    pub continue_watching_days_cap: i32,
    pub simkl_anime_id_preference: SimklAnimeIdPreference,
    pub simkl_rewatch_mode: SimklRewatchMode,
    pub simkl_watched_threshold_percent: i32,
    #[serde(rename = "mdbListWatchedThresholdPercent")]
    pub mdblist_watched_threshold_percent: i32,
    pub rating_source: Option<TrackingProviderId>,
    pub connected_providers: Vec<TrackingProviderId>,
}

#[derive(Clone, Serialize)]
struct ProfileChanged {
    profile: i32,
}

/// `TraktSettingsRepository.loadFromDisk`.
pub(crate) fn load_settings(api: &ApiState) -> TrackingSettings {
    let stored = api.get_setting(TRAKT_SETTINGS_STORAGE_KEY).ok().flatten();
    if stored.is_none()
        && let Some(legacy) = api
            .get_setting(LEGACY_TRACKING_SETTINGS_KEY)
            .ok()
            .flatten()
            .and_then(|raw| serde_json::from_str::<TrackingSettings>(&raw).ok())
    {
        let migrated = TrackingSettings {
            continue_watching_days_cap: nuvio_trackers::tracking::normalize_continue_watching_days_cap(
                legacy.continue_watching_days_cap,
            ),
            ..legacy
        };
        if save_settings(api, &migrated).is_ok() {
            let _ = api.remove_setting(LEGACY_TRACKING_SETTINGS_KEY);
        }
        return migrated;
    }
    TrackingSettings::decode(stored.as_deref())
}

/// `TraktSettingsRepository.persist`.
fn save_settings(api: &ApiState, settings: &TrackingSettings) -> Result<(), String> {
    api.set_setting(TRAKT_SETTINGS_STORAGE_KEY, &settings.encode())
        .map_err(|e| e.to_string())
}

fn is_provider_connected(api: &ApiState, provider: TrackingProviderId) -> bool {
    match provider {
        TrackingProviderId::Trakt => crate::trakt::is_connected(api),
        TrackingProviderId::Simkl => crate::simkl::is_connected(api),
        TrackingProviderId::MdbList => crate::mdblist::is_connected(api),
    }
}

/// `effectiveWatchProgressSource`: the selected source when its provider is connected, else
/// Nuvio Sync.
pub(crate) fn progress_source(api: &ApiState) -> WatchProgressSource {
    effective_watch_progress_source(load_settings(api).watch_progress_source, |provider| {
        is_provider_connected(api, provider)
    })
}

fn build_ui_state(api: &ApiState) -> TrackingSettingsUiState {
    let settings = load_settings(api);
    let is_auth = |p: TrackingProviderId| is_provider_connected(api, p);
    let mut connected_providers = Vec::new();
    for p in [
        TrackingProviderId::Trakt,
        TrackingProviderId::Simkl,
        TrackingProviderId::MdbList,
    ] {
        if is_auth(p) {
            connected_providers.push(p);
        }
    }
    TrackingSettingsUiState {
        watch_progress_source: settings.watch_progress_source,
        effective_watch_progress_source: effective_watch_progress_source(
            settings.watch_progress_source,
            is_auth,
        ),
        library_source_mode: settings.library_source_mode,
        effective_library_source_mode: effective_library_source_mode(settings.library_source_mode, is_auth),
        more_like_this_source: settings.more_like_this_source,
        continue_watching_days_cap: settings.continue_watching_days_cap,
        simkl_anime_id_preference: settings.simkl_anime_id_preference,
        simkl_rewatch_mode: settings.simkl_rewatch_mode,
        simkl_watched_threshold_percent: settings.simkl_watched_threshold_percent,
        mdblist_watched_threshold_percent: settings.mdblist_watched_threshold_percent,
        rating_source: settings.rating_source,
        connected_providers,
    }
}

#[tauri::command]
pub fn tracking_settings_get(state: ActiveApi) -> TrackingSettingsUiState {
    build_ui_state(&state)
}

/// The `TrackingSettingsRepository` setters: a partial change of the stored preferences.
#[tauri::command]
pub async fn tracking_settings_set(
    app: AppHandle,
    state: ActiveApi,
    patch: TrackingSettingsPatch,
) -> Result<TrackingSettingsUiState, String> {
    let previous = load_settings(&state);
    let normalized = patch.apply(&previous);
    if normalized == previous {
        return Ok(build_ui_state(&state));
    }
    save_settings(&state, &normalized)?;
    // The profile settings blob carries `trakt_settings_payload` (`ProfileSettingsSync.kt:207,274`).
    state.notify(crate::api::Change::ProfileSettings);
    // `setWatchProgressSource`: a signed-in (non-anonymous) account records the change in
    // `ProfileSettingsWatchSourceOutbox`.
    if previous.watch_progress_source != normalized.watch_progress_source
        && let Ok(accounts) = app.state::<crate::auth::Shell>().accounts()
        && let Some(user) = accounts.current_user().await
        && !user.is_anonymous
    {
        let change = PendingWatchProgressSourceChange {
            account_id: user.id,
            profile_id: state.profile(),
            source: normalized.watch_progress_source,
        };
        if let Ok(raw) = serde_json::to_string(&change) {
            let _ = state.set_setting(PENDING_WATCH_PROGRESS_SOURCE_KEY, &raw);
        }
    }
    apply_tracking_change(&app, &state.shared(), &previous, &normalized);
    if previous.simkl_rewatch_mode != normalized.simkl_rewatch_mode {
        crate::simkl_tracking::on_rewatch_mode_changed(&app, &state.shared(), normalized.simkl_rewatch_mode);
    }
    Ok(build_ui_state(&state))
}

/// What follows a change of the tracking settings, from a setter or from a pulled profile
/// settings blob (`TrackingSettingsRepository.onProfileChanged`, whose `uiState` the ratings,
/// progress, watched and library repositories follow).
pub(crate) fn apply_tracking_change(
    app: &AppHandle,
    state: &std::sync::Arc<ApiState>,
    previous: &TrackingSettings,
    normalized: &TrackingSettings,
) {
    let app = app.clone();
    // `TrackingRatings.setSource` → `onEnabled`.
    if previous.rating_source != normalized.rating_source {
        crate::tracking_ratings::on_source_changed(&app, state, normalized.rating_source);
    }
    // `selectWatchProgressSource`: `refresh(sourceChanged = true)`. The Continue Watching window is
    // only applied to the rows already read.
    if previous.watch_progress_source != normalized.watch_progress_source
        && crate::trakt_progress::is_active(state)
    {
        crate::trakt_progress::spawn_forced_refresh(&app);
    }
    // `setSimklAnimeIdPreference` -> `SimklSyncRepository.invalidateProjections`.
    if previous.simkl_anime_id_preference != normalized.simkl_anime_id_preference {
        crate::simkl::invalidate_projections(&app, state);
    }
    // `refreshForSource(sourceChanged = true)` for MDBList and Simkl.
    if previous.watch_progress_source != normalized.watch_progress_source {
        crate::mdblist_tracking::spawn_refresh(&app, false);
        crate::simkl_tracking::spawn_refresh(&app);
    }
    // `LibraryRepository`: a new library source publishes and refreshes its provider.
    if previous.library_source_mode != normalized.library_source_mode {
        crate::trakt_library::spawn_refresh(&app, false);
        crate::mdblist_library::spawn_refresh(&app, false);
        crate::simkl_library::spawn_refresh(&app, false);
        let _ = app.emit(
            "cloud-sync",
            serde_json::json!({ "profile": state.profile(), "addons": false, "library": true, "home": false, "settings": false }),
        );
        crate::api::emit_library_changed(&app);
    }
    // `WatchedRepository.refreshForSource` for the newly effective source.
    if previous.watch_progress_source != normalized.watch_progress_source {
        if crate::watched::active_source(state).is_some() {
            crate::watched::spawn_provider_refresh(&app);
        }
        let _ = app.emit(
            crate::watched::EVENT_WATCHED,
            ProfileChanged {
                profile: state.profile(),
            },
        );
    }
    let _ = app.emit(
        crate::watch_progress::EVENT_WATCH_PROGRESS,
        ProfileChanged {
            profile: state.profile(),
        },
    );
}
