//! The profile settings blob (`ProfileSettingsSync`, `SyncPreferenceJson`,
//! `ProfileSettingsCredentialPolicy`).
//!
//! The desktop blob (`p_platform = "desktop"`) is shared with every desktop client and holds
//! features this port does not have yet. Only the keys listed in [`OWNED`] are read and written
//! here; every other section and key of the last pulled blob is sent back unchanged, so a push
//! never clears settings another client owns.

use serde_json::{Map, Value, json};

/// `MobileProfileSettingsBlob.version`.
pub const BLOB_VERSION: i64 = 4;
/// `DESKTOP_SYNC_PLATFORM`.
pub const DESKTOP_PLATFORM: &str = "desktop";

/// The `{ "type", "value" }` encodings of `SyncPreferenceJson`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SyncType {
    String,
    Boolean,
    Int,
    Float,
    /// `encodeSyncStringSet`: stored locally as a JSON array of strings.
    StringSet,
    /// `encodeSyncStringSet` for a set stored locally as comma-separated values
    /// (`auto_skip_segment_types`); an empty local value is the empty set.
    CsvStringSet,
}

/// A setting this port owns: blob section, upstream key, local storage key, type.
pub struct OwnedKey {
    pub section: &'static str,
    pub key: &'static str,
    pub local: &'static str,
    pub kind: SyncType,
}

