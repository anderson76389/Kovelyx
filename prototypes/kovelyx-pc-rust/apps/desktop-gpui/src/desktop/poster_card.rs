//! A title's card (`HomePosterCard`): artwork, name and release date. It grows a little under the
//! pointer, and a right click or a held press opens its actions.
use super::{motion, zoom_menu, *};
use gpui::{
    AnyElement, Bounds, Div, ElementId, FontWeight, ObjectFit, Pixels, Role, Stateful, canvas, div,
    linear_color_stop, linear_gradient, point, prelude::*, px, rgb, rgba, svg,
};
use nuvio_net::ImageCache;
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
};

const TEXT: u32 = 0xf5f7f8;
const MUTED: u32 = 0x969ca3;
/// How large the picture of a card is at most.
const EDGE: u32 = 384;
/// `DesktopPosterHoverScale`.
pub(super) const GROWTH: f32 = 0.045;
const GROW: Duration = Duration::from_millis(200);

/// Cards that are growing, grown or shrinking back.
#[derive(Default)]
pub(super) struct Hovers {
    over: Option<String>,
    glides: RefCell<HashMap<String, Cell<Option<motion::Glide>>>>,
}
impl Hovers {
    pub(super) fn enter(&mut self, key: &str, over: bool) {
        if over && !crate::pointer::is_finger() {
            self.over = Some(key.to_owned());
        } else if self.over.as_deref() == Some(key) {
            self.over = None;
        }
    }
    /// How much of its growth the card has now, and whether that is changing.
    pub(super) fn share(&self, key: &str, cx: &gpui::App) -> (f32, bool) {
        let over = self.over.as_deref() == Some(key);
        let mut glides = self.glides.borrow_mut();
        if !over && !glides.contains_key(key) {
            return (0., false);
        }
        let slot = glides.entry(key.to_owned()).or_insert_with(|| {
            // It starts from its own size.
            let slot = Cell::new(None);
            motion::glide(&slot, 0., GROW, emphasized, cx);
            slot
        });
        let (share, moving) = motion::glide(slot, if over { 1. } else { 0. }, GROW, emphasized, cx);
        if !over && !moving {
            glides.remove(key);
        }
        (share, moving)
    }
}
fn emphasized(t: f32) -> f32 {
    motion::bezier(0.2, 0., 0., 1., t)
}

/// The size and shape a page gives its cards.
#[derive(Clone, Copy)]
pub(super) struct Look {
    pub(super) width: f32,
    pub(super) height: f32,
    pub(super) landscape: bool,
    /// The name and date as grids of posters have them (`PosterGridTile`).
    pub(super) tile: bool,
    /// Wide artwork without a logo or a name over it.
    pub(super) plain: bool,
}
impl Look {
    /// `PosterLandscapeAspectRatio`, or the posters' own shape.
    pub(super) fn shelf(width: f32, landscape: bool) -> Self {
        Self {
            width,
            height: (width / if landscape { 1.77 } else { 0.675 }).round(),
            landscape,
            tile: false,
            plain: false,
        }
    }
}

