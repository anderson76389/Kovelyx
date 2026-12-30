//! `DesktopControllerInput.kt` / `ControllerModels.kt` input core: normalized controller events,
//! per-pad edge detection, analog scrolling and foreground gating. Windows uses XInput;
//! Linux uses gilrs (evdev/udev with SDL controller mappings).

static CONTROLLER_INPUT_ENABLED: AtomicBool = AtomicBool::new(true);

/// Port of desktop ControllerInputSettings.desktop.kt: app-level toggle for gamepad input.
pub fn set_controller_input_enabled(enabled: bool) {
    CONTROLLER_INPUT_ENABLED.store(enabled, Ordering::Relaxed);
}

pub fn controller_input_enabled() -> bool {
    CONTROLLER_INPUT_ENABLED.load(Ordering::Relaxed)
}

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
// macOS has no controller backend yet: the polling helpers below are only used on Windows and
// Linux (and by the tests).
#[cfg_attr(not(any(windows, target_os = "linux")), allow(unused_imports))]
use std::time::Duration;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;

#[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
const POLL_INTERVAL_MS: u64 = 8;
#[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
const RESCAN_INTERVAL_MS: u64 = 1_000;
const REPEAT_FIRST_DELAY_MS: u64 = 320;
const REPEAT_INTERVAL_MS: u64 = 105;
#[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
const STICK_ENTER_DEADZONE: f32 = 0.50;
#[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
const STICK_EXIT_DEADZONE: f32 = 0.32;
#[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
const ANALOG_SCROLL_DEADZONE: f32 = 0.28;

/// XML-free XInput button layout shared with controller hints.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum XboxButton {
    A,
    B,
    X,
    Y,
    LB,
    RB,
    LT,
    RT,
    LS,
    RS,
    DPadUp,
    DPadDown,
    DPadLeft,
    DPadRight,
    View,
    Menu,
}

impl XboxButton {
    pub const ALL: [Self; 16] = [
        Self::A,
        Self::B,
        Self::X,
        Self::Y,
        Self::LB,
        Self::RB,
        Self::LT,
        Self::RT,
        Self::LS,
        Self::RS,
        Self::DPadUp,
        Self::DPadDown,
        Self::DPadLeft,
        Self::DPadRight,
        Self::View,
        Self::Menu,
    ];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ControllerDirection {
    Up,
    Down,
    Left,
    Right,
}

impl ControllerDirection {
    pub const ALL: [Self; 4] = [Self::Up, Self::Down, Self::Left, Self::Right];
}

/// Canonical events (`ControllerModels.kt:67-72`).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ControllerEvent {
    Navigate {
        direction: ControllerDirection,
        #[serde(rename = "isRepeat")]
        is_repeat: bool,
    },
    ButtonPressed {
        button: XboxButton,
    },
    ButtonReleased {
        button: XboxButton,
    },
    AnalogScroll {
        dx: f32,
        dy: f32,
    },
}

/// What the shell bridge sends to the WebView (events plus connection count changes).
#[derive(Debug, Clone, PartialEq)]
pub enum ControllerMessage {
    Event(ControllerEvent),
    Connected(usize),
}

/// `DesktopControllerInput.PadState` (`DesktopControllerInput.kt:91-167`).
#[derive(Default)]
pub struct PadState {
    held_directions: HashMap<ControllerDirection, u64>,
    repeat_at: HashMap<ControllerDirection, u64>,
    held_buttons: HashSet<XboxButton>,
    suppressed_directions: HashSet<ControllerDirection>,
    suppressed_buttons: HashSet<XboxButton>,
}

