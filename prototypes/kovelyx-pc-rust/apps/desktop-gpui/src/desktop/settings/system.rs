//! Settings → Account and Settings → Advanced (`AccountPage.svelte`, `AdvancedPage.svelte`).
use super::controls::{Dialog, Row, group, plain_card, say, section, titled, words};
use super::*;

pub(super) fn account(p: Div, a: &Desktop, cx: &Context<Player>) -> Div {
    let cloud = matches!(a.host, Some(Host::Cloud(..)));
    let user = a.native_settings.account_user();
    if cloud && user.is_none() {
        // Read in a moment.
        return p;
    }
    let muted = rgb(dialog::MUTED);
    let line = |label: &str, value: Div| {
        words(15., 22.)
            .flex()
            .items_center()
            .gap(px(16.))
            .child(div().flex_none().text_color(muted).child(say(cx, label)))
            .child(
                value
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_right()
                    .font_weight(FontWeight::MEDIUM),
            )
    };
    let info = div().flex().flex_col().gap(px(8.));
    let info = match user {
        None => info.child(
            words(15., 22.)
                .text_color(muted)
                .child(say(cx, "settings_account_not_signed_in")),
        ),
        Some(user) => {
            let status = if user.is_anonymous {
                "settings_account_status_anonymous"
            } else {
                "settings_account_status_signed_in"
            };
            let accent = rgb(shell::colors(a).secondary.to_rgb_u32());
            let email = user.email.clone().filter(|_| !user.is_anonymous);
            info.child(line(
                "settings_account_status",
                div().text_color(accent).child(say(cx, status)),
            ))
            .children(email.map(|email| line("settings_account_email", div().child(email))))
        }
    };
    let about = group(a)
        .p(px(18.))
        .flex()
        .flex_col()
        .gap(px(14.))
        .child(
            words(18., 24.)
                .font_weight(FontWeight::SEMIBOLD)
                .child(say(cx, "compose_settings_page_account")),
        )
        .child(info);
    let p = p.child(about);
    if cloud {
        return p.child(primary(
            "sign-out",
            say(cx, "settings_account_sign_out"),
            a,
            cx,
            |v, cx| v.ask_sign_out(cx),
        ));
    }
    // Without an account there is no page of profiles to edit the one there is.
    let edit = Row::open(
        "edit-local-profile",
        say(cx, "profile_edit_edit_title"),
        "",
        |v, cx| v.profile_editor(false, cx),
    );
    p.child(controls::card(vec![edit], a, cx))
}

