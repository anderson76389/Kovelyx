use super::*;
use gpui::{Bounds, HeadlessAppContext, Pixels, WindowHandle, px, size};
use std::cell::RefCell;

thread_local! {
    static MARKS: RefCell<std::collections::BTreeMap<String, Bounds<Pixels>>> = const { RefCell::new(std::collections::BTreeMap::new()) };
}
pub(crate) fn marker(id: String) -> gpui::Canvas<()> {
    gpui::canvas(
        |_, _, _| (),
        move |bounds, _, _, _| {
            MARKS.with_borrow_mut(|seen| {
                seen.insert(id.clone(), bounds);
            })
        },
    )
    .absolute()
    .inset_0()
}
pub(crate) fn card_marker(kind: &str, id: &str) -> gpui::Canvas<()> {
    marker(format!("{kind}:{id}"))
}

#[test]
#[ignore = "run tools/verify-desktop.sh with native fonts and isolated storage"]
fn real_desktop_poster_settings_change_landscape_art_and_saved_badges_after_reload() {
    use std::{
        io::{BufRead, BufReader, Cursor, Write},
        net::TcpListener,
        sync::atomic::{AtomicBool, Ordering},
    };
    fn draw(app: &mut HeadlessAppContext, win: WindowHandle<Player>) {
        MARKS.with_borrow_mut(|seen| seen.clear());
        app.update_window(win.into(), |_, w, cx| w.draw(cx).clear(cx))
            .unwrap();
    }
    fn update<R>(
        app: &mut HeadlessAppContext,
        win: WindowHandle<Player>,
        change: impl FnOnce(&mut Player, &mut Context<Player>) -> R,
    ) -> R {
        app.update_window(win.into(), |entity, _, cx| {
            entity.downcast::<Player>().ok().unwrap().update(cx, change)
        })
        .unwrap()
    }
    fn wait(app: &mut HeadlessAppContext, win: WindowHandle<Player>, predicate: impl Fn(&Desktop) -> bool) {
        let start = Instant::now();
        loop {
            app.run_until_parked();
            draw(app, win);
            if update(app, win, |v, _| predicate(v.app())) {
                break;
            }
            assert!(
                start.elapsed() < Duration::from_secs(8),
                "Timed out in Poster customization"
            );
            std::thread::sleep(Duration::from_millis(8));
        }
    }
    let base =
        std::path::PathBuf::from(std::env::var_os("NUVIO_APP_SMOKE_DIR").expect("Use verify-desktop.sh"));
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let mut image = Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        120,
        60,
        image::Rgba([145, 78, 40, 255]),
    ))
    .write_to(&mut image, image::ImageFormat::Png)
    .unwrap();
    let image = image.into_inner();
    let finished = Arc::new(AtomicBool::new(false));
    let done = finished.clone();
    let fixture_origin = origin.clone();
    let server = std::thread::spawn(move || {
        let payload = serde_json::json!({"metas":[{"id":"tt0000555","type":"movie","name":"Artwork target",
            "poster":format!("{fixture_origin}/poster.png"),
            "banner":format!("{fixture_origin}/banner.png"),
            "landscapePoster":format!("{fixture_origin}/landscape.png"),
            "logo":format!("{fixture_origin}/logo.png")}]})
        .to_string();
        let at = Instant::now();
        while !done.load(Ordering::Acquire) && at.elapsed() < Duration::from_secs(30) {
            let Ok((mut stream, _)) = listener.accept() else {
                std::thread::sleep(Duration::from_millis(6));
                continue;
            };
            stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            let mut reader = BufReader::new(&stream);
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap_or_default() == 0 {
                continue;
            }
            let route = line.split_whitespace().nth(1).unwrap_or_default().to_owned();
            loop {
                line.clear();
                if reader.read_line(&mut line).unwrap_or_default() == 0 || line.trim().is_empty() {
                    break;
                }
            }
            let (status, mime, body): (&str, &str, &[u8]) = match route.as_str() {
                "/catalog/movie/fixture.json" => ("200 OK", "application/json", payload.as_bytes()),
                "/poster.png" | "/banner.png" | "/landscape.png" | "/logo.png" => {
                    ("200 OK", "image/png", &image)
                }
                _ => ("404 Not Found", "text/plain", b""),
            };
            let _ = write!(
                stream,
                "HTTP/1.1 {status}\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(body);
        }
    });
    let db = Arc::new(nuvio_storage::Database::open_in_memory().unwrap());
    db.upsert_library_item(
        1,
        &nuvio_core::library::LibraryItem {
            kind: "movie".into(),
            id: "tt0000555".into(),
            name: "Artwork target".into(),
            ..Default::default()
        },
    )
    .unwrap();
    let host = Host::Local(db.clone());
    let data = rt().block_on(host.select(1, "")).unwrap();
    data.db
        .set_setting(
            "poster_card_style",
            r#"{"catalogLandscapeModeEnabled":true,"homeHeroTrailerEnabled":false,"forwardField":9}"#,
        )
        .unwrap();
    let manifest = nuvio_addons::parse_manifest(&format!("{origin}/manifest.json"),
        r#"{"id":"fixture.poster.preferences","name":"Artwork fixture","version":"1.0.0","types":["movie"],"resources":["catalog"],"catalogs":[{"type":"movie","id":"fixture","name":"Artwork fixture"}]}"#)
        .unwrap();
    data.addons().install_inspected(manifest, true).unwrap();
    let sibling = crate::services::library::test_profile_data(db, 2).unwrap();
    let mut app = HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        Arc::new(crate::assets::Assets),
        gpui_platform::current_headless_renderer,
    );
    app.update(|cx| crate::assets::load_fonts(cx));
    let launch = |app: &mut HeadlessAppContext| {
        let host = host.clone();
        let win = app
            .open_window(size(px(1150.), px(960.)), move |w, cx| {
                cx.new(|cx| {
                    let mut p = Player::new(w, cx);
                    p.start_host(move || Ok(host), cx);
                    p
                })
            })
            .unwrap();
        app.simulate_window_scale_factor_change(win.into(), 1.);
        wait(app, win, |a| !a.loading && !a.rails.is_empty());
        win
    };
    let win = launch(&mut app);
    let landscape = format!("{origin}/landscape.png");
    let banner = format!("{origin}/banner.png");
    let logo = format!("{origin}/logo.png");
    wait(&mut app, win, |a| a.artwork.has_variant(&landscape, 384));
    let marked = |key| MARKS.with_borrow(|seen| seen.contains_key(key));
    assert!(marked("library-badge:tt0000555"));
    assert!(!marked("clearlogo:tt0000555"));
    app.capture_screenshot(win.into())
        .unwrap()
        .save(base.join("poster-preferences-before-native.png"))
        .unwrap();

    update(&mut app, win, |v, cx| v.open_setting("Poster customization", cx));
    super::settings::fixture::press(&mut app, win, "Always backdrop with logo for landscape posters");
    wait(&mut app, win, |a| {
        !a.loading && a.data.as_ref().unwrap().poster.always_show_landscape_clearlogo
    });
    super::settings::fixture::press(&mut app, win, "Show \"In library\" badge");
    wait(&mut app, win, |a| {
        !a.loading && !a.data.as_ref().unwrap().poster.show_library_badge
    });
    update(&mut app, win, |v, cx| v.section(Section::Home, cx));
    wait(&mut app, win, |a| {
        a.artwork.has_variant(&logo, 384) && a.artwork.has_variant(&banner, 384)
    });
    assert!(!marked("library-badge:tt0000555"));
    assert!(marked("clearlogo:tt0000555"));
    app.capture_screenshot(win.into())
        .unwrap()
        .save(base.join("poster-preferences-after-native.png"))
        .unwrap();
    let reopened = launch(&mut app);
    assert!(update(&mut app, reopened, |v, _| {
        let p = &v.app().data.as_ref().unwrap().poster;
        p.always_show_landscape_clearlogo && !p.show_library_badge
    }));
    assert!(!marked("library-badge:tt0000555"));
    assert!(marked("clearlogo:tt0000555"));
    assert!(!sibling.poster.always_show_landscape_clearlogo && sibling.poster.show_library_badge);
    assert!(!sibling.poster_in_library("movie", "tt0000555"));
    assert!(
        data.db
            .get_setting("poster_card_style")
            .unwrap()
            .unwrap()
            .contains("\"forwardField\":9")
    );
    finished.store(true, Ordering::Release);
    server.join().unwrap();
}
