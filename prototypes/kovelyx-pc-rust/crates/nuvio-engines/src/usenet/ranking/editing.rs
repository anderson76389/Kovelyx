//! The backend half of `StreamRankingEditing.kt` and `RankingPreviewer.kt`: the editor's starting
//! draft, the exported file format, the preview lines and the preview itself. The list edits the
//! editor makes live in the UI (`lib/usenet/rankingEditing.ts`); validation happens on Save.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use super::engine::{GIB, StreamRankingCandidate, StreamRankingFacts, engine_for};
use super::profile::{StreamRankingKey, StreamRankingProfile, StreamRankingSettings, StreamRankingSort};
use crate::usenet::model::UsenetSort;

const MAX_IMPORT_CHARS: usize = 60_000;
/// `RankingExport.FORMAT`.
const FORMAT: &str = "nuvio.stream-ranking";
pub const NEW_PROFILE_NAME: &str = "My profile";
const NOT_A_PROFILE: &str = "This is not a Nuvio sorting profile";

/// `RankingSample`: one release of a sorting preview, its name, and its size, age and indexer when
/// given.
#[derive(Debug, Clone, PartialEq)]
pub struct RankingSample {
    pub title: String,
    pub size_gb: Option<f64>,
    pub age_days: Option<f64>,
    pub indexer: String,
}

/// `RankingPreviewRow`: a previewed release in its sorted place.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RankingPreviewRow {
    pub title: String,
    pub score: i32,
    pub tier: Option<String>,
    pub matches: Vec<String>,
    pub overflow: bool,
}

/// `RankingPreview`: the releases in sorted order, and those the profile's filters left out.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RankingPreview {
    pub results: Vec<RankingPreviewRow>,
    pub excluded: Vec<String>,
}

/// `RankingExport`: the file format NuvioTV exports and imports, so a profile moves between the
/// apps unchanged.
#[derive(Debug, Serialize, Deserialize)]
struct RankingExport {
    #[serde(default = "default_format")]
    format: String,
    #[serde(default = "default_version")]
    version: i32,
    profile: StreamRankingProfile,
}

fn default_format() -> String {
    FORMAT.to_owned()
}

fn default_version() -> i32 {
    1
}

/// `startingDraft`: the settings' sorting as an editable profile: the saved custom one, else a copy
/// of the active preset or the plain sort, under a name of its own so it never reads as the preset
/// itself.
pub fn starting_draft(settings: &StreamRankingSettings, sort: UsenetSort) -> StreamRankingProfile {
    if let Some(custom) = &settings.custom {
        return custom.clone();
    }
    StreamRankingProfile {
        name: NEW_PROFILE_NAME.to_owned(),
        ..settings.profile().unwrap_or_else(|| original(sort))
    }
}

/// `original`: NuvioTV's equivalent of the plain sort order, so editing starts from what the list
/// shows now.
pub fn original(sort: UsenetSort) -> StreamRankingProfile {
    let primary = match sort {
        UsenetSort::Quality => vec![
            StreamRankingSort::new(StreamRankingKey::Resolution),
            StreamRankingSort::new(StreamRankingKey::Size),
        ],
        UsenetSort::Largest => vec![StreamRankingSort::new(StreamRankingKey::Size)],
        UsenetSort::Smallest => vec![StreamRankingSort::ascending(StreamRankingKey::Size)],
        UsenetSort::Newest => vec![StreamRankingSort::new(StreamRankingKey::Age)],
        UsenetSort::Indexer => vec![StreamRankingSort::new(StreamRankingKey::Indexer)],
    };
    let mut sorts: Vec<StreamRankingSort> = Vec::new();
    for sort in primary.into_iter().chain([
        StreamRankingSort::new(StreamRankingKey::Indexer),
        StreamRankingSort::new(StreamRankingKey::Resolution),
        StreamRankingSort::new(StreamRankingKey::Size),
    ]) {
        if !sorts.iter().any(|known| known.key == sort.key) {
            sorts.push(sort);
        }
    }
    StreamRankingProfile {
        name: "Current sorting".to_owned(),
        top_per_bucket: 0,
        sort: sorts,
        ..StreamRankingProfile::default()
    }
}

/// `exportJson`: kotlinx's pretty print (four spaces) with every default written.
pub fn export_json(profile: &StreamRankingProfile) -> String {
    let export = RankingExport {
        format: FORMAT.to_owned(),
        version: 1,
        profile: profile.clone(),
    };
    let mut out = Vec::new();
    let formatter = serde_json::ser::PrettyFormatter::with_indent(b"    ");
    let mut serializer = serde_json::Serializer::with_formatter(&mut out, formatter);
    if export.serialize(&mut serializer).is_err() {
        return String::new();
    }
    String::from_utf8(out).unwrap_or_default()
}

