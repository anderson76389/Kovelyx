//! Theme palettes and colour tokens.
//!
//! Values are copied literally from NuvioDesktop (`upstream/Dev` @ `3bc13a527`):
//! `ThemeColors.kt` (12 fixed palettes), `CustomThemeColors.kt` / `CustomThemePalette.kt`
//! (user-defined gradient), `Theme.kt` / `Tokens.kt` (`defaultNuvioThemeTokens`, AMOLED black).

use serde::{Deserialize, Serialize};

/// An sRGB colour with alpha.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Rgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Rgba {
    pub const BLACK: Self = Self::rgb(0, 0, 0);
    pub const WHITE: Self = Self::rgb(0xFF, 0xFF, 0xFF);

    /// From a Compose-style `0xAARRGGBB` literal.
    pub const fn from_argb(argb: u32) -> Self {
        Self {
            a: (argb >> 24) as u8,
            r: (argb >> 16) as u8,
            g: (argb >> 8) as u8,
            b: argb as u8,
        }
    }

    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 0xFF }
    }

    /// From a `0xRRGGBB` integer (opaque).
    pub const fn from_rgb_u32(rgb: u32) -> Self {
        Self::rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
    }

    /// `0x00RRGGBB`, the integer layout used by `applyWindowChrome`.
    pub const fn to_rgb_u32(self) -> u32 {
        ((self.r as u32) << 16) | ((self.g as u32) << 8) | self.b as u32
    }

    /// The same colour with a Compose-style float alpha (`copy(alpha = …)`).
    pub fn with_alpha(self, alpha: f32) -> Self {
        Self {
            a: (alpha.clamp(0.0, 1.0) * 255.0).round() as u8,
            ..self
        }
    }

    /// `#RRGGBB` (alpha omitted when opaque) or `#RRGGBBAA` for CSS.
    pub fn to_css_hex(self) -> String {
        if self.a == 0xFF {
            format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
        } else {
            format!("#{:02X}{:02X}{:02X}{:02X}", self.r, self.g, self.b, self.a)
        }
    }

    /// Parses `#RGB`, `#RRGGBB` or `#RRGGBBAA`.
    pub fn parse_css_hex(value: &str) -> Option<Self> {
        let hex = value.trim().strip_prefix('#')?;
        let byte = |index: usize| u8::from_str_radix(hex.get(index..index + 2)?, 16).ok();
        match hex.len() {
            3 => {
                let nibble = |index: usize| {
                    u8::from_str_radix(hex.get(index..index + 1)?, 16)
                        .ok()
                        .map(|v| v * 17)
                };
                Some(Self::rgb(nibble(0)?, nibble(1)?, nibble(2)?))
            }
            6 => Some(Self::rgb(byte(0)?, byte(2)?, byte(4)?)),
            8 => Some(Self {
                r: byte(0)?,
                g: byte(2)?,
                b: byte(4)?,
                a: byte(6)?,
            }),
            _ => None,
        }
    }

    /// Relative luminance, as Compose's `Color.luminance()` (linear sRGB, Rec. 709 weights).
    pub fn luminance(self) -> f32 {
        0.2126 * srgb_to_linear(self.r) + 0.7152 * srgb_to_linear(self.g) + 0.0722 * srgb_to_linear(self.b)
    }

    /// Compose's `lerp(start, stop, fraction)`, which interpolates in Oklab.
    pub fn lerp(self, stop: Self, fraction: f32) -> Self {
        let a = to_oklab(self);
        let b = to_oklab(stop);
        let mix = |x: f32, y: f32| x + (y - x) * fraction;
        let mut out = from_oklab([mix(a[0], b[0]), mix(a[1], b[1]), mix(a[2], b[2])]);
        out.a = (mix(f32::from(self.a), f32::from(stop.a)))
            .round()
            .clamp(0.0, 255.0) as u8;
        out
    }
}

