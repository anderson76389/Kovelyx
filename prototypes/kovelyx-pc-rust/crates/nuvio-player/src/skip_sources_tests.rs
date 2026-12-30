//! `ChapterSkipIntervalsTest`, `MergeSkipIntervalsTest`, `AnimeSkipIntervalsTest` and
//! `SkipIntervalLookupTest` at `upstream/Dev` @ `3bc13a527`, plus the provider parsers.

use super::*;

fn interval(kind: &str, start: f64, end: f64, provider: &str) -> SkipInterval {
    SkipInterval {
        start_time: start,
        end_time: end,
        kind: kind.into(),
        provider: provider.into(),
    }
}

// ---- SkipIntervalLookupTest ----

#[test]
fn resolves_imdb_episode_from_player_metadata() {
    assert_eq!(
        resolve_skip_interval_lookup(Some("tt1234567:2:4"), Some(2), Some(4)),
        Some(SkipIntervalLookup::Imdb {
            imdb_id: "tt1234567".into(),
            season: 2,
            episode: 4
        })
    );
}

#[test]
fn resolves_mal_episode_embedded_in_video_id() {
    assert_eq!(
        resolve_skip_interval_lookup(Some("mal:62322:4"), Some(1), None),
        Some(SkipIntervalLookup::Mal {
            mal_id: "62322".into(),
            episode: 4
        })
    );
}

#[test]
fn uses_active_episode_for_season_qualified_mal_id() {
    assert_eq!(
        resolve_skip_interval_lookup(Some("mal:63375:1:5"), Some(1), Some(5)),
        Some(SkipIntervalLookup::Mal {
            mal_id: "63375".into(),
            episode: 5
        })
    );
}

#[test]
fn resolves_kitsu_episode_embedded_in_video_id() {
    assert_eq!(
        resolve_skip_interval_lookup(Some("kitsu:12345:8"), None, None),
        Some(SkipIntervalLookup::Kitsu {
            kitsu_id: "12345".into(),
            episode: 8
        })
    );
}

#[test]
fn rejects_unsupported_or_incomplete_ids() {
    assert_eq!(
        resolve_skip_interval_lookup(Some("tmdb:123"), Some(1), Some(2)),
        None
    );
    assert_eq!(
        resolve_skip_interval_lookup(Some("mal:62322"), Some(1), None),
        None
    );
}

// ---- AnimeSkipIntervalsTest ----

fn ts(at: f64, name: &str) -> AnimeSkipTimestamp {
    AnimeSkipTimestamp {
        at,
        kind: AnimeSkipTimestampType { name: name.into() },
    }
}

#[test]
fn lone_intro_or_recap_marker_without_end_is_dropped() {
    assert!(to_anime_skip_intervals(&[ts(22.0, "Intro")], Some(1430.0)).is_empty());
    assert!(to_anime_skip_intervals(&[ts(0.0, "Recap")], Some(1430.0)).is_empty());
}

#[test]
fn trailing_credits_marker_runs_to_the_end_of_the_episode() {
    let result = to_anime_skip_intervals(
        &[ts(0.0, "Intro"), ts(90.0, "Canon"), ts(1300.0, "Credits")],
        Some(1430.0),
    );
    assert_eq!(
        result,
        vec![
            interval("op", 0.0, 90.0, "animeskip"),
            interval("ed", 1300.0, f64::MAX, "animeskip")
        ]
    );
    assert_eq!(
        to_anime_skip_intervals(&[ts(1300.0, "Mixed Credits")], Some(1430.0)),
        vec![interval("mixed-ed", 1300.0, f64::MAX, "animeskip")]
    );
}

#[test]
fn trailing_credits_marker_in_the_first_half_is_dropped_and_kept_without_duration() {
    assert!(to_anime_skip_intervals(&[ts(22.0, "Credits")], Some(1430.0)).is_empty());
    assert_eq!(
        to_anime_skip_intervals(&[ts(1300.0, "Credits")], None),
        vec![interval("ed", 1300.0, f64::MAX, "animeskip")]
    );
}

