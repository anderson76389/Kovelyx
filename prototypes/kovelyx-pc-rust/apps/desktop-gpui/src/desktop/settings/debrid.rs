//! Settings → Integrations → Connected Services (`DebridSettingsPage.svelte`): the accounts that turn
//! results into links, how results are chosen and sorted, and the templates of their names.
use super::controls::{Dialog, Pick, Row, fill, one_of, outlined, say, section, text_box, words};
use super::*;
use crate::{
    locale_format::Arg,
    services::debrid::{Accounts, Change, Provider, SignIn},
};
use gpui::{AnyElement, rgba};
use nuvio_engines::debrid::{
    DebridAuthMethod,
    settings::{
        DebridStreamAudioChannel as Channel, DebridStreamAudioTag as AudioTag, DebridStreamEncode as Encode,
        DebridStreamLanguage as Language, DebridStreamPreferences, DebridStreamQuality as Quality,
        DebridStreamResolution as Resolution, DebridStreamSortCriterion as Criterion,
        DebridStreamSortDirection as Direction, DebridStreamSortKey as SortKey,
        DebridStreamVisualTag as VisualTag, formatter_defaults,
    },
};

pub(super) const ROUTE: &str = "Connected services";
const FAQ: &str = "https://nuvio.tv/faq#common-cloud-library-and-connected-accounts";

#[derive(Default)]
pub(in crate::desktop) struct Ui {
    accounts: Option<Accounts>,
    /// What is chosen in the open rule, before it is saved.
    draft: Vec<String>,
    /// The code of the open sign-in was copied.
    copied: bool,
}

