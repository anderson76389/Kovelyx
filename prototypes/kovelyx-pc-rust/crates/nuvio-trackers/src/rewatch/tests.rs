//! `ContinueWatchingRewatchMarksTest`, `RewatchRunDismissalsTest` and `RewatchRunStepOfferTest` at
//! `upstream/Dev` @ `7ecfd69ec`, and `applyRewatchRunPositions`.

use super::*;
use crate::WatchedItem;
use crate::next_up::cards_awaiting_next_up;

const SHOW: &str = "tt0000001";
const OTHER: &str = "tt0000002";
const TODAY: &str = "2026-10-19";

fn run(season: i32, episode: i32, marked_at: i64) -> RewatchRunPosition {
    RewatchRunPosition {
        content_id: SHOW.into(),
        season_number: season,
        episode_number: episode,
        marked_at_epoch_ms: marked_at,
        ..RewatchRunPosition::default()
    }
}

fn next_up(number: (i32, i32), seed: (i32, i32)) -> ContinueWatchingItem {
    let entry = crate::WatchProgressEntry {
        season_number: Some(number.0),
        episode_number: Some(number.1),
        ..crate::WatchProgressEntry::new(
            "series",
            SHOW,
            "series",
            &format!("{SHOW}:{}:{}", number.0, number.1),
            "Show",
        )
    };
    ContinueWatchingItem {
        is_next_up: true,
        next_up_seed_season_number: Some(seed.0),
        next_up_seed_episode_number: Some(seed.1),
        ..entry.to_continue_watching_item()
    }
}

/// The seed of a series watched up to `number`.
fn seed(id: &str, number: (i32, i32), marked_at: i64) -> Seed {
    let mut item = WatchedItem::new(id, "series", "Show", Some(number.0), Some(number.1));
    item.marked_at_epoch_ms = marked_at;
    crate::next_up::seeds(&[], &[item], true).remove(0)
}

fn positions(seeds: &[Seed]) -> Vec<(&str, i32, i32, bool)> {
    seeds
        .iter()
        .map(|seed| (seed.id.as_str(), seed.season, seed.episode, seed.is_rewatch_run))
        .collect()
}

#[test]
fn a_newer_run_moves_the_seed_and_an_older_one_does_not() {
    let moved = apply_rewatch_run_positions(
        vec![seed(SHOW, (3, 10), 1_000), seed(OTHER, (1, 4), 5_000)],
        &[run(1, 2, 2_000)],
    );
    assert_eq!(positions(&moved), vec![(SHOW, 1, 2, true), (OTHER, 1, 4, false)]);
    assert_eq!(moved[0].timestamp, 2_000);

    // The canonical watch is newer: the run neither moves the seed nor decides its card.
    let kept = apply_rewatch_run_positions(vec![seed(SHOW, (3, 10), 3_000)], &[run(1, 2, 2_000)]);
    assert_eq!(positions(&kept), vec![(SHOW, 3, 10, false)]);
}

#[test]
fn a_series_only_a_run_knows_joins_the_row_once() {
    let run_by_key = RewatchRunPosition {
        match_keys: vec!["tmdb:9".into()],
        ..run(1, 2, 9_000)
    };
    let seeds = apply_rewatch_run_positions(
        vec![seed(OTHER, (1, 4), 5_000)],
        std::slice::from_ref(&run_by_key),
    );
    assert_eq!(positions(&seeds), vec![(SHOW, 1, 2, true), (OTHER, 1, 4, false)]);
    // A seed under another id of the series is the same series.
    let seeds = apply_rewatch_run_positions(vec![seed("tmdb:9", (1, 4), 5_000)], &[run_by_key]);
    assert_eq!(positions(&seeds), vec![("tmdb:9", 1, 2, true)]);
}

#[test]
fn a_mark_of_the_runs_own_next_up_card_advances_the_run() {
    let mut optimistic = OptimisticRewatchRuns::default();
    let advanced = optimistic
        .record_mark(1, &next_up((1, 3), (1, 2)), &[run(1, 2, 1_000)], 5_000)
        .unwrap();
    assert_eq!(advanced, run(1, 3, 5_000));
    // The next mark builds on the held run while the account still says episode 2.
    let advanced = optimistic
        .record_mark(1, &next_up((1, 4), (1, 3)), &[run(1, 2, 1_000)], 6_000)
        .unwrap();
    assert_eq!(advanced, run(1, 4, 6_000));
}

