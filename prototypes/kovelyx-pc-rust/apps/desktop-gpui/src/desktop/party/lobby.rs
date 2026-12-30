//! The page of Watch Party (`PartyView.svelte`): join with a code, the room with its members and its
//! chat, or the chat of a party this profile watches on another device.
use super::{
    Ask, Look, chat,
    face::{Tones, avatar, open_seat, presence},
    *,
};
use crate::locale::tr;
use gpui::{
    Animation, AnimationExt, AnyElement, Div, FontWeight, ObjectFit, Role, Stateful, div, prelude::*, px,
    relative, rgb, rgba,
};
use nuvio_gpui_party::{Party, Person, Presence, Preview, is_valid_party_code, normalize_party_code};

/// `BORDER_DEFAULT`.
const LINE: u32 = 0x252a2a;
const CODE: usize = 6;
/// How wide a title's logo is decoded.
const LOGO: u32 = 720;
/// What a joined room shows before its sources open.
const JOINED: Duration = Duration::from_millis(1_600);

/// What the page shows and what it asked for.
#[derive(Default)]
pub(super) struct Lobby {
    open: bool,
    /// It was opened without a code and without a room, so the chat of another device may show here.
    pub(super) linking: bool,
    joining: bool,
    chat: bool,
    preview: Option<Preview>,
    looking: bool,
    submitting: bool,
    error: Option<String>,
    /// The answer to an older code is not for this one.
    asked: u64,
    joined: Option<Party>,
    /// It was joined, and what it is follows.
    waiting: bool,
    timer: Option<gpui::Task<()>>,
}
impl Lobby {
    fn linked(&self, state: &State) -> bool {
        self.linking && (state.companion.link.is_some() || state.companion.error.is_some())
    }
    pub(super) fn shows_chat(&self, state: &State) -> bool {
        if self.linked(state) {
            state.companion.link.is_some()
        } else {
            self.chat && !self.joining && self.joined.is_none() && state.party.is_some()
        }
    }
}

impl Player {
    pub(in crate::desktop) fn open_party(&mut self, cx: &mut Context<Self>) {
        self.open_lobby(None, cx);
    }
    /// The official link shows the room. Joining it is up to the user.
    pub(in crate::desktop) fn open_party_invite(&mut self, code: String, cx: &mut Context<Self>) {
        self.open_lobby(Some(code), cx);
    }

    fn open_lobby(&mut self, code: Option<String>, cx: &mut Context<Self>) {
        let room = self.party_room();
        let a = self.app();
        if a.data.is_none() {
            return;
        }
        a.navigate(Page::Party, true);
        a.fields.party_code.clear();
        let current = a.party.state.party.as_ref();
        let target = code.as_deref().map(normalize_party_code);
        let target = target.filter(|code| {
            is_valid_party_code(code) && current.is_none_or(|party| !party.code.eq_ignore_ascii_case(code))
        });
        a.party.lobby = Lobby {
            open: true,
            linking: code.is_none() && current.is_none(),
            joining: current.is_none() || target.is_some(),
            ..Default::default()
        };
        let linking = a.party.lobby.linking;
        if let Some(room) = room {
            rt().spawn(async move {
                room.refresh().await;
                if linking {
                    room.link_companion().await;
                }
            });
        }
        // A code of a link is typed in, letter after letter; else the field waits for one.
        let type_in = cx.spawn(async move |this, cx| {
            let Some(target) = target else {
                cx.background_executor().timer(Duration::from_millis(650)).await;
                let _ = this.update(cx, |v, cx| {
                    let a = v.app();
                    if matches!(a.page, Page::Party) && a.party.lobby.joining && a.fields.focus.is_none() {
                        a.fields.focus_on(Field::PartyCode);
                        cx.notify();
                    }
                });
                return;
            };
            cx.background_executor().timer(Duration::from_millis(250)).await;
            for typed in 1..=target.len() {
                cx.background_executor().timer(Duration::from_millis(60)).await;
                let there = this.update(cx, |v, cx| {
                    v.app().fields.party_code = target[..typed].to_owned();
                    if typed == target.len() {
                        v.look_up_party(target.clone(), cx);
                    }
                    cx.notify();
                    matches!(v.app().page, Page::Party)
                });
                if !there.unwrap_or(false) {
                    return;
                }
            }
        });
        self.app().party.lobby.timer = Some(type_in);
        self.follow_lobby(cx);
        cx.notify();
    }

