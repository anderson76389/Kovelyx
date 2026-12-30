//! Settings → Content & Discovery → Plugins (`PluginsSettingsPage.svelte`,
//! `PluginSettingsDialog.svelte`): the repositories of the profile and the providers in them.
//! Providers run for a search, for a test and to describe their settings, and never by themselves.
use super::controls::{Dialog, fill, label, say, words};
use super::pieces::{badge, lone_switch, surface_card, switch_beside};
use super::*;
use crate::locale_format::Arg;
use gpui::{AnyElement, Rgba, rgba, svg};
use nuvio_gpui_tracking::{AddPluginRepositoryResult, PluginRuntimeResult, PluginScraper, PluginsUiState};
use serde_json::{Map, Value};
use std::collections::HashMap;

pub(super) const ROUTE: &str = "Plugins";
/// Shown of the results of a test.
const RESULTS: usize = 8;
const GREEN: u32 = 0x68b76a;

#[derive(Default)]
pub(in crate::desktop) struct Ui {
    state: Option<PluginsUiState>,
    /// How often it was changed or read: only the last answer is shown.
    turn: u64,
    adding: bool,
    /// What became of the repository that was added last.
    message: Option<String>,
    testing: Option<String>,
    /// What the last test of a provider found, or why it could not run.
    tests: HashMap<String, Vec<Found>>,
    /// The provider whose settings are open.
    configured: Option<Configured>,
}
/// One result of a test: its title, and its address or the error.
struct Found(String, String);

struct Configured {
    id: String,
    name: String,
    fields: Vec<Described>,
    values: Map<String, Value>,
    /// The choice whose options are shown.
    open: Option<usize>,
}
/// A field as the provider describes it.
#[derive(Clone, Debug, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Described {
    #[serde(rename = "type")]
    kind: Option<String>,
    key: Option<String>,
    label: Option<String>,
    description: Option<String>,
    placeholder: Option<String>,
    default_value: Value,
    options: Vec<Choice>,
}
#[derive(Clone, Debug, Default, serde::Deserialize)]
#[serde(default)]
struct Choice {
    value: String,
    label: String,
}
impl Described {
    fn kind(&self) -> &str {
        self.kind.as_deref().unwrap_or("info")
    }
    fn saved<'a>(&self, values: &'a Map<String, Value>) -> Option<&'a Value> {
        values.get(self.key.as_deref().unwrap_or_default())
    }
    fn text(&self, values: &Map<String, Value>) -> String {
        let saved = self.saved(values).and_then(Value::as_str);
        saved.unwrap_or_default().to_owned()
    }
    fn chosen(&self, values: &Map<String, Value>) -> String {
        let saved = self.saved(values).and_then(Value::as_str);
        saved
            .or(self.default_value.as_str())
            .unwrap_or_default()
            .to_owned()
    }
    fn on(&self, values: &Map<String, Value>) -> bool {
        let saved = self.saved(values).and_then(Value::as_bool);
        saved.or(self.default_value.as_bool()).unwrap_or(false)
    }
}
/// The fields a provider describes. One that cannot be read is left out, as the others still work.
fn described(layout: &str) -> Vec<Described> {
    let fields = serde_json::from_str::<Vec<Value>>(layout).unwrap_or_default();
    let objects = fields.into_iter().filter(Value::is_object);
    objects
        .filter_map(|field| serde_json::from_value(field).ok())
        .collect()
}

/// What the shared code calls an error is the name of a text, or the text itself.
fn worded(text: &str, cx: &gpui::App) -> String {
    let known = text
        .starts_with("plugins_")
        .then(|| crate::locale::resource(cx, text, ""));
    known.filter(|known| !known.is_empty()).unwrap_or(text).to_owned()
}

pub(super) fn load(v: &mut Player, cx: &mut Context<Player>) {
    let ui = &mut v.app().native_settings.plugins;
    *ui = Ui {
        turn: ui.turn,
        ..Ui::default()
    };
    v.app().fields.get_mut(Field::PluginRepository).clear();
    v.plugin_work(async |data| data.plugin_repositories().open().await, cx);
}

