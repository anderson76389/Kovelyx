//! What the app may never do to an account, whatever the account or the network answers
//! (`docs/archive/audits/2026-12-23-account-writes.md`). The ignored test fails until the finding that
//! it names is fixed.
use super::*;
use crate::services::catalog_settings::Edit;
use nuvio_core::meta::{MetaDetails, MetaVideo};
use nuvio_trackers::calendar::iso_utc_timestamp;
use std::sync::OnceLock;

/// Every request that reads the account.
const READS: [&str; 15] = [
    "sync_pull_profile_settings_blob",
    "sync_pull_provider_credentials",
    "addons",
    "plugins",
    "sync_get_library_delta_cursor",
    "sync_pull_library",
    "sync_pull_library_delta",
    "sync_get_watch_progress_delta_cursor",
    "sync_pull_watch_progress",
    "sync_get_watched_items_delta_cursor",
    "sync_pull_watched_items",
    "sync_pull_watched_items_delta",
    "sync_pull_home_catalog_settings",
    "sync_pull_collections",
    "sync_pull_media_servers",
];
/// The requests that [`change_everything`] needs.
const WRITES: [&str; 11] = [
    "sync_push_profile_settings_blob",
    "sync_push_provider_credentials",
    "sync_push_addons",
    "sync_push_library_items",
    "sync_delete_library_items",
    "sync_push_watch_progress",
    "sync_delete_watch_progress",
    "sync_push_watched_items",
    "sync_delete_watched_items",
    "sync_push_home_catalog_settings",
    "sync_push_collections",
];
const LONG_AGO: i64 = 1_700_000_000_000;
const HERE: i64 = 1_800_000_000_000;
const LATER_ELSEWHERE: i64 = 1_900_000_000_000;

/// An account with something in every part of it but the media servers, which one process keeps for
/// all tests.
async fn full() -> Rig {
    let rig = Rig::new(used).await;
    rig.catalogs(&["one", "two"]);
    let mut more = rig.addon_rows(&[("second", "Second", true), ("third", "", false)]);
    let mut server = rig.server();
    server.addons.append(&mut more);
    let address = format!("http://127.0.0.1:{}/plugin/manifest.json", rig.port);
    server.plugins = vec![json!({"url": address, "name": "Repo", "enabled": true, "sort_order": 0})];
    drop(server);
    rig
}

/// What the account holds, to compare with later.
fn held(rig: &Rig) -> Value {
    let server = rig.server();
    json!({"settings": server.settings, "keys": server.keys, "home": server.home,
        "collections": server.collections, "addons": server.addons, "plugins": server.plugins,
        "library": server.library.all(), "progress": server.progress.all(),
        "watched": server.watched.all()})
}

fn stop_watching(rig: &Rig, id: &str) {
    let stored = rig.data.db.update_watch_progress(PROFILE, |raw| {
        let mut state = WatchProgressState::decode(raw);
        state.remove_progress(id, None, None);
        (Some(state.encode()), ())
    });
    stored.unwrap();
}

/// One change in every part, with something new and something removed where there are rows.
fn change_everything(rig: &Rig) {
    rig.set("theme.key", "OCEAN");
    rig.set("mdblist_api_key", "typed-here");
    rig.add_here("mine");
    stop_watching(rig, "p1");
    rig.play("new", HERE);
    rig.mark(|state| {
        state.unmark(&[movie("p1")]);
        state.mark(&[movie("new")], HERE);
    });
    let title = LibraryItem {
        id: "tt2".into(),
        kind: "movie".into(),
        ..Default::default()
    };
    rig.data.db.upsert_library_item(PROFILE, &title).unwrap();
    rig.data.db.remove_library_item(PROFILE, "movie", "tt1").unwrap();
    edit_layout(rig, Edit::Enabled("fixture:movie:two".into(), false));
    let collections = json!([collection("b", "B"), collection("new", "New")]);
    rig.set("collections_json", &collections.to_string());
}