    /// What the page makes of news of the room.
    pub(super) fn follow_lobby(&mut self, cx: &mut Context<Self>) {
        let party = &mut self.app().party;
        let lobby = &mut party.lobby;
        if !lobby.open {
            return;
        }
        if party.state.chat.unread > 0 {
            lobby.chat = true;
        }
        if party.state.party.is_none() {
            lobby.joining |= lobby.joined.is_none();
        } else if lobby.waiting {
            self.party_joined(cx);
        }
    }

    /// `onCodeInput`.
    pub(in crate::desktop) fn party_code_edited(&mut self, cx: &mut Context<Self>) {
        let a = self.app();
        let code = normalize_party_code(&a.fields.party_code);
        let code: String = code.chars().take(CODE).collect();
        if a.fields.party_code != code {
            a.fields.party_code = code.clone();
            a.fields.focus_on(Field::PartyCode);
        }
        let lobby = &mut a.party.lobby;
        lobby.error = None;
        lobby.preview = None;
        lobby.looking = false;
        lobby.asked += 1;
        if is_valid_party_code(&code) {
            self.look_up_party(code, cx);
        }
        cx.notify();
    }

    fn look_up_party(&mut self, code: String, cx: &mut Context<Self>) {
        let Some(room) = self.party_room() else { return };
        let lobby = &mut self.app().party.lobby;
        lobby.asked += 1;
        lobby.looking = true;
        let asked = lobby.asked;
        let found = rt().spawn(async move { room.preview(code).await });
        cx.spawn(async move |this, cx| {
            let found = found.await.unwrap_or_default();
            let _ = this.update(cx, |v, cx| {
                let lobby = &mut v.app().party.lobby;
                if lobby.asked != asked {
                    return;
                }
                lobby.looking = false;
                match found.error.as_deref().map(failure) {
                    None if found.media.is_some() => {
                        if found.members >= found.max_members {
                            lobby.error = Some("party_full".into());
                        }
                        lobby.preview = Some(found);
                    }
                    // A failed look is no reason not to try.
                    None | Some("network") => {}
                    Some(why) => lobby.error = Some(why.into()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(in crate::desktop) fn join_party(&mut self, cx: &mut Context<Self>) {
        let Some(room) = self.party_room() else { return };
        let a = self.app();
        let code = a.fields.party_code.clone();
        if !can_join(a) || a.party.state.busy || a.party.lobby.submitting {
            return;
        }
        let lobby = &mut a.party.lobby;
        lobby.error = None;
        lobby.submitting = true;
        let joined = rt().spawn(async move { room.join(code).await });
        cx.spawn(async move |this, cx| {
            let joined = joined.await;
            let _ = this.update(cx, |v, cx| {
                let party = &mut v.app().party;
                party.lobby.submitting = false;
                match joined.unwrap_or_else(|_| Err("network".into())) {
                    Ok(()) if party.state.party.is_some() => v.party_joined(cx),
                    Ok(()) => party.lobby.waiting = true,
                    Err(why) => party.lobby.error = Some(why),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn party_joined(&mut self, cx: &mut Context<Self>) {
        let party = &mut self.app().party;
        party.lobby.waiting = false;
        party.lobby.joining = false;
        party.lobby.joined = party.state.party.clone();
        let shown = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(JOINED).await;
            let _ = this.update(cx, |v, cx| {
                if v.app().party.lobby.joined.take().is_some() && matches!(v.app().page, Page::Party) {
                    v.watch_party_title(cx);
                }
            });
        });
        self.app().party.lobby.timer = Some(shown);
        cx.notify();
    }
}

/// `previewFailure`.
fn failure(code: &str) -> &'static str {
    match code {
        "party_not_found" => "party_not_found",
        "party_full" => "party_full",
        "removed" | "not_member" => "removed",
        "party_ended" => "party_ended",
        "rate_limited" => "rate_limited",
        "unavailable" => "unavailable",
        _ => "network",
    }
}

/// Why nobody can join from here, whatever the code.
fn blocked(a: &Desktop) -> Option<&'static str> {
    let party = &a.party;
    if party.room.is_none() {
        Some("sign_in_required")
    } else if !party.heard {
        None
    } else if !party.state.available {
        Some("unavailable")
    } else if !party.state.can_use {
        Some("sign_in_required")
    } else {
        None
    }
}

fn can_join(a: &Desktop) -> bool {
    let error = a.party.lobby.error.as_deref();
    let refused = ["party_not_found", "removed", "rate_limited", "party_full"];
    is_valid_party_code(&a.fields.party_code)
        && blocked(a).is_none()
        && !error.is_some_and(|error| refused.contains(&error))
}

fn words(size: f32, line: f32) -> Div {
    div().lines(size * 1.08, line * 1.08)
}

fn tones(a: &Desktop) -> Tones {
    let palette = shell::colors(a);
    Tones {
        card: palette.background_card.to_rgb_u32(),
        accent: palette.secondary.to_rgb_u32(),
        muted: dialog::MUTED,
        behind: palette.background.to_rgb_u32(),
    }
}

/// `presenceState` and `behindLabel`: how somebody watches, and in words.
fn watching(party: &Party, member: &Person, cx: &App) -> (&'static str, String) {
    let own = Presence {
        status: "browsing".into(),
        ..Default::default()
    };
    let there = party.presence.get(&member.id);
    let there = there.or((member.id == party.member_id).then_some(&own));
    let say = |key, english: &'static str| tr(cx, key, english).to_owned();
    let Some(there) = there else {
        return ("offline", say("party_status_offline", "Offline"));
    };
    if there.media_key.as_deref() != Some(party.media_key.as_str()) {
        let text = if there.status == "browsing" {
            say("party_status_choosing", "Choosing a source")
        } else {
            say("party_status_elsewhere", "Watching something else")
        };
        return ("away", text);
    }
    match there.status.as_str() {
        "ready" => ("watching", say("party_status_ready", "Watching")),
        "behind" => {
            let by = clock(there.behind_ms.unwrap_or(0));
            ("away", said(cx, "party_behind", &[&by]))
        }
        "buffering" => ("busy", say("party_status_buffering", "Buffering")),
        "loading" => ("busy", say("party_status_loading", "Loading")),
        _ => ("away", say("party_status_choosing", "Choosing a source")),
    }
}

/// `PartyMediaHeader`.
fn media_header(media: &PartyMedia, centered: bool, a: &Desktop, cx: &App) -> Div {
    let logo = media.logo.as_deref().map(str::trim).filter(|url| !url.is_empty());
    let cache = a.data.as_ref().and_then(|data| data.images.clone());
    // Without a picture the name is there instead.
    let there = |url: &&str| a.artwork.variant_outcome(url, LOGO) != Some(false);
    let logo = logo.filter(there).zip(cache).map(|(url, cache)| {
        let picture = a.artwork.fitted_corners(
            cache,
            url.to_owned(),
            LOGO,
            px(0.).into(),
            if centered {
                ObjectFit::Contain
            } else {
                ObjectFit::ScaleDown
            },
        );
        div()
            .w(relative(0.7))
            .max_w(px(360.))
            .h(px(80.))
            .child(picture.size_full())
            .into_any_element()
    });
    let name = || {
        let name = media.title.trim();
        (!name.is_empty()).then(|| {
            words(22., 28.)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(dialog::TEXT))
                .child(name.to_owned())
                .into_any_element()
        })
    };
    let episode = episode_label(media, cx).map(|episode| {
        words(14., 20.)
            .font_weight(FontWeight::MEDIUM)
            .text_color(rgb(dialog::TEXT_SECONDARY))
            .child(episode)
    });
    let about = media.description.as_deref().map(str::trim);
    let about = about.filter(|about| !about.is_empty()).map(|about| {
        words(14., 20.)
            .text_color(rgb(dialog::TEXT_SECONDARY))
            .line_clamp(3)
            .child(about.to_owned())
    });
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(10.))
        .when(centered, |header| header.items_center().text_center())
        .children(logo.or_else(name))
        .children(episode)
        .children(about)
}

/// The letters of a code over their lines. `active` is where the next one goes.
fn slots(code: &str, active: Option<usize>, a: &Desktop, cx: &App) -> Div {
    let accent = parts::accent(a);
    let still = cx.reduce_motion();
    let slot = |n: usize| {
        let letter = code.chars().nth(n);
        let here = active == Some(n);
        let line = match (letter, here) {
            (_, true) => accent,
            (Some(_), _) => dialog::TEXT_SECONDARY,
            _ => LINE,
        };
        let caret = (here && letter.is_none()).then(|| {
            let caret = div().w(px(2.)).h(px(26.)).bg(rgb(accent));
            if still {
                return caret.into_any_element();
            }
            let blink = Animation::new(Duration::from_millis(1_040)).repeat();
            let shown = |caret: Div, t: f32| caret.opacity((1. - 2. * t).abs());
            caret
                .with_animation("party-caret", blink, shown)
                .into_any_element()
        });
        div()
            .relative()
            .flex_1()
            .h(px(64.))
            .flex()
            .items_center()
            .justify_center()
            .children(letter.map(|letter| {
                words(28., 34.)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(dialog::TEXT))
                    .child(letter.to_string())
            }))
            .children(caret)
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .h(px(if here { 3. } else { 2. }))
                    .rounded_full()
                    .bg(rgb(line)),
            )
    };
    div().w_full().flex().gap(px(12.)).children((0..CODE).map(slot))
}

/// `PartyJoin`.
fn join(a: &Desktop, cx: &Context<Player>) -> Div {
    let (state, lobby) = (&a.party.state, &a.party.lobby);
    let tones = tones(a);
    let top = match lobby
        .preview
        .as_ref()
        .and_then(|preview| Some((preview, preview.media.as_ref()?)))
    {
        Some((preview, media)) => {
            let seats = said_numbers(cx, preview.members, preview.max_members);
            let host = preview.host.as_ref().map(|host| {
                let by = said(cx, "party_hosted_by", &[&host.display_name]);
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(avatar(host, 28., tones, a))
                    .child(words(14., 20.).text_color(rgb(dialog::TEXT_SECONDARY)).child(by))
            });
            div()
                .w_full()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(16.))
                .py(px(8.))
                .child(media_header(media, true, a, cx))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .justify_center()
                        .gap(px(8.))
                        .children(host)
                        .child(words(12., 16.).text_color(rgb(dialog::MUTED)).child(seats)),
                )
        }
        None => {
            const SEAT: f32 = 72.;
            const STEP: f32 = SEAT * 0.72;
            let nobody = Person::default();
            let own = state.profile.as_ref().unwrap_or(&nobody);
            let seat = |n: f32| {
                open_seat(SEAT, dialog::MUTED, dialog::TEXT_SECONDARY)
                    .absolute()
                    .left(px(STEP * n))
                    .top_0()
            };
            let seats = div()
                .relative()
                .w(px(SEAT + 2. * STEP))
                .h(px(SEAT))
                .my(px(12.))
                .child(seat(2.))
                .child(seat(1.))
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .size(px(SEAT))
                        .rounded_full()
                        .bg(rgb(tones.behind))
                        .child(avatar(own, SEAT, tones, a))
                        .child(
                            div()
                                .absolute()
                                .inset_0()
                                .rounded_full()
                                .border_3()
                                .border_color(rgb(tones.behind)),
                        ),
                );
            div()
                .w_full()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(16.))
                .text_center()
                .child(seats)
                .child(
                    words(28., 36.)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(dialog::TEXT))
                        .child(tr(cx, "party_join_title", "Join a party")),
                )
                .child(words(15., 22.).text_color(rgb(dialog::TEXT_SECONDARY)).child(tr(
                    cx,
                    "party_join_description",
                    "",
                )))
        }
    };
    let stopped = blocked(a);
    let code = &a.fields.party_code;
    let focused = a.fields.focus == Some(Field::PartyCode) && stopped.is_none();
    let active = focused.then(|| code.chars().count().min(CODE - 1));
    let label = tr(cx, "party_code_label", "Party code");
    // What is written stays in a field of its own, over the letters that show it.
    let input = (stopped.is_none() && !state.busy).then(|| {
        view::input(Field::PartyCode, "party-code", label, a, cx)
            .absolute()
            .inset_0()
            .size_full()
            .max_w_full()
            .opacity(0.)
    });
    let field = div()
        .relative()
        .w_full()
        .pt(px(8.))
        .child(slots(code, active, a, cx))
        .children(input);
    let error = stopped.or(lobby.error.as_deref()).map(|why| {
        words(14., 20.)
            .text_center()
            .text_color(rgb(parts::ERROR))
            .child(error_text(why, cx))
    });
    let waits = state.busy || lobby.looking || lobby.submitting;
    let action = tr(cx, "party_join_action", "Join party");
    let enabled = can_join(a) && !waits;
    let button = parts::primary("party-join", action, enabled, a, cx, |v, cx| v.join_party(cx)).when(
        waits,
        |button| {
            let ink = rgb(shell::colors(a).on_secondary.to_rgb_u32());
            let turning = toast::indicator_in(ink, "party-join-busy", 18., Duration::ZERO);
            button.child(turning.ml(px(10.)))
        },
    );
    let small = |text: &'static str| {
        words(12., 16.)
            .text_center()
            .text_color(rgb(dialog::MUTED))
            .child(text)
    };
    let hint = lobby
        .preview
        .is_none()
        .then(|| small(tr(cx, "party_host_hint", "")));
    div()
        .w_full()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(16.))
        .pt(px(8.))
        .pb(px(24.))
        .child(top)
        .child(field)
        .child(div().w_full().children(error))
        .child(button)
        .child(small(tr(cx, "party_experimental", "")))
        .children(hint)
}

