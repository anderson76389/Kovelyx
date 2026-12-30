//! GTK owns the windows, including on Wayland where there may be no XID at all.
//! The player and controller threads see only non-reused tokens and plain state.

use crate::fullscreen_request::{FullscreenState, SETTLE_AFTER};
use crate::{PlatformError, RawWindow, SizeMoveEvent, WindowChromeColors};
use gtk::{gdk, gio, glib, prelude::*};
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

type FullscreenObserver = Rc<dyn Fn(bool)>;

thread_local! {
    static NEXT_TOKEN: Cell<RawWindow> = const { Cell::new(1) };
    static WINDOWS: RefCell<BTreeMap<RawWindow, glib::WeakRef<gtk::Window>>> =
        const { RefCell::new(BTreeMap::new()) };
    static FULLSCREEN_OBSERVERS: RefCell<BTreeMap<RawWindow, Vec<FullscreenObserver>>> =
        const { RefCell::new(BTreeMap::new()) };
}

struct State {
    fullscreen: FullscreenState,
    active: bool,
}

static STATES: Mutex<BTreeMap<RawWindow, State>> = Mutex::new(BTreeMap::new());

fn states() -> MutexGuard<'static, BTreeMap<RawWindow, State>> {
    STATES.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Register a GTK toplevel on the GTK thread. A token expires when GTK destroys
/// the window, even if other code still holds a reference to the GObject.
pub fn register_linux_window(window: &gtk::Window) -> RawWindow {
    if !gtk::is_initialized_main_thread() {
        return 0;
    }
    if let Some(token) = WINDOWS.with_borrow(|windows| {
        windows
            .iter()
            .find_map(|(&token, weak)| (weak.upgrade().as_ref() == Some(window)).then_some(token))
    }) {
        return token;
    }
    let token = NEXT_TOKEN.get();
    let Some(next) = token.checked_add(1) else {
        return 0;
    };
    NEXT_TOKEN.set(next);
    let fullscreen = FullscreenState::new(gdk_fullscreen(window).unwrap_or(false));
    let active = window.is_active();
    WINDOWS.with_borrow_mut(|windows| windows.insert(token, window.downgrade()));
    states().insert(token, State { fullscreen, active });
    window.connect_is_active_notify(move |window| {
        let active = window.is_active();
        if let Some(state) = states().get_mut(&token) {
            state.active = active;
        }
    });
    window.connect_window_state_event(move |_, event| {
        if event.changed_mask().contains(gdk::WindowState::FULLSCREEN) {
            let fullscreen = event.new_window_state().contains(gdk::WindowState::FULLSCREEN);
            let changed = states()
                .get_mut(&token)
                .and_then(|state| state.fullscreen.report(fullscreen));
            if let Some(fullscreen) = changed {
                notify_fullscreen(token, fullscreen);
            }
        }
        glib::Propagation::Proceed
    });
    window.connect_destroy(move |_| {
        states().remove(&token);
        let _ = WINDOWS.try_with(|windows| windows.borrow_mut().remove(&token));
        let _ = FULLSCREEN_OBSERVERS.try_with(|observers| observers.borrow_mut().remove(&token));
    });
    token
}

/// The real fullscreen flag of the window's `GdkWindow` (`gdk_window_get_state`), `None` while
/// GTK has not created one.
fn gdk_fullscreen(window: &gtk::Window) -> Option<bool> {
    window
        .window()
        .map(|native| native.state().contains(gdk::WindowState::FULLSCREEN))
}

/// Called on the GTK thread whenever the window's fullscreen state, as
/// [`is_borderless_fullscreen`] reports it, changes without the shell asking: the window
/// manager left or entered fullscreen, or ignored a request (RLX-04).
pub fn connect_fullscreen_changed(
    token: RawWindow,
    callback: impl Fn(bool) + 'static,
) -> Result<(), PlatformError> {
    linux_window(token).ok_or(PlatformError::InvalidWindow)?;
    FULLSCREEN_OBSERVERS
        .with_borrow_mut(|observers| observers.entry(token).or_default().push(Rc::new(callback)));
    Ok(())
}

fn notify_fullscreen(token: RawWindow, fullscreen: bool) {
    // Clone first: an observer may read the state or register another observer.
    let observers =
        FULLSCREEN_OBSERVERS.with_borrow(|observers| observers.get(&token).cloned().unwrap_or_default());
    for observer in observers {
        observer(fullscreen);
    }
}

/// Resolve a live token on the GTK thread only. No raw pointer conversion.
pub fn linux_window(token: RawWindow) -> Option<gtk::Window> {
    if token <= 0 || !gtk::is_initialized_main_thread() {
        return None;
    }
    WINDOWS.with_borrow(|windows| windows.get(&token)?.upgrade())
}

/// Safe for the controller worker: don't intercept buttons for another app.
pub(crate) fn any_window_active() -> bool {
    states().values().any(|state| state.active)
}

