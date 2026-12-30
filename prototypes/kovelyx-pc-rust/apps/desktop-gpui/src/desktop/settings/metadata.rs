//! Settings → Integrations → TMDB Enrichment (`TmdbSettingsPage.svelte`) and MDBList Ratings
//! (`MdbListRatingsPage.svelte`): what other services add to a title, and the keys they are asked with.
use super::controls::{Row, divider, group, label, line, outlined, say, section, titled, words};
use super::pieces::{handle, landing, lone_switch, pill};
use super::*;
use gpui::{AnyElement, rgba};
use nuvio_metadata::tmdb::{TmdbSettings, TmdbSettingsPatch, normalize_language};
use nuvio_trackers::mdblist::ratings::{MdbListSettings, move_rating_provider};
use serde_json::json;

pub(super) const TMDB: &str = "TMDB";
pub(super) const RATINGS: &str = "MDBList ratings";

/// What the pages show. The key and the language are written in fields of their own, which start again
/// from what is saved whenever that changes.
#[derive(Default)]
pub(in crate::desktop) struct Ui {
    tmdb: Option<TmdbSettings>,
    ratings: Option<MdbListSettings>,
    /// How often something was changed or read: only the last answer is shown.
    turn: u64,
}

/// A part of what TMDB adds: its texts, whether it is on, and how it is switched.
type Module = (
    &'static str,
    fn(&TmdbSettings) -> bool,
    fn(&mut TmdbSettingsPatch) -> &mut Option<bool>,
);
const MODULES: [Module; 11] = [
    ("trailers", |now| now.use_trailers, |to| &mut to.use_trailers),
    ("artwork", |now| now.use_artwork, |to| &mut to.use_artwork),
    (
        "basic_info",
        |now| now.use_basic_info,
        |to| &mut to.use_basic_info,
    ),
    ("details", |now| now.use_details, |to| &mut to.use_details),
    ("credits", |now| now.use_credits, |to| &mut to.use_credits),
    (
        "production_companies",
        |now| now.use_productions,
        |to| &mut to.use_productions,
    ),
    ("networks", |now| now.use_networks, |to| &mut to.use_networks),
    ("episodes", |now| now.use_episodes, |to| &mut to.use_episodes),
    (
        "season_posters",
        |now| now.use_season_posters,
        |to| &mut to.use_season_posters,
    ),
    (
        "more_like_this",
        |now| now.use_more_like_this,
        |to| &mut to.use_more_like_this,
    ),
    (
        "collections",
        |now| now.use_collections,
        |to| &mut to.use_collections,
    ),
];

/// The services whose ratings MDBList knows, by the names it gives them.
const SERVICES: [(&str, &str); 8] = [
    ("imdb", "source_imdb"),
    ("tmdb", "source_tmdb"),
    ("tomatoes", "source_rotten_tomatoes"),
    ("metacritic", "source_metacritic"),
    ("trakt", "source_trakt"),
    ("letterboxd", "source_letterboxd"),
    ("audience", "source_audience_score"),
    ("mal", "source_mal"),
];

pub(super) fn load(view: &mut Player, page: &'static str, cx: &mut Context<Player>) {
    let a = view.app();
    a.native_settings.metadata = Ui {
        turn: a.native_settings.metadata.turn,
        ..Ui::default()
    };
    a.native_settings.controls.reveal = false;
    a.fields.get_mut(Field::MetadataKey).clear();
    a.fields.get_mut(Field::SettingText).clear();
    read(view, page, cx);
}
pub(super) fn read(view: &mut Player, page: &'static str, cx: &mut Context<Player>) {
    if page == TMDB {
        view.keep_metadata(Data::metadata_preferences, show_tmdb, cx);
    } else {
        view.keep_metadata(|data| Ok(data.rating_settings()), show_ratings, cx);
    }
}

fn show_tmdb(a: &mut Desktop, next: TmdbSettings) {
    let before = a.native_settings.metadata.tmdb.replace(next.clone());
    if before.as_ref().map(|before| &before.api_key) != Some(&next.api_key) {
        rewrite(a, Field::MetadataKey, next.api_key);
    }
    if before.is_none_or(|before| before.language != next.language) {
        rewrite(a, Field::SettingText, next.language);
    }
}
fn show_ratings(a: &mut Desktop, next: MdbListSettings) {
    let before = a.native_settings.metadata.ratings.replace(next.clone());
    if before.is_none_or(|before| before.api_key != next.api_key) {
        rewrite(a, Field::MetadataKey, next.api_key);
    }
}
fn rewrite(a: &mut Desktop, field: Field, text: String) {
    *a.fields.get_mut(field) = text;
    if a.fields.focus == Some(field) {
        a.fields.focus_on(field);
    }
}

