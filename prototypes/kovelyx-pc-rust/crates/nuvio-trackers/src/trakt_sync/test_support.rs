//! `TraktSyncTestFixtures.kt`: a stored snapshot, a counted remote and a recording HTTP, all in
//! memory.

use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use super::http::{TraktHttp, TraktHttpError};
use super::models::*;
use super::projection::TraktSnapshotProjection;
use super::remote::{TraktSyncRemote, parse_trakt_timestamp};
use super::repository::{TraktSyncRepository, TraktSyncStorage};
use crate::trakt_progress::TraktRawResponse;

pub fn ms(iso: &str) -> i64 {
    parse_trakt_timestamp(Some(iso)).expect("timestamp")
}

pub fn ids(imdb: Option<&str>, tmdb: Option<i64>, trakt: Option<i64>) -> TraktSyncIds {
    TraktSyncIds {
        trakt,
        slug: None,
        imdb: imdb.map(str::to_owned),
        tmdb,
        tvdb: None,
    }
}

pub fn media(ids: TraktSyncIds, title: Option<&str>) -> TraktSyncMedia {
    TraktSyncMedia {
        ids,
        title: title.map(str::to_owned),
        ..TraktSyncMedia::default()
    }
}

pub fn watched_episode(season: i32, number: i32, watched_at: &str) -> TraktSyncEpisode {
    TraktSyncEpisode {
        season,
        number,
        plays: 1,
        last_watched_at_ms: Some(ms(watched_at)),
    }
}

pub fn trakt_show(
    imdb: Option<&str>,
    tmdb: i64,
    trakt: i64,
    title: &str,
    reset_at: Option<&str>,
    episodes: Vec<TraktSyncEpisode>,
) -> TraktSyncShow {
    let mut ids = ids(imdb, Some(tmdb), Some(trakt));
    ids.slug = Some(title.to_lowercase().replace(' ', "-"));
    TraktSyncShow {
        media: media(ids, Some(title)),
        plays: episodes.iter().map(|episode| episode.plays).sum(),
        last_watched_at_ms: episodes
            .iter()
            .map(|episode| episode.last_watched_at_ms.unwrap_or(0))
            .max(),
        reset_at_ms: reset_at.map(ms),
        episodes,
    }
}

pub fn trakt_movie(imdb: &str, tmdb: i64, trakt: i64, title: &str, watched_at: &str) -> TraktSyncMovie {
    TraktSyncMovie {
        media: media(ids(Some(imdb), Some(tmdb), Some(trakt)), Some(title)),
        plays: 1,
        last_watched_at_ms: Some(ms(watched_at)),
    }
}

pub fn episode_playback(
    id: i64,
    show: &TraktSyncShow,
    season: i32,
    number: i32,
    progress: f32,
    paused_at: &str,
) -> TraktSyncPlayback {
    TraktSyncPlayback {
        id,
        progress,
        paused_at_ms: ms(paused_at),
        movie: None,
        show: Some(show.media.clone()),
        episode: Some(TraktSyncPlaybackEpisode {
            season,
            number,
            title: Some(format!("Episode {number}")),
            trakt_id: None,
        }),
    }
}

pub fn movie_playback(id: i64, movie: &TraktSyncMovie, progress: f32, paused_at: &str) -> TraktSyncPlayback {
    TraktSyncPlayback {
        id,
        progress,
        paused_at_ms: ms(paused_at),
        movie: Some(movie.media.clone()),
        ..TraktSyncPlayback::default()
    }
}

/// `truthBeTold`: the first show of the fixtures.
pub fn first_show() -> TraktSyncShow {
    trakt_show(
        Some("tt1000001"),
        1001,
        2001,
        "First Show",
        None,
        vec![
            watched_episode(1, 1, "2021-01-24T21:23:00Z"),
            watched_episode(1, 2, "2021-01-25T21:48:00Z"),
            watched_episode(1, 3, "2021-01-25T21:48:00Z"),
        ],
    )
}

/// `sugar`: the second one.
pub fn second_show() -> TraktSyncShow {
    trakt_show(
        Some("tt1000002"),
        1002,
        2002,
        "Second Show",
        None,
        vec![
            watched_episode(1, 7, "2026-06-10T20:00:00Z"),
            watched_episode(1, 8, "2026-06-11T20:00:00Z"),
        ],
    )
}

