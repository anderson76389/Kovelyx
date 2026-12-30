//! Port of `PersistedPlayerTrackPreference`, `inferForcedSubtitleTrack`,
//! `findPersistedAudioTrackIndex`, `findPersistedAddonSubtitle`,
//! `findPersistedSubtitleTrackIndex` and `persistedAddonSubtitleUrlForItem`
//! (`PlayerTrackPreferenceStorage.kt`, `PlayerLanguagePreferences.kt`, `PlayerTrackSelection.kt`
//! at `3bc13a527`).

use serde::{Deserialize, Serialize};

use super::{AddonSubtitle, Track, addon_matches_language};
use crate::languages::{normalize_language_code, subtitle_option};
use crate::subtitle_matching as matching;

/// `PersistedSubtitleSelectionType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum PersistedSubtitleType {
    Internal,
    Addon,
    Disabled,
}

/// `PersistedPlayerTrackPreference`, stored per profile and content id.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PersistedTrackPreference {
    pub subtitle_type: Option<PersistedSubtitleType>,
    pub subtitle_language: Option<String>,
    pub subtitle_name: Option<String>,
    pub subtitle_track_id: Option<String>,
    pub subtitle_is_forced: Option<bool>,
    pub addon_subtitle_id: Option<String>,
    pub addon_subtitle_url: Option<String>,
    pub addon_subtitle_item_id: Option<String>,
    pub addon_subtitle_addon_name: Option<String>,
    pub audio_language: Option<String>,
    pub audio_name: Option<String>,
    pub audio_track_id: Option<String>,
}

impl PersistedTrackPreference {
    /// Whether any stored preference field is populated (matching `PlayerTrackPreferenceStorage.load`).
    pub fn is_empty(&self) -> bool {
        let non_blank = |value: &Option<String>| value.as_deref().is_some_and(|s| !s.trim().is_empty());
        self.subtitle_type.is_none()
            && !non_blank(&self.subtitle_language)
            && !non_blank(&self.subtitle_name)
            && !non_blank(&self.subtitle_track_id)
            && !non_blank(&self.addon_subtitle_id)
            && !non_blank(&self.addon_subtitle_url)
            && !non_blank(&self.addon_subtitle_item_id)
            && !non_blank(&self.addon_subtitle_addon_name)
            && !non_blank(&self.audio_language)
            && !non_blank(&self.audio_name)
            && !non_blank(&self.audio_track_id)
    }

    pub fn has_audio_preference(&self) -> bool {
        let non_blank = |value: &Option<String>| value.as_deref().is_some_and(|s| !s.trim().is_empty());
        non_blank(&self.audio_track_id) || non_blank(&self.audio_language) || non_blank(&self.audio_name)
    }
}

/// `subtitlePreferenceItemId` (`"$videoId|${season ?: -1}|${episode ?: -1}"`).
pub fn subtitle_preference_item_id(video_id: &str, season: Option<i32>, episode: Option<i32>) -> String {
    format!("{video_id}|{}|{}", season.unwrap_or(-1), episode.unwrap_or(-1))
}

/// Port of `inferForcedSubtitleTrack`.
pub fn infer_forced_subtitle_track(
    label: Option<&str>,
    language: Option<&str>,
    track_id: Option<&str>,
    has_forced_flag: bool,
) -> bool {
    if has_forced_flag {
        return true;
    }
    if language.and_then(normalize_language_code).as_deref() == Some(subtitle_option::FORCED) {
        return true;
    }
    let text = [label, language, track_id]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    if text.contains("forced") {
        return true;
    }
    text.contains("songs") && text.contains("sign")
}