fn edit_layout(rig: &Rig, edit: Edit) {
    let layout = rig.data.native_catalog_settings().unwrap();
    rig.data.edit_native_catalog_settings(&layout, edit).unwrap();
}

#[tokio::test]
async fn a_first_sign_in_sends_nothing_whichever_answer_fails() {
    // At once, because a request that fails is asked again for a while.
    let each = READS.map(|read| {
        Box::pin(async move {
            let rig = full().await;
            let before = held(&rig);
            rig.server().broken.insert(read);
            let mut session = rig.session();
            let _ = session.pull().await;
            let _ = session.send().await;
            let _ = session.activity().await;
            assert_eq!(rig.server().sent(), NOTHING, "{read} failed");
            // The service is there again.
            rig.server().broken.clear();
            session.pull().await.unwrap();
            session.send().await.unwrap();
            session.activity().await.unwrap();
            assert!(session.ready(), "{read}");
            assert_eq!(rig.server().sent(), NOTHING, "after {read} failed");
            assert_eq!(held(&rig), before, "{read}");
            assert_eq!(rig.playing(), ["p1", "p2"], "{read}");
            assert_eq!(rig.marks(), ["p1", "p2"], "{read}");
            assert_eq!(rig.data.library().unwrap().len(), 1, "{read}");
            assert_eq!(rig.data.collections().unwrap().len(), 2, "{read}");
            assert_eq!(rig.addons_here().len(), 3, "{read}");
        })
    });
    futures::future::join_all(each).await;
}

#[tokio::test]
async fn an_odd_answer_alone_changes_nothing_in_the_account() {
    for read in READS {
        for body in ["null", "[]", "{}", "[{}]", "[{\"a", "\"\"", "0"] {
            let rig = full().await;
            let before = held(&rig);
            rig.opened().await;
            // On the next start.
            rig.server().odd.insert(read, body);
            let mut session = rig.session();
            for _ in 0..2 {
                let _ = session.pull().await;
                let _ = session.send().await;
                let _ = session.activity().await;
                rig.server().odd.clear();
            }
            assert_eq!(rig.server().sent(), NOTHING, "{read} answered {body}");
            assert_eq!(held(&rig), before, "{read} answered {body}");
        }
    }
}

/// The app is closed, or the connection fails, after the account did what it was asked and before
/// the answer came.
#[tokio::test]
async fn a_write_done_but_not_answered_is_repeated_without_harm() {
    let end = |rig: &Rig| {
        let mut there = held(rig);
        for row in there["home"]["items"].as_array_mut().unwrap() {
            row.as_object_mut().unwrap().remove("order");
        }
        for row in there["library"].as_array_mut().unwrap() {
            row.as_object_mut().unwrap().remove("added_at");
        }
        // The port of the server of this test is in the addresses.
        let port = format!(":{}/", rig.port);
        (there.to_string().replace(&port, "/"), rig.playing(), rig.marks())
    };
    let rig = full().await;
    let mut session = rig.opened().await;
    change_everything(&rig);
    session.send().await.unwrap();
    let whole = end(&rig);
    for write in WRITES {
        for restart in [false, true] {
            // GAW-06: a removal that was still waiting is forgotten.
            if restart && matches!(write, "sync_push_watch_progress" | "sync_push_watched_items") {
                continue;
            }
            let rig = full().await;
            let mut session = rig.opened().await;
            change_everything(&rig);
            rig.server().cut.insert(write);
            session.send().await.unwrap_err();
            rig.server().cut.clear();
            if restart {
                session = rig.opened().await;
            }
            session.send().await.unwrap();
            assert_eq!(end(&rig), whole, "{write}, closed {restart}");
        }
    }
}

#[tokio::test]
async fn a_session_that_ends_half_way_sends_nothing_more() {
    let rig = full().await;
    let mut session = rig.opened().await;
    change_everything(&rig);
    session.library.send(&session.link).await.unwrap();
    let before = held(&rig);
    // The service refused the session. The local copy of the account is wiped with it.
    let _ = rig.accounts.invalidate_session().await;
    assert_eq!(session.send().await, Err(Halt::Gone));
    assert_eq!(session.activity().await, Err(Halt::Gone));
    assert_eq!(held(&rig), before);
}

