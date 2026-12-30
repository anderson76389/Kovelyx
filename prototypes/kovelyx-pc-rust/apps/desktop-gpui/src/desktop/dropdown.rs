//! A chip that shows a choice and opens its options under it (`NuvioDropdownChip`).
use super::{spatial, *};
use gpui::{
    Div, FocusHandle, FontWeight, KeyDownEvent, Role, ScrollHandle, SharedString, Stateful, Window, anchored,
    canvas, deferred, div, prelude::*, px, rgb, svg,
};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

const TEXT: u32 = 0xf5f7f8;

/// Does what the option at this place stands for.
type Pick = Rc<dyn Fn(&mut Player, usize, &mut Context<Player>)>;

pub(super) struct Dropdown {
    pub(super) id: &'static str,
    /// What is chosen here, for who does not see the chip.
    pub(super) name: &'static str,
    /// What is chosen now.
    pub(super) label: String,
    pub(super) options: Vec<(String, bool)>,
    pub(super) enabled: bool,
    /// Takes the width of its place instead of its own.
    pub(super) fill: bool,
}

#[derive(Default)]
pub(super) struct Menu(Option<Open>, Cell<f32>);
struct Open {
    id: &'static str,
    options: Vec<(String, bool)>,
    pick: Pick,
    cursor: usize,
    keyboard: bool,
    focus: FocusHandle,
    previous: Rc<RefCell<Option<FocusHandle>>>,
    grab_focus: Rc<Cell<bool>>,
    live: Rc<Cell<bool>>,
    scroll: ScrollHandle,
}
impl Drop for Open {
    fn drop(&mut self) {
        self.live.set(false);
    }
}
impl Menu {
    pub(super) fn open(&self) -> bool {
        self.0.is_some()
    }
    pub(super) fn close(&mut self) {
        self.0 = None;
    }
    /// How tall the window is. A menu is as tall as its options, up to that.
    pub(super) fn fits(&self, height: f32) {
        self.1.set(height);
    }
}

impl Player {
    pub(super) fn dismiss_dropdown(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(open) = self.app().dropdown.0.take() else {
            return false;
        };
        let previous = open.previous.borrow_mut().take();
        previous.unwrap_or_else(|| self.focus.clone()).focus(window, cx);
        cx.notify();
        true
    }

    fn open_dropdown(
        &mut self,
        id: &'static str,
        options: &[(String, bool)],
        pick: &Pick,
        cx: &mut Context<Self>,
    ) {
        if options.is_empty() {
            return;
        }
        let a = self.app();
        a.preview.clear();
        let cursor = options.iter().position(|(_, chosen)| *chosen).unwrap_or(0);
        let scroll = ScrollHandle::new();
        if cursor > 4 {
            scroll.scroll_to_item(cursor);
        }
        a.dropdown.0 = Some(Open {
            id,
            options: options.to_vec(),
            pick: pick.clone(),
            cursor,
            keyboard: false,
            focus: cx.focus_handle().tab_stop(true),
            previous: Default::default(),
            grab_focus: Rc::new(Cell::new(true)),
            live: Rc::new(Cell::new(true)),
            scroll,
        });
        cx.notify();
    }

    fn choose_option(&mut self, option: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = &self.app().dropdown.0 else {
            return;
        };
        let chosen = open.options.get(option).is_none_or(|(_, chosen)| *chosen);
        let pick = open.pick.clone();
        self.dismiss_dropdown(window, cx);
        if !chosen {
            pick(self, option, cx);
        }
    }

    fn dropdown_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (key, mods) = (event.keystroke.key.as_str(), event.keystroke.modifiers);
        if mods.alt || mods.control || mods.platform {
            return;
        }
        if key == "escape" {
            if self.dismiss_dropdown(window, cx) {
                cx.stop_propagation()
            }
            return;
        }
        let Some(open) = self.app().dropdown.0.as_mut() else {
            return;
        };
        let last = open.options.len() - 1;
        match key {
            "up" => open.cursor = open.cursor.saturating_sub(1),
            "down" => open.cursor = (open.cursor + 1).min(last),
            "home" => open.cursor = 0,
            "end" => open.cursor = last,
            "tab" if mods.shift => open.cursor = open.cursor.checked_sub(1).unwrap_or(last),
            "tab" => open.cursor = (open.cursor + 1) % open.options.len(),
            "enter" | "space" if !event.is_held => {
                let option = open.cursor;
                self.choose_option(option, window, cx);
                cx.stop_propagation();
                return;
            }
            "enter" | "space" => return cx.stop_propagation(),
            _ => return,
        }
        open.keyboard = true;
        open.scroll.scroll_to_item(open.cursor);
        cx.stop_propagation();
        cx.notify();
    }
}

