//! Poster card style preferences.
//!
//! Ported literally from NuvioDesktop (`upstream/Dev` @ `3bc13a527`):
//! `core/ui/PosterCardStyleRepository.kt` (defaults, stored JSON, normalization and
//! `resetToDefaults`) and `desktopMain/core/ui/PosterCardStyleStorage.desktop.kt` (the
//! profile-scoped `poster_card_style` key holding one JSON payload).

use serde::Deserialize;
use serde::Serialize;

pub const DEFAULT_POSTER_CARD_WIDTH_DP: i32 = 126;
pub const DEFAULT_POSTER_CARD_HEIGHT_DP: i32 = 189;
pub const DEFAULT_POSTER_CARD_CORNER_RADIUS_DP: i32 = 12;
pub const DEFAULT_HOVER_PREVIEW_OPEN_DELAY_MILLIS: i32 = 2_000;
pub const MIN_HOVER_PREVIEW_OPEN_DELAY_MILLIS: i32 = 500;
pub const MAX_HOVER_PREVIEW_OPEN_DELAY_MILLIS: i32 = 5_000;
pub const HOVER_PREVIEW_OPEN_DELAY_STEP_MILLIS: i32 = 500;
pub const DEFAULT_HOVER_PREVIEW_TRAILER_START_SECONDS: i32 = 0;
pub const MIN_HOVER_PREVIEW_TRAILER_START_SECONDS: i32 = 0;
pub const MAX_HOVER_PREVIEW_TRAILER_START_SECONDS: i32 = 5;
pub const HOVER_PREVIEW_TRAILER_START_STEP_SECONDS: i32 = 1;

/// How animated GIF / WebP posters and episode thumbnails play on desktop.
///
/// The serde names are the Kotlin enum names stored in the payload
/// (`AnimatedArtworkMode.name`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum AnimatedArtworkMode {
    #[default]
    Always,
    OnHover,
    Off,
}

/// `PosterCardStyleUiState` as one serializable payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PosterCardStyle {
    pub width_dp: i32,
    pub height_dp: i32,
    pub corner_radius_dp: i32,
    pub catalog_landscape_mode_enabled: bool,
    pub hide_labels_enabled: bool,
    pub hover_preview_enabled: bool,
    pub hover_preview_open_delay_millis: i32,
    pub hover_preview_trailer_enabled: bool,
    pub hover_preview_trailer_sound_enabled: bool,
    pub hover_preview_trailer_start_seconds: i32,
    pub home_hero_trailer_enabled: bool,
    pub always_show_landscape_clearlogo: bool,
    pub animated_artwork_mode: AnimatedArtworkMode,
    pub show_library_badge: bool,
    pub home_background_mode: String,
}

impl Default for PosterCardStyle {
    fn default() -> Self {
        Self {
            width_dp: DEFAULT_POSTER_CARD_WIDTH_DP,
            height_dp: DEFAULT_POSTER_CARD_HEIGHT_DP,
            corner_radius_dp: DEFAULT_POSTER_CARD_CORNER_RADIUS_DP,
            catalog_landscape_mode_enabled: false,
            hide_labels_enabled: false,
            hover_preview_enabled: true,
            hover_preview_open_delay_millis: DEFAULT_HOVER_PREVIEW_OPEN_DELAY_MILLIS,
            hover_preview_trailer_enabled: false,
            hover_preview_trailer_sound_enabled: false,
            hover_preview_trailer_start_seconds: DEFAULT_HOVER_PREVIEW_TRAILER_START_SECONDS,
            home_hero_trailer_enabled: false,
            always_show_landscape_clearlogo: false,
            animated_artwork_mode: AnimatedArtworkMode::Always,
            show_library_badge: true,
            home_background_mode: "Normal".into(),
        }
    }
}

