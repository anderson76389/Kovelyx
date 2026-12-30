use super::*;
use gpui::{
    HeadlessAppContext, InputEvent, MouseButton, MouseDownEvent, MouseUpEvent, ScrollDelta, ScrollEvent,
    ScrollSource, TouchPhase, WindowHandle, point, size,
};

fn profile(index: i32, name: &str, tint: &str) -> NuvioProfile {
    NuvioProfile {
        profile_index: index,
        name: name.into(),
        avatar_color_hex: tint.into(),
        ..Default::default()
    }
}

fn open(width: u32, height: u32, count: usize) -> (HeadlessAppContext, WindowHandle<Player>) {
    let profiles = [
        profile(1, "fixture", "#A459D1"),
        profile(2, "Second guest", "#41C79F"),
        profile(3, "Third guest", "#EA864A"),
        profile(4, "Fourth guest", "#6D9DE8"),
        profile(5, "Fifth guest", "#DE7298"),
        profile(6, "Sixth guest", "#D5B74D"),
    ][..count]
        .to_vec();
    let mut app = HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        Arc::new(crate::assets::Assets),
        gpui_platform::current_headless_renderer,
    );
    app.update(|cx| crate::assets::load_fonts(cx));
    let win = app
        .open_window(size(px(width as f32), px(height as f32)), move |w, cx| {
            cx.new(|cx| {
                let mut player = Player::new(w, cx);
                let mut desktop = Desktop::new();
                // Synthetic route state, no host/backend/session and no account writes.
                desktop.loading = false;
                desktop.page = Page::Profiles(ProfileState {
                    active_profile: profiles.first().cloned(),
                    profiles,
                    active_profile_index: 1,
                    is_loaded: true,
                    ..Default::default()
                });
                player.desktop = Some(desktop);
                player
            })
        })
        .unwrap();
    app.simulate_window_scale_factor_change(win.into(), 1.);
    move_pointer(&mut app, win, 1., 1.);
    (app, win)
}

fn move_pointer(app: &mut HeadlessAppContext, win: WindowHandle<Player>, x: f32, y: f32) {
    app.update_window(win.into(), |_, w, cx| {
        w.draw(cx).clear(cx);
        w.simulate_mouse_move(point(px(x), px(y)), cx);
    })
    .unwrap();
    app.run_until_parked();
}

fn raster(
    app: &mut HeadlessAppContext,
    win: WindowHandle<Player>,
    width: u32,
    height: u32,
) -> image::RgbaImage {
    let start = Instant::now();
    loop {
        app.run_until_parked();
        app.update_window(win.into(), |_, w, cx| w.draw(cx).clear(cx))
            .unwrap();
        let frame = app.capture_screenshot(win.into()).unwrap();
        assert_eq!(frame.dimensions(), (width, height));
        let [r, g, b, _] = frame.get_pixel(10, 10).0;
        if r > 25 && b > g + 15 {
            return frame;
        }
        assert!(
            start.elapsed() < Duration::from_secs(8),
            "profile backdrop did not render"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn sees(frame: &image::RgbaImage, tint: [u8; 3], (x0, y0, x1, y1): (u32, u32, u32, u32)) -> bool {
    (y0..y1)
        .flat_map(|y| (x0..x1).map(move |x| (x, y)))
        .filter(|&(x, y)| frame.get_pixel(x, y).0[..3] == tint)
        .take(41)
        .count()
        > 40
}

fn scroll(app: &mut HeadlessAppContext, win: WindowHandle<Player>, x: f32, y: f32, dx: f32, dy: f32) {
    let input = ScrollEvent {
        position: point(px(x), px(y)),
        delta: ScrollDelta::Pixels(point(px(dx), px(dy))),
        modifiers: Default::default(),
        touch_phase: TouchPhase::Moved,
        source: ScrollSource::Pointer,
    }
    .to_platform_input();
    app.update_window(win.into(), |_, w, cx| {
        w.dispatch_event(input, cx);
    })
    .unwrap();
    app.run_until_parked();
}

fn click(app: &mut HeadlessAppContext, win: WindowHandle<Player>, x: f32, y: f32) {
    let position = point(px(x), px(y));
    let down = MouseDownEvent {
        position,
        button: MouseButton::Left,
        modifiers: Default::default(),
        click_count: 1,
        first_mouse: false,
    }
    .to_platform_input();
    let up = MouseUpEvent {
        position,
        button: MouseButton::Left,
        modifiers: Default::default(),
        click_count: 1,
    }
    .to_platform_input();
    app.update_window(win.into(), |_, w, cx| {
        w.simulate_mouse_move(position, cx);
        w.dispatch_event(down, cx);
        w.dispatch_event(up, cx);
    })
    .unwrap();
    app.run_until_parked();
}

#[test]
#[ignore = "requires actual Linux offscreen renderer; synthetic profile route, no live account"]
fn real_desktop_responsive_profile_picker_reachability() {
    let (mut app, win) = open(700, 576, 5);
    let before = raster(&mut app, win, 700, 576);
    assert!(sees(&before, [164, 89, 209], (240, 230, 290, 290)));
    assert!(sees(&before, [65, 199, 159], (410, 230, 460, 290)));
    assert!(sees(&before, [234, 134, 74], (240, 408, 290, 468)));
    assert!(sees(&before, [109, 157, 232], (410, 408, 460, 468)));
    assert!(!sees(&before, [222, 114, 152], (0, 0, 700, 576)));
    for _ in 0..5 {
        scroll(&mut app, win, 350., 526., 0., -160.);
    }
    let bottom = raster(&mut app, win, 700, 576);
    assert_ne!(before, bottom);
    // Odd final card occupies the first column rather than recentering.
    assert!(sees(&bottom, [222, 114, 152], (240, 330, 290, 390)));
    assert!(!sees(&bottom, [222, 114, 152], (410, 330, 460, 390)));
    click(&mut app, win, 350., 524.);
    assert!(
        app.update_window(win.into(), |view, _, cx| {
            view.downcast::<Player>()
                .unwrap()
                .read(cx)
                .desktop
                .as_ref()
                .unwrap()
                .manage_profiles
        })
        .unwrap()
    );

    let (mut app, win) = open(768, 576, 6);
    let left = raster(&mut app, win, 768, 576);
    assert!(sees(&left, [164, 89, 209], (70, 200, 130, 400)));
    assert!(!sees(&left, [213, 183, 77], (0, 0, 768, 576)));
    move_pointer(&mut app, win, 103., 303.);
    assert_eq!(
        app.update_window(win.into(), |view, _, cx| {
            view.downcast::<Player>()
                .unwrap()
                .read(cx)
                .desktop
                .as_ref()
                .unwrap()
                .profile_hover
        })
        .unwrap(),
        Some(1)
    );
    for _ in 0..5 {
        scroll(&mut app, win, 384., 303., -140., 0.);
    }
    move_pointer(&mut app, win, 1., 1.);
    app.advance_clock(Duration::from_millis(650));
    let right = raster(&mut app, win, 768, 576);
    assert_ne!(left, right);
    assert!(sees(&right, [213, 183, 77], (630, 230, 700, 400)));
    assert!(!sees(&right, [164, 89, 209], (0, 0, 768, 576)));
    move_pointer(&mut app, win, 665., 303.);
    assert_eq!(
        app.update_window(win.into(), |view, _, cx| {
            view.downcast::<Player>()
                .unwrap()
                .read(cx)
                .desktop
                .as_ref()
                .unwrap()
                .profile_hover
        })
        .unwrap(),
        Some(6)
    );
}