#[test]
fn segments_end_where_the_next_marker_starts_regardless_of_input_order() {
    let result = to_anime_skip_intervals(
        &[
            ts(1300.0, "Credits"),
            ts(90.0, "Canon"),
            ts(1390.0, "Preview"),
            ts(0.0, "Recap"),
            ts(30.0, "New Intro"),
        ],
        Some(1430.0),
    );
    assert_eq!(
        result,
        vec![
            interval("recap", 0.0, 30.0, "animeskip"),
            interval("op", 30.0, 90.0, "animeskip"),
            interval("ed", 1300.0, 1390.0, "animeskip"),
        ]
    );
}

#[test]
fn zero_length_segment_from_duplicate_timestamps_is_dropped() {
    let result = to_anime_skip_intervals(
        &[
            ts(10.0, "Intro"),
            ts(10.0, "Canon"),
            ts(100.0, "Credits"),
            ts(200.0, "Canon"),
        ],
        Some(1430.0),
    );
    assert_eq!(result, vec![interval("ed", 100.0, 200.0, "animeskip")]);
}

fn ep(timestamps: Vec<AnimeSkipTimestamp>) -> AnimeSkipEpisode {
    AnimeSkipEpisode {
        number: Some("1042".into()),
        base_duration: Some(1430.0),
        timestamps: Some(timestamps),
        ..AnimeSkipEpisode::default()
    }
}

#[test]
fn entry_covering_the_most_segment_categories_wins() {
    let entries = [
        ep(vec![ts(974.0, "Intro")]),
        ep(vec![ts(13.0, "Intro"), ts(130.0, "Canon")]),
        ep(vec![
            ts(0.0, "Intro"),
            ts(130.0, "Recap"),
            ts(300.0, "Canon"),
            ts(1300.0, "Credits"),
            ts(1395.0, "Preview"),
        ]),
    ];
    let refs: Vec<&AnimeSkipEpisode> = entries.iter().collect();
    let kinds: Vec<String> = best_anime_skip_intervals(&refs)
        .into_iter()
        .map(|i| i.kind)
        .collect();
    assert_eq!(kinds, vec!["op", "recap", "ed"]);
}

#[test]
fn more_segments_break_a_category_tie_and_earlier_entry_wins_a_full_tie() {
    let two = ep(vec![
        ts(0.0, "Intro"),
        ts(30.0, "Canon"),
        ts(600.0, "Mixed Intro"),
        ts(650.0, "Canon"),
    ]);
    let one = ep(vec![ts(10.0, "Intro"), ts(100.0, "Canon")]);
    let other = ep(vec![ts(20.0, "Intro"), ts(110.0, "Canon")]);
    assert_eq!(best_anime_skip_intervals(&[&one, &two]).len(), 2);
    let tie = best_anime_skip_intervals(&[&one, &other]);
    assert_eq!(tie.len(), 1);
    assert_eq!(tie[0].start_time, 10.0);
}

#[test]
fn no_usable_entry_gives_no_segments() {
    let entries = [ep(vec![ts(22.0, "Intro")]), ep(Vec::new())];
    let refs: Vec<&AnimeSkipEpisode> = entries.iter().collect();
    assert!(best_anime_skip_intervals(&refs).is_empty());
}

// ---- ChapterSkipIntervalsTest ----

const DURATION_MS: i64 = 24 * 60_000;

fn chapters(entries: &[(i64, &str)]) -> Vec<PlayerChapter> {
    entries
        .iter()
        .map(|(start_ms, title)| PlayerChapter {
            title: Some(title.to_string()),
            start_ms: *start_ms,
        })
        .collect()
}

fn find<'a>(intervals: &'a [SkipInterval], kind: &str) -> Option<&'a SkipInterval> {
    intervals.iter().find(|interval| interval.kind == kind)
}

