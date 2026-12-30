//! Settings → Appearance (`AppearancePage.svelte`): the themes, the editor of the user's own colour,
//! AMOLED black and the language of the app.
use super::controls::{
    Dialog, Pick, Row, Slider, Track, bar, fill, group, one_of, say, section, slides, titled, words,
};
use super::*;
use crate::{
    locale::{Locale, OPTIONS},
    locale_format::Arg,
};
use gpui::{Rgba, linear_color_stop, linear_gradient, rgba};
use nuvio_core::theme::{
    AppTheme, CustomThemeColors, ThemePalette, format_hex_color, palette_for, parse_hex_color,
};

/// The colour that is being made. The sliders keep their own place: a grey has no hue of its own.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Hsv {
    hue: f32,
    saturation: f32,
    brightness: f32,
}
impl Hsv {
    fn of(color: u32) -> Self {
        let channel = |shift: u32| (color >> shift & 255) as f32 / 255.;
        let (red, green, blue) = (channel(16), channel(8), channel(0));
        let most = red.max(green).max(blue);
        let spread = most - red.min(green).min(blue);
        let turn = if spread == 0. {
            0.
        } else if most == red {
            ((green - blue) / spread) % 6.
        } else if most == green {
            (blue - red) / spread + 2.
        } else {
            (red - green) / spread + 4.
        };
        Self {
            hue: (turn * 60. + 360.) % 360.,
            saturation: if most == 0. { 0. } else { spread / most },
            brightness: most,
        }
    }
    fn rgb(self) -> u32 {
        let channel = |n: f32| {
            let k = (n + self.hue / 60.) % 6.;
            let shade = self.saturation * self.brightness * k.min(4. - k).clamp(0., 1.);
            ((self.brightness - shade) * 255. + 0.5) as u32
        };
        channel(5.) << 16 | channel(3.) << 8 | channel(1.)
    }
}

#[derive(Default)]
pub(super) struct Ui {
    draft: Hsv,
    /// The colours of the theme that is being made. With only one, it is the second.
    colors: [u32; 3],
    /// It has three of them, which is for members.
    gradient: bool,
    /// The one that the sliders change.
    slot: usize,
}
impl Ui {
    fn place(&self) -> usize {
        if self.gradient { self.slot } else { 1 }
    }
    fn chosen(&self) -> CustomThemeColors {
        let [first, second, third] = self.colors;
        if self.gradient {
            CustomThemeColors { first, second, third }
        } else {
            CustomThemeColors::solid(second)
        }
    }
}

const SWATCHES: [u32; 9] = [
    0xff6b6b, 0xffb37a, 0xffd45c, 0x22d37c, 0x4de3ff, 0x3185f5, 0xb75aff, 0xec70a9, 0xffffff,
];

pub(super) fn screen(p: Div, a: &Desktop, width: f32, cx: &Context<Player>) -> Div {
    let Some(data) = a.data.as_ref() else { return p };
    let theme = titled(say(cx, "settings_appearance_section_theme"));
    let amoled = Row::switch(
        "amoled",
        say(cx, "settings_appearance_amoled_black"),
        say(cx, "settings_appearance_amoled_description"),
        a.appearance.amoled,
        |on, v, cx| v.set_appearance("theme.amoled", if on { "true" } else { "false" }, cx),
    );
    let language = Row::open(
        "app-language",
        say(cx, "settings_appearance_app_language"),
        language_name(cx),
        |v, cx| v.ask_setting(languages, cx),
    );
    p.child(theme.child(group(a).child(themes(&data.theme, width, cx))))
        .child(section(
            say(cx, "settings_appearance_section_display"),
            vec![amoled, language],
            a,
            cx,
        ))
}

