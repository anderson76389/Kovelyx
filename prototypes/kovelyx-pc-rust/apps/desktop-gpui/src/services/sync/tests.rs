//! Every test talks to a small server on this computer, which plays the account and an addon. No
//! real account is involved.
mod audit;

use super::*;
use nuvio_core::library::LibraryItem;
use nuvio_storage::Database;
use nuvio_trackers::{WatchProgressEntry, WatchProgressState, WatchedState, watched::WatchedItem};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    sync::Mutex,
};

const PROFILE: i32 = 2;
const NOTHING: [&str; 0] = [];
const DAY: i64 = 24 * 60 * 60 * 1000;

/// A list kept row by row, with its log of changes.
#[derive(Default)]
struct List {
    rows: BTreeMap<String, Value>,
    log: Vec<Value>,
}
impl List {
    fn change(&mut self, operation: &str, key: String, row: Value) {
        let mut event = row.clone();
        event["event_id"] = json!(self.log.len() + 1);
        event["operation"] = json!(operation);
        self.log.push(event);
        match operation {
            "upsert" => self.rows.insert(key, row),
            _ => self.rows.remove(&key),
        };
    }
    fn since(&self, params: &Value) -> Value {
        let from = params["p_since_event_id"].as_u64().unwrap() as usize;
        json!(self.log[from.min(self.log.len())..])
    }
    fn all(&self) -> Value {
        json!(self.rows.values().collect::<Vec<_>>())
    }
    fn ids(&self) -> Vec<String> {
        let ids = self.rows.values().map(|row| row["content_id"].as_str().unwrap());
        ids.map(str::to_owned).collect()
    }
}

#[derive(Default)]
struct Account {
    calls: Vec<(String, Value)>,
    broken: HashSet<&'static str>,
    /// What a request answers instead, as it is and with a status that says all is well.
    odd: BTreeMap<&'static str, &'static str>,
    /// A request that is done and never answered.
    cut: HashSet<&'static str>,
    settings: Option<Value>,
    keys: Vec<Value>,
    home: Option<Value>,
    collections: Option<Value>,
    plugins: Vec<Value>,
    addons: Vec<Value>,
    calendar: Vec<Value>,
    servers: Option<Value>,
    library: List,
    progress: List,
    watched: List,
}

fn text(row: &Value, keys: &[&str]) -> String {
    let parts: Vec<_> = keys.iter().map(|key| row[*key].to_string()).collect();
    parts.join("|")
}
const TITLE: &[&str] = &["content_id", "content_type"];
const EPISODE: &[&str] = &["content_id", "season", "episode"];

impl Account {
    fn answer(&mut self, name: &str, params: &Value) -> Option<Value> {
        assert_eq!(params["p_profile_id"], PROFILE);
        self.calls.push((name.to_owned(), params.clone()));
        if self.broken.contains(name) {
            return None;
        }
        let one = |name: &str, document: &Option<Value>| match document {
            Some(document) => json!([{ name: document }]),
            None => json!([]),
        };
        let rows = |name: &str| params[name].as_array().unwrap().clone();
        let mut done = Value::Null;
        match name {
            "sync_pull_profile_settings_blob" => done = one("settings_json", &self.settings),
            "sync_push_profile_settings_blob" => self.settings = Some(params["p_settings_json"].clone()),
            "sync_pull_provider_credentials" => done = json!(self.keys),
            "sync_push_provider_credentials" => self.keys = rows("p_credentials"),
            "sync_pull_home_catalog_settings" => done = one("settings_json", &self.home),
            "sync_push_home_catalog_settings" => self.home = Some(params["p_settings_json"].clone()),
            "sync_pull_collections" => done = one("collections_json", &self.collections),
            "sync_push_collections" => self.collections = Some(params["p_collections_json"].clone()),
            "sync_push_plugins" => self.plugins = rows("p_plugins"),
            "sync_push_addons" => self.addons = rows("p_addons"),
            "sync_pull_calendar_series" => done = json!(self.calendar),
            "sync_push_calendar_series" => {
                for mut row in rows("p_series") {
                    self.calendar
                        .retain(|known| known["content_id"] != row["content_id"]);
                    row["updated_at"] = json!("2026-12-23T10:00:00Z");
                    self.calendar.push(row);
                }
            }
            "sync_pull_media_servers" => done = one("servers_json", &self.servers),
            "sync_push_media_servers" => self.servers = Some(params["p_servers"].clone()),
            "sync_get_library_delta_cursor" => done = json!(self.library.log.len()),
            "sync_pull_library" => done = self.library.all(),
            "sync_pull_library_delta" => done = self.library.since(params),
            "sync_push_library_items" => {
                for row in rows("p_items") {
                    self.library.change("upsert", text(&row, TITLE), row);
                }
            }
            "sync_delete_library_items" => {
                for row in rows("p_keys") {
                    self.library.change("delete", text(&row, TITLE), row);
                }
            }
            "sync_get_watch_progress_delta_cursor" => done = json!(self.progress.log.len()),
            "sync_pull_watch_progress" => done = self.progress.all(),
            "sync_pull_watch_progress_delta" => done = self.progress.since(params),
            "sync_push_watch_progress" => {
                for row in rows("p_entries") {
                    let key = row["progress_key"].as_str().unwrap().to_owned();
                    self.progress.change("upsert", key, row);
                }
            }
            "sync_delete_watch_progress" => {
                for key in rows("p_keys") {
                    let key = key.as_str().unwrap().to_owned();
                    let row = json!({ "progress_key": key });
                    self.progress.change("delete", key, row);
                }
            }
            "sync_get_watched_items_delta_cursor" => done = json!(self.watched.log.len()),
            "sync_pull_watched_items" => done = self.watched.all(),
            "sync_pull_watched_items_delta" => done = self.watched.since(params),
            "sync_push_watched_items" => {
                for row in rows("p_items") {
                    self.watched.change("upsert", text(&row, EPISODE), row);
                }
            }
            "sync_delete_watched_items" => {
                for row in rows("p_keys") {
                    let key = text(&row, EPISODE);
                    let Some(row) = self.watched.rows.get(&key).cloned() else {
                        // Asked again, because the first answer was lost.
                        let gone = |event: &Value| event["operation"] == "delete" && text(event, EPISODE) == key;
                        assert!(self.watched.log.iter().any(gone), "a mark the account has");
                        continue;
                    };
                    self.watched.change("delete", key, row);
                }
            }
            other => panic!("unexpected request {other}"),
        }
        Some(done)
    }
    /// `GET addons`, of the profile whose addons are used.
    fn addons_of(&mut self, query: &str) -> Option<Value> {
        self.calls.push(("addons".into(), json!(query)));
        (!self.broken.contains("addons")).then(|| json!(self.addons))
    }
    /// The requests that change the account.
    fn sent(&self) -> Vec<&str> {
        let names = self.calls.iter().map(|(name, _)| name.as_str());
        names
            .filter(|name| name.starts_with("sync_push") || name.starts_with("sync_delete"))
            .collect()
    }
}

