//! The options of the sign-in screen (`ServerOptions.svelte`): another account service than the
//! official one, and the way back.
use super::*;
use crate::locale_format::message;
use dialog::{MUTED, TEXT, TEXT_SECONDARY, words};
use gpui::{AnyElement, App, Div, FocusHandle, FontWeight, Role, Stateful, div, px, rgb, rgba, svg};

const WARNING: u32 = 0xffc857;
/// The address is written into the form of the page.
const ADDRESS: Field = Field::Form(0);

enum Step {
    Options,
    Connect,
    Review(nuvio_sync::Server),
    Official,
}
pub(super) struct Choice {
    step: Step,
    focus: FocusHandle,
    error: String,
    /// The service is asked who it is.
    checking: Option<tokio::task::AbortHandle>,
    switching: bool,
}
impl Drop for Choice {
    fn drop(&mut self) {
        if let Some(checking) = self.checking.take() {
            checking.abort();
        }
    }
}

fn say(cx: &App, key: &str) -> &'static str {
    crate::locale::resource(cx, key, "")
}

impl Player {
    fn choose_server(&mut self, cx: &mut Context<Self>) {
        let focus = cx.focus_handle();
        self.focus_soon(focus.clone(), cx);
        let a = self.app();
        a.auth_ui.cancel_link();
        a.fields.form.clear();
        a.fields.focus = None;
        a.auth_ui.server = Some(Choice {
            step: Step::Options,
            focus,
            error: String::new(),
            checking: None,
            switching: false,
        });
        cx.notify();
    }
    /// Whether there was something to close.
    pub(super) fn close_server_choice(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let a = self.app();
        match &a.auth_ui.server {
            None => return false,
            Some(choice) if choice.switching => return true,
            Some(_) => {}
        }
        a.auth_ui.server = None;
        a.fields.form.clear();
        a.fields.focus = None;
        self.focus.focus(window, cx);
        cx.notify();
        true
    }
    fn server_step(&mut self, step: Step, cx: &mut Context<Self>) {
        let a = self.app();
        if matches!(step, Step::Connect) {
            a.fields.focus_on(ADDRESS);
        }
        if let Some(choice) = &mut a.auth_ui.server {
            choice.step = step;
            choice.error.clear();
        }
        cx.notify();
    }

