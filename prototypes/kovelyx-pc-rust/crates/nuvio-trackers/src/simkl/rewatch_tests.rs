//! `SimklRewatchPolicyTest` at `upstream/Dev` @ `7ecfd69ec`, the prior watches and the question
//! before a playback.

use std::sync::Arc;

use serde_json::json;

use super::*;
use crate::simkl::projections::test_support::{entry, media};
use crate::tracking_media::{TrackingEpisode, TrackingExternalIds, TrackingMediaKind};

const NOW: i64 = 10_000_000_000;

const STOP: StoppedPlayback = StoppedPlayback {
    action: TrackingScrobbleAction::Stop,
    progress_percent: 95.0,
    completion_threshold_percent: 80.0,
    has_running_session: false,
    consented: false,
    has_playback_session: true,
};

#[test]
fn only_automatic_mode_on_an_eligible_plan_records_a_finished_stop() {
    use SimklRewatchMode::{Automatic, Off, SemiAutomatic};
    let record = |mode, plan, playback: StoppedPlayback| should_record_rewatch_on_stop(mode, plan, &playback);
    assert!(record(Automatic, Some("pro"), STOP));
    assert!(record(Automatic, Some(" VIP "), STOP));
    for plan in [Some("free"), Some("unconfirmed"), None] {
        assert!(!record(Automatic, plan, STOP), "{plan:?}");
    }
    assert!(!record(SemiAutomatic, Some("pro"), STOP));
    assert!(!record(Off, Some("pro"), STOP));

    // The semi-automatic mode records where a run is open or the user said yes; Off never does.
    let running = StoppedPlayback {
        has_running_session: true,
        ..STOP
    };
    let consented = StoppedPlayback {
        consented: true,
        ..STOP
    };
    for playback in [running, consented] {
        assert!(record(SemiAutomatic, Some("pro"), playback));
        assert!(!record(SemiAutomatic, Some("free"), playback));
        assert!(!record(Off, Some("pro"), playback));
    }

    let unfinished = [
        StoppedPlayback {
            has_playback_session: false,
            ..STOP
        },
        StoppedPlayback {
            action: TrackingScrobbleAction::Pause,
            ..STOP
        },
        StoppedPlayback {
            action: TrackingScrobbleAction::Start,
            ..STOP
        },
        StoppedPlayback {
            progress_percent: 79.0,
            ..STOP
        },
        // Stopped at 85 with the credits at 93.
        StoppedPlayback {
            progress_percent: 85.0,
            completion_threshold_percent: 93.0,
            ..STOP
        },
    ];
    for playback in unfinished {
        assert!(!record(Automatic, Some("pro"), playback), "{playback:?}");
    }
}

#[test]
fn a_mark_is_a_repeat_only_while_the_mode_and_the_plan_allow_it() {
    use SimklRewatchMode::{Automatic, Off, SemiAutomatic};
    let on_mark = should_record_rewatch_on_mark;
    assert!(on_mark(Automatic, Some("pro"), true, false));
    assert!(on_mark(SemiAutomatic, Some("vip"), true, false));
    assert!(!on_mark(Off, Some("pro"), true, false));
    assert!(!on_mark(Automatic, Some("free"), true, false));
    assert!(!on_mark(Automatic, None, true, false));
    // A first watch stays one unless the user asked for a rewatch.
    assert!(!on_mark(Automatic, Some("pro"), false, false));
    assert!(on_mark(Automatic, Some("pro"), false, true));
    assert!(!on_mark(Off, Some("pro"), false, true));
}

#[test]
fn the_question_is_only_for_a_repeat_simkl_would_keep() {
    use SimklRewatchMode::{Automatic, Off, SemiAutomatic};
    let watched = |at: Option<i64>| SimklPriorWatch {
        was_watched: true,
        watched_at_epoch_ms: at,
    };
    let long_ago = watched(Some(NOW - MIN_GAP_MS));
    let ask = |mode, plan, prior, progress| should_ask_to_start_rewatch(mode, plan, prior, NOW, progress);
    assert!(ask(SemiAutomatic, Some("pro"), long_ago, 0.0));
    assert!(ask(SemiAutomatic, Some("pro"), watched(None), 0.0));
    assert!(!ask(Off, Some("pro"), long_ago, 0.0));
    assert!(!ask(Automatic, Some("pro"), long_ago, 0.0));
    assert!(!ask(SemiAutomatic, Some("free"), long_ago, 0.0));
    assert!(!ask(SemiAutomatic, None, long_ago, 0.0));
    // The resume of a playback past the bar begins no viewing.
    assert!(!ask(SemiAutomatic, Some("pro"), long_ago, 90.0));
    assert!(!ask(SemiAutomatic, Some("pro"), SimklPriorWatch::default(), 0.0));
    // Simkl folds a watch of the last two days into the one it has.
    let recent = watched(Some(NOW - MIN_GAP_MS + 1));
    assert!(!ask(SemiAutomatic, Some("pro"), recent, 0.0));
}