fn serve(mut stream: TcpStream, account: &Mutex<Account>) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let path = line.split(' ').nth(1).unwrap_or_default().to_owned();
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
    let asked = path.strip_prefix("/rest/v1/rpc/");
    let asked = asked.unwrap_or_else(|| path.trim_start_matches("/rest/v1/").split('?').next().unwrap());
    let odd = account.lock().unwrap().odd.get(asked).copied();
    if let Some(body) = odd {
        account.lock().unwrap().calls.push((asked.to_owned(), Value::Null));
        return write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
    }
    let answer = match path.strip_prefix("/rest/v1/rpc/") {
        Some(name) => {
            let params = serde_json::from_slice(&body).unwrap();
            let answer = account.lock().unwrap().answer(name, &params);
            if account.lock().unwrap().cut.contains(name) {
                return Ok(());
            }
            answer
        }
        None => match path.strip_prefix("/meta/movie/") {
            Some(name) => {
                let id = name.trim_end_matches(".json");
                Some(
                    json!({"meta": {"id": id, "type": "movie", "name": format!("Title of {id}"),
                    "poster": "https://fixture.invalid/p.png", "background": "https://fixture.invalid/b.png"}}),
                )
            }
            None if path.starts_with("/rest/v1/plugins?") => Some(json!(account.lock().unwrap().plugins)),
            None if path.starts_with("/rest/v1/addons?") => account.lock().unwrap().addons_of(&path),
            None if path.ends_with("/manifest.json") => {
                let name = path.trim_start_matches('/').trim_end_matches("/manifest.json");
                let catalogs = json!([{"type": "movie", "id": "top", "name": "Top"}]);
                (name != "broken").then(|| {
                    json!({"id": name, "name": format!("Addon {name}"), "version": "1.0.0",
                        "resources": ["catalog"], "types": ["movie"], "catalogs": catalogs})
                })
            }
            None if path.starts_with("/meta/series/") => {
                let released = nuvio_trackers::calendar::iso_utc_timestamp(crate::services::now() + DAY);
                let video = json!({"id": "tt1200002:1:2", "title": "From the addon", "season": 1,
                    "episode": 2, "released": released});
                Some(
                    json!({"meta": {"id": "tt1200002", "type": "series", "name": "Asked here",
                    "videos": [video]}}),
                )
            }
            None => Some(Value::Null),
        },
    };
    let (status, body) = match answer {
        Some(value) => ("200 OK", value.to_string()),
        None => ("503 Unavailable", "{}".to_owned()),
    };
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

struct Rig {
    account: Arc<Mutex<Account>>,
    accounts: Arc<Accounts>,
    user: User,
    data: Data,
    port: u16,
}
impl Rig {
    async fn new(prepare: impl FnOnce(&mut Account)) -> Self {
        let mut account = Account::default();
        prepare(&mut account);
        let account = Arc::new(Mutex::new(account));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let served = account.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let served = served.clone();
                std::thread::spawn(move || serve(stream, &served));
            }
        });
        let (accounts, user) = Accounts::offscreen_progress_account(port).unwrap();
        let db = accounts
            .with_account_data(&user, Database::session_handle)
            .await
            .unwrap();
        Self {
            account,
            accounts: Arc::new(accounts),
            user,
            data: Data::new(Arc::new(db), PROFILE, PROFILE).unwrap(),
            port,
        }
    }
    fn session(&self) -> Session {
        let link = Link {
            accounts: self.accounts.clone(),
            user: self.user.clone(),
            data: self.data.clone(),
        };
        Session::open(link, mpsc::unbounded_channel().0, PACE).unwrap()
    }
    /// A session that has read the account once.
    async fn opened(&self) -> Session {
        let mut session = self.session();
        session.pull().await.unwrap();
        session
    }
    fn server(&self) -> std::sync::MutexGuard<'_, Account> {
        self.account.lock().unwrap()
    }
    fn set(&self, key: &str, value: &str) {
        let key = profile_setting_key(key, PROFILE);
        self.data.db.set_setting(&key, value).unwrap();
    }
    fn get(&self, key: &str) -> Option<String> {
        let key = profile_setting_key(key, PROFILE);
        self.data.db.get_setting(&key).unwrap()
    }
    fn json(&self, key: &str) -> Value {
        serde_json::from_str(&self.get(key).unwrap()).unwrap()
    }
    fn catalogs(&self, ids: &[&str]) {
        let catalogs: Vec<_> = ids
            .iter()
            .map(|id| json!({"type": "movie", "id": id, "name": id}))
            .collect();
        let manifest = json!({"id": "fixture", "name": "Fixture", "version": "1.0.0",
            "resources": ["catalog"], "types": ["movie"], "catalogs": catalogs})
        .to_string();
        let manifest =
            nuvio_addons::parse_manifest("https://fixture.invalid/manifest.json", &manifest).unwrap();
        self.install(manifest);
    }
    /// Installs an addon that the account has too.
    fn install(&self, manifest: nuvio_core::addons::AddonManifest) {
        let row =
            json!({"url": manifest.transport_url, "name": manifest.name, "enabled": true, "sort_order": 0});
        self.data.addons().install_inspected(manifest, true).unwrap();
        self.server().addons.push(row);
    }
    /// The address of an addon this server plays.
    fn addon(&self, name: &str) -> String {
        format!("http://127.0.0.1:{}/{name}/manifest.json", self.port)
    }
    fn add_here(&self, name: &str) {
        let manifest = json!({"id": name, "name": format!("Addon {name}"), "version": "1.0.0",
            "resources": ["catalog"], "types": ["movie"], "catalogs": []});
        let manifest = nuvio_addons::parse_manifest(&self.addon(name), &manifest.to_string()).unwrap();
        self.data.addons().install_inspected(manifest, true).unwrap();
    }
    /// The addons here, and whether they are on.
    fn addons_here(&self) -> Vec<(String, bool)> {
        let addons = self.data.addon_list().unwrap().into_iter();
        addons.map(|addon| (addon.manifest_url, addon.enabled)).collect()
    }
    fn addons_there(&self) -> Vec<(String, bool)> {
        let on = |row: &Value| (row["url"].as_str().unwrap().to_owned(), row["enabled"] == true);
        self.server().addons.iter().map(on).collect()
    }
    fn addon_rows(&self, rows: &[(&str, &str, bool)]) -> Vec<Value> {
        let row = |(place, (name, given, enabled)): (usize, &(&str, &str, bool))| json!({"url": self.addon(name), "name": given, "enabled": enabled, "sort_order": place});
        rows.iter().enumerate().map(row).collect()
    }
    /// An addon that knows every movie.
    fn movie_details(&self) {
        let url = format!("http://127.0.0.1:{}/manifest.json", self.port);
        let manifest = json!({"id": "details", "name": "Details", "version": "1.0.0",
            "resources": ["meta"], "types": ["movie"], "catalogs": []})
        .to_string();
        self.install(nuvio_addons::parse_manifest(&url, &manifest).unwrap());
    }
    fn play(&self, id: &str, at: i64) {
        play(&self.data, id, at);
    }
    fn playing(&self) -> Vec<String> {
        let entries = self.data.progress().unwrap().entries();
        let mut ids: Vec<_> = entries.into_iter().map(|entry| entry.parent_meta_id).collect();
        ids.sort();
        ids
    }
    fn mark(&self, change: impl Fn(&mut WatchedState)) {
        let stored = self.data.db.update_watched(PROFILE, |raw| {
            let mut state = WatchedState::decode(raw);
            change(&mut state);
            (Some(state.encode()), ())
        });
        stored.unwrap();
    }
    fn marks(&self) -> Vec<String> {
        let raw = self.data.db.watched_payload(PROFILE).unwrap();
        let items = WatchedState::decode(raw.as_deref()).items();
        let mut ids: Vec<_> = items.into_iter().map(|item| item.id).collect();
        ids.sort();
        ids
    }
}

