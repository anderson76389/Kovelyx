//! What the Usenet pages and sheets are built of (`UsenetChip`, `UsenetSwitchLine`, `StatRow`…).
use super::super::controls::{Act, outlined, words};
use super::super::*;
use gpui::{AnyElement, Rgba, rgba, svg};
use std::rc::Rc;

/// The field at a place of the form that is open.
pub(super) fn written(place: usize, label: &str, a: &Desktop, cx: &Context<Player>) -> Div {
    outlined(Field::Form(place as u8), pieces::SLOTS[place], label, "", a, cx)
}
/// Puts a text in a field. The caret goes to its end when somebody writes there.
pub(super) fn put(a: &mut Desktop, field: Field, text: String) {
    if a.fields.get(field) != text {
        *a.fields.get_mut(field) = text;
        if a.fields.focus == Some(field) {
            a.fields.focus_on(field);
        }
    }
}

/// `UsenetChip`: a Material `FilterChip`, in the accent colour once it is chosen.
pub(super) fn chip(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    chosen: bool,
    a: &Desktop,
    cx: &Context<Player>,
    run: impl Fn(&mut Player, &mut Context<Player>) + 'static,
) -> AnyElement {
    let label = label.into();
    let colors = shell::colors(a);
    let (edge, fill, ink) = if chosen {
        let accent = rgb(colors.secondary.to_rgb_u32());
        (accent, accent, rgb(colors.on_secondary.to_rgb_u32()))
    } else {
        (rgb(0x3a4040), rgba(0), rgb(dialog::TEXT_SECONDARY))
    };
    let chip = words(14., 18.)
        .boxed()
        .id(ElementId::Name(id.into()))
        .role(Role::Button)
        .aria_label(label.clone())
        .aria_toggled(if chosen {
            gpui::Toggled::True
        } else {
            gpui::Toggled::False
        })
        .flex_none()
        .h(px(32.))
        .px(px(15.))
        .flex()
        .items_center()
        .rounded(px(8.))
        .border_1()
        .border_color(edge)
        .bg(fill)
        .text_color(ink)
        .font_weight(FontWeight::MEDIUM)
        .reach(cx)
        .cursor_pointer()
        .when(!chosen, |s| s.hover(|s| s.bg(rgba(dialog::TEXT << 8 | 20))))
        .focus_visible(|s| s.border_color(rgb(dialog::TEXT)))
        .on_click(cx.listener(move |v, _, _, cx| run(v, cx)));
    #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
    let chip = chip.relative().child(pieces::marked(label.clone()));
    chip.child(label).into_any_element()
}
pub(super) fn chips(all: impl IntoIterator<Item = AnyElement>, down: f32) -> Div {
    div()
        .flex()
        .flex_wrap()
        .gap_x(px(8.))
        .gap_y(px(down))
        .children(all)
}

/// `UsenetSwitchLine`.
pub(super) fn switch_line(
    id: &'static str,
    title: &'static str,
    on: bool,
    a: &Desktop,
    cx: &Context<Player>,
    run: impl Fn(bool, &mut Player, &mut Context<Player>) + 'static,
) -> AnyElement {
    pieces::switch_beside(words(16., 24.), id, title, on, a, cx, run)
        .flex_none()
        .into_any_element()
}
/// A title in the regular weight, over chips.
pub(super) fn heading(text: &'static str) -> Div {
    words(16., 24.).child(text)
}
/// A small line that says something.
pub(super) fn small(text: impl Into<SharedString>, ink: u32) -> Div {
    words(12., 16.).text_color(rgb(ink)).child(text.into())
}

