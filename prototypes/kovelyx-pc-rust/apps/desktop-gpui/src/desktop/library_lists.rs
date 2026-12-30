//! The lists a title is in (`TrackingListPickerDialog`), the question asked before a service
//! forgets more than a title's place in a list (`TrackingMembershipRemovalConfirmationHost`), and
//! what every change of the library says when it is done.
use super::{settings::trackers::message, *};
use crate::{
    locale::tr,
    locale_format::{Arg, text},
};
use gpui::{Div, FocusHandle, FontWeight, ScrollHandle, Stateful, div, px, rgb};
use nuvio_trackers::tracking::LibrarySourceMode;
use services::tracking::library::{Change, Changed, LibraryListTab, Lists, MembershipResolution, Refused};

/// The scrolling part has this height whatever it holds.
const HEIGHT: f32 = 280.;
const DANGER: u32 = 0xe36a8a;

#[derive(Default)]
pub(super) struct Ui {
    picker: Option<Picker>,
    removal: Option<Removal>,
}
struct Picker {
    item: LibraryItem,
    tabs: Vec<LibraryListTab>,
    chosen: Lists,
    /// The lists are being read, or the choice is being saved.
    pending: bool,
    /// Which lists it is in is known. Until then none is chosen, and to save that would take it out of
    /// all of them.
    known: bool,
    error: Option<String>,
    focus: FocusHandle,
    scroll: ScrollHandle,
}
impl Picker {
    /// It can be changed and saved.
    fn ready(&self) -> bool {
        self.known && !self.pending
    }
}
struct Removal {
    change: Change,
    services: Vec<String>,
    busy: bool,
    focus: FocusHandle,
}
impl Ui {}

fn service_name(id: &str, cx: &gpui::App) -> String {
    match id {
        "trakt" => tr(cx, "source_trakt", "Trakt").into(),
        "simkl" => tr(cx, "tracking_source_simkl", "Simkl").into(),
        "mdblist" => tr(cx, "tracking_source_mdblist", "MDBList").into(),
        other => other.into(),
    }
}

/// `trackingTabTitleKey`: the lists that have no name of their own.
fn list_text(key: &str) -> Option<(&'static str, &'static str)> {
    if key == "trakt:watchlist" {
        return Some(("trakt_watchlist", "Watchlist"));
    }
    let (_, status) = key.split_once(":status:")?;
    Some(match status {
        "watching" => ("library_status_watching", "Watching"),
        "plantowatch" => ("library_status_plan_to_watch", "Plan to Watch"),
        "hold" => ("library_status_on_hold", "On Hold"),
        "completed" => ("library_status_completed", "Completed"),
        "dropped" => ("library_status_dropped", "Dropped"),
        _ => return None,
    })
}
/// `trackingTabTitle`.
pub(super) fn list_title(key: &str, own: &str, cx: &gpui::App) -> String {
    list_text(key)
        .map_or(own, |(key, english)| tr(cx, key, english))
        .into()
}

/// `showTrackingMembershipRewriteFeedback`: the service put the title in another list.
fn rewritten(rewrite: &MembershipResolution, cx: &gpui::App) -> String {
    let title = |key: &str| list_title(key, key.rsplit(':').next().unwrap_or(key), cx);
    let (name, now, asked) = (
        service_name(rewrite.provider_id, cx),
        title(&rewrite.resolved_list_key),
        title(&rewrite.requested_list_key),
    );
    text(
        cx,
        "tracking_list_status_rewritten",
        "%1$s placed this title in %2$s instead of %3$s",
        &[Arg::Text(&name), Arg::Text(&now), Arg::Text(&asked)],
    )
}
/// `showLibraryToggleFeedback`.
fn feedback(change: &Change, changed: &Changed, cx: &gpui::App) -> Option<String> {
    if let Some(rewrite) = changed.rewrites.first() {
        return Some(rewritten(rewrite, cx));
    }
    let said = match (change, changed.status) {
        (Change::SetLists(..) | Change::Leave(..), _) => return None,
        (Change::Remove(_), _) => tr(cx, "library_removed_toast", "Removed from library").into(),
        (Change::Save(_), None) => tr(cx, "library_added_toast", "Added to library").into(),
        (Change::Save(_), Some(status)) => {
            let status = list_title(&format!("local:status:{status}"), status, cx);
            let key = "library_added_to_status";
            text(cx, key, "Added to %1$s", &[Arg::Text(&status)])
        }
    };
    Some(said)
}