/// Typed keys inside sections (`ThemeSettingsStorage`, `PlayerSettingsStorage`,
/// `StreamBadgeSettingsStorage`, `TmdbSettingsStorage` and `MdbListSettingsStorage` exports).
pub const OWNED: &[OwnedKey] = &[
    OwnedKey {
        section: "theme_settings",
        key: "selected_theme",
        local: "theme.key",
        kind: SyncType::String,
    },
    OwnedKey {
        section: "theme_settings",
        key: "custom_theme_colors",
        local: "theme.custom",
        kind: SyncType::String,
    },
    OwnedKey {
        section: "theme_settings",
        key: "amoled_enabled",
        local: "theme.amoled",
        kind: SyncType::Boolean,
    },
    OwnedKey {
        section: "theme_settings",
        key: "desktop_navigation_layout",
        local: "desktop_navigation_layout",
        kind: SyncType::String,
    },
    OwnedKey {
        section: "theme_settings",
        key: "nav_bar_style",
        local: "nav_bar_style",
        kind: SyncType::String,
    },
    OwnedKey {
        section: "theme_settings",
        key: "nav_bar_glow_enabled",
        local: "nav_bar_glow_enabled",
        kind: SyncType::Boolean,
    },
    OwnedKey {
        section: "player_settings",
        key: "external_player_forward_subtitles",
        local: "external_player_forward_subtitles",
        kind: SyncType::Boolean,
    },
    OwnedKey {
        section: "player_settings",
        key: "external_player_send_skip_segments",
        local: "external_player_send_skip_segments",
        kind: SyncType::Boolean,
    },
    OwnedKey {
        section: "player_settings",
        key: "show_loading_overlay",
        local: "show_loading_overlay",
        kind: SyncType::Boolean,
    },
    OwnedKey {
        section: "player_settings",
        key: "show_player_loading_status",
        local: "show_player_loading_status",
        kind: SyncType::Boolean,
    },
    OwnedKey {
        section: "player_settings",
        key: "pause_overlay_enabled",
        local: "pause_overlay_enabled",
        kind: SyncType::Boolean,
    },
    OwnedKey {
        section: "player_settings",
        key: "show_parental_guide",
        local: "show_parental_guide",
        kind: SyncType::Boolean,
    },
    OwnedKey {
        section: "player_settings",
        key: "hold_to_speed_enabled",
        local: "hold_to_speed_enabled",
        kind: SyncType::Boolean,
    },
    OwnedKey {
        section: "player_settings",
        key: "hold_to_speed_value",
        local: "hold_to_speed_value",
        kind: SyncType::Float,
    },
    OwnedKey {
        section: "player_settings",
        key: "android_exo_chapters_enabled",
        local: "android_exo_chapters_enabled",
        kind: SyncType::Boolean,
    },
    OwnedKey {
        section: "player_settings",
        key: "chapter_title_enabled",
        local: "chapter_title_enabled",
        kind: SyncType::Boolean,
    },
    OwnedKey {
        section: "player_settings",
        key: "resize_mode",
        local: "resize_mode",
        kind: SyncType::String,
    },
    OwnedKey {
        section: "player_settings",
        key: "decoder_priority",
        local: "decoder_priority",
        kind: SyncType::Int,
    },
    OwnedKey {
        section: "player_settings",
        key: "nvidia_rtx_super_resolution_enabled",
        local: "nvidia_rtx_super_resolution_enabled",
        kind: SyncType::Boolean,
    },
    OwnedKey {
        section: "player_settings",
        key: "nvidia_rtx_hdr_enabled",
        local: "nvidia_rtx_hdr_enabled",
        kind: SyncType::Boolean,
    },
    OwnedKey {
        section: "player_settings",
        key: "skip_intro_enabled",
        local: "skip_intro_enabled",
        kind: SyncType::Boolean,
    },
    OwnedKey {
        section: "player_settings",
        key: "auto_skip_segment_types",
        local: "auto_skip_segment_types",
        kind: SyncType::CsvStringSet,
    },
    OwnedKey {
        section: "player_settings",
        key: "animeskip_enabled",
        local: "animeskip_enabled",
        kind: SyncType::Boolean,
    },
    OwnedKey {
        section: "player_settings",
        key: "stream_reuse_last_link_enabled",
        local: "stream_reuse_last_link_enabled",
        kind: SyncType::Boolean,
    },
    OwnedKey {
        section: "player_settings",
        key: "stream_reuse_last_link_cache_hours",
        local: "stream_reuse_last_link_cache_hours",
        kind: SyncType::Int,
    },
    OwnedKey {
        section: "player_settings",
        key: "stream_auto_play_mode",
        local: "stream_auto_play_mode",
        kind: SyncType::String,
    },
    OwnedKey {
        section: "player_settings",
        key: "stream_auto_play_source",
        local: "stream_auto_play_source",
        kind: SyncType::String,
    },
    OwnedKey {
        section: "player_settings",
        key: "stream_auto_play_selected_addons",
        local: "stream_auto_play_selected_addons",
        kind: SyncType::StringSet,
    },
    OwnedKey {
        section: "player_settings",
        key: "stream_auto_play_selected_plugins",
        local: "stream_auto_play_selected_plugins",
        kind: SyncType::StringSet,
    },
    OwnedKey {
        section: "player_settings",
        key: "stream_auto_play_regex",
        local: "stream_auto_play_regex",
        kind: SyncType::String,
    },
    OwnedKey {
        section: "player_settings",
        key: "stream_auto_play_timeout_seconds",
        local: "stream_auto_play_timeout_seconds",
        kind: SyncType::Int,
    },
    OwnedKey {
        section: "player_settings",
        key: "stream_auto_play_fallback_on_failure",
        local: "stream_auto_play_fallback_on_failure",
        kind: SyncType::Boolean,
    },
    OwnedKey {
        section: "player_settings",
        key: "stream_auto_play_fallback_max_sources",
        local: "stream_auto_play_fallback_max_sources",
        kind: SyncType::Int,
    },
    OwnedKey {
        section: "player_settings",
        key: "stream_auto_play_fallback_startup_timeout_seconds",
        local: "stream_auto_play_fallback_startup_timeout_seconds",
        kind: SyncType::Int,
    },
    OwnedKey {
        section: "player_settings",
        key: "stream_auto_play_prefer_binge_group",
        local: "stream_auto_play_prefer_binge_group",
        kind: SyncType::Boolean,
    },
    OwnedKey {
        section: "player_settings",
        key: "stream_auto_play_reuse_binge_group",
        local: "stream_auto_play_reuse_binge_group",
        kind: SyncType::Boolean,
    },
    OwnedKey {
        section: "player_settings",
        key: "stream_auto_play_next_episode_enabled",
        local: "stream_auto_play_next_episode_enabled",
        kind: SyncType::Boolean,
    },
    OwnedKey {
        section: "player_settings",
        key: "stream_auto_play_next_episode_fallback_enabled",
        local: "stream_auto_play_next_episode_fallback_enabled",
        kind: SyncType::Boolean,
    },
    OwnedKey {
        section: "player_settings",
        key: "still_watching_enabled",
        local: "still_watching_enabled",
        kind: SyncType::Boolean,
    },
    OwnedKey {
        section: "player_settings",
        key: "still_watching_episode_threshold",
        local: "still_watching_episode_threshold",
        kind: SyncType::Int,
    },
    OwnedKey {
        section: "player_settings",
        key: "preload_next_episode_sources",
        local: "preload_next_episode_sources",
        kind: SyncType::Boolean,
    },
    OwnedKey {
        section: "player_settings",
        key: "next_episode_threshold_mode",
        local: "next_episode_threshold_mode",
        kind: SyncType::String,
    },
    OwnedKey {
        section: "player_settings",
        key: "next_episode_threshold_percent_v2",
        local: "next_episode_threshold_percent_v2",
        kind: SyncType::Float,
    },
    OwnedKey {
        section: "player_settings",
        key: "next_episode_threshold_minutes_before_end_v2",
        local: "next_episode_threshold_minutes_before_end_v2",
        kind: SyncType::Float,
    },
    OwnedKey {
        section: "player_settings",
        key: "preferred_audio_language",
        local: "preferred_audio_language",
        kind: SyncType::String,
    },
    OwnedKey {
        section: "player_settings",
        key: "secondary_preferred_audio_language",
        local: "secondary_preferred_audio_language",
        kind: SyncType::String,
    },
    OwnedKey {
        section: "player_settings",
        key: "remember_audio_delay_per_device",
        local: "remember_audio_delay_per_device",
        kind: SyncType::Boolean,
    },
    OwnedKey {
        section: "player_settings",
        key: "downmix_enabled",
        local: "downmix_enabled",
        kind: SyncType::Boolean,
    },
    OwnedKey {
        section: "player_settings",
        key: "audio_output_channels",
        local: "audio_output_channels",
        kind: SyncType::String,
    },
    OwnedKey {
        section: "player_settings",
        key: "maintain_original_audio_on_downmix",
        local: "maintain_original_audio_on_downmix",
        kind: SyncType::Boolean,
    },
    OwnedKey {
        section: "player_settings",
        key: "preferred_subtitle_language",
        local: "preferred_subtitle_language",
        kind: SyncType::String,
    },
    OwnedKey {
        section: "player_settings",
        key: "secondary_preferred_subtitle_language",
        local: "secondary_preferred_subtitle_language",
        kind: SyncType::String,
    },
    OwnedKey {
        section: "player_settings",
        key: "subtitle_strip_sdh",
        local: "subtitle_strip_sdh",
        kind: SyncType::Boolean,
    },
    OwnedKey {
        section: "player_settings",
        key: "subtitle_use_forced_subtitles",
        local: "subtitle_use_forced_subtitles",
        kind: SyncType::Boolean,
    },
    OwnedKey {
        section: "player_settings",
        key: "subtitle_show_only_preferred_languages",
        local: "subtitle_show_only_preferred_languages",
        kind: SyncType::Boolean,
    },
    // The shared subtitle style (`PlayerSettingsRepository.setSubtitleStyle` /
    // `setAssSubtitleStyle`, `PlayerSettingsStorage.desktop.kt:150-159`) and `use_libass`.
    OwnedKey {
        section: "player_settings",
        key: "subtitle_text_color",
        local: "subtitle_text_color",
        kind: SyncType::String,
    },
    OwnedKey {
        section: "player_settings",
        key: "subtitle_appearance",
        local: "subtitle_appearance",
        kind: SyncType::String,
    },
    OwnedKey {
        section: "player_settings",
        key: "subtitle_ass_style",
        local: "subtitle_ass_style",
        kind: SyncType::String,
    },
    OwnedKey {
        section: "player_settings",
        key: "subtitle_background_color",
        local: "subtitle_background_color",
        kind: SyncType::String,
    },
    OwnedKey {
        section: "player_settings",
        key: "subtitle_outline_color",
        local: "subtitle_outline_color",
        kind: SyncType::String,
    },
    OwnedKey {
        section: "player_settings",
        key: "subtitle_outline_enabled",
        local: "subtitle_outline_enabled",
        kind: SyncType::Boolean,
    },
    OwnedKey {
        section: "player_settings",
        key: "subtitle_outline_width",
        local: "subtitle_outline_width",
        kind: SyncType::Int,
    },
    OwnedKey {
        section: "player_settings",
        key: "subtitle_bold",
        local: "subtitle_bold",
        kind: SyncType::Boolean,
    },
    OwnedKey {
        section: "player_settings",
        key: "subtitle_font_size_sp",
        local: "subtitle_font_size_sp",
        kind: SyncType::Int,
    },
    OwnedKey {
        section: "player_settings",
        key: "subtitle_bottom_offset",
        local: "subtitle_bottom_offset",
        kind: SyncType::Int,
    },
    OwnedKey {
        section: "player_settings",
        key: "use_libass",
        local: "use_libass",
        kind: SyncType::Boolean,
    },
    OwnedKey {
        section: "stream_badge_settings",
        key: "stream_badge_rules",
        local: "stream_badge_rules",
        kind: SyncType::String,
    },
    OwnedKey {
        section: "stream_badge_settings",
        key: "show_file_size_badges",
        local: "show_file_size_badges",
        kind: SyncType::Boolean,
    },
    OwnedKey {
        section: "stream_badge_settings",
        key: "show_badges_in_player",
        local: "show_badges_in_player",
        kind: SyncType::Boolean,
    },
    OwnedKey {
        section: "stream_badge_settings",
        key: "player_badge_source",
        local: "player_badge_source",
        kind: SyncType::String,
    },
    OwnedKey {
        section: "stream_badge_settings",
        key: "stream_badge_placement",
        local: "stream_badge_placement",
        kind: SyncType::String,
    },
    OwnedKey {
        section: "stream_badge_settings",
        key: "stream_background_mode",
        local: "stream_background_mode",
        kind: SyncType::String,
    },
    OwnedKey {
        section: "mdblist_settings",
        key: "mdblist_enabled",
        local: "mdblist_enabled",
        kind: SyncType::Boolean,
    },
    OwnedKey {
        section: "mdblist_settings",
        key: "mdblist_use_imdb",
        local: "mdblist_use_imdb",
        kind: SyncType::Boolean,
    },
    OwnedKey {
        section: "mdblist_settings",
        key: "mdblist_use_tmdb",
        local: "mdblist_use_tmdb",
        kind: SyncType::Boolean,
    },
    OwnedKey {
        section: "mdblist_settings",
        key: "mdblist_use_tomatoes",
        local: "mdblist_use_tomatoes",
        kind: SyncType::Boolean,
    },
    OwnedKey {
        section: "mdblist_settings",
        key: "mdblist_use_metacritic",
        local: "mdblist_use_metacritic",
        kind: SyncType::Boolean,
    },
    OwnedKey {
        section: "mdblist_settings",
        key: "mdblist_use_trakt",
        local: "mdblist_use_trakt",
        kind: SyncType::Boolean,
    },
    OwnedKey {
        section: "mdblist_settings",
        key: "mdblist_use_letterboxd",
        local: "mdblist_use_letterboxd",
        kind: SyncType::Boolean,
    },
    OwnedKey {
        section: "mdblist_settings",
        key: "mdblist_use_audience",
        local: "mdblist_use_audience",
        kind: SyncType::Boolean,
    },
    OwnedKey {
        section: "mdblist_settings",
        key: "mdblist_use_mal",
        local: "mdblist_use_mal",
        kind: SyncType::Boolean,
    },
    OwnedKey {
        section: "mdblist_settings",
        key: "mdblist_show_on_hero",
        local: "mdblist_show_on_hero",
        kind: SyncType::Boolean,
    },
    OwnedKey {
        section: "mdblist_settings",
        key: "mdblist_rating_order",
        local: "mdblist_rating_order",
        kind: SyncType::String,
    },
    OwnedKey {
        section: "tmdb_settings",
        key: "tmdb_enabled",
        local: "tmdb_enabled",
        kind: SyncType::Boolean,
    },
    OwnedKey {
        section: "tmdb_settings",
        key: "tmdb_language",
        local: "tmdb_language",
        kind: SyncType::String,
    },
    OwnedKey {
        section: "tmdb_settings",
        key: "tmdb_use_trailers",
        local: "tmdb_use_trailers",
        kind: SyncType::Boolean,
    },
    OwnedKey {
        section: "tmdb_settings",
        key: "tmdb_use_artwork",
        local: "tmdb_use_artwork",
        kind: SyncType::Boolean,
    },
    OwnedKey {
        section: "tmdb_settings",
        key: "tmdb_use_basic_info",
        local: "tmdb_use_basic_info",
        kind: SyncType::Boolean,
    },
    OwnedKey {
        section: "tmdb_settings",
        key: "tmdb_use_details",
        local: "tmdb_use_details",
        kind: SyncType::Boolean,
    },
    OwnedKey {
        section: "tmdb_settings",
        key: "tmdb_use_credits",
        local: "tmdb_use_credits",
        kind: SyncType::Boolean,
    },
    OwnedKey {
        section: "tmdb_settings",
        key: "tmdb_use_productions",
        local: "tmdb_use_productions",
        kind: SyncType::Boolean,
    },
    OwnedKey {
        section: "tmdb_settings",
        key: "tmdb_use_networks",
        local: "tmdb_use_networks",
        kind: SyncType::Boolean,
    },
    OwnedKey {
        section: "tmdb_settings",
        key: "tmdb_use_episodes",
        local: "tmdb_use_episodes",
        kind: SyncType::Boolean,
    },
    OwnedKey {
        section: "tmdb_settings",
        key: "tmdb_use_season_posters",
        local: "tmdb_use_season_posters",
        kind: SyncType::Boolean,
    },
    OwnedKey {
        section: "tmdb_settings",
        key: "tmdb_use_more_like_this",
        local: "tmdb_use_more_like_this",
        kind: SyncType::Boolean,
    },
    OwnedKey {
        section: "tmdb_settings",
        key: "tmdb_use_collections",
        local: "tmdb_use_collections",
        kind: SyncType::Boolean,
    },
    // `TraktCommentsStorage.exportToSyncPayload` (`TraktCommentsStorage.desktop.kt:22-28`).
    OwnedKey {
        section: "trakt_comments_settings",
        key: "trakt_comments_enabled",
        local: "trakt_comments_enabled",
        kind: SyncType::Boolean,
    },
    OwnedKey {
        section: "debrid_settings",
        key: "debrid_enabled",
        local: "debrid_enabled",
        kind: SyncType::Boolean,
    },
    OwnedKey {
        section: "debrid_settings",
        key: "debrid_cloud_library_enabled",
        local: "debrid_cloud_library_enabled",
        kind: SyncType::Boolean,
    },
    OwnedKey {
        section: "debrid_settings",
        key: "debrid_preferred_resolver_provider_id",
        local: "debrid_preferred_resolver_provider_id",
        kind: SyncType::String,
    },
    OwnedKey {
        section: "debrid_settings",
        key: "debrid_instant_playback_preparation_limit",
        local: "debrid_instant_playback_preparation_limit",
        kind: SyncType::Int,
    },
    OwnedKey {
        section: "debrid_settings",
        key: "debrid_stream_max_results",
        local: "debrid_stream_max_results",
        kind: SyncType::Int,
    },
    OwnedKey {
        section: "debrid_settings",
        key: "debrid_stream_sort_mode",
        local: "debrid_stream_sort_mode",
        kind: SyncType::String,
    },
    OwnedKey {
        section: "debrid_settings",
        key: "debrid_stream_minimum_quality",
        local: "debrid_stream_minimum_quality",
        kind: SyncType::String,
    },
    OwnedKey {
        section: "debrid_settings",
        key: "debrid_stream_dolby_vision_filter",
        local: "debrid_stream_dolby_vision_filter",
        kind: SyncType::String,
    },
    OwnedKey {
        section: "debrid_settings",
        key: "debrid_stream_hdr_filter",
        local: "debrid_stream_hdr_filter",
        kind: SyncType::String,
    },
    OwnedKey {
        section: "debrid_settings",
        key: "debrid_stream_codec_filter",
        local: "debrid_stream_codec_filter",
        kind: SyncType::String,
    },
    OwnedKey {
        section: "debrid_settings",
        key: "debrid_stream_preferences",
        local: "debrid_stream_preferences",
        kind: SyncType::String,
    },
    OwnedKey {
        section: "debrid_settings",
        key: "debrid_stream_name_template",
        local: "debrid_stream_name_template",
        kind: SyncType::String,
    },
    OwnedKey {
        section: "debrid_settings",
        key: "debrid_stream_description_template",
        local: "debrid_stream_description_template",
        kind: SyncType::String,
    },
    OwnedKey {
        section: "debrid_settings",
        key: "debrid_format_server_results",
        local: "debrid_format_server_results",
        kind: SyncType::Boolean,
    },
];

