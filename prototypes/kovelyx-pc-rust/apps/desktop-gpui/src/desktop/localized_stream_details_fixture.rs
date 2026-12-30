use super::*;
use gpui::{
    Bounds, HeadlessAppContext, MouseButton, MouseDownEvent, MouseUpEvent, Pixels, PlatformInput,
    WindowHandle, px, size,
};
use std::{cell::RefCell, collections::BTreeMap};

thread_local! {
    static LABELS: RefCell<BTreeMap<String, Bounds<Pixels>>> = const { RefCell::new(BTreeMap::new()) };
}
pub(super) fn record(text: &str, bounds: Bounds<Pixels>) {
    LABELS.with_borrow_mut(|labels| labels.insert(text.to_owned(), bounds));
}
fn press(app: &mut HeadlessAppContext, win: WindowHandle<Player>, label: &str) {
    LABELS.with_borrow_mut(BTreeMap::clear);
    app.update_window(win.into(), |_, w, cx| {
        w.draw(cx).clear(cx);
        let at = LABELS.with_borrow(|labels| labels[label].center());
        w.simulate_mouse_move(at, cx);
        w.draw(cx).clear(cx);
        w.dispatch_event(
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position: at,
                modifiers: Default::default(),
                click_count: 1,
                first_mouse: false,
            }),
            cx,
        );
        w.dispatch_event(
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position: at,
                modifiers: Default::default(),
                click_count: 1,
            }),
            cx,
        );
    })
    .unwrap();
}
#[test]
#[ignore = "native Dutch navigation; run tools/verify-desktop.sh"]
fn real_desktop_dutch_details_menu_and_streams_provider_filter() {
    let dir = tempfile::tempdir().unwrap();
    let locale = crate::locale::Locale::load(dir.path().join("locale"), "en".into())
        .save("nl")
        .unwrap();
    let mut app = HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        Arc::new(crate::assets::Assets),
        gpui_platform::current_headless_renderer,
    );
    app.update(|cx| {
        crate::assets::load_fonts(cx);
        cx.set_global(locale);
        assert_eq!(
            crate::locale::tr(cx, "action_exit_fullscreen", "fallback"),
            "Exit fullscreen"
        );
    });
    let meta = Arc::new(MetaDetails {
        id: "tt1234567".into(),
        kind: "movie".into(),
        name: "Provider title".into(),
        ..Default::default()
    });
    let title = meta.clone();
    // The provider filter belongs to a profile.
    let host = Host::configured(&dir.path().join("profile"), "", "").unwrap();
    let data = rt().block_on(host.select(1, "")).unwrap();
    let win = app
        .open_window(size(px(1100.), px(860.)), move |w, cx| {
            cx.new(|cx| {
                let mut v = Player::new(w, cx);
                v.desktop = Some(Desktop::new());
                v.app().data = Some(data);
                v.app().navigate(Page::Details(title), false);
                v
            })
        })
        .unwrap();
    app.simulate_window_scale_factor_change(win.into(), 1.);
    press(&mut app, win, "Meer acties");
    app.update_window(win.into(), |root, _, cx| {
        root.downcast::<Player>().ok().unwrap().update(cx, |v, cx| {
            assert!(v.app().details_menu);
            v.app().navigate(
                Page::Streams {
                    meta,
                    video: "tt1234567".into(),
                    rows: ["English Fixture Provider", "Nederlandse Fixture Provider"]
                        .into_iter()
                        .map(|name| StreamItem {
                            addon_name: name.into(),
                            name: Some("Catalog result title".into()),
                            ..Default::default()
                        })
                        .map(Arc::new)
                        .collect(),
                },
                false,
            );
            cx.notify();
        });
    })
    .unwrap();
    press(&mut app, win, "English Fixture Provider");
    app.update_window(win.into(), |root, w, cx| {
        w.draw(cx).clear(cx);
        let view = root.downcast::<Player>().ok().unwrap();
        assert_eq!(
            view.read(cx).desktop.as_ref().unwrap().stream_filter.as_deref(),
            Some("English Fixture Provider")
        );
        assert!(LABELS.with_borrow(|l| l.contains_key("Streams vernieuwen")));
    })
    .unwrap();
}
