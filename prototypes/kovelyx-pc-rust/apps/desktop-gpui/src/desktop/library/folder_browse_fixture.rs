use super::*;
use crate::services::Host;
use gpui::{HeadlessAppContext, WindowHandle, size};
use std::{
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

fn action<R>(
    app: &mut HeadlessAppContext,
    win: WindowHandle<Player>,
    f: impl FnOnce(&mut Player, &mut Context<Player>) -> R,
) -> R {
    app.update_window(win.into(), |v, _, cx| {
        v.downcast::<Player>().ok().unwrap().update(cx, f)
    })
    .unwrap()
}

fn wait(app: &mut HeadlessAppContext, win: WindowHandle<Player>, f: impl Fn(&Desktop) -> bool) {
    let start = Instant::now();
    loop {
        app.run_until_parked();
        if action(app, win, |p, _| f(p.app())) {
            break;
        }
        assert!(
            start.elapsed() < Duration::from_secs(8),
            "Folder did not settle: {:?}",
            action(app, win, |p, _| p.app().notice.clone())
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn click(app: &mut HeadlessAppContext, win: WindowHandle<Player>, name: &str) {
    app.update_window(win.into(), |_, w, cx| {
        TMDB_FIXTURE_BOUNDS.with_borrow_mut(|seen| seen.clear());
        w.draw(cx).clear(cx);
        let point = tmdb_fixture_position(name);
        assert!(
            point.y >= px(0.) && point.y < w.viewport_size().height,
            "{name} outside viewport"
        );
        w.simulate_mouse_move(point, cx);
        w.draw(cx).clear(cx);
        w.dispatch_event(
            gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                button: gpui::MouseButton::Left,
                position: point,
                modifiers: Default::default(),
                click_count: 1,
                first_mouse: false,
            }),
            cx,
        );
        w.dispatch_event(
            gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                button: gpui::MouseButton::Left,
                position: point,
                modifiers: Default::default(),
                click_count: 1,
            }),
            cx,
        );
    })
    .unwrap()
}

