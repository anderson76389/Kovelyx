//! What the gamepad's buttons do on the page, at the bottom while one is used
//! (`ControllerHintToolbar.svelte`).
use crate::desktop::*;
use gpui::{
    Animation, AnimationExt, App, Div, FontWeight, IntoElement, PathBuilder, canvas, div, point, prelude::*,
    px, rgb, rgba,
};

const SLIDE: Duration = Duration::from_millis(200);

#[derive(Clone, Copy, Debug, PartialEq)]
enum Glyph {
    B,
    X,
    Y,
    Bumpers,
    Menu,
}
type Hint = (Glyph, String);

/// `buildControllerHints`, with the contexts of `App.svelte`. Only the words for closing and going
/// back are translated there.
fn hints(a: &Desktop, cx: &App) -> Vec<Hint> {
    let hint = |glyph, text: &str| (glyph, text.to_owned());
    let tabs = || [hint(Glyph::Bumpers, "Tabs"), hint(Glyph::Menu, "Navigation")];
    if a.spatial.in_dialog() {
        return vec![hint(Glyph::B, "Close")];
    }
    match &a.page {
        Page::Section(Section::Home) => {
            let [bumpers, menu] = tabs();
            vec![hint(Glyph::Y, "Search"), bumpers, menu]
        }
        Page::Section(Section::Search) => {
            let [bumpers, menu] = tabs();
            vec![
                hint(Glyph::X, "Clear Search"),
                hint(Glyph::Y, "Focus Search"),
                bumpers,
                menu,
                hint(Glyph::B, "Home"),
            ]
        }
        Page::Section(Section::Library) => {
            let [bumpers, menu] = tabs();
            vec![hint(Glyph::Y, "Search"), bumpers, menu, hint(Glyph::B, "Home")]
        }
        Page::Party | Page::LibraryExtras(library::Screen::Downloads(_)) => {
            vec![hint(Glyph::B, crate::locale::tr(cx, "action_back", "Back"))]
        }
        Page::Catalog(_) | Page::LibraryExtras(library::Screen::Folder(_)) => {
            vec![hint(Glyph::Menu, "Navigation"), hint(Glyph::B, "Back")]
        }
        Page::Details(meta) => {
            let season = (meta.kind == "series").then(|| hint(Glyph::Bumpers, "Season"));
            season.into_iter().chain([hint(Glyph::B, "Back")]).collect()
        }
        Page::Opening(_) | Page::People(_) => vec![hint(Glyph::B, "Back")],
        Page::Streams { .. } => vec![
            hint(Glyph::X, "Options"),
            hint(Glyph::Y, "Reload"),
            hint(Glyph::B, "Back"),
        ],
        // Not part of the app yet, for the release.
        Page::Starting
        | Page::Auth
        | Page::Profiles(_)
        | Page::EditProfile(_) => Vec::new(),
        _ => {
            let [bumpers, menu] = tabs();
            vec![bumpers, menu, hint(Glyph::B, "Back")]
        }
    }
}

fn round(color: u32) -> Div {
    div()
        .size(px(22.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .border_2()
        .border_color(rgb(color))
        .text_color(rgb(color))
        .text_size(px(11.88))
        .line_height(px(11.88))
        .font_weight(FontWeight::EXTRA_BOLD)
}
fn bumper(name: &'static str) -> Div {
    div()
        .h(px(20.))
        .px(px(6.))
        .flex_none()
        .flex()
        .items_center()
        .border_2()
        .border_color(rgb(0xffffff))
        .rounded_t(px(7.))
        .rounded_b(px(4.))
        .text_size(px(10.8))
        .line_height(px(10.8))
        .font_weight(FontWeight::EXTRA_BOLD)
        .child(name)
}
fn glyph(glyph: Glyph) -> Div {
    match glyph {
        Glyph::B => round(0xff3b30).child("B"),
        Glyph::X => round(0x2899ff).child("X"),
        Glyph::Y => round(0xffc800).child("Y"),
        Glyph::Bumpers => div()
            .flex()
            .items_center()
            .gap(px(4.))
            .child(bumper("LB"))
            .child(bumper("RB")),
        Glyph::Menu => round(0xffffff).child(
            canvas(
                |_, _, _| (),
                |bounds, (), window, _| {
                    for y in [2.4, 5.5, 8.6] {
                        let mut line = PathBuilder::stroke(px(1.6));
                        let start = bounds.origin + point(px(0.7), px(y));
                        line.move_to(start);
                        line.line_to(start + point(px(9.6), px(0.)));
                        if let Ok(line) = line.build() {
                            window.paint_path(line, rgb(0xffffff));
                        }
                    }
                },
            )
            .size(px(11.)),
        ),
    }
}

pub(in crate::desktop) fn toolbar(a: &Desktop, cx: &App) -> Option<gpui::AnyElement> {
    if !a.spatial.is_pad() {
        return None;
    }
    let hints = hints(a, cx);
    if hints.is_empty() {
        return None;
    }
    let last = hints.len() - 1;
    let bar = div()
        .absolute()
        .right(px(24.))
        .bottom(px(20.))
        .flex()
        .items_center()
        .gap(px(14.))
        .px(px(14.))
        .py(px(9.))
        .rounded(px(8.))
        .bg(rgba(0x101012ad))
        .text_color(rgba(0xffffffeb))
        .children(hints.into_iter().enumerate().map(|(n, (sign, text))| {
            let chip = div().flex().items_center().gap(px(6.)).child(glyph(sign)).child(
                div()
                    .text_size(px(13.5))
                    .line_height(px(17.28))
                    .font_weight(FontWeight::SEMIBOLD)
                    .whitespace_nowrap()
                    .child(text),
            );
            let divider = (n < last).then(|| div().w(px(1.)).h(px(14.)).bg(rgba(0xffffff1f)));
            div()
                .flex()
                .items_center()
                .gap(px(14.))
                .child(chip)
                .children(divider)
        }));
    if cx.reduce_motion() {
        return Some(bar.into_any_element());
    }
    let enter = Animation::new(SLIDE).with_easing(motion::standard);
    Some(
        bar.with_animation("controller-hints", enter, |bar, t| {
            bar.opacity(t).bottom(px(20. - 20. * (1. - t)))
        })
        .into_any_element(),
    )
}
