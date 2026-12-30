//! Exercise the real Player render tree with a controlled paused frame and state.
//! This draws into GPUI's actual offscreen renderer; it does not test a compositor.
use super::*;
use gpui::{HeadlessAppContext, RenderImage};
use image::{Frame, Rgba, RgbaImage};
use nuvio_core::PlayerPlaybackSnapshot;
use std::{path::PathBuf, sync::Arc};

#[test]
#[ignore = "requires a working headless Vulkan adapter and real font system"]
fn capture_release_hud_states() {
    let folder = std::env::var_os("NUVIO_HUD_CAPTURE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("target/headless-hud"));
    std::fs::create_dir_all(&folder).unwrap();
    let platform = gpui_platform::current_platform(true);
    for width in [1024_u32, 1440, 768, 640, 480] {
        let height = width * 9 / 16;
        let mut fixture = HeadlessAppContext::with_platform(
            platform.text_system(),
            Arc::new(assets::Assets),
            gpui_platform::current_headless_renderer,
        );
        fixture.update(|cx| assets::load_fonts(cx));
        let (connection, commands) = player::fixture_connection();
        let win = fixture
            .open_window(size(px(width as f32), px(height as f32)), |win, cx| {
                cx.new(|cx| {
                    let mut player = Player::new(win, cx);
                    player.title = "gpui-test.mkv".into();
                    player.commands = Some(connection);
                    player.output.playback = Arc::new(PlayerPlaybackSnapshot {
                        position_ms: 5000,
                        buffered_position_ms: 5000,
                        duration_ms: 20000,
                        paused: true,
                        speed: 1.,
                        volume_level: 1.,
                        ..Default::default()
                    });
                    // Same neutral solid displayed by the release fixture. GPUI images carry BGRA.
                    let pixels = RgbaImage::from_pixel(480, 270, Rgba([92, 80, 68, 255]));
                    player.output.frame = Some(Arc::new(RenderImage::new([Frame::new(pixels)])));
                    if width == 480 {
                        player.pip = Some(win.window_handle());
                    }
                    player
                })
            })
            .unwrap();
        fixture.simulate_window_scale_factor_change(win.into(), 1.0);
        fixture.run_until_parked();
        fixture
            .update_window(win.into(), |_, window, cx| window.draw(cx).clear(cx))
            .unwrap();
        let image = fixture.capture_screenshot(win.into()).unwrap();
        assert_eq!(image.dimensions(), (width, height));
        image.save(folder.join(format!("gpui-{width}.png"))).unwrap();
        if width == 1024 {
            // Dispatch through GPUI's focused window, not directly to Player::key.
            let mut press = |key| {
                fixture
                    .update_window(win.into(), |_, window, cx| {
                        window.dispatch_keystroke(gpui::Keystroke::parse(key).unwrap(), cx);
                        window.draw(cx).clear(cx);
                    })
                    .unwrap();
            };
            press("a");
            press("down");
            assert!(matches!(commands.try_recv(), Ok(Command::StepAudio(true))));
            press("escape");
            press("`");
            press("up");
            assert!(matches!(commands.try_recv(), Ok(Command::Speed(speed)) if speed == 0.75));
            press("escape");
            press("ctrl-h");
            assert!(commands.try_recv().is_err());
            for key in ["v", "g", "h", "b"] {
                press(key);
            }
            assert!(matches!(
                commands.try_recv(),
                Ok(Command::ToggleSubtitleVisibility)
            ));
            assert!(matches!(commands.try_recv(), Ok(Command::SubtitleDelayBy(-100))));
            assert!(matches!(commands.try_recv(), Ok(Command::SubtitleDelayBy(100))));
            assert!(matches!(commands.try_recv(), Ok(Command::StepAudio(true))));
            for key in ["j", "shift-l", "up", "down"] {
                press(key);
            }
            assert!(matches!(commands.try_recv(), Ok(Command::SeekBy(-10_000))));
            assert!(matches!(commands.try_recv(), Ok(Command::SeekTo(6_000))));
            // At 100 % the up key sends nothing: only the slider goes above it.
            assert!(matches!(commands.try_recv(), Ok(Command::Volume(level)) if level == 0.95));
            // One click pauses after the time a second one could take; two change fullscreen.
            let mut click = |count| {
                let (button, position) = (gpui::MouseButton::Left, gpui::point(px(512.), px(200.)));
                fixture
                    .update_window(win.into(), |_, window, cx| {
                        window.simulate_mouse_move(position, cx);
                        window.draw(cx).clear(cx);
                        window.dispatch_event(
                            gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                                button,
                                position,
                                modifiers: Default::default(),
                                click_count: count,
                                first_mouse: false,
                            }),
                            cx,
                        );
                        window.dispatch_event(
                            gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                                button,
                                position,
                                modifiers: Default::default(),
                                click_count: count,
                            }),
                            cx,
                        );
                        window.is_fullscreen()
                    })
                    .unwrap()
            };
            let windowed = click(1);
            assert!(commands.try_recv().is_err());
            assert_ne!(click(2), windowed);
            assert_eq!(click(2), windowed);
            click(1);
            fixture.run_until_parked();
            fixture.advance_clock(std::time::Duration::from_millis(230));
            fixture.run_until_parked();
            assert!(matches!(commands.try_recv(), Ok(Command::Toggle)));
            assert!(commands.try_recv().is_err());
        }
        if matches!(width, 1024 | 640) {
            fixture.update(|cx| {
                win.update(cx, |view, _, cx| {
                    view.output.frame = None;
                    view.output.error = Some("Could not play this file or stream.");
                    cx.notify();
                })
                .unwrap()
            });
            fixture
                .update_window(win.into(), |_, window, cx| window.draw(cx).clear(cx))
                .unwrap();
            fixture
                .capture_screenshot(win.into())
                .unwrap()
                .save(folder.join(format!("gpui-error-{width}.png")))
                .unwrap();
            if width == 640 {
                fixture
                    .update_window(win.into(), |_, window, cx| {
                        window.simulate_mouse_move(gpui::point(px(320.), px(228.)), cx);
                        window.draw(cx).clear(cx);
                    })
                    .unwrap();
                let hover = fixture.capture_screenshot(win.into()).unwrap();
                assert_eq!(hover.get_pixel(215, 228).0, [255, 255, 255, 255]);
                hover.save(folder.join("gpui-error-hover-640.png")).unwrap();
            }
            fixture
                .update_window(win.into(), |_, window, cx| {
                    if width == 640 {
                        // Center of the release Go back button at 640×360.
                        let position = gpui::point(px(320.), px(228.));
                        window.simulate_mouse_move(position, cx);
                        window.dispatch_event(
                            gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                                button: gpui::MouseButton::Left,
                                position,
                                modifiers: Default::default(),
                                click_count: 1,
                                first_mouse: false,
                            }),
                            cx,
                        );
                        window.dispatch_event(
                            gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                                button: gpui::MouseButton::Left,
                                position,
                                modifiers: Default::default(),
                                click_count: 1,
                            }),
                            cx,
                        );
                    } else {
                        window.dispatch_keystroke(gpui::Keystroke::parse("escape").unwrap(), cx);
                    }
                })
                .unwrap();
            fixture.update(|cx| {
                let player = win.read(cx).unwrap();
                assert!(player.output.error.is_none() && player.commands.is_none());
            });
        }
    }
}
