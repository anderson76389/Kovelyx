//! Smaller parts that some of the Settings pages share: chips, lone switches, the button beside a
//! label and rows that can be dragged.
use super::controls::{Act, group, label, switch, words};
use super::*;
use gpui::{AnyElement, Rgba, rgba, svg};
use std::rc::Rc;

/// Material's filled `Button`.
pub(super) fn pill(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    enabled: bool,
    a: &Desktop,
    cx: &Context<Player>,
    run: impl Fn(&mut Player, &mut Context<Player>) + 'static,
) -> Stateful<Div> {
    let label = label.into();
    let colors = shell::colors(a);
    let (fill, ink) = if enabled {
        (
            rgb(colors.secondary.to_rgb_u32()),
            rgb(colors.on_secondary.to_rgb_u32()),
        )
    } else {
        (rgba(0xf5f7f81f), rgba(0xf5f7f861))
    };
    words(14., 20.)
        .boxed()
        .id(id)
        .role(Role::Button)
        .aria_label(label.clone())
        .flex_none()
        .h(px(40.))
        .px(px(22.))
        .flex()
        .items_center()
        .rounded(px(20.))
        .border_2()
        .border_color(rgba(0))
        .bg(fill)
        .text_color(ink)
        .font_weight(FontWeight::SEMIBOLD)
        .when(enabled, |s| {
            s.reach(cx)
                .cursor_pointer()
                .hover(|s| s.opacity(0.92))
                .focus_visible(|s| s.border_color(rgb(dialog::TEXT)))
                .on_click(cx.listener(move |v, _, _, cx| run(v, cx)))
        })
        .child(label)
}

