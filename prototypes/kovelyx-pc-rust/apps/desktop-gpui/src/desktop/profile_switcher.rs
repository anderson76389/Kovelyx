//! Changing the profile without leaving the page: the list in the sidebar
//! (`SidebarProfileSwitcherStack`) and the popup of the top bar (`ProfileSwitcherPopup`), with
//! their PIN step (`CompactPinEntry`).
use super::{motion, *};
use gpui::{
    Animation, AnimationExt, AnyElement, Bounds, BoxShadow, Div, FontWeight, Pixels, Role, Stateful, canvas,
    div, point, px, rgb, rgba, svg,
};
use nuvio_sync::NuvioProfile;
use std::{cell::Cell, rc::Rc};

const MOST: usize = 6;
const TEXT: u32 = 0xf5f7f8;
const MUTED: u32 = 0x969ca3;
const DANGER: u32 = 0xe36a8a;
/// 11, 12, 14 and 18 sp at the app's text scale.
const SMALL: f32 = 11.88;
const LABEL: f32 = 12.96;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Place {
    Sidebar,
    TopBar,
}

struct Pin {
    profile: NuvioProfile,
    digits: String,
    error: Option<String>,
    checking: bool,
}

/// A profile of the popup and where it is.
type Bubble = (i32, Bounds<Pixels>);

#[derive(Default)]
pub(super) struct Switcher {
    /// The account's profiles as they were when this one was entered.
    pub(super) profiles: Vec<NuvioProfile>,
    open: Option<Place>,
    pin: Option<Pin>,
    /// The profile under a held pointer, which releasing it picks.
    pub(super) held: Option<i32>,
    /// Where the top bar's profile tab and the profiles of its popup are.
    pub(super) anchor: Rc<Cell<Bounds<Pixels>>>,
    bubbles: Rc<std::cell::RefCell<Vec<Bubble>>>,
    epoch: u64,
}
impl Switcher {
    pub(super) fn shows(&self, place: Place) -> bool {
        self.open == Some(place)
    }
    pub(super) fn open(&mut self, place: Place) {
        self.open = (!self.profiles.is_empty()).then_some(place);
        self.pin = None;
        self.held = None;
        self.epoch = self.epoch.wrapping_add(1);
    }
    pub(super) fn close(&mut self) {
        self.open = None;
        self.pin = None;
        self.held = None;
    }
    /// An inline list or popup and its pending input belong to the chrome that opened it.
    pub(super) fn keep_visible(&mut self, visible: Option<Place>) {
        if self.open.is_some() && self.open != visible {
            self.close();
        }
    }
    /// Escape and Back leave the PIN first, then the list. Returns whether there was either.
    pub(super) fn step_back(&mut self) -> bool {
        if self.pin.take().is_some() {
            return true;
        }
        let open = self.open.is_some();
        self.close();
        open
    }
    /// The height of the sidebar's list, which pushes the tabs down.
    pub(super) fn stack_height(&self) -> f32 {
        let rows = self.profiles.len() + usize::from(self.profiles.len() < MOST);
        44. * rows as f32 + 4. * (rows as f32 - 1.)
    }
    pub(super) fn hold(&mut self, at: gpui::Point<Pixels>) -> bool {
        if self.pin.is_some() {
            return false;
        }
        let over = self
            .bubbles
            .borrow()
            .iter()
            .find(|(_, bounds)| bounds.contains(&at))
            .map(|(index, _)| *index);
        std::mem::replace(&mut self.held, over) != over
    }
}

pub(super) fn label(profile: &NuvioProfile, cx: &Context<Player>) -> String {
    if profile.name.trim().is_empty() {
        crate::locale_format::text(
            cx,
            "profile_label_number",
            "Profile %1$d",
            &[crate::locale_format::Arg::Number(profile.profile_index)],
        )
    } else {
        profile.name.clone()
    }
}

