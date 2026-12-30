//! Isolated full-route smoke. Requires the real headless GPUI renderer, a loopback HTTP
//! provider and libmpv. The script creates disposable config/cache folders and a video.
use super::*;
use crate::Command;
use gpui::{HeadlessAppContext, WindowHandle, px, size};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;
struct Provider {
    base: String,
    done: Arc<AtomicBool>,
    alternate_requests: Arc<AtomicUsize>,
    broken_requests: Arc<AtomicUsize>,
    include_alternate: Arc<AtomicBool>,
    worker: Option<std::thread::JoinHandle<()>>,
}
impl Drop for Provider {
    fn drop(&mut self) {
        self.done.store(true, Ordering::Relaxed);
        if let Some(worker) = self.worker.take() {
            worker.join().unwrap()
        }
    }
}
impl Provider {
    fn serve(media: Vec<u8>) -> Self {
        Self::serve_with_binge(media, false)
    }

    fn serve_with_binge(media: Vec<u8>, binge: bool) -> Self {
        Self::serve_variants(media, None, binge)
    }

    fn serve_variants(media: Vec<u8>, alternate: Option<Vec<u8>>, binge: bool) -> Self {
        let sock = TcpListener::bind("127.0.0.1:0").unwrap();
        sock.set_nonblocking(true).unwrap();
        let base = format!("http://{}", sock.local_addr().unwrap());
        let origin = base.clone();
        let done = Arc::new(AtomicBool::new(false));
        let quit = done.clone();
        let alternate_requests = Arc::new(AtomicUsize::new(0));
        let count = alternate_requests.clone();
        let broken_requests = Arc::new(AtomicUsize::new(0));
        let broken = broken_requests.clone();
        let include_alternate = Arc::new(AtomicBool::new(true));
        let show_alternate = include_alternate.clone();
        let mut poster = Vec::new();
        let image = image::RgbaImage::from_pixel(160, 240, image::Rgba([82, 151, 196, 255]));
        image
            .write_to(&mut std::io::Cursor::new(&mut poster), image::ImageFormat::Png)
            .unwrap();
        let worker = std::thread::spawn(move || {
            while !quit.load(Ordering::Relaxed) {
                let Ok((mut conn, _)) = sock.accept() else {
                    std::thread::sleep(Duration::from_millis(8));
                    continue;
                };
                conn.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
                let mut buf = BufReader::new(&conn);
                let mut line = String::new();
                if buf.read_line(&mut line).is_err() {
                    continue;
                }
                let path = line.split_whitespace().nth(1).unwrap_or("").to_string();
                let mut range = None;
                loop {
                    line.clear();
                    if buf.read_line(&mut line).unwrap_or(0) == 0 || line.trim().is_empty() {
                        break;
                    }
                    if let Some(start) = line
                        .to_ascii_lowercase()
                        .strip_prefix("range: bytes=")
                        .and_then(|r| r.split('-').next())
                        .and_then(|r| r.parse::<usize>().ok())
                    {
                        range = Some(start)
                    }
                }
                if path == "/poster.png" {
                    let _ = write!(
                        conn,
                        "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        poster.len()
                    );
                    let _ = conn.write_all(&poster);
                    continue;
                }
                if path == "/fixture.srt" {
                    let data = b"1\n00:00:25,000 --> 00:01:50,000\nNative add-on subtitle proof\n";
                    let _ = write!(
                        conn,
                        "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        data.len()
                    );
                    let _ = conn.write_all(data);
                    continue;
                }
                if path == "/broken.mp4" {
                    broken.fetch_add(1, Ordering::Relaxed);
                    let _ = write!(
                        conn,
                        "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    );
                    continue;
                }
                if path == "/clip.mp4" || path == "/alternate.mp4" {
                    if path == "/alternate.mp4" {
                        count.fetch_add(1, Ordering::Relaxed);
                    }
                    let media = if path == "/alternate.mp4" {
                        alternate.as_ref().unwrap_or(&media)
                    } else {
                        &media
                    };
                    let start = range.unwrap_or(0);
                    if start >= media.len() {
                        let _ = write!(
                            conn,
                            "HTTP/1.1 416 Range not satisfiable\r\nConnection: close\r\n\r\n"
                        );
                        continue;
                    }
                    let extra = if range.is_some() {
                        format!(
                            "Content-Range: bytes {start}-{}/{}\r\n",
                            media.len() - 1,
                            media.len()
                        )
                    } else {
                        String::new()
                    };
                    let status = if range.is_some() {
                        "206 Partial Content"
                    } else {
                        "200 OK"
                    };
                    let data = &media[start..];
                    let _ = write!(
                        conn,
                        "HTTP/1.1 {status}\r\nContent-Type: video/mp4\r\nAccept-Ranges: bytes\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n",
                        data.len()
                    );
                    // The player may ask for another place before it has read all of this.
                    let data = data.to_vec();
                    std::thread::spawn(move || {
                        let _ = conn.write_all(&data);
                    });
                    continue;
                }
                let (kind, body) = if path == "/manifest.json" {
                    ("200 OK",r#"{"id":"fixture.nav","name":"Fixture catalog","version":"1.0.0","resources":["catalog","meta","stream","subtitles"],"types":["movie","series"],"catalogs":[{"type":"movie","id":"featured","name":"Featured"}]}"#.to_string())
                } else if path.starts_with("/catalog/movie/featured") {
                    (
                        "200 OK",
                        serde_json::json!({"metas":[{"id":"tt0000001","type":"movie","name":"Fixture movie","poster":format!("{origin}/poster.png")}]}).to_string(),
                    )
                } else if path == "/meta/movie/tt0000099.json" {
                    (
                        "200 OK",
                        serde_json::json!({"meta":{"id":"tt0000099","type":"movie",
                        "name":"Synthetic rating fixture","imdbRating":"7.2"}})
                        .to_string(),
                    )
                } else if path == "/meta/movie/tt0000001.json" {
                    ("200 OK",serde_json::json!({"meta":{"id":"tt0000001","type":"movie","name":"Fixture movie","poster":format!("{origin}/poster.png"),"description":"An isolated navigation and playback fixture."}}).to_string())
                } else if path == "/meta/movie/tt0000003.json" {
                    ("200 OK", r#"{"meta":{"id":"tt0000003","type":"movie","name":"Fixture cast movie","app_extras":{"cast":[{"name":"Fixture actor","character":"Lead","tmdbId":42}]}}}"#.into())
                } else if path.split('?').next() == Some("/3/person/42") {
                    (
                        "200 OK",
                        r#"{"id":42,"name":"Fixture actor","biography":"A loopback-only biography."}"#.into(),
                    )
                } else if path.starts_with("/3/person/42/combined_credits?") {
                    ("200 OK", r#"{"cast":[{"id":701,"media_type":"movie","title":"Fixture movie","poster_path":"/fixture.jpg","vote_average":7.9}],"crew":[]}"#.into())
                } else if path.starts_with("/3/movie/701/external_ids?") {
                    ("200 OK", r#"{"imdb_id":"tt0000001"}"#.into())
                } else if path.starts_with("/3/movie/702/external_ids?") {
                    ("200 OK", r#"{"imdb_id":"tt0000003"}"#.into())
                } else if path.starts_with("/3/tv/704/external_ids?") {
                    ("200 OK", r#"{"imdb_id":"tt0000002"}"#.into())
                } else if path.starts_with("/3/movie/701?") {
                    ("200 OK", r#"{"id":701,"title":"Fixture movie","belongs_to_collection":{"id":12,"name":"Fixture Collection"},"production_companies":[{"id":9,"name":"Fixture Studio"}]}"#.into())
                } else if path.starts_with("/3/collection/12?") {
                    ("200 OK", r#"{"id":12,"name":"Fixture Collection","parts":[{"id":702,"title":"Fixture cast movie","poster_path":"/702.jpg"}]}"#.into())
                } else if path.starts_with("/3/company/9?") {
                    ("200 OK", r#"{"id":9,"name":"Catalog Studio"}"#.into())
                } else if path.starts_with("/3/network/8?") {
                    ("200 OK", r#"{"id":8,"name":"Catalog Network"}"#.into())
                } else if path.starts_with("/3/discover/movie?")
                    && path.contains("with_companies=9")
                    && path.contains("sort_by=popularity.desc")
                {
                    let second = path.contains("page=2");
                    ("200 OK", serde_json::json!({"page":if second {2} else {1},"total_pages":2,"results":[
                        {"id":if second {702} else {701}, "title":if second {"Fixture cast movie"} else {"Fixture movie"}, "poster_path":"/fixture.jpg"}
                    ]}).to_string())
                } else if path.starts_with("/3/discover/tv?")
                    && path.contains("with_networks=8")
                    && path.contains("sort_by=popularity.desc")
                {
                    let second = path.contains("page=2");
                    ("200 OK", serde_json::json!({"page":if second {2} else {1},"total_pages":2,"results":[
                        {"id":if second {704} else {703}, "name":if second {"Fixture show"} else {"Network first show"}, "poster_path":"/fixture.jpg"}
                    ]}).to_string())
                } else if path == "/meta/series/tt0000042.json" {
                    let episodes = [
                        (0, 1, "Special fixture", "2020-01-01", true),
                        (1, 3, "Third signal", "2020-01-17", true),
                        (1, 1, "First signal", "2020-01-03", true),
                        (1, 2, "Second signal", "2020-01-10", true),
                        (1, 4, "Fourth signal", "2020-01-24", true),
                        (2, 1, "New season", "2021-01-07", true),
                        (2, 2, "Future signal", "2099-01-14", true),
                        (2, 3, "Missing source", "2021-01-21", false),
                    ].into_iter().map(|(season, episode, title, released, available)| {
                        serde_json::json!({"id":format!("tt0000042:{season}:{episode}"),"title":title,"season":season,
                            "episode":episode,"released":released,"available":available,
                            "overview":"A loopback episode fixture.","thumbnail":format!("{origin}/poster.png")})
                    }).collect::<Vec<_>>();
                    ("200 OK", serde_json::json!({"meta":{"id":"tt0000042","type":"series","name":"Fixture series",
                        "cast":["Fixture actor","Fixture narrator"],"country":"Fixture country","language":"Fixture language",
                        "awards":"Fixture award","status":"Fixture status","videos":episodes}}).to_string())
                } else if path.starts_with("/stream/series/tt0000042") {
                    ("200 OK", serde_json::json!({"streams":[{"name":"Fixture series source","url":format!("{origin}/clip.mp4")}]}).to_string())
                } else if path == "/meta/series/tt0000002.json" {
                    let mut videos = vec![
                        serde_json::json!({"id":"tt0000002:1:1","title":"Pilot","season":1,"episode":1}),
                        serde_json::json!({"id":"tt0000002:2:1","title":"New season","season":2,"episode":1}),
                    ];
                    if binge {
                        videos.extend([
                            serde_json::json!({"id":"tt0000002:2:2","title":"Second episode","season":2,"episode":2}),
                            serde_json::json!({"id":"tt0000002:2:3","title":"Third episode","season":2,"episode":3}),
                        ]);
                    }
                    ("200 OK",serde_json::json!({"meta":{"id":"tt0000002","type":"series","name":"Fixture show","videos":videos}}).to_string())
                } else if path.starts_with("/stream/series/tt0000002") {
                    let second = path.ends_with(":2:1.json") || path.ends_with("%3A2%3A1.json");
                    ("200 OK",serde_json::json!({"streams":[{"name":"Fixture episode source","url":format!("{origin}/{}",if second{"alternate.mp4"}else{"clip.mp4"})}]}).to_string())
                } else if path.starts_with("/subtitles/movie/tt0000001") {
                    (
                        "200 OK",
                        serde_json::json!({"subtitles":[
                            {"id":"safe","lang":"eng","url":format!("{origin}/fixture.srt")},
                            {"id":"blocked-local-target","lang":"eng","url":"http://[::]:1/unreachable.srt"}
                        ]})
                        .to_string(),
                    )
                } else if path == "/stream/movie/fixture-autoplay.json" {
                    (
                        "200 OK",
                        serde_json::json!({"streams":[
                            {"name":"Fixture 1080p missing", "url":format!("{origin}/broken.mp4")},
                            {"name":"Fixture 1080p playable", "url":format!("{origin}/alternate.mp4")}
                        ]})
                        .to_string(),
                    )
                } else if path == "/stream/movie/tt0000001.json" {
                    {
                        let mut streams = vec![
                            serde_json::json!({"name":"Fixture stream","url":format!("{origin}/clip.mp4")}),
                        ];
                        if show_alternate.load(Ordering::Acquire) {
                            streams.push(serde_json::json!({"name":"Alternate source","url":format!("{origin}/alternate.mp4")}));
                        }
                        ("200 OK", serde_json::json!({"streams":streams}).to_string())
                    }
                } else {
                    ("404 Not Found", "{}".into())
                };
                let _ = write!(
                    conn,
                    "HTTP/1.1 {kind}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        Self {
            base,
            done,
            alternate_requests,
            broken_requests,
            include_alternate,
            worker: Some(worker),
        }
    }
}
fn action<R>(
    app: &mut HeadlessAppContext,
    win: WindowHandle<Player>,
    f: impl FnOnce(&mut Player, &mut Context<Player>) -> R,
) -> R {
    app.update_window(win.into(), |root, _, cx| {
        root.downcast::<Player>().ok().unwrap().update(cx, f)
    })
    .unwrap()
}
fn wait(
    app: &mut HeadlessAppContext,
    win: WindowHandle<Player>,
    label: &str,
    mut predicate: impl FnMut(&Player) -> bool,
) {
    let start = Instant::now();
    loop {
        app.run_until_parked();
        if action(app, win, |v, _| predicate(v)) {
            return;
        }
        if start.elapsed() > Duration::from_secs(18) {
            let (notice, error) = action(app, win, |v, _| {
                (v.desktop.as_ref().and_then(|d| d.notice.clone()), v.output.error)
            });
            panic!("Timed out waiting for {label}. Notice: {notice:?}, playback: {error:?}");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}
/// Draws until what the page moves or colors has arrived.
fn glide(app: &mut HeadlessAppContext, win: WindowHandle<Player>) {
    for _ in 0..2 {
        app.update_window(win.into(), |_, w, cx| w.draw(cx).clear(cx))
            .unwrap();
        app.advance_clock(Duration::from_millis(400));
    }
}
fn click(app: &mut HeadlessAppContext, win: WindowHandle<Player>, x: f32, y: f32) {
    app.update_window(win.into(), |_, w, cx| {
        let position = gpui::point(px(x), px(y));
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
}
fn shot(app: &mut HeadlessAppContext, win: WindowHandle<Player>, out: &Path, name: &str) {
    app.update_window(win.into(), |_, w, cx| w.draw(cx).clear(cx))
        .unwrap();
    let frame = app.capture_screenshot(win.into()).unwrap();
    assert_eq!(frame.dimensions(), (1024, 576));
    assert!(frame.pixels().any(|p| p.0[0] > 180));
    frame.save(out.join(format!("{name}.png"))).unwrap();
}
#[test]
#[ignore = "run tools/verify-desktop.sh with Vulkan/real fonts/libmpv"]
fn real_desktop_routes() {
    nuvio_player::mpv_ffi::init_linux_locale();
    let base = PathBuf::from(
        std::env::var_os("NUVIO_APP_SMOKE_DIR").expect("Use tools/verify-desktop.sh for an isolated profile"),
    );
    assert_eq!(
        std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from),
        Some(base.join("config"))
    );
    assert_eq!(
        std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from),
        Some(base.join("cache"))
    );
    let config = base.join("config/nuvio-rs");
    std::fs::create_dir_all(&config).unwrap();
    let clips = Provider::serve_with_binge(std::fs::read(base.join("clip.mp4")).unwrap(), true);
    clips.include_alternate.store(false, Ordering::Release);
    let seeded = Host::configured(&config, "", "").unwrap();
    let data = rt().block_on(seeded.select(1, "")).unwrap();
    let secret_fixture_key = "debrid_pending_device_authorization_fixture";
    data.db
        .set_setting(secret_fixture_key, "synthetic-smoke-only")
        .unwrap();
    data.db
        .set_setting(
            &nuvio_storage::profile_setting_key(nuvio_core::subtitle_style::TEXT_COLOR_KEY, data.profile),
            "#FF2BC84F",
        )
        .unwrap();
    let url = format!("{}/manifest.json", clips.base);
    rt().block_on(data.addons().install(&data.client, &url, true))
        .unwrap();
    let mut app = HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        Arc::new(crate::assets::Assets),
        gpui_platform::current_headless_renderer,
    );
    app.update(|cx| crate::assets::load_fonts(cx));
    let launch_config = config.clone();
    let win = app
        .open_window(size(px(1024.), px(576.)), move |w, cx| {
            cx.new(|cx| {
                let mut p = Player::new(w, cx);
                p.start_host(move || Host::configured(&launch_config, "", ""), cx);
                p
            })
        })
        .unwrap();
    app.simulate_window_scale_factor_change(win.into(), 1.0);
    app.update_window(win.into(), |_, w, cx| {
        w.simulate_mouse_move(gpui::point(px(1000.), px(552.)), cx);
        w.draw(cx).clear(cx)
    })
    .unwrap();
    wait(&mut app, win, "home", |v| {
        v.desktop.as_ref().is_some_and(|d| {
            !d.loading && matches!(d.page, Page::Section(Section::Home)) && !d.rails.is_empty()
        })
    });
    app.update_window(win.into(), |_, w, cx| w.draw(cx).clear(cx))
        .unwrap();
    // The banner has the poster in a size of its own, which may come after the one of the row below.
    let banner = format!("{}/poster.png", clips.base);
    wait(&mut app, win, "guarded poster fetch/decode", |v| {
        v.desktop.as_ref().unwrap().artwork.has_variant(&banner, 1920)
    });
    // Paired captures compare the settled state, not the first transparent animation frame.
    app.update_window(win.into(), |_, w, cx| w.draw(cx).clear(cx))
        .unwrap();
    app.advance_clock(Duration::from_millis(650));
    app.run_until_parked();
    shot(&mut app, win, &base, "home");
    app.update_window(win.into(), |_, w, cx| {
        w.simulate_mouse_move(gpui::point(px(34.), px(204.)), cx);
        w.draw(cx).clear(cx);
    })
    .unwrap();
    shot(&mut app, win, &base, "home-nav-hover");
    let rendered = image::open(base.join("home.png")).unwrap().to_rgba8();
    let colored = rendered.pixels().filter(|p| p.0[..3] == [82, 151, 196]).count();
    assert!(
        colored > 600,
        "Expected the provider's actual blue poster on screen, got {colored} pixels"
    );
    assert_eq!(
        action(&mut app, win, |v, _| v
            .app()
            .data
            .as_ref()
            .unwrap()
            .db
            .get_setting(secret_fixture_key)
            .unwrap())
        .as_deref(),
        Some("synthetic-smoke-only"),
        "The real route reopened the sealed fixture through its injected storage initializer"
    );
    // Reference sidebar at 1024×576: a 68dp rail, four centered 56dp rows (Library is third).
    click(&mut app, win, 34., 316.);
    wait(&mut app, win, "mouse selected Library", |v| {
        matches!(v.desktop.as_ref().unwrap().page, Page::Section(Section::Library))
    });
    click(&mut app, win, 34., 204.);
    wait(&mut app, win, "mouse selected Home", |v| {
        matches!(v.desktop.as_ref().unwrap().page, Page::Section(Section::Home))
            && !v.desktop.as_ref().unwrap().loading
    });

    action(&mut app, win, |v, cx| {
        let m = v.app().rails[0].items[0].clone();
        let uri = nuvio_core::deep_link::build_meta_deep_link_url(&m.kind, &m.id);
        v.receive_app_link(crate::launch::app_link(&uri).unwrap(), cx);
    });
    wait(&mut app, win, "details", |v| {
        matches!(v.desktop.as_ref().unwrap().page, Page::Details(_))
    });
    shot(&mut app, win, &base, "details");
    action(&mut app, win, |v, cx| {
        let Page::Details(m) = v.app().page.clone() else {
            panic!()
        };
        v.toggle_saved(m, cx)
    });
    wait(&mut app, win, "save", |v| v.desktop.as_ref().unwrap().saved);
    assert_eq!(data.library().unwrap().len(), 1);
    action(&mut app, win, |v, cx| {
        let Page::Details(m) = v.app().page.clone() else {
            panic!()
        };
        v.streams(m.clone(), m.id.clone(), cx)
    });
    wait(
        &mut app,
        win,
        "streams",
        |v| matches!(&v.desktop.as_ref().unwrap().page,Page::Streams{rows,..} if !rows.is_empty()),
    );
    app.update_window(win.into(), |_, w, cx| w.draw(cx).clear(cx))
        .unwrap();
    wait(&mut app, win, "settled original Streams backdrop", |v| {
        let a = v.desktop.as_ref().unwrap();
        let Page::Streams { meta, .. } = &a.page else {
            return false;
        };
        meta.background
            .as_ref()
            .or(meta.poster.as_ref())
            .is_some_and(|url| a.artwork.detail_swatch(url).is_some())
    });
    shot(&mut app, win, &base, "streams");
    // Match the authentic one-source reference before the fixture advertises its alternate.
    clips.include_alternate.store(true, Ordering::Release);
    click(&mut app, win, 462., 102.);
    wait(
        &mut app,
        win,
        "real refresh reveals alternate source",
        |v| matches!(&v.desktop.as_ref().unwrap().page,Page::Streams{rows,..} if rows.len()==2),
    );
    action(&mut app, win, |v, cx| {
        let Page::Streams { meta, video, rows } = v.app().page.clone() else {
            panic!()
        };
        v.play_row(meta, video, (*rows[0]).clone(), cx)
    });
    wait(&mut app, win, "decoded frames", |v| {
        v.output.frame.is_some() && v.output.playback.position_ms > 2000
    });
    shot(&mut app, win, &base, "playing");
    action(&mut app, win, |v, cx| {
        v.send(Command::SetPaused(true));
        v.interact(cx)
    });
    wait(&mut app, win, "real MP4 chapter interval", |v| {
        v.output.playback.paused && !v.output.skip_intervals.is_empty()
    });
    shot(&mut app, win, &base, "playing-skip");
    click(&mut app, win, 100., 380.);
    wait(
        &mut app,
        win,
        "click Skip Intro seeks to next recognized chapter",
        |v| v.output.playback.position_ms >= 25_000,
    );

    wait(
        &mut app,
        win,
        "profile-enabled addon captions discovered with local-address guard",
        |v| v.addon_subtitles().len() == 2,
    );
    app.update_window(win.into(), |_, w, cx| {
        w.dispatch_keystroke(gpui::Keystroke::parse("s").unwrap(), cx);
    })
    .unwrap();
    wait(&mut app, win, "Subtitles view is open", |v| {
        v.panel == Some(crate::Panel::Subtitles)
    });
    shot(&mut app, win, &base, "playing-addon-subtitles");
    // No language is chosen yet: English, then the first of its two.
    click(&mut app, win, 138., 160.);
    click(&mut app, win, 320., 130.);
    wait(
        &mut app,
        win,
        "guarded addon cue attached to the real decoder",
        |v| v.addon_subtitle_selected(0),
    );
    shot(&mut app, win, &base, "playing-addon-selected");
    // Like the release, the player's keys wait for the panel to close.
    action(&mut app, win, |v, cx| {
        v.panel = None;
        cx.notify();
    });
    app.update_window(win.into(), |_, w, cx| {
        w.dispatch_keystroke(gpui::Keystroke::parse("h").unwrap(), cx);
    })
    .unwrap();
    wait(
        &mut app,
        win,
        "real mpv subtitle delay is applied to addon captions",
        |v| v.output.subtitle_delay_ms == 100 && v.addon_subtitle_selected(0),
    );

    app.update_window(win.into(), |_, w, cx| {
        w.dispatch_keystroke(gpui::Keystroke::parse("s").unwrap(), cx);
    })
    .unwrap();
    wait(
        &mut app,
        win,
        "selected subtitle timing controls available",
        |v| v.panel == Some(crate::Panel::Subtitles),
    );
    shot(&mut app, win, &base, "playing-subtitle-timing");
    // Reset, minus and plus stand at the top of the style column.
    click(&mut app, win, 791., 140.);
    wait(
        &mut app,
        win,
        "Reset returns actual decoder timing to zero without unselecting captions",
        |v| {
            v.output.subtitle_delay_ms == 0
                && v.addon_subtitle_selected(0)
                && v.panel == Some(crate::Panel::Subtitles)
        },
    );
    click(&mut app, win, 588., 140.);
    wait(
        &mut app,
        win,
        "minus brings actual captions 100 ms earlier",
        |v| v.output.subtitle_delay_ms == -100,
    );
    click(&mut app, win, 728., 140.);
    wait(&mut app, win, "plus brings actual captions 100 ms later", |v| {
        v.output.subtitle_delay_ms == 0
    });
    click(&mut app, win, 728., 140.);
    wait(
        &mut app,
        win,
        "actual delay and shared profile offset are updated",
        |v| v.output.subtitle_delay_ms == 100,
    );
    let delay_key = nuvio_storage::profile_setting_key("subtitle_delay_ms|tt0000001", data.profile);
    assert_eq!(data.db.get_setting(&delay_key).unwrap().as_deref(), Some("100"));
    let other_profile = nuvio_storage::profile_setting_key("subtitle_delay_ms|tt0000001", data.profile + 1);
    assert!(data.db.get_setting(&other_profile).unwrap().is_none());
    app.update_window(win.into(), |_, w, cx| {
        w.dispatch_keystroke(gpui::Keystroke::parse("escape").unwrap(), cx);
    })
    .unwrap();

    action(&mut app, win, |v, _| v.send(Command::SeekTo(26_000)));
    wait(
        &mut app,
        win,
        "profile subtitle style reaches real decoded frame pixels",
        |v| {
            v.output.playback.position_ms >= 26_000
                && v.output
                    .frame
                    .as_ref()
                    .and_then(|frame| frame.as_bytes(0))
                    .is_some_and(|bytes| {
                        bytes
                            .as_chunks::<4>()
                            .0
                            .iter()
                            .filter(|p| {
                                p[0].abs_diff(79) <= 8 && p[1].abs_diff(200) <= 8 && p[2].abs_diff(43) <= 8
                            })
                            .take(8)
                            .count()
                            == 8
                    })
        },
    );
    shot(&mut app, win, &base, "playing-addon-profile-style");

    // Make it impossible for an incorrect fresh playback to reach the prior position before timeout.
    action(&mut app, win, |v, _| v.send(Command::SeekTo(30_000)));
    wait(&mut app, win, "seeking before source replacement", |v| {
        v.output.playback.position_ms >= 30_000
    });
    action(&mut app, win, |v, _| v.send(Command::SetPaused(true)));
    wait(&mut app, win, "prior source is paused", |v| {
        v.output.playback.paused
    });
    let before = action(&mut app, win, |v, _| v.output.playback.position_ms);
    // The panel stands in its place at once.
    app.update(|cx| cx.set_reduce_motion(true));
    action(&mut app, win, |v, cx| {
        v.show_playback_sources(cx);
        cx.notify();
    });
    wait(
        &mut app,
        win,
        "in-player sources drawer",
        Player::playback_panel_open,
    );
    shot(&mut app, win, &base, "playing-sources");
    app.update_window(win.into(), |_, w, cx| {
        w.dispatch_keystroke(gpui::Keystroke::parse("escape").unwrap(), cx);
    })
    .unwrap();
    wait(
        &mut app,
        win,
        "Escape dismisses drawer without closing decoder",
        |v| !v.playback_panel_open() && v.commands.is_some(),
    );
    action(&mut app, win, |v, cx| {
        v.show_playback_sources(cx);
        cx.notify()
    });
    // Real GPUI pointer input chooses the second source in the drawer at 1×.
    let second = crate::desktop::drawer_source(&mut app, win, 1);
    click(&mut app, win, second.0, second.1);
    wait(
        &mut app,
        win,
        "alternative source requested, decoded and resumed",
        |v| {
            clips.alternate_requests.load(Ordering::Relaxed) > 0
                && v.output.frame.is_some()
                && (v.output.playback.position_ms - before).abs() <= 400
                && v.output.playback.paused
                && v.output.subtitle_delay_ms == 100
                && !v.playback_panel_open()
        },
    );
    let after_switch = Instant::now();
    while after_switch.elapsed() < Duration::from_millis(650) {
        app.run_until_parked();
        assert!(action(&mut app, win, |v, _| v.output.playback.paused
            && (v.output.playback.position_ms - before).abs() <= 400));
        std::thread::sleep(Duration::from_millis(16));
    }
    action(&mut app, win, |v, _| v.send(Command::SetPaused(false)));
    wait(&mut app, win, "new source resumes on explicit Play", |v| {
        !v.output.playback.paused && v.output.playback.position_ms > before + 500
    });
    shot(&mut app, win, &base, "playing-resumed-source");

    app.update_window(win.into(), |_, w, cx| {
        w.dispatch_keystroke(gpui::Keystroke::parse("escape").unwrap(), cx);
    })
    .unwrap();
    wait(&mut app, win, "return to sources and save progress", |v| {
        v.commands.is_none() && !data.progress().unwrap().entries().is_empty()
    });
    for (section, name) in [
        (Section::Library, "library"),
        (Section::Search, "search"),
        (Section::Addons, "addons"),
        (Section::Settings, "settings"),
        (Section::Home, "home-after-playback"),
    ] {
        action(&mut app, win, |v, cx| v.section(section, cx));
        wait(&mut app, win, name, |v| !v.desktop.as_ref().unwrap().loading);
        shot(&mut app, win, &base, name)
    }
    action(&mut app, win, |v, cx| {
        v.open_details("series".into(), "tt0000002".into(), cx)
    });
    wait(
        &mut app,
        win,
        "series details",
        |v| matches!(&v.desktop.as_ref().unwrap().page,Page::Details(meta) if meta.id=="tt0000002"),
    );
    action(&mut app, win, |v, cx| {
        let Page::Details(meta) = v.app().page.clone() else {
            panic!()
        };
        v.streams(meta, "tt0000002:1:1".into(), cx)
    });
    wait(
        &mut app,
        win,
        "episode 1 source",
        |v| matches!(&v.desktop.as_ref().unwrap().page,Page::Streams{video,rows,..} if video=="tt0000002:1:1" && !rows.is_empty()),
    );
    action(&mut app, win, |v, cx| {
        let Page::Streams { meta, video, rows } = v.app().page.clone() else {
            panic!()
        };
        v.play_row(meta, video, (*rows[0]).clone(), cx)
    });
    wait(&mut app, win, "episode 1 decoded", |v| {
        v.output.frame.is_some() && v.output.playback.position_ms > 100
    });
    app.update_window(win.into(), |_, w, cx| {
        w.dispatch_keystroke(gpui::Keystroke::parse("c").unwrap(), cx);
    })
    .unwrap();
    wait(
        &mut app,
        win,
        "chapter list reflects real container metadata",
        |v| v.panel == Some(crate::Panel::Chapters) && v.output.chapters.len() == 2,
    );
    shot(&mut app, win, &base, "playing-chapters");
    click(&mut app, win, 760., 204.);
    wait(
        &mut app,
        win,
        "selecting the Episode row seeks actual libmpv",
        |v| v.panel.is_none() && (25_000..29_000).contains(&v.output.playback.position_ms),
    );
    action(&mut app, win, |v, cx| {
        v.show_playback_episodes();
        cx.notify()
    });
    wait(&mut app, win, "episode drawer", Player::playback_panel_open);
    shot(&mut app, win, &base, "playing-episodes");
    app.update_window(win.into(), |_, w, cx| {
        w.dispatch_keystroke(gpui::Keystroke::parse("escape").unwrap(), cx);
    })
    .unwrap();
    action(&mut app, win, |v, cx| {
        v.send(Command::SetPaused(true));
        v.send(Command::SeekTo(124_000));
        v.interact(cx)
    });
    wait(&mut app, win, "near final episode threshold", |v| {
        v.output.playback.paused && v.output.playback.position_ms >= 123_750
    });
    shot(&mut app, win, &base, "playing-up-next");
    // With the automatic start off and no known kind of release, the user picks the source.
    action(&mut app, win, |v, cx| v.play_next_episode(cx));
    wait(&mut app, win, "Next episode opens a real source drawer", |v| {
        v.playback_panel_open()
    });
    shot(&mut app, win, &base, "playing-up-next-sources");
    let requests = clips.alternate_requests.load(Ordering::Relaxed);
    let first = crate::desktop::drawer_source(&mut app, win, 0);
    click(&mut app, win, first.0, first.1);
    wait(&mut app, win, "next season selected and actually decoded", |v| {
        matches!(&v.desktop.as_ref().unwrap().page,Page::Streams{video,..} if video=="tt0000002:2:1")
            && clips.alternate_requests.load(Ordering::Relaxed) > requests
            && v.output.frame.is_some()
            && v.output.playback.position_ms > 100
            && v.output.playback.position_ms < 15_000
    });
    assert!(
        data.progress()
            .unwrap()
            .entries()
            .iter()
            .any(|entry| entry.video_id == "tt0000002:1:1")
    );
    data.set(crate::services::settings::UP_NEXT_AUTO, true);
    let restart_first = |app: &mut HeadlessAppContext, win: WindowHandle<Player>| {
        action(app, win, |v, cx| {
            let Page::Streams { meta, .. } = v.app().page.clone() else {
                panic!()
            };
            v.stop(cx);
            v.streams(meta, "tt0000002:1:1".into(), cx)
        });
        wait(
            app,
            win,
            "first episode sources reload",
            |v| matches!(&v.desktop.as_ref().unwrap().page,Page::Streams{video,rows,..} if video=="tt0000002:1:1" && !rows.is_empty()),
        );
        action(app, win, |v, cx| {
            let Page::Streams { meta, video, rows } = v.app().page.clone() else {
                panic!()
            };
            v.play_row(meta, video, (*rows[0]).clone(), cx)
        });
        wait(app, win, "autoplay first episode actual frames", |v| {
            v.output.frame.is_some() && v.output.playback.position_ms > 100
        });
        action(app, win, |v, cx| {
            v.send(Command::SeekTo(124_000));
            v.interact(cx)
        });
        wait(
            app,
            win,
            "profile opt-in creates cancellable next episode countdown",
            Player::autoplay_waiting,
        );
    };
    restart_first(&mut app, win);
    shot(&mut app, win, &base, "playing-autoplay-countdown");
    app.update_window(win.into(), |_, w, cx| {
        w.dispatch_keystroke(gpui::Keystroke::parse("escape").unwrap(), cx);
    })
    .unwrap();
    wait(
        &mut app,
        win,
        "Escape cancels autoplay without closing the episode",
        |v| {
            !v.autoplay_waiting()
                && v.commands.is_some()
                && matches!(&v.desktop.as_ref().unwrap().page,Page::Streams{video,..} if video=="tt0000002:1:1")
        },
    );
    app.advance_clock(Duration::from_secs(10));
    app.run_until_parked();
    assert!(action(&mut app, win, |v, _| !v.autoplay_waiting()
        && matches!(&v.app().page,Page::Streams{video,..} if video=="tt0000002:1:1")));
    let requests = clips.alternate_requests.load(Ordering::Relaxed);
    // Headless GPUI uses its own deterministic timer clock. The decoder and HTTP remain real, so
    // the search needs real time before the countdown runs.
    let tick = |app: &mut HeadlessAppContext| {
        for _ in 0..12 {
            std::thread::sleep(Duration::from_millis(100));
            app.run_until_parked();
            app.advance_clock(Duration::from_secs(1));
        }
    };
    restart_first(&mut app, win);
    tick(&mut app);
    wait(
        &mut app,
        win,
        "opted-in countdown starts the aired episode",
        |v| {
            matches!(&v.desktop.as_ref().unwrap().page,Page::Streams{video,..} if video=="tt0000002:2:1")
                && clips.alternate_requests.load(Ordering::Relaxed) > requests
                && v.output.frame.is_some()
                && (100..15_000).contains(&v.output.playback.position_ms)
        },
    );
    data.set(crate::services::settings::STILL_WATCHING, true);
    data.set(crate::services::settings::STILL_WATCHING_THRESHOLD, 2);
    let settings = data.native_playback_settings().unwrap();
    assert!(settings.threshold.still_watching_enabled);
    assert_eq!(settings.threshold.still_watching_episode_threshold, 2);

    let reach_guard = |app: &mut HeadlessAppContext| {
        restart_first(app, win);
        tick(app);
        wait(app, win, "guard sequence automatic episode one", |v| {
            v.output.frame.is_some()
                && matches!(&v.desktop.as_ref().unwrap().page,Page::Streams{video,..} if video=="tt0000002:2:1")
        });
        action(app, win, |v, _| v.send(Command::SeekTo(124_000)));
        wait(
            app,
            win,
            "guard sequence second autoplay scheduled",
            Player::autoplay_waiting,
        );
        tick(app);
        wait(app, win, "guard sequence automatic episode two", |v| {
            v.output.frame.is_some()
                && matches!(&v.desktop.as_ref().unwrap().page,Page::Streams{video,..} if video=="tt0000002:2:2")
        });
        action(app, win, |v, _| v.send(Command::SeekTo(124_000)));
        wait(
            app,
            win,
            "still watching actually pauses decoder after two automatic episodes",
            |v| v.still_watching_open() && !v.autoplay_waiting() && v.output.playback.paused,
        );
    };
    reach_guard(&mut app);
    shot(&mut app, win, &base, "playing-still-watching");
    app.update_window(win.into(), |_, w, cx| {
        w.dispatch_keystroke(gpui::Keystroke::parse("escape").unwrap(), cx);
    })
    .unwrap();
    wait(
        &mut app,
        win,
        "Escape stops playback without loading next episode",
        |v| {
            !v.still_watching_open()
                && v.commands.is_none()
                && matches!(&v.desktop.as_ref().unwrap().page,Page::Streams{video,..} if video=="tt0000002:2:2")
        },
    );

    reach_guard(&mut app);
    action(&mut app, win, |v, cx| v.play_next_episode(cx));
    tick(&mut app);
    wait(
        &mut app,
        win,
        "confirmed Continue decodes the next ordinary source",
        |v| {
            !v.still_watching_open()
                && v.output.frame.is_some()
                && (100..15_000).contains(&v.output.playback.position_ms)
                && matches!(&v.desktop.as_ref().unwrap().page, Page::Streams{video,..} if video=="tt0000002:2:3")
        },
    );

    reach_guard(&mut app);
    for _ in 0..nuvio_player::next_episode::STILL_WATCHING_COUNTDOWN_SECONDS {
        app.run_until_parked();
        app.advance_clock(Duration::from_secs(1));
    }
    wait(
        &mut app,
        win,
        "watcher confirmation expires without starting another episode",
        |v| {
            !v.still_watching_open()
                && v.commands.is_none()
                && matches!(&v.desktop.as_ref().unwrap().page,Page::Streams{video,..} if video=="tt0000002:2:2")
        },
    );

    let local = base.join("profile-local.mkv");
    let caption = base.join("embedded-languages.srt");
    std::fs::write(
        &caption,
        "1\n00:00:00,000 --> 00:00:04,000\nEmbedded language fixture\n",
    )
    .unwrap();
    assert!(
        std::process::Command::new("ffmpeg")
            .args(["-y", "-v", "error", "-i"])
            .arg(base.join("clip.mp4"))
            .args([
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=880",
                "-i",
            ])
            .arg(&caption)
            .arg("-i")
            .arg(&caption)
            .args([
                "-map",
                "0:v",
                "-map",
                "1:a",
                "-map",
                "2:a",
                "-map",
                "3:s",
                "-map",
                "4:s",
                "-map_chapters",
                "-1",
                "-t",
                "5",
                "-c:v",
                "copy",
                "-c:a",
                "aac",
                "-metadata:s:a:0",
                "language=eng",
                "-metadata:s:a:1",
                "language=fra",
                "-c:s",
                "srt",
                "-metadata:s:s:0",
                "language=eng",
                "-metadata:s:s:1",
                "language=fra",
            ])
            .arg(&local)
            .status()
            .unwrap()
            .success()
    );
    data.set(crate::services::settings::AUDIO, "fr");
    data.set(crate::services::settings::SUBTITLE, "ja");
    data.set(crate::services::settings::SUBTITLE_SECONDARY, "fre");
    let prefs = data.native_playback_settings().unwrap();
    assert_eq!(prefs.secondary_subtitle.as_deref(), Some("fr"));
    let key = nuvio_storage::profile_setting_key("secondary_preferred_subtitle_language", data.profile);
    // What is stored stays as it was written; reading it makes the codes alike.
    assert_eq!(data.db.get_setting(&key).unwrap().as_deref(), Some("fre"));
    action(&mut app, win, |v, cx| {
        v.stop(cx);
        v.app().navigate(Page::Setting("Player".into()), false);
        // Same entry point reached when the Settings file picker returns a selected path;
        // the offscreen fixture does not require the platform's actual file dialog.
        v.open(local.to_str().unwrap(), cx)
    });
    wait(
        &mut app,
        win,
        "profile preferences select actual French audio and fallback subtitles in a local file",
        |v| {
            v.output.frame.is_some()
                && !v.integrated_playback()
                && v.output.chapters.is_empty()
                && v.output
                    .playback
                    .audio_tracks
                    .iter()
                    .any(|t| t.selected && t.language == "fra")
                && v.output
                    .playback
                    .subtitle_tracks
                    .iter()
                    .any(|t| t.selected && t.language == "fra")
        },
    );
}

#[test]
#[ignore = "run tools/verify-desktop.sh with Vulkan/real fonts/libmpv"]
fn real_desktop_guest_lifecycle() {
    let base = PathBuf::from(std::env::var_os("NUVIO_APP_SMOKE_DIR").expect("Use tools/verify-desktop.sh"));
    assert_eq!(
        std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from),
        Some(base.join("config"))
    );
    let provider = Provider::serve(vec![]);
    let server = provider.base.clone();
    let root = base.join("guest-account");
    std::fs::create_dir_all(&root).unwrap();
    let mut app = HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        Arc::new(crate::assets::Assets),
        gpui_platform::current_headless_renderer,
    );
    app.update(|cx| crate::assets::load_fonts(cx));
    let win = app
        .open_window(size(px(1024.), px(576.)), |w, cx| {
            cx.new(|cx| {
                let mut p = Player::new(w, cx);
                p.start_host(move || Host::configured(&root, &server, "test-key"), cx);
                p
            })
        })
        .unwrap();
    app.simulate_window_scale_factor_change(win.into(), 1.0);
    app.update_window(win.into(), |_, w, cx| {
        w.simulate_mouse_move(gpui::point(px(1000.), px(552.)), cx);
        w.draw(cx).clear(cx)
    })
    .unwrap();
    wait(&mut app, win, "sign-in", |v| {
        matches!(v.desktop.as_ref().unwrap().page, Page::Auth)
    });
    shot(&mut app, win, &base, "auth");
    action(&mut app, win, |v, cx| v.login(true, cx));
    wait(&mut app, win, "guest profiles", |v| {
        matches!(&v.desktop.as_ref().unwrap().page, Page::Profiles(_))
    });
    shot(&mut app, win, &base, "profiles");
    action(&mut app, win, |v, cx| v.profile_editor(true, cx));
    wait(&mut app, win, "add profile", |v| {
        matches!(&v.desktop.as_ref().unwrap().page, Page::EditProfile(_))
    });
    shot(&mut app, win, &base, "edit-profile");
    click(&mut app, win, 421., 223.);
    action(&mut app, win, |v, _| {
        if let Page::EditProfile(draft) = &mut v.app().page {
            draft.avatar_color_hex = "#A459D1".into(); // same visual fixture as the packaged reference
        }
    });
    app.update_window(win.into(), |_, w, cx| {
        for key in ["f", "i", "x", "t", "u", "r", "e"] {
            w.dispatch_keystroke(gpui::Keystroke::parse(key).unwrap(), cx);
        }
        // The shifted left/right pair first extends and then shrinks the same selection.
        for key in ["shift-left", "shift-left", "shift-right", "e"] {
            w.dispatch_keystroke(gpui::Keystroke::parse(key).unwrap(), cx);
        }
        w.dispatch_keystroke(gpui::Keystroke::parse("enter").unwrap(), cx);
    })
    .unwrap();
    wait(&mut app, win, "first created profile entered Home", |v| {
        matches!(v.desktop.as_ref().unwrap().page, Page::Section(Section::Home))
            && !v.desktop.as_ref().unwrap().loading
    });
    assert_eq!(
        action(&mut app, win, |v, _| v.app().profile_name.clone()),
        "fixture"
    );
    action(&mut app, win, |v, cx| v.profile_editor(false, cx));
    wait(
        &mut app,
        win,
        "existing profile edit",
        |v| matches!(&v.desktop.as_ref().unwrap().page,Page::EditProfile(d) if d.profile_index==Some(1)),
    );
    shot(&mut app, win, &base, "profile-form-edit-native");
    click(&mut app, win, 40., 34.);
    wait(&mut app, win, "editor Back leaves profile data untouched", |v| {
        matches!(v.desktop.as_ref().unwrap().page, Page::Section(Section::Home))
    });
    action(&mut app, win, |v, cx| v.open_setting("Profiles", cx));
    wait(&mut app, win, "manual profile picker", |v| {
        matches!(v.desktop.as_ref().unwrap().page, Page::Profiles(_))
    });
    action(&mut app, win, |v, cx| v.profile_editor(true, cx));
    wait(&mut app, win, "second profile editor", |v| {
        matches!(v.desktop.as_ref().unwrap().page, Page::EditProfile(_))
    });
    action(&mut app, win, |v, cx| {
        v.app().fields.name = "Second guest".into();
        if let Page::EditProfile(draft) = &mut v.app().page {
            draft.avatar_color_hex = "#A459D1".into();
        }
        v.save_profile(cx)
    });
    wait(
        &mut app,
        win,
        "manual profile selection",
        |v| matches!(&v.desktop.as_ref().unwrap().page,Page::Profiles(s) if s.profiles.len()==2),
    );
    app.update_window(win.into(), |_, w, cx| w.draw(cx).clear(cx))
        .unwrap();
    wait(&mut app, win, "profile mesh uploaded", |_| {
        super::profile_picker::any_mesh_ready()
    });
    shot(&mut app, win, &base, "profiles-two");
    let profile_frame = image::open(base.join("profiles-two.png")).unwrap().to_rgba8();
    let corner = profile_frame.get_pixel(4, 4).0;
    assert!(
        corner[2] > corner[1] + 8,
        "expected the painted profile-colored mesh, got {corner:?}"
    );
    let original_profiles = action(&mut app, win, |v, cx| {
        let Page::Profiles(original) = v.app().page.clone() else {
            panic!()
        };
        let mut locked = original.clone();
        let demo = locked.profiles.iter_mut().find(|p| p.name == "fixture").unwrap();
        demo.pin_enabled = true;
        let (index, name) = (demo.profile_index, demo.name.clone());
        v.app().page = Page::Profiles(locked);
        v.enter_profile(index, name, true, cx);
        original
    });
    shot(&mut app, win, &base, "profile-pin-native");
    click(&mut app, win, 436., 238.);
    click(&mut app, win, 512., 238.);
    app.update_window(win.into(), |_, w, cx| {
        w.dispatch_keystroke(gpui::Keystroke::parse("backspace").unwrap(), cx);
    })
    .unwrap();
    assert_eq!(action(&mut app, win, |v, _| v.app().fields.pin.len()), 1);
    // Only the UI's synthetic locked snapshot was modified. Do not send PIN attempts.
    app.update_window(win.into(), |_, w, cx| {
        w.dispatch_keystroke(gpui::Keystroke::parse("escape").unwrap(), cx);
    })
    .unwrap();
    assert!(action(&mut app, win, |v, _| v.app().selected_profile.is_none()
        && v.app().fields.pin.is_empty()));
    action(&mut app, win, move |v, cx| {
        v.app().page = Page::Profiles(original_profiles);
        cx.notify()
    });
    action(&mut app, win, |v, cx| {
        let Page::Profiles(s) = v.app().page.clone() else {
            panic!()
        };
        let p = s.profiles.into_iter().find(|p| p.name == "Second guest").unwrap();
        v.enter_profile(p.profile_index, p.name, p.pin_enabled, cx)
    });
    wait(&mut app, win, "selected guest", |v| {
        matches!(v.desktop.as_ref().unwrap().page, Page::Section(Section::Home))
            && !v.desktop.as_ref().unwrap().loading
    });
    let scoped = action(&mut app, win, |v, _| v.app().data.clone().unwrap());
    assert_ne!(scoped.profile, 1);
    action(&mut app, win, |v, cx| v.open_setting("Account", cx));
    wait(&mut app, win, "account status loaded", |v| {
        v.desktop
            .as_ref()
            .is_some_and(|d| d.native_settings.account_user().is_some())
    });
    action(&mut app, win, |v, cx| v.ask_sign_out(cx));
    shot(&mut app, win, &base, "account-signout-native");
    action(&mut app, win, |v, cx| v.signout(cx));
    wait(&mut app, win, "signed out", |v| {
        matches!(v.desktop.as_ref().unwrap().page, Page::Auth)
    });
    assert!(action(&mut app, win, |v, _| v.app().data.is_none()));
    assert!(
        scoped.library().is_err(),
        "revoked account database handle remained readable"
    );
}

#[test]
#[ignore = "run tools/verify-desktop.sh with Vulkan/real fonts"]
fn real_desktop_details_art_escape_and_library() {
    let base = PathBuf::from(std::env::var_os("NUVIO_APP_SMOKE_DIR").expect("Use tools/verify-desktop.sh"));
    assert_eq!(
        std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from),
        Some(base.join("config"))
    );
    assert_eq!(
        std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from),
        Some(base.join("cache"))
    );
    // The configuration is distinct from the guest, playback, and Settings tests.
    let config = base.join("details-app");
    std::fs::create_dir_all(&config).unwrap();
    let fixture = Provider::serve(vec![]);
    let host = Host::configured(&config, "", "").unwrap();
    let data = rt().block_on(host.select(1, "")).unwrap();
    let manifest = format!("{}/manifest.json", fixture.base);
    let poster = format!("{}/poster.png", fixture.base);
    rt().block_on(data.addons().install(&data.client, &manifest, true))
        .unwrap();
    let mut app = HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        Arc::new(crate::assets::Assets),
        gpui_platform::current_headless_renderer,
    );
    app.update(|cx| crate::assets::load_fonts(cx));
    let open = |app: &mut HeadlessAppContext, height: f32| {
        let host = host.clone();
        let win = app
            .open_window(size(px(1024.), px(height)), |w, cx| {
                cx.new(|cx| {
                    let mut player = Player::new(w, cx);
                    player.start_host(move || Ok(host), cx);
                    player
                })
            })
            .unwrap();
        app.simulate_window_scale_factor_change(win.into(), 1.);
        wait(app, win, "owned local Home", |v| {
            v.desktop.as_ref().is_some_and(|d| d.data.is_some())
        });
        action(app, win, |v, cx| {
            v.open_details("movie".into(), "tt0000001".into(), cx)
        });
        wait(app, win, "network Details with playable metadata", |v| {
            v.desktop.as_ref().is_some_and(|d| {
                d.details.target.is_some() && matches!(&d.page, Page::Details(m) if m.name == "Fixture movie")
            })
        });
        app.update_window(win.into(), |_, w, cx| {
            w.simulate_mouse_move(gpui::point(px(1000.), px(height - 8.)), cx);
            w.draw(cx).clear(cx)
        })
        .unwrap();
        wait(
            app,
            win,
            "guarded Details poster and accurate palette swatch",
            |v| {
                v.desktop
                    .as_ref()
                    .is_some_and(|d| d.artwork.detail_swatch(&poster) == Some(0x5090c0))
            },
        );
        glide(app, win);
        win
    };
    let win = open(&mut app, 576.);
    shot(&mut app, win, &base, "details-matched");
    let win = open(&mut app, 860.);
    app.update_window(win.into(), |_, w, cx| w.draw(cx).clear(cx))
        .unwrap();
    let tall = app.capture_screenshot(win.into()).unwrap();
    assert_eq!(tall.dimensions(), (1024, 860));
    let color_at_left = tall.get_pixel(4, 4).0;
    assert!(
        (39..=43).contains(&color_at_left[0])
            && (65..=71).contains(&color_at_left[1])
            && (85..=90).contains(&color_at_left[2]),
        "painted palette tint: {color_at_left:?}"
    );
    let pill = tall.get_pixel(114, 592).0;
    assert_eq!(
        pill[..3],
        [245, 247, 248],
        "official 56 px Details pill not visibly present"
    );
    tall.save(base.join("details-tall-matched.png")).unwrap();
    click(&mut app, win, 520., 592.);
    wait(&mut app, win, "pointer opened Details actions", |v| {
        v.desktop.as_ref().unwrap().details_menu
    });
    app.update_window(win.into(), |_, w, cx| {
        w.dispatch_keystroke(gpui::Keystroke::parse("escape").unwrap(), cx);
    })
    .unwrap();
    wait(
        &mut app,
        win,
        "Escape closed actions without leaving Details",
        |v| {
            v.desktop
                .as_ref()
                .is_some_and(|d| !d.details_menu && matches!(d.page, Page::Details(_)))
        },
    );
    click(&mut app, win, 520., 592.);
    glide(&mut app, win);
    click(&mut app, win, 452., 592.);
    wait(&mut app, win, "clicking Add to library persisted", |v| {
        v.desktop.as_ref().is_some_and(|d| d.saved)
    });
    assert_eq!(data.library().unwrap().len(), 1);
}

#[test]
#[ignore = "requires an isolated native renderer; use tools/verify-desktop.sh"]
fn real_desktop_cold_and_warm_application_links() {
    let base = PathBuf::from(std::env::var_os("NUVIO_APP_SMOKE_DIR").expect("Use tools/verify-desktop.sh"));
    assert_eq!(
        std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from),
        Some(base.join("config"))
    );
    let root = base.join("uri-fixture");
    let cold = crate::launch::parse(
        ["--open-uri", "nuvio-gpui://downloads"]
            .into_iter()
            .map(std::ffi::OsString::from),
    )
    .unwrap();
    let crate::launch::Launch::App(Some(link)) = cold else {
        panic!("bad cold route")
    };
    let mut app = HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        Arc::new(crate::assets::Assets),
        gpui_platform::current_headless_renderer,
    );
    app.update(|cx| crate::assets::load_fonts(cx));
    let win = app
        .open_window(size(px(1024.), px(576.)), move |w, cx| {
            cx.new(|cx| {
                let mut p = Player::new(w, cx);
                p.desktop = Some(Desktop::new());
                p.app().navigate(Page::Auth, false);
                p.receive_app_link(link, cx);
                assert!(
                    p.pending_link.is_some() && matches!(p.app().page, Page::Auth) && p.commands.is_none()
                );
                p.start_host(move || Host::configured(&root, "", ""), cx);
                p
            })
        })
        .unwrap();
    wait(
        &mut app,
        win,
        "queued cold link consumed after selecting local profile",
        |v| {
            v.pending_link.is_none()
                && v.desktop.as_ref().is_some_and(|a| {
                    !a.loading && matches!(a.page, Page::LibraryExtras(library::Screen::Downloads(..)))
                })
        },
    );
    let before = action(&mut app, win, |v, _| {
        v.app().data.as_ref().unwrap().addon_list().unwrap().len()
    });
    action(&mut app, win, |v, cx| {
        v.receive_app_link(
            crate::launch::app_link("nuvio-gpui://fixture.invalid/manifest.json").unwrap(),
            cx,
        )
    });
    wait(&mut app, win, "warm link prefills, never installs", |v| {
        v.desktop.as_ref().is_some_and(|a| {
            !a.loading
                && matches!(a.page, Page::Section(Section::Addons))
                && a.fields.addon == "https://fixture.invalid/manifest.json"
                && a.fields.focus == Some(Field::Addon)
        })
    });
    action(&mut app, win, |v, cx| {
        assert_eq!(v.app().data.as_ref().unwrap().addon_list().unwrap().len(), before);
        v.receive_app_link(
            crate::launch::app_link("https://nuvio.tv/party/K7M2QX").unwrap(),
            cx,
        );
        assert!(matches!(v.app().page, Page::Party));
        assert!(v.commands.is_none());
    });
    // The code is typed in, letter after letter.
    for _ in 0..16 {
        app.advance_clock(Duration::from_millis(60));
        app.run_until_parked();
    }
    assert_eq!(
        action(&mut app, win, |v, _| v.app().fields.party_code.clone()),
        "K7M2QX"
    );
}

#[test]
#[ignore = "run tools/verify-desktop.sh with Vulkan/real fonts"]
fn real_desktop_auth_focus_mask_and_fullscreen() {
    let base = PathBuf::from(std::env::var_os("NUVIO_APP_SMOKE_DIR").expect("Use tools/verify-desktop.sh"));
    assert_eq!(
        std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from),
        Some(base.join("config"))
    );
    assert_eq!(
        std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from),
        Some(base.join("cache"))
    );
    let root = base.join("auth-visual-app");
    std::fs::create_dir_all(&root).unwrap();
    // Starts unauthenticated against the disposable provider. This test never submits
    // email, password, sign-up, or device-link requests.
    let provider = Provider::serve(vec![]);
    let endpoint = provider.base.clone();
    let mut app = HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        Arc::new(crate::assets::Assets),
        gpui_platform::current_headless_renderer,
    );
    app.update(|cx| crate::assets::load_fonts(cx));
    let win = app
        .open_window(size(px(1024.), px(576.)), |w, cx| {
            cx.new(|cx| {
                let mut player = Player::new(w, cx);
                player.start_host(move || Host::configured(&root, &endpoint, "isolated"), cx);
                player
            })
        })
        .unwrap();
    app.simulate_window_scale_factor_change(win.into(), 1.);
    wait(&mut app, win, "unsubmitted Auth route", |v| {
        v.desktop
            .as_ref()
            .is_some_and(|d| matches!(d.page, Page::Auth) && !d.loading)
    });
    let _ = app.update_window(win.into(), |_, w, cx| w.draw(cx).clear(cx));
    wait(&mut app, win, "Auth background raster", |_| {
        super::auth::background_ready()
    });
    shot(&mut app, win, &base, "auth-signin-native");
    click(&mut app, win, 752., 129.);
    wait(&mut app, win, "mouse focus entered Email", |v| {
        v.desktop.as_ref().unwrap().fields.focus == Some(Field::Email)
    });
    app.update_window(win.into(), |_, w, cx| {
        w.draw(cx).clear(cx);
        for key in ["f", "i", "x", "t", "u", "r", "e"] {
            w.dispatch_keystroke(gpui::Keystroke::parse(key).unwrap(), cx);
        }
    })
    .unwrap();
    assert_eq!(
        action(&mut app, win, |v, _| v.app().fields.email.clone()),
        "fixture"
    );
    app.update_window(win.into(), |_, w, cx| {
        w.dispatch_keystroke(gpui::Keystroke::parse("tab").unwrap(), cx);
    })
    .unwrap();
    wait(&mut app, win, "Tab enters protected Password", |v| {
        v.desktop
            .as_ref()
            .is_some_and(|d| d.fields.email == "fixture" && d.fields.focus == Some(Field::Password))
    });
    app.update_window(win.into(), |root, w, cx| {
        w.draw(cx).clear(cx);
        for key in ["s", "e", "c", "r", "e", "t"] {
            w.dispatch_keystroke(gpui::Keystroke::parse(key).unwrap(), cx);
        }
        root.downcast::<Player>().ok().unwrap().update(cx, |v, cx| {
            let mut adjusted = None;
            let shown = gpui::EntityInputHandler::text_for_range(v, 0..6, &mut adjusted, w, cx).unwrap();
            assert_eq!(shown, "••••••");
        });
        let previous_fullscreen = w.is_fullscreen();
        w.dispatch_keystroke(gpui::Keystroke::parse("f11").unwrap(), cx);
        assert_ne!(w.is_fullscreen(), previous_fullscreen);
        w.dispatch_event(
            gpui::PlatformInput::KeyDown(gpui::KeyDownEvent {
                keystroke: gpui::Keystroke::parse("f11").unwrap(),
                is_held: true,
                prefer_character_input: false,
            }),
            cx,
        );
        assert_ne!(
            w.is_fullscreen(),
            previous_fullscreen,
            "repeat must not toggle F11 back"
        );
        w.dispatch_keystroke(gpui::Keystroke::parse("f11").unwrap(), cx);
        assert_eq!(w.is_fullscreen(), previous_fullscreen);
        w.simulate_mouse_move(gpui::point(px(1000.), px(552.)), cx);
    })
    .unwrap();
    click(&mut app, win, 547., 107.);
    shot(&mut app, win, &base, "auth-password-native");
    // Match the reference's independently opened empty signup fixture. The secure account
    // service is never invoked; clear the synthetic fixture inputs via real keyboard events.
    for y in [129., 201.] {
        click(&mut app, win, 750., y);
        app.update_window(win.into(), |_, w, cx| {
            w.draw(cx).clear(cx);
            w.dispatch_keystroke(gpui::Keystroke::parse("ctrl-a").unwrap(), cx);
            w.dispatch_keystroke(gpui::Keystroke::parse("backspace").unwrap(), cx);
        })
        .unwrap();
    }
    // Password still has the focus. With a wider font the text above takes another line, and what is
    // below it moves down: Sign Up keeps its distance from the field.
    let password = app
        .update_window(win.into(), |root, w, cx| {
            w.draw(cx).clear(cx);
            let player = root.downcast::<Player>().ok().unwrap();
            let a = player.read(cx).desktop.as_ref().unwrap();
            assert_eq!(a.fields.focus, Some(Field::Password));
            a.spatial.focused_center(w).expect("Password is on the page")
        })
        .unwrap();
    click(&mut app, win, 547., 107.);
    click(&mut app, win, 876., f32::from(password.y) + 135.);
    wait(&mut app, win, "mouse selected Sign Up without submission", |v| {
        v.desktop.as_ref().is_some_and(|d| d.signup && !d.loading)
    });
    click(&mut app, win, 547., 107.);
    shot(&mut app, win, &base, "auth-signup-native");
}

#[test]
#[ignore = "native GPUI renderer and isolated settings file; use tools/verify-desktop.sh"]
fn real_desktop_dutch_language_choice_persists() {
    let base = PathBuf::from(std::env::var_os("NUVIO_APP_SMOKE_DIR").expect("Use tools/verify-desktop.sh"));
    assert_eq!(
        std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from),
        Some(base.join("config"))
    );
    let root = base.join("language-fixture");
    let prefs = root.join(nuvio_storage::app_language::FILE_NAME);
    let initial = crate::locale::Locale::load(prefs.clone(), "en-US".into());
    let mut app = HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        Arc::new(crate::assets::Assets),
        gpui_platform::current_headless_renderer,
    );
    app.update(|cx| {
        crate::assets::load_fonts(cx);
        cx.set_global(initial);
    });
    let win = app
        .open_window(size(px(1024.), px(860.)), move |w, cx| {
            cx.new(|cx| {
                let mut v = Player::new(w, cx);
                v.start_host(move || Host::configured(&root, "", ""), cx);
                v
            })
        })
        .unwrap();
    wait(&mut app, win, "locale fixture Home", |v| {
        v.desktop
            .as_ref()
            .is_some_and(|d| matches!(d.page, Page::Section(Section::Home)) && !d.loading)
    });
    action(&mut app, win, |v, cx| {
        v.open_setting("Appearance", cx);
        v.choose_app_language("nl", cx);
    });
    wait(&mut app, win, "locale write", |v| {
        v.desktop.as_ref().is_some_and(|d| !d.loading)
            && nuvio_storage::app_language::load(&prefs).as_deref() == Some("nl")
    });
    action(&mut app, win, |v, cx| {
        assert_eq!(Section::Search.caption(cx), "Zoeken");
        v.section(Section::Search, cx);
    });
    app.update_window(win.into(), |_, w, cx| w.draw(cx).clear(cx))
        .unwrap();
    app.capture_screenshot(win.into())
        .unwrap()
        .save(base.join("search-language-nl.png"))
        .unwrap();
    action(&mut app, win, |v, cx| {
        assert_eq!(
            crate::locale::tr(cx, "addons_section_overview", "Overview"),
            "Overzicht"
        );
        v.section(Section::Addons, cx);
    });
    wait(&mut app, win, "localized addon manager", |v| {
        v.desktop
            .as_ref()
            .is_some_and(|d| matches!(d.page, Page::Section(Section::Addons)) && !d.loading)
    });
    app.update_window(win.into(), |_, w, cx| w.draw(cx).clear(cx))
        .unwrap();
    app.capture_screenshot(win.into())
        .unwrap()
        .save(base.join("addons-language-nl.png"))
        .unwrap();
}

#[test]
#[ignore = "native GPUI keyboard input against disposable storage; use tools/verify-desktop.sh"]
fn real_desktop_tab_activates_addons_and_edits_manifest() {
    let base = PathBuf::from(std::env::var_os("NUVIO_APP_SMOKE_DIR").expect("Use tools/verify-desktop.sh"));
    assert_eq!(
        std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from),
        Some(base.join("config"))
    );
    let root = base.join("keyboard-fixture");
    let mut app = HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        Arc::new(crate::assets::Assets),
        gpui_platform::current_headless_renderer,
    );
    app.update(|cx| crate::assets::load_fonts(cx));
    let win = app
        .open_window(size(px(1024.), px(576.)), move |w, cx| {
            cx.new(|cx| {
                let mut v = Player::new(w, cx);
                v.start_host(move || Host::configured(&root, "", ""), cx);
                v
            })
        })
        .unwrap();
    wait(&mut app, win, "keyboard local home", |v| {
        v.desktop
            .as_ref()
            .is_some_and(|d| matches!(d.page, Page::Section(Section::Home)) && !d.loading)
    });
    let keys = |app: &mut HeadlessAppContext, key: &'static str| {
        app.update_window(win.into(), |_, w, cx| {
            w.draw(cx).clear(cx);
            let stroke = gpui::Keystroke::parse(key).unwrap();
            w.dispatch_keystroke(stroke.clone(), cx);
            w.dispatch_event(
                gpui::PlatformInput::KeyUp(gpui::KeyUpEvent { keystroke: stroke }),
                cx,
            );
            w.draw(cx).clear(cx);
        })
        .unwrap();
        app.run_until_parked();
    };
    // Empty Home has no Addons CTA in the original. Tab to the same Settings
    // shell control in either navigation layout, then use its real Settings search.
    let settings_tab_focused = |app: &mut HeadlessAppContext| {
        app.update_window(win.into(), |root, w, cx| {
            root.downcast::<Player>()
                .ok()
                .unwrap()
                .update(cx, |v, _| v.app().spatial.selected(w).as_deref() == Some("nav:3"))
        })
        .unwrap()
    };
    for _ in 0..24 {
        keys(&mut app, "tab");
        if settings_tab_focused(&mut app) {
            break;
        }
    }
    assert!(
        settings_tab_focused(&mut app),
        "Settings shell tab must be reachable from empty Home"
    );
    keys(&mut app, "enter");
    wait(&mut app, win, "keyboard opened the real Settings root", |v| {
        v.desktop
            .as_ref()
            .is_some_and(|d| matches!(d.page, Page::Section(Section::Settings)) && !d.loading)
    });
    for _ in 0..32 {
        keys(&mut app, "tab");
        if action(&mut app, win, |v, _| {
            v.app().fields.focus == Some(Field::SettingsSearch)
        }) {
            break;
        }
    }
    assert!(
        action(&mut app, win, |v, _| v.app().fields.focus
            == Some(Field::SettingsSearch)),
        "Settings search textbox must be reachable by keyboard"
    );
    for key in ["a", "d", "d", "o", "n", "s"] {
        keys(&mut app, key);
    }
    assert_eq!(
        action(&mut app, win, |v, _| v
            .app()
            .fields
            .get(Field::SettingsSearch)
            .to_owned()),
        "addons"
    );
    // The results follow what is typed. After the field come its button that clears it, the page
    // that Addons is on, and Addons itself.
    for _ in 0..3 {
        keys(&mut app, "tab");
    }
    keys(&mut app, "enter");
    wait(
        &mut app,
        win,
        "Settings Search result opened canonical Addons",
        |v| {
            v.desktop
                .as_ref()
                .is_some_and(|d| matches!(d.page, Page::Section(Section::Addons)) && !d.loading)
        },
    );
    // The real tab ring can focus a native textbox by keyboard alone. No mocked click or submit.
    for _ in 0..24 {
        keys(&mut app, "tab");
        if action(&mut app, win, |v, _| v.app().fields.focus == Some(Field::Addon)) {
            break;
        }
    }
    assert!(action(&mut app, win, |v, _| v.app().fields.focus == Some(Field::Addon)));
    keys(&mut app, "x");
    assert_eq!(action(&mut app, win, |v, _| v.app().fields.addon.clone()), "x");
    keys(&mut app, "tab");
    assert!(action(&mut app, win, |v, _| v.app().fields.focus != Some(Field::Addon)));
    keys(&mut app, "shift-tab");
    assert!(action(&mut app, win, |v, _| v.app().fields.focus == Some(Field::Addon)));
}

