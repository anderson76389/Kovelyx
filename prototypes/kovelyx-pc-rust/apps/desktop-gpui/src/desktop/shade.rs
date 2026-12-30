//! Shades that change their slope on the way. A gradient of GPUI has two stops, and pieces of a shade
//! one below the other let the picture under them through where they meet, as a bright line.
use gpui::{Div, div, linear_color_stop, linear_gradient, prelude::*, px, rgba};

/// How much more has to cover what `from` covers in part, for `to` of it to be covered.
fn adds(from: f32, to: f32) -> f32 {
    1. - (1. - to) / (1. - from)
}

/// Gets darker on the way down: at each of these shares of the height so much of `color` covers what
/// is below. Every part is a layer over all of the place, on top of the parts before it.
pub(super) fn down(color: u32, stops: &[(f32, f32)], radius: f32) -> Div {
    let tone = |alpha: f32| rgba(color << 8 | (alpha * 255.).round() as u32);
    let layer = || div().absolute().inset_0().rounded(px(radius));
    let ground = stops.first().map(|(_, alpha)| *alpha).filter(|alpha| *alpha > 0.);
    let parts = stops.windows(2).map(|pair| {
        let ((start, from), (end, to)) = (pair[0], pair[1]);
        let clear = linear_color_stop(tone(0.), start);
        layer().bg(linear_gradient(
            180.,
            clear,
            linear_color_stop(tone(adds(from, to)), end),
        ))
    });
    div()
        .absolute()
        .inset_0()
        .children(ground.map(|alpha| layer().bg(tone(alpha))))
        .children(parts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layers_make_the_same_shade_as_pieces() {
        // 0 at 45 %, 70 % at 78 % and 95 % at the bottom, with what is between on a straight line.
        let (second, share) = (adds(0.7, 0.95), 0.4);
        let covered = 1. - (1. - 0.7) * (1. - second * share);
        assert!((covered - (0.7 + 0.25 * share)).abs() < 1e-6);
        assert!((1. - (1. - 0.7) * (1. - second) - 0.95).abs() < 1e-6);
        assert_eq!(adds(0., 0.7), 0.7);
    }
}
