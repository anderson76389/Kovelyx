//! `StreamRanking.kt`: versioned sorting profiles. They contain data, never executable scripts
//! or remote dependencies.

use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::usenet::text::is_valid_ranking_pattern;

/// A validation failure; the message names no credential and is shown as is.
pub type ValidationError = String;

fn require(condition: bool, message: &str) -> Result<(), ValidationError> {
    if condition {
        Ok(())
    } else {
        Err(message.to_owned())
    }
}

static LANGUAGE_CODE: LazyLock<Regex> = LazyLock::new(|| Regex::new("^[a-z]{2,8}$").expect("language"));

/// `StreamRankingProfile`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct StreamRankingProfile {
    pub version: i32,
    pub name: String,
    pub tiers: Vec<StreamRankingTier>,
    pub sort: Vec<StreamRankingSort>,
    pub preferred_languages: Vec<String>,
    pub preferred_movie_size_gb: f64,
    pub preferred_episode_size_gb: f64,
    /// Soft diversity limit: extra releases follow the first N from each resolution/quality bucket.
    pub top_per_bucket: i32,
    pub rules: Vec<StreamRankingRule>,
}

impl Default for StreamRankingProfile {
    fn default() -> Self {
        Self {
            version: 1,
            name: "My profile".into(),
            tiers: Vec::new(),
            sort: vec![
                StreamRankingSort::new(StreamRankingKey::SizePreference),
                StreamRankingSort::new(StreamRankingKey::Tier),
                StreamRankingSort::new(StreamRankingKey::Score),
                StreamRankingSort::new(StreamRankingKey::Language),
                StreamRankingSort::ascending(StreamRankingKey::Size),
            ],
            preferred_languages: Vec::new(),
            preferred_movie_size_gb: 0.0,
            preferred_episode_size_gb: 0.0,
            top_per_bucket: 3,
            rules: Vec::new(),
        }
    }
}

const TIER_RESOLUTIONS: [i32; 8] = [0, 360, 480, 576, 720, 1080, 1440, 2160];

