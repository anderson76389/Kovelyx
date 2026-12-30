//! Logos and posters drawn as SVG, which `image` does not read.
use image::RgbaImage;
use resvg::{tiny_skia, usvg};
use std::sync::{Arc, LazyLock};

/// The fonts of the system take a moment to find, and few logos have letters that are text.
static FONTS: LazyLock<Arc<usvg::fontdb::Database>> = LazyLock::new(|| {
    let mut fonts = usvg::fontdb::Database::new();
    fonts.load_system_fonts();
    Arc::new(fonts)
});
/// How large such a file may be.
const MOST: usize = 4 * 1024 * 1024;

fn has(bytes: &[u8], word: &[u8]) -> bool {
    bytes.windows(word.len()).any(|part| part == word)
}
pub(super) fn is_svg(bytes: &[u8]) -> bool {
    // Editors write a comment, their licence or a list of names first.
    let start = &bytes[..bytes.len().min(16 * 1_024)];
    let start = start.strip_prefix(b"\xef\xbb\xbf").unwrap_or(start);
    start.trim_ascii_start().starts_with(b"<") && has(start, b"<svg")
}

/// Drawn as large as `room` lets it be.
pub(super) fn draw(bytes: &[u8], room: (u32, u32)) -> Option<RgbaImage> {
    if bytes.len() > MOST {
        return None;
    }
    let mut options = usvg::Options::default();
    // What it names outside itself is not read: that could be a file or another computer.
    options.image_href_resolver.resolve_string = Box::new(|_, _| None);
    if has(bytes, b"<text") {
        options.fontdb = FONTS.clone();
    }
    let tree = usvg::Tree::from_data(bytes, &options).ok()?;
    let (width, height) = (tree.size().width(), tree.size().height());
    let by = (room.0 as f32 / width).min(room.1 as f32 / height);
    let side = |length: f32| ((length * by).round() as u32).max(1);
    let mut drawn = tiny_skia::Pixmap::new(side(width), side(height))?;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(by, by),
        &mut drawn.as_mut(),
    );
    let (width, height) = (drawn.width(), drawn.height());
    let mut pixels = Vec::with_capacity(drawn.data().len());
    for pixel in drawn.pixels() {
        let color = pixel.demultiply();
        pixels.extend([color.red(), color.green(), color.blue(), color.alpha()]);
    }
    RgbaImage::from_raw(width, height, pixels)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drawn_logo_is_as_large_as_its_place_and_reads_nothing_else() {
        let logo = |inside: &str| {
            format!(
                r#"<?xml version="1.0"?><svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="20" height="10">{inside}</svg>"#
            )
        };
        let red = logo(r##"<rect width="10" height="10" fill="#ff0000"/>"##);
        assert!(is_svg(red.as_bytes()));
        let licence = format!("<?xml version=\"1.0\"?><!--{}-->{red}", "x".repeat(3_000));
        assert!(is_svg(licence.as_bytes()));
        assert!(!is_svg(b"<html><body>gone</body></html>") && !is_svg(b"\x89PNG"));
        let drawn = draw(red.as_bytes(), (200, 200)).unwrap();
        assert_eq!(drawn.dimensions(), (200, 100));
        assert_eq!(drawn.get_pixel(50, 50).0, [255, 0, 0, 255]);
        assert_eq!(drawn.get_pixel(150, 50).0[3], 0);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.png");
        RgbaImage::from_pixel(4, 4, image::Rgba([255; 4]))
            .save(&file)
            .unwrap();
        let other = logo(&format!(
            r#"<image width="20" height="10" xlink:href="{}"/>"#,
            file.display()
        ));
        let drawn = draw(other.as_bytes(), (20, 20)).unwrap();
        assert!(drawn.pixels().all(|pixel| pixel.0[3] == 0));
        assert!(draw(b"<svg", (20, 20)).is_none());
    }
}
