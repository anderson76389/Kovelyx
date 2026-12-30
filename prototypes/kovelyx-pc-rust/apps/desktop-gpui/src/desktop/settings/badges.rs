//! Settings → Layout → Streams (`StreamsSettingsPage.svelte`): what the cards of the results show, and
//! the badge packs they show it with.
use super::controls::{Dialog, Pick, Row, fill, icon_button, note, plain_card, say, titled, words};
use super::*;
use crate::{
    locale_format::Arg,
    services::{badge_packs as packs, settings as service},
};
use gpui::{AnyElement, Rgba, rgba, svg};
use nuvio_core::badges::{
    STREAM_BADGE_IMPORT_LIMIT as LIMIT, StreamBadgeFilter, StreamBadgeImport, StreamBadgeRules,
};

const KEYS: &[&str] = &[
    service::STREAM_SIZES,
    service::STREAM_LOGOS,
    service::STREAM_PLACEMENT,
    packs::PACKS,
    packs::OLD_PACKS,
    packs::IN_PLAYER,
    packs::PLAYER_PACK,
];

pub(super) fn load(view: &mut Player, cx: &mut Context<Player>) {
    view.load_setting_values(|data| Ok((data.setting_values(KEYS)?, ())), |_, (), _| {}, cx);
}
fn read(a: &Desktop) -> Option<&Values> {
    a.setting_values().filter(|values| values.has(KEYS))
}
fn saved(values: &Values) -> StreamBadgeRules {
    packs::packs(|key| values.raw(key)).normalized()
}
/// The pack the player uses instead of the active one, while it is still there.
fn own_pack<'a>(values: &Values, packs: &'a StreamBadgeRules) -> Option<&'a str> {
    let wanted = values.text(packs::PLAYER_PACK);
    let mut packs = packs.imports.iter();
    let pack = packs.find(|pack| pack.source_url.eq_ignore_ascii_case(&wanted));
    pack.map(|pack| pack.source_url.as_str())
}

const POSITIONS: [(StreamBadgePlacement, &str); 2] = [
    (StreamBadgePlacement::Top, "settings_stream_badge_position_top"),
    (
        StreamBadgePlacement::Bottom,
        "settings_stream_badge_position_bottom",
    ),
];

pub(super) fn screen(p: Div, a: &Desktop, cx: &Context<Player>) -> Div {
    let Some(values) = read(a) else { return p };
    let look = StreamAppearance::of(|key| values.raw(key));
    let packs = saved(values);
    let switch = |key: &'static str, title: &str, on: bool| {
        let name = format!("settings_stream_{title}");
        let (title, about) = (
            say(cx, &format!("{name}_title")),
            say(cx, &format!("{name}_description")),
        );
        Row::switch(key, title, about, on, move |on, v, cx| {
            v.save_settings(vec![(key, Some(on.to_string()))], cx)
        })
    };
    let position = POSITIONS.iter().find(|(place, _)| *place == look.placement);
    let imported = if packs.has_import() {
        let count = |count: usize| Arg::Number(count as i32);
        let counts = [
            count(packs.imports.len()),
            count(LIMIT),
            count(packs.enabled_filter_count()),
        ];
        fill(cx, "settings_fusion_badges_summary", &counts)
    } else {
        say(cx, "settings_fusion_badges_empty").to_owned()
    };
    let in_player = values.flag(packs::IN_PLAYER, false);
    let mut rows = vec![
        switch(service::STREAM_SIZES, "size_badges", look.sizes),
        Row::open(
            service::STREAM_PLACEMENT,
            say(cx, "settings_stream_badge_position_title"),
            position.map_or("", |(_, key)| say(cx, key)),
            |v, cx| v.ask_setting(positions, cx),
        ),
        Row::open(
            packs::PACKS,
            say(cx, "settings_stream_badge_urls_title"),
            imported,
            |v, cx| {
                v.app().native_settings.text_error.clear();
                v.ask_with_text(manager, import, cx);
            },
        ),
        switch(packs::IN_PLAYER, "badges_in_player", in_player).enabled(packs.has_import()),
    ];
    if in_player && packs.has_import() {
        let own = own_pack(values, &packs).unwrap_or_else(|| say(cx, "settings_stream_player_badges_same"));
        rows.push(Row::open(
            packs::PLAYER_PACK,
            say(cx, "settings_stream_player_badges_title"),
            own.to_owned(),
            |v, cx| v.ask_setting(player_packs, cx),
        ));
    }
    let logos = vec![switch(service::STREAM_LOGOS, "addon_logo", look.logos)];
    p.child(titled(say(cx, "settings_stream_badges_section")).child(plain_card(rows, a, cx)))
        .child(titled(say(cx, "settings_stream_display_section")).child(plain_card(logos, a, cx)))
}

