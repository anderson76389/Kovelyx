//! What the connected account is sent: every request of the rewatch writes and of the reads that
//! follow them, against an engine that answers per path.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

use serde_json::{Value, json};

use super::*;
use crate::simkl::api::SimklRawResponse;
use crate::simkl::api::test_support::{Clock, config};
use crate::simkl::auth::test_support::MemoryPersistence;
use crate::simkl::auth::{ACCESS_TOKEN_KEY, METADATA_KEY, SimklAuthPersistence};
use crate::simkl::rewatch::{RewatchAnswer, RewatchQuestionState};
use crate::simkl::sync::RewatchSettings;
use crate::simkl::sync_repository::{SimklSyncAccount, SimklSyncStorage};
use crate::tracking_media::build_tracking_media_reference;

const OLD: &str = "2026-01-01T00:00:00Z";
const NOW: i64 = 1_790_000_000_000;

#[derive(Default)]
struct EngineState {
    /// The queued answers per `METHOD /path`; `{}` when there is none.
    answers: Mutex<HashMap<String, VecDeque<(u16, String)>>>,
    /// `METHOD /path?query` without the client's own parameters, and the body.
    sent: Mutex<Vec<(String, String)>>,
}

#[derive(Clone, Default)]
struct Engine(Arc<EngineState>);

impl SimklHttpEngine for Engine {
    async fn execute(
        &self,
        method: &str,
        url: &str,
        _headers: &[(String, String)],
        body: &str,
    ) -> Result<SimklRawResponse, String> {
        let path = url.split("api.simkl.com").nth(1).unwrap();
        let (path, query) = path.split_once('?').unwrap_or((path, ""));
        let own = ["client_id=", "app-name=", "app-version="];
        let query: Vec<&str> = query
            .split('&')
            .filter(|part| !own.iter().any(|key| part.starts_with(key)))
            .collect();
        let query = query.join("&");
        let separator = if query.is_empty() { "" } else { "?" };
        self.0
            .sent
            .lock()
            .unwrap()
            .push((format!("{method} {path}{separator}{query}"), body.to_owned()));
        let queued = self
            .0
            .answers
            .lock()
            .unwrap()
            .get_mut(&format!("{method} {path}"))
            .and_then(VecDeque::pop_front);
        let (status, body) = queued.unwrap_or_else(|| (200, "{}".to_owned()));
        Ok(SimklRawResponse {
            status,
            body,
            headers: Vec::new(),
        })
    }
}

#[derive(Default)]
struct Storage(Mutex<HashMap<i32, String>>);

impl SimklSyncStorage for Storage {
    fn load(&self, profile_id: i32) -> Option<String> {
        self.0.lock().unwrap().get(&profile_id).cloned()
    }
    fn save(&self, profile_id: i32, payload: &str) {
        self.0.lock().unwrap().insert(profile_id, payload.to_owned());
    }
    fn remove(&self, profile_id: i32) {
        self.0.lock().unwrap().remove(&profile_id);
    }
}

struct Harness {
    engine: Engine,
    clock: Clock,
    tasks: Arc<Mutex<Vec<SimklTask>>>,
    auth: Arc<SimklAuthRepository>,
    sync: Arc<SimklSyncRepository<SimklApiSyncRemote<Engine>>>,
    tracker: Arc<SimklTracker<Engine>>,
}

