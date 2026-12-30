//! What the keyboard and the gamepad ask of a page (`controller.svelte.ts`). The gamepad presses the
//! keys that do the same, so that menus and lists answer both alike.
use super::*;
use crate::desktop::controller_sounds::{Sound, play};
use gpui::{KeyUpEvent, Keystroke, Modifiers, MouseUpEvent, PlatformInput};

/// A button of the gamepad on a page, or a shortcut that stands for one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::desktop) enum Pad {
    Move(Direction),
    /// A
    Accept,
    /// B
    Back,
    /// X
    Menu,
    /// Y
    Search,
    /// LB and RB: the tab before or after.
    Tab {
        forward: bool,
    },
    /// LT and RT.
    Page {
        up: bool,
    },
    /// The View button.
    Rail,
    /// The Menu button.
    Navigation,
    Scroll(f32, f32),
}

const TABS: [Section; 4] = [
    Section::Home,
    Section::Search,
    Section::Library,
    Section::Settings,
];

/// `KeyEvent.navigationShortcut`.
fn shortcut(event: &KeyDownEvent, writing: bool, mac: bool) -> Option<Pad> {
    let (key, mods) = (event.keystroke.key.as_str(), event.keystroke.modifiers);
    if mods.alt {
        return None;
    }
    if mods.control && key == "tab" {
        return Some(Pad::Tab { forward: !mods.shift });
    }
    if !mods.shift && (mods.control || mac && mods.platform) {
        match key {
            "k" => return Some(Pad::Search),
            "b" => return Some(Pad::Navigation),
            _ => {}
        }
    }
    let menu = matches!(key, "menu" | "contextmenu") || mods.shift && key == "f10";
    (menu && !writing).then_some(Pad::Menu)
}

fn press(key: &'static str, window: &mut Window, cx: &mut App) -> bool {
    let keystroke = Keystroke::parse(key).expect("a fixed key");
    let handled = window.dispatch_keystroke(keystroke.clone(), cx);
    // Buttons answer to the release of a key.
    window.dispatch_event(PlatformInput::KeyUp(KeyUpEvent { keystroke }), cx);
    handled
}

impl Player {
    fn writes(&self, window: &Window) -> bool {
        let handles = self.desktop.as_ref().and_then(|a| a.input_handles.as_ref());
        handles.and_then(|handles| handles.selected(window)).is_some()
    }

    /// The arrows. Up and down also lead out of a text field.
    pub(in crate::desktop) fn spatial_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(a) = self.desktop.as_mut().filter(|_| self.commands.is_none()) else {
            return false;
        };
        if event.keystroke.modifiers.modified() || a.dropdown.open() {
            return false;
        }
        let key = event.keystroke.key.as_str();
        let way = Direction::parse(key);
        let handled = super::super::streams::navigate_virtual(a, key, window);
        if handled {
            play(Sound::Navigate, cx);
        } else {
            let Some(way) = way else { return false };
            if self.writes(window) && !way.is_upright() {
                return false;
            }
            self.spatial_step(way, window, cx);
        }
        cx.notify();
        cx.stop_propagation();
        true
    }

    fn spatial_step(&mut self, way: Direction, window: &mut Window, cx: &mut Context<Self>) {
        let a = self.app();
        a.preview.clear();
        let spatial = a.spatial.clone();
        if spatial.step(way, window, cx) {
            play(Sound::Navigate, cx);
        }
    }

    /// Ctrl+Tab, Ctrl+K, Ctrl+B and the menu key.
    pub(in crate::desktop) fn spatial_shortcut(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.commands.is_some() || event.is_held {
            return false;
        }
        let writing = self.writes(window);
        let Some(pad) = shortcut(event, writing, cfg!(target_os = "macos")) else {
            return false;
        };
        // What has a menu of its own took the key before it came here.
        let handled = pad != Pad::Menu && self.press_pad(pad, window, cx);
        if handled {
            cx.stop_propagation();
            cx.notify();
        }
        handled
    }

    /// What does not come down to a key. Returns whether anything came of it.
    fn press_pad(&mut self, pad: Pad, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(a) = self.desktop.as_mut() else {
            return false;
        };
        let spatial = a.spatial.clone();
        let dialog = spatial.in_dialog();
        let tab = match a.page {
            Page::Section(tab) => TABS.iter().position(|other| *other == tab),
            _ => None,
        };
        match pad {
            Pad::Tab { forward } => {
                let Some(tab) = tab.filter(|_| a.data.is_some() && !dialog) else {
                    return false;
                };
                let step = if forward { 1 } else { TABS.len() - 1 };
                self.section(TABS[(tab + step) % TABS.len()], cx);
                true
            }
            Pad::Search => {
                if tab.is_none() || a.data.is_none() || dialog {
                    return false;
                }
                if a.page.is_search() {
                    play(Sound::Select, cx);
                } else {
                    self.section(Section::Search, cx);
                }
                self.app().fields.focus_on(Field::Search);
                true
            }
            Pad::Page { up } => {
                spatial.trigger_page(up, window, cx);
                true
            }
            Pad::Rail => {
                spatial.toggle_rail(window, cx);
                true
            }
            Pad::Navigation => {
                if !spatial.focus_open_tab(window, cx) {
                    spatial.toggle_rail(window, cx);
                }
                true
            }
            Pad::Scroll(x, y) => {
                spatial.analog(x, y, window);
                true
            }
            Pad::Move(_) | Pad::Accept | Pad::Back | Pad::Menu => false,
        }
    }

    /// The gamepad on a page. `ticket` tells whether the window was left since the button was
    /// pressed. Returns whether the button is taken.
    pub(in crate::desktop) fn pad(
        &mut self,
        pad: Pad,
        ticket: Option<super::super::controller::Ticket>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !window.is_window_active() || self.commands.is_some() || self.desktop.is_none() {
            return false;
        }
        if pad == Pad::Accept && self.writes(window) {
            // The field keeps what is written in it.
            return false;
        }
        let entity = cx.entity();
        // The keys go through the window, which must not be busy with this view.
        window.defer(cx, move |window, cx| {
            let allowed = entity.read_with(cx, |v, _| {
                v.commands.is_none()
                    && ticket.as_ref().is_none_or(|ticket| ticket.current(v, window))
                    && window.is_window_active()
            });
            let spatial = entity.read(cx).desktop.as_ref().map(|a| a.spatial.clone());
            if let Some(spatial) = spatial.filter(|_| allowed) {
                run(pad, &entity, &spatial, window, cx);
            }
        });
        true
    }
}