impl Player {
    /// Changes or reads the settings behind the changes before it, and shows what is saved then.
    fn keep_metadata<T: Send + 'static>(
        &mut self,
        work: impl FnOnce(&Data) -> Result<T> + Send + 'static,
        show: impl FnOnce(&mut Desktop, T) + 'static,
        cx: &mut Context<Self>,
    ) {
        let a = self.app();
        let Some(data) = a.data.clone() else { return };
        let profile = data.profile;
        a.native_settings.metadata.turn += 1;
        let turn = a.native_settings.metadata.turn;
        let saving = a.after_saving(move || work(&data));
        cx.spawn(async move |this, cx| {
            let Ok(done) = saving.await else { return };
            let _ = this.update(cx, |v, cx| {
                let Some(a) = v.desktop.as_mut() else { return };
                let here = a.data.as_ref().is_some_and(|data| data.profile == profile);
                let page = match &a.page {
                    Page::Setting(open) if open == TMDB => TMDB,
                    Page::Setting(open) if open == RATINGS => RATINGS,
                    _ => return,
                };
                if !here || a.native_settings.metadata.turn != turn {
                    return;
                }
                match done {
                    Ok(now) => show(a, now),
                    Err(why) => {
                        a.notify(why);
                        // What is on screen was not saved.
                        read(v, page, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    fn change_enrichment(&mut self, patch: TmdbSettingsPatch, cx: &mut Context<Self>) {
        self.keep_metadata(move |data| data.change_metadata_preferences(patch), show_tmdb, cx);
    }
    /// The names of what is changed are those of the release's `MdbListSettingsPatch`.
    fn change_ratings(&mut self, patch: serde_json::Value, cx: &mut Context<Self>) {
        self.keep_metadata(move |data| data.change_rating_settings(patch), show_ratings, cx);
    }
    pub(in crate::desktop) fn save_metadata_key(&mut self, cx: &mut Context<Self>) {
        let a = self.app();
        let key = a.fields.get(Field::MetadataKey).trim().to_owned();
        let ratings = matches!(&a.page, Page::Setting(open) if open == RATINGS);
        rewrite(a, Field::MetadataKey, key.clone());
        if ratings {
            self.change_ratings(json!({ "apiKey": key }), cx);
        } else {
            let patch = TmdbSettingsPatch {
                api_key: Some(key),
                ..Default::default()
            };
            self.change_enrichment(patch, cx);
        }
    }
    fn save_metadata_language(&mut self, cx: &mut Context<Self>) {
        let a = self.app();
        let language = normalize_language(a.fields.get(Field::SettingText));
        rewrite(a, Field::SettingText, language.clone());
        let patch = TmdbSettingsPatch {
            language: Some(language),
            ..Default::default()
        };
        self.change_enrichment(patch, cx);
    }
}

/// A title, a text, a field and the button that saves it (`TmdbApiKeyRow`, `MdbListApiKeyRow`).
struct Asked {
    title: &'static str,
    about: &'static str,
    /// Said between the text and the field.
    note: Option<&'static str>,
    field: Field,
    label: &'static str,
    changed: bool,
    save: fn(&mut Player, &mut Context<Player>),
}
fn asked(row: Asked, a: &Desktop, cx: &Context<Player>) -> AnyElement {
    let id = if row.field == Field::MetadataKey {
        "metadata-key"
    } else {
        "metadata-language"
    };
    let accent = rgb(shell::colors(a).secondary.to_rgb_u32());
    let save = pill(
        if row.field == Field::MetadataKey {
            "metadata-key-save"
        } else {
            "metadata-language-save"
        },
        say(cx, "action_save"),
        row.changed,
        a,
        cx,
        row.save,
    );
    div()
        .px(px(20.))
        .py(px(16.))
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(words(15., 22.).font_weight(FontWeight::MEDIUM).child(row.title))
                .child(words(14., 20.).text_color(rgb(dialog::MUTED)).child(row.about)),
        )
        .children(
            row.note
                .map(|note| words(14., 20.).text_color(accent).child(note)),
        )
        .child(outlined(row.field, id, row.label, "", a, cx))
        .child(div().flex().child(save))
        .into_any_element()
}
fn key_changed(a: &Desktop, saved: &str) -> bool {
    a.fields.get(Field::MetadataKey).trim() != saved
}

pub(super) fn tmdb(p: Div, a: &Desktop, cx: &Context<Player>) -> Div {
    let Some(now) = &a.native_settings.metadata.tmdb else {
        return p;
    };
    let on = Row::switch(
        "tmdb-enable",
        say(cx, "settings_tmdb_enable_enrichment"),
        say(cx, "settings_tmdb_enable_enrichment_description"),
        now.enabled,
        |on, v, cx| {
            let patch = TmdbSettingsPatch {
                enabled: Some(on),
                ..Default::default()
            };
            v.change_enrichment(patch, cx)
        },
    );
    let key = Asked {
        title: say(cx, "settings_tmdb_personal_api_key"),
        about: say(cx, "settings_tmdb_api_key_override_description"),
        note: None,
        field: Field::MetadataKey,
        label: say(cx, "settings_tmdb_api_key_label"),
        changed: key_changed(a, &now.api_key),
        save: |v, cx| v.save_metadata_key(cx),
    };
    let language = Asked {
        title: say(cx, "settings_tmdb_preferred_language"),
        about: say(cx, "settings_tmdb_preferred_language_description"),
        note: None,
        field: Field::SettingText,
        label: say(cx, "settings_tmdb_language_code_label"),
        changed: normalize_language(a.fields.get(Field::SettingText)) != now.language,
        save: |v, cx| v.save_metadata_language(cx),
    };
    let module = |(name, is_on, change): Module| {
        let key = format!("settings_tmdb_module_{name}");
        let about = say(cx, &format!("{key}_description"));
        let row = Row::switch(
            format!("tmdb-{name}"),
            say(cx, &key),
            about,
            is_on(now),
            move |on, v, cx| {
                let mut patch = TmdbSettingsPatch::default();
                *change(&mut patch) = Some(on);
                v.change_enrichment(patch, cx)
            },
        );
        row.enabled(now.enabled)
    };
    let first = group(a)
        .child(line(on, true, false, a, cx))
        .child(divider())
        .child(asked(key, a, cx));
    p.child(titled(say(cx, "settings_tmdb_section_title")).child(first))
        .child(
            titled(say(cx, "settings_tmdb_section_localization"))
                .child(group(a).child(asked(language, a, cx))),
        )
        .child(section(
            say(cx, "settings_tmdb_section_modules"),
            MODULES.map(module).into(),
            a,
            cx,
        ))
}

pub(super) fn ratings(p: Div, a: &Desktop, cx: &Context<Player>) -> Div {
    let Some(now) = &a.native_settings.metadata.ratings else {
        return p;
    };
    let mut rows = vec![
        Row::switch(
            "mdblist-enable",
            say(cx, "settings_mdb_enable_ratings"),
            say(cx, "settings_mdb_enable_ratings_description"),
            now.enabled,
            |on, v, cx| v.change_ratings(json!({ "enabled": on }), cx),
        ),
        Row::switch(
            "mdblist-hero",
            say(cx, "settings_mdb_show_on_hero"),
            say(cx, "settings_mdb_show_on_hero_description"),
            now.show_on_hero,
            |on, v, cx| v.change_ratings(json!({ "showOnHero": on }), cx),
        )
        .enabled(now.enabled),
    ];
    if !now.has_credentials() {
        let text = say(cx, "settings_mdb_ratings_credentials_required");
        rows.push(Row::note("mdblist-credentials", text));
    }
    let by_account = now.account_scope.is_some() && !now.has_api_key();
    let key = Asked {
        title: say(cx, "settings_mdb_api_key_title"),
        about: say(cx, "settings_mdb_ratings_key_override_description"),
        note: by_account.then(|| say(cx, "settings_mdb_ratings_connected_account")),
        field: Field::MetadataKey,
        label: say(cx, "settings_mdb_api_key_label"),
        changed: key_changed(a, &now.api_key),
        save: |v, cx| v.save_metadata_key(cx),
    };
    let head = div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(label(say(cx, "settings_mdb_section_rating_providers")))
        .child(controls::note(say(cx, "settings_mdb_rating_order_description")).px(px(24.)));
    p.child(section(say(cx, "settings_mdb_section_title"), rows, a, cx))
        .child(titled(say(cx, "settings_mdb_section_api_key")).child(group(a).child(asked(key, a, cx))))
        .child(
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(12.))
                .child(head)
                .child(services(now, a, cx)),
        )
}

/// The services in the order their ratings are shown in.
fn services(now: &MdbListSettings, a: &Desktop, cx: &Context<Player>) -> Div {
    const LIST: &str = "mdblist-order";
    let on = now.enabled;
    let known = |id: &String| SERVICES.iter().find(|(name, _)| name == id).copied();
    let order: Vec<_> = now.rating_order.iter().filter_map(known).collect();
    let row = |i: usize| {
        let (id, key) = order[i];
        let (title, shown) = (say(cx, key), now.is_provider_enabled(id));
        let name = words(15., 22.)
            .flex_1()
            .min_w_0()
            .pr(px(12.))
            .truncate()
            .font_weight(FontWeight::MEDIUM)
            .when(!on, |s| s.opacity(0.52))
            .child(title);
        let row = div()
            .id(ElementId::Name(format!("{LIST}-{id}").into()))
            .min_h(px(68.))
            .px(px(20.))
            .flex()
            .items_center()
            .gap(px(8.))
            .child(name);
        let row = if on {
            let near = |step: isize| {
                let at = i.checked_add_signed(step)?;
                order.get(at).map(|(id, _)| *id)
            };
            let (before, after) = (near(-1), near(1));
            let switch = lone_switch(format!("mdblist-show-{id}"), title, shown, a, cx, move |v, cx| {
                v.change_ratings(json!({ "provider": [id, !shown] }), cx)
            });
            let label = say(cx, "settings_mdb_rating_reorder");
            let grip = handle(LIST, id, title, label, cx, move |earlier, v, cx| {
                if let Some(to) = if earlier { before } else { after } {
                    move_service(id, to, v, cx);
                }
            });
            let row = row
                .hover(|s| s.bg(rgba(0xf5f7f814)))
                .cursor_pointer()
                .on_click(
                    cx.listener(move |v, _, _, cx| v.change_ratings(json!({ "provider": [id, !shown] }), cx)),
                )
                .child(switch)
                .child(grip);
            landing(row, LIST, id, a, cx, move |from, v, cx| {
                move_service(from, id, v, cx)
            })
        } else {
            let grip = gpui::svg()
                .path("material:dragHandle")
                .size(px(24.))
                .text_color(rgb(dialog::MUTED));
            let id = SharedString::from(format!("mdblist-show-{id}"));
            row.child(controls::switch(&id, shown, false, controls::BORDER, a, cx))
                .child(
                    div()
                        .size(px(48.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .opacity(0.52)
                        .child(grip),
                )
        };
        div().when(i > 0, |s| s.child(divider())).child(row)
    };
    group(a).children((0..order.len()).map(row))
}
/// `moveSettingsListRow`: the service takes the place of the one it is let go on. It is shown there
/// before it is saved.
fn move_service(from: &str, to: &str, v: &mut Player, cx: &mut Context<Player>) {
    let Some(now) = v.app().native_settings.metadata.ratings.as_mut() else {
        return;
    };
    if let Some(order) = move_rating_provider(&now.rating_order, from, to) {
        now.rating_order = order;
        v.change_ratings(json!({ "moveRatingProvider": [from, to] }), cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_module_switches_what_it_shows() {
        let before = TmdbSettings::default();
        for (name, is_on, change) in MODULES {
            assert!(is_on(&before), "{name}");
            let mut patch = TmdbSettingsPatch::default();
            *change(&mut patch) = Some(false);
            let writes = patch.writes(&before).writes;
            assert_eq!(writes.len(), 1, "{name}");
            let after = TmdbSettings::load(|key| {
                let write = writes.iter().find(|(written, _)| *written == key);
                write.map(|(_, value)| value.clone())
            });
            let left = MODULES.iter().filter(|(_, is_on, _)| is_on(&after)).count();
            assert!(!is_on(&after) && left == MODULES.len() - 1, "{name}");
        }
    }

    #[test]
    fn every_service_has_a_name() {
        let mut names: Vec<_> = SERVICES.iter().map(|(name, _)| *name).collect();
        let mut order = MdbListSettings::default().rating_order;
        names.sort_unstable();
        order.sort_unstable();
        assert_eq!(names, order);
    }
}
