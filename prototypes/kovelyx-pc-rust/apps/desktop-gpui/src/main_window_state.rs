//! Machine-local presentation state for the no-argument app window only.
use crate::Player;
use gpui::{App, Bounds, Context, DisplayId, Pixels, Size, Window, WindowBounds, WindowId, point, px, size};
use nuvio_core::{
    desktop_window::{DEFAULT_WINDOW_HEIGHT_DP, DEFAULT_WINDOW_WIDTH_DP, WindowGeometry, WindowModeState},
    paths::HostOs,
};
use std::{
    cell::Cell,
    collections::HashMap,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, Weak},
    time::Duration,
};

const WIDTH_MIN: f64 = 420.0;
const HEIGHT_MIN: f64 = 260.0;
const FILE_LIMIT: u64 = 4096;
const DEBOUNCE: Duration = Duration::from_millis(400);

fn usable(g: WindowGeometry, min_w: f64, min_h: f64) -> bool {
    [g.x, g.y, g.width, g.height].into_iter().all(f64::is_finite)
        && g.x.abs() <= 1_000_000.0
        && g.y.abs() <= 1_000_000.0
        && (min_w..=32_768.0).contains(&g.width)
        && (min_h..=32_768.0).contains(&g.height)
}

fn geometry(bounds: Bounds<Pixels>) -> WindowGeometry {
    WindowGeometry {
        x: f32::from(bounds.origin.x).into(),
        y: f32::from(bounds.origin.y).into(),
        width: f32::from(bounds.size.width).into(),
        height: f32::from(bounds.size.height).into(),
    }
}

fn placement(
    state: &WindowModeState,
    os: HostOs,
    monitors: &[WindowGeometry],
) -> (WindowGeometry, Option<usize>, bool, (f64, f64)) {
    let candidate = state.geometry.filter(|g| usable(*g, WIDTH_MIN, HEIGHT_MIN));
    let valid = || monitors.iter().enumerate().filter(|(_, g)| usable(**g, 1.0, 1.0));
    let floating = candidate.and_then(|g| valid().find(|(_, m)| g.is_on_screen(&[**m])));
    let screen = floating.or_else(|| valid().next());
    let defaults = WindowGeometry {
        x: 0.0,
        y: 0.0,
        width: DEFAULT_WINDOW_WIDTH_DP,
        height: DEFAULT_WINDOW_HEIGHT_DP,
    };
    let Some((index, monitor)) = screen else {
        return (defaults, None, false, (WIDTH_MIN, HEIGHT_MIN));
    };
    let desired = if floating.is_some() {
        candidate.unwrap_or(defaults)
    } else {
        defaults
    };
    let width = desired.width.min(monitor.width);
    let height = desired.height.min(monitor.height);
    let centered = (
        monitor.x + (monitor.width - width) / 2.0,
        monitor.y + (monitor.height - height) / 2.0,
    );
    let (x, y) = if floating.is_some() {
        (
            desired.x.clamp(monitor.x, monitor.x + monitor.width - width),
            desired.y.clamp(monitor.y, monitor.y + monitor.height - height),
        )
    } else {
        centered
    };
    let maximized = os != HostOs::MacOs && (state.was_maximized != Some(false) || floating.is_none());
    (
        WindowGeometry { x, y, width, height },
        Some(index),
        maximized,
        (WIDTH_MIN.min(monitor.width), HEIGHT_MIN.min(monitor.height)),
    )
}

fn px64(value: f64) -> Pixels {
    px(value as f32)
}