fn srgb_to_linear(channel: u8) -> f32 {
    let c = f32::from(channel) / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(value: f32) -> u8 {
    let c = if value <= 0.003_130_8 {
        value * 12.92
    } else {
        1.055 * value.powf(1.0 / 2.4) - 0.055
    };
    (c.clamp(0.0, 1.0) * 255.0).round() as u8
}

fn to_oklab(color: Rgba) -> [f32; 3] {
    let (r, g, b) = (
        srgb_to_linear(color.r),
        srgb_to_linear(color.g),
        srgb_to_linear(color.b),
    );
    let l = (0.412_221_47 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    [
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    ]
}

fn from_oklab(lab: [f32; 3]) -> Rgba {
    let l = (lab[0] + 0.396_337_78 * lab[1] + 0.215_803_76 * lab[2]).powi(3);
    let m = (lab[0] - 0.105_561_346 * lab[1] - 0.063_854_17 * lab[2]).powi(3);
    let s = (lab[0] - 0.089_484_18 * lab[1] - 1.291_485_5 * lab[2]).powi(3);
    Rgba::rgb(
        linear_to_srgb(4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_94 * s),
        linear_to_srgb(-1.268_438 * l + 2.609_757_4 * m - 0.341_319_38 * s),
        linear_to_srgb(-0.004_196_086_3 * l - 0.703_418_6 * m + 1.707_614_7 * s),
    )
}

/// Window chrome colours applied through DWM on Windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct WindowChromeColors {
    pub dark_mode: bool,
    pub caption: Rgba,
    pub border: Rgba,
    pub text: Rgba,
}

/// Nuvio's dark title bar: `#0D0D0D` caption and border, `#F5F7F8` text.
pub const NUVIO_WINDOW_CHROME: WindowChromeColors = WindowChromeColors {
    dark_mode: true,
    caption: Rgba::from_argb(0xFF0D0D0D),
    border: Rgba::from_argb(0xFF0D0D0D),
    text: Rgba::from_argb(0xFFF5F7F8),
};

/// `AppTheme` (enum names match the Kotlin constants stored by NuvioDesktop).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum AppTheme {
    Gold,
    Jade,
    RoseGold,
    ArcticBlue,
    Graphite,
    Custom,
    Crimson,
    Ocean,
    Violet,
    Emerald,
    Amber,
    Rose,
    #[default]
    White,
}

impl AppTheme {
    /// Declaration order of the Kotlin enum (the Appearance screen lists themes this way).
    pub const ALL: [AppTheme; 13] = [
        AppTheme::Gold,
        AppTheme::Jade,
        AppTheme::RoseGold,
        AppTheme::ArcticBlue,
        AppTheme::Graphite,
        AppTheme::Custom,
        AppTheme::Crimson,
        AppTheme::Ocean,
        AppTheme::Violet,
        AppTheme::Emerald,
        AppTheme::Amber,
        AppTheme::Rose,
        AppTheme::White,
    ];

    /// The order `availableAppThemes` shows in the Appearance picker for a full membership:
    /// the five supporter palettes, Custom, then White followed by the standard palettes.
    pub const MENU_ORDER: [AppTheme; 13] = [
        AppTheme::Gold,
        AppTheme::Jade,
        AppTheme::RoseGold,
        AppTheme::ArcticBlue,
        AppTheme::Graphite,
        AppTheme::Custom,
        AppTheme::White,
        AppTheme::Crimson,
        AppTheme::Ocean,
        AppTheme::Violet,
        AppTheme::Emerald,
        AppTheme::Amber,
        AppTheme::Rose,
    ];

    /// The Kotlin constant name (`ROSE_GOLD`, ...).
    pub fn key(self) -> &'static str {
        match self {
            AppTheme::Gold => "GOLD",
            AppTheme::Jade => "JADE",
            AppTheme::RoseGold => "ROSE_GOLD",
            AppTheme::ArcticBlue => "ARCTIC_BLUE",
            AppTheme::Graphite => "GRAPHITE",
            AppTheme::Custom => "CUSTOM",
            AppTheme::Crimson => "CRIMSON",
            AppTheme::Ocean => "OCEAN",
            AppTheme::Violet => "VIOLET",
            AppTheme::Emerald => "EMERALD",
            AppTheme::Amber => "AMBER",
            AppTheme::Rose => "ROSE",
            AppTheme::White => "WHITE",
        }
    }

    /// English label (NuvioDesktop's default `strings.xml`).
    pub fn label(self) -> &'static str {
        match self {
            AppTheme::Gold => "Gold",
            AppTheme::Jade => "Jade",
            AppTheme::RoseGold => "Rose Gold",
            AppTheme::ArcticBlue => "Arctic Blue",
            AppTheme::Graphite => "Graphite",
            AppTheme::Custom => "Custom",
            AppTheme::Crimson => "Crimson",
            AppTheme::Ocean => "Ocean",
            AppTheme::Violet => "Violet",
            AppTheme::Emerald => "Emerald",
            AppTheme::Amber => "Amber",
            AppTheme::Rose => "Rose",
            AppTheme::White => "White",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|theme| theme.key().eq_ignore_ascii_case(key.trim()))
    }
}

