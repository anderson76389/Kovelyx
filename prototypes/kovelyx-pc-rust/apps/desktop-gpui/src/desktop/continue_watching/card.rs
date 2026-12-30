//! The three looks of a Continue Watching card (`HomeContinueWatchingSection.kt`).
use super::{
    super::{art::Artwork, motion, shell, zoom_menu, *},
    Item,
    text::{self, Tone},
};
use gpui::{
    AnyElement, Bounds, Div, FontWeight, ObjectFit, Pixels, Role, SharedString, Stateful, div, prelude::*,
    px, relative, rgb, rgba, svg,
};
use nuvio_net::ImageCache;
use nuvio_trackers::preferences::SectionStyle;
use std::{cell::Cell, rc::Rc};

const TEXT: u32 = 0xf5f7f8;
const MUTED: u32 = 0x969ca3;
/// The app's text scale over the release's `sp`.
const SP: f32 = 1.08;
const GROWTH: f32 = 0.045;
/// How large the picture of a card is at most.
const EDGE: u32 = 512;

/// `rememberContinueWatchingLayout`: the sizes that follow the page's width.
#[derive(Clone, Copy)]
pub(super) struct Layout {
    pub(super) gap: f32,
    wide: (f32, f32),
    strip: f32,
    pad: f32,
    bar: f32,
    title: f32,
    meta: f32,
    poster_title: (f32, f32),
    poster_code: f32,
    bar_label: f32,
    wide_badge: f32,
    poster_badge: f32,
}
impl Layout {
    pub(super) fn new(width: f32) -> Self {
        let class = if width >= 1440. {
            0
        } else if width >= 1024. {
            1
        } else if width >= 768. {
            2
        } else {
            3
        };
        let of = |sizes: [f32; 4]| sizes[class];
        Self {
            gap: of([20., 18., 16., 16.]),
            wide: (of([400., 350., 320., 280.]), of([160., 140., 130., 120.])),
            strip: of([100., 90., 85., 80.]),
            pad: of([16., 14., 12., 12.]),
            bar: of([6., 5., 4., 4.]),
            title: of([20., 18., 17., 16.]),
            meta: of([16., 15., 14., 13.]),
            poster_title: (of([16., 15., 14., 14.]), of([40., 40., 38., 38.])),
            poster_code: of([14., 13., 12., 12.]),
            bar_label: of([14., 13., 12., 11.]),
            wide_badge: of([14., 13., 12., 12.]),
            poster_badge: of([12., 10., 10., 10.]),
        }
    }
}

/// `continueWatchingLandscapeCardMetrics`, by the width of the profile's posters.
#[derive(Clone, Copy)]
struct Metrics {
    pad: f32,
    gap: f32,
    inset: f32,
    badge_pad: (f32, f32),
    bar: (f32, f32),
    title: f32,
    meta: f32,
    badge: f32,
}
impl Metrics {
    fn new(poster: f32) -> Self {
        let class = if poster <= 108. {
            0
        } else if poster <= 120. {
            1
        } else {
            2
        };
        let of = |sizes: [f32; 3]| sizes[class];
        Self {
            pad: of([8., 9., 10.]),
            gap: of([1., 1., 2.]),
            inset: of([6., 6., 7.]),
            badge_pad: (of([6., 7., 7.]), of([2., 3., 3.])),
            bar: (of([8., 8., 9.]), of([3., 3., 4.])),
            title: of([12., 13., 14.]),
            meta: of([9., 10., 10.]),
            badge: of([8., 9., 10.]),
        }
    }
}

fn first<'a>(urls: impl IntoIterator<Item = Option<&'a String>>) -> Option<&'a str> {
    urls.into_iter()
        .flatten()
        .map(|url| url.trim())
        .find(|url| !url.is_empty())
}

/// Which picture stands for the item. `dated` is an episode that shows when it airs.
fn artwork(item: &Item, style: SectionStyle, thumbs: bool, dated: bool) -> Option<&str> {
    let thumb = item.episode_thumbnail.as_ref();
    let (poster, back, own) = (
        item.poster.as_ref(),
        item.background.as_ref(),
        item.image_url.as_ref(),
    );
    match style {
        SectionStyle::Card if !thumbs || item.is_next_up && dated && !item.is_release_alert => {
            first([back, poster, thumb, own])
        }
        SectionStyle::Card => first([thumb, back, poster, own]),
        SectionStyle::Poster if item.season_number.is_some() && item.episode_number.is_some() => {
            let other = own.filter(|url| thumb.is_none_or(|thumb| thumb.trim() != url.trim()));
            first([poster, back, other, thumb.filter(|_| thumbs), own])
        }
        _ if thumbs => first([thumb, poster, back, own]),
        _ => first([poster, back, thumb, own]),
    }
}

