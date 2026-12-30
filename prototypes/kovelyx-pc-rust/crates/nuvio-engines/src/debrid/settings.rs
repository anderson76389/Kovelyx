//! Port of `DebridSettings.kt`, `DebridSettingsRepository.kt`, the settings part of
//! `DebridProviders` (`DebridProvider.kt`) and the keys of `DebridSettingsStorage.desktop.kt`.
//!
//! The repository writes a key only when its value changes, as upstream does, so the profile
//! settings blob exports the same keys an upstream client would.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::models::{ALL_DEBRID_PROVIDERS, DebridProviderCapability, DebridProviderInfo};

pub const DEBRID_PREPARE_INSTANT_PLAYBACK_DEFAULT_LIMIT: i32 = 2;
pub const DEBRID_PREPARE_INSTANT_PLAYBACK_MAX_LIMIT: i32 = 5;

/// `DebridStreamFormatterDefaults`.
pub mod formatter_defaults {
    /// The default name. "Instant" comes from a debrid service's cache, so built-in Usenet and media
    /// server results (`stream.type` usenet or server) show their service alone; any other result
    /// shows exactly what [`PREVIOUS_NAME_TEMPLATE`] did.
    pub const NAME_TEMPLATE: &str = "{stream.resolution::exists[\"{stream.resolution} \"||\"\"]}{service.shortName::exists[\"{service.shortName}\"||\"Cloud\"]}{stream.type::=usenet::or::stream.type::=server[\"\"||\" Instant\"]}";
    /// The default name before it told built-in Usenet and media server results apart; read as
    /// [`NAME_TEMPLATE`].
    pub const PREVIOUS_NAME_TEMPLATE: &str = "{stream.resolution::exists[\"{stream.resolution} \"||\"\"]}{service.shortName::exists[\"{service.shortName}\"||\"Cloud\"]} Instant";
    pub const DESCRIPTION_TEMPLATE: &str = "";
    /// A preset: the video on the name, then one line for each kind of detail. The arrow leads only
    /// a name with something after it: one with nothing known renders blank and keeps its usual text.
    pub const DETAILED_NAME_TEMPLATE: &str = concat!(
        "{stream.resolution::=2160p::or::stream.resolution::=1440p::or::stream.resolution::=1080p::or::stream.resolution::=720p",
        "::or::stream.quality::exists::or::stream.visualTags::exists::or::stream.tier::exists[\"▶ \"||\"\"]}",
        "{stream.resolution::=2160p[\"4K\"||\"\"]}{stream.resolution::=1440p[\"QHD\"||\"\"]}",
        "{stream.resolution::=1080p[\"FHD\"||\"\"]}{stream.resolution::=720p[\"HD\"||\"\"]}",
        "{stream.quality::exists[\" {stream.quality}\"||\"\"]}{stream.visualTags::exists[\" {stream.visualTags::join(' ')}\"||\"\"]}",
        "{stream.tier::exists[\" {stream.tier}\"||\"\"]}",
    );
    pub const DETAILED_DESCRIPTION_TEMPLATE: &str = concat!(
        "{stream.title::exists[\"🎬 {stream.title}\"||\"\"]}{stream.year::exists[\" ({stream.year})\"||\"\"]}",
        "{stream.seasonEpisode::exists[\" {stream.seasonEpisode::join(' ')}\"||\"\"]}{stream.edition::exists[\" · {stream.edition}\"||\"\"]}",
        "\n",
        "{stream.quality::exists[\"📀 {stream.quality}\"||\"\"]}{stream.encode::exists[\" · {stream.encode}\"||\"\"]}",
        "{stream.network::exists[\" · 📺 {stream.network}\"||\"\"]}",
        "\n",
        "{stream.audioTags::exists[\"🔊 {stream.audioTags::join(' ')}\"||\"\"]}",
        "{stream.audioChannels::exists[\" {stream.audioChannels::join(' ')}\"||\"\"]}",
        "{stream.languageEmojis::exists[\" 🌐 {stream.languageEmojis::join(' ')}\"||\"\"]}",
        "\n",
        "{stream.size::>0[\"📦 {stream.size::bytes}\"||\"\"]}{stream.bitrate::exists[\" · {stream.bitrate}\"||\"\"]}",
        "{stream.age::exists[\" · ⏳ {stream.age}\"||\"\"]}",
        "\n",
        "{service.shortName::exists[\"⚡ {service.shortName}\"||\"\"]}{stream.indexer::exists[\" · 🔎 {stream.indexer}\"||\"\"]}",
        "{stream.releaseGroup::exists[\" · 🏷️ {stream.releaseGroup}\"||\"\"]}",
    );
    pub const LEGACY_NAME_TEMPLATE: &str = "{stream.resolution::=2160p[\"4K \"||\"\"]}{stream.resolution::=1440p[\"QHD \"||\"\"]}{stream.resolution::=1080p[\"FHD \"||\"\"]}{stream.resolution::=720p[\"HD \"||\"\"]}{service.shortName::exists[\"{service.shortName} \"||\"Debrid \"]}{service.cached::istrue[\"Ready\"||\"Not Ready\"]}";
    pub const LEGACY_DESCRIPTION_TEMPLATE: &str = "{stream.title::exists[\"{stream.title::title} \"||\"\"]}{stream.year::exists[\"({stream.year})\"||\"\"]}\n{stream.quality::exists[\"{stream.quality} \"||\"\"]}{stream.visualTags::exists[\"{stream.visualTags::join(' | ')} \"||\"\"]}{stream.encode::exists[\"{stream.encode} \"||\"\"]}\n{stream.audioTags::exists[\"{stream.audioTags::join(' | ')}\"||\"\"]}{stream.audioTags::exists::and::stream.audioChannels::exists[\" | \"||\"\"]}{stream.audioChannels::exists[\"{stream.audioChannels::join(' | ')}\"||\"\"]}\n{stream.size::>0[\"{stream.size::bytes} \"||\"\"]}{stream.releaseGroup::exists[\"{stream.releaseGroup} \"||\"\"]}{stream.indexer::exists[\"{stream.indexer}\"||\"\"]}\n{service.cached::istrue[\"Ready\"||\"Not Ready\"]}{service.shortName::exists[\" ({service.shortName})\"||\"\"]}{stream.filename::exists[\"\n{stream.filename}\"||\"\"]}";
}

// ---- Enums --------------------------------------------------------------------------------

/// Declares an upstream `@Serializable enum` (serialized by its constant name) with its label.
macro_rules! labelled_enum {
    ($(#[$meta:meta])* $name:ident { $($variant:ident = $wire:literal, $label:literal;)+ }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
        pub enum $name {
            $(#[serde(rename = $wire)] $variant,)+
        }

        impl $name {
            pub const ALL: &'static [$name] = &[$($name::$variant,)+];

            pub fn label(self) -> &'static str {
                match self {
                    $($name::$variant => $label,)+
                }
            }

            pub fn name(self) -> &'static str {
                match self {
                    $($name::$variant => $wire,)+
                }
            }
        }
    };
}

labelled_enum!(
    /// `DebridStreamResolution`.
    DebridStreamResolution {
        P2160 = "P2160", "2160p";
        P1440 = "P1440", "1440p";
        P1080 = "P1080", "1080p";
        P720 = "P720", "720p";
        P576 = "P576", "576p";
        P480 = "P480", "480p";
        P360 = "P360", "360p";
        Unknown = "UNKNOWN", "Unknown";
    }
);

impl DebridStreamResolution {
    pub fn value(self) -> i32 {
        match self {
            Self::P2160 => 2160,
            Self::P1440 => 1440,
            Self::P1080 => 1080,
            Self::P720 => 720,
            Self::P576 => 576,
            Self::P480 => 480,
            Self::P360 => 360,
            Self::Unknown => 0,
        }
    }

    pub fn default_order() -> Vec<Self> {
        Self::ALL.to_vec()
    }
}

labelled_enum!(
    /// `DebridStreamQuality`.
    DebridStreamQuality {
        BlurayRemux = "BLURAY_REMUX", "BluRay REMUX";
        Bluray = "BLURAY", "BluRay";
        WebDl = "WEB_DL", "WEB-DL";
        Webrip = "WEBRIP", "WEBRip";
        Hdrip = "HDRIP", "HDRip";
        HdRip = "HD_RIP", "HC HD-Rip";
        Dvdrip = "DVDRIP", "DVDRip";
        Hdtv = "HDTV", "HDTV";
        Cam = "CAM", "CAM";
        Ts = "TS", "TS";
        Tc = "TC", "TC";
        Scr = "SCR", "SCR";
        Unknown = "UNKNOWN", "Unknown";
    }
);

