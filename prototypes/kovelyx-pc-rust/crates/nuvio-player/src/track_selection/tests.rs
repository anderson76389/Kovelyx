//! Ports of `PlayerTrackSelectionTest` at `3bc13a527` (selection and filtering cases).

use super::*;

fn audio(language: Option<&str>) -> Track {
    Track {
        id: "audio-0".into(),
        label: Some(language.unwrap_or("Audio").into()),
        language: language.map(Into::into),
        forced: false,
    }
}

fn subtitle(index: usize, language: Option<&str>, forced: bool) -> Track {
    labelled(index, language, &format!("Track {index}"), forced)
}

fn labelled(index: usize, language: Option<&str>, label: &str, forced: bool) -> Track {
    Track {
        id: format!("track-{index}"),
        label: Some(label.into()),
        language: language.map(Into::into),
        forced,
    }
}

fn addon(id: &str, language: &str, url: Option<&str>) -> AddonSubtitle {
    AddonSubtitle {
        id: id.into(),
        url: url.map_or_else(|| format!("https://example.com/{id}.srt"), Into::into),
        language: language.into(),
        display: id.into(),
        addon_name: "Addon".into(),
    }
}

fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|it| (*it).to_string()).collect()
}

#[test]
fn forced_selection_uses_primary_preferred_language_instead_of_track_order() {
    let tracks = [
        subtitle(0, Some("ja"), true),
        subtitle(1, Some("en"), false),
        subtitle(2, Some("en"), true),
    ];
    let audio = audio(Some("en"));
    assert_eq!(
        find_preferred_subtitle_track(&tracks, &strings(&["en"]), Mode::ForcedOnly, Some(&audio)),
        Some(2)
    );
}

#[test]
fn matching_audio_uses_forced_only_primary_subtitle_target() {
    let plan = resolve_plan(
        Some(&audio(Some("en"))),
        &strings(&["en"]),
        &strings(&["en", "fr"]),
        true,
    )
    .unwrap();
    assert_eq!(plan.targets, ["en"]);
    assert_eq!(plan.mode, Mode::ForcedOnly);
}

#[test]
fn forced_selection_rejects_tracks_outside_preferred_languages() {
    let tracks = [subtitle(0, Some("ja"), true), subtitle(1, Some("en"), false)];
    let audio = audio(Some("en"));
    assert_eq!(
        find_preferred_subtitle_track(&tracks, &strings(&["en"]), Mode::ForcedOnly, Some(&audio)),
        None
    );
}

#[test]
fn different_audio_uses_normal_preferred_subtitles() {
    let tracks = [subtitle(0, Some("en"), true), subtitle(1, Some("en"), false)];
    let audio = audio(Some("ja"));
    let plan = resolve_plan(Some(&audio), &strings(&["ja"]), &strings(&["en", "fr"]), true).unwrap();
    assert_eq!(plan.mode, Mode::NormalOnly);
    assert_eq!(
        find_preferred_subtitle_track(&tracks, &plan.targets, plan.mode, Some(&audio)),
        Some(1)
    );
}

#[test]
fn audio_matching_only_secondary_subtitle_target_uses_normal_subtitles() {
    let plan = resolve_plan(
        Some(&audio(Some("fr"))),
        &strings(&["fr"]),
        &strings(&["en", "fr"]),
        true,
    )
    .unwrap();
    assert_eq!(plan.targets, ["en", "fr"]);
    assert_eq!(plan.mode, Mode::NormalOnly);
}

#[test]
fn forced_toggle_off_excludes_forced_tracks() {
    let tracks = [subtitle(0, Some("en"), true), subtitle(1, Some("en"), false)];
    let plan = resolve_plan(
        Some(&audio(Some("en"))),
        &strings(&["en"]),
        &strings(&["en"]),
        false,
    )
    .unwrap();
    assert_eq!(plan.mode, Mode::NormalOnly);
    assert_eq!(
        find_preferred_subtitle_track(&tracks, &plan.targets, plan.mode, None),
        Some(1)
    );
}

#[test]
fn forced_toggle_off_rejects_forced_only_track_list() {
    let tracks = [subtitle(0, Some("en"), true)];
    assert_eq!(
        find_preferred_subtitle_track(&tracks, &strings(&["en"]), Mode::NormalOnly, None),
        None
    );
}

#[test]
fn forced_mode_without_subtitle_target_uses_matching_selected_audio_language() {
    let plan = resolve_plan(Some(&audio(Some("ja"))), &strings(&["ja"]), &[], true).unwrap();
    assert_eq!(plan.targets, ["ja"]);
    assert_eq!(plan.mode, Mode::ForcedOnly);
}