/// `ActiveProfileMiniAvatar`: the profile's picture, else its initial on its own color.
pub(super) fn avatar(profile: &NuvioProfile, selected: bool, size: f32, a: &Desktop) -> Div {
    let (shade, ground, picture) = profile_editor::face(profile, 128, size / 2., a);
    div()
        .flex_none()
        .size(px(size))
        .relative()
        .rounded_full()
        .overflow_hidden()
        .flex()
        .items_center()
        .justify_center()
        .bg(rgba(if picture.is_some() {
            ground << 8 | 255
        } else {
            shade << 8 | 38
        }))
        .text_color(rgb(shade))
        .text_size(px(size * 0.45 * 1.08))
        .font_weight(FontWeight::BOLD)
        .map(|circle| match (picture, profile.name.trim().chars().next()) {
            (Some(picture), _) => circle.child(picture),
            (None, Some(initial)) => circle.child(initial.to_uppercase().collect::<String>()),
            (None, None) => circle.child(
                svg()
                    .path("material:roundedPerson")
                    .size(px(size * 0.6))
                    .text_color(rgb(shade)),
            ),
        })
        .child(
            div()
                .absolute()
                .inset_0()
                .rounded_full()
                .border(px(1.5))
                .border_color(rgba(if selected { 0xffffff59 } else { shade << 8 | 128 })),
        )
}

/// The sidebar's list, 156 px wide: 40 px rows with 4 px between them.
pub(super) fn stack(a: &Desktop, cx: &Context<Player>) -> Div {
    let list = div().w(px(156.)).flex().flex_col().gap(px(4.));
    if let Some(pin) = &a.switcher.pin {
        return list.child(pin_entry(pin, Place::Sidebar, a, cx));
    }
    let row = |id: (&'static str, usize), active: bool| {
        div()
            .id(id)
            .role(Role::Button)
            .reach(cx)
            .h(px(40.))
            .px(px(8.))
            .flex()
            .items_center()
            .gap(px(8.))
            .rounded(px(12.))
            .cursor_pointer()
            .text_size(px(LABEL))
            .line_height(px(15.12))
            .font_weight(if active {
                FontWeight::BOLD
            } else {
                FontWeight::MEDIUM
            })
            .text_color(rgb(if active { TEXT } else { MUTED }))
            .when(active, |row| row.bg(rgba(0xffffff1f)))
            .when(!active, |row| row.hover(|s| s.bg(rgba(0xffffff12))))
            .focus_visible(|s| s.border_2().border_color(rgb(TEXT)))
    };
    let slot = || {
        div()
            .flex_none()
            .size(px(30.))
            .flex()
            .items_center()
            .justify_center()
    };
    let current = a.data.as_ref().map(|d| d.profile);
    let mut list = list.children(a.switcher.profiles.iter().enumerate().map(|(i, profile)| {
        let active = Some(profile.profile_index) == current;
        let name = label(profile, cx);
        let choice = profile.clone();
        row(("switch-profile", i), active)
            .aria_label(name.clone())
            .on_click(cx.listener(move |v, _, _, cx| v.choose_profile(choice.clone(), cx)))
            .child(slot().child(avatar(profile, active, 26., a)))
            .child(div().flex_1().min_w_0().truncate().child(name))
            .when(profile.pin_enabled, |row| {
                row.child(
                    svg()
                        .path("material:lock")
                        .size(px(12.))
                        .flex_none()
                        .text_color(rgb(MUTED)),
                )
            })
    }));
    if a.switcher.profiles.len() < MOST {
        let name = crate::locale::tr(cx, "compose_profile_add_profile", "Add Profile");
        list = list.child(
            row(("switch-profile", MOST), false)
                .aria_label(name)
                .on_click(cx.listener(|v, _, _, cx| v.open_profiles(cx)))
                .child(
                    slot()
                        .rounded_full()
                        .bg(rgb(shell::colors(a).background_card.to_rgb_u32()))
                        .child(
                            svg()
                                .path("material:roundedAdd")
                                .size(px(16.))
                                .text_color(rgb(MUTED)),
                        ),
                )
                .child(div().flex_1().min_w_0().truncate().child(name)),
        );
    }
    list
}

