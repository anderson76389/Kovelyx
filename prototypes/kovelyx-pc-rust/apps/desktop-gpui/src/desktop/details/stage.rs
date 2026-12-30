//! The picture behind a title's page (`DesktopDetailBackdrop`). It stays where it is while the page
//! scrolls over it and the page's color covers it.
use crate::desktop::{
    art::Pan,
    backdrop::{self, BANNER_SIDE, Piece, blurred, lag, side_shade, stripes, ultrawide},
    *,
};
use gpui::{Div, div, linear_color_stop, linear_gradient, px, rgb, rgba};
use nuvio_core::meta_screen::MetaScreenBackgroundMode as Mode;

/// The side the title's text is on, over a picture that fills the page.
const PAGE_SIDE: [(f32, f32); 6] = [
    (0., 1.),
    (0.12, 0.98),
    (0.34, 0.82),
    (0.62, 0.35),
    (0.86, 0.06),
    (1., 0.),
];
/// How long the page takes to turn to the picture's color.
const TINT: Duration = Duration::from_millis(320);

fn settle(t: f32) -> f32 {
    motion::bezier(0., 0., 0.2, 1., t)
}

pub(super) fn mode(a: &Desktop) -> Mode {
    let data = a.data.as_ref();
    data.map(|d| d.meta_screen.background_mode).unwrap_or_default()
}

fn picture_of(m: &MetaDetails) -> Option<&String> {
    m.background.as_ref().or(m.poster.as_ref())
}

fn base(a: &Desktop) -> u32 {
    if a.appearance.amoled {
        0
    } else {
        shell::colors(a).background.to_rgb_u32()
    }
}

/// Over a backdrop the page's scrollbar contrasts with its color, not with the theme.
pub(in crate::desktop) fn scrollbar_tone(m: &MetaDetails, a: &Desktop) -> Option<scrollbar::Tone> {
    a.data.as_ref()?.images.as_ref()?;
    let backdrop = a.artwork.detail_swatch(picture_of(m)?);
    Some(scrollbar::Tone::over(
        backdrop.unwrap_or_else(|| shell::colors(a).background.to_rgb_u32()),
    ))
}

pub(in crate::desktop) fn backdrop_tint(swatch: Option<u32>, base: u32) -> u32 {
    let Some(swatch) = swatch else { return base };
    blend(base, swatch, 0.42)
}

fn blend(from: u32, to: u32, part: f32) -> u32 {
    [16, 8, 0].into_iter().fold(0, |color, shift| {
        let (a, b) = (((from >> shift) & 255) as f32, ((to >> shift) & 255) as f32);
        color << 8 | (a + (b - a) * part).round() as u32
    })
}

/// The color of the title's page, and whether it is still changing.
pub(super) fn tint(m: &MetaDetails, a: &Desktop, cx: &gpui::App) -> (u32, bool) {
    let base = base(a);
    let swatch = picture_of(m)
        .filter(|_| mode(a) != Mode::Normal)
        .and_then(|url| a.artwork.detail_swatch(url));
    let goal = if swatch.is_some() { 1. } else { 0. };
    let (share, moving) = motion::glide(&a.details_ui.tint, goal, TINT, settle, cx);
    (blend(base, backdrop_tint(swatch, base), share), moving)
}

/// Where a page of this shape has its picture: how wide it is, and whether all of it shows
/// (`detailBackdropFrame`).
fn frame(width: f32, height: f32) -> (f32, bool) {
    let aspect = width / height.max(1.);
    if aspect <= 16. / 9. {
        return (width, false);
    }
    let wide = height * 16. / 9. + (width - height * 24. / 9.).max(0.);
    (wide.min(width), aspect <= 24. / 9.)
}

