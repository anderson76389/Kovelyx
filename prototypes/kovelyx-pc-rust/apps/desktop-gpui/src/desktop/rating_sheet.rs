//! The user's own rating of a title: the chip beside its year (`DetailRating`) and the sheet that
//! changes it (`RatingSheet`).
use super::*;
use crate::{
    locale::tr,
    locale_format::{Arg, text},
};
use gpui::{
    Bounds, Div, FocusHandle, FontWeight, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels,
    Role, Stateful, div, linear_color_stop, linear_gradient, px, rgb, rgba, svg,
};
use nuvio_trackers::tracking::TrackingProviderId;
use std::{cell::Cell, rc::Rc};

const TEXT: u32 = 0xf5f7f8;
const STARS: usize = 5;
const MOST: i32 = 10;
const STAR: f32 = 44.;
/// A star that fills grows to this much of its size, and springs back.
const POP: f32 = 0.2;
const GROW: f32 = 90.;
const SHRINK: f32 = 300.;
const CASCADE: f32 = 40.;

pub(super) struct Sheet {
    title: Arc<MetaDetails>,
    service: TrackingProviderId,
    rated: Option<f64>,
    value: i32,
    /// The value before the last change, and when that was.
    before: Option<(i32, Instant)>,
    dragging: bool,
    saving: bool,
    stars: Rc<Cell<Option<Bounds<Pixels>>>>,
    focus: FocusHandle,
}

fn service_name(service: TrackingProviderId, cx: &gpui::App) -> &'static str {
    match service {
        TrackingProviderId::Trakt => tr(cx, "source_trakt", "Trakt"),
        TrackingProviderId::Simkl => tr(cx, "tracking_source_simkl", "Simkl"),
        TrackingProviderId::MdbList => tr(cx, "tracking_source_mdblist", "MDBList"),
    }
}

/// `formatRating`.
fn shown(rating: f64) -> String {
    if rating.fract() == 0. {
        format!("{rating:.0}")
    } else {
        format!("{rating:.1}")
    }
}

/// `valueAt`: the point of 1 to 10 under a place along the stars.
fn point_at(x: f32, left: f32, width: f32) -> i32 {
    let at = ((x - left) / width.max(1.)).clamp(0., 1.);
    ((at * MOST as f32).ceil() as i32).clamp(1, MOST)
}
/// How much of a star is filled.
fn filled(value: i32, star: usize) -> f32 {
    (value as f32 / 2. - star as f32).clamp(0., 1.)
}
/// How much bigger a star is for a moment after it filled, and whether that is still going on.
fn popped(before: i32, value: i32, star: usize, ms: f32) -> (f32, bool) {
    if filled(value, star) <= filled(before, star) {
        return (0., false);
    }
    let first = before.min(value) as usize / 2;
    let ms = ms - star.saturating_sub(first) as f32 * CASCADE;
    if ms < GROW {
        (POP * motion::standard((ms / GROW).max(0.)), true)
    } else {
        let back = motion::ease_out((ms - GROW) / SHRINK);
        (POP * (1. - back), ms < GROW + SHRINK)
    }
}