/// `shouldBlurContinueWatchingArtwork`: the picture of an episode that was not watched yet.
fn spoils(item: &Item, art: Option<&str>, hide: bool, thumbs: bool) -> bool {
    let given = |url: Option<&String>| url.map(|url| url.trim().to_owned()).filter(|url| !url.is_empty());
    let Some(thumb) = given(item.episode_thumbnail.as_ref()) else {
        return false;
    };
    hide && thumbs
        && !item.is_watched
        && given(item.background.as_ref()).as_ref() != Some(&thumb)
        && given(item.poster.as_ref()).as_ref() != Some(&thumb)
        && (item.is_next_up || item.progress_fraction < 0.9)
        && art == Some(thumb.as_str())
}

#[derive(Clone)]
struct Picture {
    artwork: Artwork,
    cache: ImageCache,
    url: String,
    blurred: bool,
    contained: bool,
}
impl Picture {
    fn draw(&self, corners: gpui::Corners<Pixels>) -> AnyElement {
        let (cache, url) = (self.cache.clone(), self.url.clone());
        // `cloudLibraryDisplayArtworkUrl`: this one comes with the app.
        if self.contained && url == services::cloud_library::TORBOX_POSTER {
            let logo = gpui::img("cloud-torbox")
                .size_full()
                .object_fit(ObjectFit::Contain);
            return logo.into_any_element();
        }
        if self.blurred {
            let radius = f32::from(corners.top_left);
            let panel = self.artwork.spoiler_panel(cache, url, EDGE, radius);
            return panel.size_full().into_any_element();
        }
        let fit = if self.contained {
            ObjectFit::Contain
        } else {
            ObjectFit::Cover
        };
        let picture = self.artwork.fitted_corners(cache, url, EDGE, corners, fit);
        picture.size_full().into_any_element()
    }
}

/// Everything a card shows, so that its actions can show it too, at any size.
#[derive(Clone)]
struct Face {
    style: SectionStyle,
    layout: Layout,
    metrics: Metrics,
    width: f32,
    radius: f32,
    picture: Option<Picture>,
    ground: u32,
    surface: u32,
    accent: u32,
    title: String,
    code: Option<String>,
    line: Option<String>,
    badge: Option<String>,
    tone: Tone,
    progress: f32,
    watched: String,
    shuffled: bool,
}