/// Material's `TextButton`.
pub(super) fn text_button(
    id: impl Into<SharedString>,
    label: &'static str,
    ink: Rgba,
    enabled: bool,
    cx: &Context<Player>,
    run: impl Fn(&mut Player, &mut Context<Player>) + 'static,
) -> Stateful<Div> {
    let button = words(14., 20.)
        .boxed()
        .id(ElementId::Name(id.into()))
        .role(Role::Button)
        .aria_label(label)
        .flex_none()
        .h(px(40.))
        .px(px(10.))
        .flex()
        .items_center()
        .gap(px(6.))
        .rounded(px(20.))
        .border_2()
        .border_color(rgba(0))
        .text_color(ink)
        .font_weight(FontWeight::MEDIUM)
        .child(label);
    #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
    let button = button.relative().child(pieces::marked(label.into()));
    if !enabled {
        return button.opacity(0.38);
    }
    button
        .reach(cx)
        .cursor_pointer()
        .hover(move |s| s.bg(Rgba { a: 0.08, ..ink }))
        .focus_visible(|s| s.border_color(rgb(dialog::TEXT)))
        .on_click(cx.listener(move |v, _, _, cx| run(v, cx)))
}
/// `AddButton`: the same with a plus before it.
pub(super) fn add_button(
    id: &'static str,
    label: &'static str,
    a: &Desktop,
    cx: &Context<Player>,
    run: impl Fn(&mut Player, &mut Context<Player>) + 'static,
) -> Stateful<Div> {
    let ink = rgb(shell::colors(a).secondary.to_rgb_u32());
    let plus = svg().path("material:roundedAdd").size(px(18.)).text_color(ink);
    words(14., 20.)
        .boxed()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .flex_none()
        .h(px(40.))
        .px(px(10.))
        .flex()
        .items_center()
        .gap(px(6.))
        .rounded(px(20.))
        .border_2()
        .border_color(rgba(0))
        .text_color(ink)
        .font_weight(FontWeight::MEDIUM)
        .reach(cx)
        .cursor_pointer()
        .hover(move |s| s.bg(Rgba { a: 0.08, ..ink }))
        .focus_visible(|s| s.border_color(rgb(dialog::TEXT)))
        .on_click(cx.listener(move |v, _, _, cx| run(v, cx)))
        .child(plus)
        .child(label)
}

/// How a button as wide as its place looks.
pub(super) enum Look {
    /// `OutlinedButton`.
    Outlined,
    /// Outlined, with something that turns before its text.
    Busy,
    Danger,
}
pub(super) fn wide_button(
    id: &'static str,
    label: &'static str,
    look: Look,
    enabled: bool,
    a: &Desktop,
    cx: &Context<Player>,
    run: impl Fn(&mut Player, &mut Context<Player>) + 'static,
) -> Stateful<Div> {
    let accent = rgb(shell::colors(a).secondary.to_rgb_u32());
    let (edge, fill, ink) = match look {
        Look::Danger => (rgba(0), rgb(dialog::DANGER), rgb(0xffffff)),
        _ if enabled => (rgb(0x3a4040), rgba(0), accent),
        _ => (rgb(0x3a4040), rgba(0), rgba(dialog::TEXT << 8 | 97)),
    };
    let turning = matches!(look, Look::Busy).then(|| toast::indicator(id, 20., Duration::ZERO, a));
    words(14., 20.)
        .boxed()
        .id(ElementId::Name(format!("{id}-button").into()))
        .role(Role::Button)
        .aria_label(label)
        .flex_none()
        .h(px(40.))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .rounded(px(16.))
        .border_1()
        .border_color(edge)
        .bg(fill)
        .text_color(ink)
        .font_weight(FontWeight::MEDIUM)
        .when(enabled, |s| {
            s.reach(cx)
                .cursor_pointer()
                .hover(move |s| s.opacity(0.9))
                .focus_visible(|s| s.border_color(rgb(dialog::TEXT)))
                .on_click(cx.listener(move |v, _, _, cx| run(v, cx)))
        })
        .children(turning)
        .child(label)
}
/// An `IconButton` that can be off.
pub(super) fn icon_button(
    id: String,
    label: &'static str,
    icon: &'static str,
    run: Option<Act>,
    cx: &Context<Player>,
) -> Stateful<Div> {
    let ink = rgb(dialog::TEXT);
    #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
    let mark = id.clone();
    let button = match run {
        Some(run) => controls::icon_button(id.into(), label, icon, ink, cx, move |v, cx| run(v, cx)),
        None => div()
            .id(ElementId::Name(id.into()))
            .role(Role::Button)
            .aria_label(label)
            .flex_none()
            .size(px(48.))
            .flex()
            .items_center()
            .justify_center()
            .opacity(0.38)
            .child(svg().path(icon).size(px(24.)).text_color(ink)),
    };
    #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
    let button = button.relative().child(pieces::marked(mark.into()));
    button
}
/// The action of an [`icon_button`], where it can be done.
pub(super) fn act(enabled: bool, run: impl Fn(&mut Player, &mut Context<Player>) + 'static) -> Option<Act> {
    enabled.then(|| Rc::new(run) as Act)
}

/// `StatsColumn`: the inside of a card of lines.
pub(super) fn column() -> Div {
    div().px(px(20.)).py(px(14.)).flex().flex_col().gap(px(10.))
}
/// `StatRow`: something and its value.
pub(super) fn stat(label: &'static str, value: String, ink: u32) -> Div {
    words(14., 20.)
        .flex()
        .items_center()
        .gap(px(16.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_color(rgb(dialog::MUTED))
                .child(label),
        )
        .child(
            div()
                .min_w_0()
                .text_color(rgb(ink))
                .text_align(gpui::TextAlign::Right)
                .font_weight(FontWeight::MEDIUM)
                .child(value),
        )
}
