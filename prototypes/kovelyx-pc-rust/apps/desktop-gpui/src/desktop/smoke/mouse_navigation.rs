use super::*;
use gpui::{
    MouseButton, MouseDownEvent, MouseUpEvent,
    NavigationDirection::{self, Back, Forward},
    PlatformInput, point,
};

fn press(app: &mut HeadlessAppContext, win: WindowHandle<Player>, direction: NavigationDirection) {
    app.update_window(win.into(), |_, w, cx| {
        w.draw(cx).clear(cx);
        // Outside the Details menu and over the player's close button.
        let position = point(px(979.), px(45.));
        let button = MouseButton::Navigate(direction);
        let down = w.dispatch_event(
            PlatformInput::MouseDown(MouseDownEvent {
                button,
                position,
                click_count: 1,
                ..Default::default()
            }),
            cx,
        );
        assert!(!down.propagate);
        w.draw(cx).clear(cx);
        let up = w.dispatch_event(
            PlatformInput::MouseUp(MouseUpEvent {
                button,
                position,
                click_count: 1,
                ..Default::default()
            }),
            cx,
        );
        assert!(!up.propagate);
    })
    .unwrap();
}

#[test]
fn mouse_navigation_dismisses_one_layer_and_never_reopens_a_page() {
    let mut app = startup_fixture::app();
    let win = app
        .open_window(size(px(1024.), px(576.)), |w, cx| {
            cx.new(|cx| {
                let mut v = Player::new(w, cx);
                v.desktop = Some(Desktop::new());
                let a = v.app();
                a.navigate(Page::Section(Section::Search), false);
                a.navigate(Page::Details(Arc::new(MetaDetails::default())), true);
                a.details_menu = true;
                v
            })
        })
        .unwrap();
    press(&mut app, win, Forward);
    assert!(action(&mut app, win, |v, _| v.app().details_menu));
    press(&mut app, win, Back);
    action(&mut app, win, |v, _| {
        assert!(!v.app().details_menu);
        assert!(matches!(v.app().page, Page::Details(_)));
    });
    press(&mut app, win, Back);
    press(&mut app, win, Forward);
    action(&mut app, win, |v, _| {
        assert!(matches!(v.app().page, Page::Section(Section::Search)));
        assert!(v.app().back.is_empty());
    });
}

#[test]
fn mouse_navigation_seeks_once_per_press_without_leaving_playback() {
    let mut app = startup_fixture::app();
    let (connection, commands) = crate::player::fixture_connection();
    let win = app
        .open_window(size(px(1024.), px(576.)), |w, cx| {
            cx.new(|cx| {
                let mut v = Player::new(w, cx);
                v.desktop = Some(Desktop::new());
                v.app().navigate(Page::Section(Section::Search), true);
                v.commands = Some(connection);
                v
            })
        })
        .unwrap();
    // The source is still opening. Neither button should queue a seek.
    press(&mut app, win, Back);
    press(&mut app, win, Forward);
    assert!(commands.try_recv().is_err());
    action(&mut app, win, |v, cx| {
        Arc::make_mut(&mut v.output.playback).loading = false;
        cx.notify();
    });
    for (direction, expected) in [(Back, -10_000), (Forward, 10_000), (Forward, 10_000)] {
        press(&mut app, win, direction);
        assert!(matches!(commands.try_recv(), Ok(Command::SeekBy(ms)) if ms == expected));
        assert!(commands.try_recv().is_err());
        app.run_until_parked();
        app.advance_clock(Duration::from_millis(800));
        action(&mut app, win, |v, _| {
            assert!(v.toast_layer(0., false).is_some());
        });
    }
    app.advance_clock(Duration::from_millis(600));
    action(&mut app, win, |v, cx| {
        assert!(v.toast_layer(0., false).is_none());
        assert!(v.commands.is_some());
        assert_eq!(v.app().back.len(), 1);
        v.pip_locked = true;
        cx.notify();
    });
    press(&mut app, win, Back);
    press(&mut app, win, Forward);
    assert!(commands.try_recv().is_err());
    action(&mut app, win, |v, cx| {
        v.pip_locked = false;
        v.output.error = Some("Playback error");
        cx.notify();
    });
    press(&mut app, win, Back);
    press(&mut app, win, Forward);
    assert!(commands.try_recv().is_err());
    action(&mut app, win, |v, _| {
        assert!(v.output.error.is_some() && v.toast_layer(0., false).is_none());
        assert_eq!(v.app().back.len(), 1);
    });
}