/// `importJson`: a profile from an exported file's text; the error when it is not a valid one.
pub fn import_json(text: &str) -> Result<StreamRankingProfile, String> {
    if text.encode_utf16().count() > MAX_IMPORT_CHARS {
        return Err("The profile is too large".into());
    }
    let export: RankingExport = serde_json::from_str(text.trim()).map_err(|_| NOT_A_PROFILE.to_owned())?;
    if export.format != FORMAT || export.version != 1 {
        return Err(NOT_A_PROFILE.into());
    }
    export.profile.validate()?;
    Ok(export.profile)
}

/// `parseSamples`: the preview lines, one release per line: name | size in GB | age in days |
/// indexer. The error for a size or age that is not a number.
pub fn parse_samples(text: &str) -> Result<Vec<RankingSample>, String> {
    let mut samples = Vec::new();
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        let fields: Vec<&str> = line.split('|').map(str::trim).collect();
        let number = |index: usize| -> Result<Option<f64>, String> {
            let Some(value) = fields.get(index).filter(|it| !it.is_empty()) else {
                return Ok(None);
            };
            value
                .parse::<f64>()
                .ok()
                .filter(|it| it.is_finite() && *it >= 0.0)
                .map(Some)
                .ok_or_else(|| format!("\"{value}\" is not a size or age"))
        };
        samples.push(RankingSample {
            title: fields[0].to_owned(),
            size_gb: number(1)?,
            age_days: number(2)?,
            indexer: fields.get(3).map(|it| (*it).to_owned()).unwrap_or_default(),
        });
    }
    if !(1..=50).contains(&samples.len()) {
        return Err("Preview between 1 and 50 releases".into());
    }
    if !samples
        .iter()
        .all(|sample| !sample.title.is_empty() && sample.title.encode_utf16().count() <= 2048)
    {
        return Err("A release name is missing or too long".into());
    }
    Ok(samples)
}

