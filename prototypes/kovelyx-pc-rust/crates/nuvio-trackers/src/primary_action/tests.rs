use super::*;

const TODAY: &str = "2026-03-30";
/// 2026-03-30T12:00:00Z.
const NOW: i64 = 1_774_872_000_000;

fn video(id: &str, season: i32, episode: i32, released: Option<&str>) -> MetaVideo {
    MetaVideo {
        id: id.into(),
        title: format!("Episode {episode}"),
        released: released.map(str::to_owned),
        available: true,
        season: Some(season),
        episode: Some(episode),
        ..MetaVideo::default()
    }
}

fn show(videos: Vec<MetaVideo>) -> MetaDetails {
    MetaDetails {
        id: "show".into(),
        kind: "series".into(),
        name: "Show".into(),
        videos,
        ..MetaDetails::default()
    }
}

fn three() -> Vec<MetaVideo> {
    vec![
        video("ep1", 1, 1, Some("2026-03-01")),
        video("ep2", 1, 2, Some("2026-03-08")),
        video("ep3", 1, 3, Some("2026-03-15")),
    ]
}

fn progress(season: i32, episode: i32, updated: i64, position: i64, completed: bool) -> WatchProgressEntry {
    let mut entry = WatchProgressEntry::new(
        "series",
        "show",
        "series",
        &format!("show:{season}:{episode}"),
        "Show",
    );
    entry.season_number = Some(season);
    entry.episode_number = Some(episode);
    entry.last_updated_epoch_ms = updated;
    entry.last_position_ms = position;
    entry.is_completed = completed;
    entry
}

fn mark(season: i32, episode: i32, at: i64) -> WatchedItem {
    let mut item = WatchedItem::new("show", "series", "Show", Some(season), Some(episode));
    item.marked_at_epoch_ms = at;
    item
}

fn decide(
    meta: &MetaDetails,
    entries: &[WatchProgressEntry],
    watched: &[WatchedItem],
    allow_rewatch: bool,
) -> Option<SeriesPrimaryAction> {
    series_primary_action(
        meta,
        entries,
        watched,
        |_| false,
        TODAY,
        NOW,
        true,
        false,
        allow_rewatch,
        None,
    )
}

/// `consumeResumePrompt` (`ResumePromptRepository.kt:55-66`) takes the next released episode
/// (`SeriesPlaybackResolver.kt:66-130`) and builds the card from the progress row, so a title
/// without artwork still offers its next episode (audit CW-12).
#[test]
fn resume_prompt_next_episode_needs_no_artwork() {
    let mut videos = three();
    videos.push(video("ep4", 1, 4, Some("2026-04-15")));
    videos.push(video("sp1", 0, 1, Some("2026-03-02")));
    let meta = show(videos);
    let next = next_released_episode(&meta, 1, 1, TODAY, NOW).expect("next episode");
    assert_eq!(next.id, "ep2");
    let item = progress(1, 1, 1, 0, true).to_up_next_continue_watching_item(next);
    assert_eq!(item.video_id, "ep2");
    assert_eq!((item.season_number, item.episode_number), (Some(1), Some(2)));
    assert_eq!((item.poster, item.image_url), (None, None));
    // After the last aired episode, neither the unaired one nor the special is next.
    assert!(next_released_episode(&meta, 1, 3, TODAY, NOW).is_none());
}

// Upstream PR #3008 (`decideSeriesPrimaryAction_prefers_resume_when_watchedRecord_is_behind`).
#[test]
fn a_completion_behind_the_resume_keeps_it_in_furthest_mode_only() {
    let videos = (1..=5)
        .map(|episode| video(&format!("ep{episode}"), 2, episode, Some("2026-03-01")))
        .collect();
    let meta = show(videos);
    let resume = [progress(2, 4, 100, 15_000, false)];
    let decide = |watched: &[WatchedItem], prefer_furthest: bool| {
        series_primary_action(
            &meta,
            &resume,
            watched,
            |_| false,
            TODAY,
            NOW,
            prefer_furthest,
            false,
            false,
            None,
        )
        .expect("action")
    };
    let kept = decide(&[mark(2, 2, 300)], true);
    assert_eq!(kept.label, "Resume S2 E4");
    assert_eq!(kept.resume_position_ms, Some(15_000));
    // Recency mode: any newer completion retires the resume.
    let recency = decide(&[mark(2, 2, 300)], false);
    assert_eq!(recency.label, "Next Up \u{2022} S2 E3");
    // The same episode, newer, retires it in furthest mode too.
    assert_eq!(decide(&[mark(2, 4, 300)], true).label, "Next Up \u{2022} S2 E5");
}