impl PosterCardStyle {
    /// The normalization `loadFromDisk` applies after decoding a stored payload.
    pub fn normalized(mut self) -> Self {
        if self.width_dp <= 0 {
            self.width_dp = DEFAULT_POSTER_CARD_WIDTH_DP;
        }
        if self.height_dp <= 0 {
            self.height_dp = (self.width_dp * 3) / 2;
        }
        self.corner_radius_dp = self.corner_radius_dp.max(0);
        self.hover_preview_open_delay_millis = normalize_step(
            self.hover_preview_open_delay_millis,
            MIN_HOVER_PREVIEW_OPEN_DELAY_MILLIS,
            MAX_HOVER_PREVIEW_OPEN_DELAY_MILLIS,
            HOVER_PREVIEW_OPEN_DELAY_STEP_MILLIS,
        );
        if !matches!(
            self.home_background_mode.as_str(),
            "Normal" | "Cinematic" | "DominantColor"
        ) {
            self.home_background_mode = "Normal".into();
        }
        self.hover_preview_trailer_start_seconds = normalize_step(
            self.hover_preview_trailer_start_seconds,
            MIN_HOVER_PREVIEW_TRAILER_START_SECONDS,
            MAX_HOVER_PREVIEW_TRAILER_START_SECONDS,
            HOVER_PREVIEW_TRAILER_START_STEP_SECONDS,
        );
        self
    }

    /// Decodes the stored payload exactly like `PosterCardStyleRepository.loadFromDisk`:
    /// blank or malformed payloads fall back to the defaults.
    pub fn decode(payload: Option<&str>) -> Self {
        let Some(payload) = payload.map(str::trim).filter(|payload| !payload.is_empty()) else {
            return Self::default();
        };
        serde_json::from_str::<Self>(payload)
            .map(Self::normalized)
            .unwrap_or_default()
    }

    /// The JSON written by `PosterCardStyleRepository.persist`. `serde_json` writes every field,
    /// matching Kotlin's `encodeDefaults = true`.
    pub fn encode(&self) -> String {
        serde_json::to_string(&self.clone().normalized()).unwrap_or_else(|_| "{}".to_string())
    }

    /// `PosterCardStyleRepository.resetToDefaults`: card width, height, radius, the landscape
    /// flag, hidden labels, the landscape clearlogo and the library badge return to their
    /// defaults; the hover preview settings, the home hero trailer and the animated artwork mode
    /// are preserved.
    pub fn reset_to_defaults(mut self) -> Self {
        let defaults = Self::default();
        self.width_dp = defaults.width_dp;
        self.height_dp = defaults.height_dp;
        self.corner_radius_dp = defaults.corner_radius_dp;
        self.catalog_landscape_mode_enabled = defaults.catalog_landscape_mode_enabled;
        self.hide_labels_enabled = defaults.hide_labels_enabled;
        self.always_show_landscape_clearlogo = defaults.always_show_landscape_clearlogo;
        self.show_library_badge = defaults.show_library_badge;
        self
    }

    /// Applies `setWidthDp`, which derives the height as `width * 3 / 2`.
    pub fn with_width(mut self, width_dp: i32) -> Self {
        self.width_dp = width_dp;
        self.height_dp = (width_dp * 3) / 2;
        self
    }
}