#[test]
fn op_opening_ed_and_recap_chapters_produce_intervals() {
    let op = chapter_skip_intervals(
        &chapters(&[
            (0, "Prologue"),
            (90_000, "OP"),
            (180_000, "Episode"),
            (1_320_000, "ED"),
        ]),
        DURATION_MS,
    );
    let opening = find(&op, "intro").unwrap();
    assert_eq!((opening.start_time, opening.end_time), (90.0, 180.0));
    assert_eq!(opening.provider, "chapters");
    let opening = chapter_skip_intervals(
        &chapters(&[(0, "Cold Open"), (120_000, "Opening"), (210_000, "Part A")]),
        DURATION_MS,
    );
    assert_eq!(find(&opening, "intro").unwrap().start_time, 120.0);
    let ed = chapter_skip_intervals(
        &chapters(&[(0, "Episode"), (1_300_000, "ED"), (1_390_000, "Preview")]),
        DURATION_MS,
    );
    assert_eq!(find(&ed, "outro").unwrap().start_time, 1300.0);
    let recap = chapter_skip_intervals(
        &chapters(&[(0, "Previously on..."), (60_000, "OP"), (150_000, "Episode")]),
        DURATION_MS,
    );
    assert_eq!(find(&recap, "recap").unwrap().start_time, 0.0);
}

#[test]
fn intro_is_an_opening_only_without_a_dedicated_one() {
    let alone = chapter_skip_intervals(
        &chapters(&[(0, "Intro"), (90_000, "Episode"), (1_320_000, "Credits")]),
        DURATION_MS,
    );
    assert_eq!(find(&alone, "intro").unwrap().start_time, 0.0);
    let demoted = chapter_skip_intervals(
        &chapters(&[
            (0, "Intro"),
            (60_000, "OP"),
            (150_000, "Episode"),
            (1_320_000, "ED"),
        ]),
        DURATION_MS,
    );
    let intros: Vec<&SkipInterval> = demoted.iter().filter(|i| i.kind == "intro").collect();
    assert_eq!(intros.len(), 1);
    assert_eq!(intros[0].start_time, 60.0);
}

#[test]
fn unknown_titles_few_chapters_and_out_of_range_durations_produce_nothing() {
    assert!(
        chapter_skip_intervals(
            &chapters(&[(0, "Chapter 1"), (300_000, "Chapter 2"), (600_000, "Chapter 3")]),
            DURATION_MS
        )
        .is_empty()
    );
    assert!(chapter_skip_intervals(&chapters(&[(0, "OP")]), DURATION_MS).is_empty());
    let short = chapter_skip_intervals(
        &chapters(&[(0, "Episode"), (1_300_000, "OP"), (1_302_000, "Part B")]),
        DURATION_MS,
    );
    assert!(find(&short, "intro").is_none());
    let long = chapter_skip_intervals(&chapters(&[(0, "OP"), (300_000, "Episode")]), DURATION_MS);
    assert!(find(&long, "intro").is_none());
}

// PR #3104 cases of `ChapterSkipIntervalsTest`.
#[test]
fn numbered_openings_and_endings_with_song_titles_match() {
    let intervals = chapter_skip_intervals(
        &chapters(&[
            (0, "Opening 4 - \"Bon Voyage!\" por Bon-Bon Blanco"),
            (111_000, "Parte A"),
            (619_000, "Parte B"),
            (1_315_000, "Ending 13 - \"Dream ship\" por Aiko Ikuta"),
            (1_386_000, "Adelanto"),
        ]),
        DURATION_MS,
    );
    assert_eq!(find(&intervals, "intro").unwrap().start_time, 0.0);
    assert_eq!(find(&intervals, "outro").unwrap().start_time, 1_315.0);
    let colon = chapter_skip_intervals(
        &chapters(&[
            (0, "Prologue"),
            (90_000, "OP: Cruel Angel's Thesis"),
            (180_000, "Episode"),
        ]),
        DURATION_MS,
    );
    assert!(find(&colon, "intro").is_some());
    assert!(
        chapter_skip_intervals(
            &chapters(&[
                (0, "Opening Night"),
                (90_000, "Ending Of The War"),
                (180_000, "Episode")
            ]),
            DURATION_MS
        )
        .is_empty()
    );
}

