//! Settings → Integrations → Usenet (`views/settings/usenet/*`): the sources of the profile, how
//! their results are listed and played, and what was measured. Nothing in it knows a service: the
//! user writes every address.
use super::controls::{Dialog, Pick, Row, card, divider, fill, group, label, line, say, titled, words};
use super::*;
use crate::{
    locale_format::{Arg, Moment, moment_text},
    services::usenet::measurements::Snapshot,
};
use nuvio_engines::usenet::{
    model::{
        UsenetConfiguration, UsenetIndexer, UsenetProvider, UsenetSort, UsenetSourceConfiguration,
        is_valid_user_agent,
    },
    newznab::state::{UsenetIndexerProblem, UsenetIndexerStatus},
    ranking::profile::{PRESET_LANGUAGES, StreamRankingPreset},
    startup_report::UsenetStartupReport,
};
use std::collections::HashMap;

mod measured;
mod parts;
mod sorting;
mod sources;
mod tuning;

pub(super) const ALL: &str = "Usenet";
pub(super) const SORTING: &str = "Usenet sorting";
pub(super) const STATS: &str = "Usenet statistics";
pub(super) const DIAGNOSTICS: &str = "Usenet diagnostics";
pub(in crate::desktop) fn is(page: &str) -> bool {
    matches!(page, ALL | SORTING | STATS | DIAGNOSTICS)
}

/// What the pages show, and what is written in them.
#[derive(Default)]
pub(in crate::desktop) struct Ui {
    saved: Option<Saved>,
    statuses: HashMap<String, UsenetIndexerStatus>,
    /// Whether it was looked for already, and what was found.
    startup: Option<Option<UsenetStartupReport>>,
    counts: Option<Snapshot>,
    /// How often something was changed or read: only the last answer is shown.
    turn: u64,
    sheet: Option<sources::Sheet>,
    tune: Option<tuning::Tune>,
    editor: sorting::Editor,
}
/// `UsenetUiState`.
struct Saved {
    sources: UsenetSourceConfiguration,
    engine: UsenetConfiguration,
    /// The stored sources could not be read.
    error: bool,
}
impl Saved {
    fn read(data: &Data) -> Self {
        let sources = data.usenet_profile_config();
        Self {
            error: sources.is_err(),
            sources: sources.unwrap_or_default(),
            engine: data.usenet_engine(),
        }
    }
}
type Read = (Saved, Option<UsenetStartupReport>, Option<Snapshot>);
fn read_all(data: &Data) -> Read {
    let counts = data.usenet_counts().ok().flatten();
    (Saved::read(data), data.tracking().usenet().last_startup(), counts)
}

/// Opens one of the pages. The sources stay in memory only while one of them is open.
pub(super) fn load(v: &mut Player, page: &str, cx: &mut Context<Player>) {
    let ui = &mut v.app().native_settings.usenet;
    ui.sheet = None;
    ui.tune = None;
    if page == SORTING {
        ui.editor = Default::default();
        sorting::start(v.app());
    }
    v.read_usenet(cx);
}
/// The same after a page over it was left.
pub(in crate::desktop) fn resume(v: &mut Player, cx: &mut Context<Player>) {
    let a = v.app();
    let Page::Setting(page) = &a.page else { return };
    if is(page) && a.native_settings.usenet.saved.is_none() {
        let page = page.clone();
        load(v, &page, cx);
    }
}
/// What was written in a field of the open sheet or of the sorting page.
pub(in crate::desktop) fn edited(v: &mut Player, field: Field, cx: &mut Context<Player>) {
    let a = v.app();
    let Page::Setting(page) = &a.page else { return };
    if page == ALL {
        sources::edited(a, field);
    } else if page == SORTING {
        sorting::edited(a, field);
    } else {
        return;
    }
    cx.notify();
}
/// Leaving the tuner ends its run first.
pub(super) fn holds(v: &mut Player, cx: &mut Context<Player>) -> bool {
    tuning::stop(v, cx)
}

