//! Provider-neutral tracking domain (`TrackingProvider.kt`, `TrackingSources.kt`,
//! `TrackingSettings.kt`, `TrackingReads.kt`) at `upstream/Dev` @ `3bc13a527`.

use crate::completion::{WATCHED_THRESHOLD_DEFAULT_PERCENT, coerce_watched_threshold_percent};
use serde::{Deserialize, Serialize};

pub const DEFAULT_CONTINUE_WATCHING_DAYS_CAP: i32 = 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum TrackingProviderId {
    Trakt,
    Simkl,
    #[serde(rename = "MDBLIST")]
    MdbList,
}

impl TrackingProviderId {
    pub fn storage_id(self) -> &'static str {
        match self {
            Self::Trakt => "trakt",
            Self::Simkl => "simkl",
            Self::MdbList => "mdblist",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Trakt => "Trakt",
            Self::Simkl => "Simkl",
            Self::MdbList => "MDBList",
        }
    }

    pub fn from_storage(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "trakt" => Some(Self::Trakt),
            "simkl" => Some(Self::Simkl),
            "mdblist" => Some(Self::MdbList),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum WatchProgressSource {
    Trakt,
    Simkl,
    #[default]
    NuvioSync,
    #[serde(rename = "MDBLIST")]
    MdbList,
}

impl WatchProgressSource {
    pub fn provider_id(self) -> Option<TrackingProviderId> {
        match self {
            Self::Trakt => Some(TrackingProviderId::Trakt),
            Self::Simkl => Some(TrackingProviderId::Simkl),
            Self::MdbList => Some(TrackingProviderId::MdbList),
            Self::NuvioSync => None,
        }
    }

    /// The active progress provider's `ownsCompletedHistoryProjection` (`TrackingReads.kt:140`):
    /// Trakt (`TraktTrackingProgressProvider.kt:21`) and MDBList
    /// (`MdbListTrackingProgressProvider.kt:22`) project completed history themselves; Simkl keeps
    /// the default `false` and Nuvio Sync has no provider.
    pub fn owns_completed_history_projection(self) -> bool {
        matches!(self, Self::Trakt | Self::MdbList)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum LibrarySourceMode {
    #[default]
    Local,
    Trakt,
    Simkl,
    #[serde(rename = "MDBLIST")]
    MdbList,
}

impl LibrarySourceMode {
    pub fn provider_id(self) -> Option<TrackingProviderId> {
        match self {
            Self::Local => None,
            Self::Trakt => Some(TrackingProviderId::Trakt),
            Self::Simkl => Some(TrackingProviderId::Simkl),
            Self::MdbList => Some(TrackingProviderId::MdbList),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum MoreLikeThisSource {
    #[default]
    Trakt,
    Tmdb,
    Simkl,
}

/// `SimklAnimeIdPreference`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum SimklAnimeIdPreference {
    /// `DEFAULT_SIMKL_ANIME_ID_PREFERENCE`.
    #[default]
    Imdb,
    Mal,
    Kitsu,
    Tvdb,
}

/// `SimklRewatchMode`: how rewatches are recorded on Simkl.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum SimklRewatchMode {
    #[default]
    Off,
    SemiAutomatic,
    Automatic,
}

impl SimklRewatchMode {
    /// `fromStorage`: the enum name in any case, else Off.
    fn from_storage(value: Option<&str>) -> Self {
        from_name(value.map(|name| name.trim().to_uppercase()).as_deref(), Self::Off)
    }
}

/// `TraktSettingsStorage` (`ProfileScopedKey.of("trakt_settings")`).
pub const TRAKT_SETTINGS_STORAGE_KEY: &str = "trakt_settings";
/// `TraktSettingsStorage.pendingWatchProgressSourceKey`.
pub const PENDING_WATCH_PROGRESS_SOURCE_KEY: &str = "pending_watch_progress_source";

/// `TraktSettingsUiState`: the per-profile tracking source preferences.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TrackingSettings {
    pub watch_progress_source: WatchProgressSource,
    pub continue_watching_days_cap: i32,
    pub library_source_mode: LibrarySourceMode,
    pub more_like_this_source: MoreLikeThisSource,
    pub simkl_anime_id_preference: SimklAnimeIdPreference,
    pub simkl_rewatch_mode: SimklRewatchMode,
    /// Where a Simkl playback counts as finished, in percent.
    pub simkl_watched_threshold_percent: i32,
    /// Where an MDBList playback counts as finished, in percent.
    #[serde(rename = "mdbListWatchedThresholdPercent")]
    pub mdblist_watched_threshold_percent: i32,
    pub rating_source: Option<TrackingProviderId>,
}

impl Default for TrackingSettings {
    fn default() -> Self {
        Self {
            // `DEFAULT_WATCH_PROGRESS_SOURCE` / `DEFAULT_LIBRARY_SOURCE_MODE`: Trakt, used only
            // while it is connected (`effectiveWatchProgressSource`).
            watch_progress_source: WatchProgressSource::Trakt,
            continue_watching_days_cap: DEFAULT_CONTINUE_WATCHING_DAYS_CAP,
            library_source_mode: LibrarySourceMode::Trakt,
            more_like_this_source: MoreLikeThisSource::Trakt,
            simkl_anime_id_preference: SimklAnimeIdPreference::Imdb,
            simkl_rewatch_mode: SimklRewatchMode::Off,
            simkl_watched_threshold_percent: WATCHED_THRESHOLD_DEFAULT_PERCENT,
            mdblist_watched_threshold_percent: WATCHED_THRESHOLD_DEFAULT_PERCENT,
            rating_source: None,
        }
    }
}

/// `normalizeTraktContinueWatchingDaysCap`: 0 (all) or 7..=365.
pub fn normalize_continue_watching_days_cap(days: i32) -> i32 {
    crate::trakt_progress::normalize_trakt_continue_watching_days_cap(days)
}

/// The upstream enum `name`, the stored form.
fn enum_name<T: Serialize>(value: T) -> Option<String> {
    match serde_json::to_value(value).ok()? {
        serde_json::Value::String(name) => Some(name),
        _ => None,
    }
}

/// `fromStorage`: the exact enum name, else the default.
fn from_name<T: for<'de> Deserialize<'de>>(value: Option<&str>, default: T) -> T {
    value
        .and_then(|name| serde_json::from_value(serde_json::Value::String(name.to_owned())).ok())
        .unwrap_or(default)
}

/// `StoredTraktSettings` (`encodeDefaults = true`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredTraktSettings {
    #[serde(default)]
    watch_progress_source: Option<String>,
    #[serde(default = "default_days_cap")]
    continue_watching_days_cap: i32,
    #[serde(default)]
    library_source_mode: Option<String>,
    #[serde(default)]
    more_like_this_source: Option<String>,
    #[serde(default)]
    simkl_anime_id_preference: Option<String>,
    #[serde(default)]
    simkl_rewatch_mode: Option<String>,
    #[serde(default)]
    simkl_watched_threshold_percent: Option<i32>,
    #[serde(default, rename = "mdbListWatchedThresholdPercent")]
    mdblist_watched_threshold_percent: Option<i32>,
    #[serde(default)]
    rating_source: Option<String>,
}

fn default_days_cap() -> i32 {
    DEFAULT_CONTINUE_WATCHING_DAYS_CAP
}

impl TrackingSettings {
    /// `loadFromDisk`: an empty or unreadable payload gives the defaults.
    pub fn decode(payload: Option<&str>) -> Self {
        let payload = payload.unwrap_or_default().trim();
        if payload.is_empty() {
            return Self::default();
        }
        let Ok(stored) = serde_json::from_str::<StoredTraktSettings>(payload) else {
            return Self::default();
        };
        let defaults = Self::default();
        let threshold = |stored: Option<i32>| {
            coerce_watched_threshold_percent(stored.unwrap_or(WATCHED_THRESHOLD_DEFAULT_PERCENT))
        };
        Self {
            watch_progress_source: from_name(
                stored.watch_progress_source.as_deref(),
                defaults.watch_progress_source,
            ),
            continue_watching_days_cap: normalize_continue_watching_days_cap(
                stored.continue_watching_days_cap,
            ),
            library_source_mode: from_name(
                stored.library_source_mode.as_deref(),
                defaults.library_source_mode,
            ),
            more_like_this_source: from_name(
                stored.more_like_this_source.as_deref(),
                defaults.more_like_this_source,
            ),
            simkl_anime_id_preference: from_name(
                stored.simkl_anime_id_preference.as_deref(),
                defaults.simkl_anime_id_preference,
            ),
            simkl_rewatch_mode: SimklRewatchMode::from_storage(stored.simkl_rewatch_mode.as_deref()),
            simkl_watched_threshold_percent: threshold(stored.simkl_watched_threshold_percent),
            mdblist_watched_threshold_percent: threshold(stored.mdblist_watched_threshold_percent),
            // `TrackingProviderId.fromStorage`: storage id or name, any case.
            rating_source: stored.rating_source.as_deref().and_then(|value| {
                TrackingProviderId::from_storage(value).or_else(|| {
                    [
                        TrackingProviderId::Trakt,
                        TrackingProviderId::Simkl,
                        TrackingProviderId::MdbList,
                    ]
                    .into_iter()
                    .find(|provider| {
                        enum_name(*provider).is_some_and(|name| name.eq_ignore_ascii_case(value.trim()))
                    })
                })
            }),
        }
    }

    /// `persist`.
    pub fn encode(&self) -> String {
        let stored = StoredTraktSettings {
            watch_progress_source: enum_name(self.watch_progress_source),
            continue_watching_days_cap: self.continue_watching_days_cap,
            library_source_mode: enum_name(self.library_source_mode),
            more_like_this_source: enum_name(self.more_like_this_source),
            simkl_anime_id_preference: enum_name(self.simkl_anime_id_preference),
            simkl_rewatch_mode: enum_name(self.simkl_rewatch_mode),
            simkl_watched_threshold_percent: Some(self.simkl_watched_threshold_percent),
            mdblist_watched_threshold_percent: Some(self.mdblist_watched_threshold_percent),
            rating_source: self
                .rating_source
                .map(|provider| provider.storage_id().to_owned()),
        };
        serde_json::to_string(&stored).unwrap_or_default()
    }
}

/// A partial update from the settings screen (`setWatchProgressSource`,
/// `setContinueWatchingDaysCap`, `setLibrarySourceMode`, `setMoreLikeThisSource`,
/// `setSimklAnimeIdPreference`, `setMdbListWatchedThresholdPercent`, `setRatingSource`).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TrackingSettingsPatch {
    pub watch_progress_source: Option<WatchProgressSource>,
    pub continue_watching_days_cap: Option<i32>,
    pub library_source_mode: Option<LibrarySourceMode>,
    pub more_like_this_source: Option<MoreLikeThisSource>,
    pub simkl_anime_id_preference: Option<SimklAnimeIdPreference>,
    pub simkl_rewatch_mode: Option<SimklRewatchMode>,
    pub simkl_watched_threshold_percent: Option<i32>,
    #[serde(rename = "mdbListWatchedThresholdPercent")]
    pub mdblist_watched_threshold_percent: Option<i32>,
    /// `Some(None)` clears the rating source.
    #[serde(deserialize_with = "deserialize_some")]
    pub rating_source: Option<Option<TrackingProviderId>>,
}

fn deserialize_some<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(deserializer).map(Some)
}