impl StreamRankingProfile {
    pub fn validate(&self) -> Result<(), ValidationError> {
        require(self.version == 1, "Unsupported profile version")?;
        require(
            !self.name.trim().is_empty() && self.name.chars().count() <= 80,
            "Profile name must contain 1–80 characters",
        )?;
        require(self.tiers.len() <= 24, "Use at most 24 quality tiers")?;
        for tier in &self.tiers {
            require(
                !tier.name.trim().is_empty() && tier.name.chars().count() <= 80,
                "Each tier needs a short name",
            )?;
            require(
                tier.resolutions.len() <= 10 && tier.resolutions.iter().all(|r| TIER_RESOLUTIONS.contains(r)),
                "Invalid tier resolution",
            )?;
            let mut qualities = tier.qualities.clone();
            qualities.sort_by_key(|quality| *quality as u8);
            qualities.dedup();
            require(
                qualities.len() == tier.qualities.len(),
                "A quality appears twice in a tier",
            )?;
        }
        let mut keys: Vec<StreamRankingKey> = self.sort.iter().map(|sort| sort.key).collect();
        keys.sort_by_key(|key| *key as u8);
        keys.dedup();
        require(
            !self.sort.is_empty()
                && self.sort.len() <= StreamRankingKey::ALL.len()
                && keys.len() == self.sort.len(),
            "Choose distinct sorting priorities",
        )?;
        require(
            self.preferred_languages.len() <= 24
                && self
                    .preferred_languages
                    .iter()
                    .all(|language| LANGUAGE_CODE.is_match(language)),
            "Languages must use lowercase codes such as en, ja or multi",
        )?;
        require(
            self.preferred_movie_size_gb.is_finite()
                && (0.0..=1000.0).contains(&self.preferred_movie_size_gb)
                && self.preferred_episode_size_gb.is_finite()
                && (0.0..=1000.0).contains(&self.preferred_episode_size_gb),
            "Preferred sizes must be between 0 and 1000 GB",
        )?;
        require(
            (0..=20).contains(&self.top_per_bucket),
            "Results per category must be between 0 and 20; 0 disables the limit",
        )?;
        require(self.rules.len() <= 80, "Use at most 80 rules")?;
        for (index, rule) in self.rules.iter().enumerate() {
            rule.validate().map_err(|error| {
                let name: String = rule.name.chars().take(80).collect();
                format!("Rule {} ({name}): {error}", index + 1)
            })?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamRankingTier {
    pub name: String,
    #[serde(default)]
    pub resolutions: Vec<i32>,
    #[serde(default)]
    pub qualities: Vec<StreamReleaseQuality>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamRankingSort {
    pub key: StreamRankingKey,
    #[serde(default = "default_true")]
    pub descending: bool,
}

fn default_true() -> bool {
    true
}

impl StreamRankingSort {
    pub const fn new(key: StreamRankingKey) -> Self {
        Self {
            key,
            descending: true,
        }
    }

    pub const fn ascending(key: StreamRankingKey) -> Self {
        Self {
            key,
            descending: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum StreamRankingKey {
    Tier,
    Score,
    Language,
    Resolution,
    Quality,
    Size,
    Age,
    Indexer,
    SizePreference,
}

impl StreamRankingKey {
    pub const ALL: [Self; 9] = [
        Self::Tier,
        Self::Score,
        Self::Language,
        Self::Resolution,
        Self::Quality,
        Self::Size,
        Self::Age,
        Self::Indexer,
        Self::SizePreference,
    ];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum StreamReleaseQuality {
    Remux,
    Bluray,
    WebDl,
    Webrip,
    Hdtv,
    Dvd,
    Cam,
    Unknown,
}

impl StreamReleaseQuality {
    pub const ALL: [Self; 8] = [
        Self::Remux,
        Self::Bluray,
        Self::WebDl,
        Self::Webrip,
        Self::Hdtv,
        Self::Dvd,
        Self::Cam,
        Self::Unknown,
    ];

    /// The enum constant's name, as rules compare it (`quality.name`).
    pub const fn name(self) -> &'static str {
        match self {
            Self::Remux => "REMUX",
            Self::Bluray => "BLURAY",
            Self::WebDl => "WEB_DL",
            Self::Webrip => "WEBRIP",
            Self::Hdtv => "HDTV",
            Self::Dvd => "DVD",
            Self::Cam => "CAM",
            Self::Unknown => "UNKNOWN",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum StreamRankingField {
    Title,
    Group,
    Quality,
    Resolution,
    Codec,
    Visual,
    Audio,
    Language,
    Indexer,
    SizeGb,
    AgeDays,
    MediaType,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum StreamRankingOperator {
    Is,
    IsNot,
    Contains,
    Matches,
    AtLeast,
    AtMost,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum StreamRankingAction {
    Boost,
    Exclude,
    Require,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct StreamRankingCondition {
    pub field: StreamRankingField,
    pub operator: StreamRankingOperator,
    pub value: String,
}

impl Default for StreamRankingCondition {
    fn default() -> Self {
        Self {
            field: StreamRankingField::Title,
            operator: StreamRankingOperator::Contains,
            value: String::new(),
        }
    }
}

impl StreamRankingCondition {
    pub fn new(field: StreamRankingField, operator: StreamRankingOperator, value: &str) -> Self {
        Self {
            field,
            operator,
            value: value.to_owned(),
        }
    }

    pub fn validate(&self) -> Result<(), ValidationError> {
        use StreamRankingOperator::*;
        require(
            !self.value.trim().is_empty() && self.value.chars().count() <= 512,
            "Conditions need a value of at most 512 characters",
        )?;
        let numeric = matches!(
            self.field,
            StreamRankingField::SizeGb | StreamRankingField::AgeDays | StreamRankingField::Resolution
        );
        let supported = if numeric {
            matches!(self.operator, Is | IsNot | AtLeast | AtMost)
        } else {
            !matches!(self.operator, AtLeast | AtMost)
        };
        require(supported, "Operator is not supported for this field")?;
        if numeric {
            require(
                kotlin_to_double(&self.value).is_some_and(|value| value.is_finite() && value >= 0.0),
                "Enter a positive number or zero",
            )?;
        }
        if self.operator == Matches {
            require(
                self.value.chars().count() <= 256,
                "Regex patterns may contain at most 256 characters",
            )?;
            require(
                is_valid_ranking_pattern(&self.value),
                "Invalid regex. Use regular expressions without lookaround or backreferences",
            )?;
        }
        Ok(())
    }
}

/// `String.toDoubleOrNull`: Java's double syntax, with surrounding control characters or spaces
/// and an `f`/`d` suffix allowed; `NaN` and `Infinity` are its only words.
pub(crate) fn kotlin_to_double(value: &str) -> Option<f64> {
    let trimmed = value.trim_matches(|c: char| c <= ' ');
    let body = trimmed.strip_suffix(['f', 'F', 'd', 'D']).unwrap_or(trimmed);
    let unsigned = body.trim_start_matches(['+', '-']);
    if unsigned.is_empty() {
        return None;
    }
    if unsigned
        .chars()
        .any(|c| c.is_ascii_alphabetic() && !matches!(c, 'e' | 'E'))
        && !matches!(unsigned, "NaN" | "Infinity")
    {
        return None;
    }
    if matches!(unsigned, "NaN" | "Infinity") && body.len() != trimmed.len() {
        return None;
    }
    body.parse::<f64>().ok()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct StreamRankingRule {
    pub name: String,
    pub enabled: bool,
    pub action: StreamRankingAction,
    pub score: i32,
    pub match_any: bool,
    pub conditions: Vec<StreamRankingCondition>,
    /// Filters are only applied if this many candidates would remain; 0 means a strict filter.
    pub minimum_remaining: i32,
}

impl Default for StreamRankingRule {
    fn default() -> Self {
        Self {
            name: "New rule".into(),
            enabled: true,
            action: StreamRankingAction::Boost,
            score: 100,
            match_any: false,
            conditions: Vec::new(),
            minimum_remaining: 0,
        }
    }
}

impl StreamRankingRule {
    pub fn validate(&self) -> Result<(), ValidationError> {
        require(
            !self.name.trim().is_empty() && self.name.chars().count() <= 80,
            "Each rule needs a name of at most 80 characters",
        )?;
        require(
            (-10000..=10000).contains(&self.score),
            "Rule scores must be between -10000 and 10000",
        )?;
        require(
            (1..=8).contains(&self.conditions.len()),
            "Each rule needs 1–8 conditions",
        )?;
        require(
            (0..=200).contains(&self.minimum_remaining),
            "Minimum remaining results must be between 0 and 200",
        )?;
        self.conditions
            .iter()
            .try_for_each(StreamRankingCondition::validate)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum StreamRankingPreset {
    #[default]
    Original,
    Balanced,
    BestQuality,
    SmallerFiles,
    HdSdr,
    Custom,
}

/// `StreamRankingSettings`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct StreamRankingSettings {
    pub preset: StreamRankingPreset,
    pub custom: Option<StreamRankingProfile>,
    /// A quick preference for built-in presets; custom profiles keep their own language priorities.
    pub preferred_language: String,
}

impl StreamRankingSettings {
    pub fn validate(&self) -> Result<(), ValidationError> {
        if let Some(custom) = &self.custom {
            custom.validate()?;
        }
        require(
            self.preferred_language.is_empty()
                || PRESET_LANGUAGES.contains(&self.preferred_language.as_str()),
            "Choose a supported language",
        )?;
        require(
            self.preset != StreamRankingPreset::Custom || self.custom.is_some(),
            "Save a custom profile before selecting it",
        )
    }

    pub fn profile(&self) -> Option<StreamRankingProfile> {
        match self.preset {
            StreamRankingPreset::Original => None,
            StreamRankingPreset::Custom => self.custom.clone(),
            preset => {
                let profile = presets::profile(preset);
                if self.preferred_language.is_empty() {
                    return Some(profile);
                }
                let mut sort = vec![StreamRankingSort::new(StreamRankingKey::Language)];
                sort.extend(
                    profile
                        .sort
                        .iter()
                        .copied()
                        .filter(|sort| sort.key != StreamRankingKey::Language),
                );
                Some(StreamRankingProfile {
                    preferred_languages: vec![self.preferred_language.clone()],
                    sort,
                    ..profile
                })
            }
        }
    }
}

/// `StreamRankingPresets.languages`.
pub const PRESET_LANGUAGES: [&str; 18] = [
    "en", "ja", "de", "fr", "nl", "es", "it", "pt", "ko", "zh", "hi", "ru", "uk", "ar", "pl", "tr", "multi",
    "dual",
];

/// `StreamRankingPresets`: Nuvio's own profiles, the presets of NuvioTV's built-in Usenet
/// sorting. Release-group boosts are source-specific preferences, not guarantees about a release,
/// and unknown groups remain eligible.
pub mod presets {
    use super::*;
    use StreamReleaseQuality as Q;

    fn condition(field: StreamRankingField, value: &str) -> StreamRankingCondition {
        StreamRankingCondition::new(field, StreamRankingOperator::Is, value)
    }

    fn matches(value: &str) -> StreamRankingCondition {
        StreamRankingCondition::new(StreamRankingField::Title, StreamRankingOperator::Matches, value)
    }

    fn rule(name: &str, score: i32, conditions: Vec<StreamRankingCondition>) -> StreamRankingRule {
        StreamRankingRule {
            name: name.into(),
            score,
            conditions,
            ..StreamRankingRule::default()
        }
    }

    fn groups(name: &str, qualities: &str, names: &str, score: i32) -> StreamRankingRule {
        rule(
            name,
            score,
            vec![
                condition(StreamRankingField::Quality, qualities),
                condition(StreamRankingField::Group, names),
            ],
        )
    }

    fn group_rules() -> Vec<StreamRankingRule> {
        vec![
            groups(
                "Remux • leading groups",
                "REMUX",
                "3L,ATELiER,BiZKiT,BLURANiUM,BMF,CiNEPHiLES,FraMeSToR,PiRAMiDHEAD,PmP,WiLDCAT,ZQ",
                300,
            ),
            groups(
                "Remux • established groups",
                "REMUX",
                "NCmt,playBD,SiCFoI,SURFINBIRD,TEPES",
                200,
            ),
            groups(
                "Remux • other recommended groups",
                "REMUX",
                "12GaugeShotgun,decibeL,EPSiLON,HiFi,iFT,KRaLiMaRKo,NTb,PTP,SumVision,TOA,TRiToN",
                100,
            ),
            groups(
                "WEB • leading groups",
                "WEB_DL,WEBRIP",
                "ABBIE,AJP69,APEX,PAXA,PEXA,XEPA,BLUTONiUM,BYNDR,CMRG,CRFW,CRUD,FLUX,GNOME,HONE,KiNGS,Kitsune,MADSKY,NOSiViD,NTb,NTG,RAWR,SiC,TEPES,TheFarm,ZoroSenpai",
                300,
            ),
            groups(
                "WEB • established groups",
                "WEB_DL,WEBRIP",
                "dB,Flights,MiU,monkee,MZABI,PHOENiX,playWEB,SbR,SMURF,TOMMY,XEBEC,4KBEC,CEBEX",
                200,
            ),
            groups(
                "WEB • other recommended groups",
                "WEB_DL,WEBRIP",
                "BLOOM,Dooky,GNOMiSSiON,NINJACENTRAL,NPMS,ROCCaT,SiGMA,SLiGNOME,SwAgLaNdEr",
                100,
            ),
            groups(
                "Blu-ray • leading groups",
                "BLURAY",
                "ATELiER,BBQ,BMF,c0kE,Chotab,CRiSC,CtrlHD,D-Z0N3,Dariush,decibeL,DON,EbP,EDPH,Geek,LolHD,NCmt,PTer,TayTO,TDD,TnP,VietHD,ZQ,ZoroSenpai,MainFrame,W4NK3R",
                250,
            ),
        ]
    }

    const COMPRESSED_GROUPS: &str = "aXXo,MeGusta,mSD,mHD,nHD,nSD,YIFY,YTS";
    const UPSCALE_PATTERN: &str = "(?:^|[ ._-])(?:upscaled?|ai[ ._-]?enhanced|ai[ ._-]?upscale)(?:$|[ ._-])";

    fn base_rules() -> Vec<StreamRankingRule> {
        let mut rules = group_rules();
        rules.extend([
            StreamRankingRule {
                action: StreamRankingAction::Exclude,
                minimum_remaining: 5,
                ..rule(
                    "Avoid heavily compressed groups when alternatives exist",
                    100,
                    vec![condition(StreamRankingField::Group, COMPRESSED_GROUPS)],
                )
            },
            StreamRankingRule {
                action: StreamRankingAction::Exclude,
                minimum_remaining: 5,
                ..rule(
                    "Avoid labelled upscales when alternatives exist",
                    100,
                    vec![matches(UPSCALE_PATTERN)],
                )
            },
            rule(
                "Heavily compressed release group",
                -1000,
                vec![condition(StreamRankingField::Group, COMPRESSED_GROUPS)],
            ),
            rule(
                "Repack / proper",
                15,
                vec![matches("(?:^|[ ._-])(?:repack[0-9]*|proper[0-9]*)(?:$|[ ._-])")],
            ),
            rule(
                "Hybrid HDR / Dolby Vision",
                10,
                vec![condition(StreamRankingField::Visual, "HDR_DV")],
            ),
            rule(
                "Lossless / immersive audio",
                10,
                vec![condition(StreamRankingField::Audio, "ATMOS,TRUEHD,DTS_HD")],
            ),
            rule("Upscale / AI label", -500, vec![matches(UPSCALE_PATTERN)]),
        ]);
        rules
    }

    fn tier(name: &str, resolution: i32, qualities: &[Q]) -> StreamRankingTier {
        StreamRankingTier {
            name: name.into(),
            resolutions: vec![resolution],
            qualities: qualities.to_vec(),
        }
    }

    const HD: [Q; 5] = [Q::Remux, Q::Bluray, Q::WebDl, Q::Webrip, Q::Hdtv];

    fn quality_tiers() -> Vec<StreamRankingTier> {
        vec![
            tier("4K remux", 2160, &[Q::Remux]),
            tier("4K Blu-ray encode", 2160, &[Q::Bluray]),
            tier("1080p remux", 1080, &[Q::Remux]),
            tier("4K WEB-DL", 2160, &[Q::WebDl]),
            tier("4K WEBRip", 2160, &[Q::Webrip]),
            tier("1080p Blu-ray encode", 1080, &[Q::Bluray]),
            tier("1080p WEB-DL", 1080, &[Q::WebDl]),
            tier("1080p WEBRip", 1080, &[Q::Webrip]),
            tier("720p and HD", 720, &HD),
            StreamRankingTier {
                name: "Other known HD".into(),
                resolutions: vec![2160, 1440, 1080],
                qualities: HD.to_vec(),
            },
        ]
    }

    fn balanced() -> StreamRankingProfile {
        StreamRankingProfile {
            name: "Balanced".into(),
            tiers: quality_tiers(),
            preferred_movie_size_gb: 30.0,
            preferred_episode_size_gb: 5.0,
            rules: base_rules(),
            top_per_bucket: 3,
            ..StreamRankingProfile::default()
        }
    }

    fn best() -> StreamRankingProfile {
        StreamRankingProfile {
            name: "Best Quality".into(),
            preferred_movie_size_gb: 0.0,
            preferred_episode_size_gb: 0.0,
            top_per_bucket: 4,
            sort: vec![
                StreamRankingSort::new(StreamRankingKey::Tier),
                StreamRankingSort::new(StreamRankingKey::Score),
                StreamRankingSort::new(StreamRankingKey::Language),
                StreamRankingSort::new(StreamRankingKey::Size),
            ],
            ..balanced()
        }
    }

    fn smaller() -> StreamRankingProfile {
        let mut rules = base_rules();
        rules.push(rule(
            "Efficient video codec",
            30,
            vec![condition(StreamRankingField::Codec, "HEVC,AV1")],
        ));
        StreamRankingProfile {
            name: "Smaller Files".into(),
            preferred_movie_size_gb: 12.0,
            preferred_episode_size_gb: 2.0,
            top_per_bucket: 2,
            tiers: vec![
                tier("1080p WEB-DL", 1080, &[Q::WebDl]),
                tier("1080p WEBRip", 1080, &[Q::Webrip]),
                tier("1080p Blu-ray encode", 1080, &[Q::Bluray]),
                tier("4K WEB-DL", 2160, &[Q::WebDl]),
                tier("4K WEBRip", 2160, &[Q::Webrip]),
                tier("720p and HD", 720, &HD),
                tier("1080p remux", 1080, &[Q::Remux]),
                tier("4K Blu-ray encode", 2160, &[Q::Bluray]),
                tier("4K remux", 2160, &[Q::Remux]),
            ],
            rules,
            ..balanced()
        }
    }

    fn hd_sdr() -> StreamRankingProfile {
        let smaller = smaller();
        let mut tiers = vec![
            tier("1080p WEB-DL", 1080, &[Q::WebDl]),
            tier("1080p Blu-ray encode", 1080, &[Q::Bluray]),
            tier("1080p WEBRip", 1080, &[Q::Webrip]),
            tier("720p and HD", 720, &[Q::WebDl, Q::Bluray, Q::Webrip, Q::Hdtv]),
        ];
        tiers.extend(quality_tiers());
        // Preferences rather than filters: keep alternatives when a release has no SDR label.
        let mut sort = vec![StreamRankingSort::new(StreamRankingKey::Score)];
        sort.extend(
            smaller
                .sort
                .iter()
                .copied()
                .filter(|sort| sort.key != StreamRankingKey::Score),
        );
        let mut rules = base_rules();
        rules.extend([
            rule(
                "Prefer HD without HDR or Dolby Vision labels",
                3000,
                vec![
                    StreamRankingCondition::new(
                        StreamRankingField::Resolution,
                        StreamRankingOperator::AtLeast,
                        "720",
                    ),
                    StreamRankingCondition::new(
                        StreamRankingField::Resolution,
                        StreamRankingOperator::AtMost,
                        "1080",
                    ),
                    condition(StreamRankingField::Visual, "NO_HDR_LABEL"),
                ],
            ),
            rule(
                "Prefer AVC video",
                30,
                vec![condition(StreamRankingField::Codec, "AVC")],
            ),
            rule(
                "Prefer AAC or Dolby Digital Plus audio",
                20,
                vec![condition(StreamRankingField::Audio, "AAC,DDP")],
            ),
        ]);
        StreamRankingProfile {
            name: "1080p / SDR".into(),
            tiers,
            sort,
            rules,
            ..smaller
        }
    }

    /// `StreamRankingPresets.profile`.
    pub fn profile(preset: StreamRankingPreset) -> StreamRankingProfile {
        match preset {
            StreamRankingPreset::BestQuality => best(),
            StreamRankingPreset::SmallerFiles => smaller(),
            StreamRankingPreset::HdSdr => hd_sdr(),
            _ => balanced(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_preset_is_a_valid_profile() {
        for preset in [
            StreamRankingPreset::Balanced,
            StreamRankingPreset::BestQuality,
            StreamRankingPreset::SmallerFiles,
            StreamRankingPreset::HdSdr,
        ] {
            presets::profile(preset).validate().unwrap();
        }
        assert_eq!(
            presets::profile(StreamRankingPreset::HdSdr).sort[0].key,
            StreamRankingKey::Score
        );
        assert_eq!(presets::profile(StreamRankingPreset::HdSdr).tiers.len(), 14);
    }

    #[test]
    fn a_preferred_language_leads_a_built_in_preset() {
        let settings = StreamRankingSettings {
            preset: StreamRankingPreset::Balanced,
            preferred_language: "ja".into(),
            ..Default::default()
        };
        let profile = settings.profile().unwrap();
        assert_eq!(profile.preferred_languages, ["ja"]);
        assert_eq!(profile.sort[0].key, StreamRankingKey::Language);
        assert_eq!(
            profile
                .sort
                .iter()
                .filter(|sort| sort.key == StreamRankingKey::Language)
                .count(),
            1
        );
        assert!(StreamRankingSettings::default().profile().is_none());
        assert!(
            StreamRankingSettings {
                preferred_language: "xx".into(),
                ..Default::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            StreamRankingSettings {
                preset: StreamRankingPreset::Custom,
                ..Default::default()
            }
            .validate()
            .is_err()
        );
    }

    #[test]
    fn json_uses_upstream_names() {
        let json =
            serde_json::to_value(StreamRankingSort::ascending(StreamRankingKey::SizePreference)).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"key": "SIZE_PREFERENCE", "descending": false})
        );
        let quality: StreamReleaseQuality = serde_json::from_str("\"WEB_DL\"").unwrap();
        assert_eq!(quality, StreamReleaseQuality::WebDl);
        let settings: StreamRankingSettings = serde_json::from_str(r#"{"preset":"HD_SDR"}"#).unwrap();
        assert_eq!(settings.preset, StreamRankingPreset::HdSdr);
    }

    #[test]
    fn rule_errors_name_the_rule() {
        let profile = StreamRankingProfile {
            rules: vec![StreamRankingRule {
                name: "Mine".into(),
                conditions: vec![StreamRankingCondition::new(
                    StreamRankingField::SizeGb,
                    StreamRankingOperator::Contains,
                    "2",
                )],
                ..Default::default()
            }],
            ..Default::default()
        };
        assert_eq!(
            profile.validate().unwrap_err(),
            "Rule 1 (Mine): Operator is not supported for this field"
        );
    }
}