pub(super) fn chip(m: &Arc<MetaDetails>, a: &Desktop, cx: &Context<Player>) -> Option<Stateful<Div>> {
    let (service, rated) = a.details.own_rating?;
    let palette = shell::colors(a);
    let accent = palette.secondary.to_rgb_u32();
    let (ground, star, ink) = match rated {
        Some(_) => (rgba(accent << 8 | 41), accent, TEXT),
        None => (rgba(TEXT << 8 | 20), dialog::MUTED, dialog::MUTED),
    };
    let value = rated.map(shown);
    let label = match &value {
        Some(value) => text(cx, "rating_value", "%1$s out of 10", &[Arg::Text(value)]),
        None => tr(cx, "rating_rate", "Rate").into(),
    };
    let title = m.clone();
    let open = move |v: &mut Player, cx: &mut Context<Player>| v.rate_title(&title, service, rated, cx);
    let clicked = open.clone();
    let chip = div()
        .id("own-rating")
        .role(Role::Button)
        .aria_label(format!(
            "{}, {label}",
            tr(cx, "rating_your_rating", "Your rating")
        ))
        .cursor_pointer()
        .relative()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(4.))
        .px(px(8.))
        .py(px(4.))
        .rounded(px(6.))
        .bg(ground)
        .text_color(rgb(ink))
        .text_size(px(12. * 1.08))
        .line_height(px(14. * 1.08))
        .font_weight(if rated.is_some() {
            FontWeight::BOLD
        } else {
            FontWeight::SEMIBOLD
        })
        .on_click(cx.listener(move |v, _, _, cx| clicked(v, cx)))
        .child(
            svg()
                .path(if rated.is_some() {
                    "material:roundedStar"
                } else {
                    "material:roundedStarOutline"
                })
                .size(px(14.))
                .text_color(rgb(star)),
        )
        .child(value.unwrap_or_else(|| tr(cx, "rating_rate", "Rate").into()));
    Some(spatial::target(chip, "details:own-rating".into(), a, cx, open))
}