/// `shawshank`.
pub fn a_movie() -> TraktSyncMovie {
    trakt_movie("tt1000003", 278, 234, "A Movie", "2026-05-07T10:54:36Z")
}

pub fn synced_snapshot(movies: Vec<TraktSyncMovie>, shows: Vec<TraktSyncShow>) -> TraktSyncSnapshot {
    TraktSyncSnapshot {
        schema_version: TRAKT_SNAPSHOT_SCHEMA_VERSION,
        is_initialized: true,
        activities: Some(TraktSyncActivities {
            all: Some("2026-12-09T09:00:00.000Z".into()),
            ..TraktSyncActivities::default()
        }),
        watched_movies: movies.into(),
        watched_shows: shows.into(),
        ratings: Some(Shared::default()),
        last_checked_at_epoch_ms: Some(0),
        ..TraktSyncSnapshot::default()
    }
}

pub fn numbers(projection: &TraktSnapshotProjection, id: &str) -> Vec<(i32, i32)> {
    projection
        .watched_show_episodes
        .get(id)
        .map(|episodes| episodes.iter().copied().collect())
        .unwrap_or_default()
}

/// `MemoryTraktSyncStore`.
#[derive(Default)]
pub struct MemoryStore {
    pub payloads: Mutex<HashMap<i32, String>>,
    pub playback: Mutex<HashMap<i32, String>>,
    pub saves: AtomicUsize,
    pub playback_saves: AtomicUsize,
}

impl TraktSyncStorage for MemoryStore {
    fn load(&self, profile_id: i32) -> Option<String> {
        self.payloads.lock().unwrap().get(&profile_id).cloned()
    }

    fn save(&self, profile_id: i32, payload: &str) {
        self.saves.fetch_add(1, Ordering::SeqCst);
        let mut payloads = self.payloads.lock().unwrap();
        if payload.is_empty() {
            payloads.remove(&profile_id);
        } else {
            payloads.insert(profile_id, payload.to_owned());
        }
        self.playback.lock().unwrap().remove(&profile_id);
    }

    fn load_playback(&self, profile_id: i32) -> Option<String> {
        self.playback.lock().unwrap().get(&profile_id).cloned()
    }

    fn save_playback(&self, profile_id: i32, payload: &str) {
        self.playback_saves.fetch_add(1, Ordering::SeqCst);
        self.playback
            .lock()
            .unwrap()
            .insert(profile_id, payload.to_owned());
    }
}

impl MemoryStore {
    pub fn seed(&self, profile_id: i32, snapshot: &TraktSyncSnapshot) {
        self.payloads
            .lock()
            .unwrap()
            .insert(profile_id, serde_json::to_string(snapshot).unwrap());
    }

    pub fn stored(&self, profile_id: i32) -> Option<TraktSyncSnapshot> {
        self.load(profile_id)
            .map(|payload| serde_json::from_str(&payload).unwrap())
    }
}

/// `FakeTraktSyncRemote`: counts what is read.
pub struct FakeRemote {
    pub activities: Mutex<TraktSyncActivities>,
    pub fail: AtomicBool,
    pub calls: Mutex<Vec<&'static str>>,
    pub movies: Mutex<Vec<TraktSyncMovie>>,
    pub shows: Mutex<Vec<TraktSyncShow>>,
    pub playback: Mutex<Vec<TraktSyncPlayback>>,
}

impl Default for FakeRemote {
    fn default() -> Self {
        Self {
            activities: Mutex::new(TraktSyncActivities {
                all: Some("2026-12-09T09:00:00.000Z".into()),
                ..TraktSyncActivities::default()
            }),
            fail: AtomicBool::new(false),
            calls: Mutex::default(),
            movies: Mutex::new(vec![a_movie()]),
            shows: Mutex::new(vec![second_show()]),
            playback: Mutex::default(),
        }
    }
}

impl FakeRemote {
    pub fn activities_calls(&self) -> usize {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|call| **call == "activities")
            .count()
    }

    fn call(&self, name: &'static str) {
        self.calls.lock().unwrap().push(name);
    }
}

impl TraktSyncRemote for Arc<FakeRemote> {
    async fn fetch_activities(&self) -> Result<TraktSyncActivities, String> {
        self.call("activities");
        if self.fail.load(Ordering::SeqCst) {
            return Err("offline".into());
        }
        Ok(self.activities.lock().unwrap().clone())
    }

