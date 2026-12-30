//! Port of the subtitle choice in `PlayerTrackSelection.kt` at `3bc13a527`: the auto-selection
//! plan from the preferences and the selected audio, the internal track pick (forced tracks,
//! Portuguese/Spanish variants), add-on subtitle matching and the "Show Only Preferred
//! Languages" filter.

use crate::languages::{normalize_language_code, subtitle_option};
use crate::subtitle_matching::{self as matching, AVAILABLE_LANGUAGE_CODES};

/// A player track (`SubtitleTrack` / `AudioTrack`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Track {
    pub id: String,
    pub label: Option<String>,
    pub language: Option<String>,
    pub forced: bool,
}

impl Track {
    fn parts(&self) -> (Option<&str>, Option<&str>, Option<&str>) {
        (
            self.label.as_deref(),
            self.language.as_deref(),
            Some(self.id.as_str()),
        )
    }

    fn matches_language(&self, target: &str) -> bool {
        let (name, language, id) = self.parts();
        matching::track_matches_language(name, language, id, target)
    }

    fn has_any_tag(&self, tags: &[&str]) -> bool {
        let (name, language, id) = self.parts();
        matching::has_any_tag(name, language, id, tags)
    }

    fn variant(&self) -> String {
        let (name, language, id) = self.parts();
        matching::detect_variant(language, name, id)
    }
}

/// An add-on subtitle (`AddonSubtitle`: id, url, language, display, addon name).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AddonSubtitle {
    pub id: String,
    pub url: String,
    pub language: String,
    pub display: String,
    pub addon_name: String,
}

/// `SubtitleAutoSelectionMode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    ForcedOnly,
    NormalOnly,
}

/// `SubtitleAutoSelectionPlan`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub targets: Vec<String>,
    pub mode: Mode,
}

/// `resolveAudioTrackLanguageTarget`.
pub fn audio_track_language_target(track: Option<&Track>) -> Option<String> {
    let track = track?;
    if let Some(direct) = track
        .language
        .as_deref()
        .and_then(normalize_language_code)
        .filter(|it| it != "und" && it != "unknown")
    {
        return Some(direct);
    }
    let selectable: Vec<String> = AVAILABLE_LANGUAGE_CODES
        .iter()
        .filter_map(|code| normalize_language_code(code))
        .collect();
    [track.label.as_deref(), Some(track.id.as_str())]
        .into_iter()
        .flatten()
        .find_map(|value| normalize_language_code(value).filter(|it| selectable.contains(it)))
}

/// `resolveSubtitleAutoSelectionPlan`: `None` while forced subtitles wait for an audio track.
pub fn resolve_plan(
    selected_audio: Option<&Track>,
    preferred_audio_targets: &[String],
    preferred_subtitle_targets: &[String],
    use_forced_subtitles: bool,
) -> Option<Plan> {
    if use_forced_subtitles && selected_audio.is_none() {
        return None;
    }
    let mut targets: Vec<String> = Vec::new();
    for target in preferred_subtitle_targets
        .iter()
        .map(|it| matching::normalize(it))
    {
        if !target.is_empty()
            && target != subtitle_option::NONE
            && target != subtitle_option::FORCED
            && target != "default"
            && !targets.contains(&target)
        {
            targets.push(target);
        }
    }
    let primary = targets.first().cloned();
    let forced_target = match (use_forced_subtitles, &primary, selected_audio) {
        (false, _, _) | (_, _, None) => None,
        (true, Some(primary), Some(audio)) => {
            audio_matches_subtitle_target_for_forced(audio, primary).then(|| primary.clone())
        }
        (true, None, Some(audio)) => {
            if preferred_audio_targets
                .iter()
                .any(|target| audio.matches_language(target))
            {
                selected_audio_language_target(audio)
            } else {
                None
            }
        }
    };
    Some(match forced_target {
        Some(target) => Plan {
            targets: vec![target],
            mode: Mode::ForcedOnly,
        },
        None => Plan {
            targets,
            mode: Mode::NormalOnly,
        },
    })
}