mod performance;
mod performance_playback;

#[test]
#[ignore = "requires an isolated native renderer; use tools/verify-desktop.sh"]
fn real_desktop_metadata_credits() {
    use nuvio_metadata::tmdb::TmdbSettingsPatch;
    let base = PathBuf::from(std::env::var_os("NUVIO_APP_SMOKE_DIR").expect("Use tools/verify-desktop.sh"));
    assert_eq!(
        std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from),
        Some(base.join("config"))
    );
    assert_eq!(
        std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from),
        Some(base.join("cache"))
    );
    let root = base.join("credits-app");
    std::fs::create_dir_all(&root).unwrap();
    let fixture = Provider::serve(vec![]);
    let host = Host::configured(&root, "", "").unwrap();
    let data = rt().block_on(host.select(1, "")).unwrap();
    let client = services::people::MetadataClient::fixture(&format!("{}/3/", fixture.base));
    rt().block_on(
        data.addons()
            .install(&data.client, &format!("{}/manifest.json", fixture.base), true),
    )
    .unwrap();
    data.change_metadata_preferences(TmdbSettingsPatch {
        enabled: Some(false),
        ..Default::default()
    })
    .unwrap();

    let mut app = HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        Arc::new(crate::assets::Assets),
        gpui_platform::current_headless_renderer,
    );
    app.update(|cx| crate::assets::load_fonts(cx));
    let win = app
        .open_window(size(px(1024.), px(576.)), move |w, cx| {
            cx.new(|cx| {
                let mut player = Player::new(w, cx);
                player.start_host(move || Ok(host), cx);
                player
            })
        })
        .unwrap();
    app.simulate_window_scale_factor_change(win.into(), 1.);
    wait(&mut app, win, "scoped metadata profile", |v| {
        v.desktop.as_ref().is_some_and(|d| d.data.is_some())
    });
    action(&mut app, win, move |v, cx| {
        let data = v.app().data.as_mut().unwrap();
        data.metadata = client;
        // The metadata endpoints are all loopback; explicitly do not look up TMDB CDN artwork.
        data.images = None;
        v.open_details("movie".into(), "tt0000003".into(), cx);
    });
    wait(&mut app, win, "addon cast with a positive identifier", |v| {
        v.desktop.as_ref().is_some_and(|a| {
            matches!(&a.page, Page::Details(m)
            if m.cast.first().is_some_and(|c| c.tmdb_id == Some(42)))
        })
    });
    let person = |v: &mut Player, cx: &mut Context<Player>| {
        let Page::Details(m) = &v.app().page else {
            panic!("expected Details")
        };
        let actor = &m.cast[0];
        let query = people::Query::Person {
            id: actor.tmdb_id.unwrap(),
            label: actor.name.clone(),
            prefer_crew: false,
        };
        v.open_people(query, cx);
    };
    action(&mut app, win, person);
    wait(&mut app, win, "disabled provider stays unavailable", |v| {
        v.desktop
            .as_ref()
            .is_some_and(|a| matches!(&a.page, Page::People(p) if p.test_unavailable()))
    });
    let prefs = data
        .change_metadata_preferences(TmdbSettingsPatch {
            enabled: Some(true),
            api_key: Some("fixture-metadata-key".into()),
            ..Default::default()
        })
        .unwrap();
    assert!(prefs.enabled && !prefs.api_key.is_empty());
    action(&mut app, win, |v, cx| v.back_screen(cx));
    action(&mut app, win, person);
    wait(
        &mut app,
        win,
        "real loopback TMDB biography and a typed credit",
        |v| {
            v.desktop
                .as_ref()
                .is_some_and(|a| matches!(&a.page, Page::People(p) if p.test_credit("tmdb:701")))
        },
    );
    shot(&mut app, win, &base, "metadata-person");
    // The first credit, right of the biography.
    click(&mut app, win, 520., 215.);
    wait(
        &mut app,
        win,
        "credit pointer opened title through guarded IMDb resolution",
        |v| {
            v.desktop.as_ref().is_some_and(
                |a| matches!(&a.page, Page::Details(m) if m.id == "tt0000001" && m.name == "Fixture movie"),
            )
        },
    );
    action(&mut app, win, |v, cx| v.back_screen(cx));
    wait(&mut app, win, "back retained Person and credits", |v| {
        v.desktop
            .as_ref()
            .is_some_and(|a| matches!(&a.page, Page::People(p) if p.test_credit("tmdb:701")))
    });
    action(&mut app, win, |v, cx| v.back_screen(cx));
    wait(
        &mut app,
        win,
        "original movie and its own play target restored",
        |v| {
            v.desktop.as_ref().is_some_and(|a| {
                matches!(&a.page, Page::Details(m) if m.id == "tt0000003")
                    && a.details.target.as_deref() == Some("tt0000003")
            })
        },
    );
    let company = nuvio_metadata::tmdb::metadata::TmdbEntityKind::Company;
    let network = nuvio_metadata::tmdb::metadata::TmdbEntityKind::Network;
    for (kind, id, label, expected) in [
        (company, 9, "Catalog Studio", "tt0000003"),
        (network, 8, "Catalog Network", "tt0000002"),
    ] {
        action(&mut app, win, move |v, cx| {
            v.open_people(
                people::Query::Entity {
                    id,
                    kind,
                    source: "movie".into(),
                    label: label.into(),
                },
                cx,
            )
        });
        wait(&mut app, win, "real entity page one", |v| {
            v.desktop
                .as_ref()
                .is_some_and(|a| matches!(&a.page, Page::People(p) if p.test_entity(label, 1)))
        });
        shot(
            &mut app,
            win,
            &base,
            if id == 9 {
                "metadata-company"
            } else {
                "metadata-network"
            },
        );
        action(&mut app, win, |v, cx| v.next_entity_page(0, cx));
        wait(&mut app, win, "loopback entity page two", |v| {
            v.desktop
                .as_ref()
                .is_some_and(|a| matches!(&a.page, Page::People(p) if p.test_entity(label, 2)))
        });
        // The second poster of the row, right of the company.
        click(&mut app, win, 707., 214.);
        wait(
            &mut app,
            win,
            "second-page poster resolves its correct entity title",
            |v| {
                v.desktop
                    .as_ref()
                    .is_some_and(|a| matches!(&a.page, Page::Details(m) if m.id == expected))
            },
        );
        action(&mut app, win, |v, cx| v.back_screen(cx));
        action(&mut app, win, |v, cx| v.back_screen(cx));
    }
    action(&mut app, win, |v, cx| {
        v.open_details("movie".into(), "tmdb:701".into(), cx)
    });
    wait(&mut app, win, "real collection data on title", |v| {
        v.desktop.as_ref().is_some_and(|a| {
            matches!(&a.page, Page::Details(m) if m.collection_name.as_deref() == Some("Fixture Collection")
            && m.collection_items.iter().any(|item| item.id == "tmdb:702"))
        })
    });
    action(&mut app, win, |v, cx| {
        let Page::Details(m) = &v.app().page else {
            panic!("expected Details")
        };
        let item = m.collection_items.iter().find(|item| item.id == "tmdb:702");
        let item = item.expect("the other title of the collection").clone();
        v.open_details(item.kind, item.id, cx);
    });
    wait(
        &mut app,
        win,
        "collection poster resolves the correct title",
        |v| {
            v.desktop
                .as_ref()
                .is_some_and(|a| matches!(&a.page, Page::Details(m) if m.id == "tt0000003"))
        },
    );
}

