//! The chat of a party, on its page and in the player (`PartyChat.svelte`, `party.js`).
use super::face::{Tones, avatar};
use crate::desktop::*;
use crate::locale::tr;
use gpui::{Div, FontWeight, Role, ScrollHandle, Stateful, div, prelude::*, px, rgb};
use nuvio_gpui_party::{Chat, Message};

/// This close to the end counts as the end.
const SLACK: f32 = 24.;

/// Where the messages are scrolled to.
#[derive(Default)]
pub(crate) struct Scroll {
    handle: ScrollHandle,
    /// Something new is below what is on screen.
    below: bool,
    shown: bool,
}
impl Scroll {
    fn at_end(&self) -> bool {
        f32::from(self.handle.max_offset().y + self.handle.offset().y) <= SLACK
    }
    fn go_to_end(&mut self) {
        self.handle.scroll_to_bottom();
        self.below = false;
    }
    /// New messages stay in view while the last ones were, and so does what is written here.
    pub(super) fn follow(&mut self, old: &Chat, new: &Chat) {
        let last = |chat: &Chat| chat.messages.last().map(|message| message.key.clone());
        if last(new).is_none() || last(new) == last(old) {
            return;
        }
        if self.at_end() || new.messages.last().is_some_and(|message| message.mine) {
            self.go_to_end();
        } else {
            self.below = true;
        }
    }
    /// It opens at the last message.
    pub(crate) fn open(&mut self, open: bool) {
        if open && !std::mem::replace(&mut self.shown, open) {
            self.go_to_end();
        }
        self.shown = open;
    }
}

/// The colours where the chat is, and which of the two it is.
#[derive(Clone, Copy)]
pub(crate) struct Look {
    pub(crate) card: u32,
    pub(crate) accent: u32,
    pub(crate) on_accent: u32,
    pub(crate) text: u32,
    pub(crate) secondary: u32,
    pub(crate) muted: u32,
    pub(crate) behind: u32,
    pub(crate) player: bool,
}

/// `formatLocalTime`.
fn local_time(at: i64) -> String {
    let at = chrono::DateTime::from_timestamp_millis(at);
    at.map(|at| at.with_timezone(&chrono::Local).format("%H:%M").to_string())
        .unwrap_or_default()
}

fn words(size: f32, line: f32) -> Div {
    div().lines(size * 1.08, line * 1.08)
}

fn bubble(message: &Message, look: Look) -> Div {
    let (mine, starts, ends) = (message.mine, message.starts_group, message.ends_group);
    let wide = |round: bool| px(if round { 18. } else { 6. });
    // Top left, top right, bottom right and bottom left.
    let [a, b, c, d] = match (look.player, mine) {
        (true, false) => [starts, true, true, ends],
        (true, true) => [true, starts, ends, true],
        (false, false) => [!starts, false, true, true],
        (false, true) => [true, !starts, ends, true],
    };
    words(14., 20.)
        .max_w(gpui::relative(0.78))
        .px(px(14.))
        .around(9.)
        .rounded_tl(wide(a))
        .rounded_tr(wide(b))
        .rounded_br(wide(c))
        .rounded_bl(wide(d))
        .bg(rgb(if mine { look.accent } else { look.card }))
        .text_color(rgb(if mine { look.on_accent } else { look.text }))
        .when(message.status != "sent", |bubble| bubble.opacity(0.55))
        .child(message.body.clone())
}

