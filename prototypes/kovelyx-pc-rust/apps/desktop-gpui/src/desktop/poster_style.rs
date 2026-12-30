//! Settings → Layout → Poster Card Style and → Hover Preview (`PosterCardStylePage.svelte`,
//! `HoverPreviewSettingsPage.svelte`).
use super::controls::{Dialog, Row, Slider, Track, bar, fill, group, say, section, slides, words};
use super::pieces::{action, chips, filter_chip, flush_switch, headed};
use super::*;
use crate::{
    locale_format::Arg,
    services::poster::{CardDepth, Edit},
};
use gpui::{
    AnyElement, Bounds, MouseButton, Pixels, canvas, linear_color_stop, linear_gradient, relative, rgba,
};
use nuvio_core::poster::AnimatedArtworkMode;
use std::{cell::Cell, rc::Rc};

/// The numbers of the card depth while they are tuned.
#[derive(Default)]
pub(super) struct Ui {
    pad: Rc<Cell<Option<Bounds<Pixels>>>>,
    held: bool,
}

impl Player {
    pub(in crate::desktop) fn apply_poster_style(&mut self, edit: Edit, cx: &mut Context<Self>) {
        let Some(d) = self.app().data.clone() else { return };
        self.job(async move { d.edit_poster(edit) }, cx, |v, style, cx| {
            let a = v.app();
            if !style.hover_preview_enabled {
                a.preview.clear()
            }
            // The banner of Home follows its switch without being read again.
            let trailers = style.home_hero_trailer_enabled;
            a.home.trailers = trailers;
            if let Some(d) = &mut a.data {
                d.poster = style;
            }
            if !trailers {
                v.end_home_preview(cx);
            }
        })
    }
    /// The cards change at once, and what is stored follows.
    fn change_card_depth(&mut self, change: impl FnOnce(&mut CardDepth), cx: &mut Context<Self>) {
        let a = self.app();
        let Some(data) = a.data.as_mut() else { return };
        let mut depth = data.card_depth;
        change(&mut depth);
        if depth == data.card_depth {
            return;
        }
        data.card_depth = depth;
        self.store_card_depth(cx);
    }
    fn store_card_depth(&mut self, cx: &mut Context<Self>) {
        if let Some(data) = self.app().data.as_ref() {
            let write = (CardDepth::KEY, Some(data.card_depth.encode()));
            self.save_unread_settings(vec![write], cx);
        }
    }
    /// The pointer over the pad: the edge goes across it and the sheen up.
    fn point_card_depth(&mut self, at: gpui::Point<Pixels>, cx: &mut Context<Self>) {
        let a = self.app();
        let (Some(bounds), Some(data)) = (a.native_settings.cards.pad.get(), a.data.as_mut()) else {
            return;
        };
        let x = f32::from(at.x - bounds.left()) / f32::from(bounds.size.width).max(1.);
        let y = f32::from(at.y - bounds.top()) / f32::from(bounds.size.height).max(1.);
        data.card_depth.edge_strength = (x.clamp(0., 1.) * EDGE_MOST).round() as i64;
        data.card_depth.sheen_strength = ((1. - y.clamp(0., 1.)) * SHEEN_MOST).round() as i64;
        cx.notify();
    }
}
const EDGE_MOST: f32 = 70.;
const SHEEN_MOST: f32 = 25.;

