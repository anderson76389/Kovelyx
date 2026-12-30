#![cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
// Independent test adapters only. Actual SQLite transactions and native GPUI event routing;
// no production account, stored user data, original private fixtures or network.
extern crate self as nuvio_storage;
extern crate self as nuvio_trackers;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::{Arc, Mutex};

#[derive(Debug)]
enum StorageError {
    SessionClosed,
    Serde(String),
    Io(String),
    Sql(String),
}
impl std::fmt::Display for StorageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SessionClosed => f.write_str("closed"),
            Self::Serde(s) | Self::Io(s) | Self::Sql(s) => f.write_str(s),
        }
    }
}
impl From<rusqlite::Error> for StorageError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Sql(e.to_string())
    }
}
#[path = "../../../crates/nuvio-storage/src/db/native_resume_launch.rs"]
mod native_resume_launch;
pub fn profile_setting_key(key: &str, profile: i32) -> String {
    format!("{profile}:{key}")
}
pub struct Database {
    conn: Mutex<rusqlite::Connection>,
}
impl Database {
    fn new() -> Arc<Self> {
        let c = rusqlite::Connection::open_in_memory().unwrap();
        c.execute_batch("CREATE TABLE settings (key TEXT PRIMARY KEY,value TEXT NOT NULL)")
            .unwrap();
        Arc::new(Self { conn: Mutex::new(c) })
    }
    fn get_setting(&self, key: &str) -> Result<Option<String>, String> {
        use rusqlite::OptionalExtension;
        self.conn
            .lock()
            .unwrap()
            .query_row("SELECT value FROM settings WHERE key=?1", [key], |r| r.get(0))
            .optional()
            .map_err(|e| e.to_string())
    }
    fn put(&self, key: &str, value: &str) {
        self.conn
            .lock()
            .unwrap()
            .execute("INSERT OR REPLACE INTO settings VALUES(?1,?2)", [key, value])
            .unwrap();
    }
    fn update_native_resume_launch_payload<T>(
        &self,
        id: i32,
        f: impl FnOnce(&mut Value) -> Result<T, StorageError>,
    ) -> Result<T, StorageError> {
        native_resume_launch::update(&mut self.conn.lock().unwrap(), id, f)
    }
    fn changes(&self) -> u64 {
        self.conn.lock().unwrap().total_changes()
    }
    fn watched_payload(&self, id: i32) -> Result<Option<String>, String> {
        self.get_setting(&profile_setting_key("watched", id))
    }
}
#[derive(Clone, Default)]
pub struct WatchProgressPlaybackSession {
    pub profile_id: i32,
    pub parent_meta_type: String,
    pub parent_meta_id: String,
    pub video_id: String,
    pub season_number: Option<i32>,
    pub episode_number: Option<i32>,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct WatchProgressEntry {
    pub parent_meta_type: String,
    pub parent_meta_id: String,
    pub video_id: String,
    pub season_number: Option<i32>,
    pub episode_number: Option<i32>,
    pub completed: bool,
    pub title: String,
}
impl WatchProgressEntry {
    fn is_resumable(&self) -> bool {
        !self.completed
    }
    fn is_episode(&self) -> bool {
        self.season_number.is_some() && self.episode_number.is_some()
    }
    fn to_continue_watching_item(&self) -> ContinueWatchingItem {
        ContinueWatchingItem {
            parent_meta_type: self.parent_meta_type.clone(),
            parent_meta_id: self.parent_meta_id.clone(),
            video_id: self.video_id.clone(),
            season_number: self.season_number,
            episode_number: self.episode_number,
            is_next_up: false,
            title: self.title.clone(),
            subtitle: "Fixture subtitle".into(),
            poster: None,
            image_url: None,
            progress_fraction: 0.4,
        }
    }
}
#[derive(Clone, Serialize, Deserialize)]
pub struct ContinueWatchingItem {
    pub parent_meta_type: String,
    pub parent_meta_id: String,
    pub video_id: String,
    pub season_number: Option<i32>,
    pub episode_number: Option<i32>,
    pub is_next_up: bool,
    pub title: String,
    pub subtitle: String,
    pub poster: Option<String>,
    pub image_url: Option<String>,
    pub progress_fraction: f32,
}
pub struct WatchedState;
impl WatchedState {
    fn decode(_: Option<&str>) -> Self {
        Self
    }
    fn items(&self) -> Vec<()> {
        vec![]
    }
}
pub mod next_up {
    use super::*;
    #[derive(Clone)]
    pub struct Seed {
        pub id: String,
        pub kind: String,
        pub season: i32,
        pub episode: i32,
    }
    pub fn seeds(rows: &[WatchProgressEntry], _: &[()], _: bool) -> Vec<Seed> {
        rows.iter()
            .filter(|r| r.completed)
            .filter_map(|r| {
                Some(Seed {
                    id: r.parent_meta_id.clone(),
                    kind: r.parent_meta_type.clone(),
                    season: r.season_number?,
                    episode: r.episode_number?,
                })
            })
            .collect()
    }
    #[derive(Default, Serialize, Deserialize)]
    pub struct NextUpCache {
        pub rows: Vec<(String, String, i32, i32, bool, ContinueWatchingItem)>,
    }
    impl NextUpCache {
        pub fn restore(
            &self,
            seeds: &[Seed],
            _: i64,
            show_unaired: bool,
            _: bool,
            _: impl Fn(&str) -> bool,
        ) -> Vec<(i64, ContinueWatchingItem)> {
            self.rows
                .iter()
                .filter(|(id, kind, s, e, released, _)| {
                    (*released || show_unaired)
                        && seeds.iter().any(|seed| {
                            seed.id == *id && seed.kind == *kind && seed.season == *s && seed.episode == *e
                        })
                })
                .map(|(_, _, _, _, _, item)| (1, item.clone()))
                .collect()
        }
    }
}
#[path = "../src/services"]
mod services {
    use super::*;
    pub type Result<T> = std::result::Result<T, String>;
    pub fn err(e: impl ToString) -> String {
        e.to_string()
    }
    pub fn now() -> i64 {
        1000
    }
    #[derive(Clone)]
    pub struct Data {
        pub profile: i32,
        pub db: Arc<Database>,
    }
    #[derive(Clone)]
    pub struct Prefs {
        pub show_resume_prompt_on_launch: bool,
        pub up_next_from_furthest_episode: bool,
    }
    pub struct Progress(Vec<WatchProgressEntry>);
    impl Progress {
        pub fn entries(&self) -> Vec<WatchProgressEntry> {
            self.0.clone()
        }
    }
    impl Data {
        pub fn continue_preferences(&self) -> Result<Prefs> {
            Ok(Prefs {
                show_resume_prompt_on_launch: self
                    .db
                    .get_setting(&profile_setting_key("pref", self.profile))?
                    .as_deref()
                    != Some("false"),
                up_next_from_furthest_episode: false,
            })
        }
        pub fn progress(&self) -> Result<Progress> {
            Ok(Progress(
                self.db
                    .get_setting(&profile_setting_key("progress", self.profile))?
                    .and_then(|r| serde_json::from_str(&r).ok())
                    .unwrap_or_default(),
            ))
        }
        pub fn put_progress(&self, r: &[WatchProgressEntry]) {
            self.db.put(
                &profile_setting_key("progress", self.profile),
                &serde_json::to_string(r).unwrap(),
            );
        }
    }

