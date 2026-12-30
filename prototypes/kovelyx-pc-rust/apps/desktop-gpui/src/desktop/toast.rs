//! Messages over the page (`NuvioToastHost`), and the indicator of an action that is still running
//! (`NuvioLoadingIndicator`). Neither moves the page.
use super::{motion, *};
use gpui::{
    Animation, AnimationExt, AnyElement, BoxShadow, Div, LineCap, PathBuilder, PathStyle, Role,
    StrokeOptions, canvas, div, point, px, rgb, rgba,
};

/// `showToast`'s own duration. Whole sentences, which the release shows inside its screens, stay
/// long enough to be read.
const SHORTEST: Duration = Duration::from_millis(2_500);
const LONGEST: Duration = Duration::from_millis(8_000);
const PER_LETTER: Duration = Duration::from_millis(60);
const SLIDE: Duration = Duration::from_millis(220);
/// An action shorter than this shows no indicator at all.
const PATIENCE: Duration = Duration::from_millis(250);

impl Desktop {
    /// Shows a message, also when it is the one shown last.
    pub(super) fn notify(&mut self, message: String) {
        self.toasts.seen = None;
        self.notice = Some(message);
    }
}

#[derive(Default)]
pub(super) struct Toasts {
    /// The notice last looked at, so that each one is shown once.
    seen: Option<String>,
    shown: Option<(u64, String)>,
    count: u64,
    timer: Option<gpui::Task<()>>,
}

fn duration(text: &str) -> Duration {
    (PER_LETTER * text.chars().count() as u32).clamp(SHORTEST, LONGEST)
}

/// These pages show the notice in their own place.
fn inline(a: &Desktop) -> bool {
    matches!(a.page, Page::Auth | Page::Starting)
        || matches!(a.page, Page::Profiles(_)) && a.selected_profile.is_some()
}

/// Whether the page itself shows what `loading` stands for.
fn shows_progress(a: &Desktop) -> bool {
    match &a.page {
        Page::Starting | Page::Auth | Page::Catalog(_) | Page::Calendar => true,
        Page::Opening(_) | Page::People(_) => true,
        Page::Streams { .. } => {
            a.stream_fetch == streams::status::FetchState::Loading || a.stream_opening.is_some()
        }
        Page::Section(Section::Search) | Page::EditProfile(_) => true,
        // The four dots of the PIN are full while it is checked.
        Page::Profiles(_) => a.selected_profile.is_some(),
        page => library::own_page(page),
    }
}

/// Looks at the notice once for each frame.
pub(super) fn sync(v: &mut Player, cx: &mut Context<Player>) {
    let a = v.app();
    if a.toasts.seen == a.notice {
        return;
    }
    a.toasts.seen = a.notice.clone();
    let Some(text) = a.notice.clone().filter(|_| !inline(a)) else {
        return;
    };
    let toasts = &mut a.toasts;
    toasts.count += 1;
    let (id, stay) = (toasts.count, duration(&text));
    toasts.shown = Some((id, text));
    toasts.timer = Some(cx.spawn(async move |this, cx| {
        cx.background_executor().timer(stay).await;
        let _ = this.update(cx, |v, cx| {
            if let Some(a) = v.desktop.as_mut()
                && a.toasts.shown.as_ref().is_some_and(|(shown, _)| *shown == id)
            {
                a.toasts.shown = None;
                cx.notify();
            }
        });
    }));
}

pub(super) fn overlay(a: &Desktop) -> Option<AnyElement> {
    let (id, text) = a.toasts.shown.as_ref().filter(|_| !inline(a))?;
    let card = div()
        .max_w_full()
        .px(px(16.))
        .py(px(12.))
        .rounded(px(16.))
        .bg(rgb(shell::colors(a).background_card.to_rgb_u32()))
        .shadow(vec![BoxShadow {
            color: rgba(0x00000059).into(),
            offset: point(px(0.), px(6.)),
            blur_radius: px(18.),
            spread_radius: px(0.),
            inset: false,
        }])
        .text_color(rgb(0xf5f7f8))
        .text_size(px(15.12))
        .line_height(px(21.6))
        .id("toast")
        .role(Role::Status)
        .aria_label(text.clone())
        .child(text.clone());
    Some(
        div()
            .absolute()
            .top(px(12.))
            .left(px(16.))
            .right(px(16.))
            .flex()
            .justify_center()
            .child(card)
            .with_animation(
                ("toast", *id),
                Animation::new(SLIDE).with_easing(motion::ease_out),
                |line, t| line.top(px(12. - 46. * (1. - t))).opacity(t),
            )
            .into_any_element(),
    )
}