/// `NuvioPrimaryButton`: a button as wide as the page.
fn primary(
    id: &'static str,
    label: &'static str,
    a: &Desktop,
    cx: &Context<Player>,
    run: impl Fn(&mut Player, &mut Context<Player>) + 'static,
) -> Stateful<Div> {
    let colors = shell::colors(a);
    let ring = rgb(colors.focus_ring.to_rgb_u32());
    words(16., 20.)
        .boxed()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .w_full()
        .h(px(52.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(16.))
        .border_3()
        .border_color(gpui::rgba(0))
        .bg(rgb(colors.secondary.to_rgb_u32()))
        .text_color(rgb(colors.on_secondary.to_rgb_u32()))
        .font_weight(FontWeight::SEMIBOLD)
        .reach(cx)
        .cursor_pointer()
        .focus_visible(move |s| s.border_color(ring))
        .on_click(cx.listener(move |v, _, _, cx| run(v, cx)))
        .child(label)
}

impl Player {
    /// The question before the account is left.
    pub(in crate::desktop) fn ask_sign_out(&mut self, cx: &mut Context<Self>) {
        let data = self.app().data.as_ref();
        let downloads = data.is_some_and(|data| data.any_downloads());
        self.ask_setting(move |_, cx| sign_out(downloads, cx), cx);
    }
}
fn sign_out(downloads: bool, cx: &Context<Player>) -> Dialog {
    let detail = || {
        let warning = say(cx, "settings_account_downloads_deleted_warning");
        let warning = words(14., 20.)
            .text_color(rgb(dialog::TEXT_SECONDARY))
            .child(warning);
        warning.into_any_element()
    };
    Dialog {
        title: say(cx, "settings_account_sign_out_confirm_title").into(),
        message: say(cx, "settings_account_sign_out_confirm_message").into(),
        extra: downloads.then(detail),
        buttons: vec![
            dialog::Button::plain(say(cx, "action_cancel"), |v, window, cx| {
                v.close_setting_dialog(window, cx);
            }),
            dialog::Button::accent(say(cx, "settings_account_sign_out"), |v, window, cx| {
                v.close_setting_dialog(window, cx);
                v.signout(cx);
            }),
        ],
        ..Default::default()
    }
}

pub(super) fn advanced(mut p: Div, a: &Desktop, cx: &Context<Player>) -> Div {
    use crate::close_to_tray;
    if close_to_tray::SUPPORTED {
        let tray = Row::switch(
            "close-to-tray",
            say(cx, "settings_advanced_close_to_tray"),
            say(cx, "settings_advanced_close_to_tray_description"),
            close_to_tray::is_on(cx),
            |on, _, cx| close_to_tray::set(on, cx),
        );
        let title = say(cx, "settings_advanced_section_window_behavior");
        p = p.child(section(title, vec![tray], a, cx));
    }
    if let Some((user, remembers)) = a.native_settings.account.as_ref() {
        let user = user.clone();
        let remember = Row::switch(
            "remember-profile",
            say(cx, "settings_advanced_remember_last_profile"),
            say(cx, "settings_advanced_remember_last_profile_description"),
            *remembers,
            move |on, v, cx| v.remember_profile(user.clone(), on, cx),
        );
        let title = say(cx, "settings_advanced_section_startup");
        p = p.child(section(title, vec![remember], a, cx));
    }
    if let Some(allowed) = a.native_settings.discord_allowed {
        let discord = Row::switch(
            "discord-rich-presence",
            say(cx, "settings_advanced_discord_rich_presence"),
            // Less is shared than by the other apps, so their text would say too much.
            "Show that you are watching a movie or a series on your Discord profile, without its name. Off by default.",
            allowed,
            |on, v, cx| v.set_discord_presence(on, cx),
        );
        let title = say(cx, "settings_advanced_section_discord");
        p = p.child(section(title, vec![discord], a, cx));
    }
    if super::super::controller::SUPPORTED {
        let enabled = a.data.as_ref().is_some_and(|data| data.controller_enabled);
        let controller = Row::switch(
            "controller-input",
            say(cx, "settings_advanced_controller_input"),
            say(cx, "settings_advanced_controller_input_description"),
            enabled,
            |on, v, cx| v.set_controller_input(on, cx),
        );
        let sounds = Row::switch(
            "controller-sounds",
            say(cx, "settings_advanced_controller_sounds"),
            say(cx, "settings_advanced_controller_sounds_description"),
            controller_sounds::is_on(cx),
            |on, v, cx| {
                if let Err(error) = controller_sounds::set(on, cx) {
                    v.app().notify(error);
                }
                cx.notify();
            },
        );
        let title = say(cx, "settings_advanced_section_controller");
        p = p.child(titled(title).child(plain_card(vec![controller, sounds], a, cx)));
    }
    let about = if a.native_settings.watching_cleared {
        "settings_advanced_clear_cw_cache_done"
    } else {
        "settings_advanced_clear_cw_cache_subtitle"
    };
    let clear = Row::open(
        "clear-watching",
        say(cx, "settings_advanced_clear_cw_cache"),
        say(cx, about),
        |v, cx| v.clear_watching_cache(cx),
    );
    let p = p.child(section(
        say(cx, "settings_advanced_section_cache"),
        vec![clear],
        a,
        cx,
    ));
    performance::controls(p, a, cx).child(older::section(a, cx))
}

impl Player {
    fn set_controller_input(&mut self, enable: bool, cx: &mut Context<Self>) {
        let a = self.app();
        let (Some(data), false) = (a.data.clone(), a.loading) else {
            return;
        };
        if !enable {
            // What is held stops at once, whether it is saved or not.
            a.controller = None;
            if let Some(data) = a.data.as_mut() {
                data.controller_enabled = false;
            }
        }
        self.job(
            async move { data.set_controller_enabled(enable) },
            cx,
            |v, enabled, _| {
                let a = v.app();
                if let Some(data) = a.data.as_mut() {
                    data.controller_enabled = enabled;
                }
                if !enabled {
                    a.controller = None;
                }
            },
        );
    }

    /// `watchProgressClearCache`: what was found for the cards goes, and the progress is read again.
    fn clear_watching_cache(&mut self, cx: &mut Context<Self>) {
        let a = self.app();
        let (Some(data), false, false) = (a.data.clone(), a.loading, a.native_settings.watching_cleared)
        else {
            return;
        };
        let clearing = async move { data.tracking().clear_watching_cache().await };
        self.job(clearing, cx, |v, (), _| {
            let a = v.app();
            a.native_settings.watching_cleared = true;
            a.home.complete = false;
            // The account's own progress is read with the rest of it.
            if let Some(sync) = &a.sync {
                sync.foreground();
            }
        });
    }
}