#[test]
fn restarts_completed_series_from_first_episode() {
    let meta = MetaDetails {
        default_video_id: Some("ep2".into()),
        ..show(three())
    };
    let action = decide(&meta, &[progress(1, 3, 100, 0, true)], &[], true).unwrap();
    assert_eq!(action.video_id, "show:1:1");
    assert_eq!(action.label, "Watch again S1 E1");
    assert_eq!(action.resume_position_ms, None);
}

#[test]
fn has_no_next_up_after_final_episode() {
    assert_eq!(decide(&show(three()), &[], &[mark(1, 3, 100)], false), None);
}

#[test]
fn does_not_rewatch_unavailable_episodes() {
    let videos = three()
        .into_iter()
        .map(|video| MetaVideo {
            available: false,
            released: None,
            ..video
        })
        .collect();
    assert_eq!(decide(&show(videos), &[], &[mark(1, 3, 100)], true), None);
}

#[test]
fn prefers_up_next_when_completed_is_newer_than_resume() {
    let action = decide(
        &show(three()),
        &[progress(1, 2, 100, 1_000, false)],
        &[mark(1, 2, 200)],
        true,
    )
    .unwrap();
    assert_eq!(action.label, "Next Up \u{2022} S1 E3");
    assert_eq!(action.video_id, "show:1:3");
    assert_eq!(action.episode_number, Some(3));
}

#[test]
fn prefers_resume_when_resume_is_newer_than_completed() {
    let action = decide(
        &show(three()),
        &[progress(1, 2, 300, 1_500, false)],
        &[mark(1, 1, 200)],
        true,
    )
    .unwrap();
    assert_eq!(action.label, "Resume S1 E2");
    assert_eq!(action.video_id, "show:1:2");
    assert_eq!(action.resume_position_ms, Some(1_500));
}

#[test]
fn skips_specials_for_initial_play() {
    let videos = vec![
        video("sp1", 0, 1, Some("2026-01-01")),
        video("ep1", 1, 1, Some("2026-01-15")),
        video("ep2", 1, 2, Some("2026-01-22")),
        video("ep3", 2, 1, Some("2026-03-01")),
    ];
    let action = decide(&show(videos), &[], &[], false).unwrap();
    assert_eq!(action.label, "Play S1 E1");
    assert_eq!(action.video_id, "show:1:1");
}

#[test]
fn falls_back_to_specials_when_no_main_season() {
    let videos = vec![
        video("sp1", 0, 1, Some("2026-01-01")),
        video("sp2", 0, 2, Some("2026-01-15")),
    ];
    assert_eq!(
        decide(&show(videos), &[], &[], false).unwrap().label,
        "Play S0 E1"
    );
}

#[test]
fn skips_watched_episodes_after_rewatch() {
    let videos = vec![
        video("ep1", 1, 1, Some("2026-01-01")),
        video("ep2", 1, 2, Some("2026-01-08")),
        video("ep3", 1, 3, Some("2026-01-15")),
        video("ep4", 2, 1, Some("2026-03-01")),
        video("ep5", 2, 2, Some("2026-03-08")),
    ];
    let entries = [
        progress(1, 1, 100, 0, true),
        progress(1, 2, 200, 0, true),
        progress(1, 3, 300, 0, true),
        progress(2, 1, 400, 0, true),
        progress(1, 1, 900, 0, true),
    ];
    let action = decide(&show(videos), &entries, &[], false).unwrap();
    assert_eq!(action.label, "Next Up \u{2022} S2 E2");
    assert_eq!(action.video_id, "show:2:2");
}

