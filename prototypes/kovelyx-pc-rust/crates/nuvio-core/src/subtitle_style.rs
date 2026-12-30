//! The shared subtitle style of the player settings (`SubtitleStyleState`, `SubtitleAppearance`,
//! `PlayerSettingsRepository.setSubtitleStyle` / `setAssSubtitleStyle` and their storage in
//! `PlayerSettingsStorage`): the plain style lives in the `subtitle_*` keys, the ASS/SSA style in
//! `subtitle_ass_style`, and both sync in the `player_settings` blob section.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// `subtitleTextColorKey` & co. (`PlayerSettingsStorage.desktop.kt:56-65`).
pub const TEXT_COLOR_KEY: &str = "subtitle_text_color";
pub const APPEARANCE_KEY: &str = "subtitle_appearance";
pub const ASS_STYLE_KEY: &str = "subtitle_ass_style";
pub const BACKGROUND_COLOR_KEY: &str = "subtitle_background_color";
pub const OUTLINE_COLOR_KEY: &str = "subtitle_outline_color";
pub const OUTLINE_ENABLED_KEY: &str = "subtitle_outline_enabled";
pub const OUTLINE_WIDTH_KEY: &str = "subtitle_outline_width";
pub const BOLD_KEY: &str = "subtitle_bold";
pub const FONT_SIZE_SP_KEY: &str = "subtitle_font_size_sp";
pub const BOTTOM_OFFSET_KEY: &str = "subtitle_bottom_offset";

/// Every key of the shared style, plain and ASS.
pub const KEYS: [&str; 10] = [
    TEXT_COLOR_KEY,
    APPEARANCE_KEY,
    ASS_STYLE_KEY,
    BACKGROUND_COLOR_KEY,
    OUTLINE_COLOR_KEY,
    OUTLINE_ENABLED_KEY,
    OUTLINE_WIDTH_KEY,
    BOLD_KEY,
    FONT_SIZE_SP_KEY,
    BOTTOM_OFFSET_KEY,
];

/// `SUBTITLE_OUTLINE_WIDTH_DEFAULT` and `subtitleOutlineWidthRange` (`SubtitleAudioModels.kt:124-125`).
pub const OUTLINE_WIDTH_DEFAULT: i32 = 2;
pub const OUTLINE_WIDTH_MIN: i32 = 1;
pub const OUTLINE_WIDTH_MAX: i32 = 5;
/// `subtitleFontSizeRangeSp` on desktop (`SubtitleAudioModels.kt:127-128`).
pub const FONT_SIZE_MIN_SP: i32 = 6;
pub const FONT_SIZE_MAX_SP: i32 = 40;
/// `bottomOffset.coerceIn(0, 200)`.
pub const BOTTOM_OFFSET_MAX: i32 = 200;
/// `BuiltInSubtitleFonts`.
pub const BUILT_IN_FONTS: [&str; 4] = ["default", "sans", "serif", "mono"];

/// `SubtitleColorSwatches` as storage hex strings (`SubtitleAudioModels.kt:160-171`).
pub const COLOR_SWATCHES: [&str; 10] = [
    "#FFFFFFFF",
    "#FFFFD700",
    "#FF00E5FF",
    "#FFFF5C5C",
    "#FF00FF88",
    "#FF9B59B6",
    "#FFF97316",
    "#FF22C55E",
    "#FF3B82F6",
    "#FF000000",
];

/// `SubtitleAppearance`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SubtitleStyleAppearance {
    pub font_id: String,
    pub background_radius: i32,
    pub shadow_enabled: bool,
    pub shadow_opacity: i32,
    pub shadow_size: i32,
    pub customize_ass: bool,
}

impl Default for SubtitleStyleAppearance {
    fn default() -> Self {
        Self {
            font_id: "default".into(),
            background_radius: 0,
            shadow_enabled: false,
            shadow_opacity: 75,
            shadow_size: 2,
            customize_ass: false,
        }
    }
}

