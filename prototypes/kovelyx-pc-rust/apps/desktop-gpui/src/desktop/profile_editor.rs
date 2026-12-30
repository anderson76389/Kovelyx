//! A profile of the account, or the one of this device: its name, picture, background and PIN
//! (`ProfileEditScreen`).
use super::{
    art::Plays,
    parts::{card, field, icon, note, press, primary, switch, words},
    *,
};
use crate::{
    locale::tr,
    locale_format::{Arg, text},
    services::profiles::{Look, Picture},
};
use gpui::{
    AnyElement, Div, FocusHandle, FontWeight, ObjectFit, Role, ScrollHandle, div, linear_color_stop,
    linear_gradient, prelude::*, px, rgb, rgba,
};
use nuvio_sync::{NuvioProfile, ProfileCreationResult, ProfileDraft, normalized_avatar_url};

const DANGER: u32 = 0xe36a8a;
/// `PROFILE_COLORS`.
const COLORS: [&str; 16] = [
    "#1E88E5", "#E53935", "#43A047", "#FB8C00", "#8E24AA", "#00ACC1", "#F4511E", "#3949AB", "#C0CA33",
    "#D81B60", "#00897B", "#5E35B1", "#7CB342", "#039BE5", "#FFB300", "#6D4C41",
];

/// What the open editor knows besides the draft and the texts.
#[derive(Default)]
pub(super) struct Form {
    /// The profile as it was saved, unless it is a new one.
    profile: Option<NuvioProfile>,
    scroll: ScrollHandle,
    /// Why a new profile could not be made.
    error: Option<&'static str>,
    pin: Option<Pin>,
    deleting: Option<FocusHandle>,
}
/// The PIN that is being set, or the one that is needed to take it away.
struct Pin {
    clears: bool,
    digits: String,
    error: Option<String>,
    checking: bool,
    focus: FocusHandle,
}

/// `parseHexColor`.
pub(super) fn color(hex: &str) -> u32 {
    let hex = hex.trim().trim_start_matches('#');
    let hex = if hex.len() == 8 { hex.get(2..) } else { Some(hex) };
    let known = hex.filter(|hex| hex.len() == 6);
    let known = known.and_then(|hex| u32::from_str_radix(hex, 16).ok());
    known.unwrap_or(0x1e88e5)
}

/// A picture that fills its place.
pub(super) fn picture(picture: &Picture, edge: u32, radius: f32, a: &Desktop) -> Option<AnyElement> {
    Some(match picture {
        Picture::Link(link) => {
            let open = a.data.as_ref().and_then(|data| data.images.clone());
            let images = a.looks.images.clone().or(open)?;
            let art = a.artwork.playing(Plays::Always);
            let picture = art.panel(images, link.clone(), edge, radius);
            picture.size_full().into_any_element()
        }
        Picture::File(file) => {
            let picture = gpui::img(file.clone()).size_full().rounded(px(radius));
            picture.object_fit(ObjectFit::Cover).into_any_element()
        }
    })
}

/// The colour of a profile, the one behind its picture, and that picture.
pub(super) fn face(
    profile: &NuvioProfile,
    edge: u32,
    radius: f32,
    a: &Desktop,
) -> (u32, u32, Option<AnyElement>) {
    let shade = color(&profile.avatar_color_hex);
    let avatar = a.looks.avatar(profile.avatar_id.as_deref());
    let ground = avatar.and_then(|avatar| avatar.color.as_deref());
    let shown = a.looks.picture(profile);
    let shown = shown.and_then(|shown| picture(&shown, edge, radius, a));
    (shade, ground.map_or(shade, color), shown)
}

/// The avatar the draft has, which a link of its own takes the place of. A new profile starts
/// with the first one.
fn chosen<'a>(draft: &ProfileDraft, a: &'a Desktop) -> Option<&'a Look> {
    if !a.fields.profile_avatar.trim().is_empty() {
        return None;
    }
    match (&draft.avatar_id, draft.profile_index) {
        (None, None) => a.looks.avatars.first(),
        (id, _) => a.looks.avatar(id.as_deref()),
    }
}
/// The link in the field, or `Err` when it is none.
fn own_link(a: &Desktop) -> std::result::Result<Option<String>, ()> {
    let link = a.fields.profile_avatar.trim();
    if link.is_empty() {
        return Ok(None);
    }
    normalized_avatar_url(Some(link)).map(Some).ok_or(())
}