fn panel(open: &Open, a: &Desktop, cx: &Context<Player>) -> Stateful<Div> {
    let (focus, previous) = (open.focus.clone(), open.previous.clone());
    let (grab, live) = (open.grab_focus.clone(), open.live.clone());
    let longest = open.options.iter().map(|(label, _)| label.chars().count());
    let width = longest.max().unwrap_or(1) as f32 * 8. + 48.;
    let take_focus = canvas(
        |_, _, _| (),
        move |_, (), window, cx| {
            if grab.replace(false) {
                *previous.borrow_mut() = window.focused(cx);
                let (focus, live) = (focus.clone(), live.clone());
                window.defer(cx, move |window, cx| {
                    if live.get() {
                        focus.focus(window, cx)
                    }
                });
            }
        },
    );
    let palette = shell::colors(a);
    let mut surface = div()
        .flex()
        .flex_col()
        .id("dropdown")
        .role(Role::Menu)
        .track_focus(&open.focus)
        .w(px(width.clamp(180., 360.)))
        .max_h(px((a.dropdown.1.get() - 16.).max(120.)))
        .py(px(8.))
        .rounded(px(12.))
        .bg(rgb(palette.background_card.to_rgb_u32()))
        .shadow_md()
        .occlude()
        .overflow_y_scroll()
        .restrict_scroll_to_axis()
        .track_scroll(&open.scroll)
        .on_mouse_down_out(cx.listener(|v, _, window, cx| {
            if v.dismiss_dropdown(window, cx) {
                cx.stop_propagation()
            }
        }))
        .on_key_down(cx.listener(Player::dropdown_key))
        .child(take_focus.absolute().inset_0());
    for (n, (label, chosen)) in open.options.iter().enumerate() {
        let check = svg()
            .path("icon-check")
            .size(px(20.))
            .flex_none()
            .text_color(rgb(palette.secondary.to_rgb_u32()));
        surface = surface.child(
            div()
                .id(("dropdown-option", n))
                .role(Role::MenuItem)
                .aria_label(label.clone())
                .aria_selected(*chosen)
                .w_full()
                .h(px(48.))
                .flex_none()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .px(px(12.))
                .cursor_pointer()
                .when(open.keyboard && open.cursor == n, |row| row.bg(rgb(0x414141)))
                .hover(|row| row.bg(rgb(0x373737)))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(15.12))
                        .line_height(px(19.44))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(TEXT))
                        .child(label.clone()),
                )
                .when(*chosen, |row| row.child(check))
                .on_click(cx.listener(move |v, _, window, cx| v.choose_option(n, window, cx))),
        );
    }
    surface
}

pub(super) fn chip(
    dropdown: Dropdown,
    a: &Desktop,
    cx: &Context<Player>,
    pick: impl Fn(&mut Player, usize, &mut Context<Player>) + 'static,
) -> Div {
    let Dropdown {
        id,
        name,
        label,
        options,
        enabled,
        fill,
    } = dropdown;
    let open = a.dropdown.0.as_ref().filter(|open| open.id == id);
    let ground = shell::colors(a).background_elevated.to_rgb_u32();
    let mut button = div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(6.))
        .h(px(35.44))
        .px(px(12.))
        .rounded(px(12.))
        .bg(rgb(ground))
        .text_color(rgb(if enabled { TEXT } else { 0x484c50 }))
        .when(fill, |chip| chip.w_full())
        .child(
            div()
                .when(fill, |label| label.flex_1().min_w_0())
                .whitespace_nowrap()
                .truncate()
                .text_size(px(15.12))
                .line_height(px(19.44))
                .font_weight(FontWeight::SEMIBOLD)
                .child(label.clone()),
        )
        .child(
            svg()
                .path("dropdown-chevron")
                .size(px(18.))
                .flex_none()
                .text_color(rgb(if enabled { 0x969ca3 } else { 0x252a2a })),
        );
    if enabled {
        let pick: Pick = Rc::new(pick);
        let options: Rc<[(String, bool)]> = options.into();
        let show =
            Rc::new(move |v: &mut Player, cx: &mut Context<Player>| v.open_dropdown(id, &options, &pick, cx));
        let (clicked, typed, steered) = (show.clone(), show.clone(), show);
        button = button
            .role(Role::Button)
            .aria_label(SharedString::from(format!("{name}: {label}")))
            .aria_expanded(open.is_some())
            .cursor_pointer()
            .hover(|chip| chip.bg(rgb(0x272727)))
            .on_click(cx.listener(move |v, _, window, cx| {
                if v.app().dropdown.0.as_ref().is_some_and(|open| open.id == id) {
                    v.dismiss_dropdown(window, cx);
                } else {
                    clicked(v, cx);
                }
            }))
            .on_key_down(cx.listener(move |v, event: &KeyDownEvent, _, cx| {
                let key = event.keystroke.key.as_str();
                if key == "space" && !event.is_held && !event.keystroke.modifiers.modified() {
                    cx.stop_propagation();
                    typed(v, cx)
                }
            }));
        button = spatial::target(button, id.into(), a, cx, move |v, cx| steered(v, cx));
    }
    let menu = open.map(|open| {
        let menu = anchored()
            .snap_to_window_with_margin(crate::title_bar::menu_margin())
            .child(panel(open, a, cx));
        deferred(div().absolute().top(px(35.44)).left_0().child(menu))
    });
    div()
        .relative()
        .when(!fill, |chip| chip.flex_none())
        .when(fill, |chip| chip.flex_1().min_w_0())
        .child(button)
        .children(menu)
}
