//! `SimklRewatchRunsTest` at `upstream/Dev` @ `7ecfd69ec`, and the reads the writes pin their
//! session with.

use serde_json::json;

use super::*;
use crate::simkl::models::{SimklEpisode, SimklListStatus, SimklMediaType, SimklSeason};
use crate::simkl::projections::test_support::media;
use crate::tracking_media::{TrackingEpisode, TrackingExternalIds};

const PREF: SimklAnimeIdPreference = SimklAnimeIdPreference::Imdb;
const OLD: &str = "2026-03-01T20:00:00Z";
const NEWER: &str = "2026-08-01T20:00:00Z";

/// `(season, episode, watched at)`.
type Marked = (i32, i32, &'static str);

fn dark() -> SimklMedia {
    media("Dark", json!({"simkl": 39687, "imdb": "tt5753856"}))
}

fn other() -> SimklMedia {
    media("Other", json!({"simkl": 39690, "imdb": "tt039690"}))
}

fn row(media: SimklMedia, rewatched: &[Marked]) -> SimklLibraryEntry {
    let mut seasons: Vec<SimklSeason> = Vec::new();
    for (season, episode, watched_at) in rewatched {
        let episode = SimklEpisode {
            number: Some(*episode),
            watched_at: Some((*watched_at).to_owned()),
            ..SimklEpisode::default()
        };
        match seasons.iter_mut().find(|row| row.number == Some(*season)) {
            Some(row) => row.episodes.push(episode),
            None => seasons.push(SimklSeason {
                number: Some(*season),
                episodes: vec![episode],
            }),
        }
    }
    SimklLibraryEntry {
        media_type: SimklMediaType::Shows,
        status: Some(SimklListStatus::Completed),
        last_watched_at: rewatched.iter().map(|row| row.2.to_owned()).max(),
        show: Some(media),
        seasons,
        ..SimklLibraryEntry::default()
    }
}

fn session(id: i64, status: &str, media: SimklMedia, rewatched: &[Marked]) -> SimklLibraryEntry {
    SimklLibraryEntry {
        is_rewatch: true,
        rewatch_id: Some(id),
        rewatch_status: Some(status.into()),
        ..row(media, rewatched)
    }
}

fn runs_for(rewatched: &[Marked]) -> Vec<RewatchRunPosition> {
    derive_rewatch_runs(&[session(1, "active", dark(), rewatched)], true, PREF)
}

fn reference(
    kind: TrackingMediaKind,
    imdb: &str,
    season: Option<i32>,
    number: i32,
) -> TrackingMediaReference {
    TrackingMediaReference {
        kind,
        title: Some("Dark".into()),
        year: Some(2017),
        ids: TrackingExternalIds {
            imdb: Some(imdb.into()),
            ..TrackingExternalIds::default()
        },
        episode: Some(TrackingEpisode {
            season,
            number,
            ..TrackingEpisode::default()
        }),
        catalog: None,
        poster_url: None,
    }
}

fn dark_episode() -> TrackingMediaReference {
    reference(TrackingMediaKind::Show, "tt5753856", Some(2), 7)
}

fn active_id(sessions: &[SimklLibraryEntry]) -> Option<i64> {
    active_rewatch_session_id(sessions, &dark_episode(), &[], PREF)
}

#[test]
fn two_consecutive_rewatched_episodes_are_a_run() {
    let runs = runs_for(&[(2, 6, OLD), (2, 7, NEWER)]);
    let [run] = runs.as_slice() else {
        panic!("one run: {runs:?}");
    };
    assert_eq!(run.content_id, "tt5753856");
    assert_eq!((run.season_number, run.episode_number), (2, 7));
    assert_eq!(
        Some(run.marked_at_epoch_ms),
        parse_simkl_utc_epoch_ms(Some(NEWER))
    );
    for key in ["simkl:39687", "TT5753856", "imdb:tt5753856"] {
        assert!(run.matches(Some(key)), "{key}");
    }
    assert!(!run.matches(Some("tmdb:1")));
    assert!(!run.matches(None));
}

#[test]
fn the_chain_of_the_newest_episode_is_the_run() {
    let cases: [(&[Marked], (i32, i32)); 4] = [
        // A gap, a season boundary, and a longer but older chain do not hold the run back.
        (&[(2, 6, OLD), (2, 9, NEWER)], (2, 9)),
        (&[(1, 5, OLD), (2, 1, NEWER)], (2, 1)),
        (&[(1, 1, OLD), (1, 2, OLD), (3, 4, NEWER)], (3, 4)),
        // The run stands at the end of its chain, whatever episode was the newest.
        (&[(2, 6, NEWER), (2, 7, OLD)], (2, 7)),
    ];
    for (rewatched, expected) in cases {
        let runs = runs_for(rewatched);
        assert_eq!(runs.len(), 1);
        assert_eq!((runs[0].season_number, runs[0].episode_number), expected);
    }
}

#[test]
fn only_running_sessions_make_a_run() {
    let rows = [
        session(1, "active", dark(), &[(1, 1, OLD)]),
        session(2, "active", dark(), &[(1, 2, NEWER)]),
    ];
    let runs = derive_rewatch_runs(&rows, true, PREF);
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].episode_number, 2);
    // While rewatches are off nothing is offered.
    assert!(derive_rewatch_runs(&rows, false, PREF).is_empty());

    let closed = session(1, "closed", dark(), &[(1, 1, OLD), (1, 2, OLD), (1, 3, NEWER)]);
    let canonical = row(dark(), &[(2, 6, NEWER)]);
    assert!(derive_rewatch_runs(&[closed.clone(), canonical], true, PREF).is_empty());
    // The running session decides even next to a longer closed one.
    let runs = derive_rewatch_runs(
        &[closed, session(2, "active", dark(), &[(1, 1, NEWER)])],
        true,
        PREF,
    );
    assert_eq!((runs[0].season_number, runs[0].episode_number), (1, 1));
}