fn theme_name(theme: AppTheme, cx: &gpui::App) -> &'static str {
    let key = format!("theme_{}", theme.key().to_lowercase());
    crate::locale::resource(cx, &key, theme.label())
}
fn shades(palette: &ThemePalette) -> Vec<Rgba> {
    let stops = palette
        .accent_gradient
        .iter()
        .map(|color| rgb(color.to_rgb_u32()));
    let stops: Vec<_> = stops.collect();
    if stops.is_empty() {
        vec![rgb(palette.secondary.to_rgb_u32())]
    } else {
        stops
    }
}
/// The colours of a theme over a round swatch, from corner to corner. GPUI has gradients of two
/// colours: a third one fades in over the second half.
fn painted(swatch: Div, stops: &[Rgba]) -> Div {
    let two = |from: Rgba, to: Rgba, angle: f32, reach: f32| {
        linear_gradient(angle, linear_color_stop(from, 0.), linear_color_stop(to, reach))
    };
    match *stops {
        [] => swatch,
        [one] => swatch.bg(one),
        [from, to] => swatch.bg(two(from, to, 135., 1.)),
        [from, middle, .., to] => {
            let clear = Rgba { a: 0., ..middle };
            let half = div().absolute().inset_0().rounded_full();
            swatch
                .bg(two(from, middle, 135., 0.5))
                .child(half.bg(two(to, clear, 315., 0.5)))
        }
    }
}

