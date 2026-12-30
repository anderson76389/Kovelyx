//! Watch Party over the picture (`party.js`): who watches along, and the panel with the room, what the
//! host may set and the chat. Its texts come from the room.
use super::{
    Ask, Look, chat,
    face::{Tones, avatar, open_seat, presence},
};
use crate::desktop::*;
use crate::hud::{Ink, caption_style, icon, metrics};
use crate::{Panel, locale::tr};
use gpui::{
    Animation, AnimationExt, AnyElement, ClickEvent, Div, FontWeight, KeyDownEvent, Role, Stateful, div,
    prelude::*, px, rgb, rgba,
};
use nuvio_gpui_party::Panel as Room;

const DANGER: u32 = 0xe36a8a;
/// `--theme-border-default`.
const LINE: u32 = 0x252a2a;

fn row() -> Div {
    div().flex().items_center()
}
fn words(size: f32, line: f32) -> Div {
    div().text_size(px(size)).line_height(px(line))
}
fn tones(ink: &Ink) -> Tones {
    Tones {
        card: ink.card,
        accent: ink.accent,
        muted: ink.muted,
        behind: ink.elevated,
    }
}

/// `party-button`: a wide one, plain, or in the accent's or the warning's colour.
#[derive(Clone, Copy, PartialEq)]
enum Tone {
    Plain,
    Accent,
    Danger,
}
fn wide(
    id: &'static str,
    label: String,
    tone: Tone,
    cx: &Context<Player>,
    run: impl Fn(&mut Player, &mut Window, &mut Context<Player>) + 'static,
) -> Stateful<Div> {
    let ink = Ink::of(cx);
    let (ground, over, text) = match tone {
        Tone::Plain => (rgba(0xffffff1a), rgba(0xffffff26), ink.text),
        Tone::Accent => (rgb(ink.accent), rgb(ink.strong), ink.on_accent),
        Tone::Danger => (rgb(DANGER), rgb(0xe8809b), ink.on_accent),
    };
    let ring = ink.focus;
    row()
        .id(id)
        .role(Role::Button)
        .aria_label(label.clone())
        .tab_index(0)
        .w_full()
        .min_h(px(48.))
        .px(px(16.))
        .justify_center()
        .gap(px(8.))
        .rounded(px(12.))
        .border_2()
        .border_color(rgba(0))
        .bg(ground)
        .hover(|button| button.bg(over))
        .focus_visible(move |button| button.border_color(rgb(ring)))
        .cursor_pointer()
        .text_size(px(14.))
        .line_height(px(20.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(text))
        .child(div().min_w_0().truncate().child(label))
        .on_click(cx.listener(move |v, _: &ClickEvent, window, cx| {
            cx.stop_propagation();
            v.interact(cx);
            run(v, window, cx);
        }))
}

/// `party-icon-button`.
fn small(
    id: impl Into<gpui::ElementId>,
    label: &'static str,
    glyph: &'static str,
    color: u32,
    cx: &Context<Player>,
    run: impl Fn(&mut Player, &mut Window, &mut Context<Player>) + 'static,
) -> Stateful<Div> {
    let ring = Ink::of(cx).focus;
    row()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .tab_index(0)
        .flex_none()
        .size(px(40.))
        .justify_center()
        .rounded_full()
        .border_2()
        .border_color(rgba(0))
        .hover(|button| button.bg(rgba(0xffffff1a)))
        .focus_visible(move |button| button.border_color(rgb(ring)))
        .cursor_pointer()
        .child(icon(glyph, 22.).text_color(rgb(color)))
        .on_click(cx.listener(move |v, _: &ClickEvent, window, cx| {
            cx.stop_propagation();
            v.interact(cx);
            run(v, window, cx);
        }))
}

/// `party-switch-row`.
fn switch(
    id: &'static str,
    name: &'static str,
    about: &'static str,
    on: bool,
    event: &'static str,
    cx: &Context<Player>,
) -> Stateful<Div> {
    let ink = Ink::of(cx);
    let ring = ink.focus;
    let knob = if on {
        div().size(px(24.)).bg(rgb(ink.on_accent))
    } else {
        div().size(px(16.)).bg(rgb(ink.muted))
    };
    let track = row()
        .flex_none()
        .w(px(52.))
        .h(px(32.))
        .rounded_full()
        .border_2()
        .px(px(if on { 2. } else { 6. }))
        .map(|track| {
            if on {
                track
                    .justify_end()
                    .bg(rgb(ink.accent))
                    .border_color(rgb(ink.accent))
            } else {
                track.border_color(rgb(ink.muted))
            }
        })
        .child(knob.rounded_full());
    row()
        .id(id)
        .role(Role::Switch)
        .aria_label(name)
        .tab_index(0)
        // The ring is outside the column, as an outline is.
        .mx(px(-2.))
        .gap(px(16.))
        .py(px(10.))
        .rounded(px(12.))
        .border_2()
        .border_color(rgba(0))
        .focus_visible(move |row| row.border_color(rgb(ring)))
        .cursor_pointer()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    words(16., 24.)
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(ink.text))
                        .child(name),
                )
                .child(words(14., 20.).text_color(rgb(ink.secondary)).child(about)),
        )
        .child(track)
        .on_click(cx.listener(move |v, _: &ClickEvent, _, cx| {
            cx.stop_propagation();
            v.interact(cx);
            v.press_party(event, !on);
        }))
}

