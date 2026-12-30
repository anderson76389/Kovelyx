//! "Subtitle rendering" of Settings → Playback → Subtitles (`SubtitleRenderingSection.svelte`): the
//! look of plain subtitles, with an example of it.
use super::controls::{Dialog, Pick, Row, Slider, card, fill, icon_button, label, note, one_of, say, words};
use super::playback::Sheet;
use super::*;
use crate::{locale_format::Arg, services::subtitle_fonts};
use gpui::{AnyElement, relative, rgba};
use nuvio_core::subtitle_style::{
    self as style, SubtitleStyleAppearance, SubtitleStyleState as Look, color_alpha, with_alpha_percent,
};

pub(super) const LIBASS: &str = "use_libass";
pub(super) const ENGINE: &str = "android_playback_engine";

#[derive(Clone, Copy, PartialEq)]
enum Paint {
    Text,
    Background,
    Outline,
}
impl Paint {
    fn title(self) -> &'static str {
        match self {
            Self::Text => "settings_playback_subtitle_text_color",
            Self::Background => "settings_playback_subtitle_background_color",
            Self::Outline => "settings_playback_subtitle_outline_color",
        }
    }
    fn of(self, look: &mut Look) -> &mut String {
        match self {
            Self::Text => &mut look.text_color,
            Self::Background => &mut look.background_color,
            Self::Outline => &mut look.outline_color,
        }
    }
}

fn saved(values: &Values) -> Look {
    Look::load(|key| values.raw(key))
}
fn opacity(color: &str) -> i32 {
    (f32::from(color_alpha(color)) / 2.55).round() as i32
}
fn color_name(color: &str, cx: &gpui::App) -> String {
    if color_alpha(color) == 0 {
        say(cx, "settings_playback_subtitle_color_transparent").into()
    } else {
        color.into()
    }
}
fn ink(color: &str) -> gpui::Rgba {
    let argb = u32::from_str_radix(color.trim_start_matches('#'), 16).unwrap_or(0xffff_ffff);
    rgba(argb.rotate_left(8))
}
fn font_name(id: &str, fonts: &[subtitle_fonts::Font], cx: &gpui::App) -> String {
    match id {
        "sans" | "serif" | "mono" => say(cx, &format!("subtitle_font_{id}")).into(),
        _ => match fonts.iter().find(|font| font.id == id) {
            Some(font) => font.name.clone(),
            None => say(cx, "subtitle_font_default").into(),
        },
    }
}

/// A slider over one number of the look, which the example follows at once.
fn slider(
    id: &'static str,
    title: &str,
    (value, range, step): (i32, std::ops::RangeInclusive<i32>, i32),
    shown: fn(i32, &gpui::App) -> String,
    change: fn(&mut Look, i32),
    cx: &gpui::App,
) -> Row {
    let range = *range.start() as f32..=*range.end() as f32;
    let save = move |value: f32, v: &mut Player, cx: &mut Context<Player>| {
        v.change_caption_look(move |look| change(look, value as i32), cx);
    };
    let shown = move |value: f32, cx: &gpui::App| shown(value as i32, cx);
    let mut slider = Slider::new(value as f32, range, step as f32, shown, save).looks(controls::Look::Titled);
    slider.live = true;
    Row::slider(id, say(cx, title), "", slider)
}
fn percent(value: i32, _: &gpui::App) -> String {
    format!("{value}%")
}
fn plain(value: i32, _: &gpui::App) -> String {
    value.to_string()
}
fn switch(
    id: &'static str,
    title: &str,
    about: &str,
    on: bool,
    change: fn(&mut Look, bool),
    cx: &gpui::App,
) -> Row {
    let about = if about.is_empty() { "" } else { say(cx, about) };
    Row::switch(id, say(cx, title), about, on, move |on, v, cx| {
        v.change_caption_look(move |look| change(look, on), cx);
    })
}
fn color(paint: Paint, look: &Look, cx: &gpui::App) -> Row {
    let shown = match paint {
        Paint::Text => color_name(&look.text_color, cx),
        // Its own opacity is the slider under it.
        Paint::Background => color_name(&with_alpha_percent(&look.background_color, 100), cx),
        Paint::Outline => color_name(&look.outline_color, cx),
    };
    Row::open(paint.title(), say(cx, paint.title()), shown, move |v, cx| {
        v.ask_setting(move |a, cx| colors(paint, a, cx), cx)
    })
}