/// A show watched in S01E01 and S01E02, a film watched, and the running `session` when given.
fn harness(mode: SimklRewatchMode, plan: &str, session: Option<Value>) -> Harness {
    let snapshot = json!({
        "isInitialized": true,
        "watermark": "w1",
        "activities": {"all": "w1"},
        "entries": [
            {
                "mediaType": "shows", "status": "watching", "last_watched_at": OLD,
                "show": {"title": "Show", "ids": {"simkl": 10, "imdb": "tt10"}},
                "seasons": [{"number": 1, "episodes": [
                    {"number": 1, "watched_at": OLD},
                    {"number": 2, "watched_at": OLD}
                ]}]
            },
            {
                "mediaType": "movies", "status": "completed", "last_watched_at": OLD,
                "movie": {"title": "Film", "ids": {"simkl": 20, "imdb": "tt20"}}
            }
        ],
        "rewatchSessions": session.into_iter().collect::<Vec<_>>(),
        "rewatchSessionsComplete": true
    });
    let clock = Clock::new();
    clock.now.store(NOW, std::sync::atomic::Ordering::SeqCst);
    let persistence = Arc::new(MemoryPersistence::default());
    persistence.write(1, ACCESS_TOKEN_KEY, Some("token"));
    let metadata = json!({"accountType": plan, "hasFetchedUserSettings": true}).to_string();
    persistence.write(1, METADATA_KEY, Some(&metadata));
    let auth = Arc::new(SimklAuthRepository::new(persistence, 1, true, clock.now_fn()));
    let engine = Engine::default();
    let api = Arc::new(SimklApiClient::new(
        engine.clone(),
        config(),
        Arc::clone(&auth) as Arc<dyn crate::simkl::SimklCredentialSource>,
        clock.now_fn(),
        clock.sleep_fn(),
        Arc::new(|| 0),
    ));
    let account = SimklSyncAccount {
        is_authenticated: Arc::new(|| true),
        synchronize_user_settings: Arc::new(|_| Box::pin(async {})),
        anime_id_preference: Arc::new(SimklAnimeIdPreference::default),
        rewatch: {
            let auth = Arc::clone(&auth);
            Arc::new(move || RewatchSettings {
                mode,
                account_type: auth.account_type(),
            })
        },
        ensure_plan_loaded: Arc::new(|| Box::pin(async {})),
    };
    let storage = Storage::default();
    storage.save(1, &snapshot.to_string());
    let sync = Arc::new(SimklSyncRepository::new(
        SimklApiSyncRemote::new(Arc::clone(&api)),
        Arc::new(storage),
        account,
        1,
        clock.now_fn(),
    ));
    let tasks: Arc<Mutex<Vec<SimklTask>>> = Arc::default();
    let tracker = SimklTracker::new(SimklTrackerParts {
        api,
        sync: Arc::clone(&sync),
        auth: Arc::clone(&auth),
        consent: Arc::default(),
        settings: Arc::new(move || SimklTrackerSettings {
            anime_id_preference: SimklAnimeIdPreference::default(),
            rewatch_mode: mode,
            watched_threshold_percent: 85,
        }),
        now: clock.now_fn(),
        sleep: clock.sleep_fn(),
        spawn: {
            let tasks = Arc::clone(&tasks);
            Arc::new(move |task| tasks.lock().unwrap().push(task))
        },
    });
    let harness = Harness {
        engine,
        clock,
        tasks,
        auth,
        sync,
        tracker,
    };
    harness.answer("GET /sync/activities", 200, json!({"all": "w1"}));
    harness
}

impl Harness {
    fn answer(&self, route: &str, status: u16, body: Value) {
        let mut answers = self.engine.0.answers.lock().unwrap();
        answers
            .entry(route.to_owned())
            .or_default()
            .push_back((status, body.to_string()));
    }

    /// The requests since the last call.
    fn sent(&self) -> Vec<(String, Value)> {
        let sent = std::mem::take(&mut *self.engine.0.sent.lock().unwrap());
        sent.into_iter()
            .map(|(route, body)| (route, serde_json::from_str(&body).unwrap_or(Value::Null)))
            .collect()
    }

    /// The waits before a read, without the client's own pacing.
    fn waits(&self) -> Vec<i64> {
        let sleeps = self.clock.sleeps.lock().unwrap();
        sleeps.iter().copied().filter(|ms| *ms >= 1_000).collect()
    }

    async fn run_background(&self) {
        loop {
            let tasks = std::mem::take(&mut *self.tasks.lock().unwrap());
            if tasks.is_empty() {
                return;
            }
            for task in tasks {
                task.await;
            }
        }
    }

    async fn mark(&self, items: Vec<TrackingHistoryItem>) -> TrackingMutationResult {
        self.tracker.add_to_history(items).await.unwrap()
    }

    async fn stop(&self, media: TrackingMediaReference, percent: f64) {
        let event = TrackingScrobbleEvent {
            has_playback_session: true,
            ..TrackingScrobbleEvent::new(media, percent)
        };
        self.tracker
            .scrobble(TrackingScrobbleAction::Stop, event)
            .await
            .unwrap();
    }
}

fn session(episodes: &[i32]) -> Value {
    let episodes: Vec<Value> = episodes
        .iter()
        .map(|number| json!({"number": number, "watched_at": OLD}))
        .collect();
    json!({
        "mediaType": "shows", "last_watched_at": OLD,
        "show": {"title": "Show", "ids": {"simkl": 10, "imdb": "tt10"}},
        "seasons": [{"number": 1, "episodes": episodes}],
        "is_rewatch": true, "rewatch_id": 77, "rewatch_status": "active"
    })
}