impl Player {
    /// `toggleLibraryWithFeedback`: a saved title leaves the library in use, another one joins it.
    pub(super) fn toggle_library(&mut self, item: LibraryItem, saved: bool, cx: &mut Context<Self>) {
        let item = Box::new(item);
        let change = if saved {
            Change::Remove(item)
        } else {
            Change::Save(item)
        };
        self.change_library(change, Vec::new(), cx);
    }

    pub(super) fn change_library(&mut self, change: Change, confirmed: Vec<String>, cx: &mut Context<Self>) {
        let Some(data) = self.app().data.clone() else {
            return;
        };
        let work = rt().spawn({
            let (data, change, confirmed) = (data.clone(), change.clone(), confirmed.clone());
            async move { data.change_library(change, &confirmed).await }
        });
        cx.spawn(async move |this, cx| {
            let done = work.await;
            let _ = this.update(cx, |v, cx| {
                let done = done.unwrap_or_else(|_| {
                    Err(Refused::Failed(
                        "The operation was interrupted. Try again.".into(),
                    ))
                });
                v.library_changed(&data, change, confirmed, done, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn library_changed(
        &mut self,
        data: &Data,
        change: Change,
        mut confirmed: Vec<String>,
        done: std::result::Result<Changed, Refused>,
        cx: &mut Context<Self>,
    ) {
        let focus = cx.focus_handle();
        let a = self.app();
        let here = a
            .data
            .as_ref()
            .is_some_and(|open| Arc::ptr_eq(&open.db, &data.db));
        if !here {
            return;
        }
        a.library_lists.removal = None;
        let picking = a.library_lists.picker.as_mut();
        let picking =
            picking.filter(|p| matches!(&change, Change::SetLists(item, _) if item.key() == p.item.key()));
        match done {
            Ok(changed) => {
                if picking.is_some() {
                    a.library_lists.picker = None;
                }
                if let Some(said) = feedback(&change, &changed, cx) {
                    a.notify(said);
                }
                let item = change.item();
                if matches!(&a.page, Page::Details(m) if m.id == item.id && m.kind == item.kind) {
                    a.saved = data.is_saved(&item.kind, &item.id).unwrap_or(a.saved);
                }
                self.poster_changed(cx);
            }
            Err(Refused::Confirm(service)) if !confirmed.contains(&service) => {
                // The picker stays under the question, and is there again when that is cancelled.
                if let Some(picker) = picking {
                    picker.pending = false;
                }
                confirmed.push(service);
                a.library_lists.removal = Some(Removal {
                    change,
                    services: confirmed,
                    busy: false,
                    focus: focus.clone(),
                });
                self.focus_soon(focus, cx);
            }
            Err(why) => {
                let why = match why {
                    Refused::Confirm(service) | Refused::Failed(service) => message(service.trim(), cx),
                };
                let why = Some(why).filter(|why| !why.is_empty()).unwrap_or_else(|| {
                    tr(
                        cx,
                        "tracking_lists_update_failed",
                        "Failed to update tracking lists",
                    )
                    .into()
                });
                match picking {
                    Some(picker) => {
                        picker.pending = false;
                        picker.error = Some(why);
                    }
                    None => a.notify(why),
                }
            }
        }
    }

    pub(super) fn focus_soon(&self, focus: FocusHandle, cx: &mut Context<Self>) {
        let window = self.main_window;
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, window, cx| focus.focus(window, cx));
        });
    }

    /// Opens the lists of a title, with the ones it is in chosen once they are known.
    pub(super) fn choose_lists(&mut self, item: LibraryItem, cx: &mut Context<Self>) {
        let Some(data) = self.app().data.clone() else {
            return;
        };
        let (first, wanted) = (data.clone(), item.clone());
        let known = rt().spawn(async move { first.tracking().lists_for(&wanted).await });
        cx.spawn(async move |this, cx| {
            let tabs = known.await.unwrap_or_default();
            let opened = this.update(cx, |v, cx| {
                let focus = cx.focus_handle();
                v.app().library_lists.picker = Some(Picker {
                    item: item.clone(),
                    chosen: tabs.iter().map(|tab| (tab.key.clone(), false)).collect(),
                    tabs,
                    pending: true,
                    known: false,
                    error: None,
                    focus: focus.clone(),
                    scroll: ScrollHandle::new(),
                });
                v.show_source_lists(&data);
                v.focus_soon(focus.clone(), cx);
                cx.notify();
                focus
            });
            let Ok(opened) = opened else { return };
            let read = rt().spawn(async move {
                let tracking = data.tracking();
                let lists = tracking.lists_with(&item).await?;
                Ok::<_, String>((tracking.lists_for(&item).await, lists))
            });
            let read = read.await;
            let _ = this.update(cx, |v, cx| {
                let picker = v.app().library_lists.picker.as_mut();
                let Some(picker) = picker.filter(|picker| picker.focus == opened) else {
                    return;
                };
                picker.pending = false;
                match read {
                    Ok(Ok((tabs, lists))) => {
                        let is_in = |tab: &LibraryListTab| lists.get(&tab.key) == Some(&true);
                        picker.chosen = tabs.iter().map(|tab| (tab.key.clone(), is_in(tab))).collect();
                        picker.tabs = tabs;
                        picker.known = true;
                    }
                    Ok(Err(why)) if !why.trim().is_empty() => {
                        picker.error = Some(message(why.trim(), cx));
                    }
                    _ => {
                        let failed = tr(cx, "trakt_lists_load_failed", "Failed to load Trakt lists");
                        picker.error = Some(failed.into());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The picker opens at the lists of the service that keeps the library.
    fn show_source_lists(&mut self, data: &Data) {
        let source = match data.tracking().library_source() {
            LibrarySourceMode::Local => return,
            LibrarySourceMode::Trakt => "trakt",
            LibrarySourceMode::Simkl => "simkl",
            LibrarySourceMode::MdbList => "mdblist",
        };
        let Some(picker) = &self.app().library_lists.picker else {
            return;
        };
        let mut row = 0;
        for (service, lists) in groups(&picker.tabs) {
            if service == Some(source) {
                picker.scroll.scroll_to_top_of_item(row);
            }
            row += 1 + lists.len();
        }
    }

    /// `toggleTrackingLibraryMembership`: choosing one status of a service leaves its others.
    fn toggle_list(&mut self, key: &str, cx: &mut Context<Self>) {
        let picker = self.app().library_lists.picker.as_mut();
        let Some(picker) = picker.filter(|picker| picker.ready()) else {
            return;
        };
        choose(&picker.tabs, &mut picker.chosen, key);
        cx.notify();
    }

    fn save_lists(&mut self, cx: &mut Context<Self>) {
        let picker = self.app().library_lists.picker.as_mut();
        let Some(picker) = picker.filter(|picker| picker.ready()) else {
            return;
        };
        picker.pending = true;
        picker.error = None;
        let change = Change::SetLists(Box::new(picker.item.clone()), picker.chosen.clone());
        self.change_library(change, Vec::new(), cx);
        cx.notify();
    }

    /// Closes the question, or the picker when there is none. Neither closes while it is at work.
    pub(super) fn close_library_lists(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let ui = &mut self.app().library_lists;
        let back = if let Some(removal) = &ui.removal {
            if removal.busy {
                return true;
            }
            ui.removal = None;
            ui.picker.as_ref().map(|picker| picker.focus.clone())
        } else if let Some(picker) = &ui.picker {
            if picker.pending {
                return true;
            }
            ui.picker = None;
            None
        } else {
            return false;
        };
        back.unwrap_or_else(|| self.focus.clone()).focus(window, cx);
        cx.notify();
        true
    }

    fn remove_anyway(&mut self, cx: &mut Context<Self>) {
        let removal = self.app().library_lists.removal.as_mut();
        let Some(removal) = removal.filter(|removal| !removal.busy) else {
            return;
        };
        removal.busy = true;
        let (change, services) = (removal.change.clone(), removal.services.clone());
        if let (Change::SetLists(..), Some(picker)) = (&change, self.app().library_lists.picker.as_mut()) {
            picker.pending = true;
        }
        self.change_library(change, services, cx);
        cx.notify();
    }
}

fn choose(tabs: &[LibraryListTab], chosen: &mut Lists, key: &str) {
    let Some(tab) = tabs.iter().find(|tab| tab.key == key) else {
        return;
    };
    let choosing = chosen.get(key) != Some(&true);
    if choosing && tab.selection_group.is_some() {
        for other in tabs {
            if other.provider_id == tab.provider_id && other.selection_group == tab.selection_group {
                chosen.insert(other.key.clone(), false);
            }
        }
    }
    chosen.insert(key.to_owned(), choosing);
}

/// `trackingMembershipSources`: the lists a title can be put in, by the service that has them.
fn groups(tabs: &[LibraryListTab]) -> Vec<(Option<&'static str>, Vec<&LibraryListTab>)> {
    let mut groups: Vec<(Option<&'static str>, Vec<&LibraryListTab>)> = Vec::new();
    for tab in tabs.iter().filter(|tab| tab.is_membership_destination) {
        match groups.iter_mut().find(|(service, _)| *service == tab.provider_id) {
            Some((_, lists)) => lists.push(tab),
            None => groups.push((tab.provider_id, vec![tab])),
        }
    }
    groups
}

pub(super) fn overlay(a: &Desktop, window: &Window, cx: &Context<Player>) -> Vec<Stateful<Div>> {
    let ui = &a.library_lists;
    let picker = ui.picker.as_ref().map(|picker| lists(picker, a, window, cx));
    let removal = ui
        .removal
        .as_ref()
        .map(|removal| question(removal, a, window, cx));
    picker.into_iter().chain(removal).collect()
}

fn lists(picker: &Picker, a: &Desktop, window: &Window, cx: &Context<Player>) -> Stateful<Div> {
    let muted = rgb(dialog::MUTED);
    let line = |size: f32, height: f32| {
        div()
            .lines(size * dialog::SCALE, height * dialog::SCALE)
            .text_color(muted)
    };
    let groups = groups(&picker.tabs);
    let several = groups.len() > 1;
    let body = if groups.is_empty() && picker.pending {
        div()
            .h(px(HEIGHT))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(12.))
            .child(toast::indicator("lists-loading", 24., Duration::ZERO, a))
            .child(line(14., 20.).child(tr(cx, "compose_tracking_list_picker_loading", "Loading lists…")))
            .into_any_element()
    } else {
        let mut rows = Vec::new();
        for (service, lists) in groups {
            if several {
                let name = match service {
                    Some(service) => service_name(service, cx),
                    None => tr(cx, "library_title", "Library").into(),
                };
                let name = line(14., 20.).font_weight(FontWeight::MEDIUM).child(name);
                rows.push(name.flex_none().pt(px(8.)).into_any_element());
            }
            for tab in lists {
                let key = tab.key.clone();
                let option = dialog::Choice {
                    id: format!("list-{key}"),
                    label: list_title(&key, &tab.title, cx),
                    about: String::new(),
                    leading: None,
                    chosen: picker.chosen.get(&key) == Some(&true),
                    enabled: picker.ready(),
                    one_of_many: tab.selection_group.is_some(),
                };
                let choose = move |v: &mut Player, cx: &mut Context<Player>| v.toggle_list(&key, cx);
                rows.push(dialog::choice(option, choose, a, cx).into_any_element());
            }
        }
        div()
            .id("lists")
            .h(px(HEIGHT))
            .overflow_y_scroll()
            .steer_by(&picker.scroll, gpui::Axis::Vertical)
            .flex()
            .flex_col()
            .gap(px(8.))
            .children(rows)
            .into_any_element()
    };
    let subtitle = "Choose where to save this title";
    let subtitle = tr(cx, "compose_tracking_list_picker_subtitle", subtitle);
    let error = picker.error.clone().map(|error| {
        let error = line(12., 16.).text_color(rgb(DANGER)).child(error);
        error.id("lists-error").role(gpui::Role::Alert)
    });
    let close = |v: &mut Player, window: &mut Window, cx: &mut Context<Player>| {
        v.close_library_lists(window, cx);
    };
    let panel = dialog::Panel {
        id: "library-lists",
        title: picker.item.name.clone().into(),
        text: Some(
            div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .child(line(14., 20.).child(subtitle))
                .children(error)
                .into_any_element(),
        ),
        body: Some(body),
        buttons: vec![
            dialog::Button::plain(tr(cx, "action_cancel", "Cancel"), close).enabled(!picker.pending),
            dialog::Button::accent(tr(cx, "action_save", "Save"), |v, _, cx| v.save_lists(cx))
                .enabled(picker.ready()),
        ],
    };
    dialog::panel(panel, &picker.focus, close, a, window, cx)
}

fn question(removal: &Removal, a: &Desktop, window: &Window, cx: &Context<Player>) -> Stateful<Div> {
    let services: Vec<_> = removal.services.iter().map(|id| service_name(id, cx)).collect();
    let services = services.join(", ");
    let title = text(
        cx,
        "tracking_remove_confirmation_title",
        "Remove from %1$s?",
        &[Arg::Text(&services)],
    );
    let lost = "watched history and rating";
    let lost = tr(cx, "tracking_removal_impact_history_and_rating", lost);
    let message = text(
        cx,
        "tracking_remove_confirmation_message",
        "Removing “%1$s” from %2$s will also clear its %3$s there. This can’t be undone.",
        &[
            Arg::Text(&removal.change.item().name),
            Arg::Text(&services),
            Arg::Text(lost),
        ],
    );
    let close = |v: &mut Player, window: &mut Window, cx: &mut Context<Player>| {
        v.close_library_lists(window, cx);
    };
    let panel = dialog::Panel {
        id: "library-removal",
        title: title.into(),
        text: Some(message.into_any_element()),
        body: None,
        buttons: vec![
            dialog::Button::plain(tr(cx, "action_cancel", "Cancel"), close).enabled(!removal.busy),
            dialog::Button::danger(tr(cx, "action_remove_anyway", "Remove anyway"), |v, _, cx| {
                v.remove_anyway(cx)
            })
            .enabled(!removal.busy),
        ],
    };
    dialog::panel(panel, &removal.focus, close, a, window, cx)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tab(key: &str, service: Option<&'static str>, group: Option<&'static str>) -> LibraryListTab {
        LibraryListTab {
            key: key.into(),
            title: key.into(),
            provider_id: service,
            provider_name: None,
            kind: nuvio_trackers::tracking_media::TrackingLibraryTabKind::Status,
            selection_group: group,
            supported_content_types: None,
            is_membership_destination: true,
            description: None,
            privacy: None,
        }
    }

    #[test]
    fn a_title_has_one_status_of_each_service_and_any_of_its_other_lists() {
        let tabs = [
            tab("local:status:watching", None, Some("status")),
            tab("local:status:completed", None, Some("status")),
            tab("simkl:status:completed", Some("simkl"), Some("status")),
            tab("trakt:watchlist", Some("trakt"), None),
            tab("trakt:list:1", Some("trakt"), None),
        ];
        let mut chosen = Lists::default();
        for key in [
            "local:status:watching",
            "simkl:status:completed",
            "trakt:watchlist",
            "trakt:list:1",
            "local:status:completed",
        ] {
            choose(&tabs, &mut chosen, key);
        }
        let on = |key: &str| chosen.get(key) == Some(&true);
        assert!(!on("local:status:watching") && on("local:status:completed"));
        assert!(on("simkl:status:completed") && on("trakt:watchlist") && on("trakt:list:1"));
        choose(&tabs, &mut chosen, "local:status:completed");
        assert!(chosen.get("local:status:completed") == Some(&false));
        let services: Vec<_> = groups(&tabs)
            .iter()
            .map(|(id, lists)| (*id, lists.len()))
            .collect();
        assert_eq!(services, [(None, 2), (Some("simkl"), 1), (Some("trakt"), 2)]);
    }
}
