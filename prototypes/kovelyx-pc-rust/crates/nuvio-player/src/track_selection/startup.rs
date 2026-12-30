//! Port of `tryAutoSelectPreferredSubtitleFromAvailableTracks` and
//! `disableAutomaticSubtitleSelection` (`PlayerScreenRuntimeTrackActions.kt` at `3bc13a527`):
//! the subtitle the player picks on its own from the preferences, once its tracks are known and
//! again while add-on subtitles arrive. The caller checks `isUserExplicitSubtitleSelection` and
//! performs the returned [`Action`].

use super::{
    AddonSubtitle, Mode, Track, addon_is_forced, addon_matches_language, addon_matches_selected_audio,
    find_preferred_subtitle_track, resolve_plan,
};
use crate::subtitle_matching as matching;

/// The player state the choice reads.
#[derive(Debug, Clone, Copy)]
pub struct Input<'a> {
    /// Built-in subtitle tracks.
    pub tracks: &'a [Track],
    /// `selectedSubtitleIndex`, as a position in `tracks`.
    pub selected_track: Option<usize>,
    pub addons: &'a [AddonSubtitle],
    /// `selectedAddonSubtitleId`, as a position in `addons`.
    pub selected_addon: Option<usize>,
    pub selected_audio: Option<&'a Track>,
    pub preferred_audio_targets: &'a [String],
    /// Empty when the preferred subtitle language is None or Forced.
    pub preferred_subtitle_targets: &'a [String],
    pub use_forced_subtitles: bool,
    /// `preferredSubtitleSelectionApplied`.
    pub applied: bool,
    /// `isLoadingAddonSubtitles`.
    pub loading_addons: bool,
    /// `hasScannedTextTracksOnce`.
    pub scanned: bool,
    /// `playbackSnapshot.isLoading`.
    pub playback_loading: bool,
}

/// What the player does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Nothing,
    /// `disableAutomaticSubtitleSelection`: subtitles off, no add-on subtitle selected.
    Disable,
    /// Select the built-in track at this position (clearing an attached add-on subtitle).
    SelectTrack(usize),
    /// Attach the add-on subtitle at this position. With `auto_sync`, through
    /// `maybeAutoSyncPreferredSubtitleAtStart` (a startup AutoSync run when it can claim one,
    /// else attached as is).
    AttachAddon {
        index: usize,
        auto_sync: bool,
    },
    /// `maybeAutoSyncPreferredSubtitleAtStart` on the add-on subtitle already attached.
    AutoSyncAttached(usize),
}

