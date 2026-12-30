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
fn real_desktop_season_chip_mark_previous_and_toggle_current() {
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
                "Season action did not settle"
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
    let shot = |app: &mut HeadlessAppContext, state: &str| {
        draw(app, win);
        app.capture_screenshot(win.into())
            .unwrap()
            .save(scratch.join(format!("native-episode-watched-{state}.png")))
            .unwrap();
    };
    let has = |id: &str| BOUNDS.with_borrow(|seen| seen.contains_key(id));
    let key = |app: &mut HeadlessAppContext, k: &'static str| {
        app.update_window(win.into(), |_, w, cx| {
            w.draw(cx).clear(cx);
            let stroke = gpui::Keystroke::parse(k).unwrap();
            w.dispatch_keystroke(stroke.clone(), cx);
            w.dispatch_event(PlatformInput::KeyUp(gpui::KeyUpEvent { keystroke: stroke }), cx);
            w.draw(cx).clear(cx);
        })
        .unwrap();
        app.run_until_parked();
    };
    click(&mut app, win, "season-chip:1", MouseButton::Right);
    wait(&mut app, win, |a| {
        a.series_ui.season_menu.as_ref().map(|m| m.season) == Some(1)
    });
    shot(&mut app, "season-first-season");
    assert!(has("season-watched") && !has("season-previous-watched"));
    key(&mut app, "escape");
    assert!(act(&mut app, win, |v, _| v.app().series_ui.season_menu.is_none()));
    assert!(data.details_state(&meta).unwrap().watched_episodes.is_empty());
    assert!(
        app.update_window(win.into(), |root, w, cx| {
            root.downcast::<Player>().ok().unwrap().update(cx, |v, _| {
                v.app().spatial.selected(w).as_deref() == Some("season:1")
            })
        })
        .unwrap(),
        "Escape restores focus to the actual invoking season chip"
    );

    key(&mut app, "shift-enter");
    wait(&mut app, win, |a| {
        a.series_ui.season_menu.as_ref().map(|m| m.season) == Some(1)
    });
    key(&mut app, "escape");
    assert!(act(&mut app, win, |v, _| v.app().series_ui.season_menu.is_none()));

    // Context-clicking an inactive chip must not change the episode rail.
    click(&mut app, win, "season-chip:2", MouseButton::Right);
    wait(&mut app, win, |a| {
        a.series_ui.season_menu.as_ref().map(|m| m.season) == Some(2)
    });
    assert_eq!(act(&mut app, win, |v, _| v.app().season), Some(1));
    shot(&mut app, "season-two");
    assert!(has("season-watched") && has("season-previous-watched"));
    key(&mut app, "tab");
    assert!(
        app.update_window(win.into(), |root, w, cx| {
            root.downcast::<Player>().ok().unwrap().update(cx, |v, _| {
                v.app()
                    .series_ui
                    .season_menu
                    .as_ref()
                    .unwrap()
                    .previous
                    .is_focused(w)
            })
        })
        .unwrap(),
        "Tab stays inside the watched sheet"
    );
    click(&mut app, win, "season-previous-watched", MouseButton::Left);
    wait(&mut app, win, |a| {
        !a.loading && a.details.watched_episodes.len() == 2
    });
    let seen = data.details_state(&meta).unwrap().watched_episodes;
    assert!(seen.contains("tt1234567:1:1") && seen.contains("tt1234567:1:2"));
    assert!(!seen.contains("tt1234567:1:3") && !seen.contains("tt1234567:2:1"));
    assert!(sibling.details_state(&meta).unwrap().watched_episodes.is_empty());

    click(&mut app, win, "season-chip:2", MouseButton::Right);
    shot(&mut app, "season-previous-seasons-marked");
    assert!(has("season-watched") && !has("season-previous-watched"));
    click(&mut app, win, "season-watched", MouseButton::Left);
    wait(&mut app, win, |a| {
        !a.loading && a.details.watched_episodes.len() == 3
    });
    click(&mut app, win, "season-chip:2", MouseButton::Right);
    click(&mut app, win, "season-watched", MouseButton::Left);
    wait(&mut app, win, |a| {
        !a.loading && a.details.watched_episodes == seen
    });
    assert_eq!(data.details_state(&meta).unwrap().watched_episodes, seen);
    assert!(sibling.details_state(&meta).unwrap().watched_episodes.is_empty());
}