#[test]
fn end_credits_may_run_longer_than_an_ending() {
    let movie = chapter_skip_intervals(
        &chapters(&[(0, "Opening Titles"), (5_873_000, "End Credits")]),
        6_191_000,
    );
    assert_eq!(find(&movie, "outro").unwrap().start_time, 5_873.0);
    let too_long = chapter_skip_intervals(&chapters(&[(0, "Movie"), (5_000_000, "End Credits")]), 6_000_000);
    assert!(find(&too_long, "outro").is_none());
    let ed = chapter_skip_intervals(&chapters(&[(0, "Episode"), (1_100_000, "ED")]), DURATION_MS);
    assert!(find(&ed, "outro").is_none());
}

#[test]
fn case_insensitive_matching_and_suffixes() {
    let intervals = chapter_skip_intervals(
        &chapters(&[
            (0, "RECAP"),
            (60_000, "opening"),
            (150_000, "episode"),
            (1_300_000, "Ending Credits"),
        ]),
        DURATION_MS,
    );
    assert_eq!(intervals.len(), 3);
    let numbered = chapter_skip_intervals(
        &chapters(&[(0, "Prologue"), (90_000, "OP 2"), (180_000, "Episode")]),
        DURATION_MS,
    );
    assert!(find(&numbered, "intro").is_some());
    let theme = chapter_skip_intervals(
        &chapters(&[(0, "Cold Open"), (90_000, "Opening Theme"), (180_000, "Episode")]),
        DURATION_MS,
    );
    assert!(find(&theme, "intro").is_some());
}

#[test]
fn post_and_mid_credits_scenes_are_targets_not_segments() {
    let post = chapter_skip_intervals(
        &chapters(&[
            (0, "Movie"),
            (5_520_000, "Credits"),
            (5_700_000, "Post-Credits Scene"),
        ]),
        6_000_000,
    );
    assert!(
        post.iter()
            .filter(|i| i.start_time == 5700.0)
            .all(|i| i.kind == "post-credits")
    );
    assert!(
        post.iter()
            .any(|i| i.kind == "post-credits" && i.start_time == 5700.0)
    );
    assert!(
        post.iter()
            .any(|i| i.kind == "outro" && i.start_time == 5520.0 && i.end_time == 5700.0)
    );
    let mid = chapter_skip_intervals(
        &chapters(&[
            (0, "Movie"),
            (5_400_000, "Credits"),
            (5_600_000, "Mid-Credits Scene"),
            (5_700_000, "More Credits"),
        ]),
        6_000_000,
    );
    assert!(
        mid.iter()
            .any(|i| i.kind == "post-credits" && i.start_time == 5600.0)
    );
    assert!(
        mid.iter()
            .any(|i| i.kind == "outro" && i.start_time == 5400.0 && i.end_time == 5600.0)
    );
}

#[test]
fn scene_named_chapters_do_not_false_match() {
    assert!(
        chapter_skip_intervals(
            &chapters(&[
                (0, "The Opening"),
                (600_000, "The Journey"),
                (1_200_000, "The Ending"),
                (1_500_000, "Alternate Ending"),
            ]),
            1_800_000
        )
        .is_empty()
    );
    assert!(
        chapter_skip_intervals(&chapters(&[(0, "Ed arrives"), (300_000, "The battle")]), 600_000).is_empty()
    );
    assert!(
        chapter_skip_intervals(
            &chapters(&[(0, "Introduction"), (300_000, "Chapter 2")]),
            DURATION_MS
        )
        .is_empty()
    );
}

#[test]
fn last_chapter_uses_duration_as_end_time() {
    let intervals = chapter_skip_intervals(&chapters(&[(0, "Episode"), (1_200_000, "ED")]), DURATION_MS);
    assert_eq!(
        find(&intervals, "outro").unwrap().end_time,
        DURATION_MS as f64 / 1000.0
    );
}

// ---- MergeSkipIntervalsTest ----

