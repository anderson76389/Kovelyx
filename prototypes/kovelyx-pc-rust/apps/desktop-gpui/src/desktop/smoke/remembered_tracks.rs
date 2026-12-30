use super::*;
use crate::Panel;

const TITLE: &str = "tt0000001";

fn clip(root: &Path, reverse: bool) -> Vec<u8> {
    let path = root.join(if reverse {
        "changed-source.mp4"
    } else {
        "initial-source.mp4"
    });
    let captions_at = |name| root.join(name);
    let english = captions_at("english.srt");
    let french = captions_at("french.srt");
    std::fs::write(&english, "1\n00:00:00,000 --> 00:00:07,000\nEnglish fixture\n").unwrap();
    std::fs::write(&french, "1\n00:00:00,000 --> 00:00:07,000\nFrench fixture\n").unwrap();
    let mut ffmpeg = std::process::Command::new("ffmpeg");
    ffmpeg
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=s=160x90:r=8",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=660",
            "-i",
        ])
        .arg(&english)
        .arg("-i")
        .arg(&french)
        .args(if reverse {
            [
                "-map", "0:v", "-map", "2:a", "-map", "1:a", "-map", "4:s", "-map", "3:s",
            ]
        } else {
            [
                "-map", "0:v", "-map", "1:a", "-map", "2:a", "-map", "3:s", "-map", "4:s",
            ]
        })
        .args([
            "-t",
            "8",
            "-threads",
            "1",
            "-c:v",
            "mpeg4",
            "-c:a",
            "aac",
            "-c:s",
            "mov_text",
            "-movflags",
            "+faststart",
        ]);
    let langs = if reverse { ["fra", "eng"] } else { ["eng", "fra"] };
    for (i, lang) in langs.iter().enumerate() {
        ffmpeg
            .arg(format!("-metadata:s:a:{i}"))
            .arg(format!("language={lang}"));
        ffmpeg
            .arg(format!("-metadata:s:s:{i}"))
            .arg(format!("language={lang}"));
    }
    assert!(ffmpeg.arg(&path).status().unwrap().success());
    std::fs::read(path).unwrap()
}

fn press(app: &mut HeadlessAppContext, win: WindowHandle<Player>, key: &'static str) {
    app.update_window(win.into(), |_, w, cx| {
        let key = gpui::Keystroke::parse(key).unwrap();
        w.dispatch_keystroke(key.clone(), cx);
        w.dispatch_event(
            gpui::PlatformInput::KeyUp(gpui::KeyUpEvent { keystroke: key }),
            cx,
        );
        w.draw(cx).clear(cx);
    })
    .unwrap();
}

fn track_click(app: &mut HeadlessAppContext, win: WindowHandle<Player>, list: &'static str, index: usize) {
    crate::hud::track_fixture_bounds(list, index);
    app.update_window(win.into(), |_, w, cx| w.draw(cx).clear(cx))
        .unwrap();
    let bounds = crate::hud::track_fixture_bounds(list, index).expect("actual rendered player track row");
    click(
        app,
        win,
        f32::from(bounds.center().x),
        f32::from(bounds.center().y),
    );
}

