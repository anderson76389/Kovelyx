//! Native player transport controls.
pub(crate) mod caption_style;
pub(crate) mod ink;
mod panels;
mod rails;
pub(crate) use ink::Ink;
pub(crate) use rails::Opened;
#[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
pub(crate) use rails::track_fixture_bounds;

use std::{cell::Cell, rc::Rc, time::Duration};

use gpui::{
    AnimationExt as _, Bounds, ClickEvent, Div, FontWeight, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ObjectFit, Pixels, Point, Role, Stateful, Window, canvas, div, img, linear_color_stop,
    linear_gradient, prelude::*, px, relative, rgb, rgba, svg,
};
use nuvio_core::{AppTheme, theme};

use crate::{
    Command, Panel, Player,
    desktop::{lines::Lines as _, motion},
};

#[derive(Clone, Copy)]
pub(crate) struct Metrics {
    pub(crate) pad: f32,
    pub(crate) bottom: f32,
    title: f32,
    /// The episode's line and the source's.
    episode: f32,
    meta: f32,
    header: f32,
    header_icon: f32,
}

pub(crate) fn metrics(width: f32) -> Metrics {
    let [pad, bottom, title, header, header_icon] = match width {
        w if w >= 1440. => [28., 28., 28., 44., 26.],
        w if w >= 1024. => [24., 24., 24., 42., 24.],
        w if w >= 768. => [20., 20., 22., 38., 22.],
        _ => [20., 16., 18., 38., 22.],
    };
    let (episode, meta) = match width {
        w if w >= 1440. => (16., 14.),
        w if w >= 1024. => (15., 13.),
        _ => (14., 12.),
    };
    Metrics {
        pad,
        bottom,
        title,
        episode,
        meta,
        header,
        header_icon,
    }
}

// controls.css switches the action row separately from its 768px typography breakpoint.
const DESKTOP: f32 = 761.;
const THUMB: f32 = 22.;

fn clock(ms: i64, duration: i64, remaining: bool) -> String {
    if remaining {
        let extra = if ms % 1000 == 0 { 0 } else { 1000 };
        format!("-{}", time(duration.saturating_sub(ms).saturating_add(extra)))
    } else {
        format!("{} / {}", time(ms), time(duration))
    }
}

