//! Settings → Playback → Player (`PlaybackPlayerPage.svelte`): whether streams open here or in a
//! player installed on this computer, and in which one.
use super::controls::{Dialog, Pick, Row, one_of, say};
use super::playback::{Lists, Sheet};
use super::*;
use crate::services::external_player::{App, ENABLED, FORWARD_SUBTITLES, Preference, SELECTED};

/// What is chosen, as far as it is still installed.
pub(super) fn preference(values: &Values, lists: &Lists) -> Preference {
    Preference::of(values, &lists.players)
}
fn chosen(a: &Desktop) -> Preference {
    let values = playback::read(a);
    values.map_or_else(Preference::default, |values| {
        preference(values, &a.native_settings.lists)
    })
}

pub(super) fn screen(sheet: &Sheet) -> Div {
    let players = &sheet.a.native_settings.lists.players;
    let choice = preference(sheet.values, &sheet.a.native_settings.lists);
    let say = |key| say(sheet.cx, key);
    let which = if choice.on {
        "settings_playback_player_preference_external"
    } else {
        "settings_playback_player_preference_internal"
    };
    let app = match &choice.app {
        Some(app) => app.name.clone(),
        None => say("settings_playback_external_player_custom").into(),
    };
    let mut rows = vec![
        Row::open(
            "player-preference",
            say("settings_playback_player_preference"),
            say(which),
            |v, cx| v.ask_setting(where_streams_open, cx),
        ),
        Row::open(
            "external-player",
            say("settings_playback_external_player_app"),
            app,
            |v, cx| {
                v.app().native_settings.text_error.clear();
                // A player may have been installed since the page was opened.
                playback::load(v, cx);
                v.ask_setting(installed, cx)
            },
        ),
    ];
    if choice.app.is_some_and(|app| app.supports_playback_options) && !players.is_empty() {
        rows.push(sheet.switch(
            FORWARD_SUBTITLES,
            "settings_playback_external_player_forward_subtitles",
            "settings_playback_external_player_forward_subtitles_description",
            false,
        ));
    }
    sheet.section("settings_playback_section_player", rows)
}

fn where_streams_open(a: &Desktop, cx: &Context<Player>) -> Dialog {
    let choice = chosen(a);
    let note = if choice.app.is_some() {
        "settings_playback_external_player_description_desktop"
    } else {
        "settings_playback_external_player_install"
    };
    let here = say(cx, "settings_playback_player_preference_internal");
    let outside = say(cx, "settings_playback_player_preference_external");
    // `setExternalPlayerEnabled`: the player it falls back to becomes the chosen one.
    let id = choice.app.map(|app| app.id);
    Dialog {
        message: say(cx, note).into(),
        ..one_of(
            say(cx, "settings_playback_player_preference"),
            vec![
                Pick::new(here, !choice.on, |v, cx| {
                    v.save_settings(vec![(ENABLED, Some("false".into()))], cx)
                }),
                Pick::new(outside, choice.on, move |v, cx| {
                    if let Some(id) = &id {
                        let writes = vec![(ENABLED, Some("true".into())), (SELECTED, Some(id.clone()))];
                        v.save_settings(writes, cx);
                    }
                }),
            ],
        )
    }
}

fn installed(a: &Desktop, cx: &Context<Player>) -> Dialog {
    let players = &a.native_settings.lists.players;
    let current = chosen(a).app.map(|app| app.id);
    let pick = |app: &App| {
        let id = app.id.clone();
        let about = if app.supports_playback_options {
            ""
        } else {
            say(cx, "settings_playback_external_player_basic")
        };
        Pick::new(&app.name, current.as_ref() == Some(&app.id), move |v, cx| {
            v.save_settings(vec![(SELECTED, Some(id.clone()))], cx)
        })
        .about(about)
    };
    let nothing = players
        .is_empty()
        .then(|| say(cx, "settings_playback_external_player_none_available"));
    Dialog {
        message: nothing.unwrap_or_default().into(),
        error: a.native_settings.text_error.clone(),
        buttons: vec![
            dialog::Button::plain(say(cx, "settings_playback_external_player_custom"), |v, _, cx| {
                v.choose_player_program(cx)
            }),
            dialog::Button::plain(say(cx, "action_done"), |v, window, cx| {
                v.close_setting_dialog(window, cx);
            }),
        ],
        ..one_of(
            say(cx, "settings_playback_external_player_app"),
            players.iter().map(pick).collect(),
        )
    }
}

impl Player {
    fn choose_player_program(&mut self, cx: &mut Context<Self>) {
        let Some(data) = self.app().data.clone() else {
            return;
        };
        self.app().native_settings.text_error.clear();
        let chosen = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            // An application is a folder there.
            directories: cfg!(target_os = "macos"),
            multiple: false,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = chosen.await else { return };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let added = rt()
                .spawn(async move { data.add_external_player(path).await })
                .await;
            let _ = this.update(cx, |v, cx| {
                match added.ok().flatten() {
                    Some(app) => {
                        v.save_settings(vec![(SELECTED, Some(app.id))], cx);
                        v.drop_setting_dialog(cx);
                        playback::load(v, cx);
                    }
                    None => {
                        let error = say(cx, "settings_playback_external_player_invalid");
                        v.app().native_settings.text_error = error.into();
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}
