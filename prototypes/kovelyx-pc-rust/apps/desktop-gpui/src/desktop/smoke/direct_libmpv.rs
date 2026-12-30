fn matched_playback_cycle_count() -> usize {
    let count = std::env::var("NUVIO_PROFILE_PLAYBACK_CYCLES").map_or(12, |value| {
        value
            .parse::<usize>()
            .expect("integer playback cycle count")
    });
    assert!((12..=60).contains(&count), "use 12 through 60 cycles");
    count
}

/// Include beside performance_playback.rs in a later diagnostic candidate.
#[test]
#[ignore = "direct pinned libmpv renderer with generated local media; no GPUI image or window"]
fn profile_direct_libmpv_lifetimes() {
    use nuvio_player::mpv_ffi::{self, MpvEvent};
    use nuvio_player::mpv_session::{MpvOptionsProfile, MpvSession, SoftwareRenderer};
    mpv_ffi::init_linux_locale();
    let base = PathBuf::from(std::env::var_os("NUVIO_APP_SMOKE_DIR").expect("synthetic run root"));
    let clip = base.join("clip.mp4");
    let host = Host::configured(&base.join("playback-performance"), "", "").unwrap();
    let data = rt().block_on(host.select(1, "")).unwrap();
    let prefs = data.native_playback_settings().unwrap();
    let initial = process_sample();
    let mut samples = Vec::new();
    for cycle in 1..=matched_playback_cycle_count() {
        let start = Instant::now();
        let dirs = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_owned))
            .into_iter()
            .collect::<Vec<_>>();
        let api = mpv_ffi::load_global(&mpv_ffi::library_candidates(
            mpv_ffi::libmpv_path_override().as_deref(),
            &dirs,
        ))
        .unwrap();
        let config = nuvio_core::PlayerInitConfig {
            source_url: clip.to_str().unwrap().into(),
            decoder_priority: prefs.decoder_priority,
            ..Default::default()
        };
        let mut options = MpvOptionsProfile::default();
        options.extra_options.push(("ao".into(), "null".into()));
        let decoder = if prefs.decoder_priority == nuvio_core::DecoderPriority::Software
            || std::env::var("NUVIO_GPUI_HWDEC").as_deref() == Ok("no")
        {
            "no"
        } else {
            "auto-copy"
        };
        options.extra_options.push(("hwdec".into(), decoder.into()));
        let session = MpvSession::prepare_render(api, &config, &options).unwrap();
        let target = std::sync::Mutex::new(Some([0, 0]));
        let draws = std::sync::atomic::AtomicUsize::new(0);
        let owners = std::sync::Mutex::new(Vec::new());
        let (position, first) = std::thread::scope(|scope| {
            let (wake, mut pending) = tokio::sync::mpsc::channel(1);
            let cb = wake.clone();
            let (ready, attached) = std::sync::mpsc::sync_channel(1);
            let target = &target;
            let draws = &draws;
            let owners = &owners;
            let session = &session;
            let worker = scope.spawn(move || {
                let renderer = SoftwareRenderer::attach(session, cb).unwrap();
                ready.send(()).unwrap();
                let mut last = None;
                while pending.blocking_recv().is_some() {
                    let Some([w, h]) = *target.lock().unwrap() else {
                        break;
                    };
                    if w == 0 || h == 0 {
                        renderer.skip().unwrap();
                        continue;
                    }
                    // Allocate each rendered frame to retain the app's initialized CPU
                    // surface churn, but never construct a GPUI RenderImage or atlas entry.
                    let mut pixels = vec![0_u8; w as usize * h as usize * 4];
                    renderer
                        .draw_rgb([w, h], w as usize * 4, &mut pixels)
                        .unwrap();
                    for px in pixels.as_chunks_mut::<4>().0 {
                        if cfg!(target_endian = "big") {
                            px.reverse();
                        }
                        px[3] = 255;
                    }
                    assert!(pixels.iter().skip(3).step_by(4).take(16).all(|a| *a == 255));
                    let current = Arc::new(pixels);
                    if last.is_none() {
                        owners.lock().unwrap().push(Arc::downgrade(&current));
                    }
                    last = Some(current);
                    draws.fetch_add(1, std::sync::atomic::Ordering::Release);
                }
                std::hint::black_box(last);
            });
            attached.recv().unwrap();
            let outcome = (|| {
                session.start_prepared(&config).ok()?;
                let viewport =
                    crate::presentation::Viewport::new([1024., 576.], 1., nuvio_core::ResizeMode::Fit).unwrap();
                while start.elapsed() < Duration::from_secs(8) && !worker.is_finished() {
                    let event = session.wait_event(0.02)?;
                    session.handle_event(&event);
                    if matches!(event, MpvEvent::Shutdown) {
                        break;
                    }
                    let (w, h) = session.video_size();
                    let next =
                        crate::presentation::frame_extent([w, h], Some(viewport)).unwrap_or([0; 2]);
                    {
                        let mut old = target.lock().unwrap();
                        if *old != Some(next) {
                            *old = Some(next);
                            let _ = wake.try_send(());
                        }
                    }
                    let position = session.snapshot().position_ms;
                    if draws.load(std::sync::atomic::Ordering::Acquire) > 0 && position >= 180 {
                        return Some((position, start.elapsed().as_millis()));
                    }
                }
                None
            })();
            *target.lock().unwrap() = None;
            let _ = wake.try_send(());
            worker.join().unwrap();
            outcome.expect("advancing software decoder")
        });
        drop(session);
        let close = process_sample();
        let settle = Instant::now();
        let final_sample = loop {
            let now = process_sample();
            if resources_quiet(&now, &initial) || settle.elapsed() >= Duration::from_secs(2) {
                break now;
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        let retained = owners
            .lock()
            .unwrap()
            .iter()
            .filter(|w| w.strong_count() > 0)
            .count();
        assert_eq!(retained, 0);
        samples.push(
            serde_json::json!({"cycle":cycle, "first_advancing_frame_ms":first,
            "observed_position_ms":position, "rendered_cpu_frames":draws.into_inner(),
            "retained_sampled_buffers":retained,"process":close,"quiescent":final_sample,
            "sampled_owners_and_resources_quiet":resources_quiet(&final_sample,&initial)}),
        );
    }
    let report = serde_json::json!({"viewport":[1024,576],"initial":initial,"cycles":samples,
        "retained_sampled_buffers":0,"final_process":process_sample()});
    std::fs::write(
        base.join("playback-direct-libmpv.json"),
        serde_json::to_vec_pretty(&report).unwrap(),
    )
    .unwrap();
}