/// `audioMatchesSubtitleTargetForForced`.
pub fn audio_matches_subtitle_target_for_forced(audio: &Track, target: &str) -> bool {
    if audio.matches_language(target) {
        return true;
    }
    let normalized = matching::normalize(target);
    let base = normalized.split('-').next().unwrap_or_default();
    if base == normalized {
        return false;
    }
    let variant = audio.variant();
    variant == base || variant == normalized
}

/// `findPreferredSubtitleTrackIndex`.
pub fn find_preferred_subtitle_track(
    tracks: &[Track],
    targets: &[String],
    mode: Mode,
    selected_audio: Option<&Track>,
) -> Option<usize> {
    find_best_internal_subtitle_track(
        tracks,
        targets,
        mode == Mode::ForcedOnly,
        mode == Mode::NormalOnly,
        selected_audio,
    )
}

/// `findBestInternalSubtitleTrackIndex`.
pub fn find_best_internal_subtitle_track(
    tracks: &[Track],
    targets: &[String],
    forced_only: bool,
    normal_only: bool,
    selected_audio: Option<&Track>,
) -> Option<usize> {
    for (position, target) in targets.iter().enumerate() {
        if forced_only {
            if let Some(index) = find_best_forced_subtitle_track(tracks, target, selected_audio) {
                return Some(index);
            }
            if position == 0 {
                return None;
            }
            continue;
        }
        let normalized = matching::normalize(target);
        let candidates: Vec<usize> = (0..tracks.len())
            .filter(|&index| {
                (!normal_only || !tracks[index].forced) && tracks[index].matches_language(target)
            })
            .collect();
        if candidates.is_empty() {
            if normalized == "pt-br" {
                if let Some(index) = find_brazilian_portuguese_in_generic_pt(tracks, normal_only) {
                    return Some(index);
                }
                if position == 0 {
                    return None;
                }
            }
            if normalized == "es-419" {
                if let Some(index) = find_latino_spanish_in_generic_es(tracks, normal_only) {
                    return Some(index);
                }
                if position == 0 {
                    return None;
                }
            }
            continue;
        }
        let non_forced: Vec<usize> = candidates
            .iter()
            .copied()
            .filter(|&index| !tracks[index].forced)
            .collect();
        let preferred = if !non_forced.is_empty() {
            non_forced
        } else if normal_only {
            continue;
        } else {
            candidates
        };
        if preferred.len() == 1 {
            if normalized == "pt" || normalized == "es" {
                let track = &tracks[preferred[0]];
                let variant = track.variant();
                let language = track.language.as_deref().map(str::to_lowercase);
                if variant != normalized && Some(&variant) != language.as_ref() {
                    continue;
                }
            }
            return Some(preferred[0]);
        }
        if (normalized == "pt" || normalized == "pt-br")
            && let Some(index) = break_portuguese_tie(tracks, &preferred, &normalized)
        {
            return Some(index);
        }
        if (normalized == "es" || normalized == "es-419")
            && let Some(index) = break_spanish_tie(tracks, &preferred, &normalized)
        {
            return Some(index);
        }
        return Some(preferred[0]);
    }
    None
}

/// `findBestForcedSubtitleTrackIndex`.
pub fn find_best_forced_subtitle_track(
    tracks: &[Track],
    target: &str,
    selected_audio: Option<&Track>,
) -> Option<usize> {
    let audio = selected_audio?;
    if let Some(index) = tracks.iter().position(|track| {
        track.forced && track.matches_language(target) && subtitle_matches_selected_audio(track, audio)
    }) {
        return Some(index);
    }
    let normalized = matching::normalize(target);
    if normalized == "pt-br" || normalized == "es-419" {
        return tracks.iter().position(|track| {
            track.forced && subtitle_matches_selected_audio(track, audio) && track.variant() == normalized
        });
    }
    None
}