/// Port of `findPersistedAudioTrackIndex`: returns the matching position in `tracks`.
pub fn find_persisted_audio_track(tracks: &[Track], preference: &PersistedTrackPreference) -> Option<usize> {
    let target_id = preference
        .audio_track_id
        .as_deref()
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty());
    let target_name = preference
        .audio_name
        .as_deref()
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty());
    let target_language = preference
        .audio_language
        .as_deref()
        .and_then(normalize_language_code);

    let strict_candidates: Vec<usize> = (0..tracks.len())
        .filter(|&index| {
            target_language.as_ref().is_none_or(|target| {
                tracks[index]
                    .language
                    .as_deref()
                    .and_then(normalize_language_code)
                    .as_deref()
                    == Some(target.as_str())
            })
        })
        .collect();

    if let Some(ref target_id) = target_id
        && let Some(&pos) = strict_candidates.iter().find(|&&index| {
            tracks[index].id.trim().to_lowercase() == *target_id
                && target_name.as_ref().is_none_or(|name| {
                    tracks[index]
                        .label
                        .as_deref()
                        .unwrap_or_default()
                        .trim()
                        .to_lowercase()
                        .contains(name.as_str())
                })
        })
    {
        return Some(pos);
    }

    if let Some(ref target_name) = target_name {
        if let Some(&pos) = strict_candidates.iter().find(|&&index| {
            tracks[index]
                .label
                .as_deref()
                .unwrap_or_default()
                .trim()
                .to_lowercase()
                == *target_name
        }) {
            return Some(pos);
        }
        if let Some(&pos) = strict_candidates.iter().find(|&&index| {
            tracks[index]
                .label
                .as_deref()
                .unwrap_or_default()
                .trim()
                .to_lowercase()
                .contains(target_name.as_str())
        }) {
            return Some(pos);
        }
    }

    let target_language = target_language?;
    let language_candidates: Vec<usize> = (0..tracks.len())
        .filter(|&index| matching::matches_language_code(tracks[index].language.as_deref(), &target_language))
        .collect();
    if language_candidates.is_empty() {
        return None;
    }
    let target_variant = matching::detect_variant(
        preference.audio_language.as_deref(),
        preference.audio_name.as_deref(),
        preference.audio_track_id.as_deref(),
    );
    language_candidates
        .iter()
        .copied()
        .find(|&index| {
            matching::detect_variant(
                tracks[index].language.as_deref(),
                tracks[index].label.as_deref(),
                Some(tracks[index].id.as_str()),
            ) == target_variant
        })
        .or_else(|| language_candidates.first().copied())
}

/// Port of `findPersistedAddonSubtitle`: returns the matching position in `subtitles`.
pub fn find_persisted_addon_subtitle(
    subtitles: &[AddonSubtitle],
    preference: &PersistedTrackPreference,
) -> Option<usize> {
    if let Some(url) = preference
        .addon_subtitle_url
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        && let Some(pos) = subtitles.iter().position(|item| item.url == url)
    {
        return Some(pos);
    }

    // URLs usually change between episodes, but an addon may keep its ids stable: when it
    // offers several subtitles in one language, the id tells the one the user picked.
    let saved_addon_name = preference
        .addon_subtitle_addon_name
        .as_deref()
        .filter(|s| !s.trim().is_empty());
    if let Some(id) = preference
        .addon_subtitle_id
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        && let Some(pos) = subtitles.iter().position(|item| {
            item.id == id && saved_addon_name.is_none_or(|name| item.addon_name.eq_ignore_ascii_case(name))
        })
    {
        return Some(pos);
    }

    let language = preference
        .subtitle_language
        .as_deref()
        .filter(|s| !s.trim().is_empty())?;
    let candidates: Vec<usize> = (0..subtitles.len())
        .filter(|&index| addon_matches_language(&subtitles[index], language))
        .collect();
    let provider_candidates: Vec<usize> = match saved_addon_name {
        Some(name) => candidates
            .iter()
            .copied()
            .filter(|&index| subtitles[index].addon_name.eq_ignore_ascii_case(name))
            .collect(),
        None => Vec::new(),
    };
    let preferred_candidates = if provider_candidates.is_empty() {
        candidates
    } else {
        provider_candidates
    };
    if let Some(saved_name) = preference.subtitle_name.as_deref()
        && let Some(&pos) = preferred_candidates
            .iter()
            .find(|&&index| subtitles[index].display.eq_ignore_ascii_case(saved_name))
    {
        return Some(pos);
    }
    preferred_candidates.first().copied()
}