fn entry(n: usize, message: &Message, look: Look, a: &Desktop, cx: &Context<Player>) -> Div {
    let tones = Tones {
        card: look.card,
        accent: look.accent,
        muted: look.muted,
        behind: look.behind,
    };
    let time = message.show_time.then(|| {
        words(11., 16.)
            .w_full()
            .under(10.)
            .text_center()
            .text_color(rgb(look.muted))
            .child(local_time(message.sent_at))
    });
    let name = (message.starts_group && !message.mine).then(|| {
        words(12., 14.)
            .max_w(gpui::relative(0.78))
            .pl(px(36.))
            .under(4.)
            .truncate()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(look.secondary))
            .child(message.name.clone())
    });
    let face = (!message.mine).then(|| {
        if message.ends_group {
            avatar(message, 28., tones, a)
        } else {
            div().flex_none().size(px(28.))
        }
    });
    let again = (message.status == "failed").then(|| {
        let key = message.key.clone();
        words(11., 16.)
            .id(("party-again", n))
            .role(Role::Button)
            .reach(cx)
            .cursor_pointer()
            .down(4.)
            .px(px(4.))
            .around(2.)
            .rounded(px(6.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(rgb(parts::ERROR))
            .hover(|line| line.bg(gpui::rgba(0xffffff0f)))
            .focus_visible(|line| line.bg(gpui::rgba(0xffffff29)))
            .child(tr(cx, "party_chat_not_sent", "Not sent. Tap to retry"))
            .on_click(cx.listener(move |v, _, _, cx| {
                v.repeat_party_message(key.clone());
                cx.stop_propagation();
            }))
    });
    div()
        .w_full()
        .flex_none()
        .flex()
        .flex_col()
        .pt(px(if message.starts_group { 12. } else { 2. }))
        .when(message.mine, |row| row.items_end())
        .children(time)
        .children(name)
        .child(
            div()
                .w_full()
                .flex()
                .items_end()
                .gap(px(8.))
                .when(message.mine, |line| line.justify_end())
                .children(face)
                .child(bubble(message, look)),
        )
        .children(again)
}

/// The messages, and where to write one. `field` is what is written in.
pub(crate) fn chat(field: Field, look: Look, a: &Desktop, cx: &Context<Player>) -> Div {
    let (chat, scroll) = (&a.party.state.chat, &a.party.chat);
    let entries = chat.messages.iter().enumerate();
    let list = div()
        .id("party-messages")
        .absolute()
        .inset_0()
        .overflow_y_scroll()
        .steer_by(&scroll.handle, gpui::Axis::Vertical)
        .child(
            div()
                .min_h_full()
                .flex()
                .flex_col()
                .when(look.player, |list| list.justify_end())
                .py(px(8.))
                .children(entries.map(|(n, message)| entry(n, message, look, a, cx))),
        );
    let empty = chat.messages.is_empty().then(|| {
        div()
            .absolute()
            .inset_0()
            .px(px(24.))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(6.))
            .text_center()
            .child(parts::icon("party-chat", 32., look.muted).mb(px(4.)))
            .child(
                words(14., 20.)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(look.text))
                    .child(tr(cx, "party_chat_empty_title", "No messages yet")),
            )
            .child(words(12., 16.).text_color(rgb(look.muted)).child(tr(
                cx,
                "party_chat_empty_message",
                "Say hi to the party",
            )))
    });
    let newer = (scroll.below && !scroll.at_end()).then(|| {
        div()
            .absolute()
            .left_0()
            .right_0()
            .bottom(px(8.))
            .flex()
            .justify_center()
            .child(
                words(12., 14.)
                    .id("party-new-messages")
                    .role(Role::Button)
                    .reach(cx)
                    .occlude()
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .pl(px(12.))
                    .pr(px(14.))
                    .around(7.)
                    .rounded_full()
                    .bg(rgb(look.accent))
                    .text_color(rgb(look.on_accent))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(parts::icon("material:arrowDownward", 16., look.on_accent))
                    .child(tr(cx, "party_chat_new_messages", "New messages"))
                    .on_click(cx.listener(|v, _, _, cx| {
                        v.app().party.chat.go_to_end();
                        cx.stop_propagation();
                        cx.notify();
                    })),
            )
    });
    div()
        .w_full()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .child(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(list)
                .children(empty)
                .children(newer),
        )
        .child(composer(field, look, a, cx))
}

fn composer(field: Field, look: Look, a: &Desktop, cx: &Context<Player>) -> Div {
    let written = !a.fields.get(field).trim().is_empty();
    let id = if look.player {
        "player-party-message"
    } else {
        "party-message"
    };
    let input: Stateful<Div> = view::input(field, id, tr(cx, "party_chat_placeholder", "Message"), a, cx);
    let input = input
        .max_w_full()
        .flex_1()
        .min_w_0()
        .h(px(44.))
        .px(px(16.))
        .py_0()
        .flex()
        .items_center()
        .rounded(px(22.))
        .border_0()
        .bg(rgb(look.card))
        .text_size(px(15.12))
        .line_height(px(21.6))
        .text_color(rgb(look.text));
    let label = tr(cx, "party_chat_send", "Send");
    let (ground, ink) = if written {
        (look.accent, look.on_accent)
    } else {
        (look.card, look.muted)
    };
    let send = div()
        .id("party-send")
        .role(Role::Button)
        .aria_label(label)
        .flex_none()
        .size(px(44.))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(rgb(ground))
        .child(parts::icon("material:arrowUpward", 22., ink))
        .when(written, |send| {
            send.reach(cx)
                .cursor_pointer()
                .border_2()
                .border_color(gpui::transparent_black())
                .focus_visible(move |send| send.border_color(rgb(look.text)))
                .on_click(cx.listener(move |v, _, _, cx| {
                    v.send_party_message(field);
                    cx.stop_propagation();
                    cx.notify();
                }))
        });
    div()
        .flex_none()
        .flex()
        .items_end()
        .gap(px(8.))
        .pt(px(8.))
        .pb(px(16.))
        .child(input)
        .child(send)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_read_further_up_only_tells_of_the_new_one() {
        let chat = |keys: &[(&str, bool)]| Chat {
            messages: keys
                .iter()
                .map(|(key, mine)| Message {
                    key: key.to_string(),
                    mine: *mine,
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        let mut scroll = Scroll::default();
        // Nothing to scroll: the end is on screen.
        scroll.follow(&chat(&[]), &chat(&[("a", false)]));
        assert!(!scroll.below);
        scroll.below = true;
        scroll.follow(&chat(&[("a", false)]), &chat(&[("a", false)]));
        assert!(scroll.below, "nothing new came");
        scroll.follow(&chat(&[("a", false)]), &chat(&[("a", false), ("b", true)]));
        assert!(!scroll.below, "what is written here is shown");
    }
}