pub(super) fn rendering(sheet: &Sheet) -> Div {
    let (a, cx, here) = (sheet.a, sheet.cx, sheet.here);
    let look = saved(sheet.values);
    let extra = &look.appearance;
    let font = font_name(&extra.font_id, &a.native_settings.lists.fonts, cx);
    let text = vec![
        Row::open("subtitle-font", say(cx, "subtitle_font"), font, |v, cx| {
            v.app().native_settings.text_error.clear();
            v.ask_setting(fonts, cx)
        }),
        slider(
            "subtitle-size",
            "settings_playback_subtitle_size",
            (
                look.font_size_sp,
                style::FONT_SIZE_MIN_SP..=style::FONT_SIZE_MAX_SP,
                2,
            ),
            |value, cx| fill(cx, "compose_player_font_size_value", &[Arg::Number(value)]),
            |look, value| look.font_size_sp = value,
            cx,
        ),
        switch(
            "subtitle-bold",
            "settings_playback_subtitle_bold",
            "",
            look.bold,
            |look, on| look.bold = on,
            cx,
        ),
        color(Paint::Text, &look, cx),
        slider(
            "subtitle-text-opacity",
            "compose_player_text_opacity",
            (opacity(&look.text_color), 0..=100, 5),
            percent,
            |look, value| look.text_color = with_alpha_percent(&look.text_color, value),
            cx,
        ),
    ];
    let behind = color_alpha(&look.background_color) > 0;
    let background = vec![
        color(Paint::Background, &look, cx),
        slider(
            "subtitle-background-opacity",
            "subtitle_background_opacity",
            (opacity(&look.background_color), 0..=100, 5),
            percent,
            |look, value| look.background_color = with_alpha_percent(&look.background_color, value),
            cx,
        ),
        slider(
            "subtitle-background-roundness",
            "subtitle_background_roundness",
            (extra.background_radius, 0..=24, 2),
            plain,
            |look, value| look.appearance.background_radius = value,
            cx,
        )
        .enabled(behind),
    ];
    let mut edges = vec![switch(
        "subtitle-outline",
        "settings_playback_subtitle_outline",
        "",
        look.outline_enabled,
        |look, on| look.outline_enabled = on,
        cx,
    )];
    if look.outline_enabled {
        edges.push(color(Paint::Outline, &look, cx));
        edges.push(slider(
            "subtitle-outline-width",
            "subtitle_outline_width",
            (
                look.outline_width,
                style::OUTLINE_WIDTH_MIN..=style::OUTLINE_WIDTH_MAX,
                1,
            ),
            plain,
            |look, value| look.outline_width = value,
            cx,
        ));
    }
    edges.push(switch(
        "subtitle-shadow",
        "subtitle_shadow",
        "subtitle_shadow_description",
        extra.shadow_enabled,
        |look, on| look.appearance.shadow_enabled = on,
        cx,
    ));
    if extra.shadow_enabled {
        edges.push(slider(
            "subtitle-shadow-opacity",
            "subtitle_shadow_opacity",
            (extra.shadow_opacity, 0..=100, 5),
            percent,
            |look, value| look.appearance.shadow_opacity = value,
            cx,
        ));
        edges.push(slider(
            "subtitle-shadow-size",
            "subtitle_shadow_size",
            (extra.shadow_size, 1..=8, 1),
            plain,
            |look, value| look.appearance.shadow_size = value,
            cx,
        ));
    }
    let place = vec![slider(
        "subtitle-offset",
        "settings_playback_subtitle_vertical_offset",
        (look.bottom_offset, 0..=style::BOTTOM_OFFSET_MAX, 5),
        plain,
        |look, value| look.bottom_offset = value,
        cx,
    )];
    let accent = shell::colors(a).secondary.to_rgb_u32();
    let reset = say(cx, "subtitle_reset_appearance");
    let reset = words(14., 20.)
        .boxed()
        .id("subtitle-reset")
        .role(Role::Button)
        .aria_label(reset)
        .self_start()
        .min_h(px(40.))
        .px(px(12.))
        .flex()
        .items_center()
        .rounded(px(20.))
        .text_color(rgb(accent))
        .font_weight(FontWeight::MEDIUM)
        .map(|s| {
            if !here {
                return s.opacity(0.38);
            }
            let clear = |v: &mut Player, cx: &mut Context<Player>| {
                v.change_caption_look(|look| *look = Look::default(), cx)
            };
            s.reach(cx)
                .cursor_pointer()
                .hover(move |s| s.bg(rgba(accent << 8 | 20)))
                .focus_visible(move |s| s.border_2().border_color(rgb(accent)))
                .on_click(cx.listener(move |v, _, _, cx| clear(v, cx)))
        })
        .child(reset);
    let title = say(cx, "settings_playback_section_subtitle_rendering");
    let hint = note(say(cx, "subtitle_appearance_hint")).text_color(rgb(dialog::TEXT_SECONDARY));
    let cards = [text, background, edges, place].map(|rows: Vec<Row>| {
        let rows = rows.into_iter().map(|row| row.both(here)).collect();
        card(rows, a, cx)
    });
    // `!isIos && androidPlaybackEngine != Libmpv`.
    let libass = (sheet.values.text(ENGINE) != "Libmpv").then(|| {
        let title = "settings_playback_enable_libass";
        let about = "settings_playback_enable_libass_description";
        card(
            vec![sheet.switch(LIBASS, title, about, true).enabled(here)],
            a,
            cx,
        )
    });
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(label(title))
        .child(preview(&look, cx))
        .child(hint)
        .children(cards)
        .child(reset)
        .children(libass)
}