/// Also a profile that was deleted elsewhere, and made again under the same number.
#[tokio::test]
async fn an_account_with_nothing_in_it_gets_nothing_until_something_is_changed() {
    let rig = full().await;
    rig.opened().await;
    *rig.server() = Account::default();
    let mut session = rig.opened().await;
    session.send().await.unwrap();
    session.activity().await.unwrap();
    assert_eq!(rig.server().sent(), NOTHING);
    assert!(rig.playing().is_empty() && rig.marks().is_empty());
    assert!(rig.data.library().unwrap().is_empty());
    rig.add_here("mine");
    session.send().await.unwrap();
    assert_eq!(rig.server().sent(), ["sync_push_addons"]);
    assert_eq!(rig.addons_there(), [(rig.addon("mine"), true)]);
}

/// The clock of this computer is a day behind.
#[tokio::test]
async fn a_slow_clock_does_not_undo_what_is_watched_here() {
    let now = crate::services::now();
    let rig = Rig::new(|account| {
        let (key, row) = progress_row("p1", now + DAY);
        account.progress.change("upsert", key, row);
    });
    let rig = rig.await;
    let mut session = rig.opened().await;
    let mut row = watched_to("p1", now);
    row.last_position_ms = 300_000;
    let stored = rig.data.db.update_watch_progress(PROFILE, |raw| {
        let mut state = WatchProgressState::decode(raw);
        state.apply_playback(row.clone(), false);
        (Some(state.encode()), ())
    });
    stored.unwrap();
    session.send().await.unwrap();
    session.activity().await.unwrap();
    assert_eq!(rig.server().progress.all()[0]["position"], 300_000);
    rig.opened().await;
    assert_eq!(
        rig.data.progress().unwrap().entries()[0].last_position_ms,
        300_000
    );
}

