//! Feed Linux gamepads through the same navigation, repeat and focus logic as XInput.

use super::*;
use gilrs::{Axis, Button, GamepadId, GilrsBuilder};

#[derive(Default)]
struct Pad {
    input: PadState,
    gate: ForegroundGate,
}

impl Pad {
    fn poll(
        &mut self,
        foreground: bool,
        now: u64,
        pressed: impl Fn(Button) -> bool,
        axis: impl Fn(Axis) -> f32,
        analog: &mut AnalogScrollState,
        emit: &mut impl FnMut(ControllerEvent),
    ) -> (f32, f32) {
        // gilrs positive Y is up; the navigation/scroll model uses screen coordinates.
        let mut directions = directions_from_axes(
            axis(Axis::LeftStickX),
            -axis(Axis::LeftStickY),
            &self.input.active_directions(),
        );
        for (physical, direction) in [
            (Button::DPadUp, ControllerDirection::Up),
            (Button::DPadDown, ControllerDirection::Down),
            (Button::DPadLeft, ControllerDirection::Left),
            (Button::DPadRight, ControllerDirection::Right),
        ] {
            if pressed(physical) {
                directions.insert(direction);
            }
        }
        let buttons = [
            (Button::South, XboxButton::A),
            (Button::East, XboxButton::B),
            (Button::West, XboxButton::X),
            (Button::North, XboxButton::Y),
            (Button::LeftTrigger, XboxButton::LB),
            (Button::RightTrigger, XboxButton::RB),
            (Button::LeftTrigger2, XboxButton::LT),
            (Button::RightTrigger2, XboxButton::RT),
            (Button::LeftThumb, XboxButton::LS),
            (Button::RightThumb, XboxButton::RS),
            (Button::Select, XboxButton::View),
            (Button::Start, XboxButton::Menu),
        ]
        .into_iter()
        .filter_map(|(physical, button)| pressed(physical).then_some(button))
        .collect();
        if self
            .gate
            .allow(foreground, &mut self.input, analog, &directions, &buttons, emit)
        {
            self.input.update(&directions, &buttons, now, emit);
            let scroll = |value: f32| {
                if value.abs() >= ANALOG_SCROLL_DEADZONE {
                    value
                } else {
                    0.0
                }
            };
            (scroll(axis(Axis::RightStickX)), -scroll(axis(Axis::RightStickY)))
        } else {
            (0.0, 0.0)
        }
    }
}

// One scroll event per tick like DesktopControllerInput.runSdlLoop: a stationary
// second controller must not cancel scrolling from the first.
fn merge_scroll((x, y): (f32, f32), (dx, dy): (f32, f32)) -> (f32, f32) {
    (
        if dx.abs() > x.abs() { dx } else { x },
        if dy.abs() > y.abs() { dy } else { y },
    )
}

