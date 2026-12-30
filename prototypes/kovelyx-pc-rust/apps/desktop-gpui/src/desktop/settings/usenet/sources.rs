//! The sheets that edit a provider or an indexer (`UsenetProviderSheet.svelte`,
//! `UsenetIndexerSheet.svelte`).
use super::parts::{Look, chip, chips, heading, put, small, switch_line, text_button, wide_button, written};
use super::*;
use gpui::AnyElement;
use nuvio_engines::usenet::{
    model::{DEFAULT_API_PATH, USENET_PRIORITIES, replace_or_add},
    nntp::tester::UsenetProviderTestResult,
};

// Where the fields stand in the form. The password and the key have a field of their own.
const NAME: usize = 0;
const HOST: usize = 1;
const PORT: usize = 2;
const CONNECTIONS: usize = 3;
const USERNAME: usize = 4;
const URL: usize = 1;
const API_PATH: usize = 2;
const FIELDS: usize = 5;

#[derive(Clone)]
pub(super) enum Kind {
    Provider(UsenetProvider),
    Indexer(UsenetIndexer),
}
impl Kind {
    fn id(&self) -> &str {
        match self {
            Self::Provider(one) => &one.id,
            Self::Indexer(one) => &one.id,
        }
    }
}
/// What a test found.
enum Tested {
    /// The second one says that nobody was signed in.
    Provider(UsenetProviderTestResult, bool),
    Indexer(bool),
}

/// The source that is edited. What is written stands in the fields, the rest here.
pub(super) struct Sheet {
    source: Kind,
    /// It is saved already.
    existing: bool,
    invalid: bool,
    testing: bool,
    tested: Option<Tested>,
    /// Whether it should be deleted is being asked.
    deleting: bool,
}

pub(super) fn open(v: &mut Player, source: Kind, existing: bool, cx: &mut Context<Player>) {
    let a = v.app();
    let (texts, secret) = match &source {
        Kind::Provider(one) => (
            [
                one.name.clone(),
                one.host.clone(),
                one.port.to_string(),
                one.connections.to_string(),
                one.username.clone(),
            ],
            one.password.clone(),
        ),
        Kind::Indexer(one) => {
            // New indexers start with the usual API path.
            let path = if one.api_path.is_empty() && !existing {
                DEFAULT_API_PATH.to_owned()
            } else {
                one.api_path.clone()
            };
            let none = String::new;
            (
                [one.name.clone(), one.api_url.clone(), path, none(), none()],
                one.api_key.clone(),
            )
        }
    };
    for (place, text) in texts.into_iter().enumerate() {
        *a.fields.get_mut(Field::Form(place as u8)) = text;
    }
    *a.fields.get_mut(Field::SettingSecret) = secret;
    a.native_settings.controls.reveal = false;
    a.native_settings.usenet.sheet = Some(Sheet {
        source,
        existing,
        invalid: false,
        testing: false,
        tested: None,
        deleting: false,
    });
    v.ask_sheet(sheet, |_, _| {}, closed, cx);
}
fn closed(v: &mut Player, _: &mut Context<Player>) {
    let a = v.app();
    a.native_settings.usenet.sheet = None;
    for place in 0..FIELDS {
        a.fields.get_mut(Field::Form(place as u8)).clear();
    }
    a.fields.get_mut(Field::SettingSecret).clear();
}

/// What was written is not wrong yet, and a test is about what it was made with.
pub(super) fn edited(a: &mut Desktop, field: Field) {
    let Some(sheet) = &mut a.native_settings.usenet.sheet else {
        return;
    };
    sheet.invalid = false;
    let provider = matches!(sheet.source, Kind::Provider(_));
    let place = match field {
        Field::Form(place) => place as usize,
        _ => FIELDS,
    };
    if place != NAME && !(provider && place == CONNECTIONS) {
        sheet.tested = None;
    }
    if provider && matches!(place, PORT | CONNECTIONS) {
        let text = a.fields.get(field);
        let digits: String = text.chars().filter(char::is_ascii_digit).collect();
        put(a, field, digits);
    }
}