/// The ids of the fields of a form, by their place.
pub(super) const SLOTS: [&str; FORM] = [
    "form-0", "form-1", "form-2", "form-3", "form-4", "form-5", "form-6", "form-7", "form-8", "form-9",
    "form-10", "form-11", "form-12", "form-13", "form-14", "form-15", "form-16", "form-17", "form-18",
    "form-19", "form-20", "form-21", "form-22", "form-23", "form-24", "form-25", "form-26", "form-27",
    "form-28", "form-29", "form-30", "form-31", "form-32", "form-33", "form-34", "form-35", "form-36",
    "form-37",
];
/// `NuvioPrimaryButton`.
pub(super) fn primary_button(
    id: &'static str,
    label: &'static str,
    enabled: bool,
    a: &Desktop,
    cx: &Context<Player>,
    run: impl Fn(&mut Player, &mut Context<Player>) + 'static,
) -> Stateful<Div> {
    let colors = shell::colors(a);
    let button = words(16., 20.)
        .boxed()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .flex_none()
        .w_full()
        .h(px(52.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(16.))
        .border_2()
        .border_color(rgba(0))
        .bg(rgb(colors.secondary.to_rgb_u32()))
        .text_color(rgb(colors.on_secondary.to_rgb_u32()))
        .font_weight(FontWeight::SEMIBOLD)
        .child(label);
    #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
    let button = button.relative().child(marked(label.into()));
    if !enabled {
        return button.opacity(0.38);
    }
    button
        .reach(cx)
        .cursor_pointer()
        .focus_visible(|s| s.border_color(rgb(dialog::TEXT)))
        .on_click(cx.listener(move |v, _, _, cx| run(v, cx)))
}

/// `NuvioSurfaceCard`.
pub(super) fn surface_card(a: &Desktop) -> Div {
    div()
        .w_full()
        .p(px(18.))
        .flex()
        .flex_col()
        .rounded(px(24.))
        .bg(dialog::surface(a))
}
/// `NuvioInfoBadge`.
pub(super) fn badge(text: impl Into<SharedString>, a: &Desktop) -> Div {
    words(12., 14.)
        .flex_none()
        .max_w_full()
        .px(px(10.))
        .around(6.)
        .rounded_full()
        .truncate()
        .bg(rgb(shell::colors(a).background_card.to_rgb_u32()))
        .text_color(rgb(dialog::MUTED))
        .font_weight(FontWeight::SEMIBOLD)
        .child(text.into())
}

/// `NuvioChip`: one of a few choices, 48 px high for the pointer.
pub(super) fn chip(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    chosen: bool,
    enabled: bool,
    a: &Desktop,
    cx: &Context<Player>,
    run: impl Fn(&mut Player, &mut Context<Player>) + 'static,
) -> AnyElement {
    let label = label.into();
    let accent = shell::colors(a).secondary.to_rgb_u32();
    let (edge, fill, ink) = match (enabled, chosen) {
        (false, _) => (rgba(0x252a2aff), rgba(0), rgba(dialog::MUTED << 8 | 97)),
        (true, true) => (rgba(accent << 8 | 191), rgba(0xffffff26), rgb(dialog::TEXT)),
        (true, false) => (rgba(0x3a4040ff), rgba(0), rgb(dialog::MUTED)),
    };
    let chip = div()
        .max_w_full()
        .px(px(11.))
        .py(px(7.))
        .rounded(px(8.))
        .border_1()
        .border_color(edge)
        .bg(fill)
        .text_color(ink)
        .text_size(px(14. * dialog::SCALE))
        .line_height(px(18. * dialog::SCALE))
        .font_weight(FontWeight::SEMIBOLD)
        .truncate()
        .child(label.clone());
    pressed(id, label, chosen, enabled, cx, run)
        .min_h(px(48.))
        .child(chip)
        .into_any_element()
}
/// Material's `FilterChip`, as the page of the poster cards has them.
pub(super) fn filter_chip(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    chosen: bool,
    a: &Desktop,
    cx: &Context<Player>,
    run: impl Fn(&mut Player, &mut Context<Player>) + 'static,
) -> AnyElement {
    let label = label.into();
    let (edge, fill, ink) = if chosen {
        let fill = rgb(shell::colors(a).focus_background.to_rgb_u32());
        (fill, fill, rgb(dialog::TEXT))
    } else {
        (rgb(0x49454f), rgba(0), rgb(dialog::MUTED))
    };
    let chip = words(14., 18.)
        .boxed()
        .h(px(32.))
        .px(px(13.))
        .flex()
        .items_center()
        .rounded(px(8.))
        .border_1()
        .border_color(edge)
        .bg(fill)
        .text_color(ink)
        .font_weight(FontWeight::SEMIBOLD)
        .child(label.clone());
    pressed(id, label, chosen, true, cx, run)
        .child(chip)
        .into_any_element()
}
fn pressed(
    id: impl Into<ElementId>,
    label: SharedString,
    chosen: bool,
    enabled: bool,
    cx: &Context<Player>,
    run: impl Fn(&mut Player, &mut Context<Player>) + 'static,
) -> Stateful<Div> {
    let target = div()
        .id(id)
        .role(Role::RadioButton)
        .aria_label(label.clone())
        .aria_selected(chosen)
        .max_w_full()
        .flex()
        .items_center()
        .rounded(px(10.))
        .border_2()
        .border_color(rgba(0))
        .m(px(-2.));
    #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
    let target = target.relative().child(marked(label));
    target.when(enabled, |s| {
        s.reach(cx)
            .cursor_pointer()
            .focus_visible(|s| s.border_color(rgb(dialog::TEXT)))
            .on_click(cx.listener(move |v, _, _, cx| run(v, cx)))
    })
}
#[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
pub(super) fn marked(label: SharedString) -> impl IntoElement {
    let probe = gpui::canvas(
        |_, _, _| (),
        move |bounds, _, _, _| fixture::capture(&label, bounds),
    );
    probe.absolute().inset_0()
}

pub(super) fn chips(all: impl IntoIterator<Item = AnyElement>) -> Div {
    div().flex().flex_wrap().gap(px(8.)).children(all)
}
/// `SettingsChipRow`: what is chosen, the chips, and what the choice does.
pub(super) fn chip_row(
    title: &'static str,
    about: &'static str,
    choices: impl IntoIterator<Item = AnyElement>,
    foot: Option<&'static str>,
) -> Div {
    let muted = rgb(dialog::MUTED);
    div()
        .px(px(20.))
        .py(px(16.))
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(words(15., 22.).font_weight(FontWeight::MEDIUM).child(title))
                .child(words(14., 20.).text_color(muted).child(about)),
        )
        .child(chips(choices))
        .children(foot.map(|foot| words(12., 16.).text_color(muted).child(foot)))
}