#[test]
fn global_index_fallback_ignores_specials() {
    let videos = vec![
        video("sp1", 0, 1, Some("2026-01-01")),
        video("s1e1", 1, 1, Some("2026-01-08")),
        video("s1e2", 1, 2, Some("2026-01-15")),
        video("s2e1", 2, 1, Some("2026-01-22")),
        video("s2e2", 2, 2, Some("2026-01-29")),
    ];
    let action = decide(&show(videos), &[], &[mark(1, 3, 100)], false).unwrap();
    assert_eq!(action.video_id, "show:2:2");
}

#[test]
fn watched_keys_count_as_marks_and_excluded_seasons_are_skipped() {
    let videos = vec![
        video("ep1", 1, 1, Some("2026-01-01")),
        video("ep2", 1, 2, Some("2026-01-08")),
        video("ep3", 2, 1, Some("2026-02-01")),
    ];
    let meta = show(videos);
    let action = series_primary_action(
        &meta,
        &[],
        &[],
        |video| video.id == "ep1",
        TODAY,
        NOW,
        true,
        false,
        false,
        None,
    )
    .unwrap();
    assert_eq!(action.video_id, "show:1:2");

    let mut excluded = progress(1, 2, 100, 0, true);
    excluded.excluded_next_up_seasons.insert(2);
    assert_eq!(decide(&meta, &[excluded], &[], false), None);
}

fn run_at(season: i32, episode: i32, marked_at: i64) -> RewatchRunPosition {
    RewatchRunPosition {
        content_id: "show".into(),
        season_number: season,
        episode_number: episode,
        marked_at_epoch_ms: marked_at,
        ..RewatchRunPosition::default()
    }
}

// `RewatchPlayActionTest`.
#[test]
fn a_run_follows_the_canonical_marks_newer_than_itself() {
    let next = Some((1, 8));
    let action = |mark, marked_at| rewatch_play_action(1_000, next, Some(((1, mark), marked_at)));
    assert_eq!(action(8, 2_000), RewatchPlayAction::Advance);
    assert_eq!(action(9, 2_000), RewatchPlayAction::Reject);
    assert_eq!(action(10, 500), RewatchPlayAction::Keep);
    assert_eq!(action(5, 2_000), RewatchPlayAction::Keep);
    assert_eq!(
        rewatch_play_action(0, next, Some(((1, 10), 2_000))),
        RewatchPlayAction::Keep
    );
    assert_eq!(
        rewatch_play_action(1_000, None, Some(((1, 5), 2_000))),
        RewatchPlayAction::Reject
    );
}

#[test]
fn the_play_action_follows_an_open_run() {
    let mut videos = three();
    videos.push(video("ep4", 1, 4, Some("2026-04-15")));
    let meta = show(videos);
    let watched: Vec<WatchedItem> = (1..=3).map(|episode| mark(1, episode, 100)).collect();
    let decide =
        |entries: &[WatchProgressEntry], watched: &[WatchedItem], run: Option<RewatchRunPosition>| {
            series_primary_action(
                &meta,
                entries,
                watched,
                |_| false,
                TODAY,
                NOW,
                true,
                false,
                true,
                run.as_ref(),
            )
            .unwrap()
        };
    // Watched to its end: from the first episode again.
    let again = decide(&[], &watched, None);
    assert_eq!(again.kind, SeriesPrimaryActionKind::WatchAgain);
    assert_eq!(again.label, "Watch again S1 E1");
    // An open run at S01E01 goes on with S01E02, from its saved position when it has one.
    let step = decide(&[], &watched, Some(run_at(1, 1, 1_000)));
    assert_eq!(
        (step.kind, step.video_id.as_str()),
        (SeriesPrimaryActionKind::UpNext, "show:1:2")
    );
    let paused = decide(
        &[progress(1, 2, 300, 1_500, false)],
        &[],
        Some(run_at(1, 1, 1_000)),
    );
    assert_eq!(paused.label, "Resume S1 E2");
    assert_eq!(paused.resume_position_ms, Some(1_500));
    // A newer mark of the step moves on by one; a run past the last aired episode decides nothing.
    let moved = decide(&[], &[mark(1, 2, 2_000)], Some(run_at(1, 1, 1_000)));
    assert_eq!(moved.video_id, "show:1:3");
    let ended = decide(&[], &watched, Some(run_at(1, 3, 1_000)));
    assert_eq!(ended.kind, SeriesPrimaryActionKind::WatchAgain);
}
