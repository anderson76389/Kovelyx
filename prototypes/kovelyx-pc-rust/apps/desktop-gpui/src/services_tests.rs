use super::*;
use nuvio_core::{PlayerPlaybackSnapshot, library::LibraryItem};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::thread;
fn isolated() -> Data {
    Data::new(Arc::new(Database::open_in_memory().unwrap()), 1, 1).unwrap()
}

#[test]
fn providers_cannot_turn_navigation_into_a_local_file_open() {
    for raw in [
        "/etc/passwd",
        "file:///tmp/clip",
        "ftp://example.invalid/x",
        "../../clip.mkv",
        "data:video/mp4,hello",
    ] {
        let stream = StreamItem {
            url: Some(raw.into()),
            ..Default::default()
        };
        assert_eq!(network_source(&stream), None, "{raw}");
    }
}
#[test]
fn searches_match_the_existing_clients_privacy_setting_and_are_profile_scoped() {
    let a = isolated();
    let b = Data::new(a.db.clone(), 2, 1).unwrap();
    a.remember_search("title").unwrap();
    a.remember_search("x").unwrap();
    assert_eq!(a.search_history().unwrap(), ["title"]);
    assert!(b.search_history().unwrap().is_empty());
    a.set("recent_searches_enabled", false);
    a.remember_search("private").unwrap();
    assert!(a.search_history().unwrap().is_empty());
    assert!(b.recent_enabled().unwrap());
    assert_eq!(
        b.own_addons().unwrap_err(),
        "Manage inherited addons from the primary profile."
    );
    a.set("recent_searches_enabled", true);
    assert_eq!(a.search_history().unwrap(), ["title"]);
}
#[tokio::test]
async fn local_account_cannot_switch_to_some_other_profile() {
    let host = Host::Local(Arc::new(Database::open_in_memory().unwrap()));
    assert!(host.select(2, "").await.is_err());
}
#[tokio::test]
async fn real_http_catalog_to_player_identity_to_sqlite_resume() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        for (path, result) in [
            (
                "/manifest.json",
                r#"{"id":"test.flow","version":"1.0.0","name":"Fixture","resources":["catalog","meta","stream"],"types":["movie"],"catalogs":[{"type":"movie","id":"featured","name":"Featured"}]}"#,
            ),
            (
                "/catalog/movie/featured.json",
                r#"{"metas":[{"id":"tt0000001","type":"movie","name":"Fixture movie"}]}"#,
            ),
            (
                "/meta/movie/tt0000001.json",
                r#"{"meta":{"id":"tt0000001","type":"movie","name":"Fixture movie","description":"Example details"}}"#,
            ),
            (
                "/stream/movie/tt0000001.json",
                r#"{"streams":[{"name":"Example","url":"https://media.example.invalid/clip.mp4"}]}"#,
            ),
        ] {
            let (mut s, _) = listener.accept().unwrap();
            let mut first = String::new();
            BufReader::new(&s).read_line(&mut first).unwrap();
            assert_eq!(first.split_whitespace().nth(1), Some(path));
            write!(s,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",result.len(),result).unwrap();
        }
    });
    let d = isolated();
    let url = format!("{base}/manifest.json");
    let manifest = d.client.fetch_manifest(&url, true).await.unwrap();
    d.addons().install_inspected(manifest, true).unwrap();
    let rows = d.browse().await.unwrap();
    let card = &rows[0].items[0];
    let m = d.meta(&card.kind, &card.id).await.unwrap();
    assert_eq!(m.name, "Fixture movie");
    let saved = tracking::library::Change::Save(Box::new(LibraryItem::from_details(&m, 0)));
    let saved = d.change_library(saved, &[]).await.ok().unwrap();
    assert_eq!((saved.saved, saved.status), (Some(true), Some("plantowatch")));
    assert_eq!(d.library().unwrap()[0].id, m.id);
    let (streams, failed) = d.streams(&Arc::new(m.clone()), &m.id).await.unwrap();
    assert_eq!(failed, 0);
    assert_eq!(
        network_source(&streams[0]),
        Some("https://media.example.invalid/clip.mp4")
    );
    let s = WatchProgressPlaybackSession {
        profile_id: 1,
        content_type: m.kind.clone(),
        parent_meta_type: m.kind.clone(),
        parent_meta_id: m.id.clone(),
        video_id: m.id.clone(),
        title: m.name.clone(),
        ..Default::default()
    };
    let at = |playback| tracking::Look {
        playback,
        ..Default::default()
    };
    d.record(
        &s,
        &at(PlayerPlaybackSnapshot {
            position_ms: 90_000,
            duration_ms: 300_000,
            has_played: true,
            ..Default::default()
        }),
    )
    .unwrap();
    assert_eq!(d.resume(&s).unwrap().position_ms, Some(90_000));
    let seen = |d: &Data| {
        nuvio_trackers::WatchedState::decode(d.db.watched_payload(d.profile).unwrap().as_deref())
            .is_watched(&m.id, &m.kind, None, None)
    };
    assert!(!seen(&d));
    let ended = PlayerPlaybackSnapshot {
        position_ms: 300_000,
        duration_ms: 300_000,
        ended: true,
        has_played: true,
        ..Default::default()
    };
    d.record(&s, &at(ended)).unwrap();
    assert!(seen(&d));
    let other = Data::new(d.db.clone(), 2, 1).unwrap();
    assert!(!seen(&other));
    assert_eq!(other.resume(&s).unwrap().position_ms, None);
    assert!(other.record(&s, &at(Default::default())).is_err());
    server.join().unwrap();
}

#[test]
fn opening_waits_for_an_app_that_is_still_closing() {
    let root = tempfile::tempdir().unwrap();
    // Nothing to wait for without an account.
    wait_for_previous(root.path());
    let held = std::fs::File::create(root.path().join("account.lock")).unwrap();
    held.try_lock().unwrap();
    let closing = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(200));
        drop(held);
    });
    let start = std::time::Instant::now();
    wait_for_previous(root.path());
    assert!(start.elapsed() >= std::time::Duration::from_millis(150));
    assert!(start.elapsed() < std::time::Duration::from_secs(4));
    closing.join().unwrap();
}

#[test]
fn the_profiles_of_an_account_share_their_pictures() {
    let account = tempfile::tempdir().unwrap();
    let folder = |name: &str| account.path().join(name);
    for (name, picture) in [("profile-1", "one"), ("profile-2", "two"), ("profiles", "faces")] {
        std::fs::create_dir(folder(name)).unwrap();
        std::fs::write(folder(name).join("a.img"), picture).unwrap();
    }
    let shared = pictures(account.path(), 2);
    assert_eq!(std::fs::read_to_string(shared.join("a.img")).unwrap(), "two");
    assert_eq!(pictures(account.path(), 1), shared);
    let end = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while folder("profile-1").exists() && std::time::Instant::now() < end {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(!folder("profile-1").exists() && !folder("profile-2").exists());
    assert_eq!(std::fs::read_to_string(shared.join("a.img")).unwrap(), "two");
    assert!(folder("profiles").join("a.img").exists());
}
