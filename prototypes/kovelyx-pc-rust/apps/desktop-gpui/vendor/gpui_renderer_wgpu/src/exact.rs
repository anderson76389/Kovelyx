//! Nuvio: pictures for which whole pixels are too coarse, and that fade out towards their bottom. GPUI puts
//! every edge of a picture on a pixel, and of one that is cut off it takes whole pixels of the picture: one
//! that grows or moves slowly trembles. An element has one opacity, so a fade had to be made of stripes.
//! `gpui_renderer_d3d11` has the same.

use std::cell::RefCell;

use gpui::{Bounds, Corners, PolychromeSprite, ScaledPixels, point, size};

/// Where a picture really is, for one that was painted there without rounded corners.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Exact {
    /// How many pixels it has. The blurred copy of a picture can be in the same place.
    pub picture: [i32; 2],
    /// Its left, top, right and bottom edge, in pixels of the screen.
    pub edges: [f32; 4],
    /// From where on down it fades, and where nothing of it is left. Twice the same when it does not.
    pub fade: [f32; 2],
}

thread_local! {
    static PICTURES: RefCell<Vec<Exact>> = const { RefCell::new(Vec::new()) };
}

/// The window is painted anew: nothing is known of its pictures. Until then they are drawn the same again.
pub fn forget_exact() {
    PICTURES.with_borrow_mut(Vec::clear);
}

/// Has a picture of the frame that is being painted drawn where it is.
pub fn draw_exactly(picture: Exact) {
    PICTURES.with_borrow_mut(|pictures| pictures.push(picture));
}

/// What the shader knows such a picture by.
const EXACT: u32 = 1;

/// The sprites with those pictures in their places, or `None` when there are none.
pub(crate) fn placed(sprites: &[PolychromeSprite]) -> Option<Vec<PolychromeSprite>> {
    PICTURES.with_borrow(|pictures| {
        let place = |sprite: &PolychromeSprite| {
            let at = sprite.bounds;
            let edges = [
                at.origin.x,
                at.origin.y,
                at.origin.x + at.size.width,
                at.origin.y + at.size.height,
            ];
            let tile = sprite.tile.bounds.size;
            let square = sprite.corner_radii == Corners::default() && sprite.grayscale == false.into();
            pictures.iter().find(|picture| {
                let near = |(edge, exact): (&ScaledPixels, &f32)| (edge.0 - exact).abs() < 0.75;
                square
                    && picture.picture == [tile.width.0, tile.height.0]
                    && edges.iter().zip(&picture.edges).all(near)
            })
        };
        if pictures.is_empty() || !sprites.iter().any(|sprite| place(sprite).is_some()) {
            return None;
        }
        let mut sprites = sprites.to_vec();
        for sprite in &mut sprites {
            let Some(Exact { edges, fade, .. }) = place(sprite).copied() else {
                continue;
            };
            let [left, top, right, bottom] = edges.map(ScaledPixels);
            sprite.pad = EXACT;
            sprite.bounds = Bounds {
                origin: point(left, top),
                size: size(right - left, bottom - top),
            };
            sprite.corner_radii.top_left = ScaledPixels(fade[0]);
            sprite.corner_radii.top_right = ScaledPixels(fade[1]);
        }
        Some(sprites)
    })
}