pub(super) fn hover(p: Div, a: &Desktop, cx: &Context<Player>) -> Div {
    let Some(d) = a.data.as_ref() else { return p };
    let style = &d.poster;
    let on = style.hover_preview_enabled;
    let title = say(cx, "settings_hover_preview_section_behavior");
    let delay = |value: f32, _: &gpui::App| format!("{} s", value / 1000.);
    let delay = Slider::new(
        style.hover_preview_open_delay_millis as f32,
        500.0..=5000.,
        500.,
        delay,
        |value, v, cx| v.apply_poster_style(Edit::Delay(value as i32), cx),
    )
    .looks(controls::Look::Material);
    let behavior = vec![
        Row::switch(
            "preview-enabled",
            say(cx, "settings_hover_preview_enabled"),
            say(cx, "settings_hover_preview_enabled_description"),
            on,
            |on, v, cx| v.apply_poster_style(Edit::Hover(on), cx),
        ),
        Row::slider(
            "preview-delay",
            say(cx, "settings_hover_preview_delay"),
            say(cx, "settings_hover_preview_delay_description"),
            delay,
        )
        .enabled(on),
    ];
    let plays = on && style.hover_preview_trailer_enabled;
    let start = Slider::new(
        style.hover_preview_trailer_start_seconds as f32,
        0.0..=5.,
        1.,
        |value, _| format!("{} s", value.round()),
        |value, v, cx| v.apply_poster_style(Edit::TrailerStart(value.round() as i32), cx),
    )
    .looks(controls::Look::Material);
    let trailer = vec![
        Row::switch(
            "preview-trailer",
            say(cx, "settings_hover_preview_trailer_enabled"),
            say(cx, "settings_hover_preview_trailer_enabled_description"),
            style.hover_preview_trailer_enabled,
            |on, v, cx| v.apply_poster_style(Edit::Trailer(on), cx),
        )
        .enabled(on),
        Row::switch(
            "preview-trailer-sound",
            say(cx, "settings_hover_preview_trailer_sound_enabled"),
            say(cx, "settings_hover_preview_trailer_sound_enabled_description"),
            style.hover_preview_trailer_sound_enabled,
            |on, v, cx| v.apply_poster_style(Edit::TrailerSound(on), cx),
        )
        .enabled(plays),
        Row::slider(
            "preview-trailer-start",
            say(cx, "settings_hover_preview_trailer_start_time"),
            say(cx, "settings_hover_preview_trailer_start_time_description"),
            start,
        )
        .enabled(plays),
        Row::switch(
            "home-hero-trailer",
            say(cx, "settings_home_hero_trailer_enabled"),
            say(cx, "settings_home_hero_trailer_enabled_description"),
            style.home_hero_trailer_enabled,
            |on, v, cx| v.apply_poster_style(Edit::HeroLink(on), cx),
        ),
    ];
    p.child(section(title, behavior, a, cx)).child(section(
        say(cx, "settings_hover_preview_section_trailer"),
        trailer,
        a,
        cx,
    ))
}

type Options = &'static [(i32, &'static str)];
const WIDTHS: Options = &[
    (104, "settings_poster_width_compact"),
    (112, "settings_poster_width_dense"),
    (120, "settings_poster_width_standard"),
    (126, "settings_poster_width_balanced"),
    (134, "settings_poster_width_comfort"),
    (140, "settings_poster_width_large"),
];
const RADII: Options = &[
    (0, "settings_poster_radius_sharp"),
    (4, "settings_poster_radius_subtle"),
    (8, "settings_poster_radius_classic"),
    (12, "settings_poster_radius_rounded"),
    (16, "settings_poster_radius_pill"),
];
const MOVING: Options = &[
    (
        AnimatedArtworkMode::Always as i32,
        "settings_poster_animated_artwork_always",
    ),
    (
        AnimatedArtworkMode::OnHover as i32,
        "settings_poster_animated_artwork_on_hover",
    ),
    (
        AnimatedArtworkMode::Off as i32,
        "settings_poster_animated_artwork_off",
    ),
];
const EDGES: Options = &[
    (28, "settings_card_depth_edge_subtle"),
    (42, "settings_card_depth_edge_balanced"),
    (56, "settings_card_depth_edge_bold"),
];
const SHEENS: Options = &[
    (0, "settings_card_depth_sheen_off"),
    (10, "settings_card_depth_sheen_soft"),
    (16, "settings_card_depth_sheen_bright"),
];
const COVERAGES: Options = &[
    (0, "settings_card_depth_coverage_top"),
    (50, "settings_card_depth_coverage_half"),
    (100, "settings_card_depth_coverage_full"),
];