impl Player {
    /// Reads what the profiles of the account can look like. What was read before stays until then.
    pub(super) fn read_looks(&mut self, cx: &mut Context<Self>) {
        use crate::services::profiles::{self, Looks, Update};
        let Some(account) = self.cloud() else { return };
        let cold = self.app().looks.tier.is_none() && matches!(self.app().page, Page::Profiles(_));
        self.app().looks_task = Some(cx.spawn(async move |this, cx| {
            // A fast restore can beat the startup preload. Never wait for an RPC to
            // show an existing file, even in this case.
            if cold {
                let reader = account.clone();
                let read = rt().spawn(async move {
                    let (db, state) = Looks::snapshot(&reader).await?;
                    Some(Looks::cached(&db, &state))
                });
                if let Ok(Some(looks)) = read.await
                    && looks.tier.is_some()
                {
                    let _ = this.update(cx, |v, cx| {
                        v.app().looks = looks;
                        cx.notify();
                    });
                }
            }
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
            rt().spawn(profiles::follow(account, tx));
            while let Some(update) = rx.recv().await {
                if this
                    .update(cx, |v, cx| {
                        let membership = matches!(update, Update::Access(_));
                        v.app().looks.apply(update);
                        if membership {
                            v.membership_changed(cx);
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        }));
    }

    /// Opens a new profile, or the one that is in use.
    pub(super) fn profile_editor(&mut self, new: bool, cx: &mut Context<Self>) {
        if !matches!(self.app().host, Some(Host::Local(_))) {
            let open = self.app().data.as_ref().map(|data| data.profile);
            if new || open.is_some() {
                self.edit_profile(open.filter(|_| !new), cx);
            }
            return;
        }
        if new || self.app().loading {
            return;
        }
        let Some(data) = self.app().data.clone() else {
            return;
        };
        let read = async move { data.local_profile_identity() };
        self.job(read, cx, |v, identity, cx| {
            let draft = ProfileDraft {
                profile_index: Some(1),
                avatar_color_hex: identity.editor_color(),
                name: identity.name,
                avatar_id: None,
                avatar_url: None,
                profile_background_id: None,
                profile_background_url: None,
                uses_primary_addons: false,
            };
            v.show_editor_of(draft, None, cx);
        });
    }

    /// Opens a profile of the account, or a new one.
    pub(super) fn edit_profile(&mut self, index: Option<i32>, cx: &mut Context<Self>) {
        let Some(account) = self.cloud() else { return };
        let read = async move {
            let state = account.profile_state().await;
            let mut profiles = state.map_err(|_| "Could not load profiles.")?.profiles;
            let Some(index) = index else { return Ok(None) };
            profiles.retain(|profile| profile.profile_index == index);
            Ok(Some(profiles.pop().ok_or("Profile not found.")?))
        };
        self.job(read, cx, |v, profile, cx| {
            let known = profile.clone();
            let draft = known.map_or_else(
                || ProfileDraft {
                    profile_index: None,
                    name: String::new(),
                    avatar_color_hex: COLORS[0].into(),
                    avatar_id: None,
                    avatar_url: None,
                    profile_background_id: None,
                    profile_background_url: None,
                    uses_primary_addons: false,
                },
                |profile| ProfileDraft {
                    profile_index: Some(profile.profile_index),
                    name: profile.name,
                    avatar_color_hex: profile.avatar_color_hex,
                    avatar_id: profile.avatar_id,
                    avatar_url: profile.avatar_url,
                    profile_background_id: profile.profile_background_id,
                    profile_background_url: profile.profile_background_url,
                    uses_primary_addons: profile.uses_primary_addons,
                },
            );
            v.show_editor_of(draft, profile, cx);
            v.read_looks(cx);
        });
    }

    fn show_editor_of(&mut self, draft: ProfileDraft, profile: Option<NuvioProfile>, cx: &mut Context<Self>) {
        let a = self.app();
        a.fields.name = draft.name.clone();
        a.fields.profile_avatar = draft.avatar_url.clone().unwrap_or_default();
        a.navigate(Page::EditProfile(draft), true);
        a.profile_form = Form {
            profile,
            ..Form::default()
        };
        cx.notify();
    }

    fn change_draft(&mut self, change: impl FnOnce(&mut ProfileDraft), cx: &mut Context<Self>) {
        if let Page::EditProfile(draft) = &mut self.app().page {
            change(draft);
            cx.notify();
        }
    }

    pub(super) fn save_profile(&mut self, cx: &mut Context<Self>) {
        let a = self.app();
        let Page::EditProfile(mut draft) = a.page.clone() else {
            return;
        };
        if a.fields.name.trim().is_empty() || a.loading {
            return;
        }
        draft.name = a.fields.name.clone();
        if matches!(a.host, Some(Host::Local(_))) {
            let Some(data) = a.data.clone().filter(|_| draft.profile_index == Some(1)) else {
                return;
            };
            self.job(
                async move { data.save_local_profile_identity(draft.name.trim(), &draft.avatar_color_hex) },
                cx,
                |v, identity, cx| {
                    let a = v.app();
                    a.local_profile_color = identity.color_rgb();
                    a.profile_name = identity.name;
                    v.back_screen(cx);
                },
            );
            return;
        }
        let Ok(link) = own_link(a) else { return };
        let avatar = chosen(&draft, a);
        if let Some(color) = avatar.and_then(|avatar| avatar.color.clone()) {
            draft.avatar_color_hex = color;
        }
        draft.avatar_id = match (&link, avatar) {
            (Some(_), _) => None,
            // One that the catalog does not have now is kept.
            (None, None) => draft.avatar_id,
            (None, Some(avatar)) => Some(avatar.id.clone()),
        };
        draft.avatar_url = link;
        a.profile_form.error = None;
        let Some(account) = self.cloud() else { return };
        let new = draft.profile_index.is_none();
        let save = async move {
            if !new {
                let saved = account.save_profile(draft).await;
                return saved.map(Ok).map_err(|_| "Could not save your profile.".into());
            }
            let failed = Err("profile_create_failed");
            let Ok(made) = account.create_profile_result(draft).await else {
                return Ok(failed);
            };
            Ok(match (made.result, made.state) {
                (ProfileCreationResult::Created, Some(state)) => Ok(state),
                (ProfileCreationResult::LimitReached, _) => Err("profile_create_limit_reached"),
                (ProfileCreationResult::SignInRequired, _) => Err("profile_create_sign_in_required"),
                _ => failed,
            })
        };
        self.job(save, cx, |v, saved, cx| match saved {
            Ok(state) => v.profile_gate(state, cx),
            Err(why) => v.app().profile_form.error = Some(why),
        });
    }

    fn ask_to_delete_profile(&mut self, cx: &mut Context<Self>) {
        let focus = cx.focus_handle();
        self.focus_soon(focus.clone(), cx);
        self.app().profile_form.deleting = Some(focus);
        cx.notify();
    }
    fn delete_profile(&mut self, cx: &mut Context<Self>) {
        let profile = self.app().profile_form.profile.as_ref();
        let Some(index) = profile
            .map(|profile| profile.profile_index)
            .filter(|index| *index > 1)
        else {
            return;
        };
        let Some(account) = self.cloud() else { return };
        let delete = async move {
            let left = account.delete_profile(index).await;
            left.map_err(|_| "Could not delete the profile.".into())
        };
        self.job(delete, cx, |v, state, cx| v.profile_gate(state, cx));
    }

    fn ask_pin(&mut self, clears: bool, cx: &mut Context<Self>) {
        let focus = cx.focus_handle();
        self.focus_soon(focus.clone(), cx);
        let a = self.app();
        a.fields.focus = None;
        a.profile_form.pin = Some(Pin {
            clears,
            digits: String::new(),
            error: None,
            checking: false,
            focus,
        });
        cx.notify();
    }
    /// The keys of the PIN dialog and of the question before a profile is deleted.
    pub(super) fn profile_form_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = event.keystroke.key.as_str();
        if key == "escape" {
            return self.close_profile_dialog(window, cx);
        }
        if self.app().profile_form.pin.is_none() || event.keystroke.modifiers.modified() {
            return false;
        }
        match key.as_bytes() {
            [digit @ b'0'..=b'9'] if !event.is_held => self.form_pin_digit(*digit as char, cx),
            _ if matches!(key, "backspace" | "delete") => self.erase_form_pin(cx),
            _ => return false,
        }
        true
    }
    fn close_profile_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let form = &mut self.app().profile_form;
        let open = form.pin.take().is_some() || form.deleting.take().is_some();
        if open {
            self.focus.focus(window, cx);
            cx.notify();
        }
        open
    }
    fn erase_form_pin(&mut self, cx: &mut Context<Self>) {
        let pin = self.app().profile_form.pin.as_mut();
        if let Some(pin) = pin.filter(|pin| !pin.checking) {
            pin.digits.pop();
            pin.error = None;
            cx.notify();
        }
    }
    /// The fourth digit sets the PIN, or takes it away.
    fn form_pin_digit(&mut self, digit: char, cx: &mut Context<Self>) {
        let account = self.cloud();
        let form = &mut self.app().profile_form;
        let Some((profile, pin)) = form.profile.as_ref().zip(form.pin.as_mut()) else {
            return;
        };
        if pin.checking || pin.digits.len() >= 4 {
            return;
        }
        pin.error = None;
        pin.digits.push(digit);
        cx.notify();
        let Some(account) = account.filter(|_| pin.digits.len() == 4) else {
            return;
        };
        pin.checking = true;
        let (index, clears, digits) = (profile.profile_index, pin.clears, pin.digits.clone());
        let work = rt().spawn(async move {
            let done = if clears {
                account.clear_pin(index, Some(&digits)).await
            } else {
                account.set_pin(index, &digits, None).await
            };
            let state = account.profile_state().await.ok();
            (done, state)
        });
        cx.spawn(async move |this, cx| {
            let Ok((done, state)) = work.await else { return };
            let _ = this.update(cx, |v, cx| {
                let Some(a) = v.desktop.as_mut() else { return };
                let same = |profile: &NuvioProfile| profile.profile_index == index;
                if !a.profile_form.profile.as_ref().is_some_and(same) {
                    return;
                }
                let done = done.ok();
                if done.as_ref().is_some_and(|done| done.unlocked) {
                    let state = state.unwrap_or_default();
                    // The list to choose from says who has a PIN.
                    for page in &mut a.back {
                        if let Page::Profiles(known) = page {
                            *known = state.clone();
                        }
                    }
                    if !a.switcher.profiles.is_empty() {
                        a.switcher.profiles = state.profiles.clone();
                    }
                    a.profile_form.profile = state.profiles.into_iter().find(same);
                    a.profile_form.pin = None;
                } else if let Some(pin) = &mut a.profile_form.pin {
                    (pin.checking, pin.digits) = (false, String::new());
                    pin.error = Some(match done {
                        Some(done) => pin_error(done.message.as_deref(), done.retry_after_seconds, cx),
                        None => pin_error(None, 0, cx),
                    });
                }
                cx.notify();
            });
        })
        .detach();
    }
}

/// Why a PIN was not taken.
pub(super) fn pin_error(message: Option<&str>, wait: i32, cx: &gpui::App) -> String {
    match message {
        Some(message) => settings::trackers::message(message, cx),
        None if wait > 0 => {
            let wait = [Arg::Number(wait)];
            text(cx, "pin_locked_try_again", "Locked. Try again in %1$ds", &wait)
        }
        None => tr(cx, "pin_incorrect", "Incorrect PIN").into(),
    }
}

/// What the dialog that asks for a PIN shows (`PinEntryDialog`).
pub(super) struct PinDialog<'a> {
    pub(super) prompt: String,
    pub(super) filled: usize,
    pub(super) error: Option<String>,
    pub(super) focus: Option<&'a FocusHandle>,
    pub(super) digit: fn(&mut Player, char, &mut Context<Player>),
    pub(super) erase: fn(&mut Player, &mut Context<Player>),
    pub(super) close: fn(&mut Player, &mut Window, &mut Context<Player>),
}
pub(super) fn pin_dialog(dialog: PinDialog<'_>, a: &Desktop, cx: &Context<Player>) -> AnyElement {
    let PinDialog {
        digit, erase, close, ..
    } = dialog;
    let colors = shell::colors(a);
    let accent = colors.secondary.to_rgb_u32();
    let failed = dialog.error.is_some();
    let dots = (0..4).map(|n| {
        let shade = if failed { DANGER } else { accent };
        let dot = div().size(px(16.)).rounded_full();
        if n < dialog.filled {
            dot.bg(rgb(shade))
        } else {
            let empty = if failed { DANGER } else { 0x252a2a };
            dot.border_2().border_color(rgb(empty))
        }
    });
    let round = |id: &'static str, label: &'static str| {
        div()
            .id(id)
            .role(Role::Button)
            .aria_label(label)
            .reach(cx)
            .cursor_pointer()
            .flex_none()
            .size(px(64.))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgb(colors.background_card.to_rgb_u32()))
            .hover(|key| key.bg(rgb(0x333333)))
            .border_2()
            .border_color(gpui::transparent_black())
            .focus_visible(|key| key.border_color(rgb(dialog::TEXT)))
    };
    let number = |label: &'static str| {
        let typed = label.as_bytes()[0] as char;
        round(label, label)
            .text_size(px(28.08))
            .line_height(px(32.4))
            .font_weight(FontWeight::MEDIUM)
            .text_color(rgb(dialog::TEXT))
            .on_click(cx.listener(move |v, _, _, cx| digit(v, typed, cx)))
            .child(label)
            .into_any_element()
    };
    let line = |keys: [AnyElement; 3]| div().flex().justify_center().gap(px(12.)).children(keys);
    let back = round("pin-erase", tr(cx, "pin_backspace", "Backspace"))
        .on_click(cx.listener(move |v, _, _, cx| erase(v, cx)))
        .child(icon("material:backspace", 24., dialog::TEXT))
        .into_any_element();
    let blank = div().size(px(64.)).into_any_element();
    let keys = div()
        .mt(px(28.))
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(line(["1", "2", "3"].map(number)))
        .child(line(["4", "5", "6"].map(number)))
        .child(line(["7", "8", "9"].map(number)))
        .child(line([blank, number("0"), back]));
    let title = words(26., 30.)
        .font_weight(FontWeight::BOLD)
        .text_color(rgb(dialog::TEXT))
        .child(tr(cx, "pin_enter", "Enter PIN"));
    let prompt = words(15., 22.)
        .down(4.)
        .text_center()
        .text_color(rgb(dialog::MUTED))
        .child(dialog.prompt);
    let error = dialog.error.map(|error| {
        let line = words(14., 20.).down(12.).text_center();
        line.text_color(rgb(DANGER)).child(error)
    });
    let panel = div()
        .id("pin-dialog")
        .role(Role::Dialog)
        .aria_label(tr(cx, "pin_enter", "Enter PIN"))
        .when_some(dialog.focus, |panel, focus| panel.track_focus(focus))
        .occlude()
        .w(px(440.))
        .max_w_full()
        .p(px(20.))
        .flex()
        .flex_col()
        .items_center()
        .rounded(px(28.))
        .border_1()
        .border_color(rgb(0x3c3c3c))
        .bg(dialog::surface(a))
        .child(title)
        .child(prompt)
        .child(div().mt(px(28.)).flex().gap(px(16.)).children(dots))
        .children(error)
        .child(keys);
    // Beside the dialog is the way out, as with the other dialogs.
    div()
        .id("pin-beside")
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .occlude()
        .bg(rgba(0x000000b3))
        .on_click(cx.listener(move |v, _, window, cx| close(v, window, cx)))
        .child(panel)
        .into_any_element()
}