/// What a rule can be made of.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Resolutions,
    Qualities,
    VisualTags,
    AudioTags,
    Channels,
    Encodes,
    Languages,
    /// Any names, written one to a line.
    Groups,
}
impl Kind {
    /// The stored names and the labels, in their default order.
    fn all(self) -> Vec<(&'static str, &'static str)> {
        macro_rules! names {
            ($all:expr) => {
                $all.into_iter()
                    .map(|value| (value.name(), value.label()))
                    .collect()
            };
        }
        match self {
            Self::Resolutions => names!(Resolution::default_order()),
            Self::Qualities => names!(Quality::default_order()),
            Self::VisualTags => names!(VisualTag::default_order()),
            Self::AudioTags => names!(AudioTag::default_order()),
            Self::Channels => names!(Channel::default_order()),
            Self::Encodes => names!(Encode::default_order()),
            Self::Languages => names!(Language::ALL.iter().copied()),
            Self::Groups => vec![],
        }
    }
}
/// The label in the interface's language, for the ones that have one.
fn named(kind: Kind, name: &str, label: &'static str, cx: &gpui::App) -> &'static str {
    let key = match (kind, name) {
        (_, "UNKNOWN") => "generic_unknown",
        (Kind::Languages, "EN") => "lang_english",
        (Kind::Languages, "HI") => "lang_hindi",
        (Kind::Languages, "IT") => "lang_italian",
        (Kind::Languages, "ES") => "lang_spanish",
        (Kind::Languages, "FR") => "lang_french",
        (Kind::Languages, "DE") => "lang_german",
        (Kind::Languages, "PL") => "lang_polish",
        (Kind::Languages, "CS") => "lang_czech",
        (Kind::Languages, "JA") => "lang_japanese",
        (Kind::Languages, "KO") => "lang_korean",
        (Kind::Languages, "ZH") => "lang_chinese",
        _ => return label,
    };
    say(cx, key)
}

/// A rule: where it is stored, its texts and what it is made of. A preferred list that is cleared goes
/// back to the default order.
struct Rule {
    field: &'static str,
    title: &'static str,
    about: &'static str,
    kind: Kind,
    preferred: bool,
}
const fn rule(field: &'static str, title: &'static str, about: &'static str, kind: Kind) -> Rule {
    Rule {
        field,
        title,
        about,
        kind,
        preferred: false,
    }
}
const fn preferred(field: &'static str, title: &'static str, about: &'static str, kind: Kind) -> Rule {
    Rule {
        preferred: true,
        ..rule(field, title, about, kind)
    }
}
#[rustfmt::skip]
static RULES: [Rule; 23] = [
    preferred("preferredResolutions", "settings_debrid_rule_preferred_resolutions", "settings_debrid_rule_preferred_resolutions_desc", Kind::Resolutions),
    rule("requiredResolutions", "settings_debrid_rule_required_resolutions", "settings_debrid_rule_required_resolutions_desc", Kind::Resolutions),
    rule("excludedResolutions", "settings_debrid_rule_excluded_resolutions", "settings_debrid_rule_excluded_resolutions_desc", Kind::Resolutions),
    preferred("preferredQualities", "settings_debrid_rule_preferred_qualities", "settings_debrid_rule_preferred_qualities_desc", Kind::Qualities),
    rule("requiredQualities", "settings_debrid_rule_required_qualities", "settings_debrid_rule_required_qualities_desc", Kind::Qualities),
    rule("excludedQualities", "settings_debrid_rule_excluded_qualities", "settings_debrid_rule_excluded_qualities_desc", Kind::Qualities),
    preferred("preferredVisualTags", "settings_debrid_rule_preferred_visual_tags", "settings_debrid_rule_preferred_visual_tags_desc", Kind::VisualTags),
    rule("requiredVisualTags", "settings_debrid_rule_required_visual_tags", "settings_debrid_rule_required_visual_tags_desc", Kind::VisualTags),
    rule("excludedVisualTags", "settings_debrid_rule_excluded_visual_tags", "settings_debrid_rule_excluded_visual_tags_desc", Kind::VisualTags),
    preferred("preferredAudioTags", "settings_debrid_rule_preferred_audio_tags", "settings_debrid_rule_preferred_audio_tags_desc", Kind::AudioTags),
    rule("requiredAudioTags", "settings_debrid_rule_required_audio_tags", "settings_debrid_rule_required_audio_tags_desc", Kind::AudioTags),
    rule("excludedAudioTags", "settings_debrid_rule_excluded_audio_tags", "settings_debrid_rule_excluded_audio_tags_desc", Kind::AudioTags),
    preferred("preferredAudioChannels", "settings_debrid_rule_preferred_channels", "settings_debrid_rule_preferred_channels_desc", Kind::Channels),
    rule("requiredAudioChannels", "settings_debrid_rule_required_channels", "settings_debrid_rule_required_channels_desc", Kind::Channels),
    rule("excludedAudioChannels", "settings_debrid_rule_excluded_channels", "settings_debrid_rule_excluded_channels_desc", Kind::Channels),
    preferred("preferredEncodes", "settings_debrid_rule_preferred_encodes", "settings_debrid_rule_preferred_encodes_desc", Kind::Encodes),
    rule("requiredEncodes", "settings_debrid_rule_required_encodes", "settings_debrid_rule_required_encodes_desc", Kind::Encodes),
    rule("excludedEncodes", "settings_debrid_rule_excluded_encodes", "settings_debrid_rule_excluded_encodes_desc", Kind::Encodes),
    rule("preferredLanguages", "settings_debrid_rule_preferred_languages", "settings_debrid_rule_preferred_languages_desc", Kind::Languages),
    rule("requiredLanguages", "settings_debrid_rule_required_languages", "settings_debrid_rule_required_languages_desc", Kind::Languages),
    rule("excludedLanguages", "settings_debrid_rule_excluded_languages", "settings_debrid_rule_excluded_languages_desc", Kind::Languages),
    rule("requiredReleaseGroups", "settings_debrid_rule_required_release_groups", "settings_debrid_rule_required_release_groups_desc", Kind::Groups),
    rule("excludedReleaseGroups", "settings_debrid_rule_excluded_release_groups", "settings_debrid_rule_excluded_release_groups_desc", Kind::Groups),
];

/// `DebridSortProfile`: the orders that can be chosen, of the many that can be stored.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Sorting {
    Original,
    BestQuality,
    Largest,
    Smallest,
    Audio,
    Language,
}
const SORTING: [(Sorting, &str); 6] = [
    (Sorting::Original, "settings_debrid_sort_original"),
    (Sorting::BestQuality, "settings_debrid_sort_best_quality"),
    (Sorting::Largest, "settings_debrid_sort_largest"),
    (Sorting::Smallest, "settings_debrid_sort_smallest"),
    (Sorting::Audio, "settings_debrid_sort_best_audio"),
    (Sorting::Language, "settings_debrid_sort_language"),
];
impl Sorting {
    /// `sortProfileFor`.
    fn of(criteria: &[Criterion]) -> Self {
        let first = |keys: &[SortKey]| {
            criteria.len() >= keys.len()
                && criteria
                    .iter()
                    .zip(keys)
                    .all(|(criterion, key)| *criterion == Criterion::new(*key, Direction::Desc))
        };
        match criteria {
            [] => Self::Original,
            [only] if *only == Criterion::new(SortKey::Size, Direction::Desc) => Self::Largest,
            [only] if *only == Criterion::new(SortKey::Size, Direction::Asc) => Self::Smallest,
            _ if first(&[SortKey::AudioTag, SortKey::AudioChannel]) => Self::Audio,
            _ if first(&[SortKey::Language]) => Self::Language,
            _ => Self::BestQuality,
        }
    }
    /// `sortCriteriaForProfile`.
    fn criteria(self) -> Vec<Criterion> {
        use SortKey::{AudioChannel, AudioTag, Language, Quality, Resolution, Size};
        let keys: &[SortKey] = match self {
            Self::Original => &[],
            Self::BestQuality => return Criterion::default_order(),
            Self::Largest => &[Size],
            Self::Smallest => return vec![Criterion::new(Size, Direction::Asc)],
            Self::Audio => &[AudioTag, AudioChannel, Resolution, Quality, Size],
            Self::Language => &[Language, Resolution, Quality, Size],
        };
        keys.iter()
            .map(|key| Criterion::new(*key, Direction::Desc))
            .collect()
    }
}