impl DebridStreamQuality {
    pub fn default_order() -> Vec<Self> {
        Self::ALL.to_vec()
    }
}

labelled_enum!(
    /// `DebridStreamVisualTag` (declaration order; `defaultOrder` differs).
    DebridStreamVisualTag {
        HdrDv = "HDR_DV", "HDR+DV";
        DvOnly = "DV_ONLY", "DV Only";
        HdrOnly = "HDR_ONLY", "HDR Only";
        Hdr10Plus = "HDR10_PLUS", "HDR10+";
        Hdr10 = "HDR10", "HDR10";
        Dv = "DV", "DV";
        Hdr = "HDR", "HDR";
        Hlg = "HLG", "HLG";
        TenBit = "TEN_BIT", "10bit";
        ThreeD = "THREE_D", "3D";
        Imax = "IMAX", "IMAX";
        Ai = "AI", "AI";
        Sdr = "SDR", "SDR";
        HOu = "H_OU", "H-OU";
        HSbs = "H_SBS", "H-SBS";
        Unknown = "UNKNOWN", "Unknown";
    }
);

impl DebridStreamVisualTag {
    pub fn default_order() -> Vec<Self> {
        use DebridStreamVisualTag::*;
        vec![
            HdrDv, DvOnly, HdrOnly, Hdr10Plus, Hdr10, Dv, Hdr, Hlg, TenBit, Imax, Sdr, ThreeD, Ai, HOu, HSbs,
            Unknown,
        ]
    }
}

labelled_enum!(
    /// `DebridStreamAudioTag`.
    DebridStreamAudioTag {
        Atmos = "ATMOS", "Atmos";
        DdPlus = "DD_PLUS", "DD+";
        Dd = "DD", "DD";
        DtsX = "DTS_X", "DTS:X";
        DtsHdMa = "DTS_HD_MA", "DTS-HD MA";
        DtsHd = "DTS_HD", "DTS-HD";
        DtsEs = "DTS_ES", "DTS-ES";
        Dts = "DTS", "DTS";
        Truehd = "TRUEHD", "TrueHD";
        Opus = "OPUS", "OPUS";
        Flac = "FLAC", "FLAC";
        Aac = "AAC", "AAC";
        Unknown = "UNKNOWN", "Unknown";
    }
);

impl DebridStreamAudioTag {
    pub fn default_order() -> Vec<Self> {
        Self::ALL.to_vec()
    }
}

labelled_enum!(
    /// `DebridStreamAudioChannel` (declaration order; `defaultOrder` is reversed).
    DebridStreamAudioChannel {
        Ch2_0 = "CH_2_0", "2.0";
        Ch5_1 = "CH_5_1", "5.1";
        Ch6_1 = "CH_6_1", "6.1";
        Ch7_1 = "CH_7_1", "7.1";
        Unknown = "UNKNOWN", "Unknown";
    }
);

impl DebridStreamAudioChannel {
    pub fn default_order() -> Vec<Self> {
        use DebridStreamAudioChannel::*;
        vec![Ch7_1, Ch6_1, Ch5_1, Ch2_0, Unknown]
    }
}

labelled_enum!(
    /// `DebridStreamEncode`.
    DebridStreamEncode {
        Av1 = "AV1", "AV1";
        Hevc = "HEVC", "HEVC";
        Avc = "AVC", "AVC";
        Xvid = "XVID", "XviD";
        Divx = "DIVX", "DivX";
        Unknown = "UNKNOWN", "Unknown";
    }
);

impl DebridStreamEncode {
    pub fn default_order() -> Vec<Self> {
        Self::ALL.to_vec()
    }
}

labelled_enum!(
    /// `DebridStreamLanguage` (`label`; `code` below).
    DebridStreamLanguage {
        En = "EN", "English";
        Hi = "HI", "Hindi";
        It = "IT", "Italian";
        Es = "ES", "Spanish";
        Fr = "FR", "French";
        De = "DE", "German";
        Pt = "PT", "Portuguese";
        Pl = "PL", "Polish";
        Cs = "CS", "Czech";
        La = "LA", "Latino";
        Ja = "JA", "Japanese";
        Ko = "KO", "Korean";
        Zh = "ZH", "Chinese";
        Multi = "MULTI", "Multi";
        Unknown = "UNKNOWN", "Unknown";
    }
);

impl DebridStreamLanguage {
    pub fn code(self) -> &'static str {
        match self {
            Self::Multi => "multi",
            Self::Unknown => "unknown",
            Self::En => "en",
            Self::Hi => "hi",
            Self::It => "it",
            Self::Es => "es",
            Self::Fr => "fr",
            Self::De => "de",
            Self::Pt => "pt",
            Self::Pl => "pl",
            Self::Cs => "cs",
            Self::La => "la",
            Self::Ja => "ja",
            Self::Ko => "ko",
            Self::Zh => "zh",
        }
    }
}

labelled_enum!(
    /// `DebridStreamSortKey`.
    DebridStreamSortKey {
        Resolution = "RESOLUTION", "Resolution";
        Quality = "QUALITY", "Quality";
        VisualTag = "VISUAL_TAG", "Visual tag";
        AudioTag = "AUDIO_TAG", "Audio";
        AudioChannel = "AUDIO_CHANNEL", "Audio channel";
        Encode = "ENCODE", "Encode";
        Size = "SIZE", "Size";
        Language = "LANGUAGE", "Language";
        ReleaseGroup = "RELEASE_GROUP", "Release group";
    }
);

/// `DebridStreamSortDirection`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DebridStreamSortDirection {
    #[serde(rename = "ASC")]
    Asc,
    #[serde(rename = "DESC")]
    Desc,
}

/// `DebridStreamSortCriterion`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DebridStreamSortCriterion {
    #[serde(default = "default_sort_key", skip_serializing_if = "is_default_sort_key")]
    pub key: DebridStreamSortKey,
    #[serde(
        default = "default_sort_direction",
        skip_serializing_if = "is_default_sort_direction"
    )]
    pub direction: DebridStreamSortDirection,
}

fn default_sort_key() -> DebridStreamSortKey {
    DebridStreamSortKey::Resolution
}
fn is_default_sort_key(value: &DebridStreamSortKey) -> bool {
    *value == DebridStreamSortKey::Resolution
}
fn default_sort_direction() -> DebridStreamSortDirection {
    DebridStreamSortDirection::Desc
}
fn is_default_sort_direction(value: &DebridStreamSortDirection) -> bool {
    *value == DebridStreamSortDirection::Desc
}

impl DebridStreamSortCriterion {
    pub const fn new(key: DebridStreamSortKey, direction: DebridStreamSortDirection) -> Self {
        Self { key, direction }
    }

    /// `DebridStreamSortCriterion.defaultOrder`.
    pub fn default_order() -> Vec<Self> {
        use DebridStreamSortDirection::Desc;
        use DebridStreamSortKey::*;
        [
            Resolution,
            Quality,
            VisualTag,
            AudioTag,
            AudioChannel,
            Encode,
            Size,
        ]
        .into_iter()
        .map(|key| Self::new(key, Desc))
        .collect()
    }
}

/// `DebridStreamSortMode` (legacy storage).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum DebridStreamSortMode {
    Default,
    QualityDesc,
    SizeDesc,
    SizeAsc,
}

/// `DebridStreamMinimumQuality` (legacy storage).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DebridStreamMinimumQuality {
    #[serde(rename = "ANY")]
    Any,
    #[serde(rename = "P720")]
    P720,
    #[serde(rename = "P1080")]
    P1080,
    #[serde(rename = "P2160")]
    P2160,
}

impl DebridStreamMinimumQuality {
    pub fn min_resolution(self) -> i32 {
        match self {
            Self::Any => 0,
            Self::P720 => 720,
            Self::P1080 => 1080,
            Self::P2160 => 2160,
        }
    }
}

/// `DebridStreamFeatureFilter` (legacy storage).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum DebridStreamFeatureFilter {
    Any,
    Exclude,
    Only,
}

/// `DebridStreamCodecFilter` (legacy storage).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DebridStreamCodecFilter {
    #[serde(rename = "ANY")]
    Any,
    #[serde(rename = "H264")]
    H264,
    #[serde(rename = "HEVC")]
    Hevc,
    #[serde(rename = "AV1")]
    Av1,
}

/// `enumValueOf<T>(value.orEmpty())` with a default.
fn enum_value_or_default<T: for<'de> Deserialize<'de>>(value: Option<&str>, default: T) -> T {
    serde_json::from_value(serde_json::Value::String(value.unwrap_or_default().to_string()))
        .unwrap_or(default)
}

fn enum_name<T: Serialize>(value: T) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|value| value.as_str().map(str::to_string))
        .unwrap_or_default()
}

