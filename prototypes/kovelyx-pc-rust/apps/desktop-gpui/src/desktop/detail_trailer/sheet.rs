//! The sheet a trailer plays in (`TrailerPlayerPopup`), with its controls, and the same player
//! filling the screen.
use super::*;
use gpui::{
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit, canvas, fill, img,
    linear_color_stop, linear_gradient, point, relative, size,
};

/// The controls leave this long after the last touch while the trailer plays.
const LINGER: Duration = Duration::from_secs(3);
const FADE: Duration = Duration::from_millis(400);
/// The corners of the picture in the sheet.
const CORNER: f32 = 18.;

/// `PlayerLayoutMetrics.fromWidth`.
#[derive(Clone, Copy)]
struct Metrics {
    side: f32,
    top: f32,
    title: f32,
    lift: f32,
    bottom: f32,
    touch: f32,
    squash: f32,
    time: f32,
    header: f32,
    play_pad: f32,
    play: f32,
}
impl Metrics {
    fn new(width: f32) -> Self {
        let (side, top, title, lift, bottom, touch, squash, time, header, play_pad, play) = if width >= 1440.
        {
            (28., 24., 28., 24., 28., 28., 0.72, 14., 24., 18., 44.)
        } else if width >= 1024. {
            (24., 20., 24., 18., 24., 26., 0.74, 13., 22., 16., 42.)
        } else if width >= 768. {
            (20., 16., 22., 14., 20., 24., 0.78, 12., 20., 15., 38.)
        } else {
            (20., 16., 18., 10., 16., 22., 0.82, 12., 20., 13., 34.)
        };
        Self {
            side,
            top,
            title,
            lift,
            bottom,
            touch,
            squash,
            time,
            header,
            play_pad,
            play,
        }
    }
}

/// `formatPlaybackTime`.
fn clock(ms: i64) -> String {
    let total = (ms / 1_000).max(0);
    let (hours, minutes, seconds) = (total / 3_600, total / 60 % 60, total % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes:02}:{seconds:02}")
    }
}

fn words(size: f32, line: f32) -> Div {
    div().lines(size * SCALE, line * SCALE)
}

fn icon_button(id: &'static str, label: &'static str, icon: &'static str, a: &Desktop) -> Stateful<Div> {
    let ring = shell::colors(a).focus_ring.to_rgb_u32();
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .cursor_pointer()
        .flex_none()
        .size(px(48.))
        .p(px(4.))
        .child(
            div()
                .size_full()
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .hover(|s| s.bg(rgba(INK << 8 | 20)))
                .child(svg().path(icon).size(px(24.)).text_color(rgb(INK))),
        )
        .focus_visible(|s| s.border_2().border_color(rgb(ring)).rounded_full())
}

/// Where a pointer at `x` is on the bar, from 0 to 1.
fn part(track: Option<Bounds<Pixels>>, x: Pixels) -> Option<f32> {
    let track = track.filter(|track| track.size.width > px(0.))?;
    Some(((x - track.left()) / track.size.width).clamp(0., 1.))
}

impl Player {
    fn scrub_trailer(&mut self, x: Pixels, cx: &mut Context<Self>) {
        let modal = self.desktop.as_mut().and_then(|a| a.home.detail_trailer.as_mut());
        if let Some(modal) = modal.filter(|modal| modal.scrub.is_some()) {
            modal.scrub = part(modal.track.get(), x);
            cx.notify();
        }
    }

    fn release_trailer(&mut self, cx: &mut Context<Self>) {
        let Some(home) = self.desktop.as_mut().map(|a| &mut a.home) else {
            return;
        };
        let length = home.trailer_preview.playback.duration_ms;
        let Some(modal) = home.detail_trailer.as_mut() else {
            return;
        };
        if let Some(at) = modal.scrub.take() {
            modal.touched = Instant::now();
            self.seek_trailer((length as f32 * at) as i64, cx);
        }
    }
}