/// A switch by itself, for a row that does something else when it is pressed.
pub(super) fn lone_switch(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    on: bool,
    a: &Desktop,
    cx: &Context<Player>,
    run: impl Fn(&mut Player, &mut Context<Player>) + 'static,
) -> Stateful<Div> {
    let (id, name, run) = (id.into(), label.into(), Rc::new(run));
    let click = run.clone();
    div()
        .id(ElementId::Name(id.clone()))
        .role(Role::Switch)
        .aria_label(name.clone())
        .aria_toggled(if on {
            gpui::Toggled::True
        } else {
            gpui::Toggled::False
        })
        .flex_none()
        .rounded_full()
        .border_2()
        .border_color(rgba(0))
        .reach(cx)
        .cursor_pointer()
        .focus_visible(|s| s.border_color(rgb(dialog::TEXT)))
        .child(switch(&id, on, true, controls::OUTLINE, a, cx))
        .map(|s| {
            #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
            let s = s.relative().child(marked(name.clone()));
            s
        })
        .on_click(cx.listener(move |v, _, _, cx| {
            cx.stop_propagation();
            click(v, cx);
        }))
        .on_key_down(cx.listener(move |v, event: &KeyDownEvent, _, cx| {
            if activate_key(event) {
                cx.stop_propagation();
                run(v, cx);
            }
        }))
}

/// A switch with its title, inside a card that has its own padding (`padded = false`).
pub(super) fn flush_switch(
    id: &'static str,
    title: impl Into<SharedString>,
    on: bool,
    a: &Desktop,
    cx: &Context<Player>,
    run: impl Fn(bool, &mut Player, &mut Context<Player>) + 'static,
) -> Stateful<Div> {
    let look = words(15., 22.).font_weight(FontWeight::MEDIUM);
    switch_beside(look, id, title, on, a, cx, run)
}
/// The same with a title that looks another way.
pub(super) fn switch_beside(
    look: Div,
    id: &'static str,
    title: impl Into<SharedString>,
    on: bool,
    a: &Desktop,
    cx: &Context<Player>,
    run: impl Fn(bool, &mut Player, &mut Context<Player>) + 'static,
) -> Stateful<Div> {
    let title = title.into();
    let run = Rc::new(run);
    let click = run.clone();
    let row = div()
        .id(id)
        .role(Role::Switch)
        .aria_label(title.clone())
        .aria_toggled(if on {
            gpui::Toggled::True
        } else {
            gpui::Toggled::False
        })
        .w_full()
        .flex()
        .items_center()
        .gap(px(12.))
        .rounded(px(12.))
        .reach(cx)
        .cursor_pointer()
        .focus_visible(|s| s.bg(rgba(0xffffff14)))
        .child(look.flex_1().min_w_0().child(title.clone()))
        .child(switch(&id.into(), on, true, controls::OUTLINE, a, cx))
        .on_click(cx.listener(move |v, _, _, cx| click(!on, v, cx)))
        .on_key_down(cx.listener(move |v, event: &KeyDownEvent, _, cx| {
            if activate_key(event) {
                cx.stop_propagation();
                run(!on, v, cx);
            }
        }));
    #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
    let row = row.relative().child(marked(title));
    row
}

/// The text button beside a label (`.section-head .action`).
pub(super) fn action(
    id: &'static str,
    label: &'static str,
    a: &Desktop,
    cx: &Context<Player>,
    run: impl Fn(&mut Player, &mut Context<Player>) + 'static,
) -> Stateful<Div> {
    words(16., 20.)
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .flex_none()
        .rounded(px(6.))
        .text_color(rgb(shell::colors(a).secondary.to_rgb_u32()))
        .font_weight(FontWeight::SEMIBOLD)
        .reach(cx)
        .cursor_pointer()
        .focus_visible(|s| s.bg(rgba(0xffffff14)))
        .on_click(cx.listener(move |v, _, _, cx| run(v, cx)))
        .child(label)
}
/// A label with a button at the end of its line, over a part of a page.
pub(super) fn headed(title: &'static str, action: Option<Stateful<Div>>) -> Div {
    let head = div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.))
        .child(label(title))
        .children(action);
    div().w_full().flex().flex_col().gap(px(12.)).child(head)
}

