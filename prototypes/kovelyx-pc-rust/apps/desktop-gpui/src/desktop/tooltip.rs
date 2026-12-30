//! What a button without a text does, once the pointer has rested on it (`DetailActions.svelte`).
use super::*;
use gpui::{Stateful, deferred, div, px, rgb};

const REST: Duration = Duration::from_millis(400);

/// The button under the pointer.
#[derive(Default)]
pub(super) struct Tip {
    over: Option<(&'static str, bool)>,
    timer: Option<gpui::Task<()>>,
}

impl Player {
    fn tip_over(&mut self, key: &'static str, over: bool, cx: &mut Context<Self>) {
        let tip = &mut self.app().tip;
        if !over {
            if tip.over.is_some_and(|(known, _)| known == key) {
                *tip = Tip::default();
                cx.notify();
            }
            return;
        }
        tip.over = Some((key, false));
        tip.timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(REST).await;
            let _ = this.update(cx, |v, cx| {
                if let Some(over) = v.app().tip.over.as_mut().filter(|(known, _)| *known == key) {
                    over.1 = true;
                    cx.notify();
                }
            });
        }));
    }
}

/// Gives `button` a tooltip above it. The button must not set `on_hover` itself.
pub(super) fn attach(
    button: Stateful<gpui::Div>,
    key: &'static str,
    label: &'static str,
    a: &Desktop,
    cx: &Context<Player>,
) -> Stateful<gpui::Div> {
    let shown = a.tip.over == Some((key, true));
    button
        .relative()
        .on_hover(cx.listener(move |v, over: &bool, _, cx| v.tip_over(key, *over, cx)))
        .when(shown, |button| {
            button.child(deferred(
                div()
                    .absolute()
                    .left(px(-200.))
                    .right(px(-200.))
                    .bottom(px(64.))
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .px(px(8.))
                            .py(px(4.))
                            .rounded(px(4.))
                            .bg(rgb(0x322f35))
                            .text_color(rgb(0xf5f7f8))
                            .text_size(px(12.96))
                            .line_height(px(17.28))
                            .whitespace_nowrap()
                            .child(label),
                    ),
            ))
        })
}