impl PadState {
    pub fn update(
        &mut self,
        directions: &HashSet<ControllerDirection>,
        buttons: &HashSet<XboxButton>,
        now_ms: u64,
        emit: &mut impl FnMut(ControllerEvent),
    ) {
        for direction in ControllerDirection::ALL {
            let pressed = directions.contains(&direction);
            if self.suppressed_directions.contains(&direction) {
                if !pressed {
                    self.suppressed_directions.remove(&direction);
                }
                continue;
            }
            let previous = self.held_directions.get(&direction).copied();
            if pressed {
                if previous.is_none() {
                    self.held_directions.insert(direction, now_ms);
                    self.repeat_at.insert(direction, now_ms + REPEAT_FIRST_DELAY_MS);
                    emit(ControllerEvent::Navigate {
                        direction,
                        is_repeat: false,
                    });
                } else if now_ms >= self.repeat_at.get(&direction).copied().unwrap_or(u64::MAX) {
                    self.repeat_at.insert(direction, now_ms + REPEAT_INTERVAL_MS);
                    emit(ControllerEvent::Navigate {
                        direction,
                        is_repeat: true,
                    });
                }
            } else {
                self.held_directions.remove(&direction);
                self.repeat_at.remove(&direction);
            }
        }
        for button in XboxButton::ALL {
            let pressed = buttons.contains(&button);
            if self.suppressed_buttons.contains(&button) {
                if !pressed {
                    self.suppressed_buttons.remove(&button);
                }
                continue;
            }
            if pressed && self.held_buttons.insert(button) {
                emit(ControllerEvent::ButtonPressed { button });
            } else if !pressed && self.held_buttons.remove(&button) {
                emit(ControllerEvent::ButtonReleased { button });
            }
        }
    }

    pub fn release_all(&mut self, emit: &mut impl FnMut(ControllerEvent)) {
        for button in XboxButton::ALL {
            if self.held_buttons.contains(&button) {
                emit(ControllerEvent::ButtonReleased { button });
            }
        }
        self.reset();
    }

    pub fn suppress_held(
        &mut self,
        directions: &HashSet<ControllerDirection>,
        buttons: &HashSet<XboxButton>,
    ) {
        self.reset();
        self.suppressed_directions.extend(directions.iter().copied());
        self.suppressed_buttons.extend(buttons.iter().copied());
    }

    pub fn reset(&mut self) {
        self.held_directions.clear();
        self.repeat_at.clear();
        self.held_buttons.clear();
        self.suppressed_directions.clear();
        self.suppressed_buttons.clear();
    }

    pub fn active_directions(&self) -> HashSet<ControllerDirection> {
        self.held_directions
            .keys()
            .chain(self.suppressed_directions.iter())
            .copied()
            .collect()
    }
}

/// `DesktopControllerInput.AnalogScrollState` (`DesktopControllerInput.kt:170-200`).
#[derive(Default)]
pub struct AnalogScrollState {
    last_sent_at: u64,
    wait_for_center: bool,
}

impl AnalogScrollState {
    pub fn update(
        &mut self,
        analog_dx: f32,
        analog_dy: f32,
        now_ms: u64,
        emit: &mut impl FnMut(ControllerEvent),
    ) {
        let moving = analog_dx.abs() > 0.01 || analog_dy.abs() > 0.01;
        if self.wait_for_center {
            if !moving {
                self.wait_for_center = false;
            }
            return;
        }
        if moving {
            emit(ControllerEvent::AnalogScroll {
                dx: analog_dx,
                dy: analog_dy,
            });
            self.last_sent_at = now_ms;
        } else if now_ms.saturating_sub(self.last_sent_at) < 120 {
            emit(ControllerEvent::AnalogScroll { dx: 0.0, dy: 0.0 });
        }
    }

    pub fn stop(&mut self, emit: &mut impl FnMut(ControllerEvent)) {
        if self.last_sent_at != 0 {
            emit(ControllerEvent::AnalogScroll { dx: 0.0, dy: 0.0 });
        }
        self.last_sent_at = 0;
    }

    pub fn suppress_until_centered(&mut self) {
        self.wait_for_center = true;
    }
}

/// `DesktopControllerInput.ForegroundGate` (`DesktopControllerInput.kt:206-232`).
pub struct ForegroundGate {
    in_foreground: bool,
}

impl Default for ForegroundGate {
    fn default() -> Self {
        Self::new()
    }
}

impl ForegroundGate {
    /// `Default` starts in the foreground like the Kotlin class.
    pub fn new() -> Self {
        Self { in_foreground: true }
    }

    /// New opt-in consumers must not treat a button held at worker startup as a fresh edge.
    pub fn require_neutral() -> Self {
        Self { in_foreground: false }
    }

