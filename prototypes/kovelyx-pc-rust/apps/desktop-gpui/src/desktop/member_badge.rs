//! What a member is called, in the colours of the tier, which move along the letters
//! (`MemberBrandWordmark.svelte`, `.tier-gradient`).
use super::*;
use gpui::{Div, FontWeight, div, px, rgb};
use nuvio_sync::membership::MemberTier;

/// Once over the letters and back.
const SWEEP: Duration = Duration::from_millis(2 * 2750);

/// The colours of a tier and where they stand.
fn stops(tier: MemberTier) -> &'static [(f32, u32)] {
    match tier {
        MemberTier::Supporter => &[(0., 0xd4843d), (0.5, 0xffde90), (1., 0xd4843d)],
        MemberTier::SupporterPlus => &[(0., 0x91a8ff), (0.52, 0xf08bd8), (0.78, 0xff9b8e), (1., 0x91a8ff)],
    }
}
fn at(stops: &[(f32, u32)], place: f32) -> u32 {
    let place = place.clamp(0., 1.);
    let mut pairs = stops.windows(2);
    let pair = pairs
        .find(|pair| place <= pair[1].0)
        .unwrap_or(&stops[stops.len() - 2..]);
    let (from, to) = (pair[0], pair[1]);
    let part = (place - from.0) / (to.0 - from.0);
    [16, 8, 0].into_iter().fold(0, |color, shift| {
        let channel = |color: u32| (color >> shift & 255) as f32;
        let mixed = channel(from.1) + (channel(to.1) - channel(from.1)) * part;
        color | (mixed.round() as u32) << shift
    })
}

/// The words with every letter in its colour. The gradient is 2.4 times as wide as they are.
pub(super) fn swept(text: &str, tier: MemberTier, look: Div) -> Div {
    static START: std::sync::LazyLock<Instant> = std::sync::LazyLock::new(Instant::now);
    let turn = START.elapsed().as_secs_f32() / SWEEP.as_secs_f32() % 1.;
    let way = 1. - (turn * 2. - 1.).abs();
    let moved = motion::bezier(0.42, 0., 0.58, 1., way);
    let count = text.chars().count().max(1) as f32;
    let letters = text.chars().enumerate().map(|(i, letter)| {
        let here = (i as f32 + 0.5) / count;
        let place = (here + moved * 1.4) / 2.4;
        let letter = if letter == ' ' { '\u{a0}' } else { letter };
        div()
            .text_color(rgb(at(stops(tier), place)))
            .child(letter.to_string())
    });
    look.relative()
        .flex()
        .children(letters)
        .children(motion::next_frame(true))
}

/// The tier at the upper right of the app's name, for a name `height` high.
pub(super) fn beside_name(tier: Option<MemberTier>, height: f32, cx: &gpui::App) -> Option<Div> {
    let tier = tier?;
    let text = match tier {
        MemberTier::Supporter => crate::locale::tr(cx, "community_membership_tier_supporter", "Supporter"),
        MemberTier::SupporterPlus => "Supporter+",
    };
    let size = height * 132. / 344. * dialog::SCALE;
    let look = div()
        .flex_none()
        .ml(px(height * 0.14))
        .mb(px(height * 24. / 344.))
        .text_size(px(size))
        .line_height(px(size))
        .font_weight(FontWeight::SEMIBOLD);
    Some(swept(text, tier, look))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_letter_has_the_colour_of_its_place() {
        let gold = stops(MemberTier::Supporter);
        assert_eq!(
            (at(gold, 0.), at(gold, 0.5), at(gold, 1.)),
            (0xd4843d, 0xffde90, 0xd4843d)
        );
        assert_eq!(at(gold, 0.25), 0xeab167);
        assert_eq!(at(stops(MemberTier::SupporterPlus), 2.), 0x91a8ff);
    }
}
