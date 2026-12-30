use super::*;
use crate::player::Command;
use gpui::{MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput};

#[test]
#[ignore = "real native long press and libmpv rate; run tools/verify-desktop.sh"]
fn real_desktop_hold_to_speed_restores_manual_rate_after_release_and_drag() {
    nuvio_player::mpv_ffi::init_linux_locale();
    let base = PathBuf::from(std::env::var_os("NUVIO_APP_SMOKE_DIR").expect("Use tools/verify-desktop.sh"));
    let root = base.join("hold-speed-profile");
    let clip = base.join("clip.mp4");
    let host = Host::configured(&root, "", "").unwrap();
    let data = rt().block_on(host.select(1, "")).unwrap();
    data.set(crate::services::settings::HOLD_ENABLED, true);
    data.set(crate::services::settings::HOLD_VALUE, 2.5);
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
    wait(&mut app, win, "profile before native playback", |v| {
        v.desktop.as_ref().is_some_and(|a| !a.loading && a.data.is_some())
    });
    action(&mut app, win, |v, cx| v.open(clip.to_str().unwrap(), cx));
    wait(&mut app, win, "first decoded frame", |v| {
        v.output.frame.is_some() && v.output.playback.is_playing()
    });
    action(&mut app, win, |v, cx| {
        v.send(Command::Speed(1.25));
        cx.notify();
    });
    wait(&mut app, win, "manual 1.25x", |v| v.output.playback.speed == 1.25);

    // GPUI TestPlatform activation is dispatched asynchronously; activating in the
    // same callback as MouseDown leaves the foreground guard false for that event.
    app.update_window(win.into(), |_, w, _| w.activate_window())
        .unwrap();
    app.run_until_parked();
    assert!(
        app.update_window(win.into(), |_, w, _| w.is_window_active())
            .unwrap()
    );
    assert!(action(&mut app, win, |v, _| v.interface.hold_speed_enabled
        && v.interface.hold_speed == 2.5));

    let center = gpui::point(px(512.), px(225.));
    let down = |app: &mut HeadlessAppContext| {
        app.update_window(win.into(), |_, w, cx| {
            w.simulate_mouse_move(center, cx);
            w.draw(cx).clear(cx);
            w.dispatch_event(
                PlatformInput::MouseDown(MouseDownEvent {
                    button: MouseButton::Left,
                    position: center,
                    modifiers: Default::default(),
                    click_count: 1,
                    first_mouse: false,
                }),
                cx,
            );
        })
        .unwrap();
        assert!(
            action(app, win, |v, _| v.hold_speed.armed()),
            "native active backdrop MouseDown did not arm hold"
        );
    };
    let up = |app: &mut HeadlessAppContext, position| {
        app.update_window(win.into(), |_, w, cx| {
            w.dispatch_event(
                PlatformInput::MouseUp(MouseUpEvent {
                    button: MouseButton::Left,
                    position,
                    modifiers: Default::default(),
                    click_count: 1,
                }),
                cx,
            );
        })
        .unwrap();
    };
    down(&mut app);
    app.run_until_parked(); // GPUI's offscreen dispatcher has a controllable clock.
    app.advance_clock(Duration::from_millis(219));
    assert!(!action(&mut app, win, |v, _| v.hold_speed.active));
    app.advance_clock(Duration::from_millis(1));
    wait(&mut app, win, "configured 2.5x while holding", |v| {
        v.hold_speed.active && v.output.playback.speed == 2.5
    });
    up(&mut app, center);
    wait(&mut app, win, "release restores 1.25x without pausing", |v| {
        !v.hold_speed.active && v.output.playback.speed == 1.25 && v.output.playback.is_playing()
    });

    down(&mut app);
    let far = gpui::point(px(590.), px(228.));
    app.update_window(win.into(), |_, w, cx| {
        w.dispatch_event(
            PlatformInput::MouseMove(MouseMoveEvent {
                position: far,
                pressed_button: Some(MouseButton::Left),
                modifiers: Default::default(),
            }),
            cx,
        );
    })
    .unwrap();
    app.run_until_parked();
    app.advance_clock(Duration::from_millis(330));
    assert!(!action(&mut app, win, |v, _| v.hold_speed.active));
    up(&mut app, far);
    wait(&mut app, win, "drag cancels boost", |v| {
        !v.hold_speed.active && v.output.playback.speed == 1.25 && v.output.playback.is_playing()
    });

    down(&mut app);
    app.run_until_parked();
    app.advance_clock(Duration::from_millis(220));
    wait(&mut app, win, "second long press before manual change", |v| {
        v.hold_speed.active && v.output.playback.speed == 2.5
    });
    action(&mut app, win, |v, cx| {
        v.send(Command::Speed(1.5));
        cx.notify();
    });
    up(&mut app, center);
    wait(
        &mut app,
        win,
        "manual change cancels and wins over temporary hold",
        |v| !v.hold_speed.active && v.output.playback.speed == 1.5 && v.output.playback.is_playing(),
    );
}