fn launch(config: &Path, alternate: bool) -> (HeadlessAppContext, WindowHandle<Player>) {
    let mut app = HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        Arc::new(crate::assets::Assets),
        gpui_platform::current_headless_renderer,
    );
    app.update(|cx| crate::assets::load_fonts(cx));
    let config = config.to_owned();
    let win = app
        .open_window(size(px(1024.), px(576.)), move |w, cx| {
            cx.new(|cx| {
                let mut view = Player::new(w, cx);
                view.start_host(move || Host::configured(&config, "", ""), cx);
                view
            })
        })
        .unwrap();
    app.simulate_window_scale_factor_change(win.into(), 1.0);
    wait(&mut app, win, "ordinary Home/profile startup", |v: &Player| {
        v.desktop
            .as_ref()
            .is_some_and(|a| a.data.is_some() && !a.loading && !a.rails.is_empty())
    });
    action(&mut app, win, |v, cx| {
        let uri = nuvio_core::deep_link::build_meta_deep_link_url("movie", TITLE);
        v.receive_app_link(crate::launch::app_link(&uri).unwrap(), cx);
    });
    wait(
        &mut app,
        win,
        "provider Details ready",
        |v| matches!(&v.desktop.as_ref().unwrap().page, Page::Details(m) if m.id==TITLE),
    );
    action(&mut app, win, |v, cx| {
        let Page::Details(meta) = v.app().page.clone() else {
            panic!("no Details")
        };
        v.streams(meta, TITLE.into(), cx);
    });
    wait(
        &mut app,
        win,
        "ordinary catalog sources",
        |v| matches!(&v.desktop.as_ref().unwrap().page, Page::Streams{rows,..} if rows.len()==2),
    );
    play_variant(&mut app, win, alternate);
    wait(&mut app, win, "real frame and both embedded track types", |v| {
        v.output.frame.is_some()
            && v.output.playback.audio_tracks.len() == 2
            && v.output
                .playback
                .subtitle_tracks
                .iter()
                .filter(|t| !t.external)
                .count()
                == 2
    });
    (app, win)
}

fn play_variant(app: &mut HeadlessAppContext, win: WindowHandle<Player>, alternate: bool) {
    action(app, win, |v, cx| {
        let Page::Streams { meta, video, rows } = v.app().page.clone() else {
            panic!("no Streams")
        };
        let row = rows
            .into_iter()
            .find(|row| {
                services::network_source(row)
                    .is_some_and(|url| url.ends_with(if alternate { "/alternate.mp4" } else { "/clip.mp4" }))
            })
            .expect("exact requested variant");
        v.play_row(meta, video, (*row).clone(), cx);
    });
}
// Embedded track id and language as reported by the running decoder.
type SelectedTrack = Option<(String, String)>;

fn selected(v: &mut Player) -> (SelectedTrack, SelectedTrack) {
    let pick = |tracks: &[nuvio_core::MpvTrack]| {
        tracks
            .iter()
            .find(|t| t.selected && !t.external)
            .map(|t| (t.id.clone(), t.language.clone()))
    };
    (
        pick(&v.output.playback.audio_tracks),
        pick(&v.output.playback.subtitle_tracks),
    )
}