fn watched_to(id: &str, at: i64) -> WatchProgressEntry {
    let mut row = WatchProgressEntry::new("movie", id, "movie", id, id);
    row.last_position_ms = 60_000;
    row.duration_ms = 600_000;
    row.last_updated_epoch_ms = at;
    row
}
fn play(data: &Data, id: &str, at: i64) {
    let row = watched_to(id, at);
    let stored = data.db.update_watch_progress(PROFILE, |raw| {
        let mut state = WatchProgressState::decode(raw);
        state.apply_playback(row.clone(), false);
        (Some(state.encode()), ())
    });
    stored.unwrap();
}
fn progress_row(id: &str, at: i64) -> (String, Value) {
    let key = nuvio_trackers::state::entry_to_record(&watched_to(id, at)).resolved_progress_key();
    let row = json!({"content_id": id, "content_type": "movie", "video_id": id, "season": null,
        "episode": null, "position": 60_000, "duration": 600_000, "last_watched": at, "progress_key": key});
    (key, row)
}
fn mark_row(id: &str) -> (String, Value) {
    let row = json!({"content_id": id, "content_type": "movie", "title": id, "season": null,
        "episode": null, "watched_at": 1_700_000_000_000_i64});
    (text(&row, EPISODE), row)
}
fn movie(id: &str) -> WatchedItem {
    WatchedItem::new(id, "movie", id, None, None)
}
fn collection(id: &str, title: &str) -> Value {
    json!({"id": id, "title": title, "folders": [{"id": "f", "title": "Folder"}], "later": 7})
}
fn home_row(id: &str, order: i32, enabled: bool) -> Value {
    json!({"addon_id": "fixture", "type": "movie", "catalog_id": id, "enabled": enabled, "order": order,
        "custom_title": "", "is_collection": false, "collection_id": "", "key": format!("fixture:movie:{id}")})
}
fn setting(value: impl Into<Value>, kind: &str) -> Value {
    let value: Value = value.into();
    json!({"type": kind, "value": value})
}

/// What an account that was used on other computers holds.
fn used(account: &mut Account) {
    account.settings = Some(json!({"version": 4, "features": {
        "theme_settings": {"selected_theme": setting("ROSE_GOLD", "string")},
        "player_settings": {
            "skip_intro_enabled": setting(false, "boolean"),
            "a_later_setting": setting(9, "int")
        },
        "a_later_section": {"x": 1}
    }}));
    account.keys = vec![
        json!({"provider": "tmdb", "credential_json": {"api_key": "account-key"}}),
        json!({"provider": "a-later-service", "credential_json": {"token": "kept"}}),
    ];
    account.home = Some(
        json!({"show_catalog_type": false, "hide_unreleased_content": false, "later": 3,
        "items": [home_row("two", 0, true), home_row("one", 1, false), home_row("elsewhere", 2, true)]}),
    );
    account.collections = Some(json!([collection("a", "A"), collection("b", "B")]));
    let title = json!({"content_id": "tt1", "content_type": "movie", "name": "Saved",
        "poster_shape": "POSTER", "genres": [], "added_at": 5});
    account.library.change("upsert", text(&title, TITLE), title);
    for id in ["p1", "p2"] {
        let (key, row) = progress_row(id, 1_700_000_000_000);
        account.progress.change("upsert", key, row);
        let (key, row) = mark_row(id);
        account.watched.change("upsert", key, row);
    }
}

#[tokio::test]
async fn a_new_computer_receives_the_account_and_sends_nothing() {
    let rig = Rig::new(used).await;
    rig.catalogs(&["one", "two"]);
    let mut session = rig.opened().await;
    assert!(session.ready());
    assert_eq!(rig.get("theme.key").as_deref(), Some("ROSE_GOLD"));
    assert_eq!(rig.get("skip_intro_enabled").as_deref(), Some("false"));
    assert_eq!(rig.get("tmdb_api_key").as_deref(), Some("account-key"));
    assert_eq!(rig.data.library().unwrap()[0].id, "tt1");
    assert_eq!(rig.playing(), ["p1", "p2"]);
    assert_eq!(rig.marks(), ["p1", "p2"]);
    assert_eq!(rig.data.collections().unwrap().len(), 2);
    assert_eq!(rig.json("collections_json")[0]["later"], 7);
    let home = rig.data.native_home_settings().unwrap();
    assert!(!home.show_catalog_type);
    let rows: Vec<_> = home
        .items
        .iter()
        .map(|row| (row.key.as_str(), row.enabled))
        .collect();
    let wanted = [
        ("fixture:movie:two", true),
        ("fixture:movie:one", false),
        ("fixture:movie:elsewhere", true),
    ];
    assert_eq!(rows, wanted);
    // Neither looking for changes nor reading the account again writes to it.
    session.send().await.unwrap();
    session.activity().await.unwrap();
    assert_eq!(rig.server().sent(), NOTHING);
}

#[tokio::test]
async fn media_servers_of_two_computers_come_together_and_leave_together() {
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
    let rig = Rig::new(|account| {
        let there = server("there").to_synced("their-token");
        account.servers = Some(serde_json::to_value([there]).unwrap());
    })
    .await;
    rig.data.seed_servers(&[server("here")], "our-token");
    rig.data.tracking().servers_changed();
    let mut session = rig.session();
    session.pull().await.unwrap();
    let names = |servers: &Value| -> Vec<(String, String)> {
        let of = |server: &Value, key: &str| server[key].as_str().unwrap().to_owned();
        let servers = servers.as_array().unwrap().iter();
        let mut names: Vec<_> = servers.map(|one| (of(one, "name"), of(one, "token"))).collect();
        names.sort();
        names
    };
    let both = [("here", "our-token"), ("there", "their-token")].map(|(a, b)| (a.to_owned(), b.to_owned()));
    assert_eq!(names(rig.server().servers.as_ref().unwrap()), both);
    assert!(session.servers.changed, "the screens read them again");
    let shown = rig.data.media_servers().await.unwrap().connections;
    assert_eq!(shown.len(), 2);
    assert_eq!(rig.server().sent(), ["sync_push_media_servers"]);
    // Nothing changed, so nothing is sent.
    session.send().await.unwrap();
    assert_eq!(rig.server().sent().len(), 1);
    // One that is removed here leaves the account, and the other one stays.
    let gone = shown.iter().find(|one| one.name == "here").unwrap().id.clone();
    rig.data.remove_media_server(&gone).await.unwrap();
    session.send().await.unwrap();
    assert_eq!(names(rig.server().servers.as_ref().unwrap()), both[1..]);
    rig.data.tracking().servers_changed();
}