    #[path = "resume_launch.rs"]
    pub(crate) mod resume_launch;
}
pub mod locale {
    pub fn tr<'a>(_: &gpui::App, _: &str, fallback: &'a str) -> &'a str {
        fallback
    }
}
fn session(profile: i32) -> WatchProgressPlaybackSession {
    WatchProgressPlaybackSession {
        profile_id: profile,
        parent_meta_type: "movie".into(),
        parent_meta_id: "fixture-title".into(),
        video_id: "fixture-video".into(),
        ..Default::default()
    }
}
fn row_for(s: &WatchProgressPlaybackSession) -> WatchProgressEntry {
    WatchProgressEntry {
        parent_meta_type: s.parent_meta_type.clone(),
        parent_meta_id: s.parent_meta_id.clone(),
        video_id: s.video_id.clone(),
        season_number: s.season_number,
        episode_number: s.episode_number,
        completed: false,
        title: "Genuine synthetic movie".into(),
    }
}
fn data(profile: i32, db: Arc<Database>) -> services::Data {
    services::Data { profile, db }
}
fn marker(s: &WatchProgressPlaybackSession) -> services::resume_launch::Marker {
    services::resume_launch::Marker::from_session(s).unwrap()
}

#[test]
fn actual_bounded_sql_transaction_no_fresh_or_stale_writes_and_exact_delete() {
    let db = Database::new();
    let d = data(1, db.clone());
    let other = data(2, db.clone());
    let key = profile_setting_key("gpui_resume_launch", 1);
    let sibling = profile_setting_key("gpui_resume_launch", 2);
    db.put("foreign-setting", "untouched");
    db.put(&sibling, "{}");
    let initial = db.changes();
    assert!(d.consume_interrupted_playback().unwrap().is_none());
    assert_eq!(db.changes(), initial);
    assert!(db.get_setting(&key).unwrap().is_none());
    let s = session(1);
    d.put_progress(&[row_for(&s)]);
    let older = marker(&s);
    let current = marker(&s);
    assert!(d.mark_interrupted_playback(&older).unwrap());
    assert!(d.mark_interrupted_playback(&current).unwrap());
    let before = db.changes();
    let original = db.get_setting(&key).unwrap().unwrap();
    d.clear_interrupted_playback(&older).unwrap();
    assert_eq!(db.changes(), before);
    assert_eq!(db.get_setting(&key).unwrap().unwrap(), original);
    // Rewriting exactly the existing marker is a no-op as well.
    assert!(d.mark_interrupted_playback(&current).unwrap());
    assert_eq!(db.changes(), before);
    assert!(d.consume_interrupted_playback().unwrap().is_some());
    assert_eq!(db.changes(), before + 1);
    assert!(db.get_setting(&key).unwrap().is_none());
    d.clear_interrupted_playback(&current).unwrap();
    assert_eq!(db.changes(), before + 1);
    assert!(other.db.get_setting(&sibling).unwrap().is_some());
    assert_eq!(
        db.get_setting("foreign-setting").unwrap().as_deref(),
        Some("untouched")
    );
    // An oversized row never reaches the edit callback and stays unchanged.
    let oversized = "é".repeat(1025);
    assert_eq!(oversized.len(), 2050);
    db.put(&key, &oversized);
    let before = db.changes();
    assert!(
        d.db.update_native_resume_launch_payload(1, |_| -> Result<(), StorageError> {
            panic!("oversized data reached callback")
        })
        .is_err()
    );
    assert_eq!(db.changes(), before);
    assert_eq!(db.get_setting(&key).unwrap().unwrap(), oversized);
    assert!(
        d.db.update_native_resume_launch_payload(1, |raw| {
            *raw = Value::Null;
            Ok(())
        })
        .is_err()
    );
    assert_eq!(db.changes(), before);
    // A proposed oversized new payload fails before the SQL write.
    db.put(&key, "null");
    let before = db.changes();
    assert!(
        d.db.update_native_resume_launch_payload(1, |raw| {
            *raw = Value::String("x".repeat(4096));
            Ok(())
        })
        .is_err()
    );
    assert_eq!(db.changes(), before);
    assert_eq!(db.get_setting(&key).unwrap().as_deref(), Some("null"));
}

