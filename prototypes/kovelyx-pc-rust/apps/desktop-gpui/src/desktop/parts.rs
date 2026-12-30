//! What the pages with cards and fields are made of (`NuvioSurfaceCard`, `NuvioInputField`…).
use crate::desktop::{view::input, *};
use gpui::{
    Div, ElementId, FontWeight, Role, SharedString, Stateful, Toggled, div, prelude::*, px, rgb, rgba, svg,
};

pub(super) const ERROR: u32 = 0xff6b6b;
/// `surfaceVariant` at 40 %, over the page's cards.
const OPTION: u32 = 0xffffff0a;

/// The text of a key that is known to be there.
pub(super) fn say(cx: &gpui::App, key: &str) -> &'static str {
    crate::locale::tr(cx, key, "")
}
pub(super) fn words(size: f32, line: f32) -> Div {
    div().lines(size * 1.08, line * 1.08)
}
fn ink(text: Div) -> Div {
    text.text_color(rgb(dialog::TEXT))
}
fn faint(text: Div) -> Div {
    text.text_color(rgb(dialog::MUTED))
}
pub(super) fn icon(path: &'static str, size: f32, color: u32) -> gpui::Svg {
    svg().path(path).flex_none().size(px(size)).text_color(rgb(color))
}
pub(super) fn accent(a: &Desktop) -> u32 {
    shell::colors(a).secondary.to_rgb_u32()
}

