//! The desktop subset of `PlayerSettingsRepository.kt` (M2): the player preference, the
//! external-player forwarding flags and the Player interface settings
//! (`PlaybackInterfaceSettings`). The mobile-only `useLegacyPlayerLayout` and
//! `touchGesturesEnabled` have no desktop UI and are left out.
//!
//! Stored under the upstream desktop key names (`show_loading_overlay`,
//! `show_player_loading_status`, `pause_overlay_enabled`, `show_parental_guide`,
//! `hold_to_speed_enabled`, `hold_to_speed_value`, `android_exo_chapters_enabled`,
//! `chapter_title_enabled`, `external_player_enabled`, `external_player_forward_subtitles`,
//! `external_player_send_skip_segments`, `external_player_id`).

use crate::player::{DecoderPriority, ResizeMode};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PlayerSettings {
    /// `showLoadingOverlay` (default true): the opening overlay until the first frame.
    pub show_loading_overlay: bool,
    /// `showPlayerLoadingStatus` (default true): the start-up status text.
    pub show_player_loading_status: bool,
    /// `pauseOverlayEnabled` (default true): the details overlay while paused.
    pub pause_overlay_enabled: bool,
    /// `showParentalGuide` (default true).
    pub show_parental_guide: bool,
    /// `resizeMode` (default Fit), stored under `resize_mode` as `PlayerResizeMode.name`.
    pub resize_mode: ResizeMode,
    /// `holdToSpeedEnabled` (default true): long-press to temporarily boost the speed.
    pub hold_to_speed_enabled: bool,
    /// `holdToSpeedValue` (default 2x).
    pub hold_to_speed_value: f32,
    /// `androidExoChaptersEnabled` (desktop default `isDesktop` = true).
    pub android_exo_chapters_enabled: bool,
    /// `chapterTitleEnabled` (default true).
    pub chapter_title_enabled: bool,
    /// Desktop has `AppFeaturePolicy.externalPlayerSupported = false`: forced false by the shell.
    pub external_player_enabled: bool,
    /// Forced false on desktop like `externalPlayerEnabled`.
    pub external_player_forward_subtitles: bool,
    pub external_player_send_skip_segments: bool,
    pub external_player_id: Option<String>,
    /// `decoderPriority` (default 1 = `Auto`), stored under `decoder_priority` as 0/1/2.
    pub decoder_priority: DecoderPriority,
    /// `nvidiaRtxSuperResolutionEnabled` (default false), stored as a boolean.
    pub nvidia_rtx_super_resolution_enabled: bool,
    /// `nvidiaRtxHdrEnabled` (default false), stored as a boolean.
    pub nvidia_rtx_hdr_enabled: bool,
}

impl Default for PlayerSettings {
    fn default() -> Self {
        Self {
            show_loading_overlay: true,
            show_player_loading_status: true,
            pause_overlay_enabled: true,
            show_parental_guide: true,
            resize_mode: ResizeMode::Fit,
            hold_to_speed_enabled: true,
            hold_to_speed_value: 2.0,
            android_exo_chapters_enabled: true,
            chapter_title_enabled: true,
            external_player_enabled: false,
            external_player_forward_subtitles: false,
            external_player_send_skip_segments: false,
            // `ExternalPlayerPlatform.defaultPlayerId()` is null on desktop.
            external_player_id: None,
            decoder_priority: DecoderPriority::Auto,
            nvidia_rtx_super_resolution_enabled: false,
            nvidia_rtx_hdr_enabled: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_the_upstream_desktop_settings() {
        let settings = PlayerSettings::default();
        assert!(settings.show_loading_overlay);
        assert!(settings.show_player_loading_status);
        assert!(settings.pause_overlay_enabled);
        assert!(settings.show_parental_guide);
        assert_eq!(settings.resize_mode, ResizeMode::Fit);
        assert!(settings.hold_to_speed_enabled);
        assert_eq!(settings.hold_to_speed_value, 2.0);
        assert!(settings.android_exo_chapters_enabled);
        assert!(settings.chapter_title_enabled);
        assert!(!settings.external_player_enabled);
        assert_eq!(settings.external_player_id, None);
        assert_eq!(settings.decoder_priority, DecoderPriority::Auto);
        assert!(!settings.nvidia_rtx_super_resolution_enabled);
        assert!(!settings.nvidia_rtx_hdr_enabled);
    }

    #[test]
    fn serde_uses_camel_case_and_fills_missing_fields() {
        let parsed: PlayerSettings =
            serde_json::from_str(r#"{"holdToSpeedEnabled":false,"holdToSpeedValue":1.25}"#).unwrap();
        assert!(!parsed.hold_to_speed_enabled);
        assert_eq!(parsed.hold_to_speed_value, 1.25);
        assert!(parsed.show_loading_overlay);
        let value = serde_json::to_value(PlayerSettings::default()).unwrap();
        assert_eq!(value["holdToSpeedValue"], 2.0);
        assert_eq!(value["showPlayerLoadingStatus"], true);
        assert_eq!(value["resizeMode"], "fit");
    }

    #[test]
    fn resize_mode_storage_names_match_the_upstream_enum() {
        for mode in [
            ResizeMode::Fit,
            ResizeMode::Fill,
            ResizeMode::Zoom,
            ResizeMode::Stretch,
        ] {
            assert_eq!(ResizeMode::from_storage_name(mode.storage_name()), Some(mode));
        }
        assert_eq!(ResizeMode::from_storage_name("Zoom"), Some(ResizeMode::Zoom));
        assert_eq!(ResizeMode::from_storage_name("bogus"), None);
        assert_eq!(ResizeMode::from_storage_name("fit"), None);
    }
}