/// `ThemeColorPalette`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ThemePalette {
    pub secondary: Rgba,
    pub secondary_variant: Rgba,
    pub accent_gradient: Vec<Rgba>,
    pub native_accent_hex: String,
    pub on_secondary: Rgba,
    pub on_secondary_variant: Rgba,
    pub focus_ring: Rgba,
    pub focus_background: Rgba,
    pub background: Rgba,
    pub background_elevated: Rgba,
    pub background_card: Rgba,
}

#[allow(clippy::too_many_arguments)]
fn palette(
    secondary: u32,
    secondary_variant: u32,
    gradient: &[u32],
    native_accent_hex: &str,
    on_secondary: u32,
    on_secondary_variant: u32,
    focus_ring: u32,
    focus_background: u32,
    background: u32,
    background_elevated: u32,
    background_card: u32,
) -> ThemePalette {
    let secondary = Rgba::from_argb(secondary);
    ThemePalette {
        secondary,
        secondary_variant: Rgba::from_argb(secondary_variant),
        accent_gradient: if gradient.is_empty() {
            vec![secondary]
        } else {
            gradient.iter().copied().map(Rgba::from_argb).collect()
        },
        native_accent_hex: native_accent_hex.to_string(),
        on_secondary: Rgba::from_argb(on_secondary),
        on_secondary_variant: Rgba::from_argb(on_secondary_variant),
        focus_ring: Rgba::from_argb(focus_ring),
        focus_background: Rgba::from_argb(focus_background),
        background: Rgba::from_argb(background),
        background_elevated: Rgba::from_argb(background_elevated),
        background_card: Rgba::from_argb(background_card),
    }
}

const WHITE: u32 = 0xFFFFFFFF;
const INK: u32 = 0xFF111111;

