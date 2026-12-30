use super::*;
use gpui::{
    Bounds, HeadlessAppContext, MouseButton, MouseDownEvent, MouseUpEvent, Pixels, PlatformInput,
    WindowHandle, size,
};
use std::cell::RefCell;

thread_local! {
    static BOUNDS: RefCell<std::collections::BTreeMap<String, Bounds<Pixels>>> = const { RefCell::new(std::collections::BTreeMap::new()) };
}
pub(super) fn marker(id: String) -> gpui::Canvas<()> {
    gpui::canvas(
        |_, _, _| (),
        move |bounds, _, _, _| {
            BOUNDS.with_borrow_mut(|seen| {
                seen.insert(id.clone(), bounds);
            })
        },
    )
    .absolute()
    .inset_0()
}

#[test]
#[ignore = "run tools/verify-desktop.sh with native fonts and isolated storage"]
fn real_desktop_episode_group_watched_keeps_future_and_sibling_untouched() {
    fn act<R>(
        app: &mut HeadlessAppContext,
        win: WindowHandle<Player>,
        f: impl FnOnce(&mut Player, &mut Context<Player>) -> R,
    ) -> R {
        app.update_window(win.into(), |v, _, cx| {
            v.downcast::<Player>().ok().unwrap().update(cx, f)
        })
        .unwrap()
    }
    fn wait(app: &mut HeadlessAppContext, win: WindowHandle<Player>, wanted: impl Fn(&Desktop) -> bool) {
        let start = Instant::now();
        loop {
            app.run_until_parked();
            if act(app, win, |v, _| wanted(v.app())) {
                break;
            }
            assert!(
                start.elapsed() < Duration::from_secs(8),
                "Episode action did not settle"
            );
            std::thread::sleep(Duration::from_millis(8));
        }
    }
    fn draw(app: &mut HeadlessAppContext, win: WindowHandle<Player>) {
        BOUNDS.with_borrow_mut(|seen| seen.clear());
        app.update_window(win.into(), |_, w, cx| w.draw(cx).clear(cx))
            .unwrap();
    }
    fn click(app: &mut HeadlessAppContext, win: WindowHandle<Player>, id: &str, button: MouseButton) {
        draw(app, win);
        let at = BOUNDS.with_borrow(|seen| seen[id].center());
        app.update_window(win.into(), |_, w, cx| {
            assert!(
                at.y > px(0.) && at.y < w.viewport_size().height,
                "Control {id} outside viewport"
            );
            w.simulate_mouse_move(at, cx);
            w.draw(cx).clear(cx);
            w.dispatch_event(
                PlatformInput::MouseDown(MouseDownEvent {
                    button,
                    position: at,
                    modifiers: Default::default(),
                    click_count: 1,
                    first_mouse: false,
                }),
                cx,
            );
            w.dispatch_event(
                PlatformInput::MouseUp(MouseUpEvent {
                    button,
                    position: at,
                    modifiers: Default::default(),
                    click_count: 1,
                }),
                cx,
            );
        })
        .unwrap();
    }
    let scratch =
        std::path::PathBuf::from(std::env::var_os("NUVIO_APP_SMOKE_DIR").expect("Use verify-desktop.sh"));
    let db = Arc::new(nuvio_storage::Database::open_in_memory().unwrap());
    let sibling = crate::services::library::test_profile_data(db.clone(), 2).unwrap();
    let host = Host::Local(db);
    let meta = Arc::new(MetaDetails {
        kind: "series".into(),
        id: "tt1234567".into(),
        name: "Synthetic episode decisions".into(),
        videos: [
            (1, 1, "First", "2005-01-01"),
            (1, 2, "Second", "2005-01-02"),
            (1, 3, "Future", "2099-01-01"),
            (2, 1, "Another season", "2006-01-01"),
        ]
        .into_iter()
        .map(|(s, e, title, date)| MetaVideo {
            id: format!("tt1234567:{s}:{e}"),
            season: Some(s),
            episode: Some(e),
            available: true,
            title: title.into(),
            released: Some(date.into()),
            ..Default::default()
        })
        .collect(),
        ..Default::default()
    });
    let mut app = HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        Arc::new(crate::assets::Assets),
        gpui_platform::current_headless_renderer,
    );
    app.update(|cx| crate::assets::load_fonts(cx));
    let win = app
        .open_window(size(px(1150.), px(1000.)), move |w, cx| {
            cx.new(|cx| {
                let mut v = Player::new(w, cx);
                v.start_host(move || Ok(host), cx);
                v
            })
        })
        .unwrap();
    app.simulate_window_scale_factor_change(win.into(), 1.);
    wait(&mut app, win, |a| a.data.is_some() && !a.loading);
    let data = act(&mut app, win, |v, cx| {
        let a = v.app();
        let data = a.data.clone().unwrap();
        a.details = data.details_state(&meta).unwrap();
        a.season = Some(1);
        a.navigate(Page::Details(meta.clone()), true);
        cx.notify();
        data
    });
    let open = |app: &mut HeadlessAppContext, episode: &str| {
        click(app, win, &format!("episode-card:{episode}"), MouseButton::Right);
        wait(app, win, |a| {
            a.zoom
                .as_ref()
                .is_some_and(|menu| menu.lifts(&format!("episode:{episode}")))
        });
        app.advance_clock(Duration::from_millis(900));
    };
    let capture = |app: &mut HeadlessAppContext, state: &str| {
        draw(app, win);
        let frame = app.capture_screenshot(win.into()).unwrap();
        frame
            .save(scratch.join(format!("native-episode-watched-{state}.png")))
            .unwrap();
        if state == "default" {
            frame
                .save(scratch.join("episode-group-actions-native.png"))
                .unwrap();
        }
    };
    let escape = |app: &mut HeadlessAppContext| {
        app.update_window(win.into(), |_, w, cx| {
            w.dispatch_keystroke(gpui::Keystroke::parse("escape").unwrap(), cx)
        })
        .unwrap();
        app.advance_clock(Duration::from_millis(400));
        wait(app, win, |a| {
            matches!(a.page, Page::Details(_)) && a.zoom.is_none()
        });
    };
    // The picture goes back to its card before the action runs.
    let choose = |app: &mut HeadlessAppContext, icon: &str| {
        draw(app, win);
        let row = zoom_menu::test_row(icon).expect("an action with this icon");
        app.update_window(win.into(), |_, w, cx| {
            for down in [true, false] {
                let position = row.center();
                w.dispatch_event(
                    if down {
                        gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                            button: MouseButton::Left,
                            position,
                            modifiers: Default::default(),
                            click_count: 1,
                            first_mouse: false,
                        })
                    } else {
                        gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                            button: MouseButton::Left,
                            position,
                            modifiers: Default::default(),
                            click_count: 1,
                        })
                    },
                    cx,
                );
            }
        })
        .unwrap();
        app.advance_clock(Duration::from_millis(400));
    };
    let episode = "tt1234567:1:2";
    open(&mut app, "tt1234567:1:1");
    capture(&mut app, "first");
    escape(&mut app);
    assert!(data.details_state(&meta).unwrap().watched_episodes.is_empty());
    open(&mut app, episode);
    capture(&mut app, "default");
    choose(&mut app, "material:doneAll");
    wait(&mut app, win, |a| {
        !a.loading && a.details.watched_episodes.len() == 1
    });
    assert!(
        data.details_state(&meta)
            .unwrap()
            .watched_episodes
            .contains("tt1234567:1:1")
    );
    open(&mut app, episode);
    capture(&mut app, "previous-marked");
    choose(&mut app, "material:playlistAddCheckCircle");
    wait(&mut app, win, |a| {
        !a.loading && a.details.watched_episodes.len() == 2
    });
    let seen = data.details_state(&meta).unwrap().watched_episodes;
    assert!(!seen.contains("tt1234567:1:3") && !seen.contains("tt1234567:2:1"));
    assert!(sibling.details_state(&meta).unwrap().watched_episodes.is_empty());
    open(&mut app, episode);
    capture(&mut app, "all-marked");
    choose(&mut app, "material:playlistAddCheckCircle");
    wait(&mut app, win, |a| {
        !a.loading && a.details.watched_episodes.is_empty()
    });
    assert!(data.details_state(&meta).unwrap().watched_episodes.is_empty());
}
