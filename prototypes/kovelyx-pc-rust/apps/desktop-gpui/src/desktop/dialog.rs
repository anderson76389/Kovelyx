//! `DialogSurface` with its `DialogButtons` (`Dialog.kt`): a modal question over the whole window.
use super::*;
use gpui::{
    AnyElement, Div, ElementId, FocusHandle, FontWeight, Role, SharedString, Stateful, div,
    linear_color_stop, linear_gradient, px, rgb, rgba, svg,
};

pub(super) const TEXT: u32 = 0xf5f7f8;
pub(super) const TEXT_SECONDARY: u32 = 0xb8bec5;
pub(super) const MUTED: u32 = 0x969ca3;
pub(super) const DANGER: u32 = 0xe36a8a;
/// `--nuvio-font-scale` of the desktop release.
pub(super) const SCALE: f32 = 1.08;

/// `--nuvio-surface`.
pub(super) fn surface(a: &Desktop) -> gpui::Rgba {
    rgb(shell::colors(a).background_elevated.to_rgb_u32())
}
/// A text of `size` over `height`, before the desktop's text scale.
pub(super) fn words(size: f32, height: f32) -> Div {
    div().lines(size * SCALE, height * SCALE)
}

/// The title and its text: titleLarge, and bodyMedium that scrolls past 360 dp.
pub(super) struct Question {
    pub(super) id: &'static str,
    pub(super) title: SharedString,
    pub(super) message: SharedString,
}

/// A label and what it does. The confirming one is filled with the accent colour.
pub(super) struct Answer<F> {
    pub(super) label: SharedString,
    pub(super) run: F,
}

pub(super) type Press = Box<dyn Fn(&mut Player, &mut Window, &mut Context<Player>)>;
#[derive(Clone, Copy, PartialEq)]
enum Look {
    Plain,
    Accent,
    Danger,
}
/// One of the `DialogButtons`.
pub(super) struct Button {
    label: SharedString,
    look: Look,
    enabled: bool,
    busy: bool,
    run: Press,
}
impl Button {
    fn new(
        label: impl Into<SharedString>,
        look: Look,
        run: impl Fn(&mut Player, &mut Window, &mut Context<Player>) + 'static,
    ) -> Self {
        Self {
            label: label.into(),
            look,
            enabled: true,
            busy: false,
            run: Box::new(run),
        }
    }
    /// What it does is on its way.
    pub(super) fn busy(mut self, busy: bool) -> Self {
        self.busy = busy;
        self
    }
    /// A disabled one is there, and does nothing.
    pub(super) fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
    pub(super) fn plain(
        label: impl Into<SharedString>,
        run: impl Fn(&mut Player, &mut Window, &mut Context<Player>) + 'static,
    ) -> Self {
        Self::new(label, Look::Plain, run)
    }
    pub(super) fn accent(
        label: impl Into<SharedString>,
        run: impl Fn(&mut Player, &mut Window, &mut Context<Player>) + 'static,
    ) -> Self {
        Self::new(label, Look::Accent, run)
    }
    pub(super) fn danger(
        label: impl Into<SharedString>,
        run: impl Fn(&mut Player, &mut Window, &mut Context<Player>) + 'static,
    ) -> Self {
        Self::new(label, Look::Danger, run)
    }
}

/// A `DialogOption`: something that can be chosen, with a check once it is.
pub(super) struct Choice {
    pub(super) id: String,
    pub(super) label: String,
    /// Said under the label, when there is something to say.
    pub(super) about: String,
    pub(super) leading: Option<AnyElement>,
    pub(super) chosen: bool,
    pub(super) enabled: bool,
    pub(super) one_of_many: bool,
}
pub(super) fn choice(
    choice: Choice,
    run: impl Fn(&mut Player, &mut Context<Player>) + 'static,
    a: &Desktop,
    cx: &Context<Player>,
) -> Stateful<Div> {
    let colors = shell::colors(a);
    let accent = colors.secondary.to_rgb_u32();
    let ring = rgb(colors.focus_ring.to_rgb_u32());
    let ink = if choice.enabled {
        rgb(TEXT)
    } else {
        rgba(MUTED << 8 | 97)
    };
    let about = (!choice.about.is_empty()).then(|| {
        words(12., 16.)
            .text_color(rgb(MUTED))
            .font_weight(FontWeight::NORMAL)
            .child(choice.about.clone())
    });
    div()
        .id(ElementId::Name(choice.id.into()))
        .role(if choice.one_of_many {
            Role::RadioButton
        } else {
            Role::CheckBox
        })
        .aria_label(choice.label.clone())
        .aria_description(choice.about.clone())
        .aria_selected(choice.chosen)
        .flex_none()
        .w_full()
        .flex()
        .items_center()
        .gap(px(12.))
        .px(px(12.))
        .py(px(10.))
        .rounded(px(12.))
        .border_2()
        .border_color(rgba(0))
        .bg(if choice.chosen {
            rgba(accent << 8 | 38)
        } else {
            rgba(0xf5f7f80f)
        })
        .text_size(px(15. * SCALE))
        .line_height(px(22. * SCALE))
        .text_color(ink)
        .when(choice.chosen, |row| row.font_weight(FontWeight::SEMIBOLD))
        .when(choice.enabled, |row| {
            row.reach(cx)
                .focus_visible(move |style| style.border_color(ring))
                .cursor_pointer()
                .on_click(cx.listener(move |v, _, _, cx| run(v, cx)))
        })
        .children(choice.leading)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(div().child(choice.label))
                .children(about),
        )
        .when(choice.chosen, |row| {
            let check = svg().path("material:check").size(px(20.));
            row.child(check.text_color(rgb(accent)))
        })
}