/// `selectedAudioLanguageTarget`.
pub fn selected_audio_language_target(track: &Track) -> Option<String> {
    if let Some(language) = track
        .language
        .as_deref()
        .filter(|it| !it.trim().is_empty() && !it.eq_ignore_ascii_case("und"))
    {
        return Some(language.into());
    }
    // Kotlin joins a missing label as "null"; kept so the same tracks match.
    let haystack = [track.label.as_deref().unwrap_or("null"), track.id.as_str()]
        .join(" ")
        .to_lowercase();
    AVAILABLE_LANGUAGE_CODES
        .iter()
        .find(|code| {
            let code = code.to_lowercase();
            let name = matching::language_name(&code);
            matching::code_appears_in(&haystack, &code) || (!name.is_empty() && haystack.contains(&name))
        })
        .map(|code| (*code).into())
}

fn audio_haystack(audio: &Track) -> String {
    [
        audio.label.as_deref(),
        audio.language.as_deref(),
        Some(audio.id.as_str()),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" ")
    .to_lowercase()
}

/// `subtitleTrackMatchesSelectedAudioLanguage`.
pub fn subtitle_matches_selected_audio(track: &Track, audio: &Track) -> bool {
    if let Some(language) = selected_audio_language_target(audio)
        && track.matches_language(&language)
    {
        return true;
    }
    track
        .language
        .as_deref()
        .filter(|it| !it.trim().is_empty() && !it.eq_ignore_ascii_case("und"))
        .map(matching::language_name)
        .is_some_and(|name| !name.is_empty() && audio_haystack(audio).contains(&name))
}

/// `addonSubtitleIsForced`.
pub fn addon_is_forced(subtitle: &AddonSubtitle) -> bool {
    [&subtitle.id, &subtitle.url, &subtitle.addon_name]
        .iter()
        .any(|value| value.to_lowercase().contains("forced"))
}

/// `addonSubtitleMatchesLanguage`.
pub fn addon_matches_language(subtitle: &AddonSubtitle, target: &str) -> bool {
    if matching::matches_language_code(Some(&subtitle.language), target) {
        return true;
    }
    let target_name = matching::language_name(target);
    let haystack = [
        &subtitle.language,
        &subtitle.id,
        &subtitle.url,
        &subtitle.addon_name,
    ]
    .iter()
    .map(|it| it.as_str())
    .collect::<Vec<_>>()
    .join(" ")
    .to_lowercase();
    matching::code_appears_in(&haystack, &matching::normalize(target))
        || (!target_name.is_empty() && haystack.contains(&target_name))
}

/// `addonSubtitleMatchesSelectedAudioLanguage`.
pub fn addon_matches_selected_audio(subtitle: &AddonSubtitle, audio: &Track) -> bool {
    if let Some(language) = selected_audio_language_target(audio)
        && addon_matches_language(subtitle, &language)
    {
        return true;
    }
    Some(subtitle.language.as_str())
        .filter(|it| !it.trim().is_empty() && !it.eq_ignore_ascii_case("und"))
        .map(matching::language_name)
        .is_some_and(|name| !name.is_empty() && audio_haystack(audio).contains(&name))
}

fn generic_indexes(tracks: &[Track], normal_only: bool, code: &str) -> Vec<usize> {
    (0..tracks.len())
        .filter(|&index| {
            !(normal_only && tracks[index].forced)
                && tracks[index]
                    .language
                    .as_deref()
                    .is_some_and(|it| matching::normalize(it) == code)
        })
        .collect()
}

fn variant_in_generic(
    tracks: &[Track],
    normal_only: bool,
    code: &str,
    wanted: &[&str],
    other: &[&str],
) -> Option<usize> {
    let generic = generic_indexes(tracks, normal_only, code);
    let clean = |index: &&usize| tracks[**index].has_any_tag(wanted) && !tracks[**index].has_any_tag(other);
    generic
        .iter()
        .filter(|index| !tracks[**index].forced)
        .find(clean)
        .or_else(|| generic.iter().find(clean))
        .or_else(|| generic.iter().find(|index| tracks[**index].has_any_tag(wanted)))
        .copied()
}

