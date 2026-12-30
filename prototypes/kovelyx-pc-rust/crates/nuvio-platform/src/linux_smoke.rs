//! Run on a private session bus and display, never a user's desktop:
//! dbus-run-session -- xvfb-run -a cargo test -p nuvio-platform linux_desktop_smoke -- --ignored

use crate::*;
use gtk::{
    gio,
    glib::{self, Variant},
    prelude::*,
};
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::time::{Duration, Instant};

fn pump_until(mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !ready() {
        assert!(Instant::now() < deadline, "timed out waiting for GTK/session bus");
        glib::MainContext::default().iteration(false);
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
#[ignore = "requires Xvfb and a private dbus-run-session"]
fn linux_desktop_smoke() {
    gtk::init().unwrap();
    window_lifecycle();
    let bus = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE).unwrap();
    media_keys(&bus);
    screensaver(&bus, "org.freedesktop.ScreenSaver", "UnInhibit", "ss");
    screensaver(&bus, "org.gnome.SessionManager", "Uninhibit", "susu");
}

fn window_lifecycle() {
    let main = gtk::Window::new(gtk::WindowType::Toplevel);
    let id = register_linux_window(&main);
    assert!(id > 0);
    assert_eq!(register_linux_window(&main), id);
    let style = main.style_context();
    let theme_foreground = style.color(gtk::StateFlags::NORMAL);
    apply_window_chrome(id, &NUVIO_WINDOW_CHROME).unwrap();
    assert_eq!(
        style.color(gtk::StateFlags::NORMAL),
        theme_foreground,
        "the implicit GTK titlebar must inherit its own theme's text color"
    );
    main.set_default_size(720, 480);
    main.show();
    pump_until(|| main.is_mapped());
    assert!(set_borderless_fullscreen(id, true).unwrap());
    std::thread::spawn(move || {
        assert!(linux_window(id).is_none());
        assert!(is_borderless_fullscreen(id));
    })
    .join()
    .unwrap();
    assert!(!toggle_borderless_fullscreen(id).unwrap());
    // RLX-04: after the settle check the tracked state is the real GDK state, whether or not
    // this display runs a window manager that honours fullscreen requests (bare Xvfb has none).
    let reported = Rc::new(Cell::new(None));
    let seen = reported.clone();
    connect_fullscreen_changed(id, move |fullscreen| seen.set(Some(fullscreen))).unwrap();
    assert!(set_borderless_fullscreen(id, true).unwrap());
    let settled = Instant::now() + Duration::from_millis(800);
    pump_until(|| Instant::now() >= settled);
    let real = main
        .window()
        .is_some_and(|w| w.state().contains(gtk::gdk::WindowState::FULLSCREEN));
    assert_eq!(is_borderless_fullscreen(id), real);
    if !real {
        assert_eq!(reported.get(), Some(false), "a refused request must be reported");
    }
    set_borderless_fullscreen(id, false).unwrap();

    let media = gtk::Label::new(Some("Retain this child on WM close"));
    main.add(&media);
    let resized = Arc::new(AtomicBool::new(false));
    let closed = Arc::new(AtomicBool::new(false));
    let (a, b) = (resized.clone(), closed.clone());
    let pip = pip::PipWindow::create(
        id,
        "PiP",
        16. / 9.,
        Arc::new(move || a.store(true, Ordering::SeqCst)),
        Arc::new(|| {}),
        Arc::new(|| {}),
        Arc::new(|| {}),
        Arc::new(move || b.store(true, Ordering::SeqCst)),
    )
    .unwrap();
    let child_id = pip.hwnd();
    assert!(child_id > id);
    // RLX-02: Xvfb is an X11 display, where PIP-09 keeps the library fullscreen behind the PiP.
    assert!(pip::stays_above_fullscreen_owner(id));
    let child = linux_window(child_id).unwrap();
    main.remove(&media);
    child.add(&media);
    media.show();
    pump_until(|| resized.load(Ordering::SeqCst) && child.is_mapped());
    pip.set_title("PiP after resize");
    pip.set_aspect_ratio(4. / 3.);
    assert_eq!(child.title().as_deref(), Some("PiP after resize"));
    // Even a compositor that declines a resize must not leave the HUD hidden.
    let ended = Rc::new(Cell::new(false));
    let mark = ended.clone();
    on_window_resize_end(child_id, move || mark.set(true));
    pump_until(|| ended.get());
    child.close();
    pump_until(|| closed.load(Ordering::SeqCst));
    assert!(linux_window(child_id).is_some());
    child.remove(&media);
    main.add(&media);
    // Session teardown can drop the handle from a worker thread.
    std::thread::spawn(move || drop(pip)).join().unwrap();
    pump_until(|| linux_window(child_id).is_none());
    assert!(main.child().is_some());
    let owned = pip::PipWindow::create(
        id,
        "PiP",
        16. / 9.,
        Arc::new(|| {}),
        Arc::new(|| {}),
        Arc::new(|| {}),
        Arc::new(|| {}),
        Arc::new(|| {}),
    )
    .unwrap();
    let owned_id = owned.hwnd();
    main.close();
    pump_until(|| linux_window(id).is_none() && linux_window(owned_id).is_none());
    assert_eq!(owned.hwnd(), 0);
}

fn media_keys(bus: &gio::DBusConnection) {
    const PATH: &str = "/org/mpris/MediaPlayer2";
    const PLAYER: &str = "org.mpris.MediaPlayer2.Player";
    const PROPS: &str = "org.freedesktop.DBus.Properties";
    let name = format!("org.mpris.MediaPlayer2.nuvio_rs.instance{}", std::process::id());
    let owned = || {
        bus.call_sync(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "NameHasOwner",
            Some(&(&name,).to_variant()),
            None,
            gio::DBusCallFlags::NONE,
            1000,
            gio::Cancellable::NONE,
        )
        .unwrap()
        .get::<(bool,)>()
        .unwrap()
        .0
    };
    let (tx, rx) = mpsc::channel();
    let player = mpris::Player::start(move |command| {
        let _ = tx.send(command);
    });
    player.set_metadata("A film", "2026", "");
    pump_until(owned);
    let call = |interface: &str, method: &str, args: Option<&Variant>| {
        glib::MainContext::default().block_on(bus.call_future(
            Some(&name),
            PATH,
            interface,
            method,
            args,
            None,
            gio::DBusCallFlags::NONE,
            2000,
        ))
    };
    let reply = call(PROPS, "GetAll", Some(&(PLAYER,).to_variant())).unwrap();
    let (properties,) = reply.get::<(BTreeMap<String, Variant>,)>().unwrap();
    assert_eq!(properties["PlaybackStatus"].str(), Some("Paused"));
    let metadata = properties["Metadata"].get::<BTreeMap<String, Variant>>().unwrap();
    assert_eq!(metadata["xesam:title"].str(), Some("A film"));
    let changed = Rc::new(Cell::new(false));
    let signal = changed.clone();
    let _subscription = bus.subscribe_to_signal(
        None,
        Some(PROPS),
        Some("PropertiesChanged"),
        Some(PATH),
        Some(PLAYER),
        gio::DBusSignalFlags::NONE,
        move |event| {
            if let Some((_, values, _)) = event
                .parameters
                .get::<(String, BTreeMap<String, Variant>, Vec<String>)>()
            {
                signal.set(values.get("PlaybackStatus").and_then(Variant::str) == Some("Playing"));
            }
        },
    );
    call(PLAYER, "PlayPause", None).unwrap();
    assert_eq!(rx.try_recv().unwrap(), mpris::Command::PlayPause);
    player.set_playing(true);
    pump_until(|| changed.get());
    assert!(call(PLAYER, "OpenUri", Some(&("file:///no",).to_variant())).is_err());
    assert!(rx.try_recv().is_err());
    drop(player);
    pump_until(|| !owned());
}

fn screensaver(bus: &gio::DBusConnection, name: &str, release: &str, signature: &str) {
    let args: String = signature
        .chars()
        .map(|kind| format!(r#"<arg type="{kind}" direction="in"/>"#))
        .collect();
    let xml = format!(
        r#"<node><interface name="{name}">
        <method name="Inhibit">{args}<arg type="u" direction="out"/></method>
        <method name="{release}"><arg type="u" direction="in"/></method>
        </interface></node>"#
    );
    let node = gio::DBusNodeInfo::for_xml(&xml).unwrap();
    let requests = Rc::new(RefCell::new(Vec::new()));
    let record = requests.clone();
    let path = format!("/{}", name.replace('.', "/"));
    let id = bus
        .register_object(&path, &node.interfaces()[0])
        .method_call(move |_, _, _, _, method, args, reply| {
            record.borrow_mut().push((method.to_owned(), args));
            if method == "Inhibit" {
                reply.return_value(Some(&(72_u32,).to_variant()));
            } else {
                reply.return_value(None);
            }
        })
        .build()
        .unwrap();
    let acquired = Rc::new(Cell::new(false));
    let signal = acquired.clone();
    let owner = gio::bus_own_name_on_connection(
        bus,
        name,
        gio::BusNameOwnerFlags::DO_NOT_QUEUE,
        move |_, _| signal.set(true),
        |_, _| {},
    );
    pump_until(|| acquired.get());
    assert!(set_display_sleep_inhibited(true));
    assert!(set_display_sleep_inhibited(true));
    pump_until(|| crate::sleep::LINUX_GRANTED.load(Ordering::Acquire));
    assert!(set_display_sleep_inhibited(false));
    pump_until(|| requests.borrow().len() == 2);
    let calls = requests.borrow();
    assert_eq!(calls[0].0, "Inhibit");
    assert_eq!(calls[1].0, release);
    assert_eq!(calls[1].1.get::<(u32,)>(), Some((72,)));
    gio::bus_unown_name(owner);
    bus.unregister_object(id).unwrap();
}