// ---- Stream preferences ---------------------------------------------------------------------

/// `DebridStreamPreferences`. Serialized like kotlinx.serialization's default `Json`: fields equal
/// to their default are left out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DebridStreamPreferences {
    #[serde(skip_serializing_if = "is_zero")]
    pub max_results: i32,
    #[serde(skip_serializing_if = "is_zero")]
    pub max_per_resolution: i32,
    #[serde(skip_serializing_if = "is_zero")]
    pub max_per_quality: i32,
    #[serde(skip_serializing_if = "is_zero")]
    pub size_min_gb: i32,
    #[serde(skip_serializing_if = "is_zero")]
    pub size_max_gb: i32,
    #[serde(skip_serializing_if = "is_default_resolutions")]
    pub preferred_resolutions: Vec<DebridStreamResolution>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub required_resolutions: Vec<DebridStreamResolution>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub excluded_resolutions: Vec<DebridStreamResolution>,
    #[serde(skip_serializing_if = "is_default_qualities")]
    pub preferred_qualities: Vec<DebridStreamQuality>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub required_qualities: Vec<DebridStreamQuality>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub excluded_qualities: Vec<DebridStreamQuality>,
    #[serde(skip_serializing_if = "is_default_visual_tags")]
    pub preferred_visual_tags: Vec<DebridStreamVisualTag>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub required_visual_tags: Vec<DebridStreamVisualTag>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub excluded_visual_tags: Vec<DebridStreamVisualTag>,
    #[serde(skip_serializing_if = "is_default_audio_tags")]
    pub preferred_audio_tags: Vec<DebridStreamAudioTag>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub required_audio_tags: Vec<DebridStreamAudioTag>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub excluded_audio_tags: Vec<DebridStreamAudioTag>,
    #[serde(skip_serializing_if = "is_default_audio_channels")]
    pub preferred_audio_channels: Vec<DebridStreamAudioChannel>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub required_audio_channels: Vec<DebridStreamAudioChannel>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub excluded_audio_channels: Vec<DebridStreamAudioChannel>,
    #[serde(skip_serializing_if = "is_default_encodes")]
    pub preferred_encodes: Vec<DebridStreamEncode>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub required_encodes: Vec<DebridStreamEncode>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub excluded_encodes: Vec<DebridStreamEncode>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub preferred_languages: Vec<DebridStreamLanguage>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub required_languages: Vec<DebridStreamLanguage>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub excluded_languages: Vec<DebridStreamLanguage>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub required_release_groups: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub excluded_release_groups: Vec<String>,
    /// `DebridStreamSortCriterion.originalOrder` (empty) by default.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub sort_criteria: Vec<DebridStreamSortCriterion>,
}

fn is_zero(value: &i32) -> bool {
    *value == 0
}
fn is_default_resolutions(value: &[DebridStreamResolution]) -> bool {
    value == DebridStreamResolution::default_order().as_slice()
}
fn is_default_qualities(value: &[DebridStreamQuality]) -> bool {
    value == DebridStreamQuality::default_order().as_slice()
}
fn is_default_visual_tags(value: &[DebridStreamVisualTag]) -> bool {
    value == DebridStreamVisualTag::default_order().as_slice()
}
fn is_default_audio_tags(value: &[DebridStreamAudioTag]) -> bool {
    value == DebridStreamAudioTag::default_order().as_slice()
}
fn is_default_audio_channels(value: &[DebridStreamAudioChannel]) -> bool {
    value == DebridStreamAudioChannel::default_order().as_slice()
}
fn is_default_encodes(value: &[DebridStreamEncode]) -> bool {
    value == DebridStreamEncode::default_order().as_slice()
}

impl Default for DebridStreamPreferences {
    fn default() -> Self {
        Self {
            max_results: 0,
            max_per_resolution: 0,
            max_per_quality: 0,
            size_min_gb: 0,
            size_max_gb: 0,
            preferred_resolutions: DebridStreamResolution::default_order(),
            required_resolutions: Vec::new(),
            excluded_resolutions: Vec::new(),
            preferred_qualities: DebridStreamQuality::default_order(),
            required_qualities: Vec::new(),
            excluded_qualities: Vec::new(),
            preferred_visual_tags: DebridStreamVisualTag::default_order(),
            required_visual_tags: Vec::new(),
            excluded_visual_tags: Vec::new(),
            preferred_audio_tags: DebridStreamAudioTag::default_order(),
            required_audio_tags: Vec::new(),
            excluded_audio_tags: Vec::new(),
            preferred_audio_channels: DebridStreamAudioChannel::default_order(),
            required_audio_channels: Vec::new(),
            excluded_audio_channels: Vec::new(),
            preferred_encodes: DebridStreamEncode::default_order(),
            required_encodes: Vec::new(),
            excluded_encodes: Vec::new(),
            preferred_languages: Vec::new(),
            required_languages: Vec::new(),
            excluded_languages: Vec::new(),
            required_release_groups: Vec::new(),
            excluded_release_groups: Vec::new(),
            sort_criteria: Vec::new(),
        }
    }
}

impl DebridStreamPreferences {
    /// Every field, defaults included, for the settings screen (the stored JSON leaves defaults
    /// out like kotlinx.serialization does).
    pub fn to_full_json(&self) -> serde_json::Value {
        let mut map = serde_json::Map::new();
        map.insert(
            "maxResults".into(),
            serde_json::to_value(self.max_results).unwrap_or_default(),
        );
        map.insert(
            "maxPerResolution".into(),
            serde_json::to_value(self.max_per_resolution).unwrap_or_default(),
        );
        map.insert(
            "maxPerQuality".into(),
            serde_json::to_value(self.max_per_quality).unwrap_or_default(),
        );
        map.insert(
            "sizeMinGb".into(),
            serde_json::to_value(self.size_min_gb).unwrap_or_default(),
        );
        map.insert(
            "sizeMaxGb".into(),
            serde_json::to_value(self.size_max_gb).unwrap_or_default(),
        );
        map.insert(
            "preferredResolutions".into(),
            serde_json::to_value(self.preferred_resolutions.clone()).unwrap_or_default(),
        );
        map.insert(
            "requiredResolutions".into(),
            serde_json::to_value(self.required_resolutions.clone()).unwrap_or_default(),
        );
        map.insert(
            "excludedResolutions".into(),
            serde_json::to_value(self.excluded_resolutions.clone()).unwrap_or_default(),
        );
        map.insert(
            "preferredQualities".into(),
            serde_json::to_value(self.preferred_qualities.clone()).unwrap_or_default(),
        );
        map.insert(
            "requiredQualities".into(),
            serde_json::to_value(self.required_qualities.clone()).unwrap_or_default(),
        );
        map.insert(
            "excludedQualities".into(),
            serde_json::to_value(self.excluded_qualities.clone()).unwrap_or_default(),
        );
        map.insert(
            "preferredVisualTags".into(),
            serde_json::to_value(self.preferred_visual_tags.clone()).unwrap_or_default(),
        );
        map.insert(
            "requiredVisualTags".into(),
            serde_json::to_value(self.required_visual_tags.clone()).unwrap_or_default(),
        );
        map.insert(
            "excludedVisualTags".into(),
            serde_json::to_value(self.excluded_visual_tags.clone()).unwrap_or_default(),
        );
        map.insert(
            "preferredAudioTags".into(),
            serde_json::to_value(self.preferred_audio_tags.clone()).unwrap_or_default(),
        );
        map.insert(
            "requiredAudioTags".into(),
            serde_json::to_value(self.required_audio_tags.clone()).unwrap_or_default(),
        );
        map.insert(
            "excludedAudioTags".into(),
            serde_json::to_value(self.excluded_audio_tags.clone()).unwrap_or_default(),
        );
        map.insert(
            "preferredAudioChannels".into(),
            serde_json::to_value(self.preferred_audio_channels.clone()).unwrap_or_default(),
        );
        map.insert(
            "requiredAudioChannels".into(),
            serde_json::to_value(self.required_audio_channels.clone()).unwrap_or_default(),
        );
        map.insert(
            "excludedAudioChannels".into(),
            serde_json::to_value(self.excluded_audio_channels.clone()).unwrap_or_default(),
        );
        map.insert(
            "preferredEncodes".into(),
            serde_json::to_value(self.preferred_encodes.clone()).unwrap_or_default(),
        );
        map.insert(
            "requiredEncodes".into(),
            serde_json::to_value(self.required_encodes.clone()).unwrap_or_default(),
        );
        map.insert(
            "excludedEncodes".into(),
            serde_json::to_value(self.excluded_encodes.clone()).unwrap_or_default(),
        );
        map.insert(
            "preferredLanguages".into(),
            serde_json::to_value(self.preferred_languages.clone()).unwrap_or_default(),
        );
        map.insert(
            "requiredLanguages".into(),
            serde_json::to_value(self.required_languages.clone()).unwrap_or_default(),
        );
        map.insert(
            "excludedLanguages".into(),
            serde_json::to_value(self.excluded_languages.clone()).unwrap_or_default(),
        );
        map.insert(
            "requiredReleaseGroups".into(),
            serde_json::to_value(self.required_release_groups.clone()).unwrap_or_default(),
        );
        map.insert(
            "excludedReleaseGroups".into(),
            serde_json::to_value(self.excluded_release_groups.clone()).unwrap_or_default(),
        );
        map.insert(
            "sortCriteria".into(),
            serde_json::to_value(self.sort_criteria.clone()).unwrap_or_default(),
        );
        serde_json::Value::Object(map)
    }
}