/// `AppearanceThemePicker`: up to four columns of at least 92 px.
fn themes(theme: &service::ThemeProfile, width: f32, cx: &Context<Player>) -> Div {
    let columns = ((width - 40. + 16.) / (92. + 16.)).floor().clamp(1., 4.);
    let chip = |(i, option): (usize, AppTheme)| {
        let palette = palette_for(option, &theme.custom);
        let current = option == theme.selected;
        let custom = option == AppTheme::Custom;
        let name = theme_name(option, cx);
        let mark = (current || custom).then(|| {
            let icon = if custom && !current {
                "material:edit"
            } else {
                "material:check"
            };
            gpui::svg()
                .path(icon)
                .relative()
                .size(px(22.))
                .text_color(rgb(palette.on_secondary.to_rgb_u32()))
        });
        let swatch = div()
            .relative()
            .size(px(44.))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center();
        let ring = if current {
            rgb(palette.focus_ring.to_rgb_u32())
        } else {
            rgba(0)
        };
        let chip = div()
            .id(("theme-color", i))
            .role(Role::Button)
            .aria_label(format!("{} theme", option.label()))
            .aria_selected(current)
            .w_full()
            .px(px(2.))
            .py(px(6.))
            .flex()
            .flex_col()
            .items_center()
            .rounded(px(12.))
            .border_2()
            .border_color(rgba(0))
            .reach(cx)
            .cursor_pointer()
            .focus_visible(|s| s.border_color(rgb(dialog::TEXT)))
            .on_click(cx.listener(move |v, _, _, cx| {
                if custom {
                    v.edit_own_theme(cx);
                } else {
                    v.apply_native_theme(option, cx);
                }
            }))
            .child(
                div()
                    .size(px(56.))
                    .rounded_full()
                    .border_2()
                    .border_color(ring)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(painted(swatch, &shades(&palette)).children(mark)),
            )
            .child(
                words(12., 14.)
                    .down(6.)
                    .max_w_full()
                    .text_center()
                    .line_clamp(2)
                    .text_color(rgb(if current {
                        dialog::TEXT
                    } else {
                        dialog::TEXT_SECONDARY
                    }))
                    .font_weight(if current {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .child(name),
            );
        #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
        let chip = {
            let label = format!("{} theme", option.label());
            let probe = gpui::canvas(
                |_, _, _| (),
                move |bounds, _, _, _| fixture::capture(&label.clone().into(), bounds),
            );
            chip.relative().child(probe.absolute().inset_0())
        };
        // A row of the grid is shared by as many columns as there are, full or not.
        div()
            .w(gpui::relative(1. / columns))
            .flex_none()
            .px(px(8.))
            .pb(px(16.))
            .child(chip)
    };
    div()
        .w_full()
        .flex()
        .flex_wrap()
        .px(px(12.))
        .pt(px(18.))
        .pb(px(2.))
        .children(theme.options.iter().copied().enumerate().map(chip))
}

fn language_name(cx: &gpui::App) -> &'static str {
    let selected = cx.try_global::<Locale>().map(|locale| locale.selected);
    let mut options = OPTIONS.iter();
    let known = options.find(|(code, _)| Some(*code) == selected);
    known.map_or("English", |(code, key)| crate::locale::resource(cx, key, code))
}
fn languages(_: &Desktop, cx: &Context<Player>) -> Dialog {
    let selected = cx.try_global::<Locale>().map(|locale| locale.selected);
    let pick = |(code, key): &(&'static str, &'static str)| {
        let code = *code;
        let name = crate::locale::resource(cx, key, code);
        Pick::new(name, Some(code) == selected, move |v, cx| {
            v.choose_app_language(code, cx)
        })
    };
    Dialog {
        sheet: true,
        dense: true,
        ..one_of(
            say(cx, "settings_appearance_app_language_sheet_title"),
            OPTIONS.iter().map(pick).collect(),
        )
    }
}

impl Player {
    pub(in crate::desktop) fn choose_app_language(&mut self, code: &'static str, cx: &mut Context<Self>) {
        let Some(locale) = cx.try_global::<Locale>().cloned() else {
            return;
        };
        self.job(async move { locale.save(code) }, cx, |_, next, cx| {
            cx.set_global(next);
            cx.refresh_windows();
        });
    }

    /// `CustomThemeEditor`, with the colour the profile has now.
    fn edit_own_theme(&mut self, cx: &mut Context<Self>) {
        let a = self.app();
        let Some(data) = a.data.as_ref() else { return };
        let (own, member) = (data.theme.custom, supporters::gradients(&data.member_access()));
        let gradient = member && !own.is_solid();
        let colors = own.colors();
        let color = colors[usize::from(!gradient)];
        a.native_settings.look = Ui {
            draft: Hsv::of(color),
            colors,
            gradient,
            slot: 0,
        };
        *a.fields.get_mut(Field::ThemeColor) = format_hex_color(color);
        self.ask_setting(editor, cx);
    }
    /// Another colour of the theme for the sliders, or one colour instead of three.
    fn draft_slot(&mut self, gradient: bool, slot: usize, cx: &mut Context<Self>) {
        let look = &mut self.app().native_settings.look;
        (look.gradient, look.slot) = (gradient, slot);
        let color = look.colors[look.place()];
        self.draft_theme(Hsv::of(color), color, cx);
    }
    fn draft_theme(&mut self, draft: Hsv, color: u32, cx: &mut Context<Self>) {
        let a = self.app();
        let look = &mut a.native_settings.look;
        look.draft = draft;
        look.colors[look.place()] = color;
        *a.fields.get_mut(Field::ThemeColor) = format_hex_color(color);
        cx.notify();
    }
    /// A colour that was typed moves the sliders.
    pub(in crate::desktop) fn theme_color_edited(&mut self, cx: &mut Context<Self>) {
        let a = self.app();
        if let Some(color) = parse_hex_color(a.fields.get(Field::ThemeColor)) {
            let look = &mut a.native_settings.look;
            look.draft = Hsv::of(color);
            look.colors[look.place()] = color;
        }
        cx.notify();
    }
    pub(in crate::desktop) fn save_theme_color(&mut self, cx: &mut Context<Self>) {
        let a = self.app();
        let color = parse_hex_color(a.fields.get(Field::ThemeColor));
        let (Some(_), Some(data), false) = (color, a.data.clone(), a.loading) else {
            return;
        };
        let colors = a.native_settings.look.chosen();
        self.job(
            async move { data.set_native_custom_theme(colors) },
            cx,
            |v, theme, cx| {
                if let Some(data) = v.app().data.as_mut() {
                    data.theme = theme;
                }
                v.drop_setting_dialog(cx);
            },
        );
    }
}

/// `color-mix(in srgb, …)`: a little of `color` over `base`.
fn mixed(color: u32, part: f32, base: u32) -> Rgba {
    rgb(tint(base, color, part))
}

/// Three colours or one.
fn modes(gradient: bool, a: &Desktop, cx: &Context<Player>) -> Div {
    let accent = shell::colors(a).secondary.to_rgb_u32();
    let mode = |id: &'static str, key: &str, chosen: bool, three: bool| {
        let label = say(cx, key);
        words(14., 20.)
            .boxed()
            .id(id)
            .role(Role::RadioButton)
            .aria_label(label)
            .aria_selected(chosen)
            .h(px(32.))
            .px(px(13.))
            .flex()
            .items_center()
            .rounded(px(8.))
            .border_1()
            .font_weight(FontWeight::MEDIUM)
            .map(|s| {
                if chosen {
                    s.border_color(rgba(0)).bg(rgba(accent << 8 | 56))
                } else {
                    s.border_color(rgb(0x252a2a))
                        .text_color(rgb(dialog::TEXT_SECONDARY))
                }
            })
            .reach(cx)
            .cursor_pointer()
            .focus_visible(|s| s.border_color(rgb(dialog::TEXT)))
            .on_click(cx.listener(move |v, _, _, cx| v.draft_slot(three, 0, cx)))
            .child(label)
    };
    div()
        .flex()
        .gap(px(8.))
        .child(mode(
            "theme-gradient",
            "custom_theme_mode_gradient",
            gradient,
            true,
        ))
        .child(mode("theme-solid", "custom_theme_mode_solid", !gradient, false))
}
/// The three colours, of which one is changed.
fn slots(look: &Ui, _: &Desktop, cx: &Context<Player>) -> Div {
    let slot = |(i, color): (usize, u32)| {
        let chosen = look.slot == i;
        let name = fill(cx, "custom_theme_color_number", &[Arg::Number(i as i32 + 1)]);
        let edge = if chosen { rgb(dialog::TEXT) } else { rgb(0x252a2a) };
        div()
            .id(("theme-slot", i))
            .role(Role::RadioButton)
            .aria_label(format!("{name}: {}", format_hex_color(color)))
            .aria_selected(chosen)
            .flex_1()
            .min_w_0()
            .map(|s| {
                if chosen {
                    s.border_2().p(px(7.))
                } else {
                    s.border_1().p(px(8.))
                }
            })
            .border_color(edge)
            .rounded(px(12.))
            .flex()
            .flex_col()
            .gap(px(6.))
            .text_center()
            .reach(cx)
            .cursor_pointer()
            .focus_visible(|s| s.border_color(rgb(dialog::TEXT)))
            .on_click(cx.listener(move |v, _, _, cx| v.draft_slot(true, i, cx)))
            .child(div().h(px(32.)).rounded(px(8.)).bg(rgb(color)))
            .child(words(12., 16.).font_weight(FontWeight::MEDIUM).child(name))
            .child(
                words(11., 16.)
                    .text_color(rgb(dialog::TEXT_SECONDARY))
                    .child(format_hex_color(color)),
            )
    };
    div()
        .flex()
        .gap(px(8.))
        .children(look.colors.into_iter().enumerate().map(slot))
}