/// The top bar's popup: the profiles in up to three columns, on the side of the tab with more room.
pub(super) fn popup(a: &Desktop, width: f32, height: f32, cx: &Context<Player>) -> Option<AnyElement> {
    let switcher = &a.switcher;
    if !switcher.shows(Place::TopBar) {
        return None;
    }
    let add = switcher.profiles.len() < MOST;
    let count = switcher.profiles.len() + usize::from(add);
    let available = (width.min(336.) - 32.).max(0.);
    let wanted = if count == 4 { 2 } else { count.min(3) };
    let columns = (((available - 24.) / 80.).floor().max(1.) as usize).min(wanted.max(1));
    let panel = if switcher.profiles.iter().any(|p| p.pin_enabled) {
        264_f32.min(available)
    } else {
        (24. + 80. * columns as f32).min(available)
    };
    let anchor = switcher.anchor.get();
    let (top, bottom, right) = (
        f32::from(anchor.top()),
        f32::from(anchor.bottom()),
        f32::from(anchor.right()),
    );
    let (above, below) = (top - 34., height - bottom - 34.);
    let opens_below = below >= above;
    let highest = (height * 0.65).min(420.).min(above.max(below)).max(0.);
    let left = (right - panel).max(16.).min((width - panel - 16.).max(16.));
    let content = if let Some(pin) = &switcher.pin {
        pin_entry(pin, Place::TopBar, a, cx)
    } else {
        grid(
            a,
            columns,
            (panel - 24. - 4. * (columns as f32 - 1.)) / columns as f32,
            add,
            cx,
        )
    };
    let card = div()
        .id("profile-switcher")
        .role(Role::Dialog)
        .aria_label(crate::locale::tr(
            cx,
            "compose_settings_root_switch_profile_title",
            "Switch Profile",
        ))
        .occlude()
        .absolute()
        .left(px(left))
        .map(|card| {
            if opens_below {
                card.top(px(bottom + 18.))
            } else {
                card.bottom(px(height - top + 18.))
            }
        })
        .w(px(panel))
        .max_h(px(highest))
        .overflow_y_scroll()
        .p(px(12.))
        .rounded(px(22.))
        .border(px(0.5))
        .border_color(rgba(0xffffff1f))
        // Nothing can blur what is behind it here, so the material is denser than the release's.
        .bg(rgba(0x1c1c1ef2))
        .shadow(vec![BoxShadow {
            color: rgba(0x00000066).into(),
            offset: point(px(0.), px(12.)),
            blur_radius: px(24.),
            spread_radius: px(0.),
            inset: false,
        }])
        .on_mouse_down_out(cx.listener(|v, _, _, cx| {
            if v.app().switcher.step_back() {
                cx.notify();
            }
        }))
        .child(content)
        .with_animation(
            ("profile-switcher", switcher.epoch),
            Animation::new(Duration::from_millis(180)).with_easing(motion::standard),
            |card, t| card.opacity(t),
        );
    Some(card.into_any_element())
}