impl TrackingSettingsPatch {
    pub fn apply(&self, settings: &TrackingSettings) -> TrackingSettings {
        let mut next = settings.clone();
        if let Some(source) = self.watch_progress_source {
            next.watch_progress_source = source;
        }
        if let Some(days) = self.continue_watching_days_cap {
            next.continue_watching_days_cap = normalize_continue_watching_days_cap(days);
        }
        if let Some(mode) = self.library_source_mode {
            next.library_source_mode = mode;
        }
        if let Some(source) = self.more_like_this_source {
            next.more_like_this_source = source;
        }
        if let Some(preference) = self.simkl_anime_id_preference {
            next.simkl_anime_id_preference = preference;
        }
        if let Some(mode) = self.simkl_rewatch_mode {
            next.simkl_rewatch_mode = mode;
        }
        if let Some(percent) = self.simkl_watched_threshold_percent {
            next.simkl_watched_threshold_percent = coerce_watched_threshold_percent(percent);
        }
        if let Some(percent) = self.mdblist_watched_threshold_percent {
            next.mdblist_watched_threshold_percent = coerce_watched_threshold_percent(percent);
        }
        if let Some(source) = self.rating_source {
            next.rating_source = source;
        }
        next
    }
}

/// `PendingWatchProgressSourceChange` (`ProfileSettingsWatchSourceOutbox.record`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingWatchProgressSourceChange {
    pub account_id: String,
    pub profile_id: i32,
    pub source: WatchProgressSource,
}

