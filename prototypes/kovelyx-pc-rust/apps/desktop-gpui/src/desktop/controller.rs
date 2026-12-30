//! The bridge to the native gamepad pollers. Workers only enqueue native commands for this main
//! window; they do not simulate OS keyboard events or grab devices.
use super::{
    controller_sounds::{self, Sound},
    spatial::{Direction, Pad},
    *,
};
use nuvio_controller::{
    ControllerDirection as Axis, ControllerEvent, ControllerInputHandle, ControllerMessage, XboxButton,
};
use std::sync::{
    Weak,
    atomic::{AtomicU64, Ordering},
};

pub(super) const SUPPORTED: bool = cfg!(any(target_os = "linux", windows));

#[derive(Clone, Default)]
struct Foreground(Arc<AtomicU64>);
impl Foreground {
    // Low bit is active; remaining bits identify activation epochs. Queued work from a
    // prior focus epoch is rejected even if the user switches away and back before delivery.
    fn change(&self, active: bool) {
        let mut state = self.0.load(Ordering::Acquire);
        while (state & 1 == 1) != active {
            match self.0.compare_exchange_weak(
                state,
                state.wrapping_add(1),
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => break,
                Err(current) => state = current,
            }
        }
    }
    fn ticket(&self) -> Option<u64> {
        let state = self.0.load(Ordering::Acquire);
        (state & 1 == 1).then_some(state)
    }
}
#[derive(Clone)]
pub(super) struct Ticket(Foreground, u64, Instant);
impl Ticket {
    pub(super) fn current(&self, v: &Player, window: &Window) -> bool {
        window.is_window_active()
            && self.2.elapsed() <= Duration::from_millis(300)
            && self.0.ticket() == Some(self.1)
            && v.desktop.as_ref().is_some_and(|a| {
                a.controller
                    .as_ref()
                    .zip(a.data.as_ref())
                    .is_some_and(|(worker, d)| {
                        d.controller_enabled
                            && d.profile == worker.profile
                            && worker.owner.ptr_eq(&Arc::downgrade(&d.db))
                            && Arc::ptr_eq(&worker.foreground.0, &self.0.0)
                            && worker.window == window.window_handle().window_id()
                    })
            })
    }
}

pub(super) struct Transport {
    /// Invalidated before detaching the queue or stopping the native poller.
    foreground: Foreground,
    owner: Weak<nuvio_storage::Database>,
    profile: i32,
    window: gpui::WindowId,
    _activation: gpui::Subscription,
    _pump: gpui::Task<()>,
    _worker: ControllerInputHandle,
}
impl Drop for Transport {
    fn drop(&mut self) {
        self.foreground.change(false);
    }
}