fn grid(a: &Desktop, columns: usize, cell: f32, add: bool, cx: &Context<Player>) -> Div {
    let switcher = &a.switcher;
    let current = a.data.as_ref().map(|d| d.profile);
    let palette = shell::colors(a);
    let accent = palette.secondary.to_rgb_u32();
    let item = |i: usize, name: &str, bright: bool| -> Stateful<Div> {
        div()
            .id(("popup-profile", i))
            .role(Role::Button)
            .aria_label(name.to_owned())
            .reach(cx)
            .w(px(cell))
            .py(px(8.))
            .px(px(4.))
            .flex()
            .flex_col()
            .items_center()
            .rounded(px(12.))
            .cursor_pointer()
            .text_color(rgb(if bright { TEXT } else { MUTED }))
            .hover(|s| s.bg(rgba(0xffffff12)))
            .focus_visible(|s| s.border_2().border_color(rgb(TEXT)))
    };
    let caption = |name: String, active: bool| {
        div()
            .w_full()
            .text_center()
            .line_clamp(2)
            .lines(SMALL, 17.28)
            .down(6.)
            .font_weight(if active {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::MEDIUM
            })
            .child(name)
    };
    let bubbles = switcher.bubbles.clone();
    bubbles.borrow_mut().clear();
    let mut cells: Vec<AnyElement> = switcher
        .profiles
        .iter()
        .enumerate()
        .map(|(i, profile)| {
            let active = Some(profile.profile_index) == current;
            let held = !active && switcher.held == Some(profile.profile_index);
            let name = label(profile, cx);
            let (choice, index, bubbles) = (profile.clone(), profile.profile_index, bubbles.clone());
            item(i, &name, active || held)
                .relative()
                .when(held, |cell| cell.bg(rgba(accent << 8 | 36)))
                .on_click(cx.listener(move |v, _, _, cx| v.choose_profile(choice.clone(), cx)))
                .child(
                    div()
                        .relative()
                        .child(avatar(profile, active || held, 40., a))
                        .when(active || profile.pin_enabled, |picture| {
                            let (back, ink, icon) = if active {
                                (accent, palette.on_secondary.to_rgb_u32(), "material:roundedCheck")
                            } else {
                                (palette.background_card.to_rgb_u32(), MUTED, "material:lock")
                            };
                            picture.child(
                                div()
                                    .absolute()
                                    .right_0()
                                    .bottom_0()
                                    .size(px(16.))
                                    .rounded_full()
                                    .bg(rgb(back))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(svg().path(icon).size(px(11.)).text_color(rgb(ink))),
                            )
                        }),
                )
                .child(caption(name, active))
                .child(
                    canvas(
                        move |bounds, _, _| bubbles.borrow_mut().push((index, bounds)),
                        |_, (), _, _| {},
                    )
                    .absolute()
                    .inset_0(),
                )
                .into_any_element()
        })
        .collect();
    if add {
        let name = crate::locale::tr(cx, "compose_profile_add_profile", "Add Profile");
        cells.push(
            item(MOST, name, false)
                .on_click(cx.listener(|v, _, _, cx| v.open_profiles(cx)))
                .child(
                    div()
                        .size(px(40.))
                        .rounded_full()
                        .bg(rgb(palette.background_card.to_rgb_u32()))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            svg()
                                .path("material:roundedAdd")
                                .size(px(22.))
                                .text_color(rgb(MUTED)),
                        ),
                )
                .child(caption(name.to_owned(), false))
                .into_any_element(),
        );
    }
    let mut rows = div().flex().flex_col().gap(px(4.));
    let mut cells = cells.into_iter().peekable();
    while cells.peek().is_some() {
        rows = rows.child(div().flex().gap(px(4.)).children(cells.by_ref().take(columns)));
    }
    rows
}

