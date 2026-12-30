//! Settings → Layout → Home Layout (`HomeLayoutPage.svelte`), over the list of the catalogs that has
//! a page of its own too.
use super::controls::{Row, card, divider, fill, group, line, say, titled, words};
use super::pieces::{chip, chip_row};
use super::*;
use crate::{locale_format::Arg, services::poster::Edit};
use gpui::{rgba, svg};
use nuvio_core::{
    home_catalog::HERO_SOURCE_SELECTION_LIMIT as LIMIT, meta_screen::MetaScreenBackgroundMode as Mode,
};

/// The backgrounds behind a hero, of Home and of a title.
pub(super) const BACKGROUNDS: [(Mode, &str); 3] = [
    (Mode::Normal, "settings_meta_background_mode_normal"),
    (Mode::Cinematic, "settings_meta_background_mode_cinematic"),
    (Mode::DominantColor, "settings_meta_background_mode_dominant"),
];
/// The row of chips for them.
pub(super) fn backgrounds(
    id: &'static str,
    about: &str,
    current: Mode,
    a: &Desktop,
    cx: &Context<Player>,
    run: fn(Mode, &mut Player, &mut Context<Player>),
) -> Div {
    let chips = BACKGROUNDS.into_iter().enumerate().map(|(i, (mode, key))| {
        chip(
            (id, i),
            say(cx, key),
            mode == current,
            true,
            a,
            cx,
            move |v, cx| run(mode, v, cx),
        )
    });
    let foot = BACKGROUNDS.into_iter().find(|(mode, _)| *mode == current);
    let foot = foot.map(|(_, key)| say(cx, &format!("{key}_description")));
    chip_row(
        say(cx, "settings_meta_background_mode"),
        say(cx, about),
        chips,
        foot,
    )
}

pub(super) fn screen(p: Div, a: &Desktop, cx: &Context<Player>) -> Div {
    let Some((settings, shown, hero)) = a.native_settings.home.as_ref() else {
        return p;
    };
    let looks = settings
        .hero_enabled
        .then_some(a.data.as_ref())
        .flatten()
        .map(|data| {
            let current = super::super::home::background_mode(&data.poster.home_background_mode);
            backgrounds(
                "home-background",
                "settings_homescreen_background_mode_description",
                current,
                a,
                cx,
                |mode, v, cx| v.apply_poster_style(Edit::HomeBackground(mode), cx),
            )
        });
    let switch = |id: &'static str, title: &str, about: &str, on: bool, change: fn(bool) -> HomeSetting| {
        Row::switch(id, say(cx, title), say(cx, about), on, move |on, v, cx| {
            v.home_setting(change(on), cx)
        })
    };
    let hero_row = switch(
        "home-hero",
        "settings_homescreen_show_hero",
        "settings_homescreen_show_hero_description",
        settings.hero_enabled,
        HomeSetting::HeroEnabled,
    );
    let rows = [
        switch(
            "home-type",
            "layout_catalog_type",
            "layout_catalog_type_sub",
            settings.show_catalog_type,
            HomeSetting::ShowCatalogType,
        ),
        switch(
            "home-released",
            "layout_hide_unreleased",
            "layout_hide_unreleased_sub",
            settings.hide_unreleased_content,
            HomeSetting::HideUnreleased,
        ),
    ];
    let [kinds, released] = rows;
    let rows = group(a)
        .child(line(hero_row, true, false, a, cx))
        .children(looks.map(|looks| div().child(divider()).child(looks)))
        .child(divider())
        .child(line(kinds, false, false, a, cx))
        .child(divider())
        .child(line(released, false, true, a, cx));
    p.child(titled(say(cx, "settings_homescreen_section_hero")).child(rows))
        .children(sources(settings, shown, hero, a, cx))
        .children(catalogs::counted(a, cx))
        .map(|p| catalogs::listed(p, a, cx))
}