#[test]
fn revalidate_consumed_candidate_against_live_progress_and_same_target() {
    let d = data(1, Database::new());
    let s = session(1);
    let mut row = row_for(&s);
    d.put_progress(std::slice::from_ref(&row));
    assert!(d.mark_interrupted_playback(&marker(&s)).unwrap());
    let candidate = d.consume_interrupted_playback().unwrap().unwrap();
    let other_db = data(1, Database::new());
    other_db.put_progress(std::slice::from_ref(&row));
    assert!(
        other_db
            .revalidate_resume_candidate(&candidate)
            .unwrap()
            .is_none()
    );
    d.put_progress(&[]);
    assert!(d.revalidate_resume_candidate(&candidate).unwrap().is_none());
    row.title = "Updated owned title".into();
    d.put_progress(std::slice::from_ref(&row));
    assert_eq!(
        d.revalidate_resume_candidate(&candidate).unwrap().unwrap().title,
        "Updated owned title"
    );
    row.completed = true;
    d.put_progress(&[row]);
    assert!(d.revalidate_resume_candidate(&candidate).unwrap().is_none());
    let other = data(2, d.db.clone());
    assert!(other.revalidate_resume_candidate(&candidate).unwrap().is_none());
}

#[test]
fn scoped_one_shot_preference_and_old_clear() {
    let db = Database::new();
    let a = data(1, db.clone());
    let b = data(2, db.clone());
    let s = session(1);
    let ss = session(2);
    a.put_progress(&[row_for(&s)]);
    b.put_progress(&[row_for(&ss)]);
    let older = marker(&s);
    let newer = marker(&s);
    a.mark_interrupted_playback(&older).unwrap();
    a.mark_interrupted_playback(&newer).unwrap();
    a.clear_interrupted_playback(&older).unwrap();
    assert!(b.consume_interrupted_playback().unwrap().is_none());
    db.put(&profile_setting_key("pref", 1), "false");
    assert!(a.consume_interrupted_playback().unwrap().is_none());
    db.put(&profile_setting_key("pref", 1), "true");
    assert_eq!(
        a.consume_interrupted_playback().unwrap().unwrap().item.video_id,
        "fixture-video"
    );
    assert!(a.consume_interrupted_playback().unwrap().is_none());
    a.mark_interrupted_playback(&newer).unwrap();
    a.clear_interrupted_playback(&newer).unwrap();
    assert!(a.consume_interrupted_playback().unwrap().is_none());
}
#[test]
fn exact_marker_payload_contains_only_owned_ids_and_nonce_no_raw_paths() {
    let d = data(1, Database::new());
    let s = session(1);
    let current = marker(&s);
    assert!(!d.mark_interrupted_playback(&current).unwrap());
    assert!(
        d.db.get_setting(&profile_setting_key("gpui_resume_launch", 1))
            .unwrap()
            .is_none()
    );
    d.put_progress(&[row_for(&s)]);
    assert!(d.mark_interrupted_playback(&current).unwrap());
    let raw: Value = serde_json::from_str(
        &d.db
            .get_setting(&profile_setting_key("gpui_resume_launch", 1))
            .unwrap()
            .unwrap(),
    )
    .unwrap();
    let keys = raw
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(
        keys,
        std::collections::BTreeSet::from([
            "profile", "token", "kind", "parent", "video", "season", "episode"
        ])
    );
    assert_eq!(raw["profile"], 1);
    assert_eq!(raw["video"], "fixture-video");
    let nonce = raw["token"].as_str().unwrap();
    assert_eq!(nonce.len(), 32);
    assert!(nonce.bytes().all(|b| b.is_ascii_hexdigit()));
    let newer = marker(&s);
    assert!(d.mark_interrupted_playback(&newer).unwrap());
    let newer_raw: Value = serde_json::from_str(
        &d.db
            .get_setting(&profile_setting_key("gpui_resume_launch", 1))
            .unwrap()
            .unwrap(),
    )
    .unwrap();
    assert_ne!(raw["token"], newer_raw["token"]);
    d.clear_interrupted_playback(&current).unwrap();
    assert_eq!(
        newer_raw,
        serde_json::from_str::<Value>(
            &d.db
                .get_setting(&profile_setting_key("gpui_resume_launch", 1))
                .unwrap()
                .unwrap()
        )
        .unwrap()
    );
    for id in [
        "https://user:token@example.invalid/x",
        "file:private",
        "C:private",
        r"C:\private\video",
        "/home/private",
        "../secret",
        "~/secret",
        "id?token=abc",
        "id%2fsecret",
        "raw error text",
        "x
secret",
        "user@example.invalid",
        "private-recording.MP4",
        "episode.mkv",
    ] {
        let mut bad = s.clone();
        bad.video_id = id.to_owned();
        assert!(services::resume_launch::Marker::from_session(&bad).is_none());
    }
    let mut valid = s;
    valid.video_id = "tt1234567:1:2".into();
    assert!(services::resume_launch::Marker::from_session(&valid).is_some());
}

