//! A Home with more rows and cards than are drawn at a time (`near.rs`).
use super::*;

const ROWS: usize = 14;
const CARDS: usize = 24;

/// An addon with `ROWS` catalogs of `CARDS` titles.
fn addon() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    // It ends with the test's process.
    std::thread::spawn(move || {
        for mut conn in listener.incoming().flatten() {
            let mut asked = String::new();
            let mut reader = BufReader::new(&conn);
            let _ = reader.read_line(&mut asked);
            let mut line = String::new();
            while reader.read_line(&mut line).unwrap_or(0) > 0 && !line.trim().is_empty() {
                line.clear();
            }
            let path = asked.split_whitespace().nth(1).unwrap_or_default();
            let name = path
                .trim_end_matches(".json")
                .rsplit('/')
                .next()
                .unwrap_or_default();
            let body = if path == "/manifest.json" {
                let catalog =
                    |n| serde_json::json!({"type":"movie","id":format!("c{n}"),"name":format!("Row {n}")});
                serde_json::json!({"id":"fixture.long","name":"Long","version":"1.0.0","types":["movie"],
                    "resources":["catalog","meta"],"catalogs":(0..ROWS).map(catalog).collect::<Vec<_>>()})
            } else if path.starts_with("/catalog/") {
                let title = |n| serde_json::json!({"id":format!("{name}-{n}"),"type":"movie","name":format!("Title {n}")});
                serde_json::json!({"metas":(0..CARDS).map(title).collect::<Vec<_>>()})
            } else {
                serde_json::json!({"meta":{"id":name,"type":"movie","name":name}})
            };
            let body = body.to_string();
            let _ = write!(
                conn,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    base
}

#[test]
#[ignore = "real native rendering with loopback rows; run tools/verify-desktop.sh"]
fn real_desktop_arrows_and_wheel_reach_all_of_a_long_home() {
    use nuvio_trackers::{WatchProgressEntry, WatchProgressState};
    let base = PathBuf::from(std::env::var_os("NUVIO_APP_SMOKE_DIR").expect("Use verify-desktop.sh"));
    let cfg = base.join("long-home");
    std::fs::create_dir_all(&cfg).unwrap();
    let server = addon();
    let host = Host::configured(&cfg, "", "").unwrap();
    let data = rt().block_on(host.select(1, "")).unwrap();
    let install = data.addons();
    rt().block_on(install.install(&data.client, &format!("{server}/manifest.json"), true))
        .unwrap();
    data.set_native_home(services::settings::HomeSetting::HeroEnabled(false))
        .unwrap();
    let folder = |n| serde_json::json!({"id":format!("f{n}"),"title":format!("Folder {n}"),"sources":[]});
    let folders: Vec<_> = (0..CARDS).map(folder).collect();
    let collections = serde_json::json!([{"id":"long","title":"Long collection","folders":folders}]);
    let key = nuvio_storage::profile_setting_key("collections_json", 1);
    data.db.set_setting(&key, &collections.to_string()).unwrap();
    let mut progress = WatchProgressState::default();
    let when = services::now();
    for i in 0..CARDS {
        let id = format!("w{i}");
        let mut row = WatchProgressEntry::new("movie", &id, "movie", &id, &format!("Watched {i}"));
        row.last_updated_epoch_ms = when - 5_000 * i as i64;
        row.last_position_ms = 30_000;
        row.duration_ms = 120_000;
        progress.apply_playback(row, false);
    }
    data.db
        .update_watch_progress(1, |_| (Some(progress.encode()), ()))
        .unwrap();

    let mut app = HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        Arc::new(crate::assets::Assets),
        gpui_platform::current_headless_renderer,
    );
    app.update(|cx| crate::assets::load_fonts(cx));
    let win = app
        .open_window(size(px(1280.), px(720.)), move |w, cx| {
            cx.new(|cx| {
                let mut view = Player::new(w, cx);
                view.start_host(move || Host::configured(&cfg, "", ""), cx);
                view
            })
        })
        .unwrap();
    app.simulate_window_scale_factor_change(win.into(), 1.0);
    app.update_window(win.into(), |_, w, cx| {
        w.activate_window();
        w.simulate_mouse_move(gpui::point(px(1270.), px(700.)), cx);
    })
    .unwrap();
    wait(&mut app, win, "every row", |v| {
        v.desktop.as_ref().is_some_and(|a| {
            !a.loading
                && !a.home.feed.loading
                && a.rails.len() == ROWS
                && a.home.continue_rows.items.len() == CARDS
        })
    });
    let draw = |app: &mut HeadlessAppContext| {
        app.update_window(win.into(), |_, w, cx| w.draw(cx).clear(cx))
            .unwrap();
        app.run_until_parked();
    };
    // What has the focus, where its middle is, and how far the page is scrolled.
    let chosen = |app: &mut HeadlessAppContext| {
        app.update_window(win.into(), |root, w, cx| {
            let v = root.downcast::<Player>().ok().unwrap().read(cx);
            let a = v.desktop.as_ref().unwrap();
            let id = a.spatial.selected(w).unwrap_or_default();
            // A title is known by its own id, and what else there is by all of it.
            let id = id
                .strip_prefix("card:")
                .map_or(id.as_str(), |card| card.rsplit(':').next().unwrap());
            let at = a.spatial.focused_center(w).unwrap_or_default();
            (id.to_owned(), at, a.home.scroll.offset().y)
        })
        .unwrap()
    };
    let press = |app: &mut HeadlessAppContext, key: &'static str| {
        app.update_window(win.into(), |_, w, cx| {
            w.dispatch_keystroke(gpui::Keystroke::parse(key).unwrap(), cx)
        })
        .unwrap();
        draw(app);
    };
    // Until the lists have come to rest.
    let settle = |app: &mut HeadlessAppContext| {
        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(700) {
            draw(app);
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    // One press leads to each of these. The next one may not wait for the list to get there.
    let walk = |app: &mut HeadlessAppContext, key: &'static str, ids: Vec<String>| {
        for id in ids {
            press(app, key);
            let start = Instant::now();
            let before = |app: &mut HeadlessAppContext| chosen(app).0 != id;
            while before(app) && start.elapsed() < Duration::from_secs(1) {
                draw(app);
            }
            assert_eq!(chosen(app).0, id, "after {key}");
        }
        settle(app);
        let (id, at, _) = chosen(app);
        let window = gpui::Bounds::new(Default::default(), size(px(1280.), px(720.)));
        assert!(window.contains(&at), "{id} is at {at:?}");
    };
    let ids = |numbers: &mut dyn Iterator<Item = usize>, name: &dyn Fn(usize) -> String| {
        numbers.map(name).collect::<Vec<_>>()
    };
    settle(&mut app);

    let watched = |n| format!("continue:0:w{n}");
    let title = |n| format!("c{n}-0");
    let folder = |n| format!("folder:1:long:f{n}");
    walk(&mut app, "down", vec![watched(0)]);
    walk(&mut app, "right", ids(&mut (1..CARDS), &watched));
    walk(&mut app, "left", ids(&mut (0..CARDS - 1).rev(), &watched));
    walk(&mut app, "down", ids(&mut (0..ROWS), &title));
    walk(
        &mut app,
        "right",
        ids(&mut (1..CARDS), &|n| format!("c{}-{n}", ROWS - 1)),
    );
    walk(
        &mut app,
        "left",
        ids(&mut (0..CARDS - 1).rev(), &|n| format!("c{}-{n}", ROWS - 1)),
    );
    walk(&mut app, "down", vec![folder(0)]);
    walk(&mut app, "right", ids(&mut (1..CARDS), &folder));
    walk(&mut app, "left", ids(&mut (0..CARDS - 1).rev(), &folder));
    walk(&mut app, "up", ids(&mut (8..ROWS).rev(), &title));

    // Returned to, the page is where it was.
    let left = chosen(&mut app);
    press(&mut app, "enter");
    wait(
        &mut app,
        win,
        "the title's page",
        |v| matches!(&v.desktop.as_ref().unwrap().page, Page::Details(meta) if meta.id == "c8-0"),
    );
    settle(&mut app);
    action(&mut app, win, |v, cx| v.back_screen(cx));
    settle(&mut app);
    assert_eq!(chosen(&mut app), left);
    walk(&mut app, "up", ids(&mut (0..8).rev(), &title));

    // The wheel leads past rows that are not drawn, and what has the focus is not drawn any more.
    let length = |app: &mut HeadlessAppContext| action(app, win, |v, _| v.app().home.scroll.max_offset().y);
    let all = length(&mut app);
    for by in [-300., 300.] {
        for _ in 0..40 {
            let turned = gpui::PlatformInput::Scroll(gpui::ScrollEvent {
                position: gpui::point(px(640.), px(500.)),
                delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(by))),
                ..Default::default()
            });
            app.update_window(win.into(), |_, w, cx| w.dispatch_event(turned, cx))
                .unwrap();
            draw(&mut app);
            assert_eq!(length(&mut app), all, "the page has another length");
        }
        let end = if by < 0. { -all } else { px(0.) };
        assert_eq!(chosen(&mut app).2, end);
        press(&mut app, "down");
        settle(&mut app);
        let (id, at, _) = chosen(&mut app);
        assert!(!id.is_empty() && !id.starts_with("nav:"));
        assert!(at.y > px(0.) && at.y < px(720.), "{id} is at {at:?}");
    }

    // Below the eighth card is one beyond the window's edge: its row and the page both go to it.
    action(&mut app, win, |v, _| v.app().spatial.forget_rows());
    for _ in 0..7 {
        press(&mut app, "right");
        settle(&mut app);
    }
    for _ in 0..6 {
        let (before, ..) = chosen(&mut app);
        press(&mut app, "down");
        settle(&mut app);
        let (id, at, _) = chosen(&mut app);
        assert_ne!(id, before);
        let window = gpui::Bounds::new(Default::default(), size(px(1280.), px(720.)));
        assert!(window.contains(&at), "{id} is at {at:?}");
    }
}
