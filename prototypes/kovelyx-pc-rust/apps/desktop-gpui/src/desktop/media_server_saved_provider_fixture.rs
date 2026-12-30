use super::*;
use gpui::{MouseButton, MouseDownEvent, MouseUpEvent, PlatformInput};
use nuvio_engines::servers::{EMBY_ID, PLEX_ID};
use serde_json::json;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

type Control = (&'static str, usize);
thread_local! {
    static CONTROLS: std::cell::RefCell<std::collections::BTreeMap<Control, gpui::Bounds<gpui::Pixels>>> =
        Default::default();
}
pub(in crate::desktop) fn mark(control: Control) -> gpui::Canvas<()> {
    gpui::canvas(
        |_, _, _| (),
        move |bounds, _, _, _| {
            CONTROLS.with_borrow_mut(|hits| hits.insert(control, bounds));
        },
    )
    .absolute()
    .inset_0()
}
fn click(app: &mut HeadlessAppContext, win: WindowHandle<Player>, control: Control) {
    CONTROLS.with_borrow_mut(|hits| hits.clear());
    app.update_window(win.into(), |_, w, cx| w.draw(cx).clear(cx))
        .unwrap();
    let at = CONTROLS.with_borrow(|hits| hits[&control].center());
    app.update_window(win.into(), |_, w, cx| {
        w.simulate_mouse_move(at, cx);
        w.draw(cx).clear(cx);
        w.dispatch_event(
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position: at,
                click_count: 1,
                modifiers: Default::default(),
                first_mouse: false,
            }),
            cx,
        );
        w.dispatch_event(
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position: at,
                click_count: 1,
                modifiers: Default::default(),
            }),
            cx,
        );
    })
    .unwrap();
}
fn escape(app: &mut HeadlessAppContext, win: WindowHandle<Player>) {
    app.update_window(win.into(), |root, w, cx| {
        root.downcast::<Player>()
            .ok()
            .unwrap()
            .update(cx, |v, cx| v.focus.focus(w, cx));
        w.draw(cx).clear(cx);
        w.dispatch_keystroke(gpui::Keystroke::parse("escape").unwrap(), cx);
    })
    .unwrap();
}
const PLEX_TOKEN: &str = "synthetic-plex-fixture-auth";
const EMBY_TOKEN: &str = "synthetic-emby-fixture-auth";
const PLEX_TITLE: &str = "Offline Plex Film";
const EMBY_TITLE: &str = "Offline Emby Film";