/// Port of `findPersistedSubtitleTrackIndex`: returns the matching position in `tracks`.
pub fn find_persisted_subtitle_track(
    tracks: &[Track],
    preference: &PersistedTrackPreference,
) -> Option<usize> {
    // Older desktop builds saved no forced flag; the name still says it (e.g. "English-FORCED-PGS").
    let wants_forced = preference.subtitle_is_forced.unwrap_or_else(|| {
        infer_forced_subtitle_track(
            preference.subtitle_name.as_deref(),
            preference.subtitle_language.as_deref(),
            None,
            false,
        )
    });
    // Track ids are positional (mpv "3"), so the same id can be another track in a later episode.
    let saved_language = preference
        .subtitle_language
        .as_deref()
        .filter(|s| !s.trim().is_empty());
    if let Some(track_id) = preference
        .subtitle_track_id
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        && let Some(pos) = tracks.iter().position(|track| {
            track.id == track_id
                && (!wants_forced || track.forced)
                && saved_language.is_none_or(|lang| {
                    track
                        .language
                        .as_deref()
                        .is_none_or(|value| value.trim().is_empty())
                        || matching::matches_language_code(track.language.as_deref(), lang)
                })
        })
    {
        return Some(pos);
    }

    let language_candidates: Vec<usize> = match saved_language {
        Some(language) => (0..tracks.len())
            .filter(|&index| {
                matching::matches_language_code(tracks[index].language.as_deref(), language)
                    || tracks[index].matches_language(language)
            })
            .collect(),
        None => Vec::new(),
    };
    let forced_filtered: Vec<usize> = if wants_forced {
        language_candidates
            .into_iter()
            .filter(|&index| tracks[index].forced)
            .collect()
    } else {
        language_candidates
    };
    if forced_filtered.len() == 1 {
        return Some(forced_filtered[0]);
    }
    if forced_filtered.len() > 1 {
        let target_variant = matching::detect_variant(
            preference.subtitle_language.as_deref(),
            preference.subtitle_name.as_deref(),
            preference.subtitle_track_id.as_deref(),
        );
        let variant_match = forced_filtered.iter().copied().find(|&index| {
            matching::detect_variant(
                tracks[index].language.as_deref(),
                tracks[index].label.as_deref(),
                Some(tracks[index].id.as_str()),
            ) == target_variant
        });
        return variant_match.or_else(|| forced_filtered.first().copied());
    }

    if let Some(name) = preference
        .subtitle_name
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        let found = tracks.iter().position(|track| {
            track
                .label
                .as_deref()
                .is_some_and(|label| label.eq_ignore_ascii_case(name))
                && (!wants_forced || track.forced)
        });
        if found.is_some() {
            return found;
        }
    }
    None
}