/// Matches `effectiveWatchProgressSource` in `TrackingSources.kt`: falls back to `NUVIO_SYNC`
/// when the requested external provider is not authenticated.
pub fn effective_watch_progress_source<F>(
    requested: WatchProgressSource,
    is_authenticated: F,
) -> WatchProgressSource
where
    F: Fn(TrackingProviderId) -> bool,
{
    let Some(provider) = requested.provider_id() else {
        return WatchProgressSource::NuvioSync;
    };
    if is_authenticated(provider) {
        requested
    } else {
        WatchProgressSource::NuvioSync
    }
}

/// Matches `effectiveLibrarySourceMode` in `TrackingSources.kt`: falls back to `LOCAL`
/// when the requested external provider is not authenticated.
pub fn effective_library_source_mode<F>(
    requested: LibrarySourceMode,
    is_authenticated: F,
) -> LibrarySourceMode
where
    F: Fn(TrackingProviderId) -> bool,
{
    let Some(provider) = requested.provider_id() else {
        return LibrarySourceMode::Local;
    };
    if is_authenticated(provider) {
        requested
    } else {
        LibrarySourceMode::Local
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_trakt_and_mdblist_own_completed_history() {
        assert!(WatchProgressSource::Trakt.owns_completed_history_projection());
        assert!(WatchProgressSource::MdbList.owns_completed_history_projection());
        assert!(!WatchProgressSource::Simkl.owns_completed_history_projection());
        assert!(!WatchProgressSource::NuvioSync.owns_completed_history_projection());
    }

    #[test]
    fn effective_sources_fall_back_when_provider_is_not_authenticated() {
        assert_eq!(
            effective_watch_progress_source(WatchProgressSource::Trakt, |_| false),
            WatchProgressSource::NuvioSync
        );
        assert_eq!(
            effective_watch_progress_source(WatchProgressSource::Simkl, |p| {
                p == TrackingProviderId::Simkl
            }),
            WatchProgressSource::Simkl
        );
        assert_eq!(
            effective_library_source_mode(LibrarySourceMode::MdbList, |_| false),
            LibrarySourceMode::Local
        );
        assert_eq!(
            effective_library_source_mode(LibrarySourceMode::MdbList, |p| {
                p == TrackingProviderId::MdbList
            }),
            LibrarySourceMode::MdbList
        );
    }

    #[test]
    fn trakt_settings_payload_uses_upstream_names_and_normalization() {
        let settings = TrackingSettings::decode(Some(
            r#"{"watchProgressSource":"MDBLIST","continueWatchingDaysCap":999,"librarySourceMode":"bogus","moreLikeThisSource":"TMDB","simklAnimeIdPreference":"KITSU","simklRewatchMode":"semi_automatic","simklWatchedThresholdPercent":96,"mdbListWatchedThresholdPercent":12,"ratingSource":"Simkl"}"#,
        ));
        assert_eq!(settings.watch_progress_source, WatchProgressSource::MdbList);
        assert_eq!(settings.continue_watching_days_cap, 365);
        assert_eq!(settings.library_source_mode, LibrarySourceMode::Trakt);
        assert_eq!(settings.more_like_this_source, MoreLikeThisSource::Tmdb);
        assert_eq!(settings.simkl_anime_id_preference, SimklAnimeIdPreference::Kitsu);
        assert_eq!(settings.simkl_rewatch_mode, SimklRewatchMode::SemiAutomatic);
        assert_eq!(settings.simkl_watched_threshold_percent, 96);
        assert_eq!(settings.mdblist_watched_threshold_percent, 80);
        assert_eq!(settings.rating_source, Some(TrackingProviderId::Simkl));
        assert_eq!(
            settings.encode(),
            r#"{"watchProgressSource":"MDBLIST","continueWatchingDaysCap":365,"librarySourceMode":"TRAKT","moreLikeThisSource":"TMDB","simklAnimeIdPreference":"KITSU","simklRewatchMode":"SEMI_AUTOMATIC","simklWatchedThresholdPercent":96,"mdbListWatchedThresholdPercent":80,"ratingSource":"simkl"}"#
        );
        assert_eq!(
            TrackingSettings::decode(Some("{bad")),
            TrackingSettings::default()
        );
        assert_eq!(normalize_continue_watching_days_cap(0), 0);
        assert_eq!(normalize_continue_watching_days_cap(3), 7);
    }

    #[test]
    fn settings_patch_keeps_untouched_fields() {
        let base = TrackingSettings {
            rating_source: Some(TrackingProviderId::Trakt),
            ..TrackingSettings::default()
        };
        let patch: TrackingSettingsPatch = serde_json::from_str(r#"{"continueWatchingDaysCap":14}"#).unwrap();
        let next = patch.apply(&base);
        assert_eq!(next.continue_watching_days_cap, 14);
        assert_eq!(next.rating_source, Some(TrackingProviderId::Trakt));
        let threshold: TrackingSettingsPatch =
            serde_json::from_str(r#"{"mdbListWatchedThresholdPercent":140}"#).unwrap();
        assert_eq!(threshold.apply(&base).mdblist_watched_threshold_percent, 100);
        let clear: TrackingSettingsPatch = serde_json::from_str(r#"{"ratingSource":null}"#).unwrap();
        assert_eq!(clear.apply(&base).rating_source, None);
    }
}