fn episode(number: i32) -> TrackingMediaReference {
    build_tracking_media_reference(
        "series",
        "tt10",
        None,
        Some("Show"),
        None,
        Some(1),
        Some(number),
        None,
    )
}

fn film() -> TrackingMediaReference {
    build_tracking_media_reference("movie", "tt20", None, Some("Film"), None, None, None, None)
}

fn marked(number: i32) -> TrackingHistoryItem {
    TrackingHistoryItem::new(episode(number), Some(NOW))
}

fn show_write(episodes: &[i32], dated: bool, fields: Value) -> Value {
    let episodes: Vec<Value> = episodes
        .iter()
        .map(|number| {
            if dated {
                json!({"number": number, "watched_at": "2026-09-21T14:13:20Z"})
            } else {
                json!({ "number": number })
            }
        })
        .collect();
    let mut show = json!({"title": "Show", "ids": {"simkl": 10, "imdb": "tt10"}});
    let object = show.as_object_mut().unwrap();
    if !episodes.is_empty() {
        object.insert("seasons".into(), json!([{"number": 1, "episodes": episodes}]));
    }
    object.extend(fields.as_object().unwrap().clone());
    json!({ "shows": [show] })
}

fn recorded(status: &str, added: i32) -> Value {
    json!({
        "added": {"movies": 0, "shows": 0, "episodes": added, "statuses": [
            {"request": {"ids": {"simkl": 10}}, "response": {"rewatch_status": status}}
        ]},
        "not_found": {}
    })
}

const HISTORY: &str = "POST /sync/history";
const REWATCH_HISTORY: &str = "POST /sync/history?allow_rewatch=yes";

/// Marks that must stay plain adds: a new episode, and a repeat the account cannot record.
#[tokio::test]
async fn a_mark_is_a_first_watch_unless_it_repeats_and_may() {
    use SimklRewatchMode::{Automatic, Off};
    for (mode, plan, number) in [(Automatic, "pro", 3), (Off, "pro", 1), (Automatic, "free", 1)] {
        let harness = harness(mode, plan, Some(session(&[1])));
        harness.mark(vec![marked(number)]).await;
        assert_eq!(
            harness.sent(),
            vec![(HISTORY.to_owned(), show_write(&[number], true, json!({})))],
            "{mode:?} {plan} {number}"
        );
        // Only the usual sync follows, no read of the sessions.
        harness.run_background().await;
        assert_eq!(
            harness.sent(),
            vec![("GET /sync/activities".to_owned(), Value::Null)]
        );
    }
}

#[tokio::test]
async fn a_mark_of_a_watched_episode_is_a_rewatch_and_is_read_back() {
    let harness = harness(SimklRewatchMode::SemiAutomatic, "pro", None);
    harness.answer(HISTORY, 201, recorded("active", 1));
    let result = harness.mark(vec![marked(1)]).await;
    assert_eq!(result.added_count, 1);
    assert_eq!(
        harness.sent(),
        vec![(
            REWATCH_HISTORY.to_owned(),
            show_write(&[1], true, json!({"is_rewatch": true}))
        )]
    );
    // The first read has no session yet, the second one has it.
    let sessions = "GET /sync/all-items/shows";
    harness.answer(sessions, 200, json!({}));
    harness.answer(sessions, 200, json!({"shows": [session(&[1])]}));
    harness.run_background().await;
    let reads: Vec<String> = harness
        .sent()
        .into_iter()
        .map(|(route, _)| route)
        .filter(|route| route.contains("allow_rewatch"))
        .collect();
    assert_eq!(reads.len(), 4, "shows and anime, twice: {reads:?}");
    assert!(reads.iter().all(|route| route.contains("date_from=w1")));
    assert_eq!(harness.waits(), vec![3_000, 10_000]);
    let snapshot = harness.sync.snapshot();
    assert_eq!(snapshot.rewatch_sessions.len(), 1);
    assert_eq!(snapshot.rewatch_runs[0].episode_number, 1);

    // The next mark joins the run it found.
    harness.answer(HISTORY, 201, recorded("active", 1));
    harness.mark(vec![marked(2)]).await;
    assert_eq!(
        harness.sent()[0],
        (
            REWATCH_HISTORY.to_owned(),
            show_write(&[2], true, json!({"is_rewatch": true, "rewatch_id": 77}))
        )
    );
}