/// `normalizeDebridInstantPlaybackPreparationLimit`.
pub fn normalize_instant_playback_preparation_limit(value: i32) -> i32 {
    value.clamp(0, DEBRID_PREPARE_INSTANT_PLAYBACK_MAX_LIMIT)
}

/// `normalizeDebridStreamMaxResults`.
pub fn normalize_stream_max_results(value: i32) -> i32 {
    if value <= 0 { 0 } else { value.clamp(1, 100) }
}

fn clean_groups(groups: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for group in groups
        .iter()
        .map(|group| group.trim())
        .filter(|group| !group.is_empty())
    {
        if !out.iter().any(|existing| existing == group) {
            out.push(group.to_string());
        }
    }
    out
}

fn without<T: PartialEq + Copy>(values: &[T], removed: &[T]) -> Vec<T> {
    values
        .iter()
        .copied()
        .filter(|value| !removed.contains(value))
        .collect()
}

fn distinct_plus<T: PartialEq + Copy>(values: &[T], added: &[T]) -> Vec<T> {
    let mut out: Vec<T> = Vec::new();
    for value in values.iter().chain(added) {
        if !out.contains(value) {
            out.push(*value);
        }
    }
    out
}

const DOLBY_VISION_TAGS: [DebridStreamVisualTag; 3] = [
    DebridStreamVisualTag::Dv,
    DebridStreamVisualTag::DvOnly,
    DebridStreamVisualTag::HdrDv,
];

const HDR_TAGS: [DebridStreamVisualTag; 6] = [
    DebridStreamVisualTag::Hdr,
    DebridStreamVisualTag::Hdr10,
    DebridStreamVisualTag::Hdr10Plus,
    DebridStreamVisualTag::Hlg,
    DebridStreamVisualTag::HdrOnly,
    DebridStreamVisualTag::HdrDv,
];

impl DebridStreamPreferences {
    /// `DebridStreamPreferences.normalized()`.
    pub fn normalized(&self) -> Self {
        fn or_default<T: Clone>(values: &[T], default: Vec<T>) -> Vec<T> {
            if values.is_empty() {
                default
            } else {
                values.to_vec()
            }
        }
        Self {
            max_results: normalize_stream_max_results(self.max_results),
            max_per_resolution: self.max_per_resolution.clamp(0, 100),
            max_per_quality: self.max_per_quality.clamp(0, 100),
            size_min_gb: self.size_min_gb.clamp(0, 100),
            size_max_gb: self.size_max_gb.clamp(0, 100),
            preferred_resolutions: or_default(
                &self.preferred_resolutions,
                DebridStreamResolution::default_order(),
            ),
            preferred_qualities: or_default(&self.preferred_qualities, DebridStreamQuality::default_order()),
            preferred_visual_tags: or_default(
                &self.preferred_visual_tags,
                DebridStreamVisualTag::default_order(),
            ),
            preferred_audio_tags: or_default(
                &self.preferred_audio_tags,
                DebridStreamAudioTag::default_order(),
            ),
            preferred_audio_channels: or_default(
                &self.preferred_audio_channels,
                DebridStreamAudioChannel::default_order(),
            ),
            preferred_encodes: or_default(&self.preferred_encodes, DebridStreamEncode::default_order()),
            required_release_groups: clean_groups(&self.required_release_groups),
            excluded_release_groups: clean_groups(&self.excluded_release_groups),
            ..self.clone()
        }
    }

    fn apply_visual_filter(&self, filter: DebridStreamFeatureFilter, tags: &[DebridStreamVisualTag]) -> Self {
        let (required, excluded) = match filter {
            DebridStreamFeatureFilter::Any => (
                without(&self.required_visual_tags, tags),
                without(&self.excluded_visual_tags, tags),
            ),
            DebridStreamFeatureFilter::Exclude => (
                without(&self.required_visual_tags, tags),
                distinct_plus(&self.excluded_visual_tags, tags),
            ),
            DebridStreamFeatureFilter::Only => (
                distinct_plus(&self.required_visual_tags, tags),
                without(&self.excluded_visual_tags, tags),
            ),
        };
        Self {
            required_visual_tags: required,
            excluded_visual_tags: excluded,
            ..self.clone()
        }
    }

    /// `applyDolbyVisionFilter`.
    pub fn apply_dolby_vision_filter(&self, filter: DebridStreamFeatureFilter) -> Self {
        self.apply_visual_filter(filter, &DOLBY_VISION_TAGS)
    }

    /// `applyHdrFilter`.
    pub fn apply_hdr_filter(&self, filter: DebridStreamFeatureFilter) -> Self {
        self.apply_visual_filter(filter, &HDR_TAGS)
    }

    /// `applyCodecFilter`.
    pub fn apply_codec_filter(&self, filter: DebridStreamCodecFilter) -> Self {
        Self {
            required_encodes: match filter {
                DebridStreamCodecFilter::Any => Vec::new(),
                DebridStreamCodecFilter::H264 => vec![DebridStreamEncode::Avc],
                DebridStreamCodecFilter::Hevc => vec![DebridStreamEncode::Hevc],
                DebridStreamCodecFilter::Av1 => vec![DebridStreamEncode::Av1],
            },
            ..self.clone()
        }
    }
}

/// `resolutionsForMinimumQuality`.
pub fn resolutions_for_minimum_quality(quality: DebridStreamMinimumQuality) -> Vec<DebridStreamResolution> {
    DebridStreamResolution::default_order()
        .into_iter()
        .filter(|resolution| {
            resolution.value() >= quality.min_resolution() && *resolution != DebridStreamResolution::Unknown
        })
        .collect()
}

/// `sortCriteriaForLegacyMode`.
pub fn sort_criteria_for_legacy_mode(mode: DebridStreamSortMode) -> Vec<DebridStreamSortCriterion> {
    use DebridStreamSortDirection::{Asc, Desc};
    use DebridStreamSortKey::{Quality, Resolution, Size};
    match mode {
        DebridStreamSortMode::Default => Vec::new(),
        DebridStreamSortMode::QualityDesc => vec![
            DebridStreamSortCriterion::new(Resolution, Desc),
            DebridStreamSortCriterion::new(Quality, Desc),
            DebridStreamSortCriterion::new(Size, Desc),
        ],
        DebridStreamSortMode::SizeDesc => vec![DebridStreamSortCriterion::new(Size, Desc)],
        DebridStreamSortMode::SizeAsc => vec![DebridStreamSortCriterion::new(Size, Asc)],
    }
}

/// `legacyModeForSortCriteria`.
pub fn legacy_mode_for_sort_criteria(criteria: &[DebridStreamSortCriterion]) -> DebridStreamSortMode {
    if criteria.is_empty() {
        return DebridStreamSortMode::Default;
    }
    if criteria == DebridStreamSortCriterion::default_order().as_slice() {
        return DebridStreamSortMode::QualityDesc;
    }
    for mode in [
        DebridStreamSortMode::QualityDesc,
        DebridStreamSortMode::SizeDesc,
        DebridStreamSortMode::SizeAsc,
    ] {
        if criteria == sort_criteria_for_legacy_mode(mode).as_slice() {
            return mode;
        }
    }
    DebridStreamSortMode::Default
}

/// `legacyStreamPreferences`.
pub fn legacy_stream_preferences(
    max_results: i32,
    sort_mode: DebridStreamSortMode,
    minimum_quality: DebridStreamMinimumQuality,
    dolby_vision_filter: DebridStreamFeatureFilter,
    hdr_filter: DebridStreamFeatureFilter,
    codec_filter: DebridStreamCodecFilter,
) -> DebridStreamPreferences {
    DebridStreamPreferences {
        max_results: normalize_stream_max_results(max_results),
        sort_criteria: sort_criteria_for_legacy_mode(sort_mode),
        required_resolutions: resolutions_for_minimum_quality(minimum_quality),
        ..DebridStreamPreferences::default()
    }
    .apply_dolby_vision_filter(dolby_vision_filter)
    .apply_hdr_filter(hdr_filter)
    .apply_codec_filter(codec_filter)
    .normalized()
}