impl Face {
    fn badge(&self, size: f32, pad: (f32, f32), round: f32, scale: f32) -> Option<Div> {
        let label = self.badge.clone()?;
        let ground = match self.tone.color() {
            Some(color) => rgb(color),
            None => rgba(self.ground << 8 | 204),
        };
        Some(
            div()
                .flex_none()
                .px(px(pad.0 * scale))
                .py(px(pad.1 * scale))
                .rounded(px(round * scale))
                .bg(ground)
                .text_color(rgb(0xffffff))
                .text_size(px(size * SP * scale))
                .line_height(px(size * SP * 1.45 * scale))
                .font_weight(if self.style == SectionStyle::Card {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::BOLD
                })
                .whitespace_nowrap()
                .child(label),
        )
    }
    fn shuffle(&self, inset: f32, scale: f32) -> Option<AnyElement> {
        self.shuffled.then(|| {
            div()
                .absolute()
                .top(px(inset * scale))
                .left(px(inset * scale))
                .size(px(28. * scale))
                .rounded_full()
                .bg(rgba(0x000000cc))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    svg()
                        .path("material:shuffle")
                        .size(px(16. * scale))
                        .text_color(rgb(0xffffff)),
                )
                .into_any_element()
        })
    }
    fn bar(&self, height: f32, ground: gpui::Rgba) -> Div {
        div()
            .h(px(height))
            .rounded_full()
            .overflow_hidden()
            .bg(ground)
            .child(
                div()
                    .h_full()
                    .rounded_full()
                    .w(relative(self.progress.clamp(0., 1.)))
                    .bg(rgb(self.accent)),
            )
    }

    /// The card at this size; everything on it grows with it.
    fn draw(&self, width: f32) -> Vec<AnyElement> {
        let scale = width / self.width.max(1.);
        match self.style {
            SectionStyle::Card => self.card(scale),
            SectionStyle::Wide => self.wide(scale),
            SectionStyle::Poster => self.poster(scale),
        }
    }

    fn card(&self, scale: f32) -> Vec<AnyElement> {
        let m = self.metrics;
        let mut parts: Vec<AnyElement> = Vec::new();
        if let Some(picture) = &self.picture {
            let corners = px(self.radius * scale).into();
            // It ends a pixel before the shade over it, or its edge shows below that.
            let place = div().absolute().inset_0().bottom(px(1.));
            parts.push(place.child(picture.draw(corners)).into_any_element());
            let stops = [(0.45, 0.), (0.78, 0.7), (1., 0.95)];
            parts.push(shade::down(self.ground, &stops, self.radius * scale).into_any_element());
        }
        parts.extend(self.shuffle(m.inset, scale));
        let line = |size: f32, height: f32, weight, color: gpui::Rgba, text: String| {
            div()
                .truncate()
                .text_size(px(size * SP * scale))
                .line_height(px(size * SP * height * scale))
                .font_weight(weight)
                .text_color(color)
                .child(text)
        };
        let code = self.code.clone();
        let below = self.line.clone();
        parts.push(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom_0()
                .p(px(m.pad * scale))
                .flex()
                .flex_col()
                .gap(px(m.gap * scale))
                .children(code.map(|code| line(m.meta, 1.33, FontWeight::SEMIBOLD, rgb(TEXT), code)))
                .child(line(
                    m.title,
                    1.43,
                    FontWeight::SEMIBOLD,
                    rgb(TEXT),
                    self.title.clone(),
                ))
                .children(
                    below.map(|text| line(m.meta, 1.33, FontWeight::MEDIUM, rgba(TEXT << 8 | 184), text)),
                )
                .into_any_element(),
        );
        parts.extend(self.badge(m.badge, m.badge_pad, 4., scale).map(|badge| {
            badge
                .absolute()
                .top(px(m.inset * scale))
                .right(px(m.inset * scale))
                .into_any_element()
        }));
        if self.progress > 0. {
            parts.push(
                self.bar(3. * scale, rgba(0x0000004d))
                    .absolute()
                    .left(px(m.bar.0 * scale))
                    .right(px(m.bar.0 * scale))
                    .bottom(px(m.bar.1 * scale))
                    .into_any_element(),
            );
        }
        parts
    }

    fn wide(&self, scale: f32) -> Vec<AnyElement> {
        let l = self.layout;
        let meta = |text: String| {
            div()
                .truncate()
                .text_size(px(l.meta * SP * scale))
                .line_height(px(l.meta * SP * 1.33 * scale))
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(MUTED))
                .child(text)
        };
        let (badge_pad, badge_round) = if l.wide.0 < 350. {
            ((6., 3.), 4.)
        } else {
            ((8., 4.), 12.)
        };
        let radius = px(self.radius * scale);
        let corners = gpui::Corners {
            top_left: radius,
            bottom_left: radius,
            top_right: px(0.),
            bottom_right: px(0.),
        };
        let strip = div()
            .flex_none()
            .relative()
            .w(px(l.strip * scale))
            .h_full()
            .rounded_l(radius)
            .overflow_hidden()
            .bg(rgb(self.surface))
            .children(self.picture.as_ref().map(|picture| picture.draw(corners)))
            .children(self.shuffle(8., scale));
        let head = div()
            .flex()
            .items_start()
            .gap(px(4. * scale))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(l.title * SP * scale))
                    .line_height(px(l.title * SP * 1.4 * scale))
                    .font_weight(FontWeight::BOLD)
                    .child(self.title.clone()),
            )
            .children(self.badge(l.wide_badge, badge_pad, badge_round, scale));
        let top = div()
            .flex()
            .flex_col()
            .gap(px(6. * scale))
            .child(head)
            .children(self.code.clone().map(meta))
            .children(self.line.clone().map(meta));
        let progress = (self.progress > 0.).then(|| {
            div()
                .flex()
                .flex_col()
                .gap(px(4. * scale))
                .child(self.bar(l.bar * scale, rgba(0xffffff1a)))
                .child(
                    div()
                        .text_size(px(l.bar_label * SP * scale))
                        .line_height(px(l.bar_label * SP * 1.45 * scale))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(MUTED))
                        .child(self.watched.clone()),
                )
        });
        let body = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .p(px(l.pad * scale))
            .flex()
            .flex_col()
            .justify_between()
            .child(top)
            .children(progress);
        let edge = div()
            .absolute()
            .inset_0()
            .rounded(radius)
            .border(px(1.5))
            .border_color(rgba(0xffffff26));
        let content = div()
            .absolute()
            .inset_0()
            .flex()
            .text_color(rgb(TEXT))
            .child(strip)
            .child(body);
        vec![content.into_any_element(), edge.into_any_element()]
    }

    fn poster(&self, scale: f32) -> Vec<AnyElement> {
        let mut parts: Vec<AnyElement> = Vec::new();
        if let Some(picture) = &self.picture {
            let corners = px(self.radius * scale).into();
            let place = div().absolute().inset_0().child(picture.draw(corners));
            parts.push(place.into_any_element());
        }
        parts.extend(self.shuffle(8., scale));
        let badge = self.badge(self.layout.poster_badge, (6., 3.), 4., scale);
        parts.extend(badge.map(|badge| {
            badge
                .absolute()
                .top(px(8. * scale))
                .right(px(8. * scale))
                .into_any_element()
        }));
        if self.progress > 0. {
            parts.push(
                div()
                    .absolute()
                    .left(px(10. * scale))
                    .right(px(10. * scale))
                    .bottom(px(10. * scale))
                    .p(px(6. * scale))
                    .rounded_full()
                    .bg(rgb(self.surface))
                    .child(self.bar(self.layout.bar * scale, rgba(self.accent << 8 | 41)))
                    .into_any_element(),
            );
        }
        parts
    }
}