#[test]
#[ignore = "run tools/verify-desktop.sh with Vulkan/real fonts/libmpv"]
fn real_desktop_continue_watching() {
    use crate::services::continue_watching::Setting;
    use nuvio_trackers::{WatchProgressEntry, WatchProgressState, preferences::SectionStyle};
    nuvio_player::mpv_ffi::init_linux_locale();
    let base = PathBuf::from(std::env::var_os("NUVIO_APP_SMOKE_DIR").expect("Use verify-desktop.sh"));
    let cfg = base.join("cw-profile");
    std::fs::create_dir_all(&cfg).unwrap();
    let provider = Provider::serve(std::fs::read(base.join("clip.mp4")).unwrap());
    let seeded = Host::configured(&cfg, "", "").unwrap();
    let data = rt().block_on(seeded.select(1, "")).unwrap();
    rt().block_on(
        data.addons()
            .install(&data.client, &format!("{}/manifest.json", provider.base), true),
    )
    .unwrap();
    data.db
        .set_setting(
            &nuvio_storage::profile_setting_key("home_catalog_settings", 1),
            r#"{"heroEnabled":false}"#,
        )
        .unwrap();
    let mut show = WatchProgressEntry::new("series", "tt0000002", "series", "tt0000002:2:1", "Fixture show");
    show.season_number = Some(2);
    show.episode_number = Some(1);
    show.episode_title = Some("New season".into());
    show.last_position_ms = 30_000;
    show.duration_ms = 120_000;
    show.last_updated_epoch_ms = services::now();
    show.background = Some(format!("{}/poster.png", provider.base));
    show.episode_thumbnail = Some(format!("{}/fixture.srt", provider.base));
    let mut movie = WatchProgressEntry::new("movie", "tt0000001", "movie", "tt0000001", "Fixture movie");
    movie.last_position_ms = 18_000;
    movie.duration_ms = 120_000;
    movie.last_updated_epoch_ms = services::now() - 1;
    movie.poster = Some(format!("{}/poster.png", provider.base));
    let mut state = WatchProgressState::default();
    state.apply_playback(movie, false);
    state.apply_playback(show, false);
    data.db
        .update_watch_progress(1, |_| (Some(state.encode()), ()))
        .unwrap();
    data.set_continue_preference(Setting::Spoilers(true)).unwrap();
    let mut app = HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        Arc::new(crate::assets::Assets),
        gpui_platform::current_headless_renderer,
    );
    app.update(|cx| crate::assets::load_fonts(cx));
    let win = app
        .open_window(size(px(1024.), px(576.)), move |w, cx| {
            cx.new(|cx| {
                let mut p = Player::new(w, cx);
                p.start_host(move || Host::configured(&cfg, "", ""), cx);
                p
            })
        })
        .unwrap();
    app.simulate_window_scale_factor_change(win.into(), 1.0);
    app.update_window(win.into(), |_, w, cx| {
        w.simulate_mouse_move(gpui::point(px(1000.), px(551.)), cx);
        w.draw(cx).clear(cx);
    })
    .unwrap();
    for (name, style, range) in [
        ("cw-card", SectionStyle::Card, 340.0..350.0),
        ("cw-wide", SectionStyle::Wide, 319.0..321.0),
        ("cw-poster", SectionStyle::Poster, 175.0..177.0),
    ] {
        if style != SectionStyle::Card {
            data.set_continue_preference(Setting::Style(style)).unwrap();
            action(&mut app, win, |v, cx| v.section(Section::Home, cx));
        }
        wait(&mut app, win, name, |v| {
            v.desktop.as_ref().is_some_and(|d| {
                !d.loading
                    && matches!(d.page, Page::Section(Section::Home))
                    && d.home.continue_rows.prefs.style == style
                    && d.home.continue_rows.items.len() == 2
            })
        });
        app.update_window(win.into(), |_, w, cx| w.draw(cx).clear(cx))
            .unwrap();
        wait(&mut app, win, "decoded continue artwork", |v| {
            v.desktop.as_ref().unwrap().artwork.has_image()
        });
        shot(&mut app, win, &base, name);
        let hit = super::continue_watching::test_bounds(0).expect("native shelf card");
        assert!(range.contains(&f32::from(hit.size.width)), "{name}: {hit:?}");
    }
    // A window in the background lets go of a press.
    app.update_window(win.into(), |_, w, _| w.activate_window())
        .unwrap();
    app.run_until_parked();
    // Capture the real primary-button path as distinct from the existing right-click proof.
    // The headless clock is advanced explicitly; sleeping does not drive GPUI timers.
    app.update_window(win.into(), |_, w, cx| w.draw(cx).clear(cx))
        .unwrap();
    let poster = super::continue_watching::test_bounds(0).unwrap();
    let start = gpui::point(poster.left() + px(25.), poster.top() + px(25.));
    let mouse = |app: &mut HeadlessAppContext, position, down| {
        app.update_window(win.into(), |_, w, cx| {
            w.simulate_mouse_move(position, cx);
            w.draw(cx).clear(cx);
            let event = if down {
                gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                    button: gpui::MouseButton::Left,
                    position,
                    modifiers: Default::default(),
                    click_count: 1,
                    first_mouse: false,
                })
            } else {
                gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                    button: gpui::MouseButton::Left,
                    position,
                    modifiers: Default::default(),
                    click_count: 1,
                })
            };
            w.dispatch_event(event, cx);
        })
        .unwrap();
        app.run_until_parked();
    };
    let menu_anchor = |app: &mut HeadlessAppContext| action(app, win, |v, _| v.app().zoom.is_some());
    mouse(&mut app, start, true);
    app.advance_clock(Duration::from_millis(499));
    assert!(!menu_anchor(&mut app));
    app.advance_clock(Duration::from_millis(1));
    wait(
        &mut app,
        win,
        "primary hold opened the true anchored overlay",
        |v| v.desktop.as_ref().unwrap().zoom.is_some(),
    );
    app.update_window(win.into(), |_, w, cx| w.draw(cx).clear(cx))
        .unwrap();
    shot(&mut app, win, &base, "cw-actions-s2e1-native-press-onset");
    app.advance_clock(Duration::from_millis(240));
    shot(&mut app, win, &base, "cw-actions-s2e1-native-press-settled");
    mouse(&mut app, start, false);
    assert!(
        menu_anchor(&mut app),
        "releasing a long press must not activate playback"
    );
    app.update_window(win.into(), |_, w, cx| {
        w.dispatch_keystroke(gpui::Keystroke::parse("escape").unwrap(), cx);
    })
    .unwrap();
    // The picture goes back to its card first.
    app.advance_clock(Duration::from_millis(400));
    assert!(!menu_anchor(&mut app));
    mouse(&mut app, start, true);
    app.update_window(win.into(), |_, w, cx| {
        w.simulate_mouse_move(gpui::point(start.x + px(20.), start.y), cx);
    })
    .unwrap();
    app.run_until_parked();
    app.advance_clock(Duration::from_millis(501));
    assert!(
        !menu_anchor(&mut app),
        "movement within the same poster cancels hold"
    );
    mouse(&mut app, gpui::point(px(1000.), px(550.)), false);

    // Locate the actual focused card with the native tab ring, not an injected action.
    let key = |app: &mut HeadlessAppContext, name| {
        app.update_window(win.into(), |_, w, cx| {
            w.draw(cx).clear(cx);
            w.dispatch_keystroke(gpui::Keystroke::parse(name).unwrap(), cx);
        })
        .unwrap();
        app.run_until_parked();
    };
    let focused = |app: &mut HeadlessAppContext| {
        app.update_window(win.into(), |root, w, cx| {
            root.downcast::<Player>().ok().unwrap().update(cx, |v, _| {
                v.app().spatial.selected(w).as_deref() == Some("continue:0:tt0000002:2:1")
            })
        })
        .unwrap()
    };
    for _ in 0..28 {
        key(&mut app, "tab");
        if focused(&mut app) {
            break;
        }
    }
    assert!(focused(&mut app));
    key(&mut app, "shift-f10");
    assert!(menu_anchor(&mut app));
    shot(&mut app, win, &base, "cw-actions-s2e1-native-keyboard");
    key(&mut app, "escape");
    app.advance_clock(Duration::from_millis(400));
    assert!(!menu_anchor(&mut app));
    assert_eq!(data.progress().unwrap().entries().len(), 2);

    for (index, name) in [(0, "cw-action-sheet-s2e1"), (1, "cw-action-sheet-movie")] {
        app.update_window(win.into(), |_, w, cx| w.draw(cx).clear(cx))
            .unwrap();
        let card = super::continue_watching::test_bounds(index).unwrap();
        let position = gpui::point(card.left() + px(25.), card.top() + px(25.));
        app.update_window(win.into(), |_, w, cx| {
            w.simulate_mouse_move(position, cx);
            w.draw(cx).clear(cx);
            w.dispatch_event(
                gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                    button: gpui::MouseButton::Right,
                    position,
                    modifiers: Default::default(),
                    click_count: 1,
                    first_mouse: false,
                }),
                cx,
            );
        })
        .unwrap();
        wait(&mut app, win, "right-click Continue Watching sheet", |v| {
            v.desktop.as_ref().expect("active fixture desktop").zoom.is_some()
        });
        app.update_window(win.into(), |_, w, cx| w.draw(cx).clear(cx))
            .unwrap();
        app.advance_clock(Duration::from_millis(240));
        shot(&mut app, win, &base, name);
        if index == 1 {
            app.update_window(win.into(), |_, w, cx| {
                // Details, from the beginning, watched and then Remove.
                for key in ["tab", "tab", "tab"] {
                    w.dispatch_keystroke(gpui::Keystroke::parse(key).unwrap(), cx);
                }
                w.draw(cx).clear(cx);
            })
            .unwrap();
            super::zoom_menu::test_row("material:deleteOutline").expect("native Remove action");
            app.update_window(win.into(), |_, w, cx| {
                w.dispatch_keystroke(gpui::Keystroke::parse("enter").unwrap(), cx);
            })
            .unwrap();
            app.advance_clock(Duration::from_millis(1_800));
            wait(
                &mut app,
                win,
                "Remove immediately closes native action overlay",
                |v| {
                    !v.desktop.as_ref().expect("active fixture desktop").loading
                        && v.desktop.as_ref().expect("active fixture desktop").zoom.is_none()
                        && v.desktop
                            .as_ref()
                            .expect("active fixture desktop")
                            .home
                            .continue_rows
                            .items
                            .len()
                            == 1
                },
            );
            let one = data.progress().unwrap().entries();
            assert_eq!(one.len(), 1);
            assert_eq!(one[0].video_id, "tt0000002:2:1");
            // Restore the original generated fixture for the existing resume/restart proof.
            data.db
                .update_watch_progress(1, |_| (Some(state.encode()), ()))
                .unwrap();
            action(&mut app, win, |v, cx| v.section(Section::Home, cx));
            wait(&mut app, win, "restored generated playback fixture", |v| {
                !v.desktop.as_ref().expect("active fixture desktop").loading
                    && v.desktop
                        .as_ref()
                        .expect("active fixture desktop")
                        .home
                        .continue_rows
                        .items
                        .len()
                        == 2
            });
            break;
        }
        app.update_window(win.into(), |_, w, cx| {
            w.dispatch_keystroke(gpui::Keystroke::parse("escape").unwrap(), cx);
        })
        .unwrap();
        app.advance_clock(Duration::from_millis(400));
        wait(&mut app, win, "Escape closes Continue Watching sheet", |v| {
            v.desktop.as_ref().expect("active fixture desktop").zoom.is_none()
        });
    }
    assert_eq!(data.progress().unwrap().entries().len(), 2);
    app.update_window(win.into(), |_, w, cx| w.draw(cx).clear(cx))
        .unwrap();
    {
        let saved_watched = data
            .db
            .watched_payload(1)
            .unwrap()
            .unwrap_or_else(|| nuvio_trackers::WatchedState::default().encode());
        let mark_card = super::continue_watching::test_bounds(0).unwrap();
        let position = gpui::point(mark_card.left() + px(25.), mark_card.top() + px(25.));
        app.update_window(win.into(), |_, w, cx| {
            w.simulate_mouse_move(position, cx);
            w.draw(cx).clear(cx);
            w.dispatch_event(
                gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                    button: gpui::MouseButton::Right,
                    position,
                    modifiers: Default::default(),
                    click_count: 1,
                    first_mouse: false,
                }),
                cx,
            );
        })
        .unwrap();
        wait(&mut app, win, "S2E1 actions open for Mark as watched", |v| {
            v.desktop.as_ref().is_some_and(|a| a.zoom.is_some())
        });
        app.update_window(win.into(), |_, w, cx| {
            w.draw(cx).clear(cx);
            for key in ["tab", "tab", "enter"] {
                w.dispatch_keystroke(gpui::Keystroke::parse(key).unwrap(), cx);
            }
        })
        .unwrap();
        app.advance_clock(Duration::from_millis(400));
        wait(&mut app, win, "native Mark as watched closes actions", |v| {
            v.desktop.as_ref().is_some_and(|a| !a.loading && a.zoom.is_none())
        });
        let watched = nuvio_trackers::WatchedState::decode(data.db.watched_payload(1).unwrap().as_deref());
        assert!(watched.is_watched("tt0000002", "series", Some(2), Some(1)));
        assert!(!watched.is_watched("tt0000002", "series", Some(2), Some(2)));
        let marks = watched.items();
        assert_eq!(marks[0].name, "New season");
        assert_eq!(marks[0].video_id.as_deref(), Some("tt0000002:2:1"));
        assert!(
            data.progress()
                .unwrap()
                .entries()
                .iter()
                .any(|e| e.parent_meta_id == "tt0000001")
        );
        assert!(
            nuvio_trackers::WatchedState::decode(data.db.watched_payload(2).unwrap().as_deref())
                .items()
                .is_empty()
        );
        // Restore only the disposable fixture for the existing resume and restart checks.
        data.db
            .update_watched(1, |_| (Some(saved_watched.clone()), ()))
            .unwrap();
        data.db
            .update_watch_progress(1, |_| (Some(state.encode()), ()))
            .unwrap();
        action(&mut app, win, |v, cx| v.section(Section::Home, cx));
        wait(&mut app, win, "reset after native Mark as watched proof", |v| {
            v.desktop
                .as_ref()
                .is_some_and(|a| !a.loading && a.home.continue_rows.items.len() == 2)
        });
        app.update_window(win.into(), |_, w, cx| w.draw(cx).clear(cx))
            .unwrap();
    }
    let h = super::continue_watching::test_bounds(0).unwrap();
    click(
        &mut app,
        win,
        f32::from(h.origin.x) + f32::from(h.size.width) * 0.82,
        f32::from(h.origin.y) + 22.,
    );
    wait(&mut app, win, "exact saved season 2 episode 1", |v| {
        matches!(
            &v.desktop.as_ref().unwrap().page,Page::Streams{video,rows,..} if video=="tt0000002:2:1" && !rows.is_empty()
        )
    });
    action(&mut app, win, |v, cx| {
        let Page::Streams { meta, video, rows } = v.app().page.clone() else {
            panic!("streams")
        };
        v.play_row(meta, video, (*rows[0]).clone(), cx);
    });
    wait(&mut app, win, "saved position decoded", |v| {
        v.output.frame.is_some() && v.output.playback.position_ms >= 29_000
    });
    assert!(provider.alternate_requests.load(Ordering::Acquire) > 0);
    action(&mut app, win, |v, cx| {
        v.stop(cx);
        v.section(Section::Home, cx);
    });
    wait(&mut app, win, "home restored with persisted resume", |v| {
        !v.desktop.as_ref().expect("active fixture desktop").loading
            && v.desktop
                .as_ref()
                .expect("active fixture desktop")
                .home
                .continue_rows
                .items
                .len()
                == 2
    });
    let persisted = data.progress().unwrap().entries();
    assert!(
        persisted
            .iter()
            .any(|e| e.parent_meta_id == "tt0000002" && e.last_position_ms >= 29_000)
    );
    let movie_position = persisted
        .iter()
        .find(|e| e.parent_meta_id == "tt0000001")
        .unwrap()
        .last_position_ms;
    let show_index = action(&mut app, win, |v, _| {
        v.app()
            .home
            .continue_rows
            .items
            .iter()
            .position(|row| row.parent_meta_id == "tt0000002")
            .unwrap()
    });
    app.update_window(win.into(), |_, w, cx| w.draw(cx).clear(cx))
        .unwrap();
    let bounds = super::continue_watching::test_bounds(show_index).unwrap();
    let position = gpui::point(bounds.left() + px(25.), bounds.top() + px(25.));
    app.update_window(win.into(), |_, w, cx| {
        w.simulate_mouse_move(position, cx);
        w.draw(cx).clear(cx);
        w.dispatch_event(
            gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                button: gpui::MouseButton::Right,
                position,
                modifiers: Default::default(),
                click_count: 1,
                first_mouse: false,
            }),
            cx,
        );
    })
    .unwrap();
    wait(&mut app, win, "restart sheet after resume playback", |v| {
        v.desktop.as_ref().expect("active fixture desktop").zoom.is_some()
    });
    app.advance_clock(Duration::from_millis(900));
    app.update_window(win.into(), |_, w, cx| w.draw(cx).clear(cx))
        .unwrap();
    let restart = super::zoom_menu::test_row("material:replay").expect("native restart action");
    click(
        &mut app,
        win,
        f32::from(restart.left() + restart.size.width * 0.5),
        f32::from(restart.top() + restart.size.height * 0.5),
    );
    app.advance_clock(Duration::from_millis(400));
    wait(&mut app, win, "restart selects exact episode", |v| {
        matches!(
        &v.desktop.as_ref().expect("active fixture desktop").page, Page::Streams { video, rows, .. } if video == "tt0000002:2:1" && !rows.is_empty())
    });
    let before_play = data.progress().unwrap().entries();
    assert!(
        before_play
            .iter()
            .any(|e| e.parent_meta_id == "tt0000002" && e.last_position_ms >= 29_000)
    );
    assert!(
        before_play
            .iter()
            .any(|e| e.parent_meta_id == "tt0000001" && e.last_position_ms == movie_position)
    );
    action(&mut app, win, |v, cx| {
        let Page::Streams { meta, video, rows } = v.app().page.clone() else {
            panic!("streams")
        };
        v.play_row(meta, video, (*rows[0]).clone(), cx);
    });
    wait(
        &mut app,
        win,
        "restart decodes near zero despite persisted resume",
        |v| v.output.frame.is_some() && (0..5_000).contains(&v.output.playback.position_ms),
    );
}