/// `ThemeColors.getColorPalette(theme, customColors)`.
pub fn palette_for(theme: AppTheme, custom: &CustomThemeColors) -> ThemePalette {
    match theme {
        AppTheme::Custom => custom.to_palette(),
        AppTheme::Gold => palette(
            0xFFE8A91C,
            0xFF9A6200,
            &[0xFF8A5700, 0xFFE8A91C, 0xFFFFF1A8, 0xFFFFD45C, 0xFF9A6200],
            "#FFD45C",
            INK,
            WHITE,
            0xFFFFD45C,
            0xFF3D2D1A,
            0xFF0F0E0B,
            0xFF1D1A14,
            0xFF262116,
        ),
        AppTheme::Jade => palette(
            0xFF22D37C,
            0xFF0BBF9A,
            &[0xFF7BF08D, 0xFF22D37C, 0xFF0BBF9A],
            "#7BF08D",
            INK,
            INK,
            0xFF7BF08D,
            0xFF153A2C,
            0xFF0B0F0D,
            0xFF141D18,
            0xFF16251D,
        ),
        AppTheme::RoseGold => palette(
            0xFFEC70A9,
            0xFFB75AFF,
            &[0xFFB75AFF, 0xFFEC70A9, 0xFFFFB37A],
            "#FFB37A",
            INK,
            WHITE,
            0xFFFFB37A,
            0xFF442037,
            0xFF100C0F,
            0xFF1F161D,
            0xFF281A24,
        ),
        AppTheme::ArcticBlue => palette(
            0xFF3185F5,
            0xFF4D55E8,
            &[0xFF4DE3FF, 0xFF3185F5, 0xFF4D55E8],
            "#4DE3FF",
            WHITE,
            WHITE,
            0xFF4DE3FF,
            0xFF172844,
            0xFF0B0E14,
            0xFF141A24,
            0xFF161E2A,
        ),
        AppTheme::Graphite => palette(
            0xFFAAB2BE,
            0xFF687381,
            &[0xFFF3F5F7, 0xFFAAB2BE, 0xFF687381],
            "#F3F5F7",
            INK,
            WHITE,
            0xFFF3F5F7,
            0xFF30343A,
            0xFF0C0D0F,
            0xFF17191D,
            0xFF20242A,
        ),
        AppTheme::Crimson => palette(
            0xFFE53935,
            0xFFC62828,
            &[],
            "#E53935",
            WHITE,
            WHITE,
            0xFFFF5252,
            0xFF3D1A1A,
            0xFF0D0D0D,
            0xFF1A1A1A,
            0xFF241A1A,
        ),
        AppTheme::Ocean => palette(
            0xFF1E88E5,
            0xFF1565C0,
            &[],
            "#1E88E5",
            WHITE,
            WHITE,
            0xFF42A5F5,
            0xFF1A2D3D,
            0xFF0D0D0F,
            0xFF1A1A1E,
            0xFF1A1F24,
        ),
        AppTheme::Violet => palette(
            0xFF8E24AA,
            0xFF6A1B9A,
            &[],
            "#8E24AA",
            WHITE,
            WHITE,
            0xFFAB47BC,
            0xFF2D1A3D,
            0xFF0D0D0F,
            0xFF1A1A1E,
            0xFF1F1A24,
        ),
        AppTheme::Emerald => palette(
            0xFF43A047,
            0xFF2E7D32,
            &[],
            "#43A047",
            WHITE,
            WHITE,
            0xFF66BB6A,
            0xFF1A3D1E,
            0xFF0D0D0D,
            0xFF1A1A1A,
            0xFF1A241A,
        ),
        AppTheme::Amber => palette(
            0xFFFB8C00,
            0xFFEF6C00,
            &[],
            "#FB8C00",
            WHITE,
            WHITE,
            0xFFFFA726,
            0xFF3D2D1A,
            0xFF0F0D0D,
            0xFF1E1A1A,
            0xFF24201A,
        ),
        AppTheme::Rose => palette(
            0xFFD81B60,
            0xFFC2185B,
            &[],
            "#D81B60",
            WHITE,
            WHITE,
            0xFFEC407A,
            0xFF3D1A2D,
            0xFF0D0D0D,
            0xFF1A1A1A,
            0xFF241A1F,
        ),
        AppTheme::White => palette(
            0xFFF5F5F5,
            0xFFE0E0E0,
            &[],
            "#F5F5F5",
            INK,
            INK,
            0xFFFFFFFF,
            0xFF303030,
            0xFF0D0D0D,
            0xFF1A1A1A,
            0xFF222222,
        ),
    }
}

/// `CustomThemeColors`: three `0xRRGGBB` gradient stops.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomThemeColors {
    pub first: u32,
    pub second: u32,
    pub third: u32,
}

impl Default for CustomThemeColors {
    fn default() -> Self {
        Self {
            first: 0xB75AFF,
            second: 0xEC70A9,
            third: 0xFFB37A,
        }
    }
}

/// `parseHexColor`: exactly six hex digits, optional `#`.
pub fn parse_hex_color(value: &str) -> Option<u32> {
    let hex = value.trim();
    let hex = hex.strip_prefix('#').unwrap_or(hex);
    if hex.len() != 6 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(hex, 16).ok()
}

/// `formatHexColor`: `#RRGGBB`, uppercase.
pub fn format_hex_color(color: u32) -> String {
    format!("#{:06X}", color & 0xFF_FFFF)
}

impl CustomThemeColors {
    /// `CustomThemeColors.solid(color)`.
    pub fn solid(color: u32) -> Self {
        Self {
            first: color,
            second: color,
            third: color,
        }
    }

    pub fn colors(&self) -> [u32; 3] {
        [self.first, self.second, self.third]
    }

    pub fn is_solid(&self) -> bool {
        self.first == self.second && self.second == self.third
    }

    /// `encode()`: `#RRGGBB,#RRGGBB,#RRGGBB`.
    pub fn encode(&self) -> String {
        self.colors()
            .iter()
            .map(|color| format_hex_color(*color))
            .collect::<Vec<_>>()
            .join(",")
    }

    /// `decode()`: falls back to the default for anything malformed.
    pub fn decode(value: Option<&str>) -> Self {
        let Some(value) = value else {
            return Self::default();
        };
        let colors: Option<Vec<u32>> = value.split(',').map(parse_hex_color).collect();
        match colors.as_deref() {
            Some([first, second, third]) => Self {
                first: *first,
                second: *second,
                third: *third,
            },
            _ => Self::default(),
        }
    }

