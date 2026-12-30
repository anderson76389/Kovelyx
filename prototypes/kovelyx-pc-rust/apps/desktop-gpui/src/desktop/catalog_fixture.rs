//! Real GPUI and the real Rust addon client, using only disposable SQLite and loopback HTTP.
use super::*;
use gpui::{Bounds, HeadlessAppContext, Pixels, WindowHandle, point, px, size};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};
thread_local! {
    static CATALOG_HITS: std::cell::RefCell<std::collections::BTreeMap<usize, Bounds<Pixels>>> = Default::default();
}

pub(super) fn catalog_hit(tile: gpui::Stateful<gpui::Div>, index: usize) -> gpui::Stateful<gpui::Div> {
    tile.relative().child(
        gpui::canvas(
            move |_, _, _| (),
            move |bounds, _, _, _| {
                CATALOG_HITS.with_borrow_mut(|hits| hits.insert(index, bounds));
            },
        )
        .absolute()
        .inset_0(),
    )
}

thread_local! {
    static ADDON_DELETE_HITS: std::cell::RefCell<std::collections::BTreeMap<&'static str, Bounds<Pixels>>> = Default::default();
}

pub(super) fn addon_delete_hit(
    tile: gpui::Stateful<gpui::Div>,
    key: &'static str,
) -> gpui::Stateful<gpui::Div> {
    tile.relative().child(
        gpui::canvas(
            move |_, _, _| (),
            move |bounds, _, _, _| {
                ADDON_DELETE_HITS.with_borrow_mut(|hits| hits.insert(key, bounds));
            },
        )
        .absolute()
        .inset_0(),
    )
}