mod caption_sync;
mod hold_speed;
mod hover;
mod introdb;
mod long_home;
mod mouse_navigation;
#[path = "smoke/remembered_tracks.rs"]
mod remembered_tracks;
mod resize;

#[test]
#[ignore = "run tools/verify-desktop.sh with Vulkan/real fonts"]
fn real_desktop_spatial_keyboard_and_controller() {
    use crate::services::continue_watching::Setting;
    use nuvio_controller::{ControllerDirection, ControllerEvent, XboxButton};
    use nuvio_trackers::{WatchProgressEntry, WatchProgressState, preferences::ClickAction};
    let base = PathBuf::from(std::env::var_os("NUVIO_APP_SMOKE_DIR").expect("Use verify-desktop.sh"));
    let cfg = base.join("spatial-profile");
    std::fs::create_dir_all(&cfg).unwrap();
    let fixture = Provider::serve(Vec::new());
    let host = Host::configured(&cfg, "", "").unwrap();
    let profile = rt().block_on(host.select(1, "")).unwrap();
    rt().block_on(profile.addons().install(
        &profile.client,
        &format!("{}/manifest.json", fixture.base),
        true,
    ))
    .unwrap();
    profile
        .db
        .set_setting(
            &nuvio_storage::profile_setting_key("home_catalog_settings", 1),
            r#"{"heroEnabled":false}"#,
        )
        .unwrap();
    profile
        .set_continue_preference(Setting::Click(ClickAction::Details))
        .unwrap();
    let mut progress = WatchProgressState::default();
    let when = services::now();
    for (i, id) in ["tt0000001", "tt0000003"].into_iter().enumerate() {
        let mut row = WatchProgressEntry::new("movie", id, "movie", id, &format!("Fixture {i}"));
        row.last_updated_epoch_ms = when - 5_000 * i as i64;
        row.last_position_ms = 30_000;
        row.duration_ms = 120_000;
        progress.apply_playback(row, false);
    }
    profile
        .db
        .update_watch_progress(1, |_| (Some(progress.encode()), ()))
        .unwrap();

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
                view.start_host(move || Host::configured(&cfg, "", ""), cx);
                view
            })
        })
        .unwrap();
    app.simulate_window_scale_factor_change(win.into(), 1.0);
    app.update_window(win.into(), |_, w, cx| {
        w.activate_window();
        w.simulate_mouse_move(gpui::point(px(1000.), px(551.)), cx);
    })
    .unwrap();
    wait(&mut app, win, "native Home controls", |v| {
        v.desktop.as_ref().is_some_and(|d| {
            !d.loading
                && matches!(d.page, Page::Section(Section::Home))
                && d.home.continue_rows.items.len() == 2
                && d.rails.len() == 1
        })
    });

    app.update_window(win.into(), |root, w, cx| {
        let handle = root.downcast::<Player>().ok().unwrap().read(cx).focus.clone();
        handle.focus(w, cx);
        w.draw(cx).clear(cx);
    })
    .unwrap();
    let selected = |app: &mut HeadlessAppContext| {
        app.update_window(win.into(), |root, w, cx| {
            root.downcast::<Player>()
                .ok()
                .unwrap()
                .read(cx)
                .desktop
                .as_ref()
                .unwrap()
                .spatial
                .selected(w)
        })
        .unwrap()
    };
    let press = |app: &mut HeadlessAppContext, key: &'static str| {
        app.update_window(win.into(), |_, w, cx| {
            w.draw(cx).clear(cx);
            w.dispatch_keystroke(gpui::Keystroke::parse(key).unwrap(), cx);
        })
        .unwrap();
        app.run_until_parked();
    };
    let controller = |app: &mut HeadlessAppContext, event| {
        let accepted = app
            .update_window(win.into(), |root, w, cx| {
                w.draw(cx).clear(cx);
                root.downcast::<Player>()
                    .ok()
                    .unwrap()
                    .update(cx, |v, cx| super::controller::inject_shell_event(v, event, w, cx))
            })
            .unwrap();
        app.run_until_parked();
        accepted
    };

    press(&mut app, "right");
    assert_eq!(selected(&mut app).as_deref(), Some("continue:0:tt0000001"));
    assert!(controller(
        &mut app,
        ControllerEvent::Navigate {
            direction: ControllerDirection::Right,
            is_repeat: false
        }
    ));
    assert_eq!(selected(&mut app).as_deref(), Some("continue:0:tt0000003"));
    press(&mut app, "left");
    press(&mut app, "down");
    assert!(selected(&mut app).is_some_and(|s| s.starts_with("card:") && s.ends_with("tt0000001")));
    press(&mut app, "up");
    assert_eq!(selected(&mut app).as_deref(), Some("continue:0:tt0000001"));

    assert!(controller(
        &mut app,
        ControllerEvent::ButtonPressed {
            button: XboxButton::A
        }
    ));
    wait(
        &mut app,
        win,
        "controller opened real Details",
        |v| matches!(&v.desktop.as_ref().unwrap().page,Page::Details(meta) if meta.id=="tt0000001"),
    );
    assert!(controller(
        &mut app,
        ControllerEvent::ButtonPressed {
            button: XboxButton::B
        }
    ));
    wait(&mut app, win, "return to Home", |v| {
        matches!(v.desktop.as_ref().unwrap().page, Page::Section(Section::Home))
    });
    app.update_window(win.into(), |_, w, cx| w.draw(cx).clear(cx))
        .unwrap();
    app.run_until_parked();
    assert_eq!(selected(&mut app).as_deref(), Some("continue:0:tt0000001"));
    press(&mut app, "tab");
    assert_ne!(selected(&mut app).as_deref(), Some("continue:0:tt0000001"));

    let other = app
        .open_window(size(px(320.), px(240.)), |w, cx| cx.new(|cx| Player::new(w, cx)))
        .unwrap();
    app.update_window(other.into(), |_, w, _| w.activate_window())
        .unwrap();
    app.run_until_parked();
    assert!(
        !controller(
            &mut app,
            ControllerEvent::ButtonPressed {
                button: XboxButton::B
            }
        ),
        "inactive window must reject gamepad control"
    );
    app.update_window(win.into(), |_, w, _| w.activate_window())
        .unwrap();
    app.run_until_parked();
    action(&mut app, win, |v, cx| {
        v.app().navigate(Page::Auth, false);
        v.app().fields.focus_on(Field::Password);
        cx.notify()
    });
    assert!(!controller(
        &mut app,
        ControllerEvent::ButtonPressed {
            button: XboxButton::A
        }
    ));
    assert!(action(&mut app, win, |v, _| v
        .app()
        .fields
        .get(Field::Password)
        .is_empty()));
}

