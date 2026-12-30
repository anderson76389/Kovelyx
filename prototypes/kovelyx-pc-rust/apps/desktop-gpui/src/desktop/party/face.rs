//! The round pictures of a party (`PartyAvatar.svelte`, `buildPartyAvatar`).
use crate::desktop::*;
use gpui::{
    Animation, AnimationExt, Div, FontWeight, ObjectFit, PathBuilder, canvas, div, point, prelude::*, px,
    relative, rgb,
};

/// Whose picture it is.
pub(crate) struct Face<'a> {
    pub(crate) name: &'a str,
    pub(crate) image: Option<&'a str>,
    pub(crate) color: Option<&'a str>,
}
impl<'a> From<&'a nuvio_gpui_party::Person> for Face<'a> {
    fn from(person: &'a nuvio_gpui_party::Person) -> Self {
        Self {
            name: &person.display_name,
            image: person.avatar_url.as_deref(),
            color: person.avatar_color.as_deref(),
        }
    }
}
impl<'a> From<&'a nuvio_gpui_party::Member> for Face<'a> {
    fn from(member: &'a nuvio_gpui_party::Member) -> Self {
        Self {
            name: &member.name,
            image: Some(&member.image_url),
            color: Some(&member.color),
        }
    }
}
impl<'a> From<&'a nuvio_gpui_party::Message> for Face<'a> {
    fn from(message: &'a nuvio_gpui_party::Message) -> Self {
        Self {
            name: &message.name,
            image: message.avatar_url.as_deref(),
            color: message.avatar_color.as_deref(),
        }
    }
}

/// The colours around a picture: a face without a picture, what shows that somebody is there, what
/// does not, and what is behind it.
#[derive(Clone, Copy)]
pub(crate) struct Tones {
    pub(crate) card: u32,
    pub(crate) accent: u32,
    pub(crate) muted: u32,
    pub(crate) behind: u32,
}

fn color(value: Option<&str>) -> Option<u32> {
    let digits = value?.trim().strip_prefix('#')?;
    (digits.len() == 6)
        .then(|| u32::from_str_radix(digits, 16).ok())
        .flatten()
}

pub(crate) fn avatar<'a>(face: impl Into<Face<'a>>, size: f32, tones: Tones, a: &Desktop) -> Div {
    let face = face.into();
    let initial = face.name.trim().chars().next();
    let initial: String = initial.into_iter().flat_map(char::to_uppercase).collect();
    let image = face.image.map(str::trim).filter(|url| !url.is_empty());
    let cache = a.data.as_ref().and_then(|data| data.images.clone());
    let picture = image.zip(cache).map(|(url, cache)| {
        let corners = px(size / 2.).into();
        a.artwork
            .fitted_corners(cache, url.to_owned(), 128, corners, ObjectFit::Cover)
            .absolute()
            .inset_0()
    });
    div()
        .relative()
        .flex_none()
        .size(px(size))
        .rounded_full()
        .bg(rgb(color(face.color).unwrap_or(tones.card)))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(size * 0.4 * 1.08))
        .line_height(px(size * 0.5 * 1.08))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(0xffffff))
        .child(initial)
        .children(picture)
}

/// Whether somebody watches: `watching`, `busy`, `away` or `offline`.
pub(crate) fn presence(kind: &str, id: String, size: f32, tones: Tones, cx: &gpui::App) -> Div {
    let size = size * 0.3;
    let dot = div().size(relative(0.62)).rounded_full();
    let dot = match kind {
        "watching" | "busy" => dot.bg(rgb(tones.accent)),
        "away" => dot.bg(rgb(tones.muted)),
        _ => dot.border_2().border_color(rgb(tones.muted)),
    };
    let pulse = (kind == "busy" && !cx.reduce_motion()).then(|| {
        div()
            .absolute()
            .rounded_full()
            .bg(rgb(tones.accent))
            .with_animation(
                gpui::ElementId::Name(format!("party-pulse:{id}").into()),
                Animation::new(Duration::from_millis(1_100)).repeat(),
                move |ring, t| {
                    let grown = size * t / 2.;
                    ring.inset(px(-grown)).opacity(1. - t)
                },
            )
    });
    div()
        .absolute()
        .right_0()
        .bottom_0()
        .size(px(size))
        .children(pulse)
        .child(
            div()
                .absolute()
                .inset_0()
                .rounded_full()
                .bg(rgb(tones.behind))
                .flex()
                .items_center()
                .justify_center()
                .child(dot),
        )
}

/// `OpenSeat`: a dashed circle with a plus.
pub(crate) fn open_seat(size: f32, line: u32, ink: u32) -> Div {
    let ring = canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let (center, radius) = (bounds.center(), f32::from(bounds.size.width) / 2. - 1.);
            // As many dashes as fit, each as long as the gap after it.
            let count = (std::f32::consts::TAU * radius / 8.).round().max(8.);
            let step = std::f32::consts::TAU / count;
            let at = |angle: f32| center + point(px(radius * angle.cos()), px(radius * angle.sin()));
            for n in 0..count as usize {
                let from = step * n as f32;
                let mut dash = PathBuilder::stroke(px(1.5));
                dash.move_to(at(from));
                dash.line_to(at(from + step / 4.));
                dash.line_to(at(from + step / 2.));
                if let Ok(dash) = dash.build() {
                    window.paint_path(dash, rgb(line));
                }
            }
        },
    );
    div()
        .relative()
        .flex_none()
        .size(px(size))
        .flex()
        .items_center()
        .justify_center()
        .child(ring.absolute().inset_0())
        .child(parts::icon("material:roundedAdd", size * 0.42, ink))
}

#[cfg(test)]
mod tests {
    use super::color;

    #[test]
    fn only_a_whole_colour_is_taken() {
        assert_eq!(color(Some("#1E88E5")), Some(0x1e88e5));
        assert_eq!(color(Some(" #1e88e5 ")), Some(0x1e88e5));
        assert_eq!(color(Some("#1E8")), None);
        assert_eq!(color(Some("red")), None);
        assert_eq!(color(None), None);
    }
}