impl Player {
    fn rate_title(
        &mut self,
        title: &Arc<MetaDetails>,
        service: TrackingProviderId,
        rated: Option<f64>,
        cx: &mut Context<Self>,
    ) {
        let (focus, window) = (cx.focus_handle(), self.main_window);
        self.app().rating = Some(Sheet {
            title: title.clone(),
            service,
            rated,
            value: rated.unwrap_or_default().round().clamp(0., f64::from(MOST)) as i32,
            before: None,
            dragging: false,
            saving: false,
            stars: Rc::default(),
            focus: focus.clone(),
        });
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, window, cx| focus.focus(window, cx));
        });
        cx.notify();
    }

    pub(super) fn close_rating(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.app().rating.take().is_none() {
            return false;
        }
        self.focus.focus(window, cx);
        cx.notify();
        true
    }

    fn set_rating(&mut self, value: i32, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        let Some(sheet) = self.app().rating.as_mut().filter(|sheet| !sheet.saving) else {
            return;
        };
        let value = value.clamp(1, MOST);
        if value != sheet.value {
            sheet.before = Some((sheet.value, now));
            sheet.value = value;
            cx.notify();
        }
    }

    fn point_rating(&mut self, x: Pixels, cx: &mut Context<Self>) {
        let Some(sheet) = self.app().rating.as_ref() else {
            return;
        };
        let Some(stars) = sheet.stars.get() else { return };
        let value = point_at(
            f32::from(x),
            f32::from(stars.origin.x),
            f32::from(stars.size.width),
        );
        self.set_rating(value, cx);
    }

    fn rating_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let step = match event.keystroke.key.as_str() {
            "right" | "up" => 1,
            "left" | "down" => -1,
            _ => return,
        };
        if let Some(value) = self.app().rating.as_ref().map(|sheet| sheet.value) {
            self.set_rating(value + step, cx);
        }
        cx.stop_propagation();
    }

    /// Saves the rating, or takes it away.
    fn save_rating(&mut self, rating: Option<i32>, cx: &mut Context<Self>) {
        let a = self.app();
        let Some(data) = a.data.clone() else { return };
        let Some(sheet) = a.rating.as_mut().filter(|sheet| !sheet.saving) else {
            return;
        };
        sheet.saving = true;
        let (title, service) = (sheet.title.clone(), sheet.service);
        let work = rt().spawn(async move { data.tracking().rate(&title, rating).await });
        cx.spawn(async move |this, cx| {
            let done = matches!(work.await, Ok(Ok(true)));
            let _ = this.update(cx, |v, cx| {
                let said = match rating {
                    _ if !done => {
                        let failed = "Couldn't update your rating on %1$s";
                        text(
                            cx,
                            "rating_failed",
                            failed,
                            &[Arg::Text(service_name(service, cx))],
                        )
                    }
                    None => tr(cx, "rating_removed", "Rating removed").into(),
                    Some(_) => tr(cx, "rating_saved", "Rating saved").into(),
                };
                let window = v.main_window;
                let a = v.app();
                a.notify(said);
                if a.rating.take().is_some() {
                    let focus = v.focus.clone();
                    cx.defer(move |cx| {
                        let _ = window.update(cx, |_, window, cx| focus.focus(window, cx));
                    });
                }
                v.read_title_again(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

fn stars(sheet: &Sheet, accent: u32, cx: &Context<Player>) -> Div {
    let now = cx.background_executor().now();
    let mut moving = false;
    let star = |i: usize| {
        let grown = sheet
            .before
            .filter(|_| !cx.reduce_motion())
            .map(|(before, since)| {
                let ms = now.saturating_duration_since(since).as_secs_f32() * 1000.;
                popped(before, sheet.value, i, ms)
            });
        let (grown, pops) = grown.unwrap_or_default();
        moving |= pops;
        let size = STAR * (1. + grown);
        let glyph = || {
            let star = svg().path("material:roundedStar").flex_none();
            star.size(px(size))
        };
        div().relative().flex_none().size(px(STAR)).child(
            div()
                .absolute()
                .left(px((STAR - size) / 2.))
                .top(px((STAR - size) / 2.))
                .size(px(size))
                .child(glyph().absolute().inset_0().text_color(rgba(TEXT << 8 | 31)))
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .h_full()
                        .w(px(size * filled(sheet.value, i)))
                        .overflow_hidden()
                        .child(glyph().text_color(rgb(accent))),
                ),
        )
    };
    let stars: Vec<_> = (0..STARS).map(star).collect();
    div()
        .relative()
        .mt(px(16.))
        .flex()
        .gap(px(STAR / 7.))
        .cursor_pointer()
        .child(zoom_menu::measure(sheet.stars.clone()))
        .children(stars)
        .children(motion::next_frame(moving))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|v, event: &MouseDownEvent, _, cx| {
                if let Some(sheet) = v.app().rating.as_mut() {
                    sheet.dragging = true;
                }
                v.point_rating(event.position.x, cx);
                cx.stop_propagation();
            }),
        )
}

pub(super) fn overlay(a: &Desktop, cx: &Context<Player>) -> Option<Stateful<Div>> {
    let sheet = a.rating.as_ref()?;
    if !matches!(&a.page, Page::Details(open) if open.id == sheet.title.id) {
        return None;
    }
    let palette = shell::colors(a);
    let accent = palette.secondary.to_rgb_u32();
    let line = dialog::words;
    let muted = rgb(dialog::MUTED);
    let score = div()
        .flex()
        .items_end()
        .child(
            line(56., 60.)
                .text_color(if sheet.value > 0 { rgb(TEXT) } else { muted })
                .font_weight(if sheet.value > 0 {
                    FontWeight::BOLD
                } else {
                    FontWeight::LIGHT
                })
                .child(if sheet.value > 0 {
                    sheet.value.to_string()
                } else {
                    "–".into()
                }),
        )
        .child(
            line(16., 20.)
                .pb(px(10.))
                .pl(px(4.))
                .text_color(muted)
                .font_weight(FontWeight::SEMIBOLD)
                .child(format!("/{MOST}")),
        );
    let service = service_name(sheet.service, cx);
    let changed = sheet.value > 0 && sheet.rated != Some(f64::from(sheet.value));
    let value = sheet.value;
    let remove = sheet.rated.map(|_| {
        dialog::Button::plain(tr(cx, "action_remove", "Remove"), |v, _, cx| {
            v.save_rating(None, cx)
        })
        .enabled(!sheet.saving)
    });
    let save = dialog::Button::accent(tr(cx, "action_save", "Save"), move |v, _, cx| {
        v.save_rating(Some(value), cx)
    })
    .enabled(changed && !sheet.saving);
    let buttons = remove.into_iter().chain([save]).collect();
    let content = div()
        .w_full()
        .flex()
        .flex_col()
        .items_center()
        .px(px(24.))
        .pt(px(12.))
        .pb(px(16.))
        .child(
            line(14., 18.)
                .text_color(rgb(dialog::TEXT_SECONDARY))
                .font_weight(FontWeight::SEMIBOLD)
                .child(tr(cx, "rating_your_rating", "Your rating")),
        )
        .child(
            line(18., 24.)
                .mt(px(6.))
                .max_w_full()
                .text_center()
                .line_clamp(2)
                .font_weight(FontWeight::SEMIBOLD)
                .child(sheet.title.name.clone()),
        )
        .child(score.mt(px(20.)))
        .child(stars(sheet, accent, cx))
        .child(line(12., 16.).mt(px(16.)).text_color(muted).child(text(
            cx,
            "rating_syncs_to",
            "Syncs to %1$s",
            &[Arg::Text(service)],
        )))
        .child(
            dialog::buttons("rating", buttons, a, cx)
                .w_full()
                .mt(px(24.))
                .flex()
                .gap(px(10.)),
        );
    let panel = div()
        .id("rating-sheet")
        .role(Role::Dialog)
        .aria_label(tr(cx, "rating_your_rating", "Your rating"))
        .occlude()
        .w_full()
        .max_w(px(620.))
        .p(px(1.))
        .rounded(px(28.))
        // The thin edge is lighter at the top.
        .bg(linear_gradient(
            180.,
            linear_color_stop(rgb(0x3a3a3a), 0.),
            linear_color_stop(rgb(0x1e1e1e), 1.),
        ))
        .child(
            div()
                .w_full()
                .rounded(px(27.))
                .bg(dialog::surface(a))
                .text_color(rgb(TEXT))
                .flex()
                .flex_col()
                .items_center()
                .child(
                    div()
                        .mt(px(10.))
                        .mb(px(4.))
                        .w(px(36.))
                        .h(px(4.))
                        .rounded_full()
                        .bg(rgb(0x3a4040)),
                )
                .child(content),
        );
    let drag = |v: &mut Player, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Player>| {
        let held = event.pressed_button == Some(MouseButton::Left);
        let dragging = v.app().rating.as_mut().map(|sheet| {
            sheet.dragging &= held;
            sheet.dragging
        });
        if dragging == Some(true) {
            v.point_rating(event.position.x, cx);
        }
    };
    let drop = |v: &mut Player, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Player>| {
        if let Some(sheet) = v.app().rating.as_mut() {
            sheet.dragging = false;
        }
    };
    Some(
        div()
            .id("rating-layer")
            .absolute()
            .inset_0()
            .occlude()
            .track_focus(&sheet.focus)
            .tab_group()
            .on_key_down(cx.listener(|v, event: &KeyDownEvent, _, cx| v.rating_key(event, cx)))
            .on_mouse_move(cx.listener(drag))
            .on_mouse_up(MouseButton::Left, cx.listener(drop))
            .child(
                div()
                    .id("rating-scrim")
                    .absolute()
                    .inset_0()
                    .bg(rgba(0x0000008f))
                    .on_click(cx.listener(|v, _, window, cx| {
                        v.close_rating(window, cx);
                    })),
            )
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .p(px(10.))
                    .flex()
                    .justify_center()
                    .child(panel),
            ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn each_half_star_is_a_point() {
        assert_eq!(point_at(0., 0., 250.), 1);
        assert_eq!(point_at(25., 0., 250.), 1);
        assert_eq!(point_at(26., 0., 250.), 2);
        assert_eq!(point_at(400., 100., 250.), 10);
        assert_eq!([filled(7, 2), filled(7, 3), filled(7, 4)], [1., 0.5, 0.]);
        assert_eq!((shown(8.), shown(8.5)), ("8".into(), "8.5".into()));
    }
    #[test]
    fn only_the_stars_that_fill_pop_one_after_the_other() {
        assert_eq!(popped(4, 8, 0, 50.), (0., false));
        assert!(popped(4, 8, 2, 50.).0 > 0.);
        let (waiting, moving) = popped(4, 8, 3, 30.);
        assert!(waiting == 0. && moving);
        assert!((popped(4, 8, 2, GROW).0 - POP).abs() < 0.01);
        assert_eq!(popped(4, 8, 2, GROW + SHRINK), (0., false));
        assert_eq!(popped(8, 4, 1, 50.), (0., false));
    }
}
