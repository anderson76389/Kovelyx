use super::*;
use crate::services::debrid::Debrid;
use nuvio_engines::debrid::{
    TORBOX_ID, api::DebridApiBases, provider_apis::DebridProviderApis, settings::keys,
};
use nuvio_net::{HttpClient, NetConfig};
use nuvio_storage::Database;
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    sync::atomic::{AtomicBool, Ordering},
    thread,
};

type Requests = Arc<Mutex<Vec<String>>>;

/// A loopback server for one purpose: `answer` gets the request line and headers, and the body.
fn serve(answer: impl Fn(&str, &str) -> (u16, String) + Send + Sync + 'static) -> (String, Requests) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let requests = Requests::default();
    let (seen, answer) = (requests.clone(), Arc::new(answer));
    thread::spawn(move || {
        for connection in listener.incoming() {
            let (mut connection, seen, answer) = (connection.unwrap(), seen.clone(), answer.clone());
            thread::spawn(move || {
                let mut reader = BufReader::new(connection.try_clone().unwrap());
                let mut head = String::new();
                while !head.ends_with("\r\n\r\n") {
                    if reader.read_line(&mut head).unwrap_or(0) == 0 {
                        return;
                    }
                }
                let length = head
                    .to_lowercase()
                    .lines()
                    .find_map(|line| line.strip_prefix("content-length: ")?.parse().ok())
                    .unwrap_or(0);
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                let body = String::from_utf8_lossy(&body);
                seen.lock().unwrap().push(head.clone());
                let (status, reply) = answer(&head, &body);
                let _ = write!(
                    connection,
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                    reply.len()
                );
            });
        }
    });
    (base, requests)
}