struct Fixture {
    base: String,
    stale: Arc<AtomicBool>,
    requests: Arc<AtomicUsize>,
    probes: Arc<AtomicUsize>,
    media: Arc<AtomicUsize>,
    refused: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
    worker: Option<std::thread::JoinHandle<()>>,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            worker.join().unwrap()
        }
    }
}
impl Fixture {
    fn serve(provider: &'static str, clip: Arc<Vec<u8>>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let stale = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));
        let requests = Arc::new(AtomicUsize::new(0));
        let probes = Arc::new(AtomicUsize::new(0));
        let media = Arc::new(AtomicUsize::new(0));
        let refused = Arc::new(AtomicUsize::new(0));
        let (st, stopping, requests2, probes2, media2, refused2) = (
            stale.clone(),
            stop.clone(),
            requests.clone(),
            probes.clone(),
            media.clone(),
            refused.clone(),
        );
        let worker = std::thread::spawn(move || {
            let plex = provider == PLEX_ID;
            let token = if plex { PLEX_TOKEN } else { EMBY_TOKEN };
            let other = if plex { EMBY_TOKEN } else { PLEX_TOKEN };
            while !stopping.load(Ordering::Acquire) {
                let Ok((mut stream, _)) = listener.accept() else {
                    std::thread::sleep(Duration::from_millis(4));
                    continue;
                };
                stream
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut reader = BufReader::new(&stream);
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or_default() == 0 {
                    continue;
                }
                let mut parts = line.split_whitespace();
                let method = parts.next().unwrap();
                let target =
                    url::Url::parse(&format!("http://fixture.invalid{}", parts.next().unwrap()))
                        .unwrap();
                let query = |name: &str| {
                    target
                        .query_pairs()
                        .find(|(k, _)| k.eq_ignore_ascii_case(name))
                        .map(|(_, v)| v.into_owned())
                };
                let mut content_length = 0;
                let mut authorized = false;
                let mut mixed = false;
                let mut range = None::<(usize, Option<usize>)>;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or_default() == 0
                        || line.trim().is_empty()
                    {
                        break;
                    }
                    let Some((key, value)) = line.split_once(':') else {
                        continue;
                    };
                    let key = key.to_ascii_lowercase();
                    let value = value.trim();
                    if matches!(
                        key.as_str(),
                        "authorization" | "x-emby-authorization" | "x-emby-token" | "x-plex-token"
                    ) {
                        authorized |= value.contains(token);
                        mixed |= value.contains(other);
                    }
                    if key == "content-length" {
                        content_length = value.parse::<usize>().unwrap()
                    }
                    if key == "range"
                        && let Some((a, b)) =
                            value.strip_prefix("bytes=").and_then(|v| v.split_once('-'))
                    {
                        range = a.parse().ok().map(|start| (start, b.parse().ok()));
                    }
                }
                let mut body = vec![0; content_length];
                reader.read_exact(&mut body).unwrap();
                let write_png = |stream: &mut std::net::TcpStream| {
                    let mut picture = std::io::Cursor::new(Vec::new());
                    image::RgbaImage::from_pixel(40, 60, image::Rgba([82, 151, 196, 255]))
                        .write_to(&mut picture, image::ImageFormat::Png)
                        .unwrap();
                    let _ = write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        picture.get_ref().len()
                    );
                    let _ = stream.write_all(picture.get_ref());
                };
                // The Emby picture is asked for without the sign-in. Asking with it is refused below.
                let picture = !plex && target.path() == "/emby/Items/shared-movie/Images/Primary";
                if picture && !authorized && !mixed {
                    write_png(&mut stream);
                    continue;
                }
                // Plex artwork stays unsigned until ImageCache fetches it with X-Plex-Token.
                let plex_picture = plex
                    && (target.path() == "/library/metadata/shared-movie/thumb"
                        || (target.path() == "/photo/:/transcode"
                            && query("url").as_deref() == Some("/library/metadata/shared-movie/thumb")));
                if plex_picture {
                    if let Some(query_token) = query("x-plex-token") {
                        authorized |= query_token == token;
                        mixed |= query_token == other;
                    }
                    if !authorized || mixed {
                        refused2.fetch_add(1, Ordering::Relaxed);
                        let _ = write!(
                            stream,
                            "HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        );
                    } else {
                        write_png(&mut stream);
                    }
                    continue;
                }
                requests2.fetch_add(1, Ordering::Relaxed);
                let path = target.path();
                // Emby authenticates metadata with its usual headers and feeds
                // the direct-media token through the original provider query.
                let emby_media = !plex && path == "/emby/Videos/shared-movie/stream";
                if emby_media {
                    authorized |= query("api_key").as_deref() == Some(token);
                    mixed |= query("api_key").as_deref() == Some(other);
                }
                if !authorized || mixed {
                    refused2.fetch_add(1, Ordering::Relaxed);
                    let _ = write!(
                        stream,
                        "HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    );
                    continue;
                }
                let plex_media =
                    plex && path.starts_with("/library/parts/") && path.ends_with("/file.mp4");
                if plex_media || emby_media {
                    if plex_media
                        && range == Some((0, Some(0)))
                        && query("x-plex-session-identifier").is_none()
                    {
                        probes2.fetch_add(1, Ordering::Relaxed);
                    } else {
                        if plex_media {
                            assert!(query("x-plex-session-identifier").is_some());
                        }
                        if emby_media {
                            assert_eq!(query("static").as_deref(), Some("true"));
                        }
                        media2.fetch_add(1, Ordering::Relaxed);
                    }
                    let (lo, hi) = range.map_or((0, clip.len() - 1), |(lo, hi)| {
                        (lo, hi.unwrap_or(clip.len() - 1).min(clip.len() - 1))
                    });
                    if lo >= clip.len() || hi < lo {
                        let _ = write!(
                            stream,
                            "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        );
                        continue;
                    }
                    let status = if range.is_some() {
                        "206 Partial Content"
                    } else {
                        "200 OK"
                    };
                    let range_header = if range.is_some() {
                        format!("Content-Range: bytes {lo}-{hi}/{}\r\n", clip.len())
                    } else {
                        String::new()
                    };
                    let bytes = &clip[lo..=hi];
                    let _ = write!(
                        stream,
                        "HTTP/1.1 {status}\r\nContent-Type: video/mp4\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\n{range_header}Connection: close\r\n\r\n",
                        bytes.len()
                    );
                    if method != "HEAD" {
                        let _ = stream.write_all(bytes);
                    }
                    continue;
                }
                let changed = st.load(Ordering::Acquire);
                let part = if changed { 19 } else { 17 };
                let plex_row = json!({"ratingKey":"shared-movie","type":"movie","title":PLEX_TITLE,"summary":format!("Fixture plot {token}"),
                "year":2024,"thumb":"/library/metadata/shared-movie/thumb","Media":[{
                    "container":"mp4","videoCodec":"mpeg4","videoResolution":"480",
                    "Part":[{"id":part,"key":format!("/library/parts/{part}/file.mp4"),"file":"/fixture/movie.mp4","container":"mp4"}]
                }]});
                let emby_source = |id: &str| {
                    json!({"Id":id,"Name":"Emby direct source","Path":"/fixture/movie.mp4",
                    "Container":"mp4","SupportsDirectPlay":true,"MediaStreams":[]})
                };
                let emby_row = json!({"Id":"shared-movie","Type":"Movie","Name":EMBY_TITLE,"Overview":format!("Fixture plot {token}"),
                    "ProductionYear":2025,"ImageTags":{"Primary":"synthetic"},"MediaSources":[emby_source("selected-emby-source")]});
                let result = match (plex, method, path) {
                    (true, "GET", "/library/sections/1/all" | "/library/metadata/shared-movie") => {
                        Some(
                            json!({"MediaContainer":{"size":1,"totalSize":1,"Metadata":[plex_row]}}),
                        )
                    }
                    // Home asks what was started on the server.
                    (true, "GET", "/hubs/continueWatching/items") => {
                        Some(json!({"MediaContainer":{"size":0,"totalSize":0,"Metadata":[]}}))
                    }
                    (false, "GET", "/emby/Users/fixture-user/Items/Resume") => {
                        Some(json!({"Items":[],"TotalRecordCount":0}))
                    }
                    (false, "GET", "/emby/Users/fixture-user/Items") => {
                        Some(json!({"Items":[emby_row],"TotalRecordCount":1}))
                    }
                    (false, "GET", "/emby/Users/fixture-user/Items/shared-movie") => Some(emby_row),
                    (false, "POST", "/emby/Items/shared-movie/PlaybackInfo") => {
                        assert_eq!(query("userId").as_deref(), Some("fixture-user"));
                        assert_eq!(
                            query("mediaSourceId").as_deref(),
                            Some("selected-emby-source")
                        );
                        assert_eq!(
                            serde_json::from_slice::<serde_json::Value>(&body).unwrap()["MediaSourceId"],
                            "selected-emby-source"
                        );
                        Some(
                            json!({"MediaSources":[emby_source(if changed {"different-emby-source"}else{"selected-emby-source"})],"PlaySessionId":"fixture-playback"}),
                        )
                    }
                    (true, "GET", "/:/timeline" | "/video/:/transcode/universal/stop")
                    | (
                        false,
                        "POST",
                        "/emby/Sessions/Playing"
                        | "/emby/Sessions/Playing/Progress"
                        | "/emby/Sessions/Playing/Stopped",
                    ) => Some(json!({})),
                    _ => None,
                };
                let status = if result.is_some() {
                    "200 OK"
                } else {
                    refused2.fetch_add(1, Ordering::Relaxed);
                    "404 Not Found"
                };
                let payload = result.unwrap_or_default().to_string();
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                    payload.len()
                );
            }
        });
        Self {
            base,
            stale,
            requests,
            probes,
            media,
            refused,
            stop,
            worker: Some(worker),
        }
    }
}