// ---- Providers (settings side of `DebridProviders`) -----------------------------------------

/// `DebridProviders.byId`: the registered provider whose id matches, ignoring case.
pub fn provider_by_id(id: &str) -> Option<&'static DebridProviderInfo> {
    let normalized = id.trim();
    if normalized.is_empty() {
        return None;
    }
    ALL_DEBRID_PROVIDERS
        .iter()
        .find(|provider| provider.id.eq_ignore_ascii_case(normalized))
}

/// `DebridProviders.visible()`.
pub fn visible_providers() -> Vec<&'static DebridProviderInfo> {
    ALL_DEBRID_PROVIDERS
        .iter()
        .filter(|provider| provider.visible_in_ui)
        .collect()
}

/// `toFallbackDisplayName`.
fn fallback_display_name(id: Option<&str>) -> String {
    let Some(value) = id.map(str::trim).filter(|value| !value.is_empty()) else {
        return "Debrid".into();
    };
    let joined = value
        .replace(['-', '_'], " ")
        .split(' ')
        .filter(|part| !part.trim().is_empty())
        .map(|part| {
            let lower = part.to_lowercase();
            let mut chars = lower.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ");
    if joined.trim().is_empty() {
        "Debrid".into()
    } else {
        joined
    }
}

/// `DebridProviders.displayName`.
pub fn provider_display_name(id: Option<&str>) -> String {
    id.and_then(provider_by_id)
        .map(|provider| provider.display_name.to_string())
        .unwrap_or_else(|| fallback_display_name(id))
}

/// `DebridProviders.shortName`.
pub fn provider_short_name(id: Option<&str>) -> String {
    id.and_then(provider_by_id)
        .map(|provider| provider.short_name.to_string())
        .unwrap_or_else(|| {
            id.map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_uppercase)
                .unwrap_or_default()
        })
}

/// `DebridProviders.instantName`.
pub fn provider_instant_name(id: Option<&str>) -> String {
    format!("{} Instant", provider_display_name(id))
}

/// `DebridProviders.addonId`.
pub fn provider_addon_id(id: Option<&str>) -> String {
    let resolved = id
        .and_then(provider_by_id)
        .map(|provider| provider.id.to_string())
        .unwrap_or_else(|| {
            let raw = id.map(str::trim).unwrap_or_default();
            if raw.is_empty() {
                "unknown".into()
            } else {
                raw.to_string()
            }
        });
    format!("debrid:{resolved}")
}

/// `DebridServiceCredential`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DebridServiceCredential {
    pub provider: &'static DebridProviderInfo,
    pub api_key: String,
}

// ---- Settings -------------------------------------------------------------------------------

/// `DebridSettings`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DebridSettings {
    pub enabled: bool,
    pub cloud_library_enabled: bool,
    pub provider_api_keys: BTreeMap<String, String>,
    pub preferred_resolver_provider_id: String,
    pub instant_playback_preparation_limit: i32,
    pub stream_max_results: i32,
    pub stream_sort_mode: DebridStreamSortMode,
    pub stream_minimum_quality: DebridStreamMinimumQuality,
    pub stream_dolby_vision_filter: DebridStreamFeatureFilter,
    pub stream_hdr_filter: DebridStreamFeatureFilter,
    pub stream_codec_filter: DebridStreamCodecFilter,
    pub stream_preferences: DebridStreamPreferences,
    pub stream_name_template: String,
    pub stream_description_template: String,
    /// On: media server results are shown with the stream templates too, instead of their usual
    /// details.
    pub format_server_results: bool,
}

impl Default for DebridSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            cloud_library_enabled: true,
            provider_api_keys: BTreeMap::new(),
            preferred_resolver_provider_id: String::new(),
            instant_playback_preparation_limit: 0,
            stream_max_results: 0,
            stream_sort_mode: DebridStreamSortMode::Default,
            stream_minimum_quality: DebridStreamMinimumQuality::Any,
            stream_dolby_vision_filter: DebridStreamFeatureFilter::Any,
            stream_hdr_filter: DebridStreamFeatureFilter::Any,
            stream_codec_filter: DebridStreamCodecFilter::Any,
            stream_preferences: DebridStreamPreferences::default(),
            stream_name_template: formatter_defaults::NAME_TEMPLATE.into(),
            stream_description_template: formatter_defaults::DESCRIPTION_TEMPLATE.into(),
            format_server_results: false,
        }
    }
}

impl DebridSettings {
    /// `apiKeyFor`.
    pub fn api_key_for(&self, provider_id: &str) -> String {
        let normalized = provider_by_id(provider_id)
            .map(|provider| provider.id.to_string())
            .unwrap_or_else(|| provider_id.trim().to_lowercase());
        self.provider_api_keys
            .get(&normalized)
            .cloned()
            .unwrap_or_default()
    }

    /// `DebridProviders.configuredServices`: visible providers with a key.
    pub fn configured_services(&self) -> Vec<DebridServiceCredential> {
        ALL_DEBRID_PROVIDERS
            .iter()
            .filter_map(|provider| {
                let key = self.api_key_for(provider.id).trim().to_string();
                (provider.visible_in_ui && !key.is_empty()).then_some(DebridServiceCredential {
                    provider,
                    api_key: key,
                })
            })
            .collect()
    }

    /// `resolverServices` (`configuredResolverServices`).
    pub fn resolver_services(&self) -> Vec<DebridServiceCredential> {
        self.configured_services()
            .into_iter()
            .filter(|credential| {
                credential
                    .provider
                    .supports(DebridProviderCapability::ClientResolve)
                    || credential
                        .provider
                        .supports(DebridProviderCapability::LocalTorrentResolve)
            })
            .collect()
    }

    /// `activeResolverCredential` (`preferredResolverService`).
    pub fn active_resolver_credential(&self) -> Option<DebridServiceCredential> {
        let services = self.resolver_services();
        let preferred = provider_by_id(&self.preferred_resolver_provider_id).map(|provider| provider.id);
        services
            .iter()
            .find(|credential| Some(credential.provider.id) == preferred)
            .cloned()
            .or_else(|| services.into_iter().next())
    }

    pub fn active_resolver_provider_id(&self) -> Option<&'static str> {
        self.active_resolver_credential()
            .map(|credential| credential.provider.id)
    }

    pub fn has_any_api_key(&self) -> bool {
        !self.configured_services().is_empty()
    }

    pub fn has_resolver_provider(&self) -> bool {
        self.active_resolver_credential().is_some()
    }

    /// `canResolvePlayableLinks` (`linkResolvingEnabled && hasResolverProvider`).
    pub fn can_resolve_playable_links(&self) -> bool {
        self.enabled && self.has_resolver_provider()
    }

    pub fn has_cloud_library_provider(&self) -> bool {
        self.configured_services().iter().any(|credential| {
            credential
                .provider
                .supports(DebridProviderCapability::CloudLibrary)
        })
    }

    pub fn can_use_cloud_library(&self) -> bool {
        self.cloud_library_enabled && self.has_cloud_library_provider()
    }

    /// `DebridProviders.configuredSourceNames`.
    pub fn configured_source_names(&self) -> Vec<String> {
        self.configured_services()
            .iter()
            .map(|credential| provider_instant_name(Some(credential.provider.id)))
            .collect()
    }

    /// `hasCustomStreamFormatting`.
    pub fn has_custom_stream_formatting(&self) -> bool {
        !formatter_defaults::NAME_TEMPLATE.trim().is_empty()
            || !formatter_defaults::DESCRIPTION_TEMPLATE.trim().is_empty()
            || !self.stream_name_template.trim().is_empty()
            || !self.stream_description_template.trim().is_empty()
    }
}

// ---- Storage keys (`DebridSettingsStorage.desktop`) ------------------------------------------

