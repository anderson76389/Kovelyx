#![cfg(all(test, feature = "offscreen-fixtures"))]
#![allow(dead_code)]
// Independent synthetic schema stubs. No project implementation or private records.
extern crate self as nuvio_core;
pub mod home_catalog {
    use serde::{Deserialize, Serialize};
    pub const HERO_SOURCE_SELECTION_LIMIT: usize = 2;
    #[derive(Clone, Debug, Serialize, Deserialize)]
    #[serde(default, rename_all = "camelCase")]
    pub struct HomeCatalogPreference {
        pub key: String,
        pub custom_title: String,
        pub enabled: bool,
        pub hero_source_enabled: bool,
        pub order: i32,
    }
    impl Default for HomeCatalogPreference {
        fn default() -> Self {
            Self {
                key: String::new(),
                custom_title: String::new(),
                enabled: true,
                hero_source_enabled: true,
                order: 0,
            }
        }
    }
    #[derive(Clone, Debug, Serialize, Deserialize)]
    #[serde(default, rename_all = "camelCase")]
    pub struct HomeCatalogSettings {
        pub hero_enabled: bool,
        pub show_catalog_type: bool,
        pub hide_unreleased_content: bool,
        pub follow_addons_order: bool,
        pub items: Vec<HomeCatalogPreference>,
    }
    impl Default for HomeCatalogSettings {
        fn default() -> Self {
            Self {
                hero_enabled: true,
                show_catalog_type: true,
                hide_unreleased_content: false,
                follow_addons_order: false,
                items: Vec::new(),
            }
        }
    }
}

