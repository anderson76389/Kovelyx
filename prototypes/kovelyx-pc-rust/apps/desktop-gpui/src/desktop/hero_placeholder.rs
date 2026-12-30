//! Native Home loading paint. Actual metadata/artwork state and ownership stay with Home.
use gpui::{
    Bounds, Canvas, Pixels, Window, canvas, fill, linear_color_stop, linear_gradient, point, prelude::*, px,
    rgb, size,
};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum PendingKind {
    Metadata,
    Artwork,
}

/// Only genuine unsettled requests count as pending. A real item wins over a
/// catalog refresh; terminal artwork failure falls back to actual title/content.
pub(super) fn pending_kind(
    enabled: bool,
    has_item: bool,
    resolving_sources: bool,
    active_artwork_pending: bool,
    terminal_failure: bool,
) -> Option<PendingKind> {
    if !enabled || terminal_failure {
        None
    } else if has_item {
        active_artwork_pending.then_some(PendingKind::Artwork)
    } else {
        resolving_sources.then_some(PendingKind::Metadata)
    }
}

#[derive(Clone, Copy)]
pub(super) struct PlaceholderOptions {
    /// RGB theme background, not an artwork sample.
    pub background: u32,
    /// Existing shell/hero layout paddings, in logical pixels.
    pub section_padding: f32,
    pub bottom_padding: f32,
    /// True only when this Home view is current/active.
    pub active: bool,
    /// Hold stable for the current pending episode. Do not reset on each render.
    pub started: Instant,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Frame {
    phase: f32,
    animate: bool,
}

fn animation(elapsed: Duration, active: bool, visible: bool, reduced: bool) -> Frame {
    let animate = active && visible && !reduced;
    Frame {
        animate,
        phase: if animate {
            (elapsed.as_secs_f64() % 2.4 / 2.4) as f32
        } else {
            0.
        },
    }
}

/// Sizes itself to the caller's existing hero slot. Draw behind real artwork
/// and metadata when PendingKind::Artwork; never obscure ready content/video.
pub(super) fn placeholder(kind: PendingKind, options: PlaceholderOptions) -> Canvas<Frame> {
    canvas(
        move |bounds, window, cx| {
            let clock = cx.background_executor().now();
            let visible = window.is_visible() && bounds.intersects(&window.content_mask().bounds);
            let f = animation(
                clock.saturating_duration_since(options.started),
                options.active,
                visible,
                cx.reduce_motion(),
            );
            if f.animate {
                window.request_animation_frame();
            }
            f
        },
        move |bounds, frame, window, _| {
            paint(
                bounds,
                kind,
                options,
                frame.phase,
                f32::from(window.viewport_size().width),
                window,
            );
        },
    )
    .size_full()
}

/// One rounded block of a loading row, lit by the same sweep as the hero's.
pub(super) fn skeleton(radius: f32, started: Instant, active: bool) -> Canvas<Frame> {
    canvas(
        move |bounds, window, cx| {
            let visible = window.is_visible() && bounds.intersects(&window.content_mask().bounds);
            let now = cx.background_executor().now();
            let elapsed = now.saturating_duration_since(started);
            let frame = animation(elapsed, active, visible, cx.reduce_motion());
            if frame.animate {
                window.request_animation_frame();
            }
            frame
        },
        move |bounds, frame, window, _| {
            let width = f32::from(bounds.size.width);
            let root = f32::from(window.viewport_size().width).max(width);
            let band = root * 0.7;
            let start = (root + band) * frame.phase - band - f32::from(bounds.origin.x);
            let white = rgb(0xffffff);
            // Narrow against the sweep, so its two ends are enough to shade it.
            let brush = linear_gradient(
                90.,
                linear_color_stop(white.opacity(white_alpha(0., start, band)), 0.),
                linear_color_stop(white.opacity(white_alpha(width, start, band)), 1.),
            );
            window.paint_quad(fill(bounds, brush).corner_radii(px(radius)));
        },
    )
    .size_full()
}

/// `offset` from `origin`, on a whole device pixel. Fills that touch must share the same edge: at a
/// fractional display scale each one is rounded on its own, and two of them would darken the same
/// column twice.
pub(super) fn shared_edge(origin: Pixels, offset: f32, scale: f32) -> f32 {
    let origin = f32::from(origin);
    ((origin + offset) * scale).round() / scale - origin
}

fn bounds_at(b: Bounds<Pixels>, x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
    Bounds {
        origin: b.origin + point(px(x), px(y)),
        size: size(px(w), px(h)),
    }
}

const POSITIONS: [f32; 5] = [0., 0.25, 0.5, 0.75, 1.];
const ALPHAS: [f32; 5] = [0.06, 0.074, 0.10, 0.074, 0.06];

fn white_alpha(x: f32, band_start: f32, band_width: f32) -> f32 {
    let t = (x - band_start) / band_width;
    if !(0. ..=1.).contains(&t) {
        return ALPHAS[0];
    }
    for i in 0..4 {
        if t <= POSITIONS[i + 1] {
            let u = (t - POSITIONS[i]) / (POSITIONS[i + 1] - POSITIONS[i]);
            return ALPHAS[i] + (ALPHAS[i + 1] - ALPHAS[i]) * u;
        }
    }
    ALPHAS[4]
}

pub(super) fn paint(
    b: Bounds<Pixels>,
    kind: PendingKind,
    options: PlaceholderOptions,
    phase: f32,
    root_width: f32,
    window: &mut Window,
) {
    let w = f32::from(b.size.width);
    let h = f32::from(b.size.height);
    if !w.is_finite() || !h.is_finite() || w <= 0. || h <= 0. {
        return;
    }
    let bg = rgb(options.background);
    let white = rgb(0xffffff);
    let root = root_width.max(w);
    let band = root * 0.7;
    // Shared root-space sweep based on the publicly documented release.
    let start = (root + band) * phase - band - f32::from(b.origin.x);
    window.paint_quad(fill(b, bg));
    // GPUI 0.3 exposes two-stop gradients. Split the exact five-stop ramp
    // into contiguous native gradient quads, without a bitmap or texture.
    let mut cuts = [
        0.,
        w,
        start,
        start + band * 0.25,
        start + band * 0.5,
        start + band * 0.75,
        start + band,
    ];
    let scale = window.scale_factor();
    for x in &mut cuts {
        *x = shared_edge(b.origin.x, *x, scale).clamp(0., w);
    }
    cuts.sort_by(f32::total_cmp);
    for pair in cuts.windows(2) {
        let (x0, x1) = (pair[0], pair[1]);
        if x1 <= x0 {
            continue;
        }
        let gradient = linear_gradient(
            90.,
            linear_color_stop(white.opacity(white_alpha(x0, start, band)), 0.),
            linear_color_stop(white.opacity(white_alpha(x1, start, band)), 1.),
        );
        window.paint_quad(fill(bounds_at(b, x0, 0., x1 - x0, h), gradient));
    }

    // Original background scrim with four evenly spaced stops, then 300px fade.
    let stops = [0.02, 0.12, 0.34, 0.78];
    for i in 0..3 {
        let y = shared_edge(b.origin.y, h * i as f32 / 3., scale);
        let to = shared_edge(b.origin.y, h * (i + 1) as f32 / 3., scale);
        window.paint_quad(fill(
            bounds_at(b, 0., y, w, to - y),
            linear_gradient(
                180.,
                linear_color_stop(bg.opacity(stops[i]), 0.),
                linear_color_stop(bg.opacity(stops[i + 1]), 1.),
            ),
        ));
    }
    let fade = h.min(300.);
    window.paint_quad(fill(
        bounds_at(b, 0., h - fade, w, fade),
        linear_gradient(
            180.,
            linear_color_stop(bg.opacity(0.), 0.),
            linear_color_stop(bg, 1.),
        ),
    ));

    if kind == PendingKind::Artwork {
        return;
    }
    // Metadata-only silhouette: no invented movie title, card, CTA or action.
    let left = options.section_padding.max(0.).min(w);
    let available = (w - 2. * left).max(0.);
    let logo_width = (w * 0.58 * 0.74).min(760. * 0.74).min(available);
    let meta_width = 156_f32.min(available);
    let meta_y = h - options.bottom_padding.max(0.) - 14. - 8. - 10.;
    let logo_y = meta_y - 12. - 32.;
    for (width, y, height, radius) in [
        (logo_width, logo_y, 32_f32, 8_f32),
        (meta_width, meta_y, 10_f32, 6_f32),
    ] {
        if width <= 0. || y < 0. || y + height > h {
            continue;
        }
        // Preserve rounded blocks using the same sweep. Their two-stop
        // gradient approximates the release's five stops within each block.
        let brush = linear_gradient(
            90.,
            linear_color_stop(white.opacity(white_alpha(left, start, band)), 0.),
            linear_color_stop(white.opacity(white_alpha(left + width, start, band)), 1.),
        );
        window.paint_quad(
            fill(bounds_at(b, left, y, width, height), brush).corner_radii(px(radius.min(height / 2.))),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn touching_fills_meet_on_a_device_pixel() {
        for scale in [1., 1.25, 1.5, 1.75, 2.] {
            for stop in [0.08, 0.16, 0.26, 0.36, 0.46, 0.54] {
                let edge = shared_edge(px(68.), 1305.6 * stop, scale) + 68.;
                let device = edge * scale;
                assert!((device - device.round()).abs() < 1e-3, "{scale} {stop}");
                assert!((edge - 68. - 1305.6 * stop).abs() <= 0.5 / scale + 1e-3);
            }
        }
    }
    #[test]
    fn only_actual_pending_states_paint() {
        assert_eq!(
            pending_kind(true, false, true, false, false),
            Some(PendingKind::Metadata)
        );
        assert_eq!(pending_kind(true, true, true, false, false), None);
        assert_eq!(
            pending_kind(true, true, false, true, false),
            Some(PendingKind::Artwork)
        );
        for (enabled, item, source, art, error) in [
            (false, false, true, true, false),
            (true, false, false, false, false),
            (true, false, true, false, true),
            (true, true, true, true, true),
            (true, true, false, false, false),
        ] {
            assert_eq!(pending_kind(enabled, item, source, art, error), None);
        }
    }
    #[test]
    fn motion_policy_and_band_interpolation() {
        let t = Duration::from_millis(1200);
        let frame = animation(t, true, true, false);
        assert!(frame.animate);
        assert!((frame.phase - 0.5).abs() < 0.0001);
        assert_eq!(
            animation(Duration::from_millis(2400), true, true, false).phase,
            0.
        );
        for (active, visible, reduced) in [(false, true, false), (true, false, false), (true, true, true)] {
            let f = animation(t, active, visible, reduced);
            assert!(!f.animate);
            assert_eq!(f.phase, 0.);
        }
        assert_eq!(white_alpha(-2., 0., 100.), 0.06);
        assert_eq!(white_alpha(25., 0., 100.), 0.074);
        assert_eq!(white_alpha(50., 0., 100.), 0.10);
    }
}

#[cfg(all(test, target_os = "linux", feature = "offscreen-fixtures"))]
mod gpui_tests {
    use super::*;
    use gpui::{AppContext, Context, HeadlessAppContext, Render, TestAppContext, WindowVisibility, div};
    use std::sync::Arc;
    struct Specimen {
        kind: PendingKind,
        phase: f32,
        active: bool,
        actual: bool,
        offscreen: bool,
        pending: bool,
        started: Instant,
    }
    impl Render for Specimen {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let s = PlaceholderOptions {
                background: 0x0d0d0d,
                section_padding: 40.,
                bottom_padding: 40.,
                active: self.active,
                started: self.started,
            };
            let kind = self.kind;
            if self.actual {
                let root = div().size_full().relative();
                root.when(self.pending, |root| {
                    root.child(
                        placeholder(kind, s)
                            .absolute()
                            .top(px(if self.offscreen { 10000. } else { 0. }))
                            .left(px(0.))
                            .size_full(),
                    )
                })
            } else {
                let phase = self.phase;
                div().size_full().child(
                    canvas(
                        |_, _, _| (),
                        move |b, _, w, _| paint(b, kind, s, phase, f32::from(w.viewport_size().width), w),
                    )
                    .size_full(),
                )
            }
        }
    }

    #[gpui::test]
    fn real_frame_request_stops_when_hidden_reduced_or_offscreen(cx: &mut TestAppContext) {
        let start = cx.background_executor.now();
        let (view, v) = cx.add_window_view(|_, _| Specimen {
            kind: PendingKind::Metadata,
            phase: 0.,
            active: true,
            actual: true,
            offscreen: false,
            pending: true,
            started: start,
        });
        v.simulate_visibility_change(WindowVisibility::Visible);
        let draw_count = |v: &mut gpui::VisualTestContext| {
            v.update(|w, c| {
                w.simulate_next_frame(c);
                w.draw(c).clear(c);
                w.simulate_next_frame(c)
            })
        };
        assert_eq!(draw_count(v), 1);
        v.update(|_, c| c.set_reduce_motion(true));
        assert_eq!(draw_count(v), 0);
        v.update(|_, c| c.set_reduce_motion(false));
        v.simulate_visibility_change(WindowVisibility::Hidden);
        assert_eq!(draw_count(v), 0);
        v.simulate_visibility_change(WindowVisibility::Visible);
        v.update(|_, c| {
            view.update(c, |s, c| {
                s.offscreen = true;
                c.notify();
            })
        });
        assert_eq!(draw_count(v), 0);
        v.update(|_, c| {
            view.update(c, |s, c| {
                s.offscreen = false;
                s.active = false;
                c.notify();
            })
        });
        assert_eq!(draw_count(v), 0);
        v.update(|_, c| {
            view.update(c, |s, c| {
                s.active = true;
                s.pending = false;
                c.notify();
            })
        });
        assert_eq!(draw_count(v), 0);
        println!(
            "actual animation callbacks visible=1 reduced-motion=0 hidden=0 offscreen=0 inactive-home=0 resolved=0"
        );
    }

    #[test]
    fn actual_headless_two_phase_paint_and_metadata_silhouette() {
        let mut app = HeadlessAppContext::with_platform(
            gpui_platform::current_platform(true).text_system(),
            Arc::new(()),
            gpui_platform::current_headless_renderer,
        );
        let start = app.background_executor().now();
        for width in [1024_u32, 720] {
            let mut frames = Vec::new();
            for (kind, phase) in [
                (PendingKind::Metadata, 0.),
                (PendingKind::Metadata, 0.5),
                (PendingKind::Artwork, 0.),
            ] {
                let h = 460_u32;
                let handle = app
                    .open_window(size(px(width as f32), px(h as f32)), move |_, c| {
                        c.new(|_| Specimen {
                            kind,
                            phase,
                            active: true,
                            actual: false,
                            offscreen: false,
                            pending: true,
                            started: start,
                        })
                    })
                    .unwrap();
                app.simulate_window_scale_factor_change(handle.into(), 1.);
                app.update_window(handle.into(), |_, w, c| w.draw(c).clear(c))
                    .unwrap();
                let frame = app.capture_screenshot(handle.into()).unwrap();
                assert_eq!(frame.dimensions(), (width, h));
                frames.push(frame);
            }
            let changed = frames[0]
                .pixels()
                .zip(frames[1].pixels())
                .filter(|(a, b)| a != b)
                .count();
            let silhouettes = frames[0]
                .pixels()
                .zip(frames[2].pixels())
                .filter(|(a, b)| a != b)
                .count();
            assert!(changed > width as usize * 100, "moving native shimmer absent");
            assert!(
                silhouettes > 1000 && silhouettes < width as usize * 50,
                "metadata blocks absent or artwork layer painted extra"
            );
            let bottom = frames[0].get_pixel(width / 2, 459).0;
            // Last pixel is sampled at its center, not the mathematical edge.
            assert!(bottom[..3].iter().all(|c| c.abs_diff(13) <= 1));
            assert!(frames[0].get_pixel(width / 2, 1).0[0] > bottom[0]);
            println!(
                "viewport={width}x460 two-phase changed={changed}, metadata-only silhouette changed={silhouettes}"
            );
        }
    }
}