/// A `DialogSurface`: a title, a text, what can be chosen, and the buttons.
pub(super) struct Panel {
    pub(super) id: &'static str,
    pub(super) title: SharedString,
    pub(super) text: Option<AnyElement>,
    pub(super) body: Option<AnyElement>,
    pub(super) buttons: Vec<Button>,
}

pub(super) fn dialog<Cancel, Confirm>(
    question: Question,
    focus: &FocusHandle,
    cancel: Answer<Cancel>,
    confirm: Answer<Confirm>,
    a: &Desktop,
    window: &Window,
    cx: &Context<Player>,
) -> Stateful<Div>
where
    Cancel: Fn(&mut Player, &mut Window, &mut Context<Player>) + Clone + 'static,
    Confirm: Fn(&mut Player, &mut Window, &mut Context<Player>) + 'static,
{
    let dismiss = cancel.run.clone();
    let ask = Panel {
        id: question.id,
        title: question.title,
        text: Some(question.message.into_any_element()),
        body: None,
        buttons: vec![
            Button::plain(cancel.label, cancel.run),
            Button::accent(confirm.label, confirm.run),
        ],
    };
    panel(ask, focus, dismiss, a, window, cx)
}

/// The `DialogButtons` of `id`, for a row or a column.
pub(super) fn buttons(id: &str, buttons: Vec<Button>, a: &Desktop, cx: &Context<Player>) -> Div {
    let colors = shell::colors(a);
    let ring = rgb(colors.focus_ring.to_rgb_u32());
    let button = |(i, button): (usize, Button)| {
        let on_accent = rgb(colors.on_secondary.to_rgb_u32());
        let (fill, faint, ink) = match button.look {
            Look::Plain => (TEXT << 8 | 20, TEXT << 8 | 8, rgb(TEXT)),
            Look::Accent => {
                let accent = colors.secondary.to_rgb_u32() << 8;
                (accent | 255, accent | 97, on_accent)
            }
            Look::Danger => (DANGER << 8 | 255, DANGER << 8 | 97, on_accent),
        };
        let (run, enabled) = (button.run, button.enabled && !button.busy);
        let turning = button.busy.then(|| {
            let turning = toast::indicator_in(ink, "dialog-button-busy", 16., Duration::ZERO);
            turning.mr(px(8.)).opacity(0.38)
        });
        let frame = div().id(ElementId::Name(format!("{id}-button-{i}").into()));
        #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
        let frame = {
            let label = button.label.clone();
            let probe = gpui::canvas(
                |_, _, _| (),
                move |bounds, _, _, _| settings::fixture::capture(&label, bounds),
            );
            frame.relative().child(probe.absolute().inset_0())
        };
        frame
            .role(Role::Button)
            .aria_label(button.label.clone())
            .flex_1()
            .min_w_0()
            .min_h(px(48.))
            .px(px(16.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(16.))
            .border_2()
            .border_color(rgba(0))
            .bg(rgba(if enabled { fill } else { faint }))
            .text_color(ink)
            .text_size(px(14. * SCALE))
            .line_height(px(18. * SCALE))
            .font_weight(FontWeight::SEMIBOLD)
            .when(enabled, |button| {
                button
                    .reach(cx)
                    .focus_visible(move |style| style.border_color(ring))
                    .cursor_pointer()
                    .on_click(cx.listener(move |v, _, window, cx| run(v, window, cx)))
            })
            .children(turning)
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .when(!enabled, |label| label.opacity(0.38))
                    .child(button.label),
            )
    };
    div().children(buttons.into_iter().enumerate().map(button))
}