extern crate self as nuvio_storage;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};
#[derive(Clone, Debug)]
pub enum StorageError {
    Io(String),
}
impl std::fmt::Display for StorageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => f.write_str(e),
        }
    }
}
pub fn profile_setting_key(key: &str, profile: i32) -> String {
    if profile == 1 {
        key.into()
    } else {
        format!("{key}_{profile}")
    }
}
// Actual isolated SQLite transactions. This is a new synthetic storage adapter,
// not a copy of the project's Database implementation.
pub struct Database {
    conn: Mutex<rusqlite::Connection>,
}
impl Default for Database {
    fn default() -> Self {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE settings(key TEXT PRIMARY KEY NOT NULL,value TEXT NOT NULL)")
            .unwrap();
        Self {
            conn: Mutex::new(conn),
        }
    }
}
fn sql_error(error: rusqlite::Error) -> StorageError {
    StorageError::Io(error.to_string())
}
impl Database {
    fn seed(&self, p: i32, v: Value) {
        self.conn.lock().unwrap().execute("INSERT INTO settings(key,value) VALUES (?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            rusqlite::params![profile_setting_key("home_catalog_settings",p),v.to_string()]).unwrap();
    }
    pub fn get_setting(&self, k: &str) -> std::result::Result<Option<String>, StorageError> {
        use rusqlite::OptionalExtension;
        self.conn
            .lock()
            .unwrap()
            .query_row("SELECT value FROM settings WHERE key=?1", [k], |r| r.get(0))
            .optional()
            .map_err(sql_error)
    }
    pub fn update_native_home_catalog_payload<T>(
        &self,
        p: i32,
        edit: impl FnOnce(&mut Value) -> std::result::Result<T, StorageError>,
    ) -> std::result::Result<T, StorageError> {
        use rusqlite::OptionalExtension;
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction().map_err(sql_error)?;
        let key = profile_setting_key("home_catalog_settings", p);
        let old: Option<String> = tx
            .query_row("SELECT value FROM settings WHERE key=?1", [&key], |r| r.get(0))
            .optional()
            .map_err(sql_error)?;
        let mut raw = old
            .map(|v| serde_json::from_str(&v).unwrap())
            .unwrap_or(Value::Null);
        let result = edit(&mut raw)?;
        tx.execute("INSERT INTO settings(key,value) VALUES (?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            rusqlite::params![key,raw.to_string()]).map_err(sql_error)?;
        tx.commit().map_err(sql_error)?;
        Ok(result)
    }
}
pub mod collections {
    #[derive(Clone, Debug)]
    pub struct Collection {
        pub id: String,
        pub title: String,
        pub pin_to_top: bool,
        pub folders: Vec<()>,
    }
}
#[path = "../src/services"]
mod services {
    use super::*;
    use collections::Collection;
    pub type Result<T> = std::result::Result<T, String>;
    #[derive(Clone)]
    pub struct Entry {
        pub kind: String,
        pub id: String,
        pub name: String,
        pub required: bool,
    }
    impl Entry {
        pub fn shows_on_home(&self) -> bool {
            !self.required
        }
    }
    #[derive(Clone)]
    pub struct Manifest {
        pub id: String,
        pub name: String,
        pub transport_url: String,
        pub catalogs: Vec<Entry>,
    }
    #[derive(Clone)]
    pub struct Addon {
        pub enabled: bool,
        pub is_refreshing: bool,
        pub error_message: Option<String>,
        pub manifest: Option<Manifest>,
        pub display: String,
    }
    impl Addon {
        pub fn display_title(&self) -> String {
            self.display.clone()
        }
    }
    #[derive(Clone)]
    pub struct Catalog {
        pub manifest: Manifest,
        pub entry: Entry,
    }
    #[derive(Clone)]
    pub struct Data {
        pub profile: i32,
        pub db: Arc<Database>,
        pub addons: Arc<Mutex<Vec<Addon>>>,
        pub collections: Arc<Mutex<Vec<Collection>>>,
    }
    impl Data {
        pub fn addon_list(&self) -> Result<Vec<Addon>> {
            Ok(self.addons.lock().unwrap().clone())
        }
        pub fn collections(&self) -> Result<Vec<Collection>> {
            Ok(self.collections.lock().unwrap().clone())
        }
        pub fn server_definitions(&self, _: usize) -> Result<Vec<catalog_settings::Definition>> {
            Ok(Vec::new())
        }
    }
    pub mod settings {
        use super::*;
        pub fn catalog_key(c: &Catalog) -> String {
            format!("{}:{}:{}", c.manifest.id, c.entry.kind, c.entry.id)
        }
    }
    pub mod catalog_settings;
    #[cfg(test)]
    mod tests {
        use super::*;
        use catalog_settings::{Edit, Snapshot, home_order};
        use serde_json::json;
        fn seed() -> Data {
            let db = Arc::new(Database::default());
            db.seed(1,json!({"heroEnabled":false,"showCatalogType":false,"hideUnreleasedContent":true,"other":"keep","items":[
                {"key":"a:movie:c","customTitle":"Changed","enabled":false,"order":0},
                {"key":"a:movie:a","order":1},{"key":"dormant","customTitle":"Old","order":2}
            ]}));
            db.seed(
                2,
                json!({"items":[{"key":"a:movie:a","enabled":false}],"other":"sibling"}),
            );
            let manifest = Manifest {
                id: "a".into(),
                name: "Provider".into(),
                transport_url: "opaque-test-owner".into(),
                catalogs: vec![
                    Entry {
                        kind: "movie".into(),
                        id: "a".into(),
                        name: "A".into(),
                        required: false,
                    },
                    Entry {
                        kind: "movie".into(),
                        id: "b".into(),
                        name: "B".into(),
                        required: false,
                    },
                    Entry {
                        kind: "movie".into(),
                        id: "c".into(),
                        name: "C".into(),
                        required: false,
                    },
                    Entry {
                        kind: "movie".into(),
                        id: "required".into(),
                        name: "Required".into(),
                        required: true,
                    },
                ],
            };
            Data {
                profile: 1,
                db,
                addons: Arc::new(Mutex::new(vec![Addon {
                    enabled: true,
                    is_refreshing: false,
                    error_message: None,
                    manifest: Some(manifest),
                    display: "Named provider".into(),
                }])),
                collections: Arc::new(Mutex::new(vec![
                    Collection {
                        id: "x".into(),
                        title: "Collection X".into(),
                        pin_to_top: false,
                        folders: vec![()],
                    },
                    Collection {
                        id: "empty".into(),
                        title: "Empty".into(),
                        pin_to_top: false,
                        folders: vec![],
                    },
                ])),
            }
        }
        fn keys(s: &Snapshot) -> Vec<&str> {
            s.projection
                .rows
                .iter()
                .map(|r| r.definition.key.as_str())
                .collect()
        }
        #[test]
        fn exact_profile_reset_atomic_and_stale_refusal() {
            let d = seed();
            let original = d.native_catalog_settings().unwrap();
            assert_eq!(
                keys(&original),
                ["a:movie:c", "a:movie:a", "a:movie:b", "collection_x"]
            );
            let sibling =
                d.db.get_setting(&profile_setting_key("home_catalog_settings", 2))
                    .unwrap();
            let update = d.edit_native_catalog_settings(&original, Edit::Reset).unwrap();
            assert_eq!(
                keys(&update),
                ["a:movie:a", "a:movie:b", "a:movie:c", "collection_x"]
            );
            assert_eq!(update.projection.rows.iter().filter(|r| r.hero).count(), 2);
            assert!(
                update
                    .projection
                    .rows
                    .iter()
                    .all(|r| r.enabled && r.custom_title.is_empty())
            );
            let after = d.db.get_setting("home_catalog_settings").unwrap().unwrap();
            assert!(
                d.edit_native_catalog_settings(&original, Edit::Reset).is_err(),
                "stale reset cannot erase newer changes"
            );
            assert_eq!(d.db.get_setting("home_catalog_settings").unwrap().unwrap(), after);
            assert_eq!(
                d.db.get_setting(&profile_setting_key("home_catalog_settings", 2))
                    .unwrap(),
                sibling
            );
            let sibling_data = Data {
                profile: 2,
                ..d.clone()
            };
            assert!(
                sibling_data
                    .edit_native_catalog_settings(&update, Edit::Reset)
                    .is_err()
            );
            let other_session = Data {
                db: Arc::new(Database::default()),
                ..d.clone()
            };
            assert!(
                other_session
                    .edit_native_catalog_settings(&update, Edit::Reset)
                    .is_err()
            );
            d.collections.lock().unwrap().push(Collection {
                id: "new".into(),
                title: "New".into(),
                pin_to_top: false,
                folders: vec![()],
            });
            assert!(
                d.edit_native_catalog_settings(&update, Edit::Reset).is_err(),
                "changed definitions cannot authorize old reset"
            );
        }
        #[test]
        fn real_sqlite_concurrent_writers_only_one_exact_snapshot_wins() {
            let d = seed();
            let first = d.native_catalog_settings().unwrap();
            let second = first.clone();
            let a = d.clone();
            let b = d.clone();
            let gate = Arc::new(std::sync::Barrier::new(3));
            let x = gate.clone();
            let y = gate.clone();
            let t1 = std::thread::spawn(move || {
                x.wait();
                a.edit_native_catalog_settings(&first, Edit::Reset)
            });
            let t2 = std::thread::spawn(move || {
                y.wait();
                b.edit_native_catalog_settings(
                    &second,
                    Edit::Title("a:movie:a".into(), "Other writer".into()),
                )
            });
            gate.wait();
            let r1 = t1.join().unwrap();
            let r2 = t2.join().unwrap();
            assert_ne!(r1.is_ok(), r2.is_ok(), "exactly one real SQL transaction wins");
            let sibling =
                d.db.get_setting(&profile_setting_key("home_catalog_settings", 2))
                    .unwrap()
                    .unwrap();
            assert_eq!(
                serde_json::from_str::<Value>(&sibling).unwrap()["other"],
                "sibling"
            );
        }
        #[test]
        fn combined_home_order_follows_real_drag() {
            let d = seed();
            let s = d.native_catalog_settings().unwrap();
            let reset = d.edit_native_catalog_settings(&s, Edit::Reset).unwrap();
            let changed = d
                .edit_native_catalog_settings(
                    &reset,
                    Edit::Move {
                        source: "collection_x".into(),
                        target: "a:movie:b".into(),
                    },
                )
                .unwrap();
            assert_eq!(
                keys(&changed),
                ["a:movie:a", "collection_x", "a:movie:b", "a:movie:c"]
            );
            let raw = d.db.get_setting("home_catalog_settings").unwrap().unwrap();
            let settings: home_catalog::HomeCatalogSettings = serde_json::from_str(&raw).unwrap();
            let addon = d.addon_list().unwrap().remove(0).manifest.unwrap();
            let catalogs = addon
                .catalogs
                .iter()
                .map(|e| Catalog {
                    manifest: addon.clone(),
                    entry: e.clone(),
                })
                .collect::<Vec<_>>();
            assert_eq!(
                home_order(&settings, &catalogs, &d.collections().unwrap()).unwrap(),
                keys(&changed)
            );
        }
    }
}

pub mod theme {
    #[derive(Copy, Clone)]
    pub struct Color(pub u32);
    impl Color {
        pub fn to_rgb_u32(self) -> u32 {
            self.0
        }
    }
    pub const TEXT_MUTED: Color = Color(0xa6a6a6);
}
pub mod locale {
    pub fn tr(_: &gpui::App, _: &str, english: &'static str) -> &'static str {
        english
    }
    pub fn is_rtl(_: &gpui::App) -> bool {
        false
    }
}
pub mod locale_format {
    pub enum Arg<'a> {
        Number(i32),
        Text(&'a str),
    }
    pub fn text(_: &gpui::App, _: &str, english: &'static str, args: &[Arg<'_>]) -> String {
        let mut s = english.to_owned();
        for (i, arg) in args.iter().enumerate() {
            match arg {
                Arg::Number(v) => s = s.replace(&format!("%{}$d", i + 1), &v.to_string()),
                Arg::Text(v) => s = s.replace(&format!("%{}$s", i + 1), v),
            }
        }
        s
    }
    pub fn plural(cx: &gpui::App, keys: [&str; 2], english: [&'static str; 2], count: i32) -> String {
        let form = usize::from(count != 1);
        text(cx, keys[form], english[form], &[Arg::Number(count)])
    }
}
#[path = "../src/desktop"]
mod desktop {
    use super::*;
    use gpui::{Context, Div, ElementId, Render, SharedString, Stateful, Window, div, prelude::*, px};
    /// Without a page the arrows have nowhere to lead; Tab does.
    trait Reach: Sized {
        fn reach(self, _: &gpui::App) -> Self;
    }
    impl Reach for gpui::Stateful<gpui::Div> {
        fn reach(self, _: &gpui::App) -> Self {
            self.tab_index(0)
        }
    }
    thread_local! {
        static BUTTON_BOUNDS:std::cell::RefCell<BTreeMap<String,gpui::Bounds<gpui::Pixels>>>=Default::default();
    }
    #[derive(Clone, Copy)]
    enum Section {
        Addons,
    }
    #[derive(Clone)]
    enum Page {
        Setting(String),
        Section(Section),
    }
    #[derive(Clone, Copy)]
    enum Field {
        HomeDisplayName,
    }
    #[derive(Default)]
    struct Fields {
        home_display_name: String,
        marked: bool,
    }
    impl Fields {
        fn focus_on(&mut self, _: Field) {}
    }
    #[derive(Default)]
    struct Home {
        complete: bool,
    }
    type ProgressBarrier = futures::future::Shared<futures::future::BoxFuture<'static, ()>>;
    struct Desktop {
        finishing: Vec<ProgressBarrier>,
        page: Page,
        data: Option<services::Data>,
        native_settings: settings::Screen,
        fields: Fields,
        home: Home,
        loading: bool,
        notice: Option<String>,
    }
    struct Player {
        desktop: Option<Desktop>,
    }
    impl Player {
        fn app(&mut self) -> &mut Desktop {
            self.desktop.as_mut().unwrap()
        }
        fn job<T: Send + 'static>(
            &mut self,
            f: impl Future<Output = services::Result<T>> + Send + 'static,
            cx: &mut Context<Self>,
            done: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        ) {
            use std::{
                pin::pin,
                task::{Context as TaskContext, Poll, Waker},
            };
            let mut f = pin!(f);
            match f.as_mut().poll(&mut TaskContext::from_waker(Waker::noop())) {
                Poll::Ready(Ok(v)) => done(self, v, cx),
                Poll::Ready(Err(e)) => {
                    self.desktop.as_mut().unwrap().notice = Some(e);
                    cx.notify();
                }
                Poll::Pending => panic!("Synthetic local job cannot wait"),
            }
        }
        fn cancel_home_display_name(&mut self, cx: &mut Context<Self>) {
            self.desktop.as_mut().unwrap().native_settings.home_display_editor = None;
            self.desktop.as_mut().unwrap().fields.home_display_name.clear();
            cx.notify();
        }
        fn section(&mut self, s: Section, cx: &mut Context<Self>) {
            self.desktop.as_mut().unwrap().page = Page::Section(s);
            cx.notify();
        }
    }
    fn rt() -> &'static tokio::runtime::Runtime {
        static R: std::sync::OnceLock<tokio::runtime::Runtime> = std::sync::OnceLock::new();
        R.get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .build()
                .unwrap()
        })
    }
    impl gpui::EntityInputHandler for Player {
        fn text_for_range(
            &mut self,
            _: std::ops::Range<usize>,
            _: &mut Option<std::ops::Range<usize>>,
            _: &mut Window,
            _: &mut Context<Self>,
        ) -> Option<String> {
            Some(self.app().fields.home_display_name.clone())
        }
        fn selected_text_range(
            &mut self,
            _: bool,
            _: &mut Window,
            _: &mut Context<Self>,
        ) -> Option<gpui::UTF16Selection> {
            None
        }
        fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<std::ops::Range<usize>> {
            self.desktop.as_ref().and_then(|a| {
                a.fields
                    .marked
                    .then_some(0..a.fields.home_display_name.encode_utf16().count())
            })
        }
        fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
            if std::mem::take(&mut self.app().fields.marked) {
                self.catalog_name_edited(cx);
            }
        }
        fn replace_text_in_range(
            &mut self,
            _: Option<std::ops::Range<usize>>,
            s: &str,
            _: &mut Window,
            cx: &mut Context<Self>,
        ) {
            self.app().fields.home_display_name = s.to_owned();
            self.app().fields.marked = false;
            self.catalog_name_edited(cx);
        }
        fn replace_and_mark_text_in_range(
            &mut self,
            _: Option<std::ops::Range<usize>>,
            s: &str,
            _: Option<std::ops::Range<usize>>,
            _: &mut Window,
            cx: &mut Context<Self>,
        ) {
            self.app().fields.home_display_name = s.to_owned();
            self.app().fields.marked = true;
            cx.notify();
        }
        fn bounds_for_range(
            &mut self,
            _: std::ops::Range<usize>,
            _: gpui::Bounds<gpui::Pixels>,
            _: &mut Window,
            _: &mut Context<Self>,
        ) -> Option<gpui::Bounds<gpui::Pixels>> {
            None
        }
        fn character_index_for_point(
            &mut self,
            _: gpui::Point<gpui::Pixels>,
            _: &mut Window,
            _: &mut Context<Self>,
        ) -> Option<usize> {
            None
        }
    }
    impl Render for Player {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let root = div()
                .id("test-catalog-pane")
                .flex()
                .flex_col()
                .size_full()
                .p_3()
                .bg(gpui::rgb(0x171717))
                .text_color(gpui::rgb(0xf5f5f5));
            if matches!(&self.desktop.as_ref().unwrap().page,Page::Setting(s)if s=="Catalogs") {
                settings::catalogs::drag_scroll_pane(
                    root.overflow_y_scroll(),
                    self.desktop.as_ref().unwrap(),
                    cx,
                )
                .child(settings::catalogs::screen(
                    view::col(),
                    self.desktop.as_ref().unwrap(),
                    cx,
                ))
            } else {
                root.child("Other page")
            }
        }
    }
    mod shell {
        use super::*;
        pub(super) struct Palette {
            pub background_card: theme::Color,
            pub background_elevated: theme::Color,
            pub secondary: theme::Color,
            pub on_secondary: theme::Color,
        }
        static PALETTE: Palette = Palette {
            background_card: theme::Color(0x232323),
            background_elevated: theme::Color(0x1e1e1e),
            secondary: theme::Color(0xf0f0f0),
            on_secondary: theme::Color(0x171717),
        };
        pub(super) fn colors(_: &Desktop) -> &'static Palette {
            &PALETTE
        }
    }
    mod view {
        use super::*;
        pub(super) fn col() -> Div {
            div().flex().flex_col().gap(px(5.))
        }
        pub(super) fn row() -> Div {
            div().flex().flex_row().items_center().gap(px(5.))
        }
        pub(super) fn muted(t: impl Into<SharedString>) -> Div {
            div().text_color(gpui::rgb(0xa0a0a0)).child(t.into())
        }
        pub(super) fn button(
            id: impl Into<ElementId>,
            label: impl Into<SharedString>,
            cx: &Context<Player>,
            handler: impl Fn(&mut Player, &mut Context<Player>) + 'static,
        ) -> Stateful<Div> {
            let label = label.into();
            let key = label.to_string();
            div()
                .id(id)
                .role(gpui::Role::Button)
                .tab_index(0)
                .cursor_pointer()
                .flex_none()
                .h(px(26.))
                .px_3()
                .relative()
                .child(
                    gpui::canvas(
                        |_, _, _| (),
                        move |b, _, _, _| {
                            BUTTON_BOUNDS.with_borrow_mut(|m| {
                                m.insert(key.clone(), b);
                            })
                        },
                    )
                    .absolute()
                    .inset_0(),
                )
                .child(label)
                .on_click(cx.listener(move |v, _, _, cx| handler(v, cx)))
        }
        pub(super) fn input(
            _: Field,
            id: &'static str,
            _: &str,
            app: &Desktop,
            _: &Context<Player>,
        ) -> Stateful<Div> {
            div()
                .id(id)
                .h(px(26.))
                .child(app.fields.home_display_name.clone())
        }
    }
    #[path = "settings"]
    mod settings {
        use super::Reach;
        #[derive(Default)]
        pub(super) struct Screen {
            pub(super) catalogs: Option<crate::services::catalog_settings::Snapshot>,
            pub(super) catalog_writer: Option<catalogs::WriteLane>,
            pub(super) catalog_writer_seen: u64,
            pub(super) catalog_scroll: gpui::ScrollHandle,
            pub(super) catalog_drag: Option<catalogs::DragSession>,
            pub(super) home_display_editor: Option<String>,
        }
        pub(super) fn activate_key(event: &gpui::KeyDownEvent) -> bool {
            !event.is_held
                && !event.keystroke.modifiers.modified()
                && matches!(event.keystroke.key.as_str(), "enter" | "space")
        }
        pub(super) mod catalogs;

        // What the page is built of, without the looks: only what is pressed matters here.
        mod dialog {
            use gpui::{Div, div, prelude::*, px};
            pub(super) const TEXT: u32 = 0xf5f5f5;
            pub(super) const MUTED: u32 = 0xa0a0a0;
            pub(super) fn words(size: f32, height: f32) -> Div {
                div().text_size(px(size)).line_height(px(height))
            }
        }
        mod controls {
            use super::super::*;
            type Flip = std::rc::Rc<dyn Fn(bool, &mut Player, &mut Context<Player>)>;
            pub(super) struct Row {
                id: &'static str,
                title: &'static str,
                on: bool,
                run: Flip,
            }
            impl Row {
                pub(super) fn switch(
                    id: &'static str,
                    title: &'static str,
                    _: &'static str,
                    on: bool,
                    run: impl Fn(bool, &mut Player, &mut Context<Player>) + 'static,
                ) -> Self {
                    let run = std::rc::Rc::new(run);
                    Self { id, title, on, run }
                }
            }
            pub(super) fn group(_: &Desktop) -> Div {
                div().w_full()
            }
            pub(super) fn divider() -> Div {
                div().h(px(1.))
            }
            pub(super) fn card(rows: Vec<Row>, a: &Desktop, cx: &Context<Player>) -> Div {
                group(a).children(rows.into_iter().map(|row| {
                    let (on, run) = (row.on, row.run);
                    view::button(row.id, row.title, cx, move |v, cx| run(!on, v, cx))
                }))
            }
            pub(super) fn outlined(
                field: Field,
                id: &'static str,
                title: &str,
                _: &str,
                a: &Desktop,
                cx: &Context<Player>,
            ) -> Div {
                div().child(view::input(field, id, title, a, cx))
            }
        }
        mod pieces {
            use super::super::*;
            pub(super) fn lone_switch(
                id: impl Into<SharedString>,
                label: impl Into<SharedString>,
                _: bool,
                _: &Desktop,
                cx: &Context<Player>,
                run: impl Fn(&mut Player, &mut Context<Player>) + 'static,
            ) -> Stateful<Div> {
                let id = ElementId::Name(id.into());
                view::button(id, label, cx, run)
            }
            pub(super) fn action(
                id: &'static str,
                label: &'static str,
                _: &Desktop,
                cx: &Context<Player>,
                run: impl Fn(&mut Player, &mut Context<Player>) + 'static,
            ) -> Stateful<Div> {
                view::button(id, label, cx, run)
            }
            pub(super) fn headed(title: &'static str, action: Option<Stateful<Div>>) -> Div {
                div().child(view::row().child(title).children(action))
            }
            pub(super) fn summary(title: &'static str, text: String, hint: &'static str, _: &Desktop) -> Div {
                div().child(title).child(text).child(hint)
            }
            pub(super) fn nothing(title: &'static str, text: &'static str, _: &Desktop) -> Div {
                div().child(title).child(text)
            }
        }
    }
    #[cfg(test)]
    mod native_tests {
        use super::*;
        use crate::collections::Collection;
        use crate::services::catalog_settings::Snapshot;
        use crate::services::{Addon, Data, Entry, Manifest};
        use gpui::{
            AppContext, HeadlessAppContext, InputEvent, KeyDownEvent, Keystroke, MouseButton, MouseDownEvent,
            MouseMoveEvent, MouseUpEvent, WindowHandle, point, size,
        };
        use serde_json::json;
        use settings::catalogs::{clear_observed_bounds, observed_bounds};

        fn seed() -> Data {
            let db = Arc::new(Database::default());
            db.seed(1,json!({"heroEnabled":false,"showCatalogType":false,"hideUnreleasedContent":true,"other":"keep","items":[
                {"key":"a:movie:c","enabled":false,"customTitle":"Changed","order":0},
                {"key":"a:movie:a","order":1}
            ]}));
            db.seed(
                2,
                json!({"items":[{"key":"a:movie:a","enabled":false}],"other":"sibling"}),
            );
            let manifest = Manifest {
                id: "a".into(),
                name: "Provider A".into(),
                transport_url: "opaque-test-owner".into(),
                catalogs: vec![
                    Entry {
                        kind: "movie".into(),
                        id: "a".into(),
                        name: "A".into(),
                        required: false,
                    },
                    Entry {
                        kind: "movie".into(),
                        id: "b".into(),
                        name: "B".into(),
                        required: false,
                    },
                    Entry {
                        kind: "movie".into(),
                        id: "c".into(),
                        name: "C".into(),
                        required: false,
                    },
                ],
            };
            Data {
                profile: 1,
                db,
                addons: Arc::new(Mutex::new(vec![Addon {
                    enabled: true,
                    is_refreshing: false,
                    error_message: None,
                    manifest: Some(manifest),
                    display: "Named provider".into(),
                }])),
                collections: Arc::new(Mutex::new(vec![
                    Collection {
                        id: "x".into(),
                        title: "Collection X".into(),
                        pin_to_top: false,
                        folders: vec![()],
                    },
                    Collection {
                        id: "p".into(),
                        title: "Pinned".into(),
                        pin_to_top: true,
                        folders: vec![()],
                    },
                ])),
            }
        }
        fn setup() -> (HeadlessAppContext, WindowHandle<Player>, Data) {
            setup_with(seed(), size(px(1000.), px(1080.)))
        }
        fn setup_with(
            d: Data,
            viewport: gpui::Size<gpui::Pixels>,
        ) -> (HeadlessAppContext, WindowHandle<Player>, Data) {
            let d0 = d.clone();
            let mut app = HeadlessAppContext::with_platform(
                gpui_platform::current_platform(true).text_system(),
                Arc::new(()),
                gpui_platform::current_headless_renderer,
            );
            let win = app
                .open_window(viewport, move |_, cx| {
                    cx.new(|cx| {
                        let mut p = Player {
                            desktop: Some(Desktop {
                                finishing: vec![],
                                page: Page::Setting("Catalogs".into()),
                                data: Some(d0),
                                native_settings: Default::default(),
                                fields: Default::default(),
                                home: Home { complete: true },
                                loading: false,
                                notice: None,
                            }),
                        };
                        settings::catalogs::load(&mut p, cx);
                        p
                    })
                })
                .unwrap();
            app.simulate_window_scale_factor_change(win.into(), 1.);
            check(&mut app, win, |_, _| {});
            (app, win, d)
        }
        fn check(
            app: &mut HeadlessAppContext,
            w: WindowHandle<Player>,
            f: impl FnOnce(&mut Player, &mut Context<Player>),
        ) {
            app.update_window(w.into(), |root, win, cx| {
                root.downcast::<Player>().ok().unwrap().update(cx, f);
                win.draw(cx).clear(cx);
            })
            .unwrap();
        }
        fn wait_idle(app: &mut HeadlessAppContext, w: WindowHandle<Player>) {
            let start = std::time::Instant::now();
            loop {
                app.run_until_parked();
                let mut ready = false;
                check(app, w, |v, _| {
                    let a = v.desktop.as_ref().unwrap();
                    ready = a.native_settings.catalog_writer.as_ref().is_none_or(|lane| {
                        lane.state().is_ok_and(|state| {
                            !state.running && state.sequence == a.native_settings.catalog_writer_seen
                        })
                    });
                });
                if ready {
                    return;
                }
                assert!(
                    start.elapsed() < std::time::Duration::from_secs(8),
                    "catalog writer did not finish"
                );
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }
        fn click(app: &mut HeadlessAppContext, w: WindowHandle<Player>, at: gpui::Point<gpui::Pixels>) {
            raw_click(app, w, at);
            wait_idle(app, w);
        }
        fn raw_click(app: &mut HeadlessAppContext, w: WindowHandle<Player>, at: gpui::Point<gpui::Pixels>) {
            app.update_window(w.into(), |_, win, cx| {
                win.dispatch_event(
                    MouseDownEvent {
                        button: MouseButton::Left,
                        position: at,
                        click_count: 1,
                        ..Default::default()
                    }
                    .to_platform_input(),
                    cx,
                );
                win.dispatch_event(
                    MouseUpEvent {
                        button: MouseButton::Left,
                        position: at,
                        click_count: 1,
                        ..Default::default()
                    }
                    .to_platform_input(),
                    cx,
                );
                win.draw(cx).clear(cx);
            })
            .unwrap();
            app.run_until_parked();
        }
        fn position(key: &str) -> gpui::Point<gpui::Pixels> {
            observed_bounds(key)
                .unwrap_or_else(|| panic!("Missing actual rendered control {key}"))
                .center()
        }
        fn button_position(label: &str) -> gpui::Point<gpui::Pixels> {
            BUTTON_BOUNDS.with_borrow(|m| m[label].center())
        }
        fn start_drag(
            app: &mut HeadlessAppContext,
            w: WindowHandle<Player>,
            from: gpui::Point<gpui::Pixels>,
        ) {
            app.update_window(w.into(), |_, win, cx| {
                win.dispatch_event(
                    MouseDownEvent {
                        button: MouseButton::Left,
                        position: from,
                        click_count: 1,
                        ..Default::default()
                    }
                    .to_platform_input(),
                    cx,
                );
                win.dispatch_event(
                    MouseMoveEvent {
                        position: from + point(px(7.), px(7.)),
                        pressed_button: Some(MouseButton::Left),
                        ..Default::default()
                    }
                    .to_platform_input(),
                    cx,
                );
                assert!(cx.has_active_drag(), "actual GPUI drag began");
                win.draw(cx).clear(cx);
            })
            .unwrap();
        }
        fn finish_drag(app: &mut HeadlessAppContext, w: WindowHandle<Player>, to: gpui::Point<gpui::Pixels>) {
            app.update_window(w.into(), |_, win, cx| {
                win.dispatch_event(
                    MouseMoveEvent {
                        position: to,
                        pressed_button: Some(MouseButton::Left),
                        ..Default::default()
                    }
                    .to_platform_input(),
                    cx,
                );
                win.draw(cx).clear(cx);
                win.dispatch_event(
                    MouseUpEvent {
                        button: MouseButton::Left,
                        position: to,
                        click_count: 1,
                        ..Default::default()
                    }
                    .to_platform_input(),
                    cx,
                );
                assert!(!cx.has_active_drag(), "actual GPUI drag ended");
                win.draw(cx).clear(cx);
            })
            .unwrap();
            wait_idle(app, w);
        }
        fn text_event(app: &mut HeadlessAppContext, w: WindowHandle<Player>, value: &str, marked: bool) {
            use gpui::EntityInputHandler;
            app.update_window(w.into(), |root, win, cx| {
                root.downcast::<Player>().ok().unwrap().update(cx, |v, cx| {
                    if marked {
                        v.replace_and_mark_text_in_range(None, value, None, win, cx);
                    } else {
                        v.replace_text_in_range(None, value, win, cx);
                    }
                });
                win.draw(cx).clear(cx);
            })
            .unwrap();
        }
        fn unmark(app: &mut HeadlessAppContext, w: WindowHandle<Player>) {
            use gpui::EntityInputHandler;
            app.update_window(w.into(), |root, win, cx| {
                root.downcast::<Player>()
                    .ok()
                    .unwrap()
                    .update(cx, |v, cx| v.unmark_text(win, cx));
                win.draw(cx).clear(cx);
            })
            .unwrap();
        }
        fn keys(s: &Snapshot) -> Vec<&str> {
            s.projection
                .rows
                .iter()
                .map(|r| r.definition.key.as_str())
                .collect()
        }
        fn capture(app: &mut HeadlessAppContext, win: WindowHandle<Player>, name: &str) {
            let Some(dir) = std::env::var_os("NUVIO_CATALOG_SYNTHETIC_CAPTURE_DIR") else {
                return;
            };
            clear_observed_bounds();
            check(app, win, |_, cx| cx.notify());
            let frame = app
                .capture_screenshot(win.into())
                .expect("real headless GPUI frame");
            let path = std::path::PathBuf::from(dir).join(format!("{name}.png"));
            frame.save(&path).unwrap();
            println!("synthetic {name} frame {}x{}", frame.width(), frame.height());
            for key in [
                "row:a:movie:a",
                "row:a:movie:b",
                "row:a:movie:c",
                "row:collection_x",
                "row:collection_p",
                "visibility:a:movie:a",
                "drag:a:movie:a",
            ] {
                println!("{name} measured {key}: {:?}", observed_bounds(key));
            }
            println!(
                "{name} measured reset: {:?}",
                BUTTON_BOUNDS.with_borrow(|m| m.get("Reset").copied())
            );
        }

        #[test]
        fn actual_gpui_reset_drag_keyboard_follow_and_pinned_refusal() {
            let (mut app, win, d) = setup();
            let before =
                d.db.get_setting(&profile_setting_key("home_catalog_settings", 2))
                    .unwrap();
            capture(&mut app, win, "mixed");
            click(&mut app, win, button_position("Reset"));
            capture(&mut app, win, "reset");
            check(&mut app, win, |v, _| {
                let s = v
                    .desktop
                    .as_ref()
                    .unwrap()
                    .native_settings
                    .catalogs
                    .as_ref()
                    .unwrap();
                assert_eq!(
                    keys(s),
                    [
                        "a:movie:a",
                        "a:movie:b",
                        "a:movie:c",
                        "collection_x",
                        "collection_p"
                    ]
                );
                assert_eq!(s.projection.rows.iter().filter(|r| r.hero).count(), 2);
                assert!(
                    s.projection
                        .rows
                        .iter()
                        .all(|r| r.enabled && r.custom_title.is_empty())
                );
                assert!(!v.desktop.as_ref().unwrap().home.complete);
            });
            // Real row switch changes visibility. Text enters through the native
            // EntityInputHandler hook while the actual Catalogs title is expanded.
            click(&mut app, win, position("visibility:a:movie:a"));
            check(&mut app, win, |v, _| {
                assert!(
                    !v.desktop
                        .as_ref()
                        .unwrap()
                        .native_settings
                        .catalogs
                        .as_ref()
                        .unwrap()
                        .projection
                        .rows[0]
                        .enabled
                )
            });
            click(&mut app, win, position("visibility:a:movie:a"));
            check(&mut app, win, |v, _| {
                assert!(
                    v.desktop
                        .as_ref()
                        .unwrap()
                        .native_settings
                        .catalogs
                        .as_ref()
                        .unwrap()
                        .projection
                        .rows[0]
                        .enabled
                )
            });
            BUTTON_BOUNDS.with_borrow_mut(|m| m.clear());
            click(&mut app, win, position("title:a:movie:a"));
            check(&mut app, win, |v, _| {
                assert_eq!(
                    v.desktop
                        .as_ref()
                        .unwrap()
                        .native_settings
                        .home_display_editor
                        .as_deref(),
                    Some("a:movie:a")
                )
            });
            assert!(
                !BUTTON_BOUNDS.with_borrow(|m| m.contains_key("Save") || m.contains_key("Cancel")),
                "release has no manual commit controls"
            );
            // Hold the real SQLite connection so the worker cannot complete its first
            // write; 64 rapid committed values must coalesce into the latest draft.
            let held = d.db.conn.lock().unwrap();
            for i in 0..64 {
                text_event(&mut app, win, &format!("Live {i:02}"), false);
            }
            drop(held);
            wait_idle(&mut app, win);
            check(&mut app, win, |v, _| {
                let a = v.desktop.as_ref().unwrap();
                assert_eq!(
                    a.native_settings.catalogs.as_ref().unwrap().projection.rows[0].custom_title,
                    "Live 63"
                );
                assert_eq!(a.fields.home_display_name, "Live 63");
                assert_eq!(
                    a.native_settings.home_display_editor.as_deref(),
                    Some("a:movie:a")
                );
            });
            let before_marked = d.db.get_setting("home_catalog_settings").unwrap();
            text_event(&mut app, win, "編集中", true);
            wait_idle(&mut app, win);
            assert_eq!(
                d.db.get_setting("home_catalog_settings").unwrap(),
                before_marked,
                "intermediate IME not persisted"
            );
            unmark(&mut app, win);
            wait_idle(&mut app, win);
            check(&mut app, win, |v, _| {
                assert_eq!(
                    v.desktop
                        .as_ref()
                        .unwrap()
                        .native_settings
                        .catalogs
                        .as_ref()
                        .unwrap()
                        .projection
                        .rows[0]
                        .custom_title,
                    "編集中"
                )
            });
            // Accepted local edit survives leaving Catalogs before the SQLite writer
            // can complete, and still targets only the originally bound profile.
            let held = d.db.conn.lock().unwrap();
            text_event(&mut app, win, "Leaving", false);
            check(&mut app, win, |v, cx| v.section(Section::Addons, cx));
            drop(held);
            wait_idle(&mut app, win);
            assert_eq!(
                d.native_catalog_settings().unwrap().projection.rows[0].custom_title,
                "Leaving"
            );
            check(&mut app, win, |v, cx| {
                v.desktop.as_mut().unwrap().page = Page::Setting("Catalogs".into());
                settings::catalogs::load(v, cx);
            });
            // Reset is a barrier: earlier accepted title write cannot be replayed after it.
            click(&mut app, win, position("title:a:movie:a"));
            // If reentry retained the old expanded row, open it again.
            let mut expanded = false;
            check(&mut app, win, |v, _| {
                expanded = v
                    .desktop
                    .as_ref()
                    .unwrap()
                    .native_settings
                    .home_display_editor
                    .is_some()
            });
            if !expanded {
                click(&mut app, win, position("title:a:movie:a"));
            }
            let held = d.db.conn.lock().unwrap();
            text_event(&mut app, win, "Before Reset", false);
            raw_click(&mut app, win, button_position("Reset"));
            drop(held);
            wait_idle(&mut app, win);
            check(&mut app, win, |v, _| {
                assert!(
                    v.desktop
                        .as_ref()
                        .unwrap()
                        .native_settings
                        .catalogs
                        .as_ref()
                        .unwrap()
                        .projection
                        .rows
                        .iter()
                        .all(|r| r.custom_title.is_empty())
                )
            });
            let from = position("drag:a:movie:a");
            let to = position("row:a:movie:c");
            start_drag(&mut app, win, from);
            finish_drag(&mut app, win, to);
            check(&mut app, win, |v, _| {
                assert_eq!(
                    keys(
                        v.desktop
                            .as_ref()
                            .unwrap()
                            .native_settings
                            .catalogs
                            .as_ref()
                            .unwrap()
                    ),
                    [
                        "a:movie:b",
                        "a:movie:c",
                        "a:movie:a",
                        "collection_x",
                        "collection_p"
                    ]
                )
            });
            // Focus the actual trailing handle via pointer, then exercise keyboard step.
            click(&mut app, win, position("drag:a:movie:a"));
            app.update_window(win.into(), |_, w, cx| {
                w.dispatch_event(
                    KeyDownEvent {
                        keystroke: Keystroke::parse("up").unwrap(),
                        is_held: false,
                        prefer_character_input: false,
                    }
                    .to_platform_input(),
                    cx,
                );
                w.draw(cx).clear(cx);
            })
            .unwrap();
            wait_idle(&mut app, win);
            check(&mut app, win, |v, _| {
                assert_eq!(
                    keys(
                        v.desktop
                            .as_ref()
                            .unwrap()
                            .native_settings
                            .catalogs
                            .as_ref()
                            .unwrap()
                    ),
                    [
                        "a:movie:b",
                        "a:movie:a",
                        "a:movie:c",
                        "collection_x",
                        "collection_p"
                    ]
                )
            });
            // The same keyed native handle keeps focus through async reorder.
            for (key, expected) in [
                (
                    "down",
                    [
                        "a:movie:b",
                        "a:movie:c",
                        "a:movie:a",
                        "collection_x",
                        "collection_p",
                    ],
                ),
                (
                    "up",
                    [
                        "a:movie:b",
                        "a:movie:a",
                        "a:movie:c",
                        "collection_x",
                        "collection_p",
                    ],
                ),
            ] {
                app.update_window(win.into(), |_, w, cx| {
                    w.dispatch_event(
                        KeyDownEvent {
                            keystroke: Keystroke::parse(key).unwrap(),
                            is_held: false,
                            prefer_character_input: false,
                        }
                        .to_platform_input(),
                        cx,
                    );
                    w.draw(cx).clear(cx);
                })
                .unwrap();
                wait_idle(&mut app, win);
                check(&mut app, win, |v, _| {
                    assert_eq!(
                        keys(
                            v.desktop
                                .as_ref()
                                .unwrap()
                                .native_settings
                                .catalogs
                                .as_ref()
                                .unwrap()
                        ),
                        expected
                    )
                });
            }
            let from = position("drag:a:movie:a");
            let to = position("row:collection_p");
            start_drag(&mut app, win, from);
            finish_drag(&mut app, win, to);
            check(&mut app, win, |v, _| {
                assert_eq!(
                    keys(
                        v.desktop
                            .as_ref()
                            .unwrap()
                            .native_settings
                            .catalogs
                            .as_ref()
                            .unwrap()
                    ),
                    [
                        "a:movie:b",
                        "a:movie:a",
                        "a:movie:c",
                        "collection_x",
                        "collection_p"
                    ]
                )
            });
            let follow = button_position("Follow addons order");
            clear_observed_bounds();
            click(&mut app, win, follow);
            check(&mut app, win, |v, _| {
                let s = v
                    .desktop
                    .as_ref()
                    .unwrap()
                    .native_settings
                    .catalogs
                    .as_ref()
                    .unwrap();
                assert!(s.projection.follow);
                assert_eq!(
                    keys(s),
                    [
                        "collection_p",
                        "a:movie:a",
                        "a:movie:b",
                        "a:movie:c",
                        "collection_x"
                    ]
                );
            });
            clear_observed_bounds();
            check(&mut app, win, |_, cx| cx.notify());
            assert!(
                observed_bounds("drag:a:movie:a").is_none(),
                "follow disables addon row drag"
            );
            let from = position("drag:collection_x");
            clear_observed_bounds();
            start_drag(&mut app, win, from);
            check(&mut app, win, |_, cx| cx.notify());
            assert!(
                observed_bounds("row:a:movie:a").is_none(),
                "follow addon rows collapse during real drag"
            );
            let to = position("block:a:movie:a");
            finish_drag(&mut app, win, to);
            clear_observed_bounds();
            check(&mut app, win, |_, cx| cx.notify());
            assert!(
                observed_bounds("row:a:movie:a").is_some(),
                "addon block restores after drop"
            );
            check(&mut app, win, |v, _| {
                assert_eq!(
                    keys(
                        v.desktop
                            .as_ref()
                            .unwrap()
                            .native_settings
                            .catalogs
                            .as_ref()
                            .unwrap()
                    ),
                    [
                        "collection_p",
                        "collection_x",
                        "a:movie:a",
                        "a:movie:b",
                        "a:movie:c"
                    ]
                )
            });
            assert_eq!(
                d.db.get_setting(&profile_setting_key("home_catalog_settings", 2))
                    .unwrap(),
                before
            );
        }

        #[test]
        fn held_pointer_edge_scroll_and_release_on_real_long_list() {
            let d = seed();
            {
                let mut addons = d.addons.lock().unwrap();
                let manifest = addons[0].manifest.as_mut().unwrap();
                for i in 0..45 {
                    manifest.catalogs.push(Entry {
                        kind: "movie".into(),
                        id: format!("long{i:02}"),
                        name: format!("Long {i:02}"),
                        required: false,
                    });
                }
            }
            d.db.seed(1, json!({"items":[],"followAddonsOrder":false}));
            let (mut app, win, _) = setup_with(d, size(px(1000.), px(640.)));
            let mut start_offset = px(0.);
            let mut pane = None;
            check(&mut app, win, |v, _| {
                let a = v.desktop.as_ref().unwrap();
                let handle = &a.native_settings.catalog_scroll;
                assert!(
                    handle.max_offset().y > px(1000.),
                    "measured substantial scrollable list"
                );
                start_offset = handle.offset().y;
                pane = Some(handle.bounds());
            });
            let pane = pane.unwrap();
            start_drag(&mut app, win, position("drag:a:movie:a"));
            let edge = point(pane.center().x, pane.bottom() - px(6.));
            app.update_window(win.into(), |_, w, cx| {
                w.dispatch_event(
                    MouseMoveEvent {
                        position: edge,
                        pressed_button: Some(MouseButton::Left),
                        ..Default::default()
                    }
                    .to_platform_input(),
                    cx,
                );
                w.draw(cx).clear(cx);
            })
            .unwrap();
            // The pointer remains stationary after the single move. Driving the
            // deterministic GPUI timer must still scroll actual pane content.
            for _ in 0..32 {
                app.advance_clock(std::time::Duration::from_millis(16));
                app.run_until_parked();
            }
            let mut down = start_offset;
            check(&mut app, win, |v, _| {
                down = v
                    .desktop
                    .as_ref()
                    .unwrap()
                    .native_settings
                    .catalog_scroll
                    .offset()
                    .y
            });
            assert!(
                down < start_offset - px(150.),
                "stationary held pointer scrolls: {start_offset:?} -> {down:?}"
            );
            let top = point(pane.center().x, pane.top() + px(6.));
            app.update_window(win.into(), |_, w, cx| {
                w.dispatch_event(
                    MouseMoveEvent {
                        position: top,
                        pressed_button: Some(MouseButton::Left),
                        ..Default::default()
                    }
                    .to_platform_input(),
                    cx,
                );
                w.draw(cx).clear(cx);
            })
            .unwrap();
            for _ in 0..8 {
                app.advance_clock(std::time::Duration::from_millis(16));
                app.run_until_parked();
            }
            let mut up = down;
            check(&mut app, win, |v, _| {
                up = v
                    .desktop
                    .as_ref()
                    .unwrap()
                    .native_settings
                    .catalog_scroll
                    .offset()
                    .y
            });
            assert!(up > down && up <= px(0.), "top edge scrolls toward start");
            clear_observed_bounds();
            let mut selected = None;
            let mut expected = Vec::new();
            check(&mut app, win, |_, cx| {
                cx.notify();
            });
            check(&mut app, win, |v, _| {
                let a = v.desktop.as_ref().unwrap();
                let snapshot = a.native_settings.catalogs.as_ref().unwrap();
                expected = keys(snapshot).into_iter().map(str::to_owned).collect();
                for r in &snapshot.projection.rows {
                    if r.definition.key == "a:movie:a" || r.definition.pinned {
                        continue;
                    }
                    if let Some(b) = observed_bounds(&format!("row:{}", r.definition.key)) {
                        let center = b.center();
                        if center.y > pane.top() + px(10.) && center.y < pane.bottom() - px(10.) {
                            selected = Some((r.definition.key.clone(), center));
                            break;
                        }
                    }
                }
            });
            let (target, pos) = selected.expect("actual visible later drop target");
            let from = expected.iter().position(|k| k == "a:movie:a").unwrap();
            let to = expected.iter().position(|k| k == &target).unwrap();
            let key = expected.remove(from);
            expected.insert(to, key);
            finish_drag(&mut app, win, pos);
            let mut released = px(0.);
            check(&mut app, win, |v, _| {
                let a = v.desktop.as_ref().unwrap();
                assert_eq!(
                    keys(a.native_settings.catalogs.as_ref().unwrap()),
                    expected.iter().map(String::as_str).collect::<Vec<_>>()
                );
                assert!(a.native_settings.catalog_drag.is_none());
                released = a.native_settings.catalog_scroll.offset().y;
            });
            for _ in 0..16 {
                app.advance_clock(std::time::Duration::from_millis(16));
                app.run_until_parked();
            }
            check(&mut app, win, |v, _| {
                assert_eq!(
                    v.desktop
                        .as_ref()
                        .unwrap()
                        .native_settings
                        .catalog_scroll
                        .offset()
                        .y,
                    released,
                    "no scroll after release"
                )
            });
            println!(
                "actual long-list held edge: {start_offset:?} -> {down:?} -> {up:?}, drop {target}, released offset {released:?}"
            );
        }

        #[test]
        fn finishing_barrier_drains_real_sqlite_without_ui_ack_and_releases_on_error() {
            let (mut app, win, d) = setup();
            click(&mut app, win, position("title:a:movie:a"));
            let held = d.db.conn.lock().unwrap();
            text_event(&mut app, win, "Durable before Home", false);
            // More writes than the old bounded result channel; no UI acknowledgement
            // will be polled once the held database connection is released.
            for _ in 0..12 {
                raw_click(&mut app, win, position("visibility:a:movie:b"));
            }
            let mut barriers = Vec::new();
            check(&mut app, win, |v, cx| {
                let a = v.desktop.as_mut().unwrap();
                assert!(
                    !a.home.complete,
                    "accepted edit invalidates Home before acknowledgement"
                );
                barriers = std::mem::take(&mut a.finishing);
                assert_eq!(
                    barriers.len(),
                    1,
                    "all accepted commands share one elected worker barrier"
                );
                v.section(Section::Addons, cx);
            });
            // Mimic ordinary root removal: the weak entity may no longer be valid
            // and no foreground event loop is driven between release and completion.
            app.update_window(win.into(), |_, w, _| w.remove_window())
                .unwrap();
            drop(held);
            let d0 = d.clone();
            let (tx, rx) = std::sync::mpsc::channel();
            let reader = std::thread::spawn(move || {
                futures::executor::block_on(futures::future::join_all(barriers));
                tx.send(d0.native_catalog_settings().unwrap()).unwrap();
            });
            let snapshot = rx
                .recv_timeout(std::time::Duration::from_secs(8))
                .expect("finishing barrier must not depend on UI acknowledgement");
            reader.join().unwrap();
            assert_eq!(
                snapshot
                    .projection
                    .rows
                    .iter()
                    .find(|r| r.definition.key == "a:movie:a")
                    .unwrap()
                    .custom_title,
                "Durable before Home"
            );
            assert!(
                !snapshot
                    .projection
                    .rows
                    .iter()
                    .find(|r| r.definition.key == "a:movie:b")
                    .unwrap()
                    .enabled
            );
            drop(app);

            let (mut app, win, d) = setup();
            click(&mut app, win, position("title:a:movie:a"));
            d.db.seed(
                1,
                json!({"items":[{"key":"a:movie:a","customTitle":"External winner","order":0}]}),
            );
            let exact = d.db.get_setting("home_catalog_settings").unwrap();
            text_event(&mut app, win, "Stale title", false);
            let mut barriers = Vec::new();
            check(&mut app, win, |v, _| {
                barriers = std::mem::take(&mut v.desktop.as_mut().unwrap().finishing)
            });
            let (tx, rx) = std::sync::mpsc::channel();
            let reader = std::thread::spawn(move || {
                futures::executor::block_on(futures::future::join_all(barriers));
                tx.send(()).unwrap();
            });
            rx.recv_timeout(std::time::Duration::from_secs(8))
                .expect("failed CAS must release finishing barrier");
            reader.join().unwrap();
            assert_eq!(d.db.get_setting("home_catalog_settings").unwrap(), exact);
            wait_idle(&mut app, win);
            check(&mut app, win, |v, _| {
                assert!(
                    v.desktop
                        .as_ref()
                        .unwrap()
                        .notice
                        .as_ref()
                        .is_some_and(|s| s.contains("changed"))
                )
            });
        }

        #[test]
        fn drag_snapshot_stale_reset_profile_and_locked_source() {
            let (mut app, win, d) = setup();
            click(&mut app, win, button_position("Reset"));
            let from = position("drag:a:movie:a");
            let to = position("row:a:movie:c");
            start_drag(&mut app, win, from);
            d.db.seed(
                1,
                json!({"heroEnabled":false,"items":[{"key":"a:movie:a","customTitle":"External","order":0}]}),
            );
            let after = d.db.get_setting("home_catalog_settings").unwrap();
            finish_drag(&mut app, win, to);
            assert_eq!(d.db.get_setting("home_catalog_settings").unwrap(), after);
            check(&mut app, win, |v, _| {
                assert!(
                    v.desktop
                        .as_ref()
                        .unwrap()
                        .notice
                        .as_ref()
                        .is_some_and(|s| s.contains("changed"))
                )
            });
            click(&mut app, win, button_position("Reset"));
            assert_eq!(
                d.db.get_setting("home_catalog_settings").unwrap(),
                after,
                "stale reset also refused"
            );
            check(&mut app, win, settings::catalogs::load);
            let old = d.db.get_setting("home_catalog_settings").unwrap();
            let sibling =
                d.db.get_setting(&profile_setting_key("home_catalog_settings", 2))
                    .unwrap();
            check(&mut app, win, |v, _| {
                v.desktop.as_mut().unwrap().data = Some(Data {
                    profile: 2,
                    ..d.clone()
                })
            });
            // Stale rendered snapshot is unbound and no new Reset/control can operate.
            assert_eq!(d.db.get_setting("home_catalog_settings").unwrap(), old);
            assert_eq!(
                d.db.get_setting(&profile_setting_key("home_catalog_settings", 2))
                    .unwrap(),
                sibling
            );
        }
    }
}