#[tokio::test]
async fn only_added_and_removed_plugin_repositories_go_over_the_newest_list() {
    let rig = Rig::new(|_| {}).await;
    let address = |name: &str| format!("http://127.0.0.1:{}/{name}/manifest.json", rig.port);
    let row = |name: &str| json!({"url": address(name), "name": name, "enabled": true, "sort_order": 0});
    let here = |names: &[&str]| {
        let all: Vec<_> = names
            .iter()
            .map(|name| json!({"manifestUrl": address(name), "name": name, "lastUpdated": i64::MAX}))
            .collect();
        let key = nuvio_core::plugins::stored_plugin_state_key(PROFILE);
        let state = json!({ "repositories": all });
        rig.data.db.set_setting(&key, &state.to_string()).unwrap();
    };
    let list = |rows: &[Value]| -> Vec<String> {
        rows.iter()
            .map(|row| row["name"].as_str().unwrap().to_owned())
            .collect()
    };
    let stored = || {
        let key = nuvio_core::plugins::stored_plugin_state_key(PROFILE);
        let state: Value = serde_json::from_str(&rig.data.db.get_setting(&key).unwrap().unwrap()).unwrap();
        state["repositories"].as_array().unwrap().len()
    };
    rig.server().plugins = vec![row("one"), row("two")];
    let mut session = rig.opened().await;
    assert_eq!(stored(), 2);
    session.send().await.unwrap();
    assert_eq!(rig.server().sent(), NOTHING);
    // Another computer adds one while this one removes one and adds one.
    rig.server().plugins.push(row("three"));
    here(&["two", "four"]);
    session.send().await.unwrap();
    assert_eq!(list(&rig.server().plugins), ["two", "three", "four"]);
    assert_eq!(rig.server().sent(), ["sync_push_plugins"]);
    session.send().await.unwrap();
    assert_eq!(rig.server().sent().len(), 1);
    // A list that cannot be read is no list without repositories: the account's takes its place.
    let key = nuvio_core::plugins::stored_plugin_state_key(PROFILE);
    for mut session in [session, rig.session()] {
        rig.data.db.set_setting(&key, "{\"repositories\": [").unwrap();
        session.send().await.unwrap();
        session.pull().await.unwrap();
        assert_eq!(stored(), 3);
        assert_eq!(list(&rig.server().plugins), ["two", "three", "four"]);
        assert_eq!(rig.server().sent().len(), 1);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_computer_gets_the_addons_and_reads_their_manifests() {
    use crate::services::tracking::Event;
    let rig = Rig::new(|_| {}).await;
    let given = [("one", "Mine", true), ("broken", "", true), ("off", "", false)];
    let mut rows = rig.addon_rows(&given);
    // An address without its last part, and the same addon twice.
    rows[0]["url"] = json!(rig.addon("one").trim_end_matches("/manifest.json"));
    rows.push(rows[0].clone());
    rig.server().addons = rows.clone();
    let mut told = rig.data.tracking_events();
    let mut session = rig.session();
    let (events, mut brought) = mpsc::unbounded_channel();
    session.events = events;
    session.pull().await.unwrap();
    let mut pulled = Pulled::default();
    while let Ok(more) = brought.try_recv() {
        pulled = pulled.and(more);
    }
    assert!(pulled.addons);
    let here = |name: &str, on| (rig.addon(name), on);
    let wanted = [here("one", true), here("broken", true), here("off", false)];
    assert_eq!(rig.addons_here(), wanted);
    // Each one that answers is told to the screens. The one that is off is not asked.
    let addons = Pulled {
        addons: true,
        ..Pulled::default()
    };
    // Other news may come first, such as that of the one that does not answer.
    let news = async { while told.recv().await.unwrap() != Event::Changed(addons) {} };
    tokio::time::timeout(Duration::from_secs(5), news).await.unwrap();
    let list = rig.data.addon_list().unwrap();
    assert_eq!(list[0].display_title(), "Mine");
    assert_eq!(list[0].manifest.as_ref().unwrap().name, "Addon one");
    assert!(list[1].manifest.is_none() && list[2].manifest.is_none());
    assert_eq!(rig.data.catalogs().unwrap().len(), 1);
    session.send().await.unwrap();
    assert_eq!(rig.server().sent(), NOTHING);
    assert_eq!(rig.server().addons, rows);
}

#[tokio::test]
async fn addons_changed_on_two_computers_keep_both_changes() {
    let rig = Rig::new(|_| {}).await;
    let rows = rig.addon_rows(&[("a", "Addon a", true), ("b", "Named", true), ("c", "", true)]);
    rig.server().addons = rows;
    let mut session = rig.opened().await;
    rig.server().addons = rig.addon_rows(&[
        ("c", "", true),
        ("b", "Named", true),
        ("theirs", "", true),
        ("a", "Addon a", true),
    ]);
    rig.data.addons().set_enabled(&rig.addon("b"), false).unwrap();
    rig.data.addons().remove(&rig.addon("a")).unwrap();
    rig.add_here("mine");
    session.send().await.unwrap();
    assert_eq!(rig.server().sent(), ["sync_push_addons"]);
    let on = |name: &str, on| (rig.addon(name), on);
    let both = [
        on("c", true),
        on("b", false),
        on("theirs", true),
        on("mine", true),
    ];
    assert_eq!(rig.addons_here(), both);
    assert_eq!(rig.addons_there(), both);
    let named: Vec<_> = rig
        .server()
        .addons
        .iter()
        .map(|row| row["name"].clone())
        .collect();
    assert_eq!(named[1], "Named");
    assert_eq!(named[3], "Addon mine");
    // Nothing is left to send, and a new order is.
    session.send().await.unwrap();
    assert_eq!(rig.server().sent().len(), 1);
    let order = ["mine", "c", "b", "theirs"].map(|name| rig.addon(name));
    rig.data.addons().reorder(&order).unwrap();
    session.send().await.unwrap();
    let there: Vec<_> = rig
        .addons_there()
        .into_iter()
        .map(|(address, _)| address)
        .collect();
    assert_eq!(there, order);
    assert_eq!(rig.server().addons[3]["sort_order"], 3);
}

#[tokio::test]
async fn addons_the_account_could_not_be_told_of_are_sent_later() {
    let rig = Rig::new(|_| {}).await;
    // Before anything was exchanged, for an account that has none.
    rig.add_here("first");
    let mut session = rig.opened().await;
    let first = (rig.addon("first"), true);
    assert_eq!(rig.addons_there(), [first.clone()]);
    // The app is closed before the account can be reached.
    rig.server().broken.insert("sync_push_addons");
    rig.add_here("second");
    assert!(session.send().await.is_err());
    assert_eq!(rig.addons_there(), [first.clone()]);
    drop(session);
    rig.server().broken.clear();
    rig.opened().await;
    let both = [first, (rig.addon("second"), true)];
    assert_eq!(rig.addons_there(), both);
    assert_eq!(rig.addons_here(), both);
    // What was removed on another device since then goes here too.
    rig.server().addons.clear();
    rig.opened().await;
    assert!(rig.addons_here().is_empty());
    assert!(rig.addons_there().is_empty());
}

#[tokio::test]
async fn addons_stay_when_the_account_cannot_be_read() {
    let rig = Rig::new(|_| {}).await;
    rig.server().addons = rig.addon_rows(&[("a", "", true)]);
    rig.opened().await;
    rig.server().broken.insert("addons");
    let mut session = rig.session();
    assert!(session.pull().await.is_err());
    rig.data.addons().remove(&rig.addon("a")).unwrap();
    session.send().await.unwrap();
    assert_eq!(rig.server().sent(), NOTHING);
    assert_eq!(rig.addons_there().len(), 1);
}

#[tokio::test]
async fn a_profile_on_the_addons_of_the_first_one_reads_them_and_sends_none() {
    let mut rig = Rig::new(|_| {}).await;
    rig.data = Data::new(rig.data.db.clone(), PROFILE, 1).unwrap();
    rig.server().addons = rig.addon_rows(&[("a", "", true)]);
    let mut session = rig.opened().await;
    let asked = rig
        .server()
        .calls
        .iter()
        .find(|(name, _)| name == "addons")
        .cloned();
    assert!(asked.unwrap().1.as_str().unwrap().contains("profile_id=eq.1&"));
    assert_eq!(rig.addons_here(), [(rig.addon("a"), true)]);
    assert!(rig.data.db.load_addons(PROFILE).unwrap().is_empty());
    rig.data.addons().set_enabled(&rig.addon("a"), false).unwrap();
    session.send().await.unwrap();
    assert_eq!(rig.server().sent(), NOTHING);
}

#[tokio::test]
async fn switching_between_inherited_and_own_addons_keeps_the_two_lists_separate() {
    let mut rig = Rig::new(|_| {}).await;
    let db = rig.data.db.clone();
    let own = rig.addon_rows(&[("separate", "Separate source", false)]);
    let primary = rig.addon_rows(&[("alpha", "Alpha", true), ("beta", "Beta", false)]);

    for (owner, rows) in [(PROFILE, &own), (1, &primary), (PROFILE, &own)] {
        rig.server().calls.clear();
        rig.data = Data::new(db.clone(), PROFILE, owner).unwrap();
        rig.server().addons = rows.clone();
        let mut session = rig.opened().await;
        let list = rig.data.addon_list().unwrap();
        assert_eq!(list.len(), rows.len());
        for (addon, row) in list.iter().zip(rows) {
            assert_eq!(addon.display_title(), row["name"].as_str().unwrap());
            assert_eq!(addon.enabled, row["enabled"].as_bool().unwrap());
        }
        session.send().await.unwrap();
        assert_eq!(rig.server().sent(), NOTHING);
        let local = db.load_addons(PROFILE).unwrap();
        assert_eq!(local.len(), 1);
        assert_eq!(local[0].manifest_url, rig.addon("separate"));

        let server = rig.server();
        let mut reads = server.calls.iter().filter(|(name, _)| name == "addons");
        let path = reads.next().unwrap().1.as_str().unwrap();
        assert!(path.contains(&format!("profile_id=eq.{owner}&")));
        assert!(reads.next().is_none());
    }
}

/// The schedules are the release's own code. It gets the account only while the sync runs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_calendar_takes_the_dates_of_the_account_and_sends_the_new_ones() {
    let now = crate::services::now();
    let airs = nuvio_trackers::calendar::iso_utc_timestamp(now + 2 * DAY);
    let known = json!({"content_id": "tt1200001", "content_type": "series", "name": "Known there",
        "episodes": [{"video_id": "tt1200001:1:1", "season": 1, "episode": 1, "title": "From the account",
            "released": airs}],
        "fetched_at": now + 60_000, "next_refresh_at": now + DAY, "updated_at": "2026-12-22T10:00:00Z"});
    let rig = Rig::new(|account| account.calendar = vec![known]).await;
    let url = format!("http://127.0.0.1:{}/manifest.json", rig.port);
    let manifest = json!({"id": "series", "name": "Series", "version": "1.0.0", "resources": ["meta"],
        "types": ["series"]});
    rig.install(nuvio_addons::parse_manifest(&url, &manifest.to_string()).unwrap());
    for id in ["tt1200001", "tt1200002"] {
        let series = LibraryItem {
            id: id.into(),
            kind: "series".into(),
            name: id.into(),
            ..Default::default()
        };
        rig.data.db.upsert_library_item(PROFILE, &series).unwrap();
    }
    let titles = || {
        // Another test may open a profile meanwhile, and the process keeps one calendar.
        rig.data.tracking().refresh_schedule(None);
        let days = rig.data.native_calendar().unwrap().state.days;
        let entries = days.into_iter().flat_map(|day| day.entries);
        let mut titles: Vec<_> = entries.filter_map(|entry| entry.episode.title).collect();
        titles.sort();
        titles
    };
    // Without the sync the account is left alone.
    until("reading the dates", || {
        titles().contains(&"From the addon".to_owned())
    })
    .await;
    assert!(rig.server().calls.is_empty());
    let shared = rig.data.tracking().share_calendar(rig.accounts.clone());
    until("reading the dates of the account", || {
        titles() == ["From the account", "From the addon"]
    })
    .await;
    until("sending the dates that were read here", || {
        rig.server()
            .calendar
            .iter()
            .any(|row| row["content_id"] == "tt1200002")
    })
    .await;
    let sent = |name: &str| {
        let calls = &rig.server().calls;
        let sent: Vec<_> = calls.iter().filter(|(call, _)| call == name).cloned().collect();
        sent
    };
    // Of a series that another device read later, only its dates are used.
    let pushed = sent("sync_push_calendar_series");
    assert!(
        pushed
            .iter()
            .all(|(_, params)| params["p_series"].as_array().unwrap().len() == 1)
    );
    drop(shared);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let before = rig.server().calls.len();
    rig.data.tracking().refresh_schedule(None);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(rig.server().calls.len(), before);
}

#[tokio::test]
async fn a_changed_setting_goes_over_the_newest_copy_and_nothing_else_does() {
    let rig = Rig::new(used).await;
    let mut session = rig.opened().await;
    let skip_intro = |value: bool| {
        let mut server = rig.server();
        let features = &mut server.settings.as_mut().unwrap()["features"];
        features["player_settings"]["skip_intro_enabled"] = setting(value, "boolean");
    };
    skip_intro(true);
    rig.set("theme.key", "OCEAN");
    // The first try does not arrive. What was read with it is not taken for a change made here.
    rig.server().broken.insert("sync_push_profile_settings_blob");
    assert!(session.settings.send(&session.link).await.is_err());
    assert_eq!(rig.get("skip_intro_enabled").as_deref(), Some("true"));
    rig.server().broken.clear();
    skip_intro(false);
    session.settings.send(&session.link).await.unwrap();
    assert_eq!(rig.get("skip_intro_enabled").as_deref(), Some("false"));
    let document = rig.server().settings.clone().unwrap();
    let features = &document["features"];
    assert_eq!(features["theme_settings"]["selected_theme"]["value"], "OCEAN");
    assert_eq!(features["player_settings"]["skip_intro_enabled"]["value"], false);
    assert_eq!(features["player_settings"]["a_later_setting"]["value"], 9);
    assert_eq!(features["a_later_section"], json!({"x": 1}));
    assert!(!document.to_string().contains("account-key"));
    let calls = rig.server().calls.len();
    session.settings.send(&session.link).await.unwrap();
    assert_eq!(rig.server().calls.len(), calls, "nothing is left to send");
}

#[tokio::test]
async fn a_setting_changed_while_the_profile_opens_is_kept() {
    let rig = Rig::new(used).await;
    let mut session = rig.session();
    rig.set("theme.key", "OCEAN");
    session.pull().await.unwrap();
    assert_eq!(rig.get("theme.key").as_deref(), Some("OCEAN"));
    assert_eq!(rig.get("skip_intro_enabled").as_deref(), Some("false"));
    assert_eq!(rig.server().sent(), ["sync_push_profile_settings_blob"]);
}

#[tokio::test]
async fn an_unreadable_settings_answer_changes_nothing() {
    let rig = Rig::new(|account| account.settings = Some(json!({"version": 4}))).await;
    rig.set("theme.key", "OCEAN");
    let mut session = rig.session();
    assert!(session.pull().await.is_err());
    assert!(!session.settings.ready && session.library.ready && session.home.ready);
    rig.set("theme.key", "ROSE_GOLD");
    session.send().await.unwrap();
    assert_eq!(rig.get("theme.key").as_deref(), Some("ROSE_GOLD"));
    assert_eq!(rig.server().sent(), NOTHING);
}

#[tokio::test]
async fn only_a_key_changed_here_is_sent_and_other_services_stay() {
    let rig = Rig::new(used).await;
    let mut session = rig.opened().await;
    rig.server().keys[0] = json!({"provider": "tmdb", "credential_json": {"api_key": "newer"}});
    rig.set("mdblist_api_key", "typed-here");
    session.credentials.send(&session.link).await.unwrap();
    assert_eq!(rig.get("tmdb_api_key").as_deref(), Some("newer"));
    let rows = rig.server().keys.clone();
    let field = |provider: &str| {
        let row = rows.iter().find(|row| row["provider"] == provider).unwrap();
        row["credential_json"].clone()
    };
    assert_eq!(rows.len(), 3);
    assert_eq!(field("tmdb")["api_key"], "newer");
    assert_eq!(field("mdblist")["api_key"], "typed-here");
    assert_eq!(field("a-later-service")["token"], "kept");
    // One row that cannot be read keeps every key.
    for row in &mut rig.server().keys {
        if row["provider"] == "tmdb" {
            row["credential_json"]["api_key"] = Value::Null;
        }
    }
    rig.set("mdblist_api_key", "again");
    assert!(session.credentials.send(&session.link).await.is_err());
    assert_eq!(rig.get("tmdb_api_key").as_deref(), Some("newer"));
    assert_eq!(rig.server().sent().len(), 1);
}

#[tokio::test]
async fn progress_goes_both_ways_and_a_removed_title_does_not_return() {
    let rig = Rig::new(used).await;
    rig.play("offline", 1_800_000_000_000);
    rig.play("p1", 1_600_000_000_000);
    let mut session = rig.opened().await;
    // The newer row of each title wins, so only the one the account does not have is sent.
    assert_eq!(rig.playing(), ["offline", "p1", "p2"]);
    let mut entries = Vec::new();
    for (name, body) in &rig.server().calls {
        if name == "sync_push_watch_progress" {
            entries.extend(body["p_entries"].as_array().unwrap().clone());
        }
    }
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["content_id"], "offline");
    assert!(rig.data.progress().unwrap().dirty_keys().is_empty());

    let (key, row) = progress_row("other-device", 1_900_000_000_000);
    rig.server().progress.change("upsert", key, row);
    let removed = rig.data.db.update_watch_progress(PROFILE, |raw| {
        let mut state = WatchProgressState::decode(raw);
        let removed = state.remove_progress("p2", None, None).len();
        (Some(state.encode()), removed)
    });
    assert_eq!(removed.unwrap(), 1);
    // The removal cannot be sent yet, and reading the account does not bring the title back.
    rig.server().broken.insert("sync_delete_watch_progress");
    assert!(session.progress.send(&session.link).await.is_err());
    session.progress.snapshot(&session.link).await.unwrap();
    assert_eq!(rig.playing(), ["offline", "other-device", "p1"]);
    rig.server().broken.clear();
    session.progress.sync(&session.link).await.unwrap();
    assert_eq!(rig.playing(), ["offline", "other-device", "p1"]);
    let mut there = rig.server().progress.ids();
    there.sort();
    assert_eq!(there, ["offline", "other-device", "p1"]);
}