#[test]
#[ignore = "requires isolated native rendering and explicit loopback addon; use verify-desktop.sh"]
fn real_desktop_collection_rows_view_all_exact_source() {
    let scratch =
        std::path::PathBuf::from(std::env::var_os("NUVIO_APP_SMOKE_DIR").expect("Use verify-desktop.sh"));
    assert_eq!(
        std::env::var_os("XDG_CONFIG_HOME").map(std::path::PathBuf::from),
        Some(scratch.join("config"))
    );
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let paths = Arc::new(Mutex::new(Vec::new()));
    let record = paths.clone();
    let done = Arc::new(AtomicBool::new(false));
    let quit = done.clone();
    struct Stop(Arc<AtomicBool>, Option<std::thread::JoinHandle<()>>);
    impl Drop for Stop {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Release);
            if let Some(worker) = self.1.take() {
                let _ = worker.join();
            }
        }
    }
    let worker = std::thread::spawn(move || {
        while !quit.load(Ordering::Acquire) {
            let Ok((mut socket, _)) = listener.accept() else {
                std::thread::sleep(Duration::from_millis(5));
                continue;
            };
            socket.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            let mut reader = BufReader::new(&socket);
            let mut request = String::new();
            if reader.read_line(&mut request).unwrap_or_default() == 0 {
                continue;
            }
            let target = request.split_whitespace().nth(1).unwrap();
            loop {
                let mut header = String::new();
                if reader.read_line(&mut header).unwrap_or_default() == 0 || header.trim().is_empty() {
                    break;
                }
            }
            record.lock().unwrap().push(target.to_owned());
            let (status, body) = match target {
                "/manifest.json" => (
                    "200 OK",
                    r#"{"id":"fixture.folder","name":"Folder sources","version":"1.0.0","resources":["catalog","meta"],"types":["movie"],"catalogs":[{"type":"movie","id":"alpha","name":"First Shelf"},{"type":"movie","id":"beta","name":"Second Shelf","extra":[{"name":"genre","isRequired":true,"options":["Drama","Comedy"]},{"name":"skip"}]}]}"#,
                ),
                "/catalog/movie/alpha.json" => (
                    "200 OK",
                    r#"{"metas":[{"id":"tt0000001","type":"movie","name":"Only First Shelf"}]}"#,
                ),
                "/catalog/movie/beta/genre=Drama.json" => (
                    "200 OK",
                    r#"{"metas":[{"id":"tt0000002","type":"movie","name":"Visible Drama"},{"id":"tt0000099","type":"movie","name":"Future Drama","released":"2099-12-01T00:00:00Z"}]}"#,
                ),
                "/catalog/movie/beta/genre=Drama&skip=2.json" => (
                    "200 OK",
                    r#"{"metas":[{"id":"tt0000003","type":"movie","name":"More Drama"}]}"#,
                ),
                "/catalog/movie/beta/genre=Drama&skip=3.json" => ("200 OK", r#"{"metas":[]}"#),
                "/meta/movie/tt0000003.json" => (
                    "200 OK",
                    r#"{"meta":{"id":"tt0000003","type":"movie","name":"More Drama"}}"#,
                ),
                _ => ("404 Not Found", "{}"),
            };
            let _ = write!(
                socket,
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    let _stop = Stop(done, Some(worker));
    let db = Arc::new(nuvio_storage::Database::open_in_memory().unwrap());
    let host = Host::Local(db.clone());
    let data = rt().block_on(host.select(1, "")).unwrap();
    let other = crate::services::library::test_profile_data(db, 2).unwrap();
    rt().block_on(
        data.addons()
            .install(&data.client, &format!("{origin}/manifest.json"), true),
    )
    .unwrap();
    data.set_native_home(services::settings::HomeSetting::HideUnreleased(true))
        .unwrap();
    data.set_native_home(services::settings::HomeSetting::ShowCatalogType(false))
        .unwrap();
    let initial = r#"[{"id":"collection","title":"Local Rows","viewMode":"ROWS","folders":[{"id":"folder","title":"Folder","sources":[{"provider":"addon","addonId":"fixture.folder","type":"movie","catalogId":"alpha"},{"provider":"addon","addonId":"fixture.folder","type":"movie","catalogId":"beta","genre":"Drama"}]}]}]"#;
    let key = nuvio_storage::profile_setting_key("collections_json", data.profile);
    data.db.set_setting(&key, initial).unwrap();
    assert!(other.collections().unwrap().is_empty());

    let mut app = HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        Arc::new(crate::assets::Assets),
        gpui_platform::current_headless_renderer,
    );
    app.update(|cx| crate::assets::load_fonts(cx));
    let win = app
        .open_window(size(px(1150.), px(1000.)), move |w, cx| {
            cx.new(|cx| {
                let mut p = Player::new(w, cx);
                p.start_host(move || Ok(host), cx);
                p
            })
        })
        .unwrap();
    app.simulate_window_scale_factor_change(win.into(), 1.);
    wait(&mut app, win, |a| a.data.is_some() && !a.loading);
    let collection = data.collections().unwrap().remove(0);
    action(&mut app, win, move |v, cx| {
        let folder = collection.folders[0].clone();
        v.open_collection_folder(&collection, &folder, cx)
    });
    // The titles of the page's sources, once all of them are there.
    fn loaded(a: &Desktop) -> Option<(&str, Vec<(&str, usize)>)> {
        let Page::LibraryExtras(Screen::Folder(folder)) = &a.page else {
            return None;
        };
        let (title, tabs) = folder.fixture();
        let ready = tabs.iter().all(|(_, titles, loading)| *titles != 0 && !loading);
        ready.then(|| {
            (
                title,
                tabs.into_iter().map(|(name, titles, _)| (name, titles)).collect(),
            )
        })
    }
    let rows =
        |a: &Desktop| loaded(a) == Some(("Folder", vec![("First Shelf", 1), ("Second Shelf · Drama", 1)]));
    wait(&mut app, win, rows);
    let expand = |v: &mut Player, cx: &mut Context<Player>| v.open_folder_row(1, cx);
    let expanded = |a: &Desktop| {
        let page = "Second Shelf · Drama";
        loaded(a) == Some((page, vec![(page, 2)]))
    };
    assert!(paths.lock().unwrap().iter().all(|p| !p.contains("skip=")));
    action(&mut app, win, expand);
    // The window has room for more, so the next pages follow until the source has no more. Each
    // begins where the source said, without counting the title that is not out yet.
    app.update_window(win.into(), |_, w, cx| w.draw(cx).clear(cx))
        .unwrap();
    wait(&mut app, win, expanded);
    click(&mut app, win, "item-1");
    wait(
        &mut app,
        win,
        |a| matches!(&a.page, Page::Details(m) if m.id == "tt0000003"),
    );
    action(&mut app, win, |v, cx| v.back_screen(cx));
    wait(&mut app, win, expanded);
    action(&mut app, win, |v, cx| v.back_screen(cx));
    wait(&mut app, win, rows);
    let before = paths.lock().unwrap().clone();
    data.db
        .set_setting(&key, &initial.replace("Drama", "Comedy"))
        .unwrap();
    action(&mut app, win, expand);
    wait(&mut app, win, |a| {
        a.notice.as_deref().is_some_and(|n| n.contains("folder changed"))
    });
    assert_eq!(*paths.lock().unwrap(), before);
    assert_eq!(
        before
            .iter()
            .filter(|p| p.contains("skip="))
            .map(String::as_str)
            .collect::<Vec<_>>(),
        [
            "/catalog/movie/beta/genre=Drama&skip=2.json",
            "/catalog/movie/beta/genre=Drama&skip=3.json",
        ]
    );
    assert!(other.collections().unwrap().is_empty());
}