/// One of two or three looks to choose from, with a drawing of it.
pub(super) struct Sample {
    pub(super) id: &'static str,
    pub(super) label: &'static str,
    pub(super) about: &'static str,
    pub(super) chosen: bool,
    pub(super) height: f32,
    /// The check lies on the drawing, and not above it.
    pub(super) over: bool,
    pub(super) drawing: AnyElement,
    pub(super) run: Act,
}
pub(super) fn samples(all: Vec<Sample>, a: &Desktop, cx: &Context<Player>) -> Div {
    let accent = shell::colors(a).secondary.to_rgb_u32();
    let surface = rgb(shell::colors(a).background_elevated.to_rgb_u32());
    let sample = |sample: Sample| {
        let Sample {
            id,
            label,
            about,
            chosen,
            height,
            over,
            drawing,
            run,
        } = sample;
        // Above the drawing, its place is there in the others too.
        let check = || {
            div()
                .w_full()
                .h(px(28.))
                .flex()
                .justify_end()
                .when(over, |check| check.absolute().top_0().right_0())
                .children(chosen.then(|| {
                    svg()
                        .path("material:checkCircle")
                        .size(px(24.))
                        .text_color(rgb(accent))
                }))
        };
        let option = div()
            .id(id)
            .role(Role::RadioButton)
            .aria_label(label)
            .aria_selected(chosen)
            .flex_1()
            .min_w_0()
            .px(px(10.))
            .py(px(14.))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(8.))
            .rounded(px(12.))
            .border_2()
            .border_color(rgba(0))
            .bg(if chosen { rgba(accent << 8 | 20) } else { surface })
            .reach(cx)
            .cursor_pointer()
            .focus_visible(|s| s.border_color(rgb(dialog::TEXT)))
            .on_click(cx.listener(move |v, _, _, cx| run(v, cx)))
            .when(!over, |option| option.child(check()))
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(px(height))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .px(px(12.))
                            .py(px(16.))
                            .rounded(px(12.))
                            .bg(if chosen && !over {
                                rgba(accent << 8 | 26)
                            } else {
                                surface
                            })
                            .child(drawing),
                    )
                    .when(over, |place| place.child(check())),
            )
            .child(
                words(14., 20.)
                    .max_w_full()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(if chosen { accent } else { dialog::TEXT }))
                    .child(label),
            )
            .child(
                words(12., 16.)
                    .text_center()
                    .line_clamp(2)
                    .text_color(rgb(dialog::MUTED))
                    .child(about),
            );
        #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
        let option = option.relative().child(marked(label.into()));
        option
    };
    div().flex().gap(px(12.)).children(all.into_iter().map(sample))
}

/// A line of a drawing.
pub(super) fn stroke(width: gpui::Length, height: f32, ink: Rgba) -> Div {
    div().w(width).h(px(height)).flex_none().rounded(px(2.)).bg(ink)
}

