//! Pictures that are drawn where they really are, between the pixels of the screen, and that fade out
//! towards their bottom (`exact.rs` in both renderers). On macOS GPUI's own renderer can do neither.
use gpui::{Bounds, ContentMask, Pixels, RenderImage, Window, px};
use std::sync::Arc;

/// Whether a picture can fade out by itself.
pub(super) const FADES: bool = cfg!(any(windows, target_os = "linux"));

/// The window is drawn anew.
pub(super) fn begin() {
    #[cfg(windows)]
    gpui_renderer_d3d11::forget_exact();
    #[cfg(target_os = "linux")]
    gpui_renderer_wgpu::exact::forget_exact();
}

/// All of a picture at `place`, of which `within` is seen. It fades from the first height of `fade` to the
/// second one.
pub(super) fn paint(
    picture: Arc<RenderImage>,
    place: Bounds<Pixels>,
    within: Bounds<Pixels>,
    fade: Option<(Pixels, Pixels)>,
    window: &mut Window,
) {
    if place.is_empty() || !place.intersects(&within) {
        return;
    }
    let size = picture.size(0);
    window.with_content_mask(Some(ContentMask { bounds: within }), |window| {
        let _ = window.paint_image(place, place, px(0.).into(), picture, 0, false);
    });
    #[cfg(any(windows, target_os = "linux"))]
    {
        #[cfg(windows)]
        use gpui_renderer_d3d11::{Exact, draw_exactly};
        #[cfg(target_os = "linux")]
        use gpui_renderer_wgpu::exact::{Exact, draw_exactly};
        let scale = window.scale_factor();
        let at = |edge: Pixels| f32::from(edge) * scale;
        draw_exactly(Exact {
            picture: [size.width.0, size.height.0],
            edges: [place.left(), place.top(), place.right(), place.bottom()].map(at),
            fade: fade.map_or([0.; 2], |(from, to)| [at(from), at(to)]),
        });
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    let _ = (fade, size);
}