/// What is open over the editor.
pub(super) fn overlay(a: &Desktop, window: &Window, cx: &Context<Player>) -> Option<AnyElement> {
    if !matches!(a.page, Page::EditProfile(_)) {
        return None;
    }
    let form = &a.profile_form;
    let profile = form.profile.as_ref()?;
    if let Some(pin) = &form.pin {
        let prompt = if pin.clears {
            let name = [Arg::Text(&profile.name)];
            text(cx, "profile_remove_pin_for", "Remove PIN for %1$s", &name)
        } else {
            tr(cx, "profile_enter_new_pin", "Enter new PIN").into()
        };
        let shown = PinDialog {
            prompt,
            filled: pin.digits.len(),
            error: pin.error.clone(),
            focus: Some(&pin.focus),
            digit: Player::form_pin_digit,
            erase: Player::erase_form_pin,
            close: |v, window, cx| {
                v.close_profile_dialog(window, cx);
            },
        };
        return Some(pin_dialog(shown, a, cx));
    }
    let focus = form.deleting.as_ref()?;
    let close = |v: &mut Player, window: &mut Window, cx: &mut Context<Player>| {
        v.close_profile_dialog(window, cx);
    };
    let delete = move |v: &mut Player, window: &mut Window, cx: &mut Context<Player>| {
        v.close_profile_dialog(window, cx);
        v.delete_profile(cx);
    };
    let name = [Arg::Text(&profile.name)];
    let message = "All data for \"%1$s\" will be permanently deleted.";
    let message = text(cx, "profile_delete_confirm_message", message, &name);
    let panel = dialog::Panel {
        id: "profile-delete",
        title: tr(cx, "profile_delete_title", "Delete Profile").into(),
        text: Some(message.into_any_element()),
        body: None,
        buttons: vec![
            dialog::Button::plain(tr(cx, "action_cancel", "Cancel"), close),
            dialog::Button::danger(tr(cx, "action_delete", "Delete"), delete),
        ],
    };
    let panel = dialog::panel(panel, focus, close, a, window, cx);
    Some(panel.into_any_element())
}