/// `party_seats`: how many are there, of how many.
fn said_numbers(cx: &App, members: usize, most: usize) -> String {
    let numbers = [Arg::Number(members as i32), Arg::Number(most as i32)];
    text(cx, "party_seats", "%1$d of %2$d", &numbers)
}

/// The room's code, which its button copies as an invitation.
fn code(party: &Party, a: &Desktop, cx: &Context<Player>) -> Div {
    let accent = parts::accent(a);
    let card = shell::colors(a).background_card.to_rgb_u32();
    let still = cx.reduce_motion();
    let status = if party.connected {
        words(14., 20.)
            .font_weight(FontWeight::MEDIUM)
            .text_color(rgb(dialog::MUTED))
            .child(tr(cx, "party_code_label", "Party code"))
    } else {
        let dot = div().size(px(8.)).rounded_full().bg(rgb(accent));
        let blink = Animation::new(Duration::from_millis(2_800)).repeat();
        let shown = |dot: Div, t: f32| dot.opacity(0.25 + 0.75 * (1. - 2. * t).abs());
        words(14., 20.)
            .flex()
            .items_center()
            .gap(px(8.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(rgb(accent))
            .child(if still {
                dot.into_any_element()
            } else {
                dot.with_animation("party-reconnecting", blink, shown)
                    .into_any_element()
            })
            .child(tr(cx, "party_reconnecting", "Reconnecting…"))
    };
    let copied = a.party.just_copied();
    let (glyph, ink) = if copied {
        ("material:check", accent)
    } else {
        ("material:contentCopy", dialog::TEXT)
    };
    let copy = parts::small_icon(
        "party-copy",
        tr(cx, "party_copy_invite", "Copy invite"),
        glyph,
        ink,
        cx,
        |v, cx| v.copy_party_invite(cx),
    );
    let letters = party.code.chars().filter(char::is_ascii_alphanumeric).take(CODE);
    let slots = letters.map(|letter| {
        div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(8.))
            .pt(px(12.))
            .pb(px(8.))
            .rounded(px(12.))
            .bg(rgb(card))
            .child(
                words(24., 28.)
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(dialog::TEXT))
                    .child(letter.to_string()),
            )
            .child(
                div()
                    .w(px(18.))
                    .h(px(2.))
                    .rounded_full()
                    .bg(rgb(accent))
                    .opacity(0.55),
            )
    });
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(status)
                .child(copy),
        )
        .child(div().flex().gap(px(8.)).children(slots))
}