/// `partyUnread`: at most `9+`.
fn unread(count: usize) -> String {
    if count > 9 { "9+".into() } else { count.to_string() }
}

/// `party-stack`: three faces and how many more there are.
fn stack(room: &Room, size: f32, a: &Desktop, ink: &Ink) -> Div {
    let step = size * 0.7;
    let shown = room.members.len().min(3);
    let more = room.members.len() - shown;
    let slots = shown + usize::from(more > 0);
    let slot = |n: usize, face: Div| {
        div()
            .absolute()
            .top_0()
            .left(px(step * n as f32))
            .rounded_full()
            .shadow(vec![gpui::BoxShadow {
                color: rgba(0x00000080).into(),
                offset: gpui::point(px(0.), px(0.)),
                blur_radius: px(0.),
                spread_radius: px(2.),
                inset: false,
            }])
            .child(face)
    };
    let extra = (more > 0).then(|| {
        let face = row()
            .size(px(size))
            .justify_center()
            .rounded_full()
            .bg(rgb(ink.card))
            .text_color(rgb(ink.text))
            .text_size(px(size * 0.36))
            .font_weight(FontWeight::SEMIBOLD)
            .child(format!("+{more}"));
        slot(shown, face)
    });
    let faces = room.members[..shown].iter().enumerate().rev();
    div()
        .relative()
        .flex_none()
        .w(px(size + step * slots.saturating_sub(1) as f32))
        .h(px(size))
        .children(extra)
        .children(faces.map(|(n, member)| slot(n, avatar(member, size, tones(ink), a))))
}

impl Player {
    fn party_shown(&self) -> Option<&Room> {
        self.desktop.as_ref().map(|a| &a.party.panel)
    }
    /// Whether there are parties here, and one is on.
    pub(crate) fn party_offered(&self) -> Option<bool> {
        let room = self.party_shown().filter(|room| room.available)?;
        Some(room.active)
    }
    pub(crate) fn party_panel_chat(&self) -> bool {
        self.panel == Some(Panel::Party) && self.desktop.as_ref().is_some_and(|a| a.party.panel_chat)
    }

    /// `onPartyModalOpened`: the panel opens at the chat when something in it is new.
    pub(crate) fn toggle_party_panel(&mut self, cx: &mut Context<Self>) {
        self.toggle_panel(Panel::Party);
        let open = self.panel == Some(Panel::Party);
        let Some(a) = self.desktop.as_mut() else { return };
        a.party.ask = None;
        a.party.panel_chat = open && a.party.panel.active && a.party.state.chat.unread > 0;
        self.party_chat_shown();
        cx.notify();
    }
    fn party_chat_shown(&mut self) {
        let chat = self.party_panel_chat();
        let a = self.app();
        a.party.chat.open(chat);
        if chat {
            a.fields.focus_on(Field::PlaybackPartyMessage);
        } else if a.fields.focus == Some(Field::PlaybackPartyMessage) {
            a.fields.focus = None;
        }
    }