#[test]
fn chapters_take_priority_and_fill_gaps_both_ways() {
    let api = vec![interval("intro", 85.0, 175.0, "introdb")];
    let chapters = vec![interval("intro", 90.0, 180.0, "chapters")];
    let merged = merge_skip_intervals(&api, &chapters, false);
    assert_eq!(merged.len(), 1);
    assert_eq!(merged[0].provider, "chapters");

    let api = vec![
        interval("intro", 85.0, 175.0, "introdb"),
        interval("recap", 0.0, 60.0, "introdb"),
    ];
    let merged = merge_skip_intervals(&api, &chapters, false);
    assert_eq!(merged.len(), 2);
    assert_eq!(find(&merged, "recap").unwrap().provider, "introdb");

    let chapters = vec![
        interval("intro", 90.0, 180.0, "chapters"),
        interval("outro", 1300.0, 1400.0, "chapters"),
    ];
    let merged = merge_skip_intervals(&api[..1], &chapters, false);
    assert_eq!(find(&merged, "outro").unwrap().provider, "chapters");
}

#[test]
fn empty_sides_and_uncategorized_intervals() {
    let api = vec![interval("intro", 85.0, 175.0, "introdb")];
    assert_eq!(merge_skip_intervals(&api, &[], false), api);
    let chapters = vec![interval("intro", 90.0, 180.0, "chapters")];
    assert_eq!(merge_skip_intervals(&[], &chapters, false), chapters);
    assert!(merge_skip_intervals(&[], &[], false).is_empty());
    let api = vec![
        interval("intro", 85.0, 175.0, "introdb"),
        interval("post-credits", 1350.0, 1400.0, "introdb"),
    ];
    let merged = merge_skip_intervals(&api, &chapters, false);
    assert_eq!(merged.len(), 2);
    assert_eq!(find(&merged, "post-credits").unwrap().provider, "introdb");
}

#[test]
fn movie_mode_prefers_api_entirely_and_falls_back_to_chapters() {
    let api = vec![
        interval("movie-credits", 5400.0, 5700.0, "introdb"),
        interval("post-credits", 5700.0, 5800.0, "introdb"),
    ];
    let chapters = vec![interval("outro", 5400.0, 6000.0, "chapters")];
    assert_eq!(merge_skip_intervals(&api, &chapters, true), api);
    assert_eq!(merge_skip_intervals(&[], &chapters, true), chapters);
}

#[test]
fn full_merge_with_all_categories() {
    let api = vec![
        interval("intro", 85.0, 175.0, "introdb"),
        interval("recap", 0.0, 60.0, "introdb"),
        interval("outro", 1280.0, 1380.0, "introdb"),
        interval("post-credits", 1380.0, 1440.0, "introdb"),
    ];
    let chapters = vec![
        interval("recap", 0.0, 55.0, "chapters"),
        interval("intro", 90.0, 180.0, "chapters"),
        interval("outro", 1300.0, 1400.0, "chapters"),
    ];
    let merged = merge_skip_intervals(&api, &chapters, false);
    assert_eq!(merged.len(), 4);
    for kind in ["recap", "intro", "outro"] {
        assert_eq!(find(&merged, kind).unwrap().provider, "chapters");
    }
    assert_eq!(find(&merged, "post-credits").unwrap().provider, "introdb");
}

// ---- Providers ----

#[test]
fn merge_by_priority_keeps_the_first_provider_per_category() {
    let merged = merge_by_priority(&[
        vec![interval("intro", 10.0, 90.0, "introdb")],
        vec![
            interval("op", 12.0, 92.0, "aniskip"),
            interval("ed", 1300.0, 1390.0, "aniskip"),
        ],
        vec![
            interval("recap", 0.0, 10.0, "animeskip"),
            interval("preview", 1.0, 2.0, "animeskip"),
        ],
    ]);
    let providers: Vec<(&str, &str)> = merged
        .iter()
        .map(|i| (i.kind.as_str(), i.provider.as_str()))
        .collect();
    assert_eq!(
        providers,
        vec![("intro", "introdb"), ("ed", "aniskip"), ("recap", "animeskip")]
    );
}