/// The reads end with one of every item, and the last answer is kept even when it never settled.
#[tokio::test]
async fn an_account_that_reports_nothing_is_read_four_times() {
    let harness = harness(SimklRewatchMode::Automatic, "pro", None);
    harness.answer(HISTORY, 201, recorded("active", 1));
    harness.mark(vec![marked(1)]).await;
    harness.run_background().await;
    let dated: Vec<bool> = harness
        .sent()
        .into_iter()
        .filter(|(route, _)| route.starts_with("GET /sync/all-items/shows"))
        .map(|(route, _)| route.contains("date_from="))
        .collect();
    assert_eq!(dated, vec![true, true, true, false]);
    assert_eq!(harness.waits(), vec![3_000, 10_000, 25_000]);
}

/// An answer that says nothing was added is not read back.
#[tokio::test]
async fn an_unrecorded_rewatch_is_not_waited_for() {
    for (status, added) in [("too_soon", 0), ("active", 0)] {
        let harness = harness(SimklRewatchMode::Automatic, "pro", None);
        harness.answer(HISTORY, 201, recorded(status, added));
        harness
            .mark(vec![TrackingHistoryItem {
                is_rewatch: true,
                ..marked(1)
            }])
            .await;
        harness.run_background().await;
        assert!(harness.waits().is_empty());
    }
}

/// A season mark with a new episode in it: one show entry, so first watches only.
#[tokio::test]
async fn a_mixed_mark_travels_as_first_watches() {
    let harness = harness(SimklRewatchMode::Automatic, "pro", Some(session(&[1])));
    harness.mark(vec![marked(1), marked(2), marked(3)]).await;
    assert_eq!(
        harness.sent(),
        vec![(HISTORY.to_owned(), show_write(&[1, 2, 3], true, json!({})))]
    );
}

#[tokio::test]
async fn an_unmark_names_the_session_or_sends_nothing() {
    let connected = harness(SimklRewatchMode::Automatic, "pro", Some(session(&[1, 2])));
    connected.answer(
        "POST /sync/history/remove",
        200,
        json!({"deleted": {"movies": 0, "shows": 0, "episodes": 1}, "not_found": {}}),
    );
    let removed = connected
        .tracker
        .remove_rewatch_from_history(&episode(2))
        .await
        .unwrap();
    assert!(removed.is_some_and(|result| result.is_complete()));
    assert_eq!(
        connected.sent(),
        vec![(
            "POST /sync/history/remove".to_owned(),
            show_write(&[2], false, json!({"rewatch_id": 77}))
        )]
    );
    let snapshot = connected.sync.snapshot();
    assert_eq!(snapshot.rewatch_sessions[0].seasons[0].episodes.len(), 1);
    // The original watch is still there.
    assert!(snapshot.entries[0].seasons[0].episodes[1].watched_at.is_some());

    // An episode no session holds is never removed: that would delete the original watch.
    for (session, number) in [(None, 1), (Some(session(&[1])), 2)] {
        let harness = harness(SimklRewatchMode::Automatic, "pro", session);
        let removed = harness
            .tracker
            .remove_rewatch_from_history(&episode(number))
            .await;
        assert_eq!(removed, Ok(None));
        assert!(harness.sent().is_empty());
    }
}

#[tokio::test]
async fn dropping_a_run_closes_its_session_only() {
    let show = build_tracking_media_reference("series", "tt10", None, Some("Show"), None, None, None, None);
    let closing = harness(SimklRewatchMode::Automatic, "pro", Some(session(&[1])));
    assert!(closing.tracker.close_running_rewatch_session(&show).await);
    assert!(closing.sync.snapshot().rewatch_sessions.is_empty());
    let [(route, body)] = <[_; 1]>::try_from(closing.sent()).unwrap();
    assert_eq!(route, REWATCH_HISTORY);
    let entry = &body["shows"][0];
    assert_eq!(entry["is_rewatch"], json!(true));
    assert_eq!(entry["rewatch_id"], json!(77));
    assert_eq!(entry["rewatch_status"], json!("closed"));
    assert!(entry.get("seasons").is_none() && entry.get("watched_at").is_none());

    // A refused close leaves the run where it is.
    let refused = harness(SimklRewatchMode::Automatic, "pro", Some(session(&[1])));
    refused.answer(HISTORY, 404, json!({}));
    assert!(!refused.tracker.close_running_rewatch_session(&show).await);
    assert_eq!(refused.sync.snapshot().rewatch_sessions.len(), 1);

    let without = harness(SimklRewatchMode::Automatic, "pro", None);
    assert!(!without.tracker.close_running_rewatch_session(&show).await);
    assert!(without.sent().is_empty());
}