fn pin_entry(pin: &Pin, place: Place, a: &Desktop, cx: &Context<Player>) -> Div {
    let narrow = place == Place::Sidebar;
    let palette = shell::colors(a);
    let card = palette.background_card.to_rgb_u32();
    let prompt = crate::locale_format::text(
        cx,
        "pin_enter_for",
        "Enter PIN for %1$s",
        &[crate::locale_format::Arg::Text(&label(&pin.profile, cx))],
    );
    let (key, gap, dot) = if narrow { (30., 6., 8.) } else { (48., 8., 14.) };
    let round = move |id: &'static str, size: f32, name: String| {
        div()
            .id(id)
            .role(Role::Button)
            .aria_label(name)
            .reach(cx)
            .flex_none()
            .size(px(size))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .bg(rgb(card))
            .hover(|s| s.bg(rgba(0xffffff24)))
            .focus_visible(|s| s.border_2().border_color(rgb(TEXT)))
    };
    let failed = pin.error.is_some();
    let dots = div()
        .flex()
        .gap(px(if narrow { 6. } else { 12. }))
        .children((0..4).map(|i| {
            let filled = i < pin.digits.len();
            div()
                .size(px(dot))
                .rounded_full()
                .when(filled, |d| d.bg(rgb(palette.secondary.to_rgb_u32())))
                .when(!filled, |d| {
                    d.border(px(if narrow { 1. } else { 2. }))
                        .border_color(if failed && !narrow {
                            rgb(DANGER)
                        } else {
                            rgba(0xffffff1f)
                        })
                })
        }));
    const KEYS: [[&str; 3]; 4] = [
        ["1", "2", "3"],
        ["4", "5", "6"],
        ["7", "8", "9"],
        ["", "0", "back"],
    ];
    let keypad = div().flex().flex_col().gap(px(gap)).children(KEYS.map(|line| {
        div()
            .flex()
            .justify_center()
            .gap(px(gap))
            .children(line.map(|name| {
                match name {
                    "" => div().size(px(key)).into_any_element(),
                    "back" => round(
                        "pin-back",
                        key,
                        crate::locale::tr(cx, "pin_backspace", "Backspace").to_owned(),
                    )
                    .on_click(cx.listener(|v, _, _, cx| v.erase_switch_digit(cx)))
                    .child(
                        svg()
                            .path("material:backspace")
                            .size(px(if narrow { 14. } else { 20. }))
                            .text_color(rgb(TEXT)),
                    )
                    .into_any_element(),
                    digit => round(digit, key, digit.to_owned())
                        .on_click(
                            cx.listener(move |v, _, _, cx| v.switch_digit(digit.as_bytes()[0] as char, cx)),
                        )
                        .text_size(px(if narrow { 15.12 } else { 19.44 }))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(TEXT))
                        .child(digit)
                        .into_any_element(),
                }
            }))
    }));
    let title = div()
        .min_w_0()
        .truncate()
        .text_color(rgb(MUTED))
        .text_size(px(if narrow { SMALL } else { LABEL }))
        .line_height(px(if narrow { 17.28 } else { 15.12 }))
        .font_weight(if narrow {
            FontWeight::MEDIUM
        } else {
            FontWeight::SEMIBOLD
        })
        .child(prompt);
    let entry = div().flex().flex_col().items_center();
    let entry = if narrow {
        entry.py(px(4.)).child(
            div()
                .w_full()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    round(
                        "pin-leave",
                        30.,
                        crate::locale::tr(cx, "action_back", "Back").to_owned(),
                    )
                    .on_click(cx.listener(|v, _, _, cx| {
                        v.app().switcher.step_back();
                        cx.notify();
                    }))
                    .child(
                        svg()
                            .path("material:arrowBack")
                            .size(px(16.))
                            .text_color(rgb(TEXT)),
                    ),
                )
                .child(title.flex_1()),
        )
    } else {
        entry.pt(px(18.)).child(title.max_w_full())
    };
    entry
        .child(dots.mt(px(if narrow { 10. } else { 14. })))
        .when_some(pin.error.clone(), |entry, error| {
            entry.child(
                div()
                    .mt(px(if narrow { 6. } else { 8. }))
                    .text_center()
                    .text_color(rgb(DANGER))
                    .lines(
                        if narrow { SMALL } else { 14.04 },
                        if narrow { 17.28 } else { 19.44 },
                    )
                    .child(error),
            )
        })
        .child(keypad.mt(px(if narrow { 8. } else { 14. })))
        .when(!narrow, |entry| {
            let name = crate::locale::tr(cx, "pin_cancel", "Cancel");
            entry.child(
                div()
                    .id("pin-cancel")
                    .role(Role::Button)
                    .aria_label(name)
                    .reach(cx)
                    .mt(px(12.))
                    .px(px(12.))
                    .py(px(8.))
                    .rounded_full()
                    .cursor_pointer()
                    .text_size(px(15.12))
                    .text_color(rgb(MUTED))
                    .hover(|s| s.text_color(rgb(TEXT)))
                    .on_click(cx.listener(|v, _, _, cx| {
                        v.app().switcher.step_back();
                        cx.notify();
                    }))
                    .child(name),
            )
        })
}