/// `PlayerSeekBar`: how far the trailer is, on a bar that can be held and moved.
fn seek_bar(modal: &Modal, a: &Desktop, metrics: Metrics, cx: &Context<Player>) -> Div {
    let playback = &a.home.trailer_preview.playback;
    let length = playback.duration_ms.max(0);
    let own = playback.position_ms.clamp(0, length) as f32 / length.max(1) as f32;
    let at = modal.scrub.unwrap_or(own);
    let accent = rgb(shell::colors(a).secondary.to_rgb_u32());
    let held = modal.scrub.is_some();
    let measured = modal.track.clone();
    let (moved, released) = (cx.weak_entity(), cx.weak_entity());
    let squash = metrics.squash;
    let bar = canvas(
        move |bounds, _, _| measured.set(Some(bounds)),
        move |bounds, (), window, _| {
            // The pointer may leave the bar, and the sheet, while it holds it.
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                if phase.capture() && event.pressed_button == Some(MouseButton::Left) {
                    let _ = moved.update(cx, |v, cx| v.scrub_trailer(event.position.x, cx));
                }
            });
            window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                if phase.capture() && event.button == MouseButton::Left {
                    let _ = released.update(cx, |v, cx| v.release_trailer(cx));
                }
            });
            let (width, middle) = (f32::from(bounds.size.width), bounds.center().y);
            let tall = 16. * squash;
            let thumb = if held { 2. } else { 4. };
            let center = width * at;
            let piece = |from: f32, to: f32| {
                let origin = point(bounds.left() + px(from), middle - px(tall / 2.));
                Bounds::new(origin, size(px((to - from).max(0.)), px(tall)))
            };
            let corners = |left: f32, right: f32| gpui::Corners {
                top_left: px(left),
                bottom_left: px(left),
                top_right: px(right),
                bottom_right: px(right),
            };
            let (before, after) = (center - thumb / 2. - 6., center + thumb / 2. + 6.);
            if after < width {
                window.paint_quad(fill(piece(after, width), rgb(0x4a4458)).corner_radii(corners(2., 8.)));
            }
            if before > 0. {
                window.paint_quad(fill(piece(0., before), accent).corner_radii(corners(8., 2.)));
            }
            if width - 8. > after {
                let dot = point(bounds.left() + px(width - 10.), middle - px(2.));
                window.paint_quad(fill(Bounds::new(dot, size(px(4.), px(4.))), accent).corner_radii(px(2.)));
            }
            let tall = 44. * squash;
            let origin = point(bounds.left() + px(center - thumb / 2.), middle - px(tall / 2.));
            let handle = Bounds::new(origin, size(px(thumb), px(tall)));
            window.paint_quad(fill(handle, accent).corner_radii(px(thumb / 2.)));
        },
    );
    let label = tr(cx, "player_seek_position", "Playback position");
    let slider = div()
        .id("trailer-seek")
        .role(Role::Slider)
        .aria_label(label)
        .cursor_pointer()
        .relative()
        .w_full()
        .h(px(metrics.touch))
        .child(bar.absolute().inset_0().size_full())
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|v, event: &MouseDownEvent, _, cx| {
                let home = &mut v.app().home;
                let known = home.trailer_preview.playback.duration_ms > 0;
                if let Some(modal) = home.detail_trailer.as_mut().filter(|_| known) {
                    modal.scrub = part(modal.track.get(), event.position.x);
                    cx.stop_propagation();
                    cx.notify();
                }
            }),
        )
        .on_click(|_, _, cx| cx.stop_propagation());
    let time = |ms: i64| {
        words(metrics.time, metrics.time * 1.25)
            .px(px(10.))
            .around(4.)
            .rounded(px(12.))
            .border_1()
            .border_color(rgba(0xffffff33))
            .bg(rgba(0x00000080))
            .font_weight(FontWeight::MEDIUM)
            .text_color(rgb(0xffffff))
            .child(clock(ms))
    };
    div().w_full().flex().flex_col().child(slider).child(
        div()
            .flex()
            .items_center()
            .justify_between()
            .px(px(14.))
            .pt(px(4.))
            .pb(px(8.))
            .child(time((length as f32 * at) as i64))
            .child(time(length)),
    )
}

