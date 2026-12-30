//! One native GTK toplevel. The player's GTK overlay is moved into/out of it by
//! the shell; closing via the WM must not destroy that overlay before reparenting.

use super::*;
use crate::{
    NUVIO_WINDOW_CHROME, apply_window_chrome, install_size_move_hook, linux_window, register_linux_window,
};
use gtk::{gdk, glib, prelude::*};
use std::cell::Cell;
use std::sync::atomic::{AtomicIsize, Ordering};

pub struct PipWindow {
    token: Arc<AtomicIsize>,
}

impl PipWindow {
    /// Same callbacks as the Windows host. The window manager runs interactive moves and
    /// resizes on Linux, so there is no start/end of a modal size loop to report (like macOS);
    /// `on_resize` follows every allocation change instead.
    #[allow(clippy::too_many_arguments)]
    pub fn create(
        owner_hwnd: RawWindow,
        title: &str,
        aspect_ratio: f32,
        on_resize: Arc<dyn Fn() + Send + Sync>,
        on_focus: Arc<dyn Fn() + Send + Sync>,
        _on_resize_started: Arc<dyn Fn() + Send + Sync>,
        _on_resize_ended: Arc<dyn Fn() + Send + Sync>,
        on_close: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Self, PlatformError> {
        let owner = linux_window(owner_hwnd).ok_or(PlatformError::InvalidWindow)?;
        let window = gtk::Window::new(gtk::WindowType::Toplevel);
        let id = register_linux_window(&window);
        let token = Arc::new(AtomicIsize::new(id));
        window.set_role("nuvio-picture-in-picture");
        window.set_title(&title.replace('\0', ""));
        window.set_icon(owner.icon().as_ref());
        window.set_decorated(false);
        window.set_resizable(true);
        window.set_keep_above(true);
        window.set_skip_taskbar_hint(true);
        let _ = apply_window_chrome(id, &NUVIO_WINDOW_CHROME);
        let ratio = valid_ratio(aspect_ratio);
        set_geometry(&window, ratio);
        let (_, _, mut width, mut height) = pip_bounds_for_aspect_ratio(0, 0, PIP_DEFAULT_WIDTH, ratio);
        if let Some(area) = workarea(&owner) {
            (width, height) = fit_size(width, ratio, &area);
            // Wayland compositors may ignore position, aspect and keep-above
            // hints. The player independently fits video to the allocation.
            let (x, y) = anchor(
                &area,
                width,
                height,
                area.x() + area.width(),
                area.y() + area.height(),
            );
            window.move_(x, y);
        }
        window.set_default_size(width, height);

        let closing = token.clone();
        window.connect_delete_event(move |_, _| {
            if closing.load(Ordering::Acquire) == 0 {
                glib::Propagation::Proceed
            } else {
                on_close();
                glib::Propagation::Stop
            }
        });
        // Do not make PiP transient: window managers minimise or hide a transient child with
        // its parent, and minimizing the library should not hide the video (upstream's PiP has
        // no owner). Where keep-above cannot beat a fullscreen library (native Wayland), the
        // shell takes the library out of fullscreen instead (RLX-02, `PipFullscreen`). Still
        // tie the child's lifetime to its original owner.
        let child = token.clone();
        let owner_hook = Cell::new(Some(owner.connect_destroy(move |_| close(&child))));
        let destroyed = token.clone();
        window.connect_destroy(move |_| {
            destroyed.store(0, Ordering::Release);
            if let (Some(owner), Some(hook)) = (linux_window(owner_hwnd), owner_hook.take()) {
                owner.disconnect(hook);
            }
        });
        // The PiP window outlives an in-player reopen: focusing it focuses the current player.
        window.connect_focus_in_event(move |_, _| {
            on_focus();
            glib::Propagation::Proceed
        });
        install_size_move_hook(id, move |_| on_resize())?;
        window.show();
        Ok(Self { token })
    }

    pub fn hwnd(&self) -> RawWindow {
        self.token.load(Ordering::Acquire)
    }

    pub fn set_aspect_ratio(&self, ratio: f32) {
        let ratio = valid_ratio(ratio);
        on_window(self.hwnd(), move |window| {
            let (x, y) = window.position();
            let (width, _) = window.size();
            let (mut x, mut y, mut w, mut h) = pip_bounds_for_aspect_ratio(x, y, width, ratio);
            if let Some(area) = workarea(&window) {
                let right = x + w;
                (w, h) = fit_size(w, ratio, &area);
                (x, y) = anchor(&area, w, h, right, y + h);
            }
            set_geometry(&window, ratio);
            window.move_(x, y);
            window.resize(w, h);
        });
    }

    pub fn set_title(&self, title: &str) {
        let title = title.replace('\0', "");
        on_window(self.hwnd(), move |window| window.set_title(&title));
    }

    pub fn close(&self) {
        close(&self.token);
    }
}

impl Drop for PipWindow {
    fn drop(&mut self) {
        self.close();
    }
}

/// RLX-02: GDK's Wayland backend has no keep-above request, so the PiP cannot stay above a
/// fullscreen library there. Decided from the owner's `GdkDisplay` type, not from environment
/// variables (an XWayland session reports the X11 display).
pub(super) fn is_native_wayland(owner_hwnd: RawWindow) -> bool {
    linux_window(owner_hwnd).is_some_and(|owner| is_wayland_display_type(owner.display().type_().name()))
}

fn on_window(token: RawWindow, action: impl FnOnce(gtk::Window) + Send + 'static) {
    if token == 0 {
        return;
    }
    let run = move || {
        if let Some(window) = linux_window(token) {
            action(window);
        }
    };
    if gtk::is_initialized_main_thread() {
        run();
    } else {
        glib::idle_add_once(run);
    }
}

fn close(token: &AtomicIsize) {
    on_window(token.swap(0, Ordering::AcqRel), |window| window.close());
}

fn valid_ratio(ratio: f32) -> f32 {
    if (0.05..=20.0).contains(&ratio) {
        ratio
    } else {
        PIP_DEFAULT_ASPECT_RATIO
    }
}

fn workarea(window: &gtk::Window) -> Option<gdk::Rectangle> {
    let display = window.display();
    window
        .window()
        .and_then(|w| display.monitor_at_window(&w))
        .or_else(|| display.primary_monitor())
        .map(|monitor| monitor.workarea())
}

fn fit_size(width: i32, ratio: f32, area: &gdk::Rectangle) -> (i32, i32) {
    let max_height = (area.height() - 2 * PIP_MARGIN_PX).max(1);
    let limited = width
        .min(area.width() - 2 * PIP_MARGIN_PX)
        .min((max_height as f32 * ratio) as i32);
    let (_, _, w, h) = pip_bounds_for_aspect_ratio(0, 0, limited, ratio);
    (w, h)
}

fn anchor(area: &gdk::Rectangle, width: i32, height: i32, right: i32, bottom: i32) -> (i32, i32) {
    let x = right.min(area.x() + area.width() - PIP_MARGIN_PX) - width;
    let y = bottom.min(area.y() + area.height() - PIP_MARGIN_PX) - height;
    (x.max(area.x()), y.max(area.y()))
}

fn set_geometry(window: &gtk::Window, ratio: f32) {
    let (_, _, w, h) = pip_bounds_for_aspect_ratio(0, 0, PIP_MIN_WIDTH, ratio);
    let geometry = gdk::Geometry::new(
        w,
        h,
        0,
        0,
        0,
        0,
        1,
        1,
        ratio.into(),
        ratio.into(),
        gdk::Gravity::NorthWest,
    );
    window.set_geometry_hints(
        gtk::Widget::NONE,
        Some(&geometry),
        gdk::WindowHints::ASPECT | gdk::WindowHints::MIN_SIZE,
    );
}