    async fn fetch_watched_movies(&self) -> Result<Vec<TraktSyncMovie>, String> {
        self.call("movies");
        Ok(self.movies.lock().unwrap().clone())
    }

    async fn fetch_watched_shows(&self) -> Result<Vec<TraktSyncShow>, String> {
        self.call("shows");
        Ok(self.shows.lock().unwrap().clone())
    }

    async fn fetch_playback(&self) -> Result<Vec<TraktSyncPlayback>, String> {
        self.call("playback");
        Ok(self.playback.lock().unwrap().clone())
    }

    async fn fetch_dropped_shows(&self) -> Result<Vec<TraktSyncMedia>, String> {
        self.call("dropped");
        Ok(Vec::new())
    }

    async fn fetch_ratings(&self) -> Result<Vec<TraktSyncRating>, String> {
        self.call("ratings");
        Ok(Vec::new())
    }
}

/// One repository over a [`FakeRemote`] and a [`MemoryStore`].
pub struct Harness {
    pub store: Arc<MemoryStore>,
    pub remote: Arc<FakeRemote>,
    pub clock: Arc<AtomicI64>,
    pub authenticated: Arc<AtomicBool>,
    pub sync: TraktSyncRepository<Arc<FakeRemote>>,
}

impl Default for Harness {
    fn default() -> Self {
        Self::with_store(Arc::default())
    }
}

impl Harness {
    /// Another start of the app over the same storage.
    pub fn with_store(store: Arc<MemoryStore>) -> Self {
        let remote = Arc::new(FakeRemote::default());
        let clock = Arc::new(AtomicI64::new(ms("2026-12-09T10:00:00Z")));
        let authenticated = Arc::new(AtomicBool::new(true));
        let sync = TraktSyncRepository::new(
            Arc::clone(&remote),
            Arc::clone(&store) as Arc<dyn TraktSyncStorage>,
            {
                let authenticated = Arc::clone(&authenticated);
                Arc::new(move || authenticated.load(Ordering::SeqCst))
            },
            1,
            {
                let clock = Arc::clone(&clock);
                Arc::new(move || clock.load(Ordering::SeqCst))
            },
        );
        Self {
            store,
            remote,
            clock,
            authenticated,
            sync,
        }
    }

    pub fn seeded(snapshot: &TraktSyncSnapshot) -> Self {
        let store = Arc::new(MemoryStore::default());
        store.seed(1, snapshot);
        // The remote answers what is stored, so a sync before a write changes nothing.
        let harness = Self::with_store(store);
        *harness.remote.movies.lock().unwrap() = snapshot.watched_movies.to_vec();
        *harness.remote.shows.lock().unwrap() = snapshot.watched_shows.to_vec();
        *harness.remote.playback.lock().unwrap() = snapshot.playback.to_vec();
        harness
    }
}

/// `TraktWriteHttp` of the tests: records `METHOD path body` and answers with `respond`.
pub struct RecordingHttp {
    pub requests: Mutex<Vec<(String, String, String)>>,
    pub answer: Mutex<(u16, String)>,
    pub connected: AtomicBool,
}

impl RecordingHttp {
    pub fn answering(status: u16, body: &str) -> Self {
        Self {
            requests: Mutex::default(),
            answer: Mutex::new((status, body.to_owned())),
            connected: AtomicBool::new(true),
        }
    }

    /// The requests as `METHOD path body`.
    pub fn log(&self) -> Vec<String> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .map(|(method, path, body)| format!("{method} {path} {body}").trim_end().to_owned())
            .collect()
    }
}

impl TraktHttp for RecordingHttp {
    fn send(
        &self,
        method: &str,
        path: &str,
        body: &str,
    ) -> impl Future<Output = Result<TraktRawResponse, TraktHttpError>> + Send {
        let answer = if self.connected.load(Ordering::SeqCst) {
            self.requests
                .lock()
                .unwrap()
                .push((method.to_owned(), path.to_owned(), body.to_owned()));
            let (status, body) = self.answer.lock().unwrap().clone();
            Ok(TraktRawResponse {
                status,
                body,
                headers: HashMap::new(),
            })
        } else {
            Err(TraktHttpError::NotConnected)
        };
        async move { answer }
    }
}
