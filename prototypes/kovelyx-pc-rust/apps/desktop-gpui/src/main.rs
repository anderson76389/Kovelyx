//! Native Nuvio desktop application. A media argument opens the standalone player.
#![cfg_attr(
    all(target_os = "windows", not(debug_assertions), not(test)),
    windows_subsystem = "windows"
)]
mod assets;
mod close_to_tray;
mod desktop;
mod floating;
mod hold_speed;
mod hud;
#[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
mod hud_capture;
mod instance;
mod keep_awake;
mod launch;
mod locale;
mod locale_format;
mod main_window_state;
#[cfg(target_os = "linux")]
mod menu_entry;
mod player;
mod player_volume;
mod pointer;
mod presentation;
mod render_metrics;
mod services;
#[cfg(target_os = "linux")]
mod shared_video;
mod shortcuts;
mod title_bar;
mod ui_scale;
mod video_surface;

use gpui::{
    AnyWindowHandle, App, Bounds, Context, ExternalPaths, FocusHandle, PathPromptOptions, Task, Window,
    WindowBounds, WindowKind, WindowOptions, prelude::*, px, size,
};
use player::{Command, Output};
use std::time::{Duration, Instant};

const TITLE: &str = "Kovelyx-Essai";
/// What a Linux desktop knows the window by, and the name of its entry in the menu.
const APP_ID: &str = "io.github.anderson76389.KovelyxEssai";
/// How long the player's controls stay after the last sign of the pointer.
const SHOWN: Duration = Duration::from_millis(3_500);

fn main() -> std::process::ExitCode {
    let launch = match launch::parse(std::env::args_os().skip(1)) {
        Ok(launch::Launch::Help) => {
            #[cfg(all(target_os = "windows", not(debug_assertions), not(test)))]
            cli_console::prepare(cli_console::STD_OUTPUT_HANDLE);
            println!(
                "kovelyx-essai [FILE | HTTP(S) URL]\nkovelyx-essai --open-uri <NUVIO LINK>\nO open   Space pause   ←/→ seek   ↑/↓ volume   M mute   A audio   S subtitles   I info   P picture-in-picture   F11 fullscreen   Esc back"
            );
            return std::process::ExitCode::SUCCESS;
        }
        Ok(input) => input,
        Err(message) => {
            #[cfg(all(target_os = "windows", not(debug_assertions), not(test)))]
            cli_console::prepare(cli_console::STD_ERROR_HANDLE);
            eprintln!("{message}");
            return std::process::ExitCode::from(2);
        }
    };
    #[cfg(target_os = "linux")]
    {
        nuvio_player::mpv_ffi::init_linux_locale();
        if ["DISPLAY", "WAYLAND_DISPLAY", "WAYLAND_SOCKET"]
            .iter()
            .all(|name| std::env::var_os(name).is_none_or(|v| v.is_empty()))
        {
            eprintln!("Nuvio needs an X11 or Wayland display.");
            return std::process::ExitCode::FAILURE;
        }
    }

    let (sender, mut events) = tokio::sync::mpsc::unbounded_channel();
    if let launch::Launch::App(link) = &launch
        && let Ok(root) = services::app_data_root()
    {
        let link = link.as_ref().and_then(|_| std::env::args().next_back());
        let sender = sender.clone();
        let woken = move |link: Option<String>| {
            let _ = sender.send(link.and_then(|link| launch::app_link(&link)));
        };
        if !instance::claim(&root, link.as_deref(), Box::new(woken)) {
            return std::process::ExitCode::SUCCESS;
        }
        // The release's own log, with its folder and what it leaves out.
        nuvio_gpui_tracking::logging::init();
        #[cfg(target_os = "linux")]
        menu_entry::install(APP_ID);
    }

    let failed = std::sync::Arc::new(StartupStatus::default());
    let opening_failed = failed.clone();
    let app = ui_scale::application().with_assets(assets::Assets);
    app.on_open_urls(move |urls| {
        if let Some(link) = urls.iter().rev().take(32).find_map(|u| launch::app_link(u)) {
            let _ = sender.send(Some(link));
        }
    });
    app.run(move |cx: &mut App| {
        assets::load_branding(cx);
        let placement = if matches!(launch, launch::Launch::App(_)) {
            services::app_data_root()
                .ok()
                .map(|root| root.join("gpui-window-state.json"))
        } else {
            None
        };
        let tray = matches!(launch, launch::Launch::App(_));
        cx.on_app_quit(|_| {
            instance::release();
            async {}
        })
        .detach();
        let opening = open_main_window(cx, launch, services::Host::open, placement);
        if tray {
            close_to_tray::start(cx);
        }
        cx.spawn(async move |cx| {
            let Some(window) = finish_main_opening(opening.await, &opening_failed, cx) else {
                return;
            };
            while let Some(link) = events.recv().await {
                let host = window.update(cx, |v, w, cx| {
                    if let Some(link) = link {
                        v.receive_app_link(link, cx)
                    }
                    if !v.launch_ready() {
                        return None;
                    }
                    w.activate_window();
                    video_surface::host(w)
                });
                let Ok(_host) = host else { break };
                // It may be hidden, which GPUI knows nothing of.
                #[cfg(windows)]
                if let Some(host) = _host {
                    instance::show(host);
                }
            }
        })
        .detach();
        cx.activate(true);
    });
    #[cfg(target_os = "linux")]
    {
        player::settle();
        gpui_renderer_wgpu::settle::settle(std::time::Duration::from_secs(1));
    }
    desktop::settle_accounts();
    failed.exit_code()
}