    /// `partyPill`: the faces over the picture with what the room says, while the controls are there or
    /// it has to be read.
    pub(crate) fn party_pill(&self, width: f32, controls: bool, cx: &Context<Self>) -> Option<AnyElement> {
        let a = self.desktop.as_ref()?;
        let room = &a.party.panel;
        if !room.active || room.members.is_empty() || !(controls || room.pill_pinned) {
            return None;
        }
        let ink = Ink::of(cx);
        let m = metrics(width);
        let label = Some(room.pill_message.clone()).filter(|message| !message.is_empty());
        let label = label.unwrap_or_else(|| tr(cx, "party_title", "Watch party").to_owned());
        let count = a.party.state.chat.unread;
        let badge = (count > 0).then(|| {
            row()
                .flex_none()
                .gap(px(4.))
                .px(px(7.))
                .py(px(2.))
                .rounded_full()
                .bg(rgb(ink.accent))
                .text_color(rgb(ink.on_accent))
                .text_size(px(11.))
                .line_height(px(16.))
                .font_weight(FontWeight::BOLD)
                .child(icon("icon-chat", 12.).text_color(rgb(ink.on_accent)))
                .child(unread(count))
        });
        let message = (!room.pill_message.is_empty()).then(|| {
            words(14., 20.)
                .min_w_0()
                .truncate()
                .pr(px(6.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(room.pill_message.clone())
        });
        let ring = ink.focus;
        let pill = row()
            .id("party-pill")
            .role(Role::Button)
            .aria_label(label)
            .tab_index(0)
            .occlude()
            .cursor_pointer()
            .max_w(px((width - 2. * m.pad - 260.).clamp(60., 560.)))
            .gap(px(10.))
            .p(px(6.))
            .rounded_full()
            .border_2()
            .border_color(rgba(0))
            .focus_visible(move |pill| pill.border_color(rgb(ring)))
            .text_color(rgb(0xffffff))
            .child(stack(room, 28., a, ink))
            .children(badge)
            .children(message)
            .on_click(cx.listener(|v, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                v.interact(cx);
                v.toggle_party_panel(cx);
            }));
        let place = row()
            .absolute()
            .left_0()
            .right_0()
            .top(px(m.bottom - 4.))
            .justify_center()
            .child(pill);
        Some(place.into_any_element())
    }

    /// `partyModal`.
    pub(crate) fn party_panel(&self, width: f32, cx: &Context<Self>) -> Div {
        let ink = Ink::of(cx);
        let Some(a) = self.desktop.as_ref() else {
            return div();
        };
        let room = &a.party.panel;
        let sheet = if width < 760. {
            width
        } else {
            (width - 24.).min(420.)
        };
        let chatting = room.active && a.party.panel_chat;
        let close = tr(cx, "compose_player_panel_close", "Close");
        let head = row()
            .flex_none()
            .justify_between()
            .gap(px(12.))
            .child(
                words(ink.size(24., 28.), ink.size(32., 36.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(tr(cx, "party_title", "Watch party")),
            )
            .child(caption_style::panel_button(
                "party-close",
                close,
                close,
                false,
                cx,
                |v, _| v.panel = None,
            ));
        let body = if chatting {
            let look = Look {
                card: ink.card,
                accent: ink.accent,
                on_accent: ink.on_accent,
                text: ink.text,
                secondary: ink.secondary,
                muted: ink.muted,
                behind: ink.elevated,
                player: true,
            };
            chat(Field::PlaybackPartyMessage, look, a, cx)
                .mt(px(16.))
                .mb(px(-8.))
                .into_any_element()
        } else {
            let content = if room.active {
                self.party_room_content(room, a, cx)
            } else {
                party_start(room, a, cx)
            };
            div()
                .id("party-body")
                .flex_1()
                .min_h_0()
                .mt(px(if room.active { 16. } else { 20. }))
                .overflow_y_scroll()
                .pb(px(24.))
                .child(content)
                .into_any_element()
        };
        let panel = div()
            .absolute()
            .right_0()
            .top_0()
            .h_full()
            .w(px(sheet))
            .occlude()
            .flex()
            .flex_col()
            .p(px(ink.size(24., 32.)))
            .when(width >= 760., |sheet| sheet.rounded_l(px(16.)))
            .bg(rgb(ink.elevated))
            .text_color(rgb(ink.text))
            .child(head)
            .children(room.active.then(|| self.party_tabs(chatting, a, cx)))
            .child(body);
        div()
            .absolute()
            .size_full()
            .child(panel)
            .children(self.party_question(room, a, cx))
    }

    fn party_tabs(&self, chatting: bool, a: &Desktop, cx: &Context<Self>) -> Div {
        let ink = Ink::of(cx);
        let ring = ink.focus;
        let tab = |id: &'static str, label: &'static str, chosen: bool, to_chat: bool| {
            row()
                .id(id)
                .role(Role::Tab)
                .aria_label(label)
                .aria_selected(chosen)
                .tab_index(0)
                .flex_1()
                .h_full()
                .justify_center()
                .gap(px(6.))
                .rounded(px(9.))
                .border_2()
                .border_color(rgba(0))
                .focus_visible(move |tab| tab.border_color(rgb(ring)))
                .cursor_pointer()
                .text_size(px(14.))
                .line_height(px(18.))
                .map(|tab| {
                    if chosen {
                        tab.bg(rgba(0xffffff1f))
                            .text_color(rgb(ink.text))
                            .font_weight(FontWeight::SEMIBOLD)
                    } else {
                        tab.hover(|tab| tab.bg(rgba(0xffffff0f)))
                            .text_color(rgb(ink.secondary))
                            .font_weight(FontWeight::MEDIUM)
                    }
                })
                .child(label)
                .on_click(cx.listener(move |v, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    v.interact(cx);
                    v.app().party.panel_chat = to_chat;
                    v.party_chat_shown();
                    cx.notify();
                }))
        };
        let count = a.party.state.chat.unread;
        let badge = (count > 0).then(|| {
            row()
                .min_w(px(18.))
                .h(px(18.))
                .px(px(5.))
                .justify_center()
                .rounded_full()
                .bg(rgb(ink.accent))
                .text_color(rgb(ink.on_accent))
                .text_size(px(11.))
                .font_weight(FontWeight::BOLD)
                .child(unread(count))
        });
        row()
            .flex_none()
            .h(px(40.))
            .mt(px(20.))
            .p(px(3.))
            .rounded(px(12.))
            .bg(rgb(ink.card))
            .child(tab(
                "party-tab-room",
                tr(cx, "party_tab_party", "Party"),
                !chatting,
                false,
            ))
            .child(tab("party-tab-talk", tr(cx, "party_tab_chat", "Chat"), chatting, true).children(badge))
    }

    fn party_room_content(&self, room: &Room, a: &Desktop, cx: &Context<Self>) -> Div {
        let ink = Ink::of(cx);
        let text = |key, english: &'static str| tr(cx, key, english).to_owned();
        let section = |line: &str| {
            div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .child(words(16., 24.).text_color(rgb(ink.text)).child(line.to_owned()))
        };
        let behind = (!room.behind_title.is_empty()).then(|| {
            let label = text("party_catch_up", "Catch up");
            section(&room.behind_title).child(wide("party-catch-up", label, Tone::Accent, cx, |v, _, _| {
                v.panel = None;
                v.press_party("partyCatchUp", false);
            }))
        });
        let host = room.is_host.then(|| {
            let note = (!room.share_note.is_empty()).then(|| {
                words(14., 20.)
                    .text_color(rgb(ink.muted))
                    .child(room.share_note.clone())
            });
            div()
                .flex()
                .flex_col()
                .child(switch(
                    "party-host-only",
                    tr(cx, "party_host_only_title", "Only you control playback"),
                    tr(cx, "party_host_only_description", ""),
                    room.host_only,
                    "partyHostOnly",
                    cx,
                ))
                .child(switch(
                    "party-sharing",
                    tr(cx, "party_share_title", "Share my stream"),
                    tr(cx, "party_share_description", ""),
                    room.sharing,
                    "partySharing",
                    cx,
                ))
                .children(note)
        });
        let locked = (!room.is_host && room.host_only).then(|| {
            row()
                .gap(px(10.))
                .text_size(px(14.))
                .line_height(px(20.))
                .text_color(rgb(ink.secondary))
                .child(icon("icon-lock", 16.).text_color(rgb(ink.secondary)))
                .child(tr(cx, "party_host_only_note", "Only the host controls playback"))
        });
        let elsewhere = (!room.now_watching.is_empty()).then(|| {
            let label = text("party_watch_with_party", "Watch with party");
            let switch = (!room.switch_label.is_empty()).then(|| {
                let label = room.switch_label.clone();
                wide("party-switch", label, Tone::Plain, cx, |v, window, cx| {
                    v.ask_party(Ask::Switch, window, cx)
                })
            });
            section(&room.now_watching)
                .child(wide("party-watch", label, Tone::Accent, cx, |v, _, _| {
                    v.panel = None;
                    v.press_party("partyWatch", false);
                }))
                .children(switch)
        });
        let leave = text("party_leave", "Leave party");
        let end = room.can_end.then(|| {
            let label = text("party_end", "End party");
            wide("party-end", label, Tone::Danger, cx, |v, window, cx| {
                v.ask_party(Ask::End, window, cx)
            })
        });
        div()
            .flex()
            .flex_col()
            .gap(px(20.))
            .children(behind)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(24.))
                    .child(party_code(room, a, cx))
                    .child(party_members(room, a, cx)),
            )
            .children(host)
            .children(locked)
            .children(elsewhere)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(wide("party-leave", leave, Tone::Plain, cx, |v, _, _| {
                        v.panel = None;
                        v.press_party("partyLeave", false);
                    }))
                    .children(end),
            )
    }

    /// `partyConfirm`.
    fn party_question(&self, room: &Room, a: &Desktop, cx: &Context<Self>) -> Option<Div> {
        let (ask, focus) = a.party.ask.as_ref()?;
        let ink = Ink::of(cx);
        let text = |key, english: &'static str| tr(cx, key, english).to_owned();
        let (title, message, yes, tone) = match ask {
            Ask::Remove { id, .. } => (
                room.members
                    .iter()
                    .find(|member| member.id == *id)?
                    .remove_title
                    .clone(),
                text("party_remove_message", ""),
                text("action_remove", "Remove"),
                Tone::Danger,
            ),
            Ask::End => (
                text("party_end_title", "End the party?"),
                text("party_end_message", ""),
                text("party_end", "End party"),
                Tone::Danger,
            ),
            Ask::Switch => (
                text("party_switch_title", "Switch the party?"),
                room.switch_message.clone(),
                text("party_switch_confirm", "Switch"),
                Tone::Accent,
            ),
        };
        let cancel = text("action_cancel", "Cancel");
        let card = div()
            .id("party-question")
            .track_focus(focus)
            .occlude()
            .w_full()
            .max_w(px(400.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .p(px(24.))
            .rounded(px(24.))
            .border_1()
            .border_color(rgb(LINE))
            .bg(rgb(ink.elevated))
            .child(
                words(20., 28.)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(ink.text))
                    .child(title),
            )
            .child(words(14., 20.).text_color(rgb(ink.secondary)).child(message))
            .child(
                div()
                    .flex()
                    .gap(px(10.))
                    .mt(px(8.))
                    .child(
                        wide("party-cancel", cancel, Tone::Plain, cx, |v, _, _| {
                            v.app().party.ask = None
                        })
                        .flex_1(),
                    )
                    .child(wide("party-confirm", yes, tone, cx, |v, _, cx| v.confirm_party(cx)).flex_1()),
            );
        Some(
            row()
                .absolute()
                .inset_0()
                .occlude()
                .justify_center()
                .p(px(24.))
                .bg(rgba(0x00000080))
                .child(card),
        )
    }

    /// The panel's own keys. Whatever is written goes to the chat and never to the player.
    pub(crate) fn party_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.panel != Some(Panel::Party) {
            return false;
        }
        let key = event.keystroke.key.as_str();
        let mods = event.keystroke.modifiers;
        if self.app().party.ask.is_some() {
            match key {
                "escape" => {
                    self.app().party.ask = None;
                    cx.notify();
                }
                "tab" if mods.shift => window.focus_prev(cx),
                "tab" => window.focus_next(cx),
                _ => return true,
            }
            cx.stop_propagation();
            return true;
        }
        let writing = self.app().fields.focus == Some(Field::PlaybackPartyMessage);
        if !writing || matches!(key, "escape" | "tab") {
            if key == "tab" {
                if mods.shift {
                    window.focus_prev(cx)
                } else {
                    window.focus_next(cx)
                }
                self.app().sync_tab_input(window);
                cx.stop_propagation();
                cx.notify();
                return true;
            }
            return false;
        }
        let field = Field::PlaybackPartyMessage;
        let command = mods.platform || mods.control;
        if self.app().fields.command(field, key, mods.shift, command, cx) {
            cx.stop_propagation();
            cx.notify();
        } else if key == "enter" {
            // What an input method still composes is not sent.
            if self.app().fields.marked.is_none() {
                if !event.is_held && !mods.modified() {
                    self.send_party_message(field);
                }
                cx.stop_propagation();
                cx.notify();
            }
        } else if key != "space" && event.keystroke.key_char.is_none() && !event.prefer_character_input {
            cx.stop_propagation();
        }
        // Letters still have to reach the field, and no shortcut may take them.
        true
    }
}