/// Whether one of the labels is wider than its share of a row of `width` (`DialogButtons.svelte`).
fn crowded(buttons: &[Button], width: f32, window: &Window) -> bool {
    const GAP: f32 = 10.;
    let count = buttons.len().max(1) as f32;
    let share = (width - GAP * (count - 1.)) / count;
    let mut font = window.text_style().font();
    font.weight = FontWeight::SEMIBOLD;
    buttons.iter().any(|button| {
        let run = gpui::TextRun {
            len: button.label.len(),
            font: font.clone(),
            color: gpui::black(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let text = window.text_system();
        let label = text.shape_line(button.label.clone(), px(14. * SCALE), &[run], None);
        f32::from(label.width) + 36. > share
    })
}

pub(super) fn panel(
    panel: Panel,
    focus: &FocusHandle,
    dismiss: impl Fn(&mut Player, &mut Window, &mut Context<Player>) + 'static,
    a: &Desktop,
    window: &Window,
    cx: &Context<Player>,
) -> Stateful<Div> {
    let width = (f32::from(window.viewport_size().width) - 48.).min(460.);
    // Labels that do not fit side by side are stacked, the confirming one on top.
    let mut answers = panel.buttons;
    let stacked = crowded(&answers, width - 40., window);
    if stacked {
        answers.reverse();
    }
    let buttons = (!answers.is_empty()).then(|| {
        let row = buttons(panel.id, answers, a, cx).flex().pt(px(8.)).gap(px(10.));
        if stacked { row.flex_col() } else { row }
    });
    let text = panel.text.map(|text| {
        div()
            .id("dialog-message")
            .max_h(px(360.))
            .overflow_y_scroll()
            .text_size(px(14. * SCALE))
            .line_height(px(20. * SCALE))
            .text_color(rgb(TEXT_SECONDARY))
            .child(text)
    });
    div()
        .id(ElementId::Name(format!("{}-layer", panel.id).into()))
        .absolute()
        .inset_0()
        .occlude()
        .track_focus(focus)
        .tab_group()
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .id("dialog-scrim")
                .absolute()
                .inset_0()
                .bg(rgba(0x00000052))
                .on_click(cx.listener(move |v, _, window, cx| dismiss(v, window, cx))),
        )
        .child(
            // The thin edge is lighter at the top.
            div()
                .relative()
                .occlude()
                .w(px(width))
                .p(px(1.))
                .rounded(px(28.))
                .bg(linear_gradient(
                    180.,
                    linear_color_stop(rgb(0x3a3a3a), 0.),
                    linear_color_stop(rgb(0x1e1e1e), 1.),
                ))
                .child(
                    div()
                        .id(panel.id)
                        .role(Role::Dialog)
                        .aria_label(panel.title.clone())
                        .w_full()
                        .p(px(19.))
                        .rounded(px(27.))
                        .bg(surface(a))
                        .text_color(rgb(TEXT))
                        .flex()
                        .flex_col()
                        .gap(px(12.))
                        .child(
                            words(18., 24.)
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(panel.title),
                        )
                        .children(text)
                        .children(panel.body)
                        .children(buttons),
                ),
        )
}

/// `NuvioModalBottomSheet`: `content` on a sheet over the bottom edge of the window.
#[allow(clippy::too_many_arguments)]
pub(super) fn sheet(
    id: &'static str,
    label: SharedString,
    content: impl IntoElement,
    focus: &FocusHandle,
    dismiss: impl Fn(&mut Player, &mut Window, &mut Context<Player>) + 'static,
    a: &Desktop,
    window: &Window,
    cx: &Context<Player>,
) -> Stateful<Div> {
    let handle = div()
        .flex_none()
        .self_center()
        .mt(px(10.))
        .mb(px(4.))
        .w(px(36.))
        .h(px(4.))
        .rounded_full()
        .bg(rgb(0x3a4040));
    let surface = div()
        .id(id)
        .role(Role::Dialog)
        .aria_label(label)
        .w_full()
        .rounded(px(27.))
        .bg(surface(a))
        .text_color(rgb(TEXT))
        .flex()
        .flex_col()
        .min_h_0()
        .overflow_hidden()
        .child(handle)
        .child(content);
    let edge = div()
        .occlude()
        .w_full()
        .max_w(px(620.))
        .max_h(crate::title_bar::room(window).height - px(20.))
        .flex()
        .flex_col()
        .p(px(1.))
        .rounded(px(28.))
        // The thin edge is lighter at the top.
        .bg(linear_gradient(
            180.,
            linear_color_stop(rgb(0x3a3a3a), 0.),
            linear_color_stop(rgb(0x1e1e1e), 1.),
        ))
        .child(surface);
    div()
        .id(ElementId::Name(format!("{id}-layer").into()))
        .absolute()
        .inset_0()
        .occlude()
        .track_focus(focus)
        .tab_group()
        .child(
            div()
                .id("sheet-scrim")
                .absolute()
                .inset_0()
                .bg(rgba(0x0000008f))
                .on_click(cx.listener(move |v, _, window, cx| dismiss(v, window, cx))),
        )
        .child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom_0()
                .p(px(10.))
                .flex()
                .justify_center()
                .child(edge),
        )
}