fn cancel(cx: &gpui::App) -> dialog::Button {
    dialog::Button::plain(say(cx, "action_cancel"), |v, window, cx| {
        v.close_setting_dialog(window, cx);
    })
}

/// The ring of a choice, filled once it is chosen.
fn radio(chosen: bool, a: &Desktop) -> Div {
    let accent = rgb(shell::colors(a).secondary.to_rgb_u32());
    let edge = if chosen {
        accent
    } else {
        rgb(dialog::TEXT_SECONDARY)
    };
    div()
        .flex_none()
        .size(px(18.))
        .rounded_full()
        .border_2()
        .border_color(edge)
        .flex()
        .items_center()
        .justify_center()
        .when(chosen, |ring| {
            ring.child(div().size(px(9.)).rounded_full().bg(accent))
        })
}

fn positions(a: &Desktop, cx: &Context<Player>) -> Dialog {
    let now = read(a).map(|values| StreamAppearance::of(|key| values.raw(key)).placement);
    let option = |(place, key): (StreamBadgePlacement, &'static str)| {
        let (label, chosen) = (say(cx, key), now == Some(place));
        let option = words(16., 24.)
            .id(key)
            .role(Role::RadioButton)
            .aria_label(label)
            .aria_selected(chosen)
            .w_full()
            .flex()
            .items_center()
            .gap(px(12.))
            .around(6.)
            .rounded(px(8.))
            .border_2()
            .border_color(rgba(0))
            .reach(cx)
            .focus_visible(|s| s.border_color(rgb(dialog::TEXT)))
            .cursor_pointer()
            .on_click(cx.listener(move |v, _, _, cx| {
                v.drop_setting_dialog(cx);
                let place = place.storage_value().to_owned();
                v.save_settings(vec![(service::STREAM_PLACEMENT, Some(place))], cx);
            }))
            .child(radio(chosen, a))
            .child(label);
        #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
        let option = option.relative().child(pieces::marked(label.into()));
        option
    };
    let options = div()
        .flex()
        .flex_col()
        .gap(px(12.))
        .children(POSITIONS.map(option));
    Dialog {
        title: say(cx, "settings_stream_badge_position_dialog_title").into(),
        message: say(cx, "settings_stream_badge_position_dialog_description").into(),
        extra: Some(options.into_any_element()),
        buttons: vec![cancel(cx)],
        ..Default::default()
    }
}

fn player_packs(a: &Desktop, cx: &Context<Player>) -> Dialog {
    let values = read(a);
    let packs = values.map(saved).unwrap_or_default();
    let own = values.and_then(|values| own_pack(values, &packs));
    let pick = |label: String, address: String| {
        let chosen = own.unwrap_or_default() == address;
        Pick::new(label, chosen, move |v, cx| {
            v.save_settings(vec![(packs::PLAYER_PACK, Some(address.clone()))], cx)
        })
    };
    let same = pick(
        say(cx, "settings_stream_player_badges_same").into(),
        String::new(),
    );
    let each = packs.imports.iter().map(|pack| &pack.source_url);
    let each = each.map(|address| pick(address.clone(), address.clone()));
    Dialog {
        title: say(cx, "settings_stream_player_badges_title").into(),
        message: say(cx, "settings_stream_player_badges_description").into(),
        picks: std::iter::once(same).chain(each).collect(),
        buttons: vec![cancel(cx)],
        ..Default::default()
    }
}

