#[test]
#[ignore = "run tools/verify-desktop.sh with generated clip and isolated renderer"]
fn real_desktop_explicit_cloud_file_playback() {
    nuvio_player::mpv_ffi::init_linux_locale();
    let base =
        std::path::PathBuf::from(std::env::var_os("NUVIO_APP_SMOKE_DIR").expect("Use verify-desktop.sh"));
    for (name, dir) in [("XDG_CONFIG_HOME", "config"), ("XDG_CACHE_HOME", "cache")] {
        assert_eq!(
            std::env::var_os(name).map(std::path::PathBuf::from),
            Some(base.join(dir))
        );
    }
    let bytes = std::fs::read(base.join("clip.mp4")).unwrap();
    assert_eq!(&bytes[4..8], b"ftyp");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let mut fixture = ProviderFixture {
        origin: origin.clone(),
        count: Arc::new(AtomicUsize::new(0)),
        done: Arc::new(AtomicBool::new(false)),
        worker: None,
    };
    let provider_count = fixture.count.clone();
    let quit = fixture.done.clone();
    let reads = Arc::new(AtomicUsize::new(0));
    let media_count = reads.clone();
    let resolutions = Arc::new(AtomicUsize::new(0));
    let resolved = resolutions.clone();
    let mode = Arc::new(AtomicUsize::new(0));
    let behavior = mode.clone();
    fixture.worker = Some(std::thread::spawn(move || {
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
            let mut words = request.split_whitespace();
            let method = words.next().unwrap();
            let target = words.next().unwrap();
            let url = url::Url::parse(&format!("http://127.0.0.1{target}")).unwrap();
            let mut token = String::new();
            let mut range = None;
            let mut unrelated_headers = false;
            loop {
                let mut header = String::new();
                if reader.read_line(&mut header).unwrap_or_default() == 0 || header.trim().is_empty() {
                    break;
                }
                if let Some((name, value)) = header.split_once(':') {
                    match name.to_ascii_lowercase().as_str() {
                        "authorization" => token = value.trim().into(),
                        "range" => range = value.trim().strip_prefix("bytes=").map(str::to_owned),
                        "cookie" | "referer" => unrelated_headers = true,
                        _ => {}
                    }
                }
            }
            let provider_auth = token == format!("Bearer {TORBOX_TOKEN}");
            if provider_auth && url.path().starts_with("/v1/api/") && url.path().ends_with("/mylist") {
                provider_count.fetch_add(1, Ordering::Relaxed);
                let items = if url.path().contains("/torrents/") {
                    serde_json::json!([{"id":11,"name":"Cloud playback proof","status":"ready","files":[
                        {"id":2,"name":"Generated playback proof.mp4","size":bytes.len(),"mime_type":"video/mp4"},
                        {"id":3,"name":"Not a movie.txt"}
                    ]}])
                } else {
                    serde_json::json!([])
                };
                let body = serde_json::json!({"success":true,"data":items}).to_string();
                let _ = write!(
                    socket,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            } else if token == format!("Bearer {PREMIUMIZE_TOKEN}") && url.path() == "/api/item/listall" {
                let body = serde_json::json!({"status":"success","files":[{
                    "id":"prem-file-01","name":"Premiumize generated.mp4","size":bytes.len(),
                    "link":format!("{origin}/media.mp4?signature=synthetic-media-capability")
                }]})
                .to_string();
                let _ = write!(
                    socket,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            } else if provider_auth && url.path() == "/v1/api/torrents/requestdl" {
                let has = |key: &str, value: &str| url.query_pairs().any(|(k, v)| k == key && v == value);
                assert!(
                    has("token", TORBOX_TOKEN)
                        && has("torrent_id", "11")
                        && has("file_id", "2")
                        && has("redirect", "false")
                );
                resolved.fetch_add(1, Ordering::Relaxed);
                let link = match behavior.load(Ordering::Acquire) {
                    1 => String::new(),
                    _ => format!("{origin}/media.mp4?signature=synthetic-media-capability"),
                };
                let body = serde_json::json!({"success":true,"data":link}).to_string();
                let _ = write!(
                    socket,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            } else if url.path() == "/media.mp4" {
                assert!(token.is_empty() && !unrelated_headers);
                assert_eq!(url.query(), Some("signature=synthetic-media-capability"));
                media_count.fetch_add(1, Ordering::Relaxed);
                let parsed = range
                    .as_deref()
                    .and_then(|r| r.split_once('-'))
                    .and_then(|(first, last)| {
                        let first = first.parse::<usize>().ok()?;
                        let last = last
                            .parse::<usize>()
                            .unwrap_or(bytes.len() - 1)
                            .min(bytes.len() - 1);
                        (first <= last).then_some((first, last))
                    });
                let (begin, end) = parsed.unwrap_or((0, bytes.len() - 1));
                let status = if parsed.is_some() {
                    "206 Partial Content"
                } else {
                    "200 OK"
                };
                let _ = write!(
                    socket,
                    "HTTP/1.1 {status}\r\nContent-Type: video/mp4\r\nETag: \"fixture-mp4-v1\"\r\nAccept-Ranges: bytes\r\nContent-Length: {}\r\nConnection: close\r\n",
                    end - begin + 1
                );
                if parsed.is_some() {
                    let _ = write!(socket, "Content-Range: bytes {begin}-{end}/{}\r\n", bytes.len());
                }
                let _ = write!(socket, "\r\n");
                if method == "GET" {
                    let _ = socket.write_all(&bytes[begin..=end]);
                }
            } else {
                let _ = write!(
                    socket,
                    "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                );
            }
        }
    }));
    use nuvio_storage::secrets::{AesGcmCipher, SecretProtection};
    let db = Arc::new(
        nuvio_storage::Database::open_in_memory_with_protection(SecretProtection::required(Some(Arc::new(
            AesGcmCipher::new(&[0x62; 32]),
        ))))
        .unwrap(),
    );
    let scoped = Arc::new(db.session_handle());
    let data = crate::services::library::test_profile_data(scoped.clone(), 1).unwrap();
    let other = crate::services::library::test_profile_data(scoped.clone(), 2).unwrap();
    let key = |profile| nuvio_storage::profile_setting_key(&keys::provider_api_key(TORBOX_ID), profile);
    db.set_setting(&key(1), TORBOX_TOKEN).unwrap();
    db.set_setting(&key(2), TORBOX_TOKEN).unwrap();
    let premium_key = nuvio_storage::profile_setting_key(&keys::provider_api_key(PREMIUMIZE_ID), 1);
    let mut app = HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        Arc::new(crate::assets::Assets),
        gpui_platform::current_headless_renderer,
    );
    app.update(|cx| crate::assets::load_fonts(cx));
    let host = Host::Local(scoped);
    let win = app
        .open_window(size(px(1100.), px(860.)), move |w, cx| {
            cx.new(|cx| {
                let mut v = Player::new(w, cx);
                v.start_host(move || Ok(host), cx);
                v
            })
        })
        .unwrap();
    app.simulate_window_scale_factor_change(win.into(), 1.);
    wait(&mut app, win, |v| v.app().data.is_some() && !v.app().loading);
    let endpoint = fixture.origin.clone();
    action(&mut app, win, |v, cx| v.section(Section::Library, cx));
    wait(&mut app, win, |v| {
        !v.app().loading && matches!(v.app().page, Page::Section(Section::Library))
    });
    action(&mut app, win, |v, cx| {
        v.library_tab(super::super::saved::Tab::Cloud, cx);
        v.app().library_display.cloud_view.fixture_origin = Some(endpoint);
    });
    wait(&mut app, win, |v| {
        v.app().library_display.cloud_view.inventory.is_some()
    });
    assert_eq!(fixture.count.load(Ordering::Acquire), 3);
    action(&mut app, win, |v, cx| {
        let a = v.app();
        a.fields.cloud_library_search = "Playback proof".into();
        a.library_display.cloud_view.provider = Some("TorBox");
        a.library_display.cloud_view.kind = Some(Kind::Torrent);
        cx.notify();
    });
    let ticket = action(&mut app, win, |v, _| {
        let a = v.app();
        let cloud = &a.library_display.cloud_view;
        let item = &cloud.inventory.as_ref().unwrap().providers[0].items[0];
        assert!(item.playback_ticket(1).is_none());
        item.playback_ticket(0).unwrap()
    });
    assert!(rt().block_on(ticket.clone().open(other)).is_none());
    assert_eq!(resolutions.load(Ordering::Acquire), 0);
    assert_eq!(reads.load(Ordering::Acquire), 0);
    // The account gives no link.
    mode.store(1, Ordering::Release);
    click(&mut app, win, "playback-proof-result");
    wait(&mut app, win, |v| !v.app().loading && v.app().notice.is_some());
    assert_eq!(resolutions.load(Ordering::Acquire), 1);
    assert_eq!(reads.load(Ordering::Acquire), 0);
    mode.store(0, Ordering::Release);
    click(&mut app, win, "playback-proof-result");
    wait(&mut app, win, |v| {
        v.commands.is_some() && v.output.frame.is_some() && v.output.playback.position_ms > 250
    });
    let time = action(&mut app, win, |v, _| v.output.playback.position_ms);
    // The first second is not worth keeping.
    wait(&mut app, win, |v| {
        v.output.frame.is_some() && v.output.playback.position_ms > (time + 250).max(1_200)
    });
    assert_eq!(resolutions.load(Ordering::Acquire), 2);
    assert!(reads.load(Ordering::Acquire) >= 1);
    keys(&mut app, win, &["escape"]);
    wait(&mut app, win, |v| v.commands.is_none());
    action(&mut app, win, |v, _| {
        let a = v.app();
        let cloud = &a.library_display.cloud_view;
        assert_eq!(cloud.provider, Some("TorBox"));
        assert_eq!(cloud.kind, Some(Kind::Torrent));
        assert_eq!(a.fields.cloud_library_search, "Playback proof");
    });
    // It is kept as watched, and Continue Watching finds the file again.
    let video = "torbox:Torrent:11:2";
    let kept = |data: &crate::services::Data| {
        let progress = data.shown_progress().unwrap();
        progress.into_iter().find(|entry| entry.video_id == video)
    };
    let start = Instant::now();
    while kept(&data).is_none() {
        assert!(start.elapsed() < Duration::from_secs(5), "nothing was kept");
        std::thread::sleep(Duration::from_millis(30));
    }
    let entry = kept(&data).unwrap();
    assert_eq!(entry.parent_meta_type, "cloud");
    assert_eq!(entry.parent_meta_id, "torbox:Torrent:11");
    assert!(
        rt().block_on(data.cloud_target("premiumize:File:1", "premiumize:File:1:2", None))
            .is_ok_and(|found| matches!(
                found,
                crate::services::cloud_library::CloudTarget::NotConnected(Some("Premiumize"))
            ))
    );
    action(&mut app, win, |v, cx| {
        let item = entry.to_continue_watching_item();
        v.continue_cloud_file(item, true, cx);
    });
    wait(&mut app, win, |v| {
        v.commands.is_some() && v.output.frame.is_some()
    });
    assert_eq!(resolutions.load(Ordering::Acquire), 3);
    keys(&mut app, win, &["escape"]);
    wait(&mut app, win, |v| v.commands.is_none());
    // Premiumize lists the links itself. Signing out takes both away.
    db.set_setting(&premium_key, PREMIUMIZE_TOKEN).unwrap();
    let origins = CloudListingOrigins::literal_loopback(&fixture.origin).unwrap();
    let allowed = fixture.origin.clone();
    let guard = LocalTargetGuard::with_source(Arc::new(move || vec![allowed.clone()]));
    let inventory = rt().block_on(data.cloud_inventory(origins, guard)).unwrap();
    let premium = inventory
        .providers
        .iter()
        .find(|p| p.name == "Premiumize")
        .unwrap();
    let pm_ticket = premium.items[0].playback_ticket(0).unwrap();
    let pm_media = rt().block_on(pm_ticket.clone().open(data.clone())).unwrap();
    assert_eq!(resolutions.load(Ordering::Acquire), 3);
    assert!(
        pm_media
            .url
            .ends_with("/media.mp4?signature=synthetic-media-capability")
    );
    assert_eq!(
        pm_media.session.video_id,
        "premiumize:File:file:prem-file-01:prem-file-01"
    );
    // The same scope invalidation used by account sign-out is local, with no identity provider.
    db.replace_session("different-fixture-owner", true).unwrap();
    assert!(rt().block_on(ticket.open(data.clone())).is_none());
    assert!(rt().block_on(pm_ticket.open(data)).is_none());
    assert_eq!(resolutions.load(Ordering::Acquire), 3);
}