#[test]
#[ignore = "run tools/verify-desktop.sh with Vulkan/real fonts"]
fn real_desktop_topbar_breakpoints_and_scoped_navigation() {
    use nuvio_core::settings::{DesktopNavigationLayout, NavBarStyle};
    let base = PathBuf::from(std::env::var_os("NUVIO_APP_SMOKE_DIR").expect("Use verify-desktop.sh"));
    assert_eq!(
        std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from),
        Some(base.join("config"))
    );
    assert_eq!(
        std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from),
        Some(base.join("cache"))
    );
    let root = base.join("native-topbar");
    std::fs::create_dir_all(&root).unwrap();
    let host = Host::configured(&root, "", "").unwrap();
    let local = rt().block_on(host.select(1, "")).unwrap();
    local
        .set_appearance("desktop_navigation_layout", "TopBar")
        .unwrap();
    local.set_appearance("nav_bar_style", "adaptive").unwrap();

    let mut app = HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        Arc::new(crate::assets::Assets),
        gpui_platform::current_headless_renderer,
    );
    app.update(|cx| crate::assets::load_fonts(cx));
    let native_open = |app: &mut HeadlessAppContext, host: Host, width: f32| {
        let win = app
            .open_window(size(px(width), px(576.)), move |w, cx| {
                cx.new(|cx| {
                    let mut player = Player::new(w, cx);
                    player.start_host(move || Ok(host), cx);
                    player
                })
            })
            .unwrap();
        app.simulate_window_scale_factor_change(win.into(), 1.);
        app.update_window(win.into(), |_, w, cx| {
            w.activate_window();
            w.simulate_mouse_move(gpui::point(px(width - 10.), px(92.)), cx);
        })
        .unwrap();
        win
    };
    let move_to = |app: &mut HeadlessAppContext, win: WindowHandle<Player>, x, y| {
        app.update_window(win.into(), |_, w, cx| {
            w.draw(cx).clear(cx);
            w.simulate_mouse_move(gpui::point(px(x), px(y)), cx);
            w.draw(cx).clear(cx);
        })
        .unwrap();
        app.run_until_parked();
    };
    let press = |app: &mut HeadlessAppContext, win: WindowHandle<Player>, key: &'static str| {
        app.update_window(win.into(), |_, w, cx| {
            w.draw(cx).clear(cx);
            w.dispatch_keystroke(gpui::Keystroke::parse(key).unwrap(), cx);
        })
        .unwrap();
        app.run_until_parked();
    };
    let settle = |app: &mut HeadlessAppContext, win: WindowHandle<Player>| {
        for _ in 0..2 {
            app.update_window(win.into(), |_, w, cx| {
                w.refresh();
                w.draw(cx).clear(cx);
            })
            .unwrap();
            app.advance_clock(Duration::from_secs(1));
            app.run_until_parked();
        }
    };
    let ready = |v: &Player| {
        v.desktop
            .as_ref()
            .is_some_and(|a| a.data.is_some() && !a.loading && matches!(a.page, Page::Section(Section::Home)))
    };
    let win = native_open(&mut app, host.clone(), 1024.);
    wait(&mut app, win, "real scoped topbar preference and Home", ready);
    assert_eq!(
        action(&mut app, win, |v, _| v.app().appearance.layout),
        DesktopNavigationLayout::TopBar
    );
    shot(&mut app, win, &base, "topbar-adaptive-native");
    move_to(&mut app, win, 460., 32.);
    wait(
        &mut app,
        win,
        "compact Home topbar expanded under the pointer",
        |v| v.desktop.as_ref().unwrap().topbar_hovered,
    );
    settle(&mut app, win);
    shot(&mut app, win, &base, "topbar-adaptive-hover-native");
    move_to(&mut app, win, 1000., 92.);
    wait(&mut app, win, "adaptive topbar closed on pointer leave", |v| {
        !v.desktop.as_ref().unwrap().topbar_hovered
    });

    app.update_window(win.into(), |root, w, cx| {
        let focus = root.downcast::<Player>().ok().unwrap().read(cx).focus.clone();
        focus.focus(w, cx);
        w.draw(cx).clear(cx);
    })
    .unwrap();
    press(&mut app, win, "right");
    press(&mut app, win, "right");
    let selected = app
        .update_window(win.into(), |root, w, cx| {
            root.downcast::<Player>()
                .ok()
                .unwrap()
                .read(cx)
                .desktop
                .as_ref()
                .unwrap()
                .spatial
                .selected(w)
        })
        .unwrap();
    assert_eq!(selected.as_deref(), Some("nav:1"));
    press(&mut app, win, "enter");
    wait(&mut app, win, "focused Search activated by Enter", |v| {
        matches!(v.desktop.as_ref().unwrap().page, Page::Section(Section::Search))
    });
    // The labels grow and the pill slides before the tabs stand where they are clicked.
    settle(&mut app, win);
    click(&mut app, win, 680., 32.);
    wait(&mut app, win, "Settings by native pointer", |v| {
        matches!(v.desktop.as_ref().unwrap().page, Page::Section(Section::Settings))
    });
    action(&mut app, win, |v, cx| v.open_setting("Appearance", cx));
    wait(
        &mut app,
        win,
        "Appearance opened from Settings",
        |v| matches!(&v.desktop.as_ref().unwrap().page, Page::Setting(name) if name == "Appearance"),
    );
    press(&mut app, win, "escape");
    wait(&mut app, win, "Back restored the main Settings tab", |v| {
        matches!(v.desktop.as_ref().unwrap().page, Page::Section(Section::Settings))
    });
    action(&mut app, win, |v, cx| {
        v.set_appearance("nav_bar_style", "expanded", cx)
    });
    wait(&mut app, win, "scoped appearance action applied Expanded", |v| {
        v.desktop.as_ref().unwrap().appearance.style == NavBarStyle::Expanded
    });
    assert_eq!(
        local
            .db
            .get_setting(&nuvio_storage::profile_setting_key("nav_bar_style", 1))
            .unwrap()
            .as_deref(),
        Some("expanded")
    );

    let win = native_open(&mut app, host, 720.);
    wait(
        &mut app,
        win,
        "narrow window restored saved Expanded style",
        |v| ready(v) && v.desktop.as_ref().unwrap().appearance.style == NavBarStyle::Expanded,
    );
    click(&mut app, win, 305., 33.);
    wait(&mut app, win, "narrow expanded Search hit region", |v| {
        matches!(v.desktop.as_ref().unwrap().page, Page::Section(Section::Search))
    });
    move_to(&mut app, win, 710., 90.);
    app.update_window(win.into(), |_, w, cx| w.draw(cx).clear(cx))
        .unwrap();
    let frame = app.capture_screenshot(win.into()).unwrap();
    assert_eq!(frame.dimensions(), (720, 576));
    frame.save(base.join("topbar-expanded-native.png")).unwrap();

    let root = base.join("native-topbar-guest");
    std::fs::create_dir_all(&root).unwrap();
    let fixture = Provider::serve(Vec::new());
    let host = Host::configured(&root, &fixture.base, "isolated").unwrap();
    let win = native_open(&mut app, host, 1024.);
    wait(&mut app, win, "isolated guest sign-in", |v| {
        matches!(v.desktop.as_ref().unwrap().page, Page::Auth)
    });
    action(&mut app, win, |v, cx| v.login(true, cx));
    wait(&mut app, win, "isolated guest profile gate", |v| {
        matches!(v.desktop.as_ref().unwrap().page, Page::Profiles(_))
    });
    action(&mut app, win, |v, cx| v.profile_editor(true, cx));
    wait(&mut app, win, "guest profile editor", |v| {
        matches!(v.desktop.as_ref().unwrap().page, Page::EditProfile(_))
    });
    action(&mut app, win, |v, cx| {
        v.app().fields.name = "Top fixture".into();
        v.save_profile(cx);
    });
    wait(&mut app, win, "guest Home", ready);
    action(&mut app, win, |v, cx| {
        v.set_appearance("desktop_navigation_layout", "TopBar", cx)
    });
    wait(&mut app, win, "guest's scoped topbar", |v| {
        v.desktop.as_ref().unwrap().appearance.layout == DesktopNavigationLayout::TopBar
    });
    action(&mut app, win, |v, cx| {
        v.set_appearance("nav_bar_style", "expanded", cx)
    });
    wait(&mut app, win, "guest's Expanded style", |v| {
        v.desktop.as_ref().unwrap().appearance.style == NavBarStyle::Expanded
    });
    settle(&mut app, win);
    app.update_window(win.into(), |_, w, cx| {
        let position = gpui::point(px(680.), px(32.));
        w.simulate_mouse_move(position, cx);
        w.draw(cx).clear(cx);
        w.dispatch_event(
            gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                button: gpui::MouseButton::Right,
                position,
                modifiers: Default::default(),
                click_count: 1,
                first_mouse: false,
            }),
            cx,
        );
    })
    .unwrap();
    wait(&mut app, win, "right-click avatar opens the profile popup", |v| {
        let a = v.desktop.as_ref().unwrap();
        a.switcher.shows(profile_switcher::Place::TopBar)
            && a.switcher.profiles.iter().any(|p| p.name == "Top fixture")
            && a.data.is_some()
    });
    settle(&mut app, win);
    shot(&mut app, win, &base, "topbar-profile-popup-native");
    click(&mut app, win, 684., 125.);
    wait(
        &mut app,
        win,
        "Add Profile opens protected guest profile picker",
        |v| {
            matches!(&v.desktop.as_ref().unwrap().page, Page::Profiles(state)
            if state.profiles.iter().any(|p| p.name == "Top fixture"))
                && v.desktop.as_ref().unwrap().data.is_none()
        },
    );
}