#[test]
fn a_plan_without_rewatches_keeps_the_mode_off() {
    use SimklRewatchMode::{Automatic, Off, SemiAutomatic};
    for (mode, plan, selectable) in [
        (Off, Some("free"), true),
        (Off, None, true),
        (SemiAutomatic, Some("free"), false),
        (Automatic, None, false),
        (SemiAutomatic, Some("pro"), true),
        (Automatic, Some("vip"), true),
    ] {
        assert_eq!(
            is_rewatch_mode_selectable(mode, plan),
            selectable,
            "{mode:?} {plan:?}"
        );
    }
}

#[test]
fn a_rewatch_counts_only_when_simkl_says_it_added_the_episode() {
    assert!(history_rewatch_was_recorded(Some("active"), 1));
    assert!(history_rewatch_was_recorded(Some(" Completed "), 2));
    assert!(!history_rewatch_was_recorded(Some("active"), 0));
    assert!(!history_rewatch_was_recorded(Some("too_soon"), 1));
    assert!(!history_rewatch_was_recorded(None, 1));
}

fn reference(kind: TrackingMediaKind, episode: Option<(Option<i32>, i32)>) -> TrackingMediaReference {
    TrackingMediaReference {
        kind,
        title: Some("Title".into()),
        year: None,
        ids: TrackingExternalIds {
            imdb: Some("tt1".into()),
            ..TrackingExternalIds::default()
        },
        episode: episode.map(|(season, number)| TrackingEpisode {
            season,
            number,
            ..TrackingEpisode::default()
        }),
        catalog: None,
        poster_url: None,
    }
}

const WATCHED_AT: &str = "1970-01-01T00:00:01Z";

fn row(
    media_type: SimklMediaType,
    status: Option<crate::simkl::models::SimklListStatus>,
) -> SimklLibraryEntry {
    entry(media_type, media("Title", json!({"imdb": "tt1"})), status)
}

fn prior(row: SimklLibraryEntry, media: &TrackingMediaReference) -> SimklPriorWatch {
    let snapshot = SimklSyncSnapshot {
        entries: vec![row],
        ..SimklSyncSnapshot::default()
    };
    snapshot.prior_watch_for_mark(media, media)
}

#[test]
fn a_prior_watch_is_the_canonical_one_of_the_item() {
    use crate::simkl::models::SimklListStatus;
    let watched = SimklPriorWatch {
        was_watched: true,
        watched_at_epoch_ms: Some(1_000),
    };
    let mut show = row(SimklMediaType::Shows, Some(SimklListStatus::Watching));
    show.seasons = serde_json::from_value(json!([{"number": 1, "episodes": [
        {"number": 1, "watched_at": WATCHED_AT},
        {"number": 2}
    ]}]))
    .unwrap();
    let of = |season, number| {
        prior(
            show.clone(),
            &reference(TrackingMediaKind::Show, Some((Some(season), number))),
        )
    };
    assert_eq!(of(1, 1), watched);
    assert_eq!(of(1, 2), SimklPriorWatch::default());
    assert_eq!(of(2, 1), SimklPriorWatch::default());

    // A film counts unless it is only planned.
    let film = |status| {
        let mut film = row(SimklMediaType::Movies, Some(status));
        film.last_watched_at = Some(WATCHED_AT.into());
        prior(film, &reference(TrackingMediaKind::Movie, None))
    };
    assert_eq!(film(SimklListStatus::Completed), watched);
    assert_eq!(film(SimklListStatus::PlanToWatch), SimklPriorWatch::default());
}