#[test]
#[ignore = "run tools/verify-desktop.sh with generated media and real native rendering/decoding"]
fn real_desktop_saved_plex_emby_scoped_relay_playback_and_back() {
    nuvio_player::mpv_ffi::init_linux_locale();
    let base = std::path::PathBuf::from(
        std::env::var_os("NUVIO_APP_SMOKE_DIR").expect("Use verify-desktop.sh"),
    );
    for (name, dir) in [("XDG_CONFIG_HOME", "config"), ("XDG_CACHE_HOME", "cache")] {
        assert_eq!(
            std::env::var_os(name).map(std::path::PathBuf::from),
            Some(base.join(dir))
        );
        assert!(
            base.join(dir)
                .symlink_metadata()
                .unwrap()
                .file_type()
                .is_dir()
        );
    }
    let root = base.join("saved-plex-emby");
    assert!(!root.exists());
    let clip = Arc::new(std::fs::read(base.join("clip.mp4")).unwrap());
    assert!(!clip.is_empty());
    let plex = Fixture::serve(PLEX_ID, clip.clone());
    let emby = Fixture::serve(EMBY_ID, clip);
    let authorized = rt()
        .block_on(Host::configured(&root, "", "").unwrap().select(1, ""))
        .unwrap();
    let other = crate::services::library::test_profile_data(authorized.db.clone(), 2).unwrap();
    services::media_servers::tests::seed_saved_player_fixture(
        &authorized,
        PLEX_ID,
        &plex.base,
        PLEX_TOKEN,
    );
    services::media_servers::tests::seed_saved_player_fixture(
        &authorized,
        EMBY_ID,
        &emby.base,
        EMBY_TOKEN,
    );
    let none = rt().block_on(other.media_servers()).unwrap();
    assert!(none.connections.is_empty());
    assert!(
        rt().block_on(other.server_shelf("fixture-plex", "1", 0))
            .is_err()
    );
    assert!(
        rt().block_on(other.media_server_details("fixture-emby", "shared-movie"))
            .is_err()
    );
    let count = || plex.requests.load(Ordering::Acquire) + emby.requests.load(Ordering::Acquire);
    assert_eq!(count(), 0);
    let mut app = HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        Arc::new(crate::assets::Assets),
        gpui_platform::current_headless_renderer,
    );
    app.update(|cx| crate::assets::load_fonts(cx));
    let win = app
        .open_window(size(px(1100.), px(860.)), move |w, cx| {
            cx.new(|cx| {
                let mut v = Player::new(w, cx);
                v.start_host(move || Host::configured(&root, "", ""), cx);
                v
            })
        })
        .unwrap();
    app.simulate_window_scale_factor_change(win.into(), 1.0);
    wait(&mut app, win, "current profile", |v| {
        v.app().data.as_ref().is_some_and(|d| d.profile == 1) && !v.app().loading
    });
    act(&mut app, win, |v, cx| {
        v.section(Section::Library, cx);
        v.open_setting("Media servers", cx);
    });
    wait(&mut app, win, "saved providers", |v| {
        v.app().native_settings.servers.connections().len() == 2
    });
    // The Library asks both servers for its shelves.
    wait(&mut app, win, "server shelves", |_| count() == 4);
    for (provider, title, listener) in [(PLEX_ID, PLEX_TITLE, &plex), (EMBY_ID, EMBY_TITLE, &emby)] {
        let identity = format!("fixture-{provider}");
        let data = act(&mut app, win, |v, _| v.app().data.clone().unwrap());
        let shelf = rt().block_on(data.server_shelf(&identity, "1", 0)).unwrap();
        assert_eq!(shelf.titles.len(), 1);
        let item = ServerItemRef::parse(Some(&shelf.titles[0].id)).unwrap();
        assert_eq!(item.connection_id, identity);
        act(&mut app, win, |v, cx| v.open_server_item(item, cx));
        wait(
            &mut app,
            win,
            "provider Details",
            |v| matches!(&v.app().page,Page::Details(meta) if meta.name==title),
        );
        act(&mut app, win, |v, _| {
            let a = v.app();
            let Page::Details(m) = &a.page else {
                unreachable!()
            };
            assert_eq!(
                m.release_info.as_deref(),
                Some(if provider == PLEX_ID { "2024" } else { "2025" })
            );
            assert_eq!(m.description.as_deref(), Some("Fixture plot [hidden]"));
            // Emby's pictures need no sign-in; Plex's carry an unsigned marker until fetched.
            assert!(m.poster.is_some());
            assert!(m.poster.iter().all(|url| {
                url.starts_with(&listener.base) && !url.contains(PLEX_TOKEN) && !url.contains(EMBY_TOKEN)
            }));
            if provider == PLEX_ID {
                assert!(
                    m.poster
                        .as_deref()
                        .is_some_and(|url| url.ends_with(&format!("#nuvio-plex={identity}")))
                );
            }
            assert!(ServerItemRef::parse(Some(&m.id)).is_some_and(|r| r.connection_id == identity));
        });
        click(&mut app, win, ("details-play", 0));
        wait(&mut app, win, "private stream", |v| {
            matches!(&v.app().page,Page::Streams{rows,..} if rows.len()==1) && !v.app().loading
        });
        let (data, parent, video, row) = act(&mut app, win, |v, _| {
            let a = v.app();
            let Page::Streams { meta, video, rows } = &a.page else {
                unreachable!()
            };
            let row = rows[0].clone();
            assert!(row.url.is_none() && row.behavior_hints.clear_keys.is_none());
            assert_eq!(row.addon_id, format!("server:{identity}"));
            (a.data.clone().unwrap(), meta.id.clone(), video.clone(), row)
        });
        let before = count();
        assert!(
            rt().block_on(other.prepare_media_server(&row, &parent, &video, false))
                .is_err()
        );
        assert_eq!(count(), before);
        click(&mut app, win, ("source", 0));
        wait(&mut app, win, "decoded direct server frame", |v| {
            v.output.frame.is_some() && v.output.playback.position_ms > 0
        });
        act(&mut app, win, |v, _| {
            let lease = &v.app().active.as_ref().unwrap().server.as_ref().unwrap().lease;
            let parsed = url::Url::parse(lease.url()).unwrap();
            assert_eq!(parsed.host_str(), Some("127.0.0.1"));
            assert!(parsed.path().starts_with("/media/") && parsed.query().is_none());
            assert_ne!(parsed.origin().ascii_serialization(), listener.base);
            assert_eq!(lease.connection_id(), identity);
        });
        assert!(listener.media.load(Ordering::Acquire) > 0);
        app.update_window(win.into(), |_, w, cx| w.draw(cx).clear(cx))
            .unwrap();
        app.capture_screenshot(win.into())
            .unwrap()
            .save(base.join(format!("saved-{provider}-relay-playback-native.png")))
            .unwrap();
        escape(&mut app, win);
        wait(&mut app, win, "back to the same streams", |v| {
            v.commands.is_none()
                && matches!(&v.app().page,Page::Streams{meta,..} if meta.id==parent)
                && v.app()
                    .finishing
                    .iter()
                    .all(|job| futures::FutureExt::now_or_never(job.clone()).is_some())
        });
        assert!(act(&mut app, win, |v, _| v.app().active.is_none()));
        // Change just the blob/source identity in the saved-profile provider's
        // response. The old row must not probe or start a different file.
        let prior_media = listener.media.load(Ordering::Acquire);
        let prior_probes = listener.probes.load(Ordering::Acquire);
        listener.stale.store(true, Ordering::Release);
        assert!(
            rt().block_on(data.prepare_media_server(&row, &parent, &video, false))
                .is_err()
        );
        assert_eq!(listener.media.load(Ordering::Acquire), prior_media);
        assert_eq!(listener.probes.load(Ordering::Acquire), prior_probes);
        escape(&mut app, win);
        wait(&mut app, win, "back to the same server Details", |v| {
            matches!(&v.app().page,Page::Details(meta) if meta.id==parent) && !v.app().loading
        });
        escape(&mut app, win);
        wait(
            &mut app,
            win,
            "back to the same saved server library",
            |v| matches!(&v.app().page,Page::Setting(s) if s=="Media servers"),
        );
        assert_eq!(listener.refused.load(Ordering::Acquire), 0);
    }
}