/// The width and height of a card on a page of this width.
pub(in crate::desktop) fn size(a: &Desktop, page: f32) -> (f32, f32) {
    let rows = &a.home.continue_rows;
    let poster = poster_width(a);
    match rows.prefs.style {
        SectionStyle::Card => {
            let width = poster * (180. / 110.) * 1.2;
            (width, width / 1.77)
        }
        SectionStyle::Wide => Layout::new(page).wide,
        SectionStyle::Poster => (poster, (poster / 0.675).round()),
    }
}
fn poster_width(a: &Desktop) -> f32 {
    (a.home.continue_rows.poster.width_dp.clamp(64, 320) as f32 * 1.4).round()
}

pub(super) fn card(
    a: &Desktop,
    item: &Item,
    index: usize,
    group: usize,
    page_width: f32,
    cx: &Context<Player>,
) -> Stateful<Div> {
    let prefs = &a.home.continue_rows.prefs;
    let style = &a.home.continue_rows.poster;
    let palette = shell::colors(a);
    let layout = Layout::new(page_width);
    let poster = poster_width(a);
    let (width, height) = size(a, page_width);
    let radius = style.corner_radius_dp.clamp(0, 40) as f32;
    let date = text::card_date(item, cx);
    let own = a.data.as_ref().and_then(|data| data.own_posters.watching(item));
    let art = a.own_or(own.as_ref(), item, EDGE, |item| {
        artwork(item, prefs.style, prefs.use_episode_thumbnails, date.is_some())
    });
    let shown = own.as_ref().unwrap_or(item);
    let hidden = spoils(shown, art, prefs.blur_next_up, prefs.use_episode_thumbnails);
    let title = text::episode_title(item, cx);
    let cache = a.data.as_ref().and_then(|d| d.images.clone());
    let face = Face {
        style: prefs.style,
        layout,
        metrics: Metrics::new(poster),
        width,
        radius,
        picture: cache.zip(art).map(|(cache, url)| Picture {
            artwork: a.card_art(),
            cache,
            url: url.to_owned(),
            blurred: hidden,
            contained: text::is_cloud(item),
        }),
        ground: palette.background.to_rgb_u32(),
        surface: palette.background_card.to_rgb_u32(),
        accent: palette.secondary.to_rgb_u32(),
        title: item.title.clone(),
        code: if prefs.style == SectionStyle::Wide {
            Some(text::meta_line(item, cx))
        } else {
            text::episode_code(item, cx)
        },
        line: if prefs.style == SectionStyle::Card {
            title.or(date)
        } else {
            title
        },
        badge: match prefs.style {
            SectionStyle::Card => Some(text::card_badge(item, cx)),
            SectionStyle::Wide => text::status_badge(item, false, cx),
            SectionStyle::Poster => text::status_badge(item, true, cx),
        },
        tone: Tone::of(item),
        progress: item.progress_fraction,
        watched: text::watched(item, cx),
        shuffled: item.shuffle_playback,
    };

    let key = format!("continue:{group}:{}", item.video_id);
    let (grown, growing) = a.hovers.share(&key, cx);
    let scale = 1. + GROWTH * grown;
    let (more_w, more_h) = (width * (scale - 1.) / 2., height * (scale - 1.) / 2.);
    let lifted = a.zoom.as_ref().is_some_and(|menu| menu.lifts(&key));
    let bounds: Rc<Cell<Option<Bounds<Pixels>>>> = Default::default();
    let tile = div()
        .absolute()
        .left(px(-more_w))
        .right(px(-more_w))
        .top(px(-more_h))
        .bottom(px(-more_h))
        .rounded(px(radius))
        .overflow_hidden()
        .bg(rgb(face.surface))
        .when(lifted, |tile| tile.opacity(0.))
        .children(face.draw(width * scale))
        .child(
            a.spatial
                .ring(key.clone(), radius, palette.focus_ring.to_rgb_u32()),
        )
        .child(zoom_menu::measure(bounds.clone()));
    let copy = (prefs.style == SectionStyle::Poster).then(|| {
        let code = face.code.clone().map(|code| {
            div()
                .flex_none()
                .pl(px(6.))
                .text_size(px(layout.poster_code * SP))
                .line_height(px(layout.poster_code * SP * 1.45))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(MUTED))
                .child(code)
        });
        div()
            .px(px(4.))
            .flex()
            .items_start()
            .justify_between()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h(px(layout.poster_title.1))
                    .line_clamp(2)
                    .text_size(px(layout.poster_title.0 * SP))
                    .line_height(px(18. * SP))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(TEXT))
                    .child(item.title.clone()),
            )
            .children(code)
    });
    // One copy for all that can be done with the card.
    let activation = Rc::new(item.clone());
    let (clicked, pressed) = (activation.clone(), activation.clone());
    let source = key.clone();
    let picture = art.map(str::to_owned);
    let card = div()
        .id(("continue-card", index * 2 + group))
        .role(Role::Button)
        .aria_label(format!("{} · {}", item.title, text::subtitle(item, cx)))
        .w_full()
        .cursor_pointer()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(div().relative().w_full().h(px(height)).child(tile))
        .children(copy)
        .on_click(cx.listener(move |v, _, _, cx| {
            // The release of a press that opened the menu is no click.
            if v.app().zoom.is_none() {
                v.continue_from_home((*clicked).clone(), cx)
            }
        }));
    let card = zoom_menu::opens(
        card,
        bounds,
        move |v, bounds, cx| {
            let face = face.clone();
            let source = zoom_menu::Source {
                key: source.clone(),
                bounds,
                radius,
                art: picture.clone(),
                fills: false,
                cover: Rc::new(move |w, _| face.draw(w)),
            };
            v.open_continue_actions((*pressed).clone(), source, cx);
        },
        cx,
    );
    #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
    let card = card.child(
        gpui::canvas(
            |_, _, _| (),
            move |bounds, _, _, _| super::remember_test_bounds(group, index, bounds),
        )
        .absolute()
        .inset_0(),
    );
    let card = super::super::spatial::bare_target(card, key.clone(), a, cx, move |v, cx| {
        v.continue_from_home((*activation).clone(), cx)
    });
    div()
        .id((SharedString::from(format!("frame:{key}")), index))
        .flex_none()
        .w(px(width))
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
    use nuvio_trackers::WatchProgressEntry;

    fn episode() -> Item {
        let mut item =
            WatchProgressEntry::new("series", "tt1", "series", "ep1", "Series").to_continue_watching_item();
        item.episode_thumbnail = Some("episode".into());
        item.image_url = item.episode_thumbnail.clone();
        item.background = Some("series".into());
        item.season_number = Some(1);
        item.episode_number = Some(1);
        item.progress_fraction = 0.4;
        item
    }

    #[test]
    fn an_unwatched_episodes_own_picture_is_blurred_and_no_other() {
        let mut item = episode();
        assert_eq!(artwork(&item, SectionStyle::Card, true, false), Some("episode"));
        assert!(spoils(&item, Some("episode"), true, true));
        assert!(!spoils(&item, Some("episode"), false, true));
        assert!(!spoils(&item, Some("series"), true, true));
        item.progress_fraction = 0.95;
        assert!(!spoils(&item, Some("episode"), true, true));
        item.progress_fraction = 0.4;
        item.background = Some("episode".into());
        assert!(!spoils(&item, Some("episode"), true, true));
    }

    #[test]
    fn each_look_has_its_own_choice_of_picture() {
        let mut item = episode();
        assert_eq!(artwork(&item, SectionStyle::Card, false, false), Some("series"));
        assert_eq!(artwork(&item, SectionStyle::Wide, true, false), Some("episode"));
        assert_eq!(artwork(&item, SectionStyle::Poster, true, false), Some("series"));
        item.is_next_up = true;
        assert_eq!(artwork(&item, SectionStyle::Card, true, true), Some("series"));
        item.is_release_alert = true;
        assert_eq!(artwork(&item, SectionStyle::Card, true, true), Some("episode"));
        item.background = None;
        assert_eq!(
            artwork(&item, SectionStyle::Poster, false, false),
            Some("episode")
        );
    }
}