fn heading(title: &'static str) -> Div {
    words(18., 24.)
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(dialog::TEXT))
        .child(title)
}
fn block(gap: f32, a: &Desktop) -> Div {
    card(a).p(px(18.)).gap(px(gap))
}

/// `EditorIdentity`: how the profile will look, its name and its addons.
fn identity(draft: &ProfileDraft, local: bool, a: &Desktop, cx: &Context<Player>) -> Div {
    let new = draft.profile_index.is_none();
    let avatar = chosen(draft, a);
    let own = own_link(a).ok().flatten().map(Picture::Link);
    let shown = own.or_else(|| avatar?.picture.clone());
    let shown = shown.and_then(|shown| picture(&shown, 256, 44., a));
    let shade = avatar.and_then(|avatar| avatar.color.as_deref());
    let shade = color(shade.unwrap_or(&draft.avatar_color_hex));
    let typed = a.fields.name.trim();
    let circle = div()
        .flex_none()
        .size(px(88.))
        .rounded_full()
        .overflow_hidden()
        .flex()
        .items_center()
        .justify_center();
    let circle = match shown {
        Some(shown) => circle.bg(rgb(shade)).child(shown),
        None => {
            let circle = circle
                .border_2()
                .bg(rgba(shade << 8 | 0x2e))
                .border_color(rgba(shade << 8 | 0x59));
            match typed.chars().next() {
                Some(initial) => circle.child(
                    words(38., 42.)
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(shade))
                        .child(initial.to_uppercase().collect::<String>()),
                ),
                None => circle.child(icon("material:roundedPerson", 40., shade)),
            }
        }
    };
    let unnamed = if new {
        tr(cx, "profile_new", "New profile")
    } else {
        tr(cx, "profile_unnamed", "Unnamed profile")
    };
    let name = if typed.is_empty() { unnamed } else { typed };
    let kind = match draft.profile_index {
        Some(index) => text(cx, "profile_label_number", "Profile %1$d", &[Arg::Number(index)]),
        None => tr(cx, "profile_new", "New profile").into(),
    };
    let addons = if draft.uses_primary_addons {
        tr(cx, "profile_primary_addons_on", "Primary addons on")
    } else {
        tr(cx, "profile_primary_addons_off", "Primary addons off")
    };
    let look = match avatar {
        _ if own_link(a).is_ok_and(|link| link.is_some()) => {
            let selected = "Custom avatar URL selected.";
            tr(cx, "profile_custom_avatar_selected", selected).to_owned()
        }
        Some(avatar) => {
            let name = [Arg::Text(&avatar.name)];
            text(cx, "profile_avatar_selected", "Avatar: %1$s", &name)
        }
        None if a.looks.avatars.is_empty() => {
            let pending = "Avatar options will appear here when the catalog loads.";
            tr(cx, "profile_avatar_options_pending", pending).into()
        }
        None => tr(cx, "profile_choose_avatar_below", "Choose an avatar below.").into(),
    };
    let copy = div().flex_1().min_w_0().flex().flex_col().gap(px(6.)).child(
        words(18., 24.)
            .truncate()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(dialog::TEXT))
            .child(name.to_owned()),
    );
    let copy = if local {
        copy
    } else {
        copy.child(note(format!("{kind}  |  {addons}"))).child(note(look))
    };
    let head = div().flex().items_center().gap(px(16.)).child(circle).child(copy);
    let placeholder = tr(cx, "profile_name_placeholder", "Profile name");
    let input = field(Field::Name, "profile-name", placeholder, a, cx);
    #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
    let input = marked(input, "Local profile name", local);
    let on = draft.uses_primary_addons;
    let about = "Share the main profile's addon setup instead of managing a separate list.";
    let addons = switch(
        "inherit-addons",
        tr(cx, "profile_use_primary_addons", "Use Primary Addons"),
        tr(cx, "profile_use_primary_addons_description", about),
        on,
        a,
        cx,
        move |v, cx| v.change_draft(|draft| draft.uses_primary_addons = !on, cx),
    );
    block(16., a)
        .child(head)
        .child(input)
        .children((!local).then_some(addons))
}