/// What a card draws over its artwork, also while its menu holds it.
#[derive(Clone)]
struct Over {
    width: f32,
    radius: f32,
    scrim: bool,
    logo: Option<(art::Artwork, ImageCache, String)>,
    title: Option<String>,
    badge: Option<(&'static str, u32, u32)>,
}
/// `catalogLogoOverlaySize`: the logo's box and the widest title, for this width of a poster.
fn logo_size(poster: f32) -> (f32, f32, f32) {
    match poster {
        w if w <= 108. => (92., 24., 120.),
        w if w <= 120. => (104., 28., 132.),
        w if w <= 132. => (116., 30., 144.),
        _ => (128., 34., 156.),
    }
}
impl Over {
    fn draw(&self, width: f32, height: f32) -> Vec<AnyElement> {
        let scale = width / self.width.max(1.);
        let mut parts = Vec::new();
        if self.scrim {
            parts.push(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .h(px(height * 0.42))
                    .rounded_b(px(self.radius * scale))
                    .bg(linear_gradient(
                        180.,
                        linear_color_stop(rgba(0), 0.),
                        linear_color_stop(rgba(0x000000bf), 1.),
                    ))
                    .into_any_element(),
            );
            let (w, h, text) = logo_size(self.width * 110. / 180.);
            let corner = div().absolute().left(px(10. * scale)).bottom(px(10. * scale));
            if let Some((artwork, cache, url)) = &self.logo {
                let logo = artwork.fitted(cache.clone(), url.clone(), 384, 0., ObjectFit::Contain);
                parts.push(
                    corner
                        .w(px(w * scale))
                        .h(px(h * scale))
                        .child(logo.size_full())
                        .into_any_element(),
                );
            } else if let Some(title) = &self.title {
                parts.push(
                    corner
                        .max_w(px(text * scale))
                        .truncate()
                        .whole(12.96 * scale, 15.12 * scale)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(TEXT))
                        .child(title.clone())
                        .into_any_element(),
                );
            }
        }
        if let Some((icon, ground, ink)) = self.badge {
            parts.push(
                div()
                    .absolute()
                    .top(px(6. * scale))
                    .right(px(6. * scale))
                    .size(px(20. * scale))
                    .rounded_full()
                    .bg(rgb(ground))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(svg().path(icon).size(px(12. * scale)).text_color(rgb(ink)))
                    .into_any_element(),
            );
        }
        parts
    }
}

/// `card-depth`: a sheen on the upper part and an edge of light that fades downwards.
pub(super) fn depth(a: &Desktop, radius: f32, wanted: bool) -> Option<AnyElement> {
    let style = a.data.as_ref()?.card_depth;
    (style.enabled && wanted).then(|| depth_over(&style, radius))
}
/// The same with numbers of its own.
pub(super) fn depth_over(style: &services::poster::CardDepth, radius: f32) -> AnyElement {
    let share = |value: i64| value.clamp(0, 100) as f32 / 100.;
    let (edge, sheen, coverage) = (
        share(style.edge_strength),
        share(style.sheen_strength),
        share(style.edge_coverage),
    );
    let white = |alpha: f32| rgba(0xffffff00 | (alpha.clamp(0., 1.) * 255.) as u32);
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let height = bounds.size.height;
            let upper = Bounds::new(bounds.origin, gpui::size(bounds.size.width, height * 0.22));
            window.with_content_mask(Some(gpui::ContentMask { bounds: upper }), |window| {
                let ground = linear_gradient(
                    180.,
                    linear_color_stop(white(sheen), 0.),
                    linear_color_stop(white(0.), 0.22),
                );
                window.paint_quad(gpui::fill(bounds, ground).corner_radii(px(radius)));
            });
            // A border has one color, so the edge is drawn in bands.
            const BANDS: usize = 12;
            for band in 0..BANDS {
                let t = (band as f32 + 0.5) / BANDS as f32;
                let middle = 0.33 + 0.67 * coverage;
                let light = if t < 0.5 {
                    1. + (middle - 1.) * t * 2.
                } else {
                    middle + (coverage - middle) * (t - 0.5) * 2.
                };
                let part = Bounds::new(
                    bounds.origin + point(px(0.), height * (band as f32 / BANDS as f32)),
                    gpui::size(bounds.size.width, height / BANDS as f32),
                );
                window.with_content_mask(Some(gpui::ContentMask { bounds: part }), |window| {
                    window.paint_quad(gpui::quad(
                        bounds,
                        px(radius),
                        rgba(0),
                        px(1.),
                        white(edge * light),
                        Default::default(),
                    ));
                });
            }
        },
    )
    .absolute()
    .inset_0()
    .into_any_element()
}

/// The picture a wide card shows: made for it, unless the profile wants the logo over the banner.
fn artwork<'a>(m: &'a MetaPreview, landscape: bool, logo_wanted: bool) -> (Option<&'a str>, bool) {
    let given = |url: &'a Option<String>| url.as_deref().map(str::trim).filter(|url| !url.is_empty());
    if !landscape {
        return (given(&m.poster), false);
    }
    let own = given(&m.landscape_poster).filter(|_| !logo_wanted);
    (own.or(given(&m.banner)).or(given(&m.poster)), own.is_none())
}