#[tokio::test]
async fn lost_local_rows_are_read_again_and_never_deleted_from_the_account() {
    let rig = Rig::new(used).await;
    let mut session = rig.opened().await;
    let db = &rig.data.db;
    db.update_watch_progress(PROFILE, |_| (Some("{}".to_owned()), ()))
        .unwrap();
    db.update_watched(PROFILE, |_| (Some("{}".to_owned()), ()))
        .unwrap();
    rig.play("p3", 1_800_000_000_000);
    session.send().await.unwrap();
    assert_eq!(rig.playing(), ["p1", "p2", "p3"]);
    assert_eq!(rig.marks(), ["p1", "p2"]);
    assert_eq!(rig.server().sent(), ["sync_push_watch_progress"]);
}

#[tokio::test]
async fn watched_marks_go_both_ways() {
    let rig = Rig::new(used).await;
    let mut session = rig.opened().await;
    rig.mark(|state| {
        state.mark(&[movie("mine")], 1_800_000_000_000);
        state.unmark(&[movie("p1")]);
    });
    let (key, row) = mark_row("other-device");
    rig.server().watched.change("upsert", key, row);
    session.watched.sync(&session.link).await.unwrap();
    assert_eq!(rig.marks(), ["mine", "other-device", "p2"]);
    assert_eq!(rig.server().watched.ids(), ["mine", "other-device", "p2"]);
}