/// Upstream `syncKeys` this client does not store or edit yet (`touch_gestures_enabled`,
/// `remember_brightness`, `auto_skip_movie_credits`, `android_playback_engine`): a pulled value is
/// stored locally, and on push the last pulled blob's value is kept when the local profile has no
/// value (so a push never clears it). `remember_brightness` has no desktop control: upstream shows
/// it on touch platforms only. `android_playback_engine` is read only to show the libass switch of "Subtitle
/// rendering" (`PlaybackSubtitleSettings.kt:140`).
/// `auto_skip_movie_credits` is read only as the legacy fallback of an absent
/// `auto_skip_segment_types` (`PlayerSettingsRepository.kt:525-528`).
pub const PRESERVED: &[OwnedKey] = &[
    OwnedKey {
        section: "player_settings",
        key: "touch_gestures_enabled",
        local: "touch_gestures_enabled",
        kind: SyncType::Boolean,
    },
    OwnedKey {
        section: "player_settings",
        key: "remember_brightness",
        local: "remember_brightness",
        kind: SyncType::Boolean,
    },
    OwnedKey {
        section: "player_settings",
        key: "auto_skip_movie_credits",
        local: "auto_skip_movie_credits",
        kind: SyncType::Boolean,
    },
    OwnedKey {
        section: "player_settings",
        key: "android_playback_engine",
        local: "android_playback_engine",
        kind: SyncType::String,
    },
];