/// The GDK-reported fullscreen state, or an unanswered request younger than 500 ms
/// ([`FullscreenState::effective`]).
pub fn is_borderless_fullscreen(token: RawWindow) -> bool {
    states()
        .get(&token)
        .is_some_and(|state| state.fullscreen.effective())
}

pub fn set_borderless_fullscreen(token: RawWindow, fullscreen: bool) -> Result<bool, PlatformError> {
    let window = linux_window(token).ok_or(PlatformError::InvalidWindow)?;
    // The shell shows the requested state at once. The window manager's window-state-event
    // confirms it; "not all window managers honor requests to fullscreen windows"
    // (`gtk_window_fullscreen`) and a refusal sends no event, so after `SETTLE_AFTER` the real
    // `GdkWindow` state wins and observers hear about the correction (RLX-04).
    let serial = states()
        .get_mut(&token)
        .ok_or(PlatformError::InvalidWindow)?
        .fullscreen
        .request(fullscreen);
    if fullscreen {
        window.fullscreen();
    } else {
        window.unfullscreen();
    }
    glib::timeout_add_local_once(SETTLE_AFTER, move || {
        let actual = linux_window(token).and_then(|window| gdk_fullscreen(&window));
        let changed = states()
            .get_mut(&token)
            .and_then(|state| state.fullscreen.settle(serial, actual));
        if let Some(fullscreen) = changed {
            notify_fullscreen(token, fullscreen);
        }
    });
    Ok(fullscreen)
}

/// TST-24: minimises the window (`gtk_window_iconify`; `xdg_toplevel.set_minimized` on native
/// Wayland) or brings it back (`gtk_window_deiconify` and `gtk_window_present`; native Wayland
/// has no unminimise request, the presentation asks for activation, which GNOME grants while
/// one of the app's windows has the focus).
pub fn set_minimized(token: RawWindow, minimized: bool) -> Result<(), PlatformError> {
    let window = linux_window(token).ok_or(PlatformError::InvalidWindow)?;
    if minimized {
        window.iconify();
    } else {
        window.deiconify();
        window.present();
    }
    Ok(())
}

pub fn toggle_borderless_fullscreen(token: RawWindow) -> Result<bool, PlatformError> {
    set_borderless_fullscreen(token, !is_borderless_fullscreen(token))
}

/// Request an interactive move from the PiP video surface's drag handler.
pub fn begin_window_drag(token: RawWindow) -> Result<(), PlatformError> {
    let window = linux_window(token).ok_or(PlatformError::InvalidWindow)?;
    let (x, y) = pointer_position(&window)?;
    window.begin_move_drag(1, x, y, gtk::current_event_time());
    Ok(())
}

/// Resize the undecorated PiP window using the hit tests from the shared HUD.
pub fn begin_window_resize(token: RawWindow, hit_test: u32) -> Result<(), PlatformError> {
    let window = linux_window(token).ok_or(PlatformError::InvalidWindow)?;
    let edge = resize_edge(hit_test).ok_or(PlatformError::Unsupported)?;
    let (x, y) = pointer_position(&window)?;
    window.begin_resize_drag(edge, 1, x, y, gtk::current_event_time());
    Ok(())
}

/// GTK3 has no portable end-of-resize signal. The compositor may grab the
/// pointer, so WebKit need not receive a matching pointer-up. Watch only
/// during a HUD-initiated resize. Always restore controls, including when a
/// compositor refuses the request, leaves stale button state or closes PiP.
pub fn on_window_resize_end(token: RawWindow, callback: impl FnOnce() + 'static) {
    let start = Instant::now();
    let mut last_change = start;
    let mut size = None;
    let mut done = Some(callback);
    glib::timeout_add_local(Duration::from_millis(60), move || {
        if let Some(window) = linux_window(token) {
            let current = window.size();
            if size.replace(current) != Some(current) {
                last_change = Instant::now();
            }
            let held = window
                .display()
                .default_seat()
                .and_then(|seat| seat.pointer())
                .zip(window.window())
                .is_some_and(|(device, native)| {
                    native
                        .device_position(&device)
                        .3
                        .contains(gdk::ModifierType::BUTTON1_MASK)
                });
            let settle = if held {
                Duration::from_secs(1)
            } else {
                Duration::from_millis(120)
            };
            if last_change.elapsed() < settle && start.elapsed() < Duration::from_secs(30) {
                return glib::ControlFlow::Continue;
            }
        }
        if let Some(done) = done.take() {
            done();
        }
        glib::ControlFlow::Break
    });
}

fn resize_edge(hit_test: u32) -> Option<gdk::WindowEdge> {
    use gdk::WindowEdge::*;
    Some(match hit_test {
        10 => West,
        11 => East,
        12 => North,
        13 => NorthWest,
        14 => NorthEast,
        15 => South,
        16 => SouthWest,
        17 => SouthEast,
        _ => return None,
    })
}