fn preview(look: &Look, cx: &gpui::App) -> Div {
    let caption = words(12., 16.)
        .text_color(rgba(0xffffffb3))
        .font_weight(FontWeight::MEDIUM)
        .child(say(cx, "subtitle_preview"));
    let stage = div()
        .w_full()
        .min_h(px(200.))
        .flex()
        .items_center()
        .justify_center();
    div()
        .relative()
        .w_full()
        .child(pieces::three_colors([0x182a35, 0x53646b, 0x1c2934], 16., true))
        .child(
            div()
                .relative()
                .p(px(16.))
                .flex()
                .flex_col()
                .gap(px(12.))
                .child(caption)
                .child(stage.child(example(say(cx, "subtitle_preview_text"), look, 2.))),
        )
}

/// `StyledSubtitleText`. GPUI has no outlined or blurred text: copies of it around the text make the
/// outline and the shadow.
fn example(text: &'static str, look: &Look, scale: f32) -> Div {
    let extra = &look.appearance;
    let letters = move |color: gpui::Rgba| {
        div()
            .text_color(color)
            .text_align(gpui::TextAlign::Center)
            .child(text)
    };
    let ring = move |shift: f32, radius: f32, copies: u32, color: gpui::Rgba| {
        (0..copies).map(move |i| {
            let turn = std::f32::consts::TAU * i as f32 / copies as f32;
            let (x, y) = (shift + radius * turn.cos(), shift + radius * turn.sin());
            let copy = div().absolute().top(px(y)).left(px(x)).right(px(-x));
            copy.child(letters(color))
        })
    };
    // Several copies lie over each point: each of them has a part of the opacity.
    let part = |mut color: gpui::Rgba, layers: f32| {
        color.a = 1. - (1. - color.a.min(0.999)).powf(1. / layers);
        color
    };
    let text_color = ink(&look.text_color);
    let mut under: Vec<Div> = Vec::new();
    if extra.shadow_enabled {
        let size = extra.shadow_size as f32 * scale;
        let alpha = extra.shadow_opacity as f32 / 100. * text_color.a;
        let black = part(
            gpui::Rgba {
                r: 0.,
                g: 0.,
                b: 0.,
                a: alpha,
            },
            9.,
        );
        under.extend(ring(size, size * 0.4, 6, black));
        under.extend(ring(size, size * 0.9, 10, black));
    }
    if look.outline_enabled {
        // The stroke is drawn on both sides of the edge, and the text covers the inner one.
        let mut edge = ink(&look.outline_color);
        edge.a *= text_color.a;
        let edge = if edge.a < 1. { part(edge, 5.) } else { edge };
        under.extend(ring(0., look.outline_width as f32 * scale / 2., 16, edge));
    }
    let size = look.font_size_sp as f32 * scale * dialog::SCALE;
    let weight = if look.bold {
        FontWeight::BOLD
    } else {
        FontWeight::NORMAL
    };
    div()
        .max_w_full()
        .py(px(4. * scale))
        .px(px(8. * scale))
        .rounded(px(extra.background_radius as f32 * scale))
        .bg(ink(&look.background_color))
        .font_family(subtitle_fonts::family(&extra.font_id))
        .font_weight(weight)
        .text_size(px(size))
        .line_height(relative(1.2))
        .child(
            div()
                .relative()
                .children(under)
                .child(letters(text_color).relative()),
        )
}

fn colors(paint: Paint, a: &Desktop, cx: &Context<Player>) -> Dialog {
    let mut look = a.setting_values().map(saved).unwrap_or_default();
    let current = paint.of(&mut look).clone();
    let opaque = with_alpha_percent(&current, 100);
    // `SubtitleColorSwatches + Color.Black`.
    let offered = style::COLOR_SWATCHES.into_iter().chain(["#FF000000"]);
    let pick = |color: &'static str| {
        let edge = rgba(dialog::MUTED << 8 | 115);
        let swatch = div()
            .flex_none()
            .size(px(28.))
            .rounded(px(8.))
            .border_1()
            .border_color(edge)
            .bg(ink(color));
        let choose = move |v: &mut Player, cx: &mut Context<Player>| {
            v.change_caption_look(
                // The opacity stays: it has its own slider.
                move |look| {
                    let changed = paint.of(look);
                    changed.replace_range(3.., &color[3..]);
                },
                cx,
            );
        };
        Pick {
            leading: Some(swatch.into_any_element()),
            ..Pick::new(color_name(color, cx), opaque == color, choose)
        }
    };
    one_of(say(cx, paint.title()), offered.map(pick).collect())
}

