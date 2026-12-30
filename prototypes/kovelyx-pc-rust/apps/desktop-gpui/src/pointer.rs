//! Hides the pointer until it moves again: while the arrows or the gamepad lead through the pages,
//! and over a picture whose controls went away. Tells a finger from the pointer, too.
use gpui::{App, KeyDownEvent, Keystroke, PlatformInput, Window};
use std::sync::atomic::{AtomicBool, Ordering};

static FINGER: AtomicBool = AtomicBool::new(false);

/// Whether what the pointer did last was a finger or a pen. It leaves the pointer where it was lifted,
/// which is not over what is there.
pub(crate) fn is_finger() -> bool {
    FINGER.load(Ordering::Relaxed)
}
/// The pointer did something, which `moved` it or not. Called while its message is handled.
pub(crate) fn note(moved: bool) {
    if from_touch() {
        FINGER.store(true, Ordering::Relaxed);
    } else if moved {
        FINGER.store(false, Ordering::Relaxed);
    }
}
/// Windows makes messages of the mouse from touches and marks them (`MI_WP_SIGNATURE`).
#[cfg(windows)]
fn from_touch() -> bool {
    // SAFETY: it only reads a value of the thread's last message.
    let extra = unsafe { windows::Win32::UI::WindowsAndMessaging::GetMessageExtraInfo() };
    extra.0 as usize & 0xffff_ff00 == 0xff51_5700
}
#[cfg(not(windows))]
fn from_touch() -> bool {
    false
}

/// GPUI only hides the pointer when something is typed, so this types a key that no keyboard has and
/// that writes nothing.
const KEY: &str = "nuvio-hide-pointer";

pub(crate) fn hide(window: &Window, cx: &mut App) {
    let here = window.is_window_active() && window.is_window_hovered();
    if cfg!(test) || !here || !cx.is_cursor_visible() {
        return;
    }
    window.defer(cx, |window, cx| {
        let keystroke = Keystroke {
            key: KEY.into(),
            key_char: Some(String::new()),
            ..Default::default()
        };
        let event = KeyDownEvent {
            keystroke,
            is_held: false,
            prefer_character_input: false,
        };
        window.dispatch_event(PlatformInput::KeyDown(event), cx);
    });
}

/// The key above, which nothing may answer to.
pub(crate) fn is_hiding(event: &KeyDownEvent) -> bool {
    event.keystroke.key == KEY
}