type Done = std::result::Result<PluginsUiState, String>;
#[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
impl Ui {
    pub(super) fn shown(&self) -> Option<&PluginsUiState> {
        self.state.as_ref()
    }
    /// How much the test of a provider found.
    pub(super) fn tested(&self) -> Option<usize> {
        self.tests.values().next().map(Vec::len)
    }
}
impl Player {
    /// Changes the repositories, and shows what they are then.
    fn plugin_work<F>(&mut self, work: impl FnOnce(Data) -> F, cx: &mut Context<Self>)
    where
        F: Future<Output = Done> + Send + 'static,
    {
        let a = self.app();
        let Some(data) = a.data.clone() else { return };
        let profile = data.profile;
        a.native_settings.plugins.turn += 1;
        let turn = a.native_settings.plugins.turn;
        let work = rt().spawn(work(data));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(state)) = work.await else { return };
            let _ = this.update(cx, |v, cx| {
                let Some(a) = v.desktop.as_mut() else { return };
                let same = a.data.as_ref().is_some_and(|data| data.profile == profile);
                if same && a.native_settings.plugins.turn == turn {
                    a.native_settings.plugins.state = Some(state);
                    cx.notify();
                }
            });
        })
        .detach();
    }
    /// A repository was updated, or the account brought others.
    pub(in crate::desktop) fn plugin_news(&mut self, cx: &mut Context<Self>) {
        if matches!(&self.app().page, Page::Setting(page) if page == ROUTE) {
            self.plugin_work(async |data| data.plugin_repositories().now().await, cx);
        }
    }
    pub(in crate::desktop) fn add_plugin_repository(&mut self, cx: &mut Context<Self>) {
        let a = self.app();
        let address = a.fields.get(Field::PluginRepository).trim().to_owned();
        let ui = &mut a.native_settings.plugins;
        if address.is_empty() {
            ui.message = Some(say(cx, "plugins_error_enter_repo_url").to_owned());
            return cx.notify();
        }
        let Some(data) = a.data.clone().filter(|_| !ui.adding) else {
            return;
        };
        ui.adding = true;
        ui.message = None;
        let profile = data.profile;
        let added = rt().spawn(async move { data.plugin_repositories().add(&address).await });
        cx.spawn(async move |this, cx| {
            let added = added.await.unwrap_or_else(|error| Err(error.to_string()));
            let _ = this.update(cx, |v, cx| {
                let Some(a) = v.desktop.as_mut() else { return };
                if a.data.as_ref().is_none_or(|data| data.profile != profile) {
                    return;
                }
                a.native_settings.plugins.adding = false;
                let message = match added {
                    Ok(AddPluginRepositoryResult::Success(repository)) => {
                        a.fields.get_mut(Field::PluginRepository).clear();
                        fill(cx, "plugins_message_installed", &[Arg::Text(&repository.name)])
                    }
                    Ok(AddPluginRepositoryResult::Error(why)) | Err(why) => worded(&why, cx),
                };
                v.app().native_settings.plugins.message = Some(message);
                v.plugin_news(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    pub(in crate::desktop) fn plugin_address_edited(&mut self) {
        self.app().native_settings.plugins.message = None;
    }
    fn test_plugin(&mut self, id: String, cx: &mut Context<Self>) {
        let a = self.app();
        let Some(data) = a.data.clone() else { return };
        let profile = data.profile;
        a.native_settings.plugins.testing = Some(id.clone());
        let tested = id.clone();
        let run = rt().spawn(async move { data.plugin_repositories().test(&tested).await });
        cx.spawn(async move |this, cx| {
            let found = run.await.unwrap_or_else(|error| Err(error.to_string()));
            let _ = this.update(cx, |v, cx| {
                let Some(a) = v.desktop.as_mut() else { return };
                if a.data.as_ref().is_none_or(|data| data.profile != profile) {
                    return;
                }
                let one = |found: PluginRuntimeResult| Found(found.title, found.url);
                let found = match found {
                    Ok(found) => found.into_iter().map(one).collect(),
                    // A failed test is one result that says why.
                    Err(why) => {
                        let why = Some(worded(&why, cx)).filter(|why| !why.trim().is_empty());
                        let why = why.unwrap_or_else(|| say(cx, "plugins_test_failed").to_owned());
                        vec![Found(say(cx, "plugins_test_error_title").to_owned(), why)]
                    }
                };
                let ui = &mut a.native_settings.plugins;
                ui.tests.insert(id.clone(), found);
                if ui.testing.as_ref() == Some(&id) {
                    ui.testing = None;
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    /// Opens the settings a provider describes, when it describes any.
    fn configure_plugin(&mut self, id: String, name: String, cx: &mut Context<Self>) {
        let Some(data) = self.app().data.clone() else {
            return;
        };
        let profile = data.profile;
        let asked = id.clone();
        let read = rt().spawn(async move {
            let plugins = data.plugin_repositories();
            let layout = plugins.layout(&asked).await.ok().flatten()?;
            let saved = plugins.settings(&asked).ok().flatten();
            Some((layout, saved))
        });
        cx.spawn(async move |this, cx| {
            let Ok(Some((layout, saved))) = read.await else {
                return;
            };
            let _ = this.update(cx, |v, cx| {
                let Some(a) = v.desktop.as_mut() else { return };
                let here = matches!(&a.page, Page::Setting(page) if page == ROUTE);
                let same = a.data.as_ref().is_some_and(|data| data.profile == profile);
                if !here || !same || a.native_settings.controls.modal() {
                    return;
                }
                let values = saved.and_then(|saved| serde_json::from_str(&saved).ok());
                let configured = Configured {
                    id,
                    name,
                    fields: described(&layout),
                    values: values.unwrap_or_default(),
                    open: None,
                };
                for (place, field) in texts(&configured.fields) {
                    *a.fields.get_mut(place) = field.text(&configured.values);
                }
                a.native_settings.plugins.configured = Some(configured);
                v.ask_until(settings_dialog, settings_closed, cx);
            });
        })
        .detach();
    }
}

/// The fields for texts, with their places in the form.
fn texts(fields: &[Described]) -> impl Iterator<Item = (Field, &Described)> {
    let texts = fields.iter().filter(|field| field.kind() == "text");
    texts
        .take(FORM)
        .enumerate()
        .map(|(place, field)| (Field::Form(place as u8), field))
}
fn settings_closed(v: &mut Player, _: &mut Context<Player>) {
    let a = v.app();
    if let Some(configured) = a.native_settings.plugins.configured.take() {
        for (place, _) in texts(&configured.fields) {
            a.fields.get_mut(place).clear();
        }
    }
}
fn set(v: &mut Player, field: usize, value: Value, cx: &mut Context<Player>) {
    let Some(configured) = &mut v.app().native_settings.plugins.configured else {
        return;
    };
    let key = configured.fields.get(field).and_then(|field| field.key.clone());
    if let Some(key) = key.filter(|key| !key.is_empty()) {
        configured.values.insert(key, value);
    }
    configured.open = None;
    cx.notify();
}
fn save_settings(v: &mut Player, window: &mut Window, cx: &mut Context<Player>) {
    let a = v.app();
    if let (Some(configured), Some(data)) = (&a.native_settings.plugins.configured, a.data.clone()) {
        let mut values = configured.values.clone();
        for (place, field) in texts(&configured.fields) {
            let text = a.fields.get(place).to_owned();
            // One that was never written in stays out of what is saved.
            if let Some(key) = field.key.clone().filter(|key| !key.is_empty())
                && text != field.text(&configured.values)
            {
                values.insert(key, Value::String(text));
            }
        }
        let (id, values) = (configured.id.clone(), Value::Object(values).to_string());
        a.after_saving(move || {
            let _ = data.plugin_repositories().save_settings(&id, values);
        });
    }
    v.close_setting_dialog(window, cx);
}

pub(super) fn screen(p: Div, a: &Desktop, cx: &Context<Player>) -> Div {
    let ui = &a.native_settings.plugins;
    let Some(state) = &ui.state else { return p };
    let mut repositories: Vec<_> = state.repositories.iter().collect();
    repositories.sort_by_cached_key(|one| one.name.to_lowercase());
    let named = |address: &str| {
        let known = state.repositories.iter().find(|one| one.manifest_url == address);
        known.map(|one| one.name.as_str())
    };
    let mut providers: Vec<_> = state.scrapers.iter().collect();
    providers.sort_by_cached_key(|one| {
        let repository = named(&one.repository_url).unwrap_or(&one.repository_url);
        (repository.to_lowercase(), one.name.to_lowercase())
    });
    let part = |key: &str| label(say(cx, key)).px(px(0.));
    let empty = |title: Option<&str>, text: &str| {
        surface_card(a)
            .children(title.map(|title| {
                words(18., 24.)
                    .under(8.)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(say(cx, title))
            }))
            .child(
                words(15., 22.)
                    .text_color(rgb(dialog::MUTED))
                    .child(say(cx, text)),
            )
            .into_any_element()
    };
    let mut p = p
        .gap(px(12.))
        .child(part("plugins_section_overview"))
        .child(overview(state, a, cx))
        .child(part("plugins_section_add_repo"))
        .child(add(ui, a, cx))
        .child(part("plugins_section_installed_repos"));
    if repositories.is_empty() {
        p = p.child(empty(
            Some("plugins_empty_repos_title"),
            "plugins_empty_repos_subtitle",
        ));
    }
    p = p
        .children(repositories.into_iter().map(|one| repository(one, a, cx)))
        .child(part("plugins_section_providers"));
    if providers.is_empty() {
        p = p.child(empty(None, "plugins_empty_providers"));
    }
    p.children(
        providers
            .into_iter()
            .map(|one| provider(one, named(&one.repository_url), a, cx)),
    )
}

fn count(cx: &gpui::App, key: &str, count: usize) -> String {
    fill(cx, key, &[Arg::Number(i32::try_from(count).unwrap_or(i32::MAX))])
}
fn badges(all: impl IntoIterator<Item = String>, a: &Desktop) -> Div {
    let all = all.into_iter().map(|text| badge(text, a));
    div().flex().flex_wrap().gap(px(10.)).children(all)
}
fn rule() -> Div {
    div().flex_none().h(px(1.)).bg(rgba(0xffffff1f))
}
fn round(
    id: String,
    label: impl Into<SharedString>,
    icon: &'static str,
    ink: Rgba,
    enabled: bool,
    cx: &Context<Player>,
    run: impl Fn(&mut Player, &mut Context<Player>) + 'static,
) -> Stateful<Div> {
    let button = div()
        .id(ElementId::Name(id.into()))
        .role(Role::Button)
        .aria_label(label.into())
        .flex_none()
        .size(px(40.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(20.))
        .border_2()
        .border_color(rgba(0))
        .child(svg().path(icon).size(px(22.)).text_color(ink));
    if !enabled {
        return button.opacity(0.38);
    }
    button
        .reach(cx)
        .cursor_pointer()
        .focus_visible(|s| s.border_color(rgb(dialog::TEXT)))
        .on_click(cx.listener(move |v, _, _, cx| run(v, cx)))
}

fn overview(state: &PluginsUiState, a: &Desktop, cx: &Context<Player>) -> Div {
    let on = if state.plugins_enabled {
        "plugins_badge_enabled"
    } else {
        "plugins_badge_disabled"
    };
    let counts = [
        count(cx, "plugins_badge_repos", state.repositories.len()),
        count(cx, "plugins_badge_providers", state.scrapers.len()),
        say(cx, on).to_owned(),
    ];
    let switch = |id, title: &str, about: &str, on, run: fn(bool, &mut Player, &mut Context<Player>)| {
        let look = words(15., 22.).font_weight(FontWeight::MEDIUM);
        let about = words(14., 20.)
            .text_color(rgb(dialog::MUTED))
            .child(say(cx, about));
        // The description is under the title, and both are before the switch.
        div()
            .relative()
            .child(switch_beside(look, id, say(cx, title), on, a, cx, run))
            .child(about.pr(px(68.)).mt(px(-11.)))
    };
    surface_card(a)
        .child(badges(counts, a))
        .child(div().h(px(12.)))
        .child(switch(
            "plugins-enabled",
            "plugins_enable_globally_title",
            "plugins_enable_globally_desc",
            state.plugins_enabled,
            |on, v, cx| v.plugin_work(async move |data| data.plugin_repositories().enable(on).await, cx),
        ))
        .child(rule().my(px(12.)))
        .child(switch(
            "plugins-group",
            "plugins_group_by_repo_title",
            "plugins_group_by_repo_desc",
            state.group_streams_by_repository,
            |on, v, cx| v.plugin_work(async move |data| data.plugin_repositories().group(on).await, cx),
        ))
}

fn add(ui: &Ui, a: &Desktop, cx: &Context<Player>) -> Div {
    let colors = shell::colors(a);
    let active = a.fields.focus == Some(Field::PluginRepository);
    let hint = say(cx, "plugins_input_manifest_placeholder");
    let field = text_field::input(Field::PluginRepository, "plugin-repository", hint, a, cx)
        .max_w_full()
        .h(px(56.))
        .py(px(0.))
        .px(px(15.))
        .flex()
        .items_center()
        .rounded(px(12.))
        .border_color(if active {
            rgb(colors.focus_ring.to_rgb_u32())
        } else {
            rgba(0xffffff1f)
        })
        .bg(rgba(0))
        .text_size(px(15. * dialog::SCALE))
        .line_height(px(22. * dialog::SCALE));
    let ready = !a.fields.get(Field::PluginRepository).trim().is_empty() && !ui.adding;
    let text = if ui.adding {
        "plugins_button_installing"
    } else {
        "plugins_button_install_repo"
    };
    let button = pieces::primary_button("plugin-add", say(cx, text), ready, a, cx, |v, cx| {
        v.add_plugin_repository(cx)
    });
    surface_card(a)
        .child(field)
        .child(button.mt(px(16.)))
        .children(ui.message.clone().map(|message| {
            words(14., 20.)
                .down(12.)
                .text_color(rgb(dialog::MUTED))
                .child(message)
        }))
}

fn repository(
    one: &nuvio_core::plugins::PluginRepositoryItem,
    a: &Desktop,
    cx: &Context<Player>,
) -> AnyElement {
    let muted = rgb(dialog::MUTED);
    let address = one.manifest_url.clone();
    let id = |part: &str| format!("plugin-{part}-{address}");
    let accent = rgb(shell::colors(a).secondary.to_rgb_u32());
    let (updated, removed) = (address.clone(), address.clone());
    let refresh = round(
        id("refresh"),
        say(cx, "plugins_cd_refresh_repo"),
        "material:refresh",
        accent,
        !one.is_refreshing,
        cx,
        move |v, cx| {
            let address = updated.clone();
            v.plugin_work(
                async move |data| data.plugin_repositories().refresh(&address).await,
                cx,
            )
        },
    );
    let remove = round(
        id("remove"),
        say(cx, "plugins_cd_delete_repo"),
        "material:deleteOutline",
        rgb(dialog::DANGER),
        true,
        cx,
        move |v, cx| {
            let address = removed.clone();
            v.plugin_work(
                async move |data| data.plugin_repositories().remove(&address).await,
                cx,
            )
        },
    );
    let version = one.version.as_ref().filter(|version| !version.is_empty());
    let texts = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .child(
            words(26., 30.)
                .line_clamp(2)
                .font_weight(FontWeight::SEMIBOLD)
                .child(one.name.clone()),
        )
        .children(version.map(|version| {
            let version = fill(cx, "plugins_repo_version", &[Arg::Text(version)]);
            words(15., 22.).down(6.).text_color(muted).child(version)
        }))
        .child(
            words(14., 20.)
                .down(8.)
                .line_clamp(2)
                .text_color(muted)
                .child(address.clone()),
        );
    let head = div()
        .flex()
        .items_start()
        .gap(px(12.))
        .child(texts)
        .child(div().flex_none().flex().gap(px(4.)).child(refresh).child(remove));
    let providers = usize::try_from(one.scraper_count).unwrap_or_default();
    let mut said = vec![count(cx, "plugins_badge_providers", providers)];
    said.extend(
        one.is_refreshing
            .then(|| say(cx, "plugins_badge_refreshing").to_owned()),
    );
    let error = one.error_message.as_ref().map(|error| {
        words(14., 20.)
            .down(10.)
            .text_color(rgb(dialog::DANGER))
            .child(worded(error, cx))
    });
    surface_card(a)
        .child(head)
        .child(badges(said, a).mt(px(14.)))
        .children(error)
        .into_any_element()
}

fn provider(one: &PluginScraper, repository: Option<&str>, a: &Desktop, cx: &Context<Player>) -> AnyElement {
    let ui = &a.native_settings.plugins;
    let muted = rgb(dialog::MUTED);
    let accent = rgb(shell::colors(a).secondary.to_rgb_u32());
    let dot = if one.enabled { rgb(GREEN) } else { muted };
    let about = if one.description.is_empty() {
        say(cx, "plugins_provider_no_description").to_owned()
    } else {
        one.description.clone()
    };
    let repository = repository.unwrap_or_else(|| say(cx, "plugins_repo_fallback_label"));
    let texts = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(2.))
        .child(words(12., 16.).text_color(muted).child(repository.to_owned()))
        .child(
            words(15., 22.)
                .font_weight(FontWeight::MEDIUM)
                .child(one.name.clone()),
        )
        .child(words(14., 20.).text_color(muted).child(about));
    let settings = one.has_settings.then(|| {
        let (id, name) = (one.id.clone(), one.name.clone());
        round(
            format!("plugin-settings-{id}"),
            format!("{name} settings"),
            "material:settings",
            accent,
            true,
            cx,
            move |v, cx| v.configure_plugin(id.clone(), name.clone(), cx),
        )
    });
    let (id, on) = (one.id.clone(), one.enabled);
    let switch = if one.manifest_enabled {
        lone_switch(
            format!("plugin-on-{id}"),
            one.name.clone(),
            on,
            a,
            cx,
            move |v, cx| {
                let id = id.clone();
                let work = async move |data: Data| data.plugin_repositories().enable_provider(&id, !on).await;
                v.plugin_work(work, cx)
            },
        )
        .into_any_element()
    } else {
        let id = format!("plugin-on-{id}").into();
        controls::switch(&id, on, false, controls::OUTLINE, a, cx).into_any_element()
    };
    let mut said = vec![
        one.supported_types.join(" | "),
        fill(cx, "plugins_provider_version", &[Arg::Text(&one.version)]),
    ];
    if !one.manifest_enabled {
        said.push(say(cx, "plugins_provider_disabled_by_repo").to_owned());
    }
    let head = div()
        .flex()
        .items_start()
        .gap(px(10.))
        .child(div().flex_none().size(px(8.)).mt(px(6.)).rounded_full().bg(dot))
        .child(texts)
        .child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(4.))
                .children(settings)
                .child(switch),
        );
    let testing = ui.testing.as_ref() == Some(&one.id);
    let text = if testing {
        "plugins_button_testing"
    } else {
        "plugins_button_test_provider"
    };
    let id = one.id.clone();
    let colors = shell::colors(a);
    let test = words(14., 20.)
        .boxed()
        .id(ElementId::Name(format!("plugin-test-{id}").into()))
        .role(Role::Button)
        .aria_label(format!("{}: {}", say(cx, text), one.name))
        .down(12.)
        .h(px(36.))
        .px(px(14.))
        .flex()
        .items_center()
        .rounded(px(12.))
        .border_2()
        .border_color(rgba(0))
        .bg(accent)
        .text_color(rgb(colors.on_secondary.to_rgb_u32()))
        .font_weight(FontWeight::SEMIBOLD)
        .map(|s| {
            if testing {
                return s.opacity(0.5);
            }
            s.reach(cx)
                .cursor_pointer()
                .focus_visible(|s| s.border_color(rgb(dialog::TEXT)))
                .on_click(cx.listener(move |v, _, _, cx| v.test_plugin(id.clone(), cx)))
        })
        .child(say(cx, text));
    #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
    let test = test.relative().child(pieces::marked(say(cx, text).into()));
    let found = ui.tests.get(&one.id).filter(|found| !found.is_empty());
    let found = found.map(|found| {
        let row = |Found(title, address): &Found| {
            let bolt = svg()
                .path("material:bolt")
                .size(px(24.))
                .flex_none()
                .text_color(accent);
            let texts = div()
                .flex_1()
                .min_w_0()
                .child(words(16., 24.).truncate().child(title.clone()))
                .child(
                    words(14., 20.)
                        .line_clamp(2)
                        .text_color(rgb(dialog::TEXT_SECONDARY))
                        .child(address.clone()),
                );
            div()
                .flex()
                .items_start()
                .gap(px(8.))
                .mb(px(6.))
                .child(bolt)
                .child(texts)
        };
        div()
            .child(rule().mt(px(12.)))
            .child(words(16., 24.).down(12.).under(8.).child(count(
                cx,
                "plugins_test_results_count",
                found.len(),
            )))
            .children(found.iter().take(RESULTS).map(row))
    });
    surface_card(a)
        .child(head)
        .child(badges(said, a).mt(px(12.)))
        .child(div().flex().child(test))
        .children(found)
        .into_any_element()
}

fn settings_dialog(a: &Desktop, cx: &Context<Player>) -> Dialog {
    let Some(configured) = &a.native_settings.plugins.configured else {
        return Dialog::default();
    };
    let mut places = texts(&configured.fields).map(|(place, _)| place);
    let fields = configured.fields.iter().enumerate();
    let fields = fields.map(|(at, field)| {
        let place = (field.kind() == "text").then(|| places.next()).flatten();
        described_field(at, field, place, configured, a, cx)
    });
    let list = div()
        .id("plugin-settings")
        .max_h(px(520.))
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .gap(px(16.))
        .children(fields);
    let button = |id: &'static str, key: &str, accent: bool| {
        let colors = shell::colors(a);
        words(14., 20.)
            .boxed()
            .id(id)
            .role(Role::Button)
            .aria_label(say(cx, key))
            .min_h(px(40.))
            .px(px(16.))
            .flex()
            .items_center()
            .rounded(px(20.))
            .border_2()
            .border_color(rgba(0))
            .when(accent, |s| {
                s.bg(rgb(colors.secondary.to_rgb_u32()))
                    .text_color(rgb(colors.on_secondary.to_rgb_u32()))
            })
            .font_weight(FontWeight::SEMIBOLD)
            .reach(cx)
            .cursor_pointer()
            .focus_visible(|s| s.border_color(rgb(dialog::TEXT)))
            .child(say(cx, key))
    };
    let cancel = button("plugin-settings-cancel", "action_cancel", false);
    let cancel = cancel.on_click(cx.listener(|v, _, window, cx| {
        v.close_setting_dialog(window, cx);
    }));
    let save = button("plugin-settings-save", "action_save", true);
    let save = save.on_click(cx.listener(|v, _, window, cx| save_settings(v, window, cx)));
    let buttons = div().flex().justify_end().gap(px(8.)).child(cancel).child(save);
    Dialog {
        title: format!("{} {}", configured.name, say(cx, "compose_settings_page_root")),
        extra: Some(
            div()
                .flex()
                .flex_col()
                .gap(px(16.))
                .child(list)
                .child(buttons)
                .into_any_element(),
        ),
        bare: true,
        ..Default::default()
    }
}
fn described_field(
    at: usize,
    field: &Described,
    place: Option<Field>,
    configured: &Configured,
    a: &Desktop,
    cx: &Context<Player>,
) -> AnyElement {
    let label = field.label.clone().unwrap_or_default();
    let values = &configured.values;
    let name = words(14., 20.)
        .font_weight(FontWeight::SEMIBOLD)
        .child(label.clone());
    let about = field.description.clone().filter(|about| !about.is_empty());
    let about = about.map(|about| controls::note(about).into_any_element());
    let group = div().flex_none().flex().flex_col().gap(px(4.));
    match (field.kind(), place) {
        ("header", _) => words(16., 24.)
            .down(8.)
            .text_color(rgb(shell::colors(a).secondary.to_rgb_u32()))
            .font_weight(FontWeight::SEMIBOLD)
            .child(label)
            .into_any_element(),
        ("info", _) => words(14., 20.)
            .text_color(rgb(dialog::MUTED))
            .child(label)
            .into_any_element(),
        ("text", Some(place)) => {
            let hint = field.placeholder.clone().unwrap_or_default();
            let active = a.fields.focus == Some(place);
            let id = pieces::SLOTS[at.min(pieces::SLOTS.len() - 1)];
            let input = text_field::input(place, id, &hint, a, cx)
                .aria_label(label)
                .max_w_full()
                .h(px(48.))
                .py(px(0.))
                .px(px(13.))
                .flex()
                .items_center()
                .rounded(px(12.))
                .border_color(if active {
                    rgb(shell::colors(a).focus_ring.to_rgb_u32())
                } else {
                    rgba(0xffffff1f)
                })
                .bg(rgba(0))
                .text_size(px(15. * dialog::SCALE))
                .line_height(px(22. * dialog::SCALE));
            group.child(name).child(input).children(about).into_any_element()
        }
        ("select", _) => {
            let chosen = field.chosen(values);
            let known = field.options.iter().find(|option| option.value == chosen);
            let shown = known
                .map(|option| option.label.clone())
                .filter(|label| !label.is_empty());
            let shown = shown.unwrap_or_else(|| {
                let kept = Some(chosen.clone()).filter(|chosen| !chosen.is_empty());
                kept.unwrap_or_else(|| "Select option".into())
            });
            let open = configured.open == Some(at);
            let arrow = svg().path("material:arrowDownward").size(px(20.));
            let button = words(15., 22.)
                .boxed()
                .id(("plugin-select", at))
                .role(Role::Button)
                .aria_label(format!("{label}: {shown}"))
                .aria_expanded(open)
                .w_full()
                .min_h(px(48.))
                .px(px(13.))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .rounded(px(14.))
                .border_1()
                .border_color(rgba(0xffffff1f))
                .reach(cx)
                .cursor_pointer()
                .focus_visible(|s| s.border_color(rgb(dialog::TEXT)))
                .on_click(cx.listener(move |v, _, _, cx| {
                    if let Some(configured) = &mut v.app().native_settings.plugins.configured {
                        configured.open = (configured.open != Some(at)).then_some(at);
                        cx.notify();
                    }
                }))
                .child(div().min_w_0().truncate().child(shown))
                .child(arrow.flex_none().text_color(rgb(dialog::TEXT)));
            let menu = open.then(|| options(at, field, &chosen, a, cx));
            group
                .child(name)
                .child(button)
                .children(menu)
                .children(about)
                .into_any_element()
        }
        ("toggle", _) => {
            let look = words(15., 22.).font_weight(FontWeight::MEDIUM);
            let on = field.on(values);
            let id = pieces::SLOTS[at.min(pieces::SLOTS.len() - 1)];
            let switch = switch_beside(look, id, label, on, a, cx, move |on, v, cx| {
                set(v, at, Value::Bool(on), cx)
            });
            let about = field.description.clone().filter(|about| !about.is_empty());
            let about = about.map(|about| {
                words(14., 20.)
                    .pr(px(68.))
                    .down(-11.)
                    .text_color(rgb(dialog::MUTED))
                    .child(about)
            });
            div().flex_none().child(switch).children(about).into_any_element()
        }
        _ => div().into_any_element(),
    }
}
/// The options of a choice, under it.
fn options(at: usize, field: &Described, chosen: &str, a: &Desktop, cx: &Context<Player>) -> AnyElement {
    let option = |(n, option): (usize, &Choice)| {
        let value = option.value.clone();
        words(14., 20.)
            .id(("plugin-option", n))
            .role(Role::MenuItem)
            .aria_label(option.label.clone())
            .aria_selected(option.value == chosen)
            .flex_none()
            .px(px(12.))
            .around(10.)
            .rounded(px(10.))
            .when(option.value == chosen, |s| s.bg(rgba(0xffffff14)))
            .hover(|s| s.bg(rgba(0xffffff14)))
            .reach(cx)
            .cursor_pointer()
            .focus_visible(|s| s.bg(rgba(0xffffff14)))
            .on_click(cx.listener(move |v, _, _, cx| set(v, at, Value::String(value.clone()), cx)))
            .child(option.label.clone())
    };
    div()
        .id("plugin-options")
        .w(gpui::relative(0.8))
        .max_w(px(340.))
        .max_h(px(240.))
        .overflow_y_scroll()
        .p(px(6.))
        .flex()
        .flex_col()
        .rounded(px(14.))
        .bg(rgb(shell::colors(a).background_card.to_rgb_u32()))
        .shadow_md()
        .children(field.options.iter().enumerate().map(option))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_provider_describes_its_own_fields() {
        let layout = r#"[
            {"type": "header", "label": "Account"},
            {"type": "text", "key": "token", "label": "Token", "isPassword": true},
            {"type": "select", "key": "quality", "defaultValue": "hd",
             "options": [{"value": "hd", "label": "HD"}, {"value": "4k", "label": "4K"}]},
            {"type": "toggle", "key": "dubs", "defaultValue": true},
            "not a field", {"type": "select", "options": "none"}, {"type": "text", "key": "host"}
        ]"#;
        let fields = described(layout);
        let kinds: Vec<_> = fields.iter().map(Described::kind).collect();
        assert_eq!(kinds, ["header", "text", "select", "toggle", "text"]);
        let places: Vec<_> = texts(&fields)
            .map(|(place, field)| (place, field.key.clone()))
            .collect();
        assert_eq!(places[1], (Field::Form(1), Some("host".into())));
        let mut values = Map::new();
        assert_eq!(
            (fields[2].chosen(&values).as_str(), fields[3].on(&values)),
            ("hd", true)
        );
        values.insert("quality".into(), json!("4k"));
        values.insert("dubs".into(), json!(false));
        assert_eq!(
            (fields[2].chosen(&values).as_str(), fields[3].on(&values)),
            ("4k", false)
        );
        assert!(described("{}").is_empty());
    }
}