fn normalize_step(value: i32, min: i32, max: i32, step: i32) -> i32 {
    let clamped = value.clamp(min, max);
    let steps = (f64::from(clamped) / f64::from(step)).round() as i32;
    (steps * step).clamp(min, max)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Destructive-ops audit DEL-07: `resetToDefaults` builds a default `PosterCardStyleUiState`
    /// and keeps only the hover preview, hero trailer, home background and animated artwork
    /// fields (`PosterCardStyleRepository.kt:208-223`), so `showLibraryBadge` returns to `true`.
    #[test]
    fn reset_restores_the_library_badge_and_keeps_the_preview_fields() {
        let style = PosterCardStyle {
            show_library_badge: false,
            hover_preview_enabled: false,
            ..PosterCardStyle::default()
        };
        let reset = style.reset_to_defaults();
        assert!(!reset.hover_preview_enabled);
        assert!(reset.show_library_badge);
    }

    #[test]
    fn defaults_match_poster_card_style_repository() {
        let style = PosterCardStyle::default();
        assert_eq!(style.width_dp, 126);
        assert_eq!(style.height_dp, 189);
        assert_eq!(style.corner_radius_dp, 12);
        assert!(!style.catalog_landscape_mode_enabled);
        assert!(!style.hide_labels_enabled);
        assert!(style.hover_preview_enabled);
        assert_eq!(style.hover_preview_open_delay_millis, 2_000);
        assert!(!style.hover_preview_trailer_enabled);
        assert!(!style.hover_preview_trailer_sound_enabled);
        assert_eq!(style.hover_preview_trailer_start_seconds, 0);
        assert!(!style.home_hero_trailer_enabled);
        assert!(!style.always_show_landscape_clearlogo);
        assert_eq!(style.animated_artwork_mode, AnimatedArtworkMode::Always);
    }

    #[test]
    fn payload_uses_the_kotlin_field_and_enum_names() {
        let encoded = PosterCardStyle::default().encode();
        assert!(encoded.contains("\"widthDp\":126"), "{encoded}");
        assert!(
            encoded.contains("\"animatedArtworkMode\":\"Always\""),
            "{encoded}"
        );
        let decoded = PosterCardStyle::decode(Some(&encoded));
        assert_eq!(decoded, PosterCardStyle::default());
        assert_eq!(
            PosterCardStyle::decode(Some(
                r#"{"widthDp":140,"heightDp":210,"animatedArtworkMode":"OnHover","future":1}"#
            ))
            .animated_artwork_mode,
            AnimatedArtworkMode::OnHover
        );
        assert_eq!(
            PosterCardStyle::decode(Some("not json")),
            PosterCardStyle::default()
        );
        assert_eq!(PosterCardStyle::decode(Some("  ")), PosterCardStyle::default());
        assert_eq!(PosterCardStyle::decode(None), PosterCardStyle::default());
    }

    #[test]
    fn normalization_matches_load_from_disk() {
        let normalized = PosterCardStyle {
            width_dp: 0,
            height_dp: 0,
            corner_radius_dp: -4,
            hover_preview_open_delay_millis: 1_234,
            hover_preview_trailer_start_seconds: 9,
            ..PosterCardStyle::default()
        }
        .normalized();
        assert_eq!(normalized.width_dp, 126);
        assert_eq!(normalized.height_dp, 189);
        assert_eq!(normalized.corner_radius_dp, 0);
        // 1234 / 500 = 2.468 -> 2 steps.
        assert_eq!(normalized.hover_preview_open_delay_millis, 1_000);
        assert_eq!(normalized.hover_preview_trailer_start_seconds, 5);

        let wider = PosterCardStyle::default().with_width(140);
        assert_eq!(wider.width_dp, 140);
        assert_eq!(wider.height_dp, 210);
    }

    #[test]
    fn reset_keeps_hover_hero_and_animated_artwork() {
        let style = PosterCardStyle {
            width_dp: 104,
            height_dp: 156,
            corner_radius_dp: 0,
            catalog_landscape_mode_enabled: true,
            hide_labels_enabled: true,
            hover_preview_enabled: false,
            hover_preview_open_delay_millis: 3_000,
            hover_preview_trailer_enabled: true,
            hover_preview_trailer_sound_enabled: true,
            hover_preview_trailer_start_seconds: 4,
            home_hero_trailer_enabled: true,
            always_show_landscape_clearlogo: true,
            animated_artwork_mode: AnimatedArtworkMode::Off,
            show_library_badge: false,
            home_background_mode: "Cinematic".into(),
        };
        let reset = style.clone().reset_to_defaults();
        assert_eq!(reset.width_dp, 126);
        assert_eq!(reset.height_dp, 189);
        assert_eq!(reset.corner_radius_dp, 12);
        assert!(!reset.catalog_landscape_mode_enabled);
        assert!(!reset.hide_labels_enabled);
        assert!(!reset.always_show_landscape_clearlogo);
        assert_eq!(reset.hover_preview_enabled, style.hover_preview_enabled);
        assert_eq!(
            reset.hover_preview_open_delay_millis,
            style.hover_preview_open_delay_millis
        );
        assert_eq!(
            reset.hover_preview_trailer_enabled,
            style.hover_preview_trailer_enabled
        );
        assert_eq!(
            reset.hover_preview_trailer_sound_enabled,
            style.hover_preview_trailer_sound_enabled
        );
        assert_eq!(
            reset.hover_preview_trailer_start_seconds,
            style.hover_preview_trailer_start_seconds
        );
        assert_eq!(reset.home_hero_trailer_enabled, style.home_hero_trailer_enabled);
        assert_eq!(reset.animated_artwork_mode, style.animated_artwork_mode);
    }
}
