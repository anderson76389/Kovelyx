//! The sheets that sign in to a media server (`ServerSignInSheet.svelte`, `PlexSignInSheet.svelte`,
//! `SiloSignInSheet.svelte`).
use super::controls::{Dialog, Row, divider, fill, line, outlined, say, words};
use super::*;
use crate::{
    locale_format::Arg,
    services::media_servers::{ConnectionView, failure, message_key, plex, silo},
};
use gpui::{AnyElement, rgba};
use nuvio_engines::servers::{
    PLEX_ID, SILO_ID, ServerFailure, plex_account::PlexReach, server_provider_by_id,
    silo_account::SiloSignInProblem,
};

/// The longest PIN there is.
const PIN: usize = 8;

/// The sign-in on screen.
pub(super) enum Open {
    /// With an address, a user name and a password.
    Form {
        provider: &'static str,
        busy: bool,
        error: Option<ServerFailure>,
    },
    Plex(plex::Flow),
    Silo {
        flow: silo::Flow,
        /// The address that is asked for again after a step back.
        address: String,
    },
}
impl Open {
    fn busy(&self) -> bool {
        match self {
            Self::Form { busy, .. } => *busy,
            Self::Plex(flow) => flow.state().busy,
            Self::Silo { flow, .. } => flow.state().busy,
        }
    }
    fn asks_pin(&self) -> bool {
        match self {
            Self::Form { .. } => false,
            Self::Plex(flow) => flow.state().step == plex::Step::Pin,
            Self::Silo { flow, .. } => flow.state().step == silo::Step::Pin,
        }
    }
}

/// Signs in to a new server, or again to a `known` one with its address and user.
pub(super) fn open(
    v: &mut Player,
    provider: &'static str,
    known: Option<(String, String)>,
    cx: &mut Context<Player>,
) {
    let (address, user) = known.unwrap_or_default();
    let a = v.app();
    let Some(data) = a.data.clone() else { return };
    a.fields.server_address.clone_from(&address);
    a.fields.server_password.clear();
    a.fields.get_mut(Field::SettingSecret).clear();
    a.fields.server_username = if provider == SILO_ID { String::new() } else { user };
    a.native_settings.controls.reveal = false;
    let runtime = rt().handle().clone();
    let open = match provider {
        PLEX_ID => {
            let flow = plex::Flow::start(data, runtime);
            follow(flow.news(), |state| state.connected.clone(), cx);
            Open::Plex(flow)
        }
        SILO_ID => {
            let flow = silo::Flow::start(data, runtime);
            follow(flow.news(), |state| state.connected.clone(), cx);
            Open::Silo { flow, address }
        }
        provider => Open::Form {
            provider,
            busy: false,
            error: None,
        },
    };
    v.app().native_settings.servers.sign_in = Some(open);
    v.ask_sheet(sheet, submit, close, cx);
}

/// Shows every step of a sign-in, and the server once it is there.
fn follow<S: Send + std::marker::Sync + 'static>(
    mut news: tokio::sync::watch::Receiver<S>,
    connected: impl Fn(&S) -> Option<ConnectionView> + 'static,
    cx: &mut Context<Player>,
) {
    cx.spawn(async move |this, cx| {
        while news.changed().await.is_ok() {
            let done = connected(&news.borrow_and_update());
            let shown = this.update(cx, |v, cx| {
                let settings = &mut v.app().native_settings;
                let Some(open) = &settings.servers.sign_in else {
                    return false;
                };
                let (busy, pin) = (open.busy(), open.asks_pin());
                settings.asking = busy;
                if !pin {
                    v.app().fields.get_mut(Field::SettingSecret).clear();
                }
                cx.notify();
                match done {
                    Some(server) => {
                        v.signed_in(server, cx);
                        false
                    }
                    None => true,
                }
            });
            if !shown.unwrap_or(false) {
                return;
            }
        }
    })
    .detach();
}

