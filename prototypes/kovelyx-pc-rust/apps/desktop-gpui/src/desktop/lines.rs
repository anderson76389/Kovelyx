//! Text as high as the release makes it. Compose leaves out the room above the first line of a
//! text and below its last (`LineHeightStyle.Trim.Both`), so that one line is as high as its letters
//! and only the lines between them keep their distance.
use gpui::{AbsoluteLength, DefiniteLength, Length, Styled, px};

/// The desktop release's text scale.
const SP: f32 = 1.08;
/// From the top to the bottom of the letters, as a share of their size: the release's own font, and
/// that of the system, which the styles have that it leaves to Material.
const LETTERS: f32 = 1.17;
const SYSTEM: f32 = 1.33;

/// The font of a style, by its letters and lines.
fn letters(size: f32, line: f32) -> f32 {
    let sp = |pixels: f32| (pixels / SP).round() as i32;
    match (sp(size), sp(line)) {
        (11 | 12, 16) | (24, 32) | (28, 36) | (36, 44) => SYSTEM,
        _ => LETTERS,
    }
}
/// How high one line is of letters of `size` pixels in a style with lines of `line`.
pub(crate) fn height(size: f32, line: f32) -> f32 {
    size * letters(size, line)
}

/// The room inside and around lines of `line` pixels that makes them as high as the release's. The
/// letters of other fonts are higher, and what cuts a text off, cuts at its inside.
fn room(size: f32, line: f32, letters: f32) -> (f32, f32) {
    let inside = ((size * 1.34 - line) / 2.).max(0.);
    (inside, (size * letters - line) / 2. - inside)
}

fn pixels(length: DefiniteLength) -> f32 {
    match length {
        DefiniteLength::Absolute(AbsoluteLength::Pixels(length)) => length.into(),
        _ => 0.,
    }
}

pub(crate) trait Lines: Styled + Sized {
    /// Letters of `size` on lines of `line`, both in pixels.
    fn lines(self, size: f32, line: f32) -> Self {
        self.lines_of(letters(size, line), size, line)
    }
    /// The same in a style that the release leaves to Material and gives another size.
    fn material_lines(self, size: f32, line: f32) -> Self {
        self.lines_of(SYSTEM, size, line)
    }
    fn lines_of(self, letters: f32, size: f32, line: f32) -> Self {
        let (inside, around) = room(size, line, letters);
        self.text_size(px(size))
            .line_height(px(line))
            .py(px(inside))
            .my(px(around))
    }

    /// Lines of a height of their own, which may be lower than the letters. A `g` keeps its tail
    /// where the text is cut off, and the text takes no more room.
    fn whole(self, size: f32, line: f32) -> Self {
        self.lines_of(line / size, size, line)
    }

    /// Letters of `size` in one line of a chip or a button that is as high as what it says.
    fn one_line(self, size: f32, line: f32) -> Self {
        self.text_size(px(size)).line_height(px(height(size, line)))
    }
    /// The same in a style that the release leaves to Material and gives another size.
    fn material_line(self, size: f32) -> Self {
        self.text_size(px(size)).line_height(px(size * SYSTEM))
    }

    /// For `lines` in the middle of something with a height of its own.
    fn boxed(self) -> Self {
        self.py_0().my_0()
    }

    /// `lines` with `by` pixels inside above and below, on a ground of their own.
    fn around(mut self, by: f32) -> Self {
        let text = &self.style().text;
        let size = match text.font_size {
            Some(AbsoluteLength::Pixels(size)) => size.into(),
            _ => 16.,
        };
        let line = text.line_height.map_or(size, pixels);
        let by = by + (height(size, line) - line) / 2.;
        self.py(px(by.max(0.))).my_0()
    }

    /// `lines` that stand `by` pixels lower.
    fn down(mut self, by: f32) -> Self {
        let own = match self.style().margin.top {
            Some(Length::Definite(length)) => pixels(length),
            _ => 0.,
        };
        self.mt(px(own + by))
    }

    /// `lines` with `by` pixels more below them.
    fn under(mut self, by: f32) -> Self {
        let own = match self.style().margin.bottom {
            Some(Length::Definite(length)) => pixels(length),
            _ => 0.,
        };
        self.mb(px(own + by))
    }
}
impl<T: Styled> Lines for T {}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout(size: f32, line: f32, count: f32) -> f32 {
        let (inside, around) = room(size, line, letters(size, line));
        count * line + 2. * (inside + around)
    }

    #[test]
    fn a_line_is_as_high_as_its_letters_and_the_next_adds_its_distance() {
        assert!((layout(15.12, 21.6, 1.) - 17.69).abs() < 0.01);
        assert!((layout(15.12, 21.6, 3.) - 60.89).abs() < 0.01);
        // Letters higher than their line keep their height, as in the release.
        assert!((layout(51.84, 56.16, 1.) - 60.65).abs() < 0.01);
        // Material's own small text has the system's font.
        assert!((layout(12.96, 17.28, 1.) - 17.24).abs() < 0.01);
    }

    #[test]
    fn low_lines_stay_as_high_as_they_were() {
        let (size, line) = (28., 32.48);
        let (inside, around) = room(size, line, line / size);
        assert!((inside + around).abs() < 0.001);
        assert!(line + 2. * inside >= size * 1.33);
    }

    #[test]
    fn what_cuts_a_text_off_leaves_its_letters_whole() {
        for (size, line) in [(51.84, 56.16), (41.04, 45.36), (15.12, 21.6), (11.88, 17.28)] {
            let (inside, _) = room(size, line, LETTERS);
            assert!(line + 2. * inside >= size * 1.33);
        }
    }
}