/// A title with the name of what is chosen, over the choices.
fn choices(
    id: &'static str,
    title: &str,
    current: i32,
    options: Options,
    a: &Desktop,
    cx: &Context<Player>,
    run: fn(i32, &mut Player, &mut Context<Player>),
) -> Div {
    let named = options.iter().find(|(value, _)| *value == current);
    let named = named.map_or("settings_poster_custom", |(_, key)| *key);
    let title = fill(
        cx,
        "settings_poster_option_with_value",
        &[Arg::Text(say(cx, title)), Arg::Text(say(cx, named))],
    );
    let chip = |&(value, key): &(i32, &'static str)| {
        filter_chip(
            (id, value as usize),
            say(cx, key),
            value == current,
            a,
            cx,
            move |v, cx| run(value, v, cx),
        )
    };
    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(words(15., 22.).font_weight(FontWeight::SEMIBOLD).child(title))
        .child(chips(options.iter().map(chip)))
}
/// A card whose parts have no lines between them.
fn sheet(a: &Desktop) -> Div {
    group(a).px(px(20.)).py(px(18.)).flex().flex_col().gap(px(14.))
}
fn hint(text: &'static str) -> Div {
    words(14., 20.).text_color(rgb(dialog::MUTED)).child(text)
}

pub(super) fn screen(p: Div, a: &Desktop, cx: &Context<Player>) -> Div {
    let Some(d) = a.data.as_ref() else { return p };
    let style = &d.poster;
    let (width, height, radius) = (style.width_dp, style.width_dp * 3 / 2, style.corner_radius_dp);
    let figure = |key: &str, value: i32| fill(cx, key, &[Arg::Number(value)]);
    let line = rgb(0x49454f);
    let preview = div()
        .flex()
        .items_start()
        .gap(px(14.))
        .child(
            div().flex_none().w(px(140.)).h(px(210.)).child(
                div()
                    .w(px(width as f32))
                    .h(px(height as f32))
                    .rounded(px(radius as f32))
                    .border_1()
                    .border_color(line)
                    .bg(rgba(shell::colors(a).background_card.to_rgb_u32() << 8 | 115)),
            ),
        )
        .child(
            words(14., 20.)
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(figure("settings_poster_preview_width", width))
                .child(figure("settings_poster_preview_corner_radius", radius))
                .child(
                    words(12., 16.)
                        .text_color(rgb(dialog::MUTED))
                        .child(figure("settings_poster_preview_height", height)),
                ),
        );
    let reset = action("poster-reset", say(cx, "action_reset"), a, cx, |v, cx| {
        v.apply_poster_style(Edit::Reset, cx)
    });
    let switch = |id: &'static str, title: &str, on: bool, change: fn(bool) -> Edit| {
        flush_switch(id, say(cx, title), on, a, cx, move |on, v, cx| {
            v.apply_poster_style(change(on), cx)
        })
    };
    let cards = sheet(a)
        .child(hint(say(cx, "settings_poster_description")))
        .child(
            words(15., 22.)
                .font_weight(FontWeight::SEMIBOLD)
                .child(say(cx, "settings_poster_live_preview")),
        )
        .child(preview)
        .child(div().h(px(1.)).bg(rgba(0x49454f80)))
        .child(choices(
            "poster-width",
            "settings_poster_card_width",
            width,
            WIDTHS,
            a,
            cx,
            |value, v, cx| v.apply_poster_style(Edit::Width(value), cx),
        ))
        .child(choices(
            "poster-radius",
            "settings_poster_card_radius",
            radius,
            RADII,
            a,
            cx,
            |value, v, cx| v.apply_poster_style(Edit::Radius(value), cx),
        ))
        .child(switch(
            "poster-landscape",
            "settings_poster_landscape_mode",
            style.catalog_landscape_mode_enabled,
            Edit::Landscape,
        ))
        .child(switch(
            "poster-labels",
            "settings_poster_hide_labels",
            style.hide_labels_enabled,
            |hidden| Edit::Labels(!hidden),
        ))
        .child(switch(
            "poster-landscape-logo",
            "settings_poster_always_show_landscape_clearlogo",
            style.always_show_landscape_clearlogo,
            Edit::LandscapeLogo,
        ))
        .child(switch(
            "poster-library-badge",
            "settings_poster_show_library_badge",
            style.show_library_badge,
            Edit::LibraryBadge,
        ))
        .child(choices(
            "poster-moving",
            "settings_poster_animated_artwork",
            style.animated_artwork_mode as i32,
            MOVING,
            a,
            cx,
            |value, v, cx| {
                use AnimatedArtworkMode::{Always, Off, OnHover};
                let chosen = [Always, OnHover, Off]
                    .into_iter()
                    .find(|mode| *mode as i32 == value);
                v.apply_poster_style(Edit::Moving(chosen.unwrap_or_default()), cx)
            },
        ));
    p.child(headed(say(cx, "settings_poster_card_style"), Some(reset)).child(cards))
        .child(own_posters::section(&d.own_posters, a, cx))
        .child(depth(&d.card_depth, a, cx))
}