fn fonts(a: &Desktop, cx: &Context<Player>) -> Dialog {
    let installed = &a.native_settings.lists.fonts;
    let look = a.setting_values().map(saved).unwrap_or_default();
    let current = look.appearance.font_id;
    let sample = |id: &str| -> Option<AnyElement> {
        let sample = words(16., 22.)
            .flex_none()
            .font_family(subtitle_fonts::family(id));
        Some(sample.child("Aa").into_any_element())
    };
    let pick = |id: &str| {
        let chosen = id.to_owned();
        let choose = move |v: &mut Player, cx: &mut Context<Player>| {
            let id = chosen.clone();
            v.change_caption_look(move |look| look.appearance.font_id = id.clone(), cx);
        };
        Pick {
            leading: sample(id),
            ..Pick::new(font_name(id, installed, cx), current == id, choose)
        }
    };
    let own = |font: &subtitle_fonts::Font| {
        let (id, title) = (
            font.id.clone(),
            fill(cx, "subtitle_font_remove", &[Arg::Text(&font.name)]),
        );
        let remove = icon_button(
            format!("remove-{id}").into(),
            title,
            "material:roundedDeleteOutline",
            rgb(dialog::TEXT),
            cx,
            move |v, cx| v.remove_caption_font(id.clone(), cx),
        );
        Pick {
            trailing: Some(remove.into_any_element()),
            ..pick(&font.id)
        }
    };
    let built_in = style::BUILT_IN_FONTS.map(pick);
    let known = style::BUILT_IN_FONTS.contains(&current.as_str());
    let missing = !known && !installed.iter().any(|font| font.id == current);
    let missing = missing.then(|| note(say(cx, "subtitle_font_missing")).text_color(rgb(dialog::TEXT)));
    let hint = note(say(cx, "subtitle_font_import_hint")).text_color(rgb(dialog::TEXT_SECONDARY));
    Dialog {
        stays: true,
        foot: missing.into_iter().chain([hint]).collect(),
        error: a.native_settings.text_error.clone(),
        buttons: vec![
            dialog::Button::plain(say(cx, "subtitle_font_import"), |v, _, cx| {
                v.import_caption_font(cx)
            }),
            dialog::Button::plain(say(cx, "action_done"), |v, window, cx| {
                v.close_setting_dialog(window, cx);
            }),
        ],
        ..one_of(
            say(cx, "subtitle_font"),
            built_in.into_iter().chain(installed.iter().map(own)).collect(),
        )
    }
}

impl Player {
    /// Changes the look of plain subtitles. Only what is different is saved.
    fn change_caption_look(&mut self, change: impl Fn(&mut Look), cx: &mut Context<Self>) {
        let Some(old) = self.app().setting_values().map(saved) else {
            return;
        };
        let mut look = old.clone();
        change(&mut look);
        let (old, new) = (old.storage_values(), look.storage_values());
        let changed = new.into_iter().zip(old).filter(|(new, old)| new != old);
        let writes: Vec<_> = changed.map(|((key, value), _)| (key, Some(value))).collect();
        if !writes.is_empty() {
            self.save_settings(writes, cx);
        }
    }

    fn import_caption_font(&mut self, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = chosen.await else { return };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let imported = rt()
                .spawn_blocking(move || subtitle_fonts::import(&path))
                .await
                .unwrap_or_else(|_| Err("The import stopped.".into()));
            let _ = this.update(cx, |v, cx| {
                let error = say(cx, "subtitle_font_import_error");
                let ui = &mut v.app().native_settings;
                ui.text_error = String::new();
                match imported {
                    Ok(id) => {
                        v.change_caption_look(move |look| look.appearance.font_id = id.clone(), cx);
                        playback::load(v, cx);
                    }
                    Err(_) => ui.text_error = error.into(),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn remove_caption_font(&mut self, id: String, cx: &mut Context<Self>) {
        if subtitle_fonts::remove(&id).is_err() {
            return;
        }
        self.app()
            .native_settings
            .lists
            .fonts
            .retain(|font| font.id != id);
        let fallback = SubtitleStyleAppearance::default().font_id;
        self.change_caption_look(
            move |look| {
                if look.appearance.font_id == id {
                    look.appearance.font_id.clone_from(&fallback);
                }
            },
            cx,
        );
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_saved_color_is_drawn_with_its_opacity() {
        assert_eq!(u32::from(ink("#80FF0000")), 0xff000080);
        assert_eq!(opacity("#80FF0000"), 50);
        assert_eq!(opacity(&with_alpha_percent("#FFFFFFFF", 35)), 35);
    }
}