fn run(pad: Pad, player: &gpui::Entity<Player>, spatial: &Spatial, window: &mut Window, cx: &mut App) {
    let woke = spatial.wake_pad();
    window.refresh();
    match pad {
        Pad::Move(way) => {
            if woke {
                spatial.ensure(window, cx);
            }
            if player.read(cx).writes(window) {
                player.update(cx, |v, cx| {
                    v.spatial_step(way, window, cx);
                    cx.notify();
                });
            } else {
                press(way.key(), window, cx);
            }
        }
        Pad::Accept => {
            play(Sound::Select, cx);
            press("enter", window, cx);
        }
        Pad::Back => {
            play(Sound::Back, cx);
            if spatial.on_rail(window) {
                spatial.toggle_rail(window, cx);
            } else {
                press("escape", window, cx);
            }
        }
        Pad::Menu => {
            let at = spatial.focused_center(window);
            if press("menu", window, cx) {
                return;
            }
            // What only answers to the pointer.
            let Some(position) = at else { return };
            let (button, modifiers) = (gpui::MouseButton::Right, Modifiers::default());
            let down = MouseDownEvent {
                button,
                position,
                modifiers,
                click_count: 1,
                first_mouse: false,
            };
            window.dispatch_event(PlatformInput::MouseDown(down), cx);
            let up = MouseUpEvent {
                button,
                position,
                modifiers,
                click_count: 1,
            };
            window.dispatch_event(PlatformInput::MouseUp(up), cx);
            spatial.wake_pad();
        }
        _ => {
            player.update(cx, |v, cx| {
                v.press_pad(pad, window, cx);
                cx.notify();
            });
        }
    }
}

impl Page {
    fn is_search(&self) -> bool {
        matches!(self, Page::Section(Section::Search))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(key: &'static str) -> KeyDownEvent {
        KeyDownEvent {
            keystroke: Keystroke::parse(key).unwrap(),
            is_held: false,
            prefer_character_input: false,
        }
    }

    #[test]
    fn the_shortcuts_stand_for_the_buttons() {
        let press = |key: &'static str| shortcut(&typed(key), false, false);
        assert_eq!(press("ctrl-tab"), Some(Pad::Tab { forward: true }));
        assert_eq!(press("ctrl-shift-tab"), Some(Pad::Tab { forward: false }));
        assert_eq!(press("ctrl-k"), Some(Pad::Search));
        assert_eq!(press("ctrl-b"), Some(Pad::Navigation));
        assert_eq!(press("shift-f10"), Some(Pad::Menu));
        assert_eq!(press("menu"), Some(Pad::Menu));
        assert_eq!(press("ctrl-shift-k"), None);
        assert_eq!(press("ctrl-alt-tab"), None);
        assert_eq!(press("k"), None);
        assert_eq!(
            shortcut(&typed("shift-f10"), true, false),
            None,
            "a text field keeps it"
        );
        assert_eq!(shortcut(&typed("cmd-k"), false, true), Some(Pad::Search));
        assert_eq!(shortcut(&typed("cmd-k"), false, false), None);
    }
}
