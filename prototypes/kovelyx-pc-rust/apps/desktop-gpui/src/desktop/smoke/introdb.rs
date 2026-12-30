use super::*;
use crate::services::settings::{CHAPTERS, SKIP_INTRO};

/// Whether something is offered over the video.
fn prompted(player: &mut Player, cx: &mut Context<Player>) -> bool {
    let place = crate::desktop::Prompts {
        floating: None,
        pad: 24.,
        bottom: 148.,
        width: 1024.,
        height: 576.,
        controls: true,
        titled: true,
    };
    player.playback_prompts(place, cx).is_some()
}

#[test]
#[ignore = "real native skip click, generated media and loopback IntroDB"]
fn real_desktop_introdb_catalog_skip() {
    nuvio_player::mpv_ffi::init_linux_locale();
    let scratch = PathBuf::from(std::env::var_os("NUVIO_APP_SMOKE_DIR").unwrap());
    let root = scratch.join("introdb-profile");
    let provider = Provider::serve(std::fs::read(scratch.join("clip.mp4")).unwrap());
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = server.local_addr().unwrap();
    let worker = std::thread::spawn(move || {
        for (path, body) in [
            (
                "/segments?imdb_id=tt0000001&is_movie=true",
                r#"{"outro":{"start_sec":89,"end_sec":112},"post_credits":{"start_ms":101300,"end_ms":118000}}"#,
            ),
            (
                "/segments?imdb_id=tt0000002&season=1&episode=2",
                r#"{"intro":{"start_ms":5000,"end_ms":15400},"recap":{"start_ms":30000,"end_ms":40400}}"#,
            ),
        ] {
            let (mut stream, _) = server.accept().unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            let mut reader = BufReader::new(&stream);
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            assert!(line.starts_with(&format!("GET {path} ")), "{line}");
            while {
                line.clear();
                reader.read_line(&mut line).unwrap() > 0 && !line.trim().is_empty()
            } {
                let header = line.to_ascii_lowercase();
                assert!(
                    !header.starts_with("authorization:")
                        && !header.starts_with("cookie:")
                        && !header.starts_with("referer:")
                );
            }
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        }
    });
    let data = rt()
        .block_on(Host::configured(&root, "", "").unwrap().select(1, ""))
        .unwrap();
    data.set(CHAPTERS, false);
    data.set(SKIP_INTRO, false);
    nuvio_gpui_tracking::stand_in_for_introdb(Some(format!("http://{endpoint}")));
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
    app.simulate_window_scale_factor_change(win.into(), 1.);
    wait(&mut app, win, "selected profile", |p| {
        p.desktop.as_ref().is_some_and(|a| a.data.is_some())
    });
    let movie = |id: &str| {
        Arc::new(MetaDetails {
            id: id.into(),
            kind: "movie".into(),
            name: "/private title".into(),
            ..Default::default()
        })
    };
    let episode = Arc::new(MetaDetails {
        id: "tt0000002".into(),
        kind: "series".into(),
        name: "Fixture series".into(),
        videos: vec![nuvio_core::meta::MetaVideo {
            id: "tt0000002:1:2".into(),
            available: true,
            season: Some(1),
            episode: Some(2),
            released: Some("2020-01-02T00:00:00Z".into()),
            ..Default::default()
        }],
        ..Default::default()
    });
    let open = |app: &mut HeadlessAppContext, meta: Arc<MetaDetails>, video: &str, position: i64| {
        let row = StreamItem {
            url: Some(format!("{}/clip.mp4", provider.base)),
            ..Default::default()
        };
        action(app, win, |p, cx| {
            p.dismiss_player(cx);
            let a = p.app();
            a.navigate(
                Page::Streams {
                    meta: meta.clone(),
                    video: video.into(),
                    rows: vec![row.clone().into()],
                },
                false,
            );
            p.play_row_at(meta, video.into(), row, Some(position), cx);
        });
        wait(app, win, "real long media", |p| {
            p.output.frame.is_some()
                && p.output.playback.duration_ms >= 124_000
                && p.output.playback.position_ms >= position - 700
        });
        action(app, win, |p, _| p.send(Command::SetPaused(true)));
        wait(app, win, "paused", |p| p.output.playback.paused);
    };
    open(&mut app, movie("tt0000001"), "tt0000001", 93_000);
    assert!(!action(&mut app, win, prompted));
    data.set(SKIP_INTRO, true);
    assert!(
        data.db
            .get_setting(&nuvio_storage::profile_setting_key(SKIP_INTRO, 2))
            .unwrap()
            .is_none()
    );
    for (meta, video, start, target) in [
        (movie("tt0000001"), "tt0000001", 93_000, 101_300),
        // The clip's own chapters name the opening of an episode, so its intro is not taken from here.
        (episode, "tt0000002:1:2", 32_000, 40_400),
    ] {
        open(&mut app, meta, video, start);
        wait(&mut app, win, "provider-backed skip prompt", |p| {
            let playback = &p.output.playback;
            let intervals = p.skip_intervals();
            nuvio_player::skip_intro::active_skip_interval(
                &intervals,
                playback.position_ms,
                playback.duration_ms,
            )
            .is_some_and(|(_, action)| action.target_ms == target)
        });
        super::super::settings::fixture::press(&mut app, win, "skip-segment");
        wait(&mut app, win, "actual skip seek", |p| {
            p.output.playback.paused && (p.output.playback.position_ms - target).abs() <= 400
        });
    }
    worker.join().unwrap();
    // What a media server plays is asked about nowhere.
    open(&mut app, movie("srv1:private"), "srv1:private", 93_000);
    assert!(!action(&mut app, win, prompted));
    action(&mut app, win, |p, cx| p.dismiss_player(cx));
}
