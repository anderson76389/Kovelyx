/// Matched companion for profile_native_playback_lifecycles. This uses the
/// identical portable renderer and GPUI RenderImage CPU type, but no GPUI
/// application, window, GPU/canvas renderer, atlas upload or draw.
#[test]
#[ignore = "read-only generated media lifetime control; no GUI renderer"]
fn profile_native_playback_without_window() {
    nuvio_player::mpv_ffi::init_linux_locale();
    let base = PathBuf::from(std::env::var_os("NUVIO_APP_SMOKE_DIR").expect("synthetic run root"));
    let clip = base.join("clip.mp4");
    let host = Host::configured(&base.join("playback-performance"), "", "").unwrap();
    let data = rt().block_on(host.select(1, "")).unwrap();
    let prefs = data.native_playback_settings().unwrap();
    let initial = process_sample();
    let mut samples = Vec::new();
    let mut owners = Vec::new();
    for cycle in 1..=matched_playback_cycle_count() {
        let start = Instant::now();
        let config = nuvio_core::PlayerInitConfig {
            source_url: clip.to_str().unwrap().into(),
            decoder_priority: prefs.decoder_priority,
            ..Default::default()
        };
        let (connection, output) = crate::player::open_config_with_tracks(
            config,
            Some(crate::player::TrackPreferences::from_profile(prefs.clone())),
            None,
        )
        .unwrap();
        connection
            .set_viewport(crate::presentation::Viewport::new([1024., 576.], 1., nuvio_core::ResizeMode::Fit).unwrap());
        let (weak, position) = loop {
            {
                let state = output.borrow();
                assert!(state.error.is_none(), "{:?}", state.error);
                if let Some(frame) = state.frame.as_ref()
                    && state.playback.position_ms >= 180
                {
                    break (Arc::downgrade(frame), state.playback.position_ms);
                }
            }
            assert!(start.elapsed() < Duration::from_secs(8));
            std::thread::sleep(Duration::from_millis(10));
        };
        owners.push(weak);
        let first = start.elapsed().as_millis();
        drop(connection);
        drop(output);
        let close = process_sample();
        let settle = Instant::now();
        let settled = loop {
            let current = process_sample();
            if resources_quiet(&current, &initial) || settle.elapsed() >= Duration::from_secs(2) {
                break current;
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        let retained = owners.iter().filter(|w| w.strong_count() > 0).count();
        samples.push(serde_json::json!({
            "cycle":cycle, "first_advancing_frame_ms":first,"observed_position_ms":position,
            "elapsed_ms":start.elapsed().as_millis(), "retained_sampled_frames":retained,
            "process":close,"quiescent":settled,
            "sampled_owners_and_resources_quiet":retained == 0 && resources_quiet(&settled,&initial)
        }));
    }
    let settle = Instant::now();
    while owners.iter().any(|w| w.strong_count() != 0) && settle.elapsed() < Duration::from_secs(3)
    {
        std::thread::sleep(Duration::from_millis(10));
    }
    let retained = owners.iter().filter(|w| w.strong_count() != 0).count();
    let final_process = process_sample();
    std::fs::write(base.join("playback-without-window.json"), serde_json::to_vec_pretty(&serde_json::json!({
        "viewport":[1024,576],"input":"generated 480x270 local MPEG-4","initial":initial,
        "cycles":samples,"final_process":final_process,"retained_sampled_frames":retained,
        "scope":"identical CPU playback pipeline; no app/window renderer, atlas, draw or upload; no allocator trim"
    })).unwrap()).unwrap();
    assert_eq!(retained, 0);
}
