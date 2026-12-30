//! The desktop UI scale (`desktopUiScaleForWindow`, `Theme.kt`): the app grows with its window,
//! from 1.0 at 1280 x 820 to 1.18, sizes, spacing, text and breakpoints alike.
//!
//! GPUI has no such factor of its own, and every size in the app is a plain logical pixel. The
//! app window therefore reports a smaller content area at a higher display scale, and its input
//! comes back in the same units. Nothing else in the app has to know. The player and the
//! floating video keep the display's own scale, as their overlay does in the release.
use gpui::{
    A11yCallbacks, AnyWindowHandle, App, BackgroundExecutor, Bounds, Capslock, ClipboardItem,
    ClipboardReadError, Corners, CursorStyle, Decorations, DispatchEventResult, ExternalDragPayload,
    ForegroundExecutor, GpuSpecs, GraphicalEnvironment, KeybindingKeystroke, Keymap, Menu, MenuItem,
    Modifiers, NativeViewId, OwnedMenu, PathPromptOptions, Pixels, Platform, PlatformAtlas, PlatformDisplay,
    PlatformGestures, PlatformInfo, PlatformInput, PlatformInputHandler, PlatformKeyboardLayout,
    PlatformKeyboardMapper, PlatformTextSystem, PlatformWindow, Point, PowerMode, PromptButton, PromptLevel,
    RequestFrameOptions, ResizeEdge, Scene, ScreenCaptureSource, Size, SystemNotification,
    SystemNotificationResponse, SystemWindowTab, Task, TextInputConfiguration, TextInputStateChange,
    ThermalState, Window, WindowAppearance, WindowBackgroundAppearance, WindowBounds, WindowButtonLayout,
    WindowControlArea, WindowControls, WindowDecorations, WindowInsets, WindowKind, WindowParams,
    WindowVisibility, WindowingRequest, private::anyhow,
};
use nuvio_core::desktop_window::desktop_ui_scale_for_window;
use raw_window_handle::{DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, WindowHandle};
use smallvec::SmallVec;
use std::{
    cell::Cell,
    ffi::OsString,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};

thread_local! {
    /// Whether the main window shows the app. Everything here runs on GPUI's main thread.
    static APP_SHOWN: Cell<bool> = const { Cell::new(false) };
    /// What the main window last reported.
    static MAIN_SCALE: Cell<f32> = const { Cell::new(1.) };
}

/// The app with this platform's own windows, scaled as above.
pub(crate) fn application() -> gpui::Application {
    gpui::Application::with_platform(Rc::new(Scaled(gpui_platform::current_platform(false))))
}

/// Applies the scale to the main window while it shows the app, and drops it for the player.
pub(crate) fn follow(window: &mut Window, app_shown: bool, cx: &mut App) {
    if APP_SHOWN.replace(app_shown) != app_shown {
        window.bounds_changed(cx);
    }
}

fn for_window(content: Size<Pixels>, app_shown: bool) -> f32 {
    if app_shown {
        desktop_ui_scale_for_window(content.width.into(), content.height.into()) as f32
    } else {
        1.
    }
}

/// How many of the display's logical pixels one of the app's covers in the main window. For what
/// is measured there but placed by the system, such as the text input candidates.
pub(crate) fn current() -> f32 {
    MAIN_SCALE.get()
}

/// From where the main window was laid out to the display's own pixels in it, for the system.
pub(crate) fn to_display(bounds: Bounds<Pixels>) -> Bounds<Pixels> {
    #[cfg_attr(not(target_os = "linux"), allow(unused_mut))]
    let mut bounds = bounds.map(|length| length * current());
    #[cfg(target_os = "linux")]
    {
        bounds.origin.y += gpui::px(crate::title_bar::frame().bar);
    }
    bounds
}
/// And back.
pub(crate) fn from_display(position: Point<Pixels>) -> Point<Pixels> {
    #[cfg_attr(not(target_os = "linux"), allow(unused_mut))]
    let mut position = position;
    #[cfg(target_os = "linux")]
    {
        position.y -= gpui::px(crate::title_bar::frame().bar);
    }
    position / current()
}

