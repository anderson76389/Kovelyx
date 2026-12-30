//! "Custom poster source" on Settings → Layout → Poster Card Style.
use super::controls::{group, say, text_box, words};
use super::pieces::{action, flush_switch, headed};
use super::*;
use crate::services::own_posters::{OwnPosters, Screen};

const SCREENS: [(&str, &str, Screen); 6] = [
    (
        "own-posters-home",
        "settings_custom_poster_screen_home",
        Screen::Home,
    ),
    (
        "own-posters-watching",
        "settings_custom_poster_screen_continue_watching",
        Screen::ContinueWatching,
    ),
    (
        "own-posters-collections",
        "settings_custom_poster_screen_collections",
        Screen::Collections,
    ),
    (
        "own-posters-library",
        "settings_custom_poster_screen_library",
        Screen::Library,
    ),
    (
        "own-posters-search",
        "settings_custom_poster_screen_search",
        Screen::Search,
    ),
    (
        "own-posters-details",
        "settings_custom_poster_screen_details",
        Screen::Details,
    ),
];

/// The page shows the address that is saved.
pub(super) fn opened(a: &mut Desktop) {
    let pattern = a.data.as_ref().map(|data| data.own_posters.pattern().to_owned());
    *a.fields.get_mut(Field::SettingArea) = pattern.clone().unwrap_or_default();
    a.native_settings.own_posters = pattern.unwrap_or_default();
}
/// Another device may have changed it. What is being typed stays otherwise.
pub(super) fn reread(a: &mut Desktop) {
    let saved = a.data.as_ref().map(|data| data.own_posters.pattern());
    if saved.is_some_and(|saved| saved != a.native_settings.own_posters) {
        opened(a);
    }
}

impl Player {
    fn save_own_posters(&mut self, pattern: String, cx: &mut Context<Self>) {
        let a = self.app();
        let Some(data) = a.data.as_mut() else { return };
        let pattern = pattern.trim().to_owned();
        if pattern == data.own_posters.pattern() {
            return cx.notify();
        }
        data.own_posters.set_pattern(&pattern);
        a.native_settings.own_posters.clone_from(&pattern);
        self.save_unread_settings(vec![(OwnPosters::PATTERN, Some(pattern))], cx);
    }
    fn show_own_posters(&mut self, screen: Screen, show: bool, cx: &mut Context<Self>) {
        let Some(data) = self.app().data.as_mut() else {
            return;
        };
        let screens = data.own_posters.show_on(screen, show);
        self.save_unread_settings(vec![(OwnPosters::SCREENS, Some(screens))], cx);
    }
}

pub(super) fn section(own: &OwnPosters, a: &Desktop, cx: &Context<Player>) -> Div {
    let title = say(cx, "settings_custom_poster_title");
    let used = !own.pattern().is_empty();
    let clear = used.then(|| {
        let label = say(cx, "settings_custom_poster_clear");
        action("own-posters-clear", label, a, cx, |v, cx| {
            v.app().fields.get_mut(Field::SettingArea).clear();
            v.save_own_posters(String::new(), cx);
        })
    });
    let colors = shell::colors(a);
    let (accent, ink) = (
        rgb(colors.secondary.to_rgb_u32()),
        rgb(colors.on_secondary.to_rgb_u32()),
    );
    let typed = a.fields.get(Field::SettingArea);
    let hint = typed.is_empty().then(|| {
        words(12., 16.)
            .absolute()
            .top(px(12.))
            .left(px(16.))
            .right(px(16.))
            .text_color(rgb(dialog::MUTED))
            .child(say(cx, "settings_custom_poster_placeholder"))
    });
    let input = text_box("own-posters", title, (56., 160.), a, cx)
        .px(px(15.))
        .py(px(11.))
        .text_size(px(12. * dialog::SCALE))
        .line_height(px(16. * dialog::SCALE));
    let changed = typed.trim() != own.pattern();
    let label = say(cx, "settings_custom_poster_save");
    let save = words(14., 20.)
        .id("own-posters-save")
        .role(Role::Button)
        .aria_label(label)
        .flex_none()
        .px(px(20.))
        .around(10.)
        .rounded_full()
        .bg(accent)
        .text_color(ink)
        .font_weight(FontWeight::SEMIBOLD)
        .child(label);
    let save = if changed {
        save.reach(cx)
            .cursor_pointer()
            .focus_visible(|s| s.border_2().border_color(rgb(dialog::TEXT)))
            .on_click(cx.listener(|v, _, _, cx| {
                let typed = v.app().fields.get(Field::SettingArea).to_owned();
                v.save_own_posters(typed, cx);
            }))
    } else {
        save.opacity(0.38)
    };
    let mut card = group(a)
        .p(px(16.))
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(
            words(14., 20.)
                .text_color(rgb(dialog::MUTED))
                .child(say(cx, "settings_custom_poster_description")),
        )
        .child(div().relative().w_full().child(input).children(hint))
        .child(div().flex().child(save));
    if used {
        let active = format!("✓ {}", say(cx, "settings_custom_poster_active"));
        card = card
            .child(words(11., 16.).text_color(accent).child(active))
            .child(
                words(14., 20.)
                    .down(8.)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(say(cx, "settings_custom_poster_apply_to")),
            )
            .children(SCREENS.map(|(id, title, screen)| {
                flush_switch(
                    id,
                    say(cx, title),
                    own.shown_on(screen),
                    a,
                    cx,
                    move |on, v, cx| v.show_own_posters(screen, on, cx),
                )
            }));
    }
    headed(title, clear).child(card)
}