/// What is dragged: one row of `list`.
#[derive(Clone)]
struct Held {
    list: &'static str,
    key: SharedString,
    title: SharedString,
}
struct Ghost(SharedString);
impl Render for Ghost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        words(15., 22.)
            .px(px(12.))
            .around(8.)
            .rounded(px(8.))
            .bg(rgb(0x383838))
            .text_color(rgb(dialog::TEXT))
            .child(self.0.clone())
    }
}
/// The row that was dragged last, of which the drag has the only strong handle.
struct Dragged(gpui::WeakEntity<Ghost>);
impl gpui::Global for Dragged {}
/// Whether a row is dragged now, and not a file over the window.
pub(super) fn is_dragged(cx: &gpui::App) -> bool {
    let last = cx.try_global::<Dragged>();
    cx.has_active_drag() && last.is_some_and(|last| last.0.upgrade().is_some())
}
/// `NuvioDragHandle`: moves its row to where it is let go, or a step with the arrow keys.
pub(super) fn handle(
    list: &'static str,
    key: impl Into<SharedString>,
    title: impl Into<SharedString>,
    label: &'static str,
    cx: &Context<Player>,
    step: impl Fn(bool, &mut Player, &mut Context<Player>) + 'static,
) -> Stateful<Div> {
    let held = Held {
        list,
        key: key.into(),
        title: title.into(),
    };
    div()
        .id(ElementId::Name(format!("{list}-handle-{}", held.key).into()))
        .role(Role::Button)
        .aria_label(format!("{label}: {}", held.title))
        .flex_none()
        .size(px(48.))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .border_2()
        .border_color(rgba(0))
        .reach(cx)
        .cursor_grab()
        .hover(|s| s.bg(rgba(dialog::MUTED << 8 | 20)))
        .focus_visible(|s| s.border_color(rgb(dialog::TEXT)))
        .child(
            svg()
                .path("material:dragHandle")
                .size(px(24.))
                .text_color(rgb(dialog::MUTED)),
        )
        .on_drag(held, |held, _, _, cx| {
            let ghost = cx.new(|_| Ghost(held.title.clone()));
            cx.set_global(Dragged(ghost.downgrade()));
            ghost
        })
        .on_key_down(cx.listener(move |v, event: &KeyDownEvent, _, cx| {
            let earlier = match event.keystroke.key.as_str() {
                "up" => true,
                "down" => false,
                _ => return,
            };
            cx.stop_propagation();
            step(earlier, v, cx);
        }))
}
/// Where a dragged row of `list` can be let go.
pub(super) fn landing(
    row: Stateful<Div>,
    list: &'static str,
    key: impl Into<SharedString>,
    a: &Desktop,
    cx: &Context<Player>,
    run: impl Fn(&str, &mut Player, &mut Context<Player>) + 'static,
) -> Stateful<Div> {
    let key: SharedString = key.into();
    let accent = rgb(shell::colors(a).secondary.to_rgb_u32());
    let over = key.clone();
    row.border_2()
        .border_dashed()
        .border_color(rgba(0))
        .drag_over::<Held>(move |s, held, _, _| {
            if held.list == list && held.key != over {
                s.border_color(accent)
            } else {
                s
            }
        })
        .on_drop(cx.listener(move |v, held: &Held, _, cx| {
            if held.list == list && held.key != key {
                run(&held.key, v, cx);
            }
        }))
}

/// `HomescreenSummaryCard` and other cards of a few lines.
pub(super) fn summary(title: &'static str, text: String, hint: &'static str, a: &Desktop) -> Div {
    let muted = rgb(dialog::MUTED);
    group(a)
        .p(px(16.))
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(words(16., 20.).font_weight(FontWeight::SEMIBOLD).child(title))
        .child(words(14., 20.).text_color(muted).child(text))
        .child(words(12., 16.).text_color(muted).child(hint))
}
/// `HomeEmptyStateCard`.
pub(super) fn nothing(title: &'static str, text: &'static str, a: &Desktop) -> Div {
    group(a)
        .p(px(18.))
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(words(18., 24.).font_weight(FontWeight::SEMIBOLD).child(title))
        .child(words(15., 22.).text_color(rgb(dialog::MUTED)).child(text))
}

/// `linear-gradient(135deg, …)` of three colours, or `to bottom right` with `corners`, for a box that is
/// wider than high. GPUI paints two stops along a direction it bends to the box's shape: the angle and
/// the stops undo the bend, and the last colour fades in over the first two.
pub(super) fn three_colors([from, middle, to]: [u32; 3], radius: f32, corners: bool) -> gpui::Canvas<()> {
    let paint = move |bounds: gpui::Bounds<gpui::Pixels>, _: (), window: &mut Window, _: &mut gpui::App| {
        let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        if w <= 0. || h <= 0. {
            return;
        }
        let (slope, reach) = if corners {
            // Its middle goes through the other two corners.
            ((w / h).powi(2), w / w.hypot(h))
        } else {
            // Just short of the diagonal, so that GPUI measures along the width.
            (w / h * 0.999, (w + h) / (w * std::f32::consts::SQRT_2) / 2.)
        };
        let angle = 90. + slope.atan().to_degrees();
        let stop = |color: Rgba, at: f32| gpui::linear_color_stop(color, 0.5 + at);
        let clear = Rgba { a: 0., ..rgb(to) };
        for (a, b) in [
            (stop(rgb(from), -reach), stop(rgb(middle), 0.)),
            (stop(clear, 0.), stop(rgb(to), reach)),
        ] {
            let fill = gpui::linear_gradient(angle, a, b);
            window.paint_quad(gpui::fill(bounds, fill).corner_radii(px(radius)));
        }
    };
    gpui::canvas(|_, _, _| (), paint).absolute().inset_0()
}