#[test]
fn a_flat_anime_session_runs_in_the_catalogues_numbers() {
    let mut anime = session(1, "active", dark(), &[(1, 3, NEWER)]);
    anime.media_type = SimklMediaType::Anime;
    anime.seasons[0].number = None;
    anime.seasons[0].episodes[0].tvdb = Some(SimklEpisodeMapping {
        season: Some(4),
        episode: Some(15),
    });
    let rows = [anime];
    let runs = derive_rewatch_runs(&rows, true, PREF);
    assert_eq!((runs[0].season_number, runs[0].episode_number), (4, 15));

    let holds = |season, episode| {
        rewatch_session_holds(
            &rows,
            "tt5753856",
            TrackingMediaKind::Anime,
            season,
            episode,
            PREF,
        )
    };
    assert!(holds(Some(4), 15));
    assert!(!holds(Some(4), 3));
    assert!(holds(None, 3));
    let flat = reference(TrackingMediaKind::Anime, "tt5753856", None, 3);
    assert!(flat_anime_write_holds(&rows, &flat, 3));
    assert!(!flat_anime_write_holds(&rows, &flat, 15));
}

#[test]
fn the_running_session_tells_what_was_rewatched() {
    let rows = [
        session(1, "active", dark(), &[(2, 6, OLD), (2, 7, NEWER)]),
        session(2, "closed", dark(), &[(2, 5, OLD)]),
        row(dark(), &[(3, 1, OLD)]),
    ];
    assert_eq!(
        rewatched_catalogue_episodes_of(&rows, "TT5753856", PREF),
        BTreeSet::from([(2, 6), (2, 7)])
    );
    assert!(rewatched_catalogue_episodes_of(&rows, "tt0000000", PREF).is_empty());
    assert!(rewatch_session_ended(&rows, 2));
    assert!(!rewatch_session_ended(&rows, 1));
    assert!(!rewatch_session_ended(&rows, 3));
}

#[test]
fn a_write_joins_the_running_session_of_its_item_only() {
    let at = |id, status| session(id, status, dark(), &[(2, 7, OLD)]);
    assert_eq!(
        active_id(&[at(41, "completed"), at(42, "closed"), at(43, " ACTIVE ")]),
        Some(43)
    );
    assert_eq!(active_id(&[at(44, "closed")]), None);
    let mut unknown = at(45, "active");
    unknown.rewatch_status = None;
    assert_eq!(active_id(&[unknown]), None);
    assert_eq!(active_id(&[session(46, "active", other(), &[(2, 7, OLD)])]), None);
    assert_eq!(active_id(&[row(dark(), &[(2, 7, OLD)])]), None);
}