fn members(party: &Party, a: &Desktop, cx: &Context<Player>) -> Div {
    let accent = parts::accent(a);
    let tones = tones(a);
    let dots = (0..party.max_members).map(|n| {
        let ground = if n < party.members.len() { accent } else { LINE };
        div().w(px(14.)).h(px(4.)).rounded_full().bg(rgb(ground))
    });
    let head = div()
        .flex()
        .items_center()
        .justify_between()
        .pb(px(6.))
        .child(
            words(14., 20.)
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(dialog::MUTED))
                .child(said_numbers(cx, party.members.len(), party.max_members)),
        )
        .child(div().flex().gap(px(5.)).children(dots));
    let rows = party.members.iter().enumerate().map(|(n, member)| {
        let own = member.id == party.member_id;
        let (kind, status) = watching(party, member, cx);
        let name = if own {
            format!("{} ({})", member.display_name, tr(cx, "party_you", "you"))
        } else {
            member.display_name.clone()
        };
        let host = party.host_member_id.as_ref() == Some(&member.id);
        let tag = host.then(|| {
            words(12., 16.)
                .flex_none()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(accent))
                .child(tr(cx, "party_host", "Host"))
        });
        let remove = (party.is_host && !own).then(|| {
            let ask = Ask::Remove {
                id: member.id.clone(),
                name: member.display_name.clone(),
            };
            let label = tr(cx, "action_remove", "Remove");
            // The question needs the window for its focus.
            parts::small_icon(
                ("party-remove", n),
                label,
                "material:roundedClose",
                dialog::MUTED,
                cx,
                move |v, cx| {
                    let (ask, window) = (ask.clone(), v.main_window);
                    let player = cx.weak_entity();
                    cx.defer(move |cx| {
                        let _ = window.update(cx, |_, window, cx| {
                            player.update(cx, |v, cx| v.ask_party(ask, window, cx))
                        });
                    });
                },
            )
        });
        div()
            .flex()
            .items_center()
            .gap(px(14.))
            .py(px(8.))
            .child(avatar(member, 44., tones, a).child(presence(kind, member.id.clone(), 44., tones, cx)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .min_w_0()
                            .child(
                                words(16., 22.)
                                    .min_w_0()
                                    .truncate()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(dialog::TEXT))
                                    .child(name),
                            )
                            .children(tag),
                    )
                    .child(words(12., 16.).text_color(rgb(dialog::MUTED)).child(status)),
            )
            .children(remove)
    });
    let open = (party.members.len() < party.max_members).then(|| {
        let label = tr(cx, "party_open_seat", "Open seat");
        parts::press("party-open-seat", label, cx, |v, cx| v.copy_party_invite(cx))
            .mx(px(-2.))
            .flex()
            .items_center()
            .gap(px(14.))
            .py(px(6.))
            .rounded(px(12.))
            .hover(|row| row.bg(rgba(0xf5f7f814)))
            .child(open_seat(44., dialog::MUTED, dialog::TEXT_SECONDARY))
            .child(
                words(16., 24.)
                    .text_color(rgb(dialog::TEXT_SECONDARY))
                    .child(label),
            )
    });
    div().flex().flex_col().child(head).children(rows).children(open)
}

