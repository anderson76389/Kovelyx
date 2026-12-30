//! Settings → Content & Discovery → Addons (`AddonsPage.svelte`): the addons of the profile, in the
//! order they are asked, with built-in Usenet at its place among them once it is set up.
use super::controls::{Dialog, fill, label, say, words};
use super::pieces::{badge, handle, is_dragged, landing, lone_switch, primary_button, surface_card};
use super::*;
use crate::locale_format::Arg;
use gpui::{AnyElement, ObjectFit, rgba, svg};
use nuvio_core::addons::AddonManifest;
use nuvio_engines::usenet::{model::UsenetSourceConfiguration, order};
use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
};

/// The list whose rows can be dragged.
const LIST: &str = "addons";
/// Stands for built-in Usenet among the addresses of the addons.
const USENET: &str = "built-in-usenet";
/// What the storage calls an addon of the primary profile, which only that one changes.
const PRIMARY: &str = "profile_primary_addons_required";
const CONFIGURE: u32 = 0xefb8c8;
const THERE: u32 = 0x71bde8;

#[derive(Default)]
pub(in crate::desktop) struct Ui {
    /// What is wrong with the address, or could not be saved.
    message: String,
    install: Option<Install>,
    /// The addon that asks to follow what is watched, and whether the box is ticked.
    consent: Option<(Arc<AddonManifest>, bool)>,
    refreshing: HashSet<String>,
    errors: HashMap<String, String>,
    usenet: Option<Usenet>,
}
#[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
impl Ui {
    pub(in crate::desktop) fn message(&self) -> &str {
        &self.message
    }
    pub(in crate::desktop) fn asks(&self) -> bool {
        self.consent.is_some()
    }
    pub(in crate::desktop) fn agree(&mut self) {
        if let Some((_, agreed)) = &mut self.consent {
            *agreed = true;
        }
    }
}
/// `installModal`.
enum Install {
    Checking,
    Done(String),
    Failed(String),
}
/// The switch and the place of built-in Usenet.
#[derive(Clone)]
struct Usenet {
    enabled: bool,
    accepted: bool,
    above: Option<Vec<String>>,
}
impl Usenet {
    /// It is listed once it has a provider and an indexer.
    fn of(data: &Data) -> Option<Self> {
        let installed = data.engines.usenet.installed();
        let config = data.usenet_profile_config().ok().filter(|_| installed)?;
        config.configured().then_some(Self {
            enabled: config.enabled,
            accepted: config.first_use_accepted,
            above: config.addons_above,
        })
    }
}

fn on_addons(a: &Desktop) -> bool {
    matches!(&a.page, Page::Section(Section::Addons))
}
/// An addon that is told what is watched and saved.
fn follows(manifest: &AddonManifest) -> bool {
    manifest.is_tracking_addon()
}
fn worded(why: &str, cx: &gpui::App) -> String {
    match why {
        "addon_already_installed" | PRIMARY => say(cx, why).to_owned(),
        why => why.to_owned(),
    }
}
/// Nothing is said when the addons are the primary profile's: that one changes them.
fn own(data: &Data) -> Result<()> {
    data.own_addons().map_err(|_| PRIMARY.to_owned())
}

/// What the list has besides the addons.
pub(in crate::desktop) fn load(v: &mut Player, cx: &mut Context<Player>) {
    let a = v.app();
    a.native_settings.addons = Ui::default();
    let Some(data) = a.data.clone() else { return };
    v.addon_work(move |_| Ok(Usenet::of(&data)), |ui, found| ui.usenet = found, cx);
}

impl Player {
    pub(in crate::desktop) fn prefill_manifest(&mut self, manifest: String, cx: &mut Context<Self>) {
        self.section(Section::Addons, cx);
        let a = self.app();
        a.fields.addon = manifest;
        a.fields.focus_on(Field::Addon);
        cx.notify();
    }
    pub(in crate::desktop) fn addon_address_edited(&mut self) {
        self.app().native_settings.addons.message.clear();
    }