const SIZES: [(i32, i32); 6] = [(0, 0), (0, 5), (0, 10), (5, 20), (10, 50), (20, 100)];
/// The limits: where they are stored, their texts and what can be chosen.
type Limit = (&'static str, &'static str, &'static str, [i32; 5]);
#[rustfmt::skip]
const LIMITS: [Limit; 3] = [
    ("maxResults", "settings_debrid_max_results", "settings_debrid_max_results_desc", [0, 5, 10, 20, 50]),
    ("maxPerResolution", "settings_debrid_per_resolution_limit", "settings_debrid_per_resolution_limit_desc", [0, 1, 2, 3, 5]),
    ("maxPerQuality", "settings_debrid_per_quality_limit", "settings_debrid_per_quality_limit_desc", [0, 1, 2, 3, 5]),
];

fn accounts(a: &Desktop) -> Option<&Accounts> {
    a.native_settings.debrid.accounts.as_ref()
}
fn provider<'a>(a: &'a Desktop, id: &str) -> Option<&'a Provider> {
    accounts(a)?
        .view
        .providers
        .iter()
        .find(|provider| provider.id == id)
}
fn listed(a: &Desktop, field: &str) -> Vec<String> {
    let found = accounts(a).and_then(|accounts| accounts.view.stream_preferences.get(field));
    found
        .and_then(|names| serde_json::from_value(names.clone()).ok())
        .unwrap_or_default()
}
fn number(a: &Desktop, field: &str) -> i32 {
    let found = accounts(a).and_then(|accounts| accounts.view.stream_preferences.get(field)?.as_i64());
    found.unwrap_or_default() as i32
}
fn sorting(a: &Desktop) -> Sorting {
    let saved = accounts(a).and_then(|accounts| accounts.view.stream_preferences.get("sortCriteria"));
    let criteria: Option<Vec<Criterion>> = saved.and_then(|saved| serde_json::from_value(saved.clone()).ok());
    Sorting::of(&criteria.unwrap_or_default())
}

type Done = std::result::Result<(), String>;
impl Player {
    pub(in crate::desktop) fn load_debrid(&mut self, cx: &mut Context<Self>) {
        self.app().native_settings.debrid = Ui::default();
        self.read_debrid(cx);
    }
    pub(in crate::desktop) fn read_debrid(&mut self, cx: &mut Context<Self>) {
        self.read_for_page(
            |page| matches!(page, Page::Setting(open) if open == ROUTE),
            |data| Ok(data.debrid_accounts()),
            |v, accounts, cx| {
                let connected = accounts.sign_in.as_ref().is_some_and(|sign_in| sign_in.connected);
                let ui = &mut v.app().native_settings.debrid;
                ui.copied = false;
                ui.accounts = Some(accounts);
                if connected {
                    v.drop_setting_dialog(cx);
                }
            },
            cx,
        );
    }