fn pointer_position(window: &gtk::Window) -> Result<(i32, i32), PlatformError> {
    let pointer = window
        .display()
        .default_seat()
        .and_then(|seat| seat.pointer())
        .ok_or(PlatformError::Unsupported)?;
    let (_, x, y) = pointer.position();
    Ok((x, y))
}

pub fn apply_window_chrome(token: RawWindow, colors: &WindowChromeColors) -> Result<(), PlatformError> {
    let window = linux_window(token).ok_or(PlatformError::InvalidWindow)?;
    // GTK's implicit client-side titlebar doesn't use this provider for its
    // background, but inherits the toplevel foreground. Leave that foreground
    // to the theme so its default titlebar text and background stay readable.
    // Server-side decorations belong to the window manager.
    let provider = gtk::CssProvider::new();
    let css = format!(
        "window, headerbar {{ background-color: #{:06x}; background-image: none; border-color: #{:06x}; }}\n\
         headerbar {{ color: #{:06x}; }}",
        colors.caption.to_rgb_u32(),
        colors.border.to_rgb_u32(),
        colors.text.to_rgb_u32()
    );
    provider
        .load_from_data(css.as_bytes())
        .map_err(|e| PlatformError::Os(e.to_string()))?;
    window
        .style_context()
        .add_provider(&provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
    if let Some(titlebar) = window.titlebar() {
        titlebar
            .style_context()
            .add_provider(&provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
    }
    Ok(())
}

/// The GTK style provider survives fullscreen transitions.
pub fn reapply_window_chrome(_token: RawWindow) {}

/// GTK notifies actual allocations, not Win32 enter/exit sizing loops. Ignore
/// spurious allocations with the same physical size, including after relayout.
pub fn install_size_move_hook(
    token: RawWindow,
    callback: impl Fn(SizeMoveEvent) + Send + Sync + 'static,
) -> Result<(), PlatformError> {
    let window = linux_window(token).ok_or(PlatformError::InvalidWindow)?;
    let previous = Cell::new((0, 0));
    window.connect_size_allocate(move |window, allocation| {
        let scale = window.scale_factor().max(1) as u32;
        let width = (allocation.width().max(0) as u32).saturating_mul(scale);
        let height = (allocation.height().max(0) as u32).saturating_mul(scale);
        if width > 0 && height > 0 && previous.replace((width, height)) != (width, height) {
            callback(SizeMoveEvent::Resized { width, height });
        }
    });
    Ok(())
}

pub(super) fn memory_bytes(meminfo: &str) -> Option<u64> {
    let mut fields = meminfo
        .lines()
        .find_map(|line| line.strip_prefix("MemTotal:"))?
        .split_whitespace();
    let kb = fields.next()?.parse::<u64>().ok()?;
    if fields.next()? != "kB" {
        return None;
    }
    kb.checked_mul(1024)
}

/// Open a dedicated connection, never GTK's shared session bus. Both address
/// discovery and authentication can block, so call only from an I/O worker.
pub(super) fn session_bus(cancel: &gio::Cancellable) -> Option<gio::DBusConnection> {
    let address = gio::dbus_address_get_for_bus_sync(gio::BusType::Session, Some(cancel)).ok()?;
    let bus = gio::DBusConnection::for_address_sync(
        &address,
        gio::DBusConnectionFlags::AUTHENTICATION_CLIENT | gio::DBusConnectionFlags::MESSAGE_BUS_CONNECTION,
        None,
        Some(cancel),
    )
    .ok()?;
    bus.set_exit_on_close(false);
    Some(bus)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_physical_not_free_memory_in_kibibytes() {
        assert_eq!(
            memory_bytes("MemFree: 1 kB\nMemTotal:   16384 kB\n"),
            Some(16 << 20)
        );
        assert_eq!(memory_bytes("MemAvailable: 8192 kB"), None);
        assert_eq!(memory_bytes("MemTotal: 1048576 B"), None);
        assert_eq!(memory_bytes("MemTotal: 18446744073709551615 kB"), None);
    }

    #[test]
    fn non_tokens_cannot_be_dereferenced() {
        assert!(linux_window(-1).is_none());
        assert!(linux_window(isize::MAX).is_none());
        assert!(!is_borderless_fullscreen(isize::MAX));
    }

    #[test]
    fn hud_hit_tests_map_to_native_edges_only() {
        use gdk::WindowEdge::*;
        assert_eq!(
            (10..=17).filter_map(resize_edge).collect::<Vec<_>>(),
            [
                West, East, North, NorthWest, NorthEast, South, SouthWest, SouthEast
            ]
        );
        assert_eq!(resize_edge(2), None);
        assert_eq!(resize_edge(18), None);
    }
}