/// `fontId.matches(Regex("custom-[a-f0-9-]{36}"))`.
fn is_custom_font_id(id: &str) -> bool {
    id.strip_prefix("custom-").is_some_and(|rest| {
        rest.len() == 36
            && rest
                .bytes()
                .all(|byte| byte == b'-' || byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    })
}

impl SubtitleStyleAppearance {
    /// `SubtitleAppearance.normalized`.
    pub fn normalized(&self) -> Self {
        Self {
            font_id: if BUILT_IN_FONTS.contains(&self.font_id.as_str()) || is_custom_font_id(&self.font_id) {
                self.font_id.clone()
            } else {
                "default".into()
            },
            background_radius: self.background_radius.clamp(0, 24),
            shadow_enabled: self.shadow_enabled,
            shadow_opacity: self.shadow_opacity.clamp(0, 100),
            shadow_size: self.shadow_size.clamp(1, 8),
            customize_ass: self.customize_ass,
        }
    }

    /// `SubtitleAppearance.encode`: kotlinx JSON without defaults, in declaration order.
    pub fn encode(&self) -> String {
        self.normalized().to_json()
    }

    /// The encoded object (`encodeDefaults = false`): only the fields that differ from the defaults.
    fn to_json(&self) -> String {
        let defaults = Self::default();
        let mut fields = Vec::new();
        if self.font_id != defaults.font_id {
            fields.push(("fontId", json!(self.font_id)));
        }
        if self.background_radius != defaults.background_radius {
            fields.push(("backgroundRadius", json!(self.background_radius)));
        }
        if self.shadow_enabled != defaults.shadow_enabled {
            fields.push(("shadowEnabled", json!(self.shadow_enabled)));
        }
        if self.shadow_opacity != defaults.shadow_opacity {
            fields.push(("shadowOpacity", json!(self.shadow_opacity)));
        }
        if self.shadow_size != defaults.shadow_size {
            fields.push(("shadowSize", json!(self.shadow_size)));
        }
        if self.customize_ass != defaults.customize_ass {
            fields.push(("customizeAss", json!(self.customize_ass)));
        }
        ordered_object(&fields)
    }

    /// `decodeSubtitleAppearance`: a malformed value is the default appearance.
    pub fn decode(value: Option<&str>) -> Self {
        value
            .and_then(|raw| serde_json::from_str::<Self>(raw).ok())
            .map(|appearance| appearance.normalized())
            .unwrap_or_default()
    }
}

/// The text of a JSON object that keeps `fields` in order (kotlinx writes declaration order).
fn ordered_object(fields: &[(&str, Value)]) -> String {
    format!(
        "{{{}}}",
        fields
            .iter()
            .map(|(key, value)| format!("{}:{value}", Value::String((*key).to_owned())))
            .collect::<Vec<_>>()
            .join(",")
    )
}

/// `SubtitleStyleState` without the three subtitle flags (`stripSdh`, `useForcedSubtitles`,
/// `showOnlyPreferredLanguages`), which the port keeps with the language rows. Colors are
/// `toStorageHexString` values (`#AARRGGBB`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SubtitleStyleState {
    pub text_color: String,
    pub background_color: String,
    pub outline_color: String,
    pub outline_enabled: bool,
    pub outline_width: i32,
    pub bold: bool,
    pub font_size_sp: i32,
    pub bottom_offset: i32,
    pub appearance: SubtitleStyleAppearance,
}

impl Default for SubtitleStyleState {
    /// `SubtitleStyleState.DEFAULT`.
    fn default() -> Self {
        Self {
            text_color: "#FFFFFFFF".into(),
            background_color: "#00000000".into(),
            outline_color: "#FF000000".into(),
            outline_enabled: true,
            outline_width: OUTLINE_WIDTH_DEFAULT,
            bold: false,
            font_size_sp: 18,
            bottom_offset: 20,
            appearance: SubtitleStyleAppearance::default(),
        }
    }
}

/// `subtitleColorFromStorage(value)?.toStorageHexString()`: `#AARRGGBB` (6 digits get `FF`).
pub fn color_from_storage(value: Option<&str>) -> Option<String> {
    let normalized = value?.trim();
    let normalized = normalized.strip_prefix('#').unwrap_or(normalized);
    if normalized.len() != 6 && normalized.len() != 8 {
        return None;
    }
    let argb = if normalized.len() == 6 {
        format!("FF{normalized}")
    } else {
        normalized.to_owned()
    };
    u32::from_str_radix(&argb, 16).ok()?;
    Some(format!("#{}", argb.to_ascii_uppercase()))
}

/// The alpha byte of a `#AARRGGBB` color (`Color.alpha * 255`).
pub fn color_alpha(color: &str) -> u8 {
    color
        .get(1..3)
        .and_then(|alpha| u8::from_str_radix(alpha, 16).ok())
        .unwrap_or(0xFF)
}

/// `color.copy(alpha = percent / 100f)` for a `#AARRGGBB` color.
pub fn with_alpha_percent(color: &str, percent: i32) -> String {
    let alpha = (percent.clamp(0, 100) * 255 + 50) / 100;
    format!("#{alpha:02X}{}", color.get(3..).unwrap_or("000000"))
}