impl Player {
    /// The full profile page, to add or manage one.
    pub(super) fn open_profiles(&mut self, cx: &mut Context<Self>) {
        self.app().switcher.close();
        self.open_setting("Profiles", cx);
    }

    pub(super) fn choose_profile(&mut self, profile: NuvioProfile, cx: &mut Context<Self>) {
        let a = self.app();
        if a.loading {
            return;
        }
        if a.data.as_ref().map(|d| d.profile) == Some(profile.profile_index) {
            if a.switcher.shows(Place::TopBar) {
                a.notice = Some(crate::locale_format::text(
                    cx,
                    "profile_already_active",
                    "You're already on \"%1$s\"",
                    &[crate::locale_format::Arg::Text(&profile.name)],
                ));
            }
            a.switcher.close();
        } else if profile.pin_enabled {
            a.switcher.pin = Some(Pin {
                profile,
                digits: String::new(),
                error: None,
                checking: false,
            });
        } else {
            a.switcher.close();
            self.switch_profile(profile, String::new(), cx);
        }
        cx.notify();
    }

    /// Digits typed while the PIN step is shown. Returns whether it was shown.
    pub(super) fn switcher_key(&mut self, event: &gpui::KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let key = event.keystroke.key.as_str();
        let switcher = &mut self.app().switcher;
        if key == "escape" {
            let left = switcher.step_back();
            if left {
                cx.notify();
            }
            return left;
        }
        if switcher.pin.is_none() || event.keystroke.modifiers.modified() {
            return false;
        }
        match key.as_bytes() {
            [digit @ b'0'..=b'9'] if !event.is_held => self.switch_digit(*digit as char, cx),
            _ if matches!(key, "backspace" | "delete") => self.erase_switch_digit(cx),
            _ => return false,
        }
        true
    }

    fn erase_switch_digit(&mut self, cx: &mut Context<Self>) {
        if let Some(pin) = self.app().switcher.pin.as_mut().filter(|pin| !pin.checking) {
            pin.digits.pop();
            pin.error = None;
            cx.notify();
        }
    }

    fn switch_digit(&mut self, digit: char, cx: &mut Context<Self>) {
        let account = self.cloud();
        let switcher = &mut self.app().switcher;
        let Some(pin) = switcher
            .pin
            .as_mut()
            .filter(|pin| !pin.checking && pin.digits.len() < 4)
        else {
            return;
        };
        pin.error = None;
        pin.digits.push(digit);
        cx.notify();
        if pin.digits.len() < 4 {
            return;
        }
        let Some(account) = account else { return };
        pin.checking = true;
        let (profile, digits, epoch) = (pin.profile.clone(), pin.digits.clone(), switcher.epoch);
        let index = profile.profile_index;
        let entered = digits.clone();
        let check = rt().spawn(async move { account.verify_pin(index, &entered).await });
        cx.spawn(async move |this, cx| {
            let answer = check.await;
            let _ = this.update(cx, |v, cx| {
                let Some(a) = v.desktop.as_mut().filter(|a| a.switcher.epoch == epoch) else {
                    return;
                };
                let Some(pin) = a
                    .switcher
                    .pin
                    .as_mut()
                    .filter(|pin| pin.profile.profile_index == index)
                else {
                    return;
                };
                pin.checking = false;
                pin.digits.clear();
                let wait = match answer {
                    Ok(Ok(result)) if result.unlocked => {
                        a.switcher.close();
                        return v.switch_profile(profile, digits, cx);
                    }
                    Ok(Ok(result)) => result.retry_after_seconds,
                    _ => 0,
                };
                pin.error = Some(if wait > 0 {
                    crate::locale_format::text(
                        cx,
                        "pin_locked_try_again",
                        "Locked. Try again in %1$ds",
                        &[crate::locale_format::Arg::Number(wait)],
                    )
                } else {
                    crate::locale::tr(cx, "pin_incorrect", "Incorrect PIN").to_owned()
                });
                cx.notify();
            });
        })
        .detach();
    }

