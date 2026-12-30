use super::*;

fn keys(settings: &MetaScreenSettings) -> Vec<&'static str> {
    settings.items.iter().map(|item| item.key.name()).collect()
}

#[test]
fn defaults_follow_the_definitions() {
    let settings = MetaScreenSettings::decode(None);
    assert_eq!(
        keys(&settings),
        [
            "ACTIONS",
            "OVERVIEW",
            "EPISODES",
            "PRODUCTION",
            "CAST",
            "COMMENTS",
            "TRAILERS",
            "DETAILS",
            "COLLECTION",
            "MORE_LIKE_THIS"
        ]
    );
    assert!(
        settings
            .items
            .iter()
            .all(|item| item.enabled && item.tab_group.is_none())
    );
    assert_eq!(settings.background_mode, MetaScreenBackgroundMode::DominantColor);
    assert!(settings.cinematic_background);
    assert!(!settings.hero_trailer_playback);
    assert!(settings.show_overall_ratings);
    assert_eq!(
        settings.episode_ratings_visibility,
        EpisodeRatingsVisibility::ShowAll
    );
    assert_eq!(MetaScreenSettings::decode(Some("  ")), settings);
    assert_eq!(MetaScreenSettings::decode(Some("not json")), settings);
}

#[test]
fn encode_writes_the_kotlin_payload() {
    let encoded = MetaScreenSettings::default().encode();
    assert!(encoded.starts_with(
        r#"{"items":[{"key":"ACTIONS","enabled":true,"order":0,"tabGroup":null},{"key":"OVERVIEW","#
    ));
    assert!(encoded.ends_with(
        r#""background_mode":"dominant_color","cinematicBackground":true,"hero_trailer_playback":false,"tvStyleLayout":false,"episodeCardStyle":"horizontal","blur_unwatched_episodes":false,"poster_transition_enabled":false,"show_overall_ratings":true,"episode_ratings_visibility":"SHOW_ALL"}"#
    ));
    assert_eq!(
        MetaScreenSettings::decode(Some(&encoded)),
        MetaScreenSettings::default()
    );
}

#[test]
fn decode_normalizes_stored_sections() {
    let settings = MetaScreenSettings::decode(Some(
        r#"{"items":[{"key":"CAST","enabled":false,"order":0,"tabGroup":2},
            {"key":"UNKNOWN","order":1},{"key":"TRAILERS","order":5},{"key":"TRAILERS","order":1}],
            "background_mode":"CINEMATIC","tvStyleLayout":true,"episodeCardStyle":"LIST",
            "episode_ratings_visibility":"hide_episodes","extra":1}"#,
    ));
    assert_eq!(
        keys(&settings)[..4],
        ["CAST", "TRAILERS", "ACTIONS", "OVERVIEW"],
        "stored sections first, the rest in definition order"
    );
    assert_eq!(settings.items[0].tab_group, Some(2));
    assert!(!settings.items[0].enabled);
    assert!(
        settings
            .items
            .iter()
            .enumerate()
            .all(|(index, item)| item.order == index as i32)
    );
    assert_eq!(settings.background_mode, MetaScreenBackgroundMode::Cinematic);
    assert!(settings.tab_layout);
    assert_eq!(settings.episode_card_style, MetaEpisodeCardStyle::List);
    assert_eq!(
        settings.episode_ratings_visibility,
        EpisodeRatingsVisibility::ShowAll,
        "only exact enum names parse"
    );
}

