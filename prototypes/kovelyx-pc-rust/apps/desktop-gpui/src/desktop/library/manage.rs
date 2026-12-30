//! The sheet that makes, changes and deletes the profile's own MDBList lists
//! (`LibraryListManagementDialog`).
use super::saved::icon_button;
use crate::{
    desktop::*,
    locale::tr,
    locale_format::{Arg, text},
};
use gpui::{
    AnyElement, Div, FocusHandle, FontWeight, KeyDownEvent, Role, Stateful, div, prelude::*, px, rgb, rgba,
    svg,
};
use nuvio_gpui_tracking::LISTS_CHANGED;
use nuvio_trackers::tracking_media::{LibraryListPrivacy, TrackingLibraryTab, TrackingLibraryTabKind};

const NAME: Field = Field::Form(0);
const DANGER: u32 = 0xe36a8a;

#[derive(Clone, PartialEq)]
enum Mode {
    /// All of them.
    Lists,
    /// A new one, or the one with this key.
    Edit(Option<String>),
    Delete(String, String),
}
pub(in crate::desktop) struct Manager {
    mode: Mode,
    public: bool,
    busy: bool,
    error: Option<String>,
    lists: Vec<TrackingLibraryTab>,
    /// The account the lists belong to. The sheet closes when that changes.
    account: Option<String>,
    focus: FocusHandle,
    run: u64,
}

fn public(list: &TrackingLibraryTab) -> bool {
    list.privacy == Some(LibraryListPrivacy::Public)
}

impl Player {
    pub(super) fn open_list_manager(&mut self, cx: &mut Context<Self>) {
        let a = self.app();
        let Some(data) = a.data.clone() else { return };
        let (lists, account) = data.tracking().managed_lists();
        let focus = cx.focus_handle();
        a.fields.get_mut(NAME).clear();
        a.library_manager = Some(Manager {
            mode: Mode::Edit(None),
            public: false,
            busy: false,
            error: None,
            lists,
            account,
            focus: focus.clone(),
            run: 0,
        });
        a.fields.focus_on(NAME);
        cx.notify();
    }

    /// Reads the lists again, and closes the sheet once they are another account's.
    pub(in crate::desktop) fn refresh_list_manager(&mut self) {
        let a = self.app();
        let (Some(data), Some(manager)) = (&a.data, &mut a.library_manager) else {
            return;
        };
        let (lists, account) = data.tracking().managed_lists();
        if account.is_none() || manager.account != account {
            a.library_manager = None;
        } else {
            manager.lists = lists;
        }
    }

    pub(in crate::desktop) fn close_list_manager(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let a = self.app();
        let Some(manager) = &a.library_manager else {
            return false;
        };
        if manager.busy {
            return true;
        }
        a.library_manager = None;
        a.fields.focus = None;
        self.focus.focus(window, cx);
        cx.notify();
        true
    }