    /// `CustomThemeColors.toColorPalette()`.
    pub fn to_palette(&self) -> ThemePalette {
        let gradient: Vec<Rgba> = self.colors().iter().map(|c| Rgba::from_rgb_u32(*c)).collect();
        let accent = gradient[1];
        let focus_ring = gradient
            .iter()
            .copied()
            .max_by(|a, b| a.luminance().total_cmp(&b.luminance()))
            .unwrap_or(accent);
        let surface = |base: u32, tint: f32| Rgba::from_argb(base).lerp(accent, tint);
        let foreground = |color: Rgba| {
            if color.luminance() > 0.179 {
                Rgba::BLACK
            } else {
                Rgba::WHITE
            }
        };
        ThemePalette {
            secondary: accent,
            secondary_variant: gradient[2],
            on_secondary: foreground(accent),
            on_secondary_variant: foreground(gradient[2]),
            accent_gradient: if self.is_solid() {
                vec![accent]
            } else {
                gradient.clone()
            },
            native_accent_hex: format_hex_color(focus_ring.to_rgb_u32()),
            focus_ring,
            focus_background: surface(0xFF242424, 0.18),
            background: surface(0xFF0C0D0F, 0.025),
            background_elevated: surface(0xFF17191D, 0.045),
            background_card: surface(0xFF20242A, 0.06),
        }
    }
}

/// `NuvioTokens.Opacity`.
pub mod opacity {
    pub const DISABLED: f32 = 0.38;
    pub const SELECTED: f32 = 0.15;
    pub const HOVER: f32 = 0.08;
    pub const PRESSED: f32 = 0.12;
    pub const STRONG: f32 = 0.75;
    pub const OVERLAY_MEDIUM: f32 = 0.56;
}

/// Text colours shared by every palette (`defaultNuvioThemeTokens`).
pub const TEXT_PRIMARY: Rgba = Rgba::from_argb(0xFFF5F7F8);
pub const TEXT_SECONDARY: Rgba = Rgba::from_argb(0xFFB8BEC5);
pub const TEXT_MUTED: Rgba = Rgba::from_argb(0xFF969CA3);
pub const BORDER_DEFAULT: Rgba = Rgba::from_argb(0xFF252A2A);

