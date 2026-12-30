//! Settings → Layout → Detail Page (`MetaScreenSettingsPage.svelte`).
use super::controls::{Row, divider, fill, group, line, line_of, say, titled, words};
use super::home_layout::backgrounds;
use super::pieces::{Sample, action, chip, chip_row, chips, handle, headed, landing, lone_switch, samples};
use super::*;
use crate::locale_format::Arg;
use gpui::{AnyElement, relative, rgba};
use nuvio_core::meta_screen::{
    EpisodeRatingsVisibility as Ratings, MAX_SECTIONS_PER_TAB_GROUP, MetaEpisodeCardStyle as Style,
    MetaScreenSectionItem as Item, MetaScreenSectionKey as Key, MetaScreenSettings as Layout,
    MetaScreenSettingsChange as Change,
};
use std::rc::Rc;

pub(super) fn screen(p: Div, a: &Desktop, cx: &Context<Player>) -> Div {
    let Some(data) = a.data.as_ref() else { return p };
    let layout = &data.meta_screen;
    let row = |id: &'static str, title: &str, about: &str, on: bool, change: fn(bool) -> Change| {
        Row::switch(id, say(cx, title), say(cx, about), on, move |on, v, cx| {
            v.change_detail_page(change(on), cx)
        })
    };
    let switch = |id, title: &str, about: &str, on, change| line_of(row(id, title, about, on, change), a, cx);
    let looks = group(a)
        .child(backgrounds(
            "details-background",
            "settings_meta_background_mode_description",
            layout.background_mode,
            a,
            cx,
            |mode, v, cx| v.change_detail_page(Change::BackgroundMode { mode }, cx),
        ))
        .child(divider())
        .child(switch(
            "details-trailer",
            "settings_meta_hero_trailer_playback",
            "settings_meta_hero_trailer_playback_description",
            layout.hero_trailer_playback,
            |enabled| Change::HeroTrailerPlayback { enabled },
        ))
        .child(divider())
        .child(switch(
            "details-tabs",
            "settings_meta_tab_layout",
            "settings_meta_tab_layout_description",
            layout.tab_layout,
            |enabled| Change::TabLayout { enabled },
        ))
        .child(divider())
        .child(switch(
            "details-rating",
            "layout_overall_ratings",
            if layout.show_overall_ratings {
                "layout_overall_ratings_sub_on"
            } else {
                "layout_overall_ratings_sub_off"
            },
            layout.show_overall_ratings,
            |enabled| Change::ShowOverallRatings { enabled },
        ))
        .child(divider())
        .child(ratings(layout, a, cx))
        .child(divider())
        .child(episodes(layout, a, cx))
        .child(divider())
        .child(line_of(shuffle(a, cx), a, cx))
        .child(divider())
        .child(line(
            row(
                "details-episode-spoilers",
                "settings_meta_blur_unwatched_episodes",
                "settings_meta_blur_unwatched_episodes_description",
                layout.blur_unwatched_episodes,
                |enabled| Change::BlurUnwatchedEpisodes { enabled },
            ),
            false,
            true,
            a,
            cx,
        ));
    let reset = action("details-reset", say(cx, "action_reset"), a, cx, |v, cx| {
        v.change_detail_page(Change::Reset, cx)
    });
    let sections = headed(say(cx, "settings_meta_section_sections"), Some(reset));
    p.child(titled(say(cx, "settings_meta_section_appearance")).child(looks))
        .child(sections.child(list(layout, a, cx)))
}

fn ratings(layout: &Layout, a: &Desktop, cx: &Context<Player>) -> Div {
    const SHOWN: [(Ratings, &str); 3] = [
        (Ratings::ShowAll, "layout_ratings_show"),
        (Ratings::HideEpisodes, "layout_ratings_hide"),
        (Ratings::HideUnwatchedEpisodes, "layout_ratings_hide_unwatched"),
    ];
    let current = layout.episode_ratings_visibility;
    let one = |(i, (visibility, key)): (usize, (Ratings, &str))| {
        chip(
            ("episode-rating", i),
            say(cx, key),
            visibility == current,
            true,
            a,
            cx,
            move |v, cx| v.change_detail_page(Change::EpisodeRatingsVisibility { visibility }, cx),
        )
    };
    chip_row(
        say(cx, "layout_episode_ratings"),
        say(cx, "layout_episode_ratings_sub"),
        SHOWN.into_iter().enumerate().map(one),
        None,
    )
}