/// `PartyTabs`.
fn tabs(chat: bool, unread: usize, a: &Desktop, cx: &Context<Player>) -> Div {
    let palette = shell::colors(a);
    let (accent, on_accent) = (palette.secondary.to_rgb_u32(), palette.on_secondary.to_rgb_u32());
    let tab = |id: &'static str, label: &'static str, chosen: bool, to_chat: bool| -> Stateful<Div> {
        parts::press(id, label, cx, move |v, cx| {
            v.app().party.lobby.chat = to_chat;
            if to_chat {
                v.app().fields.focus_on(Field::PartyMessage);
            }
            cx.notify();
        })
        .role(Role::Tab)
        .aria_selected(chosen)
        .flex_1()
        .h_full()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .rounded_full()
        .when(chosen, |tab| tab.bg(rgba(accent << 8 | 36)))
        .text_size(px(15.12))
        .line_height(px(20.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(if chosen {
            dialog::TEXT
        } else {
            dialog::TEXT_SECONDARY
        }))
        .child(label)
    };
    let badge = (unread > 0).then(|| {
        words(11., 11.)
            .boxed()
            .min_w(px(18.))
            .h(px(18.))
            .px(px(5.))
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .bg(rgb(accent))
            .text_color(rgb(on_accent))
            .font_weight(FontWeight::BOLD)
            .child(if unread > 9 {
                "9+".into()
            } else {
                unread.to_string()
            })
    });
    div()
        .w_full()
        .flex_none()
        .h(px(44.))
        .p(px(4.))
        .flex()
        .rounded_full()
        .bg(rgb(palette.background_card.to_rgb_u32()))
        .child(tab("party-tab", tr(cx, "party_tab_party", "Party"), !chat, false))
        .child(tab("party-tab-chat", tr(cx, "party_tab_chat", "Chat"), chat, true).children(badge))
}

fn look(a: &Desktop) -> Look {
    let palette = shell::colors(a);
    Look {
        card: palette.background_card.to_rgb_u32(),
        accent: palette.secondary.to_rgb_u32(),
        on_accent: palette.on_secondary.to_rgb_u32(),
        text: dialog::TEXT,
        secondary: dialog::TEXT_SECONDARY,
        muted: dialog::MUTED,
        behind: palette.background.to_rgb_u32(),
        player: false,
    }
}

fn overview(party: &Party, a: &Desktop, window: &Window, cx: &Context<Player>) -> Div {
    let settings = party.is_host.then(|| {
        let (host_only, sharing) = (party.host_only, party.sharing);
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(parts::switch(
                "party-host-only",
                tr(cx, "party_host_only_title", "Only you control playback"),
                tr(cx, "party_host_only_description", ""),
                host_only,
                a,
                cx,
                move |v, _| {
                    if let Some(room) = v.party_room() {
                        rt().spawn(async move { room.set_host_only(!host_only).await });
                    }
                },
            ))
            .child(parts::switch(
                "party-sharing",
                tr(cx, "party_share_title", "Share my stream"),
                tr(cx, "party_share_description", ""),
                sharing,
                a,
                cx,
                move |v, _| {
                    if let Some(room) = v.party_room() {
                        rt().spawn(async move { room.set_sharing(!sharing).await });
                    }
                },
            ))
    });
    let note = (!party.is_host && party.host_only).then(|| {
        words(13., 18.)
            .flex()
            .items_center()
            .gap(px(10.))
            .text_color(rgb(dialog::MUTED))
            .child(parts::icon("material:lock", 18., dialog::MUTED))
            .child(tr(cx, "party_host_only_note", "Only the host controls playback"))
    });
    let mut actions = vec![
        dialog::Button::accent(
            tr(cx, "party_watch_with_party", "Watch with party"),
            |v, _, cx| v.watch_party_title(cx),
        ),
        dialog::Button::plain(tr(cx, "party_leave", "Leave party"), |v, _, _| {
            if let Some(room) = v.party_room() {
                rt().spawn(async move { room.leave().await });
            }
        }),
    ];
    if party.is_host && party.members.len() > 1 {
        actions.push(dialog::Button::danger(
            tr(cx, "party_end", "End party"),
            |v, window, cx| v.ask_party(Ask::End, window, cx),
        ));
    }
    let _ = window;
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(24.))
        .pt(px(8.))
        .pb(px(32.))
        .child(media_header(&party.media, false, a, cx))
        .child(code(party, a, cx))
        .child(members(party, a, cx))
        .children(settings)
        .children(note)
        .child(
            dialog::buttons("party", actions, a, cx)
                .w_full()
                .flex()
                .flex_col()
                .gap(px(10.)),
        )
}