/// Whole-string features (`*_payload`) and their local keys.
pub const OWNED_PAYLOADS: &[(&str, &str)] = &[
    ("poster_card_style_settings_payload", "poster_card_style"),
    ("custom_poster_url_pattern", "custom_poster_url_pattern"),
    ("custom_poster_enabled_screens", "custom_poster_enabled_screens"),
    ("card_depth_style_settings_payload", "card_depth_style"),
    ("meta_screen_settings_payload", "meta_screen_settings"),
    // `CollectionMobileSettingsStorage.loadPayload` (`ProfileSettingsSync.kt:272,348`): the
    // collection folders' "Show GIF when configured" overrides.
    ("collection_mobile_settings_payload", "collection_mobile_settings"),
    (
        "continue_watching_settings_payload",
        "continue_watching_preferences",
    ),
    // `TraktSettingsStorage.loadPayload` (`TraktStorage.desktop.kt:43-52`): the tracking sources.
    ("trakt_settings_payload", "trakt_settings"),
];

/// Keys earlier builds of this client wrote into the desktop blob although upstream keeps them
/// device-local (`desktop_external_player_enabled` / `desktop_external_player_id`, outside
/// `syncKeys`, `PlayerSettingsStorage.desktop.kt:47,50,133-239,487-586`): dropped on push so the
/// blob carries only what upstream sends.
const DEVICE_LOCAL: &[(&str, &[&str])] = &[(
    "player_settings",
    &["external_player_enabled", "external_player_id"],
)];

/// `profileCredentialKeys`: never pushed.
const CREDENTIALS: &[(&str, &[&str])] = &[
    ("player_settings", &["animeskip_client_id", "introdb_api_key"]),
    (
        "debrid_settings",
        &[
            "debrid_torbox_api_key",
            "debrid_premiumize_api_key",
            "debrid_real_debrid_api_key",
        ],
    ),
    ("tmdb_settings", &["tmdb_api_key"]),
    ("mdblist_settings", &["mdblist_api_key"]),
];

/// Local storage of the active profile's settings.
pub trait SettingsStore {
    fn get(&self, key: &str) -> Option<String>;
    fn set(&self, key: &str, value: Option<&str>);
}

/// The default `MobileProfileSettingsFeatures` (`encodeDefaults = true`).
fn default_features() -> Map<String, Value> {
    let mut features = Map::new();
    for section in [
        "theme_settings",
        "player_settings",
        "stream_badge_settings",
        "debrid_settings",
        "tmdb_settings",
        "mdblist_settings",
        "trakt_comments_settings",
    ] {
        features.insert(section.into(), json!({}));
    }
    for payload in [
        "poster_card_style_settings_payload",
        "custom_poster_url_pattern",
        "custom_poster_enabled_screens",
        "card_depth_style_settings_payload",
        "meta_screen_settings_payload",
        "collection_mobile_settings_payload",
        "continue_watching_settings_payload",
        "trakt_settings_payload",
    ] {
        features.insert(payload.into(), json!(""));
    }
    features.insert(
        "notifications_settings".into(),
        json!({ "episode_release_alerts_enabled": false }),
    );
    features
}

fn encode(kind: SyncType, value: &str) -> Option<Value> {
    match kind {
        SyncType::String => Some(json!({ "type": "string", "value": value })),
        SyncType::Boolean => value
            .trim()
            .parse::<bool>()
            .ok()
            .map(|value| json!({ "type": "boolean", "value": value })),
        SyncType::Int => value
            .trim()
            .parse::<i64>()
            .ok()
            .map(|value| json!({ "type": "int", "value": value })),
        SyncType::Float => value
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|value| value.is_finite())
            .map(|value| json!({ "type": "float", "value": value })),
        SyncType::StringSet => {
            let mut values: Vec<String> = serde_json::from_str(value).ok()?;
            values.sort();
            values.dedup();
            Some(json!({ "type": "string_set", "value": values }))
        }
        SyncType::CsvStringSet => {
            // `encodeSyncStringSet`: the set, sorted.
            let values: std::collections::BTreeSet<&str> = value
                .split(',')
                .map(str::trim)
                .filter(|item| !item.is_empty())
                .collect();
            Some(json!({ "type": "string_set", "value": values }))
        }
    }
}

/// `JsonPrimitive.contentOrNull`: a primitive's text (a string, a number's literal, `true` /
/// `false`); `None` for null and non-primitives.
fn primitive_content(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(flag.to_string()),
        _ => None,
    }
}

/// `JsonPrimitive.booleanOrNull`: `toBooleanStrictOrNull`, which kotlinx-serialization-json
/// 1.10.0 implements as `equals("true" / "false", ignoreCase = true)`.
fn kotlinx_boolean(content: &str) -> Option<&'static str> {
    if content.eq_ignore_ascii_case("true") {
        Some("true")
    } else if content.eq_ignore_ascii_case("false") {
        Some("false")
    } else {
        None
    }
}

/// `JsonPrimitive.intOrNull` (kotlinx-serialization-json 1.10.0): `parseLongImpl` reads the content
/// with the JSON number lexer (`StringJsonLexer.consumeNumericLiteralFully`), then keeps a value
/// within `Int`.
fn kotlinx_int(content: &str) -> Option<i32> {
    i32::try_from(kotlinx_long(content)?).ok()
}

