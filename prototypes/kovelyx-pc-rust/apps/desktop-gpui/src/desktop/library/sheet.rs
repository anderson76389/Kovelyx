//! `NuvioModalBottomSheet`: a panel at the bottom of the window, over the page.
use crate::desktop::*;
use gpui::{Div, KeyDownEvent, Role, Stateful, div, prelude::*, px, rgb, rgba};

/// `close` runs when the user leaves the sheet without choosing anything.
pub(super) fn sheet(
    id: &'static str,
    label: impl Into<gpui::SharedString>,
    height: f32,
    close: fn(&mut Player, &mut Context<Player>),
    content: Div,
    a: &Desktop,
    cx: &Context<Player>,
) -> Stateful<Div> {
    let handle = div()
        .flex_none()
        .mx_auto()
        .mb(px(12.))
        .w(px(36.))
        .h(px(4.))
        .rounded_full()
        .bg(rgb(0x3a4040));
    let panel = div()
        .id("sheet-panel")
        .role(Role::Dialog)
        .aria_label(label)
        .on_key_down(cx.listener(move |v, event: &KeyDownEvent, _, cx| {
            if event.keystroke.key == "escape" {
                cx.stop_propagation();
                close(v, cx);
            }
        }))
        .occlude()
        .w_full()
        .max_w(px(620.))
        .max_h(px(height * 0.92))
        .flex()
        .flex_col()
        .rounded(px(28.))
        .border_1()
        .border_color(rgba(0xffffff1a))
        .bg(rgb(shell::colors(a).background_elevated.to_rgb_u32()))
        .pt(px(12.))
        .child(handle)
        .child(content.min_h_0());
    let scrim = div()
        .id("sheet-scrim")
        .absolute()
        .inset_0()
        .bg(rgba(0x0000008f))
        .on_click(cx.listener(move |v, _, _, cx| close(v, cx)));
    let place = div()
        .absolute()
        .left_0()
        .right_0()
        .bottom(px(10.))
        .px(px(10.))
        .flex()
        .justify_center()
        .child(panel);
    let layer = div().id(id).absolute().inset_0().occlude();
    layer.child(scrim).child(place)
}