type Surface = (&'static str, &'static str, fn(&mut CardDepth) -> &mut bool);
const SURFACES: [Surface; 5] = [
    ("depth-posters", "settings_card_depth_surface_posters", |d| {
        &mut d.posters_enabled
    }),
    (
        "depth-continue-watching",
        "settings_card_depth_surface_continue_watching",
        |d| &mut d.continue_watching_enabled,
    ),
    ("depth-episodes", "settings_card_depth_surface_episodes", |d| {
        &mut d.episode_cards_enabled
    }),
    ("depth-cast", "settings_card_depth_surface_cast", |d| {
        &mut d.cast_enabled
    }),
    ("depth-trailers", "settings_card_depth_surface_trailers", |d| {
        &mut d.trailers_enabled
    }),
];

/// `CardDepthStyleControls`.
fn depth(depth: &CardDepth, a: &Desktop, cx: &Context<Player>) -> Div {
    let reset = action("depth-reset", say(cx, "action_reset"), a, cx, |v, cx| {
        v.change_card_depth(|depth| *depth = CardDepth::default(), cx)
    });
    let mut card = sheet(a)
        .p(px(16.))
        .child(hint(say(cx, "settings_card_depth_description")))
        .child(flush_switch(
            "depth-enabled",
            say(cx, "settings_card_depth_enabled"),
            depth.enabled,
            a,
            cx,
            |on, v, cx| v.change_card_depth(|depth| depth.enabled = on, cx),
        ));
    if depth.enabled {
        let tune = say(cx, "settings_card_depth_fine_tune");
        let tune = words(14., 20.)
            .id("depth-fine-tune")
            .role(Role::Button)
            .aria_label(tune)
            .w_full()
            .around(10.)
            .flex()
            .items_center()
            .justify_between()
            .rounded(px(10.))
            .font_weight(FontWeight::MEDIUM)
            .reach(cx)
            .cursor_pointer()
            .focus_visible(|s| s.bg(rgba(0xffffff14)))
            .on_click(cx.listener(|v, _, _, cx| v.ask_setting(fine_tune, cx)))
            .child(tune)
            .child(
                gpui::svg()
                    .path("material:tune")
                    .size(px(24.))
                    .text_color(rgb(shell::colors(a).secondary.to_rgb_u32())),
            );
        let number = |value: i64| i32::try_from(value).unwrap_or_default();
        card = card
            .child(choices(
                "depth-edge",
                "settings_card_depth_edge",
                number(depth.edge_strength),
                EDGES,
                a,
                cx,
                |value, v, cx| v.change_card_depth(|depth| depth.edge_strength = value.into(), cx),
            ))
            .child(choices(
                "depth-sheen",
                "settings_card_depth_sheen",
                number(depth.sheen_strength),
                SHEENS,
                a,
                cx,
                |value, v, cx| v.change_card_depth(|depth| depth.sheen_strength = value.into(), cx),
            ))
            .child(choices(
                "depth-coverage",
                "settings_card_depth_edge_coverage",
                number(depth.edge_coverage),
                COVERAGES,
                a,
                cx,
                |value, v, cx| v.change_card_depth(|depth| depth.edge_coverage = value.into(), cx),
            ))
            .child(tune)
            .child(
                words(14., 20.)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(say(cx, "settings_card_depth_apply_to")),
            )
            .children(SURFACES.map(|(id, title, part)| {
                let on = *part(&mut depth.clone());
                flush_switch(id, say(cx, title), on, a, cx, move |on, v, cx| {
                    v.change_card_depth(|depth| *part(depth) = on, cx)
                })
            }));
    }
    headed(say(cx, "settings_card_depth_title"), Some(reset)).child(card)
}