/// `StoredAssSubtitleStyle`: every field optional.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredAssStyle {
    text_color: Option<String>,
    background_color: Option<String>,
    outline_color: Option<String>,
    outline_enabled: Option<bool>,
    outline_width: Option<i32>,
    bold: Option<bool>,
    font_size_sp: Option<i32>,
    bottom_offset: Option<i32>,
    appearance: Option<SubtitleStyleAppearance>,
}

impl SubtitleStyleState {
    /// The normalization of `setSubtitleStyle` / `setAssSubtitleStyle`; an unreadable color
    /// keeps the default one.
    pub fn normalized(&self) -> Self {
        let defaults = Self::default();
        Self {
            text_color: color_from_storage(Some(&self.text_color)).unwrap_or(defaults.text_color),
            background_color: color_from_storage(Some(&self.background_color))
                .unwrap_or(defaults.background_color),
            outline_color: color_from_storage(Some(&self.outline_color)).unwrap_or(defaults.outline_color),
            outline_enabled: self.outline_enabled,
            outline_width: self.outline_width.clamp(OUTLINE_WIDTH_MIN, OUTLINE_WIDTH_MAX),
            bold: self.bold,
            font_size_sp: self.font_size_sp.clamp(FONT_SIZE_MIN_SP, FONT_SIZE_MAX_SP),
            bottom_offset: self.bottom_offset.clamp(0, BOTTOM_OFFSET_MAX),
            appearance: self.appearance.normalized(),
        }
    }

    /// `PlayerSettingsRepository` loading of the plain style (`PlayerSettingsRepository.kt:415-439`).
    pub fn load(get: impl Fn(&str) -> Option<String>) -> Self {
        let defaults = Self::default();
        let boolean = |key: &str| get(key).and_then(|value| value.trim().parse::<bool>().ok());
        let int = |key: &str| get(key).and_then(|value| value.trim().parse::<i32>().ok());
        Self {
            text_color: color_from_storage(get(TEXT_COLOR_KEY).as_deref()).unwrap_or(defaults.text_color),
            background_color: color_from_storage(get(BACKGROUND_COLOR_KEY).as_deref())
                .unwrap_or(defaults.background_color),
            outline_color: color_from_storage(get(OUTLINE_COLOR_KEY).as_deref())
                .unwrap_or(defaults.outline_color),
            outline_enabled: boolean(OUTLINE_ENABLED_KEY).unwrap_or(defaults.outline_enabled),
            outline_width: int(OUTLINE_WIDTH_KEY)
                .unwrap_or(defaults.outline_width)
                .clamp(OUTLINE_WIDTH_MIN, OUTLINE_WIDTH_MAX),
            bold: boolean(BOLD_KEY).unwrap_or(defaults.bold),
            font_size_sp: int(FONT_SIZE_SP_KEY)
                .unwrap_or(defaults.font_size_sp)
                .clamp(FONT_SIZE_MIN_SP, FONT_SIZE_MAX_SP),
            bottom_offset: int(BOTTOM_OFFSET_KEY).unwrap_or(defaults.bottom_offset),
            appearance: SubtitleStyleAppearance::decode(get(APPEARANCE_KEY).as_deref()),
        }
    }