// A Windows GUI-subsystem release must not create a console during ordinary
// desktop/media/deep-link startup. Explicit CLI help/errors can use the current
// redirected stream or attach to an *existing* parent console, never create one.
#[cfg(all(target_os = "windows", not(debug_assertions), not(test)))]
mod cli_console {
    type Handle = *mut core::ffi::c_void;
    const STD_INPUT_HANDLE: u32 = (-10_i32) as u32;
    pub const STD_OUTPUT_HANDLE: u32 = (-11_i32) as u32;
    pub const STD_ERROR_HANDLE: u32 = (-12_i32) as u32;
    const ATTACH_PARENT_PROCESS: u32 = u32::MAX;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetStdHandle(kind: u32) -> Handle;
        fn SetStdHandle(kind: u32, handle: Handle) -> i32;
        fn AttachConsole(process_id: u32) -> i32;
    }

    fn valid(handle: Handle) -> bool {
        !handle.is_null() && handle as isize != -1
    }

    pub fn prepare(output: u32) {
        // Only called by the early CLI paths, before GPUI or application data.
        // A valid redirected destination already works: preserve it unchanged.
        // SAFETY: These Win32 calls take fixed standard-handle identifiers and
        // borrow the current process's handles, without closing or dereferencing them.
        unsafe {
            if valid(GetStdHandle(output)) {
                return;
            }
            let saved = [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE]
                .map(|kind| (kind, GetStdHandle(kind)));
            if AttachConsole(ATTACH_PARENT_PROCESS) != 0 {
                // AttachConsole may replace standard handles. Preserve inherited
                // redirections on the other streams; never close those handles.
                for (kind, handle) in saved {
                    if valid(handle) {
                        let _ = SetStdHandle(kind, handle);
                    }
                }
            }
        }
    }
}

#[derive(Default)]
struct StartupStatus(std::sync::atomic::AtomicBool);

impl StartupStatus {
    fn fail(&self) {
        self.0.store(true, std::sync::atomic::Ordering::Release);
    }

    fn exit_code(&self) -> std::process::ExitCode {
        if self.0.load(std::sync::atomic::Ordering::Acquire) {
            std::process::ExitCode::FAILURE
        } else {
            std::process::ExitCode::SUCCESS
        }
    }
}

fn finish_main_opening(
    opening: Result<gpui::WindowHandle<Player>, String>,
    status: &StartupStatus,
    cx: &mut gpui::AsyncApp,
) -> Option<gpui::WindowHandle<Player>> {
    match opening {
        Ok(window) => Some(window),
        Err(error) => {
            status.fail();
            eprintln!("Could not open Nuvio: {error}");
            cx.update(|cx| cx.quit());
            None
        }
    }
}

