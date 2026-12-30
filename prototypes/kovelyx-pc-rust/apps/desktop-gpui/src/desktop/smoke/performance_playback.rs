//! Repeat open/decode/close in one *running* native application without real user data.
//! Weak references check app-owned frame lifetime; RSS includes process-wide allocators/caches.
use super::*;

fn process_sample() -> serde_json::Value {
    let count = |path| std::fs::read_dir(path).ok().map(|entries| entries.count());
    let rss_kib = std::fs::read_to_string("/proc/self/status").ok().and_then(|s| {
        s.lines()
            .find(|line| line.starts_with("VmRSS:"))?
            .split_whitespace()
            .nth(1)?
            .parse::<u64>()
            .ok()
    });
    let rollup = std::fs::read_to_string("/proc/self/smaps_rollup").ok();
    let kib = |field: &str| {
        rollup
            .as_ref()?
            .lines()
            .find(|line| line.starts_with(field))?
            .split_whitespace()
            .nth(1)?
            .parse::<u64>()
            .ok()
    };
    serde_json::json!({"rss_kib":rss_kib,"threads":count("/proc/self/task"),"file_descriptors":count("/proc/self/fd"),
        "smaps_rss_kib":kib("Rss:"),"anonymous_kib":kib("Anonymous:"),"private_dirty_kib":kib("Private_Dirty:"),
        "pss_file_kib":kib("Pss_File:"),"pss_shmem_kib":kib("Pss_Shmem:")})
}

#[cfg(target_env = "gnu")]
fn allocator_probe() -> Option<bool> {
    unsafe extern "C" {
        fn malloc_trim(pad: usize) -> std::ffi::c_int;
    }
    // SAFETY: this diagnostic calls glibc's thread-safe reclamation function
    // with an integer only; it receives no pointers or allocations.
    Some(unsafe { malloc_trim(0) } != 0)
}
#[cfg(not(target_env = "gnu"))]
fn allocator_probe() -> Option<bool> {
    None
}

fn resources_quiet(sample: &serde_json::Value, initial: &serde_json::Value) -> bool {
    ["threads", "file_descriptors"].into_iter().all(|field| {
        sample[field]
            .as_u64()
            .zip(initial[field].as_u64())
            .is_some_and(|(now, baseline)| now <= baseline)
    })
}

fn stable_sample(app: &mut HeadlessAppContext, initial: &serde_json::Value) -> serde_json::Value {
    let time = Instant::now();
    loop {
        app.run_until_parked();
        let sample = process_sample();
        if resources_quiet(&sample, initial) || time.elapsed() >= Duration::from_secs(2) {
            return sample;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
#[ignore = "generated media and native software renderer; tools/profile-app.sh --playback"]
fn profile_native_playback_lifecycles() {
    nuvio_player::mpv_ffi::init_linux_locale();
    let base =
        PathBuf::from(std::env::var_os("NUVIO_APP_SMOKE_DIR").expect("Use tools/profile-app.sh --playback"));
    assert_eq!(
        std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from),
        Some(base.join("config"))
    );
    let root = base.join("playback-performance");
    let clip = base.join("clip.mp4");
    let host = Host::configured(&root, "", "").unwrap();
    let profile = rt().block_on(host.select(1, "")).unwrap();
    drop((profile, host));
    let mut app = HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        Arc::new(crate::assets::Assets),
        gpui_platform::current_headless_renderer,
    );
    app.update(|cx| crate::assets::load_fonts(cx));
    let window = app
        .open_window(size(px(1024.), px(576.)), move |w, cx| {
            cx.new(|cx| {
                let mut view = Player::new(w, cx);
                view.start_host(move || Host::configured(&root, "", ""), cx);
                view
            })
        })
        .unwrap();
    let home = |v: &Player| {
        v.desktop
            .as_ref()
            .is_some_and(|d| d.data.is_some() && !d.loading && matches!(d.page, Page::Section(Section::Home)))
    };
    wait(&mut app, window, "initial isolated Home", home);
    let initial = process_sample();
    let trim = std::env::var("NUVIO_PROFILE_MALLOC_TRIM").as_deref() == Ok("1");
    let mut samples = Vec::new();
    let mut frames = Vec::new();
    for cycle in 1..=matched_playback_cycle_count() {
        let start = Instant::now();
        action(&mut app, window, |v, cx| v.open(clip.to_str().unwrap(), cx));
        wait(&mut app, window, "advancing local decoded frame", |v| {
            v.output.frame.is_some() && v.output.playback.position_ms >= 180
        });
        app.update_window(window.into(), |_, w, cx| w.draw(cx).clear(cx))
            .unwrap();
        let (weak, position) = action(&mut app, window, |v, _| {
            (
                Arc::downgrade(v.output.frame.as_ref().unwrap()),
                v.output.playback.position_ms,
            )
        });
        frames.push(weak);
        let first = start.elapsed().as_millis();
        action(&mut app, window, |v, cx| v.dismiss_player(cx));
        wait(&mut app, window, "return to Home with no player", |v| {
            v.commands.is_none() && v.output.frame.is_none() && home(v)
        });
        app.update_window(window.into(), |_, w, cx| w.draw(cx).clear(cx))
            .unwrap();
        app.run_until_parked();
        let close = process_sample();
        let quiescent = stable_sample(&mut app, &initial);
        let quiet =
            resources_quiet(&quiescent, &initial) && frames.iter().all(|frame| frame.strong_count() == 0);
        let after_trim = (trim && quiet).then(|| {
            let reclaimed = allocator_probe();
            serde_json::json!({"reclaimed":reclaimed,"process":process_sample()})
        });
        samples.push(serde_json::json!({"cycle":cycle, "first_advancing_frame_ms":first,"observed_position_ms":position,
            "elapsed_ms":start.elapsed().as_millis(), "retained_sampled_frames":frames.iter().filter(|w| w.strong_count()!=0).count(), "process":close,"quiescent":quiescent,"sampled_owners_and_resources_quiet":quiet,"after_trim":after_trim}));
    }
    let settle = Instant::now();
    while frames.iter().any(|w| w.strong_count() != 0) && settle.elapsed() < Duration::from_secs(3) {
        app.run_until_parked();
        std::thread::sleep(Duration::from_millis(10));
    }
    let retained = frames.iter().filter(|w| w.strong_count() != 0).count();
    let report = serde_json::json!({"viewport":[1024,576],"input":"generated 480x270 local MPEG-4","initial":initial,
        "cycles":samples,"malloc_trim_diagnostic":trim,"final_process":process_sample(),"retained_sampled_frames":retained,
        "scope":"one sample per cycle; process RSS includes renderer/allocator caches; not a universal leak or hardware claim"});
    std::fs::write(
        base.join("playback-lifecycles.json"),
        serde_json::to_vec_pretty(&report).unwrap(),
    )
    .unwrap();
    assert_eq!(
        retained, 0,
        "sampled decoded frames still owned after the configured playback closes"
    );
}

include!("player_only.rs");

include!("direct_libmpv.rs");
