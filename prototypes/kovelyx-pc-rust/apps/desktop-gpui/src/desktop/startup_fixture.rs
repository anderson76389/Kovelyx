//! Exercise the shipping window entrypoint, not a harness-specific content builder.
use super::*;
use gpui::{HeadlessAppContext, WindowHandle};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

pub(super) fn open(
    app: &mut HeadlessAppContext,
    host: impl FnOnce() -> Result<Host> + Send + 'static,
    placement: Option<std::path::PathBuf>,
) -> WindowHandle<Player> {
    let outcome = Rc::new(RefCell::new(None));
    let deliver = Rc::clone(&outcome);
    app.update(|cx| {
        let launch = crate::launch::parse(std::iter::empty::<std::ffi::OsString>()).unwrap();
        let opening = crate::open_main_window(cx, launch, host, placement);
        cx.spawn(async move |_| {
            deliver.replace(Some(opening.await));
        })
        .detach();
    });
    let started = Instant::now();
    loop {
        app.run_until_parked();
        if let Some(result) = outcome.take() {
            return result.unwrap();
        }
        assert!(
            started.elapsed() < Duration::from_secs(8),
            "Window creation timed out"
        );
        std::thread::sleep(Duration::from_millis(6));
    }
}

/// GPUI 0.3.0's offscreen TestWindow cannot maximize. Both benchmark
/// cases and this specific restore scenario instead exercise a valid
/// previously floating window. The actual first-run placement policy and
/// a physical compositor's maximize operation are separate verification.
pub(super) fn seed_floating_device_window(path: &std::path::Path) {
    use nuvio_core::desktop_window::{WindowGeometry, WindowModeState};
    let previous = WindowModeState {
        was_maximized: Some(false),
        geometry: Some(WindowGeometry {
            x: 0.0,
            y: 0.0,
            width: 1024.0,
            height: 576.0,
        }),
        ..Default::default()
    };
    assert!(!path.exists());
    std::fs::write(path, serde_json::to_vec(&previous).unwrap()).unwrap();
}

pub(super) fn app() -> HeadlessAppContext {
    HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        Arc::new(crate::assets::Assets),
        gpui_platform::current_headless_renderer,
    )
}

#[test]
fn first_page_skips_the_picker_only_while_auto_selecting() {
    let mut desktop = Desktop::new();
    assert!(!desktop.launch_ready());
    desktop.navigate(Page::Auth, false);
    assert!(desktop.launch_ready());
    desktop.navigate(Page::Profiles(ProfileState::default()), false);
    assert!(desktop.launch_ready());
    desktop.loading = true;
    assert!(!desktop.launch_ready());
    desktop.navigate(Page::Section(Section::Home), false);
    desktop.loading = true; // Home can still be fetching rows.
    assert!(desktop.launch_ready());
    desktop.navigate(Page::Profiles(ProfileState::default()), false);
    desktop.selected_profile = Some(1);
    assert!(desktop.launch_ready());
}

#[test]
#[ignore = "run tools/verify-desktop.sh with native fonts and offline fixtures"]
fn real_desktop_empty_argv_starts_local_home_and_closes() {
    let base =
        std::path::PathBuf::from(std::env::var_os("NUVIO_APP_SMOKE_DIR").expect("Use verify-desktop.sh"));
    for (variable, name) in [("XDG_CONFIG_HOME", "config"), ("XDG_CACHE_HOME", "cache")] {
        let root = base.join(name);
        assert_eq!(
            std::env::var_os(variable).map(std::path::PathBuf::from),
            Some(root.clone())
        );
        assert!(root.symlink_metadata().unwrap().file_type().is_dir());
    }
    let root = tempfile::tempdir_in(&base).unwrap();
    let data = root.path().to_owned();
    let (release, proceed) = mpsc::channel();
    let mut app = app();
    let window = open(
        &mut app,
        move || {
            proceed
                .recv_timeout(Duration::from_secs(8))
                .map_err(|e| e.to_string())?;
            Host::configured(&data, "", "")
        },
        None,
    );
    app.update_window(window.into(), |view, window, cx| {
        window.draw(cx).clear(cx);
        view.downcast::<Player>().ok().unwrap().update(cx, |v, _| {
            assert!(matches!(v.app().page, Page::Starting));
            assert!(!v.launch_ready());
            assert!(!window.is_window_active());
            assert!(v.commands.is_none());
        });
    })
    .unwrap();
    release.send(()).unwrap();
    let started = Instant::now();
    loop {
        app.run_until_parked();
        let at_home = app
            .update_window(window.into(), |view, _, cx| {
                view.downcast::<Player>().ok().unwrap().update(cx, |v, _| {
                    assert!(v.commands.is_none() && v.output.frame.is_none());
                    if !v.launch_ready() {
                        return false;
                    }
                    let state = v.app();
                    assert!(matches!(state.page, Page::Section(Section::Home)));
                    assert!(matches!(state.host, Some(Host::Local(_))));
                    assert!(state.data.as_ref().is_some_and(|d| d.profile == 1));
                    true
                })
            })
            .unwrap();
        if at_home {
            break;
        }
        assert!(
            started.elapsed() < Duration::from_secs(8),
            "Local Home did not load"
        );
        std::thread::sleep(Duration::from_millis(6));
    }
    app.update_window(window.into(), |_, window, _| assert!(window.is_window_active()))
        .unwrap();
    assert!(root.path().join("nuvio.db").is_file());
    app.update_window(window.into(), |_, window, cx| window.draw(cx).clear(cx))
        .unwrap();
    app.capture_screenshot(window.into())
        .unwrap()
        .save(base.join("default-argv-local-home-native.png"))
        .unwrap();
    app.update_window(window.into(), |_, window, _| window.remove_window())
        .unwrap();
    app.run_until_parked();
    assert!(app.update_window(window.into(), |_, _, _| ()).is_err());
}