/// The packs, with a field for the address of another.
fn manager(a: &Desktop, cx: &Context<Player>) -> Dialog {
    let idle = !a.native_settings.asking;
    let packs = read(a).map(saved).unwrap_or_default();
    let count = |count: usize| Arg::Number(count as i32);
    let mut content = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(address_field(idle, a, cx))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(div().flex_1().min_w_0().child(note(fill(
                    cx,
                    "settings_fusion_badge_urls_imported",
                    &[count(packs.imports.len()), count(LIMIT)],
                ))))
                .child(import_button(idle, a, cx)),
        );
    let error = &a.native_settings.text_error;
    if !error.is_empty() {
        content = content.child(note(error.clone()).text_color(rgb(dialog::DANGER)));
    }
    content = if packs.has_import() {
        let many = packs.imports.len() > 1;
        let packs = packs.imports.iter().enumerate();
        content.child(
            div()
                .id("badge-packs")
                .max_h(px(300.))
                .overflow_y_scroll()
                .steer(gpui::Axis::Vertical, cx)
                .flex()
                .flex_col()
                .gap(px(8.))
                .children(packs.map(|(i, pack)| pack_card(i, pack, many, idle, a, cx))),
        )
    } else {
        content.child(note(say(cx, "settings_fusion_badges_empty")))
    };
    Dialog {
        title: say(cx, "settings_stream_badge_urls_title").into(),
        message: fill(cx, "settings_stream_badge_urls_description", &[count(LIMIT)]),
        extra: Some(content.into_any_element()),
        buttons: vec![cancel(cx).enabled(idle)],
        ..Default::default()
    }
}

fn address_field(idle: bool, a: &Desktop, cx: &Context<Player>) -> Stateful<Div> {
    let active = a.fields.focus == Some(Field::SettingText);
    let label = say(cx, "settings_fusion_badge_url_label");
    super::super::text_field::input(Field::SettingText, "badge-address", label, a, cx)
        .max_w_full()
        .h(px(64.))
        .px(px(13.))
        .py(px(0.))
        .flex()
        .items_center()
        .rounded(px(8.))
        .border_color(if active {
            rgb(shell::colors(a).secondary.to_rgb_u32())
        } else {
            rgba(dialog::TEXT << 8 | 71)
        })
        .bg(dialog::surface(a))
        .text_size(px(14. * dialog::SCALE))
        .line_height(px(20. * dialog::SCALE))
        .aria_label(label)
        .when(!idle, |field| field.opacity(0.5))
}

fn import_button(idle: bool, a: &Desktop, cx: &Context<Player>) -> Div {
    let ready = idle && !a.fields.get(Field::SettingText).trim().is_empty();
    let button = dialog::Button::accent(say(cx, "action_import"), |v, _, cx| import(v, cx))
        .enabled(ready)
        .busy(!idle);
    dialog::buttons("badge-import", vec![button], a, cx)
        .flex()
        .flex_none()
}

fn import(v: &mut Player, cx: &mut Context<Player>) {
    let a = v.app();
    let address = a.fields.get(Field::SettingText).trim().to_owned();
    let Some(data) = a.data.clone().filter(|_| !a.native_settings.asking) else {
        return;
    };
    if address.is_empty() {
        return;
    }
    a.native_settings.asking = true;
    a.native_settings.text_error.clear();
    let profile = data.profile;
    let work = rt().spawn(async move { data.import_badge_pack(&address).await });
    cx.spawn(async move |this, cx| {
        let done = work.await;
        let _ = this.update(cx, |v, cx| {
            let Some(a) = v.desktop.as_mut() else { return };
            a.native_settings.asking = false;
            cx.notify();
            if a.data.as_ref().is_none_or(|data| data.profile != profile) {
                return;
            }
            match done {
                Ok(Ok(())) => {
                    a.fields.get_mut(Field::SettingText).clear();
                    load(v, cx);
                }
                Ok(Err(error)) => {
                    a.native_settings.text_error = crate::locale_format::message(cx, &error);
                }
                Err(_) => {}
            }
        });
    })
    .detach();
    cx.notify();
}

/// Stores the packs after `change`, unless they stay the same.
fn change_packs(
    v: &mut Player,
    cx: &mut Context<Player>,
    change: impl FnOnce(&StreamBadgeRules) -> StreamBadgeRules,
) {
    let Some(packs) = read(v.app()).map(saved) else {
        return;
    };
    let next = change(&packs);
    if next == packs {
        return;
    }
    match packs::stored(&next) {
        Ok(writes) => v.save_settings(writes, cx),
        Err(error) => v.app().native_settings.text_error = error,
    }
}