impl Player {
    /// Reads what is saved, behind the changes that are being saved.
    pub(in crate::desktop) fn read_usenet(&mut self, cx: &mut Context<Self>) {
        self.keep_usenet(
            read_all,
            |v, (saved, startup, counts), _| {
                let ui = &mut v.app().native_settings.usenet;
                ui.saved = Some(saved);
                ui.startup = Some(startup);
                ui.counts = counts;
                sorting::start(v.app());
            },
            cx,
        );
        let Some(data) = self.app().data.clone() else {
            return;
        };
        let profile = data.profile;
        let asked = rt().spawn(async move { data.tracking().usenet().statuses().await });
        cx.spawn(async move |this, cx| {
            let Ok(statuses) = asked.await else { return };
            let _ = this.update(cx, |v, cx| {
                if let Some(a) = v.desktop.as_mut()
                    && a.data.as_ref().is_some_and(|data| data.profile == profile)
                {
                    a.native_settings.usenet.statuses = statuses;
                    cx.notify();
                }
            });
        })
        .detach();
    }
    /// Shows what the search, the engine or the counts changed.
    pub(in crate::desktop) fn usenet_news(&mut self, cx: &mut Context<Self>) {
        if matches!(&self.app().page, Page::Setting(page) if is(page)) {
            self.read_usenet(cx);
        }
    }
    fn keep_usenet<T: Send + 'static>(
        &mut self,
        work: impl FnOnce(&Data) -> T + Send + 'static,
        show: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let a = self.app();
        let Some(data) = a.data.clone() else { return };
        let profile = data.profile;
        a.native_settings.usenet.turn += 1;
        let turn = a.native_settings.usenet.turn;
        let saving = a.after_saving(move || work(&data));
        cx.spawn(async move |this, cx| {
            let Ok(done) = saving.await else { return };
            let _ = this.update(cx, |v, cx| {
                let Some(a) = v.desktop.as_mut() else { return };
                let here = matches!(&a.page, Page::Setting(page) if is(page));
                let same = a.data.as_ref().is_some_and(|data| data.profile == profile);
                if here && same && a.native_settings.usenet.turn == turn {
                    show(v, done, cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    /// `updateUsenetSources`: changes what is saved now, and says whether it could.
    fn change_usenet(
        &mut self,
        change: impl FnOnce(&mut UsenetSourceConfiguration) + Send + 'static,
        then: impl FnOnce(&mut Self, Result<()>, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let work = move |data: &Data| {
            let mut sources = data.usenet_profile_config()?;
            change(&mut sources);
            data.save_usenet_profile_config(&sources)?;
            Ok(Saved::read(data))
        };
        let show = |v: &mut Self, saved: Result<Saved>, cx: &mut Context<Self>| {
            let done = saved.map(|saved| v.app().native_settings.usenet.saved = Some(saved));
            let locked = v
                .app()
                .data
                .as_ref()
                .is_some_and(|data| !data.db.provider_credentials_available());
            if let Err(why) = &done
                && locked
            {
                let why = why.clone();
                v.app().notify(why);
            }
            then(v, done, cx);
        };
        self.keep_usenet(work, show, cx);
    }
    fn change_usenet_engine(
        &mut self,
        change: impl FnOnce(&mut UsenetConfiguration) + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let work = move |data: &Data| {
            let mut engine = data.usenet_engine();
            change(&mut engine);
            data.save_usenet_engine(&engine)?;
            Ok(Saved::read(data))
        };
        let show = |v: &mut Self, saved: Result<Saved>, _: &mut Context<Self>| match saved {
            Ok(saved) => v.app().native_settings.usenet.saved = Some(saved),
            Err(why) => v.app().notify(why),
        };
        self.keep_usenet(work, show, cx);
    }
}

pub(super) fn screen(page: &str, p: Div, a: &Desktop, cx: &Context<Player>) -> Div {
    let Some(saved) = &a.native_settings.usenet.saved else {
        return p;
    };
    match page {
        SORTING => sorting::screen(p, a, cx),
        STATS => measured::statistics(p, saved, a, cx),
        DIAGNOSTICS => measured::diagnostics(p, a, cx),
        _ => p
            .child(sources(saved, a, cx))
            .child(titled(say(cx, "usenet_section_search")).child(card(search(saved, cx), a, cx)))
            .child(titled(say(cx, "usenet_section_playback")).child(card(playback(saved, cx), a, cx)))
            .child(titled(say(cx, "usenet_section_diagnostics")).child(card(diagnostics(a, cx), a, cx))),
    }
}

/// The switch, the providers and the indexers in one group.
fn sources(saved: &Saved, a: &Desktop, cx: &Context<Player>) -> Div {
    let config = &saved.sources;
    let complete =
        config.providers.iter().any(|one| one.enabled) && config.indexers.iter().any(|one| one.enabled);
    let about = if saved.error {
        "usenet_sources_save_error"
    } else if config.enabled && !complete {
        "usenet_sources_needed"
    } else {
        "usenet_builtin_description"
    };
    let accepted = config.first_use_accepted;
    let on = Row::switch(
        "usenet-enabled",
        say(cx, "usenet_builtin_enabled"),
        say(cx, about),
        config.enabled,
        move |on, v, cx| {
            if on && !accepted {
                v.ask_setting(|_, cx| notice(accept, cx), cx);
            } else {
                v.change_usenet(move |config| config.enabled = on, |_, _, _| {}, cx);
            }
        },
    );
    let heading = |key: &str| {
        label(say(cx, key))
            .px(px(20.))
            .down(14.)
            .under(2.)
            .into_any_element()
    };
    let mut lines = vec![line(on.enabled(!saved.error), true, false, a, cx)];
    let mut list = |title: &str, rows: Vec<Row>, add: Row, last: bool| {
        lines.push(heading(title));
        if rows.is_empty() {
            let none = words(14., 20.)
                .px(px(20.))
                .around(14.)
                .text_color(rgb(dialog::MUTED));
            lines.push(none.child(say(cx, "usenet_section_none")).into_any_element());
        }
        for row in rows {
            lines.push(line(row.enabled(!saved.error), false, false, a, cx));
        }
        lines.push(line(add.enabled(!saved.error), false, last, a, cx));
    };
    let provider = |provider: &UsenetProvider| {
        let opened = provider.clone();
        let open = move |v: &mut Player, cx: &mut Context<Player>| {
            sources::open(v, sources::Kind::Provider(opened.clone()), true, cx)
        };
        let id = format!("usenet-provider-{}", provider.id);
        Row::open(id, provider.name.clone(), provider_about(provider, cx), open).icon("material:roundedDns")
    };
    let add = Row::open(
        "usenet-add-provider",
        say(cx, "usenet_add_provider"),
        "",
        |v, cx| sources::open(v, sources::Kind::Provider(Default::default()), false, cx),
    );
    list(
        "usenet_section_providers",
        config.providers.iter().map(provider).collect(),
        add.icon("material:roundedAdd"),
        false,
    );
    let indexer = |indexer: &UsenetIndexer| {
        let opened = indexer.clone();
        let open = move |v: &mut Player, cx: &mut Context<Player>| {
            sources::open(v, sources::Kind::Indexer(opened.clone()), true, cx)
        };
        let status = a.native_settings.usenet.statuses.get(&indexer.id);
        let id = format!("usenet-indexer-{}", indexer.id);
        let row = Row::open(id, indexer.name.clone(), indexer_about(indexer, status, cx), open);
        row.icon("material:roundedTravelExplore")
    };
    let add = Row::open(
        "usenet-add-indexer",
        say(cx, "usenet_add_indexer"),
        "",
        |v, cx| sources::open(v, sources::Kind::Indexer(Default::default()), false, cx),
    );
    list(
        "usenet_section_indexers",
        config.indexers.iter().map(indexer).collect(),
        add.icon("material:roundedAdd"),
        true,
    );
    // A heading belongs to the row after it, so there is no line between them.
    let headings = [1, 4 + config.providers.len().max(1) - 1];
    let lines = lines.into_iter().enumerate().map(|(at, line)| {
        let apart = at > 0 && !headings.iter().any(|heading| at == heading + 1);
        div().when(apart, |s| s.child(divider())).child(line)
    });
    titled(say(cx, "usenet_sources_title")).child(group(a).children(lines))
}

fn provider_about(provider: &UsenetProvider, cx: &gpui::App) -> String {
    let address = format!("{}:{}", provider.host, provider.port);
    let summary = [Arg::Text(&address), Arg::Number(provider.connections)];
    let mut about = vec![
        fill(cx, "usenet_provider_summary", &summary),
        fill(cx, "usenet_priority_value", &[Arg::Number(provider.priority)]),
    ];
    about.extend((!provider.enabled).then(|| say(cx, "usenet_source_disabled").to_owned()));
    about.join(" · ")
}
fn indexer_about(indexer: &UsenetIndexer, status: Option<&UsenetIndexerStatus>, cx: &gpui::App) -> String {
    let address = &indexer.api_url;
    let address = address
        .split_once("://")
        .map_or(address.as_str(), |(_, rest)| rest);
    let host = address.split(['/', '?']).next().unwrap_or_default();
    let mut about: Vec<_> = (!host.trim().is_empty())
        .then(|| host.to_owned())
        .into_iter()
        .collect();
    about.push(fill(
        cx,
        "usenet_priority_value",
        &[Arg::Number(indexer.priority)],
    ));
    about.extend((!indexer.enabled).then(|| say(cx, "usenet_source_disabled").to_owned()));
    about.extend(status.and_then(|status| status_text(status, cx)));
    about.join(" · ")
}
/// A pause, the last failure, or what the indexer reported left today. Raw errors are never shown.
fn status_text(status: &UsenetIndexerStatus, cx: &gpui::App) -> Option<String> {
    if status.paused_until > chrono::Local::now().timestamp_millis() {
        let until = moment_text(cx, status.paused_until, Moment::Clock);
        return Some(fill(cx, "usenet_indexer_paused", &[Arg::Text(&until)]));
    }
    let problem = status.problem.map(|problem| match problem {
        UsenetIndexerProblem::Auth => "usenet_indexer_problem_auth",
        UsenetIndexerProblem::Unreachable => "usenet_indexer_problem_unreachable",
        UsenetIndexerProblem::Response => "usenet_indexer_problem_response",
    });
    if let Some(problem) = problem {
        return Some(say(cx, problem).to_owned());
    }
    let hits = status.api_hits_left?;
    let at = moment_text(cx, status.left_at, Moment::Clock);
    Some(match status.grabs_left {
        Some(grabs) => {
            let left = [Arg::Number(hits), Arg::Number(grabs), Arg::Text(&at)];
            fill(cx, "usenet_indexer_left", &left)
        }
        None => fill(
            cx,
            "usenet_indexer_hits_left",
            &[Arg::Number(hits), Arg::Text(&at)],
        ),
    })
}

fn accept(v: &mut Player, cx: &mut Context<Player>) {
    let accept = |config: &mut UsenetSourceConfiguration| {
        config.enabled = true;
        config.first_use_accepted = true;
    };
    v.change_usenet(accept, |_, _, _| {}, cx);
}
/// `UsenetNoticeDialog`, before built-in Usenet is first switched on in a profile.
pub(super) fn notice(accept: fn(&mut Player, &mut Context<Player>), cx: &Context<Player>) -> Dialog {
    let body = words(14., 20.)
        .id("usenet-notice")
        .max_h(px(360.))
        .overflow_y_scroll()
        .text_color(rgb(dialog::TEXT_SECONDARY))
        .child(say(cx, "usenet_notice_body"));
    Dialog {
        title: say(cx, "usenet_notice_title").into(),
        extra: Some(body.into_any_element()),
        buttons: vec![
            dialog::Button::plain(say(cx, "usenet_cancel"), |v, window, cx| {
                v.close_setting_dialog(window, cx);
            }),
            dialog::Button::accent(say(cx, "usenet_notice_turn_on"), move |v, window, cx| {
                v.close_setting_dialog(window, cx);
                accept(v, cx);
            }),
        ],
        ..Default::default()
    }
}

/// The preset in use. A custom one needs a saved profile.
fn preset_of(config: &UsenetSourceConfiguration) -> StreamRankingPreset {
    let chosen = config.ranking.preset;
    let known = presets(config).contains(&chosen);
    if known {
        chosen
    } else {
        StreamRankingPreset::Original
    }
}
fn presets(config: &UsenetSourceConfiguration) -> Vec<StreamRankingPreset> {
    use StreamRankingPreset::*;
    let mut presets = vec![Original, Balanced, BestQuality, SmallerFiles, HdSdr];
    presets.extend(config.ranking.custom.is_some().then_some(Custom));
    presets
}
fn preset_key(preset: StreamRankingPreset) -> [&'static str; 2] {
    match preset {
        StreamRankingPreset::Original => ["usenet_ranking_original", "usenet_ranking_original_desc"],
        StreamRankingPreset::Balanced => ["usenet_ranking_balanced", "usenet_ranking_balanced_desc"],
        StreamRankingPreset::BestQuality => ["usenet_ranking_best", "usenet_ranking_best_desc"],
        StreamRankingPreset::SmallerFiles => ["usenet_ranking_smaller", "usenet_ranking_smaller_desc"],
        StreamRankingPreset::HdSdr => ["usenet_ranking_hd_sdr", "usenet_ranking_hd_sdr_desc"],
        StreamRankingPreset::Custom => ["usenet_ranking_custom", "usenet_ranking_custom_desc"],
    }
}
/// The custom profile reads as "Custom profile · its name".
fn preset_label(preset: StreamRankingPreset, config: &UsenetSourceConfiguration, cx: &gpui::App) -> String {
    let label = say(cx, preset_key(preset)[0]);
    let custom = config.ranking.custom.as_ref().map(|custom| custom.name.as_str());
    match custom.filter(|name| preset == StreamRankingPreset::Custom && !name.trim().is_empty()) {
        Some(name) => format!("{label} · {name}"),
        None => label.to_owned(),
    }
}
fn language_label(code: &str, cx: &gpui::App) -> String {
    let key = match code {
        "" => Some("usenet_ranking_any_language"),
        "multi" => Some("usenet_ranking_multi_audio"),
        "dual" => Some("usenet_ranking_dual_audio"),
        code => super::playback::language_name(code),
    };
    key.map_or(code, |key| say(cx, key)).to_owned()
}
const SORTS: [(UsenetSort, &str); 5] = [
    (UsenetSort::Quality, "usenet_sort_quality"),
    (UsenetSort::Largest, "usenet_sort_largest"),
    (UsenetSort::Smallest, "usenet_sort_smallest"),
    (UsenetSort::Newest, "usenet_sort_newest"),
    (UsenetSort::Indexer, "usenet_sort_indexer"),
];
fn sort_label(sort: UsenetSort, cx: &gpui::App) -> &'static str {
    let known = SORTS.iter().find(|(known, _)| *known == sort);
    known.map_or("", |(_, key)| say(cx, key))
}
const PROFILES: [(&str, &str); 3] = [
    (UsenetConfiguration::PROFILE_LOW_MEMORY, "usenet_low_memory"),
    (UsenetConfiguration::PROFILE_BALANCED, "usenet_balanced"),
    (UsenetConfiguration::PROFILE_THROUGHPUT, "usenet_throughput"),
];
fn profile_label(profile: &str, cx: &gpui::App) -> &'static str {
    let known = PROFILES.iter().find(|(known, _)| *known == profile);
    say(cx, known.map_or("usenet_balanced", |(_, key)| key))
}

fn resolution(value: i32, cx: &gpui::App) -> String {
    match value {
        0 => say(cx, "usenet_no_limit").to_owned(),
        2160 => "4K".to_owned(),
        value => format!("{value}p"),
    }
}
fn size(value: i32, cx: &gpui::App) -> String {
    match value {
        0 => say(cx, "usenet_no_limit").to_owned(),
        value => fill(cx, "usenet_gb", &[Arg::Number(value)]),
    }
}
fn age(value: i32, cx: &gpui::App) -> String {
    match value {
        0 => say(cx, "usenet_no_limit").to_owned(),
        value => fill(cx, "usenet_days", &[Arg::Number(value)]),
    }
}
fn limit(value: i32, cx: &gpui::App) -> String {
    match value {
        0 => say(cx, "usenet_no_limit").to_owned(),
        value => value.to_string(),
    }
}
fn automatic(value: i32, cx: &gpui::App) -> String {
    match value {
        0 => say(cx, "usenet_automatic").to_owned(),
        value => value.to_string(),
    }
}
fn plain(value: i32, _: &gpui::App) -> String {
    value.to_string()
}

/// A number that is chosen from a list.
struct Number {
    title: &'static str,
    shown: fn(i32, &gpui::App) -> String,
    now: fn(&Saved) -> i32,
    /// The numbers to choose from; the one that is saved is always among them.
    all: fn(&Saved) -> Vec<i32>,
    /// What is said under the chosen number, or under `0`.
    about: Option<(bool, &'static str)>,
    save: Save,
}
enum Save {
    Sources(fn(&mut UsenetSourceConfiguration, i32)),
    Engine(fn(&mut UsenetConfiguration, i32)),
}
fn sorted(all: &[i32], now: i32) -> Vec<i32> {
    let mut all = all.to_vec();
    all.push(now);
    all.sort_unstable();
    all.dedup();
    all
}

static RESOLUTION: Number = Number {
    title: "usenet_min_resolution",
    shown: resolution,
    now: |saved| saved.sources.min_resolution,
    all: |_| vec![0, 480, 720, 1080, 2160],
    about: None,
    save: Save::Sources(|config, value| config.min_resolution = value),
};
static SIZE: Number = Number {
    title: "usenet_max_size",
    shown: size,
    now: |saved| saved.sources.max_size_gb,
    all: |_| vec![0, 2, 5, 10, 20, 40, 80],
    about: None,
    save: Save::Sources(|config, value| config.max_size_gb = value),
};
static AGE: Number = Number {
    title: "usenet_max_age",
    shown: age,
    now: |saved| saved.sources.max_age_days,
    all: |_| vec![0, 30, 90, 365, 1000, 3000],
    about: None,
    save: Save::Sources(|config, value| config.max_age_days = value),
};
static RESULTS: Number = Number {
    title: "usenet_result_limit",
    shown: limit,
    now: |saved| saved.sources.max_results,
    all: |saved| {
        let mut all = vec![
            25,
            50,
            100,
            200,
            500,
            UsenetSourceConfiguration::UNLIMITED_RESULTS,
        ];
        let now = saved.sources.max_results;
        all.extend((!all.contains(&now)).then_some(now));
        all
    },
    about: Some((true, "usenet_result_limit_description")),
    save: Save::Sources(|config, value| config.max_results = value),
};
static FETCHED: Number = Number {
    title: "usenet_indexer_results",
    shown: automatic,
    now: |saved| saved.sources.indexer_results_limit,
    all: |_| {
        let automatic = [UsenetSourceConfiguration::AUTO_INDEXER_RESULTS];
        [&automatic[..], &UsenetSourceConfiguration::INDEXER_RESULT_CHOICES].concat()
    },
    about: Some((true, "usenet_indexer_results_description")),
    save: Save::Sources(|config, value| config.indexer_results_limit = value),
};
static ATTEMPTS: Number = Number {
    title: "usenet_fallback_max_attempts",
    shown: plain,
    now: |saved| saved.engine.fallback_max_attempts,
    all: |_| (1..=50).collect(),
    about: Some((true, "usenet_fallback_max_attempts_description")),
    save: Save::Engine(|engine, value| engine.fallback_max_attempts = value),
};
static CONNECTIONS: Number = Number {
    title: "usenet_connections",
    shown: automatic,
    now: |saved| saved.engine.max_connections,
    all: |saved| sorted(&[0, 10, 20, 30, 50, 100], saved.engine.max_connections),
    about: Some((false, "usenet_connections_description")),
    save: Save::Engine(|engine, value| engine.max_connections = value),
};
static READ_AHEAD: Number = Number {
    title: "usenet_read_ahead",
    shown: automatic,
    now: |saved| saved.engine.read_ahead,
    all: |saved| {
        let segments = [0, 2, 4, 8, 16, 24, 32, 48, 64, 96, 128, 256, 512];
        sorted(&segments, saved.engine.read_ahead)
    },
    about: Some((true, "usenet_read_ahead_description")),
    save: Save::Engine(|engine, value| engine.read_ahead = value),
};
static MISSING: Number = Number {
    title: "usenet_max_missing_articles",
    shown: plain,
    now: |saved| saved.engine.max_missing_articles,
    all: |_| (1..=50).collect(),
    about: Some((true, "usenet_max_missing_articles_description")),
    save: Save::Engine(|engine, value| {
        engine.max_missing_articles = value;
        engine.max_consecutive_missing = engine.max_consecutive_missing.min(value);
    }),
};
static IN_A_ROW: Number = Number {
    title: "usenet_max_consecutive_missing",
    shown: plain,
    now: |saved| saved.engine.max_consecutive_missing,
    all: |saved| (1..=saved.engine.max_missing_articles.min(10)).collect(),
    about: Some((true, "usenet_max_consecutive_missing_description")),
    save: Save::Engine(|engine, value| engine.max_consecutive_missing = value),
};

fn number(of: &'static Number, saved: &Saved, cx: &gpui::App) -> Row {
    let shown = (of.shown)((of.now)(saved), cx);
    Row::open(of.title, say(cx, of.title), shown, move |v, cx| {
        v.ask_setting(move |a, cx| numbers(of, a, cx), cx)
    })
}
fn numbers(of: &'static Number, a: &Desktop, cx: &Context<Player>) -> Dialog {
    let Some(saved) = &a.native_settings.usenet.saved else {
        return Dialog::default();
    };
    let now = (of.now)(saved);
    let pick = |value: i32| {
        let run = move |v: &mut Player, cx: &mut Context<Player>| match of.save {
            Save::Sources(save) => v.change_usenet(move |config| save(config, value), |_, _, _| {}, cx),
            Save::Engine(save) => v.change_usenet_engine(move |engine| save(engine, value), cx),
        };
        let about = of
            .about
            .filter(|(chosen, _)| if *chosen { value == now } else { value == 0 });
        let pick = Pick::new((of.shown)(value, cx), value == now, run);
        pick.about(about.map_or("", |(_, key)| say(cx, key)))
    };
    let picks = (of.all)(saved).into_iter().map(pick).collect();
    controls::one_of(say(cx, of.title), picks)
}

/// A switch of the sources or of the engine: its key, whether its description is there, and where it is.
type Flag<T> = (&'static str, bool, Of<T>);
type Of<T> = fn(&mut T) -> &mut bool;
const SEARCH: [Flag<UsenetSourceConfiguration>; 8] = [
    ("exclude_low_quality", false, |to| &mut to.exclude_low_quality),
    ("exclude_full_disc", true, |to| &mut to.exclude_full_disc),
    ("indexer_fallback", true, |to| &mut to.indexer_fallback),
    ("hide_duplicates", true, |to| &mut to.hide_duplicates),
    ("stream_formatter", true, |to| &mut to.use_stream_formatter),
    ("show_release_names", true, |to| &mut to.show_release_names),
    ("available_first", true, |to| &mut to.available_first),
    ("progressive_results", true, |to| &mut to.progressive_results),
];
const FALLBACK: Flag<UsenetConfiguration> = ("fallback", true, |to| &mut to.fallback_enabled);
const PLAYBACK: [Flag<UsenetConfiguration>; 6] = [
    ("fast_mkv", true, |to| &mut to.fast_mkv_startup),
    ("fast_nzb", true, |to| &mut to.fast_nzb_fetch),
    ("cache_nzb", true, |to| &mut to.cache_nzb),
    ("prefetch_results", true, |to| &mut to.prefetch_results),
    ("prewarm", true, |to| &mut to.prewarm_on_launch),
    ("self_hosted", true, |to| &mut to.allow_private_network),
];
const HOLES: Flag<UsenetConfiguration> = ("hole_filling", true, |to| &mut to.hole_filling);
fn flag<T: Clone + 'static>(
    (key, described, of): Flag<T>,
    now: &T,
    cx: &gpui::App,
    change: fn(&mut Player, Of<T>, bool, &mut Context<Player>),
) -> Row {
    let title = format!("usenet_{key}");
    let about = if described {
        say(cx, &format!("{title}_description"))
    } else {
        ""
    };
    let on = *of(&mut now.clone());
    let text = say(cx, &title);
    Row::switch(title, text, about, on, move |on, v, cx| change(v, of, on, cx))
}

fn search(saved: &Saved, cx: &Context<Player>) -> Vec<Row> {
    let config = &saved.sources;
    let preset = preset_of(config);
    let mut rows = vec![Row::open(
        "usenet-ranking",
        say(cx, "usenet_ranking_title"),
        preset_label(preset, config, cx),
        |v, cx| v.ask_setting(rankings, cx),
    )];
    match preset {
        StreamRankingPreset::Original => rows.push(Row::open(
            "usenet-sort",
            say(cx, "usenet_sort_results"),
            sort_label(config.sort, cx),
            |v, cx| v.ask_setting(sorts, cx),
        )),
        // A custom profile keeps its own language priorities.
        StreamRankingPreset::Custom => {}
        _ => rows.push(Row::open(
            "usenet-language",
            say(cx, "usenet_ranking_language"),
            language_label(&config.ranking.preferred_language, cx),
            |v, cx| v.ask_setting(languages, cx),
        )),
    }
    rows.push(Row::open(
        "usenet-customize",
        say(cx, "usenet_ranking_customize"),
        say(cx, "usenet_ranking_customize_desc"),
        |v, cx| v.open_setting(SORTING, cx),
    ));
    rows.extend([&RESOLUTION, &SIZE, &AGE, &RESULTS, &FETCHED].map(|of| number(of, saved, cx)));
    rows.extend(SEARCH.map(|one| {
        flag(one, config, cx, |v, of, on, cx| {
            v.change_usenet(move |config| *of(config) = on, |_, _, _| {}, cx)
        })
    }));
    rows
}
fn playback(saved: &Saved, cx: &Context<Player>) -> Vec<Row> {
    let engine = &saved.engine;
    let flag = |one| {
        flag(one, engine, cx, |v, of, on, cx| {
            v.change_usenet_engine(move |engine| *of(engine) = on, cx)
        })
    };
    let mut rows = vec![flag(FALLBACK)];
    rows.extend(engine.fallback_enabled.then(|| number(&ATTEMPTS, saved, cx)));
    rows.push(Row::open(
        "usenet-profile",
        say(cx, "usenet_profile"),
        profile_label(&engine.profile, cx),
        |v, cx| v.ask_setting(profiles, cx),
    ));
    rows.extend([&CONNECTIONS, &READ_AHEAD].map(|of| number(of, saved, cx)));
    rows.extend(PLAYBACK.map(flag));
    rows.push(flag(HOLES));
    if engine.hole_filling {
        rows.extend([&MISSING, &IN_A_ROW].map(|of| number(of, saved, cx)));
    }
    rows.push(agent(true, engine, cx));
    rows.push(agent(false, engine, cx));
    rows
}
fn diagnostics(a: &Desktop, cx: &Context<Player>) -> Vec<Row> {
    let last = a.native_settings.usenet.startup.as_ref().and_then(Option::as_ref);
    let last = last.and_then(|last| {
        let at = moment_text(cx, last.recorded_at_ms?, Moment::Clock);
        let took = measured::milliseconds(last.total_ms);
        Some(fill(
            cx,
            "usenet_last_startup_summary",
            &[Arg::Text(&at), Arg::Text(&took)],
        ))
    });
    let last = last.unwrap_or_else(|| say(cx, "usenet_last_startup_none").to_owned());
    vec![
        Row::open(
            "usenet-last-startup",
            say(cx, "usenet_last_startup"),
            last,
            |v, cx| v.open_setting(DIAGNOSTICS, cx),
        ),
        Row::open(
            "usenet-statistics",
            say(cx, "usenet_stats_title"),
            say(cx, "usenet_stats_row_desc"),
            |v, cx| v.open_setting(STATS, cx),
        ),
    ]
}

fn rankings(a: &Desktop, cx: &Context<Player>) -> Dialog {
    let Some(saved) = &a.native_settings.usenet.saved else {
        return Dialog::default();
    };
    let config = &saved.sources;
    let pick = |preset: StreamRankingPreset| {
        let label = preset_label(preset, config, cx);
        let pick = Pick::new(label, config.ranking.preset == preset, move |v, cx| {
            v.change_usenet(move |config| config.ranking.preset = preset, |_, _, _| {}, cx)
        });
        pick.about(say(cx, preset_key(preset)[1]))
    };
    let picks = presets(config).into_iter().map(pick).collect();
    controls::one_of(say(cx, "usenet_ranking_title"), picks)
}
fn languages(a: &Desktop, cx: &Context<Player>) -> Dialog {
    let Some(saved) = &a.native_settings.usenet.saved else {
        return Dialog::default();
    };
    let chosen = &saved.sources.ranking.preferred_language;
    let pick = |code: &'static str| {
        let pick = Pick::new(language_label(code, cx), chosen == code, move |v, cx| {
            let choose = move |config: &mut UsenetSourceConfiguration| {
                config.ranking.preferred_language = code.to_owned();
            };
            v.change_usenet(choose, |_, _, _| {}, cx)
        });
        pick.about(if code.is_empty() {
            say(cx, "usenet_ranking_language_hint")
        } else {
            ""
        })
    };
    let picks = std::iter::once("").chain(PRESET_LANGUAGES).map(pick).collect();
    controls::one_of(say(cx, "usenet_ranking_language"), picks)
}
fn sorts(a: &Desktop, cx: &Context<Player>) -> Dialog {
    let chosen = a
        .native_settings
        .usenet
        .saved
        .as_ref()
        .map(|saved| saved.sources.sort);
    let pick = |(sort, key): (UsenetSort, &str)| {
        Pick::new(say(cx, key), chosen == Some(sort), move |v, cx| {
            v.change_usenet(move |config| config.sort = sort, |_, _, _| {}, cx)
        })
    };
    controls::one_of(
        say(cx, "usenet_sort_results"),
        SORTS.into_iter().map(pick).collect(),
    )
}
fn profiles(a: &Desktop, cx: &Context<Player>) -> Dialog {
    let engine = a.native_settings.usenet.saved.as_ref().map(|saved| &saved.engine);
    let pick = |(profile, key): (&'static str, &str)| {
        let chosen = engine.is_some_and(|engine| engine.profile == profile);
        let pick = Pick::new(say(cx, key), chosen, move |v, cx| {
            v.change_usenet_engine(move |engine| engine.profile = profile.to_owned(), cx)
        });
        pick.about(if chosen {
            say(cx, "usenet_profile_description")
        } else {
            ""
        })
    };
    controls::one_of(
        say(cx, "usenet_profile"),
        PROFILES.into_iter().map(pick).collect(),
    )
}

/// The User-Agent that is sent. Nuvio's own is marked as the default.
fn agent(search: bool, engine: &UsenetConfiguration, cx: &gpui::App) -> Row {
    let (key, chosen, sent) = if search {
        (
            "usenet_search_user_agent",
            &engine.search_user_agent,
            engine.search_agent(),
        )
    } else {
        (
            "usenet_download_user_agent",
            &engine.download_user_agent,
            engine.download_agent(),
        )
    };
    let shown = if chosen.trim().is_empty() {
        fill(cx, "usenet_user_agent_default", &[Arg::Text(&sent)])
    } else {
        sent.clone()
    };
    Row::open(key, say(cx, key), shown, move |v, cx| {
        ask_agent(search, key, sent.clone(), v, cx)
    })
}
/// `UsenetUserAgentDialog`. Blank, or Nuvio's own unchanged, keeps the one that follows updates.
fn ask_agent(search: bool, key: &'static str, sent: String, v: &mut Player, cx: &mut Context<Player>) {
    let save = move |chosen: String, v: &mut Player, cx: &mut Context<Player>| {
        v.drop_setting_dialog(cx);
        let change = move |engine: &mut UsenetConfiguration| {
            if search {
                engine.search_user_agent = chosen;
            } else {
                engine.download_user_agent = chosen;
            }
        };
        v.change_usenet_engine(change, cx);
    };
    let typed = move |v: &mut Player, cx: &mut Context<Player>| {
        let chosen = v.app().fields.get(Field::SettingText).trim().to_owned();
        if is_valid_user_agent(&chosen) {
            save(chosen, v, cx);
        } else {
            v.app().native_settings.text_error = say(cx, "usenet_user_agent_invalid").to_owned();
            cx.notify();
        }
    };
    let about = if search {
        "usenet_search_user_agent_description"
    } else {
        "usenet_download_user_agent_description"
    };
    let show = move |a: &Desktop, cx: &Context<Player>| Dialog {
        title: say(cx, key).into(),
        message: say(cx, about).into(),
        error: a.native_settings.text_error.clone(),
        extra: Some(
            controls::text_input(Field::SettingText, say(cx, "usenet_user_agent"), a, cx).into_any_element(),
        ),
        buttons: vec![
            dialog::Button::plain(say(cx, "usenet_user_agent_reset"), move |v, _, cx| {
                save(String::new(), v, cx)
            }),
            dialog::Button::plain(say(cx, "usenet_cancel"), |v, window, cx| {
                v.close_setting_dialog(window, cx);
            }),
            dialog::Button::accent(say(cx, "usenet_save"), move |v, _, cx| typed(v, cx)),
        ],
        ..Default::default()
    };
    v.ask_in(Field::SettingText, sent, show, typed, cx);
}