/// Not only the sync: everything that runs while a profile is open, with alerts on and with settings
/// a later version may add.
#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn the_whole_app_sends_nothing_on_a_first_sign_in() {
    let rig = Rig::new(used).await;
    rig.movie_details();
    rig.catalogs(&["one", "two"]);
    {
        let mut server = rig.server();
        for n in 0..20 {
            let id = format!("tt9{n}");
            let kind = if n % 2 == 0 { "movie" } else { "series" };
            let title = json!({"content_id": id, "content_type": kind, "name": "Saved", "poster_shape": "POSTER",
                "genres": [], "added_at": 5, "status": "COMPLETED", "status_updated_at": LONG_AGO});
            server.library.change("upsert", text(&title, TITLE), title);
            let place = if n % 2 == 0 { Value::Null } else { json!(1) };
            let row = json!({"content_id": id, "content_type": kind, "title": "t", "season": place, "episode": place,
                "watched_at": LONG_AGO});
            server.watched.change("upsert", text(&row, EPISODE), row);
        }
        // Without a status the app gives one, as the original does.
        server.library.rows.retain(|_, row| row["content_id"] != "tt1");
        let features = &mut server.settings.as_mut().unwrap()["features"];
        features["trakt_settings_payload"] =
            json!(r#"{"watchProgressSource":"TRAKT","librarySourceMode":"TRAKT","later":1}"#);
        features["continue_watching_settings_payload"] =
            json!(r#"{"isVisible":true,"dismissedNextUpKeys":["tt91"],"later":1}"#);
        features["notifications_settings"] = json!({"episode_release_alerts_enabled": true});
    }
    let before = held(&rig);
    let (sync, work, mut events) = Sync::paced(rig.accounts.clone(), rig.data.clone(), FAST);
    let work = tokio::spawn(work);
    let _told = rig.data.tracking_events();
    let data = rig.data.clone();
    tokio::spawn(async move {
        tokio::spawn(data.read_all_manifests());
        let _ = data.plugin_repositories().open().await;
        data.tracking().start().await;
    });
    for _ in 0..15 {
        let _ = rig.data.continue_watching(true);
        let _ = rig.data.native_catalog_settings();
        let _ = rig.data.native_home_settings();
        let _ = rig.data.shelves();
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    sync.foreground();
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(events.try_recv().is_ok(), "the account was read");
    assert_eq!(rig.data.library().unwrap().len(), 20);
    sync.finish(async {}, Duration::from_secs(3)).await;
    work.await.unwrap();
    // Another test may open a profile meanwhile, and the process keeps one calendar.
    let sent = rig
        .server()
        .sent()
        .join(" ")
        .replace("sync_push_calendar_series", "");
    assert_eq!(sent.trim(), "");
    assert_eq!(held(&rig), before);
}

/// The rows of the account's Home layout, first to last.
fn layout_there(rig: &Rig) -> Vec<String> {
    let home = rig.server().home.clone().unwrap();
    let mut rows = home["items"].as_array().unwrap().clone();
    rows.sort_by_key(|row| row["order"].as_i64());
    rows.iter()
        .map(|row| row["catalog_id"].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn an_edited_row_leaves_the_rows_not_known_here_in_their_place() {
    let away = |id: &str, order: i32| {
        let mut row = home_row(id, order, true);
        row["addon_id"] = json!("away");
        row["key"] = json!(format!("away:movie:{id}"));
        row
    };
    let hide = Edit::Enabled("fixture:movie:three".into(), false);
    let name = Edit::Title("fixture:movie:one".into(), "Mine".into());
    // An addon that is on and could not be read here, and one that is off.
    for (edit, enabled) in [(&hide, true), (&name, true), (&hide, false)] {
        let rig = Rig::new(|_| {}).await;
        rig.catalogs(&["one", "two", "three"]);
        {
            let mut server = rig.server();
            let addon = json!({"url": "https://away.invalid/manifest.json", "name": "Away", "enabled": enabled, "sort_order": 1});
            server.addons.push(addon);
            let items = [
                home_row("one", 0, true),
                away("a", 1),
                away("b", 2),
                away("c", 3),
                home_row("two", 4, true),
                home_row("three", 5, true),
            ];
            server.home =
                Some(json!({"show_catalog_type": true, "hide_unreleased_content": false, "items": items}));
        }
        let mut session = rig.opened().await;
        let before = layout_there(&rig);
        edit_layout(&rig, edit.clone());
        session.send().await.unwrap();
        assert_eq!(rig.server().sent(), ["sync_push_home_catalog_settings"]);
        assert_eq!(layout_there(&rig), before, "{edit:?}, on: {enabled}");
    }
}

/// What a tracker on this computer was asked to change.
type Asked = Arc<Mutex<Vec<(String, Value)>>>;

/// Trakt, played by this computer for the tests that hold the lock. It also is an addon that knows
/// one series of three episodes.
async fn trakt() -> (String, Asked, tokio::sync::MutexGuard<'static, ()>) {
    static TURN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    static SERVICE: OnceLock<(String, Asked)> = OnceLock::new();
    let turn = TURN.lock().await;
    let (base, asked) = SERVICE.get_or_init(|| {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let asked = Asked::default();
        let kept = asked.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let _ = serve_trakt(stream, &kept);
            }
        });
        // SAFETY: once, and nothing else in the tests reads or writes these.
        unsafe {
            std::env::set_var("TRAKT_API_BASE", &base);
            std::env::set_var("TRAKT_CLIENT_ID", "made-up");
            std::env::set_var("TRAKT_CLIENT_SECRET", "made-up");
        }
        (base, asked)
    });
    assert_eq!(
        &nuvio_gpui_tracking::trakt_api().0,
        base,
        "never the real service"
    );
    asked.lock().unwrap().clear();
    (base.clone(), asked.clone(), turn)
}

fn serve_trakt(mut stream: TcpStream, asked: &Asked) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let request = line.rsplit_once(' ').unwrap_or_default().0.to_owned();
    let mut length = 0;
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 || line == "\r\n" {
            break;
        }
        if let Some(size) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            length = size.trim().parse().unwrap();
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body)?;
    let answer = if request.starts_with("GET /sync/last_activities") {
        json!({"all": "2026-01-01T00:00:00.000Z"})
    } else if request.starts_with("GET /sync/playback/movies") {
        json!([{"id": 11, "progress": 30.0, "paused_at": iso_utc_timestamp(crate::services::now() - DAY), "type": "movie",
            "movie": {"title": "Film", "year": 2020, "ids": {"trakt": 7, "imdb": "tt7", "tmdb": 7}}}])
    } else if request.starts_with("GET /shows/") {
        let episode =
            |n: i32| json!({"season": 1, "number": n, "title": format!("E{n}"), "ids": {"trakt": n}});
        json!([{"number": 1, "ids": {"trakt": 1}, "episodes": [episode(1), episode(2), episode(3)]}])
    } else if request.starts_with("GET /meta/series/") {
        let video = |n: i32| {
            json!({"id": format!("tt1:1:{n}"), "title": format!("E{n}"), "season": 1, "episode": n,
            "released": "2020-01-01T00:00:00Z"})
        };
        json!({"meta": {"id": "tt1", "type": "series", "name": "Show", "videos": [video(1), video(2), video(3)]}})
    } else if request.starts_with("GET ") {
        json!([])
    } else {
        let body = serde_json::from_slice(&body).unwrap_or_default();
        asked.lock().unwrap().push((request, body));
        json!({"added": {"movies": 0, "episodes": 1}, "deleted": {"movies": 0, "episodes": 1}})
    };
    let answer = answer.to_string();
    write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
        answer.len()
    )
}

