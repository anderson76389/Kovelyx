//! A decorative desktop metadata-skeleton transition. The caller retains the
//! real hero subtree once, never puts it inside the opacity wrapper.
use super::hero_placeholder::{PendingKind, PlaceholderOptions, paint};
use gpui::{Div, canvas, div, prelude::*};
use std::{
    cell::Cell,
    rc::Rc,
    time::{Duration, Instant},
};

const LENGTH: Duration = Duration::from_millis(320);

/// A monotonically changed, caller-owned scope (profile/session + Home entry).
/// NoSlot immediately removes any previous decoration; Reserved and Ready both
/// use Content. Artwork-only loading is separate from this metadata transition.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum HeroSlot {
    NoSlot,
    MetadataPending,
    Content,
}

#[derive(Clone, Copy)]
struct Tween {
    start: Instant,
    from: f32,
    to: f32,
}

impl Tween {
    fn sample(self, now: Instant) -> (f32, bool) {
        let t = now.saturating_duration_since(self.start).as_secs_f32() / LENGTH.as_secs_f32();
        if t >= 1. {
            (self.to, false)
        } else {
            (self.from + (self.to - self.from) * eased(t), true)
        }
    }
}

// Compose tween() defaults to FastOutSlowInEasing, Bézier (0.4,0,0.2,1).
// Invert x rather than treating time as the curve parameter.
fn eased(t: f32) -> f32 {
    if t <= 0. || t >= 1. {
        return t.clamp(0., 1.);
    }
    let (mut lo, mut hi) = (0., 1.);
    for _ in 0..20 {
        let u = (lo + hi) * 0.5;
        let v = 1. - u;
        let x = 1.2 * v * v * u + 0.6 * v * u * u + u * u * u;
        if x < t {
            lo = u;
        } else {
            hi = u;
        }
    }
    let u = (lo + hi) * 0.5;
    u * u * (3. - 2. * u)
}

#[derive(Default)]
pub(super) struct HeroFade {
    scope: Option<u64>,
    slot: Option<HeroSlot>,
    tween: Option<Tween>,
    // Canvas tells the next render if actual bounds were clipped/hidden.
    // Replace on scope changes so stale elements cannot affect a new profile.
    occluded: Rc<Cell<bool>>,
}

impl HeroFade {
    fn target(&self) -> f32 {
        if self.slot == Some(HeroSlot::MetadataPending) {
            1.
        } else {
            0.
        }
    }

    fn sample(&self, now: Instant) -> (f32, bool) {
        self.tween
            .map(|t| t.sample(now))
            .unwrap_or((self.target(), false))
    }

    /// Call on every Home render, even when no slot or inactive. Pass false
    /// for enabled animation when reduced motion, hidden window or inactive.
    pub(super) fn update(&mut self, scope: u64, slot: HeroSlot, motion: bool, now: Instant) {
        let old_slot = self.slot;
        let (from, running) = self.sample(now);
        let same_scope = self.scope == Some(scope);
        if !same_scope {
            self.occluded = Rc::new(Cell::new(false));
        }
        let visible = !self.occluded.get();
        self.scope = Some(scope);
        self.slot = Some(slot);
        if !same_scope
            || !motion
            || !visible
            || slot == HeroSlot::NoSlot
            || old_slot == Some(HeroSlot::NoSlot)
            || old_slot.is_none()
        {
            self.tween = None;
        } else if old_slot != Some(slot) {
            let to = self.target();
            self.tween = (from != to).then_some(Tween {
                start: now,
                from,
                to,
            });
        } else if !running {
            self.tween = None;
        }
    }

    /// Append as the final decorative child of the *existing* relative hero
    /// slot. No ID, handler, tab stop, semantic role, or mouse blocking.
    /// Caller uses actual metadata controls underneath only once.
    pub(super) fn overlay(
        &self,
        options: impl FnOnce() -> PlaceholderOptions,
        now: Instant,
    ) -> Option<Div> {
        let (alpha, transitioning) = self.sample(now);
        let pending = self.target() == 1.;
        if alpha <= 0. && !transitioning {
            return None;
        }
        let options = options();
        let occluded = self.occluded.clone();
        let layer = canvas(
            move |bounds, window, cx| {
                let drawable =
                    window.is_visible() && bounds.intersects(&window.content_mask().bounds);
                occluded.set(!drawable || !options.active);
                let motion = drawable && options.active && !cx.reduce_motion();
                if motion && (pending || transitioning) {
                    window.request_animation_frame();
                }
                let clock = cx.background_executor().now();
                let phase = if motion {
                    (clock
                        .saturating_duration_since(options.started)
                        .as_secs_f64()
                        % 2.4
                        / 2.4) as f32
                } else {
                    0.
                };
                // A reduced-motion/hidden exit must not leave a residual.
                (drawable && (pending || motion), phase)
            },
            move |bounds, (show, phase), window, _| {
                if show {
                    paint(
                        bounds,
                        PendingKind::Metadata,
                        options,
                        phase,
                        f32::from(window.viewport_size().width),
                        window,
                    );
                }
            },
        )
        .size_full();
        Some(
            div()
                .absolute()
                .inset_0()
                .size_full()
                .opacity(alpha)
                .child(layer),
        )
    }
}