pub mod keys {
    pub const ENABLED: &str = "debrid_enabled";
    pub const CLOUD_LIBRARY_ENABLED: &str = "debrid_cloud_library_enabled";
    pub const PREFERRED_RESOLVER_PROVIDER_ID: &str = "debrid_preferred_resolver_provider_id";
    pub const INSTANT_PLAYBACK_PREPARATION_LIMIT: &str = "debrid_instant_playback_preparation_limit";
    pub const STREAM_MAX_RESULTS: &str = "debrid_stream_max_results";
    pub const STREAM_SORT_MODE: &str = "debrid_stream_sort_mode";
    pub const STREAM_MINIMUM_QUALITY: &str = "debrid_stream_minimum_quality";
    pub const STREAM_DOLBY_VISION_FILTER: &str = "debrid_stream_dolby_vision_filter";
    pub const STREAM_HDR_FILTER: &str = "debrid_stream_hdr_filter";
    pub const STREAM_CODEC_FILTER: &str = "debrid_stream_codec_filter";
    pub const STREAM_PREFERENCES: &str = "debrid_stream_preferences";
    pub const STREAM_NAME_TEMPLATE: &str = "debrid_stream_name_template";
    pub const STREAM_DESCRIPTION_TEMPLATE: &str = "debrid_stream_description_template";
    pub const FORMAT_SERVER_RESULTS: &str = "debrid_format_server_results";
    pub const PENDING_DEVICE_AUTHORIZATION_PREFIX: &str = "debrid_pending_device_authorization_";

    fn normalized_id(provider_id: &str) -> String {
        if let Some(provider) = super::provider_by_id(provider_id) {
            return provider.id.to_string();
        }
        let lower = provider_id.trim().to_lowercase();
        let mut out = String::new();
        let mut in_run = false;
        for ch in lower.chars() {
            if ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_' {
                out.push(ch);
                in_run = false;
            } else if !in_run {
                out.push('_');
                in_run = true;
            }
        }
        out
    }

    /// `providerApiKeyKey`.
    pub fn provider_api_key(provider_id: &str) -> String {
        match normalized_id(provider_id).as_str() {
            "torbox" => "debrid_torbox_api_key".into(),
            "realdebrid" => "debrid_real_debrid_api_key".into(),
            other => format!("debrid_{other}_api_key"),
        }
    }

    /// `pendingDeviceAuthorizationKey`.
    pub fn pending_device_authorization(provider_id: &str) -> String {
        format!(
            "{PENDING_DEVICE_AUTHORIZATION_PREFIX}{}",
            normalized_id(provider_id)
        )
    }
}

/// The profile-scoped key/value store behind `DebridSettingsStorage`.
pub trait DebridSettingsStore {
    fn get(&self, key: &str) -> Option<String>;
    fn set(&self, key: &str, value: &str);
    fn remove(&self, key: &str);
}

fn load_bool(store: &dyn DebridSettingsStore, key: &str) -> Option<bool> {
    store.get(key).and_then(|value| value.trim().parse().ok())
}

fn load_int(store: &dyn DebridSettingsStore, key: &str) -> Option<i32> {
    store.get(key).and_then(|value| value.trim().parse().ok())
}

fn save_bool(store: &dyn DebridSettingsStore, key: &str, value: bool) {
    store.set(key, if value { "true" } else { "false" });
}

fn save_int(store: &dyn DebridSettingsStore, key: &str, value: i32) {
    store.set(key, &value.to_string());
}

/// `parseStreamPreferences`.
fn parse_stream_preferences(value: Option<&str>) -> Option<DebridStreamPreferences> {
    let value = value.filter(|value| !value.trim().is_empty())?;
    serde_json::from_str::<DebridStreamPreferences>(value)
        .ok()
        .map(|preferences| preferences.normalized())
}

#[derive(Clone, Copy, PartialEq)]
enum TemplateKind {
    Name,
    Description,
}

/// `normalizeStreamTemplate`.
fn normalize_stream_template(value: &str, kind: TemplateKind) -> String {
    let trimmed = value.trim();
    if trimmed.is_empty()
        || (kind == TemplateKind::Name && trimmed == formatter_defaults::LEGACY_NAME_TEMPLATE)
        || (kind == TemplateKind::Description && trimmed == formatter_defaults::LEGACY_DESCRIPTION_TEMPLATE)
    {
        String::new()
    } else if kind == TemplateKind::Name && trimmed == formatter_defaults::PREVIOUS_NAME_TEMPLATE {
        formatter_defaults::NAME_TEMPLATE.into()
    } else {
        value.to_string()
    }
}

/// `DebridSettingsRepository`: every setter loads the current profile's settings, applies the
/// upstream rules, saves only what changed and returns the published settings.
pub struct DebridSettingsRepository<'a> {
    store: &'a dyn DebridSettingsStore,
    settings: DebridSettings,
}

impl<'a> DebridSettingsRepository<'a> {
    /// `loadFromDisk`.
    pub fn load(store: &'a dyn DebridSettingsStore) -> Self {
        let mut settings = DebridSettings::default();
        for provider in ALL_DEBRID_PROVIDERS {
            if let Some(key) = store
                .get(&keys::provider_api_key(provider.id))
                .map(|key| key.trim().to_string())
                .filter(|key| !key.is_empty())
            {
                settings.provider_api_keys.insert(provider.id.to_string(), key);
            }
        }
        settings.preferred_resolver_provider_id = store
            .get(keys::PREFERRED_RESOLVER_PROVIDER_ID)
            .and_then(|id| provider_by_id(&id))
            .map(|provider| provider.id.to_string())
            .unwrap_or_default();
        let mut repository = Self { store, settings };
        repository.normalize_preferred_resolver_provider_id(true);
        let s = &mut repository.settings;
        s.enabled = load_bool(store, keys::ENABLED).unwrap_or(false) && !connected_resolver_ids(s).is_empty();
        s.cloud_library_enabled = load_bool(store, keys::CLOUD_LIBRARY_ENABLED).unwrap_or(true);
        s.instant_playback_preparation_limit = normalize_instant_playback_preparation_limit(
            load_int(store, keys::INSTANT_PLAYBACK_PREPARATION_LIMIT).unwrap_or(0),
        );
        s.stream_max_results =
            normalize_stream_max_results(load_int(store, keys::STREAM_MAX_RESULTS).unwrap_or(0));
        s.stream_sort_mode = enum_value_or_default(
            store.get(keys::STREAM_SORT_MODE).as_deref(),
            DebridStreamSortMode::Default,
        );
        s.stream_minimum_quality = enum_value_or_default(
            store.get(keys::STREAM_MINIMUM_QUALITY).as_deref(),
            DebridStreamMinimumQuality::Any,
        );
        s.stream_dolby_vision_filter = enum_value_or_default(
            store.get(keys::STREAM_DOLBY_VISION_FILTER).as_deref(),
            DebridStreamFeatureFilter::Any,
        );
        s.stream_hdr_filter = enum_value_or_default(
            store.get(keys::STREAM_HDR_FILTER).as_deref(),
            DebridStreamFeatureFilter::Any,
        );
        s.stream_codec_filter = enum_value_or_default(
            store.get(keys::STREAM_CODEC_FILTER).as_deref(),
            DebridStreamCodecFilter::Any,
        );
        let parsed = parse_stream_preferences(store.get(keys::STREAM_PREFERENCES).as_deref());
        s.stream_preferences = parsed.clone().unwrap_or_else(|| {
            legacy_stream_preferences(
                s.stream_max_results,
                s.stream_sort_mode,
                s.stream_minimum_quality,
                s.stream_dolby_vision_filter,
                s.stream_hdr_filter,
                s.stream_codec_filter,
            )
        });
        if parsed.is_some() {
            let normalized_sort_mode = legacy_mode_for_sort_criteria(&s.stream_preferences.sort_criteria);
            if s.stream_sort_mode != normalized_sort_mode {
                s.stream_sort_mode = normalized_sort_mode;
                store.set(keys::STREAM_SORT_MODE, &enum_name(normalized_sort_mode));
            }
        }
        s.stream_name_template = normalize_stream_template(
            &store
                .get(keys::STREAM_NAME_TEMPLATE)
                .unwrap_or_else(|| formatter_defaults::NAME_TEMPLATE.into()),
            TemplateKind::Name,
        );
        s.stream_description_template = normalize_stream_template(
            &store
                .get(keys::STREAM_DESCRIPTION_TEMPLATE)
                .unwrap_or_else(|| formatter_defaults::DESCRIPTION_TEMPLATE.into()),
            TemplateKind::Description,
        );
        s.format_server_results = load_bool(store, keys::FORMAT_SERVER_RESULTS).unwrap_or(false);
        repository
    }

    pub fn settings(&self) -> &DebridSettings {
        &self.settings
    }

    pub fn into_settings(self) -> DebridSettings {
        self.settings
    }

    fn normalize_preferred_resolver_provider_id(&mut self, save: bool) {
        let provider_id = provider_by_id(&self.settings.preferred_resolver_provider_id)
            .map(|provider| provider.id.to_string())
            .unwrap_or_default();
        let connected = connected_resolver_ids(&self.settings);
        let normalized = if connected.iter().any(|id| *id == provider_id) {
            provider_id
        } else {
            connected.first().map(|id| id.to_string()).unwrap_or_default()
        };
        if self.settings.preferred_resolver_provider_id != normalized {
            self.settings.preferred_resolver_provider_id = normalized.clone();
            if save {
                self.store.set(keys::PREFERRED_RESOLVER_PROVIDER_ID, &normalized);
            }
        }
    }