fn link(a: &Desktop, cx: &Context<Player>) -> Div {
    let about = "Paste an image link, or leave this empty to use the built-in avatar catalog.";
    let about = tr(cx, "profile_custom_avatar_url_description", about);
    let example = tr(
        cx,
        "profile_custom_avatar_url_placeholder",
        "https://example.com/avatar.png",
    );
    let wrong = own_link(a).is_err().then(|| {
        let wrong = "Enter a valid http:// or https:// image URL.";
        let line = words(13., 18.).text_color(rgb(DANGER));
        line.child(tr(cx, "profile_avatar_url_invalid", wrong))
    });
    block(10., a)
        .child(heading(tr(cx, "profile_custom_avatar_url", "Custom avatar URL")))
        .child(note(about))
        .child(field(Field::ProfileAvatar, "avatar-url", example, a, cx))
        .children(wrong)
}

/// `AvatarPicker`: as many columns of 58 dp as fit.
fn avatars(draft: &ProfileDraft, width: f32, a: &Desktop, cx: &Context<Player>) -> Div {
    const GAP: f32 = 10.;
    let avatar = chosen(draft, a);
    let about = match avatar {
        Some(avatar) => avatar.name.clone(),
        None if a.looks.avatars.is_empty() => tr(cx, "profile_loading_avatars", "Loading avatars...").into(),
        None => {
            let about = "Select an avatar for this profile.";
            tr(cx, "profile_select_avatar", about).into()
        }
    };
    let room = (width - 2. * (16. + 18.)).max(58.);
    let columns = (((room + GAP) / (58. + GAP)) as usize).max(1);
    let edge = ((room - GAP * (columns - 1) as f32) / columns as f32).floor();
    let accent = shell::colors(a).secondary.to_rgb_u32();
    let ground = shell::colors(a).background_card.to_rgb_u32();
    let cells = a.looks.avatars.iter().map(|look| {
        let selected = avatar.is_some_and(|avatar| avatar.id == look.id);
        let ground = look.color.as_deref().map_or(ground, color);
        let shown = look.picture.as_ref();
        let shown = shown.and_then(|shown| picture(shown, 192, edge / 2., a));
        let id = look.id.clone();
        let choose = move |v: &mut Player, cx: &mut Context<Player>| {
            v.app().fields.profile_avatar.clear();
            v.change_draft(|draft| draft.avatar_id = Some(id.clone()), cx);
        };
        let ring = div().absolute().inset_0().rounded_full();
        let ring = if selected {
            ring.border(px(3.)).border_color(rgb(accent))
        } else {
            ring.border_1().border_color(rgb(0x49454f))
        };
        let key = gpui::SharedString::from(format!("avatar-{}", look.id));
        press(key, look.name.clone(), cx, choose)
            .aria_selected(selected)
            .relative()
            .flex_none()
            .size(px(edge))
            .rounded_full()
            .overflow_hidden()
            .bg(rgb(ground))
            .children(shown.map(|shown| div().absolute().inset_0().child(shown)))
            .child(ring)
    });
    let grid = (!a.looks.avatars.is_empty()).then(|| div().flex().flex_wrap().gap(px(GAP)).children(cells));
    block(14., a)
        .child(heading(tr(cx, "profile_choose_avatar", "Choose an avatar")))
        .child(note(about))
        .children(grid)
}

