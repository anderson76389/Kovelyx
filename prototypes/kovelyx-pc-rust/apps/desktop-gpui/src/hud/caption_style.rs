//! The style column of the subtitles panel (`subtitleStylePanel`) and what its buttons change.
//! Text subtitles and ASS ones keep a style each, and the panel edits the one on screen.
use super::{
    ink::Ink,
    *,
};
use crate::services::subtitle_fonts;
use gpui::SharedString;
use nuvio_core::subtitle_style::{
    BOTTOM_OFFSET_MAX, COLOR_SWATCHES, FONT_SIZE_MAX_SP, FONT_SIZE_MIN_SP, SubtitleStyleState, color_alpha,
    with_alpha_percent,
};
use std::time::Duration;

/// The profile's two styles, as the player has them.
#[derive(Clone, Default, PartialEq, Debug)]
pub(crate) struct CaptionLook {
    pub(crate) plain: SubtitleStyleState,
    pub(crate) ass: SubtitleStyleState,
}

/// The fonts the user added, and whether the last one could not be.
#[derive(Default)]
pub(crate) struct CaptionFonts {
    own: Vec<subtitle_fonts::Font>,
    failed: bool,
}
impl CaptionFonts {
    pub(crate) fn read() -> Self {
        Self {
            own: subtitle_fonts::installed(),
            failed: false,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Edit {
    CustomizeAss,
    Font(&'static str),
    FontSize(i32),
    Bold,
    TextColor(usize),
    TextOpacity(i32),
    BackgroundColor(usize),
    BackgroundOpacity(i32),
    Outline,
    OutlineColor(usize),
    Shadow,
    ShadowOpacity(i32),
    ShadowSize(i32),
    BottomOffset(i32),
    Reset,
}

/// `updateActiveSubtitleStyle`: the steps and the limits of each control.
fn edit(style: &mut SubtitleStyleState, edit: Edit) {
    fn paint(color: &mut String, swatch: usize) {
        if let Some(rgb) = COLOR_SWATCHES.get(swatch).and_then(|swatch| swatch.get(3..)) {
            color.replace_range(3.., rgb);
        }
    }
    let look = &mut style.appearance;
    match edit {
        Edit::CustomizeAss => look.customize_ass = !look.customize_ass,
        Edit::Font(id) => look.font_id = id.into(),
        Edit::FontSize(by) => {
            style.font_size_sp = (style.font_size_sp + by).clamp(FONT_SIZE_MIN_SP, FONT_SIZE_MAX_SP);
        }
        Edit::Bold => style.bold = !style.bold,
        Edit::TextColor(swatch) => paint(&mut style.text_color, swatch),
        Edit::TextOpacity(percent) => style.text_color = with_alpha_percent(&style.text_color, percent),
        Edit::BackgroundColor(swatch) => paint(&mut style.background_color, swatch),
        Edit::BackgroundOpacity(percent) => {
            style.background_color = with_alpha_percent(&style.background_color, percent);
        }
        Edit::Outline => style.outline_enabled = !style.outline_enabled,
        Edit::OutlineColor(swatch) => {
            if let Some(color) = COLOR_SWATCHES.get(swatch) {
                style.outline_color = (*color).into();
            }
        }
        Edit::Shadow => look.shadow_enabled = !look.shadow_enabled,
        Edit::ShadowOpacity(by) => look.shadow_opacity = (look.shadow_opacity + by).clamp(0, 100),
        Edit::ShadowSize(by) => look.shadow_size = (look.shadow_size + by).clamp(1, 8),
        Edit::BottomOffset(by) => {
            style.bottom_offset = (style.bottom_offset + by).clamp(0, BOTTOM_OFFSET_MAX)
        }
        Edit::Reset => *style = SubtitleStyleState::default(),
    }
}

fn percent(color: &str) -> i32 {
    (f64::from(color_alpha(color)) / 255. * 100.).round() as i32
}

fn rgb_of(color: &str) -> u32 {
    color
        .get(3..)
        .and_then(|rgb| u32::from_str_radix(rgb, 16).ok())
        .unwrap_or_default()
}

fn label(text: &'static str, ink: &Ink) -> Div {
    div()
        .text_size(px(ink.size(14., 16.)))
        .line_height(px(ink.size(20., 22.)))
        .font_weight(FontWeight::MEDIUM)
        .child(text)
}

/// `.style-section`: a label above its control.
pub(super) fn section(text: &'static str, cx: &Context<Player>) -> Div {
    let ink = Ink::of(cx);
    div()
        .flex()
        .flex_col()
        .items_start()
        .gap(px(ink.size(10., 12.)))
        .child(label(text, ink))
}

impl Player {
    /// The subtitle on screen is an ASS one, which has a style of its own.
    fn ass_on_screen(&self) -> bool {
        self.output.playback.subtitle_tracks.iter().any(|track| {
            track.selected
                && (track.codec.eq_ignore_ascii_case("ass") || track.codec.eq_ignore_ascii_case("ssa"))
        })
    }

    /// `subtitleFont`.
    fn choose_caption_font(&mut self, id: String, cx: &mut Context<Self>) {
        self.change_captions(|style| style.appearance.font_id = id, cx);
    }

    /// `subtitleFontImport`: a font file of the user's own, which every style can use then.
    fn import_caption_font_here(&mut self, cx: &mut Context<Self>) {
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
            let imported = cx
                .background_spawn(async move { subtitle_fonts::import(&path) })
                .await;
            let _ = this.update(cx, |v, cx| {
                v.caption_fonts = CaptionFonts::read();
                match imported {
                    Ok(id) => v.choose_caption_font(id, cx),
                    Err(_) => v.caption_fonts.failed = true,
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// `subtitleFontRemove`: what was written with it goes back to the first font.
    fn remove_caption_font_here(&mut self, id: &str, cx: &mut Context<Self>) {
        if subtitle_fonts::remove(id).is_err() {
            return;
        }
        self.caption_fonts = CaptionFonts::read();
        let first = SubtitleStyleState::default().appearance.font_id;
        for ass in [false, true] {
            let Some(look) = &self.captions else { break };
            let style = if ass { &look.ass } else { &look.plain };
            if style.appearance.font_id == id {
                self.change_caption_style(ass, |style| style.appearance.font_id.clone_from(&first), cx);
            }
        }
        cx.notify();
    }

    pub(crate) fn style_captions(&mut self, change: Edit, cx: &mut Context<Self>) {
        self.change_captions(|style| edit(style, change), cx);
    }
    fn change_captions(&mut self, change: impl FnOnce(&mut SubtitleStyleState), cx: &mut Context<Self>) {
        self.change_caption_style(self.ass_on_screen(), change, cx);
    }
    fn change_caption_style(
        &mut self,
        ass: bool,
        change: impl FnOnce(&mut SubtitleStyleState),
        cx: &mut Context<Self>,
    ) {
        let Some(look) = self.captions.as_mut() else {
            return;
        };
        change(if ass { &mut look.ass } else { &mut look.plain });
        let look = look.clone();
        if let Some(commands) = &self.commands {
            commands.set_caption_look(look.clone());
        }
        self.interact(cx);
        let Some(data) = self
            .desktop
            .as_ref()
            .and_then(|desktop| desktop.playback_profile())
        else {
            return;
        };
        // Repeated clicks are one write. Replacing the task drops the one that did not start.
        let wait = cx.background_executor().timer(Duration::from_millis(250));
        self.captions_save[usize::from(ass)] = Some(cx.background_spawn(async move {
            wait.await;
            if data.save_caption_look(ass, &look).is_err() {
                eprintln!("Could not save the subtitle style.");
            }
        }));
    }

    /// `O` halves the text's opacity and gives it back; `I` lowers it.
    pub(crate) fn dim_captions(&mut self, step: bool, cx: &mut Context<Self>) {
        let ass = self.ass_on_screen();
        let Some(look) = &self.captions else { return };
        let now = percent(if ass {
            &look.ass.text_color
        } else {
            &look.plain.text_color
        });
        let next = if step {
            (now - 10).max(0)
        } else if now > 50 {
            self.captions_opacity = now;
            50
        } else {
            self.captions_opacity
        };
        self.style_captions(Edit::TextOpacity(next), cx);
    }

    /// `subtitleStyleRail`, shown while a subtitle is on.
    pub(super) fn caption_style(&self, height: f32, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let look = self.captions.as_ref()?;
        let ass = self.ass_on_screen();
        let style = if ass { &look.ass } else { &look.plain };
        let text = |key, fallback: &'static str| crate::locale::tr(cx, key, fallback);
        let mut card = div()
            .flex()
            .flex_col()
            .gap(px(Ink::of(cx).size(16., 20.)))
            .pr(px(8.))
            .pb(px(8.))
            .child(self.caption_delay(cx));
        if ass {
            card = card.child(toggle(
                "caption-customize-ass",
                text("subtitle_customize_ass", "Customize ASS/SSA styling"),
                style.appearance.customize_ass,
                Edit::CustomizeAss,
                cx,
            ));
        }
        // An ASS subtitle looks as its author made it until the user says otherwise.
        if !ass || style.appearance.customize_ass {
            card = controls(card, style, &self.caption_fonts, cx);
        }
        let reset = text("subtitle_reset_appearance", "Reset appearance");
        card = card
            .child(self.caption_sync_section(cx))
            .child(div().flex().child(panel_button(
                "caption-reset-look",
                reset,
                reset,
                false,
                cx,
                |v, cx| v.style_captions(Edit::Reset, cx),
            )));
        Some(
            div()
                .id("caption-style")
                .occlude()
                .max_h(px(height))
                .overflow_y_scroll()
                .py(px(8.))
                .child(card),
        )
    }

    fn caption_delay(&self, cx: &Context<Self>) -> Div {
        let text = crate::locale::tr(cx, "compose_player_subtitle_delay", "Subtitle Delay");
        let reset = crate::locale::tr(cx, "compose_player_reset", "Reset");
        section(text, cx).child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.))
                .child(stepper(
                    "caption-time",
                    text,
                    format!("{:+.3}s", f64::from(self.output.subtitle_delay_ms) / 1000.),
                    cx,
                    |v, _| v.send(Command::SubtitleDelayBy(-100)),
                    |v, _| v.send(Command::SubtitleDelayBy(100)),
                ))
                .child(panel_button(
                    "caption-time-reset",
                    reset,
                    reset,
                    false,
                    cx,
                    |v, _| v.send(Command::ResetSubtitleDelay),
                )),
        )
    }
}

/// A font of the user's own, and the button that takes it away.
fn own_font(font: &subtitle_fonts::Font, chosen: &str, cx: &Context<Player>) -> Div {
    let (id, gone) = (font.id.clone(), font.id.clone());
    let remove = crate::locale_format::text(
        cx,
        "subtitle_font_remove",
        "Remove %1$s",
        &[crate::locale_format::Arg::Text(&font.name)],
    );
    let name = SharedString::from(font.name.clone());
    let pick = panel_button_named(
        format!("font-{id}"),
        name.clone(),
        name,
        chosen == id,
        cx,
        move |v, cx| v.choose_caption_font(id.clone(), cx),
    );
    let away = format!("remove-{gone}");
    let away = panel_button_named(away, remove.into(), "×".into(), false, cx, move |v, cx| {
        v.remove_caption_font_here(&gone, cx)
    });
    div().flex().gap(px(2.)).child(pick).child(away.px(px(12.)))
}

/// Everything about how the text looks.
fn controls(card: Div, style: &SubtitleStyleState, fonts: &CaptionFonts, cx: &Context<Player>) -> Div {
    let text = |key, fallback: &'static str| crate::locale::tr(cx, key, fallback);
    let own = fonts
        .own
        .iter()
        .map(|font| own_font(font, &style.appearance.font_id, cx));
    let import = text("subtitle_font_import", "Import font");
    let import = panel_button("caption-font-import", import, import, false, cx, |v, cx| {
        v.import_caption_font_here(cx)
    });
    let failed = fonts.failed.then(|| {
        div()
            .text_size(px(12.))
            .line_height(px(16.))
            .text_color(rgb(0xff6b6b))
            .child(text("subtitle_font_import_error", "Font could not be imported"))
    });
    let fonts = [
        ("default", text("subtitle_font_default", "Default")),
        ("sans", text("subtitle_font_sans", "Sans serif")),
        ("serif", text("subtitle_font_serif", "Serif")),
        ("mono", text("subtitle_font_mono", "Monospace")),
    ];
    let look = &style.appearance;
    let (text_alpha, back_alpha) = (percent(&style.text_color), percent(&style.background_color));
    card.child(
        section(text("subtitle_font", "Font"), cx)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .children(fonts.map(|(id, name)| {
                        panel_button(id, name, name, look.font_id == id, cx, move |v, cx| {
                            v.style_captions(Edit::Font(id), cx)
                        })
                    }))
                    .children(own)
                    .child(import),
            )
            .children(failed),
    )
    .child(steps(
        "caption-size",
        text("compose_player_font_size", "Font Size"),
        format!("{}sp", style.font_size_sp),
        [Edit::FontSize(-2), Edit::FontSize(2)],
        cx,
    ))
    .child(toggle(
        "caption-bold",
        text("compose_player_bold", "Bold"),
        style.bold,
        Edit::Bold,
        cx,
    ))
    .child(swatches(
        "caption-color",
        text("compose_player_color", "Color"),
        &style.text_color,
        Edit::TextColor,
        cx,
    ))
    .child(steps(
        "caption-opacity",
        text("compose_player_text_opacity", "Text Opacity"),
        format!("{text_alpha}%"),
        [
            Edit::TextOpacity((text_alpha - 5).max(0)),
            Edit::TextOpacity((text_alpha + 5).min(100)),
        ],
        cx,
    ))
    .child(swatches(
        "caption-background",
        text("settings_playback_subtitle_background_color", "Background Color"),
        &style.background_color,
        Edit::BackgroundColor,
        cx,
    ))
    .child(steps(
        "caption-background-opacity",
        text("subtitle_background_opacity", "Background opacity"),
        format!("{back_alpha}%"),
        [
            Edit::BackgroundOpacity((back_alpha - 5).max(0)),
            Edit::BackgroundOpacity((back_alpha + 5).min(100)),
        ],
        cx,
    ))
    .child(toggle(
        "caption-outline",
        text("compose_player_outline", "Outline"),
        style.outline_enabled,
        Edit::Outline,
        cx,
    ))
    .when(style.outline_enabled, |card| {
        card.child(swatches(
            "caption-outline-color",
            text("compose_player_outline_color", "Outline Color"),
            &style.outline_color,
            Edit::OutlineColor,
            cx,
        ))
    })
    .child(toggle(
        "caption-shadow",
        text("subtitle_shadow", "Drop shadow"),
        look.shadow_enabled,
        Edit::Shadow,
        cx,
    ))
    .when(look.shadow_enabled, |card| {
        card.child(steps(
            "caption-shadow-opacity",
            text("subtitle_shadow_opacity", "Shadow opacity"),
            format!("{}%", look.shadow_opacity),
            [Edit::ShadowOpacity(-5), Edit::ShadowOpacity(5)],
            cx,
        ))
        .child(steps(
            "caption-shadow-size",
            text("subtitle_shadow_size", "Shadow size"),
            look.shadow_size.to_string(),
            [Edit::ShadowSize(-1), Edit::ShadowSize(1)],
            cx,
        ))
    })
    .child(steps(
        "caption-offset",
        text("compose_player_bottom_offset", "Bottom Offset"),
        style.bottom_offset.to_string(),
        [Edit::BottomOffset(-5), Edit::BottomOffset(5)],
        cx,
    ))
}

fn toggle(id: &'static str, name: &'static str, on: bool, change: Edit, cx: &Context<Player>) -> Div {
    let state = if on {
        crate::locale::tr(cx, "compose_action_on", "On")
    } else {
        crate::locale::tr(cx, "compose_action_off", "Off")
    };
    section(name, cx).child(panel_button(id, name, state, on, cx, move |v, cx| {
        v.style_captions(change, cx)
    }))
}

fn steps(
    id: &'static str,
    name: &'static str,
    value: String,
    [less, more]: [Edit; 2],
    cx: &Context<Player>,
) -> Div {
    section(name, cx).child(stepper(
        id,
        name,
        value,
        cx,
        move |v, cx| v.style_captions(less, cx),
        move |v, cx| v.style_captions(more, cx),
    ))
}

fn swatches(
    id: &'static str,
    name: &'static str,
    color: &str,
    change: fn(usize) -> Edit,
    cx: &Context<Player>,
) -> Div {
    let selected = rgb_of(color);
    let ink = Ink::of(cx);
    let (side, focus) = (ink.size(32., 38.), ink.focus);
    section(name, cx).child(
        div()
            .flex()
            .flex_wrap()
            .gap(px(ink.size(8., 10.)))
            .children(COLOR_SWATCHES.iter().enumerate().map(|(index, swatch)| {
                let fill = rgb_of(swatch);
                div()
                    .id((id, index))
                    .role(Role::Button)
                    .aria_label(format!("{name} {}", index + 1))
                    .tab_stop(true)
                    .cursor_pointer()
                    .size(px(side))
                    .flex_none()
                    .rounded_full()
                    .border_2()
                    .border_color(if fill == selected {
                        rgb(0xffffff)
                    } else {
                        rgba(0xffffff38)
                    })
                    .focus_visible(move |swatch| swatch.border_color(rgb(focus)))
                    .bg(rgb(fill))
                    .on_click(cx.listener(move |v, _, _, cx| {
                        cx.stop_propagation();
                        v.style_captions(change(index), cx)
                    }))
            })),
    )
}

/// `.stepper`: two round buttons around the value.
fn stepper(
    id: &'static str,
    name: &'static str,
    value: String,
    cx: &Context<Player>,
    less: impl Fn(&mut Player, &mut Context<Player>) + 'static,
    more: impl Fn(&mut Player, &mut Context<Player>) + 'static,
) -> Div {
    let ink = Ink::of(cx);
    let focus = ink.focus;
    let step = |side: usize, sign: &'static str| {
        div()
            .id((id, side))
            .role(Role::Button)
            .aria_label(format!("{name} {sign}"))
            .tab_stop(true)
            .cursor_pointer()
            .size(px(ink.size(40., 46.)))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(ink.size(12., 14.)))
            .border_1()
            .border_color(rgba(0))
            .bg(rgba(0xffffff14))
            .hover(|step| step.bg(rgba(0xffffff21)))
            .focus_visible(move |step| step.border_color(rgb(focus)))
            .text_size(px(20.))
            .line_height(px(20.))
            .font_weight(FontWeight::SEMIBOLD)
            .child(sign)
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(ink.size(8., 10.)))
        .child(step(0, "−").on_click(cx.listener(move |v, _, _, cx| {
            cx.stop_propagation();
            less(v, cx);
            v.interact(cx)
        })))
        .child(
            div()
                .min_w(px(ink.size(84., 98.)))
                .px(px(ink.size(12., 14.)))
                .py(px(ink.size(10., 12.)))
                .rounded(px(ink.size(12., 14.)))
                .bg(rgba(0xffffff0f))
                .text_center()
                .text_size(px(ink.size(14., 16.)))
                .line_height(px(ink.size(20., 22.)))
                .font_weight(FontWeight::MEDIUM)
                .child(value),
        )
        .child(step(1, "+").on_click(cx.listener(move |v, _, _, cx| {
            cx.stop_propagation();
            more(v, cx);
            v.interact(cx)
        })))
}

/// `.panel-button`, filled while what it switches is on.
pub(crate) fn panel_button(
    id: &'static str,
    name: &'static str,
    text: &'static str,
    on: bool,
    cx: &Context<Player>,
    action: impl Fn(&mut Player, &mut Context<Player>) + 'static,
) -> Stateful<Div> {
    panel_button_named(id, name.into(), text.into(), on, cx, action)
}
fn panel_button_named(
    id: impl Into<gpui::ElementId>,
    name: SharedString,
    text: SharedString,
    on: bool,
    cx: &Context<Player>,
    action: impl Fn(&mut Player, &mut Context<Player>) + 'static,
) -> Stateful<Div> {
    let ink = Ink::of(cx);
    let (focus, strong) = (ink.focus, ink.strong);
    let button = div()
        .id(id)
        .role(Role::Button)
        .aria_label(name)
        .tab_stop(true)
        .cursor_pointer()
        .flex_none()
        .min_h(px(40.))
        .px(px(16.))
        .flex()
        .items_center()
        .rounded(px(12.))
        .border_1()
        .border_color(rgb(ink.border))
        .focus_visible(move |button| button.border_color(rgb(focus)))
        .text_size(px(14.))
        .line_height(px(17.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(text)
        .on_click(cx.listener(move |v, _, _, cx| {
            cx.stop_propagation();
            action(v, cx);
            v.interact(cx)
        }));
    if on {
        button
            .bg(rgb(ink.accent))
            .text_color(rgb(ink.on_accent))
            .hover(move |button| button.bg(rgb(strong)))
    } else {
        button
            .bg(rgb(ink.card))
            .text_color(rgb(ink.secondary))
            .hover(|button| button.bg(rgba(0xffffff21)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn style_buttons_keep_the_release_steps_and_limits() {
        let mut style = SubtitleStyleState::default();
        edit(&mut style, Edit::FontSize(-2));
        edit(&mut style, Edit::BottomOffset(-5));
        assert_eq!((style.font_size_sp, style.bottom_offset), (16, 15));
        for _ in 0..40 {
            edit(&mut style, Edit::FontSize(2));
            edit(&mut style, Edit::BottomOffset(-5));
            edit(&mut style, Edit::ShadowSize(-1));
            edit(&mut style, Edit::ShadowOpacity(5));
        }
        assert_eq!((style.font_size_sp, style.bottom_offset), (FONT_SIZE_MAX_SP, 0));
        assert_eq!(
            (style.appearance.shadow_size, style.appearance.shadow_opacity),
            (1, 100)
        );
        // A colour keeps the opacity, and the opacity keeps the colour.
        edit(&mut style, Edit::TextOpacity(50));
        edit(&mut style, Edit::TextColor(1));
        assert_eq!(
            (percent(&style.text_color), rgb_of(&style.text_color)),
            (50, 0xffd700)
        );
        edit(&mut style, Edit::BackgroundColor(3));
        assert_eq!(percent(&style.background_color), 0, "still transparent");
        edit(&mut style, Edit::BackgroundOpacity(35));
        assert_eq!(
            (percent(&style.background_color), rgb_of(&style.background_color)),
            (35, 0xff5c5c)
        );
        edit(&mut style, Edit::Reset);
        assert_eq!(style, SubtitleStyleState::default());
    }
}