/// bodyLarge and bodyMedium, as the cards use them.
pub(super) fn title(text: impl Into<SharedString>) -> Div {
    ink(words(15., 22.))
        .font_weight(FontWeight::MEDIUM)
        .child(text.into())
}
pub(super) fn note(text: impl Into<SharedString>) -> Div {
    faint(words(14., 20.)).child(text.into())
}
pub(super) fn large_note(text: impl Into<SharedString>) -> Div {
    faint(words(15., 22.)).child(text.into())
}
/// `NuvioSectionLabel`.
pub(super) fn section(text: impl Into<SharedString>) -> Div {
    faint(words(12., 15.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(text.into())
}

/// `NuvioSurfaceCard`.
pub(super) fn card(a: &Desktop) -> Div {
    div()
        .flex()
        .flex_col()
        .p(px(16.))
        .gap(px(12.))
        .rounded(px(24.))
        .bg(rgb(shell::colors(a).background_elevated.to_rgb_u32()))
}
/// `PickerPanel`.
pub(super) fn panel(name: impl Into<SharedString>, about: Option<String>, a: &Desktop) -> Div {
    let name = ink(words(16., 24.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(name.into());
    let about = about.filter(|about| !about.trim().is_empty()).map(note);
    let head = div().flex().flex_col().gap(px(3.)).child(name).children(about);
    card(a).px(px(20.)).child(head)
}

/// Whatever can be pressed. Its look is up to the caller.
pub(super) fn press(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    cx: &Context<Player>,
    run: impl Fn(&mut Player, &mut Context<Player>) + Clone + 'static,
) -> Stateful<Div> {
    let typed = run.clone();
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .reach(cx)
        .cursor_pointer()
        // The ring has its place from the start: nothing moves when the button is reached.
        .border_2()
        .border_color(gpui::transparent_black())
        .focus_visible(|button| button.border_color(rgb(dialog::TEXT)))
        .on_click(cx.listener(move |v, _, _, cx| run(v, cx)))
        .on_key_down(cx.listener(move |v, event: &gpui::KeyDownEvent, _, cx| {
            if settings::activate_key(event) {
                cx.stop_propagation();
                typed(v, cx);
            }
        }))
}

/// `NuvioPrimaryButton`.
pub(super) fn primary(
    id: &'static str,
    label: &'static str,
    enabled: bool,
    a: &Desktop,
    cx: &Context<Player>,
    run: impl Fn(&mut Player, &mut Context<Player>) + Clone + 'static,
) -> Stateful<Div> {
    let palette = shell::colors(a);
    let run = move |v: &mut Player, cx: &mut Context<Player>| {
        if enabled {
            run(v, cx)
        }
    };
    press(id, label, cx, run)
        .w_full()
        .h(px(52.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(16.))
        .bg(rgb(palette.secondary.to_rgb_u32()))
        .text_color(rgb(palette.on_secondary.to_rgb_u32()))
        .text_size(px(17.28))
        .line_height(px(21.6))
        .font_weight(FontWeight::SEMIBOLD)
        .when(!enabled, |button| button.opacity(0.38))
        .child(label)
}

/// A `TextButton` with an icon before its label.
pub(super) fn text_button(
    id: impl Into<ElementId>,
    label: &'static str,
    path: Option<&'static str>,
    a: &Desktop,
    cx: &Context<Player>,
    run: impl Fn(&mut Player, &mut Context<Player>) + Clone + 'static,
) -> Stateful<Div> {
    let color = accent(a);
    press(id, label, cx, run)
        .flex_none()
        .h(px(36.))
        .px(px(8.))
        .flex()
        .items_center()
        .gap(px(4.))
        .rounded(px(18.))
        .hover(|button| button.bg(rgba(0xf5f7f814)))
        .text_color(rgb(color))
        .text_size(px(15.12))
        .line_height(px(19.44))
        .font_weight(FontWeight::SEMIBOLD)
        .children(path.map(|path| icon(path, 18., color)))
        .child(label)
}

pub(super) fn small_icon(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    path: &'static str,
    color: u32,
    cx: &Context<Player>,
    run: impl Fn(&mut Player, &mut Context<Player>) + Clone + 'static,
) -> Stateful<Div> {
    press(id, label, cx, run)
        .flex_none()
        .size(px(36.))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .hover(|button| button.bg(rgba(0xf5f7f814)))
        .child(icon(path, 20., color))
}

/// A `FilterChip`. The chosen one is filled, and `checked` ones carry a check then.
pub(super) fn chip(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    chosen: bool,
    checked: bool,
    a: &Desktop,
    cx: &Context<Player>,
    run: impl Fn(&mut Player, &mut Context<Player>) + Clone + 'static,
) -> Stateful<Div> {
    let palette = shell::colors(a);
    let label: SharedString = label.into();
    let on = palette.on_secondary.to_rgb_u32();
    press(id, label.clone(), cx, run)
        .aria_selected(chosen)
        .flex_none()
        .h(px(34.))
        .px(px(13.))
        .flex()
        .items_center()
        .gap(px(4.))
        .rounded_full()
        .border_1()
        .text_size(px(14.04))
        .line_height(px(17.28))
        .map(|chip| {
            if chosen {
                chip.bg(rgb(accent(a)))
                    .border_color(rgb(accent(a)))
                    .text_color(rgb(on))
                    .font_weight(FontWeight::SEMIBOLD)
            } else {
                chip.border_color(rgba(0xffffff29))
                    .text_color(rgb(dialog::TEXT))
                    .font_weight(FontWeight::MEDIUM)
            }
        })
        .children((chosen && checked).then(|| icon("material:check", 18., on)))
        .child(label)
}
pub(super) fn chips() -> Div {
    div().flex().flex_wrap().gap(px(8.))
}

/// `NuvioInputField`.
pub(super) fn field(
    field: Field,
    id: &'static str,
    placeholder: &str,
    a: &Desktop,
    cx: &Context<Player>,
) -> Stateful<Div> {
    let palette = shell::colors(a);
    let typing = a.fields.focus == Some(field);
    input(field, id, placeholder, a, cx)
        .w_full()
        .max_w_full()
        .flex_none()
        .h(px(56.))
        .py(px(if typing { 14. } else { 15. }))
        .px(px(if typing { 14. } else { 15. }))
        .rounded(px(12.))
        .bg(rgb(palette.background_card.to_rgb_u32()))
        .border_1()
        .border_color(rgb(0x252a2a))
        .when(typing, |input| {
            input
                .border_2()
                .border_color(rgb(palette.focus_ring.to_rgb_u32()))
        })
}
/// `TmdbLabeledField`.
pub(super) fn labelled(name: &'static str, field: Stateful<Div>, about: &'static str) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(ink(words(14., 20.)).font_weight(FontWeight::MEDIUM).child(name))
        .child(field)
        .children((!about.is_empty()).then(|| faint(words(12., 16.)).child(about)))
}

/// `SettingsSwitchRow` without padding.
pub(super) fn switch(
    id: &'static str,
    name: &'static str,
    about: &'static str,
    on: bool,
    a: &Desktop,
    cx: &Context<Player>,
    run: impl Fn(&mut Player, &mut Context<Player>) + Clone + 'static,
) -> Stateful<Div> {
    let palette = shell::colors(a);
    let knob = div()
        .rounded_full()
        .size(px(if on { 24. } else { 16. }))
        .bg(rgb(if on {
            palette.on_secondary.to_rgb_u32()
        } else {
            dialog::MUTED
        }));
    let track = div()
        .flex_none()
        .w(px(52.))
        .h(px(32.))
        .px(px(if on { 4. } else { 8. }))
        .flex()
        .items_center()
        .when(on, |track| track.justify_end())
        .rounded_full()
        .bg(rgb(if on { accent(a) } else { 0x242829 }))
        .child(knob);
    press(id, name, cx, run)
        .role(Role::Switch)
        .aria_toggled(if on { Toggled::True } else { Toggled::False })
        // The ring is outside the column, as an outline is.
        .mx(px(-2.))
        .flex()
        .items_center()
        .gap(px(12.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(title(name))
                .child(note(about)),
        )
        .child(track)
}

/// `PickerOptionRow`.
pub(super) fn option(
    id: impl Into<ElementId>,
    name: String,
    about: Option<String>,
    chosen: bool,
    a: &Desktop,
    cx: &Context<Player>,
    run: impl Fn(&mut Player, &mut Context<Player>) + Clone + 'static,
) -> Stateful<Div> {
    let color = accent(a);
    let about = about.filter(|about| !about.trim().is_empty());
    press(id, name.clone(), cx, run)
        .aria_selected(chosen)
        .w_full()
        .flex()
        .items_center()
        .gap(px(12.))
        .px(px(12.))
        .py(px(10.))
        .rounded(px(12.))
        .bg(rgba(if chosen { color << 8 | 0x24 } else { OPTION }))
        .when(!chosen, |row| row.hover(|row| row.bg(rgba(0xf5f7f814))))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(title(name).truncate())
                .children(about.map(|about| note(about).truncate())),
        )
        .children(chosen.then(|| icon("material:check", 20., color)))
}

/// Dragging a card to another place in its list.
#[derive(Clone)]
pub(super) struct Dragged {
    list: &'static str,
    from: usize,
    name: SharedString,
}
struct Preview(SharedString);
impl gpui::Render for Preview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        title(self.0.clone())
            .px(px(16.))
            .around(10.)
            .rounded(px(12.))
            .bg(rgb(0x2b2b2b))
            .shadow_lg()
    }
}
pub(super) fn drag_handle(
    list: &'static str,
    from: usize,
    name: String,
    cx: &Context<Player>,
) -> Stateful<Div> {
    let dragged = Dragged {
        list,
        from,
        name: name.into(),
    };
    div()
        .id((list, from))
        .aria_label(say(cx, "action_reorder"))
        .cursor_grab()
        .flex_none()
        .size(px(36.))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .hover(|handle| handle.bg(rgba(0xf5f7f814)))
        .child(icon("material:dragHandle", 20., dialog::MUTED))
        .on_drag(dragged, |dragged, _, _, cx| {
            let name = dragged.name.clone();
            cx.new(|_| Preview(name))
        })
}
/// Lets a card of the list be dropped on this one, which is at `to`.
pub(super) fn drop_target(
    card: Div,
    list: &'static str,
    to: usize,
    a: &Desktop,
    cx: &Context<Player>,
    run: impl Fn(&mut Player, usize, usize, &mut Context<Player>) + 'static,
) -> Div {
    let color = accent(a);
    let other = move |dragged: &Dragged| dragged.list == list && dragged.from != to;
    card.drag_over::<Dragged>(move |style, dragged, _, _| {
        if other(dragged) {
            style.border_2().border_color(rgb(color))
        } else {
            style
        }
    })
    .on_drop(cx.listener(move |v, dragged: &Dragged, _, cx| {
        if other(dragged) {
            run(v, dragged.from, to, cx);
        }
    }))
}