/// `MetaEpisodeCardStyleSelector`.
fn episodes(layout: &Layout, a: &Desktop, cx: &Context<Player>) -> Div {
    let sample = |id: &'static str, style: Style, name: &str, drawing: AnyElement| Sample {
        id,
        label: say(cx, &format!("settings_meta_episode_style_{name}")),
        about: say(cx, &format!("settings_meta_episode_style_{name}_description")),
        chosen: layout.episode_card_style == style,
        height: 148.,
        over: true,
        drawing,
        run: Rc::new(move |v, cx| v.change_detail_page(Change::EpisodeCardStyle { style }, cx)),
    };
    let both = vec![
        sample("episode-style-0", Style::Horizontal, "horizontal", across(a)),
        sample("episode-style-1", Style::List, "list", down(a)),
    ];
    div()
        .px(px(20.))
        .py(px(18.))
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(
            words(15., 22.)
                .font_weight(FontWeight::SEMIBOLD)
                .child(say(cx, "settings_meta_episode_cards")),
        )
        .child(
            words(14., 20.)
                .text_color(rgb(dialog::MUTED))
                .child(say(cx, "settings_meta_episode_cards_description")),
        )
        .child(samples(both, a, cx))
}
fn faint(a: &Desktop, alpha: u32) -> gpui::Rgba {
    rgba(shell::colors(a).background_card.to_rgb_u32() << 8 | alpha)
}
fn across(a: &Desktop) -> AnyElement {
    let band = div()
        .absolute()
        .left_0()
        .right_0()
        .bottom_0()
        .h(px(26.))
        .rounded_b(px(8.));
    let bar = div().absolute().top(px(6.)).left(px(6.)).w(px(36.)).h(px(1.));
    div()
        .relative()
        .w(px(128.))
        .h(px(80.))
        .rounded(px(8.))
        .overflow_hidden()
        .bg(faint(a, 217))
        .child(band.bg(rgba(0x0000005c)))
        .child(bar.bg(rgba(0xf5f7f842)))
        .into_any_element()
}
fn down(a: &Desktop) -> AnyElement {
    let accent = shell::colors(a).secondary.to_rgb_u32() << 8 | 140;
    let bar = |part: f32, height: f32, ink: u32| {
        div()
            .w(relative(part))
            .h(px(height))
            .rounded(px(3.))
            .bg(rgba(ink))
    };
    div()
        .w(px(132.))
        .h(px(78.))
        .flex()
        .rounded(px(8.))
        .overflow_hidden()
        .bg(faint(a, 199))
        .child(
            div()
                .flex_none()
                .w(px(48.))
                .h_full()
                .rounded_l(px(8.))
                .bg(rgba(0x49454fa6)),
        )
        .child(
            div()
                .flex_1()
                .p(px(6.))
                .flex()
                .flex_col()
                .gap(px(5.))
                .child(bar(0.82, 8., 0xf5f7f833))
                .child(bar(0.52, 6., 0xf5f7f829))
                .child(bar(1., 4., accent)),
        )
        .into_any_element()
}

fn shuffle(a: &Desktop, cx: &Context<Player>) -> Row {
    let on = a.native_settings.shuffles.unwrap_or_default();
    Row::switch(
        "details-shuffle",
        say(cx, "random_episode_title"),
        say(cx, "layout_random_episode_sub"),
        on,
        |on, v, cx| v.offer_shuffle(on, cx),
    )
}