fn text(place: usize, a: &Desktop) -> String {
    a.fields.get(Field::Form(place as u8)).trim().to_owned()
}
/// The source as it is written now, or `None` when a number is missing.
fn entered(a: &Desktop) -> Option<Kind> {
    let sheet = a.native_settings.usenet.sheet.as_ref()?;
    let secret = a.fields.get(Field::SettingSecret);
    Some(match &sheet.source {
        Kind::Provider(one) => Kind::Provider(UsenetProvider {
            name: text(NAME, a),
            host: text(HOST, a),
            port: text(PORT, a).parse().ok()?,
            connections: text(CONNECTIONS, a).parse().ok()?,
            username: text(USERNAME, a),
            password: secret.to_owned(),
            ..one.clone()
        }),
        Kind::Indexer(one) => Kind::Indexer(UsenetIndexer {
            name: text(NAME, a),
            api_url: text(URL, a),
            api_path: text(API_PATH, a),
            api_key: secret.trim().to_owned(),
            ..one.clone()
        }),
    })
}
fn change(v: &mut Player, cx: &mut Context<Player>, change: impl FnOnce(&mut Sheet)) {
    if let Some(sheet) = &mut v.app().native_settings.usenet.sheet {
        change(sheet);
    }
    cx.notify();
}

fn save(v: &mut Player, cx: &mut Context<Player>) {
    let Some(source) = entered(v.app()) else {
        return change(v, cx, |sheet| sheet.invalid = true);
    };
    let id = source.id().to_owned();
    let put = move |config: &mut UsenetSourceConfiguration| match source {
        Kind::Provider(one) => config.providers = replace_or_add(&config.providers, one, |one| &one.id),
        Kind::Indexer(one) => config.indexers = replace_or_add(&config.indexers, one, |one| &one.id),
    };
    let then = move |v: &mut Player, done: Result<()>, cx: &mut Context<Player>| {
        // The sheet may be about another one by now.
        let sheet = v.app().native_settings.usenet.sheet.as_ref();
        if sheet.is_none_or(|sheet| sheet.source.id() != id) {
            return;
        }
        match done {
            Ok(()) => {
                v.drop_setting_dialog(cx);
            }
            Err(_) => change(v, cx, |sheet| sheet.invalid = true),
        }
    };
    v.change_usenet(put, then, cx);
}
fn delete(v: &mut Player, cx: &mut Context<Player>) {
    let Some(sheet) = &v.app().native_settings.usenet.sheet else {
        return;
    };
    let source = sheet.source.clone();
    let take = move |config: &mut UsenetSourceConfiguration| match source {
        Kind::Provider(gone) => config.providers.retain(|one| one.id != gone.id),
        Kind::Indexer(gone) => config.indexers.retain(|one| one.id != gone.id),
    };
    v.change_usenet(take, |_, _, _| {}, cx);
    v.drop_setting_dialog(cx);
}
/// `moveWithinPriority`: one place earlier or later among those of the same priority.
fn moved<T>(list: &mut [T], known: impl Fn(&T) -> bool, priority: impl Fn(&T) -> i32, earlier: bool) {
    let Some(from) = list.iter().position(known) else {
        return;
    };
    let to = if earlier {
        from.checked_sub(1)
    } else {
        Some(from + 1)
    };
    let same = |to: &usize| {
        list.get(*to)
            .is_some_and(|other| priority(other) == priority(&list[from]))
    };
    if let Some(to) = to.filter(same) {
        list.swap(from, to);
    }
}
fn step(earlier: bool, v: &mut Player, cx: &mut Context<Player>) {
    let Some(sheet) = &v.app().native_settings.usenet.sheet else {
        return;
    };
    let source = sheet.source.clone();
    let step = move |config: &mut UsenetSourceConfiguration| match source {
        Kind::Provider(it) => moved(
            &mut config.providers,
            |one| one.id == it.id,
            |one| one.priority,
            earlier,
        ),
        Kind::Indexer(it) => moved(
            &mut config.indexers,
            |one| one.id == it.id,
            |one| one.priority,
            earlier,
        ),
    };
    v.change_usenet(step, |_, _, _| {}, cx);
}

