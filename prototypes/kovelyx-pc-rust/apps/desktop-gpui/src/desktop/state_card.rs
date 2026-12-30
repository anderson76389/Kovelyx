//! What a page says when it has nothing to show, and what can be done about it
//! (`HomeEmptyStateCard`).
use super::*;
use crate::locale::tr;
use gpui::{Div, FontWeight, KeyDownEvent, Role, SharedString, div, prelude::*, px, rgb};

pub(super) fn card(title: impl Into<SharedString>, message: impl Into<SharedString>, a: &Desktop) -> Div {
    let words = |size: f32, line: f32| div().lines(size * 1.08, line * 1.08);
    div()
        .flex()
        .flex_col()
        .p(px(18.))
        .rounded(px(24.))
        .bg(rgb(shell::colors(a).background_elevated.to_rgb_u32()))
        .child(
            words(18., 24.)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(dialog::TEXT))
                .child(title.into()),
        )
        .child(
            words(15., 22.)
                .down(8.)
                .text_color(rgb(dialog::MUTED))
                .child(message.into()),
        )
}

/// The card with its button. `id` tells it from other cards of the page.
pub(super) fn with_action(
    card: Div,
    id: impl Into<gpui::ElementId>,
    label: &'static str,
    a: &Desktop,
    cx: &Context<Player>,
    run: impl Fn(&mut Player, &mut Context<Player>) + Clone + 'static,
) -> Div {
    let palette = shell::colors(a);
    let typed = run.clone();
    card.child(
        div()
            .id(id)
            .role(Role::Button)
            .aria_label(label)
            .reach(cx)
            .cursor_pointer()
            .mt(px(16.))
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
            .focus_visible(|s| s.border_3().border_color(rgb(palette.focus_ring.to_rgb_u32())))
            .on_click(cx.listener(move |v, _, _, cx| run(v, cx)))
            .on_key_down(cx.listener(move |v, event: &KeyDownEvent, _, cx| {
                if settings::activate_key(event) {
                    cx.stop_propagation();
                    typed(v, cx);
                }
            }))
            .child(label),
    )
}

pub(super) fn with_retry(
    card: Div,
    id: impl Into<gpui::ElementId>,
    a: &Desktop,
    cx: &Context<Player>,
    run: impl Fn(&mut Player, &mut Context<Player>) + Clone + 'static,
) -> Div {
    let again = move |v: &mut Player, cx: &mut Context<Player>| {
        v.look_at_network(false, cx);
        run(v, cx);
    };
    with_action(card, id, tr(cx, "action_retry", "Retry"), a, cx, again)
}