#[test]
fn concurrent_consume_one_winner_and_missing_or_ambiguous_is_consumed() {
    let d = data(1, Database::new());
    let s = session(1);
    let r = row_for(&s);
    d.put_progress(std::slice::from_ref(&r));
    d.mark_interrupted_playback(&marker(&s)).unwrap();
    let (a, b) = (d.clone(), d.clone());
    let one = std::thread::spawn(move || a.consume_interrupted_playback().unwrap().is_some());
    let two = std::thread::spawn(move || b.consume_interrupted_playback().unwrap().is_some());
    assert_ne!(one.join().unwrap(), two.join().unwrap());
    assert!(d.mark_interrupted_playback(&marker(&s)).unwrap());
    d.put_progress(&[r.clone(), r.clone()]);
    assert!(d.consume_interrupted_playback().unwrap().is_none());
    d.put_progress(&[r]);
    assert!(d.consume_interrupted_playback().unwrap().is_none());
    let mut invalid = s;
    invalid.video_id = "https://invalid.test/path".into();
    assert!(services::resume_launch::Marker::from_session(&invalid).is_none());
}
#[test]
fn completed_episode_only_exact_released_local_cache() {
    let d = data(1, Database::new());
    let mut s = session(1);
    s.parent_meta_type = "series".into();
    s.season_number = Some(1);
    s.episode_number = Some(2);
    let mut r = row_for(&s);
    r.completed = true;
    d.put_progress(std::slice::from_ref(&r));
    let mut next = r.to_continue_watching_item();
    next.is_next_up = true;
    next.video_id = "fixture-next".into();
    next.episode_number = Some(3);
    for (seed, released, expected) in [(1, true, false), (2, false, false), (2, true, true)] {
        let cache = next_up::NextUpCache {
            rows: vec![(
                s.parent_meta_id.clone(),
                s.parent_meta_type.clone(),
                1,
                seed,
                released,
                next.clone(),
            )],
        };
        d.db.put(
            &profile_setting_key("cw_enrichment_cache_nuvio_sync", 1),
            &serde_json::to_string(&cache).unwrap(),
        );
        d.mark_interrupted_playback(&marker(&s)).unwrap();
        assert_eq!(
            d.consume_interrupted_playback().unwrap().map(|i| i.item.video_id),
            expected.then(|| "fixture-next".into())
        );
    }
}
#[path = "../src/desktop"]
mod desktop {
    use super::*;
    use gpui::{Context, IntoElement, Render, Window, div, prelude::*, px};
    /// Without a page the arrows have nowhere to lead; Tab does.
    trait Reach: Sized {
        fn reach(self, _: &gpui::App) -> Self;
    }
    impl Reach for gpui::Stateful<gpui::Div> {
        fn reach(self, _: &gpui::App) -> Self {
            self.tab_index(0)
        }
    }
    use std::{sync::OnceLock, time::Duration};
    pub mod shell {
        pub struct Color(u32);
        impl Color {
            pub fn to_rgb_u32(&self) -> u32 {
                self.0
            }
        }
        pub struct Palette {
            pub background: Color,
            pub background_card: Color,
            pub secondary: Color,
            pub on_secondary: Color,
        }
        pub fn colors(_: &super::Desktop) -> Palette {
            Palette {
                background: Color(0x101010),
                background_card: Color(0x252525),
                secondary: Color(0xd0a6ff),
                on_secondary: Color(0x121212),
            }
        }
    }
    pub struct Art;
    impl Art {
        pub fn cached_panel(&self, _: String, _: f32) -> gpui::Div {
            div()
        }
    }
    #[derive(Clone)]
    pub enum Section {
        Home,
        Library,
    }
    #[derive(Clone)]
    pub enum Page {
        Section(Section),
        Party,
        Streams,
    }
    #[derive(Default)]
    pub struct Party {
        pub blocks: bool,
    }
    impl Party {
        pub fn blocks_resume_launch(&self) -> bool {
            self.blocks
        }
    }
    pub struct Rows {
        pub prefs: services::Prefs,
    }
    pub struct Home {
        pub complete: bool,
        pub continue_rows: Rows,
    }
    pub struct Desktop {
        pub data: Option<services::Data>,
        pub page: Page,
        pub home: Home,
        pub artwork: Art,
        pub loading: bool,
        pub active: Option<()>,
        pub auto_stream: Option<()>,
        pub party: Party,
        pub generation: u64,
        pub notice: Option<String>,
        resume_launch: resume_launch::State,
    }
    pub struct Player {
        pub desktop: Desktop,
        pub launched: Vec<ContinueWatchingItem>,
        pub commands: Option<()>,
        focus: gpui::FocusHandle,
    }
    fn rt() -> &'static tokio::runtime::Runtime {
        static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
        RT.get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .unwrap()
        })
    }
    impl Player {
        pub fn app(&mut self) -> &mut Desktop {
            &mut self.desktop
        }
        pub fn launch_continue_item(
            &mut self,
            item: ContinueWatchingItem,
            restart: bool,
            by_hand: bool,
            _: &mut Context<Self>,
        ) {
            assert!(!restart && !by_hand);
            self.launched.push(item);
        }
    }
    impl Render for Player {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let width = f32::from(window.viewport_size().width);
            let height = f32::from(window.viewport_size().height);
            div()
                .size_full()
                .relative()
                .track_focus(&self.focus)
                .bg(gpui::rgb(0x181818))
                .text_color(gpui::rgb(0xffffff))
                .on_key_down(cx.listener(|v, e: &gpui::KeyDownEvent, _, cx| {
                    v.resume_launch_escape(e, cx);
                }))
                .when_some(
                    resume_launch::overlay(&self.desktop, self.commands.is_none(), width, height, cx),
                    |d, p| d.child(p),
                )
        }
    }
    #[path = "resume_launch.rs"]
    mod resume_launch;
    mod native_tests {
        use super::*;
        use gpui::{
            AppContext, HeadlessAppContext, InputEvent, MouseButton, MouseDownEvent, MouseUpEvent,
            WindowHandle, point, size,
        };
        fn setup(d: services::Data) -> (HeadlessAppContext, WindowHandle<Player>) {
            setup_with(d, |_| {})
        }
        fn setup_with(
            d: services::Data,
            init: impl FnOnce(&mut Player) + 'static,
        ) -> (HeadlessAppContext, WindowHandle<Player>) {
            let mut app = HeadlessAppContext::with_platform(
                gpui_platform::current_platform(true).text_system(),
                Arc::new(()),
                gpui_platform::current_headless_renderer,
            );
            let win = app
                .open_window(size(px(900.), px(700.)), move |w, cx| {
                    cx.new(|cx| {
                        let focus = cx.focus_handle();
                        focus.focus(w, cx);
                        let mut p = Player {
                            desktop: Desktop {
                                data: Some(d.clone()),
                                page: Page::Section(Section::Home),
                                home: Home {
                                    complete: true,
                                    continue_rows: Rows {
                                        prefs: d.continue_preferences().unwrap(),
                                    },
                                },
                                artwork: Art,
                                loading: false,
                                active: None,
                                auto_stream: None,
                                party: Default::default(),
                                generation: 0,
                                notice: None,
                                resume_launch: Default::default(),
                            },
                            launched: vec![],
                            commands: None,
                            focus,
                        };
                        init(&mut p);
                        p.maybe_resume_launch(cx);
                        p
                    })
                })
                .unwrap();
            app.simulate_window_scale_factor_change(win.into(), 1.);
            (app, win)
        }
        fn inspect(
            app: &mut HeadlessAppContext,
            win: WindowHandle<Player>,
            f: impl FnOnce(&mut Player, &mut Context<Player>),
        ) {
            app.update_window(win.into(), |root, w, cx| {
                root.downcast::<Player>().ok().unwrap().update(cx, f);
                w.draw(cx).clear(cx);
            })
            .unwrap();
        }
        fn wait_card(
            app: &mut HeadlessAppContext,
            win: WindowHandle<Player>,
        ) -> (gpui::Bounds<gpui::Pixels>, gpui::Bounds<gpui::Pixels>) {
            let started = std::time::Instant::now();
            loop {
                app.run_until_parked();
                inspect(app, win, |_, _| {});
                if let (Some(a), Some(b)) = resume_launch::observed_bounds() {
                    return (a, b);
                }
                assert!(
                    started.elapsed() < Duration::from_secs(8),
                    "No measured launch prompt"
                );
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        fn mouse(
            app: &mut HeadlessAppContext,
            win: WindowHandle<Player>,
            from: gpui::Point<gpui::Pixels>,
            to: gpui::Point<gpui::Pixels>,
        ) {
            app.update_window(win.into(), |_, w, cx| {
                w.simulate_mouse_move(from, cx);
                w.dispatch_event(
                    MouseDownEvent {
                        button: MouseButton::Left,
                        position: from,
                        click_count: 1,
                        ..Default::default()
                    }
                    .to_platform_input(),
                    cx,
                );
                w.simulate_mouse_move(to, cx);
                w.dispatch_event(
                    MouseUpEvent {
                        button: MouseButton::Left,
                        position: to,
                        click_count: 1,
                        ..Default::default()
                    }
                    .to_platform_input(),
                    cx,
                );
                w.draw(cx).clear(cx);
            })
            .unwrap();
        }
        fn fixture() -> services::Data {
            let d = data(1, Database::new());
            let s = session(1);
            d.put_progress(&[row_for(&s)]);
            d.mark_interrupted_playback(&marker(&s)).unwrap();
            d
        }
        #[test]
        fn actual_native_prompt_holds_no_old_database_strong_reference() {
            let old = fixture();
            let weak = Arc::downgrade(&old.db);
            let (mut app, win) = setup(old.clone());
            let (button, _) = wait_card(&mut app, win);
            drop(old);
            inspect(&mut app, win, |p, cx| {
                let current = p.desktop.data.take().unwrap();
                assert_eq!(Arc::strong_count(&current.db), 1);
                drop(current);
                assert!(weak.upgrade().is_none());
                p.desktop.data = Some(data(1, Database::new()));
                p.desktop.generation += 1;
                cx.notify();
            });
            let at = button.center();
            mouse(&mut app, win, at, at);
            inspect(&mut app, win, |p, _| assert!(p.launched.is_empty()));
        }

        #[test]
        fn active_party_stream_and_player_guard_even_on_home() {
            for mode in 0..5 {
                let d = fixture();
                let (mut app, win) = setup_with(d.clone(), move |p| match mode {
                    0 => p.commands = Some(()),
                    1 => p.desktop.active = Some(()),
                    2 => p.desktop.auto_stream = Some(()),
                    3 => p.desktop.party.blocks = true,
                    4 => p.desktop.page = Page::Party,
                    _ => unreachable!(),
                });
                app.run_until_parked();
                inspect(&mut app, win, |p, _| {
                    assert!(!p.desktop.resume_launch.is_visible())
                });
                // No marker consumption while a blocked runtime or route is present.
                assert!(d.consume_interrupted_playback().unwrap().is_some());
            }
            let d = fixture();
            let (mut app, win) = setup(d.clone());
            let (button, _) = wait_card(&mut app, win);
            inspect(&mut app, win, |p, cx| {
                p.desktop.party.blocks = true;
                cx.notify();
            });
            mouse(&mut app, win, button.center(), button.center());
            inspect(&mut app, win, |p, cx| {
                assert!(p.launched.is_empty());
                p.desktop.party.blocks = false;
                p.desktop.page = Page::Streams;
                cx.notify();
            });
            mouse(&mut app, win, button.center(), button.center());
            inspect(&mut app, win, |p, _| assert!(p.launched.is_empty()));
        }

        #[test]
        fn pending_native_recheck_cannot_launch_after_route_or_owner_change() {
            for mode in 0..3 {
                let d = fixture();
                let (mut app, win) = setup(d.clone());
                let (button, _) = wait_card(&mut app, win);
                let _ = resume_launch::take_recheck_settled();
                // The exact owned-progress read cannot finish until this real SQLite lock is released.
                let locked = d.db.conn.lock().unwrap();
                mouse(&mut app, win, button.center(), button.center());
                inspect(&mut app, win, |p, cx| {
                    match mode {
                        0 => p.desktop.generation += 1,
                        1 => p.desktop.data = Some(data(1, Database::new())),
                        2 => p.desktop.party.blocks = true,
                        _ => unreachable!(),
                    }
                    cx.notify();
                });
                drop(locked);
                let started = std::time::Instant::now();
                loop {
                    app.run_until_parked();
                    inspect(&mut app, win, |p, _| assert!(p.launched.is_empty()));
                    if resume_launch::take_recheck_settled() {
                        break;
                    }
                    assert!(started.elapsed() < Duration::from_secs(8), "No settled callback");
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
        }

        #[test]
        fn actual_native_click_revalidates_removed_progress_before_launch() {
            let d = fixture();
            let (mut app, win) = setup(d.clone());
            let (button, _) = wait_card(&mut app, win);
            d.put_progress(&[]);
            mouse(&mut app, win, button.center(), button.center());
            let started = std::time::Instant::now();
            loop {
                app.run_until_parked();
                let mut ready = false;
                inspect(&mut app, win, |p, _| {
                    assert!(p.launched.is_empty());
                    ready = p.desktop.notice.is_some();
                });
                if ready {
                    break;
                }
                assert!(
                    started.elapsed() < Duration::from_secs(8),
                    "Rejected recheck did not settle"
                );
                std::thread::sleep(Duration::from_millis(5));
            }
        }

        #[test]
        fn actual_native_click_opens_existing_action_and_no_second_prompt() {
            let d = fixture();
            let (mut app, win) = setup(d.clone());
            let (button, card) = wait_card(&mut app, win);
            assert_eq!(card.size.width, px(488.));
            assert_eq!(button.size.width, px(42.));
            assert_eq!(card.bottom(), px(628.));
            assert_eq!(card.left(), px(206.));
            let at = button.center();
            mouse(&mut app, win, at, at);
            let started = std::time::Instant::now();
            loop {
                app.run_until_parked();
                let mut ready = false;
                inspect(&mut app, win, |p, _| ready = !p.launched.is_empty());
                if ready {
                    break;
                }
                assert!(started.elapsed() < Duration::from_secs(8), "No validated action");
                std::thread::sleep(Duration::from_millis(5));
            }
            inspect(&mut app, win, |p, cx| {
                assert_eq!(p.launched.len(), 1);
                assert_eq!(p.launched[0].video_id, "fixture-video");
                p.maybe_resume_launch(cx);
            });
            assert!(d.consume_interrupted_playback().unwrap().is_none());
        }
        #[test]
        fn actual_native_timeout_escape_and_leaving_home_dismiss() {
            let (mut app, win) = setup(fixture());
            let _ = wait_card(&mut app, win);
            app.advance_clock(Duration::from_secs(14));
            app.run_until_parked();
            let _ = wait_card(&mut app, win);
            app.advance_clock(Duration::from_secs(1));
            app.run_until_parked();
            inspect(&mut app, win, |p, _| assert!(p.launched.is_empty()));
            assert!(resume_launch::observed_bounds().0.is_none());

            let (mut app, win) = setup(fixture());
            let _ = wait_card(&mut app, win);
            app.update_window(win.into(), |root, w, cx| {
                root.downcast::<Player>()
                    .ok()
                    .unwrap()
                    .update(cx, |p, cx| p.focus.focus(w, cx));
                w.draw(cx).clear(cx);
                let _ = resume_launch::observed_bounds();
                w.dispatch_keystroke(gpui::Keystroke::parse("escape").unwrap(), cx);
                w.draw(cx).clear(cx);
            })
            .unwrap();
            let _ = resume_launch::observed_bounds();
            inspect(&mut app, win, |p, cx| {
                cx.notify();
                assert!(!p.desktop.resume_launch.is_visible());
                assert!(p.launched.is_empty());
            });
            assert!(resume_launch::observed_bounds().0.is_none());

            let (mut app, win) = setup(fixture());
            let _ = wait_card(&mut app, win);
            inspect(&mut app, win, |p, cx| {
                p.desktop.resume_launch.leave_home();
                p.desktop.page = Page::Section(Section::Library);
                cx.notify();
            });
            assert!(resume_launch::observed_bounds().0.is_none());
        }

        #[test]
        fn actual_native_held_pointer_moves_panel_and_short_drag_resets() {
            let (mut app, win) = setup(fixture());
            let (_, card) = wait_card(&mut app, win);
            let start = point(card.left() + px(20.), card.top() + px(20.));
            let end = point(start.x, start.y + px(40.));
            app.update_window(win.into(), |_, w, cx| {
                w.simulate_mouse_move(start, cx);
                w.dispatch_event(
                    MouseDownEvent {
                        button: MouseButton::Left,
                        position: start,
                        click_count: 1,
                        ..Default::default()
                    }
                    .to_platform_input(),
                    cx,
                );
                w.simulate_mouse_move(end, cx);
                w.draw(cx).clear(cx);
            })
            .unwrap();
            let (_, moved) = wait_card(&mut app, win);
            assert_eq!(moved.top() - card.top(), px(40.));
            app.update_window(win.into(), |_, w, cx| {
                w.dispatch_event(
                    MouseUpEvent {
                        button: MouseButton::Left,
                        position: end,
                        click_count: 1,
                        ..Default::default()
                    }
                    .to_platform_input(),
                    cx,
                );
                w.draw(cx).clear(cx);
            })
            .unwrap();
            let (_, restored) = wait_card(&mut app, win);
            assert_eq!(restored, card);
            inspect(&mut app, win, |p, _| assert!(p.launched.is_empty()));
        }

        #[test]
        fn actual_native_swipe_and_profile_guard_do_not_open() {
            let (mut app, win) = setup(fixture());
            let (_, card) = wait_card(&mut app, win);
            let start = point(card.left() + px(20.), card.top() + px(20.));
            let end = point(start.x, start.y + px(100.));
            mouse(&mut app, win, start, end);
            inspect(&mut app, win, |p, _| assert!(p.launched.is_empty()));
            let observed = resume_launch::observed_bounds();
            assert!(observed.0.is_none());
            let (mut app, win) = setup(fixture());
            let (button, _) = wait_card(&mut app, win);
            inspect(&mut app, win, |p, _| {
                p.desktop.data = Some(data(2, Database::new()));
            });
            let at = button.center();
            mouse(&mut app, win, at, at);
            inspect(&mut app, win, |p, _| assert!(p.launched.is_empty()));
        }
    }
}
