//! Tests that go from a media server in the settings to its title in the player.
use super::*;

pub(in crate::desktop) mod tests {
    pub(in crate::desktop) mod saved_provider_fixture {
        include!("media_server_saved_provider_fixture.rs");
    }

    use super::*;
    use crate::services::media_servers::ConnectionView;
    use gpui::{HeadlessAppContext, WindowHandle, px, size};
    use nuvio_engines::servers::{JELLYFIN_ID, models::ServerItemRef};

    impl Player {
        fn open_server_item(&mut self, reference: ServerItemRef, cx: &mut Context<Self>) {
            let Some(data) = self.app().data.clone() else {
                return;
            };
            self.job(
                async move {
                    let meta = data
                        .media_server_details(&reference.connection_id, &reference.item_id)
                        .await?;
                    let saved = data.is_saved(&meta.kind, &meta.id)?;
                    let detail = data.details_state(&meta)?;
                    Ok((meta, saved, detail))
                },
                cx,
                |v, (meta, saved, detail), cx| {
                    v.show_title(meta, saved, detail, true, cx);
                },
            )
        }
    }

    /// Signs in to a server of the test and shows it in the settings.
    fn connect(app: &mut HeadlessAppContext, window: WindowHandle<Player>, base: &str) -> ConnectionView {
        let data = act(app, window, |v, _| v.app().data.clone().unwrap());
        let done = data.connect_media_server(JELLYFIN_ID, base, "fixture-user", "local-password");
        let server = rt().block_on(done).unwrap();
        act(app, window, |v, cx| v.open_setting("Media servers", cx));
        wait(app, window, "connected server", |v| {
            !v.app().native_settings.servers.connections().is_empty()
        });
        server
    }