/// Fills the window behind the page. `scrolled` is how far the page has gone.
pub(in crate::desktop) fn backdrop(
    m: &MetaDetails,
    a: &Desktop,
    (width, height): (f32, f32),
    window: &Window,
    cx: &Context<Player>,
) -> Div {
    let ui = &a.details_ui;
    let mode = mode(a);
    let (color, turning) = tint(m, a, cx);
    let hero = ui.hero.get().max(super::SHORTEST);
    let scrolled = (-f32::from(a.series_ui.page_scroll.offset().y)).max(0.);
    let (stretch, springs) = ui.stretch.now();
    let shade = |alpha: f32| rgba(color << 8 | (alpha * 255.).round() as u32);
    let picture = picture_of(m);
    let cache = a.data.as_ref().and_then(|d| d.images.as_ref());
    let preview = &a.home.trailer_preview;
    let plays = preview.plays_for(&trailer::page_key(m));
    let (share, fading) = if plays { preview.share(cx) } else { (0., false) };
    // The shades let more of a trailer through than of a picture.
    let depth = 1. - 0.7 * share;
    let alone = a.home.detail_trailer.is_none();
    let layer = div()
        .absolute()
        .inset_0()
        .overflow_hidden()
        .bg(rgb(color))
        .children(motion::next_frame(turning || springs || fading));
    let layer = if mode == Mode::Cinematic {
        let offset = scrolled.min(hero);
        let calm = 1. - ultrawide(width, height);
        let tall = height.max(hero) + stretch;
        let (behind, growth) = lag(offset, calm);
        let pan = Pan {
            x: 0.,
            y: behind,
            zoom: growth * (1. + stretch * calm / tall),
            from_top: stretch > 0.01,
        };
        let scale = window.scale_factor();
        let pieces = stripes(tall, true, scale);
        let faded = if height > hero {
            (offset / hero).powi(2)
        } else {
            0.
        };
        let mut stage = div()
            .absolute()
            .top(px(-offset))
            .left_0()
            .right_0()
            .h(px(tall))
            .overflow_hidden()
            .opacity(1. - faded);
        if let Some((cache, url)) = cache.zip(picture) {
            stage = stage.children(backdrop::picture(tall, true, scale, 1., |piece| {
                a.artwork.banner(cache.clone(), url.clone(), pan, piece)
            }));
        }
        if alone {
            preview.fit(width, tall, window.scale_factor(), true);
        }
        if plays {
            stage = stage.children(backdrop::picture(tall, true, scale, share, |piece| {
                preview.piece(piece).expect("a trailer that plays has a frame")
            }));
        }
        let top = linear_gradient(
            180.,
            linear_color_stop(shade(0.82 * depth), 0.),
            linear_color_stop(shade(0.), 1.),
        );
        layer
            .children(picture.map(|url| blurred(a, base(a), &[(url, 1.)])))
            .child(
                stage
                    .child(div().absolute().top_0().left_0().right_0().h(px(160.)).bg(top))
                    .child(side_shade(pieces, width, color, &BANNER_SIDE, depth)),
            )
    } else {
        let (wide, whole) = frame(width, height);
        let mut art = div()
            .absolute()
            .top_0()
            .right_0()
            .w(px(wide))
            .h_full()
            .overflow_hidden();
        if let Some((cache, url)) = cache.zip(picture) {
            let zoom = 1. + stretch / height.max(1.);
            let pan = Pan {
                x: 0.,
                y: 0.,
                zoom,
                from_top: true,
            };
            let picture = if whole {
                a.artwork
                    .fitted(cache.clone(), url.clone(), 1920, 0., gpui::ObjectFit::Contain)
            } else {
                a.artwork
                    .banner(cache.clone(), url.clone(), pan, Piece::whole(height))
            };
            art = art.child(picture.absolute().inset_0().size_full());
        }
        if alone {
            preview.fit(wide, height, window.scale_factor(), true);
        }
        if plays && let Some(piece) = preview.piece(Piece::whole(height)) {
            art = art.child(div().absolute().inset_0().opacity(share).child(piece.size_full()));
        }
        let pieces = stripes(height, false, 1.);
        // The page's own side stays covered.
        let edge = div()
            .absolute()
            .top_0()
            .bottom_0()
            .left_0()
            .w(gpui::relative(PAGE_SIDE[1].0))
            .bg(linear_gradient(
                90.,
                linear_color_stop(shade(1.), 0.),
                linear_color_stop(shade(0.), 1.),
            ));
        let side = side_shade(pieces, wide, color, &PAGE_SIDE, depth);
        layer.child(art.child(side).when(share > 0., |art| art.child(edge)))
    };
    // `detailScrolledBackgroundAlpha`: the page's color comes over the picture.
    let gone = (scrolled / (hero * 0.75)).clamp(0., 1.);
    let most = if mode == Mode::Cinematic { 0.36 } else { 0.86 };
    layer.when(gone > 0., |layer| {
        layer.child(div().absolute().inset_0().bg(shade(gone * most)))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn details_tint_blends_art_swatch_over_profile_theme() {
        assert_eq!(backdrop_tint(Some(0x5090c0), 0x0d0d0d), 0x294458);
        assert_eq!(backdrop_tint(None, 0x11151c), 0x11151c);
    }

    #[test]
    fn a_wide_window_shows_the_whole_picture_at_its_right() {
        assert_eq!(frame(1_600., 900.), (1_600., false));
        assert_eq!(frame(1_200., 900.), (1_200., false));
        assert_eq!(frame(2_100., 900.), (1_600., true));
        assert_eq!(frame(3_200., 900.), (2_400., false));
    }
}
