//! Developer-only Linux offscreen measurement. Production launch/window/data/navigation
//! handlers; no media, account, credentials, personal identifiers or normal logs.
use super::*;

fn status_bytes(status: &str, name: &str) -> Option<u64> {
    let line = status.lines().find_map(|line| line.strip_prefix(name))?;
    let mut fields = line.split_whitespace();
    let kb = fields.next()?.parse::<u64>().ok()?;
    (fields.next()? == "kB").then_some(())?;
    kb.checked_mul(1024)
}

fn stat_ticks(stat: &str) -> Option<u64> {
    // comm is arbitrary and can itself contain a closing parenthesis or spaces.
    let mut fields = stat.rsplit_once(") ")?.1.split_whitespace().skip(11);
    let user = fields.next()?.parse::<u64>().ok()?;
    user.checked_add(fields.next()?.parse().ok()?)
}

#[test]
fn parses_linux_proc_units_and_parenthesized_command() {
    assert_eq!(status_bytes("VmRSS: 512 kB\n", "VmRSS:"), Some(524_288));
    assert_eq!(status_bytes("VmRSS: 512 MB\n", "VmRSS:"), None);
    assert_eq!(stat_ticks("8 (child ) x) S 0 0 0 0 0 0 0 0 0 0 23 19"), Some(42));
    assert_eq!(stat_ticks("8 (truncated) S 0 0"), None);
}

struct ProcSample {
    rss: Option<u64>,
    anon_rss: Option<u64>,
    file_rss: Option<u64>,
    hwm: Option<u64>,
    ticks: Option<u64>,
}

impl ProcSample {
    fn read() -> Self {
        let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
        let stat = std::fs::read_to_string("/proc/self/stat").unwrap_or_default();
        Self {
            rss: status_bytes(&status, "VmRSS:"),
            anon_rss: status_bytes(&status, "RssAnon:"),
            file_rss: status_bytes(&status, "RssFile:"),
            hwm: status_bytes(&status, "VmHWM:"),
            ticks: stat_ticks(&stat),
        }
    }

    fn against(&self, before: &Self, hz: u64) -> serde_json::Value {
        let elapsed = self
            .ticks
            .zip(before.ticks)
            .and_then(|(end, start)| end.checked_sub(start));
        serde_json::json!({
            "rss_bytes": self.rss, "anonymous_rss_bytes": self.anon_rss,
            "file_rss_bytes": self.file_rss, "peak_process_rss_bytes": self.hwm,
            "cpu_ticks_since_phase_start": elapsed,
            "cpu_ms_since_phase_start": elapsed.map(|ticks| ticks as f64 * 1000. / hz as f64),
        })
    }
}

fn draw(app: &mut HeadlessAppContext, win: WindowHandle<Player>) {
    app.update_window(win.into(), |_, w, cx| w.draw(cx).clear(cx))
        .unwrap();
}

fn settled_on(v: &Player, route: Section) -> bool {
    v.commands.is_none()
        && v.desktop.as_ref().is_some_and(|a| {
            matches!(&a.page, Page::Section(current) if *current == route)
                && a.data.is_some()
                && !a.loading
                && (route != Section::Home || a.home.complete)
        })
}

fn back(app: &mut HeadlessAppContext, win: WindowHandle<Player>) {
    app.update_window(win.into(), |view, w, cx| {
        let focus = view.downcast::<Player>().ok().unwrap().read(cx).focus.clone();
        focus.focus(w, cx);
        w.dispatch_keystroke(gpui::Keystroke::parse("escape").unwrap(), cx);
    })
    .unwrap();
}

fn app_counts(app: &mut HeadlessAppContext, win: WindowHandle<Player>) -> serde_json::Value {
    action(app, win, |v, _| {
        let a = v.app();
        let (ready, pending, bytes) = a.artwork.resource_counts();
        serde_json::json!({
            "back_depth": a.back.len(), "catalog_rails": a.rails.len(),
            "library_rows": a.library_display.count(), "artwork_entries": ready,
            "artwork_pending": pending, "artwork_accounted_bytes": bytes,
        })
    })
}