/// Port of `persistedAddonSubtitleUrlForItem`.
pub fn persisted_addon_subtitle_url_for_item<'a>(
    preference: &'a PersistedTrackPreference,
    item_id: &str,
) -> Option<&'a str> {
    if preference.subtitle_type != Some(PersistedSubtitleType::Addon) {
        return None;
    }
    let current = item_id.trim();
    if current.is_empty() {
        return None;
    }
    let stored = preference.addon_subtitle_item_id.as_deref()?.trim();
    if stored.is_empty() || stored != current {
        return None;
    }
    preference
        .addon_subtitle_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn audio(id: &str, label: &str, language: Option<&str>) -> Track {
        Track {
            id: id.into(),
            label: Some(label.into()),
            language: language.map(Into::into),
            forced: false,
        }
    }

    fn sub(index: usize, language: Option<&str>, label: &str, forced: bool) -> Track {
        Track {
            id: format!("track-{index}"),
            label: Some(label.into()),
            language: language.map(Into::into),
            forced,
        }
    }

    fn addon(id: &str, language: &str, url: &str) -> AddonSubtitle {
        AddonSubtitle {
            id: id.into(),
            url: url.into(),
            language: language.into(),
            display: id.into(),
            addon_name: "Addon".into(),
        }
    }

    // --- PlayerAudioRestoreTest.kt ---

    #[test]
    fn reused_id_does_not_restore_another_language() {
        let tracks = [
            audio("1", "English", Some("en")),
            audio("2", "Japanese", Some("ja")),
        ];
        let pref = PersistedTrackPreference {
            audio_track_id: Some("1".into()),
            audio_language: Some("ja".into()),
            audio_name: Some("Japanese".into()),
            ..Default::default()
        };
        assert_eq!(find_persisted_audio_track(&tracks, &pref), Some(1));
    }

    #[test]
    fn track_name_keeps_same_language_choice_when_ids_change() {
        let tracks = [
            audio("2", "Japanese stereo", Some("ja")),
            audio("3", "Japanese surround", Some("ja")),
        ];
        let pref = PersistedTrackPreference {
            audio_track_id: Some("2".into()),
            audio_language: Some("ja".into()),
            audio_name: Some("Japanese surround".into()),
            ..Default::default()
        };
        assert_eq!(find_persisted_audio_track(&tracks, &pref), Some(1));
    }

    #[test]
    fn name_match_precedes_first_language_match() {
        let tracks = [
            audio("1", "Japanese stereo", Some("ja")),
            audio("2", "Japanese surround AAC", Some("jpn")),
        ];
        let pref = PersistedTrackPreference {
            audio_language: Some("ja".into()),
            audio_name: Some("Japanese surround".into()),
            ..Default::default()
        };
        assert_eq!(find_persisted_audio_track(&tracks, &pref), Some(1));
    }

    #[test]
    fn changed_names_fall_back_to_the_remembered_language_variant() {
        let tracks = [
            audio("1", "Portuguese Portugal", Some("pt")),
            audio("2", "Portuguese Brazil", Some("pt")),
        ];
        let pref = PersistedTrackPreference {
            audio_language: Some("pt".into()),
            audio_name: Some("Brazilian dub surround".into()),
            ..Default::default()
        };
        assert_eq!(find_persisted_audio_track(&tracks, &pref), Some(1));
    }

    #[test]
    fn unavailable_saved_language_does_not_restore_reused_id_or_name() {
        let tracks = [audio("1", "Main audio", Some("en"))];
        let pref = PersistedTrackPreference {
            audio_track_id: Some("1".into()),
            audio_language: Some("ja".into()),
            audio_name: Some("Main audio".into()),
            ..Default::default()
        };
        assert_eq!(find_persisted_audio_track(&tracks, &pref), None);
    }

    #[test]
    fn id_only_preference_still_restores_the_track() {
        let tracks = [audio("5", "Unknown language", None)];
        let pref = PersistedTrackPreference {
            audio_track_id: Some("5".into()),
            ..Default::default()
        };
        assert_eq!(find_persisted_audio_track(&tracks, &pref), Some(0));
    }

    // --- PlayerTrackSelectionTest.kt (persisted restore cases) ---

    #[test]
    fn forced_restore_skips_non_forced_language_fallback() {
        let tracks = [
            sub(0, Some("en"), "Track 0", false),
            sub(1, Some("en"), "Track 1", true),
        ];
        let pref = PersistedTrackPreference {
            subtitle_type: Some(PersistedSubtitleType::Internal),
            subtitle_language: Some("en".into()),
            subtitle_is_forced: Some(true),
            ..Default::default()
        };
        assert_eq!(find_persisted_subtitle_track(&tracks, &pref), Some(1));
    }

    #[test]
    fn restore_ignores_same_track_id_with_different_language() {
        let tracks = [
            sub(0, Some("eng"), "Track 0", true),
            sub(1, Some("rus"), "Track 1", false),
        ];
        let pref = PersistedTrackPreference {
            subtitle_type: Some(PersistedSubtitleType::Internal),
            subtitle_language: Some("eng".into()),
            subtitle_track_id: Some("track-1".into()),
            ..Default::default()
        };
        assert_eq!(find_persisted_subtitle_track(&tracks, &pref), Some(0));
    }

    #[test]
    fn forced_pick_saved_without_flag_restores_forced_track_not_full_one() {
        let pref = PersistedTrackPreference {
            subtitle_type: Some(PersistedSubtitleType::Internal),
            subtitle_language: Some("eng".into()),
            subtitle_name: Some("English-FORCED-PGS".into()),
            subtitle_track_id: Some("track-0".into()),
            ..Default::default()
        };
        let with_forced = [
            sub(0, Some("eng"), "Track 0", false),
            sub(1, Some("eng"), "Track 1", true),
        ];
        let without_forced = [sub(0, Some("eng"), "Track 0", false)];
        assert_eq!(find_persisted_subtitle_track(&with_forced, &pref), Some(1));
        assert_eq!(find_persisted_subtitle_track(&without_forced, &pref), None);
    }

    #[test]
    fn addon_subtitle_url_restores_only_for_same_item() {
        let pref = PersistedTrackPreference {
            subtitle_type: Some(PersistedSubtitleType::Addon),
            addon_subtitle_id: Some("episode-1".into()),
            addon_subtitle_url: Some("https://example.invalid/episode-1.srt".into()),
            addon_subtitle_item_id: Some("series|1|1".into()),
            ..Default::default()
        };
        assert_eq!(
            persisted_addon_subtitle_url_for_item(&pref, "series|1|1"),
            Some("https://example.invalid/episode-1.srt")
        );
        assert_eq!(persisted_addon_subtitle_url_for_item(&pref, "series|1|2"), None);

        let legacy = PersistedTrackPreference {
            addon_subtitle_item_id: None,
            ..pref
        };
        assert_eq!(persisted_addon_subtitle_url_for_item(&legacy, "series|1|2"), None);
    }

    #[test]
    fn persisted_addon_subtitle_matches_stable_id_when_url_changes() {
        let subtitles = [
            addon("pl-first", "pol", "https://example.invalid/e2/a.srt"),
            addon("pl-second", "pol", "https://example.invalid/e2/b.srt"),
        ];
        let pref = PersistedTrackPreference {
            subtitle_type: Some(PersistedSubtitleType::Addon),
            subtitle_language: Some("pol".into()),
            subtitle_name: Some("Polish".into()),
            addon_subtitle_id: Some("pl-second".into()),
            addon_subtitle_url: Some("https://example.invalid/e1/b.srt".into()),
            addon_subtitle_addon_name: Some("Addon".into()),
            ..Default::default()
        };
        assert_eq!(find_persisted_addon_subtitle(&subtitles, &pref), Some(1));
    }
}