/// The action and the new `preferredSubtitleSelectionApplied`.
pub fn decide(input: Input<'_>) -> (Action, bool) {
    let Input {
        tracks,
        selected_track,
        addons,
        selected_addon,
        selected_audio,
        preferred_audio_targets,
        preferred_subtitle_targets,
        use_forced_subtitles,
        mut applied,
        loading_addons,
        scanned,
        playback_loading,
    } = input;
    let not_excluded_forced = |subtitle: &AddonSubtitle| !use_forced_subtitles || !addon_is_forced(subtitle);
    let selected_addon_item = selected_addon.and_then(|index| addons.get(index));

    if applied {
        // Add-on subtitles can arrive after the first pass settled on a lower-ranked language
        // or on none; run the selection again when one ranks higher than the current choice.
        let target_rank = |language: Option<&str>| -> usize {
            let Some(language) = language else {
                return usize::MAX;
            };
            preferred_subtitle_targets
                .iter()
                .position(|target| matching::matches_language_code(Some(language), target))
                .unwrap_or(usize::MAX)
        };
        let current_language = match (selected_addon_item, selected_track) {
            (Some(addon), _) => Some(addon.language.as_str()),
            (None, Some(position)) => tracks.get(position).and_then(|track| track.language.as_deref()),
            (None, None) => None,
        };
        let current_rank = target_rank(current_language);
        let best_addon_rank = addons
            .iter()
            .filter(|subtitle| not_excluded_forced(subtitle))
            .map(|subtitle| target_rank(Some(&subtitle.language)))
            .min()
            .unwrap_or(usize::MAX);
        if best_addon_rank >= current_rank {
            return (Action::Nothing, applied);
        }
        // Wait for the full add-on list unless it already holds a primary-language subtitle.
        if loading_addons && best_addon_rank > 0 {
            return (Action::Nothing, applied);
        }
    }

    let Some(plan) = resolve_plan(
        selected_audio,
        preferred_audio_targets,
        preferred_subtitle_targets,
        use_forced_subtitles,
    ) else {
        return (Action::Disable, applied);
    };
    if plan.targets.is_empty() {
        return (Action::Disable, true);
    }

    let internal = find_preferred_subtitle_track(tracks, &plan.targets, plan.mode, selected_audio);
    if let Some(internal) = internal.filter(|_| scanned) {
        let variant = tracks[internal].variant();
        let matched_target_position = plan.targets.iter().position(|target| {
            variant == matching::normalize(target) || matching::matches_language_code(Some(&variant), target)
        });
        if matched_target_position.is_some_and(|it| it > 0) {
            if loading_addons {
                return (Action::Nothing, applied);
            }
            if let Some(index) = addons.iter().position(|subtitle| {
                matching::matches_language_code(Some(&subtitle.language), &plan.targets[0])
            }) {
                return (
                    Action::AttachAddon {
                        index,
                        auto_sync: true,
                    },
                    true,
                );
            }
        }
        if selected_track != Some(internal) || selected_addon.is_some() {
            return (Action::SelectTrack(internal), true);
        }
        return (Action::Nothing, true);
    }

    if plan.mode == Mode::ForcedOnly {
        let Some(required) = plan.targets.first() else {
            return (Action::Nothing, applied);
        };
        if !scanned {
            return (Action::Nothing, applied);
        }
        if loading_addons {
            let current = selected_track.and_then(|position| tracks.get(position));
            // The player may auto-select another language's forced track; keep only the wanted one.
            let keep = current.is_some_and(|track| track.forced && track.matches_language(required));
            let action = if current.is_some() && !keep {
                Action::Disable
            } else {
                Action::Nothing
            };
            return (action, applied);
        }
        let forced_addon = selected_audio.and_then(|audio| {
            addons.iter().position(|subtitle| {
                addon_is_forced(subtitle)
                    && addon_matches_language(subtitle, required)
                    && addon_matches_selected_audio(subtitle, audio)
            })
        });
        return match forced_addon {
            Some(index) => (
                Action::AttachAddon {
                    index,
                    auto_sync: false,
                },
                true,
            ),
            None => (Action::Disable, true),
        };
    }

    if let (Some(index), Some(addon)) = (selected_addon, selected_addon_item) {
        let matches_target = not_excluded_forced(addon)
            && plan
                .targets
                .iter()
                .any(|target| matching::matches_language_code(Some(&addon.language), target));
        if matches_target && matching::matches_language_code(Some(&addon.language), &plan.targets[0]) {
            return (Action::AutoSyncAttached(index), true);
        }
    }

    if !scanned || playback_loading {
        return (Action::Nothing, applied);
    }

    let addon_match = if loading_addons {
        None
    } else {
        plan.targets.iter().find_map(|target| {
            addons.iter().position(|subtitle| {
                not_excluded_forced(subtitle)
                    && matching::matches_language_code(Some(&subtitle.language), target)
            })
        })
    };
    match addon_match {
        Some(index) if selected_addon == Some(index) => (Action::Nothing, true),
        Some(index) => (
            Action::AttachAddon {
                index,
                auto_sync: true,
            },
            true,
        ),
        None if !applied => {
            // Slower add-ons may still return a match, so only finish once loading is done.
            applied = !loading_addons;
            (Action::Disable, applied)
        }
        None => (Action::Nothing, applied),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(language: &str) -> Track {
        Track {
            id: language.into(),
            label: Some(language.into()),
            language: Some(language.into()),
            forced: false,
        }
    }

    fn addon(language: &str) -> AddonSubtitle {
        AddonSubtitle {
            id: format!("{language}-1"),
            url: format!("https://example.invalid/{language}.srt"),
            language: language.into(),
            display: format!("{language}-1"),
            addon_name: "Example".into(),
        }
    }

    fn input<'a>(
        tracks: &'a [Track],
        addons: &'a [AddonSubtitle],
        audio: &'a Track,
        targets: &'a [String],
    ) -> Input<'a> {
        Input {
            tracks,
            selected_track: None,
            addons,
            selected_addon: None,
            selected_audio: Some(audio),
            preferred_audio_targets: &[],
            preferred_subtitle_targets: targets,
            use_forced_subtitles: false,
            applied: false,
            loading_addons: false,
            scanned: true,
            playback_loading: false,
        }
    }

    #[test]
    fn primary_built_in_track_wins() {
        let tracks = [track("eng"), track("por")];
        let audio = track("eng");
        let targets = ["pt".to_string(), "en".to_string()];
        let addons = [addon("pt")];
        assert_eq!(
            decide(input(&tracks, &addons, &audio, &targets)),
            (Action::SelectTrack(1), true)
        );
    }

    #[test]
    fn secondary_built_in_track_yields_to_a_primary_addon() {
        let tracks = [track("eng")];
        let audio = track("eng");
        let targets = ["pt".to_string(), "en".to_string()];
        let addons = [addon("fr"), addon("pt")];
        let mut state = input(&tracks, &addons, &audio, &targets);
        state.loading_addons = true;
        assert_eq!(decide(state), (Action::Nothing, false));
        state.loading_addons = false;
        assert_eq!(
            decide(state),
            (
                Action::AttachAddon {
                    index: 1,
                    auto_sync: true
                },
                true
            )
        );
    }

    #[test]
    fn addon_pick_waits_for_tracks_and_finishes_after_loading() {
        let audio = track("eng");
        let targets = ["pt".to_string()];
        let mut state = input(&[], &[], &audio, &targets);
        state.scanned = false;
        assert_eq!(decide(state), (Action::Nothing, false));
        state.scanned = true;
        state.loading_addons = true;
        assert_eq!(decide(state), (Action::Disable, false));
        state.loading_addons = false;
        assert_eq!(decide(state), (Action::Disable, true));
    }

    #[test]
    fn a_later_higher_ranked_addon_reruns_the_choice() {
        let tracks = [track("eng")];
        let audio = track("eng");
        let targets = ["pt".to_string(), "en".to_string()];
        let addons = [addon("pt")];
        let mut state = input(&tracks, &addons, &audio, &targets);
        state.applied = true;
        state.selected_track = Some(0);
        assert_eq!(
            decide(state),
            (
                Action::AttachAddon {
                    index: 0,
                    auto_sync: true
                },
                true
            )
        );
        state.selected_addon = Some(0);
        state.selected_track = None;
        assert_eq!(decide(state), (Action::Nothing, true));
    }

    #[test]
    fn no_preferred_language_turns_subtitles_off() {
        let tracks = [track("eng")];
        let audio = track("eng");
        let state = input(&tracks, &[], &audio, &[]);
        assert_eq!(decide(state), (Action::Disable, true));
    }

    #[test]
    fn selected_primary_addon_gets_a_startup_check() {
        let audio = track("eng");
        let targets = ["pt".to_string()];
        let addons = [addon("pt")];
        let mut state = input(&[], &addons, &audio, &targets);
        state.selected_addon = Some(0);
        assert_eq!(decide(state), (Action::AutoSyncAttached(0), true));
    }
}