impl Player {
    fn signed_in(&mut self, server: ConnectionView, cx: &mut Context<Self>) {
        self.app().native_settings.asking = false;
        self.drop_setting_dialog(cx);
        self.app().home.complete = false;
        self.open_server(server.id, cx);
    }
    fn sign_in_with_password(&mut self, cx: &mut Context<Self>) {
        let a = self.app();
        let (address, user) = (
            a.fields.server_address.trim().to_owned(),
            a.fields.server_username.trim().to_owned(),
        );
        let Some(Open::Form {
            provider,
            busy,
            error,
        }) = &mut a.native_settings.servers.sign_in
        else {
            return;
        };
        let Some(data) = a.data.clone() else { return };
        if *busy || address.is_empty() || user.is_empty() {
            return;
        }
        (*busy, *error) = (true, None);
        let (provider, password) = (*provider, a.fields.server_password.clone());
        a.native_settings.asking = true;
        let work = rt().spawn(async move {
            let done = data.connect_media_server(provider, &address, &user, &password);
            done.await
        });
        cx.spawn(async move |this, cx| {
            let done = work.await.unwrap_or_else(|error| Err(error.to_string()));
            let _ = this.update(cx, |v, cx| {
                let settings = &mut v.app().native_settings;
                settings.asking = false;
                let Some(Open::Form { busy, error, .. }) = &mut settings.servers.sign_in else {
                    return;
                };
                *busy = false;
                match done {
                    Ok(server) => v.signed_in(server, cx),
                    Err(code) => *error = failure(&code),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    /// Only what a PIN can have stays in its field, and nothing written is wrong yet.
    pub(in crate::desktop) fn server_field_edited(&mut self, field: Field) {
        let a = self.app();
        let Some(open) = &mut a.native_settings.servers.sign_in else {
            return;
        };
        if let Open::Form { error, .. } = open {
            *error = None;
        }
        if field == Field::SettingSecret && open.asks_pin() {
            let text = a.fields.get(field);
            let digits: String = text.chars().filter(char::is_ascii_digit).take(PIN).collect();
            if digits != text {
                *a.fields.get_mut(field) = digits;
                a.fields.focus_on(field);
            }
        }
    }
}

/// Enter in one of the fields, or the button of the step.
fn submit(v: &mut Player, cx: &mut Context<Player>) {
    let a = v.app();
    let pin = a.fields.get(Field::SettingSecret).trim().to_owned();
    match &a.native_settings.servers.sign_in {
        Some(Open::Form { .. }) => v.sign_in_with_password(cx),
        Some(Open::Plex(flow)) => flow.submit_pin(&pin),
        Some(Open::Silo { flow, .. }) => match flow.state().step {
            silo::Step::Address => flow.find(&a.fields.server_address),
            silo::Step::Password => {
                let password = std::mem::take(&mut a.fields.server_password);
                flow.password(&a.fields.server_username, password);
            }
            silo::Step::Pin => flow.submit_pin(&pin),
            _ => {}
        },
        None => {}
    }
}
fn close(v: &mut Player, _: &mut Context<Player>) {
    let a = v.app();
    match a.native_settings.servers.sign_in.take() {
        Some(Open::Plex(flow)) => flow.close(),
        Some(Open::Silo { flow, .. }) => flow.close(),
        Some(Open::Form { .. }) | None => {}
    }
    a.native_settings.asking = false;
    a.fields.server_password.clear();
    a.fields.get_mut(Field::SettingSecret).clear();
}

fn sheet(a: &Desktop, cx: &Context<Player>) -> Dialog {
    let Some(open) = &a.native_settings.servers.sign_in else {
        return Dialog::default();
    };
    let (name, parts) = match open {
        Open::Form {
            provider,
            busy,
            error,
        } => form(provider, *busy, *error, a, cx),
        Open::Plex(flow) => ("Plex".to_owned(), plex_steps(flow, a, cx)),
        Open::Silo { flow, .. } => {
            let state = flow.state();
            (state.name().to_owned(), silo_steps(&state, a, cx))
        }
    };
    let content = div().px(px(20.)).pb(px(20.)).flex().flex_col().children(parts);
    Dialog {
        title: fill(cx, "servers_sign_in_title", &[Arg::Text(&name)]),
        extra: Some(content.into_any_element()),
        sheet: true,
        ..Default::default()
    }
}

type Parts = Vec<AnyElement>;
/// `SheetHeader`.
fn header(title: impl Into<SharedString>, about: impl Into<SharedString>) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(
            words(22., 28.)
                .truncate()
                .font_weight(FontWeight::SEMIBOLD)
                .child(title.into()),
        )
        .child(
            words(14., 20.)
                .boxed()
                .min_h(px(20.))
                .text_color(rgb(dialog::TEXT_SECONDARY))
                .child(about.into()),
        )
        .into_any_element()
}
fn space(height: f32) -> AnyElement {
    div().flex_none().h(px(height)).into_any_element()
}
/// `SignInErrorText`.
fn wrong(why: Option<&'static str>) -> Option<AnyElement> {
    let text = words(12., 16.).down(10.).text_color(rgb(dialog::DANGER));
    Some(text.child(why?).into_any_element())
}
/// `SignInStatusLine`.
fn said(text: impl Into<SharedString>, waits: bool, bad: bool, a: &Desktop) -> AnyElement {
    let ink = if bad {
        dialog::DANGER
    } else {
        dialog::TEXT_SECONDARY
    };
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .children(waits.then(|| toast::indicator("sign-in-waiting", 16., Duration::ZERO, a)))
        .child(words(14., 20.).text_color(rgb(ink)).child(text.into()))
        .into_any_element()
}
/// `SignInPrimaryButton`. While it works it only turns, or says so with `busy`.
pub(super) fn primary(
    id: &'static str,
    text: &'static str,
    enabled: bool,
    busy: Option<&'static str>,
    a: &Desktop,
    cx: &Context<Player>,
    run: impl Fn(&mut Player, &mut Context<Player>) + 'static,
) -> AnyElement {
    let colors = shell::colors(a);
    let on_accent = rgb(colors.on_secondary.to_rgb_u32());
    let enabled = enabled && busy.is_none();
    let (fill, ink) = if enabled {
        (rgb(colors.secondary.to_rgb_u32()), on_accent)
    } else {
        (rgba(dialog::TEXT << 8 | 31), rgba(dialog::TEXT << 8 | 97))
    };
    let turning = busy.map(|_| toast::indicator_in(ink, "sign-in-busy", 16., Duration::ZERO));
    words(14., 20.)
        .boxed()
        .id(id)
        .role(Role::Button)
        .aria_label(text)
        .flex_none()
        .w_full()
        .h(px(56.))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .rounded(px(16.))
        .border_2()
        .border_color(rgba(0))
        .bg(fill)
        .text_color(ink)
        .font_weight(FontWeight::MEDIUM)
        .when(enabled, |s| {
            s.reach(cx)
                .cursor_pointer()
                .focus_visible(|s| s.border_color(rgb(dialog::TEXT)))
                .on_click(cx.listener(move |v, _, _, cx| run(v, cx)))
        })
        .children(turning)
        .child(busy.unwrap_or(text))
        .into_any_element()
}
/// `SignInTextButton`.
fn quiet(
    id: &'static str,
    text: &'static str,
    enabled: bool,
    a: &Desktop,
    cx: &Context<Player>,
    run: impl Fn(&mut Player, &mut Context<Player>) + 'static,
) -> AnyElement {
    let accent = shell::colors(a).secondary.to_rgb_u32();
    words(14., 20.)
        .boxed()
        .id(id)
        .role(Role::Button)
        .aria_label(text)
        .flex_none()
        .w_full()
        .down(8.)
        .min_h(px(40.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(20.))
        .border_2()
        .border_color(rgba(0))
        .text_color(rgb(accent))
        .font_weight(FontWeight::MEDIUM)
        .map(|s| {
            if !enabled {
                return s.opacity(0.38);
            }
            s.reach(cx)
                .cursor_pointer()
                .hover(move |s| s.bg(rgba(accent << 8 | 20)))
                .focus_visible(|s| s.border_color(rgb(dialog::TEXT)))
                .on_click(cx.listener(move |v, _, _, cx| run(v, cx)))
        })
        .child(text)
        .into_any_element()
}
/// `SignInCodeCard`: pressing it copies the code.
fn code_card(
    shown: &str,
    copied_as: &str,
    waiting: &'static str,
    apart: f32,
    a: &Desktop,
    cx: &Context<Player>,
) -> [AnyElement; 3] {
    let copied = a.native_settings.servers.copied.as_deref() == Some(copied_as);
    let copy = copied_as.to_owned();
    // The letters stand apart from each other.
    let letters = shown.chars().map(|letter| div().child(letter.to_string()));
    let card = words(28., 36.)
        .id("sign-in-code")
        .role(Role::Button)
        .aria_label(shown.to_owned())
        .flex_none()
        .w_full()
        .around(18.)
        .flex()
        .justify_center()
        .gap(px(apart * dialog::SCALE))
        .rounded(px(16.))
        .border_2()
        .border_color(rgba(0))
        .bg(rgb(shell::colors(a).background_card.to_rgb_u32()))
        .font_weight(FontWeight::SEMIBOLD)
        .reach(cx)
        .cursor_pointer()
        .focus_visible(|s| s.border_color(rgb(dialog::TEXT)))
        .on_click(cx.listener(move |v, _, _, cx| {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(copy.clone()));
            v.app().native_settings.servers.copied = Some(copy.clone());
            cx.notify();
        }))
        .children(letters);
    let status = if copied {
        said(say(cx, "servers_code_copied"), false, false, a)
    } else {
        said(waiting, true, false, a)
    };
    [card.into_any_element(), space(12.), status]
}
/// `SignInPicker`.
fn picker(rows: Vec<Row>, a: &Desktop, cx: &Context<Player>) -> AnyElement {
    let last = rows.len().saturating_sub(1);
    let rows = rows.into_iter().enumerate();
    div()
        .w_full()
        .rounded(px(16.))
        .bg(rgb(shell::colors(a).background_card.to_rgb_u32()))
        .children(rows.map(|(i, row)| {
            let between = divider().ml(px(16.)).mr(px(16.));
            div()
                .when(i > 0, |s| s.child(between))
                .child(line(row, i == 0, i == last, a, cx))
        }))
        .into_any_element()
}
/// `SignInPinStep`.
fn pin_step(
    (name, server): (&str, &str),
    wrong_pin: bool,
    error: Option<&'static str>,
    busy: bool,
    a: &Desktop,
    cx: &Context<Player>,
) -> Parts {
    let ready = !a.fields.get(Field::SettingSecret).trim().is_empty();
    let mut parts = vec![
        header(
            fill(cx, "servers_pin_title", &[Arg::Text(name)]),
            server.to_owned(),
        ),
        space(20.),
        outlined(
            Field::SettingSecret,
            "server-pin",
            say(cx, "servers_pin_hint"),
            "",
            a,
            cx,
        )
        .into_any_element(),
    ];
    parts.extend(wrong(wrong_pin.then(|| say(cx, "servers_pin_wrong"))));
    parts.extend(wrong(error));
    parts.push(space(20.));
    let connect = say(cx, "servers_connect");
    parts.push(primary(
        "server-pin-connect",
        connect,
        ready,
        busy.then_some(""),
        a,
        cx,
        submit,
    ));
    parts
}
/// What went wrong with a server (`failureMessage`).
fn told(error: Option<ServerFailure>, cx: &gpui::App) -> Option<&'static str> {
    error.map(|error| say(cx, message_key(error)))
}
fn field(field: Field, id: &'static str, key: &str, a: &Desktop, cx: &Context<Player>) -> AnyElement {
    outlined(field, id, say(cx, key), "", a, cx).into_any_element()
}

fn form(
    provider: &str,
    busy: bool,
    error: Option<ServerFailure>,
    a: &Desktop,
    cx: &Context<Player>,
) -> (String, Parts) {
    let known = server_provider_by_id(provider);
    let (name, least) = known.map_or(("", ""), |provider| {
        (provider.display_name, provider.minimum_version)
    });
    let with = |key: &str| fill(cx, key, &[Arg::Text(name)]);
    let error = error.map(|error| match error {
        ServerFailure::AuthRequired => say(cx, "servers_error_auth").to_owned(),
        ServerFailure::NotFound => say(cx, "servers_error_address").to_owned(),
        ServerFailure::Unreachable => say(cx, "servers_error_unreachable").to_owned(),
        ServerFailure::Unsupported => fill(
            cx,
            "servers_error_unsupported",
            &[Arg::Text(name), Arg::Text(least)],
        ),
        other => say(cx, message_key(other)).to_owned(),
    });
    let fields = div()
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(field(
            Field::ServerAddress,
            "server-address",
            "servers_address",
            a,
            cx,
        ))
        .child(field(
            Field::ServerUsername,
            "server-user",
            "servers_username",
            a,
            cx,
        ))
        .child(field(
            Field::ServerPassword,
            "server-password",
            "servers_password",
            a,
            cx,
        ))
        .when(busy, |s| s.opacity(0.5));
    let ready = !a.fields.server_address.trim().is_empty() && !a.fields.server_username.trim().is_empty();
    let mut parts = vec![
        header(with("servers_sign_in_title"), with("servers_sign_in_subtitle")),
        space(20.),
        fields.into_any_element(),
    ];
    parts.extend(error.map(|error| {
        let text = words(12., 16.).down(10.).text_color(rgb(dialog::DANGER));
        text.child(error).into_any_element()
    }));
    parts.push(space(20.));
    let (connect, busy) = (
        say(cx, "servers_connect"),
        busy.then(|| say(cx, "servers_connecting")),
    );
    parts.push(primary("server-connect", connect, ready, busy, a, cx, submit));
    (name.to_owned(), parts)
}

fn plex(v: &mut Player, act: impl FnOnce(&plex::Flow)) {
    if let Some(Open::Plex(flow)) = &v.app().native_settings.servers.sign_in {
        act(flow);
    }
}
fn plex_steps(flow: &plex::Flow, a: &Desktop, cx: &Context<Player>) -> Parts {
    use plex::{Mode, Phase, Step};
    let state = flow.state();
    let title = fill(cx, "servers_sign_in_title", &[Arg::Text("Plex")]);
    let error = told(state.error, cx);
    let server = state.server.as_ref().map_or("", |server| server.name.as_str());
    match state.step {
        Step::Code => {
            let mut parts = vec![header(title, say(cx, "plex_sign_in_subtitle")), space(20.)];
            let mode = state.mode;
            match (state.phase, mode) {
                (Phase::Starting, _) => {
                    parts.push(said(say(cx, "plex_code_starting"), true, false, a));
                }
                (Phase::Expired, _) => {
                    let again = say(cx, "plex_new_code");
                    parts.push(said(say(cx, "plex_code_expired"), false, true, a));
                    parts.push(space(16.));
                    parts.push(primary("plex-again", again, true, None, a, cx, move |v, _| {
                        plex(v, |flow| flow.new_code(mode))
                    }));
                }
                (Phase::Waiting, Mode::Browser) => {
                    let go = say(cx, "plex_continue");
                    let there = state.page.is_some();
                    parts.push(primary("plex-page", go, there, None, a, cx, |v, cx| {
                        let mut page = None;
                        plex(v, |flow| page = flow.open_page());
                        if let Some(page) = page {
                            cx.open_url(&page);
                        }
                    }));
                    if state.opened {
                        parts.push(space(12.));
                        parts.push(said(say(cx, "plex_browser_waiting"), true, false, a));
                    }
                }
                (Phase::Waiting, Mode::Link) => {
                    let page = Arg::Text(nuvio_engines::servers::plex_account::LINK_PAGE);
                    parts.push(body(fill(cx, "plex_code_instructions", &[page])));
                    parts.push(space(12.));
                    let code = state.code.as_deref().unwrap_or_default();
                    parts.extend(code_card(code, code, say(cx, "plex_code_waiting"), 6., a, cx));
                }
            }
            if state.phase != Phase::Starting {
                let (key, other) = match mode {
                    Mode::Browser => ("plex_use_code", Mode::Link),
                    Mode::Link => ("plex_use_browser", Mode::Browser),
                };
                parts.push(quiet("plex-other", say(cx, key), true, a, cx, move |v, _| {
                    plex(v, |flow| flow.new_code(other))
                }));
            }
            parts
        }
        Step::Servers => {
            let account = state.account.as_deref();
            let about = account.map(|name| fill(cx, "plex_servers_subtitle", &[Arg::Text(name)]));
            let mut parts = vec![
                header(say(cx, "plex_servers_title"), about.unwrap_or_default()),
                space(16.),
            ];
            if state.servers.is_empty() {
                parts.push(if state.reaching {
                    said(say(cx, "plex_servers_finding"), true, false, a)
                } else {
                    said(say(cx, "plex_servers_none"), false, true, a)
                });
            } else {
                if state.reaching {
                    parts.push(said(say(cx, "plex_servers_checking"), true, false, a));
                    parts.push(space(12.));
                }
                let row = |server: &nuvio_gpui_tracking::servers_plex::PlexServerView| {
                    let mut about = say(
                        cx,
                        if server.owned {
                            "plex_server_owned"
                        } else {
                            "plex_server_shared"
                        },
                    )
                    .to_owned();
                    if !state.reaching {
                        let reach = match server.reach {
                            PlexReach::Local => "plex_reach_local",
                            PlexReach::Remote => "plex_reach_remote",
                            PlexReach::Relay => "plex_reach_relay_detail",
                            PlexReach::Offline => "plex_reach_offline_detail",
                        };
                        about = format!("{about} · {}", say(cx, reach));
                    }
                    let id = server.machine_id.clone();
                    let pick = move |v: &mut Player, _: &mut Context<Player>| {
                        plex(v, |flow| flow.pick_server(&id));
                    };
                    let row = Row::open(
                        format!("plex-server-{}", server.machine_id),
                        server.name.clone(),
                        about,
                        pick,
                    );
                    row.icon("material:dns")
                        .enabled(!state.reaching && !state.busy && plex::reachable(server))
                };
                parts.push(picker(state.servers.iter().map(row).collect(), a, cx));
            }
            parts.extend(wrong(error));
            parts
        }
        Step::Users => {
            let row = |user: &nuvio_engines::servers::plex_account::PlexHomeUser| {
                let kind = if user.admin {
                    Some("plex_user_admin")
                } else {
                    user.restricted.then_some("plex_user_managed")
                };
                let pin = user.has_pin.then_some("servers_has_pin");
                let about: Vec<_> = kind.into_iter().chain(pin).map(|key| say(cx, key)).collect();
                let uuid = user.uuid.clone();
                let pick = move |v: &mut Player, _: &mut Context<Player>| {
                    plex(v, |flow| flow.pick_user(&uuid));
                };
                let id = format!("plex-user-{}", user.uuid);
                Row::open(id, user.name.clone(), about.join(" · "), pick)
                    .icon("material:person")
                    .enabled(!state.busy)
            };
            let mut parts = vec![
                header(
                    say(cx, "plex_users_title"),
                    fill(cx, "plex_users_subtitle", &[Arg::Text(server)]),
                ),
                space(16.),
                picker(state.users.iter().map(row).collect(), a, cx),
            ];
            parts.extend(wrong(error));
            parts.push(plex_back(state.busy, a, cx));
            parts
        }
        Step::Pin => {
            let name = state.pin_for.as_ref().map_or("", |user| user.name.as_str());
            let mut parts = pin_step((name, server), state.pin_wrong, error, state.busy, a, cx);
            parts.push(plex_back(state.busy, a, cx));
            parts
        }
        Step::SigningIn => vec![
            header(title, ""),
            space(16.),
            said(say(cx, "servers_signing_in"), true, false, a),
        ],
        Step::Failed => {
            let mode = state.mode;
            let mut parts = vec![header(title, say(cx, "plex_sign_in_subtitle"))];
            parts.extend(wrong(error.or_else(|| told(Some(ServerFailure::Failed), cx))));
            parts.push(space(20.));
            let again = say(cx, "action_retry");
            parts.push(primary("plex-retry", again, true, None, a, cx, move |v, _| {
                plex(v, |flow| flow.new_code(mode))
            }));
            parts
        }
    }
}
fn plex_back(busy: bool, a: &Desktop, cx: &Context<Player>) -> AnyElement {
    quiet("plex-back", say(cx, "action_back"), !busy, a, cx, |v, _| {
        plex(v, plex::Flow::back)
    })
}
fn body(text: String) -> AnyElement {
    let text = words(14., 20.)
        .text_color(rgb(dialog::TEXT_SECONDARY))
        .child(text);
    text.into_any_element()
}

fn silo(v: &mut Player, act: impl FnOnce(&silo::Flow)) {
    if let Some(Open::Silo { flow, .. }) = &v.app().native_settings.servers.sign_in {
        act(flow);
    }
}
fn silo_steps(state: &silo::State, a: &Desktop, cx: &Context<Player>) -> Parts {
    use silo::{Phase, Step};
    let name = state.name();
    let with = |key: &str| fill(cx, key, &[Arg::Text(name)]);
    let error = match state.problem {
        Some(SiloSignInProblem::NotSilo) => Some(say(cx, "silo_error_not_silo")),
        Some(SiloSignInProblem::TemporaryPassword) => Some(say(cx, "silo_error_temporary_password")),
        Some(SiloSignInProblem::PasswordSignInOff) => Some(say(cx, "silo_error_password_off")),
        Some(SiloSignInProblem::TooManyTries) => Some(say(cx, "silo_error_too_many_tries")),
        None => told(state.error, cx),
    };
    let idle = !state.busy;
    let back = || {
        quiet("silo-back", say(cx, "action_back"), idle, a, cx, |v, cx| {
            let mut left = false;
            silo(v, |flow| left = flow.back_to_address());
            let a = v.app();
            if left && let Some(Open::Silo { address, .. }) = &a.native_settings.servers.sign_in {
                a.fields.server_address.clone_from(address);
            }
            cx.notify();
        })
    };
    match state.step {
        Step::Address | Step::Finding => {
            let finding = state.step == Step::Finding;
            let title = fill(cx, "servers_sign_in_title", &[Arg::Text("Silo")]);
            let mut parts = vec![
                header(title, say(cx, "silo_address_subtitle")),
                space(20.),
                field(Field::ServerAddress, "server-address", "servers_address", a, cx),
            ];
            parts.extend(wrong(error));
            parts.push(space(20.));
            let ready = !a.fields.server_address.trim().is_empty();
            parts.push(primary(
                "silo-find",
                say(cx, "action_continue"),
                ready,
                finding.then_some(""),
                a,
                cx,
                submit,
            ));
            parts
        }
        Step::Code => {
            let mut parts = vec![
                header(with("servers_sign_in_title"), with("silo_code_subtitle")),
                space(20.),
            ];
            match (state.phase, &state.code) {
                (Phase::Unavailable, _) => {
                    parts.push(said(say(cx, "silo_code_unavailable"), false, true, a));
                }
                (Phase::Expired | Phase::Denied, _) => {
                    let why = if state.phase == Phase::Denied {
                        "silo_code_denied"
                    } else {
                        "silo_code_expired"
                    };
                    let again = say(cx, "silo_new_code");
                    parts.push(said(say(cx, why), false, true, a));
                    parts.push(space(16.));
                    parts.push(primary("silo-again", again, true, None, a, cx, |v, _| {
                        silo(v, silo::Flow::new_code)
                    }));
                }
                (Phase::Waiting, Some(code)) => {
                    let page = code.link_with_code.clone();
                    let approve = say(cx, "silo_approve_in_browser");
                    parts.push(primary("silo-page", approve, true, None, a, cx, move |_, cx| {
                        cx.open_url(&page)
                    }));
                    parts.push(space(16.));
                    let link = Arg::Text(&code.link);
                    parts.push(body(fill(cx, "silo_code_instructions", &[link])));
                    parts.push(space(12.));
                    let waiting = say(cx, "silo_code_waiting");
                    parts.extend(code_card(&code.shown_code, &code.user_code, waiting, 4., a, cx));
                }
                _ => parts.push(said(say(cx, "silo_code_starting"), true, false, a)),
            }
            parts.extend(wrong(error));
            if state
                .server
                .as_ref()
                .is_some_and(|server| server.password_sign_in)
            {
                let label = say(cx, "silo_use_password");
                parts.push(quiet("silo-password", label, idle, a, cx, |v, _| {
                    silo(v, silo::Flow::use_password)
                }));
            }
            parts.push(back());
            parts
        }
        Step::Password => {
            let fields = div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .child(field(
                    Field::ServerUsername,
                    "server-user",
                    "servers_username",
                    a,
                    cx,
                ))
                .child(field(
                    Field::ServerPassword,
                    "server-password",
                    "servers_password",
                    a,
                    cx,
                ));
            let mut parts = vec![
                header(with("servers_sign_in_title"), with("silo_password_subtitle")),
                space(20.),
                fields.into_any_element(),
            ];
            parts.extend(wrong(error));
            parts.push(space(20.));
            let ready = !a.fields.server_username.trim().is_empty() && !a.fields.server_password.is_empty();
            let connect = say(cx, "servers_connect");
            let busy = state.busy.then_some("");
            parts.push(primary("silo-connect", connect, ready, busy, a, cx, submit));
            if state.server.as_ref().is_some_and(|server| server.code_sign_in) {
                parts.push(quiet(
                    "silo-code",
                    say(cx, "silo_use_code"),
                    idle,
                    a,
                    cx,
                    |v, _| silo(v, silo::Flow::use_code),
                ));
            }
            parts.push(back());
            parts
        }
        Step::Profiles => {
            let row = |profile: &nuvio_engines::servers::silo_account::SiloProfile| {
                let kids = profile.is_child.then_some("silo_profile_kids");
                let pin = profile.has_pin.then_some("servers_has_pin");
                let about: Vec<_> = kids.into_iter().chain(pin).map(|key| say(cx, key)).collect();
                let id = profile.id.clone();
                let pick = move |v: &mut Player, _: &mut Context<Player>| {
                    silo(v, |flow| flow.pick_profile(&id));
                };
                let row_id = format!("silo-profile-{}", profile.id);
                Row::open(row_id, profile.name.clone(), about.join(" · "), pick)
                    .icon("material:person")
                    .enabled(idle)
            };
            let mut parts = vec![
                header(say(cx, "silo_profiles_title"), name.to_owned()),
                space(16.),
                picker(state.profiles.iter().map(row).collect(), a, cx),
            ];
            parts.extend(wrong(error));
            parts
        }
        Step::Pin => {
            let who = state.pin_for.as_ref().map_or("", |profile| profile.name.as_str());
            let mut parts = pin_step((who, name), state.pin_wrong, error, state.busy, a, cx);
            if state.profiles.len() > 1 {
                let label = say(cx, "action_back");
                parts.push(quiet("silo-profiles", label, idle, a, cx, |v, _| {
                    silo(v, silo::Flow::back_to_profiles)
                }));
            }
            parts
        }
        Step::SigningIn => vec![
            header(with("servers_sign_in_title"), ""),
            space(16.),
            said(say(cx, "servers_signing_in"), true, false, a),
        ],
        Step::Failed => {
            let mut parts = vec![header(with("servers_sign_in_title"), "")];
            parts.extend(wrong(error.or_else(|| told(Some(ServerFailure::Failed), cx))));
            parts.push(space(20.));
            let again = say(cx, "action_retry");
            parts.push(primary("silo-retry", again, true, None, a, cx, |v, cx| {
                silo(v, |flow| {
                    flow.back_to_address();
                });
                cx.notify();
            }));
            parts
        }
    }
}