pub(super) fn card(
    id: impl Into<ElementId>,
    m: &MetaPreview,
    look: Look,
    a: &Desktop,
    cx: &Context<Player>,
) -> Stateful<Div> {
    listed(id, m, look, None, a, cx)
}

/// The card of a title in a list of the library, which it can be taken out of.
pub(super) fn listed(
    id: impl Into<ElementId>,
    m: &MetaPreview,
    look: Look,
    list: Option<Arc<str>>,
    a: &Desktop,
    cx: &Context<Player>,
) -> Stateful<Div> {
    let id: ElementId = id.into();
    let key = format!("card:{id:?}:{}:{}", m.kind, m.id);
    let style = a.data.as_ref().map(|d| &d.poster);
    let labels = !style.is_some_and(|p| p.hide_labels_enabled);
    let radius = style.map_or(12., |p| p.corner_radius_dp.clamp(0, 32) as f32);
    let palette = shell::colors(a);
    let cache = a.data.as_ref().and_then(|d| d.images.clone());
    let own = a.own_title(m);
    let logo_wanted = style.is_some_and(|p| p.always_show_landscape_clearlogo);
    let (art, overlaid) = a.own_or(own.as_ref(), m, EDGE, |m| artwork(m, look.landscape, logo_wanted));
    let watched = a.data.as_ref().is_some_and(|d| d.poster_watched(&m.kind, &m.id));
    let saved = list.is_none()
        && a.data.as_ref().is_some_and(|d| {
            d.poster.show_library_badge && d.poster_in_library(&m.kind, &m.id)
        });
    let accent = (palette.secondary.to_rgb_u32(), palette.on_secondary.to_rgb_u32());
    let logo = m.logo.clone().filter(|url| !url.trim().is_empty());
    let over = Over {
        width: look.width,
        radius,
        scrim: overlaid && !look.plain && (logo.is_some() || labels),
        logo: cache
            .clone()
            .zip(logo)
            .map(|(cache, url)| (a.artwork.clone(), cache, url)),
        title: labels.then(|| m.name.clone()),
        badge: if watched {
            Some(("material:check", accent.0, accent.1))
        } else {
            saved.then_some(("poster-saved", accent.0, accent.1))
        },
    };

    let (grown, growing) = a.hovers.share(&key, cx);
    let (more_w, more_h) = (
        look.width * GROWTH * grown / 2.,
        look.height * GROWTH * grown / 2.,
    );
    let lifted = a.zoom.as_ref().is_some_and(|menu| menu.lifts(&key));
    let bounds = Rc::new(Cell::new(None));
    let mut tile = div()
        .absolute()
        .left(px(-more_w))
        .right(px(-more_w))
        .top(px(-more_h))
        .bottom(px(-more_h))
        .rounded(px(radius))
        .overflow_hidden()
        .bg(rgb(palette.background_elevated.to_rgb_u32()))
        .when(lifted, |tile| tile.opacity(0.));
    tile = match cache.zip(art) {
        Some((cache, url)) => tile.child(
            a.card_art()
                .panel(cache, url.to_owned(), EDGE, radius)
                .size_full(),
        ),
        None => tile.flex().items_center().justify_center().child(
            div()
                .px(px(14.))
                .text_center()
                .line_clamp(3)
                .text_size(px(17.28))
                .line_height(px(21.6))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(MUTED))
                .child(m.name.clone()),
        ),
    };
    tile = tile
        .children(over.draw(look.width, look.height))
        .children(depth(
            a,
            radius,
            a.data.as_ref().is_some_and(|d| d.card_depth.posters_enabled),
        ))
        .child(
            a.spatial
                .ring(key.clone(), radius, palette.focus_ring.to_rgb_u32()),
        )
        .child(zoom_menu::measure(bounds.clone()));
    #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
    let tile = {
        use super::settings::cards::fixture::card_marker;
        tile.when(over.scrim && over.logo.is_some(), |t| {
            t.child(card_marker("clearlogo", &m.id))
        })
        .when(saved && !watched, |t| {
            t.child(card_marker("library-badge", &m.id))
        })
    };

    let mut spoken = vec![m.name.clone()];
    if watched {
        spoken.push(crate::locale::tr(cx, "episodes_cd_watched", "Watched").to_owned());
    } else if saved {
        spoken.push(crate::locale::tr(cx, "cd_in_library", "In library").to_owned());
    }
    let date = m
        .release_info
        .as_deref()
        .map(str::trim)
        .filter(|raw| !raw.is_empty() && !look.landscape)
        .map(|raw| crate::locale_format::release_date(cx, raw));
    let (kind, title) = (m.kind.clone(), m.id.clone());
    let card = div()
        .id(id.clone())
        .role(Role::Button)
        .aria_label(spoken.join(" · "))
        .cursor_pointer()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(if look.tile { 8. } else { 6. }))
        .on_click(cx.listener(move |v, _, _, cx| {
            // The release of a press that opened the menu is no click.
            if v.app().zoom.is_none() {
                v.open_details(kind.clone(), title.clone(), cx)
            }
        }))
        .child(div().relative().w_full().h(px(look.height)).child(tile))
        .when(labels && look.tile, |card| {
            let words = |size| div().lines(size, 21.6);
            let name = words(17.28)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(TEXT))
                .line_clamp(2)
                .text_ellipsis()
                .child(m.name.clone());
            card.child(name).child(match date.clone() {
                Some(date) => words(15.12).text_color(rgb(MUTED)).truncate().child(date),
                None => div().h(px(8.)),
            })
        })
        .when(labels && !look.tile, |card| {
            card.child(
                div()
                    .lines(15.12, 21.6)
                    .text_color(rgb(TEXT))
                    .truncate()
                    .child(m.name.clone()),
            )
            .children(date.map(|date| {
                div()
                    .lines(11.88, 17.28)
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(MUTED))
                    .truncate()
                    .child(date)
            }))
        });
    // One copy for all that can be done with the card.
    let title = Rc::new(m.clone());
    let (item, source) = (title.clone(), key.clone());
    let picture = art.map(str::to_owned);
    let card = zoom_menu::opens(
        card,
        bounds,
        move |v, bounds: Bounds<Pixels>, cx| {
            let over = over.clone();
            v.open_poster_actions(
                (*item).clone(),
                list.clone(),
                zoom_menu::Source {
                    key: source.clone(),
                    bounds,
                    radius,
                    art: picture.clone(),
                    fills: true,
                    cover: Rc::new(move |w, h| over.draw(w, h)),
                },
                cx,
            );
        },
        cx,
    );
    let opened = title.clone();
    let card = super::spatial::bare_target(card, key.clone(), a, cx, move |v, cx| {
        v.open_details(opened.kind.clone(), opened.id.clone(), cx)
    });
    let card = super::poster_preview::attach(card, title, a, cx);
    let frame = ElementId::from((gpui::SharedString::from(key.clone()), 0_usize));
    div()
        .id(frame)
        .flex_none()
        .w(px(look.width))
        .on_hover(cx.listener(move |v, over: &bool, _, cx| {
            v.app().hovers.enter(&key, *over);
            cx.notify();
        }))
        .children(motion::next_frame(growing))
        .child(card)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_wide_card_shows_its_own_picture_or_a_banner_with_the_logo() {
        let m = MetaPreview {
            poster: Some("poster".into()),
            banner: Some("banner".into()),
            landscape_poster: Some("wide".into()),
            ..Default::default()
        };
        assert_eq!(artwork(&m, false, false), (Some("poster"), false));
        assert_eq!(artwork(&m, true, false), (Some("wide"), false));
        assert_eq!(artwork(&m, true, true), (Some("banner"), true));
        let bare = MetaPreview {
            landscape_poster: Some(" ".into()),
            banner: None,
            ..m
        };
        assert_eq!(artwork(&bare, true, false), (Some("poster"), true));
        assert_eq!(Look::shelf(176., false).height, 261.);
        assert_eq!(logo_size(176.).0, 128.);
    }
}