/// The colours of the profile of this device, which has no avatars.
fn palette(draft: &ProfileDraft, a: &Desktop, cx: &Context<Player>) -> Div {
    let colors = COLORS.into_iter().map(|hex| {
        let selected = draft.avatar_color_hex.eq_ignore_ascii_case(hex);
        let choose = move |v: &mut Player, cx: &mut Context<Player>| {
            v.change_draft(|draft| draft.avatar_color_hex = hex.into(), cx)
        };
        let cell = press(hex, hex, cx, choose)
            .aria_selected(selected)
            .flex_none()
            .size(px(44.))
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .bg(rgb(color(hex)))
            .children(selected.then(|| icon("material:check", 22., 0xffffff)));
        #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
        let cell = marked(cell, hex, true);
        cell
    });
    block(14., a)
        .child(heading(tr(cx, "profile_choose_avatar", "Choose an avatar")))
        .child(div().flex().flex_wrap().gap(px(10.)).children(colors))
}

/// `ProfileBackgroundPicker`, for the memberships that have them.
fn backgrounds(draft: &ProfileDraft, a: &Desktop, cx: &Context<Player>) -> Option<Div> {
    let saved = a.profile_form.profile.as_ref()?;
    let looks = a.looks.editable_backgrounds()?;
    let colors = shell::colors(a);
    let accent = colors.secondary.to_rgb_u32();
    let on_accent = colors.on_secondary.to_rgb_u32();
    let item = |id: String,
                label: String,
                selected: bool,
                shown: AnyElement,
                (own, link): (Option<String>, Option<String>)| {
        let choose = move |v: &mut Player, cx: &mut Context<Player>| {
            let (own, link) = (own.clone(), link.clone());
            v.change_draft(
                |draft| (draft.profile_background_id, draft.profile_background_url) = (own, link),
                cx,
            );
        };
        let check = selected.then(|| {
            div()
                .absolute()
                .right_0()
                .bottom_0()
                .size(px(24.))
                .rounded_full()
                .bg(rgb(accent))
                .child(icon("material:check", 24., on_accent))
        });
        let frame = div()
            .relative()
            .w(px(144.))
            .h(px(81.))
            .overflow_hidden()
            .rounded(px(12.))
            .bg(rgb(colors.background_card.to_rgb_u32()))
            .child(div().absolute().inset_0().child(shown))
            .child({
                let ring = div().absolute().inset_0().rounded(px(12.));
                if selected {
                    ring.border(px(3.)).border_color(rgb(accent))
                } else {
                    ring.border_1().border_color(rgba(0xffffff1a))
                }
            })
            .children(check);
        let (weight, shade) = if selected {
            (FontWeight::SEMIBOLD, dialog::TEXT)
        } else {
            (FontWeight::MEDIUM, dialog::MUTED)
        };
        let name = words(15., 22.)
            .max_w(px(144.))
            .truncate()
            .font_weight(weight)
            .text_color(rgb(shade))
            .child(label.clone());
        press(gpui::SharedString::from(id), label, cx, choose)
            .aria_selected(selected)
            .flex()
            .flex_col()
            .items_center()
            .gap(px(6.))
            .rounded(px(12.))
            .child(frame)
            .child(name)
    };
    let (id, link) = (&draft.profile_background_id, &draft.profile_background_url);
    let shade = chosen(draft, a).and_then(|avatar| avatar.color.clone());
    let shade = color(shade.as_deref().unwrap_or(&draft.avatar_color_hex));
    let ground = colors.background.to_rgb_u32();
    let layer = |from: f32, to: f32| {
        let tone = |part: f32| rgba(shade << 8 | (part * 255.) as u32);
        let (from, to) = (tone(from), tone(to));
        linear_gradient(180., linear_color_stop(from, 0.), linear_color_stop(to, 1.))
    };
    let plain = div()
        .size_full()
        .flex()
        .flex_col()
        .bg(rgb(ground))
        .child(div().flex_1().bg(layer(0.3, 0.14)))
        .child(div().flex_1().bg(layer(0.14, 0.)));
    let normal = item(
        "background-normal".into(),
        tr(cx, "profile_background_normal", "Normal").into(),
        id.is_none() && link.is_none(),
        plain.into_any_element(),
        (None, None),
    );
    let own = saved.profile_background_url.as_deref().map(str::trim);
    let own = own.filter(|own| !own.is_empty()).map(|own| {
        let shown = picture(&Picture::Link(own.into()), 384, 12., a);
        item(
            "background-own".into(),
            tr(cx, "profile_background_custom", "Custom").into(),
            id.is_none() && link.as_deref() == Some(own),
            shown.unwrap_or_else(|| div().into_any_element()),
            (None, Some(own.into())),
        )
    });
    let others = looks.iter().map(|look| {
        let shown = look.picture.as_ref();
        let shown = shown.and_then(|shown| picture(shown, 384, 12., a));
        item(
            format!("background-{}", look.id),
            look.name.clone(),
            link.is_none() && id.as_deref() == Some(&look.id),
            shown.unwrap_or_else(|| div().into_any_element()),
            (Some(look.id.clone()), None),
        )
    });
    let grid = div()
        .flex()
        .flex_wrap()
        .justify_center()
        .gap(px(12.))
        .child(normal)
        .children(own)
        .children(others);
    let title = tr(cx, "profile_choose_background", "Choose Profile Background");
    let about = "Custom background URLs can be configured from the Nuvio web panel.";
    let about = tr(cx, "profile_background_member_note", about);
    Some(block(14., a).child(heading(title)).child(note(about)).child(grid))
}