#[test]
fn a_canonical_card_seeded_elsewhere_does_not_advance_the_run() {
    let mut optimistic = OptimisticRewatchRuns::default();
    let card = next_up((4, 1), (3, 10));
    assert_eq!(optimistic.record_mark(1, &card, &[run(1, 2, 1_000)], 5_000), None);
    assert_eq!(optimistic.record_mark(1, &card, &[], 5_000), None);
}

#[test]
fn an_optimistic_run_behind_the_account_is_not_built_on() {
    let mut optimistic = OptimisticRewatchRuns::default();
    optimistic
        .record_mark(1, &next_up((1, 10), (1, 9)), &[run(1, 9, 1_000)], 2_000)
        .unwrap();
    let advanced = optimistic
        .record_mark(1, &next_up((2, 2), (2, 1)), &[run(2, 1, 3_000)], 5_000)
        .unwrap();
    assert_eq!(advanced, run(2, 2, 5_000));
}

#[test]
fn a_flat_run_advances_by_number() {
    let mut optimistic = OptimisticRewatchRuns::default();
    let advanced = optimistic
        .record_mark(1, &next_up((1, 3), (0, 2)), &[run(0, 2, 1_000)], 5_000)
        .unwrap();
    assert_eq!(advanced, run(0, 3, 5_000));
}

#[test]
fn the_held_run_replaces_the_accounts_in_its_own_profile_only() {
    let mut optimistic = OptimisticRewatchRuns::default();
    let account = [run(1, 2, 1_000)];
    let held = optimistic
        .record_mark(1, &next_up((1, 3), (1, 2)), &account, 9_000)
        .unwrap();
    assert_eq!(optimistic.row_runs(1, &account), vec![held.clone()]);
    assert_eq!(optimistic.row_runs(2, &account), account.to_vec());

    // A release of an older hold leaves a later one alone.
    let later = optimistic
        .record_mark(1, &next_up((1, 4), (1, 3)), &account, 9_500)
        .unwrap();
    assert!(!optimistic.release(1, &held));
    assert!(!optimistic.release(2, &later));
    assert!(optimistic.release(1, &later));
    assert_eq!(optimistic.row_runs(1, &account), account.to_vec());
}

#[test]
fn the_account_catches_up_at_the_mark_past_it_or_when_the_run_is_gone() {
    let optimistic = run(1, 10, 1_000);
    assert!(!account_caught_up(&[run(1, 9, 1_000)], &optimistic));
    assert!(account_caught_up(&[run(1, 10, 1_000)], &optimistic));
    assert!(account_caught_up(&[run(2, 1, 1_000)], &optimistic));
    assert!(account_caught_up(&[], &optimistic));
}

#[test]
fn only_the_card_seeded_at_the_run_is_its_card() {
    let runs = [run(1, 2, 1_000)];
    assert!(is_rewatch_run_card(&runs, SHOW, Some(1), Some(2)));
    assert!(!is_rewatch_run_card(&runs, SHOW, Some(3), Some(10)));
    assert!(!is_rewatch_run_card(&runs, OTHER, Some(1), Some(2)));
}

#[test]
fn a_run_on_screen_overrides_the_dismissal_of_its_title() {
    let runs = [RewatchRunPosition {
        match_keys: vec![format!("imdb:{SHOW}")],
        ..run(1, 2, 1_000)
    }];
    let on_run = [seed(SHOW, (1, 2), 1_000)];
    for (id, overridden) in [(SHOW, true), ("imdb:tt0000001", true), (OTHER, false)] {
        assert_eq!(is_dismissal_overridden(&on_run, &runs, id), overridden, "{id}");
        assert!(!is_dismissal_overridden(&on_run, &[], id));
        // A run behind the canonical card does not lead its series.
        assert!(!is_dismissal_overridden(&[seed(SHOW, (3, 10), 2_000)], &runs, id));
    }
}

