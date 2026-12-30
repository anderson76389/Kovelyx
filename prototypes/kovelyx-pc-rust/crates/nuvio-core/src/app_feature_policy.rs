//! `AppFeaturePolicy.desktop.kt`: compile-time feature gates for the Windows/Dekstop build.
//! Every desktop gate reads these values (or the mirrored `lib/appFeaturePolicy.ts`).

use std::sync::atomic::{AtomicBool, Ordering};

use serde::Serialize;

/// Whether this build found its Usenet engine executable. Upstream gates Usenet on the platform and
/// architecture only (`DesktopUsenetEngineBinary.isAvailable`) because every package ships the
/// engine; a port build can lack it (a Linux or macOS build with no bundled engine), so the shell
/// clears this once at start-up and `UsenetRepository.isSupported` then hides Usenet everywhere
/// (review RUS-02). It stays `true` where nothing sets it (tests).
static USENET_ENGINE_PRESENT: AtomicBool = AtomicBool::new(true);

/// Records whether this build found its Usenet engine (see [`usenet_engine_present`]).
pub fn set_usenet_engine_present(present: bool) {
    USENET_ENGINE_PRESENT.store(present, Ordering::Release);
}

/// Whether this build found its Usenet engine; `true` until the shell says otherwise.
pub fn usenet_engine_present() -> bool {
    USENET_ENGINE_PRESENT.load(Ordering::Acquire)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum TrailerPlaybackMode {
    InApp,
    External,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppFeaturePolicy {
    pub plugins_enabled: bool,
    pub downloads_enabled: bool,
    pub notifications_enabled: bool,
    pub supporters_contributors_page_enabled: bool,
    pub donation_actions_enabled: bool,
    pub donation_progress_enabled: bool,
    pub account_deletion_enabled: bool,
    pub personal_media_addon_copy_enabled: bool,
    pub p2p_enabled: bool,
    pub usenet_enabled: bool,
    pub external_player_supported: bool,
    pub trailer_playback_mode: TrailerPlaybackMode,
    pub you_tube_trailer_playback_enabled: bool,
    pub hero_trailer_playback_supported: bool,
    pub in_app_updater_enabled: bool,
    pub imdb_rating_logo_enabled: bool,
    pub media_playback_foreground_service_enabled: bool,
    pub download_foreground_service_enabled: bool,
    pub custom_server_connections_enabled: bool,
}

impl AppFeaturePolicy {
    /// `AppFeaturePolicy.desktop.kt` at `3bc13a527`; `usenetEnabled` as `841a190fb` (`5e5ed53cd`)
    /// set it, where an engine exists for the computer (`UsenetPlatform.isSupported`).
    pub const fn desktop() -> Self {
        Self {
            plugins_enabled: true,
            downloads_enabled: true,
            notifications_enabled: false,
            supporters_contributors_page_enabled: true,
            donation_actions_enabled: true,
            donation_progress_enabled: false,
            account_deletion_enabled: false,
            personal_media_addon_copy_enabled: false,
            p2p_enabled: true,
            usenet_enabled: true,
            external_player_supported: true,
            trailer_playback_mode: TrailerPlaybackMode::InApp,
            you_tube_trailer_playback_enabled: true,
            hero_trailer_playback_supported: true,
            in_app_updater_enabled: true,
            imdb_rating_logo_enabled: true,
            media_playback_foreground_service_enabled: false,
            download_foreground_service_enabled: false,
            custom_server_connections_enabled: true,
        }
    }
}

pub const DESKTOP: AppFeaturePolicy = AppFeaturePolicy::desktop();

#[cfg(test)]
mod tests {
    use super::{AppFeaturePolicy, DESKTOP, TrailerPlaybackMode};

    #[test]
    fn desktop_policy_matches_app_feature_policy_desktop_kt() {
        assert_eq!(DESKTOP, AppFeaturePolicy::desktop());
        let value = serde_json::to_value(DESKTOP).unwrap();
        for (key, expected) in [
            ("pluginsEnabled", true),
            ("downloadsEnabled", true),
            ("notificationsEnabled", false),
            ("supportersContributorsPageEnabled", true),
            ("donationActionsEnabled", true),
            ("donationProgressEnabled", false),
            ("accountDeletionEnabled", false),
            ("personalMediaAddonCopyEnabled", false),
            ("p2pEnabled", true),
            ("usenetEnabled", true),
            ("externalPlayerSupported", true),
            ("youTubeTrailerPlaybackEnabled", true),
            ("heroTrailerPlaybackSupported", true),
            ("inAppUpdaterEnabled", true),
            ("imdbRatingLogoEnabled", true),
            ("mediaPlaybackForegroundServiceEnabled", false),
            ("downloadForegroundServiceEnabled", false),
            ("customServerConnectionsEnabled", true),
        ] {
            assert_eq!(value[key], expected, "{key}");
        }
        assert_eq!(value["trailerPlaybackMode"], "IN_APP");
        assert_eq!(DESKTOP.trailer_playback_mode, TrailerPlaybackMode::InApp);
    }
}
