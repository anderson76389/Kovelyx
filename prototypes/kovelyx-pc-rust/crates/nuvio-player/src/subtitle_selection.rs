//! Port of NuvioDesktop's `SubtitleSelectionModel.kt` and `buildPlayerControlSubtitleSelection`
//! for container and addon subtitle tracks.

use nuvio_core::MpvTrack;
use nuvio_core::streams::AddonSubtitle;
use serde::Serialize;
use serde_json::{Map, Value};

use crate::languages::{language_label, normalize_language_code};

pub const OFF_LANGUAGE_KEY: &str = "__off__";
pub const UNKNOWN_LANGUAGE_KEY: &str = "__unknown__";

const BRAZILIAN_PORTUGUESE_HINTS: &[&str] = &[
    "pt-br",
    "pt_br",
    "pob",
    "brazilian",
    "brazil",
    "brasil",
    "brasileiro",
    "(br)",
];
const EUROPEAN_PORTUGUESE_HINTS: &[&str] = &[
    "pt-pt", "pt_pt", "portugal", "european", "europeu", "iberian", "(eu)",
];
const LATIN_AMERICAN_SPANISH_HINTS: &[&str] = &[
    "es-419",
    "es_419",
    "es-la",
    "es-lat",
    "latino",
    "latinoamerica",
    "latam",
    "latin america",
];
const CASTILIAN_SPANISH_HINTS: &[&str] = &[
    "es-es",
    "es_es",
    "castilian",
    "castellano",
    "spain",
    "españa",
    "espana",
    "iberian",
];

/// UI strings used by the selection (English, as in NuvioDesktop's default `strings.xml`).
#[derive(Debug, Clone)]
pub struct SubtitleSelectionLabels {
    pub none: String,
    pub unknown: String,
    pub built_in: String,
    pub forced: String,
}