#[test]
fn aniskip_and_anime_skip_answers() {
    let body = r#"{"found":true,"results":[{"interval":{"startTime":10.5,"endTime":99.0},"skipType":"op","skipId":"x","episodeLength":1400}]}"#;
    assert_eq!(
        aniskip_intervals(body),
        vec![interval("op", 10.5, 99.0, "aniskip")]
    );
    assert!(aniskip_intervals(r#"{"found":false,"results":[]}"#).is_empty());
    assert_eq!(
        aniskip_url("123", 4),
        "https://api.aniskip.com/v2/skip-times/123/4?types=op&types=ed&types=recap&types=mixed-op&types=mixed-ed&episodeLength=0"
    );
    let shows = r#"{"data":{"findShowsByExternalId":[{"id":"a"},{"id":"b"}]}}"#;
    assert_eq!(anime_skip_show_ids(shows), vec!["a", "b"]);
    let episodes = r#"{"data":{"findEpisodesByShowId":[
        {"season":"1","number":"3","baseDuration":1430,"timestamps":[{"at":0,"type":{"name":"Intro"}},{"at":90,"type":{"name":"Canon"}}]},
        {"season":"1","number":"4","timestamps":[{"at":5,"type":{"name":"Intro"}},{"at":95,"type":{"name":"Canon"}}]}
    ]}}"#;
    assert_eq!(
        anime_skip_episode_intervals(episodes, 3, None),
        Some(vec![interval("op", 0.0, 90.0, "animeskip")])
    );
    assert_eq!(
        anime_skip_episode_intervals(episodes, 3, Some(2)),
        Some(Vec::new())
    );
}

#[test]
fn movie_skip_ids_prefer_imdb_then_resolvable_ids() {
    assert_eq!(
        movie_skip_ids(Some("tmdb:603"), Some("tt0133093")),
        vec![MovieSkipId::Imdb("tt0133093".into())]
    );
    assert_eq!(
        movie_skip_ids(Some("tmdb:603"), Some("mal:5114")),
        vec![
            MovieSkipId::Tmdb(603),
            MovieSkipId::Anime("mal".into(), "5114".into())
        ]
    );
    assert!(movie_skip_ids(Some("custom:abc"), None).is_empty());
}

#[test]
fn simkl_resolver_answers() {
    let search = r#"[{"type":"show","ids":{"simkl":1}},{"type":"anime","ids":{"simkl":2}}]"#;
    assert_eq!(simkl_search_match(search, None), Some((1, "tv".into())));
    assert_eq!(
        simkl_search_match(search, Some("anime")),
        Some((2, "anime".into()))
    );
    let details = r#"{"season":2,"ids":{"mal":"16498","anilist":16498,"imdb":"tt2560140","kitsu":""}}"#;
    let ids = simkl_details_ids(details, 2, "anime").unwrap();
    assert_eq!(ids.mal.as_deref(), Some("16498"));
    assert_eq!(ids.anilist.as_deref(), Some("16498"));
    assert_eq!(ids.kitsu, None);
    assert_eq!(ids.tvdb_season, Some(2));
    let episodes = r#"[{"episode":1,"tvdb":{"season":2,"episode":13}},{"episode":2},{"episode":0,"tvdb":{"season":1,"episode":1}}]"#;
    assert_eq!(
        simkl_episode_mapping(episodes),
        vec![SimklEpisodeMapping {
            anime_episode: 1,
            tvdb_season: 2,
            tvdb_episode: 13
        }]
    );
    let seasons =
        r#"{"mapped_tvdb_seasons":[{"simkl_id":10,"tvdb_season":1},{"simkl_id":11,"tvdb_season":2}]}"#;
    assert_eq!(simkl_mapped_seasons(seasons), Some(vec![(10, 1), (11, 2)]));
}

#[test]
fn submit_request_and_key_verification() {
    let request = SubmitIntroRequest::new("tt1", 1, 2, 10.5, 90.25, "intro");
    assert_eq!((request.start_ms, request.end_ms), (10_500, 90_250));
    let body = serde_json::to_value(&request).unwrap();
    assert_eq!(body["segment_type"], "intro");
    assert_eq!(body["imdb_id"], "tt1");
    assert!(introdb_key_valid_status(400));
    assert!(introdb_key_valid_status(201));
    assert!(!introdb_key_valid_status(401));
}