fn fine_tune(a: &Desktop, cx: &Context<Player>) -> Dialog {
    let depth = a.data.as_ref().map(|data| data.card_depth).unwrap_or_default();
    let title = say(cx, "settings_card_depth_fine_tune_title");
    let strong = || words(14., 20.).font_weight(FontWeight::SEMIBOLD);
    let reading = |key: &str, value: i64| format!("{}: {value}.0%", say(cx, key));
    let reset = action("depth-tune-reset", say(cx, "action_reset"), a, cx, |v, cx| {
        let start = CardDepth::default();
        v.change_card_depth(
            |depth| {
                depth.edge_strength = start.edge_strength;
                depth.sheen_strength = start.sheen_strength;
                depth.edge_coverage = start.edge_coverage;
            },
            cx,
        )
    });
    let sample = div()
        .relative()
        .w_full()
        .h(px(300.))
        .rounded(px(14.))
        .bg(linear_gradient(
            135.,
            linear_color_stop(rgb(0x33415c), 0.),
            linear_color_stop(rgb(0x141a28), 1.),
        ))
        .child(super::super::poster_card::depth_over(&depth, 14.))
        .child(
            div()
                .absolute()
                .left(px(14.))
                .bottom(px(14.))
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(
                    words(11., 16.)
                        .text_color(rgba(0xffffffc7))
                        .child(say(cx, "settings_card_depth_preview_meta")),
                )
                .child(
                    words(16., 22.)
                        .font_weight(FontWeight::EXTRA_BOLD)
                        .child(say(cx, "settings_card_depth_preview_title")),
                ),
        );
    let coverage = Slider {
        live: true,
        ..Slider::new(
            depth.edge_coverage as f32,
            0.0..=100.,
            1.,
            |value, _| format!("{value}.0%"),
            |value, v, cx| v.change_card_depth(|depth| depth.edge_coverage = value as i64, cx),
        )
    };
    let id = SharedString::from("depth-tune-coverage");
    let frame = div()
        .id("depth-tune-coverage")
        .aria_label(say(cx, "settings_card_depth_edge_coverage"))
        .rounded(px(6.))
        .focus_visible(|s| s.bg(rgba(0xffffff14)))
        .child(bar(id.clone(), &coverage, Track::Accent, true, a, cx));
    let content = div()
        .w_full()
        .px(px(20.))
        .pb(px(32.))
        .flex()
        .flex_col()
        .gap(px(16.))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(words(22., 28.).font_weight(FontWeight::SEMIBOLD).child(title))
                .child(reset),
        )
        .child(
            words(14., 20.)
                .text_color(rgb(dialog::TEXT_SECONDARY))
                .child(say(cx, "settings_card_depth_fine_tune_hint")),
        )
        .child(sample)
        .child(
            div()
                .flex()
                .justify_between()
                .child(strong().child(reading("settings_card_depth_edge_value", depth.edge_strength)))
                .child(strong().child(reading("settings_card_depth_sheen_value", depth.sheen_strength))),
        )
        .child(pad(&depth, a, cx))
        .child(strong().child(reading("settings_card_depth_coverage_value", depth.edge_coverage)))
        .child(slides(frame, &id, &coverage, a, cx));
    Dialog {
        title: title.into(),
        sheet: true,
        extra: Some(content.into_any_element()),
        ..Default::default()
    }
}