    fn act<R>(
        app: &mut HeadlessAppContext,
        window: WindowHandle<Player>,
        action: impl FnOnce(&mut Player, &mut Context<Player>) -> R,
    ) -> R {
        app.update_window(window.into(), |root, _, cx| {
            root.downcast::<Player>().ok().unwrap().update(cx, action)
        })
        .unwrap()
    }
    fn wait(
        app: &mut HeadlessAppContext,
        window: WindowHandle<Player>,
        label: &str,
        check: impl Fn(&mut Player) -> bool,
    ) {
        let start = Instant::now();
        loop {
            app.run_until_parked();
            if act(app, window, |v, _| check(v)) {
                return;
            }
            if start.elapsed() > Duration::from_secs(12) {
                let notice = act(app, window, |v, _| v.app().notice.clone());
                panic!("Native media server fixture did not reach {label}: {notice:?}");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    #[ignore = "run tools/verify-desktop.sh with generated media and real native rendering/decoding"]
    fn real_desktop_media_server_settings_to_player() {
        exercise_media_server_route(false);
    }

    #[test]
    #[ignore = "run tools/verify-desktop.sh with generated media and real native rendering"]
    fn real_desktop_media_server_download_click() {
        exercise_media_server_route(true);
    }

    #[test]
    #[ignore = "run tools/verify-desktop.sh with native offscreen rendering and isolated profiles"]
    fn real_desktop_private_server_search_to_details() {
        use gpui::{MouseButton, MouseDownEvent, MouseUpEvent, PlatformInput};
        use std::sync::atomic::Ordering;
        let base =
            std::path::PathBuf::from(std::env::var_os("NUVIO_APP_SMOKE_DIR").expect("Use verify-desktop.sh"));
        let root = base.join("native-private-search-profile");
        let fixture = services::media_servers::tests::Fixture::serve(Vec::new());
        let mut app = HeadlessAppContext::with_platform(
            gpui_platform::current_platform(true).text_system(),
            Arc::new(crate::assets::Assets),
            gpui_platform::current_headless_renderer,
        );
        app.update(|cx| crate::assets::load_fonts(cx));
        let win = app
            .open_window(size(px(1024.), px(576.)), move |w, cx| {
                cx.new(|cx| {
                    let mut v = Player::new(w, cx);
                    v.start_host(move || Host::configured(&root, "", ""), cx);
                    v
                })
            })
            .unwrap();
        wait(&mut app, win, "selected profile", |v| {
            v.app().data.is_some() && !v.app().loading
        });
        connect(&mut app, win, &fixture.base);
        act(&mut app, win, |v, cx| v.section(Section::Search, cx));
        wait(&mut app, win, "main Search", |v| !v.app().loading);
        act(&mut app, win, |v, cx| {
            v.app().fields.search = "delayed title".into();
            v.on_query_edit(cx);
        });
        app.run_until_parked();
        app.advance_clock(Duration::from_millis(350));
        wait(&mut app, win, "first query actually sent", |_| {
            fixture.search_hits.load(Ordering::Relaxed) == 1
        });
        act(&mut app, win, |v, cx| {
            v.app().fields.search = "missing title".into();
            v.on_query_edit(cx);
        });
        app.run_until_parked();
        app.advance_clock(Duration::from_millis(350));
        wait(&mut app, win, "superseding query reached server", |v| {
            fixture.search_hits.load(Ordering::Relaxed) == 2 && !v.app().loading
        });
        assert!(!act(&mut app, win, |v, _| v
            .app()
            .searches
            .iter()
            .any(|q| q == "delayed title")));

        act(&mut app, win, |v, cx| {
            v.app().fields.search = "private movie".into();
            v.on_query_edit(cx);
        });
        app.run_until_parked();
        app.advance_clock(Duration::from_millis(350));
        wait(&mut app, win, "accepted private search result", |v| {
            fixture.search_hits.load(Ordering::Relaxed) == 3
                && !v.app().loading
                && v.app().searches.iter().any(|q| q == "private movie")
        });
        app.update_window(win.into(), |_, w, cx| {
            w.simulate_mouse_move(gpui::point(px(1000.), px(551.)), cx);
        })
        .unwrap();
        wait(&mut app, win, "unobstructed search result", |v| {
            !v.app().nav_hovered
        });
        // The sidebar still covers the result until it glided back.
        app.update_window(win.into(), |_, w, cx| w.draw(cx).clear(cx))
            .unwrap();
        app.advance_clock(Duration::from_secs(1));
        super::super::catalog::SEARCH_RESULT.set(None);
        app.update_window(win.into(), |_, w, cx| w.draw(cx).clear(cx))
            .unwrap();
        let bounds = super::super::catalog::SEARCH_RESULT
            .get()
            .expect("private native card rendered");
        let position = gpui::point(
            bounds.left() + bounds.size.width * 0.5,
            bounds.top() + bounds.size.height * 0.5,
        );
        app.update_window(win.into(), |_, w, cx| {
            w.simulate_mouse_move(position, cx);
            w.draw(cx).clear(cx);
            w.dispatch_event(
                PlatformInput::MouseDown(MouseDownEvent {
                    button: MouseButton::Left,
                    position,
                    modifiers: Default::default(),
                    click_count: 1,
                    first_mouse: false,
                }),
                cx,
            );
            w.dispatch_event(
                PlatformInput::MouseUp(MouseUpEvent {
                    button: MouseButton::Left,
                    position,
                    modifiers: Default::default(),
                    click_count: 1,
                }),
                cx,
            );
        })
        .unwrap();
        wait(&mut app, win, "private Details after pointer click", |v| {
            matches!(&v.app().page, Page::Details(m) if m.name == "Native server fixture"
                && ServerItemRef::parse(Some(&m.id)).is_some_and(|r| r.item_id == "fixture-movie"))
        });
    }

    fn exercise_media_server_route(download: bool) {
        nuvio_player::mpv_ffi::init_linux_locale();
        let base =
            std::path::PathBuf::from(std::env::var_os("NUVIO_APP_SMOKE_DIR").expect("Use verify-desktop.sh"));
        let root = base.join(if download {
            "native-server-download-profile"
        } else {
            "native-server-profile"
        });
        if download {
            assert!(services::app_data_root().unwrap().starts_with(&base));
        }
        let fixture =
            services::media_servers::tests::Fixture::serve(std::fs::read(base.join("clip.mp4")).unwrap());
        let mut app = HeadlessAppContext::with_platform(
            gpui_platform::current_platform(true).text_system(),
            Arc::new(crate::assets::Assets),
            gpui_platform::current_headless_renderer,
        );
        app.update(|cx| crate::assets::load_fonts(cx));
        let win = app
            .open_window(size(px(1024.), px(576.)), move |w, cx| {
                cx.new(|cx| {
                    let mut view = Player::new(w, cx);
                    view.start_host(move || Host::configured(&root, "", ""), cx);
                    view
                })
            })
            .unwrap();
        app.simulate_window_scale_factor_change(win.into(), 1.0);
        wait(&mut app, win, "profile", |v| {
            v.app().data.is_some() && !v.app().loading
        });
        let server = connect(&mut app, win, &fixture.base);
        app.update_window(win.into(), |_, w, cx| w.draw(cx).clear(cx))
            .unwrap();
        let screenshot = app.capture_screenshot(win.into()).unwrap();
        assert_eq!(screenshot.dimensions(), (1024, 576));
        if !download {
            screenshot.save(base.join("media-servers.png")).unwrap();
        }
        let data = act(&mut app, win, |v, _| v.app().data.clone().unwrap());
        let shelf = data.server_shelf(&server.id, &server.libraries[0].id, 0);
        let title = rt().block_on(shelf).unwrap().titles[0].id.clone();
        act(&mut app, win, |v, cx| {
            v.open_server_item(ServerItemRef::parse(Some(&title)).unwrap(), cx);
        });
        wait(
            &mut app,
            win,
            "server details",
            |v| matches!(&v.app().page,Page::Details(meta) if meta.name=="Native server fixture"),
        );
        act(&mut app, win, |v, cx| {
            let Page::Details(meta) = v.app().page.clone() else {
                panic!()
            };
            v.streams(meta.clone(), meta.id.clone(), cx);
        });
        wait(
            &mut app,
            win,
            "server streams",
            |v| matches!(&v.app().page,Page::Streams{rows,..} if !rows.is_empty()),
        );
        if download {
            use crate::desktop::streams::TEST_DOWNLOAD_ITEM;
            use gpui::{MouseButton, MouseDownEvent, MouseUpEvent, PlatformInput};
            act(&mut app, win, |v, cx| {
                v.app().stream_menu = Some(0);
                cx.notify();
            });
            TEST_DOWNLOAD_ITEM.set(None);
            app.update_window(win.into(), |_, w, cx| w.draw(cx).clear(cx))
                .unwrap();
            let bounds = TEST_DOWNLOAD_ITEM.get().expect("Rendered original-file action");
            let position = gpui::point(
                bounds.left() + bounds.size.width * 0.5,
                bounds.top() + bounds.size.height * 0.5,
            );
            app.capture_screenshot(win.into())
                .unwrap()
                .save(base.join("server-download-action.png"))
                .unwrap();
            app.update_window(win.into(), |_, w, cx| {
                w.simulate_mouse_move(position, cx);
                w.draw(cx).clear(cx);
                w.dispatch_event(
                    PlatformInput::MouseDown(MouseDownEvent {
                        button: MouseButton::Left,
                        position,
                        click_count: 1,
                        modifiers: Default::default(),
                        first_mouse: false,
                    }),
                    cx,
                );
                w.dispatch_event(
                    PlatformInput::MouseUp(MouseUpEvent {
                        button: MouseButton::Left,
                        position,
                        click_count: 1,
                        modifiers: Default::default(),
                    }),
                    cx,
                );
            })
            .unwrap();
            wait(&mut app, win, "saved original file", |v| {
                let mut items = v.app().download_queue.items.iter();
                items.any(|item| item.status == nuvio_core::downloads::DownloadStatus::Completed)
            });
            assert!(act(&mut app, win, |v, _| v.commands.is_none()));
            act(&mut app, win, |v, cx| v.open_downloads(cx));
            wait(&mut app, win, "Downloads lists the original file", |v| {
                let a = v.app();
                matches!(
                    a.page,
                    Page::LibraryExtras(crate::desktop::library::Screen::Downloads(None))
                ) && a
                    .download_queue
                    .items
                    .iter()
                    .any(|item| item.title == "Native server fixture")
            });
            app.update_window(win.into(), |_, w, cx| w.draw(cx).clear(cx))
                .unwrap();
            app.capture_screenshot(win.into())
                .unwrap()
                .save(base.join("server-download-completed.png"))
                .unwrap();
            return;
        }
        act(&mut app, win, |v, cx| {
            let Page::Streams { meta, video, rows } = v.app().page.clone() else {
                panic!()
            };
            v.play_row(meta, video, (*rows[0]).clone(), cx);
        });
        wait(&mut app, win, "decoded server frames", |v| {
            v.output.frame.is_some() && v.output.playback.position_ms > 0
        });
        act(&mut app, win, |v, cx| {
            v.stop(cx);
            v.open_setting("Media servers", cx);
            v.remove_server(server.id.clone(), cx);
        });
        wait(&mut app, win, "removed server", |v| {
            v.app().native_settings.servers.connections().is_empty()
        });
    }
}
