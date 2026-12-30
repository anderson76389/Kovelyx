//! Keep the existing desktop host API; the controller worker itself has no GTK dependency.

pub use nuvio_controller::{
    AnalogScrollState, ControllerDirection, ControllerEvent, ControllerInputHandle, ControllerMessage,
    ForegroundGate, PadState, XboxButton, controller_input_enabled, set_controller_input_enabled,
};

pub fn start_controller_input(
    callback: impl Fn(ControllerMessage) + Send + 'static,
) -> ControllerInputHandle {
    #[cfg(target_os = "linux")]
    let foreground = crate::linux::any_window_active;
    #[cfg(not(target_os = "linux"))]
    let foreground = || true;
    nuvio_controller::start_controller_input(
        move |message, _| callback(message),
        move || foreground().then_some(0),
        false,
    )
}
