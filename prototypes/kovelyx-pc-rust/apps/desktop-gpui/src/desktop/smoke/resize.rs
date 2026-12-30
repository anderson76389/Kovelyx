use super::*;
use nuvio_core::ResizeMode;

#[test]
#[ignore = "real native resize controls and libmpv pixels; run tools/verify-desktop.sh"]
fn real_desktop_player_resize_modes() {
    nuvio_player::mpv_ffi::init_linux_locale();
    let base = PathBuf::from(std::env::var_os("NUVIO_APP_SMOKE_DIR").expect("Use tools/verify-desktop.sh"));
    let root = base.join("resize-profile");
    std::fs::create_dir_all(&root).unwrap();
    // A real 4:3 video on a 16:9 player distinguishes all three modes:
    // Fit has black sidebars, Zoom eats the red strip, and Stretch does neither.
    let clip = root.join("resize-fixture.mp4");
    assert!(
        std::process::Command::new("ffmpeg")
            .args([
                "-y",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=c=lime:s=160x120:r=6:d=30,drawbox=x=0:y=0:w=iw:h=8:color=red:t=fill",
                "-c:v",
                "mpeg4",
                "-q:v",
                "2",
            ])
            .arg(&clip)
            .status()
            .unwrap()
            .success()
    );
    let host = Host::configured(&root, "", "").unwrap();
    let data = rt().block_on(host.select(1, "")).unwrap();
    let key = nuvio_storage::profile_setting_key("resize_mode", data.profile);
    data.db.set_setting(&key, "Fill").unwrap();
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
    wait(&mut app, win, "native Home before local video", |v| {
        v.desktop
            .as_ref()
            .is_some_and(|a| !a.loading && matches!(a.page, Page::Section(Section::Home)))
    });
    let open = |app: &mut HeadlessAppContext| {
        action(app, win, |v, cx| {
            v.app().navigate(Page::Setting("Player".into()), false);
            v.open(clip.to_str().unwrap(), cx);
        });
    };
    // libmpv may draw black before the first picture of the video, which is green in the middle.
    let decoded = |v: &Player| {
        let frame = v.output.frame.as_ref()?;
        let pixels = frame.as_bytes(0)?.as_chunks::<4>().0;
        let [_, green, ..] = pixels[pixels.len() / 2 + frame.size(0).width.0 as usize / 2];
        Some(green > 200)
    };
    let frame = |app: &mut HeadlessAppContext, mode: ResizeMode| {
        wait(app, win, "requested resize on real decoded frame", |v| {
            v.resize_mode == mode && v.commands.is_some() && decoded(v) == Some(true)
        });
        app.update_window(win.into(), |_, w, cx| w.draw(cx).clear(cx))
            .unwrap();
        app.capture_screenshot(win.into()).unwrap()
    };
    let red = |pixel: image::Rgba<u8>| pixel[0].saturating_sub(pixel[1]) > 30;
    let green = |pixel: image::Rgba<u8>| pixel[1].saturating_sub(pixel[0]) > 30;
    open(&mut app);
    let zoom = frame(&mut app, ResizeMode::Zoom);
    assert!(green(*zoom.get_pixel(512, 24)), "Zoom must crop the red strip");
    assert!(green(*zoom.get_pixel(35, 245)), "Zoom must fill the side");
    zoom.save(base.join("resize-zoom.png")).unwrap();

    // Real HUD click on the release resize action, not an injected mode.
    click(&mut app, win, 106., 528.);
    let stretch = frame(&mut app, ResizeMode::Stretch);
    assert!(
        red(*stretch.get_pixel(512, 24)),
        "Stretch preserves the red strip"
    );
    assert!(green(*stretch.get_pixel(35, 245)), "Stretch fills the side");
    stretch.save(base.join("resize-stretch.png")).unwrap();
    action(&mut app, win, |v, cx| v.dismiss_player(cx));
    open(&mut app);
    let restored = frame(&mut app, ResizeMode::Stretch);
    assert!(red(*restored.get_pixel(512, 24)));
    assert_eq!(data.db.get_setting(&key).unwrap().as_deref(), Some("Stretch"));

    click(&mut app, win, 106., 528.);
    let fit = frame(&mut app, ResizeMode::Fit);
    assert!(red(*fit.get_pixel(512, 24)), "Fit preserves the red strip");
    assert!(
        fit.get_pixel(35, 245).0[..3].iter().all(|v| *v < 20),
        "Fit pillarboxes the 4:3 video"
    );
    fit.save(base.join("resize-fit.png")).unwrap();

    click(&mut app, win, 106., 528.);
    let zoom_again = frame(&mut app, ResizeMode::Zoom);
    assert!(green(*zoom_again.get_pixel(512, 24)));
    wait(&mut app, win, "the last resize preference was persisted", |_| {
        data.db.get_setting(&key).unwrap().as_deref() == Some("Zoom")
    });
}
