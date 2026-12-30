use super::*;

fn stamp(ms: u64) -> String {
    format!(
        "{:02}:{:02}:{:02},{:03}",
        ms / 3_600_000,
        ms / 60_000 % 60,
        ms / 1000 % 60,
        ms % 1000
    )
}

#[test]
#[ignore = "real native CC control, FFmpeg and libmpv; run tools/verify-desktop.sh"]
fn real_desktop_local_cc_auto_sync() {
    nuvio_player::mpv_ffi::init_linux_locale();
    let scratch =
        PathBuf::from(std::env::var_os("NUVIO_APP_SMOKE_DIR").expect("Use tools/verify-desktop.sh"));
    let root = scratch.join("cc-autosync");
    std::fs::create_dir_all(&root).unwrap();
    let reference = root.join("embedded.srt");
    let late = root.join("additional.srt");
    let invalid = root.join("invalid.srt");
    let clip = root.join("occurrence.mp4");
    let mut time = 0u64;
    let starts = (0..60)
        .map(|i| {
            time += 5_000 + (i * 7_919 + 3_301) % 7_000;
            time
        })
        .collect::<Vec<_>>();
    let limit = starts[59] + 8_000;
    let srt = |shift, text: &str| {
        starts
            .iter()
            .enumerate()
            .map(|(i, time)| {
                format!(
                    "{}\n{} --> {}\n{} {}\n\n",
                    i + 1,
                    stamp(time + shift),
                    stamp(time + shift + 3_800),
                    text,
                    i + 1
                )
            })
            .collect::<String>()
    };
    let original = srt(2_000, "Selected dialogue");
    std::fs::write(&reference, srt(0, "Embedded reference")).unwrap();
    std::fs::write(&late, &original).unwrap();
    std::fs::write(&invalid, "not a timed subtitle").unwrap();
    assert!(
        std::process::Command::new("ffmpeg")
            .args(["-y", "-loglevel", "error", "-f", "lavfi", "-i"])
            .arg(format!("color=black:s=128x72:r=1:d={}", limit as f64 / 1000.))
            .arg("-i")
            .arg(&reference)
            .args([
                "-map",
                "0:v",
                "-map",
                "1:s",
                "-c:v",
                "mpeg4",
                "-c:s",
                "mov_text",
                "-metadata:s:s:0",
                "language=eng",
                "-movflags",
                "+faststart"
            ])
            .arg(&clip)
            .status()
            .unwrap()
            .success()
    );

    let prepared = super::super::caption_sync::prepare(&clip, &late, rt().handle()).unwrap();
    let output = std::fs::read_to_string(prepared.file.path()).unwrap();
    let cues = nuvio_player::autosync::parse_subtitle_cues(&output, Some("timed.srt"));
    assert_eq!(cues.len(), starts.len());
    for (i, cue) in cues.iter().enumerate() {
        assert!((cue.start_time_ms - starts[i] as i64).abs() <= 20, "{cue:?}");
        assert!(
            (cue.end_time_ms - (starts[i] + 3_800) as i64).abs() <= 20,
            "{cue:?}"
        );
        assert_eq!(cue.text, format!("Selected dialogue {}", i + 1));
    }

    let data = rt()
        .block_on(Host::configured(&root, "", "").unwrap().select(1, ""))
        .unwrap();
    let key = nuvio_storage::profile_setting_key("subtitle_delay_ms|sentinel", data.profile);
    data.db.set_setting(&key, "700").unwrap();
    let mut app = HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        Arc::new(crate::assets::Assets),
        gpui_platform::current_headless_renderer,
    );
    app.update(|cx| crate::assets::load_fonts(cx));
    let win = app
        .open_window(size(px(1024.), px(576.)), move |w, cx| {
            cx.new(|cx| {
                let mut player = Player::new(w, cx);
                player.start_host(move || Host::configured(&root, "", ""), cx);
                player
            })
        })
        .unwrap();
    app.simulate_window_scale_factor_change(win.into(), 1.);
    wait(&mut app, win, "selected profile", |v| {
        v.desktop.as_ref().is_some_and(|a| a.data.is_some())
    });
    action(&mut app, win, |v, cx| v.open(clip.to_str().unwrap(), cx));
    wait(&mut app, win, "real MP4 frame and embedded track", |v| {
        v.output.frame.is_some() && v.output.playback.subtitle_tracks.iter().any(|t| !t.external)
    });
    action(&mut app, win, |v, _| {
        let id = v
            .output
            .playback
            .subtitle_tracks
            .iter()
            .find(|t| !t.external)
            .unwrap()
            .id
            .parse()
            .unwrap();
        v.send(crate::player::Command::Subtitle(id));
        v.send(crate::player::Command::SubtitleDelayBy(100));
        v.local_sync.fixture_pick = Some(late.clone());
    });
    wait(&mut app, win, "manual subtitle track/offset", |v| {
        v.output.subtitle_delay_ms == 100
            && v.output
                .playback
                .subtitle_tracks
                .iter()
                .any(|t| !t.external && t.selected)
    });
    app.update_window(win.into(), |_, w, cx| {
        w.dispatch_keystroke(gpui::Keystroke::parse("s").unwrap(), cx);
        w.draw(cx).clear(cx);
    })
    .unwrap();
    // The button sits below the style controls of a column that scrolls.
    action(&mut app, win, |v, cx| v.pick_local_sync(cx));
    wait(
        &mut app,
        win,
        "libmpv accepted and selected the aligned SRT",
        |v| {
            v.output
                .playback
                .subtitle_tracks
                .iter()
                .any(|t| t.external && t.selected && t.label.contains("Aligned local SRT"))
                && v.local_sync.message == Some("Aligned to embedded subtitle timing.")
                && v.output.subtitle_delay_ms == 100
        },
    );
    shot(&mut app, win, &scratch, "local-cc-aligned");
    action(&mut app, win, |v, _| v.local_sync.fixture_pick = Some(invalid));
    action(&mut app, win, |v, cx| v.pick_local_sync(cx));
    wait(
        &mut app,
        win,
        "invalid SRT leaves active track and manual offset alone",
        |v| {
            v.local_sync.message == Some("The selected file is not a supported SRT.")
                && v.output
                    .playback
                    .subtitle_tracks
                    .iter()
                    .any(|t| t.external && t.selected && t.label.contains("Aligned local SRT"))
                && v.output.subtitle_delay_ms == 100
        },
    );
    // With a profile only an add-on's subtitle has its lines read, as in the release. A player
    // without one reads those of the aligned file.
    let win = app
        .open_window(size(px(1024.), px(576.)), |w, cx| cx.new(|cx| Player::new(w, cx)))
        .unwrap();
    app.simulate_window_scale_factor_change(win.into(), 1.);
    action(&mut app, win, |v, cx| v.open(clip.to_str().unwrap(), cx));
    wait(&mut app, win, "the same MP4 without a profile", |v| {
        v.output.frame.is_some() && v.output.playback.subtitle_tracks.iter().any(|t| !t.external)
    });
    app.update_window(win.into(), |_, w, cx| {
        w.dispatch_keystroke(gpui::Keystroke::parse("s").unwrap(), cx);
        w.draw(cx).clear(cx);
    })
    .unwrap();
    action(&mut app, win, |v, cx| {
        v.local_sync.fixture_pick = Some(late.clone());
        v.pick_local_sync(cx)
    });
    wait(&mut app, win, "the aligned SRT without a profile", |v| {
        let mut tracks = v.output.playback.subtitle_tracks.iter();
        tracks.any(|t| t.external && t.selected && t.label.contains("Aligned local SRT"))
    });
    // Pause at a deterministic audible marker and select the nearest caption line.
    let marker = starts[0] as i64 + 1_300;
    action(&mut app, win, |v, _| {
        v.send(crate::player::Command::SetPaused(true));
        v.send(crate::player::Command::SeekTo(marker));
    });
    wait(&mut app, win, "paused at subtitle cue marker", |v| {
        v.output.playback.paused && (v.output.playback.position_ms - marker).abs() <= 400
    });
    app.update_window(win.into(), |_, w, cx| w.draw(cx).clear(cx))
        .unwrap();
    // The buttons sit below the style controls of a column that scrolls.
    action(&mut app, win, |v, _| {
        v.send(crate::player::Command::CaptureSubtitleCue)
    });
    wait(&mut app, win, "nearest external caption cues appear", |v| {
        v.output.subtitle_cue_capture.as_ref().is_some_and(|c| {
            c.cues
                .first()
                .is_some_and(|cue| cue.text == "Selected dialogue 1")
        })
    });
    let (captured, expected) = action(&mut app, win, |v, _| {
        let c = v.output.subtitle_cue_capture.as_ref().unwrap();
        (c.id, c.cues[0].delay(c.at_ms))
    });
    assert!(expected > 100 && expected <= 1_500);
    shot(&mut app, win, &scratch, "local-cc-manual-cue-capture");
    // Selecting a line requests the same absolute delay as the release's cue action.
    action(&mut app, win, |v, _| {
        v.send(crate::player::Command::ApplySubtitleCue(captured, 0))
    });
    wait(&mut app, win, "real libmpv delay, still paused", |v| {
        v.output.subtitle_delay_ms == expected
            && v.output.subtitle_cue_capture.is_none()
            && v.output.playback.paused
    });
    action(&mut app, win, |v, _| {
        v.send(crate::player::Command::ResetSubtitleDelay);
        v.send(crate::player::Command::ApplySubtitleCue(captured, 0));
    });
    wait(
        &mut app,
        win,
        "stale captured row does not apply after reset",
        |v| v.output.subtitle_delay_ms == 0,
    );
    assert_eq!(std::fs::read_to_string(late).unwrap(), original);
    assert_eq!(
        std::fs::read_to_string(reference).unwrap(),
        srt(0, "Embedded reference")
    );
    assert_eq!(data.db.get_setting(&key).unwrap().as_deref(), Some("700"));
}
