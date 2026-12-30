thread_local! {
    static HIT: std::cell::RefCell<std::collections::BTreeMap<&'static str, gpui::Bounds<gpui::Pixels>>> =
        Default::default();
}

pub(super) fn mark(key: &'static str) -> gpui::Canvas<()> {
    gpui::canvas(
        |_, _, _| (),
        move |bounds, _, _, _| {
            HIT.with_borrow_mut(|hits| hits.insert(key, bounds));
        },
    )
    .absolute()
    .inset_0()
}

fn draw(app: &mut HeadlessAppContext, win: WindowHandle<Player>) {
    HIT.with_borrow_mut(|hits| hits.clear());
    app.update_window(win.into(), |_, w, cx| w.draw(cx).clear(cx))
        .unwrap();
}
fn click(app: &mut HeadlessAppContext, win: WindowHandle<Player>, control: &str) {
    draw(app, win);
    let at = HIT.with_borrow(|hits| hits[control].center());
    app.update_window(win.into(), |_, w, cx| {
        w.simulate_mouse_move(at, cx);
        w.draw(cx).clear(cx);
        w.dispatch_event(
            gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                button: gpui::MouseButton::Left,
                position: at,
                click_count: 1,
                modifiers: Default::default(),
                first_mouse: false,
            }),
            cx,
        );
        w.dispatch_event(
            gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                button: gpui::MouseButton::Left,
                position: at,
                click_count: 1,
                modifiers: Default::default(),
            }),
            cx,
        );
    })
    .unwrap();
}
fn keys(app: &mut HeadlessAppContext, win: WindowHandle<Player>, strokes: &[&'static str]) {
    app.update_window(win.into(), |_, w, cx| {
        w.draw(cx).clear(cx);
        for key in strokes {
            w.dispatch_keystroke(gpui::Keystroke::parse(key).unwrap(), cx);
        }
    })
    .unwrap();
}

#[test]
#[ignore = "run tools/verify-desktop.sh with native fonts and offline fixtures"]
fn real_desktop_cloud_library_searches_loaded_file_names_and_progress() {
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
    let root = base.join("native-cloud-search");
    let fixture = server_with_entries(true);
    let data = rt()
        .block_on(Host::configured(&root, "", "").unwrap().select(1, ""))
        .unwrap();
    let token_key =
        nuvio_storage::profile_setting_key(&keys::provider_api_key(TORBOX_ID), data.profile);
    data.db.set_setting(&token_key, TORBOX_TOKEN).unwrap();
    let other = crate::services::library::test_profile_data(data.db.clone(), 2).unwrap();
    assert_eq!(
        other.cloud_inventory_availability().unwrap(),
        Availability::Disconnected
    );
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
    wait(&mut app, win, |v| {
        v.app().data.is_some() && !v.app().loading
    });
    action(&mut app, win, |v, cx| {
        v.section(Section::Library, cx);
        v.library_tab(super::super::saved::Tab::Cloud, cx);
        v.app().library_display.cloud_view.fixture_origin = Some(fixture.origin.clone());
    });
    wait(&mut app, win, |v| {
        v.app().library_display.cloud_view.inventory.is_some()
    });
    let mut count = fixture.count.load(Ordering::Acquire);
    assert_eq!(count, 3);
    action(&mut app, win, |v, _| {
        let rows = &v
            .app()
            .library_display
            .cloud_view
            .inventory
            .as_ref()
            .unwrap()
            .providers[0]
            .items;
        assert_eq!(rows.len(), 37);
        let row = rows.iter().find(|row| row.name == "Z collection").unwrap();
        assert_eq!(status_parts(row, |_| "?".into()), ["Downloading", "41%"]);
        assert!(!query_key(&row.name).contains("rare"));
        assert!(matches_item(row, "rare"));
    });
    draw(&mut app, win);
    assert!(!HIT.with_borrow(|hits| hits.contains_key("second-page-result")));
    click(&mut app, win, "search");
    keys(&mut app, win, &["r", "a", "r", "e"]);
    assert_eq!(
        action(&mut app, win, |v, _| v
            .app()
            .fields
            .cloud_library_search
            .clone()),
        "rare"
    );
    draw(&mut app, win);
    assert!(HIT.with_borrow(|hits| hits.contains_key("second-page-result")));
    app.capture_screenshot(win.into())
        .unwrap()
        .save(base.join("cloud-library-filtered-progress-native.png"))
        .unwrap();
    let chosen = |app: &mut HeadlessAppContext| {
        action(app, win, |v, _| {
            v.app().library_display.cloud_view.selected.is_some()
        })
    };
    // The only file of an entry is asked for at once, even while the service still downloads it.
    click(&mut app, win, "second-page-result");
    assert!(!chosen(&mut app));
    wait(&mut app, win, |v| !v.app().loading && v.app().notice.is_some());
    count += 1;
    assert_eq!(fixture.count.load(Ordering::Acquire), count);
    click(&mut app, win, "several-files-result");
    assert!(chosen(&mut app));
    keys(&mut app, win, &["escape"]);
    assert!(!chosen(&mut app));
    draw(&mut app, win);
    assert!(HIT.with_borrow(|hits| hits.contains_key("second-page-result")));
    click(&mut app, win, "clear");
    draw(&mut app, win);
    assert!(!HIT.with_borrow(|hits| hits.contains_key("second-page-result")));
    assert_eq!(fixture.count.load(Ordering::Acquire), count);
    action(&mut app, win, |v, cx| v.section(Section::Home, cx));
    action(&mut app, win, |v, _| {
        let a = v.app();
        assert!(a.library_display.cloud_view.inventory.is_some());
        assert!(v.commands.is_none());
    });
    assert_eq!(fixture.count.load(Ordering::Acquire), count);
}