    fn disable_if_no_resolver(&mut self) {
        if connected_resolver_ids(&self.settings).is_empty() {
            self.settings.enabled = false;
            save_bool(self.store, keys::ENABLED, false);
        }
    }

    /// `setEnabled` / `setLinkResolvingEnabled`.
    pub fn set_enabled(&mut self, value: bool) -> bool {
        if value && connected_resolver_ids(&self.settings).is_empty() {
            return false;
        }
        if self.settings.enabled == value {
            return false;
        }
        self.settings.enabled = value;
        save_bool(self.store, keys::ENABLED, value);
        true
    }

    /// `setCloudLibraryEnabled`.
    pub fn set_cloud_library_enabled(&mut self, value: bool) -> bool {
        if value && !has_visible_cloud_library_provider(&self.settings) {
            return false;
        }
        if self.settings.cloud_library_enabled == value {
            return false;
        }
        self.settings.cloud_library_enabled = value;
        save_bool(self.store, keys::CLOUD_LIBRARY_ENABLED, value);
        true
    }

    /// `setProviderApiKey`.
    pub fn set_provider_api_key(&mut self, provider_id: &str, value: &str) -> bool {
        let Some(provider) = provider_by_id(provider_id) else {
            return false;
        };
        let normalized = value.trim().to_string();
        if self
            .settings
            .provider_api_keys
            .get(provider.id)
            .cloned()
            .unwrap_or_default()
            == normalized
        {
            return false;
        }
        if normalized.is_empty() {
            self.settings.provider_api_keys.remove(provider.id);
        } else {
            self.settings
                .provider_api_keys
                .insert(provider.id.to_string(), normalized.clone());
        }
        self.normalize_preferred_resolver_provider_id(true);
        self.disable_if_no_resolver();
        self.store.set(&keys::provider_api_key(provider.id), &normalized);
        true
    }

    /// `setPreferredResolverProviderId`.
    pub fn set_preferred_resolver_provider_id(&mut self, provider_id: &str) -> bool {
        let normalized = provider_by_id(provider_id)
            .map(|provider| provider.id)
            .unwrap_or_default();
        let connected = connected_resolver_ids(&self.settings);
        let next = connected
            .iter()
            .find(|id| **id == normalized)
            .or_else(|| connected.first())
            .map(|id| id.to_string())
            .unwrap_or_default();
        if self.settings.preferred_resolver_provider_id == next {
            return false;
        }
        self.settings.preferred_resolver_provider_id = next.clone();
        self.store.set(keys::PREFERRED_RESOLVER_PROVIDER_ID, &next);
        true
    }

    /// `setInstantPlaybackPreparationLimit`.
    pub fn set_instant_playback_preparation_limit(&mut self, value: i32) -> bool {
        let normalized = normalize_instant_playback_preparation_limit(value);
        if self.settings.instant_playback_preparation_limit == normalized {
            return false;
        }
        self.settings.instant_playback_preparation_limit = normalized;
        save_int(self.store, keys::INSTANT_PLAYBACK_PREPARATION_LIMIT, normalized);
        true
    }

    /// `setStreamPreferences`.
    pub fn set_stream_preferences(&mut self, value: &DebridStreamPreferences) -> bool {
        let normalized = value.normalized();
        let next_sort_mode = legacy_mode_for_sort_criteria(&normalized.sort_criteria);
        let sort_mode_changed = self.settings.stream_sort_mode != next_sort_mode;
        if self.settings.stream_preferences == normalized && !sort_mode_changed {
            return false;
        }
        self.settings.stream_max_results = normalized.max_results;
        self.settings.stream_preferences = normalized;
        self.settings.stream_sort_mode = next_sort_mode;
        save_int(
            self.store,
            keys::STREAM_MAX_RESULTS,
            self.settings.stream_max_results,
        );
        if sort_mode_changed {
            self.store.set(keys::STREAM_SORT_MODE, &enum_name(next_sort_mode));
        }
        self.save_stream_preferences();
        true
    }

    /// `setStreamNameTemplate`.
    pub fn set_stream_name_template(&mut self, value: &str) -> bool {
        let normalized = normalize_stream_template(value, TemplateKind::Name);
        if self.settings.stream_name_template == normalized {
            return false;
        }
        self.store.set(keys::STREAM_NAME_TEMPLATE, &normalized);
        self.settings.stream_name_template = normalized;
        true
    }

    /// `setStreamDescriptionTemplate`.
    pub fn set_stream_description_template(&mut self, value: &str) -> bool {
        let normalized = normalize_stream_template(value, TemplateKind::Description);
        if self.settings.stream_description_template == normalized {
            return false;
        }
        self.store.set(keys::STREAM_DESCRIPTION_TEMPLATE, &normalized);
        self.settings.stream_description_template = normalized;
        true
    }

    /// `setStreamTemplates` (always saves both).
    pub fn set_format_server_results(&mut self, value: bool) -> bool {
        if self.settings.format_server_results == value {
            return false;
        }
        self.settings.format_server_results = value;
        save_bool(self.store, keys::FORMAT_SERVER_RESULTS, value);
        true
    }

    pub fn set_stream_templates(&mut self, name_template: &str, description_template: &str) {
        self.settings.stream_name_template = normalize_stream_template(name_template, TemplateKind::Name);
        self.settings.stream_description_template =
            normalize_stream_template(description_template, TemplateKind::Description);
        self.store
            .set(keys::STREAM_NAME_TEMPLATE, &self.settings.stream_name_template);
        self.store.set(
            keys::STREAM_DESCRIPTION_TEMPLATE,
            &self.settings.stream_description_template,
        );
    }

    /// `resetStreamTemplates`.
    pub fn reset_stream_templates(&mut self) {
        self.set_stream_templates(
            formatter_defaults::NAME_TEMPLATE,
            formatter_defaults::DESCRIPTION_TEMPLATE,
        );
    }

    /// `loadPendingDeviceAuthorization` (raw payload).
    pub fn pending_device_authorization(&self, provider_id: &str) -> Option<String> {
        self.store.get(&keys::pending_device_authorization(provider_id))
    }

    pub fn save_pending_device_authorization(&self, provider_id: &str, payload: &str) {
        self.store
            .set(&keys::pending_device_authorization(provider_id), payload);
    }

    pub fn clear_pending_device_authorization(&self, provider_id: &str) {
        self.store
            .remove(&keys::pending_device_authorization(provider_id));
    }

    fn save_stream_preferences(&self) {
        let json = serde_json::to_string(&self.settings.stream_preferences.normalized()).unwrap_or_default();
        self.store.set(keys::STREAM_PREFERENCES, &json);
    }
}

/// `connectedResolverProviderIds`.
fn connected_resolver_ids(settings: &DebridSettings) -> Vec<&'static str> {
    visible_providers()
        .into_iter()
        .filter(|provider| {
            (provider.supports(DebridProviderCapability::ClientResolve)
                || provider.supports(DebridProviderCapability::LocalTorrentResolve))
                && !settings
                    .provider_api_keys
                    .get(provider.id)
                    .map(|key| key.trim().is_empty())
                    .unwrap_or(true)
        })
        .map(|provider| provider.id)
        .collect()
}