#[test]
fn a_removal_names_the_session_that_holds_the_episode() {
    let rows = [
        session(1, "active", dark(), &[(2, 7, OLD)]),
        session(2, "active", dark(), &[(2, 8, NEWER)]),
    ];
    let find = |kind, season, episode| {
        active_rewatch_session_id_for_removal(
            &rows,
            &reference(kind, "tt5753856", season, episode),
            season,
            episode,
            None,
            &[],
            PREF,
        )
    };
    assert_eq!(find(TrackingMediaKind::Show, Some(2), 7), Some(1));
    assert_eq!(find(TrackingMediaKind::Show, Some(2), 8), Some(2));
    assert_eq!(find(TrackingMediaKind::Show, Some(2), 9), None);
    // Without a season only an anime may be named.
    assert_eq!(find(TrackingMediaKind::Show, None, 7), None);
    assert_eq!(find(TrackingMediaKind::Anime, None, 7), Some(1));
}

/// The items of one anime share their IMDb id: only the one that holds the written season counts.
#[test]
fn a_write_never_joins_the_session_of_another_season() {
    let item = |simkl: i64| media("Anime", json!({"simkl": simkl, "imdb": "tt100"}));
    let mapped = |simkl: i64, season: i32| {
        let mut entry = row(item(simkl), &[(1, 1, OLD)]);
        entry.media_type = SimklMediaType::Anime;
        entry.seasons[0].episodes[0].tvdb = Some(SimklEpisodeMapping {
            season: Some(season),
            episode: Some(1),
        });
        entry
    };
    let library = [mapped(1, 1), mapped(2, 2)];
    let sessions = [
        session(11, "active", item(1), &[(1, 1, NEWER)]),
        session(12, "active", item(2), &[(1, 1, OLD)]),
    ];
    let of = |season| {
        active_rewatch_session_id(
            &sessions,
            &reference(TrackingMediaKind::Anime, "tt100", Some(season), 1),
            &library,
            PREF,
        )
    };
    assert_eq!(of(1), Some(11));
    assert_eq!(of(2), Some(12));
    assert_eq!(of(3), None);
}

#[test]
fn a_dated_read_replaces_only_the_items_it_mentions() {
    let ids =
        |rows: &[SimklLibraryEntry]| -> Vec<Option<i64>> { rows.iter().map(|row| row.rewatch_id).collect() };
    let new = || media("New", json!({"simkl": 39688, "imdb": "tt039688"}));
    let stored = [
        session(1, "active", dark(), &[(2, 7, OLD)]),
        session(2, "active", other(), &[(2, 7, OLD)]),
    ];
    let merged = merge_rewatch_sessions(
        &[
            row(dark(), &[(2, 7, OLD)]),
            session(1, "closed", dark(), &[(2, 7, OLD)]),
            session(3, "active", new(), &[(2, 7, OLD)]),
        ],
        &stored,
    );
    assert_eq!(ids(&merged), vec![Some(3), Some(2)]);
    // An item mentioned without a running session loses the stored one.
    assert_eq!(
        ids(&merge_rewatch_sessions(&[row(dark(), &[(2, 7, OLD)])], &stored)),
        vec![Some(2)]
    );
    assert_eq!(ids(&merge_rewatch_sessions(&[], &stored)), vec![Some(1), Some(2)]);
}

/// Without watched episode rows on the account, the run says whether a mark repeats.
#[test]
fn a_mark_without_rows_continues_the_run_at_its_next_step() {
    let sessions = vec![session(1, "active", dark(), &[(2, 6, OLD), (2, 7, NEWER)])];
    let mut canonical = row(dark(), &[]);
    let snapshot = |canonical: &SimklLibraryEntry| SimklSyncSnapshot {
        entries: vec![canonical.clone()],
        rewatch_runs: derive_rewatch_runs(&sessions, true, PREF),
        rewatch_sessions: sessions.clone(),
        ..SimklSyncSnapshot::default()
    };
    let continues = |snapshot: &SimklSyncSnapshot, season, episode| {
        snapshot.mark_continues_running_rewatch(
            &reference(TrackingMediaKind::Show, "tt5753856", Some(season), episode),
            PREF,
        )
    };
    let without_rows = snapshot(&canonical);
    assert!(continues(&without_rows, 2, 8));
    assert!(continues(&without_rows, 2, 6));
    assert!(!continues(&without_rows, 2, 9));
    assert!(!continues(&without_rows, 3, 1));
    canonical.seasons = row(dark(), &[(1, 1, OLD)]).seasons;
    assert!(!continues(&snapshot(&canonical), 2, 8));
}