#[tokio::test]
async fn a_stop_asks_for_a_rewatch_only_when_the_mode_says_so() {
    use SimklRewatchMode::{Automatic, Off, SemiAutomatic};
    let running = || Some(session(&[1]));
    for (mode, plan, session, percent, expected) in [
        (Automatic, "pro", None, 90.0, true),
        (SemiAutomatic, "pro", running(), 90.0, true),
        (SemiAutomatic, "pro", None, 90.0, false),
        // The user's bar is 85 %.
        (Automatic, "pro", None, 84.0, false),
        (Automatic, "free", running(), 90.0, false),
        (Off, "pro", running(), 90.0, false),
    ] {
        let harness = harness(mode, plan, session);
        harness.stop(episode(2), percent).await;
        let query = if expected { "&allow_rewatch=yes" } else { "" };
        let [(route, body)] = <[_; 1]>::try_from(harness.sent()).unwrap();
        assert_eq!(
            route,
            format!("POST /scrobble/stop?min_progress=85{query}"),
            "{mode:?} {plan}"
        );
        assert_eq!(body["progress"], json!(percent));
    }
    // A pause never does.
    let harness = harness(Automatic, "pro", running());
    let event = TrackingScrobbleEvent {
        has_playback_session: true,
        content_end_percent: Some(92.0),
        ..TrackingScrobbleEvent::new(episode(2), 95.0)
    };
    harness
        .tracker
        .scrobble(TrackingScrobbleAction::Pause, event)
        .await
        .unwrap();
    assert_eq!(harness.sent()[0].0, "POST /scrobble/pause?min_progress=92");
}

#[tokio::test]
async fn a_recorded_stop_refreshes_and_a_lost_plan_is_corrected() {
    let harness = harness(SimklRewatchMode::Automatic, "pro", None);
    harness.answer(
        "POST /scrobble/stop",
        201,
        json!({"action": "scrobble", "progress": 90, "rewatch_id": 5, "rewatch_status": "active"}),
    );
    harness.stop(episode(2), 90.0).await;
    harness.sent();
    harness.run_background().await;
    assert_eq!(harness.sent()[0].0, "GET /sync/activities");

    harness.answer(
        "POST /scrobble/stop",
        201,
        json!({"action": "scrobble", "progress": 90, "rewatch_status": "pro_required"}),
    );
    harness.stop(episode(2), 90.0).await;
    assert_eq!(harness.auth.account_type().as_deref(), Some("free"));
    harness.sent();
    harness.stop(episode(2), 90.0).await;
    assert_eq!(harness.sent()[0].0, "POST /scrobble/stop?min_progress=85");
}

/// Asks before a playback of something watched, and only a yes makes its stop a rewatch.
#[tokio::test]
async fn the_answer_before_a_playback_decides_its_stop() {
    for (answer, media, records) in [
        (RewatchAnswer::Grant, episode(2), true),
        (RewatchAnswer::Grant, film(), true),
        (RewatchAnswer::Decline, episode(2), false),
        (RewatchAnswer::Dismiss, episode(2), false),
    ] {
        let harness = harness(SimklRewatchMode::SemiAutomatic, "vip", None);
        let consent = Arc::clone(harness.tracker.consent());
        let mut question = consent.subscribe();
        let user = async {
            question.wait_for(RewatchQuestionState::is_open).await.unwrap();
            consent.mark_question_shown();
            consent.answer(answer);
        };
        tokio::join!(harness.tracker.prepare_playback(&media, 0.0), user);
        assert!(harness.sent().is_empty(), "the question sends nothing");
        harness.stop(media, 90.0).await;
        assert_eq!(
            harness.sent()[0].0.contains("allow_rewatch=yes"),
            records,
            "{answer:?}"
        );
    }
}

/// Nothing to ask: a new episode, a resume past the bar, a running run, and the other modes.
#[tokio::test]
async fn a_playback_that_starts_no_rewatch_is_not_held() {
    use SimklRewatchMode::{Automatic, Off, SemiAutomatic};
    for (mode, session, media, percent) in [
        (SemiAutomatic, None, episode(3), 0.0),
        (SemiAutomatic, None, episode(2), 85.0),
        (SemiAutomatic, Some(session(&[1])), episode(2), 0.0),
        (Automatic, None, episode(2), 0.0),
        (Off, None, episode(2), 0.0),
    ] {
        let harness = harness(mode, "pro", session);
        let waited = std::time::Instant::now();
        harness.tracker.prepare_playback(&media, percent).await;
        assert!(waited.elapsed() < QUESTION_SHOW_TIMEOUT / 2);
        assert!(harness.sent().is_empty());
        assert!(harness.tasks.lock().unwrap().is_empty());
    }
}