impl Default for SubtitleSelectionLabels {
    fn default() -> Self {
        Self {
            none: "None".into(),
            unknown: "Unknown".into(),
            built_in: "Built-in".into(),
            forced: "Forced".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SubtitleLanguageItem {
    pub key: String,
    pub label: String,
    pub count: usize,
    pub is_selected: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SubtitleOptionItem {
    pub id: String,
    pub language_key: String,
    pub kind: String,
    pub index: i32,
    pub source_label: String,
    pub title: String,
    pub metadata: String,
    pub format_badge: String,
    pub is_selected: bool,
    pub is_auto_synced: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SubtitleSelection {
    pub languages: Vec<SubtitleLanguageItem>,
    pub options: Vec<SubtitleOptionItem>,
    pub selected_language_key: String,
    pub selected_option_id: String,
}

/// The preferred subtitle languages the player list follows (`preferredSubtitleTargetsForSettings`)
/// and the "Show Only Preferred Languages" switch.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LanguagePreferences {
    pub targets: Vec<String>,
    pub show_only: bool,
}

/// `toPreferredSubtitleKey`.
fn preferred_subtitle_key(language: &str) -> Option<String> {
    let normalized = normalize_language_code(language)?;
    if normalized == crate::languages::subtitle_option::NONE
        || normalized == crate::languages::subtitle_option::FORCED
    {
        return None;
    }
    Some(subtitle_language_key(&normalized)).filter(|key| key != UNKNOWN_LANGUAGE_KEY)
}

/// `subtitleLanguageKey(language)` from upstream.
pub fn subtitle_language_key(language: &str) -> String {
    let Some(normalized) = normalize_language_code(language) else {
        return UNKNOWN_LANGUAGE_KEY.into();
    };
    match normalized.as_str() {
        "und" | "unk" | "unknown" => UNKNOWN_LANGUAGE_KEY.into(),
        "pt-br" | "es-419" => normalized,
        _ => match normalized.split('-').next() {
            Some(primary) if !primary.is_empty() => primary.into(),
            _ => UNKNOWN_LANGUAGE_KEY.into(),
        },
    }
}

/// `SubtitleTrack.subtitleLanguageKey()`: regional hints in the label/language/id refine
/// Portuguese and Spanish tracks.
pub fn track_language_key(track: &MpvTrack) -> String {
    let key = subtitle_language_key(&track.language);
    let haystack = format!("{} {} {}", track.label, track.language, track.id).to_lowercase();
    let has_any = |hints: &[&str]| hints.iter().any(|hint| haystack.contains(hint));
    match key.as_str() {
        "pt" if has_any(BRAZILIAN_PORTUGUESE_HINTS) && !has_any(EUROPEAN_PORTUGUESE_HINTS) => "pt-br".into(),
        "es" if has_any(LATIN_AMERICAN_SPANISH_HINTS) && !has_any(CASTILIAN_SPANISH_HINTS) => "es-419".into(),
        _ => key,
    }
}

/// `subtitleFormatBadgeForCodec`.
pub fn format_badge_for_codec(codec: &str) -> &'static str {
    match codec.trim().to_lowercase().as_str() {
        "ass" | "ssa" => "ASS",
        "hdmv_pgs_subtitle" | "pgssub" => "PGS",
        "dvd_subtitle" | "dvdsub" => "VobSub",
        "dvb_subtitle" | "dvbsub" => "DVB",
        _ => "",
    }
}

/// `SubtitleSelectionOption.BuiltIn.id`.
pub fn built_in_option_id(track: &MpvTrack) -> String {
    format!("internal:{}:{}", track.index, track.id)
}

fn language_item_label(key: &str, labels: &SubtitleSelectionLabels) -> String {
    match key {
        OFF_LANGUAGE_KEY => labels.none.clone(),
        UNKNOWN_LANGUAGE_KEY => labels.unknown.clone(),
        _ => language_label(key).map_or_else(|| labels.unknown.clone(), str::to_string),
    }
}

/// `localizedTrackDisplayName(label, language, index)`.
fn track_display_name(track: &MpvTrack, labels: &SubtitleSelectionLabels) -> String {
    if !track.label.trim().is_empty() {
        return track.label.clone();
    }
    if !track.language.trim().is_empty() {
        return language_label(&track.language).map_or_else(|| labels.unknown.clone(), str::to_string);
    }
    format!("Track {}", track.index + 1)
}

impl SubtitleSelection {
    /// Builds the selection from libmpv's subtitle tracks; the selected track is the one mpv
    /// reports as selected (the native player is the single source of truth here).
    pub fn build(tracks: &[MpvTrack], labels: &SubtitleSelectionLabels) -> Self {
        Self::with_addons(tracks, labels, &[], None, &LanguagePreferences::default())
    }

    pub fn with_addons(
        tracks: &[MpvTrack],
        labels: &SubtitleSelectionLabels,
        addons: &[AddonSubtitle],
        active: Option<usize>,
        preferences: &LanguagePreferences,
    ) -> Self {
        let managed = active.is_some();
        let active = active.filter(|index| {
            *index < addons.len() && tracks.iter().any(|track| track.external && track.selected)
        });
        let tracks: Vec<_> = tracks
            .iter()
            .filter(|track| !managed || !track.external)
            .collect();
        let selected = tracks.iter().copied().find(|track| track.selected);
        let mut selected_language_key =
            selected.map_or_else(|| OFF_LANGUAGE_KEY.to_string(), track_language_key);
        let mut selected_option_id = selected.map(built_in_option_id).unwrap_or_default();
        if let Some(index) = active {
            selected_language_key = subtitle_language_key(&addons[index].language);
            selected_option_id = format!("addon:{index}");
        }

        // `visibleAddonSubtitles`: "Show Only Preferred Languages" hides add-on subtitles in other
        // known languages, except the selected one.
        let addon_keys: Vec<_> = addons
            .iter()
            .map(|item| subtitle_language_key(&item.language))
            .collect();
        let visible: Vec<bool> = addons
            .iter()
            .enumerate()
            .map(|(index, item)| {
                !preferences.show_only
                    || preferences.targets.is_empty()
                    || active == Some(index)
                    || addon_keys[index] == UNKNOWN_LANGUAGE_KEY
                    || preferences.targets.iter().any(|target| {
                        crate::subtitle_matching::matches_language_code(Some(&item.language), target)
                    })
            })
            .collect();

        // `buildSubtitleLanguageItems`: insertion-ordered counts, sorted by preferred order, then
        // by key with unknown last.
        let mut counts: Vec<(String, usize)> = Vec::new();
        for key in tracks.iter().map(|track| track_language_key(track)).chain(
            addon_keys
                .iter()
                .zip(&visible)
                .filter(|(_, visible)| **visible)
                .map(|(key, _)| key.clone()),
        ) {
            match counts.iter_mut().find(|(existing, _)| *existing == key) {
                Some((_, count)) => *count += 1,
                None => counts.push((key, 1)),
            }
        }
        let mut preferred_order: Vec<String> = Vec::new();
        for key in preferences
            .targets
            .iter()
            .filter_map(|it| preferred_subtitle_key(it))
        {
            if !preferred_order.contains(&key) {
                preferred_order.push(key);
            }
        }
        if preferences.show_only && !preferred_order.is_empty() {
            counts.retain(|(key, _)| {
                preferred_order.contains(key) || *key == selected_language_key || key == UNKNOWN_LANGUAGE_KEY
            });
        }
        counts.sort_by(|(left, _), (right, _)| {
            let rank = |key: &str| {
                let preferred = preferred_order
                    .iter()
                    .position(|it| it == key)
                    .unwrap_or(usize::MAX);
                let name = if key == UNKNOWN_LANGUAGE_KEY {
                    "\u{FFFF}".to_string()
                } else {
                    key.to_string()
                };
                (preferred, name)
            };
            rank(left).cmp(&rank(right))
        });

        let mut languages = vec![SubtitleLanguageItem {
            key: OFF_LANGUAGE_KEY.into(),
            label: labels.none.clone(),
            count: 0,
            is_selected: selected_language_key == OFF_LANGUAGE_KEY,
        }];
        let mut options = Vec::new();
        for (key, count) in counts {
            languages.push(SubtitleLanguageItem {
                label: language_item_label(&key, labels),
                count,
                is_selected: key == selected_language_key,
                key: key.clone(),
            });
            for track in tracks
                .iter()
                .copied()
                .filter(|track| track_language_key(track) == key)
            {
                let id = built_in_option_id(track);
                options.push(SubtitleOptionItem {
                    is_selected: id == selected_option_id,
                    id,
                    language_key: key.clone(),
                    kind: "builtIn".into(),
                    index: track.index,
                    source_label: labels.built_in.clone(),
                    title: track_display_name(track, labels),
                    metadata: if track.forced {
                        labels.forced.clone()
                    } else {
                        String::new()
                    },
                    format_badge: format_badge_for_codec(&track.codec).into(),
                    is_auto_synced: false,
                });
            }
            for (index, item) in addons
                .iter()
                .enumerate()
                .filter(|(index, _)| visible[*index] && addon_keys[*index] == key)
            {
                let language = language_item_label(&key, labels);
                let title = item.title.clone().unwrap_or_else(|| language.clone());
                let metadata = item
                    .label
                    .clone()
                    .unwrap_or_else(|| format!("{language} ({})", item.source));
                let path = item
                    .url
                    .split(['?', '#'])
                    .next()
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                options.push(SubtitleOptionItem {
                    id: format!("addon:{index}"),
                    language_key: key.clone(),
                    kind: "addon".into(),
                    index: index as i32,
                    source_label: item.source.clone(),
                    metadata: if metadata == title {
                        String::new()
                    } else {
                        metadata
                    },
                    title,
                    format_badge: if path.ends_with(".ass") || path.ends_with(".ssa") {
                        "ASS".into()
                    } else {
                        String::new()
                    },
                    is_selected: active == Some(index),
                    is_auto_synced: false,
                });
            }
        }

        Self {
            languages,
            options,
            selected_language_key,
            selected_option_id,
        }
    }

    /// Fields shared by the standalone GPUI subtitle panel and the profile playback session.
    pub fn to_controls_fields(&self) -> Map<String, Value> {
        let mut fields = Map::new();
        fields.insert(
            "subtitleLanguageItems".into(),
            serde_json::to_value(&self.languages).unwrap_or(Value::Array(Vec::new())),
        );
        fields.insert(
            "subtitleOptionItems".into(),
            serde_json::to_value(&self.options).unwrap_or(Value::Array(Vec::new())),
        );
        fields.insert(
            "selectedSubtitleLanguageKey".into(),
            Value::String(self.selected_language_key.clone()),
        );
        fields.insert(
            "selectedSubtitleOptionId".into(),
            Value::String(self.selected_option_id.clone()),
        );
        fields
    }
}

/// A cheap structural signature of the track lists, used to emit
/// [`nuvio_core::PlayerEvent::TracksChanged`] only when something visible changed.
pub fn tracks_signature(audio: &[MpvTrack], subtitles: &[MpvTrack]) -> String {
    let mut signature = String::new();
    for (kind, tracks) in [("a", audio), ("s", subtitles)] {
        for track in tracks {
            signature.push_str(&format!(
                "{kind}\u{1}{}\u{1}{}\u{1}{}\u{1}{}\u{1}{}\u{1}{}\u{1}{}\u{2}",
                track.index, track.id, track.label, track.language, track.codec, track.selected, track.forced
            ));
        }
    }
    signature
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(index: i32, id: &str, label: &str, language: &str, codec: &str, selected: bool) -> MpvTrack {
        MpvTrack {
            index,
            id: id.into(),
            label: label.into(),
            language: language.into(),
            codec: codec.into(),
            selected,
            forced: false,
            external: false,
        }
    }

    #[test]
    fn language_keys_follow_upstream_rules() {
        assert_eq!(subtitle_language_key("eng"), "en");
        assert_eq!(subtitle_language_key("pt-BR"), "pt-br");
        assert_eq!(subtitle_language_key("de-AT"), "de");
        assert_eq!(subtitle_language_key("und"), UNKNOWN_LANGUAGE_KEY);
        assert_eq!(subtitle_language_key(""), UNKNOWN_LANGUAGE_KEY);
        let brazilian = track(0, "3", "Portuguese (Brazilian)", "por", "subrip", false);
        assert_eq!(track_language_key(&brazilian), "pt-br");
        let european = track(1, "4", "Portuguese (European)", "por", "subrip", false);
        assert_eq!(track_language_key(&european), "pt");
    }

    #[test]
    fn builds_languages_and_options_with_off_first() {
        let tracks = vec![
            track(0, "3", "English (SRT)", "eng", "subrip", false),
            track(1, "4", "", "und", "ass", false),
            track(2, "5", "Portuguese", "por", "hdmv_pgs_subtitle", false),
        ];
        let selection = SubtitleSelection::build(&tracks, &SubtitleSelectionLabels::default());
        let keys: Vec<_> = selection.languages.iter().map(|item| item.key.as_str()).collect();
        assert_eq!(keys, ["__off__", "en", "pt", "__unknown__"]);
        assert_eq!(selection.languages[0].label, "None");
        assert!(selection.languages[0].is_selected);
        assert_eq!(selection.languages[1].label, "English");
        assert_eq!(selection.languages[3].label, "Unknown");
        assert_eq!(selection.selected_language_key, OFF_LANGUAGE_KEY);
        assert_eq!(selection.selected_option_id, "");

        assert_eq!(selection.options.len(), 3);
        assert_eq!(selection.options[0].id, "internal:0:3");
        assert_eq!(selection.options[0].kind, "builtIn");
        assert_eq!(selection.options[0].source_label, "Built-in");
        assert_eq!(selection.options[1].format_badge, "PGS");
        assert_eq!(selection.options[2].title, "Unknown");
        assert_eq!(selection.options[2].format_badge, "ASS");
    }

    #[test]
    fn selected_track_drives_selected_keys() {
        let tracks = vec![
            track(0, "3", "English", "eng", "subrip", false),
            track(1, "4", "English SDH", "eng", "subrip", true),
        ];
        let selection = SubtitleSelection::build(&tracks, &SubtitleSelectionLabels::default());
        assert_eq!(selection.selected_language_key, "en");
        assert_eq!(selection.selected_option_id, "internal:1:4");
        assert_eq!(selection.languages[1].count, 2);
        assert!(selection.languages[1].is_selected);
        assert!(!selection.languages[0].is_selected);
        assert!(selection.options[1].is_selected);
        let fields = selection.to_controls_fields();
        assert_eq!(selection.languages[1].key, "en");
        assert_eq!(fields["selectedSubtitleLanguageKey"], "en");
        assert_eq!(fields["selectedSubtitleOptionId"], "internal:1:4");
        assert_eq!(fields["subtitleOptionItems"][1]["isSelected"], true);
        assert_eq!(fields["subtitleLanguageItems"][1]["key"], "en");
    }

    #[test]
    fn addon_indexes_survive_grouping_and_external_tracks_are_not_duplicated() {
        let mut external = track(1, "2", "temporary.srt", "", "subrip", true);
        external.external = true;
        let tracks = [track(0, "1", "English", "eng", "subrip", false), external];
        assert_eq!(
            SubtitleSelection::build(&tracks, &SubtitleSelectionLabels::default())
                .options
                .len(),
            2
        );
        let addons = ["pt", "eng"].map(|language| AddonSubtitle {
            id: language.into(),
            language: language.into(),
            display: format!("{language} (Example)"),
            source: "Example".into(),
            url: "https://example.invalid/sub.ass?private=1".into(),
            label: None,
            title: None,
        });
        let selection = SubtitleSelection::with_addons(
            &tracks,
            &SubtitleSelectionLabels::default(),
            &addons,
            Some(1),
            &LanguagePreferences::default(),
        );
        assert_eq!(selection.options.len(), 3);
        assert_eq!(selection.languages[1].count, 2);
        let selected = selection.options.iter().find(|item| item.is_selected).unwrap();
        assert_eq!(selected.index, 1);
        assert_eq!(selected.kind, "addon");
        assert_eq!(selected.format_badge, "ASS");
        assert_eq!(selection.selected_option_id, selected.id);
        assert!(
            !serde_json::to_string(&selection.to_controls_fields())
                .unwrap()
                .contains("private")
        );
    }

    #[test]
    fn preferred_languages_lead_and_show_only_hides_other_addons() {
        let tracks = [track(0, "1", "English", "eng", "subrip", false)];
        let addons = ["fr", "pt", "", "de"].map(|language| AddonSubtitle {
            id: language.into(),
            language: language.into(),
            display: format!("{language} (Example)"),
            source: "Example".into(),
            url: "https://example.invalid/sub.srt".into(),
            label: None,
            title: None,
        });
        let labels = SubtitleSelectionLabels::default();
        let preferences = LanguagePreferences {
            targets: vec!["pt".into(), "en".into()],
            show_only: false,
        };
        let keys = |selection: &SubtitleSelection| -> Vec<String> {
            selection.languages.iter().map(|it| it.key.clone()).collect()
        };
        let all = SubtitleSelection::with_addons(&tracks, &labels, &addons, None, &preferences);
        assert_eq!(
            keys(&all),
            [OFF_LANGUAGE_KEY, "pt", "en", "de", "fr", UNKNOWN_LANGUAGE_KEY]
        );
        let only = LanguagePreferences {
            show_only: true,
            ..preferences
        };
        let filtered = SubtitleSelection::with_addons(&tracks, &labels, &addons, None, &only);
        assert_eq!(
            keys(&filtered),
            [OFF_LANGUAGE_KEY, "pt", "en", UNKNOWN_LANGUAGE_KEY]
        );
        assert_eq!(filtered.options.len(), 3);
        // The selected subtitle stays visible in its own language.
        let mut external = track(1, "2", "temporary.srt", "", "subrip", true);
        external.external = true;
        let attached = [tracks[0].clone(), external];
        let selected = SubtitleSelection::with_addons(&attached, &labels, &addons, Some(3), &only);
        assert!(keys(&selected).contains(&"de".to_string()));
    }

    #[test]
    fn signature_changes_with_selection() {
        let mut tracks = vec![track(0, "3", "English", "eng", "subrip", false)];
        let before = tracks_signature(&[], &tracks);
        tracks[0].selected = true;
        assert_ne!(before, tracks_signature(&[], &tracks));
    }
}