fn install(data: &Data, base: &str, id: &str, name: &str) {
    let manifest = nuvio_addons::parse_manifest(
        &format!("{base}/{id}/manifest.json"),
        &format!(r#"{{"id":"{id}","name":"{name}","version":"1.0.0","resources":["stream"],"types":["movie","series"]}}"#),
    )
    .unwrap();
    data.addons().install_inspected(manifest, true).unwrap();
}

fn data() -> Data {
    Data::new(Arc::new(Database::open_in_memory().unwrap()), 1, 1).unwrap()
}

fn movie() -> Arc<MetaDetails> {
    Arc::new(MetaDetails {
        id: "tt0000001".into(),
        kind: "movie".into(),
        name: "Fixture movie".into(),
        ..Default::default()
    })
}

fn names(state: &State) -> Vec<(&str, usize, bool, bool)> {
    state
        .groups
        .iter()
        .map(|group| {
            (
                group.name.as_str(),
                group.streams.len(),
                group.loading,
                group.failed,
            )
        })
        .collect()
}

async fn until(search: &mut watch::Receiver<State>, wanted: impl Fn(&State) -> bool) -> State {
    tokio::time::timeout(Duration::from_secs(10), search.wait_for(|state| wanted(state)))
        .await
        .expect("the search never reached the expected state")
        .unwrap()
        .clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_addon_shows_as_it_answers_and_a_held_search_is_reused() {
    let release = Arc::new(AtomicBool::new(false));
    let gate = release.clone();
    let (base, requests) = serve(move |head, _| {
        if head.starts_with("GET /slow/") {
            while !gate.load(Ordering::Acquire) {
                thread::sleep(Duration::from_millis(5));
            }
        }
        if head.starts_with("GET /broken/") {
            return (500, "{}".into());
        }
        (
            200,
            r#"{"streams":[{"name":"1080p","url":"https://media.example.invalid/a.mp4"}]}"#.into(),
        )
    });
    let data = data();
    install(&data, &base, "slow", "Slow");
    install(&data, &base, "broken", "Broken");
    install(&data, &base, "fast", "Fast");
    let meta = movie();

    let mut search = data.search_streams(&meta, &meta.id, false).await.unwrap();
    let partial = until(&mut search, |state| {
        state.groups.iter().filter(|group| !group.loading).count() == 2
    })
    .await;
    // The installed order holds, whoever answers first.
    assert_eq!(
        names(&partial),
        [
            ("Slow", 0, true, false),
            ("Broken", 0, false, true),
            ("Fast", 1, false, false)
        ]
    );
    assert!(!partial.complete);
    let row = &partial.rows()[0];
    assert_eq!(row.addon_id, format!("addon:fast:{base}/fast/manifest.json"));
    assert_eq!(row.addon_name, "Fast");

    // Another screen joins the same search instead of asking again.
    let mut joined = data.search_streams(&meta, &meta.id, false).await.unwrap();
    release.store(true, Ordering::Release);
    let complete = until(&mut joined, |state| state.complete).await;
    assert_eq!(complete.rows().len(), 2);
    assert_eq!(complete.failures(), (1, 3));
    assert_eq!(requests.lock().unwrap().len(), 3);

    // A finished one is held, and the Refresh button asks again without caches.
    let held = data.search_streams(&meta, &meta.id, false).await.unwrap();
    assert!(held.borrow().complete);
    assert_eq!(requests.lock().unwrap().len(), 3);
    let mut fresh = data.search_streams(&meta, &meta.id, true).await.unwrap();
    until(&mut fresh, |state| state.complete).await;
    let requests = requests.lock().unwrap();
    assert_eq!(requests.len(), 6);
    let uncached = |head: &&String| head.to_lowercase().contains("cache-control: no-cache");
    assert_eq!(requests.iter().filter(uncached).count(), 3);
}

#[tokio::test]
async fn a_title_with_its_own_streams_asks_no_addon() {
    let (base, requests) = serve(|_, _| (200, r#"{"streams":[]}"#.into()));
    let data = data();
    install(&data, &base, "any", "Any");
    let stream = |name: &str| StreamItem {
        name: Some(name.into()),
        addon_name: "Own".into(),
        ..Default::default()
    };
    let episode = |id: &str, number, streams| nuvio_core::meta::MetaVideo {
        id: id.into(),
        season: Some(1),
        episode: Some(number),
        streams,
        ..Default::default()
    };
    let meta = Arc::new(MetaDetails {
        id: "own:1".into(),
        kind: "series".into(),
        videos: vec![
            episode("own:1:a", 1, vec![stream("first")]),
            episode("own:1:b", 2, vec![stream("second")]),
            episode("own:1:c", 3, vec![]),
        ],
        ..Default::default()
    });
    let found = async |video: &str| {
        let mut search = data.search_streams(&meta, video, false).await.unwrap();
        until(&mut search, |state| state.complete)
            .await
            .rows()
            .into_iter()
            .filter_map(|row| row.name.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(found("own:1:b").await, ["second"]);
    assert_eq!(found("tt1:1:1").await, ["first"]);
    assert_eq!(found("own:1").await, ["first"]);
    assert!(requests.lock().unwrap().is_empty());
    // An episode without its own streams is searched for like any other.
    assert!(found("own:1:c").await.is_empty());
    assert_eq!(requests.lock().unwrap().len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn torrents_the_debrid_account_holds_are_shown_and_play_from_its_link() {
    let (held, missing) = ("a".repeat(40), "b".repeat(40));
    let streams = format!(
        r#"{{"streams":[{{"name":"1080p held","infoHash":"{held}"}},{{"name":"1080p missing","infoHash":"{missing}"}},{{"name":"direct","url":"https://media.example.invalid/a.mp4"}}]}}"#
    );
    let (addon, _) = serve(move |_, _| (200, streams.clone()));
    let cached = format!(
        r#"{{"success":true,"data":{{"{held}":{{"name":"Movie.mkv","size":1000,"hash":"{held}"}}}}}}"#
    );
    let (torbox, requests) = serve(move |head, _| {
        let reply = if head.contains("/checkcached") {
            cached.clone()
        } else if head.contains("/createtorrent") {
            r#"{"success":true,"data":{"torrent_id":42}}"#.into()
        } else if head.contains("/mylist") {
            r#"{"success":true,"data":{"id":42,"files":[{"id":7,"name":"Movie.mkv","short_name":"Movie.mkv","size":1000}]}}"#.into()
        } else if head.contains("/requestdl") {
            r#"{"success":true,"data":"https://cdn.example.invalid/movie.mkv"}"#.into()
        } else {
            return (404, "{}".into());
        };
        (200, reply)
    });
    let mut data = data();
    install(&data, &addon, "torrents", "Torrents");
    let meta = movie();
    let rows =
        |state: &State| -> Vec<String> { state.rows().iter().filter_map(|row| row.name.clone()).collect() };

    // Without an account nothing is checked or hidden, and a torrent needs the torrent engine.
    let mut search = data.search_streams(&meta, &meta.id, false).await.unwrap();
    let plain = until(&mut search, |state| state.complete).await;
    assert_eq!(rows(&plain), ["1080p held", "1080p missing", "direct"]);
    assert!(!data.can_play(&plain.rows()[0]));
    assert!(requests.lock().unwrap().is_empty());

    data.debrid = Debrid::with_apis(DebridProviderApis::new(
        HttpClient::new(NetConfig::default()).unwrap(),
        DebridApiBases {
            torbox,
            ..Default::default()
        },
    ));
    data.put_preference(keys::ENABLED, Some("true")).unwrap();
    data.put_preference(&keys::provider_api_key(TORBOX_ID), Some("fixture"))
        .unwrap();
    // The account is part of the source setup, so the held search is not reused.
    let mut search = data.search_streams(&meta, &meta.id, false).await.unwrap();
    let checked = until(&mut search, |state| state.complete).await;
    let found = rows(&checked);
    assert_eq!(found.len(), 2, "{found:?}");
    assert!(!found.contains(&"1080p missing".to_owned()), "{found:?}");
    let torrent = checked
        .rows()
        .into_iter()
        .find(|row| row.info_hash.as_deref() == Some(held.as_str()))
        .unwrap();
    assert!(data.can_play(&torrent));
    let prepared = data
        .prepare_playback(&torrent, &meta.id, &meta.id, None, None, false)
        .await
        .unwrap();
    assert_eq!(prepared.url, "https://cdn.example.invalid/movie.mkv");
    assert!(prepared.headers.is_empty() && prepared.torrent.is_none());
}

/// Two providers of one repository, and one of another that is turned off.
fn install_plugins(data: &Data, grouped: bool) {
    let provider = |id: &str, name: &str, repository: &str, enabled: bool, code: &str| {
        serde_json::json!({
            "id": id, "repositoryUrl": repository, "name": name, "version": "1", "filename": "a.js",
            "supportedTypes": ["movie", "tv"], "enabled": enabled, "manifestEnabled": true, "code": code,
        })
    };
    let (one, two) = (
        "https://one.example.invalid/manifest.json",
        "https://two.example.invalid/manifest.json",
    );
    let state = serde_json::json!({
        "pluginsEnabled": true,
        "groupStreamsByRepository": grouped,
        "repositories": [{"manifestUrl": one, "name": "One"}, {"manifestUrl": two, "name": "Two"}],
        "scrapers": [
            provider("late", "Zeta", one, true, r#"module.exports.getStreams = async (id, type, season, episode) => {
                await new Promise((done) => setTimeout(done, 150));
                return [{ title: [id, type, season, episode].join(" "), url: "https://media.example.invalid/z.mp4", quality: "720p" }];
            };"#),
            provider("early", "alpha", one, true, r#"module.exports.getStreams = async () => [
                { name: "b", title: "", url: "https://media.example.invalid/b.mp4", headers: { Referer: " https://example.invalid/ ", Range: "bytes=0-" } },
                { name: "a", title: "", url: "https://media.example.invalid/a.mp4", size: "1 GB" },
            ];"#),
            provider("off", "Off", two, false, "module.exports.getStreams = async () => [{ title: 'off', url: 'https://media.example.invalid/off.mp4' }];"),
        ],
    });
    let key = nuvio_core::plugins::stored_plugin_state_key(1);
    data.db.set_setting(&key, &state.to_string()).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn enabled_plugin_providers_are_searched_and_grouped_like_the_profile_asks() {
    let meta = Arc::new(MetaDetails {
        id: "tmdb:603".into(),
        kind: "movie".into(),
        ..Default::default()
    });
    let grouped = data();
    install_plugins(&grouped, true);
    let mut search = grouped.search_streams(&meta, &meta.id, false).await.unwrap();
    // The repository is shown while a provider is still running, and stays loading until it ends.
    let partial = until(&mut search, |state| !state.rows().is_empty()).await;
    assert_eq!(names(&partial), [("One", 2, true, false)]);
    let complete = until(&mut search, |state| state.complete).await;
    assert_eq!(names(&complete), [("One", 3, false, false)]);
    let rows = complete.rows();
    let shown: Vec<_> = rows
        .iter()
        .map(|row| (row.source_name.as_deref().unwrap(), row.name.as_deref().unwrap()))
        .collect();
    assert_eq!(shown[..2], [("alpha", "a"), ("alpha", "b")]);
    assert_eq!(shown[2].0, "Zeta");
    assert!(shown[2].1.starts_with("603 movie"), "{}", shown[2].1);
    assert_eq!(rows[0].description.as_deref(), Some("1 GB"));
    assert_eq!(
        rows[1].request_headers(),
        [("Referer".to_owned(), "https://example.invalid/".to_owned())]
    );
    assert!(grouped.can_play(&rows[1]));

    let apart = data();
    install_plugins(&apart, false);
    let mut search = apart.search_streams(&meta, &meta.id, false).await.unwrap();
    let complete = until(&mut search, |state| state.complete).await;
    assert_eq!(
        names(&complete),
        [("Zeta", 1, false, false), ("alpha", 2, false, false)]
    );
    apart.plugin_repositories().enable(false).await.unwrap();
    let mut search = apart.search_streams(&meta, &meta.id, false).await.unwrap();
    assert!(until(&mut search, |state| state.complete).await.groups.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn results_are_shown_first_and_get_the_badges_of_the_active_pack_later() {
    let streams: Vec<_> = (0..60)
        .map(|index| {
            let quality = if index % 2 == 0 { "2160p" } else { "720p" };
            serde_json::json!({ "name": format!("{quality} {index}"), "url": format!("https://media.example.invalid/{index}.mp4") })
        })
        .collect();
    let body = serde_json::json!({ "streams": streams }).to_string();
    let (base, requests) = serve(move |_, _| (200, body.clone()));
    let data = data();
    install(&data, &base, "many", "Many");
    let pack = |name: &str| {
        serde_json::json!({ "imports": [{
            "sourceUrl": "https://badges.example.invalid/pack.json", "isActive": true,
            "filters": [{ "id": "4k", "name": name, "pattern": "2160p", "tagStyle": "label", "tagColor": "#112233" }],
        }] })
        .to_string()
    };
    data.put_preference("stream_badge_rules", Some(&pack("4K")))
        .unwrap();
    let meta = movie();
    let mut search = data.search_streams(&meta, &meta.id, false).await.unwrap();
    let badges = |state: &State| -> Vec<String> {
        state
            .rows()
            .iter()
            .map(|row| row.badges.iter().map(|badge| badge.name.as_str()).collect())
            .collect()
    };
    let settled = until(&mut search, State::settled).await;
    let found = badges(&settled);
    assert_eq!(found.len(), 60);
    assert!(
        found
            .iter()
            .enumerate()
            .all(|(index, badge)| (badge == "4K") == (index % 2 == 0)),
        "{found:?}"
    );

    // The held results keep their badges; another pack makes another search.
    let held = data.search_streams(&meta, &meta.id, false).await.unwrap();
    assert_eq!(badges(&held.borrow()), found);
    data.put_preference("stream_badge_rules", Some(&pack("UHD")))
        .unwrap();
    let mut search = data.search_streams(&meta, &meta.id, false).await.unwrap();
    let settled = until(&mut search, State::settled).await;
    assert_eq!(badges(&settled)[0], "UHD");
    assert_eq!(requests.lock().unwrap().len(), 2);
}

#[test]
fn held_searches_expire_and_give_way_to_a_new_source_setup() {
    let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
    let sessions = Sessions::default();
    let key = |title: &str, setup: &str| Key {
        kind: "movie".into(),
        title: title.into(),
        video: title.into(),
        setup: setup.into(),
    };
    let launched = std::cell::Cell::new(0);
    let start = Instant::now();
    let ask = |key: Key, after: Duration, streams: usize| {
        sessions.join(
            key,
            false,
            start + after,
            |_| true,
            |publisher| {
                launched.set(launched.get() + 1);
                publisher.send_modify(|state| {
                    state.groups = vec![Group {
                        streams: shared(vec![StreamItem::default(); streams]),
                        loading: false,
                        ..Group::loading("one", "One")
                    }];
                    state.complete = true;
                    state.completed_at = Some(start);
                });
                runtime.spawn(async {}).abort_handle()
            },
        )
    };
    let minute = Duration::from_secs(60);
    ask(key("a", "1"), Duration::ZERO, 1);
    ask(key("a", "1"), 14 * minute, 1);
    assert_eq!(launched.get(), 1);
    ask(key("a", "1"), 15 * minute, 1);
    assert_eq!(launched.get(), 2);
    // Another title is held beside it; another setup for the same title replaces it.
    ask(key("b", "1"), Duration::ZERO, 1);
    ask(key("a", "2"), Duration::ZERO, 1);
    assert_eq!(launched.get(), 4);
    assert_eq!(sessions.0.lock().unwrap().len(), 2);
    // A search that found nothing is asked again.
    ask(key("c", "1"), Duration::ZERO, 0);
    ask(key("c", "1"), Duration::ZERO, 0);
    assert_eq!(launched.get(), 6);
    for title in 0..20 {
        ask(key(&format!("t{title}"), "1"), Duration::ZERO, 1);
    }
    assert_eq!(sessions.0.lock().unwrap().len(), MAX_SESSIONS);
}