fn details(videos: &[(i32, i32, &str)]) -> MetaDetails {
    MetaDetails {
        id: "show".into(),
        kind: "series".into(),
        name: "Show".into(),
        videos: videos
            .iter()
            .map(|(season, episode, released)| MetaVideo {
                id: format!("s{season}e{episode}"),
                title: format!("Episode {episode}"),
                season: Some(*season),
                episode: Some(*episode),
                released: Some((*released).to_owned()),
                ..MetaVideo::default()
            })
            .collect(),
        ..MetaDetails::default()
    }
}

#[test]
fn the_step_after_a_run_follows_the_unaired_setting() {
    let offered = |videos: &[(i32, i32, &str)], show_unaired: bool| {
        let meta = details(videos);
        offerable_episode_after_run(&meta, (1, 2), show_unaired, TODAY).and_then(number)
    };
    // A hidden unaired step is skipped and the first aired one is offered.
    assert_eq!(
        offered(&[(1, 3, "2026-10-30"), (1, 4, "2026-10-01")], false),
        Some((1, 4))
    );
    assert_eq!(offered(&[(1, 3, "2026-10-30")], true), Some((1, 3)));
    // The next season only within seven days.
    assert_eq!(offered(&[(2, 1, "2026-10-25")], true), Some((2, 1)));
    assert_eq!(offered(&[(2, 1, "2027-01-10")], true), None);
    assert!(has_episode_after_run(&details(&[(2, 1, "2027-01-10")]), (1, 2)));
    assert!(!has_episode_after_run(&details(&[(1, 2, "2026-01-10")]), (1, 2)));
}

/// `resolveHomeNextUpCandidate(rewatchRun = …)`: the run's step, nothing while it may not be shown,
/// and no other position of the series.
#[test]
fn the_card_of_a_run_offers_its_next_step() {
    let mut meta = details(&[
        (1, 1, "2026-01-01"),
        (1, 2, "2026-01-08"),
        (1, 3, "2026-01-15"),
        (1, 4, "2026-12-30"),
    ]);
    meta.id = SHOW.into();
    meta.poster = Some("poster".into());
    let now = 1_792_400_000_000;
    let card = |run_episode: i32, show_unaired: bool| {
        Seed::of_run(&run(1, run_episode, 1_000))
            .resolve_candidate(&meta, TODAY, now, show_unaired, None)
            .unwrap()
            .map(|(_, item)| item)
    };
    let next = card(1, false).unwrap();
    assert_eq!((next.season_number, next.episode_number), (Some(1), Some(2)));
    assert!(is_rewatch_run_card(
        &[run(1, 1, 1_000)],
        SHOW,
        next.next_up_seed_season_number,
        next.next_up_seed_episode_number
    ));
    assert!(card(3, false).is_none());
    assert_eq!(card(3, true).and_then(|item| item.episode_number), Some(4));
    assert!(card(4, true).is_none());
}

// `HomeScreenTest.aShownCardWaitsForTheNextUpOfItsNewSeed` and
// `aCardLeavesOnceItsSeedIsSettledDismissedOrHidden`.
#[test]
fn a_shown_card_waits_for_the_next_up_of_its_new_seed() {
    let shown = [next_up((1, 4), (1, 3))];
    let pending = [seed(SHOW, (1, 4), 7_000)];
    let awaiting = |placed: &[&str], pending: &[Seed], dismissed: bool, hidden: bool| {
        let placed = placed.iter().map(|id| (*id).to_owned()).collect();
        cards_awaiting_next_up(&shown, &placed, pending, |_| dismissed, |_| hidden)
    };
    let waiting = awaiting(&[OTHER], &pending, false, false);
    assert_eq!(waiting.len(), 1);
    assert_eq!(waiting[0].0, 7_000);
    assert!(awaiting(&[SHOW], &pending, false, false).is_empty());
    assert!(awaiting(&[], &[], false, false).is_empty());
    assert!(awaiting(&[], &pending, true, false).is_empty());
    assert!(awaiting(&[], &pending, false, true).is_empty());
}