/// `RankingPreviewer.preview`: sorts sample release names with the same engine as real results.
/// `indexer_order` is each indexer name's priority, by lowercase name.
pub fn preview(
    profile: &StreamRankingProfile,
    samples: &[RankingSample],
    media_type: &str,
    indexer_order: &HashMap<String, i32>,
    now: i64,
) -> Result<RankingPreview, String> {
    profile.validate()?;
    if media_type != "movie" && media_type != "series" {
        return Err("Choose movies or episodes".into());
    }
    let candidates = samples
        .iter()
        .enumerate()
        .map(|(index, sample)| {
            let facts = StreamRankingFacts::parse(&sample.title).with_search_facts(
                None,
                sample.size_gb.filter(|it| *it > 0.0).map(|it| (it * GIB) as i64),
                sample.age_days.map(|it| now - (it * 86_400_000.0) as i64),
                &sample.indexer,
                media_type,
            );
            StreamRankingCandidate {
                value: index,
                facts,
                key: index.to_string(),
                reliability: 1,
                indexer_order: indexer_order
                    .get(&sample.indexer.to_lowercase())
                    .copied()
                    .unwrap_or(i32::MAX),
            }
        })
        .collect();
    let results = engine_for(profile)?.rank(candidates, now);
    let kept: std::collections::HashSet<usize> = results.iter().map(|it| it.candidate.value).collect();
    Ok(RankingPreview {
        results: results
            .into_iter()
            .map(|it| RankingPreviewRow {
                title: it.candidate.facts.title,
                score: it.score,
                tier: it.tier,
                matches: it.matches,
                overflow: it.overflow,
            })
            .collect(),
        excluded: samples
            .iter()
            .enumerate()
            .filter(|(index, _)| !kept.contains(index))
            .map(|(_, sample)| sample.title.clone())
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usenet::ranking::profile::{
        StreamRankingAction, StreamRankingCondition, StreamRankingField, StreamRankingOperator,
        StreamRankingPreset, StreamRankingRule,
    };

    /// `StreamRankingEditing.defaultSamples`.
    const DEFAULT_SAMPLES: &str = "Movie.2025.2160p.UHD.BluRay.REMUX.HDR.TrueHD.Atmos-FraMeSToR | 65 | 120
Movie.2025.1080p.BluRay.REMUX-CiNEPHiLES | 18 | 90
Movie.2025.2160p.WEB-DL.DDP.HDR-FLUX | 16 | 20
Movie.2025.2160p.WEB-DL-Unknown | 8 | 100
Movie.2025.1080p.WEB-DL.HEVC-NTb | 4 | 5
Movie.2025.720p.WEBRip-Other | 1 | 2";

    #[test]
    fn the_draft_starts_from_what_the_list_shows() {
        let plain = starting_draft(&StreamRankingSettings::default(), UsenetSort::Smallest);
        assert_eq!(plain.name, NEW_PROFILE_NAME);
        assert_eq!(plain.top_per_bucket, 0);
        let keys: Vec<_> = plain.sort.iter().map(|it| (it.key, it.descending)).collect();
        assert_eq!(
            keys,
            [
                (StreamRankingKey::Size, false),
                (StreamRankingKey::Indexer, true),
                (StreamRankingKey::Resolution, true),
            ]
        );
        let preset = StreamRankingSettings {
            preset: StreamRankingPreset::BestQuality,
            ..Default::default()
        };
        let draft = starting_draft(&preset, UsenetSort::Quality);
        assert_eq!(draft.name, NEW_PROFILE_NAME);
        assert_eq!(draft.tiers, preset.profile().unwrap().tiers);
        let custom = StreamRankingProfile {
            name: "Mine".into(),
            ..Default::default()
        };
        let saved = StreamRankingSettings {
            preset: StreamRankingPreset::Custom,
            custom: Some(custom.clone()),
            ..Default::default()
        };
        assert_eq!(starting_draft(&saved, UsenetSort::Quality), custom);
    }

    #[test]
    fn an_export_imports_unchanged_and_foreign_text_is_refused() {
        let profile = StreamRankingProfile {
            name: "Mine".into(),
            rules: vec![StreamRankingRule {
                name: "No cams".into(),
                action: StreamRankingAction::Exclude,
                conditions: vec![StreamRankingCondition::new(
                    StreamRankingField::Quality,
                    StreamRankingOperator::Is,
                    "CAM",
                )],
                ..Default::default()
            }],
            ..Default::default()
        };
        let text = export_json(&profile);
        assert!(text.starts_with("{\n    \"format\": \"nuvio.stream-ranking\",\n    \"version\": 1,"));
        assert_eq!(import_json(&text).unwrap(), profile);
        assert_eq!(import_json("{}").unwrap_err(), NOT_A_PROFILE);
        assert_eq!(
            import_json(r#"{"format": "other", "profile": {}}"#).unwrap_err(),
            NOT_A_PROFILE
        );
        assert_eq!(
            import_json(&" ".repeat(60_001)).unwrap_err(),
            "The profile is too large"
        );
        let invalid = text.replace("\"name\": \"Mine\"", "\"name\": \"\"");
        assert!(import_json(&invalid).is_err());
    }

    #[test]
    fn preview_lines_are_checked() {
        let samples = parse_samples(DEFAULT_SAMPLES).unwrap();
        assert_eq!(samples.len(), 6);
        assert_eq!(samples[0].size_gb, Some(65.0));
        assert_eq!(samples[0].age_days, Some(120.0));
        let one = parse_samples("A.Release | | 3 | Indexer A\n\n").unwrap();
        assert_eq!(
            one,
            [RankingSample {
                title: "A.Release".into(),
                size_gb: None,
                age_days: Some(3.0),
                indexer: "Indexer A".into(),
            }]
        );
        assert_eq!(
            parse_samples("A | big").unwrap_err(),
            "\"big\" is not a size or age"
        );
        assert_eq!(
            parse_samples("A | -1").unwrap_err(),
            "\"-1\" is not a size or age"
        );
        assert_eq!(
            parse_samples("  \n").unwrap_err(),
            "Preview between 1 and 50 releases"
        );
        assert_eq!(
            parse_samples(" | 3").unwrap_err(),
            "A release name is missing or too long"
        );
    }

    #[test]
    fn the_preview_sorts_like_real_results_and_lists_what_filters_left_out() {
        let mut profile = original(UsenetSort::Largest);
        profile.rules.push(StreamRankingRule {
            name: "No 720p".into(),
            action: StreamRankingAction::Exclude,
            conditions: vec![StreamRankingCondition::new(
                StreamRankingField::Resolution,
                StreamRankingOperator::Is,
                "720",
            )],
            ..Default::default()
        });
        let samples = parse_samples(DEFAULT_SAMPLES).unwrap();
        let preview = preview(&profile, &samples, "movie", &HashMap::new(), 1_700_000_000_000).unwrap();
        let titles: Vec<_> = preview.results.iter().map(|row| row.title.as_str()).collect();
        assert_eq!(
            titles[0],
            "Movie.2025.2160p.UHD.BluRay.REMUX.HDR.TrueHD.Atmos-FraMeSToR"
        );
        assert_eq!(titles.len(), 5);
        assert_eq!(preview.excluded, ["Movie.2025.720p.WEBRip-Other"]);
        assert_eq!(
            super::preview(&profile, &samples, "anime", &HashMap::new(), 0).unwrap_err(),
            "Choose movies or episodes"
        );
    }
}