// Production and the native offscreen fixture take the same window and
// content path. Only the storage factory differs, never the default CLI.
fn open_main_window<F>(
    cx: &mut App,
    launch: launch::Launch,
    open_host: F,
    state_file: Option<std::path::PathBuf>,
) -> impl Future<Output = Result<gpui::WindowHandle<Player>, String>> + use<F>
where
    F: FnOnce() -> services::Result<services::Host> + Send + 'static,
{
    assets::load_fonts(cx);
    locale::initialize(cx);
    let saved = state_file
        .filter(|_| matches!(launch, launch::Launch::App(_)))
        .map(|path| main_window_state::WindowStore::for_app(path, cx));
    let (bounds, display_id, min_size) = saved.as_ref().map_or_else(
        || {
            (
                WindowBounds::centered(None, size(px(1024.), px(576.)), cx),
                None,
                size(px(420.), px(260.)),
            )
        },
        |saved| saved.options(cx),
    );
    // Prepare the window and artwork in parallel with session restore. A direct
    // media launch has no profile to resolve and should be visible immediately.
    let mut launching = matches!(launch, launch::Launch::App(_));
    let opening = cx.open_window(
        WindowOptions {
            show: !launching,
            focus: !launching,
            window_bounds: Some(bounds),
            window_min_size: Some(min_size),
            display_id,
            app_id: Some(APP_ID.into()),
            ..Default::default()
        },
        move |window, cx| {
            window.set_window_title(TITLE);
            #[cfg(target_os = "linux")]
            title_bar::main_window(window);
            let player = cx.new(|cx| {
                let mut player = Player::new(window, cx);
                if let Some(saved) = saved {
                    saved.install(window, cx);
                }
                match launch {
                    launch::Launch::App(link) => {
                        player.pending_link = link;
                        player.volume = player_volume::RememberedVolume::new(services::app_data_root().ok());
                        player.start_host(open_host, cx);
                    }
                    launch::Launch::Media(media) => player.open(&media, cx),
                    launch::Launch::Help => unreachable!(),
                }
                player
            });
            // Between the app and the player the window changes scale before the next frame.
            window
                .observe(&player, cx, move |player, window, cx| {
                    let view = player.read(cx);
                    let shown = view.shows_app();
                    let reveal = launching && view.launch_ready();
                    ui_scale::follow(window, shown, cx);
                    if reveal {
                        launching = false;
                        window.activate_window();
                    }
                })
                .detach();
            let shown = player.read(cx).shows_app();
            ui_scale::follow(window, shown, cx);
            player
        },
    );
    async move { opening.await.map_err(|error| format!("{error:#}")) }
}

#[derive(Clone, Copy, PartialEq)]
enum Panel {
    Audio,
    Subtitles,
    Speed,
    Info,
    Chapters,
    Party,
}