/// `HeroSourcesDropdown`.
fn sources(
    settings: &HomeCatalogSettings,
    shown: &[Catalog],
    chosen: &[String],
    a: &Desktop,
    cx: &Context<Player>,
) -> Option<Div> {
    // Two catalogs of one key cannot be told apart, so neither can be a source.
    let mut counts = std::collections::HashMap::new();
    for catalog in shown {
        *counts.entry(service::catalog_key(catalog)).or_insert(0) += 1;
    }
    let offered: Vec<_> = shown
        .iter()
        .map(|catalog| (service::catalog_key(catalog), catalog))
        .filter(|(key, _)| !key.starts_with("collection_") && counts[key] == 1)
        .collect();
    if !settings.hero_enabled || offered.is_empty() {
        return None;
    }
    let name = |(key, catalog): &(String, &Catalog)| {
        let own = settings.items.iter().find(|item| item.key == *key);
        let own = own
            .map(|item| item.custom_title.trim())
            .filter(|title| !title.is_empty());
        match own {
            Some(own) => own.to_owned(),
            None => super::super::home::catalog_name(catalog, true, cx),
        }
    };
    let count = |n: usize| Arg::Number(i32::try_from(n).unwrap_or(i32::MAX));
    let picked: Vec<_> = offered.iter().filter(|(key, _)| chosen.contains(key)).collect();
    let names: Vec<_> = picked.iter().map(|entry| name(entry)).collect();
    let names = if names.is_empty() {
        say(cx, "settings_homescreen_no_sources_selected").to_owned()
    } else {
        names.join(", ")
    };
    let selected = fill(
        cx,
        "settings_homescreen_selected_count",
        &[count(picked.len()), count(LIMIT)],
    );
    let open = a.native_settings.hero_sources_expanded;
    let toggle = |v: &mut Player, cx: &mut Context<Player>| {
        let open = &mut v.app().native_settings.hero_sources_expanded;
        *open = !*open;
        cx.notify();
    };
    let head = div()
        .id("home-hero-sources")
        .role(Role::Button)
        .aria_label(selected.clone())
        .aria_description(names.clone())
        .aria_expanded(open)
        .w_full()
        .px(px(14.))
        .py(px(12.))
        .flex()
        .items_start()
        .justify_between()
        .gap(px(12.))
        .rounded(px(22.))
        .border_2()
        .border_color(rgba(0))
        .reach(cx)
        .cursor_pointer()
        .focus_visible(|s| s.border_color(rgb(dialog::TEXT)))
        .on_click(cx.listener(move |v, _, _, cx| toggle(v, cx)))
        .on_key_down(cx.listener(move |v, event: &KeyDownEvent, _, cx| {
            if activate_key(event) {
                cx.stop_propagation();
                toggle(v, cx);
            }
        }))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(words(15., 22.).font_weight(FontWeight::MEDIUM).child(selected))
                .child(words(12., 16.).text_color(rgb(dialog::MUTED)).child(names)),
        )
        .child(
            svg()
                .path(if open {
                    "hero-source-up"
                } else {
                    "hero-source-down"
                })
                .flex_none()
                .size(px(24.))
                .text_color(rgb(dialog::MUTED)),
        );
    #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
    let head = head
        .relative()
        .child(pieces::marked("hero-source-expander".into()));
    let full = picked.len() >= LIMIT;
    let row = |entry: &(String, &Catalog)| {
        let (key, catalog) = entry;
        let on = chosen.contains(key);
        let addon = &catalog.manifest.name;
        let about = if full && !on {
            let limit = [Arg::Text(addon), count(LIMIT)];
            fill(cx, "settings_homescreen_limit_reached", &limit)
        } else {
            addon.clone()
        };
        let source = key.clone();
        let change = move |on: bool, v: &mut Player, cx: &mut Context<Player>| {
            v.home_setting(HomeSetting::HeroSource(source.clone(), on), cx)
        };
        Row::switch(format!("hero-source:{key}"), name(entry), about, on, change).enabled(on || !full)
    };
    let body = open.then(|| card(offered.iter().map(row).collect(), a, cx).border_0());
    let list = group(a)
        .child(head)
        .when(open, |s| s.child(divider()))
        .children(body);
    Some(titled(say(cx, "settings_homescreen_section_hero_sources")).child(list))
}