fn connect_trakt(rig: &Rig) {
    let at = crate::services::now() / 1000;
    let session = json!({"accessToken": "a", "refreshToken": "b", "createdAt": at, "expiresIn": 86_400});
    rig.set("trakt_auth_state", &session.to_string());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn marking_a_season_leaves_the_episodes_watched_before_as_they_are() {
    let (base, asked, _turn) = trakt().await;
    let rig = Rig::new(|_| {}).await;
    connect_trakt(&rig);
    rig.set(
        "trakt_settings",
        r#"{"watchProgressSource":"NUVIO_SYNC","librarySourceMode":"LOCAL"}"#,
    );
    let manifest = json!({"id": "series", "name": "Series", "version": "1.0.0", "resources": ["meta"], "types": ["series"], "catalogs": []});
    let manifest = nuvio_addons::parse_manifest(&format!("{base}/manifest.json"), &manifest.to_string());
    rig.install(manifest.unwrap());
    let video = |n: i32| MetaVideo {
        id: format!("tt1:1:{n}"),
        available: true,
        season: Some(1),
        episode: Some(n),
        released: Some("2020-01-01".into()),
        ..Default::default()
    };
    let show = MetaDetails {
        id: "tt1".into(),
        kind: "series".into(),
        name: "Show".into(),
        videos: vec![video(1), video(2), video(3)],
        ..Default::default()
    };
    let episode = |n| WatchedItem::new("tt1", "series", "Show", Some(1), Some(n));
    rig.mark(|state| {
        state.mark(&[episode(1), episode(2)], LONG_AGO);
    });
    let mut session = rig.opened().await;
    let seen = [
        ("tt1:1:1".into(), true),
        ("tt1:1:2".into(), true),
        ("tt1:1:3".into(), false),
    ];
    let season = crate::services::details::SeasonScope::Current;
    rig.data.update_season_watched(&show, 1, season, &seen).unwrap();
    until("telling Trakt", || !asked.lock().unwrap().is_empty()).await;
    session.send().await.unwrap();

    let (request, body) = asked.lock().unwrap()[0].clone();
    assert_eq!(request, "POST /sync/history");
    let sent = body["shows"][0]["seasons"][0]["episodes"]
        .as_array()
        .unwrap()
        .iter();
    let sent: Vec<_> = sent.map(|episode| episode["number"].as_i64().unwrap()).collect();
    let marks = rig.server().watched.all();
    let dates = marks
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| [json!(1), json!(2)].contains(&row["episode"]));
    let dates: Vec<_> = dates.map(|row| row["watched_at"].as_i64().unwrap()).collect();
    assert_eq!((sent, dates), (vec![3], vec![LONG_AGO; 2]));
}