fn party_start(room: &Room, a: &Desktop, cx: &Context<Player>) -> Div {
    const SEAT: f32 = 56.;
    const STEP: f32 = SEAT * 0.72;
    let ink = Ink::of(cx);
    let seat = |n: f32| {
        open_seat(SEAT, ink.muted, ink.secondary)
            .absolute()
            .left(px(STEP * n))
            .top_0()
    };
    let seats = div()
        .relative()
        .w(px(SEAT + 2. * STEP))
        .h(px(SEAT))
        .mb(px(8.))
        .child(seat(2.))
        .child(seat(1.))
        .child(
            div()
                .absolute()
                .left(px(-3.))
                .top(px(-3.))
                .p(px(3.))
                .rounded_full()
                .bg(rgb(ink.elevated))
                .child(avatar(&room.profile, SEAT, tones(ink), a)),
        );
    let action = if room.start_note.is_empty() {
        let label = tr(cx, "party_start_action", "Start party").to_owned();
        let busy = room.busy;
        wide("party-start", label, Tone::Accent, cx, move |v, _, _| {
            if !busy {
                v.press_party("partyStart", false);
            }
        })
        .mt(px(8.))
        .when(busy, |button| {
            let color = rgb(ink.on_accent);
            let turning = loading_indicator(color, "party-start-busy", 18.);
            button.opacity(0.6).child(turning)
        })
        .into_any_element()
    } else {
        words(14., 20.)
            .text_color(rgb(ink.muted))
            .child(room.start_note.clone())
            .into_any_element()
    };
    div()
        .flex()
        .flex_col()
        .gap(px(14.))
        .child(seats)
        .child(
            words(24., 32.)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(ink.text))
                .child(tr(cx, "party_start_title", "Watch together")),
        )
        .child(
            words(14., 20.)
                .text_color(rgb(ink.secondary))
                .child(tr(cx, "party_start_description", "")),
        )
        .child(action)
        .child(
            words(12., 16.)
                .text_color(rgb(ink.muted))
                .child(tr(cx, "party_experimental", "")),
        )
}