#[test]
#[ignore = "run tools/verify-desktop.sh with Vulkan/real fonts/libmpv"]
fn real_desktop_floating_video_lifecycle() {
    nuvio_player::mpv_ffi::init_linux_locale();
    let base = PathBuf::from(std::env::var_os("NUVIO_APP_SMOKE_DIR").expect("Use tools/verify-desktop.sh"));
    let root = base.join("floating-video-profile");
    std::fs::create_dir_all(&root).unwrap();
    let clips = Provider::serve(std::fs::read(base.join("clip.mp4")).unwrap());
    let host = Host::configured(&root, "", "").unwrap();
    let data = rt().block_on(host.select(1, "")).unwrap();
    rt().block_on(
        data.addons()
            .install(&data.client, &format!("{}/manifest.json", clips.base), true),
    )
    .unwrap();
    let mut app = HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        Arc::new(crate::assets::Assets),
        gpui_platform::current_headless_renderer,
    );
    app.update(|cx| crate::assets::load_fonts(cx));
    let win = app
        .open_window(size(px(1024.), px(576.)), move |w, cx| {
            cx.new(|cx| {
                let mut player = Player::new(w, cx);
                player.start_host(move || Host::configured(&root, "", ""), cx);
                player
            })
        })
        .unwrap();
    let parent: gpui::AnyWindowHandle = win.into();
    let send_key = |app: &mut HeadlessAppContext, handle: gpui::AnyWindowHandle, key: &'static str| {
        app.update_window(handle, |_, w, cx| {
            w.draw(cx).clear(cx);
            w.dispatch_keystroke(gpui::Keystroke::parse(key).unwrap(), cx);
        })
        .unwrap();
    };
    wait(&mut app, win, "embedded Home loaded", |v| {
        v.desktop
            .as_ref()
            .is_some_and(|a| !a.loading && matches!(a.page, Page::Section(Section::Home)))
    });
    action(&mut app, win, |v, cx| {
        v.open_details("movie".into(), "tt0000001".into(), cx)
    });
    wait(&mut app, win, "embedded movie Details", |v| {
        matches!(v.desktop.as_ref().unwrap().page, Page::Details(_))
    });
    action(&mut app, win, |v, cx| {
        let Page::Details(meta) = v.app().page.clone() else {
            panic!()
        };
        v.streams(meta, "tt0000001".into(), cx);
    });
    wait(&mut app, win, "embedded movie sources", |v| {
        matches!(&v.desktop.as_ref().unwrap().page,
        Page::Streams{rows,..} if !rows.is_empty())
    });
    action(&mut app, win, |v, cx| {
        let Page::Streams { meta, video, rows } = v.app().page.clone() else {
            panic!()
        };
        v.play_row(meta, video, (*rows[0]).clone(), cx)
    });
    wait(&mut app, win, "decoder active in embedded player", |v| {
        v.output.frame.is_some() && v.output.playback.position_ms > 100
    });
    action(&mut app, win, |v, _| {
        v.send(Command::SetPaused(true));
        v.send(Command::SeekTo(6_000));
    });
    wait(&mut app, win, "actual decoder paused before floating", |v| {
        v.output.playback.paused && (5_900..6_100).contains(&v.output.playback.position_ms)
    });

    wait(
        &mut app,
        win,
        "real floating fixture discovered safe captions",
        |v| v.addon_subtitles().len() == 2,
    );
    action(&mut app, win, |v, cx| v.choose_addon_subtitle(0, cx));
    wait(&mut app, win, "actual subtitle selected before floating", |v| {
        v.addon_subtitle_selected(0)
    });

    let initial_bounds = app
        .update_window(parent, |_, w, _| w.window_bounds().get_bounds())
        .unwrap();
    send_key(&mut app, parent, "f11");
    assert!(app.update_window(parent, |_, w, _| w.is_fullscreen()).unwrap());
    app.update_window(parent, |root, w, cx| {
        root.downcast::<Player>().ok().unwrap().update(cx, |v, cx| {
            // A second detach activation while open is pending must not allocate a third window.
            v.toggle_pip(w, cx);
            v.toggle_pip(w, cx);
        })
    })
    .unwrap();
    wait(&mut app, win, "one floating child opened", |v| {
        v.pip.is_some() && !v.opening_pip
    });
    assert_eq!(app.update(|cx| cx.windows().len()), 2);
    let first = action(&mut app, win, |v, _| v.pip.unwrap());
    send_key(&mut app, first, "f11");
    assert!(!app.update_window(first, |_, w, _| w.is_fullscreen()).unwrap());
    assert!(app.update_window(parent, |_, w, _| w.is_fullscreen()).unwrap());
    app.capture_screenshot(first)
        .unwrap()
        .save(base.join("floating-video-child.png"))
        .unwrap();
    let placed = app
        .update_window(first, |_, w, _| {
            let placed = w.window_bounds().get_bounds();
            w.resize(size(px(460.), px(250.)));
            placed
        })
        .unwrap();
    send_key(&mut app, first, "escape");
    wait(
        &mut app,
        win,
        "floating Escape returned focus and same paused decoder",
        |v| {
            v.pip.is_none()
                && v.commands.is_some()
                && v.output.playback.paused
                && (5_900..6_100).contains(&v.output.playback.position_ms)
                && v.addon_subtitle_selected(0)
                && matches!(&v.desktop.as_ref().unwrap().page, Page::Streams{video,..} if video=="tt0000001")
        },
    );
    assert_eq!(app.update(|cx| cx.windows().len()), 1);
    assert!(
        app.update_window(parent, |root, w, cx| root
            .downcast::<Player>()
            .ok()
            .unwrap()
            .read(cx)
            .focus
            .is_focused(w))
            .unwrap()
    );

    app.capture_screenshot(parent)
        .unwrap()
        .save(base.join("floating-video-restored.png"))
        .unwrap();
    send_key(&mut app, parent, "p");
    wait(&mut app, win, "floating video can reopen", |v| v.pip.is_some());
    let second = action(&mut app, win, |v, _| v.pip.unwrap());
    assert_ne!(second.window_id(), first.window_id());
    // Every one starts at its own size again, as in the release.
    assert_eq!(
        app.update_window(second, |_, w, _| w.window_bounds().get_bounds().size)
            .unwrap(),
        placed.size
    );
    // Headless window removal simulates a platform child closing independent of the HUD.
    app.update_window(second, |_, w, _| w.remove_window()).unwrap();
    wait(
        &mut app,
        win,
        "platform child close restored only the embedded player",
        |v| v.pip.is_none() && v.commands.is_some() && v.addon_subtitle_selected(0),
    );
    assert!(app.update_window(parent, |_, w, _| w.is_fullscreen()).unwrap());
    send_key(&mut app, parent, "k");
    wait(
        &mut app,
        win,
        "restored window can control the same decoder",
        |v| !v.output.playback.paused && v.output.playback.position_ms >= 6_000,
    );

    app.update_window(parent, |root, w, cx| {
        root.downcast::<Player>().ok().unwrap().update(cx, |v, cx| {
            v.toggle_pip(w, cx);
            // Model navigation away before GPUI delivers its deferred open.
            v.dismiss_player(cx);
        })
    })
    .unwrap();
    app.run_until_parked();
    wait(
        &mut app,
        win,
        "dismissal cancelled pending float and restored the app",
        |v| v.commands.is_none() && v.pip.is_none() && !v.opening_pip && v.fullscreen_before_player.is_none(),
    );
    assert_eq!(app.update(|cx| cx.windows().len()), 1);
    assert_eq!(
        app.update_window(parent, |_, w, _| (
            w.is_fullscreen(),
            w.window_bounds().get_bounds()
        ))
        .unwrap(),
        (false, initial_bounds)
    );
}