#[tokio::test]
async fn editing_a_media_server_keeps_one_another_computer_added_meanwhile() {
    use crate::services::media_servers::tests::TURN;
    use nuvio_engines::servers::{JELLYFIN_ID, ServerConnection};
    let _turn = TURN.lock().await;
    let server = |name: &str| ServerConnection {
        id: name.into(),
        provider_id: JELLYFIN_ID.into(),
        name: name.into(),
        address: format!("http://{name}.invalid"),
        remote_server_id: format!("{name}-server"),
        remote_user_id: "user".into(),
        user_name: "User".into(),
        credential_ref: format!("{name}-key"),
        enabled: true,
        use_catalog_metadata: false,
        import_watch_state: false,
        libraries: vec![],
    };
    let one = server("one").to_synced("t1");
    let both = serde_json::to_value([one.clone(), server("two").to_synced("t2")]).unwrap();
    let rig = Rig::new(|account| account.servers = Some(serde_json::to_value([one]).unwrap())).await;
    rig.data.tracking().servers_changed();
    let mut session = rig.opened().await;
    rig.server().servers = Some(both);
    let here = rig.data.media_servers().await.unwrap().connections;
    let patch = serde_json::from_value(json!({"id": here[0].id, "enabled": false})).unwrap();
    rig.data.change_media_server(patch).await.unwrap();
    session.send().await.unwrap();
    let there = rig.server().servers.clone().unwrap();
    let names: Vec<_> = there
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["name"].as_str().unwrap())
        .collect();
    rig.data.tracking().servers_changed();
    assert_eq!(names, ["one", "two"]);
}

/// The same title goes on elsewhere while this computer cannot reach the account.
fn watched_elsewhere(rig: &Rig) {
    let mut server = rig.server();
    let (key, mut row) = progress_row("p1", LATER_ELSEWHERE);
    row["position"] = json!(500_000);
    server.progress.change("upsert", key, row);
    let (key, mut row) = mark_row("p1");
    row["watched_at"] = json!(LATER_ELSEWHERE);
    server.watched.change("upsert", key, row);
}

#[tokio::test]
async fn progress_that_waited_does_not_go_over_newer_progress() {
    let rig = Rig::new(used).await;
    let mut session = rig.opened().await;
    let writes = ["sync_push_watch_progress", "sync_push_watched_items"];
    rig.server().broken.extend(writes);
    rig.play("p1", HERE);
    rig.mark(|state| {
        state.mark(&[movie("p1")], HERE);
    });
    session.send().await.unwrap_err();
    watched_elsewhere(&rig);
    rig.server().broken.clear();
    session.activity().await.unwrap();
    let server = rig.server();
    assert_eq!(server.progress.all()[0]["position"], 500_000);
    assert_eq!(server.watched.all()[0]["watched_at"], LATER_ELSEWHERE);
}

const REMOVALS: [&str; 2] = ["sync_delete_watch_progress", "sync_delete_watched_items"];
fn remove_one(rig: &Rig) {
    stop_watching(rig, "p1");
    rig.mark(|state| {
        state.unmark(&[movie("p1")]);
    });
}

#[tokio::test]
async fn a_removal_that_could_not_be_sent_is_sent_on_the_next_start() {
    let rig = Rig::new(used).await;
    let mut session = rig.opened().await;
    rig.server().broken.extend(REMOVALS);
    remove_one(&rig);
    session.send().await.unwrap_err();
    drop(session);
    rig.server().broken.clear();
    let mut session = rig.opened().await;
    session.send().await.unwrap();
    assert_eq!(
        (rig.playing(), rig.marks()),
        (vec!["p2".into()], vec!["p2".into()])
    );
    assert_eq!(rig.server().progress.ids(), ["p2"]);
}