fn direction(axis: Axis) -> Direction {
    match axis {
        Axis::Up => Direction::Up,
        Axis::Down => Direction::Down,
        Axis::Left => Direction::Left,
        Axis::Right => Direction::Right,
    }
}
/// `handleControllerEvent`.
fn shell_input(event: &ControllerEvent) -> Option<Pad> {
    Some(match event {
        ControllerEvent::Navigate { direction: axis, .. } => Pad::Move(direction(*axis)),
        ControllerEvent::AnalogScroll { dx, dy } if *dx != 0. || *dy != 0. => Pad::Scroll(*dx, *dy),
        ControllerEvent::ButtonPressed { button } => match button {
            XboxButton::A => Pad::Accept,
            XboxButton::B => Pad::Back,
            XboxButton::X => Pad::Menu,
            XboxButton::Y => Pad::Search,
            XboxButton::LB => Pad::Tab { forward: false },
            XboxButton::RB => Pad::Tab { forward: true },
            XboxButton::LT => Pad::Page { up: true },
            XboxButton::RT => Pad::Page { up: false },
            XboxButton::View => Pad::Rail,
            XboxButton::Menu => Pad::Navigation,
            XboxButton::DPadUp => Pad::Move(Direction::Up),
            XboxButton::DPadDown => Pad::Move(Direction::Down),
            XboxButton::DPadLeft => Pad::Move(Direction::Left),
            XboxButton::DPadRight => Pad::Move(Direction::Right),
            XboxButton::LS | XboxButton::RS => return None,
        },
        _ => return None,
    })
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum PlayerAction {
    Key(&'static str, bool),
    Volume(bool),
    Episodes,
    Sources,
}
fn player_action(event: &ControllerEvent) -> Option<PlayerAction> {
    use PlayerAction::*;
    Some(match event {
        ControllerEvent::Navigate {
            direction: Axis::Up, ..
        } => Volume(true),
        ControllerEvent::Navigate {
            direction: Axis::Down,
            ..
        } => Volume(false),
        ControllerEvent::Navigate {
            direction: axis,
            is_repeat,
        } => Key(direction(*axis).key(), *is_repeat),
        ControllerEvent::ButtonPressed { button } => match button {
            XboxButton::A => Key("k", false),
            XboxButton::B => Key("escape", false),
            XboxButton::X => Key("a", false),
            XboxButton::Y => Key("s", false),
            XboxButton::LB | XboxButton::LT => Key("left", false),
            XboxButton::RB | XboxButton::RT => Key("right", false),
            XboxButton::Menu => Episodes,
            XboxButton::View => Sources,
            _ => return None,
        },
        _ => return None,
    })
}

pub(super) fn sync(v: &mut Player, window: &mut Window, cx: &mut Context<Player>) {
    // Offscreen tests inject normalized input via the normal renderer path; never open
    // host input devices as a side effect of validating isolated test preferences.
    if !SUPPORTED || cfg!(test) {
        return;
    }
    let Some(a) = v.desktop.as_mut() else { return };
    let Some(d) = a.data.as_ref().filter(|d| d.controller_enabled) else {
        a.controller = None;
        return;
    };
    let wid = window.window_handle().window_id();
    let owner = Arc::downgrade(&d.db);
    let profile = d.profile;
    if a.controller.as_ref().is_some_and(|running| {
        running.profile == profile && running.owner.ptr_eq(&owner) && running.window == wid
    }) {
        return;
    }
    a.controller = None;
    let foreground = Foreground::default();
    foreground.change(window.is_window_active());
    let observe = foreground.clone();
    let activation =
        cx.observe_window_activation(window, move |_, w, _| observe.change(w.is_window_active()));
    let (tx, mut rx) = tokio::sync::mpsc::channel::<Option<(Ticket, ControllerEvent)>>(24);
    let push = foreground.clone();
    let polling = foreground.clone();
    let worker = nuvio_controller::start_controller_input(
        move |message, epoch| match message {
            ControllerMessage::Event(ControllerEvent::ButtonReleased { .. }) => {}
            ControllerMessage::Event(event) => {
                if let Some(n) = epoch.filter(|n| Some(*n) == push.ticket()) {
                    let _ = tx.try_send(Some((Ticket(push.clone(), n, Instant::now()), event)));
                }
            }
            // The last one was taken away.
            ControllerMessage::Connected(0) => drop(tx.try_send(None)),
            ControllerMessage::Connected(_) => {}
        },
        move || polling.ticket(),
        true,
    );
    let pump = cx.spawn_in(window, async move |view, ctx| {
        while let Some(message) = rx.recv().await {
            let told = view.update_in(ctx, |v, w, cx| match message {
                Some((ticket, event)) => handle(v, event, ticket, w, cx),
                None => {
                    if v.app().spatial.rest() {
                        cx.notify();
                    }
                }
            });
            if told.is_err() {
                break;
            }
        }
    });
    a.controller = Some(Transport {
        foreground,
        profile,
        owner,
        window: wid,
        _activation: activation,
        _pump: pump,
        _worker: worker,
    });
}

fn handle(
    v: &mut Player,
    event: ControllerEvent,
    ticket: Ticket,
    window: &mut Window,
    cx: &mut Context<Player>,
) {
    if !ticket.current(v, window) {
        return;
    }
    if v.commands.is_none() {
        if let Some(input) = shell_input(&event) {
            v.pad(input, Some(ticket), window, cx);
        }
        return;
    }
    let Some(action) = player_action(&event) else {
        return;
    };
    if matches!(
        action,
        PlayerAction::Volume(_) | PlayerAction::Key("left" | "right", _)
    ) {
        controller_sounds::play(Sound::Navigate, cx);
    }
    match action {
        PlayerAction::Key(key, held) => v.key(
            &KeyDownEvent {
                keystroke: gpui::Keystroke::parse(key).expect("fixed controller mapping"),
                is_held: held,
                prefer_character_input: false,
            },
            window,
            cx,
        ),
        _ if v.output.error.is_some()
            || v.pip_locked
            || v.still_watching_open()
            || v.playback_panel_open()
            || v.panel.is_some() => {}
        PlayerAction::Volume(up) => v.step_volume(up, cx),
        PlayerAction::Episodes => v.show_playback_episodes(),
        PlayerAction::Sources => v.show_playback_sources(cx),
    }
    cx.notify();
}

#[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
pub(super) fn inject_shell_event(
    v: &mut Player,
    event: ControllerEvent,
    w: &mut Window,
    cx: &mut Context<Player>,
) -> bool {
    shell_input(&event).is_some_and(|input| v.pad(input, None, w, cx))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_gamepad_works_until_a_profile_turns_it_off() {
        let db = Arc::new(nuvio_storage::Database::open_in_memory().unwrap());
        let a = services::library::test_profile_data(db.clone(), 1).unwrap();
        let other = services::library::test_profile_data(db.clone(), 2).unwrap();
        assert!(a.controller_enabled && other.controller_enabled);
        assert!(!a.set_controller_enabled(false).unwrap());
        assert!(
            !services::library::test_profile_data(db.clone(), 1)
                .unwrap()
                .controller_enabled
        );
        assert!(
            services::library::test_profile_data(db.clone(), 2)
                .unwrap()
                .controller_enabled
        );
        a.set_controller_enabled(true).unwrap();
        assert!(
            services::library::test_profile_data(db, 1)
                .unwrap()
                .controller_enabled
        );
    }

    #[test]
    fn old_or_inactive_foreground_epochs_are_invalidated() {
        let gate = Foreground::default();
        assert_eq!(gate.ticket(), None);
        gate.change(true);
        let first = gate.ticket().unwrap();
        gate.change(true);
        assert_eq!(gate.ticket(), Some(first));
        gate.change(false);
        assert_eq!(gate.ticket(), None);
        gate.change(true);
        assert_ne!(gate.ticket(), Some(first));
    }
    #[test]
    fn shell_and_player_map_the_same_buttons_to_distinct_actions() {
        let a = ControllerEvent::ButtonPressed {
            button: XboxButton::A,
        };
        assert_eq!(shell_input(&a), Some(Pad::Accept));
        assert_eq!(player_action(&a), Some(PlayerAction::Key("k", false)));
        let released = ControllerEvent::ButtonReleased {
            button: XboxButton::A,
        };
        assert!(shell_input(&released).is_none());
        assert_eq!(player_action(&released), None);
        let up = ControllerEvent::Navigate {
            direction: Axis::Up,
            is_repeat: true,
        };
        assert_eq!(shell_input(&up), Some(Pad::Move(Direction::Up)));
        let still = ControllerEvent::AnalogScroll { dx: 0., dy: 0. };
        assert_eq!(shell_input(&still), None);
        assert_eq!(player_action(&still), None);
        assert_eq!(player_action(&up), Some(PlayerAction::Volume(true)));
    }
}
