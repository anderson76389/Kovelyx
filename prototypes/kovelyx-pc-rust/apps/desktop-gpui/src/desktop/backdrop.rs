//! The pictures behind Home and a title's page (`HeroArtwork.kt`, `ArtworkBackdrop.kt`): how they
//! fade into the page, and the blurred copy the Cinematic mode puts behind everything.
use super::{Desktop, hero_placeholder::shared_edge};
use gpui::{Canvas, Div, canvas, div, linear_color_stop, linear_gradient, point, prelude::*, px, rgba};

/// Where the Cinematic background starts to take the picture over, out of its height.
const FEATHER: f32 = 0.58;
/// So many stripes make the fade of a picture where it cannot fade by itself, and that of the shade over it.
const FEATHERS: u8 = 32;
const SHADES: u8 = 96;

/// `ultrawideViewportProgress`: 0 at 16:9, 1 at 32:9.
pub(super) fn ultrawide(width: f32, height: f32) -> f32 {
    const WIDE: f32 = 16. / 9.;
    ((width / height.max(1.) - WIDE) / WIDE).clamp(0., 1.)
}

/// `heroBackdropScrollMotion`: how far the picture lags behind a page scrolled by `offset`, and how
/// much it grows.
pub(super) fn lag(offset: f32, calm: f32) -> (f32, f32) {
    (offset * 0.38 * calm, 1. + (offset * 0.0001).min(0.3) * calm)
}

/// One stripe of the picture, from `top` down, and how much of it shows.
#[derive(Clone, Copy)]
pub(super) struct Stripe {
    pub(super) top: f32,
    pub(super) height: f32,
    pub(super) alpha: f32,
}

/// `featherArtwork`: in the Cinematic mode the picture fades into the page's backdrop towards its bottom,
/// with the shade over it. The shade already goes from side to side, so it fades in stripes.
pub(super) fn stripes(height: f32, feathered: bool, scale: f32) -> Vec<Stripe> {
    stripes_of(SHADES, height, feathered, scale)
}
fn stripes_of(count: u8, height: f32, feathered: bool, scale: f32) -> Vec<Stripe> {
    if !feathered {
        return vec![Stripe {
            top: 0.,
            height,
            alpha: 1.,
        }];
    }
    let edge = |n: u8| {
        let part = FEATHER + (1. - FEATHER) * f32::from(n) / f32::from(count);
        (height * part * scale).round() / scale
    };
    let upper = Stripe {
        top: 0.,
        height: edge(0),
        alpha: 1.,
    };
    std::iter::once(upper)
        .chain((0..count).map(|n| {
            let t = (f32::from(n) + 0.5) / f32::from(count);
            Stripe {
                top: edge(n),
                height: edge(n + 1) - edge(n),
                alpha: 1. - t * t * t * (t * (t * 6. - 15.) + 10.),
            }
        }))
        .collect()
}

/// The part of a picture that a canvas shows.
#[derive(Clone, Copy)]
pub(super) struct Piece {
    /// How far the canvas is below the top of the picture's area, and how high all of that is.
    pub(super) above: f32,
    pub(super) height: f32,
    /// Between these heights of the area the picture fades out.
    pub(super) fade: Option<(f32, f32)>,
}
impl Piece {
    pub(super) fn whole(height: f32) -> Self {
        Self {
            above: 0.,
            height,
            fade: None,
        }
    }
}

/// `alpha` of a picture over an area of this height, which fades out in the Cinematic mode.
pub(super) fn picture(
    height: f32,
    feathered: bool,
    scale: f32,
    alpha: f32,
    draw: impl Fn(Piece) -> Canvas<()>,
) -> Vec<Div> {
    if super::exact::FADES || !feathered {
        let piece = Piece {
            fade: feathered.then_some((height * FEATHER, height)),
            ..Piece::whole(height)
        };
        let area = div().absolute().left_0().right_0().top_0().h(px(height));
        return vec![area.opacity(alpha).child(draw(piece).size_full())];
    }
    stripes_of(FEATHERS, height, feathered, scale)
        .iter()
        .map(|stripe| {
            div()
                .absolute()
                .left_0()
                .right_0()
                .top(px(stripe.top))
                .h(px(stripe.height))
                .opacity(alpha * stripe.alpha)
                .child(
                    draw(Piece {
                        above: stripe.top,
                        ..Piece::whole(height)
                    })
                    .size_full(),
                )
        })
        .collect()
}

/// The side a banner's text is on.
pub(super) const BANNER_SIDE: [(f32, f32); 7] = [
    (0., 0.96),
    (0.08, 0.90),
    (0.16, 0.76),
    (0.26, 0.54),
    (0.36, 0.30),
    (0.46, 0.12),
    (0.54, 0.),
];

/// Darkens the left side of an area `width` wide, by adjacent fills with two stops each.
pub(super) fn side_shade(
    stripes: Vec<Stripe>,
    width: f32,
    color: u32,
    stops: &'static [(f32, f32)],
    strength: f32,
) -> Canvas<()> {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let scale = window.scale_factor();
            let edge = |x| bounds.left() + px(shared_edge(bounds.origin.x, x, scale));
            for stripe in &stripes {
                let shade = |alpha: f32| {
                    let alpha = alpha * strength * stripe.alpha;
                    rgba(color << 8 | (alpha * 255.).round() as u32)
                };
                let top = bounds.top() + px(stripe.top);
                for pair in stops.windows(2) {
                    let ((start, from), (end, to)) = (pair[0], pair[1]);
                    if from.max(to) * strength * stripe.alpha < 0.002 {
                        continue;
                    }
                    let place = gpui::Bounds::from_corners(
                        point(edge(width * start), top),
                        point(edge(width * end), top + px(stripe.height)),
                    );
                    let fade = linear_gradient(
                        90.,
                        linear_color_stop(shade(from), 0.),
                        linear_color_stop(shade(to), 1.),
                    );
                    window.paint_quad(gpui::fill(place, fade));
                }
            }
        },
    )
    .absolute()
    .inset_0()
}

/// `CinematicBackground`: blurred pictures, each with how much of it shows, under a dark veil.
pub(super) fn blurred(a: &Desktop, base: u32, pictures: &[(&String, f32)]) -> Div {
    let mut layer = div().absolute().inset_0().bg(gpui::rgb(base));
    if let Some(cache) = a.data.as_ref().and_then(|d| d.images.as_ref()) {
        for (url, alpha) in pictures {
            let picture = a.artwork.cinematic_backdrop(cache.clone(), (*url).clone());
            let picture = div().absolute().inset_0().child(picture.size_full());
            layer = layer.child(picture.opacity(*alpha));
        }
    }
    layer.child(super::shade::down(0, &[(0., 0.34), (0.55, 0.48), (1., 0.64)], 0.))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_feathered_picture_has_no_gaps() {
        let stripes = stripes(1_175., true, 1.5);
        assert_eq!(stripes.len(), usize::from(SHADES) + 1);
        for pair in stripes.windows(2) {
            assert!((pair[0].top + pair[0].height - pair[1].top).abs() < 1e-2);
            assert!(pair[0].alpha >= pair[1].alpha);
        }
        let last = stripes.last().unwrap();
        assert!((last.top + last.height - 1_175.).abs() < 0.4 && last.alpha < 0.01);
    }
}