struct Server {
    base: String,
    paths: Arc<Mutex<Vec<String>>>,
    stop: Arc<AtomicBool>,
    worker: Option<std::thread::JoinHandle<()>>,
    allow_page: Arc<AtomicBool>,
}
impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(worker) = self.worker.take() {
            worker.join().unwrap()
        }
    }
}
impl Server {
    fn new() -> Self {
        Self::with_paging(false)
    }
    fn with_paging(paged: bool) -> Self {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        l.set_nonblocking(true).unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        let origin = base.clone();
        let paths = Arc::new(Mutex::new(Vec::<String>::new()));
        let records = paths.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let running = stop.clone();
        let allow_page = Arc::new(AtomicBool::new(!paged));
        let can_page = Arc::clone(&allow_page);
        let worker = std::thread::spawn(move || {
            let rgba = image::RgbaImage::from_pixel(120, 180, image::Rgba([82, 151, 196, 255]));
            let mut poster = std::io::Cursor::new(Vec::new());
            rgba.write_to(&mut poster, image::ImageFormat::Png).unwrap();
            let poster = poster.into_inner();
            while !running.load(Ordering::Relaxed) {
                let Ok((mut conn, _)) = l.accept() else {
                    std::thread::sleep(Duration::from_millis(5));
                    continue;
                };
                conn.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
                let mut line = String::new();
                if BufReader::new(&conn).read_line(&mut line).is_err() {
                    continue;
                }
                let path = line.split_whitespace().nth(1).unwrap_or_default();
                records.lock().unwrap().push(path.into());
                let json = |id: &str, title: &str, tracking: bool| {
                    serde_json::json!({
                    "id":id,"name":title,"version":"1.0.0",
                    "resources":if tracking{vec!["player"]}else{vec!["catalog","meta"]},
                    "types":["movie"],
                    "catalogs":if tracking{vec![]}else{vec![serde_json::json!({"type":"movie","id":"featured","name":"Featured",
                       "extra":[{"name":"search"},{"name":"skip"},{"name":"genre","options":["Drama","Comedy"]}]})]}
                }).to_string()
                };
                // One recoverable provider failure, only on the explicit scenario.
                if path.contains("search=retryable")
                    && records
                        .lock()
                        .unwrap()
                        .iter()
                        .filter(|p| p.contains("search=retryable"))
                        .count()
                        == 1
                {
                    let _ = write!(
                        conn,
                        "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    );
                    continue;
                }
                let data = if path == "/manifest.json" {
                    json("fixture.search", "Fixture catalog", false).into_bytes()
                } else if path == "/delete-fixture/manifest.json" {
                    serde_json::json!({
                        "id":"fixture.nav","name":"Fixture catalog","version":"1.0.0",
                        "resources":["catalog","meta","stream"],"types":["movie","series"],
                        "catalogs":[{"type":"movie","id":"featured","name":"Featured"}]
                    })
                    .to_string()
                    .into_bytes()
                } else if path == "/tracking/manifest.json" {
                    json("fixture.tracking", "Fixture tracking", true).into_bytes()
                } else if path == "/poster.png" {
                    poster.clone()
                } else if path.contains("search=") && !path.contains("search=owl") {
                    br#"{"metas":[]}"#.to_vec()
                } else if paged && path.starts_with("/meta/movie/tt") {
                    let id = path.trim_start_matches("/meta/movie/").trim_end_matches(".json");
                    serde_json::json!({"meta":{"id":id,"type":"movie","name":format!("Fixture Title {id}")}})
                        .to_string()
                        .into_bytes()
                } else if paged && path.starts_with("/catalog/movie/featured") {
                    let skip = path
                        .split("skip=")
                        .nth(1)
                        .and_then(|value| value.trim_end_matches(".json").parse::<u32>().ok())
                        .unwrap_or_default();
                    if skip == 40 && !can_page.load(Ordering::Relaxed) {
                        let _ = write!(
                            conn,
                            "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        );
                        continue;
                    }
                    // First page 40 raw. The second overlaps exactly one title. Subsequent
                    // pages repeat a title to exercise the finite duplicate budget.
                    let ids: Vec<_> = match skip {
                        0 => (1..=40).collect(),
                        40 => (40..=60).collect(),
                        _ => vec![60],
                    };
                    serde_json::json!({"metas":ids.into_iter().map(|n| serde_json::json!({"id":format!("tt{n:07}"),"type":"movie","name":format!("Fixture Title {n:02}")})).collect::<Vec<_>>()}).to_string().into_bytes()
                } else if path.starts_with("/catalog/movie/featured") {
                    let title = if path.contains("search=owl") {
                        "Owl in the Forest"
                    } else {
                        "Fixture movie"
                    };
                    serde_json::json!({"metas":[{"id":"tt0000001","type":"movie","name":title,"poster":format!("{origin}/poster.png")}]}).to_string().into_bytes()
                } else {
                    b"{}".to_vec()
                };
                let kind = if path == "/poster.png" {
                    "image/png"
                } else {
                    "application/json"
                };
                let _ = write!(
                    conn,
                    "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    data.len()
                );
                let _ = conn.write_all(&data);
            }
        });
        Self {
            base,
            paths,
            stop,
            worker: Some(worker),
            allow_page,
        }
    }
    fn queried(&self, fragment: &str) -> bool {
        self.paths.lock().unwrap().iter().any(|r| r.contains(fragment))
    }
}
fn action<R>(
    app: &mut HeadlessAppContext,
    win: WindowHandle<Player>,
    call: impl FnOnce(&mut Player, &mut Context<Player>) -> R,
) -> R {
    app.update_window(win.into(), |root, _, cx| {
        root.downcast::<Player>().ok().unwrap().update(cx, call)
    })
    .unwrap()
}
fn wait(
    app: &mut HeadlessAppContext,
    win: WindowHandle<Player>,
    label: &str,
    condition: impl Fn(&mut Desktop) -> bool,
) {
    let start = Instant::now();
    loop {
        app.run_until_parked();
        if action(app, win, |v, _| condition(v.app())) {
            return;
        }
        assert!(start.elapsed() < Duration::from_secs(10), "Timed out: {label}");
        std::thread::sleep(Duration::from_millis(8));
    }
}
fn draw(app: &mut HeadlessAppContext, win: WindowHandle<Player>) {
    app.update_window(win.into(), |_, w, cx| w.draw(cx).clear(cx))
        .unwrap();
}

#[test]
#[ignore = "run tools/verify-desktop.sh with Vulkan/real fonts"]
fn real_desktop_addon_delete_dialog() {
    let scratch = PathBuf::from(std::env::var_os("NUVIO_APP_SMOKE_DIR").expect("Use verify-desktop.sh"));
    let root = scratch.join(format!("addon-delete-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    let server = Server::new();
    let url = format!("{}/delete-fixture/manifest.json", server.base);
    let data = rt()
        .block_on(Host::configured(&root, "", "").unwrap().select(1, ""))
        .unwrap();
    let mut app = HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        Arc::new(crate::assets::Assets),
        gpui_platform::current_headless_renderer,
    );
    app.update(|cx| crate::assets::load_fonts(cx));
    let win = app
        .open_window(size(px(1024.), px(860.)), |w, cx| {
            cx.new(|cx| {
                let mut v = Player::new(w, cx);
                v.start_host(move || Host::configured(&root, "", ""), cx);
                v
            })
        })
        .unwrap();
    app.simulate_window_scale_factor_change(win.into(), 1.0);
    wait(&mut app, win, "local test profile", |a| {
        a.data.is_some() && !a.loading
    });
    action(&mut app, win, |v, cx| v.section(Section::Addons, cx));
    wait(&mut app, win, "Addons page", |a| !a.loading);
    action(&mut app, win, |v, cx| {
        v.app().fields.addon = url.clone();
        v.install(cx);
    });
    wait(&mut app, win, "one real addon installed", |a| {
        !a.loading && a.addons.len() == 1
    });
    // What came of it is told in a dialog.
    super::settings::fixture::press(&mut app, win, "Done");
    let original = data.addon_list().unwrap();
    assert_eq!(original[0].manifest_url, url);
    assert!(server.queried("/delete-fixture/manifest.json"));
    let requests = server.paths.lock().unwrap().len();

    let save = |app: &mut HeadlessAppContext, phase| {
        app.update_window(win.into(), |_, w, cx| {
            w.simulate_mouse_move(point(px(1018.), px(855.)), cx);
        })
        .unwrap();
        draw(app, win);
        app.capture_screenshot(win.into())
            .unwrap()
            .save(scratch.join(format!("addons-delete-native-{phase}.png")))
            .unwrap();
    };
    let click = |app: &mut HeadlessAppContext, name| {
        ADDON_DELETE_HITS.with_borrow_mut(|hits| hits.clear());
        draw(app, win);
        let hit = ADDON_DELETE_HITS
            .with_borrow(|hits| *hits.get(name).expect("real Addons control was not painted"));
        catalog_click(app, win, hit.center());
    };
    let key = |app: &mut HeadlessAppContext, key| {
        app.update_window(win.into(), |_, w, cx| {
            w.draw(cx).clear(cx);
            w.dispatch_keystroke(gpui::Keystroke::parse(key).unwrap(), cx);
        })
        .unwrap();
    };

    save(&mut app, "before");
    click(&mut app, "trash");
    wait(&mut app, win, "delete dialog opened", |a| {
        a.native_settings.controls.modal()
    });
    save(&mut app, "open");
    assert_eq!(data.addon_list().unwrap(), original);
    super::settings::fixture::press(&mut app, win, "No");
    wait(&mut app, win, "No closes dialog", |a| {
        !a.native_settings.controls.modal() && !a.loading
    });
    save(&mut app, "dismissed");
    assert_eq!(data.addon_list().unwrap(), original);

    click(&mut app, "trash");
    wait(&mut app, win, "dialog for keyboard", |a| {
        a.native_settings.controls.modal()
    });
    key(&mut app, "enter");
    assert!(
        action(&mut app, win, |v, _| v.app().native_settings.controls.modal()),
        "default focus is not destructive"
    );
    key(&mut app, "tab");
    key(&mut app, "escape");
    wait(&mut app, win, "Escape dismisses without mutation", |a| {
        !a.native_settings.controls.modal()
    });
    assert_eq!(data.addon_list().unwrap(), original);

    click(&mut app, "trash");
    wait(&mut app, win, "dialog prior to concurrent edit", |a| {
        a.native_settings.controls.modal()
    });
    data.addons()
        .rename(&url, Some("Changed by a concurrent test writer"))
        .unwrap();
    super::settings::fixture::press(&mut app, win, "Yes");
    wait(&mut app, win, "stale confirmation refused", |a| {
        !a.loading
            && !a.native_settings.controls.modal()
            && a.native_settings.addons.message().contains("addon changed")
    });
    assert_eq!(
        data.addon_list().unwrap()[0].user_set_name.as_deref(),
        Some("Changed by a concurrent test writer")
    );

    // Seed same URL under a different profile; Yes only removes the owning row.
    let other = nuvio_storage::StoredAddon {
        manifest_url: url,
        user_set_name: None,
        enabled: true,
        manifest: original[0].manifest.clone(),
    };
    data.db.save_addons(2, std::slice::from_ref(&other)).unwrap();
    click(&mut app, "trash");
    wait(&mut app, win, "updated confirmation opened", |a| {
        a.native_settings.controls.modal()
    });
    super::settings::fixture::press(&mut app, win, "Yes");
    wait(
        &mut app,
        win,
        "Yes removes only confirmed addon and returns to list",
        |a| {
            matches!(a.page, Page::Section(Section::Addons))
                && !a.native_settings.controls.modal()
                && !a.loading
                && a.addons.is_empty()
        },
    );
    assert!(data.addon_list().unwrap().is_empty());
    assert_eq!(data.db.load_addons(2).unwrap(), vec![other]);
    assert_eq!(
        server.paths.lock().unwrap().len(),
        requests,
        "confirmation makes no provider request"
    );
}

#[test]
#[ignore = "run tools/verify-desktop.sh with Vulkan/real fonts"]
fn real_desktop_search_and_addon_management() {
    let scratch = PathBuf::from(std::env::var_os("NUVIO_APP_SMOKE_DIR").expect("Use verify-desktop.sh"));
    let root = scratch.join("search-addons-fixture");
    std::fs::create_dir_all(&root).unwrap();
    let server = Server::new();
    let data = rt()
        .block_on(Host::configured(&root, "", "").unwrap().select(1, ""))
        .unwrap();
    let mut app = HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        Arc::new(crate::assets::Assets),
        gpui_platform::current_headless_renderer,
    );
    app.update(|cx| crate::assets::load_fonts(cx));
    let win = app
        .open_window(size(px(1024.), px(576.)), |w, cx| {
            cx.new(|cx| {
                let mut v = Player::new(w, cx);
                v.start_host(move || Host::configured(&root, "", ""), cx);
                v
            })
        })
        .unwrap();
    app.simulate_window_scale_factor_change(win.into(), 1.0);
    app.update_window(win.into(), |_, w, cx| {
        w.simulate_mouse_move(point(px(990.), px(550.)), cx)
    })
    .unwrap();
    wait(&mut app, win, "local profile", |a| a.data.is_some() && !a.loading);
    action(&mut app, win, |v, cx| v.section(Section::Addons, cx));
    wait(&mut app, win, "addons empty", |a| !a.loading);
    action(&mut app, win, |v, cx| {
        v.app().fields.addon = format!("{}/manifest.json", server.base);
        v.install(cx);
    });
    wait(&mut app, win, "ordinary addon installed", |a| {
        a.addons.len() == 1 && !a.loading
    });
    super::settings::fixture::press(&mut app, win, "Done");
    assert_eq!(data.addon_list().unwrap().len(), 1);
    draw(&mut app, win);
    app.capture_screenshot(win.into())
        .unwrap()
        .save(scratch.join("addons-parity.png"))
        .unwrap();
    action(&mut app, win, |v, cx| v.section(Section::Search, cx));
    wait(&mut app, win, "blank query shows real Discover", |a| {
        !a.loading && server.queried("/catalog/movie/featured.json")
    });
    draw(&mut app, win);
    wait(&mut app, win, "Discover poster fetched through the guard", |a| {
        a.artwork.has_image()
    });
    draw(&mut app, win);
    app.capture_screenshot(win.into())
        .unwrap()
        .save(scratch.join("search-parity.png"))
        .unwrap();
    app.update_window(win.into(), |_, w, cx| {
        let position = point(px(200.), px(90.));
        w.simulate_mouse_move(position, cx);
        w.draw(cx).clear(cx);
        w.dispatch_event(
            gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                button: gpui::MouseButton::Left,
                position,
                modifiers: Default::default(),
                click_count: 1,
                first_mouse: false,
            }),
            cx,
        );
        w.dispatch_event(
            gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                button: gpui::MouseButton::Left,
                position,
                modifiers: Default::default(),
                click_count: 1,
            }),
            cx,
        );
        w.draw(cx).clear(cx);
        for key in ["o", "w", "l"] {
            w.dispatch_keystroke(gpui::Keystroke::parse(key).unwrap(), cx);
        }
    })
    .unwrap();
    assert!(
        !server.queried("search=owl"),
        "debounce must not fetch synchronously"
    );
    assert_eq!(action(&mut app, win, |v, _| v.app().fields.search.clone()), "owl");
    app.run_until_parked();
    app.advance_clock(Duration::from_millis(349));
    assert!(!server.queried("search=owl"), "debounce waits through 349 ms");
    app.advance_clock(Duration::from_millis(1));
    wait(&mut app, win, "typed Owl returns provider result", |a| {
        a.discovery.completed_search() == Some(super::catalog::SearchCompletion::Results)
    });
    app.update_window(win.into(), |entity, w, cx| {
        entity.downcast::<Player>().ok().unwrap().update(cx, |v, cx| {
            v.focus.clone().focus(w, cx);
            w.simulate_mouse_move(point(px(950.), px(460.)), cx);
        });
    })
    .unwrap();
    // A decoded/cache item alone does not prove that the typed Search shelf painted.
    let start = std::time::Instant::now();
    loop {
        draw(&mut app, win);
        let frame = app.capture_screenshot(win.into()).unwrap();
        if frame.get_pixel(120, 250).0[..3] == [82, 151, 196] {
            frame.save(scratch.join("search-results-native.png")).unwrap();
            break;
        }
        assert!(
            start.elapsed() < Duration::from_secs(8),
            "typed result poster never painted"
        );
        app.run_until_parked();
        std::thread::sleep(Duration::from_millis(12));
    }
    action(&mut app, win, |v, cx| v.discover_genre(Some("Drama"), cx));
    wait(&mut app, win, "real genre query", |a| {
        a.discovery.discover_settled() && server.queried("genre=Drama")
    });
    action(&mut app, win, |v, cx| v.discover_genre(None, cx));
    wait(&mut app, win, "real paged genre query", |a| {
        a.discovery.discover_settled() && server.queried("genre=Drama&skip=1")
    });
    assert_eq!(data.search_history().unwrap(), ["owl"]);
    let type_query = |app: &mut HeadlessAppContext, text: &'static str| {
        app.update_window(win.into(), |_, w, cx| {
            let position = point(px(200.), px(90.));
            w.simulate_mouse_move(position, cx);
            w.draw(cx).clear(cx);
            w.dispatch_event(
                gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                    button: gpui::MouseButton::Left,
                    position,
                    modifiers: Default::default(),
                    click_count: 1,
                    first_mouse: false,
                }),
                cx,
            );
            w.dispatch_event(
                gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                    button: gpui::MouseButton::Left,
                    position,
                    modifiers: Default::default(),
                    click_count: 1,
                }),
                cx,
            );
            w.draw(cx).clear(cx);
            w.dispatch_keystroke(gpui::Keystroke::parse("ctrl-a").unwrap(), cx);
            for (i, ch) in text.char_indices() {
                w.dispatch_keystroke(gpui::Keystroke::parse(&text[i..i + ch.len_utf8()]).unwrap(), cx);
            }
        })
        .unwrap();
    };
    type_query(&mut app, "nothing");
    app.run_until_parked();
    draw(&mut app, win);
    // The last search is kept until the next one begins. Meanwhile the page shows waiting rows:
    // neither the poster that was found nor the shorter card of an empty search.
    assert_ne!(
        action(&mut app, win, |v, _| v.app().discovery.completed_search()),
        Some(super::catalog::SearchCompletion::Empty),
        "nothing is known to be empty before debounce or a completed response"
    );
    let waiting = app.capture_screenshot(win.into()).unwrap();
    assert_eq!(waiting.get_pixel(120, 300).0[..3], [26, 26, 26]);
    assert!(!server.queried("search=nothing"));
    app.advance_clock(Duration::from_millis(350));
    wait(&mut app, win, "no results query", |a| {
        !a.loading
            && server.queried("search=nothing")
            && a.discovery.completed_search() == Some(super::catalog::SearchCompletion::Empty)
    });
    app.update_window(win.into(), |entity, w, cx| {
        entity.downcast::<Player>().ok().unwrap().update(cx, |v, cx| {
            v.focus.clone().focus(w, cx);
            // Offscreen focus delivery can defer blur. Resolve the real focus handle
            // before capturing the same unfocused input state as the released scene.
            v.app().sync_tab_input(w);
            w.simulate_mouse_move(point(px(950.), px(460.)), cx);
        });
    })
    .unwrap();
    draw(&mut app, win);
    let empty = app.capture_screenshot(win.into()).unwrap();
    assert_eq!(empty.get_pixel(850, 200).0[..3], [26, 26, 26]);
    assert_eq!(empty.get_pixel(850, 147).0[..3], [13, 13, 13]);
    let [border, _, _, _] = empty.get_pixel(500, 68).0;
    assert!(
        border < 96,
        "paired Search capture should not include a focused input ring"
    );
    empty.save(scratch.join("search-no-results-native.png")).unwrap();
    assert_eq!(
        data.search_history().unwrap(),
        ["owl"],
        "empty responses are not saved to Recents"
    );

    // A real failed matching provider is never labeled an empty successful result. Retry is
    // reachable from the real text field via Clear, then Retry, without mouse targeting it.
    type_query(&mut app, "retryable");
    app.run_until_parked();
    app.advance_clock(Duration::from_millis(350));
    wait(&mut app, win, "failed search", |a| {
        !a.loading
            && server.queried("search=retryable")
            && a.discovery.completed_search() == Some(super::catalog::SearchCompletion::Failed)
    });
    for key in ["tab", "tab", "enter"] {
        draw(&mut app, win);
        if key == "enter" {
            assert!(
                action(&mut app, win, |v, _| v.app().fields.focus.is_none()),
                "Retry must be keyboard reachable outside the Search text field"
            );
        }
        app.update_window(win.into(), |_, w, cx| {
            w.dispatch_keystroke(gpui::Keystroke::parse(key).unwrap(), cx);
        })
        .unwrap();
        app.run_until_parked();
    }
    wait(
        &mut app,
        win,
        "keyboard Retry recovered into empty response",
        |a| !a.loading && a.discovery.completed_search() == Some(super::catalog::SearchCompletion::Empty),
    );
    assert_eq!(data.search_history().unwrap(), ["owl"]);
    action(&mut app, win, |v, cx| v.remove_recent("owl".into(), cx));
    wait(&mut app, win, "recent removed", |a| {
        a.searches.is_empty() && data.search_history().unwrap().is_empty()
    });
    app.update_window(win.into(), |_, w, cx| {
        let position = point(px(984.), px(96.));
        w.simulate_mouse_move(position, cx);
        w.draw(cx).clear(cx);
        w.dispatch_event(
            gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                button: gpui::MouseButton::Left,
                position,
                modifiers: Default::default(),
                click_count: 1,
                first_mouse: false,
            }),
            cx,
        );
        w.dispatch_event(
            gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                button: gpui::MouseButton::Left,
                position,
                modifiers: Default::default(),
                click_count: 1,
            }),
            cx,
        );
    })
    .unwrap();
    wait(
        &mut app,
        win,
        "in-field Clear restores Discover and refocuses Search",
        |a| {
            a.fields.search.is_empty()
                && a.fields.focus == Some(Field::Search)
                && matches!(a.page, Page::Section(Section::Search))
        },
    );
    action(&mut app, win, |v, cx| v.section(Section::Addons, cx));
    wait(&mut app, win, "addon route", |a| {
        !a.loading && a.addons.len() == 1
    });
    action(&mut app, win, |v, cx| {
        v.app().fields.addon = format!("{}/tracking/manifest.json", server.base);
        v.install(cx);
    });
    wait(&mut app, win, "consent gate", |a| a.native_settings.addons.asks());
    assert_eq!(
        data.addon_list().unwrap().len(),
        1,
        "unapproved tracking manifest must never be stored"
    );
    action(&mut app, win, |v, cx| {
        v.app().native_settings.addons.agree();
        v.accept_tracking_addon(cx)
    });
    wait(&mut app, win, "approved tracking installation", |a| {
        matches!(a.page, Page::Section(Section::Addons)) && a.addons.len() == 2 && !a.loading
    });
    assert!(
        data.addon_list().unwrap()[1]
            .manifest
            .as_ref()
            .unwrap()
            .is_tracking_addon()
    );
    action(&mut app, win, |v, cx| {
        let selected = v.app().addons[1].clone();
        v.toggle_addon(selected, cx)
    });
    wait(&mut app, win, "toggle persisted", |a| {
        a.addons.len() == 2 && !a.addons[1].enabled
    });
    assert!(!data.addon_list().unwrap()[1].enabled);
    let tracking = format!("{}/tracking/manifest.json", server.base);
    let ordinary = format!("{}/manifest.json", server.base);
    action(&mut app, win, |v, cx| v.reorder_addon(tracking.clone(), true, cx));
    wait(&mut app, win, "persistent reorder", |a| {
        !a.loading && a.addons.first().is_some_and(|x| x.manifest_url == tracking)
    });
    assert_eq!(data.addon_list().unwrap()[0].manifest_url, tracking);
    action(&mut app, win, |v, cx| {
        v.refresh_native_addon(ordinary.clone(), cx)
    });
    wait(&mut app, win, "refresh preserves order", |a| {
        !a.loading && a.addons[0].manifest_url == tracking
    });
    action(&mut app, win, |v, cx| {
        let mut rows = v.app().addons.iter();
        let row = rows.find(|row| row.manifest_url == tracking).unwrap();
        let expected = nuvio_storage::StoredAddon {
            manifest_url: row.manifest_url.clone(),
            manifest: row.manifest.clone(),
            user_set_name: row.user_set_name.clone(),
            enabled: row.enabled,
        };
        v.drop_setting_dialog(cx);
        v.remove_addon(expected, cx);
    });
    wait(&mut app, win, "confirmed removal", |a| {
        !a.loading && a.addons.len() == 1
    });
    assert_eq!(data.addon_list().unwrap()[0].manifest_url, ordinary);
}

