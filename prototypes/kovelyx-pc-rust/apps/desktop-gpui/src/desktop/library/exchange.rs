//! Taking all the collections to another profile or app and back, as text (`SettingsView.svelte`).
use super::saved::{icon, icon_button};
use super::*;
use crate::{
    desktop::{Field, dialog, settings::controls::Dialog, text_field},
    locale::tr,
};
use gpui::{ClipboardItem, Stateful, rgba};

fn say(cx: &gpui::App, key: &str) -> &'static str {
    crate::locale::resource(cx, key, "")
}

/// The buttons at the end of the header, over the list of the collections.
pub(in crate::desktop) fn actions(
    page: &Page,
    a: &Desktop,
    cx: &Context<Player>,
) -> Option<[Stateful<Div>; 2]> {
    let button = |id, key, path, run: fn(&mut Player, &mut Context<Player>)| {
        icon_button(id, say(cx, key), icon(path, dialog::MUTED), a, cx, run)
    };
    editor::is_list(page).then(|| {
        [
            button(
                "collections-copy",
                "collections_copy_json",
                "material:contentCopy",
                Player::copy_collections,
            ),
            button(
                "collections-paste",
                "collections_import",
                "material:contentPaste",
                Player::ask_for_collections,
            ),
        ]
    })
}

impl Player {
    fn copy_collections(&mut self, cx: &mut Context<Self>) {
        let Some(data) = self.app().data.clone() else {
            return;
        };
        match data.collections_text() {
            Ok(text) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
            Err(_) => self.ask_setting(
                |_, cx| Dialog {
                    title: say(cx, "collections_copy_json").into(),
                    message: say(cx, "collections_copy_json_error").into(),
                    ..Default::default()
                },
                cx,
            ),
        }
    }

    fn ask_for_collections(&mut self, cx: &mut Context<Self>) {
        self.app().native_settings.clear_error();
        self.ask_with_text(paste_here, Self::paste_collections, cx);
    }

    fn paste_collections(&mut self, cx: &mut Context<Self>) {
        let a = self.app();
        let text = a.fields.get(Field::SettingText).trim().to_owned();
        let Some(data) = a.data.clone().filter(|_| !text.is_empty()) else {
            return;
        };
        match data.replace_collections(&text) {
            Ok(list) => {
                self.drop_setting_dialog(cx);
                self.show_collections(list, cx);
            }
            Err(why) => {
                let why = crate::locale_format::message(cx, &why);
                self.app().native_settings.set_error(why);
                cx.notify();
            }
        }
    }
}

fn paste_here(a: &Desktop, cx: &Context<Player>) -> Dialog {
    let hint = say(cx, "collections_import_json_placeholder");
    let empty = a.fields.get(Field::SettingText).trim().is_empty();
    let field = text_field::input(Field::SettingText, "collections-text", hint, a, cx)
        .max_w_full()
        .h(px(160.))
        .px(px(14.))
        .py(px(12.))
        .rounded(px(14.))
        .border_color(rgba(0xffffff33))
        .bg(rgba(0xffffff0f))
        .text_size(px(15. * dialog::SCALE))
        .line_height(px(21. * dialog::SCALE));
    Dialog {
        title: say(cx, "collections_import_header").into(),
        message: say(cx, "collections_import_paste_description").into(),
        error: a.native_settings.error().to_owned(),
        extra: Some(field.into_any_element()),
        buttons: vec![
            dialog::Button::plain(tr(cx, "action_cancel", "Cancel"), |v, window, cx| {
                v.close_setting_dialog(window, cx);
            }),
            dialog::Button::accent(say(cx, "action_import"), |v, _, cx| v.paste_collections(cx))
                .enabled(!empty),
        ],
        ..Default::default()
    }
}