#[test]
fn legacy_cinematic_flag_applies_without_a_mode() {
    let cinematic = MetaScreenSettings::decode(Some(r#"{"cinematicBackground":true}"#));
    assert_eq!(cinematic.background_mode, MetaScreenBackgroundMode::Cinematic);
    let off = MetaScreenSettings::decode(Some(r#"{"background_mode":"bogus","cinematicBackground":false}"#));
    assert_eq!(off.background_mode, MetaScreenBackgroundMode::DominantColor);
    let normal = MetaScreenSettings::decode(Some(r#"{"background_mode":"normal"}"#));
    assert!(!normal.cinematic_background);
}

#[test]
fn tab_groups_hold_three_tabbable_sections() {
    let mut settings = MetaScreenSettings::default();
    settings.apply(MetaScreenSettingsChange::TabGroup {
        key: MetaScreenSectionKey::Overview,
        group: Some(1),
    });
    assert!(settings.items.iter().all(|item| item.tab_group.is_none()));
    for key in [
        MetaScreenSectionKey::Cast,
        MetaScreenSectionKey::Trailers,
        MetaScreenSectionKey::Details,
    ] {
        settings.apply(MetaScreenSettingsChange::TabGroup { key, group: Some(1) });
    }
    settings.apply(MetaScreenSettingsChange::TabGroup {
        key: MetaScreenSectionKey::Collection,
        group: Some(1),
    });
    let in_group = |settings: &MetaScreenSettings| {
        settings
            .items
            .iter()
            .filter(|item| item.tab_group == Some(1))
            .count()
    };
    assert_eq!(in_group(&settings), 3);
    // A member may be reassigned to its own full group.
    settings.apply(MetaScreenSettingsChange::TabGroup {
        key: MetaScreenSectionKey::Cast,
        group: Some(1),
    });
    assert_eq!(in_group(&settings), 3);
    settings.apply(MetaScreenSettingsChange::TabGroup {
        key: MetaScreenSectionKey::Cast,
        group: None,
    });
    assert_eq!(in_group(&settings), 2);
}

#[test]
fn move_by_key_reorders_and_renumbers() {
    let mut settings = MetaScreenSettings::default();
    settings.apply(MetaScreenSettingsChange::Move {
        from: MetaScreenSectionKey::MoreLikeThis,
        to: MetaScreenSectionKey::Episodes,
    });
    assert_eq!(
        keys(&settings)[..4],
        ["ACTIONS", "OVERVIEW", "MORE_LIKE_THIS", "EPISODES"]
    );
    settings.apply(MetaScreenSettingsChange::Move {
        from: MetaScreenSectionKey::Episodes,
        to: MetaScreenSectionKey::Cast,
    });
    assert_eq!(
        keys(&settings)[2..6],
        ["MORE_LIKE_THIS", "PRODUCTION", "CAST", "EPISODES"]
    );
    assert!(
        settings
            .items
            .iter()
            .enumerate()
            .all(|(index, item)| item.order == index as i32)
    );
    let encoded = settings.encode();
    assert_eq!(MetaScreenSettings::decode(Some(&encoded)), settings);
}

#[test]
fn reset_restores_every_default() {
    let mut settings = MetaScreenSettings::default();
    settings.apply(MetaScreenSettingsChange::HeroTrailerPlayback { enabled: true });
    settings.apply(MetaScreenSettingsChange::BackgroundMode {
        mode: MetaScreenBackgroundMode::Normal,
    });
    settings.apply(MetaScreenSettingsChange::Enabled {
        key: MetaScreenSectionKey::Cast,
        enabled: false,
    });
    assert!(settings.hero_trailer_playback && !settings.cinematic_background);
    assert!(!settings.is_enabled(MetaScreenSectionKey::Cast));
    settings.apply(MetaScreenSettingsChange::Reset);
    assert_eq!(settings, MetaScreenSettings::default());
}

#[test]
fn changes_decode_from_the_ui() {
    let change: MetaScreenSettingsChange =
        serde_json::from_str(r#"{"op":"tabGroup","key":"MORE_LIKE_THIS","group":2}"#).unwrap();
    assert_eq!(
        change,
        MetaScreenSettingsChange::TabGroup {
            key: MetaScreenSectionKey::MoreLikeThis,
            group: Some(2)
        }
    );
    let change: MetaScreenSettingsChange =
        serde_json::from_str(r#"{"op":"backgroundMode","mode":"Normal"}"#).unwrap();
    assert_eq!(
        change,
        MetaScreenSettingsChange::BackgroundMode {
            mode: MetaScreenBackgroundMode::Normal
        }
    );
}

#[test]
fn episode_ratings_and_list_tab_groups() {
    assert!(EpisodeRatingsVisibility::HideUnwatchedEpisodes.show_ratings());
    assert!(!EpisodeRatingsVisibility::HideUnwatchedEpisodes.show_rating(false));
    assert!(!EpisodeRatingsVisibility::HideEpisodes.show_rating(true));
    let item = MetaScreenSectionItem {
        key: MetaScreenSectionKey::Episodes,
        enabled: true,
        order: 0,
        tab_group: Some(1),
    };
    assert_eq!(item.tab_group_for_rendering(MetaEpisodeCardStyle::List), None);
    assert_eq!(
        item.tab_group_for_rendering(MetaEpisodeCardStyle::Horizontal),
        Some(1)
    );
}