fn test(v: &mut Player, cx: &mut Context<Player>) {
    let a = v.app();
    let Some(source) = entered(a) else {
        return change(v, cx, |sheet| sheet.invalid = true);
    };
    let ui = &a.native_settings.usenet;
    let private = ui
        .saved
        .as_ref()
        .is_some_and(|saved| saved.engine.allow_private_network);
    let Some(data) = a.data.clone() else { return };
    change(v, cx, |sheet| {
        sheet.testing = true;
        sheet.tested = None;
    });
    let id = source.id().to_owned();
    let asked = rt().spawn(async move {
        let usenet = data.tracking().usenet();
        match source {
            Kind::Provider(one) => {
                let anonymous = one.username.is_empty() && one.password.is_empty();
                match usenet.test_provider(one, private).await {
                    Ok(result) => Tested::Provider(result, anonymous),
                    Err(_) => Tested::Provider(UsenetProviderTestResult::Unreachable, false),
                }
            }
            Kind::Indexer(one) => Tested::Indexer(usenet.test_indexer(one).await.unwrap_or(false)),
        }
    });
    cx.spawn(async move |this, cx| {
        let Ok(tested) = asked.await else { return };
        let _ = this.update(cx, |v, cx| {
            let Some(a) = v.desktop.as_mut() else { return };
            let sheet = a.native_settings.usenet.sheet.as_mut();
            let Some(sheet) = sheet.filter(|sheet| sheet.source.id() == id) else {
                return;
            };
            sheet.testing = false;
            if matches!(tested, Tested::Provider(UsenetProviderTestResult::Invalid, _)) {
                sheet.invalid = true;
            } else {
                sheet.tested = Some(tested);
            }
            cx.notify();
        });
    })
    .detach();
}

/// The usual ports follow TLS until the user picks another.
fn set_tls(on: bool, v: &mut Player, cx: &mut Context<Player>) {
    let a = v.app();
    let port = Field::Form(PORT as u8);
    match (on, a.fields.get(port)) {
        (true, "119") => put(a, port, "563".into()),
        (false, "563") => put(a, port, "119".into()),
        _ => {}
    }
    change(v, cx, |sheet| {
        if let Kind::Provider(one) = &mut sheet.source {
            one.tls = on;
        }
        sheet.tested = None;
    });
}
/// The tuner saved what it measured: the sheet shows it, so that its Save keeps it.
pub(super) fn applied(v: &mut Player, tuned: &UsenetProvider, cx: &mut Context<Player>) {
    let a = v.app();
    put(a, Field::Form(PORT as u8), tuned.port.to_string());
    put(a, Field::Form(CONNECTIONS as u8), tuned.connections.to_string());
    change(v, cx, |sheet| {
        if let Kind::Provider(one) = &mut sheet.source {
            one.tls = tuned.tls;
        }
    });
}

/// `providerTestMessage`: what a provider test, or a tuning run that could not connect, found.
pub(super) fn test_message(result: UsenetProviderTestResult, anonymous: bool) -> &'static str {
    match result {
        UsenetProviderTestResult::Success if anonymous => "usenet_provider_test_connected",
        UsenetProviderTestResult::Success => "usenet_provider_test_success",
        UsenetProviderTestResult::Unreachable => "usenet_provider_test_unreachable",
        UsenetProviderTestResult::Tls => "usenet_provider_test_tls",
        UsenetProviderTestResult::Auth => "usenet_provider_test_auth",
        UsenetProviderTestResult::Refused => "usenet_provider_test_refused",
        UsenetProviderTestResult::PrivateNetwork => "usenet_provider_test_private",
        UsenetProviderTestResult::Invalid => "usenet_provider_invalid",
    }
}

fn sheet(a: &Desktop, cx: &Context<Player>) -> Dialog {
    let Some(sheet) = &a.native_settings.usenet.sheet else {
        return Dialog::default();
    };
    let (title, parts) = match &sheet.source {
        Kind::Provider(one) => {
            let title = if sheet.existing {
                "usenet_edit_provider"
            } else {
                "usenet_add_provider"
            };
            (title, provider(one, sheet, a, cx))
        }
        Kind::Indexer(one) => {
            let title = if sheet.existing {
                "usenet_edit_indexer"
            } else {
                "usenet_add_indexer"
            };
            (title, indexer(one, sheet, a, cx))
        }
    };
    let title = say(cx, title);
    let content = div()
        .px(px(20.))
        .pb(px(20.))
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(words(22., 28.).child(title))
        .children(parts)
        .children(actions(sheet, a, cx));
    Dialog {
        title: title.into(),
        extra: Some(content.into_any_element()),
        sheet: true,
        ..Default::default()
    }
}