fn joined(party: &Party, a: &Desktop, cx: &Context<Player>) -> Div {
    let tones = tones(a);
    let faces = party.members.iter().take(3).enumerate();
    let faces = faces.map(|(n, member)| {
        let face = avatar(member, 48., tones, a);
        if n > 0 { face.ml(px(-14.)) } else { face }
    });
    let host = party.host().map(|host| {
        words(14., 20.)
            .flex()
            .items_center()
            .gap(px(8.))
            .text_color(rgb(dialog::TEXT_SECONDARY))
            .child(avatar(host, 24., tones, a))
            .child(said(cx, "party_hosted_by", &[&host.display_name]))
    });
    div()
        .w_full()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(16.))
        .pt(px(24.))
        .text_center()
        .child(div().flex().justify_center().children(faces))
        .child(
            words(24., 32.)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(dialog::TEXT))
                .child(tr(cx, "party_joined_title", "You're in")),
        )
        .children(host)
        .child(
            div()
                .w_full()
                .mt(px(16.))
                .child(media_header(&party.media, true, a, cx)),
        )
}

/// The chat of the party this profile watches on another device.
fn companion(a: &Desktop, cx: &Context<Player>) -> Div {
    let companion = &a.party.state.companion;
    let Some(link) = &companion.link else {
        let why = match companion.error.as_deref() {
            Some("seat_left") => tr(cx, "party_companion_seat_left", ""),
            _ => tr(cx, "party_error_ended", "This party has ended"),
        };
        let back = tr(cx, "action_back", "Back");
        let back = dialog::Button::plain(back, |v, _, cx| v.back_screen(cx));
        return div()
            .w_full()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(16.))
            .pb(px(64.))
            .text_center()
            .child(parts::icon("material:linkOff", 36., dialog::MUTED))
            .child(
                words(16., 22.)
                    .max_w(px(360.))
                    .text_color(rgb(dialog::TEXT))
                    .child(why),
            )
            .child(dialog::buttons("party-back", vec![back], a, cx).flex());
    };
    let seat = link.members.iter().find(|member| member.id == link.member_id);
    let name = seat.map_or("", |seat| seat.display_name.as_str());
    let about = if link.reconnecting {
        tr(cx, "party_reconnecting", "Reconnecting…").to_owned()
    } else {
        display_title(&link.media, cx)
    };
    let ink = if link.reconnecting {
        parts::accent(a)
    } else {
        dialog::MUTED
    };
    let head = div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(12.))
        .pt(px(8.))
        .pb(px(16.))
        .children(seat.map(|seat| avatar(seat, 40., tones(a), a)))
        .child(
            div()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    words(14., 20.)
                        .truncate()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(dialog::TEXT))
                        .child(said(cx, "party_companion_chatting_as", &[name])),
                )
                .child(words(12., 16.).truncate().text_color(rgb(ink)).child(about)),
        );
    div()
        .w_full()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .child(head)
        .child(chat(Field::PartyMessage, look(a), a, cx))
}