/// The edge across and the sheen up, moved together.
fn pad(depth: &CardDepth, a: &Desktop, cx: &Context<Player>) -> AnyElement {
    let ui = &a.native_settings.cards;
    let (measured, dragging) = (ui.pad.clone(), ui.held);
    let (moved, dropped) = (cx.weak_entity(), cx.weak_entity());
    let probe = canvas(
        move |bounds, _, _| measured.set(Some(bounds)),
        move |_, (), window, _| {
            if !dragging {
                return;
            }
            window.on_mouse_event(move |event: &gpui::MouseMoveEvent, phase, _, cx| {
                if phase.capture() && event.pressed_button == Some(MouseButton::Left) {
                    let _ = moved.update(cx, |v, cx| v.point_card_depth(event.position, cx));
                }
            });
            window.on_mouse_event(move |event: &gpui::MouseUpEvent, phase, _, cx| {
                if phase.capture() && event.button == MouseButton::Left {
                    let _ = dropped.update(cx, |v, cx| {
                        v.app().native_settings.cards.held = false;
                        v.store_card_depth(cx);
                    });
                }
            });
        },
    );
    let line = |i: i32, across: bool| {
        let at = relative(i as f32 / 4.);
        let line = div().absolute().bg(rgba(0xffffff1f));
        if across {
            line.left_0().right_0().h(px(1.)).top(at)
        } else {
            line.top_0().bottom_0().w(px(1.)).left(at)
        }
    };
    let axis = |key: &str| {
        words(11., 16.)
            .absolute()
            .text_color(rgb(dialog::MUTED))
            .child(say(cx, key))
    };
    let accent = shell::colors(a).secondary.to_rgb_u32();
    let x = (depth.edge_strength as f32 / EDGE_MOST).clamp(0., 1.);
    let y = 1. - (depth.sheen_strength as f32 / SHEEN_MOST).clamp(0., 1.);
    let thumb = div()
        .absolute()
        .left(relative(x))
        .top(relative(y))
        .ml(px(-17.))
        .mt(px(-17.))
        .size(px(34.))
        .p(px(8.))
        .rounded_full()
        .bg(rgba(accent << 8 | 64))
        .child(
            div()
                .size_full()
                .rounded_full()
                .border_4()
                .border_color(rgb(0xffffff))
                .bg(rgb(accent)),
        );
    div()
        .id("depth-pad")
        .role(Role::Slider)
        .aria_label("Edge glow and sheen pad")
        .relative()
        .w_full()
        .h(px(200.))
        .rounded(px(16.))
        .border_1()
        .border_color(rgba(0x49454f73))
        .cursor(gpui::CursorStyle::Crosshair)
        .children((1..4).map(|i| line(i, true)))
        .children((1..4).map(|i| line(i, false)))
        .child(
            axis("settings_card_depth_pad_edge_axis")
                .right(px(10.))
                .bottom(px(6.)),
        )
        .child(
            axis("settings_card_depth_pad_sheen_axis")
                .left(px(10.))
                .top(px(6.)),
        )
        .child(thumb)
        .child(probe.absolute().inset_0())
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|v, event: &gpui::MouseDownEvent, _, cx| {
                v.app().native_settings.cards.held = true;
                v.point_card_depth(event.position, cx);
                cx.stop_propagation();
            }),
        )
        .into_any_element()
}

#[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
#[path = "poster_badge_fixture.rs"]
pub(in crate::desktop) mod fixture;