fn catalog_press(app: &mut HeadlessAppContext, win: WindowHandle<Player>, key: &'static str) {
    app.update_window(win.into(), |root, w, cx| {
        let player = root.downcast::<Player>().ok().unwrap();
        player.update(cx, |v, cx| v.focus.focus(w, cx));
        w.draw(cx).clear(cx);
        w.dispatch_keystroke(gpui::Keystroke::parse(key).unwrap(), cx);
        w.draw(cx).clear(cx);
    })
    .unwrap();
}

fn catalog_click(app: &mut HeadlessAppContext, win: WindowHandle<Player>, p: gpui::Point<Pixels>) {
    app.update_window(win.into(), |_, w, cx| {
        w.simulate_mouse_move(p, cx);
        w.draw(cx).clear(cx);
        w.dispatch_event(
            gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                button: gpui::MouseButton::Left,
                position: p,
                modifiers: Default::default(),
                click_count: 1,
                first_mouse: false,
            }),
            cx,
        );
        w.dispatch_event(
            gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                button: gpui::MouseButton::Left,
                position: p,
                modifiers: Default::default(),
                click_count: 1,
            }),
            cx,
        );
    })
    .unwrap();
}

#[test]
#[ignore = "run tools/verify-desktop.sh with Vulkan/real fonts"]
fn real_desktop_catalog_paging_and_restoration() {
    let scratch = PathBuf::from(std::env::var_os("NUVIO_APP_SMOKE_DIR").expect("Use verify-desktop.sh"));
    let root = scratch.join("catalog-paging");
    let server = Server::with_paging(true);
    let data = rt()
        .block_on(Host::configured(&root, "", "").unwrap().select(1, ""))
        .unwrap();
    let manifest = nuvio_addons::parse_manifest(
        &format!("{}/manifest.json", server.base),
        r#"{"id":"fixture.paging","name":"Fixture catalog","version":"1.0.0","resources":["catalog","meta"],"types":["movie"],"catalogs":[{"type":"movie","id":"featured","name":"Featured","extra":[{"name":"skip"},{"name":"genre","options":["Drama"]}]}]}"#,
    ).unwrap();
    data.addons().install_inspected(manifest, true).unwrap();
    let source = data.catalogs().unwrap().remove(0);
    let initial = rt().block_on(data.page(source, "", None, 0)).unwrap();
    assert_eq!(initial.items.len(), 40);
    let mut app = HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        Arc::new(crate::assets::Assets),
        gpui_platform::current_headless_renderer,
    );
    app.update(|cx| crate::assets::load_fonts(cx));
    let win = app
        .open_window(size(px(1024.), px(576.)), |w, cx| {
            cx.new(|cx| {
                let mut v = Player::new(w, cx);
                v.start_host(move || Host::configured(&root, "", ""), cx);
                v
            })
        })
        .unwrap();
    app.simulate_window_scale_factor_change(win.into(), 1.);
    let second_pages = || {
        let paths = server.paths.lock().unwrap();
        paths.iter().filter(|p| p.contains("skip=40")).count()
    };
    // Home asks for the next page of its own row once, and leaves it at that when it fails.
    wait(&mut app, win, "initial profile and Home's own row", |a| {
        a.data.is_some() && !a.loading && second_pages() == 1
    });
    action(&mut app, win, |v, cx| {
        // The reference fixture passes the unadorned catalog title to CatalogScreen.
        v.app().home.settings.show_catalog_type = false;
        v.open_catalog(initial.clone(), cx);
    });
    draw(&mut app, win);
    let pos = |a: &Desktop| match &a.page {
        Page::Catalog(rail) => a.discovery.catalog_fixture_state(rail),
        _ => panic!("expected catalog"),
    };
    assert_eq!(action(&mut app, win, |v, _| pos(v.app()).0), px(0.));
    assert_eq!(
        second_pages(),
        1,
        "no automatic fetch at far start with a large catalog"
    );
    app.capture_screenshot(win.into())
        .unwrap()
        .save(scratch.join("catalog-1024x576.png"))
        .unwrap();
    // Keyboard scroll reaches the normal near-end trigger, without hitting Load more.
    catalog_press(&mut app, win, "end");
    wait(&mut app, win, "automatic failed page", |a| !a.loading && pos(a).1);
    let failures = server
        .paths
        .lock()
        .unwrap()
        .iter()
        .filter(|p| p.contains("skip=40"))
        .count();
    for _ in 0..4 {
        draw(&mut app, win);
        app.run_until_parked();
    }
    assert_eq!(
        server
            .paths
            .lock()
            .unwrap()
            .iter()
            .filter(|p| p.contains("skip=40"))
            .count(),
        failures,
        "failed state may not reissue on render"
    );
    server.allow_page.store(true, Ordering::Relaxed);
    catalog_press(&mut app, win, "pagedown");
    wait(&mut app, win, "explicit keyboard retry and overlap dedupe", |a| {
        matches!(&a.page, Page::Catalog(rail) if rail.items.len() == 60) && !a.loading
    });
    catalog_press(&mut app, win, "end");
    wait(
        &mut app,
        win,
        "bounded repeated provider page stop",
        |a| matches!(&a.page, Page::Catalog(r) if !r.more),
    );
    draw(&mut app, win);
    let offset = action(&mut app, win, |v, _| pos(v.app()).0);
    assert!(offset < px(-300.));
    let completed = server
        .paths
        .lock()
        .unwrap()
        .iter()
        .filter(|p| p.contains("skip="))
        .count();

    let p = CATALOG_HITS
        .with_borrow(|hits| {
            hits.values()
                .rev()
                .map(|b| point(b.left() + px(26.), b.top() + px(22.)))
                .find(|p| p.y >= px(180.) && p.y < px(520.))
        })
        .expect("visible catalog poster");
    catalog_click(&mut app, win, p);
    wait(&mut app, win, "poster clicked actual Details", |a| {
        matches!(&a.page, Page::Details(_))
    });
    assert!(server.queried("/meta/movie/tt"));
    catalog_press(&mut app, win, "escape");
    wait(&mut app, win, "back to current catalog", |a| {
        matches!(a.page, Page::Catalog(_))
    });
    draw(&mut app, win);
    assert_eq!(action(&mut app, win, |v, _| pos(v.app()).0), offset);
    assert_eq!(
        server
            .paths
            .lock()
            .unwrap()
            .iter()
            .filter(|p| p.contains("skip="))
            .count(),
        completed
    );

    let separate = rt()
        .block_on(data.page(initial.catalog.clone(), "", Some("Drama".into()), 0))
        .unwrap();
    action(&mut app, win, |v, cx| v.open_catalog(separate, cx));
    draw(&mut app, win);
    assert_eq!(
        action(&mut app, win, |v, _| pos(v.app()).0),
        px(0.),
        "a different filter has its own viewport"
    );
    catalog_press(&mut app, win, "escape");
    draw(&mut app, win);
    assert_eq!(action(&mut app, win, |v, _| pos(v.app()).0), offset);

    let wide = app
        .open_window(size(px(1440.), px(900.)), |w, cx| {
            cx.new(|cx| {
                let mut v = Player::new(w, cx);
                v.desktop = Some(Desktop::new());
                v.desktop.as_mut().unwrap().data = Some(data.clone());
                v.open_catalog(initial.clone(), cx);
                v
            })
        })
        .unwrap();
    app.simulate_window_scale_factor_change(wide.into(), 1.);
    draw(&mut app, wide);
    app.capture_screenshot(wide.into())
        .unwrap()
        .save(scratch.join("catalog-1440x900.png"))
        .unwrap();
}

