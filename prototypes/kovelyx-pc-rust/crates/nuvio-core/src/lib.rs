//! Core domain types for NuvioDesktop-rs.
//!
//! This crate is intentionally free of OS, network and disk access (and of any
//! Tauri/wry/tao dependency) so every other crate and any future UI shell can reuse it.

pub mod addons;
pub mod app_feature_policy;
pub mod app_user_agent;
pub mod badges;
pub mod collections;
pub mod deep_link;
pub mod desktop_window;
pub mod downloads;
pub mod error;
pub mod hero_trailer;
pub mod home_catalog;
pub mod languages;
pub mod library;
pub mod media_source;
pub mod meta;
pub mod meta_screen;
pub mod palette;
pub mod paths;
pub mod playback_user_agent;
pub mod player;
pub mod player_media_info;
pub mod player_settings;
pub mod plugins;
pub mod poster;
pub mod private_media;
pub mod release_date;
pub mod settings;
pub mod stream_auto_play;
pub mod streams;
pub mod subtitle_style;
pub mod theme;
pub mod ui_text;
pub mod watch_progress;
pub mod watched;

pub use addons::{AddonCatalog, AddonManifest, ManagedAddon};
pub use badges::{
    STREAM_BADGE_IMPORT_LIMIT, StreamBadge, StreamBadgeGroup, StreamBadgeImport, StreamBadgeRules,
    format_file_size,
};
pub use error::{NuvioError, PlayerError};
pub use home_catalog::{HERO_SOURCE_SELECTION_LIMIT, HomeCatalogPreference, HomeCatalogSettings};
pub use library::LibraryItem;
pub use meta::{MetaDetails, MetaPreview, MetaVideo, PosterShape};
pub use player::reached_position_ms;
pub use player::{
    DecoderPriority, MpvTrack, PLAYBACK_END_TOLERANCE_MS, PlayerEvent, PlayerInitConfig,
    PlayerPlaybackSnapshot, ResizeMode, SubtitleAppearance, SubtitleStyle,
};
pub use player_settings::PlayerSettings;
pub use poster::{AnimatedArtworkMode, PosterCardStyle};
pub use settings::{AppSettings, NavBarStyle};
pub use streams::StreamItem;
pub use theme::{AppTheme, CustomThemeColors, ThemePalette};