/// `TrailerPlayerControls`: a click brings them or sends them away.
fn controls(modal: &Modal, a: &Desktop, width: f32, subtitle: &str, cx: &Context<Player>) -> Div {
    let preview = &a.home.trailer_preview;
    let playing = preview.playback.is_playing();
    let ready = preview.commands.is_some() && !modal.failed;
    let asked = modal.controls && modal.touched.elapsed() < LINGER;
    let shown = asked || !playing || modal.scrub.is_some() || !ready;
    let goal = if shown { 1. } else { 0. };
    let (share, moving) = motion::glide(&modal.veil, goal, FADE, motion::ease_out, cx);
    let metrics = Metrics::new(width);
    let side = if modal.fullscreen { metrics.side } else { 8. };
    let mut layer = div().absolute().inset_0().opacity(share);
    if modal.fullscreen {
        let label = tr(cx, "trailer_exit_fullscreen", "Exit fullscreen");
        let edge = metrics.header + 16.;
        layer = layer.child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .px(px(side))
                .pt(px(metrics.top / 4.))
                .pb(px(8.))
                .flex()
                .items_start()
                .bg(linear_gradient(
                    180.,
                    linear_color_stop(rgba(0x000000b3), 0.),
                    linear_color_stop(rgba(0), 1.),
                ))
                .child(
                    words(metrics.title, metrics.title * 1.16)
                        .flex_1()
                        .min_w_0()
                        .pr(px(10.))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(0xffffff))
                        .line_clamp(2)
                        .child(subtitle.to_owned()),
                )
                .child(
                    div()
                        .id("trailer-exit-fullscreen")
                        .role(Role::Button)
                        .aria_label(label)
                        .cursor_pointer()
                        .flex_none()
                        .size(px(edge))
                        .rounded_full()
                        .bg(rgba(0x00000059))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            svg()
                                .path("icon-fullscreen-exit")
                                .size(px(metrics.header))
                                .text_color(rgb(0xffffff)),
                        )
                        .on_click(cx.listener(|v, _, window, cx| {
                            cx.stop_propagation();
                            v.trailer_fullscreen(window, cx);
                        })),
                ),
        );
    }
    if ready && !preview.playback.loading {
        let (label, icon) = if playing {
            (tr(cx, "compose_action_pause", "Pause"), "icon-pause")
        } else {
            (tr(cx, "detail_btn_play", "Play"), "icon-play")
        };
        layer = layer.child(
            div()
                .absolute()
                .inset_0()
                .pb(px(metrics.lift))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .id("detail-trailer-play-pause")
                        .role(Role::Button)
                        .aria_label(label)
                        .cursor_pointer()
                        .p(px(metrics.play_pad))
                        .rounded_full()
                        .child(svg().path(icon).size(px(metrics.play)).text_color(rgb(0xffffff)))
                        .on_click(cx.listener(|v, _, _, cx| {
                            cx.stop_propagation();
                            v.toggle_trailer(cx);
                        })),
                ),
        );
    }
    if ready {
        layer = layer.child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom_0()
                .px(px(side))
                .pb(px(if modal.fullscreen { metrics.bottom } else { 4. }))
                .when(!modal.fullscreen, |bar| bar.rounded_b(px(CORNER)))
                .bg(linear_gradient(
                    180.,
                    linear_color_stop(rgba(0), 0.),
                    linear_color_stop(rgba(0x000000cc), 1.),
                ))
                .child(seek_bar(modal, a, metrics, cx)),
        );
    }
    div()
        .absolute()
        .inset_0()
        .when(share > 0., |all| all.child(layer))
        .children(motion::next_frame(moving))
}

/// `TrailerPlayer`: the picture, what stands in for it, and the controls over it.
fn player(
    modal: &Modal,
    a: &Desktop,
    (width, height): (f32, f32),
    subtitle: &str,
    cx: &Context<Player>,
) -> Stateful<Div> {
    let preview = &a.home.trailer_preview;
    let waits = !modal.failed && (preview.frame.is_none() || preview.playback.loading);
    let accent = shell::colors(a).secondary.to_rgb_u32();
    let corner = px(if modal.fullscreen { 0. } else { CORNER });
    let failure = modal.failed.then(|| {
        let selected = modal.selected.clone();
        let label = tr(cx, "action_retry", "Retry");
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(8.))
            .p(px(24.))
            .child(
                words(16., 20.)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(0xffffff))
                    .child(tr(cx, "trailer_unable_to_play", "Unable to play trailer")),
            )
            .child(words(12., 16.).text_color(rgba(0xffffffb3)).child(tr(
                cx,
                "trailer_no_playable_stream",
                "No playable trailer stream found.",
            )))
            .child(
                words(14., 18.)
                    .boxed()
                    .id("retry-detail-trailer")
                    .role(Role::Button)
                    .aria_label(label)
                    .cursor_pointer()
                    .h(px(40.))
                    .px(px(12.))
                    .flex()
                    .items_center()
                    .rounded_full()
                    .hover(|s| s.bg(rgba(accent << 8 | 20)))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(accent))
                    .child(label)
                    .on_click(cx.listener(move |v, _, _, cx| {
                        cx.stop_propagation();
                        v.open_detail_trailer(selected.clone(), cx);
                    })),
            )
    });
    let center = div().absolute().inset_0().flex().items_center().justify_center();
    div()
        .id("trailer-player")
        .relative()
        .w(px(width))
        .h(px(height))
        .overflow_hidden()
        .rounded(corner)
        .bg(rgb(0))
        .children(preview.frame.clone().map(|frame| {
            img(frame)
                .size_full()
                .rounded(corner)
                .object_fit(ObjectFit::Contain)
        }))
        .when(waits, |player| {
            let spinner = toast::indicator("trailer-loading", 36., Duration::ZERO, a);
            player.child(center.child(spinner))
        })
        .children(failure.map(|failure| {
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .child(failure)
        }))
        .child(controls(modal, a, width, subtitle, cx))
        .on_click(cx.listener(|v, event: &gpui::ClickEvent, window, cx| {
            if event.click_count() == 2 {
                return v.trailer_fullscreen(window, cx);
            }
            if let Some(modal) = v.app().home.detail_trailer.as_mut() {
                let shown = modal.controls && modal.touched.elapsed() < LINGER;
                modal.controls = !shown;
                modal.touched = Instant::now();
                cx.notify();
            }
        }))
}