#[test]
fn forced_mode_waits_until_selected_audio_is_known() {
    assert_eq!(
        resolve_plan(None, &strings(&["en"]), &strings(&["en"]), true),
        None
    );
}

#[test]
fn resolves_selected_audio_language_from_track_label() {
    let track = Track {
        id: "audio-0".into(),
        label: Some("English Original".into()),
        language: None,
        forced: false,
    };
    assert_eq!(audio_track_language_target(Some(&track)).as_deref(), Some("en"));
}

#[test]
fn forced_selection_matches_subtitle_language_from_track_label() {
    let tracks = [labelled(0, None, "English Forced", true)];
    let audio = audio(Some("en"));
    assert_eq!(
        find_preferred_subtitle_track(&tracks, &strings(&["en"]), Mode::ForcedOnly, Some(&audio)),
        Some(0)
    );
}

#[test]
fn forced_selection_requires_matching_selected_audio_language() {
    let tracks = [subtitle(0, Some("en"), true)];
    let targets = strings(&["en"]);
    assert_eq!(
        find_preferred_subtitle_track(&tracks, &targets, Mode::ForcedOnly, None),
        None
    );
    assert_eq!(
        find_preferred_subtitle_track(&tracks, &targets, Mode::ForcedOnly, Some(&audio(Some("ja")))),
        None
    );
    assert_eq!(
        find_preferred_subtitle_track(&tracks, &targets, Mode::ForcedOnly, Some(&audio(Some("en")))),
        Some(0)
    );
}

#[test]
fn generic_portuguese_audio_activates_forced_for_brazilian_target() {
    let plan = resolve_plan(
        Some(&audio(Some("pt"))),
        &strings(&["pt"]),
        &strings(&["pt-br"]),
        true,
    )
    .unwrap();
    assert_eq!(plan.targets, ["pt-br"]);
    assert_eq!(plan.mode, Mode::ForcedOnly);
}

#[test]
fn european_portuguese_target_does_not_select_brazilian_track() {
    let tracks = [labelled(0, Some("pt"), "Portuguese (Brazil)", false)];
    assert_eq!(
        find_preferred_subtitle_track(&tracks, &strings(&["pt"]), Mode::NormalOnly, None),
        None
    );
}

#[test]
fn forced_addon_match_ignores_regular_translation_addons() {
    let regular = addon("english", "en", None);
    let forced = addon("english-forced", "en", Some("https://example.com/en.forced.srt"));
    assert!(!addon_is_forced(&regular));
    assert!(addon_is_forced(&forced));
    assert!(addon_matches_language(&forced, "en"));
    assert!(addon_matches_selected_audio(&forced, &audio(Some("en"))));
    assert!(!addon_matches_selected_audio(&forced, &audio(Some("ja"))));
}

fn ids(subtitles: Vec<&AddonSubtitle>) -> Vec<&str> {
    subtitles.into_iter().map(|it| it.id.as_str()).collect()
}

#[test]
fn preferred_only_filtering_removes_non_preferred_addons() {
    let subtitles = [addon("english", "en", None), addon("japanese", "ja", None)];
    assert_eq!(
        ids(filter_addon_subtitles(&subtitles, true, &strings(&["en"]))),
        ["english"]
    );
}

#[test]
fn preferred_only_filtering_keeps_subtitles_without_a_language() {
    let subtitles = [
        addon("english", "en", None),
        addon("japanese", "ja", None),
        addon("untagged", "", None),
        addon("undetermined", "und", None),
    ];
    assert_eq!(
        ids(filter_addon_subtitles(&subtitles, true, &strings(&["en"]))),
        ["english", "untagged", "undetermined"]
    );
}

#[test]
fn preferred_only_filtering_is_off_without_a_preferred_language() {
    let subtitles = [addon("english", "en", None), addon("japanese", "ja", None)];
    assert_eq!(
        ids(filter_addon_subtitles(&subtitles, true, &[])),
        ["english", "japanese"]
    );
}

#[test]
fn forced_toggle_keeps_preferred_languages_for_addon_filtering() {
    let subtitles = [
        addon("japanese", "ja", None),
        addon("french", "fr", None),
        addon("english", "en", None),
    ];
    assert_eq!(
        ids(filter_addon_subtitles(&subtitles, true, &strings(&["en", "fr"]))),
        ["french", "english"]
    );
}