#[test]
#[ignore = "real native playback UI, generated media and SQLite; tools/verify-desktop.sh"]
fn real_desktop_explicit_embedded_tracks_survive_source_and_profile_reopen() {
    nuvio_player::mpv_ffi::init_linux_locale();
    let isolated = PathBuf::from(std::env::var_os("NUVIO_APP_SMOKE_DIR").expect("Use verify-desktop.sh"));
    let root = isolated.join("remembered-embedded-tracks");
    std::fs::create_dir_all(&root).unwrap();
    let config = root.join("config");
    std::fs::create_dir_all(&config).unwrap();
    let provider = Provider::serve_variants(clip(&root, false), Some(clip(&root, true)), false);
    {
        let host = Host::configured(&config, "", "").unwrap();
        let data = rt().block_on(host.select(1, "")).unwrap();
        data.set(crate::services::settings::AUDIO, "en");
        data.set(crate::services::settings::SUBTITLE, "en");
        data.set(crate::services::settings::SUBTITLE_USE_FORCED, false);
        rt().block_on(
            data.addons()
                .install(&data.client, &format!("{}/manifest.json", provider.base), true),
        )
        .unwrap();
    }
    let initial_ids = {
        let (mut app, win) = launch(&config, false);
        wait(&mut app, win, "default English tracks", |v| {
            v.output
                .playback
                .audio_tracks
                .iter()
                .any(|t| t.selected && t.language == "eng")
                && v.output
                    .playback
                    .subtitle_tracks
                    .iter()
                    .any(|t| t.selected && t.language == "eng")
        });
        press(&mut app, win, "b");
        wait(&mut app, win, "keyboard changed real audio decoder", |v| {
            v.output
                .playback
                .audio_tracks
                .iter()
                .any(|t| t.selected && t.language == "fra")
        });
        press(&mut app, win, "s");
        wait(&mut app, win, "Subtitles menu opened", |v| {
            v.panel == Some(Panel::Subtitles)
        });
        track_click(&mut app, win, "Languages", 2);
        // Existing fixture advertises an external caption. Select the first embedded
        // French row, never the download/caption row on the right.
        track_click(&mut app, win, "Subtitles", 0);
        // The panel stays open after a choice.
        press(&mut app, win, "escape");
        wait(&mut app, win, "pointer selected French embedded subtitles", |v| {
            v.output
                .playback
                .subtitle_tracks
                .iter()
                .any(|t| t.selected && !t.external && t.language == "fra")
        });
        let (audio, sub) = action(&mut app, win, |v, _| selected(v));
        let ids = (audio.unwrap().0, sub.unwrap().0);
        play_variant(&mut app, win, true);
        wait(
            &mut app,
            win,
            "same-window source handoff restored both moved track IDs",
            |v| {
                v.output.frame.is_some()
                    && v.output
                        .playback
                        .audio_tracks
                        .iter()
                        .any(|t| t.selected && t.language == "fra" && t.id != ids.0)
                    && v.output
                        .playback
                        .subtitle_tracks
                        .iter()
                        .any(|t| t.selected && !t.external && t.language == "fra" && t.id != ids.1)
            },
        );
        press(&mut app, win, "escape");
        wait(&mut app, win, "closed first decoder and profile window", |v| {
            v.commands.is_none()
        });
        ids
    };
    {
        let (mut app, win) = launch(&config, true);
        wait(
            &mut app,
            win,
            "actual restored French despite both positional IDs moving",
            |v| {
                v.output
                    .playback
                    .audio_tracks
                    .iter()
                    .any(|t| t.selected && t.language == "fra" && t.id != initial_ids.0)
                    && v.output
                        .playback
                        .subtitle_tracks
                        .iter()
                        .any(|t| t.selected && !t.external && t.language == "fra" && t.id != initial_ids.1)
            },
        );
        press(&mut app, win, "s");
        wait(&mut app, win, "Subtitles menu remains reachable", |v| {
            v.panel == Some(Panel::Subtitles)
        });
        track_click(&mut app, win, "Languages", 0);
        // The panel stays open after a choice.
        press(&mut app, win, "escape");
        wait(&mut app, win, "real explicit CC Off", |v| {
            v.output.playback.subtitle_tracks.iter().all(|t| !t.selected)
        });
        press(&mut app, win, "escape");
        wait(&mut app, win, "closed alternate decoder", |v| {
            v.commands.is_none()
        });
    }
    {
        let (mut app, win) = launch(&config, false);
        wait(
            &mut app,
            win,
            "explicit CC Off overrides global English after second reopen",
            |v| {
                v.output
                    .playback
                    .audio_tracks
                    .iter()
                    .any(|t| t.selected && t.language == "fra")
                    && v.output.playback.subtitle_tracks.iter().all(|t| !t.selected)
            },
        );
        action(&mut app, win, |v, _| {
            let data = v.app().data.as_ref().unwrap();
            let key = format!("player_track_preference|{TITLE}");
            let record = data
                .db
                .get_setting(&nuvio_storage::profile_setting_key(&key, data.profile))
                .unwrap()
                .unwrap();
            let choice: serde_json::Value = serde_json::from_str(&record).unwrap();
            assert_eq!(choice["subtitleType"], "DISABLED");
            assert!(choice["addonSubtitleUrl"].is_null());
            assert!(
                data.db
                    .get_setting(&nuvio_storage::profile_setting_key(&key, 2))
                    .unwrap()
                    .is_none()
            );
            assert!(
                data.db
                    .get_setting("player_track_preference|tt0000099")
                    .unwrap()
                    .is_none()
            );
        });
    }
}