pub(in crate::desktop) fn render(a: &Desktop, window: &Window, cx: &Context<Player>) -> Div {
    let (state, lobby) = (&a.party.state, &a.party.lobby);
    let title = tr(cx, "party_title", "Watch Party");
    let head = library::screen_header(title, None, a, window, cx);
    let whole = |body: Div| {
        // The chat scrolls by itself, and what is under it stays.
        let body = body.max_w(px(520.));
        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .justify_center()
            .px(px(16.))
            .pt(px(16.))
            .child(body)
            .into_any_element()
    };
    let scrolled = |body: Div| -> AnyElement {
        let scroll = a.panes.handle("party");
        let bar = scrollbar::vertical("party-bar", &scroll, scrollbar::Tone::themed(a));
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(
                div()
                    .id("party-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&scroll)
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .justify_center()
                            .px(px(16.))
                            .pt(px(16.))
                            .child(body.max_w(px(520.))),
                    ),
            )
            .child(bar)
            .into_any_element()
    };
    let column = || div().w_full().h_full().min_h_0().flex().flex_col();
    let body = if lobby.linked(state) {
        whole(column().child(companion(a, cx)))
    } else if let Some(party) = &lobby.joined {
        scrolled(joined(party, a, cx))
    } else if let Some(party) = state.party.as_ref().filter(|_| !lobby.joining) {
        let tabs = tabs(lobby.chat, state.chat.unread, a, cx);
        if lobby.chat {
            whole(
                column()
                    .child(tabs)
                    .child(chat(Field::PartyMessage, look(a), a, cx)),
            )
        } else {
            let content = overview(party, a, window, cx);
            scrolled(div().w_full().flex().flex_col().child(tabs).child(content))
        }
    } else {
        scrolled(join(a, cx))
    };
    div()
        .size_full()
        .min_h_0()
        .flex()
        .flex_col()
        .child(head)
        .child(body)
}