fn party_code(room: &Room, a: &Desktop, cx: &Context<Player>) -> Div {
    let ink = Ink::of(cx);
    let label = |color: u32| {
        words(14., 20.)
            .flex_1()
            .min_w_0()
            .font_weight(FontWeight::MEDIUM)
            .text_color(rgb(color))
    };
    let status = if room.connected {
        label(ink.muted).child(tr(cx, "party_code_label", "Party code"))
    } else {
        let dot = div().size(px(8.)).flex_none().rounded_full().bg(rgb(ink.accent));
        let dot = if cx.reduce_motion() {
            dot.into_any_element()
        } else {
            let blink = Animation::new(Duration::from_millis(1_400)).repeat();
            let shown = |dot: Div, t: f32| dot.opacity(0.25 + 0.75 * (1. - 2. * t).abs());
            dot.with_animation("party-reconnecting", blink, shown)
                .into_any_element()
        };
        label(ink.accent)
            .flex()
            .items_center()
            .gap(px(8.))
            .child(dot)
            .child(tr(cx, "party_reconnecting", "Reconnecting…"))
    };
    let (glyph, color) = if a.party.just_copied() {
        ("icon-check", ink.accent)
    } else {
        ("icon-copy", ink.text)
    };
    let copy = tr(cx, "party_copy_invite", "Copy invite");
    let slot = |n: usize| {
        div()
            .flex_1()
            .h(px(48.))
            .flex()
            .flex_col()
            .items_center()
            .child(
                row()
                    .flex_1()
                    .justify_center()
                    .children(room.code.chars().nth(n).map(|letter| {
                        words(24., 32.)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(letter.to_string())
                    })),
            )
            .child(div().w_full().h(px(2.)).rounded_full().bg(rgb(ink.secondary)))
    };
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(row().gap(px(8.)).child(status).child(small(
            "party-copy",
            copy,
            glyph,
            color,
            cx,
            |v, _, cx| v.copy_party_invite(cx),
        )))
        .child(div().flex().gap(px(12.)).children((0..6).map(slot)))
}