#[test]
#[ignore = "run tools/verify-desktop.sh with Vulkan/real fonts"]
fn real_desktop_discover_popup_keeps_results_in_place() {
    let scratch = PathBuf::from(std::env::var_os("NUVIO_APP_SMOKE_DIR").expect("Use verify-desktop.sh"));
    assert_eq!(
        std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from),
        Some(scratch.join("config"))
    );
    assert_eq!(
        std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from),
        Some(scratch.join("cache"))
    );
    let root = scratch.join("discover-menu-fixture");
    std::fs::create_dir_all(&root).unwrap();
    let server = Server::new();
    let host = Host::configured(&root, "", "").unwrap();
    let mut app = HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        Arc::new(crate::assets::Assets),
        gpui_platform::current_headless_renderer,
    );
    app.update(|cx| crate::assets::load_fonts(cx));
    let win = app
        .open_window(size(px(1024.), px(576.)), move |w, cx| {
            cx.new(|cx| {
                let mut view = Player::new(w, cx);
                view.start_host(move || Ok(host), cx);
                view
            })
        })
        .unwrap();
    app.simulate_window_scale_factor_change(win.into(), 1.);
    app.update_window(win.into(), |_, w, cx| {
        w.simulate_mouse_move(point(px(990.), px(550.)), cx);
    })
    .unwrap();
    wait(&mut app, win, "local fixture host", |a| {
        a.data.is_some() && !a.loading
    });
    action(&mut app, win, |v, cx| v.section(Section::Addons, cx));
    wait(&mut app, win, "addons available", |a| !a.loading);
    action(&mut app, win, |v, cx| {
        v.app().fields.addon = format!("{}/manifest.json", server.base);
        v.install(cx);
    });
    wait(&mut app, win, "ordinary addon installed", |a| {
        a.addons.len() == 1 && !a.loading
    });
    super::settings::fixture::press(&mut app, win, "Done");
    action(&mut app, win, |v, cx| v.section(Section::Search, cx));
    wait(&mut app, win, "supplier Discover result", |a| {
        a.discovery.discover_settled() && server.queried("/catalog/movie/featured.json")
    });
    draw(&mut app, win);
    wait(&mut app, win, "guarded artwork decoded", |a| {
        a.artwork.has_image()
    });

    let click = |app: &mut HeadlessAppContext, x: f32, y: f32| {
        app.update_window(win.into(), |_, w, cx| {
            let position = point(px(x), px(y));
            w.simulate_mouse_move(position, cx);
            w.draw(cx).clear(cx);
            w.dispatch_event(
                gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                    button: gpui::MouseButton::Left,
                    position,
                    modifiers: Default::default(),
                    click_count: 1,
                    first_mouse: false,
                }),
                cx,
            );
            w.dispatch_event(
                gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                    button: gpui::MouseButton::Left,
                    position,
                    modifiers: Default::default(),
                    click_count: 1,
                }),
                cx,
            );
        })
        .unwrap();
    };
    let press = |app: &mut HeadlessAppContext, key: &'static str| {
        app.update_window(win.into(), |_, w, cx| {
            w.draw(cx).clear(cx);
            w.dispatch_keystroke(gpui::Keystroke::parse(key).unwrap(), cx);
        })
        .unwrap();
        app.run_until_parked();
    };
    let shot = |app: &mut HeadlessAppContext| {
        draw(app, win);
        app.run_until_parked();
        draw(app, win);
        app.capture_screenshot(win.into()).unwrap()
    };

    app.update_window(win.into(), |_, w, cx| {
        w.simulate_mouse_move(point(px(990.), px(550.)), cx);
    })
    .unwrap();
    // The local host can warm the same poster on Home. A decoded-cache hit does not prove
    // Discover has drawn its own current grid. Wait for the actual result to be painted.
    let start = std::time::Instant::now();
    let closed = loop {
        let frame = shot(&mut app);
        if frame.get_pixel(102, 300).0[..3] == [82, 151, 196] {
            break frame;
        }
        if start.elapsed() >= Duration::from_secs(8) {
            frame.save(scratch.join("discover-closed-native.png")).unwrap();
            panic!(
                "Discover poster did not paint at its expected anchor: {:?}",
                frame.get_pixel(102, 300)
            );
        }
        std::thread::sleep(Duration::from_millis(12));
    };
    closed.save(scratch.join("discover-closed-native.png")).unwrap();
    click(&mut app, 369., 227.);
    wait(
        &mut app,
        win,
        "genre chip really opened its anchored popup",
        |a| a.dropdown.open(),
    );
    app.update_window(win.into(), |_, w, cx| {
        w.simulate_mouse_move(point(px(950.), px(460.)), cx)
    })
    .unwrap();
    let open = shot(&mut app);
    open.save(scratch.join("discover-menu-native.png")).unwrap();
    assert_eq!(
        open.get_pixel(102, 300),
        closed.get_pixel(102, 300),
        "Discover results shifted when the overlay opened"
    );
    assert_eq!(
        open.get_pixel(480, 269).0[..3],
        [34, 34, 34],
        "menu did not paint at its chip"
    );

    press(&mut app, "down");
    press(&mut app, "enter");
    wait(
        &mut app,
        win,
        "keyboard selected Drama through the real addon",
        |a| !a.dropdown.open() && !a.loading && server.queried("genre=Drama"),
    );
    click(&mut app, 352., 227.);
    wait(&mut app, win, "active genre chip opens", |a| a.dropdown.open());
    press(&mut app, "escape");
    assert!(
        action(&mut app, win, |v, _| {
            !v.app().dropdown.open() && matches!(v.app().page, Page::Section(Section::Search))
        }),
        "Escape must dismiss the menu rather than leaving Search"
    );
    click(&mut app, 352., 227.);
    wait(&mut app, win, "popup can reopen after Escape", |a| {
        a.dropdown.open()
    });
    click(&mut app, 350., 374.);
    wait(
        &mut app,
        win,
        "pointer selected Comedy through the real addon",
        |a| !a.dropdown.open() && !a.loading && server.queried("genre=Comedy"),
    );
    click(&mut app, 352., 227.);
    wait(&mut app, win, "selected genre popup opens again", |a| {
        a.dropdown.open()
    });
    click(&mut app, 950., 460.);
    assert!(
        action(&mut app, win, |v, _| {
            !v.app().dropdown.open() && matches!(v.app().page, Page::Section(Section::Search))
        }),
        "outside click dismisses without leaving Search"
    );
}