    pub fn allow(
        &mut self,
        foreground: bool,
        pad: &mut PadState,
        analog: &mut AnalogScrollState,
        directions: &HashSet<ControllerDirection>,
        buttons: &HashSet<XboxButton>,
        emit: &mut impl FnMut(ControllerEvent),
    ) -> bool {
        if !foreground {
            if self.in_foreground {
                pad.release_all(emit);
                analog.stop(emit);
                self.in_foreground = false;
            }
            return false;
        }
        if !self.in_foreground {
            pad.suppress_held(directions, buttons);
            analog.suppress_until_centered();
            self.in_foreground = true;
        }
        true
    }
}

#[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
fn directions_from_axes(
    x: f32,
    y: f32,
    active: &HashSet<ControllerDirection>,
) -> HashSet<ControllerDirection> {
    let mut result = HashSet::with_capacity(2);
    let threshold_x =
        if active.contains(&ControllerDirection::Left) || active.contains(&ControllerDirection::Right) {
            STICK_EXIT_DEADZONE
        } else {
            STICK_ENTER_DEADZONE
        };
    let threshold_y =
        if active.contains(&ControllerDirection::Up) || active.contains(&ControllerDirection::Down) {
            STICK_EXIT_DEADZONE
        } else {
            STICK_ENTER_DEADZONE
        };
    if y <= -threshold_y {
        result.insert(ControllerDirection::Up);
    }
    if y >= threshold_y {
        result.insert(ControllerDirection::Down);
    }
    if x <= -threshold_x {
        result.insert(ControllerDirection::Left);
    }
    if x >= threshold_x {
        result.insert(ControllerDirection::Right);
    }
    result
}

#[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

/// Running controller input worker.
pub struct ControllerInputHandle {
    running: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl ControllerInputHandle {
    pub fn stop(&mut self) {
        self.running.store(false, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            thread.thread().unpark();
            let _ = thread.join();
        }
    }
}

impl Drop for ControllerInputHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(target_os = "linux")]
mod linux;

#[cfg(target_os = "linux")]
use linux::run as run_controller_loop;
#[cfg(windows)]
use windows_backend::run_xinput_loop as run_controller_loop;

/// Starts the platform controller poller; other platforms return a no-op handle.
/// The host supplies its current foreground epoch (or None while inactive), and emitted
/// messages retain the sampled epoch instead of being tagged with a later window state.
pub fn start_controller_input(
    callback: impl Fn(ControllerMessage, Option<u64>) + Send + 'static,
    foreground: impl Fn() -> Option<u64> + Send + 'static,
    require_neutral: bool,
) -> ControllerInputHandle {
    let running = Arc::new(AtomicBool::new(true));
    #[cfg(any(windows, target_os = "linux"))]
    {
        let thread_running = Arc::clone(&running);
        let thread = std::thread::Builder::new()
            .name("NuvioControllerInput".into())
            .spawn(move || run_controller_loop(thread_running, callback, foreground, require_neutral))
            .ok();
        ControllerInputHandle { running, thread }
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = (callback, foreground, require_neutral);
        ControllerInputHandle {
            running,
            thread: None,
        }
    }
}

#[cfg(windows)]
mod windows_backend {
    use super::*;

    const USER_INDEXES: u32 = 4;
    const ERROR_DEVICE_NOT_CONNECTED: u32 = 1167;

