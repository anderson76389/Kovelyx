//! The title's picture behind its sources (`StreamDestination.kt`). A window wider than 16:9 has it
//! at the left, and it fades into a color of its own under the list.
use super::super::{
    art::Pan,
    backdrop::{Piece, side_shade, stripes},
    details::backdrop_tint,
    shell, *,
};
use gpui::{Div, div, linear_color_stop, linear_gradient, prelude::*, px, rgb, rgba};

/// `STREAM_RESULTS_WIDE_ASPECT`: a wider window crops the picture.
const CROPPED: f32 = 26. / 9.;
/// The side the list is on.
const LIST_SIDE: [(f32, f32); 6] = [
    (0., 0.),
    (0.14, 0.06),
    (0.38, 0.35),
    (0.66, 0.82),
    (0.88, 0.98),
    (1., 1.),
];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Frame {
    Window,
    /// The whole picture, or what covers this width of the window.
    Left {
        width: f32,
        whole: bool,
    },
}
fn frame(width: f32, height: f32) -> Frame {
    let aspect = width / height.max(1.);
    if aspect <= 16. / 9. {
        return Frame::Window;
    }
    let wide = height * 16. / 9. + (width - height * CROPPED).max(0.);
    Frame::Left {
        width: wide.min(width),
        whole: aspect <= CROPPED,
    }
}

/// How wide the side with the title is: over the whole picture once the window is twice as wide as
/// it is tall, and what the list leaves otherwise.
pub(super) fn title_width(width: f32, height: f32, left: f32) -> f32 {
    match frame(width, height) {
        Frame::Left { width: wide, .. } if width >= height * 2. => wide,
        _ => left,
    }
}

pub(super) fn view(m: &MetaDetails, a: &Desktop, (width, height): (f32, f32)) -> Div {
    let base = shell::colors(a).background.to_rgb_u32();
    let picture = m.background.as_ref().or(m.poster.as_ref());
    let cache = a.data.as_ref().and_then(|data| data.images.as_ref());
    let shown = cache.zip(picture);
    let frame = frame(width, height);
    let (wide, whole) = match frame {
        Frame::Window => (width, false),
        Frame::Left { width, whole } => (width, whole),
    };
    let art = shown.map(|(cache, url)| {
        let (cache, url) = (cache.clone(), url.clone());
        let art = if whole {
            a.artwork.whole(cache, url)
        } else {
            let pan = Pan {
                x: 0.,
                y: 0.,
                zoom: 1.,
                from_top: false,
            };
            a.artwork.banner(cache, url, pan, Piece::whole(height))
        };
        art.absolute().inset_0().size_full()
    });
    let layer = div().absolute().inset_0().overflow_hidden();
    let place = div().absolute().top_0().left_0().bottom_0().w(px(wide));
    if frame == Frame::Window {
        // From 20 to 60 % black.
        let shade = linear_gradient(
            180.,
            linear_color_stop(rgba(0x33), 0.),
            linear_color_stop(rgba(0x99), 1.),
        );
        let shade = div().absolute().inset_0().bg(shade);
        return layer.bg(rgb(base)).child(place.children(art)).child(shade);
    }
    let swatch = shown.and_then(|(_, url)| a.artwork.detail_swatch(url));
    let color = backdrop_tint(swatch, base);
    let side = side_shade(stripes(height, false, 1.), wide, color, &LIST_SIDE, 1.);
    let side = side.absolute().inset_0().size_full();
    layer.bg(rgb(color)).child(place.children(art).child(side))
}

/// The corners of the panel.
const RADIUS: f32 = 24.;

/// How dark the shade of the backdrop is at `x`, a share of the picture's width.
fn side_alpha(x: f32) -> f32 {
    let mut pairs = LIST_SIDE.windows(2);
    let pair = pairs.find(|pair| x <= pair[1].0);
    pair.map_or(1., |pair| {
        let ((start, from), (end, to)) = (pair[0], pair[1]);
        from + (to - from) * ((x - start) / (end - start)).clamp(0., 1.)
    })
}

/// Where the shade behind a panel from `left` to `right` changes its slope. A piece at an end is as
/// wide as the panel's corners at least, because it draws them.
fn bends(left: f32, right: f32, wide: f32) -> Vec<f32> {
    let inside = |x: &f32| *x > left + RADIUS && *x < right - RADIUS;
    let stops = LIST_SIDE.iter().map(|(stop, _)| stop * wide).filter(inside);
    std::iter::once(left).chain(stops).chain([right]).collect()
}