impl ThemePalette {
    /// `defaultNuvioThemeTokens(palette, amoled)` colours as CSS custom properties
    /// (`--nuvio-*`), plus the accent gradient as a CSS `linear-gradient`.
    pub fn css_variables(&self, amoled: bool) -> Vec<(&'static str, String)> {
        let background = if amoled { Rgba::BLACK } else { self.background };
        let gradient = if self.accent_gradient.len() > 1 {
            let stops: Vec<String> = self.accent_gradient.iter().map(|c| c.to_css_hex()).collect();
            format!("linear-gradient(90deg, {})", stops.join(", "))
        } else {
            self.secondary.to_css_hex()
        };
        // `ThemeAccent.kt:15-17`: a gradient focus ring when the accent has >=2 stops.
        let focus_ring_gradient = if self.accent_gradient.len() > 1 {
            gradient.clone()
        } else {
            "none".to_owned()
        };
        vec![
            ("--nuvio-bg", background.to_css_hex()),
            ("--nuvio-native-chrome", background.to_css_hex()),
            ("--nuvio-bg-elevated", self.background_elevated.to_css_hex()),
            ("--nuvio-surface", self.background_elevated.to_css_hex()),
            ("--nuvio-surface-card", self.background_card.to_css_hex()),
            ("--nuvio-accent", self.secondary.to_css_hex()),
            ("--nuvio-accent-strong", self.secondary_variant.to_css_hex()),
            ("--nuvio-accent-gradient", gradient),
            ("--nuvio-native-accent", self.native_accent_hex.clone()),
            ("--nuvio-on-accent", self.on_secondary.to_css_hex()),
            ("--nuvio-on-accent-strong", self.on_secondary_variant.to_css_hex()),
            ("--nuvio-focus-ring", self.focus_ring.to_css_hex()),
            ("--nuvio-focus-ring-gradient", focus_ring_gradient),
            ("--nuvio-focus-bg", self.focus_background.to_css_hex()),
            ("--nuvio-text", TEXT_PRIMARY.to_css_hex()),
            ("--nuvio-text-secondary", TEXT_SECONDARY.to_css_hex()),
            ("--nuvio-text-muted", TEXT_MUTED.to_css_hex()),
            (
                "--nuvio-text-disabled",
                TEXT_MUTED.with_alpha(opacity::DISABLED).to_css_hex(),
            ),
            (
                "--nuvio-border-subtle",
                BORDER_DEFAULT.with_alpha(0.55).to_css_hex(),
            ),
            ("--nuvio-border", BORDER_DEFAULT.to_css_hex()),
            ("--nuvio-border-strong", Rgba::from_argb(0xFF3A4040).to_css_hex()),
            (
                "--nuvio-border-selected",
                self.secondary.with_alpha(opacity::STRONG).to_css_hex(),
            ),
            ("--nuvio-success", Rgba::from_argb(0xFF66BB6A).to_css_hex()),
            ("--nuvio-warning", Rgba::from_argb(0xFFFFC857).to_css_hex()),
            ("--nuvio-danger", Rgba::from_argb(0xFFE36A8A).to_css_hex()),
            ("--nuvio-info", Rgba::from_argb(0xFF42A5F5).to_css_hex()),
            (
                "--nuvio-overlay-scrim",
                Rgba::BLACK.with_alpha(opacity::OVERLAY_MEDIUM).to_css_hex(),
            ),
            (
                "--nuvio-overlay-hover",
                Rgba::WHITE.with_alpha(opacity::HOVER).to_css_hex(),
            ),
            (
                "--nuvio-overlay-pressed",
                Rgba::WHITE.with_alpha(opacity::PRESSED).to_css_hex(),
            ),
            (
                "--nuvio-overlay-selected",
                Rgba::WHITE.with_alpha(opacity::SELECTED).to_css_hex(),
            ),
            ("--nuvio-shimmer", Rgba::WHITE.with_alpha(0.10).to_css_hex()),
            ("--nuvio-skeleton", Rgba::WHITE.with_alpha(0.06).to_css_hex()),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chrome_colors_match_spec() {
        assert_eq!(NUVIO_WINDOW_CHROME.caption.to_rgb_u32(), 0x0D0D0D);
        assert_eq!(NUVIO_WINDOW_CHROME.border.to_rgb_u32(), 0x0D0D0D);
        assert_eq!(NUVIO_WINDOW_CHROME.text.to_rgb_u32(), 0xF5F7F8);
        let chrome = NUVIO_WINDOW_CHROME;
        assert!(chrome.dark_mode);
    }

    #[test]
    fn css_hex_round_trips() {
        assert_eq!(Rgba::parse_css_hex("#0d0d0d"), Some(Rgba::rgb(13, 13, 13)));
        assert_eq!(Rgba::parse_css_hex("#fff"), Some(Rgba::rgb(255, 255, 255)));
        let translucent = Rgba::parse_css_hex("#F5F7F8B8").unwrap();
        assert_eq!(translucent.to_css_hex(), "#F5F7F8B8");
        assert_eq!(Rgba::parse_css_hex("0d0d0d"), None);
        assert_eq!(Rgba::parse_css_hex("#12345"), None);
    }

    #[test]
    fn every_theme_has_a_palette_and_round_trips_its_key() {
        let custom = CustomThemeColors::default();
        for theme in AppTheme::ALL {
            let palette = palette_for(theme, &custom);
            assert!(!palette.accent_gradient.is_empty(), "{theme:?}");
            assert_eq!(AppTheme::from_key(theme.key()), Some(theme));
            assert_eq!(AppTheme::from_key(&theme.key().to_lowercase()), Some(theme));
        }
        assert_eq!(AppTheme::from_key("NOPE"), None);
        assert_eq!(
            serde_json::to_string(&AppTheme::RoseGold).unwrap(),
            "\"ROSE_GOLD\""
        );
    }

    #[test]
    fn appearance_menu_order_matches_available_app_themes() {
        assert_eq!(AppTheme::MENU_ORDER.len(), AppTheme::ALL.len());
        for theme in AppTheme::ALL {
            assert!(AppTheme::MENU_ORDER.contains(&theme), "{theme:?}");
        }
        assert_eq!(AppTheme::MENU_ORDER[5], AppTheme::Custom);
        assert_eq!(AppTheme::MENU_ORDER[6], AppTheme::White);
    }

    #[test]
    fn fixed_palettes_match_theme_colors_kt() {
        let custom = CustomThemeColors::default();
        let gold = palette_for(AppTheme::Gold, &custom);
        assert_eq!(gold.secondary.to_css_hex(), "#E8A91C");
        assert_eq!(gold.accent_gradient.len(), 5);
        assert_eq!(gold.on_secondary.to_css_hex(), "#111111");
        assert_eq!(gold.background_card.to_css_hex(), "#262116");
        let white = palette_for(AppTheme::White, &custom);
        assert_eq!(white.focus_background.to_css_hex(), "#303030");
        assert_eq!(white.accent_gradient, vec![white.secondary]);
        let crimson = palette_for(AppTheme::Crimson, &custom);
        assert_eq!(crimson.on_secondary, Rgba::WHITE);
        assert_eq!(crimson.focus_ring.to_css_hex(), "#FF5252");
    }

    #[test]
    fn amoled_turns_the_background_black() {
        let palette = palette_for(AppTheme::Ocean, &CustomThemeColors::default());
        let get = |vars: &[(&str, String)], name: &str| {
            vars.iter()
                .find(|(key, _)| *key == name)
                .map(|(_, v)| v.clone())
                .unwrap()
        };
        assert_eq!(get(&palette.css_variables(false), "--nuvio-bg"), "#0D0D0F");
        assert_eq!(get(&palette.css_variables(true), "--nuvio-bg"), "#000000");
        assert_eq!(
            get(&palette.css_variables(true), "--nuvio-surface-card"),
            "#1A1F24"
        );
        let gold = palette_for(AppTheme::Gold, &CustomThemeColors::default());
        assert!(get(&gold.css_variables(false), "--nuvio-accent-gradient").starts_with("linear-gradient"));
        assert!(
            get(&gold.css_variables(false), "--nuvio-focus-ring-gradient").starts_with("linear-gradient")
        );
    }

    #[test]
    fn custom_colors_encode_decode_and_derive_a_palette() {
        let colors = CustomThemeColors::default();
        assert_eq!(colors.encode(), "#B75AFF,#EC70A9,#FFB37A");
        assert_eq!(CustomThemeColors::decode(Some("#B75AFF,#EC70A9,#FFB37A")), colors);
        assert_eq!(CustomThemeColors::decode(Some("bad")), colors);
        assert_eq!(CustomThemeColors::decode(Some("#000000,#111111")), colors);
        assert_eq!(parse_hex_color("12ab9F"), Some(0x12AB9F));
        assert_eq!(parse_hex_color("#12ab9"), None);

        let palette = colors.to_palette();
        assert_eq!(palette.secondary.to_css_hex(), "#EC70A9");
        assert_eq!(palette.secondary_variant.to_css_hex(), "#FFB37A");
        // The brightest stop is the focus ring.
        assert_eq!(palette.focus_ring.to_css_hex(), "#FFB37A");
        assert_eq!(palette.native_accent_hex, "#FFB37A");
        assert_eq!(palette.on_secondary, Rgba::BLACK);
        // Surfaces are the dark bases tinted slightly towards the accent.
        assert!(palette.background.r >= 0x0C && palette.background.r < 0x20);
        let solid = CustomThemeColors {
            first: 0x3185F5,
            second: 0x3185F5,
            third: 0x3185F5,
        };
        assert!(solid.is_solid());
        assert_eq!(solid.to_palette().accent_gradient.len(), 1);
        let solid_vars = solid.to_palette().css_variables(false);
        assert_eq!(
            solid_vars
                .iter()
                .find(|(key, _)| *key == "--nuvio-focus-ring-gradient")
                .map(|(_, value)| value.as_str()),
            Some("none")
        );
    }

    #[test]
    fn oklab_lerp_endpoints_are_identity() {
        let a = Rgba::from_argb(0xFF242424);
        let b = Rgba::from_argb(0xFFEC70A9);
        assert_eq!(a.lerp(b, 0.0), a);
        assert_eq!(a.lerp(b, 1.0), b);
        assert!((Rgba::WHITE.luminance() - 1.0).abs() < 1e-4);
        assert!(Rgba::BLACK.luminance().abs() < 1e-6);
    }
}