    /// The values `setSubtitleStyle` saves, in its order (the three flags aside).
    pub fn storage_values(&self) -> [(&'static str, String); 9] {
        let style = self.normalized();
        [
            (TEXT_COLOR_KEY, style.text_color.clone()),
            (BACKGROUND_COLOR_KEY, style.background_color.clone()),
            (APPEARANCE_KEY, style.appearance.encode()),
            (OUTLINE_COLOR_KEY, style.outline_color.clone()),
            (OUTLINE_ENABLED_KEY, style.outline_enabled.to_string()),
            (OUTLINE_WIDTH_KEY, style.outline_width.to_string()),
            (BOLD_KEY, style.bold.to_string()),
            (FONT_SIZE_SP_KEY, style.font_size_sp.to_string()),
            (BOTTOM_OFFSET_KEY, style.bottom_offset.to_string()),
        ]
    }

    /// `decodeAssSubtitleStyle`.
    pub fn decode_ass(value: Option<&str>) -> Self {
        let defaults = Self::default();
        let Some(stored) = value.and_then(|raw| serde_json::from_str::<StoredAssStyle>(raw).ok()) else {
            return defaults;
        };
        Self {
            text_color: color_from_storage(stored.text_color.as_deref()).unwrap_or(defaults.text_color),
            background_color: color_from_storage(stored.background_color.as_deref())
                .unwrap_or(defaults.background_color),
            outline_color: color_from_storage(stored.outline_color.as_deref())
                .unwrap_or(defaults.outline_color),
            outline_enabled: stored.outline_enabled.unwrap_or(defaults.outline_enabled),
            outline_width: stored
                .outline_width
                .unwrap_or(defaults.outline_width)
                .clamp(OUTLINE_WIDTH_MIN, OUTLINE_WIDTH_MAX),
            bold: stored.bold.unwrap_or(defaults.bold),
            font_size_sp: stored
                .font_size_sp
                .unwrap_or(defaults.font_size_sp)
                .clamp(FONT_SIZE_MIN_SP, FONT_SIZE_MAX_SP),
            bottom_offset: stored
                .bottom_offset
                .unwrap_or(defaults.bottom_offset)
                .clamp(0, BOTTOM_OFFSET_MAX),
            appearance: stored
                .appearance
                .map(|appearance| appearance.normalized())
                .unwrap_or(defaults.appearance),
        }
    }

    /// `encodeAssStyle` of the normalized style.
    pub fn encode_ass(&self) -> String {
        let style = self.normalized();
        let fields = [
            ("textColor", json!(style.text_color)),
            ("backgroundColor", json!(style.background_color)),
            ("outlineColor", json!(style.outline_color)),
            ("outlineEnabled", json!(style.outline_enabled)),
            ("outlineWidth", json!(style.outline_width)),
            ("bold", json!(style.bold)),
            ("fontSizeSp", json!(style.font_size_sp)),
            ("bottomOffset", json!(style.bottom_offset)),
        ];
        // `appearance` is an object written without its defaults too.
        let head = ordered_object(&fields);
        format!(
            "{},\"appearance\":{}}}",
            &head[..head.len() - 1],
            style.appearance.to_json()
        )
    }

    /// `appendSubtitleStyleJson` (`NativePlayerController.kt:2218-2242`): the HUD `subtitleStyle`.
    pub fn controls_json(&self) -> Value {
        json!({
            "textColor": self.text_color,
            "outlineColor": self.outline_color,
            "backgroundColor": self.background_color,
            "outlineEnabled": self.outline_enabled,
            "bold": self.bold,
            "fontSizeSp": self.font_size_sp,
            "bottomOffset": self.bottom_offset,
            "fontId": self.appearance.font_id,
            "shadowEnabled": self.appearance.shadow_enabled,
            "shadowOpacity": self.appearance.shadow_opacity,
            "shadowSize": self.appearance.shadow_size,
        })
    }
}

/// `NativePlayerController.applySubtitleStyle`: the mpv style and appearance of a style
/// (`toMpvSubtitleShadow`, `toMpvSubtitleFontSize`, `toMpvSubtitlePosition`).
pub fn mpv_style(style: &SubtitleStyleState) -> (crate::SubtitleStyle, crate::SubtitleAppearance) {
    let mut native = crate::SubtitleStyle {
        text_color: style.text_color.clone(),
        background_color: style.background_color.clone(),
        outline_color: style.outline_color.clone(),
        outline_size: if style.outline_enabled {
            f64::from(style.outline_width)
        } else {
            0.0
        },
        bold: style.bold,
        font_size: (f64::from(style.font_size_sp) * 3.0).clamp(18.0, 120.0),
        sub_pos: (100 - style.bottom_offset / 2).clamp(0, 150),
        use_libass: !style.appearance.customize_ass,
        strip_sdh: false,
    };
    let mut appearance = crate::SubtitleAppearance {
        font: match style.appearance.font_id.as_str() {
            "mono" => "monospace",
            "serif" => "serif",
            _ => "sans-serif",
        }
        .into(),
        ..Default::default()
    };
    if style.appearance.shadow_enabled {
        let soft = style.background_color.starts_with("#00");
        let scale = if soft && style.outline_enabled { 0.47 } else { 1.0 };
        let alpha =
            (f64::from(style.appearance.shadow_opacity.clamp(0, 100) * 255 / 100) * scale).round() as u8;
        appearance.shadow_color = format!("#{alpha:02X}000000");
        appearance.shadow_offset = style.appearance.shadow_size.into();
        if soft {
            appearance.shadow_blur = (appearance.shadow_offset * 0.5 + 1.0).clamp(1.5, 4.0);
            if !style.outline_enabled {
                native.outline_color = "#00000000".into();
                native.outline_size = 1.0;
            }
        }
    }
    (native, appearance)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn appearance_encodes_like_kotlinx_without_defaults() {
        assert_eq!(SubtitleStyleAppearance::default().encode(), "{}");
        let appearance = SubtitleStyleAppearance {
            font_id: "serif".into(),
            shadow_enabled: true,
            shadow_size: 12,
            customize_ass: true,
            ..Default::default()
        };
        assert_eq!(
            appearance.encode(),
            r#"{"fontId":"serif","shadowEnabled":true,"shadowSize":8,"customizeAss":true}"#
        );
        assert_eq!(
            SubtitleStyleAppearance::decode(Some(&appearance.encode())),
            appearance.normalized()
        );
        assert_eq!(
            SubtitleStyleAppearance::decode(Some(r#"{"fontId":"../x","backgroundRadius":40,"extra":1}"#)),
            SubtitleStyleAppearance {
                background_radius: 24,
                ..Default::default()
            }
        );
        assert_eq!(
            SubtitleStyleAppearance::decode(Some(r#"{"fontId":null}"#)),
            SubtitleStyleAppearance::default()
        );
        assert!(is_custom_font_id("custom-0f8a1b2c-3d4e-4f50-8a6b-7c8d9e0f1a2b"));
        assert!(!is_custom_font_id("custom-0F8A1B2C-3D4E-4F50-8A6B-7C8D9E0F1A2B"));
    }

    #[test]
    fn plain_style_loads_with_upstream_fallbacks_and_saves_normalized() {
        let stored = HashMap::from([
            (TEXT_COLOR_KEY, "ffd700".to_owned()),
            (BACKGROUND_COLOR_KEY, "#8c000000".to_owned()),
            (OUTLINE_COLOR_KEY, "nope".to_owned()),
            (OUTLINE_WIDTH_KEY, "9".to_owned()),
            (FONT_SIZE_SP_KEY, "2".to_owned()),
            (BOTTOM_OFFSET_KEY, "260".to_owned()),
            (BOLD_KEY, "true".to_owned()),
            (APPEARANCE_KEY, r#"{"shadowEnabled":true}"#.to_owned()),
        ]);
        let style = SubtitleStyleState::load(|key| stored.get(key).cloned());
        assert_eq!(style.text_color, "#FFFFD700");
        assert_eq!(style.background_color, "#8C000000");
        assert_eq!(style.outline_color, "#FF000000");
        assert_eq!(style.outline_width, 5);
        assert_eq!(style.font_size_sp, 6);
        // The bottom offset is clamped when saved, not when loaded.
        assert_eq!(style.bottom_offset, 260);
        assert!(style.bold && style.appearance.shadow_enabled);
        let saved: HashMap<_, _> = style.storage_values().into_iter().collect();
        assert_eq!(saved[BOTTOM_OFFSET_KEY], "200");
        assert_eq!(saved[APPEARANCE_KEY], r#"{"shadowEnabled":true}"#);
        assert_eq!(saved[OUTLINE_ENABLED_KEY], "true");
        assert_eq!(SubtitleStyleState::load(|_| None), SubtitleStyleState::default());
    }

    #[test]
    fn ass_style_round_trips_and_falls_back_per_field() {
        let style = SubtitleStyleState {
            text_color: "#80FFFFFF".into(),
            outline_width: 4,
            font_size_sp: 30,
            appearance: SubtitleStyleAppearance {
                customize_ass: true,
                ..Default::default()
            },
            ..Default::default()
        };
        let encoded = style.encode_ass();
        assert_eq!(
            encoded,
            r##"{"textColor":"#80FFFFFF","backgroundColor":"#00000000","outlineColor":"#FF000000","outlineEnabled":true,"outlineWidth":4,"bold":false,"fontSizeSp":30,"bottomOffset":20,"appearance":{"customizeAss":true}}"##
        );
        assert_eq!(SubtitleStyleState::decode_ass(Some(&encoded)), style);
        let partial = SubtitleStyleState::decode_ass(Some(r#"{"fontSizeSp":99,"bottomOffset":-4}"#));
        assert_eq!(partial.font_size_sp, 40);
        assert_eq!(partial.bottom_offset, 0);
        assert_eq!(partial.text_color, "#FFFFFFFF");
        assert_eq!(
            SubtitleStyleState::decode_ass(Some(r#"{"bold":"yes"}"#)),
            SubtitleStyleState::default()
        );
        assert_eq!(
            SubtitleStyleState::decode_ass(None),
            SubtitleStyleState::default()
        );
    }

    #[test]
    fn colors_and_alpha() {
        assert_eq!(
            color_from_storage(Some(" #00e5ff ")).as_deref(),
            Some("#FF00E5FF")
        );
        assert_eq!(color_from_storage(Some("#GG000000")), None);
        assert_eq!(color_from_storage(Some("#FFF")), None);
        assert_eq!(with_alpha_percent("#FFFFD700", 50), "#80FFD700");
        assert_eq!(color_alpha("#80FFD700"), 0x80);
    }
}