fn time(ms: i64) -> String {
    let seconds = ms.max(0) / 1000;
    let (h, m, s) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

fn position(x: f32, width: f32, duration_ms: i64) -> i64 {
    let pad = metrics(width).pad;
    let fraction = ((x - pad) / (width - 2. * pad).max(1.)).clamp(0., 1.);
    (fraction as f64 * duration_ms.max(0) as f64).round() as i64
}

fn volume_at(x: f32, left: f32, width: f32) -> f64 {
    // A range input moves the thumb center between the two inner radii.
    2. * f64::from(((x - left - THUMB / 2.) / (width - THUMB)).clamp(0., 1.))
}

fn row() -> Div {
    div().flex().items_center()
}

fn button(
    id: &'static str,
    label: &'static str,
    cx: &Context<Player>,
    handler: impl Fn(&mut Player, &mut Window, &mut Context<Player>) + 'static,
) -> Stateful<Div> {
    row()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .occlude()
        .cursor_pointer()
        .flex_none()
        .justify_center()
        .rounded_full()
        .when(
            !matches!(id, "open" | "playback" | "error-back" | "unlock"),
            |b| b.hover(|s| s.bg(rgba(0xffffff29))),
        )
        .active(|s| s.opacity(0.7))
        .on_click(cx.listener(move |view, _: &ClickEvent, window, cx| {
            cx.stop_propagation();
            view.interact(cx);
            handler(view, window, cx);
        }))
}

pub(crate) fn icon(name: &'static str, size: f32) -> gpui::Svg {
    // GPUI only paints a monochrome SVG when the element has an explicit tint.
    svg()
        .path(name)
        .size(px(size))
        .flex_none()
        .text_color(rgb(0xffffff))
}

/// `--theme-accent-gradient`, for a palette that has one: from its first colour to its last.
fn two_ends(ink: &Ink) -> Option<gpui::Background> {
    let (first, last) = (ink.gradient.first()?, ink.gradient.last()?);
    let stop = |color: u32, at| linear_color_stop(rgb(color), at);
    Some(linear_gradient(90., stop(*first, 0.), stop(*last, 1.)))
}

fn gradient(top: bool) -> Div {
    let strip = div().absolute().left_0().right_0().bg(linear_gradient(
        if top { 180. } else { 0. },
        linear_color_stop(rgba(0x000000b3), 0.),
        linear_color_stop(rgba(0x00000000), 1.),
    ));
    if top {
        strip.top_0().h(px(160.))
    } else {
        strip.bottom_0().h(px(220.))
    }
}

/// `isControlsSurfaceEvent`: from the top down to the header's buttons, from the seek bar down, and on
/// the texts between, a click is for the controls and not for the picture.
fn controls_ground(
    at: Point<Pixels>,
    header: Bounds<Pixels>,
    seek: Bounds<Pixels>,
    texts: &[Bounds<Pixels>],
) -> bool {
    let there = |area: Bounds<Pixels>| !area.is_empty();
    there(header) && at.y <= header.bottom() + px(10.)
        || there(seek) && at.y >= seek.top() - px(6.)
        || texts.iter().any(|text| text.contains(&at))
}

impl Player {
    pub(crate) fn on_controls_ground(&self, at: Point<Pixels>) -> bool {
        let header = self.control_areas[0].get();
        controls_ground(at, header, self.seek_area.get(), &self.text_areas.borrow())
    }

    /// Notes where a text of the player is, as the last thing in it.
    fn text_area(&self) -> gpui::Canvas<()> {
        let texts = self.text_areas.clone();
        canvas(
            move |bounds, _, _| texts.borrow_mut().push(bounds),
            |_, (), _, _| {},
        )
        .absolute()
        .inset_0()
    }

    /// `PipPlaceholder.svelte`: what the main window has while the video is in the floating one.
    fn floating_elsewhere(&self, cx: &Context<Self>) -> Div {
        let palette = theme::palette_for(AppTheme::default(), &Default::default());
        let (accent, strong, on_accent) = self.desktop.as_ref().map_or(
            (
                palette.secondary.to_rgb_u32(),
                palette.secondary_variant.to_rgb_u32(),
                palette.on_secondary.to_rgb_u32(),
            ),
            crate::desktop::accent_colors,
        );
        let label = crate::locale::tr(cx, "compose_player_pip_restore", "Restore to Main Player");
        div()
            .absolute()
            .inset_0()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .p(px(24.))
            .bg(rgb(0x000000))
            .child(
                div()
                    .text_color(rgb(0xffffff))
                    .text_size(px(16.))
                    .line_height(px(20.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_center()
                    .child(crate::locale::tr(
                        cx,
                        "compose_player_pip_placeholder_title",
                        "Video playing in Picture-in-Picture",
                    )),
            )
            .child(
                button("open", label, cx, |view, _, cx| view.close_pip(cx))
                    .mt(px(12.))
                    .min_h(px(40.))
                    .px(px(24.))
                    .py(px(8.))
                    .bg(rgb(accent))
                    .hover(|s| s.bg(rgb(strong)))
                    .text_color(rgb(on_accent))
                    .text_size(px(14.))
                    .line_height(px(18.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(label),
            )
    }

    fn landing(&self, cx: &Context<Self>) -> Div {
        let palette = theme::palette_for(AppTheme::default(), &Default::default());
        let message = self
            .landing_notice
            .unwrap_or("Drop a video here or choose a file to play.");
        let label = "Open video";
        row()
            .size_full()
            .flex_col()
            .justify_center()
            .gap(px(20.))
            .bg(rgb(palette.background.to_rgb_u32()))
            .child(crate::assets::wordmark(
                cx,
                self.desktop.as_ref().map(|d| d.brand_theme()).unwrap_or_default(),
                57.,
            ))
            .child(
                div()
                    .text_color(rgb(theme::TEXT_SECONDARY.to_rgb_u32()))
                    .text_sm()
                    .child(message),
            )
            .child(
                button("open", label, cx, move |view, _, cx| view.pick(cx))
                    .px(px(20.))
                    .py(px(12.))
                    .gap(px(8.))
                    .bg(rgb(palette.secondary.to_rgb_u32()))
                    .hover(|s| s.bg(rgb(palette.secondary_variant.to_rgb_u32())))
                    .text_color(rgb(palette.on_secondary.to_rgb_u32()))
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(icon("icon-play", 16.).text_color(rgb(palette.on_secondary.to_rgb_u32())))
                    .child(label),
            )
    }

    // controls.css: playback-error, playback-error-content, -title, -message, -action.
    // The full-window surface is modal; a stale frame may remain dimly visible,
    // just as it does behind the release overlay. Never show the original locator.
    fn playback_error(&self, message: String, width: f32, cx: &Context<Self>) -> Div {
        let heading = (width * 0.04).clamp(32., 42.);
        let available = (width - 64.).max(0.);
        let back = crate::locale::tr(cx, "compose_player_go_back", "Go back");
        div()
            .absolute()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x000000e6))
            .child(
                div()
                    .w(px(available.min(560.)))
                    .flex()
                    .flex_col()
                    .items_center()
                    .text_center()
                    .gap(px(16.))
                    .child(
                        div()
                            .text_size(px(heading))
                            .line_height(px(heading * 1.1))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(0xffffff))
                            .child(crate::locale::tr(
                                cx,
                                "compose_player_playback_error",
                                "Playback error",
                            )),
                    )
                    .child(
                        div()
                            .max_w_full()
                            .text_size(px(18.))
                            .line_height(px(24.))
                            .text_color(rgba(0xffffffb8))
                            .line_clamp(4)
                            .child(message),
                    )
                    .child(
                        button("error-back", back, cx, |view, _, cx| view.dismiss_player(cx))
                            .w(px(available.clamp(180., 260.)))
                            .h(px(48.))
                            .mt(px(4.))
                            .rounded(px(12.))
                            .bg(rgb(0xf5f5f5))
                            .hover(|s| s.bg(rgb(0xffffff)))
                            .text_color(rgb(0x0d0d0d))
                            .text_size(px(18.))
                            .line_height(px(24.))
                            .font_weight(FontWeight::BOLD)
                            .child(back),
                    ),
            )
    }

    fn header(&self, m: Metrics, window: &Window, cx: &Context<Self>) -> Div {
        let full = window.is_fullscreen();
        let close = crate::locale::tr(cx, "compose_player_close", "Close player");
        let inset = if self.pip.is_some() { 10. } else { 0. };
        let circle = |item: Stateful<Div>, glyph| {
            item.size(px(m.header))
                .bg(rgba(0x00000059))
                .child(icon(glyph, m.header_icon))
        };
        row()
            .absolute()
            .top(px(m.bottom + inset))
            .right(px(m.pad + inset))
            .gap(px(10.))
            .when(self.pip.is_some(), |row| {
                let label = crate::locale::tr(cx, "compose_player_lock_controls", "Lock player controls");
                row.child(circle(
                    button("lock", label, cx, |view, _, _| view.pip_locked = true),
                    "icon-lock",
                ))
            })
            .when(self.pip.is_none() && self.can_submit_segments(), |row| {
                let label = crate::locale::tr(cx, "submit_intro_action", "Submit Intro");
                row.child(circle(
                    button("submit-segment", label, cx, |v, _, cx| v.show_submission(cx)),
                    "icon-flag",
                ))
            })
            .when_some(
                self.party_offered().filter(|_| self.pip.is_none()),
                |row, active| {
                    let label = crate::locale::tr(cx, "party_title", "Watch party");
                    let item = button("party", label, cx, |v, _, cx| v.toggle_party_panel(cx));
                    let color = if active { Ink::of(cx).accent } else { 0xffffff };
                    let glyph = icon("icon-party", m.header_icon).text_color(rgb(color));
                    row.child(item.size(px(m.header)).bg(rgba(0x00000059)).child(glyph))
                },
            )
            .when(self.pip.is_none() && self.can_leave_for_other_player(), |row| {
                let label = crate::locale::tr(cx, "streams_open_external_player", "Open in external player");
                row.child(circle(
                    button("external", label, cx, |v, _, cx| v.leave_for_other_player(cx)),
                    "icon-external",
                ))
            })
            // The opening screen keeps only the two after it.
            .when(self.output.picture().is_some() || self.pip.is_some(), |row| {
                let label = crate::locale::tr(cx, "compose_player_picture_in_picture", "Picture in picture");
                row.child(circle(
                    button("pip", label, cx, |v, window, cx| v.toggle_pip(window, cx)),
                    "icon-pip",
                ))
            })
            .when(self.pip.is_none(), |row| {
                row.child(circle(
                    button(
                        "full",
                        if full {
                            "Exit fullscreen"
                        } else {
                            "Enter fullscreen"
                        },
                        cx,
                        |v, win, cx| v.embedded_fullscreen(win, cx),
                    ),
                    if full {
                        "icon-fullscreen-exit"
                    } else {
                        "icon-fullscreen"
                    },
                ))
                .child(circle(
                    button("close", close, cx, |v, _, cx| v.dismiss_player(cx)),
                    "icon-close",
                ))
            })
    }

    /// `bufferingStatus`, a little above the middle.
    fn buffering(&self, width: f32, cx: &Context<Self>) -> Div {
        let (lift, size) = match width {
            w if w >= 1440. => (24., 44.),
            w if w >= 1024. => (18., 42.),
            w if w >= 768. => (14., 38.),
            _ => (10., 34.),
        };
        let color = rgb(Ink::of(cx).accent);
        row()
            .absolute()
            .inset_0()
            .justify_center()
            .pb(px(2. * lift))
            .child(crate::desktop::loading_indicator(color, "buffering", size))
    }

    fn play_button(&self) -> (&'static str, &'static str) {
        let state = &self.output.playback;
        if state.paused || state.ended {
            ("icon-play", "Play")
        } else {
            ("icon-pause", "Pause")
        }
    }

    fn timeline(&self, cx: &Context<Self>) -> Stateful<Div> {
        let state = &self.output.playback;
        let current = self.scrub_ms.unwrap_or(state.position_ms);
        let fraction = |ms: i64| (ms as f32 / state.duration_ms.max(1) as f32).clamp(0., 1.);
        let ink = Ink::of(cx);
        let fill = |ms, color: gpui::Rgba| {
            div()
                .absolute()
                .h_full()
                .w(relative(fraction(ms)))
                .rounded_tl(px(5.))
                .rounded_bl(px(5.))
                // GPUI does not clip it to the corners of the track.
                .when(fraction(ms) >= 0.996, |fill| fill.rounded_full())
                .bg(color)
        };
        let area = self.seek_area.clone();
        div()
            .id("seek")
            .overflow_hidden()
            .occlude()
            .w_full()
            .h(px(10.))
            .rounded_full()
            .relative()
            .bg(rgba(0xffffff4d))
            .cursor_pointer()
            .role(Role::Slider)
            .aria_label("Seek")
            .aria_numeric_value(current as f64)
            .aria_min_numeric_value(0.)
            .aria_max_numeric_value(state.duration_ms.max(0) as f64)
            .child(
                canvas(move |bounds, _, _| area.set(bounds), |_, (), _, _| {})
                    .absolute()
                    .inset_0(),
            )
            .child(fill(state.buffered_position_ms, ink::alpha(ink.accent, 0.35)))
            .child(fill(current, rgb(ink.accent)).when_some(two_ends(ink), |fill, colors| fill.bg(colors)))
            .when(self.pip.is_none() && self.has_playback_chapters(), |line| {
                line.children(self.output.chapters.iter().filter_map(|chapter| {
                    let at = fraction(chapter.start_ms);
                    (0. < at && at < 1.).then(|| {
                        div()
                            .absolute()
                            .left(relative(at))
                            .top_0()
                            .h_full()
                            .w(px(2.))
                            .ml(px(-1.))
                            .bg(rgba(0x00000099))
                    })
                }))
            })
            .on_scroll(cx.listener(|v, e, _, cx| {
                cx.stop_propagation();
                v.wheel(e, true, cx)
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|view, e: &MouseDownEvent, window, cx| {
                    let duration = view.output.playback.duration_ms;
                    if duration > 0 {
                        view.scrub_ms = Some(position(
                            e.position.x.into(),
                            window.viewport_size().width.into(),
                            duration,
                        ));
                        view.interact(cx);
                    }
                }),
            )
    }

    fn actions(&self, width: f32, cx: &Context<Self>) -> Div {
        let pip = self.pip.is_some();
        let wide = width >= DESKTOP;
        let (glyph, action) = self.play_button();
        let fit = match self.resize_mode {
            nuvio_core::ResizeMode::Fit => crate::locale::tr(cx, "compose_player_resize_fit", "Fit"),
            nuvio_core::ResizeMode::Zoom => crate::locale::tr(cx, "compose_player_resize_zoom", "Zoom"),
            nuvio_core::ResizeMode::Fill => crate::locale::tr(cx, "compose_player_resize_fill", "Fill"),
            nuvio_core::ResizeMode::Stretch => {
                crate::locale::tr(cx, "compose_player_resize_stretch", "Stretch")
            }
        };
        let speed = format!("{}x", self.output.playback.speed);
        let text = |key, fallback: &'static str| crate::locale::tr(cx, key, fallback);
        let (speed_label, subs, audio) = (
            text("compose_player_speed", "Playback speed"),
            text("compose_player_subs", "Subs"),
            text("compose_player_audio", "Audio"),
        );
        let action = match action {
            "Play" => text("detail_btn_play", "Play"),
            "Pause" => text("compose_action_pause", "Pause"),
            other => other,
        };
        let (chapters, info) = (
            text("compose_player_chapters", "Chapters"),
            text("cd_stream_info", "Stream info"),
        );
        let ink = Ink::of(cx);
        let strong = ink.strong;
        let item = |button: Stateful<Div>, glyph, label: String, primary: bool| {
            let color = if primary { ink.on_accent } else { 0xffffff };
            let size = if wide { 24. } else { 18. };
            let button = button
                .text_color(rgb(color))
                .child(icon(glyph, size).text_color(rgb(color)));
            if pip {
                button.size(px(40.))
            } else if wide {
                button.size(px(48.))
            } else if width < 600. {
                // Keep all five actions usable below the minimum width of the reference pill.
                button.w(px(36.)).h(px(42.))
            } else {
                button
                    .flex_shrink(1.)
                    .min_w_0()
                    .h(px(42.))
                    .px(px(12.))
                    .gap(px(8.))
                    // CSS clips a leading character rather than replacing it with
                    // only an ellipsis. Keep short native labels (e.g. "1x") at
                    // their intrinsic minimum; a synthetic minimum redistributes
                    // width from the neighbouring buttons in a shrinking row.
                    .child(if label.chars().count() > 2 {
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .child(div().min_w(px(16.)).truncate().child(label))
                    } else {
                        div().min_w_0().truncate().child(label)
                    })
            }
        };
        row()
            .min_w_0()
            .when(wide, |row| row.gap(px(10.)))
            .when(!wide, |row| {
                row.px(px(4.))
                    .py(px(2.))
                    .rounded(px(24.))
                    .border_1()
                    .border_color(rgba(0xffffff33))
                    .bg(rgba(0x00000080))
                    .overflow_hidden()
            })
            .text_size(px(12.))
            .line_height(px(14.4))
            .font_weight(FontWeight::NORMAL)
            .child(item(
                button("playback", action, cx, |v, _, _| v.send(Command::Toggle))
                    .bg(rgb(ink.accent))
                    .hover(move |s| s.bg(rgb(strong))),
                glyph,
                action.into(),
                true,
            ))
            .when(!pip && self.next_episode_ready(), |row| {
                let next = text("player_next_episode", "Next Episode");
                row.child(item(
                    button("next-episode", next, cx, |v, _, cx| v.play_next_episode(cx)),
                    "icon-skip-next",
                    next.into(),
                    false,
                ))
            })
            .when(!pip, |row| {
                row.child(item(
                    button("fit", fit, cx, |v, _, cx| v.cycle_resize_mode(cx)),
                    "icon-aspect",
                    fit.into(),
                    false,
                ))
                .child(item(
                    button("speed", speed_label, cx, |v, _, _| v.toggle_panel(Panel::Speed)),
                    "icon-speed",
                    speed,
                    false,
                ))
            })
            .child(item(
                button("subs", subs, cx, |v, _, _| v.toggle_panel(Panel::Subtitles)),
                "icon-subs",
                subs.into(),
                false,
            ))
            .child(item(
                button("audio", audio, cx, |v, _, _| v.toggle_panel(Panel::Audio)),
                "icon-audio",
                audio.into(),
                false,
            ))
            .when(!pip && self.integrated_playback(), |row| {
                let sources = text("compose_player_sources", "Sources");
                row.child(item(
                    button("playback-source-drawer", sources, cx, |v, _, cx| {
                        v.show_playback_sources(cx)
                    }),
                    "icon-source",
                    sources.into(),
                    false,
                ))
            })
            .when(!pip && self.can_show_episodes(), |row| {
                let episodes = text("compose_player_episodes", "Episodes");
                row.child(item(
                    button("playback-episodes-drawer", episodes, cx, |v, _, _| {
                        v.show_playback_episodes()
                    }),
                    "icon-episodes",
                    episodes.into(),
                    false,
                ))
            })
            .when(!pip && self.has_playback_chapters(), |row| {
                row.child(item(
                    button("chapters", chapters, cx, |v, _, _| {
                        v.toggle_panel(Panel::Chapters)
                    }),
                    "icon-chapters",
                    chapters.into(),
                    false,
                ))
            })
            .when(wide, |row| {
                row.child(item(
                    button("info", info, cx, |v, _, _| v.toggle_panel(Panel::Info)),
                    "icon-info",
                    info.into(),
                    false,
                ))
            })
    }

    fn volume_slider(&self, width: f32, cx: &Context<Self>) -> Stateful<Div> {
        let level = self
            .volume_drag
            .map_or(self.output.playback.volume_level, |(_, _, level)| level);
        let ink = Ink::of(cx);
        let left = Rc::new(Cell::new(0.));
        let fraction = level as f32 / 2.;
        let track = div()
            .relative()
            .w_full()
            .h(px(6.))
            .rounded_full()
            .overflow_hidden()
            .bg(rgba(0xffffff42))
            .child(
                div()
                    .absolute()
                    .h_full()
                    .w(relative(fraction))
                    .rounded_tl(px(3.))
                    .rounded_bl(px(3.))
                    .bg(rgb(ink.accent))
                    .when_some(two_ends(ink), |fill, colors| fill.bg(colors)),
            )
            .child(
                div()
                    .absolute()
                    .right_0()
                    .h_full()
                    .w(relative(0.5))
                    .rounded_tr(px(3.))
                    .rounded_br(px(3.))
                    .bg(linear_gradient(
                        90.,
                        linear_color_stop(rgba(0xe0bd5500), 0.),
                        linear_color_stop(rgba(0xe0bd5575), 0.4),
                    )),
            )
            .child(
                div()
                    .absolute()
                    .right_0()
                    .h_full()
                    .w(relative(0.3))
                    .rounded_tr(px(3.))
                    .rounded_br(px(3.))
                    .bg(linear_gradient(
                        90.,
                        linear_color_stop(rgba(0xffad3200), 0.),
                        linear_color_stop(rgba(0xff4d4dff), 1.),
                    )),
            );
        row()
            .on_children_prepainted({
                let left = left.clone();
                move |bounds, _, _| left.set(bounds[0].origin.x.into())
            })
            .id("volume")
            .relative()
            .occlude()
            .cursor_pointer()
            .flex_none()
            .w(px(width))
            .h(px(24.))
            .role(Role::Slider)
            .aria_label("Volume")
            .aria_numeric_value(level * 100.)
            .aria_min_numeric_value(0.)
            .aria_max_numeric_value(200.)
            .child(track)
            .child(
                div()
                    .absolute()
                    .left(px((width - THUMB) * fraction))
                    .top(px(1.))
                    .size(px(THUMB))
                    .rounded_full()
                    .bg(rgb(0xffffff)),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |view, event: &MouseDownEvent, _, cx| {
                    view.drag_volume(event.position.x.into(), left.get(), width, cx);
                    view.interact(cx);
                }),
            )
    }

    fn progress(&self, m: Metrics, width: f32, height: f32, cx: &Context<Self>) -> Div {
        self.text_areas.borrow_mut().clear();
        let state = &self.output.playback;
        let label = clock(
            self.scrub_ms.unwrap_or(state.position_ms),
            state.duration_ms,
            self.remaining,
        );
        let muted = state.volume_level == 0.;
        let text = |key, fallback: &'static str| crate::locale::tr(cx, key, fallback);
        let wide = width >= DESKTOP;
        let pip = self.pip.is_some();
        let slider = if pip {
            76.
        } else if wide {
            150.
        } else {
            144.
        };
        let show_slider = (pip && width >= 440.) || (!pip && width >= 600.);
        let gap = if pip {
            8.
        } else if wide {
            18.
        } else {
            16.
        };
        let clock_size = if wide { 18. } else { 12. };
        // Equivalent painted tabular widths in Chromium and the native text
        // shaper; retain the exact CSS line box for the row and its hit target.
        let clock_font = if cfg!(target_os = "linux") {
            if wide { 17.7 } else { 11.5 }
        } else {
            clock_size
        };
        let volume_size = if wide { 34. } else { 30. };
        div()
            .absolute()
            .left(px(m.pad))
            .right(px(m.pad))
            .bottom(px(m.bottom))
            .when(height > 210. && !pip, |progress| {
                progress.child(
                    div()
                        .relative()
                        .children(self.note_heading())
                        .child(
                            div().flex().child(
                                div()
                                    .max_w(px(760.))
                                    .whole(m.title, m.title * 1.16)
                                    .relative()
                                    .top(px(-1.))
                                    .font_weight(FontWeight::BOLD)
                                    .line_clamp(2)
                                    .child(self.title.clone())
                                    .child(self.text_area()),
                            ),
                        )
                        .children(
                            self.playing_lines(m.episode, m.meta, cx)
                                .into_iter()
                                .map(|line| div().flex().child(line.relative().child(self.text_area()))),
                        )
                        .child(div().h(px(10.))),
                )
            })
            .child(self.timeline(cx))
            .child(
                row()
                    .mt(px(16.))
                    .justify_between()
                    .gap(px(if pip {
                        8.
                    } else if wide {
                        18.
                    } else {
                        24.
                    }))
                    .child(self.actions(width, cx))
                    .child(
                        row()
                            .flex_none()
                            .gap(px(gap))
                            .child(
                                row()
                                    .gap(px(10.))
                                    .child(
                                        button(
                                            "mute",
                                            if muted {
                                                text("compose_player_unmute", "Unmute")
                                            } else {
                                                text("compose_player_mute", "Mute")
                                            },
                                            cx,
                                            |v, _, cx| v.mute(cx),
                                        )
                                        .size(px(if wide { 48. } else { 42. }))
                                        .m(px(if wide { -7. } else { -6. }))
                                        .pr(px(2.))
                                        .child(icon(
                                            if muted { "icon-volume-muted" } else { "icon-volume" },
                                            volume_size,
                                        )),
                                    )
                                    .when(show_slider, |row| row.child(self.volume_slider(slider, cx))),
                            )
                            .child(
                                div()
                                    .id("clock")
                                    .role(Role::Button)
                                    .aria_label(if self.remaining {
                                        crate::locale::tr(
                                            cx,
                                            "compose_player_show_elapsed_time",
                                            "Show elapsed time",
                                        )
                                    } else {
                                        crate::locale::tr(
                                            cx,
                                            "compose_player_show_remaining_time",
                                            "Show remaining time",
                                        )
                                    })
                                    .occlude()
                                    .cursor_pointer()
                                    .text_size(px(clock_font))
                                    .line_height(px(clock_size))
                                    .font_features(gpui::FontFeatures(std::sync::Arc::new(vec![(
                                        "tnum".into(),
                                        1,
                                    )])))
                                    .font_weight(FontWeight::NORMAL)
                                    .whitespace_nowrap()
                                    .child(label)
                                    .on_click(cx.listener(|view, _, _, cx| {
                                        view.remaining = !view.remaining;
                                        view.interact(cx);
                                    })),
                            ),
                    ),
            )
    }

    /// The sound follows the thumb, one point at a time.
    fn drag_volume(&mut self, x: f32, left: f32, width: f32, cx: &mut Context<Self>) {
        let level = (volume_at(x, left, width) * 100.).round() / 100.;
        if self
            .volume_drag
            .replace((left, width, level))
            .map(|(_, _, last)| last)
            != Some(level)
        {
            self.set_volume(level, cx);
        }
    }

    fn pointer_move(&mut self, e: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.hold_speed_motion(e, window);
        self.drag_next_card(e, cx);
        if let Some(from) = self.pip_press {
            let moved = |a: gpui::Pixels, b: gpui::Pixels| f32::from(a - b).abs() > 6.;
            if e.pressed_button != Some(MouseButton::Left) {
                self.pip_press = None;
            } else if moved(e.position.x, from.x) || moved(e.position.y, from.y) {
                self.pip_press = None;
                crate::floating::drag(window);
            }
        }
        if let Some((left, width, _)) = self.volume_drag {
            if e.pressed_button == Some(MouseButton::Left) {
                self.drag_volume(e.position.x.into(), left, width, cx);
            } else {
                self.volume_drag = None;
            }
        }
        if self.scrub_ms.is_some() {
            self.scrub_ms = (e.pressed_button == Some(MouseButton::Left)).then(|| {
                position(
                    e.position.x.into(),
                    window.viewport_size().width.into(),
                    self.output.playback.duration_ms,
                )
            });
        }
        self.interact(cx);
    }

    /// A press on the floating picture: its edges resize the window, and the rest moves it once
    /// the pointer goes on.
    fn press_floating(&mut self, e: &MouseDownEvent, _window: &mut Window, _: &mut Context<Self>) {
        #[cfg(not(windows))]
        if !self.pip_locked
            && let Some(edge) = crate::floating::edge(e.position, _window.viewport_size())
        {
            _window.start_window_resize(edge);
            return;
        }
        self.pip_press = Some(e.position);
    }

    fn release(&mut self, e: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel_hold_speed();
        self.drop_next_card(window, cx);
        self.pip_press = None;
        if let Some((left, width, _)) = self.volume_drag {
            self.drag_volume(e.position.x.into(), left, width, cx);
            self.volume_drag = None;
            self.interact(cx);
        }
        if self.scrub_ms.take().is_some() {
            let at = position(
                e.position.x.into(),
                window.viewport_size().width.into(),
                self.output.playback.duration_ms,
            );
            self.send(Command::SeekTo(at));
            self.interact(cx);
        }
    }
}

impl Render for Player {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = self.content(window, cx);
        crate::title_bar::around(content, window, cx)
    }
}

impl Player {
    fn content(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let window_id = window.window_handle().window_id();
        let is_main = self.main_window.window_id() == window_id;
        if is_main {
            crate::desktop::frame_clock::begin();
        }
        let is_current_child = self.pip.is_some_and(|handle| handle.window_id() == window_id);
        if !is_main && (!is_current_child || self.closing_pip || self.commands.is_none()) {
            // GPUI may draw a closing or superseded window once more. Never
            // render the app shell or share the decoder viewport with it.
            return div().id("retiring-floating-video").size_full().bg(rgb(0x000000));
        }
        if is_main {
            self.leave_floating(cx);
            self.sync_party_chat();
        }
        let detached = is_main && self.pip.is_some();
        // The picture lies under the window: nothing may be painted where it shows.
        let through = self.surface.is_some()
            && self.commands.is_some()
            && self.output.surface.is_some()
            && self.output.error.is_none()
            && !detached;
        self.set_glass(window, is_main, through);
        if self.shows_app() {
            return crate::desktop::render(self, window, cx);
        }
        if is_main && let Some(desktop) = &mut self.desktop {
            desktop.page_fade.forget();
        }
        let viewport = crate::title_bar::room(window);
        let width: f32 = viewport.width.into();
        let height: f32 = viewport.height.into();
        let ink = match &self.desktop {
            Some(desktop) => Ink::new(crate::desktop::palette_of(desktop), width),
            None => Ink::new(ink::plain(), width),
        };
        if cx.try_global::<Ink>() != Some(&ink) {
            cx.set_global(ink);
        }
        let root = div()
            .id("player")
            .relative()
            .size_full()
            .overflow_hidden()
            .when(!through, |root| root.bg(rgb(0x000000)))
            .font_family(crate::assets::ui_font_family())
            .text_color(rgb(0xffffff))
            .track_focus(&self.focus)
            .child(crate::navigation_buttons(cx.listener(Self::mouse_seek)))
            .on_key_down(cx.listener(Self::key))
            .on_key_up(cx.listener(Self::key_up))
            .on_drop(cx.listener(Self::drop_files));
        let mode = nuvio_player::mpv_session::effective_resize_mode(self.resize_mode, self.pip.is_some());
        let target = crate::presentation::Viewport::new([width, height], window.scale_factor(), mode);
        // libmpv has fitted a shared picture. Doing it again would move it by parts of a pixel and blur it.
        let fitted = self.output.shared
            && self.output.frame.as_ref().zip(target).is_some_and(|(frame, target)| {
                let size = frame.size(0);
                [size.width.0, size.height.0] == target.pixels()
            });
        let fit = match mode {
            _ if fitted => ObjectFit::Fill,
            nuvio_core::ResizeMode::Fit => ObjectFit::Contain,
            nuvio_core::ResizeMode::Zoom | nuvio_core::ResizeMode::Fill => ObjectFit::Cover,
            nuvio_core::ResizeMode::Stretch => ObjectFit::Fill,
        };
        if !detached && let Some(message) = self.failure(cx) {
            return root
                .when_some(self.output.frame.clone(), |root, frame| {
                    root.child(img(frame).absolute().size_full().object_fit(fit))
                })
                .child(self.playback_error(message, width, cx));
        }
        if detached {
            return root.child(self.floating_elsewhere(cx));
        }
        if self.commands.is_none() {
            return root.child(self.landing(cx));
        }
        if let Some(frame) = &self.pip_frame {
            frame.lock(self.pip_locked);
            frame.follow(self.picture_ratio(), window, cx);
        }

        if let Some(target) = target
            && let Some(connection) = &self.commands
        {
            connection.set_viewport(target);
        }
        if let Some(surface) = &self.surface
            && let Some(host) = crate::video_surface::host(window)
        {
            let size = [width, height].map(|n| (n * window.scale_factor()).round() as i32);
            surface.place(host, size);
        }
        let picture = self.output.picture().is_some();
        // The controls stay for as long as the pointer rests on them, or the keyboard is on one.
        let pointer = window.mouse_position();
        // The window's own bar comes after the picture (`title_bar.rs`).
        let over = pointer.y < viewport.height;
        let held = !self.output.playback.loading
            && self.chrome.get().is_some_and(|chrome| chrome.goal() == 1.)
            && if window.last_input_was_keyboard() {
                !self.focus.is_focused(window) && self.focus.contains_focused(window, cx)
            } else {
                window.is_window_active()
                    && window.is_window_hovered()
                    && over
                    && self
                        .control_areas
                        .iter()
                        .any(|area| area.get().contains(&pointer))
            };
        let visible = self.last_input.elapsed() < crate::SHOWN
            || held
            || self.panel.is_some()
            || self.playback_panel_open()
            || (self.output.playback.loading && !picture)
            || self.output.playback.ended
            || self.volume_drag.is_some()
            || self.scrub_ms.is_some();
        if !visible && picture && over && self.output.error.is_none() {
            crate::pointer::hide(window, cx);
        }
        let m = metrics(width);
        if !picture
            && self.output.playback.loading
            && self.interface.loading_overlay
            && self.pip.is_none()
            && let Some(opening) = self.opening_overlay(width, height, cx)
        {
            return root
                .on_mouse_move(cx.listener(Self::pointer_move))
                .child(opening)
                .child(self.header(m, window, cx));
        }
        let root = root
            .on_mouse_move(cx.listener(Self::pointer_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::release))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::release))
            .on_scroll(cx.listener(|v, e, _, cx| v.wheel(e, false, cx)))
            .when_some(self.output.frame.clone(), |root, frame| {
                root.child(img(frame).absolute().size_full().object_fit(fit))
            })
            .child(
                div()
                    .id("backdrop")
                    .absolute()
                    .size_full()
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::hold_speed_press))
                    .when(self.pip.is_some(), |layer| {
                        layer.on_mouse_down(MouseButton::Left, cx.listener(Self::press_floating))
                    })
                    .on_click(cx.listener(Self::backdrop_click)),
            );
        #[cfg(not(windows))]
        let root = root.when(self.pip.is_some() && !self.pip_locked, |root| {
            let at = window.mouse_position();
            root.when_some(crate::floating::edge(at, viewport), |root, edge| {
                root.cursor(crate::floating::cursor(edge))
            })
        });
        if self
            .pip_frame
            .as_ref()
            .is_some_and(crate::floating::Frame::resizing)
        {
            return root;
        }
        if self.pip_locked {
            // The picture still moves the window; only the lock answers to a click.
            let label = crate::locale::tr(cx, "compose_player_unlock_controls", "Unlock player controls");
            return root.child(row().absolute().size_full().justify_center().when(
                window.is_window_hovered() || self.last_input.elapsed() < crate::SHOWN,
                |row| {
                    row.child(
                        button("unlock", label, cx, |v, _, _| v.pip_locked = false)
                            .size(px(52.))
                            .bg(rgba(0x121318d1))
                            .hover(|s| s.bg(rgba(0x1e202af2)))
                            .border_1()
                            .border_color(rgba(0xffffff38))
                            .child(icon("icon-lock-open", 26.)),
                    )
                },
            ));
        }
        let root = root.when(self.pip.is_some(), |root| {
            root.child(
                div()
                    .absolute()
                    .size_full()
                    .border_1()
                    .border_color(rgba(0xffffff29))
                    .rounded(px(8.)),
            )
        });
        let transport = visible && !self.still_watching_open();
        let root = root.when(
            self.output.playback.loading && self.panel.is_none() && !self.playback_panel_open(),
            |root| {
                let note = self.rebuffering().map(crate::desktop::torrents::rebuffer_note);
                root.child(self.buffering(width, cx)).children(note)
            },
        );
        let party_pill = (self.pip.is_none()
            && self.panel.is_none()
            && !self.playback_panel_open()
            && !self.still_watching_open())
        .then(|| self.party_pill(width, transport, cx))
        .flatten();
        let below_pill = party_pill.is_some();
        let goal = if transport { 1. } else { 0. };
        let length = Duration::from_millis(160);
        let (shown, moving) = motion::glide(&self.chrome, goal, length, motion::ease, cx);
        if moving {
            window.request_animation_frame();
        }
        let headed = self.panel.is_none() && !self.playback_panel_open();
        let footed = self.panel != Some(Panel::Info);
        let root = root.when(shown > 0., |root| {
            let area = |part: usize| {
                let areas = self.control_areas.clone();
                gpui::canvas(move |bounds, _, _| areas[part].set(bounds), |_, (), _, _| {})
                    .absolute()
                    .size_full()
            };
            root.child(gradient(true).opacity(shown))
                .child(gradient(false).opacity(shown))
                .when(headed, |root| {
                    root.child(self.header(m, window, cx).opacity(shown).child(area(0)))
                })
                .when(footed, |root| {
                    root.child(self.progress(m, width, height, cx).opacity(shown).child(area(1)))
                })
        });
        // Over the shades of the controls.
        let root = root.when(self.pip.is_none(), |root| {
            root.children(self.content_warnings(m.pad, m.bottom, cx))
        });
        let chapter_title = (visible
            && self.interface.chapter_title
            && self.has_playback_chapters()
            && self.panel.is_none()
            && !self.playback_panel_open()
            && !self.still_watching_open()
            && self.pip.is_none())
        .then(|| {
            let at = self
                .output
                .chapters
                .partition_point(|chapter| chapter.start_ms <= self.output.playback.position_ms)
                .checked_sub(1)?;
            self.output
                .chapters
                .get(at)?
                .title
                .clone()
                .filter(|title| !title.trim().is_empty())
        })
        .flatten();
        let show_pause = self.interface.pause_overlay
            && picture
            && self.output.playback.paused
            && !self.output.playback.ended
            && !self.output.playback.loading
            && self.last_press.elapsed() >= Duration::from_secs(5)
            && !held
            && self.panel.is_none()
            && !self.playback_panel_open()
            && !self.still_watching_open();
        let root = root
            .when(show_pause, |root| {
                root.children(self.pause_overlay(m.pad, width, height, cx).map(|overlay| {
                    overlay.id("pause-overlay").with_animation(
                        "pause-overlay",
                        gpui::Animation::new(Duration::from_millis(220)),
                        |overlay, shown| overlay.opacity(shown),
                    )
                }))
            })
            .when_some(chapter_title, |root, title| {
                root.child(
                    div()
                        .id("native-chapter-title")
                        .child(self.text_area())
                        .absolute()
                        .right(px(24.))
                        .bottom(px(120.))
                        .max_w(px(width * 0.45))
                        .text_sm()
                        .line_clamp(1)
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .bg(rgba(0x000000a6))
                        .child(title),
                )
            });
        let root = root
            .when_some(
                (self.panel.is_none() && !self.playback_panel_open())
                    .then(|| {
                        let prompts = crate::desktop::Prompts {
                            floating: self.pip.is_some().then_some(width - 2. * m.header - m.pad - 40.),
                            pad: m.pad,
                            // `--overlay-bottom`, with `--slider-touch` between 22 and 28 px.
                            bottom: m.bottom + (m.bottom / 2. + 14.) + 98.,
                            width,
                            height,
                            controls: transport,
                            titled: transport && height > 210. && self.pip.is_none(),
                        };
                        self.playback_prompts(prompts, cx)
                    })
                    .flatten(),
                |root, prompts| root.child(prompts),
            )
            .children(party_pill)
            .when_some(self.playback_drawer(width, height, cx), |root, drawer| {
                root.child(drawer)
            });
        root.when_some(self.panel, |root, panel| {
            root.child(self.choices(panel, width, height, cx))
        })
        .when_some(self.toast_layer(m.bottom, below_pill), |root, toast| {
            root.child(toast)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_click_on_the_shades_and_texts_of_the_controls_is_not_one_on_the_picture() {
        let area =
            |x: f32, y: f32, w: f32, h: f32| Bounds::new(gpui::point(px(x), px(y)), gpui::size(px(w), px(h)));
        let (header, seek) = (area(1_500., 28., 390., 44.), area(28., 900., 1_864., 10.));
        let texts = [area(28., 820., 300., 32.), area(28., 856., 120., 20.)];
        let on = |x: f32, y: f32| controls_ground(gpui::point(px(x), px(y)), header, seek, &texts);
        // Beside the header's buttons, on the title, just over the seek bar and among the buttons under it.
        assert!(on(200., 60.) && on(100., 830.) && on(900., 895.) && on(900., 960.));
        // The picture, beside the title too.
        assert!(!on(900., 500.) && !on(900., 830.) && !on(200., 90.));
        let none = Bounds::default();
        assert!(!controls_ground(gpui::point(px(5.), px(5.)), none, none, &[]));
    }

    #[test]
    fn volume_slider_includes_boost_and_clamps_outside_drags() {
        assert_eq!(volume_at(10., 50., 144.), 0.);
        assert_eq!(volume_at(125., 50., 150.), 1.);
        assert_eq!(volume_at(500., 50., 76.), 2.);
    }

    #[test]
    fn hud_time_matches_controls_js() {
        assert_eq!(time(-1), "00:00");
        assert_eq!(time(65_990), "01:05");
        assert_eq!(time(3_665_000), "1:01:05");
        assert_eq!(clock(5_042, 20_000, false), "00:05 / 00:20");
        assert_eq!(clock(5_042, 20_000, true), "-00:15");
        assert_eq!(clock(5_000, 20_000, true), "-00:15");
        assert_eq!(clock(20_000, 20_000, true), "-00:00");
    }

    #[test]
    fn release_seek_points_are_relative_to_the_video_viewport() {
        // Quarter-duration pointer positions measured in the 0.1.44-beta overlay.
        for (width, x) in [
            (480., 130.),
            (640., 170.),
            (768., 202.),
            (1024., 268.),
            (1440., 374.),
        ] {
            assert_eq!(position(x, width, 20_000), 5_000);
        }
    }

    #[test]
    fn seeking_accounts_for_padding_and_clamps_to_media() {
        for width in [320., 768., 1024., 1440.] {
            assert_eq!(position(5., width, 10_000), 0);
            assert_eq!(position(width / 2., width, 10_000), 5000);
            assert_eq!(position(width + 1., width, 10_000), 10_000);
            assert_eq!(position(width, width, -1), 0);
        }
    }
}

#[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
#[test]
#[ignore = "requires Linux offscreen renderer; use tools/verify-desktop.sh"]
fn real_desktop_idle_player_wordmark() {
    use gpui::{HeadlessAppContext, size};
    use std::{path::PathBuf, sync::Arc};

    let dir = PathBuf::from(std::env::var_os("NUVIO_APP_SMOKE_DIR").expect("Use verify-desktop.sh"));
    let mut app = HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        Arc::new(crate::assets::Assets),
        gpui_platform::current_headless_renderer,
    );
    let win = app
        .open_window(size(px(720.), px(480.)), |w, cx| cx.new(|cx| Player::new(w, cx)))
        .unwrap();
    app.simulate_window_scale_factor_change(win.into(), 1.);
    app.advance_clock(Duration::from_millis(128));
    app.update_window(win.into(), |_, w, cx| w.draw(cx).clear(cx))
        .unwrap();
    let frame = app.capture_screenshot(win.into()).unwrap();
    frame.save(dir.join("native-idle-player.png")).unwrap();
    // Require both the multicolor symbol and the white lettering above the player hint.
    let top = frame.enumerate_pixels().filter(|(_, y, _)| *y < 220);
    assert!(top.clone().any(|(x, _, p)| x < 330 && p[2] > 170 && p[0] < 100));
    assert!(
        top.into_iter()
            .any(|(x, _, p)| x > 410 && p.0[..3].iter().all(|v| *v > 230))
    );
}
