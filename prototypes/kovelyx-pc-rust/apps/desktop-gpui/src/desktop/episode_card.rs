//! The card of an episode: upright in a row of them (`EpisodeHorizontalCard`), or lying in a list
//! (`EpisodeListCard`).
use super::*;
use crate::{
    locale::tr,
    locale_format::{Arg, compact_release_date, episode_name, release_date, runtime_minutes, text},
    services::poster::CardDepth,
};
use gpui::{AnyElement, Div, FontWeight, div, px, rgb, rgba, svg};
use nuvio_core::meta::MetaVideo;

const SP: f32 = 1.08;
const TEXT: u32 = 0xf5f7f8;
const MUTED: u32 = 0x969ca3;

/// `EpisodeHorizontalCardMetrics`.
#[derive(Clone, Copy)]
pub(super) struct Upright {
    pub(super) width: f32,
    pub(super) height: f32,
    /// Between the cards.
    pub(super) gap: f32,
    inner: f32,
    bottom: f32,
    title: (f32, f32),
    body: (f32, f32, usize),
    small: f32,
    badge: Badge,
    logo: (f32, f32),
}
/// Its letters, its corners and the room around the letters.
type Badge = (f32, f32, f32, f32);

/// `rememberEpisodeHorizontalCardMetrics`, by the width of the page without its padding.
pub(super) fn upright(width: f32) -> Upright {
    if width >= 1300. {
        Upright {
            width: 420.,
            height: 256.,
            gap: 18.,
            inner: 16.,
            bottom: 18.,
            title: (18., 24.),
            body: (14., 20., 3),
            small: 12.,
            badge: (11., 8., 10., 5.),
            logo: (28., 14.),
        }
    } else if width >= 1000. {
        Upright {
            width: 384.,
            height: 236.,
            gap: 16.,
            inner: 14.,
            bottom: 16.,
            title: (17., 22.),
            body: (13., 18., 3),
            small: 12.,
            badge: (10., 7., 9., 4.),
            logo: (26., 13.),
        }
    } else if width >= 760. {
        Upright {
            width: 340.,
            height: 212.,
            gap: 14.,
            inner: 12.,
            bottom: 14.,
            title: (16., 21.),
            body: (12., 17., 2),
            small: 11.,
            badge: (10., 6., 8., 4.),
            logo: (24., 12.),
        }
    } else {
        Upright {
            width: 296.,
            height: 184.,
            gap: 12.,
            inner: 10.,
            bottom: 12.,
            title: (14., 19.),
            body: (11., 15., 2),
            small: 10.,
            badge: (9., 5., 7., 3.),
            logo: (22., 11.),
        }
    }
}