const LIST: &str = "details-sections";
fn name(key: Key, cx: &gpui::App) -> (&'static str, &'static str) {
    let name = format!("settings_meta_{}", key.name().to_lowercase());
    (say(cx, &name), say(cx, &format!("{name}_description")))
}
/// The sections in their order (`MetaSectionReorderableList`).
fn list(layout: &Layout, a: &Desktop, cx: &Context<Player>) -> Stateful<Div> {
    let items: Vec<_> = layout
        .items
        .iter()
        .filter(|item| !item.key.is_desktop_hero_owned())
        .collect();
    let members = |group: i32| items.iter().filter(|item| item.tab_group == Some(group)).count();
    let row = |(i, item): (usize, &&Item)| {
        let key = item.key;
        let (title, about) = name(key, cx);
        let visible = if item.enabled {
            "settings_homescreen_visible"
        } else {
            "settings_homescreen_hidden"
        };
        let tab = item.tab_group.filter(|_| layout.tab_layout);
        let accent = rgb(shell::colors(a).secondary.to_rgb_u32());
        let status = words(12., 16.)
            .flex()
            .items_center()
            .gap(px(8.))
            .text_color(rgb(dialog::MUTED))
            .child(say(cx, visible))
            .when_some(tab, |s, group| {
                let named = fill(cx, "settings_meta_tab_group_format", &[Arg::Number(group)]);
                s.child(
                    div()
                        .size(px(4.))
                        .rounded_full()
                        .bg(rgba(dialog::MUTED << 8 | 102)),
                )
                .child(
                    div()
                        .text_color(accent)
                        .font_weight(FontWeight::MEDIUM)
                        .child(named),
                )
            });
        let texts = div()
            .flex_1()
            .min_w_0()
            .pr(px(12.))
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                words(15., 22.)
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .child(words(14., 20.).text_color(rgb(dialog::MUTED)).child(about))
            .child(status);
        let enabled = !item.enabled;
        let toggle = lone_switch(key.name(), title, item.enabled, a, cx, move |v, cx| {
            v.change_detail_page(Change::Enabled { key, enabled }, cx)
        });
        let near = |step: isize| {
            let at = i.checked_add_signed(step)?;
            items.get(at).map(|item| item.key)
        };
        let (before, after) = (near(-1), near(1));
        let grip = handle(
            LIST,
            key.name(),
            title,
            say(cx, "action_reorder"),
            cx,
            move |earlier, v, cx| {
                if let Some(to) = if earlier { before } else { after } {
                    v.change_detail_page(Change::Move { from: key, to }, cx);
                }
            },
        );
        let row = div()
            .id(ElementId::Name(format!("{LIST}-{}", key.name()).into()))
            .px(px(18.))
            .py(px(16.))
            .child(div().flex().items_center().child(texts).child(toggle).child(grip))
            .when(layout.tab_layout && item.enabled && key.can_be_tabbed(), |s| {
                let choice = |group: Option<i32>| {
                    let label = match group {
                        None => say(cx, "settings_meta_none").to_owned(),
                        Some(group) => fill(cx, "settings_meta_group_label", &[Arg::Number(group)]),
                    };
                    let chosen = item.tab_group == group;
                    let full = group.is_some_and(|group| members(group) >= MAX_SECTIONS_PER_TAB_GROUP);
                    let id = format!("{}-group-{}", key.name(), group.unwrap_or_default());
                    let id = SharedString::from(id);
                    chip(id, label, chosen, chosen || !full, a, cx, move |v, cx| {
                        v.change_detail_page(Change::TabGroup { key, group }, cx)
                    })
                };
                s.child(chips([None, Some(1), Some(2), Some(3)].map(choice)).pt(px(8.)))
            });
        let row = landing(row, LIST, key.name(), a, cx, move |from, v, cx| {
            if let Some(from) = Key::from_name(from) {
                v.change_detail_page(Change::Move { from, to: key }, cx);
            }
        });
        div().when(i > 0, |s| s.child(divider())).child(row)
    };
    group(a)
        .id("details-section-list")
        .max_h(px(820.))
        .overflow_y_scroll()
        .steer(gpui::Axis::Vertical, cx)
        .children(items.iter().enumerate().map(row))
}

impl Player {
    fn change_detail_page(&mut self, change: Change, cx: &mut Context<Self>) {
        let Some(data) = self.app().data.clone() else {
            return;
        };
        self.job(async move { data.edit_meta(change) }, cx, |v, next, _| {
            if let Some(data) = v.app().data.as_mut() {
                data.meta_screen = next
            }
        });
    }
    fn offer_shuffle(&mut self, on: bool, cx: &mut Context<Self>) {
        let Some(data) = self.app().data.clone() else {
            return;
        };
        self.job(async move { data.offer_shuffle(on) }, cx, |v, on, _| {
            v.app().native_settings.shuffles = Some(on);
        });
    }
}