fn security(profile: &NuvioProfile, a: &Desktop, cx: &Context<Player>) -> Div {
    let locked = profile.pin_enabled;
    let (about, label) = if locked {
        let about = "This profile is protected with a PIN.";
        (
            tr(cx, "profile_security_pin_enabled", about),
            tr(cx, "profile_remove_pin_lock", "Remove PIN Lock"),
        )
    } else {
        let about = "Add a PIN if you want this profile locked before switching into it.";
        (
            tr(cx, "profile_security_pin_disabled", about),
            tr(cx, "profile_set_pin_lock", "Set PIN Lock"),
        )
    };
    let ask = move |v: &mut Player, cx: &mut Context<Player>| v.ask_pin(locked, cx);
    block(14., a)
        .child(heading(tr(cx, "profile_security", "Security")))
        .child(note(about))
        .child(primary("profile-pin-lock", label, true, a, cx, ask))
}

pub(super) fn view(
    draft: &ProfileDraft,
    a: &Desktop,
    width: f32,
    window: &Window,
    cx: &Context<Player>,
) -> Div {
    let local = matches!(a.host, Some(Host::Local(_)));
    let form = &a.profile_form;
    let new = draft.profile_index.is_none();
    let title = if new {
        tr(cx, "profile_edit_add_title", "Add Profile")
    } else {
        tr(cx, "profile_edit_edit_title", "Edit Profile")
    };
    let mut list = div()
        .flex()
        .flex_col()
        .gap(px(12.))
        .px(px(16.))
        .pt(px(8.))
        .pb(px(18.))
        .child(identity(draft, local, a, cx));
    if local {
        list = list.child(palette(draft, a, cx));
    } else {
        list = list
            .child(link(a, cx))
            .children(backgrounds(draft, a, cx))
            .child(avatars(draft, width, a, cx))
            .children(form.profile.as_ref().map(|profile| security(profile, a, cx)));
    }
    let error = form.error.map(|why| {
        let line = words(13., 18.).text_color(rgb(DANGER));
        line.child(tr(cx, why, "Couldn’t create the profile. Please try again."))
    });
    let label = match (a.loading, new) {
        (true, _) => tr(cx, "profile_saving", "Saving..."),
        (_, true) => tr(cx, "profile_create_profile", "Create Profile"),
        _ => tr(cx, "collections_editor_save_changes", "Save Changes"),
    };
    let ready = !a.loading && !a.fields.name.trim().is_empty() && own_link(a).is_ok();
    let save = primary("save-profile", label, ready, a, cx, Player::save_profile);
    let delete = draft.profile_index.is_some_and(|index| index > 1).then(|| {
        let label = tr(cx, "profile_delete_title", "Delete Profile");
        press("delete-profile", label, cx, Player::ask_to_delete_profile)
            .mt(px(8.))
            .w_full()
            .h(px(52.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(16.))
            .bg(rgba(DANGER << 8 | 0x1f))
            .text_size(px(17.28))
            .line_height(px(21.6))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(DANGER))
            .child(label)
    });
    let list = list.children(error).child(save.mt(px(8.))).children(delete);
    let page = div()
        .id("profile-page")
        .size_full()
        .overflow_y_scroll()
        .track_scroll(&form.scroll)
        .child(list);
    let bar = scrollbar::vertical("profile-bar", &form.scroll, scrollbar::Tone::themed(a));
    let body = div().relative().flex_1().min_h_0().w_full();
    let head = library::screen_header(title, None, a, window, cx);
    #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
    let head = {
        // `marked` makes its control relative, so the place comes from around it.
        let back = marked(div().id("back-mark").size_full(), "Cancel local profile", local);
        let place = div().absolute().left(px(16.)).top(px(10.)).size(px(48.));
        head.relative().child(place.child(back))
    };
    div()
        .size_full()
        .flex()
        .flex_col()
        .child(head)
        .child(body.child(page).child(bar))
}

/// Where the tests find a control.
#[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
fn marked(control: gpui::Stateful<Div>, label: &'static str, on: bool) -> gpui::Stateful<Div> {
    if !on {
        return control;
    }
    let seen = gpui::canvas(
        |_, _, _| (),
        move |bounds, _, _, _| settings::fixture::capture(&gpui::SharedString::from(label), bounds),
    );
    control.relative().child(seen.absolute().inset_0())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_colour_may_have_its_opacity_in_front() {
        assert_eq!(color("#A459D1"), 0xa459d1);
        assert_eq!(color("80A459D1"), 0xa459d1);
        for wrong in ["", "#12", "red", "#GGGGGG"] {
            assert_eq!(color(wrong), 0x1e88e5);
        }
    }
}