#[test]
#[ignore = "requires Linux offscreen renderer"]
fn real_desktop_initial_host_failure_shows_retry() {
    let mut app = app();
    let window = open(&mut app, || Err("Storage unavailable".into()), None);
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        app.run_until_parked();
        let visible = app
            .update_window(window.into(), |view, window, cx| {
                if !window.is_window_active() {
                    return false;
                }
                window.draw(cx).clear(cx);
                let player = view.downcast::<Player>().ok().unwrap();
                let desktop = player.read(cx).desktop.as_ref().unwrap();
                assert!(matches!(desktop.page, Page::Starting));
                assert_eq!(desktop.notice.as_deref(), Some("Storage unavailable"));
                assert!(!desktop.loading);
                true
            })
            .unwrap();
        if visible {
            break;
        }
        assert!(Instant::now() < deadline, "startup failure stayed hidden");
        std::thread::sleep(Duration::from_millis(6));
    }
}

#[test]
fn default_argv_window_creation_failure_stops_before_touching_storage() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let mut app = HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        Arc::new(crate::assets::Assets),
        || Err(std::io::Error::other("Synthetic window initialization failure").into()),
    );
    let status = Arc::new(crate::StartupStatus::default());
    let opened = Arc::new(AtomicBool::new(false));
    let observed = Arc::clone(&opened);
    let status_for_task = Arc::clone(&status);
    app.update(|cx| {
        let launch = crate::launch::parse(std::iter::empty::<std::ffi::OsString>()).unwrap();
        let opening = crate::open_main_window(
            cx,
            launch,
            move || {
                observed.store(true, Ordering::Release);
                Err("Fixture unexpectedly started storage".into())
            },
            None,
        );
        cx.spawn(async move |cx| {
            let result = opening.await;
            assert!(
                result
                    .as_ref()
                    .is_err_and(|e| e.contains("Synthetic window initialization failure"))
            );
            assert!(crate::finish_main_opening(result, &status_for_task, cx).is_none());
        })
        .detach();
    });
    app.run_until_parked();
    assert_eq!(status.exit_code(), std::process::ExitCode::FAILURE);
    assert!(!opened.load(Ordering::Acquire));
}

#[test]
#[ignore = "run tools/verify-desktop.sh with native fonts and offline fixtures"]
fn real_desktop_empty_argv_restores_floating_window_size() {
    let base =
        std::path::PathBuf::from(std::env::var_os("NUVIO_APP_SMOKE_DIR").expect("Use verify-desktop.sh"));
    let root = tempfile::tempdir_in(&base).unwrap();
    let state = root.path().join("gpui-window-state.json");
    seed_floating_device_window(&state);
    let db = Host::Local(Arc::new(nuvio_storage::Database::open_in_memory().unwrap()));
    let mut app = app();
    let open = |app: &mut HeadlessAppContext| {
        let host = db.clone();
        open(app, move || Ok(host), Some(state.clone()))
    };
    let first = open(&mut app);
    let wanted = gpui::size(gpui::px(740.), gpui::px(510.));
    app.update_window(first.into(), |_, w, cx| {
        w.resize(wanted);
        w.draw(cx).clear(cx);
        assert_eq!(w.window_bounds().get_bounds().size, wanted);
    })
    .unwrap();
    // The test platform's resize sets the reported bounds. A simulated display
    // scale event goes through GPUI's public bounds observer, unlike directly
    // calling app state methods or synthesizing a JSON snapshot.
    app.simulate_window_scale_factor_change(first.into(), 1.25);
    for _ in 0..5 {
        app.run_until_parked();
        app.advance_clock(Duration::from_millis(500));
    }
    app.run_until_parked();
    let saved: nuvio_core::desktop_window::WindowModeState =
        serde_json::from_slice(&std::fs::read(&state).unwrap()).unwrap();
    let bounds = saved
        .geometry
        .expect("observed resize should reach the device file");
    assert_eq!((bounds.width, bounds.height), (740.0, 510.0));
    app.update_window(first.into(), |_, w, _| w.remove_window())
        .unwrap();
    app.run_until_parked();
    let reopened = open(&mut app);
    app.update_window(reopened.into(), |_, w, cx| {
        w.draw(cx).clear(cx);
        assert_eq!(w.window_bounds().get_bounds().size, wanted);
    })
    .unwrap();
    app.capture_screenshot(reopened.into())
        .unwrap()
        .save(base.join("default-argv-window-restored-native.png"))
        .unwrap();
}