/// The panel's ground (`hazeEffect(blurRadius = 56.dp)` under 36 % black): what `view` draws behind
/// it, blurred. GPUI cannot blur what it has drawn, so this draws the picture again. `edges` are the
/// panel's in a window of this size: left, top, right and bottom.
pub(super) fn glass(m: &MetaDetails, a: &Desktop, (width, height): (f32, f32), edges: [f32; 4]) -> Div {
    let [left, top, right, bottom] = edges;
    let base = shell::colors(a).background.to_rgb_u32();
    let picture = m.background.as_ref().or(m.poster.as_ref());
    let cache = a.data.as_ref().and_then(|data| data.images.as_ref());
    let veil = div()
        .absolute()
        .inset_0()
        .rounded(px(RADIUS))
        .bg(rgba(0x0000005c));
    let layer = div().absolute().inset_0();
    let Some((cache, url)) = cache.zip(picture) else {
        return layer.child(veil);
    };
    let frame = frame(width, height);
    let (wide, whole) = match frame {
        Frame::Window => (width, false),
        Frame::Left { width, whole } => (width, whole),
    };
    let place = (gpui::point(left, top), gpui::size(wide, height));
    let picture = a.artwork.glass(cache.clone(), url.clone(), place, whole, RADIUS);
    let picture = picture.absolute().inset_0().size_full();
    if !a.artwork.has_glass(url) {
        // Its first frame starts the picture; until then the backdrop itself shows through.
        return layer.child(picture).child(veil);
    }
    let round = || div().absolute().inset_0().rounded(px(RADIUS));
    if frame == Frame::Window {
        let dark = |y: f32| rgba(((0.2 + 0.4 * y / height) * 255.).round() as u32);
        let shade = linear_gradient(
            180.,
            linear_color_stop(dark(top), 0.),
            linear_color_stop(dark(bottom), 1.),
        );
        let ground = round().bg(rgb(base));
        return layer
            .child(ground)
            .child(picture)
            .child(round().bg(shade))
            .child(veil);
    }
    let color = backdrop_tint(a.artwork.detail_swatch(url), base);
    let bends = bends(left, right, wide);
    let shade = gpui::canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let scale = window.scale_factor();
            let edge = |x: f32| {
                let from = bounds.origin.x;
                bounds.left() + px(super::super::hero_placeholder::shared_edge(from, x - left, scale))
            };
            let tint = |x: f32| rgba(color << 8 | (side_alpha(x / wide) * 255.).round() as u32);
            let last = bends.len() - 2;
            for (n, pair) in bends.windows(2).enumerate() {
                let piece = gpui::Bounds::from_corners(
                    gpui::point(edge(pair[0]), bounds.top()),
                    gpui::point(edge(pair[1]), bounds.bottom()),
                );
                let fade = linear_gradient(
                    90.,
                    linear_color_stop(tint(pair[0]), 0.),
                    linear_color_stop(tint(pair[1]), 1.),
                );
                let corner = |at: usize| px(if n == at { RADIUS } else { 0. });
                window.paint_quad(gpui::fill(piece, fade).corner_radii(gpui::Corners {
                    top_left: corner(0),
                    bottom_left: corner(0),
                    top_right: corner(last),
                    bottom_right: corner(last),
                }));
            }
        },
    );
    let shade = shade.absolute().inset_0().size_full();
    layer
        .child(round().bg(rgb(color)))
        .child(picture)
        .child(shade)
        .child(veil)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wide_window_has_the_picture_at_its_left() {
        assert_eq!(frame(1_600., 900.), Frame::Window);
        let left = |width, whole| Frame::Left { width, whole };
        assert_eq!(frame(2_100., 900.), left(1_600., true));
        assert_eq!(frame(3_200., 900.), left(2_200., false));
        // The title is over the picture, which goes on under the list.
        assert_eq!(title_width(2_100., 900., 1_140.), 1_600.);
        assert_eq!(title_width(1_700., 900., 680.), 680.);
        assert_eq!(title_width(1_200., 900., 480.), 480.);
    }

    #[test]
    fn the_glass_has_the_shade_of_what_is_behind_it() {
        assert_eq!(side_alpha(0.), 0.);
        assert!((side_alpha(0.26) - 0.205).abs() < 1e-4);
        assert_eq!(side_alpha(0.88), 0.98);
        assert_eq!(side_alpha(1.2), 1.);
        // From 40 % of a window 1,500 wide, over a picture 1,400 wide.
        let bends = bends(600., 1_488., 1_400.);
        assert_eq!(bends, [600., 0.66 * 1_400., 0.88 * 1_400., 1_400., 1_488.]);
        // A bend in the corner is left out.
        assert_eq!(
            super::bends(530., 1_410., 1_400.),
            [530., 0.66 * 1_400., 0.88 * 1_400., 1_410.]
        );
    }
}