#[cfg(all(test, target_os = "linux", feature = "offscreen-fixtures"))]
mod tests {
    use super::*;
    use gpui::{
        AppContext, Context, HeadlessAppContext, Modifiers, Render, Role, TestAppContext, Window,
        WindowVisibility, point, px, rgb, size,
    };
    use std::sync::Arc;

    #[test]
    fn state_transitions_and_isolation() {
        let start = Instant::now();
        let delta = |ms| start + Duration::from_millis(ms);
        let mut fade = HeroFade::default();
        fade.update(1, HeroSlot::Content, true, start);
        assert_eq!(fade.sample(start), (0., false));
        assert!(
            fade.overlay(
                || panic!("settled overlay must not evaluate options"),
                start
            )
            .is_none()
        );
        fade.update(2, HeroSlot::MetadataPending, true, start);
        assert_eq!(fade.sample(start), (1., false));
        fade.update(2, HeroSlot::Content, true, start);
        let half = fade.sample(delta(160)).0;
        assert!((half - 0.2244).abs() < 0.002, "half={half}");
        fade.update(2, HeroSlot::Content, true, delta(160));
        assert_eq!(fade.sample(delta(160)), (half, true));
        fade.update(2, HeroSlot::MetadataPending, true, delta(160));
        assert_eq!(fade.sample(delta(160)), (half, true));
        assert_eq!(fade.sample(delta(480)), (1., false));
        fade.update(2, HeroSlot::Content, true, delta(480));
        fade.update(2, HeroSlot::Content, false, delta(500));
        assert_eq!(fade.sample(delta(500)), (0., false));
        fade.update(2, HeroSlot::MetadataPending, true, delta(500));
        fade.occluded.set(true);
        fade.update(2, HeroSlot::Content, true, delta(520));
        assert_eq!(fade.sample(delta(520)), (0., false));
        fade.update(3, HeroSlot::MetadataPending, true, start);
        assert_eq!(fade.sample(start), (1., false));
        fade.update(3, HeroSlot::NoSlot, true, start);
        assert_eq!(fade.sample(start), (0., false));
        fade.update(3, HeroSlot::Content, true, start);
        assert_eq!(fade.sample(start), (0., false));
    }

    struct Specimen {
        fade: HeroFade,
        synthetic_now: Option<Instant>,
        slot: HeroSlot,
        started: Instant,
        clicks: usize,
        active: bool,
        offscreen: bool,
    }

