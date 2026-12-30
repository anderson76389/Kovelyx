//! The release's services over a native profile, with an addon on this computer.
use super::*;
use crate::services::{continue_watching::Setting, now};
use nuvio_storage::{Database, profile_setting_key};
use nuvio_trackers::{WatchProgressState, preferences::SortMode, watched::WatchedItem};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    time::Duration,
};

/// An addon that knows one series: two episodes that aired and one that has not.
fn series_addon() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut line = String::new();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            reader.read_line(&mut line).unwrap();
            while line.trim() != "" {
                line.clear();
                reader.read_line(&mut line).unwrap();
            }
            let episode = |number: i32, released: &str| {
                json!({"id": format!("tt1:1:{number}"), "title": format!("Episode {number}"),
                    "season": 1, "episode": number, "released": released})
            };
            let videos = [
                episode(1, "2020-01-01T00:00:00Z"),
                episode(2, "2020-01-08T00:00:00Z"),
                episode(3, "2999-01-01T00:00:00Z"),
            ];
            let body = json!({"meta": {"id": "tt1", "type": "series", "name": "Named", "videos": videos,
                "poster": "https://fixture.invalid/p.png", "background": "https://fixture.invalid/b.png"}});
            let body = body.to_string();
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    base
}

fn profile() -> Data {
    let data = Data::new(Arc::new(Database::open_in_memory().unwrap()), 1, 1).unwrap();
    let manifest = json!({"id": "fixture", "name": "Fixture", "version": "1.0.0", "resources": ["meta"],
        "types": ["series"], "catalogs": []});
    let url = format!("{}/manifest.json", series_addon());
    let manifest = nuvio_addons::parse_manifest(&url, &manifest.to_string()).unwrap();
    data.addons().install_inspected(manifest, true).unwrap();
    data
}

fn watched_episode(data: &Data, number: i32) {
    let video = format!("tt1:1:{number}");
    let mut row = WatchProgressEntry::new("series", "tt1", "series", &video, "tt1");
    (row.season_number, row.episode_number) = (Some(1), Some(number));
    (row.last_position_ms, row.duration_ms) = (100_000, 100_000);
    (row.last_updated_epoch_ms, row.is_completed) = (now(), true);
    let stored = data.db.update_watch_progress(1, |raw| {
        let mut state = WatchProgressState::decode(raw);
        state.apply_external_progress(vec![row.clone()]);
        (Some(state.encode()), ())
    });
    stored.unwrap();
}