    fn list_manager_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        let a = self.app();
        let Some(manager) = a.library_manager.as_mut().filter(|manager| !manager.busy) else {
            return;
        };
        let known = match &mode {
            Mode::Edit(Some(key)) => manager.lists.iter().find(|list| list.key == *key),
            _ => None,
        };
        manager.public = known.is_some_and(public);
        manager.error = None;
        let name = known.map(|list| list.title.clone()).unwrap_or_default();
        let types = matches!(mode, Mode::Edit(_));
        manager.mode = mode;
        *a.fields.get_mut(NAME) = name;
        a.fields.focus = None;
        if types {
            a.fields.focus_on(NAME);
        }
        cx.notify();
    }

    pub(in crate::desktop) fn submit_list_manager(&mut self, cx: &mut Context<Self>) {
        let a = self.app();
        let Some(data) = a.data.clone() else { return };
        let name = a.fields.get(NAME).trim().to_owned();
        let Some(manager) = a.library_manager.as_mut().filter(|manager| !manager.busy) else {
            return;
        };
        if manager.mode == Mode::Lists || matches!(manager.mode, Mode::Edit(_)) && name.is_empty() {
            return;
        }
        let Some(account) = manager.account.clone() else {
            a.library_manager = None;
            return cx.notify();
        };
        manager.busy = true;
        manager.error = None;
        manager.run += 1;
        let (mode, public, run) = (manager.mode.clone(), manager.public, manager.run);
        let work = rt().spawn(async move {
            let tracking = data.tracking();
            match &mode {
                Mode::Lists => Ok(()),
                Mode::Edit(None) => tracking.create_list(&account, &name, public).await,
                Mode::Edit(Some(key)) => tracking.change_list(&account, key, &name, public).await,
                Mode::Delete(key, _) => tracking.delete_list(&account, key).await,
            }
        });
        cx.spawn(async move |this, cx| {
            let done = work.await.unwrap_or_else(|_| Err(String::new()));
            let _ = this.update(cx, |v, cx| {
                let Some(a) = v.desktop.as_mut() else { return };
                let Some(manager) = a.library_manager.as_mut().filter(|manager| manager.run == run) else {
                    return;
                };
                manager.busy = false;
                match done {
                    Ok(()) => {
                        v.refresh_list_manager();
                        v.list_manager_mode(Mode::Lists, cx);
                        v.refresh_library(cx);
                    }
                    Err(why) if why == LISTS_CHANGED => a.library_manager = None,
                    Err(why) => manager.error = Some(why),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

fn words(size: f32, line: f32) -> Div {
    div().lines(size * 1.08, line * 1.08)
}
fn icon(path: &'static str, size: f32, color: u32) -> gpui::Svg {
    svg().path(path).flex_none().size(px(size)).text_color(rgb(color))
}
/// Material's `TextButton`.
fn text_button(
    id: &'static str,
    label: &'static str,
    color: u32,
    enabled: bool,
    cx: &Context<Player>,
    run: impl Fn(&mut Player, &mut Context<Player>) + 'static,
) -> Stateful<Div> {
    words(14., 18.)
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .min_w(px(58.))
        .min_h(px(40.))
        .px(px(12.))
        .around(8.)
        .rounded_full()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(if enabled { rgb(color) } else { rgba(0xf5f7f861) })
        .when(enabled, |button| {
            button
                .reach(cx)
                .cursor_pointer()
                .hover(|button| button.bg(rgba(color << 8 | 0x14)))
                .focus_visible(|button| button.border_2().border_color(rgb(color)))
                .on_click(cx.listener(move |v, _, _, cx| run(v, cx)))
        })
}

fn primary(
    label: &'static str,
    enabled: bool,
    a: &Desktop,
    cx: &Context<Player>,
    run: impl Fn(&mut Player, &mut Context<Player>) + 'static,
) -> Stateful<Div> {
    let palette = shell::colors(a);
    let accent = palette.secondary.to_rgb_u32();
    words(16., 20.)
        .boxed()
        .id("list-submit")
        .role(Role::Button)
        .aria_label(label)
        .flex_none()
        .w_full()
        .h(px(52.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(16.))
        .bg(rgb(accent))
        .text_color(rgb(palette.on_secondary.to_rgb_u32()))
        .font_weight(FontWeight::SEMIBOLD)
        .when(!enabled, |button| button.opacity(0.38))
        .when(enabled, |button| {
            button
                .reach(cx)
                .cursor_pointer()
                .focus_visible(|s| s.border_3().border_color(rgb(palette.focus_ring.to_rgb_u32())))
                .on_click(cx.listener(move |v, _, _, cx| run(v, cx)))
        })
        .child(label)
}

fn lists(manager: &Manager, a: &Desktop, cx: &Context<Player>) -> AnyElement {
    let own: Vec<_> = manager
        .lists
        .iter()
        .filter(|list| list.kind == TrackingLibraryTabKind::Personal)
        .collect();
    if own.is_empty() {
        return div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(14.))
            .py(px(28.))
            .child(icon("material:listAlt", 36., dialog::MUTED))
            .child(words(15., 22.).text_color(rgb(dialog::MUTED)).child(tr(
                cx,
                "library_lists_empty",
                "No personal lists yet.",
            )))
            .into_any_element();
    }
    let ground = shell::colors(a).background_card.to_rgb_u32();
    let row = |(n, list): (usize, &TrackingLibraryTab)| {
        let key = list.key.clone();
        let privacy = list.privacy.map(|privacy| match privacy {
            LibraryListPrivacy::Private => tr(cx, "library_list_private", "Private"),
            LibraryListPrivacy::Public => tr(cx, "library_list_public", "Public"),
            LibraryListPrivacy::Link => tr(cx, "library_list_link", "Link"),
            LibraryListPrivacy::Friends => tr(cx, "library_list_friends", "Friends"),
        });
        let copy = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                words(16., 20.)
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(dialog::TEXT))
                    .line_clamp(2)
                    .child(list.title.clone()),
            )
            .children(privacy.map(|privacy| words(12., 16.).text_color(rgb(dialog::MUTED)).child(privacy)));
        div()
            .id(("own-list", n))
            .role(Role::Button)
            .aria_label(list.title.clone())
            .reach(cx)
            .cursor_pointer()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(14.))
            .w_full()
            .p(px(16.))
            .rounded(px(12.))
            .bg(rgb(ground))
            .hover(|row| row.bg(rgb(0x313131)))
            .focus_visible(|row| row.border_2().border_color(rgb(dialog::TEXT)))
            .on_click(cx.listener(move |v, _, _, cx| v.list_manager_mode(Mode::Edit(Some(key.clone())), cx)))
            .child(icon("material:listAlt", 24., dialog::MUTED))
            .child(copy)
            .child(icon("material:keyboardArrowRight", 20., dialog::MUTED))
    };
    div()
        .id("own-lists")
        .flex()
        .flex_col()
        .gap(px(8.))
        .min_h_0()
        .overflow_y_scroll()
        .steer(gpui::Axis::Vertical, cx)
        .children(own.into_iter().enumerate().map(row))
        .into_any_element()
}

fn editor(manager: &Manager, a: &Desktop, cx: &Context<Player>) -> AnyElement {
    let palette = shell::colors(a);
    let accent = palette.secondary.to_rgb_u32();
    let ground = palette.background_card.to_rgb_u32();
    let typing = a.fields.focus == Some(NAME);
    let label = tr(cx, "library_list_name", "Name");
    let field = super::super::view::input(NAME, "list-name", label, a, cx)
        .w_full()
        .max_w_full()
        .h(px(56.))
        .py(px(if typing { 14. } else { 15. }))
        .px(px(if typing { 15. } else { 16. }))
        .rounded(px(12.))
        .bg(rgb(ground))
        .border_1()
        .border_color(rgb(0x252a2a))
        .when(typing, |field| {
            field
                .border_2()
                .border_color(rgb(palette.focus_ring.to_rgb_u32()))
        });
    let named = !a.fields.get(NAME).is_empty();
    let field = div().relative().flex_none().child(field).children(named.then(|| {
        // The name of the field stands on its border once there is something in it.
        let color = if typing { accent } else { dialog::MUTED };
        words(12., 16.)
            .around(0.)
            .absolute()
            .top(px(-9.))
            .left(px(12.))
            .px(px(4.))
            .bg(rgb(palette.background_elevated.to_rgb_u32()))
            .text_color(rgb(color))
            .child(label)
    }));
    let option = |public: bool| {
        let chosen = manager.public == public;
        let (id, label, path) = if public {
            let label = tr(cx, "library_list_public", "Public");
            ("list-public", label, "material:public")
        } else {
            let label = tr(cx, "library_list_private", "Private");
            ("list-private", label, "material:lock")
        };
        let ink = if chosen { accent } else { dialog::MUTED };
        words(14., 18.)
            .id(id)
            .role(Role::RadioButton)
            .aria_label(label)
            .aria_selected(chosen)
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(10.))
            .px(px(13.))
            .around(13.)
            .rounded(px(12.))
            .border_1()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(ink))
            .when(chosen, |option| {
                option
                    .border_color(rgba(accent << 8 | 0x80))
                    .bg(rgba(accent << 8 | 0x1f))
            })
            .when(!chosen, |option| {
                option.border_color(rgba(0x252a2a8c)).bg(rgb(ground))
            })
            .when(!manager.busy, |option| {
                option
                    .reach(cx)
                    .cursor_pointer()
                    .focus_visible(|option| option.border_color(rgb(dialog::TEXT)))
                    .on_click(cx.listener(move |v, _, _, cx| {
                        if let Some(manager) = &mut v.app().library_manager {
                            manager.public = public;
                            manager.error = None;
                        }
                        cx.notify();
                    }))
            })
            .child(icon(path, 20., ink))
            .child(label)
    };
    let about = if manager.public {
        tr(cx, "library_list_public_description", "Anyone can see this list.")
    } else {
        tr(
            cx,
            "library_list_private_description",
            "Only you can see this list.",
        )
    };
    let privacy = div()
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(
            words(14., 18.)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(dialog::TEXT))
                .child(tr(cx, "library_list_privacy", "Privacy")),
        )
        .child(
            div()
                .id("list-privacy")
                .role(Role::RadioGroup)
                .flex()
                .gap(px(8.))
                .child(option(false))
                .child(option(true)),
        )
        .child(words(12., 16.).text_color(rgb(dialog::MUTED)).child(about));
    div()
        .flex()
        .flex_col()
        .gap(px(20.))
        .pt(px(8.))
        .child(field)
        .child(privacy)
        .into_any_element()
}