#[test]
#[ignore = "run tools/verify-desktop.sh with Vulkan/real fonts"]
fn real_desktop_series_seasons_scroll_and_back() {
    use nuvio_trackers::{WatchProgressEntry, WatchProgressState};
    let base = PathBuf::from(std::env::var_os("NUVIO_APP_SMOKE_DIR").expect("Use verify-desktop.sh"));
    assert_eq!(
        std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from),
        Some(base.join("config"))
    );
    assert_eq!(
        std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from),
        Some(base.join("cache"))
    );
    let root = base.join("series-details");
    std::fs::create_dir_all(&root).unwrap();
    let fixture = Provider::serve(Vec::new());
    let host = Host::configured(&root, "", "").unwrap();
    let profile = rt().block_on(host.select(1, "")).unwrap();
    rt().block_on(profile.addons().install(
        &profile.client,
        &format!("{}/manifest.json", fixture.base),
        true,
    ))
    .unwrap();
    let mut entry =
        WatchProgressEntry::new("series", "tt0000042", "series", "tt0000042:1:1", "Fixture series");
    entry.season_number = Some(1);
    entry.episode_number = Some(1);
    entry.last_position_ms = 30_000;
    entry.duration_ms = 120_000;
    entry.last_updated_epoch_ms = services::now();
    profile
        .db
        .update_watch_progress(1, |_| {
            let mut state = WatchProgressState::default();
            state.apply_playback(entry.clone(), false);
            (Some(state.encode()), ())
        })
        .unwrap();
    let mut app = HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        Arc::new(crate::assets::Assets),
        gpui_platform::current_headless_renderer,
    );
    app.update(|cx| crate::assets::load_fonts(cx));
    let wheel = |app: &mut HeadlessAppContext, win: WindowHandle<Player>, x, y, dx, dy| {
        app.update_window(win.into(), |_, w, cx| {
            let position = gpui::point(px(x), px(y));
            w.simulate_mouse_move(position, cx);
            w.draw(cx).clear(cx);
            w.dispatch_event(
                gpui::PlatformInput::Scroll(gpui::ScrollEvent {
                    position,
                    delta: gpui::ScrollDelta::Pixels(gpui::point(px(dx), px(dy))),
                    modifiers: Default::default(),
                    touch_phase: gpui::TouchPhase::Moved,
                    source: gpui::ScrollSource::Pointer,
                }),
                cx,
            );
            w.draw(cx).clear(cx);
        })
        .unwrap();
        app.run_until_parked();
    };
    let press = |app: &mut HeadlessAppContext, win: WindowHandle<Player>, key: &'static str| {
        app.update_window(win.into(), |_, w, cx| {
            w.draw(cx).clear(cx);
            w.dispatch_keystroke(gpui::Keystroke::parse(key).unwrap(), cx);
        })
        .unwrap();
        app.run_until_parked();
    };
    for width in [1024., 720.] {
        let host = host.clone();
        let win = app
            .open_window(size(px(width), px(576.)), move |w, cx| {
                cx.new(|cx| {
                    let mut player = Player::new(w, cx);
                    player.start_host(move || Ok(host), cx);
                    player
                })
            })
            .unwrap();
        app.simulate_window_scale_factor_change(win.into(), 1.);
        app.update_window(win.into(), |_, w, _| w.activate_window())
            .unwrap();
        wait(&mut app, win, "Series fixture owned profile", |v| {
            v.desktop.as_ref().is_some_and(|a| a.data.is_some() && !a.loading)
        });
        action(&mut app, win, |v, cx| {
            v.open_details("series".into(), "tt0000042".into(), cx)
        });
        wait(
            &mut app,
            win,
            "real series chapters and scoped episode progress",
            |v| {
                let a = v.desktop.as_ref().unwrap();
                matches!(&a.page, Page::Details(m) if m.id == "tt0000042" && m.videos.len() == 8)
                    && a.season == Some(1)
                    && a.details.target.as_deref() == Some("tt0000042:1:1")
                    && a.details.episode_progress.get("tt0000042:1:1") == Some(&0.25)
            },
        );
        wheel(&mut app, win, width - 14., 500., 0., -622.);
        wait(
            &mut app,
            win,
            "real vertical wheel reached the episode shelf",
            |v| f32::from(v.desktop.as_ref().unwrap().series_ui.page_scroll.offset().y) < -580.,
        );
        action(&mut app, win, |v, cx| {
            v.app()
                .series_ui
                .page_scroll
                .set_offset(gpui::point(px(0.), px(-622.)));
            cx.notify();
        });
        app.update_window(win.into(), |_, w, cx| w.draw(cx).clear(cx))
            .unwrap();
        wait(&mut app, win, "real cached thumbnail painted", |v| {
            v.desktop.as_ref().unwrap().artwork.has_image()
        });

        if width == 1024. {
            app.update_window(win.into(), |_, w, cx| {
                w.simulate_mouse_move(gpui::point(px(width - 10.), px(510.)), cx);
                w.draw(cx).clear(cx);
            })
            .unwrap();
            shot(&mut app, win, &base, "series-season-one-native");
            let initial_y = action(&mut app, win, |v, _| v.app().series_ui.page_scroll.offset().y);
            wheel(&mut app, win, 300., 200., -260., 0.);
            wait(
                &mut app,
                win,
                "horizontal wheel scrolled the released episode shelf",
                |v| f32::from(v.desktop.as_ref().unwrap().series_ui.rail.offset().x) < -100.,
            );
            assert_eq!(
                action(&mut app, win, |v, _| v.app().series_ui.page_scroll.offset().y),
                initial_y,
                "horizontal input must not scroll the Series page vertically"
            );
        }
        click(&mut app, win, 176., 100.);
        wait(
            &mut app,
            win,
            "real click activated Season 2 and reset its horizontal scroll",
            |v| {
                v.desktop.as_ref().unwrap().season == Some(2)
                    && v.desktop.as_ref().unwrap().series_ui.rail.offset().x == px(0.)
            },
        );
        if width == 720. {
            app.update_window(win.into(), |_, w, cx| {
                w.simulate_mouse_move(gpui::point(px(710.), px(500.)), cx);
                w.draw(cx).clear(cx);
            })
            .unwrap();
            let frame = app.capture_screenshot(win.into()).unwrap();
            assert_eq!(frame.dimensions(), (720, 576));
            frame.save(base.join("series-season-two-native.png")).unwrap();
        }
        app.update_window(win.into(), |root, w, cx| {
            let focus = root.downcast::<Player>().ok().unwrap().read(cx).focus.clone();
            focus.focus(w, cx);
            w.draw(cx).clear(cx);
        })
        .unwrap();
        // The back button, the seasons, the episodes.
        for _ in 0..3 {
            press(&mut app, win, "down");
        }
        let selected = app
            .update_window(win.into(), |root, w, cx| {
                root.downcast::<Player>()
                    .ok()
                    .unwrap()
                    .read(cx)
                    .desktop
                    .as_ref()
                    .unwrap()
                    .spatial
                    .selected(w)
            })
            .unwrap();
        assert_eq!(selected.as_deref(), Some("episode:tt0000042:2:1"));
        let before = action(&mut app, win, |v, _| v.app().series_ui.page_scroll.offset());
        press(&mut app, win, "enter");
        wait(
            &mut app,
            win,
            "focused season-two episode handed its exact provider ID to Streams",
            |v| {
                matches!(&v.desktop.as_ref().unwrap().page, Page::Streams { video, rows, .. }
                if video == "tt0000042:2:1" && !rows.is_empty())
            },
        );
        press(&mut app, win, "escape");
        wait(
            &mut app,
            win,
            "Back restored the same season, scroll and provider series",
            |v| {
                let a = v.desktop.as_ref().unwrap();
                !a.loading
                    && a.season == Some(2)
                    && a.series_ui.page_scroll.offset() == before
                    && matches!(&a.page, Page::Details(m) if m.id == "tt0000042")
            },
        );
        // One that has not aired says so, and opens like the others.
        click(&mut app, win, if width == 720. { 390. } else { 460. }, 240.);
        wait(&mut app, win, "upcoming episode opened Streams", |v| {
            matches!(&v.desktop.as_ref().unwrap().page, Page::Streams { video, .. } if video == "tt0000042:2:2")
        });
    }
}