#[tokio::test]
async fn a_removal_that_waited_leaves_what_was_watched_since() {
    let rig = Rig::new(used).await;
    let mut session = rig.opened().await;
    rig.server().broken.extend(REMOVALS);
    remove_one(&rig);
    session.send().await.unwrap_err();
    watched_elsewhere(&rig);
    rig.server().broken.clear();
    session.activity().await.unwrap();
    let server = rig.server();
    assert_eq!(server.progress.ids(), ["p1", "p2"]);
    assert_eq!(server.watched.ids(), ["p1", "p2"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_card_of_trakt_that_goes_leaves_the_progress_of_the_account() {
    let (_, asked, _turn) = trakt().await;
    // With the source chosen, and as it is before anybody opens the tracking settings.
    for chosen in [true, false] {
        let rig = Rig::new(|account| {
            let (key, row) = progress_row("tt7", LONG_AGO);
            account.progress.change("upsert", key, row);
        });
        let rig = rig.await;
        connect_trakt(&rig);
        let mut session = rig.opened().await;
        if chosen {
            rig.set("trakt_settings", r#"{"watchProgressSource":"TRAKT"}"#);
        }
        rig.data.tracking().follow_source().await;
        until("reading Trakt", || {
            !rig.data.continue_watching(true).unwrap().items.is_empty()
        })
        .await;
        rig.data
            .tracking()
            .remove_card("tt7", false, (None, None))
            .await
            .unwrap();
        until("telling Trakt", || !asked.lock().unwrap().is_empty()).await;
        session.send().await.unwrap();
        assert_eq!(asked.lock().unwrap().remove(0).0, "DELETE /sync/playback/11");
        assert_eq!(rig.server().progress.ids(), ["tt7"], "source chosen: {chosen}");
    }
}

#[tokio::test]
async fn an_unknown_preference_does_not_reset_the_others() {
    let stored =
        r#"{"isVisible":false,"sort_mode":"LATER_MODE","dismissedNextUpKeys":["tt91","tt92"],"later":1}"#;
    let rig = Rig::new(used).await;
    let name = "continue_watching_settings_payload";
    rig.server().settings.as_mut().unwrap()["features"][name] = json!(stored);
    let mut session = rig.opened().await;
    rig.data
        .tracking()
        .remove_card("tt93", true, (None, None))
        .await
        .unwrap();
    session.send().await.unwrap();
    let settings = rig.server().settings.clone().unwrap();
    let kept: Value = serde_json::from_str(settings["features"][name].as_str().unwrap()).unwrap();
    assert_eq!(kept["isVisible"], false);
    assert_eq!(kept["sort_mode"], "LATER_MODE");
    assert_eq!(kept["dismissedNextUpKeys"], json!(["tt91", "tt92", "tt93"]));
}

#[tokio::test]
#[ignore = "GAW-10: the next edit replaces what an empty answer hid"]
async fn an_edit_after_an_empty_answer_keeps_what_the_account_had() {
    let mut lost = Vec::new();
    for (read, part) in [
        ("sync_pull_profile_settings_blob", "settings"),
        ("sync_pull_provider_credentials", "keys"),
        ("addons", "addons"),
        ("sync_pull_home_catalog_settings", "home"),
    ] {
        let rig = full().await;
        rig.opened().await;
        rig.server().odd.insert(read, "[]");
        let mut session = rig.opened().await;
        match part {
            "settings" => rig.set("theme.key", "OCEAN"),
            "keys" => rig.set("mdblist_api_key", "typed-here"),
            "addons" => rig.add_here("mine"),
            _ => edit_layout(&rig, Edit::Enabled("fixture:movie:two".into(), false)),
        }
        session.send().await.unwrap();
        let there = held(&rig);
        let kept = match part {
            "settings" => there[part]["features"]["a_later_section"]["x"] == 1,
            "home" => there[part]["later"] == 3,
            _ => there[part].as_array().unwrap().len() > 2,
        };
        if !kept {
            lost.push(part);
        }
    }
    assert_eq!(lost, NOTHING);
}