#[test]
#[ignore = "run tools/profile-app.sh; emits no-argument startup and navigation resource samples"]
fn profile_native_application_navigation() {
    let base = PathBuf::from(std::env::var_os("NUVIO_APP_SMOKE_DIR").expect("Use tools/profile-app.sh"));
    for (var, subdir) in [("XDG_CONFIG_HOME", "config"), ("XDG_CACHE_HOME", "cache")] {
        let path = base.join(subdir);
        assert_eq!(std::env::var_os(var).map(PathBuf::from), Some(path.clone()));
        assert!(path.symlink_metadata().unwrap().file_type().is_dir());
    }
    let case = std::env::var("NUVIO_PROFILE_CASE").expect("Use tools/profile-app.sh");
    let seeded = match case.as_str() {
        "fresh-empty" => false,
        "seeded" => true,
        _ => panic!("unsupported benchmark case"),
    };
    let cycles = std::env::var("NUVIO_PROFILE_CYCLES")
        .unwrap()
        .parse::<usize>()
        .unwrap();
    let hz = std::env::var("NUVIO_PROFILE_CLK_TCK")
        .unwrap()
        .parse::<u64>()
        .unwrap();
    assert!((1..=200).contains(&cycles) && hz > 0);
    let isolated = tempfile::tempdir_in(&base).unwrap();
    let root = isolated.path().join("db");
    let provider = seeded.then(|| Provider::serve(vec![]));
    if let Some(provider) = &provider {
        // Preparation is untimed. The app still opens its own scoped connection.
        let seed = Host::configured(&root, "", "").unwrap();
        let d = rt().block_on(seed.select(1, "")).unwrap();
        rt().block_on(
            d.addons()
                .install(&d.client, &format!("{}/manifest.json", provider.base), true),
        )
        .unwrap();
    }
    let placement = isolated.path().join("gpui-window-state.json");
    super::super::startup_fixture::seed_floating_device_window(&placement);
    let baseline = ProcSample::read();
    let start = Instant::now();
    let mut app = super::super::startup_fixture::app();
    let platform_ms = milliseconds(start);
    // Same previously floating synthetic device window for both cold/seeded profile cases.
    // GPUI TestWindow does not implement first-ever desktop maximize.
    let win = super::super::startup_fixture::open(
        &mut app,
        move || Host::configured(&root, "", ""),
        Some(placement),
    );
    let window_ms = milliseconds(start);
    app.simulate_window_scale_factor_change(win.into(), 1.0);
    draw(&mut app, win);
    let first_draw_ms = milliseconds(start);
    wait(&mut app, win, "unlocked settled Home", |v| {
        settled_on(v, Section::Home)
    });
    let home_ready_ms = milliseconds(start);
    draw(&mut app, win);
    let home_draw_ms = milliseconds(start);
    // Readback proves a non-flat drawn frame. Its extra cost is isolated from Home draw,
    // and no image from the benchmark is written to disk.
    let frame = app.capture_screenshot(win.into()).unwrap();
    let home_readback_ms = milliseconds(start);
    assert_eq!(frame.dimensions(), (1024, 576));
    let first_pixel = *frame.get_pixel(0, 0);
    assert!(
        frame.pixels().any(|pixel| *pixel != first_pixel),
        "Home readback is flat"
    );
    drop(frame);

    let artwork_ms = if seeded {
        wait(&mut app, win, "real fixture artwork", |v| {
            v.desktop.as_ref().unwrap().artwork.has_image()
        });
        assert!(action(&mut app, win, |v, _| !v.app().rails.is_empty()));
        draw(&mut app, win);
        Some(milliseconds(start))
    } else {
        None
    };
    let startup_sample = ProcSample::read().against(&baseline, hz);
    let warmup_state = app_counts(&mut app, win);
    let back_depth = warmup_state["back_depth"].as_u64().unwrap();
    let mut samples = Vec::with_capacity(cycles);
    for index in 0..cycles {
        let before = ProcSample::read();
        let tick = Instant::now();
        let details_ms = if seeded {
            action(&mut app, win, |v, cx| {
                v.open_details("movie".into(), "tt0000001".into(), cx)
            });
            wait(&mut app, win, "actual title", |v| {
                v.desktop
                    .as_ref()
                    .is_some_and(|a| matches!(&a.page, Page::Details(m) if m.id == "tt0000001") && !a.loading)
            });
            draw(&mut app, win);
            let details_draw = milliseconds(tick);
            back(&mut app, win);
            wait(&mut app, win, "Back restored Home from Details", |v| {
                settled_on(v, Section::Home)
            });
            draw(&mut app, win);
            Some(details_draw)
        } else {
            None
        };
        let library_start = Instant::now();
        action(&mut app, win, |v, cx| v.section(Section::Library, cx));
        wait(&mut app, win, "Library", |v| settled_on(v, Section::Library));
        draw(&mut app, win);
        let library_ms = milliseconds(library_start);
        let calendar_start = Instant::now();
        action(&mut app, win, |v, cx| v.open_calendar(cx));
        wait(&mut app, win, "Calendar from Library", |v| {
            v.desktop
                .as_ref()
                .is_some_and(|a| matches!(a.page, Page::Calendar) && !a.loading)
        });
        draw(&mut app, win);
        let calendar_ms = milliseconds(calendar_start);
        let back_start = Instant::now();
        back(&mut app, win);
        wait(&mut app, win, "Back restored Library", |v| {
            settled_on(v, Section::Library)
        });
        draw(&mut app, win);
        let back_ms = milliseconds(back_start);
        let return_start = Instant::now();
        action(&mut app, win, |v, cx| v.section(Section::Home, cx));
        wait(&mut app, win, "Home tab", |v| settled_on(v, Section::Home));
        draw(&mut app, win);
        let home_return_ms = milliseconds(return_start);
        let wall_ms = milliseconds(tick);
        let state = app_counts(&mut app, win);
        assert_eq!(
            state["back_depth"].as_u64(),
            Some(back_depth),
            "navigation stack grew"
        );
        samples.push(serde_json::json!({
            "iteration": index + 1, "details_draw_ms": details_ms, "library_draw_ms": library_ms,
            "calendar_draw_ms": calendar_ms, "back_to_library_draw_ms": back_ms,
            "home_tab_draw_ms":home_return_ms, "cycle_wall_ms": wall_ms,
            "process": ProcSample::read().against(&before, hz), "state": state,
        }));
    }

    let idle_start = Instant::now();
    let idle_baseline = ProcSample::read();
    // Pump pending async jobs without forcing additional frames or allocator trimming.
    while idle_start.elapsed() < Duration::from_millis(300) {
        app.run_until_parked();
        std::thread::sleep(Duration::from_millis(10));
    }
    let final_state = app_counts(&mut app, win);
    let after_idle = ProcSample::read().against(&idle_baseline, hz);
    let idle_wall = milliseconds(idle_start);
    app.update_window(win.into(), |_, w, _| w.remove_window())
        .unwrap();
    app.run_until_parked();
    assert!(app.update_window(win.into(), |_, _, _| ()).is_err());
    let report = serde_json::json!({
        "schema": 2, "case": case, "os":std::env::consts::OS, "arch":std::env::consts::ARCH,
        "debug_assertions":cfg!(debug_assertions), "viewport_px":[1024,576], "scale":1,
        "method":"empty argv; shared production GPUI startup; Linux headless renderer; isolated local storage",
        "cpu_ticks_hz":hz, "platform_ready_ms":platform_ms, "device_window":"previously-floating-1024x576", "window_ready_ms":window_ms,
        "first_draw_ms":first_draw_ms, "settled_home_ms":home_ready_ms,
        "first_settled_home_draw_ms":home_draw_ms, "first_settled_home_readback_ms":home_readback_ms,
        "first_artwork_draw_ms":artwork_ms, "pre_platform_process":baseline.against(&baseline,hz),
        "after_startup_process":startup_sample, "starting_state":warmup_state, "cycles":samples,
        "post_idle_wall_ms":idle_wall, "after_idle_process":after_idle,
        "after_idle_state":final_state, "closed_window":true,
    });
    let target = base.join("navigation-performance.json");
    std::fs::write(&target, serde_json::to_vec_pretty(&report).unwrap()).unwrap();
}

fn milliseconds(start: Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1000.
}