async fn until<T>(what: &str, mut ready: impl FnMut() -> Option<T>) -> T {
    for _ in 0..500 {
        if let Some(ready) = ready() {
            return ready;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("{what} did not happen");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_series_watched_elsewhere_gets_its_next_episode() {
    let data = profile();
    let mut events = data.tracking_events();
    watched_episode(&data, 1);
    assert!(data.continue_watching(false).unwrap().items.is_empty());
    let next = until("finding the next episode", || {
        data.continue_watching(false).unwrap().items.into_iter().next()
    })
    .await;
    assert!(next.is_next_up);
    assert_eq!(
        (next.video_id.as_str(), next.title.as_str()),
        ("tt1:1:2", "Named")
    );
    let progress = Pulled {
        progress: true,
        ..Default::default()
    };
    while events.recv().await.expect("the news of the progress") != Event::Changed(progress) {}

    // The one after has not aired: it has a row of its own, or none.
    watched_episode(&data, 2);
    data.set_continue_preference(Setting::Sort(SortMode::SplitUpcoming))
        .unwrap();
    let upcoming = until("finding the upcoming episode", || {
        data.continue_watching(false).unwrap().upcoming.into_iter().next()
    })
    .await;
    assert_eq!(upcoming.video_id, "tt1:1:3");
    data.set_continue_preference(Setting::Unaired(false)).unwrap();
    // Its card stays until what follows the title is looked up again.
    until("letting go of the upcoming episode", || {
        let rows = data.continue_watching(false).unwrap();
        rows.upcoming.is_empty().then_some(())
    })
    .await;
}

#[test]
fn a_profile_shows_the_history_of_the_service_it_chose() {
    let data = Data::new(Arc::new(Database::open_in_memory().unwrap()), 1, 1).unwrap();
    let movie = WatchedItem::new("tt9", "movie", "Here", None, None);
    data.tracking().mark(std::slice::from_ref(&movie));
    assert!(
        data.shown_history()
            .unwrap()
            .is_watched("tt9", "movie", None, None)
    );
    let set = |key: &str, value: Value| {
        let key = profile_setting_key(key, 1);
        data.db.set_setting(&key, &value.to_string()).unwrap();
    };
    set("trakt_settings", json!({"watchProgressSource": "MDBLIST"}));
    // Chosen, but not connected: the profile's own history is still the one. Nothing here asks the
    // service for anything: reading the history is local.
    assert!(
        data.shown_history()
            .unwrap()
            .is_watched("tt9", "movie", None, None)
    );
    set(
        "mdblist_auth_payload",
        json!({"tokens": {"accessToken": "made-up", "refreshToken": "made-up", "expiresAtEpochMs": 0},
            "user": {"user_id": 7, "is_supporter": false}}),
    );
    assert!(
        !data
            .shown_history()
            .unwrap()
            .is_watched("tt9", "movie", None, None)
    );
    assert_eq!(
        data.tracking().settings().watch_progress_source,
        WatchProgressSource::MdbList
    );
}

#[test]
fn news_of_the_services_reach_the_screens_they_concern() {
    let flags = json!({"profile": 1, "library": true, "home": false, "settings": false});
    let library = Pulled {
        library: true,
        ..Default::default()
    };
    assert_eq!(event("cloud-sync", &flags), Some(Event::Changed(library)));
    assert_eq!(event("cloud-sync", &json!({"library": false})), None);
    assert_eq!(event("simkl-auth-changed", &Value::Null), Some(Event::Accounts));
    assert_eq!(event("tracking-ratings", &Value::Null), Some(Event::Ratings));
    let failed = "servers_watched_failed";
    assert_eq!(event("servers-toast", &failed.into()), Some(Event::Toast(failed)));
    assert_eq!(event("something-else", &Value::Null), None);
}

/// The services answer with the names of texts, so a name without its text would be shown as it is.
#[test]
fn every_answer_of_the_services_has_its_text() {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    let read = |path: &str| std::fs::read_to_string(format!("{root}/{path}")).unwrap();
    let texts: serde_json::Map<String, Value> =
        serde_json::from_str(&read("assets/i18n/en.json")).unwrap();
    let shipped: Vec<_> = include_str!("../../locales.keys").lines().collect();
    for source in [
        "apps/desktop-gpui/shared/src/library_membership.rs",
        "apps/desktop-gpui/shared/src/mdblist.rs",
        "apps/desktop-gpui/shared/src/trakt.rs",
        "apps/desktop-gpui/shared/src/trakt_progress.rs",
        "crates/nuvio-trackers/src/mdblist/http.rs",
        "crates/nuvio-trackers/src/trakt_library.rs",
    ] {
        let source = read(source);
        let named = source.split('"').filter(|word| texts.contains_key(*word));
        let missing: Vec<_> = named
            .filter(|word| word.contains('_') && !shipped.contains(word))
            .collect();
        assert!(missing.is_empty(), "{missing:?}");
    }
}

/// The release's own dispatcher tells an addon what it asked for, whoever installed it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_addon_that_follows_the_user_hears_what_is_saved_marked_and_played() {
    use crate::services::tracking::library::Change;
    use nuvio_core::{PlayerPlaybackSnapshot, library::LibraryItem};
    use std::sync::Mutex;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/manifest.json", listener.local_addr().unwrap());
    let heard = Arc::new(Mutex::new(Vec::<String>::new()));
    let asked = heard.clone();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut line = String::new();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            reader.read_line(&mut line).unwrap();
            asked
                .lock()
                .unwrap()
                .push(line.split(' ').nth(1).unwrap().to_owned());
            while line.trim() != "" {
                line.clear();
                reader.read_line(&mut line).unwrap();
            }
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}");
        }
    });
    let data = Data::new(Arc::new(Database::open_in_memory().unwrap()), 1, 1).unwrap();
    let manifest = json!({"id": "follows", "name": "Follows", "version": "1.0.0",
        "resources": ["library", "player"], "types": ["movie"], "idPrefixes": ["tt"], "catalogs": []});
    let manifest = nuvio_addons::parse_manifest(&url, &manifest.to_string()).unwrap();
    data.addons().install_inspected(manifest, true).unwrap();
    let next = async |wanted: &str| {
        let what = format!("telling {wanted}");
        until(&what, || {
            let mut heard = heard.lock().unwrap();
            let at = heard.iter().position(|path| path.contains(wanted))?;
            Some(heard.remove(at))
        })
        .await
    };
    let title = LibraryItem {
        id: "tt7".into(),
        kind: "movie".into(),
        name: "Title".into(),
        ..Default::default()
    };
    for change in [
        Change::Save(title.clone().into()),
        Change::Remove(title.clone().into()),
    ] {
        assert!(data.change_library(change, &[]).await.is_ok());
    }
    assert_eq!(
        next("libraryAdd").await,
        "/library/movie/tt7/action=libraryAdd.json"
    );
    assert_eq!(
        next("libraryRemove").await,
        "/library/movie/tt7/action=libraryRemove.json"
    );
    let mark = WatchedItem::new("tt7", "movie", "Title", None, None);
    data.tracking().mark(&[mark]);
    next("action=watched").await;
    // A playback, from its first picture to the end of the player.
    let session = nuvio_trackers::WatchProgressPlaybackSession {
        content_type: "movie".into(),
        parent_meta_type: "movie".into(),
        parent_meta_id: "tt7".into(),
        video_id: "tt7".into(),
        ..Default::default()
    };
    let watching = data.watch_playback(&session);
    let mut look = Look {
        playback: PlayerPlaybackSnapshot {
            position_ms: 5_000,
            duration_ms: 1_000_000,
            paused: false,
            loading: false,
            speed: 1.,
            has_played: true,
            ..Default::default()
        },
        ..Default::default()
    };
    watching.observe(&look, true, false);
    let started = next("/player/").await;
    assert!(
        started.starts_with("/player/movie/tt7/action=start&"),
        "{started}"
    );
    assert!(started.contains("currentTime=5000&duration=1000000"), "{started}");
    look.playback.paused = true;
    watching.observe(&look, true, false);
    assert!(next("/player/").await.contains("action=pause"));
    watching.finish().await.unwrap();
    assert!(next("/player/").await.contains("action=stop"));
    // One that is off hears nothing.
    data.addons().set_enabled(&url, false).unwrap();
    assert!(data.change_library(Change::Save(title.into()), &[]).await.is_ok());
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(heard.lock().unwrap().is_empty());
}