/// `findBrazilianPortugueseInGenericPtTracks`.
pub fn find_brazilian_portuguese_in_generic_pt(tracks: &[Track], normal_only: bool) -> Option<usize> {
    variant_in_generic(
        tracks,
        normal_only,
        "pt",
        matching::BRAZILIAN_TAGS,
        matching::EUROPEAN_PT_TAGS,
    )
}

/// `findLatinoSpanishInGenericEsTracks`.
pub fn find_latino_spanish_in_generic_es(tracks: &[Track], normal_only: bool) -> Option<usize> {
    variant_in_generic(
        tracks,
        normal_only,
        "es",
        matching::LATINO_TAGS,
        matching::CASTILIAN_TAGS,
    )
}

fn break_tie(
    tracks: &[Track],
    candidates: &[usize],
    variant_target: bool,
    variant: &[&str],
    base: &[&str],
) -> Option<usize> {
    let has = |index: &&usize, tags: &[&str]| tracks[**index].has_any_tag(tags);
    let found = if variant_target {
        candidates
            .iter()
            .find(|it| has(it, variant) && !has(it, base))
            .or_else(|| candidates.iter().find(|it| has(it, variant)))
    } else {
        candidates
            .iter()
            .find(|it| has(it, base) && !has(it, variant))
            .or_else(|| candidates.iter().find(|it| has(it, base)))
            .or_else(|| candidates.iter().find(|it| !has(it, variant)))
    };
    found.or(candidates.first()).copied()
}

/// `breakPortugueseSubtitleTie`.
pub fn break_portuguese_tie(tracks: &[Track], candidates: &[usize], target: &str) -> Option<usize> {
    break_tie(
        tracks,
        candidates,
        target == "pt-br",
        matching::BRAZILIAN_TAGS,
        matching::EUROPEAN_PT_TAGS,
    )
}

/// `breakSpanishSubtitleTie`.
pub fn break_spanish_tie(tracks: &[Track], candidates: &[usize], target: &str) -> Option<usize> {
    break_tie(
        tracks,
        candidates,
        target == "es-419",
        matching::LATINO_TAGS,
        matching::CASTILIAN_TAGS,
    )
}

/// `filterAddonSubtitlesForSettings`: with "Show Only Preferred Languages", keep subtitles in a
/// preferred language or of unknown language.
pub fn filter_addon_subtitles<'a>(
    subtitles: &'a [AddonSubtitle],
    show_only_preferred: bool,
    targets: &[String],
) -> Vec<&'a AddonSubtitle> {
    let targets: Vec<&String> = targets
        .iter()
        .filter(|it| *it != subtitle_option::FORCED)
        .collect();
    if !show_only_preferred || targets.is_empty() {
        return subtitles.iter().collect();
    }
    subtitles
        .iter()
        .filter(|subtitle| {
            crate::subtitle_selection::subtitle_language_key(&subtitle.language)
                == crate::subtitle_selection::UNKNOWN_LANGUAGE_KEY
                || targets
                    .iter()
                    .any(|target| matching::matches_language_code(Some(&subtitle.language), target))
        })
        .collect()
}

/// Port of `findPreferredAudioTrackIndex`: returns the matching position in `tracks`.
pub fn find_preferred_audio_track(tracks: &[Track], languages: &[String]) -> Option<usize> {
    for language in languages {
        if let Some(pos) = tracks
            .iter()
            .position(|track| matching::matches_language_code(track.language.as_deref(), language))
        {
            return Some(pos);
        }
        if let Some(pos) = tracks.iter().position(|track| {
            track
                .language
                .as_deref()
                .and_then(normalize_language_code)
                .is_none()
                && track.matches_language(language)
        }) {
            return Some(pos);
        }
    }
    None
}

pub mod persisted;
pub mod startup;

#[cfg(test)]
mod tests;
