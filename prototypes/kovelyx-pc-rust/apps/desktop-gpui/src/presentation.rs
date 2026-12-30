//! Geometry of the picture. A `VideoSurface` takes the window's size as it is, and so does a picture
//! that stays on the graphics card (`shared_video.rs`); the rest is about frames that go through the CPU. GPUI lays out in logical pixels; libmpv uploads
//! in physical pixels. An active picture-in-picture window is its own viewport.
//! Fit/Cover remain GPUI composition policies, so the frame retains its display
//! aspect ratio rather than burning black bars or cropping the decoded pixels.

use nuvio_core::ResizeMode;

const MAX_EDGE: f64 = 4096.0;
const MAX_PIXELS: f64 = 4096.0 * 2160.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Viewport {
    physical: [u32; 2],
    /// The pixels that GPUI paints of it, which a scale such as 1.25 does not always fill.
    pixels: [i32; 2],
    mode: ResizeMode,
}

impl Viewport {
    pub(crate) fn new(logical: [f32; 2], scale: f32, mode: ResizeMode) -> Option<Self> {
        if !scale.is_finite() || scale <= 0.0 || logical.iter().any(|n| !n.is_finite() || *n <= 0.0) {
            return None;
        }
        let physical = logical.map(|v| (f64::from(v) * f64::from(scale)).ceil().max(1.0) as u32);
        // GPUI paints half a pixel as none (`round_half_toward_zero`).
        let pixels = logical.map(|v| (f64::from(v * scale) - 0.5).ceil().max(1.0) as i32);
        Some(Self {
            physical,
            pixels,
            mode,
        })
    }

    pub(crate) fn pixels(&self) -> [i32; 2] {
        self.pixels
    }

    pub(crate) fn mode(&self) -> ResizeMode {
        self.mode
    }
}

/// Do not upscale beyond the source or allocate unbounded frames for malformed
/// media. The per-frame byte ceiling is 33.75 MiB (DCI 4K × four BGRA bytes).
pub(crate) fn frame_extent(display: [i32; 2], viewport: Option<Viewport>) -> Option<[i32; 2]> {
    extent(display, viewport, false)
}

/// libmpv rasterizes captions into the software frame. If the video is smaller than the window,
/// source-sized frames blur that text after GPUI stretches it. Grow just that composition surface
/// toward the physical viewport, without upscaling video-only frames or exceeding a 1920px edge
/// solely for captions. An already larger source retains its ordinary 4K-bound extent.
pub(crate) fn frame_extent_with_captions(display: [i32; 2], viewport: Option<Viewport>) -> Option<[i32; 2]> {
    extent(display, viewport, viewport.is_some())
}
fn extent([w, h]: [i32; 2], viewport: Option<Viewport>, captions: bool) -> Option<[i32; 2]> {
    if w <= 0 || h <= 0 {
        return None;
    }
    let (w, h) = (f64::from(w), f64::from(h));
    let target_scale = if let Some(viewport) = viewport {
        let [vw, vh] = viewport.physical.map(f64::from);
        // GPUI alone crops (Zoom) or stretches (Stretch): either needs enough detail for both axes.
        if viewport.mode != ResizeMode::Fit {
            (vw / w).max(vh / h)
        } else {
            (vw / w).min(vh / h)
        }
    } else {
        // Headless clients and the short interval before the first layout.
        1280.0 / w.max(h)
    };
    let cap = if captions {
        (1920.0 / w.max(h)).max(1.0)
    } else {
        1.0
    };
    let scale = target_scale
        .min(cap)
        .min(MAX_EDGE / w.max(h))
        .min((MAX_PIXELS / (w * h)).sqrt());
    // Flooring (rather than rounding up) keeps the area bound strict.
    Some([w, h].map(|n| (n * scale).floor().max(1.0) as i32))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_4k_at_device_scale_but_pip_only_pays_for_its_surface() {
        let uhd = [3840, 2160];
        assert_eq!(
            frame_extent(uhd, Viewport::new([1920., 1080.], 2., ResizeMode::Fit)),
            Some(uhd)
        );
        assert_eq!(
            frame_extent(uhd, Viewport::new([480., 270.], 1., ResizeMode::Fit)),
            Some([480, 270])
        );
        assert_eq!(
            frame_extent(uhd, Viewport::new([480., 270.], 1.5, ResizeMode::Fit)),
            Some([720, 405])
        );
        assert_eq!(frame_extent(uhd, None), Some([1280, 720]));
    }

    #[test]
    fn a_picture_that_fills_the_window_has_the_pixels_that_gpui_paints() {
        let pixels = |size, scale| Viewport::new(size, scale, ResizeMode::Fit).unwrap().pixels();
        assert_eq!(pixels([1025., 577.], 1.), [1025, 577]);
        assert_eq!(pixels([1025., 577.], 1.25), [1281, 721]);
        assert_eq!(pixels([1025., 577.], 1.5), [1537, 865]);
        assert_eq!(pixels([1026., 579.], 1.25), [1282, 724]);
        assert_eq!(pixels([0.1, 0.1], 1.), [1, 1]);
    }

    #[test]
    fn fit_cover_and_no_upscaling_preserve_source_shape() {
        assert_eq!(
            frame_extent([1920, 1080], Viewport::new([640., 480.], 1., ResizeMode::Fit)),
            Some([640, 360])
        );
        assert_eq!(
            frame_extent([1920, 1080], Viewport::new([640., 480.], 1., ResizeMode::Zoom)),
            Some([853, 480])
        );
        assert_eq!(
            frame_extent([360, 640], Viewport::new([1920., 1080.], 1., ResizeMode::Zoom)),
            Some([360, 640])
        );
        assert_eq!(
            frame_extent([2160, 3840], Viewport::new([1080., 1920.], 2., ResizeMode::Fit)),
            Some([2160, 3840])
        );
    }

    #[test]
    fn caption_raster_can_grow_without_upscaling_the_video_only_path() {
        let hd = Viewport::new([1024., 576.], 1., ResizeMode::Fit);
        let uhd = Viewport::new([1920., 1080.], 2., ResizeMode::Fit);
        assert_eq!(frame_extent([160, 90], hd), Some([160, 90]));
        assert_eq!(frame_extent_with_captions([160, 90], hd), Some([1024, 576]));
        assert_eq!(frame_extent_with_captions([160, 90], uhd), Some([1920, 1080]));
        assert_eq!(frame_extent_with_captions([3840, 2160], uhd), Some([3840, 2160]));
    }

    #[test]
    fn invalid_inputs_and_large_rasters_are_bounded() {
        assert!(Viewport::new([0., 1080.], 1., ResizeMode::Fit).is_none());
        assert!(Viewport::new([1., f32::NAN], 1., ResizeMode::Zoom).is_none());
        assert!(Viewport::new([1., 1.], f32::INFINITY, ResizeMode::Zoom).is_none());
        let target = Viewport::new([f32::MAX; 2], 2., ResizeMode::Zoom);
        assert!(frame_extent([-1, 200], target).is_none());
        assert!(frame_extent([100, 0], target).is_none());
        for source in [
            [i32::MAX; 2],
            [1, i32::MAX],
            [i32::MAX, 1],
            [1, 1],
            [8192, 8192],
            [8192, 4320],
        ] {
            let [w, h] = frame_extent(source, target).unwrap();
            assert!((1..=4096).contains(&w) && (1..=4096).contains(&h));
            assert!(i64::from(w) * i64::from(h) <= 4096 * 2160);
        }
    }
}
