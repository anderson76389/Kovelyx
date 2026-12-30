//! "Import" on Settings → Advanced: brings in what Nuvio Compose has on this computer. The
//! release has these texts in English only.
use super::controls::{Dialog, say, titled, words};
use super::*;
use crate::services::older_app::{OlderApp, SIGNED_IN};

#[derive(Default)]
pub(super) struct Ui {
    seen: Option<OlderApp>,
    busy: bool,
    error: String,
}

impl Ui {
    /// The page was opened again. What is still being brought in goes on.
    pub(super) fn opened(&mut self) {
        if !self.busy {
            *self = Self::default();
        }
    }
}

impl Player {
    /// Looks at what the older app has, or brings it in. It goes on when the page is left.
    fn older_app(&mut self, import: bool, cx: &mut Context<Self>) {
        let accounts = self.cloud();
        let a = self.app();
        let ui = &mut a.native_settings.older;
        let (Some(data), false) = (a.data.clone(), ui.busy) else {
            return;
        };
        (ui.busy, ui.error) = (true, String::new());
        let profile = data.profile;
        let work = rt().spawn(async move {
            let seen = data.older_app(accounts.as_deref(), import).await?;
            let after = import.then(|| Ok::<_, String>((data.reloaded()?, data.addon_list()?)));
            Ok::<_, String>((seen, after.transpose()?))
        });
        cx.spawn(async move |this, cx| {
            let done = work
                .await
                .unwrap_or_else(|_| Err("The import stopped. Try again.".into()));
            let _ = this.update(cx, |v, cx| {
                let Some(a) = v.desktop.as_mut() else { return };
                let ui = &mut a.native_settings.older;
                ui.busy = false;
                match done {
                    Ok((seen, after)) => {
                        ui.seen = Some(seen);
                        let data = a.data.as_mut().filter(|data| data.profile == profile);
                        if let (Some(data), Some((fresh, addons))) = (data, after) {
                            a.appearance = fresh.appearance;
                            *data = fresh;
                            a.addons = addons;
                            a.home.complete = false;
                        }
                    }
                    Err(why) => ui.error = why,
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

fn confirm(_: &Desktop, cx: &Context<Player>) -> Dialog {
    Dialog {
        title: "Replace with Nuvio Compose data?".into(),
        message: "This replaces this profile's addon list, theme, Home catalogs and player settings with the ones from Nuvio Compose. Library items are added to yours.".into(),
        buttons: vec![
            dialog::Button::plain(say(cx, "action_cancel"), |v, window, cx| {
                v.close_setting_dialog(window, cx);
            }),
            dialog::Button::danger(say(cx, "action_import"), |v, window, cx| {
                v.close_setting_dialog(window, cx);
                v.older_app(true, cx);
            }),
        ],
        ..Default::default()
    }
}

pub(super) fn section(a: &Desktop, cx: &Context<Player>) -> Div {
    let ui = &a.native_settings.older;
    let hint = |text: String| words(14., 20.).text_color(rgb(dialog::MUTED)).child(text);
    let mut card = controls::group(a)
        .px(px(20.))
        .py(px(18.))
        .flex()
        .flex_col()
        .items_start()
        .gap(px(14.))
        .child(hint(
            "Copy addons, theme and library from Nuvio Compose. The source folder is read-only; this app never writes to it.".into(),
        ));
    if !ui.error.is_empty() {
        card = card.child(
            words(13., 18.)
                .text_color(rgb(dialog::DANGER))
                .child(ui.error.clone()),
        );
    }
    let mut ready = None;
    if let Some(seen) = &ui.seen {
        card = match &seen.found {
            None => {
                let place = seen.folder.as_ref().map(|folder| format!(" at {folder}"));
                card.child(hint(format!(
                    "No Nuvio Compose data found{}.",
                    place.unwrap_or_default()
                )))
            }
            Some(found) => card
                .children(seen.signed_in.then(|| hint(SIGNED_IN.into())))
                .child(hint(found.clone())),
        };
        ready = (seen.found.is_some() && !seen.signed_in).then_some(seen.imported);
    }
    let scan = small_button(
        if ui.busy {
            "Scanning…"
        } else {
            "Scan Nuvio Compose"
        },
        !ui.busy,
        a,
        cx,
    );
    let bring = ready.map(|imported| {
        let label = if imported { "Imported" } else { "Import now" };
        round_button(label, !imported && !ui.busy, a, cx)
    });
    let buttons = div()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(scan)
        .children(bring);
    titled("IMPORT").child(card.child(buttons))
}

fn small_button(label: &'static str, enabled: bool, a: &Desktop, cx: &Context<Player>) -> Stateful<Div> {
    let ring = rgb(shell::colors(a).focus_ring.to_rgb_u32());
    let button = words(12., 16.)
        .id("scan-older-app")
        .role(Role::Button)
        .aria_label(label)
        .flex_none()
        .px(px(10.))
        .around(6.)
        .rounded(px(8.))
        .border_1()
        .border_color(gpui::rgba(0xffffff1f))
        .text_color(rgb(dialog::MUTED))
        .child(label);
    if !enabled {
        return button.opacity(0.5);
    }
    button
        .reach(cx)
        .cursor_pointer()
        .hover(|s| s.text_color(rgb(dialog::TEXT)).bg(gpui::rgba(0xffffff14)))
        .focus_visible(move |s| s.border_color(ring))
        .on_click(cx.listener(|v, _, _, cx| v.older_app(false, cx)))
}
/// `.primary`: the accent from edge to edge, as a pill.
fn round_button(label: &'static str, enabled: bool, a: &Desktop, cx: &Context<Player>) -> Stateful<Div> {
    let colors = shell::colors(a);
    let ring = rgb(colors.focus_ring.to_rgb_u32());
    let button = words(14., 20.)
        .id("bring-older-app")
        .role(Role::Button)
        .aria_label(label)
        .flex_none()
        .px(px(18.))
        .around(8.)
        .rounded_full()
        .border_2()
        .border_color(gpui::rgba(0))
        .bg(gpui::linear_gradient(
            90.,
            gpui::linear_color_stop(rgb(colors.secondary.to_rgb_u32()), 0.),
            gpui::linear_color_stop(rgb(colors.secondary_variant.to_rgb_u32()), 1.),
        ))
        .text_color(rgb(colors.on_secondary.to_rgb_u32()))
        .font_weight(FontWeight::BOLD)
        .child(label);
    if !enabled {
        return button.opacity(0.38);
    }
    button
        .reach(cx)
        .cursor_pointer()
        .focus_visible(move |s| s.border_color(ring))
        .on_click(cx.listener(|v, _, _, cx| v.ask_setting(confirm, cx)))
}