fn pack_card(
    i: usize,
    pack: &StreamBadgeImport,
    many: bool,
    idle: bool,
    a: &Desktop,
    cx: &Context<Player>,
) -> Div {
    let address = pack.source_url.clone();
    let (chosen, removed, shown) = (address.clone(), address.clone(), address.clone());
    let accent = shell::colors(a).secondary.to_rgb_u32();
    let pick = many.then(|| {
        div()
            .id(("badge-pack", i))
            .role(Role::RadioButton)
            .aria_label(address.clone())
            .aria_selected(pack.is_active)
            .p(px(2.))
            .rounded_full()
            .border_2()
            .border_color(rgba(0))
            .child(radio(pack.is_active, a))
            .when(!idle, |s| s.opacity(0.38))
            .when(idle, |s| {
                s.reach(cx)
                    .cursor_pointer()
                    .focus_visible(|s| s.border_color(rgb(dialog::TEXT)))
                    .on_click(cx.listener(move |v, _, _, cx| {
                        change_packs(v, cx, |packs| packs.set_active_source(&chosen))
                    }))
            })
    });
    let state = say(
        cx,
        if pack.is_active {
            "settings_fusion_badge_url_active"
        } else {
            "settings_fusion_badge_url_inactive"
        },
    );
    let summary = fill(
        cx,
        "settings_fusion_badge_url_status_summary",
        &[
            Arg::Text(state),
            Arg::Number(pack.enabled_filter_count() as i32),
            Arg::Number(pack.groups.len() as i32),
        ],
    );
    let label = say(cx, "settings_fusion_badge_preview_action");
    let preview = words(14., 20.)
        .id(("badge-preview", i))
        .role(Role::Button)
        .aria_label(label)
        .flex_none()
        .flex()
        .items_center()
        .gap(px(4.))
        .px(px(8.))
        .around(6.)
        .rounded(px(8.))
        .border_2()
        .border_color(rgba(0))
        .child(
            svg()
                .path("material:visibility")
                .size(px(18.))
                .text_color(rgb(dialog::TEXT)),
        )
        .child(label)
        .when(!idle, |s| s.opacity(0.38))
        .when(idle, |s| {
            s.reach(cx)
                .cursor_pointer()
                .hover(|s| s.bg(rgba(dialog::TEXT << 8 | 20)))
                .focus_visible(|s| s.border_color(rgb(dialog::TEXT)))
                .on_click(cx.listener(move |v, _, _, cx| {
                    let shown = shown.clone();
                    v.ask_setting(move |a, cx| preview_of(&shown, a, cx), cx)
                }))
        });
    let delete = icon_button(
        format!("badge-delete-{i}").into(),
        say(cx, "action_delete"),
        "material:delete",
        rgb(dialog::TEXT),
        cx,
        move |v, cx| {
            if !v.app().native_settings.asking {
                change_packs(v, cx, |packs| packs.remove_source(&removed))
            }
        },
    )
    .size(px(36.))
    .when(!idle, |s| s.opacity(0.38));
    let line = || div().flex().items_center().gap(px(8.));
    let card = if pack.is_active {
        rgba(accent << 8 | 38)
    } else {
        rgb(shell::colors(a).background_card.to_rgb_u32())
    };
    let url = words(14., 20.).flex_1().min_w_0().line_clamp(2).child(address);
    div()
        .flex_none()
        .flex()
        .flex_col()
        .gap(px(8.))
        .px(px(12.))
        .py(px(10.))
        .rounded(px(12.))
        .bg(card)
        .child(line().children(pick).child(url))
        .child(
            line()
                .child(div().flex_1().min_w_0().child(note(summary)))
                .child(preview)
                .child(delete),
        )
}

/// The name and number of a group, unless it is what is in none, and its badges.
type Group<'a> = (Option<(&'a str, usize)>, Vec<&'a StreamBadgeFilter>);

/// `badgePreviewSections`: the badges with an image, by group, and the rest under a title of its own.
fn groups(pack: &StreamBadgeImport) -> Vec<Group<'_>> {
    let shown = |filter: &&StreamBadgeFilter| !filter.image_url.trim().is_empty();
    let filters: Vec<_> = pack.filters.iter().filter(shown).collect();
    let mut used = Vec::new();
    let mut groups = Vec::new();
    for (i, group) in pack.groups.iter().enumerate() {
        let own = filters.iter().filter(|filter| filter.group_id == group.id);
        let own: Vec<_> = own.copied().collect();
        if !own.is_empty() {
            used.push(group.id.as_str());
            groups.push((Some((group.name.as_str(), i + 1)), own));
        }
    }
    let rest = filters
        .into_iter()
        .filter(|filter| !used.contains(&filter.group_id.as_str()));
    let rest: Vec<_> = rest.collect();
    if !rest.is_empty() {
        groups.push((None, rest));
    }
    groups
}