macro_rules! forward {
    ($($(#[$meta:meta])* fn $name:ident(&self $(, $arg:ident: $ty:ty)* $(,)?) $(-> $out:ty)?;)*) => {
        $($(#[$meta])* fn $name(&self $(, $arg: $ty)*) $(-> $out)? { self.0.$name($($arg),*) })*
    };
}
macro_rules! forward_mut {
    ($(fn $name:ident(&mut self $(, $arg:ident: $ty:ty)* $(,)?) $(-> $out:ty)?;)*) => {
        $(fn $name(&mut self $(, $arg: $ty)*) $(-> $out)? { self.0.$name($($arg),*) })*
    };
}
type Reply<T> = futures::channel::oneshot::Receiver<T>;
type Result<T> = anyhow::Result<T>;

struct Scaled(Rc<dyn Platform>);

impl Platform for Scaled {
    fn open_window(&self, handle: AnyWindowHandle, options: WindowParams) -> Result<Box<dyn PlatformWindow>> {
        // PiP uses the display scale even when it opens as an independent normal window.
        #[cfg(target_os = "linux")]
        if options.app_id.as_deref() == Some(crate::floating::APP_ID) {
            let window = self.0.open_window(handle, options)?;
            if let Err(error) = crate::floating::keep_above(window.as_ref()) {
                log::warn!("Could not request keep-above for PiP: {error}");
            }
            return Ok(window);
        }
        let app = matches!(options.kind, WindowKind::Normal);
        let window = self.0.open_window(handle, options)?;
        Ok(if app {
            Box::new(ScaledWindow(window))
        } else {
            window
        })
    }

    forward! {
        fn platform_info(&self) -> PlatformInfo;
        fn background_executor(&self) -> BackgroundExecutor;
        fn foreground_executor(&self) -> ForegroundExecutor;
        fn text_system(&self) -> Arc<dyn PlatformTextSystem>;
        fn run(&self, on_finish_launching: Box<dyn FnOnce()>);
        fn quit(&self);
        fn set_initial_windowing(&self, request: WindowingRequest);
        fn request_windowing(&self, request: WindowingRequest) -> Task<Result<()>>;
        fn restart(&self, binary_path: Option<PathBuf>, arguments: Vec<OsString>);
        fn activate(&self, ignoring_other_apps: bool);
        fn set_activation_policy(&self, policy: gpui::ActivationPolicy);
        fn hide(&self);
        fn hide_other_apps(&self);
        fn unhide_other_apps(&self);
        fn displays(&self) -> Vec<Rc<dyn PlatformDisplay>>;
        fn primary_display(&self) -> Option<Rc<dyn PlatformDisplay>>;
        fn on_displays_changed(&self, callback: Box<dyn FnMut()>);
        fn active_window(&self) -> Option<AnyWindowHandle>;
        fn window_stack(&self) -> Option<Vec<AnyWindowHandle>>;
        fn is_screen_capture_supported(&self) -> bool;
        fn screen_capture_sources(&self) -> Reply<Result<Vec<Rc<dyn ScreenCaptureSource>>>>;
        fn window_appearance(&self) -> WindowAppearance;
        fn set_window_appearance(&self, appearance: Option<WindowAppearance>);
        fn button_layout(&self) -> Option<WindowButtonLayout>;
        fn text_scale_factor(&self) -> f32;
        fn on_text_scale_factor_change(&self, callback: Box<dyn FnMut()>);
        fn open_url(&self, url: &str);
        fn on_open_urls(&self, callback: Box<dyn FnMut(Vec<String>)>);
        fn register_url_scheme(&self, url: &str) -> Task<Result<()>>;
        fn prompt_for_paths(&self, options: PathPromptOptions) -> Reply<Result<Option<Vec<PathBuf>>>>;
        fn prompt_for_new_path(&self, directory: &Path, suggested_name: Option<&str>) -> Reply<Result<Option<PathBuf>>>;
        fn can_select_mixed_files_and_dirs(&self) -> bool;
        fn reveal_path(&self, path: &Path);
        fn open_with_system(&self, path: &Path);
        fn on_quit(&self, callback: Box<dyn FnMut() -> bool>);
        fn on_reopen(&self, callback: Box<dyn FnMut()>);
        fn on_system_sleep(&self, callback: Box<dyn FnMut()>);
        fn on_system_wake(&self, callback: Box<dyn FnMut()>);
        fn on_app_lifecycle(&self, callback: Box<dyn FnMut(gpui::AppLifecyclePhase)>);
        fn on_memory_warning(&self, callback: Box<dyn FnMut()>);
        fn gestures(&self) -> Option<Rc<dyn PlatformGestures>>;
        fn set_menus(&self, menus: Vec<Menu>, keymap: &Keymap);
        fn get_menus(&self) -> Option<Vec<OwnedMenu>>;
        fn set_dock_menu(&self, menu: Vec<MenuItem>, keymap: &Keymap);
        fn perform_dock_menu_action(&self, action: usize);
        fn add_recent_document(&self, path: &Path);
        fn update_jump_list(&self, menus: Vec<MenuItem>, entries: Vec<SmallVec<[PathBuf; 2]>>) -> Task<Vec<SmallVec<[PathBuf; 2]>>>;
        fn on_app_menu_action(&self, callback: Box<dyn FnMut(&dyn gpui::Action)>);
        fn on_will_open_app_menu(&self, callback: Box<dyn FnMut()>);
        fn on_validate_app_menu_command(&self, callback: Box<dyn FnMut(&dyn gpui::Action) -> bool>);
        fn debug_state(&self) -> serde_json::Value;
        fn thermal_state(&self) -> ThermalState;
        fn on_thermal_state_change(&self, callback: Box<dyn FnMut()>);
        fn prevent_idle_sleep(&self, reason: &str) -> Task<Result<gpui::ActivityGuard>>;
        fn power_mode(&self) -> PowerMode;
        fn on_power_mode_change(&self, callback: Box<dyn FnMut()>);
        fn set_app_identity(&self, identifier: &str, name: &str);
        fn show_system_notification(&self, notification: SystemNotification);
        fn dismiss_system_notification(&self, tag: &str) -> Task<()>;
        fn on_system_notification_response(&self, callback: Box<dyn FnMut(SystemNotificationResponse)>);
        fn compositor_name(&self) -> &'static str;
        fn graphical_environment(&self) -> Option<GraphicalEnvironment>;
        fn app_path(&self) -> Result<PathBuf>;
        fn path_for_auxiliary_executable(&self, name: &str) -> Result<PathBuf>;
        fn set_cursor_style(&self, style: CursorStyle);
        fn hide_cursor_until_mouse_moves(&self);
        fn is_cursor_visible(&self) -> bool;
        fn should_auto_hide_scrollbars(&self) -> bool;
        fn read_from_clipboard(&self) -> Option<ClipboardItem>;
        fn write_to_clipboard(&self, item: ClipboardItem);
        fn read_from_clipboard_async(&self) -> Task<std::result::Result<Option<ClipboardItem>, ClipboardReadError>>;
        #[cfg(target_os = "linux")]
        fn read_from_primary(&self) -> Option<ClipboardItem>;
        #[cfg(target_os = "linux")]
        fn write_to_primary(&self, item: ClipboardItem);
        #[cfg(target_os = "macos")]
        fn read_from_find_pasteboard(&self) -> Option<ClipboardItem>;
        #[cfg(target_os = "macos")]
        fn write_to_find_pasteboard(&self, item: ClipboardItem);
        fn write_credentials(&self, url: &str, username: &str, password: &[u8]) -> Task<Result<()>>;
        #[cfg(target_os = "macos")]
        fn write_credentials_if_not_exists(&self, url: &str, username: &str, password: &[u8]) -> Task<Result<bool>>;
        fn read_credentials(&self, url: &str) -> Task<Result<Option<(String, Vec<u8>)>>>;
        fn delete_credentials(&self, url: &str) -> Task<Result<()>>;
        fn keyboard_layout(&self) -> Box<dyn PlatformKeyboardLayout>;
        fn keyboard_mapper(&self) -> Rc<dyn PlatformKeyboardMapper>;
        fn on_keyboard_layout_change(&self, callback: Box<dyn FnMut()>);
    }
}

struct ScaledWindow(Box<dyn PlatformWindow>);

impl ScaledWindow {
    fn scale(&self) -> f32 {
        #[cfg_attr(not(target_os = "linux"), allow(unused_mut))]
        let mut content = self.0.content_size();
        #[cfg(target_os = "linux")]
        {
            content.height -= gpui::px(crate::title_bar::measure(&*self.0).bar);
        }
        let scale = for_window(content, APP_SHOWN.get());
        MAIN_SCALE.set(scale);
        scale
    }
}

/// An event with its positions in the app's own pixels.
fn input(event: PlatformInput, scale: f32) -> PlatformInput {
    use PlatformInput::*;
    let at = |point: &mut Point<Pixels>| *point = *point / scale;
    let mut event = event;
    match &mut event {
        MouseDown(e) => at(&mut e.position),
        MouseUp(e) => at(&mut e.position),
        MousePressure(e) => at(&mut e.position),
        MouseMove(e) => at(&mut e.position),
        MouseExited(e) => at(&mut e.position),
        Pinch(e) => at(&mut e.position),
        Scroll(e) => {
            at(&mut e.position);
            // Lines are already in the app's own line height.
            if let gpui::ScrollDelta::Pixels(delta) = &mut e.delta {
                at(delta);
            }
        }
        LongPress(e) => {
            at(&mut e.start_position);
            at(&mut e.position);
        }
        TouchDrag(e) => {
            at(&mut e.start_position);
            at(&mut e.position);
        }
        BackGesture(e) => at(&mut e.start_position),
        Touch(e) => {
            at(&mut e.position);
            e.predicted_position.as_mut().map(at);
        }
        FileDrop(e) => match e {
            gpui::FileDropEvent::Entered { position, .. }
            | gpui::FileDropEvent::Pending { position, .. }
            | gpui::FileDropEvent::Submit { position, .. } => at(position),
            _ => {}
        },
        KeyDown(_) | KeyUp(_) | ModifiersChanged(_) => {}
    }
    event
}

impl HasWindowHandle for ScaledWindow {
    fn window_handle(&self) -> std::result::Result<WindowHandle<'_>, HandleError> {
        self.0.window_handle()
    }
}
impl HasDisplayHandle for ScaledWindow {
    fn display_handle(&self) -> std::result::Result<DisplayHandle<'_>, HandleError> {
        self.0.display_handle()
    }
}

impl PlatformWindow for ScaledWindow {
    fn content_size(&self) -> Size<Pixels> {
        self.0.content_size() / self.scale()
    }
    fn scale_factor(&self) -> f32 {
        self.0.scale_factor() * self.scale()
    }
    fn visual_viewport_bounds(&self) -> Bounds<Pixels> {
        let scale = self.scale();
        self.0.visual_viewport_bounds().map(|length| length / scale)
    }
    fn mouse_position(&self) -> Point<Pixels> {
        let scale = self.scale();
        let position = self.0.mouse_position();
        #[cfg(target_os = "linux")]
        let position = crate::title_bar::inward(position);
        position / scale
    }
    fn resize(&mut self, size: Size<Pixels>) {
        let scale = self.scale();
        self.0.resize(size.map(|length| length * scale));
    }
    fn show_window_menu(&self, position: Point<Pixels>) {
        let position = position * self.scale();
        #[cfg(target_os = "linux")]
        let position = crate::title_bar::outward(position);
        self.0.show_window_menu(position);
    }
    fn on_input(&self, mut callback: Box<dyn FnMut(PlatformInput) -> DispatchEventResult>) {
        #[cfg_attr(not(target_os = "linux"), allow(unused_mut))]
        self.0.on_input(Box::new(move |mut event| {
            #[cfg(target_os = "linux")]
            crate::title_bar::turn(&mut event);
            callback(input(event, MAIN_SCALE.get()))
        }));
    }
    fn on_resize(&self, mut callback: Box<dyn FnMut(Size<Pixels>, f32)>) {
        self.0.on_resize(Box::new(move |size, factor| {
            let scale = for_window(size, APP_SHOWN.get());
            callback(size / scale, factor * scale);
        }));
    }
    fn on_hit_test_native_view(&self, mut callback: Box<dyn FnMut(Point<Pixels>) -> Option<NativeViewId>>) {
        self.0
            .on_hit_test_native_view(Box::new(move |position| callback(position / MAIN_SCALE.get())));
    }
    unsafe fn attach_native_view(
        &self,
        id: NativeViewId,
        view: std::ptr::NonNull<std::ffi::c_void>,
    ) -> Option<Box<dyn std::any::Any>> {
        // SAFETY: the caller's guarantees about `view` go on to the same window.
        unsafe { self.0.attach_native_view(id, view) }
    }

    fn on_should_close(&self, callback: Box<dyn FnMut() -> bool>) {
        #[cfg(target_os = "linux")]
        let callback = crate::title_bar::closing(callback);
        self.0.on_should_close(callback);
    }
    fn draw(&self, scene: &Scene) {
        #[cfg(target_os = "linux")]
        {
            let bar = crate::title_bar::frame().bar * self.0.scale_factor();
            gpui_renderer_wgpu::title_bar::title_bar(bar.round() as u32);
        }
        self.0.draw(scene);
        // The floating window draws on the same thread.
        #[cfg(target_os = "linux")]
        gpui_renderer_wgpu::title_bar::title_bar(0);
    }

    forward! {
        fn bounds(&self) -> Bounds<Pixels>;
        fn is_maximized(&self) -> bool;
        fn window_bounds(&self) -> WindowBounds;
        fn inner_window_bounds(&self) -> WindowBounds;
        fn on_visual_viewport_changed(&self, callback: Box<dyn FnMut()>);
        fn prepare_frame(&self) -> bool;
        fn appearance(&self) -> WindowAppearance;
        fn display(&self) -> Option<Rc<dyn PlatformDisplay>>;
        fn modifiers(&self) -> Modifiers;
        fn capslock(&self) -> Capslock;
        fn prompt(&self, level: PromptLevel, message: &str, detail: Option<&str>, answers: &[PromptButton]) -> Option<Reply<usize>>;
        fn activate(&self);
        fn request_attention(&self);
        fn is_active(&self) -> bool;
        fn visibility(&self) -> WindowVisibility;
        fn is_hovered(&self) -> bool;
        fn background_appearance(&self) -> WindowBackgroundAppearance;
        fn set_background_appearance(&self, appearance: WindowBackgroundAppearance);
        fn minimize(&self);
        fn zoom(&self);
        fn toggle_fullscreen(&self);
        fn is_fullscreen(&self) -> bool;
        fn debug_state(&self) -> serde_json::Value;
        fn frame_waker(&self) -> Option<Rc<dyn Fn()>>;
        fn on_request_frame(&self, callback: Box<dyn FnMut(RequestFrameOptions)>);
        fn on_active_status_change(&self, callback: Box<dyn FnMut(bool)>);
        fn on_visibility_change(&self, callback: Box<dyn FnMut(WindowVisibility)>);
        fn on_hover_status_change(&self, callback: Box<dyn FnMut(bool)>);
        fn on_moved(&self, callback: Box<dyn FnMut()>);
        fn on_display_changed(&self, callback: Box<dyn FnMut()>);
        fn on_hit_test_window_control(&self, callback: Box<dyn FnMut() -> Option<WindowControlArea>>);
        fn on_close(&self, callback: Box<dyn FnOnce()>);
        fn set_focused_native_view(&self, id: Option<NativeViewId>);
        fn on_native_view_focused(&self, callback: Box<dyn FnMut(NativeViewId)>);
        fn on_key_down_before_native_view(&self, callback: Box<dyn FnMut(gpui::KeyDownEvent) -> bool>);
        fn on_appearance_changed(&self, callback: Box<dyn FnMut()>);
        fn on_button_layout_changed(&self, callback: Box<dyn FnMut()>);
        fn schedule_frame(&self);
        fn sprite_atlas(&self) -> Arc<dyn PlatformAtlas>;
        fn is_subpixel_rendering_supported(&self) -> bool;
        fn get_title(&self) -> String;
        fn tabbed_windows(&self) -> Option<Vec<SystemWindowTab>>;
        fn tab_bar_visible(&self) -> bool;
        fn set_document_path(&self, path: Option<&Path>);
        fn can_preview_files(&self) -> bool;
        fn preview_file(&self, path: &Path, dismiss_keystrokes: Vec<KeybindingKeystroke>);
        fn toggle_simple_fullscreen(&self);
        fn is_simple_fullscreen(&self) -> bool;
        #[cfg(target_os = "macos")]
        fn set_traffic_light_position(&self, position: Point<Pixels>);
        #[cfg(target_os = "macos")]
        fn set_native_titlebar_visibility(&self, visible: bool);
        fn show_character_palette(&self);
        fn titlebar_double_click(&self, is_resizable: bool, is_minimizable: bool);
        fn on_move_tab_to_new_window(&self, callback: Box<dyn FnMut()>);
        fn on_merge_all_windows(&self, callback: Box<dyn FnMut()>);
        fn on_select_previous_tab(&self, callback: Box<dyn FnMut()>);
        fn on_select_next_tab(&self, callback: Box<dyn FnMut()>);
        fn on_toggle_tab_bar(&self, callback: Box<dyn FnMut()>);
        fn merge_all_windows(&self);
        fn move_tab_to_new_window(&self);
        fn toggle_window_tab_overview(&self);
        fn set_tabbing_identifier(&self, identifier: Option<String>);
        fn native_window_state(&self) -> Option<Vec<u8>>;
        fn restore_native_window_state(&self, state: &[u8]);
        #[cfg(target_os = "windows")]
        fn get_raw_handle(&self) -> windows::Win32::Foundation::HWND;
        fn request_decorations(&self, decorations: WindowDecorations);
        fn start_window_move(&self);
        fn can_start_external_drag(&self) -> bool;
        fn start_external_drag(&self, payload: &ExternalDragPayload) -> bool;
        fn start_window_resize(&self, edge: ResizeEdge);
        fn set_exclusive_zone(&self, zone: Pixels);
        #[cfg(target_os = "linux")]
        fn set_exclusive_edge(&self, edge: gpui::layer_shell::Anchor);
        fn set_input_region(&self, region: Option<&[Bounds<Pixels>]>);
        fn window_decorations(&self) -> Decorations;
        fn window_controls(&self) -> WindowControls;
        fn set_client_inset(&self, inset: Pixels);
        fn set_client_corner_radii(&self, radii: Corners<Pixels>);
        fn gpu_specs(&self) -> Option<GpuSpecs>;
        fn update_ime_position(&self, bounds: Bounds<Pixels>);
        fn insets(&self) -> WindowInsets;
        fn on_insets_changed(&self, callback: Box<dyn FnMut(WindowInsets)>);
        fn set_back_handler(&self, callback: Box<dyn FnMut()>);
        fn set_back_enabled(&self, enabled: bool);
        fn show_soft_keyboard(&self);
        fn hide_soft_keyboard(&self);
        fn text_input_state_changed(&self, change: TextInputStateChange);
        fn play_system_bell(&self);
        fn a11y_init(&self, callbacks: A11yCallbacks);
        fn a11y_tree_update(&self, update: gpui::accesskit::TreeUpdate);
        fn a11y_update_window_bounds(&self);
    }
    forward_mut! {
        fn set_input_handler(&mut self, handler: PlatformInputHandler);
        fn take_input_handler(&mut self) -> Option<PlatformInputHandler>;
        fn set_text_input_configuration(&mut self, configuration: TextInputConfiguration);
        fn set_title(&mut self, title: &str);
        fn set_edited(&mut self, edited: bool);
        fn set_app_id(&mut self, app_id: &str);
        fn map_window(&mut self) -> Result<()>;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, px, size};

    #[test]
    fn only_the_app_grows_with_its_window() {
        let large = size(px(1920.), px(1080.));
        assert_eq!(for_window(large, true), 1.18);
        assert_eq!(for_window(size(px(1100.), px(700.)), true), 1.);
        assert!((for_window(size(px(1408.), px(1000.)), true) - 1.1).abs() < 1e-4);
        assert_eq!(for_window(large, false), 1.);
    }

    #[test]
    fn events_arrive_in_the_same_pixels_as_the_content() {
        let scroll = PlatformInput::Scroll(gpui::ScrollEvent {
            position: point(px(118.), px(59.)),
            delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-23.6))),
            ..Default::default()
        });
        let PlatformInput::Scroll(event) = input(scroll, 1.18) else {
            panic!("the event kept its kind");
        };
        assert!((f32::from(event.position.x) - 100.).abs() < 1e-3);
        assert!((f32::from(event.position.y) - 50.).abs() < 1e-3);
        assert!(matches!(event.delta, gpui::ScrollDelta::Pixels(d) if (f32::from(d.y) + 20.).abs() < 1e-3));
    }
}