/// Removing somebody, or ending the party for everybody.
pub(in crate::desktop) fn overlay(
    a: &Desktop,
    window: &Window,
    cx: &Context<Player>,
) -> Option<Stateful<Div>> {
    let (ask, focus) = a.party.ask.as_ref()?;
    if !matches!(a.page, Page::Party) {
        return None;
    }
    let (title, message, yes) = match ask {
        Ask::Remove { name, .. } => (
            said(cx, "party_remove_title", &[name]),
            tr(cx, "party_remove_message", ""),
            tr(cx, "action_remove", "Remove"),
        ),
        Ask::End => (
            tr(cx, "party_end_title", "End the party?").to_owned(),
            tr(cx, "party_end_message", ""),
            tr(cx, "party_end", "End party"),
        ),
        Ask::Switch => return None,
    };
    let close = |v: &mut Player, _: &mut Window, cx: &mut Context<Player>| {
        v.app().party.ask = None;
        cx.notify();
    };
    let question = dialog::Panel {
        id: "party-question",
        title: title.into(),
        text: Some(message.into_any_element()),
        body: None,
        buttons: vec![
            dialog::Button::plain(tr(cx, "action_cancel", "Cancel"), close),
            dialog::Button::danger(yes, |v, _, cx| v.confirm_party(cx)),
        ],
    };
    Some(dialog::panel(question, focus, close, a, window, cx))
}