type Parts = Vec<AnyElement>;
fn priorities(chosen: i32, hint: &str, a: &Desktop, cx: &Context<Player>) -> AnyElement {
    let one = |value: i32| {
        chip(
            format!("usenet-priority-{value}"),
            value.to_string(),
            value == chosen,
            a,
            cx,
            move |v, cx| {
                change(v, cx, |sheet| match &mut sheet.source {
                    Kind::Provider(one) => one.priority = value,
                    Kind::Indexer(one) => one.priority = value,
                })
            },
        )
    };
    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(heading(say(cx, "usenet_priority")))
        .child(small(say(cx, hint), dialog::MUTED))
        .child(chips(USENET_PRIORITIES.map(one), 8.))
        .into_any_element()
}
fn enabled(on: bool, a: &Desktop, cx: &Context<Player>) -> AnyElement {
    let title = say(cx, "usenet_source_enabled");
    switch_line("usenet-source-enabled", title, on, a, cx, |on, v, cx| {
        change(v, cx, |sheet| match &mut sheet.source {
            Kind::Provider(one) => one.enabled = on,
            Kind::Indexer(one) => one.enabled = on,
        })
    })
}
fn secret(label: &str, a: &Desktop, cx: &Context<Player>) -> AnyElement {
    controls::text_input(Field::SettingSecret, say(cx, label), a, cx).into_any_element()
}
/// The button that tests what is written, and what it found.
fn tests(sheet: &Sheet, a: &Desktop, cx: &Context<Player>) -> Parts {
    let provider = matches!(sheet.source, Kind::Provider(_));
    let (label, look) = match (provider, sheet.testing) {
        (true, false) => ("usenet_provider_test", Look::Outlined),
        (true, true) => ("usenet_provider_test_running", Look::Busy),
        (false, false) => ("usenet_test_indexer", Look::Outlined),
        (false, true) => ("usenet_test_running", Look::Busy),
    };
    let button = wide_button("usenet-test", say(cx, label), look, !sheet.testing, a, cx, test);
    let mut parts = vec![button.into_any_element()];
    let accent = shell::colors(a).secondary.to_rgb_u32();
    let found = sheet.tested.as_ref().map(|tested| match tested {
        Tested::Provider(result, anonymous) => {
            let passed = *result == UsenetProviderTestResult::Success;
            (passed, test_message(*result, *anonymous))
        }
        Tested::Indexer(true) => (true, "usenet_test_success"),
        Tested::Indexer(false) => (false, "usenet_test_failed"),
    });
    parts.extend(found.map(|(passed, key)| {
        let ink = if passed { accent } else { dialog::DANGER };
        small(say(cx, key), ink).into_any_element()
    }));
    let invalid = if provider {
        "usenet_provider_invalid"
    } else {
        "usenet_indexer_invalid"
    };
    parts.extend(
        sheet
            .invalid
            .then(|| small(say(cx, invalid), dialog::DANGER).into_any_element()),
    );
    parts
}

fn provider(one: &UsenetProvider, sheet: &Sheet, a: &Desktop, cx: &Context<Player>) -> Parts {
    let field = |place: usize, label: &str| written(place, say(cx, label), a, cx);
    let numbers = div()
        .flex()
        .gap(px(12.))
        .child(field(PORT, "usenet_provider_port").flex_1().min_w_0())
        .child(
            field(CONNECTIONS, "usenet_provider_connections")
                .flex_1()
                .min_w_0(),
        );
    let mut parts = vec![
        field(NAME, "usenet_source_name").into_any_element(),
        field(HOST, "usenet_provider_host").into_any_element(),
        numbers.into_any_element(),
        switch_line(
            "usenet-tls",
            say(cx, "usenet_provider_tls"),
            one.tls,
            a,
            cx,
            set_tls,
        ),
        field(USERNAME, "usenet_provider_username").into_any_element(),
        secret("usenet_provider_password", a, cx),
        priorities(one.priority, "usenet_provider_priority_hint", a, cx),
        enabled(one.enabled, a, cx),
    ];
    parts.extend(tests(sheet, a, cx));
    // The tuner measures the provider as it is saved.
    if sheet.existing {
        let id = one.id.clone();
        let tune = say(cx, "usenet_provider_tune");
        let run = move |v: &mut Player, cx: &mut Context<Player>| tuning::open(v, id.clone(), cx);
        let button = wide_button("usenet-tune", tune, Look::Outlined, !sheet.testing, a, cx, run);
        parts.push(button.into_any_element());
        for (key, ink) in [
            ("usenet_provider_tune_description", dialog::MUTED),
            ("usenet_provider_tune_data_warning", dialog::DANGER),
        ] {
            parts.push(small(say(cx, key), ink).into_any_element());
        }
    }
    parts
}