#[test]
#[ignore = "run tools/verify-desktop.sh with Vulkan/real fonts/libmpv"]
fn real_desktop_stream_policy_manual_cancel_regex_fallback() {
    use crate::services::stream_policy::Mode;
    use nuvio_core::stream_auto_play::keys;
    nuvio_player::mpv_ffi::init_linux_locale();
    let scratch = PathBuf::from(std::env::var_os("NUVIO_APP_SMOKE_DIR").expect("Use verify-desktop.sh"));
    let root = scratch.join("stream-policy-local");
    let provider = Provider::serve(std::fs::read(scratch.join("clip.mp4")).unwrap());
    let data = rt()
        .block_on(Host::configured(&root, "", "").unwrap().select(1, ""))
        .unwrap();
    rt().block_on(
        data.addons()
            .install(&data.client, &format!("{}/manifest.json", provider.base), true),
    )
    .unwrap();
    assert_eq!(data.stream_policy().unwrap().mode, Mode::Manual);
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
                view.start_host(move || Host::configured(&root, "", ""), cx);
                view
            })
        })
        .unwrap();
    app.simulate_window_scale_factor_change(win.into(), 1.0);
    wait(&mut app, win, "signed-in fixture profile", |v| {
        v.desktop.as_ref().is_some_and(|a| a.data.is_some() && !a.loading)
    });
    let title = Arc::new(MetaDetails {
        kind: "movie".into(),
        id: "fixture-autoplay".into(),
        name: "Synthetic Stream Policy".into(),
        ..Default::default()
    });
    let enter = |v: &mut Player, cx: &mut Context<Player>| {
        v.app().navigate(Page::Details(title.clone()), false);
        v.streams(title.clone(), title.id.clone(), cx);
    };

    action(&mut app, win, enter);
    wait(
        &mut app,
        win,
        "default manual stream list",
        |v| matches!(&v.desktop.as_ref().unwrap().page, Page::Streams{rows,..} if rows.len()==2),
    );
    app.advance_clock(Duration::from_secs(3));
    app.run_until_parked();
    assert!(action(&mut app, win, |v, _| v.commands.is_none()
        && v.app().auto_stream.is_none()));

    data.set(keys::MODE, "FIRST_STREAM");
    action(&mut app, win, enter);
    // The choice covers the list from the start, before any source answered.
    assert!(action(&mut app, win, |v, _| v.app().auto_stream.is_some()));
    app.update_window(win.into(), |_, w, cx| {
        w.dispatch_keystroke(gpui::Keystroke::parse("escape").unwrap(), cx);
    })
    .unwrap();
    app.advance_clock(Duration::from_secs(3));
    app.run_until_parked();
    assert!(action(&mut app, win, |v, _| v.commands.is_none()
        && v.app().auto_stream.is_none()
        && matches!(v.app().page, Page::Streams { .. })));
    assert_eq!(provider.alternate_requests.load(Ordering::Acquire), 0);
    assert_eq!(provider.broken_requests.load(Ordering::Acquire), 0);

    data.set(keys::REGEX, "(2160p|4k)");
    data.set(keys::MODE, "REGEX_MATCH");
    action(&mut app, win, enter);
    wait(&mut app, win, "4K rule leaves the list", |v| {
        let a = v.desktop.as_ref().unwrap();
        a.auto_stream.is_none() && matches!(&a.page, Page::Streams{rows,..} if rows.len()==2)
    });
    assert_eq!(provider.alternate_requests.load(Ordering::Acquire), 0);
    assert_eq!(provider.broken_requests.load(Ordering::Acquire), 0);

    data.set(keys::REGEX, r"(1080p|full\s*hd)");
    data.set(keys::FALLBACK_ON_FAILURE, true);
    action(&mut app, win, enter);
    wait(
        &mut app,
        win,
        "automatic validation reaches the intentionally broken source",
        |_| provider.broken_requests.load(Ordering::Acquire) > 0,
    );
    wait(&mut app, win, "actual video after broken source", |v| {
        v.output.frame.is_some()
            && v.output.playback.position_ms > 300
            && v.desktop.as_ref().unwrap().auto_stream.is_none()
    });
    assert!(provider.alternate_requests.load(Ordering::Acquire) > 0);
    assert!(provider.broken_requests.load(Ordering::Acquire) > 0);
    shot(&mut app, win, &scratch, "stream-policy-fallback-video");
    action(&mut app, win, |v, cx| v.stop(cx));
}

#[test]
#[ignore = "requires the Linux offscreen GPU renderer; run tools/verify-desktop.sh"]
fn real_desktop_trakt_comment_sheet_focus_and_spoiler() {
    nuvio_player::mpv_ffi::init_linux_locale();
    let scratch = PathBuf::from(std::env::var_os("NUVIO_APP_SMOKE_DIR").expect("Use verify-desktop.sh"));
    let root = scratch.join("trakt-comment-local");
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
                view.start_host(move || Host::configured(&root, "", ""), cx);
                view
            })
        })
        .unwrap();
    app.simulate_window_scale_factor_change(win.into(), 1.0);
    wait(&mut app, win, "local comments fixture", |v| {
        v.desktop.as_ref().is_some_and(|a| a.data.is_some() && !a.loading)
    });
    let press = |app: &mut HeadlessAppContext, key: &'static str| {
        app.update_window(win.into(), |_, w, cx| {
            w.draw(cx).clear(cx);
            let keystroke = gpui::Keystroke::parse(key).unwrap();
            w.dispatch_keystroke(keystroke.clone(), cx);
            w.dispatch_event(gpui::PlatformInput::KeyUp(gpui::KeyUpEvent { keystroke }), cx);
        })
        .unwrap();
        app.run_until_parked();
    };
    app.update_window(win.into(), |entity, w, cx| {
        entity.downcast::<Player>().ok().unwrap().update(cx, |v, cx| {
            let root_focus = v.focus.clone();
            root_focus.focus(w, cx);
            v.app().navigate(
                Page::Details(Arc::new(MetaDetails {
                    id: "tt9900947".into(),
                    kind: "movie".into(),
                    name: "Synthetic comments fixture".into(),
                    ..Default::default()
                })),
                true,
            );
            v.fixture_comments(w, cx);
        });
    })
    .unwrap();
    assert_eq!(
        action(&mut app, win, |v, _| v.fixture_comment_state()),
        Some((0, false))
    );
    shot(&mut app, win, &scratch, "trakt-comment-hidden");
    // Next is the first focusable control; Reveal is the second.
    press(&mut app, "tab");
    press(&mut app, "tab");
    press(&mut app, "enter");
    assert_eq!(
        action(&mut app, win, |v, _| v.fixture_comment_state()),
        Some((0, true))
    );
    shot(&mut app, win, &scratch, "trakt-comment-revealed");
    press(&mut app, "right");
    assert_eq!(
        action(&mut app, win, |v, _| v.fixture_comment_state()),
        Some((1, false))
    );
    press(&mut app, "left");
    assert_eq!(
        action(&mut app, win, |v, _| v.fixture_comment_state()),
        Some((0, false))
    );
    press(&mut app, "escape");
    assert!(action(&mut app, win, |v, _| v.fixture_comment_state().is_none()
        && matches!(v.app().page, Page::Details(_))));
    app.update_window(win.into(), |entity, w, cx| {
        entity
            .downcast::<Player>()
            .ok()
            .unwrap()
            .update(cx, |v, cx| v.fixture_comments(w, cx));
    })
    .unwrap();
    click(&mut app, win, 40., 28.);
    assert!(action(&mut app, win, |v, _| v.fixture_comment_state().is_none()
        && matches!(v.app().page, Page::Details(_))));
}

#[test]
#[ignore = "requires an isolated native renderer; use tools/verify-desktop.sh"]
fn real_desktop_explicit_tmdb_folder() {
    use nuvio_metadata::tmdb::TmdbSettingsPatch;
    use std::sync::Mutex;
    let base = PathBuf::from(std::env::var_os("NUVIO_APP_SMOKE_DIR").expect("Use tools/verify-desktop.sh"));
    assert_eq!(
        std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from),
        Some(base.join("config"))
    );
    let root = base.join("tmdb-folder");
    std::fs::create_dir_all(&root).unwrap();

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let endpoint = format!("http://{}/3/", listener.local_addr().unwrap());
    let requests = Arc::new(Mutex::new(Vec::new()));
    let recorded = requests.clone();
    let quit = Arc::new(AtomicBool::new(false));
    let finished = quit.clone();
    struct Stop(Arc<AtomicBool>, Option<std::thread::JoinHandle<()>>);
    impl Drop for Stop {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Relaxed);
            if let Some(worker) = self.1.take() {
                let _ = worker.join();
            }
        }
    }
    let worker = std::thread::spawn(move || {
        while !finished.load(Ordering::Relaxed) {
            let Ok((mut conn, _)) = listener.accept() else {
                std::thread::sleep(Duration::from_millis(5));
                continue;
            };
            conn.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            let mut reader = BufReader::new(&conn);
            let mut first = String::new();
            if reader.read_line(&mut first).unwrap_or_default() == 0 {
                continue;
            }
            let raw = first.split_whitespace().nth(1).unwrap();
            let url = url::Url::parse(&format!("http://127.0.0.1{raw}")).unwrap();
            loop {
                let mut header = String::new();
                if reader.read_line(&mut header).unwrap_or_default() == 0 || header.trim().is_empty() {
                    break;
                }
            }
            let arg = |key: &str| url.query_pairs().any(|(k, v)| k == key && v == "2");
            let scope = url
                .query_pairs()
                .any(|(k, v)| k == "api_key" && v == "fixture-folder-key");
            let localized = url.query_pairs().any(|(k, v)| k == "language" && v == "nl-NL");
            let list = url.path() == "/3/list/43";
            recorded
                .lock()
                .unwrap()
                .push((url.path().to_owned(), arg("page"), scope, localized));
            let (status, body) = if list && scope && localized {
                if arg("page") {
                    (
                        "200 OK",
                        r#"{"page":2,"total_pages":2,"items":[{"id":702,"media_type":"movie","title":"Second Folder Movie"}]}"#,
                    )
                } else {
                    (
                        "200 OK",
                        r#"{"page":1,"total_pages":2,"items":[{"id":701,"media_type":"movie","title":"First Folder Movie"}]}"#,
                    )
                }
            } else if url.path() == "/3/movie/702" && scope {
                ("200 OK", r#"{"id":702,"title":"Second Folder Movie"}"#)
            } else {
                ("404 Not Found", "{}")
            };
            let _ = write!(
                conn,
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    let _stop = Stop(quit, Some(worker));

    let host = Host::configured(&root, "", "").unwrap();
    let mut data = rt().block_on(host.select(1, "")).unwrap();
    data.metadata = services::people::MetadataClient::fixture(&endpoint);
    let initial = r#"[{"id":"c","title":"TMDB Fixture","folders":[{"id":"f","title":"Fixture folder","sources":[{"provider":"tmdb","tmdbSourceType":"LIST","tmdbId":43,"title":"Verified list"}]}]}]"#;
    let key = nuvio_storage::profile_setting_key("collections_json", data.profile);
    data.db.set_setting(&key, initial).unwrap();
    let patch = |enabled| TmdbSettingsPatch {
        enabled: Some(enabled),
        api_key: Some("fixture-folder-key".into()),
        language: Some("nl-NL".into()),
        ..Default::default()
    };
    data.change_metadata_preferences(patch(true)).unwrap();
    let c = data.collections().unwrap().remove(0);
    let expected = c.folders[0].resolved_sources();
    assert!(expected.first().is_some_and(|s| s.tmdb_id == Some(43)));
    // Home never asks TMDB on its own, even when this profile enabled it.
    assert!(rt().block_on(data.catalog_source(&expected[0], 0)).is_err());
    let mut other = data.clone();
    other.profile = 2;
    assert!(
        rt().block_on(other.folder_source("c", "f", &expected, &expected[0], 0))
            .is_err()
    );
    assert!(requests.lock().unwrap().is_empty());
    // The lists need the key only.
    data.change_metadata_preferences(patch(false)).unwrap();

    let mut app = HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        Arc::new(crate::assets::Assets),
        gpui_platform::current_headless_renderer,
    );
    app.update(|cx| crate::assets::load_fonts(cx));
    let win = app
        .open_window(size(px(1024.), px(860.)), move |w, cx| {
            cx.new(|cx| {
                let mut p = Player::new(w, cx);
                p.start_host(move || Ok(host), cx);
                p
            })
        })
        .unwrap();
    app.simulate_window_scale_factor_change(win.into(), 1.);
    wait(&mut app, win, "local Home", |v| {
        v.desktop.as_ref().is_some_and(|a| a.data.is_some() && !a.loading)
    });
    let client = data.metadata.clone();
    action(&mut app, win, move |v, cx| {
        let d = v.app().data.as_mut().unwrap();
        d.metadata = client;
        d.images = None;
        cx.notify();
    });
    let click_named = |app: &mut HeadlessAppContext, label: &str| {
        let p = app
            .update_window(win.into(), |_, w, cx| {
                w.draw(cx).clear(cx);
                library::tmdb_fixture_position(label)
            })
            .unwrap();
        click(app, win, f32::from(p.x), f32::from(p.y));
    };
    let collection = data.collections().unwrap().remove(0);
    let open = |app: &mut HeadlessAppContext| {
        let (collection, folder) = (collection.clone(), collection.folders[0].clone());
        action(app, win, move |v, cx| {
            v.open_collection_folder(&collection, &folder, cx)
        });
    };
    open(&mut app);
    let ready = |v: &Player, count| {
        v.desktop.as_ref().is_some_and(|a| {
            matches!(&a.page, Page::LibraryExtras(library::Screen::Folder(folder))
                if folder.fixture().1 == [("Verified list", count, false)])
        })
    };
    // The window has room for more, so the second page follows the first one.
    wait(&mut app, win, "the list", |v| ready(v, 1) || ready(v, 2));
    app.update_window(win.into(), |_, w, cx| w.draw(cx).clear(cx))
        .unwrap();
    wait(&mut app, win, "both pages of the list", |v| ready(v, 2));
    assert_eq!(
        *requests.lock().unwrap(),
        vec![
            ("/3/list/43".into(), false, true, true),
            ("/3/list/43".into(), true, true, true),
        ]
    );

    // A cached result from a changed folder must not initiate Details resolution.
    data.db.set_setting(&key, &initial.replace("43", "44")).unwrap();
    click_named(&mut app, "item-1");
    wait(&mut app, win, "cached item stale guard", |v| {
        v.desktop
            .as_ref()
            .is_some_and(|a| a.notice.as_deref().is_some_and(|n| n.contains("folder changed")))
    });
    assert_eq!(requests.lock().unwrap().len(), 2);
    data.db.set_setting(&key, initial).unwrap();
    click_named(&mut app, "item-1");
    wait(&mut app, win, "exact clicked Details", |v| {
        v.desktop
            .as_ref()
            .is_some_and(|a| matches!(&a.page, Page::Details(m) if m.name == "Second Folder Movie"))
    });
    action(&mut app, win, |v, cx| v.back_screen(cx));
    wait(&mut app, win, "Back retains loaded folder", |v| ready(v, 2));
}