    impl Render for Specimen {
        fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let now = self
                .synthetic_now
                .unwrap_or_else(|| cx.background_executor().now());
            self.fade.update(
                1,
                self.slot,
                self.active && w.is_visible() && !cx.reduce_motion(),
                now,
            );
            let options = PlaceholderOptions {
                background: 0x0d0d0d,
                section_padding: 40.,
                bottom_padding: 40.,
                active: self.active,
                started: self.started,
            };
            let overlay = self.fade.overlay(|| options, now);
            let slot = div().relative().size_full().bg(rgb(0x56799c)).child(
                div()
                    .id("sole-hero-action")
                    .role(Role::Button)
                    .aria_label("Play fixture")
                    .tab_index(0)
                    .absolute()
                    .top(px(40.))
                    .left(px(40.))
                    .w(px(160.))
                    .h(px(45.))
                    .bg(rgb(0xfafafa))
                    .on_click(cx.listener(|s, _, _, _| s.clicks += 1)),
            );
            let slot = slot.children(overlay);
            // Synthetic slot keeps a single actual action underneath the decoration.
            div().size_full().overflow_hidden().child(
                slot.absolute()
                    .top(px(if self.offscreen { 10000. } else { 0. }))
                    .left(px(0.)),
            )
        }
    }

    fn specimen(started: Instant, slot: HeroSlot) -> Specimen {
        let mut fade = HeroFade::default();
        fade.update(1, HeroSlot::MetadataPending, true, started);
        Specimen {
            fade,
            synthetic_now: None,
            slot,
            started,
            clicks: 0,
            active: true,
            offscreen: false,
        }
    }

    #[gpui::test]
    fn actual_event_and_accessibility_and_frame_requests(cx: &mut TestAppContext) {
        let start = cx.background_executor.now();
        let (view, v) = cx.add_window_view(|_, _| specimen(start, HeroSlot::Content));
        v.simulate_visibility_change(WindowVisibility::Visible);
        v.simulate_accessibility_activation();
        v.update(|w, c| w.draw(c).clear(c));
        let tree = v
            .update(|w, _| w.debug_a11y_tree_json())
            .expect("AccessKit tree");
        assert_eq!(tree.matches("Play fixture").count(), 1);
        assert!(tree.contains("\"Button\""));
        v.simulate_click(point(px(80.), px(60.)), Modifiers::none());
        assert_eq!(view.read_with(v, |s, _| s.clicks), 1);
        v.update(|w, c| {
            w.blur(c);
            w.focus_next(c);
            let one = w.focused(c).expect("one real action tab stop");
            w.focus_next(c);
            assert!(
                one.is_focused(w),
                "decorative overlay must not create another tab stop"
            );
            w.focus_prev(c);
            assert!(one.is_focused(w));
        });
        let count = |v: &mut gpui::VisualTestContext| {
            v.update(|w, c| {
                w.simulate_next_frame(c);
                w.draw(c).clear(c);
                w.simulate_next_frame(c)
            })
        };
        assert_eq!(count(v), 1);
        v.update(|_, c| {
            view.update(c, |s, c| {
                s.synthetic_now = Some(start + LENGTH);
                c.notify()
            });
        });
        assert_eq!(count(v), 0);
        v.update(|_, c| {
            view.update(c, |s, c| {
                s.slot = HeroSlot::MetadataPending;
                s.synthetic_now = Some(start + LENGTH);
                c.notify()
            });
        });
        assert_eq!(count(v), 1);
        v.update(|_, c| c.set_reduce_motion(true));
        assert_eq!(count(v), 0);
        v.update(|_, c| c.set_reduce_motion(false));
        v.simulate_visibility_change(WindowVisibility::Hidden);
        assert_eq!(count(v), 0);
        v.simulate_visibility_change(WindowVisibility::Visible);
        v.update(|_, c| {
            view.update(c, |s, c| {
                s.offscreen = true;
                c.notify()
            });
        });
        assert_eq!(count(v), 0);
        v.update(|_, c| {
            view.update(c, |s, c| {
                s.offscreen = false;
                s.active = false;
                c.notify()
            });
        });
        assert_eq!(count(v), 0);
        println!(
            "single AccessKit button, one click and one tab stop; frame callbacks fade=1 complete/reduced/hidden/offscreen/inactive=0"
        );
    }

    #[test]
    fn actual_wgpu_pixels_at_start_half_end() {
        let mut app = HeadlessAppContext::with_platform(
            gpui_platform::current_platform(true).text_system(),
            Arc::new(()),
            gpui_platform::current_headless_renderer,
        );
        let start = app.background_executor().now();
        for width in [1024_u32, 720] {
            let handle = app
                .open_window(size(px(width as f32), px(460.)), |_, cx| {
                    cx.new(|_| specimen(start, HeroSlot::Content))
                })
                .unwrap();
            app.simulate_window_scale_factor_change(handle.into(), 1.);
            let mut frames = Vec::new();
            for ms in [0, 160, 320] {
                app.update_window(handle.into(), |v, w, c| {
                    let view = v.downcast::<Specimen>().unwrap();
                    view.update(c, |s, c| {
                        s.synthetic_now = Some(start + Duration::from_millis(ms));
                        c.notify();
                    });
                    w.draw(c).clear(c);
                })
                .unwrap();
                frames.push(app.capture_screenshot(handle.into()).unwrap());
            }
            assert_eq!(frames[0].dimensions(), (width, 460));
            let x = width / 2;
            let r: Vec<_> = frames.iter().map(|f| f.get_pixel(x, 90).0[0]).collect();
            assert!(
                r[0] < r[1] && r[1] < r[2],
                "expected revealed real backdrop: {r:?}"
            );
            assert_eq!(r[2], 0x56);
            assert_eq!(frames[2].get_pixel(80, 60).0[..3], [250; 3]);
            // Visible-but-inactive Home is still loading: static placeholder
            // must remain drawn even though no animation frames are scheduled.
            app.update_window(handle.into(), |v, w, c| {
                let view = v.downcast::<Specimen>().unwrap();
                view.update(c, |s, c| {
                    s.active = false;
                    s.slot = HeroSlot::MetadataPending;
                    c.notify();
                });
                w.draw(c).clear(c);
            })
            .unwrap();
            let inactive = app.capture_screenshot(handle.into()).unwrap();
            let static_red = inactive.get_pixel(x, 90).0[0];
            assert_eq!(
                static_red, r[0],
                "visible inactive pending skeleton must not blank"
            );
            assert!(inactive.get_pixel(80, 60).0[0] < 250);
            println!("visible inactive static pending red={static_red}");
            println!("synthetic {width}x460 at 0/160/320ms red channel {r:?}");
        }
    }
}