#[tokio::test]
async fn progress_kept_in_a_tracking_service_is_not_replaced_by_the_account() {
    let rig = Rig::new(used).await;
    rig.server().settings.as_mut().unwrap()["features"]["trakt_settings_payload"] =
        json!(r#"{"watchProgressSource":"TRAKT"}"#);
    rig.set(
        "trakt_auth_state",
        r#"{"accessToken":"fixture","refreshToken":"fixture"}"#,
    );
    rig.play("here", 1_800_000_000_000);
    let mut session = rig.opened().await;
    assert_eq!(rig.playing(), ["here"]);
    assert_eq!(rig.marks(), NOTHING);
    rig.mark(|state| {
        state.mark(&[movie("here")], 1_800_000_000_000);
    });
    session.send().await.unwrap();
    assert_eq!(rig.server().sent(), ["sync_push_watch_progress"]);
}

#[tokio::test]
async fn the_library_sends_what_is_pending() {
    let rig = Rig::new(used).await;
    let mut session = rig.opened().await;
    let title = LibraryItem {
        id: "tt2".into(),
        kind: "movie".into(),
        name: "Here".into(),
        ..LibraryItem::default()
    };
    rig.data.db.upsert_library_item(PROFILE, &title).unwrap();
    rig.data.db.remove_library_item(PROFILE, "movie", "tt1").unwrap();
    session.send().await.unwrap();
    assert_eq!(rig.server().library.ids(), ["tt2"]);
    assert_eq!(rig.data.library().unwrap().len(), 1);
}

#[tokio::test]
async fn a_home_layout_edit_is_sent_and_what_stays_here_is_not() {
    use crate::services::{catalog_settings::Edit, settings::HomeSetting};
    let rig = Rig::new(used).await;
    rig.catalogs(&["one", "two", "three"]);
    let mut session = rig.opened().await;
    // Featured titles are a choice of this computer.
    rig.data.set_native_home(HomeSetting::HeroEnabled(false)).unwrap();
    session.send().await.unwrap();
    assert_eq!(rig.server().sent(), NOTHING);
    let before = rig.data.native_catalog_settings().unwrap();
    let hide = Edit::Enabled("fixture:movie:two".into(), false);
    rig.data.edit_native_catalog_settings(&before, hide).unwrap();
    session.send().await.unwrap();
    assert_eq!(rig.server().sent(), ["sync_push_home_catalog_settings"]);
    let home = rig.server().home.clone().unwrap();
    assert_eq!(home["later"], 3);
    assert_eq!(home["show_catalog_type"], false);
    let shown = |key: &str| {
        let rows = home["items"].as_array().unwrap();
        rows.iter().find(|row| row["key"] == key).unwrap()["enabled"].clone()
    };
    assert_eq!(shown("fixture:movie:two"), false);
    assert_eq!(shown("fixture:movie:one"), false);
    assert_eq!(
        shown("fixture:movie:elsewhere"),
        true,
        "a catalog of another computer stays"
    );
}

#[tokio::test]
async fn rows_of_media_servers_stay_on_this_computer() {
    use crate::services::catalog_settings::Edit;
    let _turn = crate::services::media_servers::tests::TURN.lock().await;
    let rig = Rig::new(used).await;
    rig.server().collections = None;
    rig.catalogs(&["one", "two"]);
    let server = json!({"id": "c1", "providerId": "jellyfin", "name": "Home", "address": "http://192.168.1.2:8096",
        "remoteServerId": "s", "remoteUserId": "u", "userName": "u", "credentialRef": "k1",
        "libraries": [{"id": "l1", "name": "Films", "kind": "movie", "selected": true}]});
    let server = serde_json::from_value(server).unwrap();
    rig.data.seed_servers(&[server], "secret");
    rig.data.tracking().servers_changed();
    let mut session = rig.opened().await;
    // The server itself goes to the account, and its rows do not.
    assert_eq!(rig.server().sent(), ["sync_push_media_servers"]);
    rig.server().calls.clear();
    let edit = |change: Edit| {
        let before = rig.data.native_catalog_settings().unwrap();
        rig.data.edit_native_catalog_settings(&before, change).unwrap();
    };
    edit(Edit::Title("server:c1:l1".into(), "Films here".into()));
    edit(Edit::Step {
        source: "server:c1:l1".into(),
        earlier: true,
    });
    session.send().await.unwrap();
    assert_eq!(rig.server().sent(), NOTHING);
    edit(Edit::Enabled("fixture:movie:two".into(), false));
    session.send().await.unwrap();
    assert_eq!(rig.server().sent(), ["sync_push_home_catalog_settings"]);
    assert!(!rig.server().home.clone().unwrap().to_string().contains("server:"));
    // Reading the account again keeps their names and places.
    let before = rig.data.native_home_settings().unwrap();
    rig.opened().await;
    let after = rig.data.native_home_settings().unwrap();
    let library = |layout: &nuvio_core::home_catalog::HomeCatalogSettings| {
        // A catalog this computer does not offer has no place here.
        let offered = |key: &str| key != "fixture:movie:elsewhere";
        let mut rows: Vec<_> = layout.items.iter().filter(|row| offered(&row.key)).collect();
        rows.sort_by_key(|row| row.order);
        let keys: Vec<_> = rows.iter().map(|row| row.key.clone()).collect();
        let row = rows.into_iter().find(|row| row.key == "server:c1:l1").unwrap();
        (keys, row.custom_title.clone())
    };
    assert_eq!(library(&before).1, "Films here");
    assert_eq!(library(&before), library(&after));
}

#[tokio::test]
async fn an_account_without_a_home_layout_gets_one_only_from_a_real_edit() {
    use crate::services::{catalog_settings::Edit, settings::HomeSetting};
    let rig = Rig::new(|_| {}).await;
    rig.catalogs(&["one", "two", "three"]);
    let mut session = rig.opened().await;
    let hero = HomeSetting::HeroSource("fixture:movie:two".into(), false);
    rig.data.set_native_home(hero).unwrap();
    assert!(!rig.data.native_home_settings().unwrap().items.is_empty());
    session.send().await.unwrap();
    assert_eq!(rig.server().sent(), NOTHING);
    let before = rig.data.native_catalog_settings().unwrap();
    let earlier = Edit::Step {
        source: "fixture:movie:three".into(),
        earlier: true,
    };
    rig.data.edit_native_catalog_settings(&before, earlier).unwrap();
    session.send().await.unwrap();
    let home = rig.server().home.clone().unwrap();
    let mut rows = home["items"].as_array().unwrap().clone();
    rows.sort_by_key(|row| row["order"].as_i64());
    let order: Vec<_> = rows
        .iter()
        .map(|row| row["catalog_id"].as_str().unwrap())
        .collect();
    assert_eq!(order, ["one", "three", "two"]);
}

#[tokio::test]
async fn a_home_layout_changed_on_two_computers_keeps_both_changes() {
    use crate::services::catalog_settings::Edit;
    let rig = Rig::new(used).await;
    rig.server().collections = None;
    rig.catalogs(&["one", "two"]);
    let mut session = rig.opened().await;
    rig.server().home = Some(
        json!({"show_catalog_type": true, "hide_unreleased_content": false,
        "items": [home_row("elsewhere", 0, false), home_row("two", 1, true), home_row("one", 2, false)]}),
    );
    let before = rig.data.native_catalog_settings().unwrap();
    let rename = Edit::Title("fixture:movie:two".into(), "Mine".into());
    rig.data.edit_native_catalog_settings(&before, rename).unwrap();
    session.send().await.unwrap();
    let wanted = [
        ("fixture:movie:elsewhere", false, ""),
        ("fixture:movie:two", true, "Mine"),
        ("fixture:movie:one", false, ""),
    ];
    let here = rig.data.native_home_settings().unwrap();
    assert!(here.show_catalog_type);
    let here: Vec<_> = here
        .items
        .iter()
        .map(|row| (row.key.as_str(), row.enabled, row.custom_title.as_str()))
        .collect();
    assert_eq!(here, wanted);
    let there = rig.server().home.clone().unwrap();
    let there: Vec<_> = there["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            (
                row["key"].as_str().unwrap(),
                row["enabled"].as_bool().unwrap(),
                row["custom_title"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(there, wanted);
}

#[test]
fn rows_moved_here_keep_the_place_of_rows_only_the_account_has() {
    let keys = |text: &str| text.chars().map(String::from).collect::<Vec<_>>();
    let ordered = |ours: &str, theirs: &str| documents::arranged(&keys(ours), &keys(theirs)).concat();
    assert_eq!(ordered("cab", "abc"), "cab");
    assert_eq!(ordered("cab", "axbc"), "caxb");
    assert_eq!(ordered("ba", "xab"), "xba");
    assert_eq!(ordered("bad", "ab"), "ba");
}

#[tokio::test]
async fn collections_changed_on_two_computers_keep_both_changes() {
    let rig = Rig::new(used).await;
    let mut session = rig.opened().await;
    let theirs = json!([collection("a", "A"), collection("b", "B2"), collection("d", "D")]);
    rig.server().collections = Some(theirs);
    let mine = json!([collection("c", "C"), collection("a", "A1"), collection("b", "B")]);
    rig.set("collections_json", &mine.to_string());
    session.send().await.unwrap();
    let wanted = json!([
        collection("a", "A1"),
        collection("b", "B2"),
        collection("d", "D"),
        collection("c", "C")
    ]);
    assert_eq!(rig.server().collections.clone().unwrap(), wanted);
    assert_eq!(rig.json("collections_json"), wanted);
    // Removing the last ones is an edit too.
    rig.set("collections_json", "[]");
    session.send().await.unwrap();
    assert_eq!(rig.server().collections.clone().unwrap(), json!([]));
}

#[tokio::test]
async fn collections_made_before_the_first_exchange_are_not_lost() {
    let rig = Rig::new(|account| account.collections = Some(json!([]))).await;
    rig.set("collections_json", &json!([collection("a", "A")]).to_string());
    let mut session = rig.opened().await;
    assert_eq!(rig.data.collections().unwrap().len(), 1);
    assert_eq!(rig.server().sent(), NOTHING);
    let both = json!([collection("a", "A"), collection("b", "B")]);
    rig.set("collections_json", &both.to_string());
    session.send().await.unwrap();
    assert_eq!(rig.server().collections.clone().unwrap(), both);
}

#[tokio::test]
async fn collections_changed_while_closed_are_sent_if_the_account_did_not_change() {
    let rig = Rig::new(used).await;
    rig.opened().await;
    let mine = json!([collection("a", "Mine")]);
    rig.set("collections_json", &mine.to_string());
    rig.opened().await;
    assert_eq!(rig.server().collections.clone().unwrap(), mine);
    // This time another computer changed them after that.
    rig.set("collections_json", &json!([collection("a", "Old")]).to_string());
    let theirs = json!([collection("z", "Z")]);
    rig.server().collections = Some(theirs.clone());
    rig.opened().await;
    assert_eq!(rig.json("collections_json"), theirs);
    assert_eq!(rig.server().collections.clone().unwrap(), theirs);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_addon_that_arrives_later_names_the_titles_in_progress() {
    let rig = Rig::new(used).await;
    let mut session = rig.opened().await;
    session.report();
    // Home asks for its rows, and nothing can name them.
    rig.data.continue_watching(false).unwrap();
    tokio::time::sleep(Duration::from_millis(2_600)).await;
    rig.movie_details();
    session.waited = MAX_WAIT;
    session.local_changes().await.unwrap();
    until("naming the titles", || {
        let entries = rig.data.progress().unwrap().entries();
        entries.iter().all(|row| row.title.starts_with("Title of "))
    })
    .await;
}

#[tokio::test]
async fn a_deleted_profile_sends_nothing() {
    let rig = Rig::new(used).await;
    let mut session = rig.opened().await;
    rig.data.db.delete_profile_data(PROFILE).unwrap();
    assert_eq!(session.send().await, Err(Halt::Gone));
    assert_eq!(session.activity().await, Err(Halt::Gone));
    assert_eq!(rig.server().sent(), NOTHING);
}

const FAST: Pace = Pace {
    tick: Duration::from_millis(10),
    foreground: (Duration::from_millis(10), Duration::ZERO),
    periodic: Duration::from_secs(600),
};

async fn until(what: &str, mut ready: impl FnMut() -> bool) {
    for _ in 0..500 {
        if ready() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("{what} did not happen");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_running_sync_needs_no_button_and_ends_with_the_session() {
    let rig = Rig::new(used).await;
    let (sync, work, mut events) = Sync::paced(rig.accounts.clone(), rig.data.clone(), FAST);
    let work = tokio::spawn(work);
    let mut pulled = events.recv().await.unwrap();
    assert!(pulled.settings);
    while !pulled.progress {
        pulled = events.recv().await.unwrap();
    }
    assert!(pulled.library && pulled.watched && pulled.home && pulled.collections);
    // The account keeps no titles with the progress, and no addon was there to name them.
    rig.movie_details();
    until("naming the titles in progress", || {
        let entries = rig.data.progress().unwrap().entries();
        let named = |row: &WatchProgressEntry| row.title == format!("Title of {}", row.parent_meta_id);
        entries.iter().all(|row| named(row) && row.poster.is_some())
    })
    .await;
    assert_eq!(rig.server().sent(), NOTHING);
    // A change made here is found and sent.
    rig.set("theme.key", "OCEAN");
    until("sending the setting", || {
        rig.server().sent() == ["sync_push_profile_settings_blob"]
    })
    .await;
    // Returning to the window reads what other devices did.
    let (key, row) = progress_row("other-device", 1_900_000_000_000);
    rig.server().progress.change("upsert", key, row);
    sync.foreground();
    until("reading the other device's progress", || {
        let entries = rig.data.progress().unwrap().entries();
        entries.iter().any(|row| row.title == "Title of other-device")
    })
    .await;
    // Closing waits for what is still being written, then sends it.
    let data = rig.data.clone();
    let writes = async move {
        tokio::time::sleep(Duration::from_millis(50)).await;
        play(&data, "last", 1_950_000_000_000);
    };
    sync.finish(writes, Duration::from_secs(5)).await;
    assert!(rig.server().progress.ids().contains(&"last".to_owned()));
    work.await.unwrap();

    let (_sync, work, _events) = Sync::paced(rig.accounts.clone(), rig.data.clone(), FAST);
    let work = tokio::spawn(work);
    rig.accounts.sign_out().await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), work)
        .await
        .expect("the sync ends when the account signs out")
        .unwrap();
}