/// `AbstractJsonLexer.consumeNumericLiteral` followed by an end-of-input check: an optional
/// opening quote, a leading `-`, digits, an exponent (`e` / `E`, then `-` / `+` and digits) whose
/// result must be integral, the matching closing quote and only whitespace after. A `+` outside
/// the exponent, a fraction or any other symbol is rejected.
fn kotlinx_long(content: &str) -> Option<i64> {
    let is_space = |ch: char| matches!(ch, ' ' | '\n' | '\r' | '\t');
    // `charToTokenClass(ch) != TC_OTHER` ends the literal.
    let ends_literal = |ch: char| {
        is_space(ch) || matches!(ch, ',' | ':' | '{' | '}' | '[' | ']' | '"' | '\\') || (ch as u32) < 0x20
    };
    let text = content.trim_start_matches(is_space);
    let (quoted, text) = match text.strip_prefix('"') {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    let chars: Vec<char> = text.chars().collect();
    let mut index = 0;
    let mut accumulator: i64 = 0;
    let mut exponent: i64 = 0;
    let mut negative = false;
    let mut exponent_positive = false;
    let mut has_exponent = false;
    while let Some(&ch) = chars.get(index) {
        if (ch == 'e' || ch == 'E') && !has_exponent {
            if index == 0 {
                return None;
            }
            exponent_positive = true;
            has_exponent = true;
            index += 1;
            continue;
        }
        if (ch == '-' || ch == '+') && has_exponent {
            if index == 0 {
                return None;
            }
            exponent_positive = ch == '+';
            index += 1;
            continue;
        }
        if ch == '-' {
            if index != 0 {
                return None;
            }
            negative = true;
            index += 1;
            continue;
        }
        if ends_literal(ch) {
            break;
        }
        index += 1;
        let digit = i64::from(ch.to_digit(10)?);
        if has_exponent {
            exponent = exponent.wrapping_mul(10).wrapping_add(digit);
            continue;
        }
        accumulator = accumulator.checked_mul(10)?.checked_sub(digit)?;
    }
    if index == 0 || (negative && index == 1) {
        return None;
    }
    let mut rest = &chars[index..];
    if quoted {
        rest = rest.strip_prefix(&['"'])?;
    }
    if !rest.iter().all(|ch| is_space(*ch)) {
        return None;
    }
    if has_exponent {
        let scale = if exponent_positive {
            10f64.powf(exponent as f64)
        } else {
            10f64.powf(-(exponent as f64))
        };
        let value = accumulator as f64 * scale;
        if value > i64::MAX as f64 || value < i64::MIN as f64 || value.floor() != value {
            return None;
        }
        accumulator = value as i64;
    }
    if negative {
        Some(accumulator)
    } else {
        accumulator.checked_neg()
    }
}

/// `decodeSyncString` / `decodeSyncBoolean` / `decodeSyncInt` / `decodeSyncFloat` /
/// `decodeSyncStringSet` (`SyncPreferenceJson.kt:49-89`): the value only when the type matches,
/// read from the primitive's content like `contentOrNull` / `booleanOrNull` (`true` / `false`, any
/// case) / `intOrNull` (the JSON number lexer, 32-bit) / `floatOrNull`, whatever JSON kind carries
/// it.
fn decode(kind: SyncType, value: Option<&Value>) -> Option<String> {
    let value = value?.as_object()?;
    let kind_name = value.get("type").and_then(primitive_content)?;
    let content = || value.get("value").and_then(primitive_content);
    match kind {
        SyncType::String if kind_name == "string" => content(),
        SyncType::Boolean if kind_name == "boolean" => content()
            .and_then(|text| kotlinx_boolean(&text))
            .map(str::to_owned),
        SyncType::Int if kind_name == "int" => content()
            .and_then(|text| kotlinx_int(&text))
            .map(|value| value.to_string()),
        SyncType::Float if kind_name == "float" => content()
            .and_then(|text| text.parse::<f32>().ok())
            .filter(|value| value.is_finite())
            .map(|value| value.to_string()),
        SyncType::StringSet | SyncType::CsvStringSet if kind_name == "string_set" => {
            let items = value.get("value")?.as_array()?;
            // Trimmed, non-blank, distinct (`toSet` keeps the array order).
            let mut values: Vec<String> = Vec::new();
            for text in items.iter().filter_map(primitive_content) {
                let text = text.trim();
                if !text.is_empty() && !values.iter().any(|seen| seen == text) {
                    values.push(text.to_owned());
                }
            }
            if kind == SyncType::CsvStringSet {
                Some(values.join(","))
            } else {
                values.sort();
                serde_json::to_string(&values).ok()
            }
        }
        _ => None,
    }
}

/// Decode one typed preference for clients that import only a documented subset.
pub fn decode_owned_preference(blob: &Value, local_key: &str) -> Option<String> {
    let owned = OWNED.iter().find(|field| field.local == local_key)?;
    decode(
        owned.kind,
        blob.get("features")?.get(owned.section)?.get(owned.key),
    )
}

/// `exportSettingsBlob` over `base` (the last pulled blob): the owned keys take the local
/// values, credentials are dropped, everything else stays as `base` had it.
pub fn export_blob(store: &dyn SettingsStore, base: Option<&Value>) -> Value {
    let mut features = default_features();
    if let Some(Value::Object(remote)) = base.and_then(|blob| blob.get("features")) {
        features.extend(remote.clone());
    }
    for owned in OWNED {
        let section = features.entry(owned.section).or_insert_with(|| json!({}));
        if !section.is_object() {
            *section = json!({});
        }
        let section = section.as_object_mut().expect("object section");
        section.remove(owned.key);
        if let Some(value) = store
            .get(owned.local)
            .and_then(|value| encode(owned.kind, &value))
        {
            section.insert(owned.key.into(), value);
        }
    }
    // `notificationsSettings.episodeReleaseAlertsEnabled` is a plain boolean (`encodeDefaults`).
    let notifications_enabled = store
        .get("episode_release_alerts_enabled")
        .is_some_and(|value| value.trim() == "true");
    let notifications = features
        .entry(String::from("notifications_settings"))
        .or_insert_with(|| json!({}));
    if let Some(section) = notifications.as_object_mut() {
        section.insert(
            "episode_release_alerts_enabled".into(),
            json!(notifications_enabled),
        );
    }
    for preserved in PRESERVED {
        let section = features.entry(preserved.section).or_insert_with(|| json!({}));
        if !section.is_object() {
            *section = json!({});
        }
        let section = section.as_object_mut().expect("object section");
        // Keep the base blob's value when the local profile has none.
        if let Some(value) = store
            .get(preserved.local)
            .and_then(|value| encode(preserved.kind, &value))
        {
            section.insert(preserved.key.into(), value);
        }
    }
    for (feature, local) in OWNED_PAYLOADS {
        features.insert(
            (*feature).into(),
            json!(store.get(local).unwrap_or_default().trim()),
        );
    }
    for (section, keys) in CREDENTIALS.iter().chain(DEVICE_LOCAL) {
        if let Some(Value::Object(section)) = features.get_mut(*section) {
            for key in *keys {
                section.remove(*key);
            }
        }
    }
    json!({ "version": BLOB_VERSION, "features": features })
}

/// `applyRemoteBlob` for the owned keys: each owned section is replaced (`replaceFromSyncPayload`
/// removes the keys, then saves the ones the blob has). Returns whether anything changed.
pub fn apply_blob(store: &dyn SettingsStore, remote: &Value) -> bool {
    let features = remote.get("features").and_then(Value::as_object);
    let mut changed = false;
    for owned in OWNED.iter().chain(PRESERVED) {
        let next = decode(
            owned.kind,
            features
                .and_then(|features| features.get(owned.section))
                .and_then(|section| section.get(owned.key)),
        );
        if store.get(owned.local) != next {
            store.set(owned.local, next.as_deref());
            changed = true;
        }
    }
    for (feature, local) in OWNED_PAYLOADS {
        let next = features
            .and_then(|features| features.get(*feature))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned);
        if store.get(local) != next {
            store.set(local, next.as_deref());
            changed = true;
        }
    }
    let local_notifications = store
        .get("episode_release_alerts_enabled")
        .is_some_and(|value| value.trim() == "true");
    let remote_notifications = features
        .and_then(|features| features.get("notifications_settings"))
        .and_then(|section| section.get("episode_release_alerts_enabled"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if local_notifications != remote_notifications {
        store.set(
            "episode_release_alerts_enabled",
            Some(if remote_notifications { "true" } else { "false" }),
        );
        changed = true;
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;

    #[derive(Default)]
    struct Memory(RefCell<HashMap<String, String>>);

    impl SettingsStore for Memory {
        fn get(&self, key: &str) -> Option<String> {
            self.0.borrow().get(key).cloned()
        }
        fn set(&self, key: &str, value: Option<&str>) {
            match value {
                Some(value) => self.0.borrow_mut().insert(key.into(), value.into()),
                None => self.0.borrow_mut().remove(key),
            };
        }
    }

    #[test]
    fn settings_that_land_in_storage_after_state_change_are_pushed() {
        // Export from storage after the debounce to include writes after the state change.
        let store = Memory::default();
        store.set("theme.key", Some("GOLD"));
        let base = export_blob(&store, None);
        store.set("stream_badge_placement", Some("bottom"));
        let pushed = export_blob(&store, Some(&base));
        assert_eq!(
            pushed["features"]["stream_badge_settings"]["stream_badge_placement"]["value"],
            "bottom"
        );
        assert_eq!(
            pushed["features"]["theme_settings"]["selected_theme"]["value"],
            "GOLD"
        );
    }

    #[test]
    fn push_keeps_foreign_sections_and_keys_and_drops_credentials() {
        let store = Memory::default();
        store.set("theme.key", Some("ROSE_GOLD"));
        store.set("theme.amoled", Some("true"));
        // `external_player_forward_subtitles` syncs (`PlayerSettingsStorage.desktop.kt:496,598`);
        // the external player choice itself stays on the device.
        store.set("external_player_enabled", Some("true"));
        store.set("external_player_forward_subtitles", Some("true"));
        store.set("nvidia_rtx_super_resolution_enabled", Some("false"));
        store.set("decoder_priority", Some("2"));
        store.set("tmdb_language", Some("pt-PT"));
        store.set("tmdb_use_trailers", Some("false"));
        store.set("tmdb_api_key", Some("personal"));
        store.set("poster_card_style", Some(r#"{"widthDp":120}"#));
        store.set(
            "continue_watching_preferences",
            Some(r#"{"sort_mode":"SPLIT_UPCOMING"}"#),
        );
        let remote = json!({
            "version": 4,
            "features": {
                "theme_settings": {
                    "selected_theme": {"type": "string", "value": "GOLD"},
                    "liquid_glass_native_tab_bar_enabled": {"type": "boolean", "value": true}
                },
                "player_settings": {
                    "nvidia_rtx_super_resolution_enabled": {"type": "boolean", "value": true},
                    "remote_only_player_flag": {"type": "boolean", "value": true},
                    "introdb_api_key": {"type": "string", "value": "secret"}
                },
                "tmdb_settings": {
                    "tmdb_enabled": {"type": "boolean", "value": true},
                    "tmdb_api_key": {"type": "string", "value": "remote"}
                },
                "trakt_settings_payload": "{\"x\":1}"
            }
        });
        let blob = export_blob(&store, Some(&remote));
        let features = &blob["features"];
        assert_eq!(blob["version"], 4);
        assert_eq!(features["theme_settings"]["selected_theme"]["value"], "ROSE_GOLD");
        assert_eq!(features["theme_settings"]["amoled_enabled"]["value"], true);
        assert_eq!(
            features["theme_settings"]["liquid_glass_native_tab_bar_enabled"]["value"],
            true
        );
        // Owned keys come from the local store (the remote RTX value is overridden); foreign
        // player keys are kept.
        assert_eq!(
            features["player_settings"]["nvidia_rtx_super_resolution_enabled"]["value"],
            false
        );
        assert_eq!(features["player_settings"]["decoder_priority"]["value"], 2);
        assert_eq!(
            features["player_settings"]["remote_only_player_flag"]["value"],
            true
        );
        assert!(
            features["player_settings"]
                .get("external_player_enabled")
                .is_none()
        );
        assert_eq!(
            features["player_settings"]["external_player_forward_subtitles"]["value"],
            true
        );
        assert!(features["player_settings"].get("introdb_api_key").is_none());
        // `exportToSyncPayload` writes only the stored TMDB values, never the personal key.
        let tmdb = features["tmdb_settings"].as_object().unwrap();
        assert!(tmdb.get("tmdb_enabled").is_none() && tmdb.get("tmdb_api_key").is_none());
        assert_eq!(tmdb["tmdb_language"]["value"], "pt-PT");
        assert_eq!(tmdb["tmdb_use_trailers"]["value"], false);
        // `trakt_settings_payload` is owned: the local tracking payload (none here) replaces it.
        assert_eq!(features["trakt_settings_payload"], "");
        assert_eq!(
            features["poster_card_style_settings_payload"],
            r#"{"widthDp":120}"#
        );
        assert_eq!(
            features["continue_watching_settings_payload"],
            r#"{"sort_mode":"SPLIT_UPCOMING"}"#
        );
        assert_eq!(
            features["notifications_settings"]["episode_release_alerts_enabled"],
            false
        );
    }

    #[test]
    fn pull_replaces_owned_keys_and_ignores_wrong_types() {
        let store = Memory::default();
        store.set("theme.custom", Some("#111111,#222222,#333333"));
        store.set("nav_bar_style", Some("compact"));
        store.set("tmdb_api_key", Some("local"));
        store.set("tmdb_use_episodes", Some("false"));
        let remote = json!({
            "features": {
                "theme_settings": {
                    "selected_theme": {"type": "string", "value": "JADE"},
                    "nav_bar_glow_enabled": {"type": "boolean", "value": false},
                    "amoled_enabled": {"type": "string", "value": "true"}
                },
                "stream_badge_settings": {"stream_badge_rules": {"type": "string", "value": "{}"}},
                "tmdb_settings": {
                    "tmdb_enabled": {"type": "boolean", "value": true},
                    "tmdb_api_key": {"type": "string", "value": "remote"}
                },
                "poster_card_style_settings_payload": "",
                "continue_watching_settings_payload": " {\"isVisible\":false} "
            }
        });
        assert!(apply_blob(&store, &remote));
        assert_eq!(
            store.get("continue_watching_preferences").as_deref(),
            Some(r#"{"isVisible":false}"#)
        );
        assert_eq!(store.get("theme.key").as_deref(), Some("JADE"));
        assert_eq!(store.get("nav_bar_glow_enabled").as_deref(), Some("false"));
        // Absent keys are cleared, as `replaceFromSyncPayload` does; a mistyped one too.
        assert!(store.get("theme.custom").is_none() && store.get("nav_bar_style").is_none());
        assert!(store.get("theme.amoled").is_none());
        assert_eq!(store.get("stream_badge_rules").as_deref(), Some("{}"));
        // The TMDB section replaces the synced keys but keeps the local personal key.
        assert_eq!(store.get("tmdb_enabled").as_deref(), Some("true"));
        assert!(store.get("tmdb_use_episodes").is_none());
        assert_eq!(store.get("tmdb_api_key").as_deref(), Some("local"));
        // Re-applying the same blob changes nothing, and the export round-trips it.
        assert!(!apply_blob(&store, &remote));
        let exported = export_blob(&store, Some(&remote));
        assert!(!apply_blob(&store, &exported));
    }

    #[test]
    fn player_interface_settings_round_trip_and_preserved_keys_keep_the_base() {
        let store = Memory::default();
        store.set("show_loading_overlay", Some("false"));
        store.set("show_player_loading_status", Some("false"));
        store.set("pause_overlay_enabled", Some("false"));
        store.set("show_parental_guide", Some("false"));
        store.set("hold_to_speed_enabled", Some("false"));
        store.set("hold_to_speed_value", Some("1.75"));
        store.set("android_exo_chapters_enabled", Some("true"));
        store.set("chapter_title_enabled", Some("false"));
        store.set("resize_mode", Some("Zoom"));
        let base = json!({
            "version": 4,
            "features": {
                "player_settings": {
                    "resize_mode": {"type": "string", "value": "Fill"},
                    "touch_gestures_enabled": {"type": "boolean", "value": true}
                }
            }
        });
        let blob = export_blob(&store, Some(&base));
        let player = &blob["features"]["player_settings"];
        assert_eq!(
            player["show_loading_overlay"],
            json!({"type": "boolean", "value": false})
        );
        assert_eq!(
            player["show_player_loading_status"],
            json!({"type": "boolean", "value": false})
        );
        assert_eq!(
            player["pause_overlay_enabled"],
            json!({"type": "boolean", "value": false})
        );
        assert_eq!(
            player["show_parental_guide"],
            json!({"type": "boolean", "value": false})
        );
        assert_eq!(
            player["hold_to_speed_enabled"],
            json!({"type": "boolean", "value": false})
        );
        assert_eq!(
            player["hold_to_speed_value"],
            json!({"type": "float", "value": 1.75})
        );
        assert_eq!(
            player["android_exo_chapters_enabled"],
            json!({"type": "boolean", "value": true})
        );
        assert_eq!(
            player["chapter_title_enabled"],
            json!({"type": "boolean", "value": false})
        );
        // `resize_mode` is owned now: the local value replaces the base one.
        assert_eq!(player["resize_mode"], json!({"type": "string", "value": "Zoom"}));
        // Keys this client does not edit keep the base value.
        assert_eq!(player["touch_gestures_enabled"]["value"], true);
        // An owned key with no local value is left out of the blob (the base value is dropped).
        let empty = Memory::default();
        let empty_blob = export_blob(&empty, Some(&base));
        assert!(
            empty_blob["features"]["player_settings"]
                .get("resize_mode")
                .is_none()
        );
        assert_eq!(
            empty_blob["features"]["player_settings"]["touch_gestures_enabled"]["value"],
            true
        );

        // A pull from another device writes the values locally.
        let other = Memory::default();
        let remote = json!({
            "features": {
                "player_settings": {
                    "show_loading_overlay": {"type": "boolean", "value": true},
                    "show_player_loading_status": {"type": "boolean", "value": false},
                    "pause_overlay_enabled": {"type": "boolean", "value": true},
                    "show_parental_guide": {"type": "boolean", "value": true},
                    "hold_to_speed_enabled": {"type": "boolean", "value": true},
                    "hold_to_speed_value": {"type": "float", "value": 2.5},
                    "android_exo_chapters_enabled": {"type": "boolean", "value": false},
                    "chapter_title_enabled": {"type": "boolean", "value": true},
                    "resize_mode": {"type": "string", "value": "Stretch"},
                    "touch_gestures_enabled": {"type": "boolean", "value": false}
                }
            }
        });
        assert!(apply_blob(&other, &remote));
        assert_eq!(other.get("show_loading_overlay").as_deref(), Some("true"));
        assert_eq!(other.get("hold_to_speed_value").as_deref(), Some("2.5"));
        assert_eq!(
            other.get("android_exo_chapters_enabled").as_deref(),
            Some("false")
        );
        assert_eq!(other.get("chapter_title_enabled").as_deref(), Some("true"));
        assert_eq!(other.get("resize_mode").as_deref(), Some("Stretch"));
        assert_eq!(other.get("touch_gestures_enabled").as_deref(), Some("false"));
        assert!(!apply_blob(&other, &remote));
        // With a local value, the export carries it instead of the old base one.
        let exported = export_blob(&other, Some(&base));
        assert_eq!(
            exported["features"]["player_settings"]["resize_mode"]["value"],
            "Stretch"
        );
        assert_eq!(
            exported["features"]["player_settings"]["touch_gestures_enabled"]["value"],
            false
        );
        // Absent keys clear the local value, as `replaceFromSyncPayload` does.
        assert!(apply_blob(&other, &json!({"features": {"player_settings": {}}})));
        assert!(other.get("resize_mode").is_none());
        assert!(other.get("hold_to_speed_value").is_none());
    }

    #[test]
    fn custom_poster_settings_round_trip_through_the_profile_blob() {
        let store = Memory::default();
        store.set("custom_poster_url_pattern", Some("https://example.invalid/{id}"));
        store.set("custom_poster_enabled_screens", Some("home,search"));
        let exported = export_blob(&store, None);
        assert_eq!(
            exported["features"]["custom_poster_url_pattern"],
            "https://example.invalid/{id}"
        );
        assert_eq!(
            exported["features"]["custom_poster_enabled_screens"],
            "home,search"
        );
        let remote = json!({
            "version": 4,
            "features": {
                "custom_poster_url_pattern": "  https://remote.invalid/{typd_id}  ",
                "custom_poster_enabled_screens": "library,details"
            }
        });
        assert!(apply_blob(&store, &remote));
        assert_eq!(
            store.get("custom_poster_url_pattern").as_deref(),
            Some("https://remote.invalid/{typd_id}")
        );
        assert_eq!(
            store.get("custom_poster_enabled_screens").as_deref(),
            Some("library,details")
        );
    }

    #[test]
    fn card_depth_settings_round_trip_through_the_profile_blob() {
        let store = Memory::default();
        store.set("card_depth_style", Some(r#"{"enabled":true,"edgeStrength":42}"#));
        let exported = export_blob(&store, None);
        assert_eq!(
            exported["features"]["card_depth_style_settings_payload"],
            r#"{"enabled":true,"edgeStrength":42}"#
        );
        let remote = json!({
            "version": 4,
            "features": {
                "card_depth_style_settings_payload": r#"  {"enabled":false,"sheenStrength":16}  "#
            }
        });
        assert!(apply_blob(&store, &remote));
        assert_eq!(
            store.get("card_depth_style").as_deref(),
            Some(r#"{"enabled":false,"sheenStrength":16}"#)
        );
    }

    /// Cloud sync audit CS-01: upstream exports `auto_skip_segment_types` with
    /// `encodeSyncStringSet` (`PlayerSettingsStorage.desktop.kt:553`).
    #[test]
    fn auto_skip_segment_types_push_as_a_sorted_string_set() {
        let store = Memory::default();
        store.set("auto_skip_segment_types", Some("movie-credits, intro,intro"));
        let blob = export_blob(&store, None);
        assert_eq!(
            blob["features"]["player_settings"]["auto_skip_segment_types"],
            json!({"type": "string_set", "value": ["intro", "movie-credits"]})
        );
        // An explicitly empty selection is the empty set, not an absent key.
        store.set("auto_skip_segment_types", Some(""));
        let blob = export_blob(&store, None);
        assert_eq!(
            blob["features"]["player_settings"]["auto_skip_segment_types"],
            json!({"type": "string_set", "value": []})
        );
        store.set("auto_skip_segment_types", None);
        let blob = export_blob(&store, None);
        assert!(
            blob["features"]["player_settings"]
                .get("auto_skip_segment_types")
                .is_none()
        );
    }

    /// Cloud sync audit CS-01: `decodeSyncStringSet` (`PlayerSettingsStorage.desktop.kt:654`);
    /// a `string` value is not a set and clears the key, as upstream.
    #[test]
    fn auto_skip_segment_types_pull_keeps_the_upstream_string_set() {
        let store = Memory::default();
        store.set("auto_skip_segment_types", Some("intro"));
        let remote = json!({"version": 4, "features": {"player_settings": {
            "auto_skip_segment_types": {"type": "string_set", "value": ["intro", " recap ", "", "intro"]},
            "auto_skip_movie_credits": {"type": "boolean", "value": true}
        }}});
        assert!(apply_blob(&store, &remote));
        assert_eq!(
            store.get("auto_skip_segment_types").as_deref(),
            Some("intro,recap")
        );
        assert_eq!(store.get("auto_skip_movie_credits").as_deref(), Some("true"));
        assert!(!apply_blob(&store, &remote));
        let empty = json!({"version": 4, "features": {"player_settings": {
            "auto_skip_segment_types": {"type": "string_set", "value": []}
        }}});
        assert!(apply_blob(&store, &empty));
        assert_eq!(store.get("auto_skip_segment_types").as_deref(), Some(""));
        assert!(store.get("auto_skip_movie_credits").is_none());
        let legacy = json!({"version": 4, "features": {"player_settings": {
            "auto_skip_segment_types": {"type": "string", "value": "intro"}
        }}});
        assert!(apply_blob(&store, &legacy));
        assert!(store.get("auto_skip_segment_types").is_none());
    }

    /// The legacy `auto_skip_movie_credits` flag survives a push from this client.
    /// PLH-05: the shared subtitle style and `use_libass` are owned `player_settings` keys
    /// (`PlayerSettingsStorage.desktop.kt:502-510, 565`); `android_playback_engine` is preserved.
    #[test]
    fn subtitle_style_keys_sync_in_player_settings() {
        let store = Memory::default();
        store.set("subtitle_text_color", Some("#FFFFD700"));
        store.set("subtitle_outline_width", Some("4"));
        store.set("subtitle_bold", Some("true"));
        store.set("subtitle_appearance", Some(r#"{"shadowEnabled":true}"#));
        store.set("use_libass", Some("false"));
        let base = json!({"version": 4, "features": {"player_settings": {
            "subtitle_font_size_sp": {"type": "int", "value": 30},
            "android_playback_engine": {"type": "string", "value": "Libmpv"}
        }}});
        let blob = export_blob(&store, Some(&base));
        let player = &blob["features"]["player_settings"];
        assert_eq!(
            player["subtitle_text_color"],
            json!({"type": "string", "value": "#FFFFD700"})
        );
        assert_eq!(
            player["subtitle_outline_width"],
            json!({"type": "int", "value": 4})
        );
        assert_eq!(player["subtitle_bold"], json!({"type": "boolean", "value": true}));
        assert_eq!(
            player["subtitle_appearance"]["value"],
            r#"{"shadowEnabled":true}"#
        );
        assert_eq!(player["use_libass"], json!({"type": "boolean", "value": false}));
        // Owned: a key the profile does not store is not sent; preserved: the base value stays.
        assert!(player.get("subtitle_font_size_sp").is_none());
        assert_eq!(player["android_playback_engine"]["value"], "Libmpv");

        let pulled = Memory::default();
        assert!(apply_blob(
            &pulled,
            &json!({"version": 4, "features": {"player_settings": {
                "subtitle_ass_style": {"type": "string", "value": "{\"bold\":true}"},
                "subtitle_bottom_offset": {"type": "int", "value": 40},
                "subtitle_outline_enabled": {"type": "string", "value": "false"},
                "android_playback_engine": {"type": "string", "value": "Libmpv"}
            }}})
        ));
        assert_eq!(
            pulled.get("subtitle_ass_style").as_deref(),
            Some("{\"bold\":true}")
        );
        assert_eq!(pulled.get("subtitle_bottom_offset").as_deref(), Some("40"));
        assert_eq!(pulled.get("subtitle_outline_enabled"), None);
        assert_eq!(pulled.get("android_playback_engine").as_deref(), Some("Libmpv"));
    }

    #[test]
    fn auto_skip_movie_credits_keeps_the_pulled_value() {
        let store = Memory::default();
        let base = json!({"version": 4, "features": {"player_settings": {
            "auto_skip_movie_credits": {"type": "boolean", "value": true}
        }}});
        let blob = export_blob(&store, Some(&base));
        assert_eq!(
            blob["features"]["player_settings"]["auto_skip_movie_credits"],
            json!({"type": "boolean", "value": true})
        );
    }

    /// Cloud sync audit CS-06: `ProfileSettingsSync.kt:274` exports the local
    /// `TraktSettingsStorage` payload.
    #[test]
    fn tracking_settings_push_the_local_payload() {
        let store = Memory::default();
        store.set("trakt_settings", Some(r#" {"watchProgressSource":"TRAKT"} "#));
        let base = json!({"version": 4, "features": {
            "trakt_settings_payload": r#"{"watchProgressSource":"NUVIO_SYNC"}"#
        }});
        let blob = export_blob(&store, Some(&base));
        assert_eq!(
            blob["features"]["trakt_settings_payload"],
            r#"{"watchProgressSource":"TRAKT"}"#
        );
    }

    /// Cloud sync audit CS-06: `ProfileSettingsSync.kt:354` applies the pulled payload.
    #[test]
    fn tracking_settings_pull_applies_the_payload() {
        let store = Memory::default();
        let remote = json!({"version": 4, "features": {
            "trakt_settings_payload": r#"{"watchProgressSource":"TRAKT"}"#
        }});
        assert!(apply_blob(&store, &remote));
        assert_eq!(
            store.get("trakt_settings").as_deref(),
            Some(r#"{"watchProgressSource":"TRAKT"}"#)
        );
    }

    /// Cloud sync audit CS-06: `trakt_comments_settings` (`TraktCommentsStorage.desktop.kt:22-28`).
    #[test]
    fn trakt_comments_follow_the_local_value() {
        let store = Memory::default();
        store.set("trakt_comments_enabled", Some("false"));
        let base = json!({"version": 4, "features": {"trakt_comments_settings": {
            "trakt_comments_enabled": {"type": "boolean", "value": true}
        }}});
        let blob = export_blob(&store, Some(&base));
        assert_eq!(
            blob["features"]["trakt_comments_settings"]["trakt_comments_enabled"],
            json!({"type": "boolean", "value": false})
        );
        let other = Memory::default();
        assert!(apply_blob(&other, &base));
        assert_eq!(other.get("trakt_comments_enabled").as_deref(), Some("true"));
    }

    /// Cloud sync audit CS-09: the external player choice is device-local upstream; it is not
    /// pushed (also when an older blob still carries it), and a pull leaves the local value.
    #[test]
    fn external_player_choice_stays_on_the_device() {
        let store = Memory::default();
        store.set("external_player_enabled", Some("true"));
        store.set("external_player_id", Some("player"));
        let base = json!({"version": 4, "features": {"player_settings": {
            "external_player_enabled": {"type": "boolean", "value": false},
            "external_player_id": {"type": "string", "value": "old"},
            "external_player_send_skip_segments": {"type": "boolean", "value": true}
        }}});
        let blob = export_blob(&store, Some(&base));
        let player = blob["features"]["player_settings"].as_object().unwrap();
        assert!(!player.contains_key("external_player_enabled"));
        assert!(!player.contains_key("external_player_id"));
        apply_blob(
            &store,
            &json!({"version": 4, "features": {"player_settings": {}}}),
        );
        assert_eq!(store.get("external_player_enabled").as_deref(), Some("true"));
        assert_eq!(store.get("external_player_id").as_deref(), Some("player"));
    }

    /// Cloud sync audit CS-11: values decode from the primitive's content whatever JSON kind
    /// carries it (`contentOrNull`, `booleanOrNull`, `intOrNull`, `floatOrNull`).
    #[test]
    fn typed_values_decode_like_kotlinx_primitives() {
        let string = |value: Value| json!({"type": "string", "value": value});
        assert_eq!(
            decode(SyncType::String, Some(&string(json!(5)))).as_deref(),
            Some("5")
        );
        assert_eq!(
            decode(SyncType::String, Some(&string(json!(true)))).as_deref(),
            Some("true")
        );
        assert_eq!(decode(SyncType::String, Some(&string(Value::Null))), None);
        let boolean = |value: Value| json!({"type": "boolean", "value": value});
        assert_eq!(
            decode(SyncType::Boolean, Some(&boolean(json!("true")))).as_deref(),
            Some("true")
        );
        // `toBooleanStrictOrNull` ignores case (review finding RCS-03).
        assert_eq!(
            decode(SyncType::Boolean, Some(&boolean(json!("TRUE")))).as_deref(),
            Some("true")
        );
        assert_eq!(decode(SyncType::Boolean, Some(&boolean(json!(1)))), None);
        let int = |value: Value| json!({"type": "int", "value": value});
        assert_eq!(
            decode(SyncType::Int, Some(&int(json!("42")))).as_deref(),
            Some("42")
        );
        assert_eq!(decode(SyncType::Int, Some(&int(json!(3_000_000_000_i64)))), None);
        assert_eq!(decode(SyncType::Int, Some(&int(json!(4.0)))), None);
        let float = |value: Value| json!({"type": "float", "value": value});
        assert_eq!(
            decode(SyncType::Float, Some(&float(json!(2)))).as_deref(),
            Some("2")
        );
        assert_eq!(
            decode(SyncType::Float, Some(&float(json!("1.5")))).as_deref(),
            Some("1.5")
        );
        let set = json!({"type": "string_set", "value": ["b", 7, null, " a ", "b"]});
        assert_eq!(
            decode(SyncType::StringSet, Some(&set)).as_deref(),
            Some(r#"["7","a","b"]"#)
        );
        assert_eq!(
            decode(SyncType::CsvStringSet, Some(&set)).as_deref(),
            Some("b,7,a")
        );
    }
}

/// Round trips against a blob generated from the upstream desktop exports.
#[cfg(test)]
mod upstream_round_trip_tests;