pub(in crate::desktop) fn overlay(a: &Desktop, height: f32, cx: &Context<Player>) -> Option<Stateful<Div>> {
    let manager = a.library_manager.as_ref()?;
    let accent = shell::colors(a).secondary.to_rgb_u32();
    let idle = !manager.busy;
    let creating = manager.mode == Mode::Edit(None);
    let title = match &manager.mode {
        Mode::Lists => tr(cx, "library_manage_lists", "Manage Lists"),
        Mode::Delete(..) => tr(cx, "library_list_delete", "Delete this list?"),
        Mode::Edit(None) => tr(cx, "library_create_list", "Create List"),
        Mode::Edit(Some(_)) => tr(cx, "library_edit_list", "Edit List"),
    };
    let known = matches!(manager.mode, Mode::Edit(Some(_)) | Mode::Delete(..));
    let back = known.then(|| {
        icon_button(
            "lists-back",
            tr(cx, "action_back", "Back"),
            icon("nav-back", 24., dialog::TEXT),
            a,
            cx,
            |v, cx| v.list_manager_mode(Mode::Lists, cx),
        )
    });
    let close = icon_button(
        "lists-close",
        tr(cx, "action_close", "Close"),
        icon("nav-close", 24., dialog::MUTED),
        a,
        cx,
        |v, cx| {
            let window = v.main_window;
            let player = cx.weak_entity();
            cx.defer(move |cx| {
                let _ = window.update(cx, |_, window, cx| {
                    player.update(cx, |v, cx| v.close_list_manager(window, cx))
                });
            });
        },
    );
    let head = div()
        .flex_none()
        .flex()
        .items_center()
        .children(back)
        .child(
            words(18., 24.)
                .flex_1()
                .min_w_0()
                .truncate()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(dialog::TEXT))
                .child(title),
        )
        .child(close);
    let delete = tr(cx, "library_list_delete_action", "Delete");
    let mut parts: Vec<AnyElement> = Vec::new();
    match &manager.mode {
        Mode::Lists => {
            let label = tr(cx, "library_create_list", "Create List");
            let create = |v: &mut Player, cx: &mut Context<Player>| v.list_manager_mode(Mode::Edit(None), cx);
            parts.push(lists(manager, a, cx));
            parts.push(primary(label, true, a, cx, create).into_any_element());
        }
        Mode::Edit(key) => {
            let label = if manager.busy {
                tr(cx, "action_saving", "Saving…")
            } else if creating {
                tr(cx, "library_create_list_action", "Create")
            } else {
                tr(cx, "action_save", "Save")
            };
            let named = !a.fields.get(NAME).trim().is_empty();
            let second = match key {
                None => {
                    let label = tr(cx, "library_manage_lists", "Manage Lists");
                    let run = |v: &mut Player, cx: &mut Context<Player>| v.list_manager_mode(Mode::Lists, cx);
                    text_button("lists-all", label, accent, idle, cx, run).child(label)
                }
                Some(key) => {
                    let known = manager.lists.iter().find(|list| list.key == *key);
                    let name = known.map(|list| list.title.clone()).unwrap_or_default();
                    let mode = Mode::Delete(key.clone(), name);
                    let run =
                        move |v: &mut Player, cx: &mut Context<Player>| v.list_manager_mode(mode.clone(), cx);
                    text_button("list-delete", delete, DANGER, idle, cx, run)
                        .child(icon("material:roundedDeleteOutline", 24., DANGER))
                        .child(delete)
                }
            };
            parts.push(editor(manager, a, cx));
            parts.extend(error(manager, cx));
            parts.push(primary(label, idle && named, a, cx, Player::submit_list_manager).into_any_element());
            parts.push(div().flex().justify_center().child(second).into_any_element());
        }
        Mode::Delete(_, name) => {
            let message = "This removes “%1$s” and all its list items from MDBList.";
            let message = text(cx, "library_list_delete_message", message, &[Arg::Text(name)]);
            let cancel = tr(cx, "action_cancel", "Cancel");
            let keep = |v: &mut Player, cx: &mut Context<Player>| v.list_manager_mode(Mode::Lists, cx);
            let confirm = words(14., 18.)
                .boxed()
                .id("list-delete-confirm")
                .role(Role::Button)
                .aria_label(delete)
                .flex_1()
                .min_h(px(52.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(16.))
                .bg(rgb(DANGER))
                .text_color(rgb(shell::colors(a).on_secondary.to_rgb_u32()))
                .font_weight(FontWeight::SEMIBOLD)
                .when(!idle, |button| button.opacity(0.38))
                .when(idle, |button| {
                    button
                        .reach(cx)
                        .cursor_pointer()
                        .focus_visible(|s| s.border_2().border_color(rgb(dialog::TEXT)))
                        .on_click(cx.listener(|v, _, _, cx| v.submit_list_manager(cx)))
                })
                .child(delete);
            let message = words(15., 22.).text_color(rgb(dialog::MUTED)).child(message);
            parts.push(message.into_any_element());
            parts.extend(error(manager, cx));
            let actions = div()
                .flex()
                .items_start()
                .gap(px(8.))
                .child(
                    text_button("list-keep", cancel, accent, idle, cx, keep)
                        .flex_1()
                        .child(cancel),
                )
                .child(confirm);
            parts.push(actions.into_any_element());
        }
    }
    let body = div()
        .id("library-lists-sheet")
        .role(Role::Dialog)
        .aria_label(title)
        .track_focus(&manager.focus)
        .tab_group()
        .tab_stop(false)
        .on_key_down(cx.listener(|v, event: &KeyDownEvent, window, cx| {
            if event.keystroke.key == "escape" && v.close_list_manager(window, cx) {
                cx.stop_propagation();
            }
        }))
        .occlude()
        .w_full()
        .max_w(px(620.))
        .max_h(px((height - 20.).min(640.)))
        .flex()
        .flex_col()
        .gap(px(12.))
        .rounded(px(28.))
        .border_1()
        .border_color(rgba(0xffffff1a))
        .bg(rgb(shell::colors(a).background_elevated.to_rgb_u32()))
        .px(px(20.))
        .pt(px(12.))
        .pb(px(20.))
        .child(
            div()
                .flex_none()
                .mx_auto()
                .w(px(36.))
                .h(px(4.))
                .rounded_full()
                .bg(rgb(0x3a4040)),
        )
        .child(head)
        .children(parts);
    let scrim = div()
        .id("library-lists-scrim")
        .absolute()
        .inset_0()
        .bg(rgba(0x0000008f))
        .on_click(cx.listener(|v, _, window, cx| {
            v.close_list_manager(window, cx);
        }));
    let place = div()
        .absolute()
        .left_0()
        .right_0()
        .bottom(px(10.))
        .px(px(10.))
        .flex()
        .justify_center()
        .child(body);
    let layer = div().id("library-lists-modal").absolute().inset_0().occlude();
    Some(layer.child(scrim).child(place))
}

fn error(manager: &Manager, cx: &Context<Player>) -> Option<AnyElement> {
    let why = manager.error.as_ref()?;
    let said = settings::trackers::message(why.trim(), cx);
    let said = if !said.is_empty() {
        said
    } else if matches!(manager.mode, Mode::Delete(..)) {
        tr(cx, "library_list_delete_failed", "Failed to delete list").into()
    } else {
        tr(cx, "library_list_save_failed", "Failed to save list").into()
    };
    let said = words(14., 20.).text_color(rgb(DANGER)).child(said);
    Some(said.id("lists-error").role(Role::Alert).into_any_element())
}
