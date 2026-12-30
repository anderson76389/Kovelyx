use super::*;

#[test]
fn retry_delays_match_upstream() {
    assert_eq!(trakt_watched_retry_delay_ms(0, Some("3")), 3_000);
    assert_eq!(trakt_watched_retry_delay_ms(2, None), 4_000);
    assert_eq!(trakt_watched_retry_delay_ms(9, None), 32_000);
    assert!(is_transient_trakt_watched_status(503));
    assert!(!is_transient_trakt_watched_status(404));
}

// Ported from `TraktTrackingProgressProviderTest`.

#[test]
fn continue_watching_cutoff_is_provider_policy() {
    let now = 100 * MILLIS_PER_DAY;
    assert_eq!(
        continue_watching_cutoff_epoch_ms(60, now),
        Some(40 * MILLIS_PER_DAY)
    );
    assert_eq!(
        continue_watching_cutoff_epoch_ms(TRAKT_CONTINUE_WATCHING_DAYS_CAP_ALL, now),
        None
    );
}

#[test]
fn optimistic_playback_next_up_seed_obeys_provider_threshold_and_freshness() {
    let now = 1_000_000;
    let mut recent = WatchProgressEntry::new("series", "show", "series", "show:1:4", "Show");
    recent.season_number = Some(1);
    recent.episode_number = Some(4);
    recent.last_position_ms = 940;
    recent.duration_ms = 1_000;
    recent.last_updated_epoch_ms = now - 1_000;
    recent.progress_percent = Some(95.0);
    recent.source = SOURCE_TRAKT_PLAYBACK.into();
    assert!(should_use_as_next_up_seed(&recent, now));
    let mut lower = recent.clone();
    lower.progress_percent = Some(94.0);
    assert!(!should_use_as_next_up_seed(&lower, now));
    let mut stale = recent.clone();
    stale.last_updated_epoch_ms = now - 4 * 60 * 1_000;
    assert!(!should_use_as_next_up_seed(&stale, now));
}

fn paused(content_id: &str, season: i32, episode: i32, percent: f32) -> WatchProgressEntry {
    let video_id = format!("{content_id}:{season}:{episode}");
    let mut entry = WatchProgressEntry::new("series", content_id, "series", &video_id, "Show");
    entry.season_number = Some(season);
    entry.episode_number = Some(episode);
    entry.progress_percent = Some(percent);
    entry.source = SOURCE_TRAKT_PLAYBACK.into();
    entry
}

fn watched(index: usize) -> WatchProgressEntry {
    let mut entry = paused(&format!("tt{index}"), 1, 1, 100.0);
    entry.is_completed = true;
    entry.source = SOURCE_TRAKT_HISTORY.into();
    entry
}

fn projection_of(progress: Vec<WatchProgressEntry>) -> TraktSnapshotProjection {
    let mut projection = TraktSnapshotProjection::default();
    projection.progress = progress;
    projection
}

#[test]
fn paused_episodes_are_listed_in_the_addon_numbering_once_known() {
    let projection = projection_of(vec![paused("tt1", 1, 25, 40.0), watched(2)]);
    assert_eq!(in_progress_episodes(&projection).len(), 1);
    let known = |id: &str, season: i32, episode: i32| {
        (id == "tt1" && (season, episode) == (1, 25)).then(|| EpisodeMappingEntry {
            season: 2,
            episode: 1,
            title: Some("Addon title".into()),
            video_id: Some("kitsu:1:1".into()),
            aired_at_ms: None,
        })
    };
    let entries = provider_entries(&projection, false, &mut TraktRemovals::default(), 0, known);
    assert_eq!(
        (entries[0].season_number, entries[0].episode_number),
        (Some(2), Some(1))
    );
    assert_eq!(entries[0].video_id, "kitsu:1:1");
    assert_eq!(entries[0].episode_title.as_deref(), Some("Addon title"));
    assert_eq!(entries[1], watched(2));
}

#[test]
fn only_the_latest_three_hundred_watched_shows_are_listed() {
    let mut progress: Vec<WatchProgressEntry> = (0..MAX_RECENT_HISTORY_SHOWS + 5).map(watched).collect();
    progress.push(paused("tt9999", 1, 1, 20.0));
    let entries = provider_entries(
        &projection_of(progress),
        false,
        &mut TraktRemovals::default(),
        0,
        |_, _, _| None,
    );
    assert_eq!(entries.len(), MAX_RECENT_HISTORY_SHOWS + 1);
    assert_eq!(entries.last().unwrap().parent_meta_id, "tt9999");
}

/// `applyOptimisticRemoval`: the listed playbacks leave at once, by any form of their id, and
/// come back after three minutes if Trakt still has them; watched rows never leave.
#[test]
fn removed_playbacks_are_hidden_for_three_minutes() {
    let projection = projection_of(vec![
        paused("tt1", 1, 1, 40.0),
        paused("tt1", 1, 2, 40.0),
        watched(1),
    ]);
    let mut removals = TraktRemovals::default();
    removals.apply(&[paused("tt1", 1, 1, 0.0)], 1_000);
    let list = |removals: &mut TraktRemovals, now| {
        provider_entries(&projection, false, removals, now, |_, _, _| None)
            .into_iter()
            .map(|entry| (entry.source.clone(), entry.episode_number))
            .collect::<Vec<_>>()
    };
    let playback = SOURCE_TRAKT_PLAYBACK.to_owned();
    let history = SOURCE_TRAKT_HISTORY.to_owned();
    assert_eq!(
        list(&mut removals, 2_000),
        [(playback.clone(), Some(2)), (history.clone(), Some(1))]
    );
    // The whole title.
    let mut title = paused("tt1", 1, 1, 0.0);
    (title.season_number, title.episode_number) = (None, None);
    removals.apply(&[title], 1_000);
    assert_eq!(list(&mut removals, 2_000), [(history, Some(1))]);
    assert_eq!(list(&mut removals, 1_000 + OPTIMISTIC_REMOVAL_TTL_MS).len(), 3);
}
