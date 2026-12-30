//! Text as the release sets it: sizes in `sp`, which its desktop theme makes 8 % larger.
use super::super::{shell, *};
use gpui::{
    Div, FontStyle, FontWeight, HighlightStyle, Rgba, SharedString, StyledText, div, prelude::*, px, rgb,
};
use icu_properties::{CodePointSetData, props::Emoji};
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

/// The app's text scale over the release's `sp`.
const SP: f32 = 1.08;
const TEXT: u32 = 0xf5f7f8;
const MUTED: u32 = 0x969ca3;

/// Lines of `line` sp with letters of `size` sp.
pub(super) fn text(size: f32, line: f32) -> Div {
    div()
        .flex_none()
        .lines(size * SP, line * SP)
        .text_color(rgb(TEXT))
}

/// Text over a picture with its shadow, `down` below it (`Shadow(blurRadius = 4)`). GPUI has none for
/// text, so faint copies around it stand for the blur.
pub(super) fn shadowed(down: f32, draw: impl Fn() -> Div) -> Div {
    let around = [
        (0., -1.),
        (-1., 0.),
        (1., 0.),
        (0., 1.),
        (-1.5, 1.5),
        (1.5, 1.5),
        (0., 2.),
    ];
    let shadow = around.map(|(x, y)| {
        div()
            .absolute()
            .top(px(down + y))
            .left(px(x))
            .w_full()
            .opacity(0.22)
            .child(draw().text_color(rgb(0)))
    });
    div().relative().children(shadow).child(draw())
}

/// `onSurfaceVariant`.
pub(super) fn muted(alpha: f32) -> Rgba {
    faded(MUTED, alpha)
}
pub(super) fn bright(alpha: f32) -> Rgba {
    faded(TEXT, alpha)
}
/// `primary`, and what is written on it.
pub(super) fn accent(a: &Desktop) -> (Rgba, Rgba) {
    let palette = shell::colors(a);
    let color = |color: nuvio_core::theme::Rgba| rgb(color.to_rgb_u32());
    (color(palette.secondary), color(palette.on_secondary))
}
/// `surfaceVariant`.
pub(super) fn card(a: &Desktop, alpha: f32) -> Rgba {
    faded(shell::colors(a).background_card.to_rgb_u32(), alpha)
}
fn faded(color: u32, alpha: f32) -> Rgba {
    Rgba {
        a: alpha,
        ..rgb(color)
    }
}

/// Stream formatters often omit the emoji selector on ⚡, 🏷 and 🎞. Keep entire
/// graphemes together and leave plain digits, # and * to the UI font.
fn emoji_ranges(text: &str) -> impl Iterator<Item = Range<usize>> + '_ {
    let emoji = CodePointSetData::new::<Emoji>();
    text.grapheme_indices(true).filter_map(move |(start, cluster)| {
        let base = cluster.chars().next()?;
        let pictograph = base >= '\u{2300}' || cluster.contains(['\u{fe0f}', '\u{20e3}']);
        (pictograph && emoji.contains(base) && !cluster.contains('\u{fe0e}'))
            .then_some(start..start + cluster.len())
    })
}

/// Keep the provider's original string for wrapping, clipping and selection.
/// GPUI applies family overrides only to complete runs, so split at each emoji.
pub(crate) fn label(value: impl Into<SharedString>) -> StyledText {
    let value = value.into();
    if value.is_ascii() {
        return StyledText::new(value);
    }
    let ranges: Vec<_> = emoji_ranges(&value).collect();
    if ranges.is_empty() {
        return StyledText::new(value);
    }
    let mut label = StyledText::new(value.clone()).with_highlights(ranges.iter().map(|range| {
        let style = HighlightStyle {
            font_weight: Some(FontWeight::NORMAL),
            font_style: Some(FontStyle::Normal),
            // A monochrome font may be the only one available on minimal Linux installs.
            color: value[range.clone()]
                .starts_with('⚡')
                .then(|| rgb(0xffc107).into()),
            ..Default::default()
        };
        (range.clone(), style)
    }));
    if let Some(family) = crate::assets::emoji_font_family() {
        label = label.with_font_family_overrides(ranges.into_iter().map(|range| (range, family.into())));
    }
    label
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_emoji_use_the_colour_face_in_stream_metadata() {
        let text = "[AIO⚡] altHUB 2160p #1 *\n📦 8.29 GB · ⚡ 23 Mbps · 📅 597d\n🎞 HEVC · 🏷 WADU";
        let icons: Vec<_> = emoji_ranges(text).map(|range| &text[range]).collect();
        assert_eq!(icons, ["⚡", "📦", "⚡", "📅", "🎞", "🏷"]);
    }

    #[test]
    fn emoji_sequences_stay_together_and_text_presentation_is_respected() {
        let text = "Français 🇫🇷 ⚡\u{fe0e} ⚡️ ⚙️ 👩🏽‍💻 1️⃣";
        let icons: Vec<_> = emoji_ranges(text).map(|range| &text[range]).collect();
        assert_eq!(icons, ["🇫🇷", "⚡️", "⚙️", "👩🏽‍💻", "1️⃣"]);
    }
}