/// `SeriesContentSizing`, what it says of the cards of a list.
#[derive(Clone, Copy)]
pub(super) struct Lying {
    /// The height of the card and the width of its picture.
    pub(super) side: f32,
    pad: (f32, f32),
    gap: f32,
    title: (f32, f32, usize),
    body: (f32, f32, usize),
    small: f32,
    badge: Badge,
}
pub(super) fn lying(width: f32) -> Lying {
    if width >= 1440. {
        Lying {
            side: 200.,
            pad: (20., 18.),
            gap: 8.,
            title: (18., 24., 3),
            body: (15., 22., 4),
            small: 13.,
            badge: (13., 6., 8., 4.),
        }
    } else if width >= 1024. {
        Lying {
            side: 180.,
            pad: (18., 16.),
            gap: 8.,
            title: (17., 22., 3),
            body: (14., 20., 4),
            small: 12.,
            badge: (12., 5., 7., 3.),
        }
    } else if width >= 768. {
        Lying {
            side: 160.,
            pad: (16., 14.),
            gap: 6.,
            title: (16., 20., 3),
            body: (14., 20., 3),
            small: 12.,
            badge: (11., 4., 6., 2.),
        }
    } else {
        Lying {
            side: 120.,
            pad: (12., 12.),
            gap: 4.,
            title: (15., 18., 2),
            body: (13., 18., 2),
            small: 12.,
            badge: (11., 4., 6., 2.),
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum Shape {
    Upright(Upright),
    /// In a list of this width.
    Lying(Lying, f32),
}
impl Shape {
    pub(super) fn size(&self) -> (f32, f32) {
        match self {
            Self::Upright(card) => (card.width, card.height),
            Self::Lying(card, width) => (*width, card.side),
        }
    }
}

/// What a card shows, so that the menu over it can draw it larger.
#[derive(Clone)]
pub(super) struct Card {
    shape: Shape,
    pub(super) radius: f32,
    name: String,
    code: Option<String>,
    overview: Option<String>,
    length: Option<String>,
    rating: Option<String>,
    date: Option<String>,
    unavailable: Option<String>,
    watched: Option<&'static str>,
    again: Option<&'static str>,
    progress: Option<f32>,
    picture: Option<(art::Artwork, nuvio_net::ImageCache, String)>,
    spoiler: bool,
    depth: Option<CardDepth>,
    /// The surface under it, the accent and what is written on the accent.
    colors: (u32, u32, u32),
}

impl Card {
    pub(super) fn new(
        a: &Desktop,
        m: &MetaDetails,
        episode: &MetaVideo,
        shape: Shape,
        available: bool,
        cx: &Context<Player>,
    ) -> Self {
        let data = a.data.as_ref();
        let given = |raw: &Option<String>| raw.clone().filter(|raw| !raw.trim().is_empty());
        let watched = a.details.watched_episodes.contains(&episode.id);
        let numbers = (episode.season, episode.episode);
        let code = match numbers {
            (Some(season), Some(number)) => text(
                cx,
                "compose_player_episode_code_full",
                "S%1$d E%2$d",
                &[Arg::Number(season), Arg::Number(number)],
            ),
            (None, Some(number)) => text(
                cx,
                "compose_player_episode_code_episode_only",
                "E%1$d",
                &[Arg::Number(number)],
            ),
            _ => String::new(),
        };
        let known = &a.details_ui.episode_ratings;
        let known = episode
            .season
            .zip(episode.episode)
            .and_then(|pair| known.get(&pair));
        let rating = known.copied().or(episode.rating);
        let rating = rating.filter(|value| value.is_finite() && *value > 0.);
        let rating = rating
            .filter(|_| data.is_none_or(|d| d.meta_screen.episode_ratings_visibility.show_rating(watched)));
        let picture = episode
            .thumbnail
            .as_ref()
            .or(m.background.as_ref())
            .or(m.poster.as_ref());
        let cache = data.and_then(|d| d.images.clone());
        let palette = shell::colors(a);
        let date = given(&episode.released).map(|raw| match shape {
            Shape::Upright(_) => compact_release_date(cx, &raw),
            Shape::Lying(..) => release_date(cx, &raw),
        });
        Self {
            shape,
            radius: data.map_or(12., |d| d.poster.corner_radius_dp.clamp(0, 32) as f32),
            name: episode_name(cx, &episode.title, episode.episode),
            code: (numbers != (None, None)).then_some(code),
            overview: given(&episode.overview),
            length: episode
                .runtime
                .filter(|_| matches!(shape, Shape::Upright(_)))
                .and_then(|minutes| runtime_minutes(cx, minutes)),
            rating: rating.map(|value| format!("{value:.1}")),
            date,
            unavailable: (!available).then(|| tr(cx, "episodes_unavailable", "UNAVAILABLE").to_uppercase()),
            watched: watched.then(|| tr(cx, "episodes_cd_watched", "Watched")),
            again: (watched && a.details.rewatched_episodes.contains(&episode.id))
                .then(|| tr(cx, "episode_cd_rewatched", "Rewatched")),
            progress: a.details.episode_progress.get(&episode.id).copied(),
            picture: cache
                .zip(picture.cloned())
                .map(|(cache, url)| (a.card_art(), cache, url)),
            spoiler: !watched
                && numbers != (None, None)
                && data.is_some_and(|d| d.meta_screen.blur_unwatched_episodes),
            depth: data
                .map(|d| d.card_depth)
                .filter(|depth| depth.enabled && depth.episode_cards_enabled),
            colors: (
                palette.background_card.to_rgb_u32(),
                palette.secondary.to_rgb_u32(),
                palette.on_secondary.to_rgb_u32(),
            ),
        }
    }

    /// The card on its own ground, `scale` times its size.
    pub(super) fn draw(&self, scale: f32) -> Vec<AnyElement> {
        let ground = div()
            .absolute()
            .inset_0()
            .rounded(px(self.radius * scale))
            .bg(rgba(self.colors.0 << 8 | 0x73));
        let mut parts = vec![ground.into_any_element()];
        match self.shape {
            Shape::Upright(card) => self.upright(card, scale, &mut parts),
            Shape::Lying(card, _) => self.lying(card, scale, &mut parts),
        }
        parts
    }

    fn picture(&self, scale: f32, corners: gpui::Corners<gpui::Pixels>) -> Option<gpui::Canvas<()>> {
        let (art, cache, url) = self.picture.clone()?;
        // The same pixels at any size: the menu's picture is there at once.
        let _ = scale;
        Some(if self.spoiler {
            art.spoiler_corners(cache, url, 768, corners)
        } else {
            art.fitted_corners(cache, url, 768, corners, gpui::ObjectFit::Cover)
        })
    }

    fn code_badge(&self, (letters, corner, x, y): Badge, ground: u32, scale: f32) -> Option<Div> {
        let code = self.code.clone()?;
        Some(
            div()
                .flex_none()
                .rounded(px(corner * scale))
                .px(px(x * scale))
                .py(px(y * scale))
                .bg(rgba(ground))
                .text_color(rgba(0xffffffe6))
                .one_line(letters * SP * scale, 14. * SP * scale)
                .font_weight(FontWeight::SEMIBOLD)
                .whitespace_nowrap()
                .child(code),
        )
    }

    /// `NuvioAnimatedEpisodeWatchedBadges`, this far from the corner.
    fn marks(&self, inner: f32, right: f32, scale: f32) -> Vec<AnyElement> {
        let mark = |label: &'static str, icon: &'static str, size: f32, beside: f32| {
            div()
                .id(label)
                .aria_label(label)
                .absolute()
                .top(px(inner * scale))
                .right(px((right + beside) * scale))
                .size(px(20. * scale))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgb(self.colors.1))
                .child(
                    svg()
                        .path(icon)
                        .size(px(size * scale))
                        .text_color(rgb(self.colors.2)),
                )
                .into_any_element()
        };
        let watched = self.watched.map(|label| mark(label, "material:check", 12., 0.));
        let again = self.again.map(|label| mark(label, "material:refresh", 14., 24.));
        watched.into_iter().chain(again).collect()
    }

    /// `EpisodeAvailabilityBadge`.
    fn availability(&self, scale: f32) -> Option<Div> {
        let label = self.unavailable.clone()?;
        Some(
            div()
                .absolute()
                .px(px(6. * scale))
                .py(px(3. * scale))
                .rounded(px(4. * scale))
                .bg(rgba(0x5d4037cc))
                .text_color(rgb(0xffffff))
                .one_line(11. * SP * scale, 16. * SP * scale)
                .font_weight(FontWeight::SEMIBOLD)
                .whitespace_nowrap()
                .child(label),
        )
    }

    /// `ImdbEpisodeRatingBadge`.
    fn rating(&self, logo: (f32, f32), size: f32, scale: f32) -> Option<Div> {
        let rating = self.rating.clone()?;
        Some(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(4. * scale))
                .text_color(rgb(ratings::IMDB))
                .material_line(size * SP * scale)
                .font_weight(FontWeight::SEMIBOLD)
                .child(ratings::imdb_logo(logo.0 * scale, logo.1 * scale))
                .child(rating),
        )
    }

    fn bar(&self, progress: f32, (left, bottom, width, height): (f32, f32, f32, f32), track: u32) -> Div {
        div()
            .absolute()
            .left(px(left))
            .bottom(px(bottom))
            .w(px(width))
            .h(px(height))
            .rounded_full()
            .bg(rgba(track))
            .child(
                div()
                    .w(px(width * progress.clamp(0., 1.)))
                    .h_full()
                    .rounded_full()
                    .bg(rgb(self.colors.1)),
            )
    }

    fn upright(&self, card: Upright, scale: f32, parts: &mut Vec<AnyElement>) {
        let radius = self.radius * scale;
        let at = |value: f32| px(value * scale);
        let picture = self.picture(scale, px(radius).into());
        parts.extend(picture.map(|picture| picture.absolute().inset_0().into_any_element()));
        let stops = [(0.42, 0.), (0.56, 0.2), (0.7, 0.45), (0.84, 0.68), (1., 0.92)];
        parts.push(shade::down(0, &stops, radius).into_any_element());
        parts.extend(self.marks(card.inner, card.inner, scale));
        parts.extend(self.availability(scale).map(|badge| {
            let badge = badge.top(at(card.inner));
            let badge = match self.watched {
                Some(_) => badge.left(at(card.inner)),
                None => badge.right(at(card.inner)),
            };
            badge.into_any_element()
        }));

        let small = || {
            div()
                .flex_none()
                .whitespace_nowrap()
                .material_line(card.small * SP * scale)
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgba(0xffffffc7))
        };
        let facts = self.length.is_some() || self.rating.is_some() || self.date.is_some();
        let facts = facts.then(|| {
            div()
                .flex()
                .items_center()
                .gap(at(12.))
                .children(self.length.clone().map(|length| small().child(length)))
                .children(self.rating(card.logo, card.small, scale))
                .child(div().flex_1())
                .children(self.date.clone().map(|date| small().child(date)))
        });
        let copy = div()
            .absolute()
            .left(at(card.inner))
            .right(at(card.inner))
            .bottom(at(if self.progress.is_some() { 18. } else { card.bottom }))
            .flex()
            .flex_col()
            .gap(at(6.))
            .text_color(rgb(0xffffff))
            .children(
                self.code_badge(card.badge, 0x0000006b, scale)
                    .map(|badge| badge.self_start()),
            )
            .child(
                div()
                    .lines(card.title.0 * SP * scale, card.title.1 * SP * scale)
                    .font_weight(FontWeight::EXTRA_BOLD)
                    .line_clamp(2)
                    .text_ellipsis()
                    .child(self.name.clone()),
            )
            .children(self.overview.clone().map(|overview| {
                div()
                    .material_lines(card.body.0 * SP * scale, card.body.1 * SP * scale)
                    .text_color(rgba(0xffffffdb))
                    .line_clamp(card.body.2)
                    .text_ellipsis()
                    .child(overview)
            }))
            .children(facts);
        parts.push(copy.into_any_element());
        if let Some(progress) = self.progress {
            let width = (card.width - card.inner * 2.) * scale;
            let place = (card.inner * scale, 8. * scale, width, 4. * scale);
            parts.push(self.bar(progress, place, 0xffffff38).into_any_element());
        }
        parts.push(match &self.depth {
            Some(depth) => poster_card::depth_over(depth, radius),
            None => edge(radius, 0xffffff1f),
        });
    }

    fn lying(&self, card: Lying, scale: f32, parts: &mut Vec<AnyElement>) {
        let radius = self.radius * scale;
        let at = |value: f32| px(value * scale);
        let corners = gpui::Corners {
            top_left: px(radius),
            bottom_left: px(radius),
            ..Default::default()
        };
        let badge = self.code_badge(card.badge, 0x000000d9, scale);
        let picture = div()
            .relative()
            .flex_none()
            .w(at(card.side))
            .h_full()
            .children(
                self.picture(scale, corners)
                    .map(|picture| picture.absolute().inset_0()),
            )
            .children(badge.map(|badge| badge.absolute().top(at(8.)).left(at(8.))))
            .children(self.marks(8., 8., scale))
            .children(self.availability(scale).map(|badge| {
                let bottom = if self.progress.is_some() { 24. } else { 8. };
                badge.left(at(8.)).bottom(at(bottom))
            }));
        let facts = self.date.is_some() || self.rating.is_some();
        let facts = facts.then(|| {
            let date = self.date.clone().map(|date| {
                div()
                    .min_w_0()
                    .truncate()
                    .lines(card.small * SP * scale, 14. * SP * scale)
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgba(MUTED << 8 | 204))
                    .child(date)
            });
            div()
                .flex()
                .items_center()
                .gap(at(12.))
                .children(date)
                .children(self.rating((24., 12.), card.small, scale))
        });
        let copy = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_hidden()
            .px(at(card.pad.0))
            .py(at(card.pad.1))
            .flex()
            .flex_col()
            .gap(at(card.gap))
            .child(
                div()
                    .flex_none()
                    .lines(card.title.0 * SP * scale, card.title.1 * SP * scale)
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(TEXT))
                    .line_clamp(card.title.2)
                    .text_ellipsis()
                    .child(self.name.clone()),
            )
            .children(facts)
            .children(self.overview.clone().map(|overview| {
                div()
                    .flex_none()
                    .lines(card.body.0 * SP * scale, card.body.1 * SP * scale)
                    .text_color(rgb(MUTED))
                    .line_clamp(card.body.2)
                    .text_ellipsis()
                    .child(overview)
            }));
        parts.push(
            div()
                .absolute()
                .inset_0()
                .flex()
                .child(picture)
                .child(copy)
                .into_any_element(),
        );
        if let Some(progress) = self.progress {
            let place = (12. * scale, 10. * scale, (card.side - 24.) * scale, 5. * scale);
            parts.push(self.bar(progress, place, TEXT << 8 | 0x24).into_any_element());
        }
        parts.push(edge(radius, 0xffffff1a));
    }
}

fn edge(radius: f32, color: u32) -> AnyElement {
    div()
        .absolute()
        .inset_0()
        .rounded(px(radius))
        .border_1()
        .border_color(rgba(color))
        .into_any_element()
}