    /// `requestProfileSwitch`: straight into the other profile. This one stays until it has opened.
    fn switch_profile(&mut self, profile: NuvioProfile, pin: String, cx: &mut Context<Self>) {
        let a = self.app();
        let Some(host) = a.host.clone() else { return };
        let index = profile.profile_index;
        self.job(
            async move { host.select(index, &pin).await },
            cx,
            move |v, data, cx| {
                v.reset_party();
                let a = v.app();
                a.artwork.clear(cx);
                let mut clean = Desktop::new();
                clean.host = a.host.take();
                clean.finishing = a.finishing.clone();
                clean.looks = std::mem::take(&mut a.looks);
                clean.auto_profile = false;
                clean.switcher.profiles = std::mem::take(&mut a.switcher.profiles);
                clean.input_focus = a.input_focus.take();
                clean.input_handles = a.input_handles.take();
                clean.appearance = data.appearance;
                clean.data = Some(data);
                clean.profile_name = profile.name.clone();
                clean.topbar_profile = Some(profile);
                clean.loading = false;
                v.desktop = Some(clean);
                v.profile_ready(cx);
            },
        );
    }
}

#[cfg(test)]
mod visibility_tests {
    use super::*;

    #[test]
    fn visibility_keeps_current_draft_and_retires_hidden_switcher() {
        for (opened, next) in [
            (Place::Sidebar, Some(Place::TopBar)),
            (Place::TopBar, Some(Place::Sidebar)),
            (Place::Sidebar, None),
            (Place::TopBar, None),
        ] {
            let profile = NuvioProfile {
                profile_index: 2,
                pin_enabled: true,
                ..Default::default()
            };
            let mut s = Switcher::default();
            s.profiles = vec![
                NuvioProfile {
                    profile_index: 1,
                    ..Default::default()
                },
                profile.clone(),
            ];
            s.open(opened);
            let epoch = s.epoch;
            s.pin = Some(Pin {
                profile,
                digits: "12".into(),
                error: Some("fixture".into()),
                checking: true,
            });
            s.held = Some(2);

            s.keep_visible(Some(opened));
            assert!(s.shows(opened));
            let draft = s.pin.as_ref().unwrap();
            assert_eq!(draft.profile.profile_index, 2);
            assert_eq!(draft.digits, "12");
            assert_eq!(draft.error.as_deref(), Some("fixture"));
            assert!(draft.checking);
            assert_eq!(s.held, Some(2));
            assert_eq!(s.epoch, epoch);

            s.keep_visible(next);
            assert!(!s.shows(Place::Sidebar) && !s.shows(Place::TopBar));
            assert!(s.pin.is_none() && s.held.is_none());
            assert_eq!(
                s.profiles
                    .iter()
                    .map(|p| p.profile_index)
                    .collect::<Vec<_>>(),
                vec![1, 2]
            );
            assert!(!s.step_back());
            // Reopening never resurrects the draft or admits an old verification epoch.
            if let Some(place) = next {
                s.open(place);
                assert!(s.shows(place));
                assert_ne!(s.epoch, epoch);
                assert!(s.pin.is_none() && s.held.is_none());
            }
        }
    }
}