// Mount before the controls. Window capture also covers occluding menus and prevents
// their outside-click handlers from dismissing a second layer or stealing focus.
fn navigation_buttons(
    on_press: impl Fn(&gpui::NavigationDirection, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    gpui::canvas(
        |_, _, _| (),
        move |_, _, window, _| {
            window.on_mouse_event(move |event: &gpui::MouseDownEvent, phase, window, cx| {
                if phase.capture()
                    && let gpui::MouseButton::Navigate(direction) = event.button
                {
                    window.prevent_default();
                    cx.stop_propagation();
                    if !window.has_active_prompt() {
                        on_press(&direction, window, cx);
                    }
                }
            });
            window.on_mouse_event(|event: &gpui::MouseUpEvent, phase, window, cx| {
                if phase.capture() && matches!(event.button, gpui::MouseButton::Navigate(_)) {
                    window.prevent_default();
                    cx.stop_propagation();
                }
            });
        },
    )
    .absolute()
    .inset_0()
}

struct Player {
    pending_link: Option<nuvio_core::deep_link::AppDeepLink>,
    desktop: Option<desktop::Desktop>,
    focus: FocusHandle,
    commands: Option<player::Connection>,
    /// What libmpv draws into where it has a window of its own, under this one or the floating one.
    surface: Option<std::sync::Arc<video_surface::VideoSurface>>,
    /// The main window, for `surface`.
    surface_host: Option<isize>,
    /// Whether the main and the floating window let `surface` through.
    glass: [bool; 2],
    updates: Option<Task<()>>,
    output: Output,
    title: String,
    panel: Option<Panel>,
    main_window: AnyWindowHandle,
    minimised: bool,
    pip: Option<AnyWindowHandle>,
    opening_pip: bool,
    closing_pip: bool,
    pip_open_task: Option<Task<()>>,
    pip_request: u64,
    pip_frame: Option<floating::Frame>,
    /// Where the button went down on the floating picture, until it moves the window.
    pip_press: Option<gpui::Point<gpui::Pixels>>,
    fullscreen_before_player: Option<bool>,
    picker_open: bool,
    control_notice: Option<(&'static str, Instant)>,
    landing_notice: Option<&'static str>,
    last_input: Instant,
    /// The same with the keys and turns of the wheel that show no controls.
    last_press: Instant,
    /// Where the header and the bottom controls are. They stay while the pointer rests there.
    control_areas: std::rc::Rc<[std::cell::Cell<gpui::Bounds<gpui::Pixels>>; 2]>,
    /// The seek bar, and the texts above it.
    seek_area: std::rc::Rc<std::cell::Cell<gpui::Bounds<gpui::Pixels>>>,
    text_areas: std::rc::Rc<std::cell::RefCell<Vec<gpui::Bounds<gpui::Pixels>>>>,
    /// How much of the controls is seen.
    chrome: std::cell::Cell<Option<desktop::motion::Glide>>,
    idle: Option<Task<()>>,
    scrub_ms: Option<i64>,
    volume_drag: Option<(f32, f32, f64)>,
    remaining: bool,
    pip_locked: bool,
    subtitles_opened: hud::Opened,
    local_sync: desktop::caption_sync::LocalSync,
    restore_volume: f64,
    volume: player_volume::RememberedVolume,
    captions: Option<hud::caption_style::CaptionLook>,
    /// Of the plain subtitles and of the ASS ones, which are saved apart.
    captions_save: [Option<Task<()>>; 2],
    caption_fonts: hud::caption_style::CaptionFonts,
    captions_opacity: i32,
    shortcuts: shortcuts::Shortcuts,
    resize_mode: nuvio_core::ResizeMode,
    hold_speed: hold_speed::HoldSpeed,
    interface: services::settings::PlaybackInterface,
}

impl Player {
    /// The app is on screen, not the player, its error, or the place a floating video left.
    fn shows_app(&self) -> bool {
        self.desktop.is_some() && self.commands.is_none() && self.output.error.is_none()
    }

    /// Stores what is playing and tells the services outside, which closing the app waits for.
    fn leave(&mut self) {
        self.record_snapshot(true);
        self.reset_party();
        self.commands = None;
        self.finish_app();
    }

    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        // When navigating away from a focused control, the new page must still receive
        // keyboard input even if it has no text field to focus automatically.
        cx.on_focus_lost(window, |v, window, cx| {
            v.cancel_hold_speed();
            if let Some(target) = window.focus_lost_restore_target(cx) {
                target.focus(window, cx)
            } else {
                v.focus.focus(window, cx)
            }
            // GPUI draws nothing for a focus restored here. Until something else does, the drawn
            // frame still has the focus of the control that is gone, and a click that leaves the
            // page before that is not told as a loss: the keyboard would then reach nothing.
            window.on_next_frame(|window, _| window.refresh());
        })
        .detach();
        cx.on_app_quit(|view, _| {
            view.leave();
            let updates = view.updates.take();
            async move {
                if let Some(task) = updates {
                    task.await;
                }
            }
        })
        .detach();
        // Closing the window releases the view before the app quits.
        cx.on_release(|view, _| view.leave()).detach();
        cx.observe_window_activation(window, |v, window, cx| {
            if window.is_window_active() {
                v.window_returned();
                v.look_at_network_soon(cx);
                v.refresh_party();
            } else {
                v.release_space();
                v.end_home_preview(cx);
                nuvio_gpui_tracking::usenet_in_front(false);
            }
            cx.notify();
        })
        .detach();
        let weak = cx.weak_entity();
        window
            .observe_window_visibility(move |shown, _, cx| {
                let _ = weak.update(cx, |v, _| {
                    v.minimised = !shown.is_visible();
                    v.record_snapshot(false);
                });
            })
            .detach();
        let main = window.window_handle();
        let surface_host = video_surface::host(window);
        let weak = cx.weak_entity();
        cx.on_window_closed(move |cx, id| {
            if id == main.window_id() {
                cx.quit();
            } else {
                let _ = weak.update(cx, |this, cx| {
                    if this.pip.is_some_and(|pip| pip.window_id() == id) {
                        this.pip = None;
                        this.pip_frame = None;
                        this.pip_press = None;
                        this.closing_pip = false;
                        this.pip_locked = false;
                        this.interact(cx);
                        let focus = this.focus.clone();
                        // Move focus back after the departing window's removal is processed.
                        cx.defer(move |cx| {
                            let _ = main.update(cx, |_, window, cx| {
                                window.activate_window();
                                focus.focus(window, cx);
                            });
                        });
                    }
                });
            }
        })
        .detach();
        Self {
            pending_link: None,
            desktop: None,
            focus,
            commands: None,
            surface: None,
            surface_host,
            glass: [false; 2],
            updates: None,
            output: Output::default(),
            title: String::new(),
            panel: None,
            main_window: main,
            minimised: false,
            pip: None,
            opening_pip: false,
            closing_pip: false,
            pip_open_task: None,
            pip_request: 0,
            pip_frame: None,
            pip_press: None,
            fullscreen_before_player: None,
            picker_open: false,
            landing_notice: None,
            control_notice: None,
            last_input: Instant::now(),
            last_press: Instant::now(),
            control_areas: Default::default(),
            seek_area: Default::default(),
            text_areas: Default::default(),
            chrome: Default::default(),
            idle: None,
            scrub_ms: None,
            volume_drag: None,
            remaining: false,
            pip_locked: false,
            subtitles_opened: Default::default(),
            local_sync: Default::default(),
            restore_volume: 1.0,
            volume: player_volume::RememberedVolume::new(None),
            captions: None,
            captions_save: Default::default(),
            caption_fonts: Default::default(),
            captions_opacity: 100,
            shortcuts: Default::default(),
            resize_mode: nuvio_core::ResizeMode::Fit,
            hold_speed: Default::default(),
            interface: Default::default(),
        }
    }

    /// A key or the wheel did something. Controls that are there stay longer, and hidden ones do not
    /// come for it (`noteChromeActivity`).
    fn linger(&mut self, cx: &mut Context<Self>) {
        let shown = self.last_input;
        self.interact(cx);
        if shown.elapsed() >= SHOWN {
            self.last_input = shown;
        }
    }
    fn interact(&mut self, cx: &mut Context<Self>) {
        self.last_input = Instant::now();
        self.last_press = self.last_input;
        cx.notify();
        if self.commands.is_none() {
            return;
        }
        // While paused nothing else draws again: the controls hide, then the pause screen shows.
        self.idle = Some(cx.spawn(async move |this, cx| {
            for wait in [3_510, 1_500] {
                cx.background_executor().timer(Duration::from_millis(wait)).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
        }));
    }

    fn replace(&mut self, next: Output, cx: &mut Context<Self>) {
        if let Some(old) = self.output.frame.take()
            && next.frame.as_ref().is_none_or(|image| image.id != old.id)
        {
            cx.drop_image(old, None);
        }
        self.output = next;
        let playback = &self.output.playback;
        keep_awake::set(
            self.commands.is_some() && self.output.error.is_none() && !playback.paused && !playback.ended,
        );
        if self.output.error.is_some() || !self.output.playback.is_playing() || self.party_synced() {
            self.cancel_hold_speed();
        }
        self.local_sync_readback(self.output.caption_result);
        if self.output.error.is_some() && (self.pip.is_some() || self.opening_pip) {
            self.close_pip(cx);
        }
        self.record_snapshot(false);
        if !self.observe_failure(cx) {
            self.observe_auto_stream(cx);
            self.forget_failed_link();
        }
        self.party_snapshot();
        self.update_auto_next(cx);
        self.match_player_badges(cx);
        cx.notify();
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        self.end_playback(cx);
        self.close_pip(cx);
    }

    fn end_playback(&mut self, cx: &mut Context<Self>) {
        self.cancel_hold_speed();
        self.hold_speed = Default::default();
        self.shortcuts = Default::default();
        self.interface = Default::default();
        self.normal_player_departure();
        self.record_snapshot(true);
        self.clear_auto_stream();
        if let Some(a) = self.desktop.as_mut() {
            a.trouble.over();
        }
        self.clear_party_media(cx);
        self.reset_auto_next();
        self.local_sync.cancel();
        self.local_sync.media = None;
        self.clear_playback_panel();
        self.commands = None;
        self.release_surface(cx);
        self.landing_notice = None;
        self.control_notice = None;
        self.updates = None;
        self.panel = None;
        self.scrub_ms = None;
        self.volume_drag = None;
        self.remaining = false;
        self.pip_locked = false;
        self.subtitles_opened = Default::default();
        self.resize_mode = nuvio_core::ResizeMode::Fit;
        self.replace(Output::default(), cx);
    }

    /// The last picture stays under the window until the window covers it with something else.
    fn release_surface(&mut self, cx: &mut Context<Self>) {
        if let Some(surface) = self.surface.take() {
            cx.spawn(async move |_, cx| {
                cx.background_executor().timer(Duration::from_millis(100)).await;
                drop(surface);
            })
            .detach();
        }
    }

    /// Takes the picture out of the floating window, which is about to go with all it holds.
    fn bring_surface_home(&self) {
        if let (Some(surface), Some(main)) = (&self.surface, self.surface_host) {
            surface.place(main, [1; 2]);
        }
    }

    /// Lets the picture under this window through while the player shows it there.
    fn set_glass(&mut self, window: &Window, main: bool, glass: bool) {
        if std::mem::replace(&mut self.glass[usize::from(!main)], glass) != glass {
            window.set_background_appearance(if glass {
                gpui::WindowBackgroundAppearance::Transparent
            } else {
                gpui::WindowBackgroundAppearance::Opaque
            });
        }
    }

    fn open(&mut self, input: &str, cx: &mut Context<Self>) {
        match player::source(input) {
            Ok((source_url, title)) => self.open_using_current_profile(
                nuvio_core::PlayerInitConfig {
                    source_url,
                    decoder_priority: nuvio_core::DecoderPriority::Auto,
                    ..Default::default()
                },
                title,
                cx,
            ),
            Err(error) => {
                self.stop(cx);
                self.output.error = Some(error);
                cx.notify()
            }
        }
    }

    fn open_config(&mut self, cfg: nuvio_core::PlayerInitConfig, title: String, cx: &mut Context<Self>) {
        self.open_config_internal(cfg, title, None, cx)
    }

    fn open_config_with_tracks(
        &mut self,
        cfg: nuvio_core::PlayerInitConfig,
        title: String,
        tracks: player::TrackPreferences,
        resize_mode: nuvio_core::ResizeMode,
        cx: &mut Context<Self>,
    ) {
        let look = tracks.caption_look();
        self.open_config_internal(cfg, title, Some(tracks), cx);
        self.captions = look;
        if self.commands.is_some() {
            self.resize_mode = resize_mode.supported_on_desktop();
        }
    }

    fn open_config_internal(
        &mut self,
        cfg: nuvio_core::PlayerInitConfig,
        title: String,
        tracks: Option<player::TrackPreferences>,
        cx: &mut Context<Self>,
    ) {
        self.end_home_preview(cx);
        // The next video goes on in the floating window.
        self.end_playback(cx);
        self.title = title;
        let sync_media = desktop::caption_sync::eligible(&cfg);
        let surface = video_surface::VideoSurface::open(self.surface_host).map(std::sync::Arc::new);
        match player::open_config_with_tracks(cfg, tracks, surface.clone()) {
            Ok((commands, mut updates)) => {
                self.surface = surface;
                let volume = self.volume.level();
                if volume != 1. {
                    let _ = commands.try_send(Command::Volume(volume));
                }
                self.commands = Some(commands);
                self.local_sync.media = sync_media;
                self.interact(cx);
                self.updates = Some(cx.spawn(async move |this, cx| {
                    while updates.changed().await.is_ok() {
                        let output = updates.borrow_and_update().clone();
                        if this.update(cx, |view, cx| view.replace(output, cx)).is_err() {
                            break;
                        }
                    }
                }));
            }
            Err(error) => {
                self.output.error = Some(error);
                self.close_pip(cx);
            }
        }
    }

    fn pick(&mut self, cx: &mut Context<Self>) {
        if self.picker_open {
            return;
        }
        self.picker_open = true;
        let selection = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Open video".into()),
        });
        cx.spawn(async move |this, cx| {
            let result = selection.await;
            let _ = this.update(cx, |view, cx| {
                view.picker_open = false;
                match result {
                    Ok(Ok(Some(paths))) if !paths.is_empty() => {
                        view.open(paths[0].to_str().unwrap_or_default(), cx);
                    }
                    Ok(Ok(_)) => {}
                    _ if view.commands.is_none() => {
                        view.landing_notice = Some("File picker unavailable. Drop a video here instead.");
                        cx.notify();
                    }
                    _ => {}
                }
            });
        })
        .detach();
    }

    fn drop_files(&mut self, paths: &ExternalPaths, _: &mut Window, cx: &mut Context<Self>) {
        if self.panel == Some(Panel::Party) {
            return;
        }
        if let Some(path) = paths.paths().first() {
            self.open(path.to_str().unwrap_or_default(), cx);
        }
    }

    fn send(&mut self, command: Command) {
        if matches!(
            command,
            Command::Speed(_)
                | Command::Toggle
                | Command::SetPaused(true)
                | Command::SeekBy(_)
                | Command::SeekTo(_)
        ) {
            self.cancel_hold_speed();
        }
        if matches!(
            command,
            Command::Subtitle(_)
                | Command::AddonSubtitle(_)
                | Command::SubtitleDelayBy(_)
                | Command::ResetSubtitleDelay
                | Command::ApplySubtitleCue(_, _)
                | Command::ToggleSubtitleVisibility
        ) {
            self.local_sync.cancel();
        }
        if matches!(command, Command::SeekBy(_) | Command::SeekTo(_)) {
            // The next small step goes from there.
            self.shortcuts.seek = None;
            if !self.party_timeline_locked() {
                self.note_seek(command);
            }
        }
        self.dispatch(command);
    }
    /// Goes on somewhere else without it being the user who seeks.
    fn jump(&mut self, target_ms: i64) {
        self.cancel_hold_speed();
        self.shortcuts.seek = None;
        self.dispatch(Command::SeekTo(target_ms));
    }
    fn dispatch(&mut self, command: Command) {
        if !self.party_dispatch(command) {
            self.play(command);
        }
    }
    fn play(&mut self, command: Command) {
        if let Some(commands) = &self.commands
            && let Err(reason) = commands.try_send(command)
        {
            self.control_notice = Some((reason, Instant::now()));
        }
    }

    fn toggle_panel(&mut self, panel: Panel) {
        self.cancel_hold_speed();
        self.clear_playback_panel();
        self.panel = (self.panel != Some(panel)).then_some(panel);
        if self.panel == Some(Panel::Subtitles) {
            self.caption_fonts = hud::caption_style::CaptionFonts::read();
        }
        self.subtitles_opened = hud::Opened::of(&self.subtitle_panel());
    }

    fn embedded_fullscreen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pip.is_some() || self.opening_pip {
            self.control_notice = Some(("Return to the main player to change fullscreen.", Instant::now()));
            cx.notify();
            return;
        }
        if self.desktop.is_some() && self.commands.is_some() {
            self.fullscreen_before_player
                .get_or_insert_with(|| window.is_fullscreen());
        }
        window.toggle_fullscreen();
    }

    fn restore_player_fullscreen(&mut self, cx: &mut Context<Self>) {
        let Some(fullscreen) = self.fullscreen_before_player.take() else {
            return;
        };
        let main = self.main_window;
        cx.defer(move |cx| {
            let _ = main.update(cx, |_, window, _| {
                if window.is_fullscreen() != fullscreen {
                    window.toggle_fullscreen();
                }
            });
        });
    }

    /// The floating window waits for the next video, and goes when none is coming.
    fn leave_floating(&mut self, cx: &mut Context<Self>) {
        let opening = self
            .desktop
            .as_ref()
            .is_some_and(desktop::Desktop::opens_something);
        if self.pip.is_some() && self.commands.is_none() && self.output.error.is_none() && !opening {
            self.close_pip(cx);
        }
    }

    fn is_floating(&self) -> bool {
        self.pip.is_some()
    }

    /// The video's width over its height (`videoAspectRatio`).
    fn picture_ratio(&self) -> f32 {
        self.output
            .picture()
            .map(|[width, height]| width as f32 / height.max(1) as f32)
            .filter(|ratio| ratio.is_finite() && *ratio > 0.)
            .unwrap_or(floating::DEFAULT_RATIO)
    }

    fn close_pip(&mut self, cx: &mut Context<Self>) {
        self.pip_request = self.pip_request.wrapping_add(1);
        self.opening_pip = false;
        // GPUI cancels a window request when its pending Task is dropped. A
        // queued request should never flash a window for a superseded player.
        self.pip_open_task = None;
        if let Some(pip) = self.pip
            && !self.closing_pip
        {
            self.closing_pip = true;
            let weak = cx.weak_entity();
            cx.defer(move |cx| {
                let _ = pip.update(cx, |_, window, cx| {
                    let _ = weak.update(cx, |v, _| v.bring_surface_home());
                    window.remove_window();
                });
            });
        }
    }

    // Both windows refer to the same entity and only one paints the video.
    // Opening and closing PiP never reloads a file or starts a second decoder.
    fn toggle_pip(&mut self, parent: &mut Window, cx: &mut Context<Self>) {
        self.cancel_hold_speed();
        if self.pip.is_some() {
            self.close_pip(cx);
            return;
        }
        if self.opening_pip || self.commands.is_none() || self.output.error.is_some() {
            return;
        }
        self.opening_pip = true;
        self.pip_request = self.pip_request.wrapping_add(1);
        let request = self.pip_request;
        let entity = cx.entity();
        let display = parent.display(cx);
        let display_id = display.as_ref().map(|d| d.id());
        let ratio = self.picture_ratio();
        let bounds = display.map_or_else(
            || Bounds::centered(display_id, size(px(480.), px(270.)), cx),
            |d| floating::place(d.visible_bounds(), ratio),
        );
        let (main_host, active) = (self.surface_host, parent.is_window_active());
        let title = locale::tr(
            cx,
            "compose_player_pip_window_title",
            "Nuvio • Picture-in-Picture",
        );
        let opening = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(
                    px(floating::PIP_MIN_WIDTH as f32),
                    px(floating::PIP_MIN_HEIGHT as f32),
                )),
                // Linux parents floating windows to the active window and can minimize both.
                // Keep the floating hint on tiling compositors that don't support minimizing.
                kind: if cfg!(target_os = "linux") && parent.window_controls().minimize {
                    WindowKind::Normal
                } else {
                    WindowKind::Floating
                },
                #[cfg(target_os = "linux")]
                app_id: Some(floating::APP_ID.into()),
                display_id,
                titlebar: Some(gpui::TitlebarOptions {
                    title: Some(title.into()),
                    appears_transparent: true,
                    ..Default::default()
                }),
                window_decorations: Some(gpui::WindowDecorations::Client),
                // On Windows its frame comes first (`floating.rs`).
                show: !cfg!(windows),
                ..Default::default()
            },
            move |window, cx| {
                entity.update(cx, |view, cx| {
                    if view.pip_request != request || view.commands.is_none() || view.output.error.is_some() {
                        window.remove_window();
                        return;
                    }
                    view.opening_pip = false;
                    view.pip = Some(window.window_handle());
                    view.glass[1] = false;
                    view.closing_pip = false;
                    view.panel = None;
                    view.scrub_ms = None;
                    view.volume_drag = None;
                    view.focus.focus(window, cx);
                    view.interact(cx);
                });
                let weak = entity.downgrade();
                window.on_window_should_close(cx, move |_, cx| {
                    let _ = weak.update(cx, |view, _| view.bring_surface_home());
                    true
                });
                entity
            },
        );
        self.pip_open_task = Some(cx.spawn(async move |this, cx| {
            let result = opening.await;
            let host = result
                .as_ref()
                .ok()
                .and_then(|pip| pip.update(cx, |_, window, _| video_surface::host(window)).ok()?);
            let wanted = this.update(cx, |view, _| view.pip_request == request);
            let frame = (result.is_ok() && wanted.unwrap_or(false))
                .then(|| floating::Frame::new(host, main_host, active, ratio));
            let _ = this.update(cx, |view, cx| {
                if view.pip_request == request {
                    view.opening_pip = false;
                    view.pip_open_task = None;
                    view.pip_frame = frame;
                    cx.notify();
                    if result.is_err() {
                        view.control_notice =
                            Some(("Floating video is unavailable on this desktop.", Instant::now()));
                        cx.notify();
                    }
                }
            });
        }));
    }
}
