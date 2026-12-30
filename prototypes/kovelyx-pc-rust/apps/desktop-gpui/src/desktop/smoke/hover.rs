use super::*;
#[test]
#[ignore = "real native hover delay, SQLite save, coordinate activation and release; run tools/verify-desktop.sh"]
fn real_desktop_poster_hover_save_and_details() {
    let base = PathBuf::from(std::env::var_os("NUVIO_APP_SMOKE_DIR").expect("Use tools/verify-desktop.sh"));
    assert_eq!(
        std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from),
        Some(base.join("config"))
    );
    let root = base.join("hover-fixture");
    let provider = Provider::serve(vec![]);
    let seed = Host::configured(&root, "", "").unwrap();
    let d = rt().block_on(seed.select(1, "")).unwrap();
    rt().block_on(
        d.addons()
            .install(&d.client, &format!("{}/manifest.json", provider.base), true),
    )
    .unwrap();
    d.set_native_home(services::settings::HomeSetting::HeroEnabled(false))
        .unwrap();
    d.set_native_home(services::settings::HomeSetting::ShowCatalogType(false))
        .unwrap();
    d.set_appearance("nav_bar_style", "compact").unwrap();
    let poster = nuvio_storage::profile_setting_key("poster_card_style", 1);
    d.db.set_setting(&poster, r#"{"hoverPreviewOpenDelayMillis":500}"#)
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
                let mut p = Player::new(w, cx);
                p.start_host(move || Host::configured(&root, "", ""), cx);
                p
            })
        })
        .unwrap();
    app.simulate_window_scale_factor_change(win.into(), 1.0);
    app.update_window(win.into(), |_, w, cx| {
        w.activate_window();
        w.simulate_mouse_move(gpui::point(px(1000.), px(551.)), cx);
        w.draw(cx).clear(cx)
    })
    .unwrap();
    wait(&mut app, win, "real poster", |v| {
        v.desktop
            .as_ref()
            .is_some_and(|a| !a.rails.is_empty() && !a.loading)
    });
    let draw = |app: &mut HeadlessAppContext| {
        app.update_window(win.into(), |_, w, cx| w.draw(cx).clear(cx))
            .unwrap()
    };
    draw(&mut app);
    wait(&mut app, win, "decoded native artwork", |v| {
        v.desktop.as_ref().unwrap().artwork.has_image()
    });
    draw(&mut app);
    app.capture_screenshot(win.into())
        .unwrap()
        .save(base.join("hover-before.png"))
        .unwrap();
    // The adaptive sidebar can legitimately occlude the middle of the first poster. Measure
    // exposed real decoded art at the card's painted vertical center rather than clicking through chrome.
    let center = super::super::poster_preview::proof::center("movie:tt0000001");
    let image = app.capture_screenshot(win.into()).unwrap();
    let line = center.1.floor() as u32;
    let visible = (0..image.width())
        .filter(|x| image.get_pixel(*x, line).0[..3] == [82, 151, 196])
        .collect::<Vec<_>>();
    assert!(!visible.is_empty(), "fixture poster must visibly render");
    let poster = (visible[visible.len() / 2] as f32, center.1);

    app.update_window(win.into(), |_, w, cx| {
        w.simulate_mouse_move(gpui::point(px(poster.0), px(poster.1)), cx);
        w.draw(cx).clear(cx);
    })
    .unwrap();
    app.run_until_parked();
    let state = action(&mut app, win, |v, _| v.app().preview.probe_state());
    assert!(
        state.1,
        "painted poster {poster:?}, expected hovered target, actual sequence/anchor/shown/badges: {state:?}"
    );
    assert!(!action(&mut app, win, |v, _| v.app().preview.ready_for_input()));
    app.run_until_parked();
    app.advance_clock(Duration::from_millis(490));
    app.run_until_parked();
    assert!(!action(&mut app, win, |v, _| v.app().preview.is_shown()));
    app.advance_clock(Duration::from_millis(20));
    wait(&mut app, win, "hover timer and local flags", |v| {
        v.desktop.as_ref().unwrap().preview.ready_for_input()
    });
    draw(&mut app);
    let art = format!("{}/poster.png", provider.base);
    wait(&mut app, win, "decoded 640px non-blurred popup artwork", |v| {
        v.desktop.as_ref().unwrap().artwork.has_variant(&art, 640)
    });
    draw(&mut app);
    let preview = app.capture_screenshot(win.into()).unwrap();
    // Confirm the actual popup painted the blue fixture outside the poster's
    // own right edge. A ready cache entry alone cannot satisfy the fixture.
    let (x, y) = super::super::poster_preview::proof::swatch("preview artwork");
    assert!(
        x > *visible.last().unwrap(),
        "the swatch must be outside the anchor poster"
    );
    let swatch = preview.get_pixel(x, y).0;
    assert!(
        swatch[0] < 105 && swatch[1] > 130 && swatch[2] > 170,
        "decoded art did not render inside the popup: {swatch:?}"
    );
    preview.save(base.join("poster-hover.png")).unwrap();
    let save = super::super::poster_preview::proof::center("poster-save");
    click(&mut app, win, save.0, save.1);
    wait(&mut app, win, "SQLite library saved", |_| {
        d.db.is_in_library(1, "movie", "tt0000001").unwrap()
    });
    assert!(!d.db.is_in_library(2, "movie", "tt0000001").unwrap());
    draw(&mut app);
    let go = super::super::poster_preview::proof::center("poster-view");
    click(&mut app, win, go.0, go.1);
    wait(
        &mut app,
        win,
        "popup opens real title",
        |v| matches!(&v.desktop.as_ref().unwrap().page,Page::Details(m) if m.id=="tt0000001"),
    );
    assert!(!action(&mut app, win, |v, _| v.app().preview.ready_for_input()));
}