/// An account without episode rows still names the next episode or the last one.
#[test]
fn the_summary_markers_decide_only_without_episode_rows() {
    let summary = |next: Option<&str>, last: Option<&str>| {
        let mut row = row(SimklMediaType::Shows, None);
        row.next_to_watch = next.map(str::to_owned);
        row.last_watched = last.map(str::to_owned);
        row.last_watched_at = Some(WATCHED_AT.into());
        row
    };
    let was_watched = |row: SimklLibraryEntry, season, number| {
        prior(row, &reference(TrackingMediaKind::Show, Some((season, number)))).was_watched
    };
    assert!(was_watched(summary(Some("S02E03"), None), Some(2), 2));
    assert!(!was_watched(summary(Some("S02E03"), None), Some(2), 3));
    assert!(was_watched(summary(None, Some("S02E03")), Some(2), 3));
    assert!(!was_watched(summary(None, Some("S02E03")), Some(2), 4));
    assert!(was_watched(summary(None, Some("E7")), None, 7));
    // A flat number against a seasoned one, a special and a broken marker say nothing.
    assert!(!was_watched(summary(None, Some("E7")), Some(1), 7));
    assert!(!was_watched(summary(None, Some("S02E03")), Some(0), 1));
    assert!(!was_watched(summary(None, Some("Sx")), Some(1), 1));
    let mut with_rows = summary(None, Some("S02E03"));
    with_rows.seasons =
        serde_json::from_value(json!([{"number": 1, "episodes": [{"number": 1, "watched_at": WATCHED_AT}]}]))
            .unwrap();
    assert!(!was_watched(with_rows, Some(2), 2));
}

const SHOW_TIMEOUT: Duration = Duration::from_millis(100);

fn series(number: i32) -> TrackingMediaReference {
    reference(TrackingMediaKind::Show, Some((Some(1), number)))
}

/// Raises a question and waits until it is on screen.
async fn asked(consent: &Arc<RewatchConsent>, number: i32) -> tokio::task::JoinHandle<()> {
    let task = {
        let consent = Arc::clone(consent);
        tokio::spawn(async move {
            consent.ask_and_await(&series(number), SHOW_TIMEOUT).await;
        })
    };
    let mut question = consent.subscribe();
    question.wait_for(RewatchQuestionState::is_open).await.unwrap();
    consent.mark_question_shown();
    task
}

#[tokio::test]
async fn an_answer_holds_for_the_series() {
    let consent = Arc::new(RewatchConsent::default());
    let task = asked(&consent, 1).await;
    // A question on screen has no deadline.
    tokio::time::sleep(SHOW_TIMEOUT * 3).await;
    assert!(!task.is_finished());
    consent.answer(RewatchAnswer::Grant);
    task.await.unwrap();
    assert!(consent.granted_for(&series(2)));
    // The next episode of an answered series is not asked about.
    consent.ask_and_await(&series(2), SHOW_TIMEOUT).await;
    // The account runs the series now, so its next run asks again.
    consent.release_grant(&series(2));
    assert!(!consent.granted_for(&series(2)));

    let task = asked(&consent, 3).await;
    consent.answer(RewatchAnswer::Decline);
    task.await.unwrap();
    assert!(!consent.granted_for(&series(3)));
    // A no outlives the playback, unlike a closed question.
    consent.clear_dismissal(&series(3));
    consent.ask_and_await(&series(4), SHOW_TIMEOUT).await;

    // Another profile starts without answers.
    consent.clear();
    let task = asked(&consent, 5).await;
    consent.answer(RewatchAnswer::Dismiss);
    task.await.unwrap();
    consent.ask_and_await(&series(5), SHOW_TIMEOUT).await;
    consent.clear_dismissal(&series(5));
    let task = asked(&consent, 6).await;
    // Signing out closes the question and lets the playback go on.
    consent.clear();
    task.await.unwrap();
}

/// A question nothing can show must not hold the playback back.
#[tokio::test]
async fn a_question_nobody_shows_lets_the_playback_start() {
    let consent = RewatchConsent::default();
    let started = std::time::Instant::now();
    consent.ask_and_await(&series(1), SHOW_TIMEOUT).await;
    assert!(started.elapsed() >= SHOW_TIMEOUT);
    assert!(!consent.subscribe().borrow().is_open());
    assert!(!consent.granted_for(&series(1)));
    // Dismissed until that playback ends: the next call returns at once.
    consent
        .ask_and_await(&series(1), Duration::from_secs(3_600))
        .await;
}