fn indexer(one: &UsenetIndexer, sheet: &Sheet, a: &Desktop, cx: &Context<Player>) -> Parts {
    let field = |place: usize, label: &str| written(place, say(cx, label), a, cx).into_any_element();
    let hint = words(14., 20.)
        .text_color(rgb(dialog::TEXT_SECONDARY))
        .child(say(cx, "usenet_indexer_hint"));
    // The default, the fixed choices, then all there is.
    let limits = UsenetSourceConfiguration::INDEXER_RESULT_CHOICES.map(Some);
    let limits = [None].into_iter().chain(limits).chain([Some(0)]);
    let limit = |limit: Option<i32>| {
        let label = match limit {
            None => say(cx, "usenet_fetch_default").to_owned(),
            Some(0) => say(cx, "usenet_fetch_unlimited").to_owned(),
            Some(count) => count.to_string(),
        };
        let chosen = one.fetch_results_limit == limit;
        chip(
            format!("usenet-fetch-{limit:?}"),
            label,
            chosen,
            a,
            cx,
            move |v, cx| {
                change(v, cx, |sheet| {
                    if let Kind::Indexer(one) = &mut sheet.source {
                        one.fetch_results_limit = limit;
                    }
                })
            },
        )
    };
    let mut parts = vec![
        hint.into_any_element(),
        field(NAME, "usenet_source_name"),
        field(URL, "usenet_indexer_url"),
        field(API_PATH, "usenet_indexer_api_path"),
        secret("usenet_indexer_key", a, cx),
        priorities(one.priority, "usenet_indexer_priority_hint", a, cx),
        heading(say(cx, "usenet_fetch_limit")).into_any_element(),
        small(say(cx, "usenet_fetch_limit_description"), dialog::MUTED).into_any_element(),
        chips(limits.map(limit), 8.).into_any_element(),
        enabled(one.enabled, a, cx),
    ];
    parts.extend(tests(sheet, a, cx));
    parts
}

/// `SheetActions`: Save, then what can be done with a source that is there. Deleting is confirmed
/// in the place of these.
fn actions(sheet: &Sheet, a: &Desktop, cx: &Context<Player>) -> Parts {
    let label = say(cx, "usenet_save");
    let mut parts = vec![sign_in::primary("usenet-save", label, true, None, a, cx, save)];
    if !sheet.existing {
        return parts;
    }
    if sheet.deleting {
        let question = words(14., 20.)
            .text_color(rgb(dialog::TEXT_SECONDARY))
            .child(say(cx, "usenet_delete_confirm"));
        let keep = |v: &mut Player, cx: &mut Context<Player>| change(v, cx, |sheet| sheet.deleting = false);
        let keep = wide_button(
            "usenet-keep",
            say(cx, "usenet_cancel"),
            Look::Outlined,
            true,
            a,
            cx,
            keep,
        );
        let gone = wide_button(
            "usenet-delete",
            say(cx, "usenet_delete"),
            Look::Danger,
            true,
            a,
            cx,
            delete,
        );
        let buttons = div()
            .flex()
            .gap(px(12.))
            .child(keep.flex_1())
            .child(gone.flex_1());
        parts.push(question.into_any_element());
        parts.push(buttons.into_any_element());
        return parts;
    }
    let accent = rgb(shell::colors(a).secondary.to_rgb_u32());
    let up = say(cx, "usenet_move_up");
    let up = text_button("usenet-up", up, accent, true, cx, |v, cx| step(true, v, cx));
    let down = say(cx, "usenet_move_down");
    let down = text_button("usenet-down", down, accent, true, cx, |v, cx| step(false, v, cx));
    let ask = |v: &mut Player, cx: &mut Context<Player>| change(v, cx, |sheet| sheet.deleting = true);
    let delete = say(cx, "usenet_source_delete");
    let delete = text_button("usenet-ask-delete", delete, rgb(dialog::DANGER), true, cx, ask);
    let line = div().flex().items_center().justify_between();
    parts.push(
        line.child(div().flex().child(up).child(down))
            .child(delete)
            .into_any_element(),
    );
    parts
}

#[cfg(test)]
mod tests {
    use super::moved;

    #[test]
    fn a_source_moves_only_among_those_of_its_priority() {
        let order = |from: &str, earlier: bool| {
            let mut list = vec![("a", 1), ("b", 1), ("c", 2)];
            moved(&mut list, |one| one.0 == from, |one| one.1, earlier);
            list.iter().map(|one| one.0).collect::<String>()
        };
        assert_eq!(order("a", false), "bac");
        assert_eq!(order("b", true), "bac");
        assert_eq!(order("b", false), "abc");
        assert_eq!(order("c", true), "abc");
        assert_eq!(order("a", true), "abc");
        assert_eq!(order("c", false), "abc");
    }
}