fn party_members(room: &Room, a: &Desktop, cx: &Context<Player>) -> Div {
    let ink = Ink::of(cx);
    let dots = (0..room.max_members).map(|n| {
        let ground = if n < room.members.len() { ink.accent } else { LINE };
        div().w(px(14.)).h(px(4.)).rounded_full().bg(rgb(ground))
    });
    let head = row()
        .gap(px(8.))
        .pb(px(6.))
        .child(
            words(14., 20.)
                .flex_1()
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(ink.muted))
                .child(room.seats_label.clone()),
        )
        .child(div().flex().gap(px(5.)).children(dots));
    let rows = room.members.iter().enumerate().map(|(n, member)| {
        let tag = member.is_host.then(|| {
            words(12., 16.)
                .flex_none()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(ink.accent))
                .child(tr(cx, "party_host", "Host"))
        });
        let remove = member.can_remove.then(|| {
            let ask = Ask::Remove {
                id: member.id.clone(),
                name: member.name.clone(),
            };
            let label = tr(cx, "action_remove", "Remove");
            small(
                ("party-remove", n),
                label,
                "icon-remove",
                ink.muted,
                cx,
                move |v, window, cx| v.ask_party(ask.clone(), window, cx),
            )
        });
        let there = presence(&member.presence, member.id.clone(), 44., tones(ink), cx);
        row()
            .gap(px(14.))
            .py(px(8.))
            .child(avatar(member, 44., tones(ink), a).child(there))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        row()
                            .gap(px(8.))
                            .min_w_0()
                            .child(
                                words(16., 24.)
                                    .min_w_0()
                                    .truncate()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(member.name.clone()),
                            )
                            .children(tag),
                    )
                    .child(
                        words(12., 16.)
                            .truncate()
                            .text_color(rgb(ink.muted))
                            .child(member.status.clone()),
                    ),
            )
            .children(remove)
    });
    let ring = ink.focus;
    let open = (room.members.len() < room.max_members).then(|| {
        let label = tr(cx, "party_open_seat", "Open seat");
        row()
            .id("party-open-seat")
            .role(Role::Button)
            .aria_label(label)
            .tab_index(0)
            .mx(px(-2.))
            .gap(px(14.))
            .py(px(6.))
            .rounded(px(12.))
            .border_2()
            .border_color(rgba(0))
            .hover(|row| row.bg(rgba(0xffffff0f)))
            .focus_visible(move |row| row.border_color(rgb(ring)))
            .cursor_pointer()
            .child(open_seat(44., ink.muted, ink.secondary))
            .child(words(16., 24.).text_color(rgb(ink.secondary)).child(label))
            .on_click(cx.listener(|v, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                v.interact(cx);
                v.copy_party_invite(cx);
            }))
    });
    div().flex().flex_col().child(head).children(rows).children(open)
}