fn editor(a: &Desktop, cx: &Context<Player>) -> Dialog {
    let typed = parse_hex_color(a.fields.get(Field::ThemeColor));
    let draft = a.native_settings.look.draft;
    let color = typed.unwrap_or_else(|| draft.rgb());
    let look = &a.native_settings.look;
    let member = a.data.as_ref().map(|data| data.member_access());
    let member = member.is_some_and(|access| supporters::gradients(&access));
    let (title, about) = if look.gradient {
        ("custom_theme_title", "custom_theme_subtitle")
    } else {
        ("custom_theme_solid_title", "custom_theme_solid_subtitle")
    };
    let title = say(cx, title);
    let accents: Vec<_> = if look.gradient {
        look.colors.map(rgb).to_vec()
    } else {
        vec![rgb(color)]
    };
    let strong = |size: f32, height: f32| words(size, height).font_weight(FontWeight::SEMIBOLD);
    let preview = div()
        .flex_none()
        .p(px(18.))
        .flex()
        .flex_col()
        .gap(px(12.))
        .rounded(px(24.))
        .bg(mixed(color, 0.025, 0x0c0d0f))
        .child(
            strong(12., 14.)
                .text_color(rgb(dialog::TEXT_SECONDARY))
                .child(say(cx, "custom_theme_preview")),
        )
        .child(painted(div().relative().h(px(32.)).rounded_full(), &accents))
        .child(
            strong(16., 20.)
                .px(px(12.))
                .around(12.)
                .flex()
                .justify_center()
                .rounded(px(16.))
                .border_2()
                .border_color(rgb(color))
                .bg(mixed(color, 0.06, 0x20242a))
                .text_color(rgb(color))
                .child(say(cx, "custom_theme_preview_accent")),
        );
    let swatch = |swatch: u32| {
        let ring = if swatch == color {
            rgb(dialog::TEXT)
        } else {
            rgb(0x252a2a)
        };
        div()
            .id(("theme-swatch", swatch as usize))
            .role(Role::RadioButton)
            .aria_label(format_hex_color(swatch))
            .aria_selected(swatch == color)
            .size(px(48.))
            .p(px(4.))
            .rounded_full()
            .border_2()
            .border_color(rgba(0))
            .reach(cx)
            .cursor_pointer()
            .focus_visible(|s| s.border_color(rgb(dialog::TEXT)))
            .on_click(cx.listener(move |v, _, _, cx| v.draft_theme(Hsv::of(swatch), swatch, cx)))
            .child(
                div()
                    .size_full()
                    .p(px(2.))
                    .rounded_full()
                    .border_2()
                    .border_color(ring)
                    .child(div().size_full().rounded_full().bg(rgb(swatch))),
            )
    };
    let full = |hue: f32, saturation: f32| {
        rgb(Hsv {
            hue,
            saturation,
            brightness: 1.,
        }
        .rgb())
    };
    let hues = (0..7).map(|i| full(i as f32 * 60., 1.)).collect();
    /// Its name, its value and the most it can be, the colours along it, and what moving it does.
    type Channel = (&'static str, f32, f32, Vec<Rgba>, fn(&mut Hsv, f32));
    let channels: [Channel; 3] = [
        ("custom_theme_hue", draft.hue, 359., hues, |hsv, value| {
            hsv.hue = value
        }),
        (
            "custom_theme_saturation",
            draft.saturation,
            1.,
            vec![rgb(0xffffff), full(draft.hue, 1.)],
            |hsv, value| hsv.saturation = value,
        ),
        (
            "custom_theme_brightness",
            draft.brightness,
            1.,
            vec![rgb(0), full(draft.hue, draft.saturation)],
            |hsv, value| hsv.brightness = value,
        ),
    ];
    let channel = |(key, value, most, colors, change): Channel| {
        let shown = move |value: f32, _: &gpui::App| {
            if most > 1. {
                format!("{}°", value.round())
            } else {
                format!("{}%", (value * 100.).round())
            }
        };
        let run = move |value: f32, v: &mut Player, cx: &mut Context<Player>| {
            let mut next = v.app().native_settings.look.draft;
            change(&mut next, value);
            v.draft_theme(next, next.rgb(), cx);
        };
        let mut slider = Slider::new(value, 0.0..=most, most / 359., shown, run);
        slider.live = true;
        let id = SharedString::from(key);
        let head = strong(14., 18.)
            .flex()
            .justify_between()
            .child(say(cx, key))
            .child(
                div()
                    .text_color(rgb(dialog::TEXT_SECONDARY))
                    .child(shown(value, cx)),
            );
        let frame = div()
            .id(ElementId::Name(id.clone()))
            .aria_label(say(cx, key))
            .rounded(px(6.))
            .focus_visible(|s| s.bg(rgba(0xffffff14)))
            .child(head)
            .child(bar(id.clone(), &slider, Track::Colors(colors), true, a, cx));
        slides(frame, &id, &slider, a, cx)
    };
    let picker = div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(4.))
                .children(SWATCHES.map(swatch)),
        )
        .children(channels.map(channel));
    let hex = say(cx, "custom_theme_hex_title");
    let active = a.fields.focus == Some(Field::ThemeColor);
    let input = super::super::text_field::input(Field::ThemeColor, "custom-hex", "#B75AFF", a, cx)
        .max_w_full()
        .h(px(56.))
        .py(px(0.))
        .px(px(16.))
        .flex()
        .items_center()
        .rounded(px(12.))
        .bg(rgb(shell::colors(a).background_card.to_rgb_u32()))
        .border_color(if active {
            rgb(shell::colors(a).focus_ring.to_rgb_u32())
        } else {
            rgb(0x252a2a)
        })
        .text_size(px(15. * dialog::SCALE))
        .line_height(px(22. * dialog::SCALE))
        .aria_label(hex);
    #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
    let input = {
        let probe = gpui::canvas(
            |_, _, _| (),
            |bounds, _, _, _| fixture::capture(&"Hex color".into(), bounds),
        );
        input.relative().child(probe.absolute().inset_0())
    };
    let wrong = typed.is_none().then(|| {
        words(12., 16.)
            .text_color(rgb(dialog::DANGER))
            .child(say(cx, "custom_theme_hex_error"))
    });
    let fields = div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(strong(14., 18.).child(hex))
        .child(input)
        .children(wrong);
    let valid = typed.is_some() && !a.loading;
    let colors = shell::colors(a);
    let (accent, on_accent) = (colors.secondary.to_rgb_u32(), colors.on_secondary.to_rgb_u32());
    let button = |id: &'static str, label: &'static str| {
        strong(16., 20.)
            .boxed()
            .id(id)
            .role(Role::Button)
            .aria_label(label)
            .h(px(52.))
            .px(px(24.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(16.))
            .border_2()
            .border_color(rgba(0))
            .reach(cx)
            .cursor_pointer()
            .focus_visible(|s| s.border_color(rgb(dialog::TEXT)))
            .child(label)
    };
    let cancel = button("theme-cancel", say(cx, "action_cancel"))
        .px(px(12.))
        .rounded_full()
        .text_size(px(14. * dialog::SCALE))
        .text_color(rgb(accent))
        .hover(move |s| s.bg(rgba(accent << 8 | 20)))
        .on_click(cx.listener(|v, _, window, cx| {
            v.close_setting_dialog(window, cx);
        }));
    let faint = |color: u32| rgba(color << 8 | if valid { 255 } else { 97 });
    let save = button("theme-save", say(cx, "custom_theme_save"))
        .flex_1()
        .bg(faint(accent))
        .text_color(faint(on_accent))
        .when(valid, |s| {
            s.on_click(cx.listener(|v, _, _, cx| v.save_theme_color(cx)))
        });
    let content = div()
        .w_full()
        .px(px(20.))
        .pb(px(12.))
        .flex()
        .flex_col()
        .gap(px(16.))
        .child(strong(18., 24.).child(title))
        .children(member.then(|| modes(look.gradient, a, cx)))
        .child(
            words(14., 20.)
                .text_color(rgb(dialog::TEXT_SECONDARY))
                .child(say(cx, about)),
        )
        .child(preview)
        .children(look.gradient.then(|| slots(look, a, cx)))
        .child(picker)
        .child(fields);
    let actions = div()
        .flex_none()
        .px(px(20.))
        .pb(px(12.))
        .flex()
        .gap(px(12.))
        .child(cancel)
        .child(save);
    Dialog {
        title: title.into(),
        sheet: true,
        extra: Some(content.into_any_element()),
        pinned: Some(actions.into_any_element()),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_colour_survives_the_sliders() {
        for color in SWATCHES.into_iter().chain([0, 0x808080, 0x123abc, 0xb75aff]) {
            let back = Hsv::of(color).rgb();
            for shift in [0, 8, 16] {
                let channel = |color: u32| i64::from(color >> shift & 255);
                assert!(
                    (channel(color) - channel(back)).abs() <= 1,
                    "{color:06x} → {back:06x}"
                );
            }
        }
        assert_eq!(Hsv::of(0xff0000).hue, 0.);
        assert_eq!(Hsv::of(0x0000ff).hue, 240.);
    }
}