/// The repository's private `hasCloudLibraryProvider`.
fn has_visible_cloud_library_provider(settings: &DebridSettings) -> bool {
    visible_providers().into_iter().any(|provider| {
        provider.supports(DebridProviderCapability::CloudLibrary)
            && !settings
                .provider_api_keys
                .get(provider.id)
                .map(|key| key.trim().is_empty())
                .unwrap_or(true)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;

    #[derive(Default)]
    struct MemoryStore(RefCell<HashMap<String, String>>);

    impl DebridSettingsStore for MemoryStore {
        fn get(&self, key: &str) -> Option<String> {
            self.0.borrow().get(key).cloned()
        }
        fn set(&self, key: &str, value: &str) {
            self.0.borrow_mut().insert(key.into(), value.into());
        }
        fn remove(&self, key: &str) {
            self.0.borrow_mut().remove(key);
        }
    }

    #[test]
    fn default_preferences_serialize_to_an_empty_object() {
        assert_eq!(
            serde_json::to_string(&DebridStreamPreferences::default()).unwrap(),
            "{}"
        );
    }

    #[test]
    fn preferences_round_trip_upstream_names() {
        let raw = r#"{"maxResults":20,"requiredResolutions":["P2160","P1080"],"excludedVisualTags":["DV","HDR_DV"],"preferredAudioChannels":["CH_5_1"],"requiredLanguages":["MULTI"],"sortCriteria":[{"key":"SIZE","direction":"ASC"},{"key":"QUALITY"}],"unknownKey":1}"#;
        let parsed = parse_stream_preferences(Some(raw)).expect("parses");
        assert_eq!(parsed.max_results, 20);
        assert_eq!(
            parsed.preferred_audio_channels,
            vec![DebridStreamAudioChannel::Ch5_1]
        );
        assert_eq!(
            parsed.sort_criteria,
            vec![
                DebridStreamSortCriterion::new(DebridStreamSortKey::Size, DebridStreamSortDirection::Asc),
                DebridStreamSortCriterion::new(DebridStreamSortKey::Quality, DebridStreamSortDirection::Desc),
            ]
        );
        let encoded = serde_json::to_string(&parsed).unwrap();
        assert!(encoded.contains(r#"{"key":"SIZE","direction":"ASC"}"#));
        assert!(encoded.contains(r#"{"key":"QUALITY"}"#));
        assert!(!encoded.contains("preferredResolutions"));
    }

    #[test]
    fn unknown_enum_value_falls_back_to_legacy_preferences() {
        let store = MemoryStore::default();
        store.set(keys::STREAM_PREFERENCES, r#"{"requiredResolutions":["P9999"]}"#);
        store.set(keys::STREAM_MINIMUM_QUALITY, "P1080");
        store.set(keys::STREAM_CODEC_FILTER, "HEVC");
        let repository = DebridSettingsRepository::load(&store);
        let prefs = &repository.settings().stream_preferences;
        assert_eq!(
            prefs.required_resolutions,
            vec![
                DebridStreamResolution::P2160,
                DebridStreamResolution::P1440,
                DebridStreamResolution::P1080
            ]
        );
        assert_eq!(prefs.required_encodes, vec![DebridStreamEncode::Hevc]);
    }

    #[test]
    fn keys_and_resolver_rules_follow_upstream() {
        let store = MemoryStore::default();
        store.set(keys::ENABLED, "true");
        let mut repository = DebridSettingsRepository::load(&store);
        assert!(!repository.settings().enabled, "no resolver yet");
        assert!(repository.set_provider_api_key("Premiumize", " key "));
        assert_eq!(store.get("debrid_premiumize_api_key").as_deref(), Some("key"));
        assert_eq!(
            store.get(keys::PREFERRED_RESOLVER_PROVIDER_ID).as_deref(),
            Some("premiumize")
        );
        assert!(repository.set_enabled(true));
        assert!(repository.set_provider_api_key("torbox", "tb"));
        assert_eq!(store.get("debrid_torbox_api_key").as_deref(), Some("tb"));
        assert!(repository.set_preferred_resolver_provider_id("TORBOX"));
        assert_eq!(
            repository.settings().active_resolver_provider_id(),
            Some("torbox")
        );
        // Real-Debrid is hidden, so it never counts as a resolver.
        assert!(repository.set_provider_api_key("realdebrid", "rd"));
        assert_eq!(store.get("debrid_real_debrid_api_key").as_deref(), Some("rd"));
        assert!(repository.set_provider_api_key("torbox", ""));
        assert!(repository.set_provider_api_key("premiumize", ""));
        assert!(!repository.settings().enabled);
        assert_eq!(store.get(keys::ENABLED).as_deref(), Some("false"));
        assert!(provider_by_id("tb").is_none());
    }

    #[test]
    fn stream_preferences_update_the_legacy_sort_mode() {
        let store = MemoryStore::default();
        let mut repository = DebridSettingsRepository::load(&store);
        let prefs = DebridStreamPreferences {
            max_results: 500,
            sort_criteria: sort_criteria_for_legacy_mode(DebridStreamSortMode::SizeAsc),
            required_release_groups: vec![" a ".into(), "a".into(), " ".into()],
            ..DebridStreamPreferences::default()
        };
        assert!(repository.set_stream_preferences(&prefs));
        assert_eq!(store.get(keys::STREAM_MAX_RESULTS).as_deref(), Some("100"));
        assert_eq!(store.get(keys::STREAM_SORT_MODE).as_deref(), Some("SIZE_ASC"));
        assert_eq!(
            repository.settings().stream_preferences.required_release_groups,
            vec!["a"]
        );
        assert!(!repository.set_stream_preferences(&prefs));
    }

    #[test]
    fn the_previous_default_name_is_read_as_the_current_one() {
        let store = MemoryStore::default();
        store.set(
            keys::STREAM_NAME_TEMPLATE,
            formatter_defaults::PREVIOUS_NAME_TEMPLATE,
        );
        let repository = DebridSettingsRepository::load(&store);
        assert_eq!(
            repository.settings().stream_name_template,
            formatter_defaults::NAME_TEMPLATE
        );
    }

    #[test]
    fn the_default_name_shows_any_other_result_exactly_as_before() {
        use crate::debrid::presentation::render_templates;
        use crate::debrid::template::{TemplateValue, TemplateValues};

        let defaults = DebridSettings::default();
        let previous = DebridSettings {
            stream_name_template: formatter_defaults::PREVIOUS_NAME_TEMPLATE.into(),
            ..DebridSettings::default()
        };
        let text = |value: Option<&str>| TemplateValue::from(value.map(str::to_owned));
        let values = |kind: Option<&str>, service: Option<&str>, resolution: Option<&str>| {
            TemplateValues::from([
                ("stream.resolution", text(resolution)),
                ("stream.type", text(kind)),
                ("service.shortName", text(service)),
            ])
        };
        for case in [
            values(Some("debrid"), Some("TB"), Some("1080p")),
            values(Some("debrid"), None, Some("1080p")),
            values(Some("p2p"), None, None),
            values(Some(""), Some("PM"), Some("1080p")),
            values(None, Some("AD"), Some("1080p")),
        ] {
            assert_eq!(
                render_templates(&defaults, &case),
                render_templates(&previous, &case),
                "{case:?}"
            );
        }
        let name = |case: TemplateValues| render_templates(&defaults, &case).0;
        assert_eq!(
            name(values(Some("debrid"), Some("TB"), Some("1080p"))),
            "1080p TB Instant"
        );
        assert_eq!(
            name(values(Some("usenet"), Some("Usenet"), Some("1080p"))),
            "1080p Usenet"
        );
        assert_eq!(
            name(values(Some("server"), Some("Plex"), Some("1080p"))),
            "1080p Plex"
        );
        assert_eq!(name(values(Some("usenet"), Some("Usenet"), None)), "Usenet");
    }

    #[test]
    fn media_server_formatting_is_off_until_switched_on() {
        let store = MemoryStore::default();
        let mut repository = DebridSettingsRepository::load(&store);
        assert!(!repository.settings().format_server_results);
        assert!(!repository.set_format_server_results(false));
        assert!(repository.set_format_server_results(true));
        assert_eq!(store.get(keys::FORMAT_SERVER_RESULTS).as_deref(), Some("true"));
        assert!(
            DebridSettingsRepository::load(&store)
                .settings()
                .format_server_results
        );
    }

    #[test]
    fn templates_normalize_legacy_and_blank_values() {
        let store = MemoryStore::default();
        store.set(
            keys::STREAM_NAME_TEMPLATE,
            formatter_defaults::LEGACY_NAME_TEMPLATE,
        );
        let mut repository = DebridSettingsRepository::load(&store);
        assert_eq!(repository.settings().stream_name_template, "");
        repository.reset_stream_templates();
        assert_eq!(
            store.get(keys::STREAM_NAME_TEMPLATE).as_deref(),
            Some(formatter_defaults::NAME_TEMPLATE)
        );
        assert!(repository.set_stream_description_template("x"));
        assert!(repository.set_stream_description_template("  "));
        assert_eq!(store.get(keys::STREAM_DESCRIPTION_TEMPLATE).as_deref(), Some(""));
        assert!(!repository.set_stream_description_template(""));
    }

    #[test]
    fn provider_names_follow_upstream_fallbacks() {
        assert_eq!(provider_display_name(Some("all-debrid_x")), "All Debrid X");
        assert_eq!(provider_display_name(None), "Debrid");
        assert_eq!(provider_short_name(Some("xyz")), "XYZ");
        assert_eq!(provider_instant_name(Some("torbox")), "Torbox Instant");
        assert_eq!(provider_addon_id(Some("PREMIUMIZE")), "debrid:premiumize");
        assert_eq!(provider_addon_id(None), "debrid:unknown");
        assert_eq!(
            keys::pending_device_authorization("All Debrid"),
            "debrid_pending_device_authorization_all_debrid"
        );
    }
}