    /// Does something behind what is being saved, and shows it.
    fn addon_work<T: Send + 'static>(
        &mut self,
        work: impl FnOnce(&Data) -> Result<T> + Send + 'static,
        show: impl FnOnce(&mut Ui, T) + 'static,
        cx: &mut Context<Self>,
    ) {
        let a = self.app();
        let Some(data) = a.data.clone() else { return };
        let profile = data.profile;
        let done = a.after_saving(move || work(&data));
        cx.spawn(async move |this, cx| {
            let Ok(done) = done.await else { return };
            let _ = this.update(cx, |v, cx| {
                let Some(a) = v.desktop.as_mut() else { return };
                if a.data.as_ref().is_some_and(|data| data.profile == profile) {
                    let ui = &mut a.native_settings.addons;
                    match done {
                        Ok(done) => show(ui, done),
                        Err(why) if why == PRIMARY => {}
                        Err(why) => ui.message = why,
                    }
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }
    /// The same for a change of the list, which is read again whatever came of it.
    fn change_addons(
        &mut self,
        change: impl FnOnce(&Data) -> Result<()> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let a = self.app();
        let Some(data) = a.data.clone() else { return };
        let profile = data.profile;
        a.native_settings.addon_changes += 1;
        let changes = a.native_settings.addon_changes;
        let done = a.after_saving(move || {
            let done = own(&data).and_then(|()| change(&data));
            (done, data.addon_list())
        });
        cx.spawn(async move |this, cx| {
            let Ok((done, list)) = done.await else { return };
            let _ = this.update(cx, |v, cx| {
                let Some(a) = v.desktop.as_mut() else { return };
                if a.data.as_ref().is_none_or(|data| data.profile != profile) {
                    return;
                }
                // The list as it is shown already has the changes made meanwhile.
                if let Ok(list) = list
                    && a.native_settings.addon_changes == changes
                {
                    a.addons = list;
                }
                if let Some(why) = done.err().filter(|why| why != PRIMARY) {
                    a.native_settings.addons.message = why;
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(in crate::desktop) fn toggle_addon(&mut self, row: ManagedAddon, cx: &mut Context<Self>) {
        let on = !row.enabled;
        let address = row.manifest_url.clone();
        let mut shown = self.app().addons.iter_mut();
        if let Some(shown) = shown.find(|shown| shown.manifest_url == address) {
            shown.enabled = on;
        }
        self.change_addons(
            move |data| {
                let done = data.addons().set_enabled(&address, on);
                done.map(|_| ()).map_err(|error| error.to_string())
            },
            cx,
        );
        // One that never loaded is asked for now.
        if on && row.manifest.is_none() {
            self.refresh_native_addon(row.manifest_url, cx);
        }
    }

    /// `reorderRows`: takes the row `moving` to the place of `onto`, passing the ones between them
    /// one by one. Passing an addon is the place of built-in Usenet, which stays on this device;
    /// two addons that change places are the order that the account has too.
    fn move_addon_row(&mut self, moving: &str, onto: &str, cx: &mut Context<Self>) {
        let a = self.app();
        let ui = &mut a.native_settings.addons;
        let before: Vec<_> = a.addons.iter().map(|one| one.manifest_url.clone()).collect();
        let above = ui.usenet.as_ref().map(|usenet| usenet.above.clone());
        let Some((after, placed)) = moved(&before, above.as_ref(), moving, onto) else {
            return;
        };
        if let Some(usenet) = ui.usenet.as_mut()
            && placed != usenet.above
        {
            usenet.above.clone_from(&placed);
            self.change_usenet_sources(move |config| config.addons_above = placed, cx);
        }
        if after != before {
            let a = self.app();
            let place = |one: &ManagedAddon| after.iter().position(|address| *address == one.manifest_url);
            a.addons.sort_by_key(place);
            self.change_addons(
                move |data| {
                    let done = data.addons().reorder(&after);
                    done.map(|_| ()).map_err(|error| error.to_string())
                },
                cx,
            );
        }
        cx.notify();
    }
    pub(in crate::desktop) fn reorder_addon(
        &mut self,
        moving: String,
        earlier: bool,
        cx: &mut Context<Self>,
    ) {
        let rows = rows(self.app());
        let Some(at) = rows.iter().position(|row| *row == moving) else {
            return;
        };
        let onto = if earlier { at.checked_sub(1) } else { Some(at + 1) };
        if let Some(onto) = onto.and_then(|onto| rows.get(onto)).cloned() {
            self.move_addon_row(&moving, &onto, cx);
        }
    }

    fn change_usenet_sources(
        &mut self,
        change: impl FnOnce(&mut UsenetSourceConfiguration) + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let work = move |data: &Data| {
            let mut config = data.usenet_profile_config()?;
            change(&mut config);
            data.save_usenet_profile_config(&config)?;
            Ok(Usenet::of(data))
        };
        self.addon_work(work, |ui, found| ui.usenet = found, cx);
    }
    fn toggle_usenet(&mut self, cx: &mut Context<Self>) {
        let Some(usenet) = &self.app().native_settings.addons.usenet else {
            return;
        };
        let on = !usenet.enabled;
        if on && !usenet.accepted {
            let accept = |v: &mut Self, cx: &mut Context<Self>| {
                let accept = |config: &mut UsenetSourceConfiguration| {
                    config.enabled = true;
                    config.first_use_accepted = true;
                };
                v.change_usenet_sources(accept, cx);
            };
            self.ask_setting(move |_, cx| usenet::notice(accept, cx), cx);
        } else {
            self.change_usenet_sources(move |config| config.enabled = on, cx);
        }
    }

    fn configure_installed_addon(&mut self, selected: String, cx: &mut Context<Self>) {
        let Some(data) = self.app().data.clone() else {
            return;
        };
        match data.addon_configuration(&selected) {
            Ok(page) => cx.open_url(&page),
            Err(why) => self.app().native_settings.addons.message = why,
        }
        cx.notify();
    }

    /// Reads the manifest of an addon again. What fails is said on its card.
    pub(in crate::desktop) fn refresh_native_addon(&mut self, address: String, cx: &mut Context<Self>) {
        let a = self.app();
        let Some(data) = a.data.clone() else { return };
        let ui = &mut a.native_settings.addons;
        if data.own_addons().is_err() || !ui.refreshing.insert(address.clone()) {
            return;
        }
        ui.errors.remove(&address);
        let profile = data.profile;
        let asked = address.clone();
        let work = rt().spawn(async move {
            data.refresh_addon(&asked).await?;
            data.addon_list()
        });
        cx.spawn(async move |this, cx| {
            let done = work.await.unwrap_or_else(|error| Err(error.to_string()));
            let _ = this.update(cx, |v, cx| {
                let Some(a) = v.desktop.as_mut() else { return };
                if a.data.as_ref().is_none_or(|data| data.profile != profile) {
                    return;
                }
                let ui = &mut a.native_settings.addons;
                ui.refreshing.remove(&address);
                match done {
                    Ok(list) => a.addons = list,
                    Err(why) => {
                        ui.errors.insert(address, why);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// The button under the address, and Enter in it.
    pub(in crate::desktop) fn install(&mut self, cx: &mut Context<Self>) {
        let a = self.app();
        let address = a.fields.addon.trim().to_owned();
        let ui = &mut a.native_settings.addons;
        if matches!(ui.install, Some(Install::Checking)) {
            return;
        }
        if address.is_empty() {
            ui.message = say(cx, "addons_error_enter_url").to_owned();
            return cx.notify();
        }
        ui.message.clear();
        self.check_addon(
            async move |data: Data| {
                own(&data)?;
                let text = |error: nuvio_addons::AddonError| error.to_string();
                data.addons().ensure_not_installed(&address).map_err(text)?;
                let manifest = data.client.fetch_manifest(&address, true).await.map_err(text)?;
                if follows(&manifest) {
                    return Ok(Found::Asks(manifest));
                }
                stored(&data, manifest)
            },
            cx,
        );
    }
    /// Installs the addon that asked, once the box is ticked.
    pub(in crate::desktop) fn accept_tracking_addon(&mut self, cx: &mut Context<Self>) {
        let ui = &mut self.app().native_settings.addons;
        let Some((manifest, true)) = ui.consent.take() else {
            return;
        };
        self.drop_setting_dialog(cx);
        self.check_addon(
            async move |data: Data| {
                own(&data)?;
                stored(&data, (*manifest).clone())
            },
            cx,
        );
    }
    /// Shows that an addon is being installed until it is, or why it could not be.
    fn check_addon<F>(&mut self, work: impl FnOnce(Data) -> F, cx: &mut Context<Self>)
    where
        F: Future<Output = Result<Found>> + Send + 'static,
    {
        let a = self.app();
        let Some(data) = a.data.clone() else { return };
        a.native_settings.addons.install = Some(Install::Checking);
        a.native_settings.asking = true;
        self.ask_until(
            installing,
            |v, _| v.app().native_settings.addons.install = None,
            cx,
        );
        let profile = data.profile;
        let work = rt().spawn(work(data.clone()));
        cx.spawn(async move |this, cx| {
            let done = work.await.unwrap_or_else(|error| Err(error.to_string()));
            let _ = this.update(cx, |v, cx| {
                let Some(a) = v.desktop.as_mut() else { return };
                if a.data.as_ref().is_none_or(|data| data.profile != profile) {
                    return;
                }
                a.native_settings.asking = false;
                let next = match done {
                    Ok(Found::Asks(manifest)) => {
                        v.drop_setting_dialog(cx);
                        v.app().native_settings.addons.consent = Some((Arc::new(manifest), false));
                        return v.ask_until(
                            consent,
                            |v, _| v.app().native_settings.addons.consent = None,
                            cx,
                        );
                    }
                    Ok(Found::Installed(manifest, list)) => {
                        a.addons = list;
                        a.fields.addon.clear();
                        Install::Done(manifest.name)
                    }
                    Err(why) => Install::Failed(worded(&why, cx)),
                };
                v.app().native_settings.addons.install = Some(next);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(in crate::desktop) fn begin_addon_removal(&mut self, address: &str, cx: &mut Context<Self>) {
        let a = self.app();
        let Some(data) = a.data.as_ref().filter(|_| on_addons(a)) else {
            return;
        };
        let Some(row) = a.addons.iter().find(|row| row.manifest_url == address) else {
            return;
        };
        if data.own_addons().is_err() {
            return;
        }
        let expected = nuvio_storage::StoredAddon {
            manifest_url: row.manifest_url.clone(),
            manifest: row.manifest.clone(),
            user_set_name: row.user_set_name.clone(),
            enabled: row.enabled,
        };
        self.ask_setting(move |_, cx| removal(expected.clone(), cx), cx);
    }
    pub(in crate::desktop) fn remove_addon(
        &mut self,
        expected: nuvio_storage::StoredAddon,
        cx: &mut Context<Self>,
    ) {
        self.change_addons(
            move |data| {
                let removed = data.db.remove_addon_if_unchanged(data.profile, &expected);
                match removed.map_err(|error| error.to_string())? {
                    true => Ok(()),
                    false => Err("The addon changed or was removed. Review the current list.".into()),
                }
            },
            cx,
        );
    }
}

/// What came of an address.
enum Found {
    Installed(AddonManifest, Vec<ManagedAddon>),
    /// It wants to know what is watched, so the user has to agree first.
    Asks(AddonManifest),
}
fn stored(data: &Data, manifest: AddonManifest) -> Result<Found> {
    let installed = data.addons().install_inspected(manifest.clone(), true);
    installed.map_err(|error| error.to_string())?;
    Ok(Found::Installed(manifest, data.addon_list()?))
}

/// The rows of the list, by address.
fn rows(a: &Desktop) -> Vec<String> {
    let mut rows: Vec<_> = a.addons.iter().map(|one| one.manifest_url.clone()).collect();
    if let Some(usenet) = &a.native_settings.addons.usenet {
        let at = order::index(&rows, usenet.above.as_deref());
        rows.insert(at.min(rows.len()), USENET.to_owned());
    }
    rows
}
/// The addons and those above built-in Usenet once the row `moving` is at the place of `onto`.
type Order = (Vec<String>, Option<Vec<String>>);
fn moved(addons: &[String], usenet: Option<&Option<Vec<String>>>, moving: &str, onto: &str) -> Option<Order> {
    let mut addons = addons.to_vec();
    let Some(above) = usenet else {
        let from = addons.iter().position(|one| one == moving)?;
        let to = addons.iter().position(|one| one == onto)?;
        let row = addons.remove(from);
        addons.insert(to, row);
        return (from != to).then_some((addons, None));
    };
    let mut above = above.clone();
    let place = |addons: &[String], above: &Option<Vec<String>>, row: &str| {
        let usenet = order::index(addons, above.as_deref());
        if row == USENET {
            return Some(usenet);
        }
        let at = addons.iter().position(|one| one == row)?;
        Some(if at < usenet { at } else { at + 1 })
    };
    let from = place(&addons, &above, moving)?;
    let to = place(&addons, &above, onto)?;
    let address = (moving != USENET).then_some(moving);
    for _ in 0..from.abs_diff(to) {
        let usenet = order::index(&addons, above.as_deref());
        let step = order::move_item(&addons, usenet, address, if to > from { 1 } else { -1 })?;
        if step.addon_urls == addons {
            above = Some(step.addons_above);
        } else {
            addons = step.addon_urls;
        }
    }
    (from != to).then_some((addons, above))
}

pub(in crate::desktop) fn screen(a: &Desktop, cx: &Context<Player>) -> Div {
    let ui = &a.native_settings.addons;
    let compact = is_dragged(cx);
    let part = |key: &str| label(say(cx, key)).px(px(0.));
    let empty = a.addons.is_empty() && !a.loading;
    let empty = empty.then(|| {
        surface_card(a)
            .child(
                words(18., 24.)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(say(cx, "addons_empty_title")),
            )
            .child(
                words(15., 22.)
                    .down(8.)
                    .text_color(rgb(dialog::MUTED))
                    .child(say(cx, "addons_empty_subtitle")),
            )
    });
    let row = |key: String| {
        let addon = a.addons.iter().find(|one| one.manifest_url == key);
        let card = match (addon, &ui.usenet) {
            (Some(addon), _) => addon_card(addon, compact, a, cx),
            (None, Some(usenet)) => usenet_card(usenet, compact, a, cx),
            (None, None) => return None,
        };
        let card = card.id(ElementId::Name(format!("addon-row-{key}").into()));
        let card = landing(card, LIST, key.clone(), a, cx, move |moving, v, cx| {
            v.move_addon_row(moving, &key, cx)
        });
        // Each addon is 18 apart from the one before it, and the parts over them 12.
        Some(div().mt(px(6.)).child(card))
    };
    col()
        .gap(px(12.))
        .child(part("addons_section_overview"))
        .child(overview(a, cx))
        .child(part("addons_section_add_addon"))
        .child(add(ui, a, cx))
        .child(part("addons_section_installed"))
        .children(empty)
        .children(rows(a).into_iter().filter_map(row))
}

fn overview(a: &Desktop, cx: &Context<Player>) -> Div {
    let enabled = a.addons.iter().filter(|one| one.enabled);
    let manifests: Vec<_> = enabled.filter_map(|one| one.manifest.as_ref()).collect();
    let catalogs: usize = manifests.iter().map(|manifest| manifest.catalogs.len()).sum();
    let stat = |count: usize, key: &str| {
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .items_center()
            .child(
                words(26., 30.)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(count.to_string()),
            )
            .child(words(15., 22.).text_color(rgb(dialog::MUTED)).child(say(cx, key)))
    };
    let line = || {
        div()
            .flex_none()
            .w(px(1.))
            .h(px(64.))
            .mx(px(10.))
            .bg(rgba(0xffffff1f))
    };
    surface_card(a)
        .flex_row()
        .items_center()
        .child(stat(a.addons.len(), "addons_overview_addons"))
        .child(line())
        .child(stat(manifests.len(), "addons_overview_active"))
        .child(line())
        .child(stat(catalogs, "addons_overview_catalogs"))
}

fn add(ui: &Ui, a: &Desktop, cx: &Context<Player>) -> Div {
    let active = a.fields.focus == Some(Field::Addon);
    let card = rgb(shell::colors(a).background_card.to_rgb_u32());
    let field = text_field::input(
        Field::Addon,
        "addon-url",
        say(cx, "addons_input_placeholder"),
        a,
        cx,
    )
    .max_w_full()
    .h(px(56.))
    .py(px(0.))
    .px(px(15.))
    .flex()
    .items_center()
    .rounded(px(12.))
    .bg(card)
    .border_color(if active {
        rgb(shell::colors(a).focus_ring.to_rgb_u32())
    } else {
        rgba(0xffffff1f)
    })
    .when(active, |s| s.border_2().px(px(14.)))
    .text_size(px(15. * dialog::SCALE))
    .line_height(px(22. * dialog::SCALE));
    let ready = !a.fields.addon.trim().is_empty();
    let button = primary_button(
        "install-addon",
        say(cx, "addons_install_button"),
        ready,
        a,
        cx,
        |v, cx| v.install(cx),
    );
    let message = (!ui.message.is_empty()).then(|| {
        words(14., 20.)
            .down(14.)
            .text_color(rgb(dialog::DANGER))
            .child(ui.message.clone())
    });
    surface_card(a)
        .child(field)
        .child(button.mt(px(18.)))
        .children(message)
}

/// The top of a card: what stands for the addon, its name and what is said under it, and a switch.
fn head(icon: AnyElement, name: String, about: Option<String>, switch: impl IntoElement, a: &Desktop) -> Div {
    let icon = div()
        .flex_none()
        .size(px(64.))
        .overflow_hidden()
        .rounded(px(20.))
        .flex()
        .items_center()
        .justify_center()
        .bg(rgb(shell::colors(a).background_card.to_rgb_u32()))
        .child(icon);
    let texts = div()
        .flex_1()
        .min_w_0()
        .ml(px(16.))
        .mr(px(12.))
        .child(
            words(26., 30.)
                .line_clamp(2)
                .font_weight(FontWeight::SEMIBOLD)
                .child(name),
        )
        .children(about.map(|about| {
            words(15., 22.)
                .down(8.)
                .text_color(rgb(dialog::MUTED))
                .child(about)
        }));
    div().flex().items_start().child(icon).child(texts).child(switch)
}
fn glyph(icon: &'static str, there: bool) -> AnyElement {
    let ink = rgb(if there { THERE } else { dialog::MUTED });
    svg().path(icon).size(px(34.)).text_color(ink).into_any_element()
}
fn grip(key: &str, name: &str, cx: &Context<Player>) -> Stateful<Div> {
    let moving = key.to_owned();
    let label = say(cx, "action_reorder");
    handle(
        LIST,
        key.to_owned(),
        name.to_owned(),
        label,
        cx,
        move |earlier, v, cx| v.reorder_addon(moving.clone(), earlier, cx),
    )
}
fn actions(all: impl IntoIterator<Item = Stateful<Div>>) -> Div {
    let line = div().mt(px(12.)).flex().items_center().justify_end().gap(px(8.));
    line.children(all)
}

/// `BuiltInUsenetAddonCard`: its place is where its results are listed, and it cannot be removed.
fn usenet_card(usenet: &Usenet, compact: bool, a: &Desktop, cx: &Context<Player>) -> Div {
    let name = say(cx, "usenet_builtin_addon_title");
    let about = (!compact).then(|| say(cx, "usenet_builtin_addon_desc").to_owned());
    let switch = lone_switch("addon-usenet", name, usenet.enabled, a, cx, |v, cx| {
        v.toggle_usenet(cx)
    });
    surface_card(a)
        .child(head(
            glyph("material:roundedDns", true),
            name.into(),
            about,
            switch,
            a,
        ))
        .child(actions([grip(USENET, name, cx)]))
}

/// `InstalledAddonCard`.
fn addon_card(addon: &ManagedAddon, compact: bool, a: &Desktop, cx: &Context<Player>) -> Div {
    let ui = &a.native_settings.addons;
    let name = addon.display_title();
    let key = addon.manifest_url.clone();
    let manifest = addon.manifest.as_ref();
    let logo = manifest.and_then(|manifest| manifest.logo_url.as_ref());
    let images = a.data.as_ref().and_then(|data| data.images.as_ref());
    let icon = match images.zip(logo.filter(|logo| !logo.trim().is_empty())) {
        Some((images, logo)) => a
            .artwork
            .fitted(images.clone(), logo.clone(), 128, 20., ObjectFit::Cover)
            .size_full()
            .into_any_element(),
        None => glyph("material:roundedExtension", manifest.is_some()),
    };
    let version = manifest.filter(|manifest| !manifest.version.is_empty());
    let version = version.map(|manifest| fill(cx, "addons_version_format", &[Arg::Text(&manifest.version)]));
    let row = addon.clone();
    let switch = lone_switch(
        format!("addon-on-{key}"),
        name.clone(),
        addon.enabled,
        a,
        cx,
        move |v, cx| v.toggle_addon(row.clone(), cx),
    );
    let tool = |id: &str, label: &str, icon: &'static str, ink: gpui::Rgba, run: Rc<Run>| {
        let id = format!("{id}-{key}");
        let title = format!("{}: {name}", say(cx, label));
        let address = key.clone();
        controls::icon_button(id.into(), title, icon, ink, cx, move |v, cx| run(v, &address, cx))
    };
    type Run = dyn Fn(&mut Player, &str, &mut Context<Player>);
    let accent = rgb(shell::colors(a).secondary.to_rgb_u32());
    let mut tools = vec![
        grip(&key, &name, cx),
        tool(
            "refresh-addon",
            "addons_refresh",
            "material:refresh",
            accent,
            Rc::new(|v, address, cx| v.refresh_native_addon(address.to_owned(), cx)),
        ),
    ];
    if services::addon_config::configurable(addon) {
        tools.push(tool(
            "configure-addon",
            "addons_configure",
            "material:settings",
            rgb(CONFIGURE),
            Rc::new(|v, address, cx| v.configure_installed_addon(address.to_owned(), cx)),
        ));
    }
    let remove = tool(
        "remove-addon",
        "addons_delete",
        "material:delete",
        rgb(dialog::DANGER),
        Rc::new(|v, address, cx| v.begin_addon_removal(address, cx)),
    );
    #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
    let remove = super::super::catalog_fixture::addon_delete_hit(remove, "trash");
    tools.push(remove);
    let card = surface_card(a)
        .child(head(icon, name.clone(), version, switch, a))
        .child(actions(tools));
    if compact {
        return card;
    }
    let refreshing = ui.refreshing.contains(&key) || addon.is_refreshing;
    let error = ui.errors.get(&key).or(addon.error_message.as_ref());
    card.child(
        div()
            .flex_none()
            .h(px(1.))
            .mt(px(12.))
            .mb(px(18.))
            .bg(rgba(0xffffff1f)),
    )
    .child(badges(addon, refreshing, a, cx))
    .children(details(manifest, refreshing, error, cx))
}
fn badges(addon: &ManagedAddon, refreshing: bool, a: &Desktop, cx: &Context<Player>) -> Div {
    let status = if !addon.enabled {
        "addons_badge_disabled"
    } else if refreshing {
        "addons_badge_refreshing"
    } else if addon.manifest.is_some() {
        "addons_badge_active"
    } else {
        "addons_badge_unavailable"
    };
    let count =
        |key: &str, count: usize| fill(cx, key, &[Arg::Number(i32::try_from(count).unwrap_or(i32::MAX))]);
    let mut said = vec![say(cx, status).to_owned()];
    if let Some(manifest) = &addon.manifest {
        said.push(count("addons_badge_resources", manifest.resources.len()));
        said.push(count("addons_badge_catalogs", manifest.catalogs.len()));
        if manifest.behavior_hints.configurable {
            said.push(say(cx, "addons_badge_configurable").to_owned());
        }
    }
    let said = said.into_iter().map(|text| badge(text, a));
    div().flex().flex_wrap().gap(px(10.)).children(said)
}
fn details(
    manifest: Option<&AddonManifest>,
    refreshing: bool,
    error: Option<&String>,
    cx: &Context<Player>,
) -> Vec<Div> {
    let body = |text: String, ink: u32| words(15., 22.).down(16.).text_color(rgb(ink)).child(text);
    if refreshing {
        let text = say(cx, "addons_loading_manifest_details").to_owned();
        return vec![body(text, dialog::MUTED)];
    }
    let Some(manifest) = manifest else {
        let error = error.cloned().map(|error| body(error, dialog::DANGER));
        return error.into_iter().collect();
    };
    let small = |text: String, ink: u32| words(14., 20.).text_color(rgb(ink)).child(text);
    let about = manifest.description.trim();
    let mut parts = vec![];
    if !about.is_empty() {
        parts.push(body(about.to_owned(), dialog::MUTED));
    }
    let over = if about.is_empty() { 16. } else { 14. };
    parts.push(small(summary(manifest, cx), dialog::MUTED).down(over));
    parts.extend(error.map(|error| small(error.clone(), dialog::DANGER).down(14.)));
    parts
}
/// `manifestSummary`: its kinds, what it answers and for which titles.
fn summary(manifest: &AddonManifest, cx: &gpui::App) -> String {
    let kinds = manifest.types.iter().map(|kind| {
        let mut letters = kind.chars();
        let first = letters
            .next()
            .map(|first| first.to_uppercase().collect::<String>());
        first.unwrap_or_default() + letters.as_str()
    });
    let kinds = kinds.collect::<Vec<_>>().join(" / ");
    let resources = manifest.resources.iter().map(|resource| resource.name.as_str());
    let mut summary = format!("{kinds} • {}", resources.collect::<Vec<_>>().join(", "));
    if !manifest.id_prefixes.is_empty() {
        let rules = i32::try_from(manifest.id_prefixes.len()).unwrap_or(i32::MAX);
        summary += " • ";
        summary += &fill(cx, "addons_summary_id_rules", &[Arg::Number(rules)]);
    }
    if manifest.behavior_hints.p2p {
        summary += " • P2P";
    }
    summary
}

fn installing(a: &Desktop, cx: &Context<Player>) -> Dialog {
    let (title, message, button) = match &a.native_settings.addons.install {
        None => return Dialog::default(),
        Some(Install::Checking) => (
            "addons_modal_checking_title",
            say(cx, "addons_modal_checking_message").to_owned(),
            "addon_installing",
        ),
        Some(Install::Done(name)) => (
            "addons_modal_success_title",
            fill(cx, "addons_modal_success_message", &[Arg::Text(name)]),
            "action_done",
        ),
        Some(Install::Failed(why)) => ("addons_modal_failure_title", why.clone(), "action_close"),
    };
    let busy = matches!(a.native_settings.addons.install, Some(Install::Checking));
    let close = |v: &mut Player, window: &mut Window, cx: &mut Context<Player>| {
        v.close_setting_dialog(window, cx);
    };
    Dialog {
        title: say(cx, title).into(),
        message,
        buttons: vec![dialog::Button::accent(say(cx, button), close).busy(busy)],
        ..Default::default()
    }
}
fn removal(expected: nuvio_storage::StoredAddon, cx: &Context<Player>) -> Dialog {
    Dialog {
        title: say(cx, "addons_delete_confirm_title").into(),
        message: say(cx, "action_delete_confirm_message").into(),
        buttons: vec![
            dialog::Button::plain(say(cx, "action_no"), |v, window, cx| {
                v.close_setting_dialog(window, cx);
            }),
            dialog::Button::danger(say(cx, "action_yes"), move |v, window, cx| {
                v.close_setting_dialog(window, cx);
                v.remove_addon(expected.clone(), cx);
            }),
        ],
        ..Default::default()
    }
}

/// `TrackingAddonConsentDialog`.
fn consent(a: &Desktop, cx: &Context<Player>) -> Dialog {
    let Some((manifest, agreed)) = &a.native_settings.addons.consent else {
        return Dialog::default();
    };
    let (agreed, colors) = (*agreed, shell::colors(a));
    let body = words(14., 20.)
        .id("tracking-consent")
        .max_h(px(320.))
        .overflow_y_scroll()
        .text_color(rgb(dialog::TEXT_SECONDARY))
        .child(fill(
            cx,
            "addons_tracking_consent_body",
            &[Arg::Text(&manifest.name)],
        ));
    let accent = rgb(colors.secondary.to_rgb_u32());
    let check = svg().path("material:check").size(px(16.));
    let tick = div()
        .flex_none()
        .m(px(3.))
        .size(px(18.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(2.))
        .border_2()
        .border_color(if agreed { accent } else { rgb(dialog::MUTED) })
        .when(agreed, |s| {
            s.bg(accent)
                .child(check.text_color(rgb(colors.on_secondary.to_rgb_u32())))
        });
    let text = say(cx, "addons_tracking_consent_checkbox");
    let line = words(14., 20.)
        .boxed()
        .id("tracking-consent-box")
        .role(Role::CheckBox)
        .aria_label(text)
        .aria_toggled(if agreed {
            gpui::Toggled::True
        } else {
            gpui::Toggled::False
        })
        .flex()
        .items_center()
        .gap(px(8.))
        .rounded(px(6.))
        .border_2()
        .border_color(rgba(0))
        .reach(cx)
        .cursor_pointer()
        .focus_visible(|s| s.border_color(rgb(dialog::TEXT)))
        .on_click(cx.listener(|v, _, _, cx| {
            if let Some((_, agreed)) = &mut v.app().native_settings.addons.consent {
                *agreed = !*agreed;
                cx.notify();
            }
        }))
        .child(tick)
        .child(div().flex_1().min_w_0().child(text));
    Dialog {
        title: say(cx, "addons_tracking_consent_title").into(),
        extra: Some(
            div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .child(body)
                .child(line)
                .into_any_element(),
        ),
        buttons: vec![
            dialog::Button::plain(say(cx, "action_cancel"), |v, window, cx| {
                v.close_setting_dialog(window, cx);
            }),
            dialog::Button::accent(say(cx, "addons_install_button"), |v, _, cx| {
                v.accept_tracking_addon(cx)
            })
            .enabled(agreed),
        ],
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_goes_to_the_place_it_was_let_go_at() {
        let list = |names: &str| names.chars().map(String::from).collect::<Vec<_>>();
        let order = |usenet: Option<&Option<Vec<String>>>, moving: &str, onto: &str| {
            moved(&list("abc"), usenet, moving, onto).map(|(addons, above)| (addons.concat(), above))
        };
        assert_eq!(order(None, "a", "c"), Some(("bca".into(), None)));
        assert_eq!(order(None, "c", "a"), Some(("cab".into(), None)));
        assert_eq!(order(None, "b", "b"), None);
        // Usenet is under every addon until it is moved, and moving it changes no addon.
        let last = None;
        let first = order(Some(&last), USENET, "a").unwrap();
        assert_eq!(first, ("abc".into(), Some(vec![])));
        let after_b = Some(list("ab"));
        assert_eq!(
            order(Some(&after_b), USENET, "a"),
            Some(("abc".into(), Some(vec![])))
        );
        // An addon that passes it changes which are above it, and nothing in the account.
        assert_eq!(
            order(Some(&after_b), "c", USENET),
            Some(("abc".into(), Some(list("abc"))))
        );
        // From the top to the bottom it passes two addons and Usenet.
        let (addons, above) = order(Some(&after_b), "a", "c").unwrap();
        assert_eq!(addons, "bca");
        let place = order::index(&list(&addons), above.as_deref());
        assert_eq!(place, 1);
    }
}