pub(in crate::desktop) fn overlay(
    a: &Desktop,
    width: f32,
    height: f32,
    window: &mut Window,
    cx: &mut Context<Player>,
) -> Option<Stateful<Div>> {
    let modal = a.home.detail_trailer.as_ref()?;
    if !modal.matches(&a.page) {
        return None;
    }
    let opened = modal.focus.get().is_none();
    let focus = modal.focus.get_or_init(|| cx.focus_handle());
    if opened {
        focus.focus(window, cx);
    }
    let kind = kind_of(&modal.selected, tr(cx, "detail_tab_trailer", "Trailer")).to_owned();
    let name = label(&modal.selected, cx);
    let named = Some(name).filter(|name| name.to_lowercase() != kind.to_lowercase());
    let titled = Some(modal.title.name.clone()).filter(|name| !name.trim().is_empty());
    let subtitle: Vec<_> = named.into_iter().chain(titled).collect();
    let subtitle = subtitle.join(" • ");
    let scale = window.scale_factor();
    let preview = &a.home.trailer_preview;
    let base = div()
        .id("trailer-modal")
        .track_focus(focus)
        .absolute()
        .inset_0()
        .occlude();
    if modal.fullscreen {
        preview.fit(width, height, scale, false);
        let title = if subtitle.is_empty() { &kind } else { &subtitle };
        return Some(
            base.bg(rgb(0))
                .child(player(modal, a, (width, height), title, cx)),
        );
    }
    let sheet = (width - 20.).clamp(1., 620.);
    let frame = (sheet - 32.).max(1.);
    // A low window has to show the whole of it.
    let tall = (frame * 9. / 16.).min((height - 150.).max(40.));
    preview.fit(frame, tall, scale, false);
    let palette = shell::colors(a);
    let enter = tr(cx, "trailer_enter_fullscreen", "Enter fullscreen");
    let close = tr(cx, "trailer_close", "Close trailer");
    let head = div()
        .flex()
        .items_center()
        .gap(px(12.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(
                    words(18., 24.)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(INK))
                        .line_clamp(2)
                        .child(kind),
                )
                .when(!subtitle.is_empty(), |titles| {
                    titles.child(
                        words(15., 22.)
                            .text_color(rgb(MUTED))
                            .truncate()
                            .child(subtitle.clone()),
                    )
                }),
        )
        .child(
            icon_button("detail-trailer-fullscreen", enter, "icon-fullscreen", a)
                .on_click(cx.listener(|v, _, window, cx| v.trailer_fullscreen(window, cx))),
        )
        .child(
            icon_button("detail-trailer-close", close, "nav-close", a)
                .on_click(cx.listener(|v, _, window, cx| v.close_trailer(window, cx))),
        );
    let body = div()
        .id("trailer-sheet")
        .role(Role::Dialog)
        .occlude()
        .w(px(sheet))
        .mb(px(10.))
        .px(px(16.))
        .pt(px(10.))
        .pb(px(14.))
        .flex()
        .flex_col()
        .gap(px(12.))
        .rounded(px(28.))
        .border_1()
        .border_color(rgba(0xffffff1a))
        .bg(rgb(palette.background_elevated.to_rgb_u32()))
        .child(
            div()
                .flex_none()
                .mx_auto()
                .w(px(36.))
                .h(px(4.))
                .rounded_full()
                .bg(rgb(0x3a4040)),
        )
        .child(head)
        .child(player(modal, a, (frame, tall), &subtitle, cx));
    let scrim = div()
        .id("trailer-scrim")
        .absolute()
        .inset_0()
        .bg(rgba(0x0000008f))
        .on_click(cx.listener(|v, _, window, cx| v.close_trailer(window, cx)));
    Some(
        base.child(scrim).child(
            div()
                .absolute()
                .left_0()
                .w(relative(1.))
                .bottom_0()
                .flex()
                .justify_center()
                .child(body),
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_have_hours_only_when_they_need_them() {
        assert_eq!(clock(0), "00:00");
        assert_eq!(clock(65_900), "01:05");
        assert_eq!(clock(3_725_000), "1:02:05");
        assert_eq!(clock(-5), "00:00");
    }

    #[test]
    fn the_pointer_stays_on_the_bar() {
        let bar = Bounds::new(point(px(100.), px(0.)), size(px(200.), px(20.)));
        assert_eq!(part(Some(bar), px(150.)), Some(0.25));
        assert_eq!(part(Some(bar), px(20.)), Some(0.));
        assert_eq!(part(Some(bar), px(900.)), Some(1.));
        assert_eq!(part(None, px(150.)), None);
    }
}
