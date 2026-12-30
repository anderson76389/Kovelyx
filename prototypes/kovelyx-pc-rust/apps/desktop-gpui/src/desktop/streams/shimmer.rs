//! The reference's `shimmer-text`: a lighter band crossing dimmed text every 2.4 s. GPUI has no
//! text mask, so each character takes the band's strength at its place.
use gpui::{
    AnimationExt, AnyElement, App, ElementId, HighlightStyle, IntoElement, ParentElement, Rgba, SharedString,
    Styled, StyledText, div,
};
use std::time::Duration;

const PERIOD: Duration = Duration::from_millis(2400);
/// Opacity outside the band.
const DIM: f32 = 0.35;
/// Half the band, in text widths.
const REACH: f32 = 0.4;

/// Opacity at `at` (0 to 1 along the text) when the sweep is at `phase`.
fn strength(at: f32, phase: f32) -> f32 {
    let center = -REACH + phase * 1.6;
    DIM + (1. - DIM) * (1. - (at - center).abs() / REACH).max(0.)
}

pub(super) fn text(id: impl Into<ElementId>, label: String, color: Rgba, cx: &App) -> AnyElement {
    let label = SharedString::from(label);
    if cx.reduce_motion() {
        return div().text_color(color).child(label).into_any_element();
    }
    let count = label.chars().count().max(1) as f32;
    div()
        .text_color(color)
        .with_animation(id, gpui::Animation::new(PERIOD).repeat(), move |node, phase| {
            let highlights: Vec<_> = label
                .char_indices()
                .enumerate()
                .map(|(place, (start, letter))| {
                    let style = HighlightStyle {
                        fade_out: Some(1. - strength((place as f32 + 0.5) / count, phase)),
                        ..Default::default()
                    };
                    (start..start + letter.len_utf8(), style)
                })
                .collect();
            node.child(StyledText::new(label.clone()).with_highlights(highlights))
        })
        .into_any_element()
}

#[cfg(test)]
#[test]
fn the_band_crosses_the_text_and_leaves_it_dimmed() {
    assert_eq!(strength(0.5, 0.), DIM);
    assert!((strength(0.5, 0.9 / 1.6) - 1.).abs() < 1e-5);
    assert_eq!(strength(0., 1.), DIM);
}