fn load(path: &Path) -> WindowModeState {
    let result: Option<WindowModeState> = (|| {
        let metadata = path.symlink_metadata().ok()?;
        if !metadata.file_type().is_file() || metadata.len() > FILE_LIMIT {
            return None;
        }
        let mut bytes = Vec::new();
        std::fs::File::open(path)
            .ok()?
            .take(FILE_LIMIT + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        if bytes.len() as u64 > FILE_LIMIT {
            return None;
        }
        serde_json::from_slice(&bytes).ok()
    })();
    let mut state = result.unwrap_or_default();
    state.geometry = state.geometry.filter(|g| usable(*g, WIDTH_MIN, HEIGHT_MIN));
    // GPUI playback fullscreen uses the main native window. Never reopen an
    // app or a movie in fullscreen as a side effect of this device preference.
    state.was_fullscreen = None;
    state
}

#[derive(Default)]
struct Stores {
    by_path: HashMap<PathBuf, Weak<WindowStore>>,
    windows: HashMap<WindowId, Arc<WindowStore>>,
}
impl gpui::Global for Stores {}

fn install_app_observers(cx: &mut App) {
    if cx.has_global::<Stores>() {
        return;
    }
    cx.set_global(Stores::default());
    // Direct removal bypasses the platform veto. After last close on macOS
    // the same App may continue running, so flush without depending on quit.
    cx.on_window_closed(|cx, id| {
        let Some(store) = cx.global_mut::<Stores>().windows.remove(&id) else {
            return;
        };
        store.release_window(id);
        if store.dirty() {
            cx.background_executor()
                .spawn(async move {
                    store.flush();
                })
                .detach();
        }
    })
    .detach();
    // An entity-scoped quit hook would weakly look up Player after its last
    // root may already be gone. The registry tracks existing writers and
    // pending post-removal tasks without extending a window's lifetime.
    cx.on_app_quit(|cx| {
        let registry = cx.global_mut::<Stores>();
        let stores: Vec<_> = registry.by_path.values().filter_map(Weak::upgrade).collect();
        registry.windows.clear(); // App::shutdown clears windows without close events
        cx.background_executor().spawn(async move {
            for store in stores {
                store.flush();
            }
        })
    })
    .detach();
}

#[derive(Default)]
struct Memory {
    owner: Option<WindowId>,
    current: WindowModeState,
    persisted: WindowModeState,
}

pub(super) struct WindowStore {
    path: PathBuf,
    memory: Mutex<Memory>,
    writer: Mutex<()>,
}

impl WindowStore {
    pub(super) fn for_app(path: PathBuf, cx: &mut App) -> Arc<Self> {
        install_app_observers(cx);
        let stores = cx.global_mut::<Stores>();
        stores.by_path.retain(|_, store| store.strong_count() > 0);
        if let Some(store) = stores.by_path.get(&path).and_then(Weak::upgrade) {
            return store;
        }
        let store = Self::open(path.clone());
        stores.by_path.insert(path, Arc::downgrade(&store));
        store
    }

    fn release_window(&self, id: WindowId) {
        let mut memory = self.memory.lock().unwrap_or_else(|e| e.into_inner());
        if memory.owner == Some(id) {
            memory.owner = None;
        }
    }

    fn open(path: PathBuf) -> Arc<Self> {
        let current = load(&path);
        Arc::new(Self {
            path,
            writer: Mutex::new(()),
            memory: Mutex::new(Memory {
                owner: None,
                persisted: current.clone(),
                current,
            }),
        })
    }

    pub(super) fn options(&self, cx: &App) -> (WindowBounds, Option<DisplayId>, Size<Pixels>) {
        let primary = cx.primary_display().map(|display| display.id());
        let mut displays = cx.displays();
        displays.sort_by_key(|display| Some(display.id()) != primary);
        let monitors = displays
            .iter()
            .map(|display| geometry(display.visible_bounds()))
            .collect::<Vec<_>>();
        let memory = self.memory.lock().unwrap_or_else(|e| e.into_inner());
        let (g, monitor, maximized, (min_w, min_h)) =
            placement(&memory.current, HostOs::current(), &monitors);
        let bounds = Bounds::new(point(px64(g.x), px64(g.y)), size(px64(g.width), px64(g.height)));
        (
            if maximized {
                WindowBounds::Maximized(bounds)
            } else {
                WindowBounds::Windowed(bounds)
            },
            monitor.map(|i| displays[i].id()),
            size(px64(min_w), px64(min_h)),
        )
    }

    // Only observed normal application geometry is eligible. Playback's
    // fullscreen, layout changes, and secondary windows cannot replace it.
    fn record(&self, window: &Window, playing: bool) -> bool {
        if playing || window.is_fullscreen() || !window.is_visible() {
            return false;
        }
        let reported = window.window_bounds();
        let maximized = window.is_maximized() || matches!(reported, WindowBounds::Maximized(_));
        let floating = match reported {
            WindowBounds::Windowed(b) if !maximized => {
                let g = geometry(b);
                if !usable(g, WIDTH_MIN, HEIGHT_MIN) {
                    return false;
                }
                Some(g)
            }
            WindowBounds::Fullscreen(_) => return false,
            _ => None,
        };
        let mut memory = self.memory.lock().unwrap_or_else(|e| e.into_inner());
        if memory.owner != Some(window.window_handle().window_id()) {
            return false;
        }
        let before = memory.current.clone();
        if HostOs::current() != HostOs::MacOs {
            memory.current.was_maximized = Some(maximized);
        }
        if let Some(g) = floating {
            memory.current.geometry = Some(g);
        }
        memory.current != before
    }

    fn dirty(&self) -> bool {
        let memory = self.memory.lock().unwrap_or_else(|e| e.into_inner());
        memory.current != memory.persisted
    }

    /// The caller records geometry on the foreground thread; all filesystem work here is
    /// serialized on a background executor. The result acknowledges the saved snapshot.
    fn flush(&self) -> bool {
        let _writer = self.writer.lock().unwrap_or_else(|e| e.into_inner());
        let snapshot = {
            let memory = self.memory.lock().unwrap_or_else(|e| e.into_inner());
            if memory.current == memory.persisted {
                return true;
            }
            memory.current.clone()
        };
        let saved = (|| {
            let parent = self.path.parent()?;
            std::fs::create_dir_all(parent).ok()?;
            let bytes = serde_json::to_vec(&snapshot).ok()?;
            let mut file = tempfile::NamedTempFile::new_in(parent).ok()?;
            file.write_all(&bytes).ok()?;
            file.as_file().sync_all().ok()?;
            file.persist(&self.path).ok()
        })();
        if saved.is_some() {
            self.memory.lock().unwrap_or_else(|e| e.into_inner()).persisted = snapshot;
            true
        } else {
            // Keep the prior saved file and do not prevent shutdown on a real filesystem failure.
            eprintln!("Nuvio could not save the window placement.");
            false
        }
    }

    pub(super) fn install(self: Arc<Self>, window: &mut Window, cx: &mut Context<Player>) {
        let id = window.window_handle().window_id();
        self.memory.lock().unwrap_or_else(|e| e.into_inner()).owner = Some(id);
        cx.global_mut::<Stores>().windows.insert(id, self.clone());

        let close = Arc::downgrade(&self);
        let player = cx.weak_entity();
        let closing = Cell::new(false);
        window.on_window_should_close(cx, move |window, cx| {
            #[cfg(windows)]
            if crate::close_to_tray::is_on(cx) {
                if let Some(host) = crate::video_surface::host(window) {
                    crate::instance::hide(host);
                }
                return false;
            }
            if closing.get() {
                // Duplicate native requests cannot close ahead of the outstanding write.
                return false;
            }
            let Some(close) = close.upgrade() else { return true };
            if let Ok(playing) = player.read_with(cx, |p, _| playback_geometry_excluded(p)) {
                close.record(window, playing);
            }
            if !close.dirty() {
                return true;
            }

            // GPUI's normal native close is vetoable, but its eventual app-quit hook is
            // not. Keep this window/root alive until an off-thread commit acknowledges
            // the latest normal geometry; then use GPUI's ordinary window teardown.
            closing.set(true);
            let player = player.clone();
            let background = cx.background_executor().clone();
            window
                .spawn(cx, async move |cx| {
                    loop {
                        let writer = close.clone();
                        let saved = background.spawn(async move { writer.flush() }).await;
                        let done = cx
                            .update(|window, cx| {
                                if let Ok(playing) =
                                    player.read_with(cx, |p, _| playback_geometry_excluded(p))
                                {
                                    close.record(window, playing);
                                }
                                if !saved || !close.dirty() {
                                    window.remove_window();
                                    true
                                } else {
                                    // A bounds event raced the previous snapshot. Continue
                                    // until the final foreground observation is durable.
                                    false
                                }
                            })
                            .unwrap_or(true);
                        if done {
                            break;
                        }
                    }
                })
                .detach();
            false
        });

        let mut pending = None;
        cx.observe_window_bounds(window, move |player, w, cx| {
            if self.record(w, playback_geometry_excluded(player)) {
                let store = self.clone();
                let timer = cx.background_executor().timer(DEBOUNCE);
                // Dropping the previous task coalesces move/resize bursts.
                drop(pending.replace(cx.background_executor().spawn(async move {
                    timer.await;
                    store.flush();
                })));
            }
        })
        .detach();
    }
}

fn playback_geometry_excluded(player: &Player) -> bool {
    player.commands.is_some() || player.pip.is_some() || player.opening_pip
}

#[cfg(test)]
mod tests {
    use super::*;
    fn g(x: f64, y: f64, width: f64, height: f64) -> WindowGeometry {
        WindowGeometry { x, y, width, height }
    }

    #[test]
    fn current_monitor_clamps_and_unplugged_or_corrupt_falls_back() {
        let primary = g(0., 0., 1366., 768.);
        let second = g(-1080., 0., 1080., 720.);
        let mut state = WindowModeState {
            geometry: Some(g(-900., -400., 800., 900.)),
            was_maximized: Some(false),
            ..Default::default()
        };
        let (placed, selected, maximized, _) = placement(&state, HostOs::Linux, &[primary, second]);
        assert_eq!(
            (placed, selected, maximized),
            (g(-900., 0., 800., 720.), Some(1), false)
        );
        let (placed, selected, maximized, _) = placement(&state, HostOs::Linux, &[primary]);
        assert_eq!(
            (placed, selected, maximized),
            (g(43., 0., 1280., 768.), Some(0), true)
        );
        for invalid in [
            g(f64::INFINITY, 0., 800., 600.),
            g(0., 0., 5., 30.),
            g(0., 0., 50_000., 800.),
        ] {
            state.geometry = Some(invalid);
            let (_, selected, maximized, _) = placement(&state, HostOs::MacOs, &[primary]);
            assert_eq!((selected, maximized), (Some(0), false));
        }
        let (placed, _, _, minimum) = placement(&state, HostOs::Linux, &[g(0., 0., 350., 200.)]);
        assert_eq!((placed, minimum), (g(0., 0., 350., 200.), (350., 200.)));
        let (_, selected, maximized, _) = placement(&state, HostOs::Linux, &[]);
        assert_eq!((selected, maximized), (None, false));
    }

    #[cfg(all(feature = "offscreen-fixtures", target_os = "linux"))]
    #[gpui::test]
    fn native_close_before_debounce_waits_for_latest_geometry(cx: &mut gpui::TestAppContext) {
        use gpui::VisualTestContext;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gpui-window-state.json");
        let old = WindowModeState {
            geometry: Some(g(0., 0., 900., 650.)),
            was_maximized: Some(false),
            ..Default::default()
        };
        std::fs::write(&path, serde_json::to_vec(&old).unwrap()).unwrap();
        let store = cx.update(|app| WindowStore::for_app(path.clone(), app));
        let attached = store.clone();
        let win = cx.open_window(size(px(960.), px(600.)), move |window, cx| {
            let player = Player::new(window, cx);
            attached.clone().install(window, cx);
            player
        });
        let mut visual = VisualTestContext::from_window(win.into(), cx);
        let id = gpui::AnyWindowHandle::from(win).window_id();
        let ready = cx.read(|app| app.windows().iter().any(|w| w.window_id() == id));
        assert!(ready);

        visual.update(|w, _| w.resize(size(px(740.), px(510.))));
        visual.simulate_scale_factor_change(1.25);
        assert!(store.dirty());
        assert_eq!(load(&path).geometry, old.geometry);

        // No executor was pumped through the 400ms timer. Take the normal native close
        // callback (not remove_window), and prove it deferred removal until its commit.
        assert!(!visual.simulate_close());
        assert!(
            !visual.simulate_close(),
            "a duplicate request may not close early"
        );
        assert!(cx.read(|app| app.windows().iter().any(|w| w.window_id() == id)));
        assert_eq!(
            load(&path).geometry,
            old.geometry,
            "the native close callback wrote synchronously"
        );

        // A final resize before the deferred close wins over the previous bounds.
        visual.update(|w, _| w.resize(size(px(760.), px(520.))));
        visual.simulate_scale_factor_change(1.5);
        visual.run_until_parked();
        assert!(!cx.read(|app| app.windows().iter().any(|w| w.window_id() == id)));
        let saved = load(&path).geometry.expect("close saved valid geometry");
        assert_eq!((saved.width, saved.height), (760., 520.));
        assert!(!store.dirty());
    }

    #[cfg(all(feature = "offscreen-fixtures", target_os = "linux"))]
    #[gpui::test]
    fn programmatic_removal_flushes_after_player_root_drop(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gpui-window-state.json");
        let old = WindowModeState {
            geometry: Some(g(0., 0., 900., 650.)),
            was_maximized: Some(false),
            ..Default::default()
        };
        std::fs::write(&path, serde_json::to_vec(&old).unwrap()).unwrap();
        let store = cx.update(|app| WindowStore::for_app(path.clone(), app));
        let attached = store.clone();
        cx.update(|app| app.set_quit_mode(gpui::QuitMode::Explicit));
        let win = cx.open_window(size(px(900.), px(650.)), move |w, cx| {
            let player = Player::new(w, cx);
            attached.clone().install(w, cx);
            player
        });
        let former_root = win.entity(cx).unwrap().downgrade();
        let mut visual = gpui::VisualTestContext::from_window(win.into(), cx);
        visual.update(|w, _| w.resize(size(px(742.), px(512.))));
        visual.simulate_scale_factor_change(1.25);
        assert!(store.dirty());
        assert_eq!(load(&path).geometry, old.geometry);
        visual.update(|w, _| w.remove_window()); // bypass the platform close callback
        visual.run_until_parked();
        assert!(!cx.read(|app| {
            app.windows()
                .iter()
                .any(|w| w.window_id() == gpui::AnyWindowHandle::from(win).window_id())
        }));
        assert!(former_root.upgrade().is_none(), "Player root is no longer alive");
        let saved = load(&path)
            .geometry
            .expect("post-removal application observer saved geometry");
        assert_eq!((saved.width, saved.height), (742., 512.));
    }

    #[cfg(all(feature = "offscreen-fixtures", target_os = "linux"))]
    #[gpui::test]
    fn reopening_uses_one_pending_writer_then_releases_it(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gpui-window-state.json");
        let old = WindowModeState {
            geometry: Some(g(0., 0., 900., 650.)),
            was_maximized: Some(false),
            ..Default::default()
        };
        std::fs::write(&path, serde_json::to_vec(&old).unwrap()).unwrap();
        cx.update(|app| app.set_quit_mode(gpui::QuitMode::Explicit));
        let first = cx.update(|app| WindowStore::for_app(path.clone(), app));
        let weak = Arc::downgrade(&first);
        let open = |cx: &mut gpui::TestAppContext, store: Arc<WindowStore>| {
            cx.open_window(size(px(900.), px(650.)), move |w, cx| {
                let player = Player::new(w, cx);
                store.clone().install(w, cx);
                player
            })
        };
        let one = open(cx, first.clone());
        let mut one = gpui::VisualTestContext::from_window(one.into(), cx);
        one.update(|w, _| w.resize(size(px(710.), px(480.))));
        one.simulate_scale_factor_change(1.25);
        assert!(first.dirty());
        one.update(|w, _| w.remove_window()); // queues old window's flush; do not pump it yet
        assert_eq!(load(&path).geometry, old.geometry);
        drop(first);

        let second = cx.update(|app| WindowStore::for_app(path.clone(), app));
        assert!(weak.ptr_eq(&Arc::downgrade(&second)));
        let two = open(cx, second.clone());
        let mut two = gpui::VisualTestContext::from_window(two.into(), cx);
        two.update(|w, _| w.resize(size(px(830.), px(580.))));
        two.simulate_scale_factor_change(1.25);
        assert!(!two.simulate_close());
        two.run_until_parked();
        drop(second);
        assert!(
            weak.upgrade().is_none(),
            "app hooks must not retain removed stores"
        );
        assert!(cx.read(|app| app.global::<Stores>().windows.is_empty()));
        let saved = load(&path)
            .geometry
            .expect("reopened window persisted its geometry");
        assert_eq!((saved.width, saved.height), (830., 580.));
    }
}
