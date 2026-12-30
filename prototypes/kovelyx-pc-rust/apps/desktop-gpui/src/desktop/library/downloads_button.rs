//! The way to the downloads in the Library's header (`LibraryDownloadsButton`): the accent flows
//! down its arrow while something downloads, and stays on it until a new download was seen.
use super::saved::{icon, icon_button};
use crate::{desktop::*, locale::tr};
use gpui::{Div, div, prelude::*, px, rgb, svg};

const ICON: &str = "material:download";
/// One pass of the colours over twice the height of the icon.
const PASS: Duration = Duration::from_millis(1_600);
const SIZE: f32 = 24.;
/// The icon is drawn in this many strips, each in one colour.
const STRIPS: usize = 12;

/// The colour this far along the stops and back again.
fn along(stops: &[u32], at: f32) -> u32 {
    let at = at.rem_euclid(1.) * 2.;
    let at = if at > 1. { 2. - at } else { at } * (stops.len() - 1) as f32;
    let first = (at as usize).min(stops.len() - 2);
    let share = at - first as f32;
    let mix = |shift: u32| {
        let part = |color: u32| (color >> shift & 0xff) as f32;
        let (from, to) = (part(stops[first]), part(stops[first + 1]));
        ((from + (to - from) * share).round() as u32) << shift
    };
    mix(16) | mix(8) | mix(0)
}

fn striped(color: impl Fn(f32) -> u32) -> Div {
    let tall = SIZE / STRIPS as f32;
    let strips = (0..STRIPS).map(|n| {
        let top = n as f32 * tall;
        let icon = svg()
            .path(ICON)
            .absolute()
            .left_0()
            .top(px(-top))
            .size(px(SIZE))
            .text_color(rgb(color((top + tall / 2.) / SIZE)));
        div()
            .absolute()
            .left_0()
            .top(px(top))
            .w(px(SIZE))
            .h(px(tall))
            .overflow_hidden()
            .child(icon)
    });
    div().relative().size(px(SIZE)).children(strips)
}

pub(super) fn button(a: &Desktop, cx: &Context<Player>) -> gpui::Stateful<Div> {
    let palette = shell::colors(a);
    let accent = palette.secondary.to_rgb_u32();
    let mut stops: Vec<u32> = palette.accent_gradient.iter().map(|c| c.to_rgb_u32()).collect();
    let several = stops.len() > 1;
    let glyph = if a.download_queue.running() {
        if !several {
            // The accent at 35 % over the page.
            let ground = shell::colors(a).background.to_rgb_u32();
            stops = vec![accent, along(&[ground, accent], 0.35 / 2.)];
        }
        let phase = if cx.reduce_motion() {
            0.
        } else {
            (services::now() % PASS.as_millis() as i64) as f32 / PASS.as_millis() as f32
        };
        striped(|at| along(&stops, at / 2. - phase))
            .children(motion::next_frame(!cx.reduce_motion()))
            .into_any_element()
    } else if a.download_queue.unseen {
        if several {
            striped(|at| along(&stops, at / 2.)).into_any_element()
        } else {
            icon(ICON, accent).into_any_element()
        }
    } else {
        icon(ICON, dialog::MUTED).into_any_element()
    };
    let label = tr(cx, "compose_settings_root_downloads_title", "Downloads");
    icon_button("library-downloads", label, glyph, a, cx, Player::open_downloads)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_colours_go_there_and_back() {
        let stops = [0x000000, 0x6496c8];
        assert_eq!(along(&stops, 0.), 0x000000);
        assert_eq!(along(&stops, 0.25), 0x324b64);
        assert_eq!(along(&stops, 0.5), 0x6496c8);
        assert_eq!(along(&stops, 0.75), 0x324b64);
        assert_eq!(along(&stops, -0.25), along(&stops, 0.75));
    }
}