    fn debrid_work<F>(
        &mut self,
        work: impl FnOnce(Data) -> F,
        then: impl FnOnce(&mut Self, Done, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) where
        F: Future<Output = Done> + Send + 'static,
    {
        let Some(data) = self.app().data.clone() else {
            return;
        };
        let profile = data.profile;
        let work = rt().spawn(work(data));
        cx.spawn(async move |this, cx| {
            let done = work.await.unwrap_or_else(|error| Err(error.to_string()));
            let _ = this.update(cx, |v, cx| {
                let open = v.desktop.as_ref().and_then(|a| a.data.as_ref());
                if open.is_some_and(|data| data.profile == profile) {
                    then(v, done, cx);
                    v.read_debrid(cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }
    fn change_debrid(&mut self, change: Change, cx: &mut Context<Self>) {
        let say = |v: &mut Self, done: Done, _: &mut Context<Self>| {
            if let Err(why) = done {
                v.app().notify(why);
            }
        };
        self.debrid_work(async move |data| data.change_debrid(change).await, say, cx);
    }
    /// Changes the fields of the rules that are given.
    fn change_debrid_rules(&mut self, changes: Vec<(&str, serde_json::Value)>, cx: &mut Context<Self>) {
        let Some(accounts) = accounts(self.app()) else {
            return;
        };
        let mut rules = accounts.view.stream_preferences.clone();
        for (field, value) in changes {
            rules[field] = value;
        }
        match serde_json::from_value::<DebridStreamPreferences>(rules) {
            Ok(value) => self.change_debrid(
                Change::StreamPreferences {
                    value: Box::new(value),
                },
                cx,
            ),
            Err(error) => self.app().notify(error.to_string()),
        }
    }

    fn open_debrid_sign_in(&mut self, id: String, cx: &mut Context<Self>) {
        let connected = provider(self.app(), &id).is_some_and(|provider| provider.connected);
        let asked = id.clone();
        self.ask_until(
            move |a, cx| sign_in_dialog(&asked, a, cx),
            |v, cx| {
                v.app().native_settings.debrid.copied = false;
                if let Some(data) = v.app().data.clone() {
                    rt().spawn_blocking(move || data.leave_debrid_sign_in());
                }
                cx.notify();
            },
            cx,
        );
        if !connected {
            self.begin_debrid_sign_in(id, false, cx);
        }
    }
    fn begin_debrid_sign_in(&mut self, id: String, again: bool, cx: &mut Context<Self>) {
        self.debrid_work(
            async move |data| data.begin_debrid_sign_in(id, again).await,
            |v, done, _| {
                if let Err(why) = done {
                    v.app().notify(why);
                }
            },
            cx,
        );
    }

    fn save_debrid_key(&mut self, id: String, key: String, cx: &mut Context<Self>) {
        let a = self.app();
        if a.native_settings.asking {
            return;
        }
        a.native_settings.asking = true;
        a.native_settings.text_error.clear();
        self.debrid_work(
            async move |data| data.set_debrid_key(id, key).await,
            |v, done, cx| {
                v.app().native_settings.asking = false;
                match done {
                    Ok(()) => {
                        v.drop_setting_dialog(cx);
                    }
                    Err(_) => {
                        let why = say(cx, "settings_debrid_key_invalid").to_owned();
                        v.app().native_settings.text_error = why;
                    }
                }
            },
            cx,
        );
        cx.notify();
    }
}

pub(super) fn screen(p: Div, a: &Desktop, cx: &Context<Player>) -> Div {
    let Some(accounts) = accounts(a) else { return p };
    let view = &accounts.view;
    let part = |title: &str, rows: Vec<Row>| section(say(cx, title), rows, a, cx);
    let p = p
        .child(part("settings_debrid_section_title", service(accounts, cx)))
        .child(part(
            "settings_debrid_section_providers",
            view.providers.iter().map(|each| account(each, cx)).collect(),
        ));
    let p = if view.can_resolve_playable_links {
        p.child(part(
            "settings_debrid_section_instant_playback",
            preparation(accounts, cx),
        ))
        .child(part("settings_debrid_section_result_management", results(a, cx)))
    } else {
        p
    };
    let accent = shell::colors(a).secondary.to_rgb_u32();
    let label = say(cx, "settings_debrid_learn_more");
    let more = words(14., 20.)
        .boxed()
        .id("debrid-learn-more")
        .role(Role::Button)
        .aria_label(label)
        .min_h(px(40.))
        .px(px(12.))
        .flex()
        .items_center()
        .rounded(px(20.))
        .border_2()
        .border_color(rgba(0))
        .text_color(rgb(accent))
        .font_weight(FontWeight::MEDIUM)
        .reach(cx)
        .cursor_pointer()
        .hover(|s| s.bg(rgba(accent << 8 | 20)))
        .focus_visible(|s| s.border_color(rgb(dialog::TEXT)))
        .on_click(cx.listener(|_, _, _, cx| cx.open_url(FAQ)))
        .child(label);
    p.child(part(
        "settings_debrid_section_formatting",
        formatting(accounts, cx),
    ))
    .child(div().flex().justify_center().pt(px(4.)).pb(px(10.)).child(more))
}

fn service(accounts: &Accounts, cx: &Context<Player>) -> Vec<Row> {
    let view = &accounts.view;
    let mut rows = vec![
        Row::note("debrid-notice", say(cx, "settings_debrid_experimental_notice")),
        Row::switch(
            "debrid-cloud",
            say(cx, "settings_debrid_cloud_library"),
            say(cx, "settings_debrid_cloud_library_description"),
            view.can_use_cloud_library,
            |value, v, cx| v.change_debrid(Change::CloudLibraryEnabled { value }, cx),
        )
        .enabled(view.has_cloud_library_provider),
        Row::switch(
            "debrid-links",
            say(cx, "settings_debrid_enable"),
            say(cx, "settings_debrid_enable_description"),
            view.can_resolve_playable_links,
            |value, v, cx| v.change_debrid(Change::Enabled { value }, cx),
        )
        .enabled(view.has_resolver_provider),
    ];
    let active = view.active_resolver_provider_id.as_ref();
    let active = view
        .providers
        .iter()
        .find(|provider| Some(&provider.id) == active);
    if let Some(active) = active.filter(|_| view.resolver_provider_ids.len() > 1)
        && view.can_resolve_playable_links
    {
        let row = Row::open(
            "debrid-resolver",
            say(cx, "settings_debrid_resolve_with"),
            say(cx, "settings_debrid_resolve_with_description"),
            |v, cx| v.ask_setting(resolvers, cx),
        );
        rows.push(row.value(active.display_name.clone()));
    }
    if !view.has_resolver_provider {
        rows.push(Row::note(
            "debrid-key-first",
            say(cx, "settings_debrid_add_key_first"),
        ));
    }
    rows
}

fn account(provider: &Provider, cx: &Context<Player>) -> Row {
    let (id, name) = (provider.id.clone(), &provider.display_name);
    let code = provider.auth_method == DebridAuthMethod::DeviceCode;
    let about = if code {
        "settings_debrid_provider_device_description"
    } else {
        "settings_debrid_provider_description"
    };
    let state = match &provider.masked_key {
        Some(key) => key.clone(),
        None if code && provider.connected => say(cx, "settings_debrid_connected").to_owned(),
        None => say(cx, "settings_debrid_not_set").to_owned(),
    };
    let row = Row::open(
        format!("debrid-account-{id}"),
        name.clone(),
        fill(cx, about, &[Arg::Text(name)]),
        move |v, cx| {
            let id = id.clone();
            if code {
                v.open_debrid_sign_in(id, cx);
            } else {
                let asked = id.clone();
                v.ask_in(
                    Field::SettingSecret,
                    String::new(),
                    move |a, cx| key_dialog(&asked, a, cx),
                    move |v, cx| save_key(&id, v, cx),
                    cx,
                );
            }
        },
    );
    row.value(state)
}

fn preparation(accounts: &Accounts, cx: &Context<Player>) -> Vec<Row> {
    let limit = accounts.view.instant_playback_preparation_limit;
    let mut rows = vec![Row::switch(
        "debrid-prepare",
        say(cx, "settings_debrid_prepare_instant_playback"),
        say(cx, "settings_debrid_prepare_instant_playback_description"),
        limit > 0,
        |on, v, cx| {
            use nuvio_engines::debrid::settings::DEBRID_PREPARE_INSTANT_PLAYBACK_DEFAULT_LIMIT as USUAL;
            let value = if on { USUAL } else { 0 };
            v.change_debrid(Change::InstantPlaybackPreparationLimit { value }, cx)
        },
    )];
    if limit > 0 {
        rows.push(Row::open(
            "debrid-prepare-count",
            say(cx, "settings_debrid_prepare_stream_count"),
            links(limit, cx),
            |v, cx| v.ask_setting(prepared, cx),
        ));
    }
    rows
}

fn results(a: &Desktop, cx: &Context<Player>) -> Vec<Row> {
    let limit = |i: usize| {
        let (field, title, about, _) = LIMITS[i];
        let row = Row::open(field, say(cx, title), say(cx, about), move |v, cx| {
            v.ask_setting(move |a, cx| limits(i, a, cx), cx)
        });
        row.value(at_most(number(a, field), cx))
    };
    let chosen = sorting(a);
    let chosen = SORTING.iter().find(|(sorting, _)| *sorting == chosen);
    let sort = Row::open(
        "sortCriteria",
        say(cx, "settings_debrid_sort_results"),
        say(cx, "settings_debrid_sort_results_desc"),
        |v, cx| v.ask_setting(orders, cx),
    );
    let size = Row::open(
        "sizeRange",
        say(cx, "settings_debrid_size_range"),
        say(cx, "settings_debrid_size_range_desc"),
        |v, cx| v.ask_setting(sizes, cx),
    );
    let mut rows = vec![
        limit(0),
        sort.value(chosen.map_or("", |(_, key)| say(cx, key))),
        limit(1),
        limit(2),
        size.value(between(number(a, "sizeMinGb"), number(a, "sizeMaxGb"), cx)),
    ];
    rows.extend(RULES.iter().map(|rule| {
        let count = listed(a, rule.field).len() as i32;
        let state = if count == 0 {
            say(cx, "settings_debrid_selection_any").to_owned()
        } else {
            fill(cx, "settings_debrid_selection_count", &[Arg::Number(count)])
        };
        let open = move |v: &mut Player, cx: &mut Context<Player>| open_rule(rule, v, cx);
        Row::open(rule.field, say(cx, rule.title), say(cx, rule.about), open).value(state)
    }));
    rows
}

fn formatting(accounts: &Accounts, cx: &Context<Player>) -> Vec<Row> {
    let view = &accounts.view;
    let template = |id: &'static str, name: bool| {
        let (title, usual, text) = if name {
            (
                NAME,
                formatter_defaults::NAME_TEMPLATE,
                &view.stream_name_template,
            )
        } else {
            let usual = formatter_defaults::DESCRIPTION_TEMPLATE;
            (DESCRIPTION, usual, &view.stream_description_template)
        };
        let about = format!("{title}_description");
        let row = Row::open(id, say(cx, title), say(cx, &about), move |v, cx| {
            open_template(name, v, cx)
        });
        row.value(preview(text, usual, cx))
    };
    vec![
        template("debrid-name-template", true),
        template("debrid-description-template", false),
        Row::open(
            "debrid-detailed",
            say(cx, "settings_debrid_formatter_detailed_title"),
            say(cx, "settings_debrid_formatter_detailed_subtitle"),
            |v, cx| v.change_debrid(Change::DetailedStreamTemplates, cx),
        )
        .value(say(cx, "settings_debrid_formatter_detailed_action")),
        Row::switch(
            "debrid-servers",
            say(cx, "settings_debrid_format_server_results"),
            say(cx, "settings_debrid_format_server_results_description"),
            view.format_server_results,
            |value, v, cx| v.change_debrid(Change::FormatServerResults { value }, cx),
        ),
        Row::open(
            "debrid-reset",
            say(cx, "settings_debrid_formatter_reset_title"),
            say(cx, "settings_debrid_formatter_reset_subtitle"),
            |v, cx| v.change_debrid(Change::ResetStreamTemplates, cx),
        )
        .value(say(cx, "action_reset")),
    ]
}
const NAME: &str = "settings_debrid_name_template";
const DESCRIPTION: &str = "settings_debrid_description_template";

/// `prepareCountLabel`.
fn links(limit: i32, cx: &gpui::App) -> String {
    match limit {
        1 => say(cx, "settings_debrid_prepare_count_one").to_owned(),
        many => fill(cx, "settings_debrid_prepare_count_many", &[Arg::Number(many)]),
    }
}
/// `streamMaxResultsLabel`.
fn at_most(count: i32, cx: &gpui::App) -> String {
    match count {
        ..=0 => say(cx, "settings_debrid_results_all").to_owned(),
        count => fill(cx, "settings_debrid_results_count", &[Arg::Number(count)]),
    }
}
/// `sizeRangeLabel`.
fn between(from: i32, to: i32, cx: &gpui::App) -> String {
    let (low, high) = (Arg::Number(from), Arg::Number(to));
    match (from > 0, to > 0) {
        (false, false) => say(cx, "settings_debrid_selection_any").to_owned(),
        (false, true) => fill(cx, "settings_debrid_size_up_to", &[high]),
        (true, false) => fill(cx, "settings_debrid_size_min", &[low]),
        (true, true) => fill(cx, "settings_debrid_size_range_value", &[low, high]),
    }
}
/// `templatePreview`: the first line, or the name of a template everybody has.
fn preview(text: &str, usual: &str, cx: &gpui::App) -> String {
    const SHOWN: usize = 28;
    let trimmed = text.trim();
    let first = trimmed.lines().next().unwrap_or_default().trim();
    if trimmed.is_empty() {
        say(cx, "settings_debrid_template_original_format").to_owned()
    } else if trimmed == usual.trim() {
        say(cx, "settings_debrid_template_default_format").to_owned()
    } else if first.chars().count() <= SHOWN {
        first.to_owned()
    } else {
        let start: String = first.chars().take(SHOWN).collect();
        start + "..."
    }
}

/// A list without a button, as these dialogs are.
fn choose(title: &str, picks: Vec<Pick>) -> Dialog {
    Dialog {
        bare: true,
        ..one_of(title, picks)
    }
}
fn resolvers(a: &Desktop, cx: &Context<Player>) -> Dialog {
    let Some(accounts) = accounts(a) else {
        return Dialog::default();
    };
    let view = &accounts.view;
    let able = |provider: &&Provider| view.resolver_provider_ids.contains(&provider.id);
    let pick = |provider: &Provider| {
        let value = provider.id.clone();
        let chosen = view.active_resolver_provider_id.as_ref() == Some(&value);
        Pick::new(provider.display_name.clone(), chosen, move |v, cx| {
            let value = value.clone();
            v.change_debrid(Change::PreferredResolverProviderId { value }, cx)
        })
    };
    let picks = view.providers.iter().filter(able).map(pick).collect();
    choose(say(cx, "settings_debrid_resolve_with"), picks)
}
fn prepared(a: &Desktop, cx: &Context<Player>) -> Dialog {
    let now = accounts(a).map(|accounts| accounts.view.instant_playback_preparation_limit);
    let pick = |value: i32| {
        Pick::new(links(value, cx), now == Some(value), move |v, cx| {
            v.change_debrid(Change::InstantPlaybackPreparationLimit { value }, cx)
        })
    };
    let warning = say(cx, "settings_debrid_prepare_stream_count_warning");
    Dialog {
        foot: vec![controls::note(warning)],
        ..choose(
            say(cx, "settings_debrid_prepare_stream_count"),
            [1, 2, 3, 5].map(pick).into(),
        )
    }
}
fn limits(i: usize, a: &Desktop, cx: &Context<Player>) -> Dialog {
    let (field, _, _, counts) = LIMITS[i];
    let now = number(a, field);
    let pick = |count: i32| {
        Pick::new(at_most(count, cx), now == count, move |v, cx| {
            v.change_debrid_rules(vec![(field, count.into())], cx)
        })
    };
    // Every one of them is called the same upstream too.
    choose(say(cx, "settings_debrid_max_results"), counts.map(pick).into())
}
fn orders(a: &Desktop, cx: &Context<Player>) -> Dialog {
    let now = sorting(a);
    let pick = |(sorting, key): (Sorting, &str)| {
        Pick::new(say(cx, key), now == sorting, move |v, cx| {
            if let Ok(criteria) = serde_json::to_value(sorting.criteria()) {
                v.change_debrid_rules(vec![("sortCriteria", criteria)], cx)
            }
        })
    };
    choose(say(cx, "settings_debrid_sort_results"), SORTING.map(pick).into())
}
fn sizes(a: &Desktop, cx: &Context<Player>) -> Dialog {
    let now = (number(a, "sizeMinGb"), number(a, "sizeMaxGb"));
    let pick = |(from, to): (i32, i32)| {
        Pick::new(between(from, to, cx), now == (from, to), move |v, cx| {
            v.change_debrid_rules(vec![("sizeMinGb", from.into()), ("sizeMaxGb", to.into())], cx)
        })
    };
    choose(say(cx, "settings_debrid_size_range"), SIZES.map(pick).into())
}

fn open_rule(rule: &'static Rule, v: &mut Player, cx: &mut Context<Player>) {
    let now = listed(v.app(), rule.field);
    if rule.kind == Kind::Groups {
        let text = now.join("\n");
        let show = move |a: &Desktop, cx: &Context<Player>| groups(rule, a, cx);
        v.ask_in(Field::SettingArea, text, show, |_, _| {}, cx);
    } else {
        v.app().native_settings.debrid.draft = now;
        v.ask_setting(move |a, cx| choices(rule, a, cx), cx);
    }
}
fn save_rule(rule: &'static Rule, names: Vec<String>, v: &mut Player, cx: &mut Context<Player>) {
    let names = if names.is_empty() && rule.preferred {
        let all = rule.kind.all().into_iter();
        all.map(|(name, _)| name.to_owned()).collect()
    } else {
        names
    };
    v.change_debrid_rules(vec![(rule.field, names.into())], cx);
}
/// `DebridMultiChoiceDialog`.
fn choices(rule: &'static Rule, a: &Desktop, cx: &Context<Player>) -> Dialog {
    let draft = &a.native_settings.debrid.draft;
    let pick = |(name, label): (&'static str, &'static str)| {
        let chosen = draft.iter().any(|chosen| chosen == name);
        Pick::new(named(rule.kind, name, label, cx), chosen, move |v, cx| {
            let draft = &mut v.app().native_settings.debrid.draft;
            if chosen {
                draft.retain(|chosen| chosen != name);
            } else {
                draft.push(name.to_owned());
            }
            cx.notify();
        })
    };
    Dialog {
        many: true,
        buttons: vec![
            dialog::Button::plain(say(cx, "action_clear"), |v, _, cx| {
                v.app().native_settings.debrid.draft.clear();
                cx.notify();
            }),
            dialog::Button::accent(say(cx, "action_save"), move |v, window, cx| {
                let names = std::mem::take(&mut v.app().native_settings.debrid.draft);
                v.close_setting_dialog(window, cx);
                save_rule(rule, names, v, cx);
            }),
        ],
        ..one_of(
            say(cx, rule.title),
            rule.kind.all().into_iter().map(pick).collect(),
        )
    }
}
/// The names in a text with one to a line, or with commas between them, each once.
fn names_in(text: &str) -> Vec<String> {
    let mut names: Vec<String> = vec![];
    for name in text.split(['\n', ',']).map(str::trim) {
        if !name.is_empty() && !names.iter().any(|known| known == name) {
            names.push(name.to_owned());
        }
    }
    names
}
/// `DebridTextListDialog`.
fn groups(rule: &'static Rule, a: &Desktop, cx: &Context<Player>) -> Dialog {
    let title = say(cx, rule.title);
    Dialog {
        title: title.into(),
        message: say(cx, "settings_debrid_release_groups_hint").into(),
        extra: Some(text_box("debrid-groups", title, (120., 280.), a, cx).into_any_element()),
        buttons: vec![
            dialog::Button::plain(say(cx, "action_clear"), |v, _, cx| rewrite("", v, cx)),
            dialog::Button::accent(say(cx, "action_save"), move |v, window, cx| {
                let names = names_in(v.app().fields.get(Field::SettingArea));
                v.close_setting_dialog(window, cx);
                save_rule(rule, names, v, cx);
            }),
        ],
        ..Default::default()
    }
}
/// Puts another text into the open box.
fn rewrite(text: &str, v: &mut Player, cx: &mut Context<Player>) {
    let fields = &mut v.app().fields;
    text.clone_into(fields.get_mut(Field::SettingArea));
    fields.focus_on(Field::SettingArea);
    cx.notify();
}

/// `DebridTemplateDialog`.
fn open_template(name: bool, v: &mut Player, cx: &mut Context<Player>) {
    let Some(accounts) = accounts(v.app()) else { return };
    let (title, usual, text) = if name {
        let text = accounts.view.stream_name_template.clone();
        (NAME, formatter_defaults::NAME_TEMPLATE, text)
    } else {
        let text = accounts.view.stream_description_template.clone();
        (DESCRIPTION, formatter_defaults::DESCRIPTION_TEMPLATE, text)
    };
    let show = move |a: &Desktop, cx: &Context<Player>| {
        let label = say(cx, title);
        let cancel = dialog::Button::plain(say(cx, "action_cancel"), |v, window, cx| {
            v.close_setting_dialog(window, cx);
        });
        let save = dialog::Button::accent(say(cx, "action_save"), move |v, window, cx| {
            let value = v.app().fields.get(Field::SettingArea).to_owned();
            v.close_setting_dialog(window, cx);
            let change = if name {
                Change::StreamNameTemplate { value }
            } else {
                Change::StreamDescriptionTemplate { value }
            };
            v.change_debrid(change, cx);
        });
        Dialog {
            title: label.into(),
            message: say(cx, &format!("{title}_description")).into(),
            extra: Some(text_box("debrid-template", label, (140., 280.), a, cx).into_any_element()),
            buttons: vec![
                dialog::Button::plain(say(cx, "action_reset"), move |v, _, cx| rewrite(usual, v, cx)),
                cancel,
                save,
            ],
            ..Default::default()
        }
    };
    v.ask_in(Field::SettingArea, text, show, |_, _| {}, cx);
}

/// `DebridApiKeyDialog`.
fn key_dialog(id: &str, a: &Desktop, cx: &Context<Player>) -> Dialog {
    let name = provider(a, id).map_or("", |provider| provider.display_name.as_str());
    let with = |key: &str| fill(cx, key, &[Arg::Text(name)]);
    let idle = !a.native_settings.asking;
    let hint = with("settings_debrid_dialog_placeholder");
    let (cleared, saved) = (id.to_owned(), id.to_owned());
    let save = if idle { "action_save" } else { "action_saving" };
    Dialog {
        title: with("settings_debrid_dialog_title"),
        message: with("settings_debrid_dialog_subtitle"),
        error: a.native_settings.text_error.clone(),
        extra: Some(outlined(Field::SettingSecret, "debrid-key", "", &hint, a, cx).into_any_element()),
        buttons: vec![
            dialog::Button::plain(say(cx, "action_cancel"), |v, window, cx| {
                v.close_setting_dialog(window, cx);
            }),
            dialog::Button::plain(say(cx, "action_clear"), move |v, _, cx| {
                v.save_debrid_key(cleared.clone(), String::new(), cx)
            })
            .enabled(idle),
            dialog::Button::accent(say(cx, save), move |v, _, cx| save_key(&saved, v, cx))
                .enabled(idle && !a.fields.get(Field::SettingSecret).trim().is_empty()),
        ],
        ..Default::default()
    }
}
fn save_key(id: &str, v: &mut Player, cx: &mut Context<Player>) {
    let key = v.app().fields.get(Field::SettingSecret).trim().to_owned();
    if !key.is_empty() {
        v.save_debrid_key(id.to_owned(), key, cx);
    }
}

/// `DebridDeviceAuthDialog`.
fn sign_in_dialog(id: &str, a: &Desktop, cx: &Context<Player>) -> Dialog {
    let Some(provider) = provider(a, id) else {
        return Dialog::default();
    };
    let with = |key: &str| fill(cx, key, &[Arg::Text(&provider.display_name)]);
    let cancel = dialog::Button::plain(say(cx, "action_cancel"), |v, window, cx| {
        v.close_setting_dialog(window, cx);
    });
    let mut buttons = vec![cancel];
    let id = id.to_owned();
    if provider.connected {
        buttons.push(dialog::Button::danger(
            say(cx, "settings_debrid_disconnect"),
            move |v, _, cx| {
                let id = id.clone();
                let leave = |v: &mut Player, _, cx: &mut Context<Player>| {
                    v.drop_setting_dialog(cx);
                };
                v.debrid_work(async move |data| data.disconnect_debrid(id), leave, cx);
            },
        ));
        return Dialog {
            title: with("settings_debrid_disconnect_provider"),
            message: with("settings_debrid_device_auth_connected"),
            buttons,
            ..Default::default()
        };
    }
    let sign_in = accounts(a).and_then(|accounts| accounts.sign_in.as_ref());
    let sign_in = sign_in.filter(|sign_in| sign_in.provider_id == provider.id);
    let sign_in = sign_in.filter(|sign_in| !sign_in.is_starting && !sign_in.connected);
    if let Some(sign_in) = sign_in {
        match &sign_in.verification_url {
            _ if sign_in.user_code.is_none() => {
                let again = move |v: &mut Player, _: &mut Window, cx: &mut Context<Player>| {
                    v.begin_debrid_sign_in(id.clone(), true, cx)
                };
                buttons.push(dialog::Button::plain(say(cx, "action_retry"), again));
            }
            Some(page) => {
                let page = page.clone();
                let open = move |_: &mut Player, _: &mut Window, cx: &mut Context<Player>| cx.open_url(&page);
                let label = say(cx, "settings_debrid_device_auth_open");
                buttons.push(dialog::Button::accent(label, open));
            }
            None => {}
        }
    }
    let body = match sign_in {
        Some(sign_in) => progress(sign_in, a, cx),
        None => div()
            .flex()
            .items_center()
            .gap(px(12.))
            .child(toast::indicator("debrid-starting", 18., Duration::ZERO, a))
            .child(
                words(14., 20.)
                    .text_color(rgb(dialog::MUTED))
                    .child(say(cx, "settings_debrid_device_auth_starting")),
            )
            .into_any_element(),
    };
    Dialog {
        title: with("settings_debrid_connect_provider"),
        extra: Some(body),
        buttons,
        ..Default::default()
    }
}
/// The code, where it goes and what the service says.
fn progress(sign_in: &SignIn, a: &Desktop, cx: &Context<Player>) -> AnyElement {
    let muted = rgb(dialog::MUTED);
    let copied = a.native_settings.debrid.copied;
    let mut body = div().w_full().flex().flex_col().gap(px(12.));
    if let Some(code) = &sign_in.user_code {
        let copy = code.clone();
        let card = div()
            .id("debrid-code")
            .role(Role::Button)
            .aria_label(code.clone())
            .w_full()
            .p(px(12.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .rounded(px(12.))
            .border_2()
            .border_color(rgba(0))
            .bg(rgba(0xffffff14))
            .reach(cx)
            .cursor_pointer()
            .focus_visible(|s| s.border_color(rgb(dialog::TEXT)))
            .on_click(cx.listener(move |v, _, _, cx| {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(copy.clone()));
                v.app().native_settings.debrid.copied = true;
                cx.notify();
            }))
            .child(
                words(24., 32.)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(code.clone()),
            )
            .children(sign_in.friendly_verification_url.clone().map(|page| {
                words(14., 20.)
                    .text_color(rgb(shell::colors(a).secondary.to_rgb_u32()))
                    .child(page)
            }));
        let about = say(cx, "settings_debrid_device_auth_instructions");
        body = body
            .child(words(14., 20.).text_color(muted).child(about))
            .child(card);
    }
    let status = if copied {
        Some(say(cx, "settings_debrid_device_auth_code_copied").to_owned())
    } else {
        let said = sign_in.status_message.as_ref();
        said.map(|said| crate::locale_format::message(cx, said))
    };
    if let Some(status) = status {
        let wrong = sign_in.status_is_error && !copied;
        let turning = sign_in
            .is_polling
            .then(|| toast::indicator("debrid-polling", 16., Duration::ZERO, a));
        let ink = if wrong { rgb(dialog::DANGER) } else { muted };
        body = body.child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .children(turning)
                .child(words(12., 16.).text_color(ink).child(status)),
        );
    }
    body.into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stored_order_is_shown_by_the_name_it_was_chosen_with() {
        for (sorting, _) in SORTING {
            assert_eq!(Sorting::of(&sorting.criteria()), sorting);
        }
        // An order nobody can choose here.
        let odd = [
            Criterion::new(SortKey::Encode, Direction::Asc),
            Criterion::new(SortKey::Size, Direction::Desc),
        ];
        assert_eq!(Sorting::of(&odd), Sorting::BestQuality);
    }

    #[test]
    fn every_rule_and_limit_is_one_of_the_stored_preferences() {
        let mut saved = DebridStreamPreferences::default().to_full_json();
        for rule in &RULES {
            assert!(saved[rule.field].is_array(), "{}", rule.field);
            let names: Vec<_> = rule.kind.all().into_iter().map(|(name, _)| name).collect();
            saved[rule.field] = names.into();
        }
        for (field, ..) in LIMITS {
            assert!(saved[field].is_i64(), "{field}");
        }
        assert!(saved["sizeMinGb"].is_i64() && saved["sizeMaxGb"].is_i64());
        assert!(serde_json::from_value::<DebridStreamPreferences>(saved).is_ok());
    }

    #[test]
    fn release_groups_are_read_line_by_line() {
        assert_eq!(names_in(" ONE\nTWO, THREE\n\nONE,"), ["ONE", "TWO", "THREE"]);
        assert!(names_in(" \n,").is_empty());
    }
}