fn preview_of(address: &str, a: &Desktop, cx: &Context<Player>) -> Dialog {
    let packs = read(a).map(saved).unwrap_or_default();
    let mut packs = packs.imports.iter();
    let pack = packs.find(|pack| pack.source_url.eq_ignore_ascii_case(address));
    let groups = pack.map(groups).unwrap_or_default();
    let count: usize = groups.iter().map(|(_, badges)| badges.len()).sum();
    let count = [Arg::Number(count as i32)];
    let content = div().w_full().flex().flex_col().gap(px(12.)).child(note(fill(
        cx,
        "settings_fusion_badge_preview_count",
        &count,
    )));
    let content = if groups.is_empty() {
        content.child(note(say(cx, "settings_fusion_badge_preview_empty")))
    } else {
        let group = |(name, badges): Group| {
            let title = match name {
                None => say(cx, "settings_fusion_badge_other_group_title").to_owned(),
                Some((name, _)) if !name.trim().is_empty() => name.to_owned(),
                Some((_, number)) => {
                    let number = [Arg::Number(number as i32)];
                    fill(cx, "settings_fusion_badge_group_title", &number)
                }
            };
            let title = words(14., 20.).font_weight(FontWeight::SEMIBOLD).child(title);
            let badges = badges.into_iter().filter_map(|badge| badge_chip(badge, a));
            div()
                .flex_none()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(title)
                .child(div().flex().flex_wrap().gap(px(5.)).children(badges))
        };
        content.child(
            div()
                .id("badge-preview")
                .max_h(px(460.))
                .overflow_y_scroll()
                .steer(gpui::Axis::Vertical, cx)
                .flex()
                .flex_col()
                .gap(px(12.))
                .children(groups.into_iter().map(group)),
        )
    };
    let close = dialog::Button::plain(say(cx, "action_close"), |v, window, cx| {
        v.close_setting_dialog(window, cx);
    });
    Dialog {
        title: say(cx, "settings_fusion_badge_preview_title").into(),
        message: address.to_owned(),
        extra: Some(content.into_any_element()),
        buttons: vec![close],
        ..Default::default()
    }
}

/// `StreamBadgeChipSize.PREVIEW`: 24 dp high, with an image of 18.
fn badge_chip(badge: &StreamBadgeFilter, a: &Desktop) -> Option<AnyElement> {
    use super::super::streams::badge_image;
    let fill: Option<Rgba> =
        streams::badge_color(&badge.tag_color).filter(|_| badge.tag_style.eq_ignore_ascii_case("filled"));
    let image = badge_image(&badge.image_url, 18., 30.0..=104., a)?;
    let chip = div()
        .flex_none()
        .h(px(24.))
        .px(px(3.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.))
        .border_1()
        .border_color(streams::badge_color(&badge.border_color).unwrap_or(rgba(0)))
        .when_some(fill, |chip, fill| chip.bg(fill))
        .child(image);
    Some(chip.into_any_element())
}

#[cfg(test)]
mod tests {
    use super::*;
    use nuvio_core::badges::StreamBadgeGroup;

    #[test]
    fn a_preview_keeps_the_groups_and_adds_the_rest() {
        let badge = |group: &str, image: &str| StreamBadgeFilter {
            group_id: group.into(),
            image_url: image.into(),
            ..Default::default()
        };
        let group = |id: &str, name: &str| StreamBadgeGroup {
            id: id.into(),
            name: name.into(),
            ..Default::default()
        };
        let pack = StreamBadgeImport {
            groups: vec![group("a", "Quality"), group("b", ""), group("c", "Unused")],
            filters: vec![
                badge("b", "https://img.test/1.png"),
                badge("a", "https://img.test/2.png"),
                badge("gone", "https://img.test/3.png"),
                badge("c", " "),
            ],
            ..Default::default()
        };
        let shown: Vec<_> = groups(&pack)
            .into_iter()
            .map(|(name, badges)| (name, badges.len()))
            .collect();
        assert_eq!(shown, [(Some(("Quality", 1)), 1), (Some(("", 2)), 1), (None, 1)]);
    }
}