    /// `check`: asks the address what it is.
    pub(super) fn check_server(&mut self, cx: &mut Context<Self>) {
        let a = self.app();
        let address = a.fields.get(ADDRESS).trim().to_owned();
        let Some(Host::Cloud(_, servers)) = &a.host else {
            return;
        };
        let servers = servers.clone();
        let Some(choice) = a.auth_ui.server.as_mut() else {
            return;
        };
        if choice.checking.is_some() || address.is_empty() || !matches!(choice.step, Step::Connect) {
            return;
        }
        let asked = rt().spawn(async move { servers.discover(&address).await });
        choice.checking = Some(asked.abort_handle());
        choice.error.clear();
        cx.spawn(async move |this, cx| {
            // Closed in the meantime.
            let Ok(found) = asked.await else { return };
            let _ = this.update(cx, |v, cx| {
                let Some(choice) = v.desktop.as_mut().and_then(|a| a.auth_ui.server.as_mut()) else {
                    return;
                };
                choice.checking = None;
                match found {
                    Ok(server) => {
                        choice.step = Step::Review(server);
                        v.app().fields.focus = None;
                    }
                    Err(why) => choice.error = why,
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// `select`: the chosen one, once the user trusts it.
    fn switch_server(&mut self, cx: &mut Context<Self>) {
        let a = self.app();
        let Some(choice) = a.auth_ui.server.as_mut().filter(|choice| !choice.switching) else {
            return;
        };
        let server = match &choice.step {
            Step::Review(server) => Some(server.clone()),
            Step::Official => None,
            _ => return,
        };
        // Nothing else may hold the account while it goes over.
        let Some(mut host) = a.host.take() else { return };
        choice.switching = true;
        choice.error.clear();
        let switched = rt().spawn(async move {
            let switched = host.switch(server).await;
            (host, switched)
        });
        cx.spawn(async move |this, cx| {
            let Ok((host, switched)) = switched.await else {
                return;
            };
            let _ = this.update(cx, |v, cx| {
                let a = v.app();
                a.host = Some(host);
                let Some(choice) = &mut a.auth_ui.server else {
                    return;
                };
                choice.switching = false;
                match switched {
                    Err(why) => choice.error = why,
                    Ok(()) => {
                        a.auth_ui.server = None;
                        a.auth_ui.revealed = false;
                        a.fields = Fields::default();
                        (a.signup, a.notice) = (false, None);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

/// `isPublicServerHost`.
fn is_public(address: &str) -> bool {
    let Ok(address) = url::Url::parse(address) else {
        return true;
    };
    match address.host() {
        None => true,
        Some(url::Host::Domain(name)) => !(name == "localhost" || name.ends_with(".local")),
        Some(url::Host::Ipv4(ip)) => !(ip.is_loopback() || ip.is_private() || ip.is_link_local()),
        Some(url::Host::Ipv6(ip)) => !ip.is_loopback(),
    }
}
fn warning(address: &str) -> &'static str {
    match (address.starts_with("https://"), is_public(address)) {
        (false, true) => "server_warning_public_http",
        (false, false) => "server_warning_http",
        (true, true) => "server_warning_public",
        (true, false) => "server_warning_private",
    }
}

/// The button in the corner of the sign-in screen.
pub(super) fn button(a: &Desktop, cx: &Context<Player>) -> Option<Stateful<Div>> {
    let offered = nuvio_core::app_feature_policy::DESKTOP.custom_server_connections_enabled
        && matches!(a.host, Some(Host::Cloud(..)));
    let label = say(cx, "server_menu_content_description");
    let button = div()
        .id("server-options")
        .role(Role::Button)
        .aria_label(label)
        .absolute()
        .top(px(4.))
        .left(px(8.))
        .size(px(48.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(14.))
        .border_2()
        .border_color(rgba(0))
        .child(
            svg()
                .path("material:moreVert")
                .size(px(24.))
                .text_color(rgb(TEXT)),
        );
    let button = match a.loading || a.auth_ui.is_completing() {
        true => button.opacity(0.45),
        false => button
            .reach(cx)
            .cursor_pointer()
            .hover(|b| b.bg(rgba(0xffffff0f)))
            .focus_visible(|b| b.border_color(rgb(TEXT)))
            .on_click(cx.listener(|v, _, _, cx| v.choose_server(cx))),
    };
    offered.then_some(button)
}

#[derive(Clone, Copy, PartialEq)]
enum Look {
    Plain,
    Main,
}
fn action(
    id: &'static str,
    label: &'static str,
    look: Look,
    enabled: bool,
    cx: &Context<Player>,
    run: impl Fn(&mut Player, &mut Window, &mut Context<Player>) + 'static,
) -> AnyElement {
    let main = look == Look::Main;
    let button = words(16., 20.)
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .w_full()
        .px(px(10.))
        .around(10.)
        .rounded(px(14.))
        .border_2()
        .border_color(rgba(0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_center()
        .when(main, |b| b.bg(rgb(0xf5f5f5)).text_color(rgb(0x111111)))
        .child(label);
    match enabled {
        false => button.opacity(0.45).into_any_element(),
        true => button
            .reach(cx)
            .cursor_pointer()
            .hover(move |b| b.bg(if main { rgb(0xffffff) } else { rgba(0xffffff0f) }))
            .focus_visible(move |b| b.border_color(rgb(if main { 0x4da3ff } else { TEXT })))
            .on_click(cx.listener(move |v, _, window, cx| run(v, window, cx)))
            .into_any_element(),
    }
}

fn detail(label: &'static str, value: String) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(words(12., 16.).text_color(rgb(MUTED)).child(label))
        .child(words(14., 20.).font_weight(FontWeight::SEMIBOLD).child(value))
}

pub(super) fn overlay(a: &Desktop, window: &Window, cx: &Context<Player>) -> Option<Stateful<Div>> {
    let choice = a.auth_ui.server.as_ref()?;
    let custom = match &a.host {
        Some(Host::Cloud(_, servers)) => servers.custom().is_some(),
        _ => false,
    };
    let dismiss = |v: &mut Player, window: &mut Window, cx: &mut Context<Player>| {
        v.close_server_choice(window, cx);
    };
    let column = div().flex().flex_col();
    let mut body = column.gap(px(12.));
    let (title, about) = match &choice.step {
        Step::Options => {
            let connect = if custom {
                "server_menu_change_custom"
            } else {
                "server_menu_custom"
            };
            let content = div()
                .flex()
                .flex_col()
                .child(action(
                    "server-official",
                    say(cx, "server_menu_official"),
                    Look::Plain,
                    custom,
                    cx,
                    |v, _, cx| v.server_step(Step::Official, cx),
                ))
                .child(action(
                    "server-custom",
                    say(cx, connect),
                    Look::Plain,
                    true,
                    cx,
                    |v, _, cx| v.server_step(Step::Connect, cx),
                ));
            let label = say(cx, "server_menu_content_description");
            return Some(dialog::sheet(
                "server-menu",
                label.into(),
                content,
                &choice.focus,
                dismiss,
                a,
                window,
                cx,
            ));
        }
        Step::Connect => {
            let checking = choice.checking.is_some();
            let label = say(cx, "server_connect_url_placeholder");
            let field = text_field::input(ADDRESS, "server-url", label, a, cx)
                .max_w_full()
                .px(px(11.))
                .py(px(11.))
                .rounded(px(14.))
                .border_color(rgba(0))
                .bg(rgba(0xffffff0f))
                .text_size(px(16. * dialog::SCALE))
                .line_height(px(20. * dialog::SCALE))
                .aria_label("Backend URL");
            let ready = !checking && !a.fields.get(ADDRESS).trim().is_empty();
            let check = if checking {
                "server_connect_checking"
            } else {
                "server_connect_action"
            };
            body = body
                .child(field.when(checking, |field| field.opacity(0.45)))
                .child(action(
                    "server-check",
                    say(cx, check),
                    Look::Main,
                    ready,
                    cx,
                    |v, _, cx| v.check_server(cx),
                ));
            ("server_connect_title", "server_connect_subtitle")
        }
        Step::Review(server) => {
            let line =
                |size, height, color, key| words(size, height).text_color(rgb(color)).child(say(cx, key));
            let warning = div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .p(px(14.))
                .rounded(px(14.))
                .bg(rgba(WARNING << 8 | 38))
                .child(line(14., 20., WARNING, "server_warning_title").font_weight(FontWeight::SEMIBOLD))
                .child(line(14., 20., TEXT_SECONDARY, warning(server.url())))
                .child(line(12., 16., TEXT_SECONDARY, "server_warning_credentials"));
            let trust = if choice.switching {
                "server_switching"
            } else {
                "server_review_trust"
            };
            body = body
                .child(detail(
                    say(cx, "server_review_verified_label"),
                    server.url().to_owned(),
                ))
                .child(detail(
                    say(cx, "server_review_key_label"),
                    say(cx, "server_review_key_discovered").to_owned(),
                ))
                .child(warning)
                .child(action(
                    "server-trust",
                    say(cx, trust),
                    Look::Main,
                    !choice.switching,
                    cx,
                    |v, _, cx| v.switch_server(cx),
                ));
            ("server_review_title", "server_review_description")
        }
        Step::Official => {
            let back = if choice.switching {
                "server_switching"
            } else {
                "server_official_action"
            };
            body = body.child(action(
                "server-back",
                say(cx, back),
                Look::Main,
                !choice.switching,
                cx,
                |v, _, cx| v.switch_server(cx),
            ));
            ("server_official_title", "server_official_body")
        }
    };
    let error = (!choice.error.is_empty()).then(|| {
        words(14., 20.)
            .text_color(rgb(dialog::DANGER))
            .child(message(cx, &choice.error))
    });
    let body = body.children(error).child(action(
        "server-cancel",
        say(cx, "action_cancel"),
        Look::Plain,
        !choice.switching,
        cx,
        dismiss,
    ));
    let panel = dialog::Panel {
        id: "server-dialog",
        title: say(cx, title).into(),
        text: Some(say(cx, about).into_any_element()),
        body: Some(body.into_any_element()),
        buttons: Vec::new(),
    };
    Some(dialog::panel(panel, &choice.focus, dismiss, a, window, cx))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_warning_says_who_can_reach_the_service_and_how() {
        for (address, said) in [
            ("https://nuvio.example.com", "server_warning_public"),
            ("http://nuvio.example.com", "server_warning_public_http"),
            ("http://192.168.1.4:8000", "server_warning_http"),
            ("http://172.20.0.2", "server_warning_http"),
            ("http://172.40.0.2", "server_warning_public_http"),
            ("https://box.local", "server_warning_private"),
            ("https://[::1]:8000", "server_warning_private"),
            ("http://169.254.3.1", "server_warning_http"),
        ] {
            assert_eq!(warning(address), said, "{address}");
        }
    }
}