    const DPAD_UP: u16 = 0x0001;
    const DPAD_DOWN: u16 = 0x0002;
    const DPAD_LEFT: u16 = 0x0004;
    const DPAD_RIGHT: u16 = 0x0008;
    const BUTTON_START: u16 = 0x0010;
    const BUTTON_BACK: u16 = 0x0020;
    const BUTTON_LEFT_THUMB: u16 = 0x0040;
    const BUTTON_RIGHT_THUMB: u16 = 0x0080;
    const BUTTON_LB: u16 = 0x0100;
    const BUTTON_RB: u16 = 0x0200;
    const BUTTON_A: u16 = 0x1000;
    const BUTTON_B: u16 = 0x2000;
    const BUTTON_X: u16 = 0x4000;
    const BUTTON_Y: u16 = 0x8000;
    const TRIGGER_THRESHOLD: f32 = 0.55;

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    pub(super) struct XInputGamepad {
        pub buttons: u16,
        pub left_trigger: u8,
        pub right_trigger: u8,
        pub thumb_lx: i16,
        pub thumb_ly: i16,
        pub thumb_rx: i16,
        pub thumb_ry: i16,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct XInputState {
        packet_number: u32,
        gamepad: XInputGamepad,
    }

    type XInputGetStateFn = unsafe extern "system" fn(u32, *mut XInputState) -> u32;

    struct XInputApi {
        _library: libloading::Library,
        get_state: XInputGetStateFn,
    }

    impl XInputApi {
        fn load() -> Option<Self> {
            for name in ["xinput1_4", "xinput1_3", "xinput9_1_0"] {
                let Ok(library) = (unsafe { libloading::Library::new(name) }) else {
                    continue;
                };
                let Ok(symbol) = (unsafe { library.get::<XInputGetStateFn>(b"XInputGetState\0") }) else {
                    continue;
                };
                let get_state = *symbol;
                log::info!("XInput loaded ({name})");
                return Some(Self {
                    _library: library,
                    get_state,
                });
            }
            log::warn!("no XInput DLL found - controller disabled");
            None
        }

        fn get_state(&self, index: u32, state: &mut XInputState) -> u32 {
            unsafe { (self.get_state)(index, state) }
        }
    }

    type GetForegroundWindowFn = unsafe extern "system" fn() -> *mut std::ffi::c_void;
    type GetWindowThreadProcessIdFn = unsafe extern "system" fn(*mut std::ffi::c_void, *mut u32) -> u32;
    type IsIconicFn = unsafe extern "system" fn(*mut std::ffi::c_void) -> i32;

    struct User32Api {
        _library: libloading::Library,
        get_foreground_window: GetForegroundWindowFn,
        get_window_thread_process_id: GetWindowThreadProcessIdFn,
        is_iconic: IsIconicFn,
    }

    impl User32Api {
        fn load() -> Option<Self> {
            let library = unsafe { libloading::Library::new("user32") }.ok()?;
            let get_foreground_window = unsafe {
                *library
                    .get::<GetForegroundWindowFn>(b"GetForegroundWindow\0")
                    .ok()?
            };
            let get_window_thread_process_id = unsafe {
                *library
                    .get::<GetWindowThreadProcessIdFn>(b"GetWindowThreadProcessId\0")
                    .ok()?
            };
            let is_iconic = unsafe { *library.get::<IsIconicFn>(b"IsIconic\0").ok()? };
            Some(Self {
                _library: library,
                get_foreground_window,
                get_window_thread_process_id,
                is_iconic,
            })
        }

        fn is_app_in_foreground(&self, current_process_id: u32) -> bool {
            let window = unsafe { (self.get_foreground_window)() };
            if window.is_null() {
                return false;
            }
            let mut process_id = 0u32;
            let thread = unsafe { (self.get_window_thread_process_id)(window, &mut process_id) };
            if thread == 0 {
                return true;
            }
            if process_id != current_process_id {
                return false;
            }
            unsafe { (self.is_iconic)(window) == 0 }
        }
    }

    pub(super) struct XInputSnapshot {
        pub buttons_mask: u16,
        pub thumb_lx: f32,
        pub thumb_ly: f32,
        pub thumb_rx: f32,
        pub thumb_ry: f32,
        pub left_trigger: f32,
        pub right_trigger: f32,
    }

    pub(super) struct MappedInput {
        pub directions: HashSet<ControllerDirection>,
        pub buttons: HashSet<XboxButton>,
        pub analog_dx: f32,
        pub analog_dy: f32,
    }

    pub(super) fn map_xinput_snapshot(
        snapshot: &XInputSnapshot,
        active_directions: &HashSet<ControllerDirection>,
    ) -> MappedInput {
        let mask = snapshot.buttons_mask;
        let mut directions = directions_from_axes(snapshot.thumb_lx, -snapshot.thumb_ly, active_directions);
        if mask & DPAD_UP != 0 {
            directions.insert(ControllerDirection::Up);
        }
        if mask & DPAD_DOWN != 0 {
            directions.insert(ControllerDirection::Down);
        }
        if mask & DPAD_LEFT != 0 {
            directions.insert(ControllerDirection::Left);
        }
        if mask & DPAD_RIGHT != 0 {
            directions.insert(ControllerDirection::Right);
        }
        let mut buttons = HashSet::new();
        if mask & BUTTON_A != 0 {
            buttons.insert(XboxButton::A);
        }
        if mask & BUTTON_B != 0 {
            buttons.insert(XboxButton::B);
        }
        if mask & BUTTON_X != 0 {
            buttons.insert(XboxButton::X);
        }
        if mask & BUTTON_Y != 0 {
            buttons.insert(XboxButton::Y);
        }
        if mask & BUTTON_LB != 0 {
            buttons.insert(XboxButton::LB);
        }
        if mask & BUTTON_RB != 0 {
            buttons.insert(XboxButton::RB);
        }
        if mask & BUTTON_START != 0 {
            buttons.insert(XboxButton::Menu);
        }
        if mask & BUTTON_BACK != 0 {
            buttons.insert(XboxButton::View);
        }
        if mask & BUTTON_LEFT_THUMB != 0 {
            buttons.insert(XboxButton::LS);
        }
        if mask & BUTTON_RIGHT_THUMB != 0 {
            buttons.insert(XboxButton::RS);
        }
        if snapshot.left_trigger >= TRIGGER_THRESHOLD {
            buttons.insert(XboxButton::LT);
        }
        if snapshot.right_trigger >= TRIGGER_THRESHOLD {
            buttons.insert(XboxButton::RT);
        }
        let analog_dx = if snapshot.thumb_rx.abs() >= ANALOG_SCROLL_DEADZONE {
            snapshot.thumb_rx
        } else {
            0.0
        };
        let analog_dy = if snapshot.thumb_ry.abs() >= ANALOG_SCROLL_DEADZONE {
            -snapshot.thumb_ry
        } else {
            0.0
        };
        MappedInput {
            directions,
            buttons,
            analog_dx,
            analog_dy,
        }
    }

    fn sleep_quietly(duration: Duration) {
        std::thread::park_timeout(duration);
    }

    pub(super) fn run_xinput_loop(
        running: Arc<AtomicBool>,
        callback: impl Fn(ControllerMessage, Option<u64>),
        host_active: impl Fn() -> Option<u64>,
        require_neutral: bool,
    ) {
        let Some(xinput) = XInputApi::load() else {
            return;
        };
        let user32 = User32Api::load();
        if user32.is_none() {
            log::warn!("user32 not available - controller input is not limited to the foreground");
        }
        let current_process_id = std::process::id();
        let mut state = XInputState::default();
        let mut input = PadState::default();
        let mut analog = AnalogScrollState::default();
        let mut gate = ForegroundGate::new();
        let mut connected_index: Option<u32> = None;
        let mut rescan_at = 0u64;
        let mut previous_epoch = None;

        while running.load(Ordering::Relaxed) {
            let now = now_ms();
            if connected_index.is_none() {
                if now < rescan_at {
                    let wait = (rescan_at - now).clamp(1, RESCAN_INTERVAL_MS);
                    sleep_quietly(Duration::from_millis(wait));
                    continue;
                }
                rescan_at = now + RESCAN_INTERVAL_MS;
                connected_index = (0..USER_INDEXES).find(|index| xinput.get_state(*index, &mut state) == 0);
                let Some(index) = connected_index else {
                    continue;
                };
                input.reset();
                if require_neutral {
                    gate = ForegroundGate::require_neutral();
                }
                log::info!("controller connected (xinput {index})");
                callback(ControllerMessage::Connected(1), None);
            }
            let Some(index) = connected_index else {
                continue;
            };
            let epoch = host_active();
            let rc = xinput.get_state(index, &mut state);
            if rc != 0 {
                if rc == ERROR_DEVICE_NOT_CONNECTED {
                    log::info!("controller disconnected");
                    input.reset();
                    connected_index = None;
                    callback(ControllerMessage::Connected(0), None);
                }
                sleep_quietly(Duration::from_millis(POLL_INTERVAL_MS));
                continue;
            }
            let pad = state.gamepad;
            let snapshot = XInputSnapshot {
                buttons_mask: pad.buttons,
                thumb_lx: pad.thumb_lx as f32 / 32768.0,
                thumb_ly: pad.thumb_ly as f32 / 32768.0,
                thumb_rx: pad.thumb_rx as f32 / 32768.0,
                thumb_ry: pad.thumb_ry as f32 / 32768.0,
                left_trigger: pad.left_trigger as f32 / 255.0,
                right_trigger: pad.right_trigger as f32 / 255.0,
            };
            let mapped = map_xinput_snapshot(&snapshot, &input.active_directions());
            if require_neutral && epoch.is_some() && epoch != previous_epoch {
                gate = ForegroundGate::require_neutral();
            }
            previous_epoch = epoch;
            let foreground = epoch.is_some()
                && user32
                    .as_ref()
                    .is_none_or(|api| api.is_app_in_foreground(current_process_id));
            let mut emit = |event: ControllerEvent| {
                callback(ControllerMessage::Event(event), epoch);
            };
            if !controller_input_enabled() {
                let empty_directions = HashSet::new();
                let empty_buttons = HashSet::new();
                let _ = gate.allow(
                    false,
                    &mut input,
                    &mut analog,
                    &empty_directions,
                    &empty_buttons,
                    &mut emit,
                );
                sleep_quietly(Duration::from_millis(POLL_INTERVAL_MS));
                continue;
            }
            if gate.allow(
                foreground,
                &mut input,
                &mut analog,
                &mapped.directions,
                &mapped.buttons,
                &mut emit,
            ) {
                input.update(&mapped.directions, &mapped.buttons, now, &mut emit);
                analog.update(mapped.analog_dx, mapped.analog_dy, now, &mut emit);
            }
            sleep_quietly(Duration::from_millis(POLL_INTERVAL_MS));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opt_in_while_held_requires_release_before_an_action() {
        let mut gate = ForegroundGate::require_neutral();
        let mut pad = PadState::default();
        let mut analog = AnalogScrollState::default();
        let dirs = HashSet::new();
        let held = HashSet::from([XboxButton::A]);
        let idle = HashSet::new();
        let mut seen = Vec::new();
        assert!(
            gate.allow(true, &mut pad, &mut analog, &dirs, &held, &mut |event| seen
                .push(event))
        );
        pad.update(&dirs, &held, 0, &mut |event| seen.push(event));
        pad.update(&dirs, &idle, 100, &mut |event| seen.push(event));
        assert!(seen.is_empty());
        pad.update(&dirs, &held, 200, &mut |event| seen.push(event));
        assert_eq!(
            seen,
            vec![ControllerEvent::ButtonPressed {
                button: XboxButton::A
            }]
        );
    }

    #[derive(Default)]
    struct GateHarness {
        events: Vec<ControllerEvent>,
        pad: PadState,
        analog: AnalogScrollState,
        gate: ForegroundGate,
    }

    impl GateHarness {
        fn poll(
            &mut self,
            foreground: bool,
            directions: &[ControllerDirection],
            buttons: &[XboxButton],
            stick_y: f32,
            now_ms: u64,
        ) {
            let directions: HashSet<_> = directions.iter().copied().collect();
            let buttons: HashSet<_> = buttons.iter().copied().collect();
            let events = &mut self.events;
            let mut emit = |event| events.push(event);
            if self.gate.allow(
                foreground,
                &mut self.pad,
                &mut self.analog,
                &directions,
                &buttons,
                &mut emit,
            ) {
                self.pad.update(&directions, &buttons, now_ms, &mut emit);
                self.analog.update(0.0, stick_y, now_ms, &mut emit);
            }
        }
    }

    #[test]
    fn input_reaches_the_app_while_it_is_in_front() {
        let mut h = GateHarness::default();
        h.poll(true, &[], &[XboxButton::A], 0.0, 1_000_000);
        h.poll(true, &[ControllerDirection::Up], &[], 0.0, 1_000_000);
        assert_eq!(
            h.events,
            vec![
                ControllerEvent::ButtonPressed {
                    button: XboxButton::A
                },
                ControllerEvent::Navigate {
                    direction: ControllerDirection::Up,
                    is_repeat: false
                },
                ControllerEvent::ButtonReleased {
                    button: XboxButton::A
                },
            ]
        );
    }

    #[test]
    fn input_is_dropped_while_another_app_is_in_front() {
        let mut h = GateHarness::default();
        h.poll(false, &[], &[XboxButton::A], 0.0, 1_000_000);
        h.poll(
            false,
            &[ControllerDirection::Up],
            &[XboxButton::B],
            0.0,
            1_000_000,
        );
        h.poll(false, &[], &[], 0.8, 1_000_000);
        assert!(h.events.is_empty(), "unexpected events: {:?}", h.events);
    }

    #[test]
    fn held_buttons_are_released_when_the_app_loses_focus() {
        let mut h = GateHarness::default();
        h.poll(true, &[], &[XboxButton::RT], 0.0, 1_000_000);
        h.events.clear();
        h.poll(false, &[], &[XboxButton::RT], 0.0, 1_000_000);
        assert_eq!(
            h.events,
            vec![ControllerEvent::ButtonReleased {
                button: XboxButton::RT
            }]
        );
    }

    #[test]
    fn a_scroll_in_progress_stops_when_the_app_loses_focus() {
        let mut h = GateHarness::default();
        h.poll(true, &[], &[], 0.8, 1_000);
        h.events.clear();
        h.poll(false, &[], &[], 0.8, 1_010);
        assert_eq!(h.events, vec![ControllerEvent::AnalogScroll { dx: 0.0, dy: 0.0 }]);
    }

    #[test]
    fn input_held_when_coming_back_is_ignored_until_released() {
        let mut h = GateHarness::default();
        h.poll(
            false,
            &[ControllerDirection::Down],
            &[XboxButton::A],
            0.0,
            1_000_000,
        );
        h.poll(true, &[ControllerDirection::Down], &[XboxButton::A], 0.0, 0);
        h.poll(true, &[ControllerDirection::Down], &[XboxButton::A], 0.0, 2_000);
        assert!(
            h.events.is_empty(),
            "held input fired after coming back: {:?}",
            h.events
        );
        h.poll(true, &[], &[], 0.0, 2_100);
        assert!(
            h.events.is_empty(),
            "release reported for an unseen press: {:?}",
            h.events
        );
        h.poll(true, &[ControllerDirection::Down], &[XboxButton::A], 0.0, 2_200);
        assert_eq!(
            h.events,
            vec![
                ControllerEvent::Navigate {
                    direction: ControllerDirection::Down,
                    is_repeat: false
                },
                ControllerEvent::ButtonPressed {
                    button: XboxButton::A
                },
            ]
        );
    }

    #[test]
    fn the_stick_is_ignored_after_coming_back_until_it_returns_to_rest() {
        let mut h = GateHarness::default();
        h.poll(false, &[], &[], 0.8, 1_000_000);
        h.poll(true, &[], &[], 0.8, 0);
        assert!(
            h.events.is_empty(),
            "stick held from the other app scrolled: {:?}",
            h.events
        );
        h.poll(true, &[], &[], 0.0, 10);
        h.poll(true, &[], &[], 0.6, 20);
        assert_eq!(h.events, vec![ControllerEvent::AnalogScroll { dx: 0.0, dy: 0.6 }]);
    }

    #[test]
    fn only_the_focus_change_is_handled_once() {
        let mut h = GateHarness::default();
        h.poll(true, &[], &[XboxButton::A], 0.0, 1_000_000);
        h.events.clear();
        for _ in 0..3 {
            h.poll(false, &[], &[XboxButton::A], 0.0, 1_000_000);
        }
        assert_eq!(
            h.events,
            vec![ControllerEvent::ButtonReleased {
                button: XboxButton::A
            }]
        );
        let directions = HashSet::new();
        let buttons = HashSet::new();
        let mut emit = |_| {};
        assert!(
            !h.gate
                .allow(false, &mut h.pad, &mut h.analog, &directions, &buttons, &mut emit)
        );
    }

    #[test]
    fn directions_repeat_after_320ms_then_every_105ms() {
        let mut pad = PadState::default();
        let directions: HashSet<_> = [ControllerDirection::Right].into_iter().collect();
        let empty = HashSet::new();
        let mut events = Vec::new();
        let mut emit = |event| events.push(event);
        pad.update(&directions, &empty, 0, &mut emit);
        pad.update(&directions, &empty, 319, &mut emit);
        pad.update(&directions, &empty, 320, &mut emit);
        pad.update(&directions, &empty, 424, &mut emit);
        pad.update(&directions, &empty, 425, &mut emit);
        assert_eq!(
            events,
            vec![
                ControllerEvent::Navigate {
                    direction: ControllerDirection::Right,
                    is_repeat: false
                },
                ControllerEvent::Navigate {
                    direction: ControllerDirection::Right,
                    is_repeat: true
                },
                ControllerEvent::Navigate {
                    direction: ControllerDirection::Right,
                    is_repeat: true
                },
            ]
        );
    }

    #[test]
    fn stick_hysteresis_uses_enter_and_exit_deadzones() {
        let empty = HashSet::new();
        assert!(directions_from_axes(0.0, -0.4, &empty).is_empty());
        let active: HashSet<_> = [ControllerDirection::Up].into_iter().collect();
        assert!(directions_from_axes(0.0, -0.4, &active).contains(&ControllerDirection::Up));
        assert!(directions_from_axes(0.4, 0.0, &empty).is_empty());
        assert!(directions_from_axes(0.52, 0.0, &empty).contains(&ControllerDirection::Right));
    }

    #[cfg(windows)]
    #[test]
    fn xinput_mapping_matches_the_upstream_masks_and_thresholds() {
        use windows_backend::{XInputSnapshot, map_xinput_snapshot};
        let mask = 0x0004 | 0x0002 | 0x1000 | 0x2000 | 0x0100 | 0x0200 | 0x0010 | 0x0020;
        let snapshot = XInputSnapshot {
            buttons_mask: mask,
            thumb_lx: 0.6,
            thumb_ly: 0.6,
            thumb_rx: 0.4,
            thumb_ry: 0.3,
            left_trigger: 0.54,
            right_trigger: 0.55,
        };
        let mapped = map_xinput_snapshot(&snapshot, &HashSet::new());
        assert!(mapped.directions.contains(&ControllerDirection::Up));
        assert!(mapped.directions.contains(&ControllerDirection::Down));
        assert!(mapped.directions.contains(&ControllerDirection::Left));
        assert!(mapped.directions.contains(&ControllerDirection::Right));
        for button in [
            XboxButton::A,
            XboxButton::B,
            XboxButton::LB,
            XboxButton::RB,
            XboxButton::Menu,
            XboxButton::View,
            XboxButton::RT,
        ] {
            assert!(mapped.buttons.contains(&button), "missing {button:?}");
        }
        assert!(!mapped.buttons.contains(&XboxButton::LT));
        assert_eq!(mapped.analog_dx, 0.4);
        assert!((mapped.analog_dy + 0.3).abs() < f32::EPSILON);
    }

    #[test]
    fn event_json_matches_the_ui_contract() {
        assert_eq!(
            serde_json::to_value(ControllerEvent::Navigate {
                direction: ControllerDirection::Up,
                is_repeat: true
            })
            .unwrap(),
            serde_json::json!({
                "type": "navigate",
                "direction": "up",
                "isRepeat": true
            })
        );
        assert_eq!(
            serde_json::to_value(ControllerEvent::ButtonPressed {
                button: XboxButton::Menu
            })
            .unwrap(),
            serde_json::json!({"type": "buttonPressed", "button": "menu"})
        );
        assert_eq!(
            serde_json::to_value(ControllerEvent::AnalogScroll { dx: 0.0, dy: -0.5 }).unwrap(),
            serde_json::json!({"type": "analogScroll", "dx": 0.0, "dy": -0.5})
        );
    }
}