/// The running action's indicator in the middle of the window, once it takes a moment.
pub(super) fn busy(a: &Desktop) -> Option<Div> {
    // A question it waits for is over it.
    (a.loading && a.rewatch.is_none() && !shows_progress(a)).then(|| {
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .child(indicator("busy", 40., PATIENCE, a))
    })
}

const CYCLE: Duration = Duration::from_secs(2);

fn arc_at(elapsed: Duration, reduced: bool) -> (f32, f32) {
    if reduced {
        return (-90., 72.);
    }
    let frame = 60. * (elapsed.as_secs_f32() % CYCLE.as_secs_f32()) / CYCLE.as_secs_f32();
    // AndroidX's cubic-bezier(0.333,0,0.667,1) is effectively smoothstep;
    // those x-control rounding errors contribute <0.1° over this range.
    let ease = |v: f32| {
        let v = v.clamp(0., 1.);
        v * v * (3. - 2. * v)
    };
    let start = 99. * ease((frame - 10.) / 50.);
    let end = 1. + 99. * ease(frame / 50.);
    (-90. + frame / 60. * 363. + start * 3.6, (end - start) * 3.6)
}

struct Clock(Instant);

/// `NuvioLoadingIndicator`: a rounded arc that grows and shrinks as it turns.
pub(super) fn indicator(id: &'static str, size: f32, delay: Duration, a: &Desktop) -> Div {
    let color = rgb(shell::colors(a).secondary.to_rgb_u32());
    indicator_in(color, id, size, delay)
}
pub(super) fn indicator_in(color: gpui::Rgba, id: &'static str, size: f32, delay: Duration) -> Div {
    let ring = canvas(
        move |bounds, window, cx| {
            if !window.is_visible() || !bounds.intersects(&window.content_mask().bounds) {
                return None;
            }
            let now = cx.background_executor().now();
            let clock = window.use_keyed_state(id, cx, |_, _| Clock(now));
            let still = cx.reduce_motion();
            window.request_animation_frame();
            let elapsed = now
                .saturating_duration_since(clock.read(cx).0)
                .checked_sub(delay)?;
            Some(arc_at(elapsed, still))
        },
        move |bounds, arc, window, _| {
            let Some((from, sweep)) = arc else { return };
            let scale = size * 0.75 / 350.;
            let (radius, stroke) = (150. * scale, 50. * scale);
            let at = |degrees: f32| {
                let (y, x) = degrees.to_radians().sin_cos();
                bounds.center() + point(px(radius * x), px(radius * y))
            };
            let mut path = PathBuilder::stroke(px(stroke)).with_style(PathStyle::Stroke(StrokeOptions {
                line_width: stroke,
                line_cap: LineCap::Round,
                ..Default::default()
            }));
            path.move_to(at(from));
            let radii = point(px(radius), px(radius));
            path.arc_to(radii, px(0.), sweep > 180., true, at(from + sweep));
            if let Ok(path) = path.build() {
                window.paint_path(path, color);
            }
        },
    );
    div().flex_none().size(px(size)).child(ring.size_full())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn released_ring_rotates_with_a_two_second_period_and_respects_reduced_motion() {
        let early = arc_at(Duration::from_millis(128), false);
        let later = arc_at(Duration::from_millis(832), false);
        assert!(early.1 < 15. && later.1 > 40.);
        assert_ne!(early, later);
        let repeat = arc_at(CYCLE + Duration::from_millis(128), false);
        assert!((repeat.0 - early.0).abs() < 0.001 && (repeat.1 - early.1).abs() < 0.001);
        assert_eq!(
            arc_at(Duration::ZERO, true),
            arc_at(Duration::from_secs(500), true)
        );
    }

    #[test]
    fn a_message_stays_long_enough_to_read() {
        assert_eq!(duration("Saved"), SHORTEST);
        let sentence = "Sign in to a registered account before downloading preferences.";
        assert!(duration(sentence) > Duration::from_secs(3));
        assert_eq!(duration(&sentence.repeat(9)), LONGEST);
    }
}