pub(super) fn run(
    running: Arc<AtomicBool>,
    callback: impl Fn(ControllerMessage, Option<u64>),
    host_active: impl Fn() -> Option<u64>,
    require_neutral: bool,
) {
    let mut gilrs = match GilrsBuilder::new()
        .with_force_feedback(false)
        .set_axis_to_btn(0.55, 0.50)
        .build()
    {
        Ok(gilrs) => gilrs,
        Err(error) => {
            log::warn!("controller input unavailable: {error}");
            return;
        }
    };
    let mut pads = HashMap::<GamepadId, Pad>::new();
    let mut analog = AnalogScrollState::default();
    let mut previous_epoch = None;
    while running.load(Ordering::Relaxed) {
        let epoch = host_active();
        let mut emit = |event| callback(ControllerMessage::Event(event), epoch);
        if require_neutral && epoch.is_some() && epoch != previous_epoch {
            for pad in pads.values_mut() {
                pad.gate = ForegroundGate::require_neutral();
            }
        }
        previous_epoch = epoch;
        // Drain queued input and hotplug updates; bound work even under a busy input source.
        let before = pads.len();
        for _ in 0..256 {
            let Some(event) = gilrs.next_event() else {
                break;
            };
            if let gilrs::EventType::Disconnected = event.event
                && let Some(mut pad) = pads.remove(&event.id)
            {
                pad.input.release_all(&mut emit);
            }
        }
        let now = now_ms();
        let foreground = controller_input_enabled() && epoch.is_some();
        let mut scroll = (0.0, 0.0);
        for (id, gamepad) in gilrs.gamepads() {
            let pad = pads.entry(id).or_insert_with(|| {
                let mut pad = Pad::default();
                if require_neutral {
                    pad.gate = ForegroundGate::require_neutral();
                }
                pad
            });
            let movement = pad.poll(
                foreground,
                now,
                |button| gamepad.is_pressed(button),
                |axis| gamepad.value(axis),
                &mut analog,
                &mut emit,
            );
            scroll = merge_scroll(scroll, movement);
        }
        if pads.is_empty() {
            analog.stop(&mut emit);
        } else if foreground {
            analog.update(scroll.0, scroll.1, now, &mut emit);
        }
        if pads.len() != before {
            callback(ControllerMessage::Connected(pads.len()), None);
        }
        gilrs.inc();
        // Keep navigation responsive without 125 Hz wakeups on desktops with no pads.
        let delay = if pads.is_empty() {
            RESCAN_INTERVAL_MS
        } else if foreground {
            POLL_INTERVAL_MS
        } else {
            100
        };
        std::thread::park_timeout(Duration::from_millis(delay));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linux_mapping_uses_screen_coordinates_and_releases_on_disconnect() {
        let mut pad = Pad::default();
        let mut events = Vec::new();
        let mut analog = AnalogScrollState::default();
        let movement = pad.poll(
            true,
            1_000,
            |button| {
                matches!(
                    button,
                    Button::South | Button::LeftTrigger | Button::RightTrigger2 | Button::DPadLeft
                )
            },
            |axis| match axis {
                Axis::LeftStickY => 0.6,
                Axis::RightStickX => 0.2,
                Axis::RightStickY => 0.65,
                _ => 0.0,
            },
            &mut analog,
            &mut |event| events.push(event),
        );
        let (x, y) = merge_scroll(movement, (0.0, 0.0));
        analog.update(x, y, 1_000, &mut |event| events.push(event));
        assert_eq!(
            events,
            vec![
                ControllerEvent::Navigate {
                    direction: ControllerDirection::Up,
                    is_repeat: false
                },
                ControllerEvent::Navigate {
                    direction: ControllerDirection::Left,
                    is_repeat: false
                },
                ControllerEvent::ButtonPressed {
                    button: XboxButton::A
                },
                ControllerEvent::ButtonPressed {
                    button: XboxButton::LB
                },
                ControllerEvent::ButtonPressed {
                    button: XboxButton::RT
                },
                ControllerEvent::AnalogScroll { dx: 0.0, dy: -0.65 },
            ]
        );
        events.clear();
        pad.input.release_all(&mut |event| events.push(event));
        analog.stop(&mut |event| events.push(event));
        assert_eq!(
            events,
            vec![
                ControllerEvent::ButtonReleased {
                    button: XboxButton::A
                },
                ControllerEvent::ButtonReleased {
                    button: XboxButton::LB
                },
                ControllerEvent::ButtonReleased {
                    button: XboxButton::RT
                },
                ControllerEvent::AnalogScroll { dx: 0.0, dy: 0.0 },
            ]
        );
    }

    #[test]
    fn linux_combines_scrolling_from_multiple_pads_per_axis() {
        assert_eq!(merge_scroll((-0.65, 0.50), (0.35, -0.75)), (-0.65, -0.75));
    }

    #[test]
    fn linux_does_not_forward_presses_held_across_focus_changes() {
        let mut analog = AnalogScrollState::default();
        let mut pad = Pad::default();
        let mut events = Vec::new();
        for (time, active, held) in [
            (1_000, false, true),
            (2_000, true, true),
            (3_000, true, false),
            (4_000, true, true),
        ] {
            pad.poll(
                active,
                time,
                |b| held && b == Button::East,
                |_| 0.0,
                &mut analog,
                &mut |event| events.push(event),
            );
        }
        assert_eq!(
            events,
            vec![ControllerEvent::ButtonPressed {
                button: XboxButton::B
            }]
        );
    }
}
