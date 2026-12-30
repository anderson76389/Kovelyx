//! Makes pictures smaller and larger without steps in their lines. `thumbnail` of `image` takes the
//! nearest pixel when it makes one larger, by up to twice, and a title's logo has 500.
use fast_image_resize::{
    FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer,
    images::{Image, ImageRef},
};
use image::{DynamicImage, RgbImage, RgbaImage};

/// The size of a picture that fits in `room`, whatever its own size is.
pub(super) fn fit((width, height): (u32, u32), room: (u32, u32)) -> (u32, u32) {
    let by = (f64::from(room.0) / f64::from(width.max(1))).min(f64::from(room.1) / f64::from(height.max(1)));
    let to = |side: u32| ((f64::from(side) * by).round() as u32).max(1);
    (to(width), to(height))
}

pub(super) fn scaled(picture: DynamicImage, to: (u32, u32)) -> Option<RgbaImage> {
    let from = (picture.width(), picture.height());
    if from == to {
        return Some(picture.into_rgba8());
    }
    let (pixels, bytes) = if picture.color().has_alpha() {
        (PixelType::U8x4, picture.into_rgba8().into_raw())
    } else {
        (PixelType::U8x3, picture.into_rgb8().into_raw())
    };
    let picture = Image::from_vec_u8(from.0, from.1, bytes, pixels).ok()?;
    let mut made = Image::new(to.0, to.1, pixels);
    let larger = to.0 > from.0 || to.1 > from.1;
    let filter = if larger {
        FilterType::CatmullRom
    } else {
        FilterType::Lanczos3
    };
    // What is clear has a color too, which must not get into the edges: by itself this takes it out
    // before and puts it back after.
    let options = ResizeOptions::new().resize_alg(ResizeAlg::Convolution(filter));
    Resizer::new().resize(&picture, &mut made, &options).ok()?;
    if pixels == PixelType::U8x4 {
        return RgbaImage::from_raw(to.0, to.1, made.into_vec());
    }
    RgbImage::from_raw(to.0, to.1, made.into_vec()).map(|made| DynamicImage::from(made).into_rgba8())
}

/// Fast bilinear downscale of an RGBA image without cloning the source buffer.
pub(super) fn bilinear_rgba(picture: &RgbaImage, (width, height): (u32, u32)) -> Option<RgbaImage> {
    if picture.dimensions() == (width, height) {
        return Some(picture.clone());
    }
    let src = ImageRef::new(
        picture.width(),
        picture.height(),
        picture.as_raw(),
        PixelType::U8x4,
    )
    .ok()?;
    let mut dst = Image::new(width, height, PixelType::U8x4);
    let options = ResizeOptions::new().resize_alg(ResizeAlg::Convolution(FilterType::Bilinear));
    Resizer::new().resize(&src, &mut dst, &options).ok()?;
    RgbaImage::from_raw(width, height, dst.into_vec())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn a_picture_fits_its_room_and_keeps_its_shape() {
        assert_eq!(fit((500, 80), (742, 159)), (742, 119));
        assert_eq!(fit((500, 400), (742, 160)), (200, 160));
        assert_eq!(fit((1_280, 720), (1_920, 1_920)), (1_920, 1_080));
        assert_eq!(fit((4_000, 1), (100, 100)), (100, 1));
    }

    /// A white slanted line on clear black, as in a logo.
    fn line(width: u32, height: u32) -> DynamicImage {
        let drawn = |x: u32, y: u32| {
            (f64::from(x) / f64::from(width) - f64::from(y) / f64::from(height)).abs() < 0.06
        };
        let pixel = |x, y| if drawn(x, y) { Rgba([255; 4]) } else { Rgba([0; 4]) };
        RgbaImage::from_fn(width, height, pixel).into()
    }

    #[test]
    fn a_line_stays_white_and_gets_no_steps() {
        for to in [(150, 60), (45, 18), (30, 12)] {
            let made = scaled(line(100, 40), to).unwrap();
            assert_eq!(made.dimensions(), to);
            // Its edges are clear in part, and white all the same.
            let edges = || made.pixels().filter(|pixel| (40..215).contains(&pixel.0[3]));
            assert!(edges().count() as u32 > to.1 / 2, "{to:?}: {}", edges().count());
            assert!(
                edges().all(|pixel| pixel.0[..3].iter().all(|color| *color > 245)),
                "{to:?}"
            );
        }
    }
}
