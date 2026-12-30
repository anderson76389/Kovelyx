//! A title's page (`MetaDetailsScreen`): the picture behind it, what it is and what can be done with
//! it, and the sections the profile chose under that.
use super::*;
use crate::locale::tr;
use crate::locale_format::runtime;
use gpui::{Div, FontWeight, Role, canvas, div, px, rgb, rgba};
use nuvio_core::meta_screen::MetaScreenSectionKey;
use std::{cell::Cell, collections::HashMap};

mod actions;
pub(super) mod kept;
pub(super) mod open;
mod sections;
mod stage;
pub(super) use actions::stage_is_plain;
pub(super) use sections::{Row, heading as section_title, rail};
pub(super) use stage::{backdrop, backdrop_tint, scrollbar_tone};

const TEXT: u32 = 0xf5f7f8;
const MUTED: u32 = 0x969ca3;
const SCALE: f32 = 1.08;
/// The part above the sections is at least this tall.
const SHORTEST: f32 = 660.;
/// What needs the network and is not the title itself starts this long after the page shows.
const LATER: Duration = Duration::from_millis(250);

/// What the page of the open title remembers until it is left.
#[derive(Default)]
pub(super) struct Ui {
    opening: Option<(u64, tokio::task::AbortHandle)>,
    /// How tall the part above the sections was drawn, and how far the page turned to its color.
    hero: Cell<f32>,
    tint: Cell<Option<motion::Glide>>,
    pub(super) stretch: stretch::Stretch,
    pub(super) rows: home_scroll::HomeScroll,
    menu: Cell<Option<motion::Glide>>,
    tabs: HashMap<i32, MetaScreenSectionKey>,
    waiting: Cell<Option<Instant>>,
    ratings: Option<services::ratings::TitleRatings>,
    /// What IMDb has for the episodes, in place of the addon's own.
    pub(super) episode_ratings: Arc<services::episode_ratings::Ratings>,
    /// The similar titles of the service chosen for them, in place of the title's own.
    related: Option<(Vec<MetaPreview>, Option<nuvio_core::meta::MoreLikeThisSource>)>,
    /// The wide pictures of the titles in the collection, by title.
    backdrops: HashMap<String, String>,
    /// The kind of trailers that is listed, and whether its menu is open.
    pub(super) trailer_kind: Option<String>,
    pub(super) trailer_menu: bool,
    later: Option<gpui::Task<()>>,
}
impl Ui {
    /// Whether the page scrolled past the part above the sections.
    pub(super) fn passed(&self, page: &gpui::ScrollHandle) -> bool {
        self.hero.get() > 0. && -f32::from(page.offset().y) > self.hero.get()
    }
    /// The clock of everything on the page that is still loading.
    pub(super) fn started(&self, cx: &gpui::App) -> Instant {
        let started = self
            .waiting
            .get()
            .unwrap_or_else(|| cx.background_executor().now());
        self.waiting.set(Some(started));
        started
    }
}
impl Drop for Ui {
    fn drop(&mut self) {
        if let Some((_, opening)) = self.opening.take() {
            opening.abort();
        }
    }
}

/// `hasEpisodes`: videos without any number are no episodes.
fn numbered(m: &MetaDetails) -> bool {
    m.videos.iter().any(|v| v.season.is_some() || v.episode.is_some())
}

fn is_series(m: &MetaDetails) -> bool {
    m.kind == "series" || numbered(m)
}

impl Player {
    /// Asks for what completes the page of the title that just opened.
    fn title_shown(&mut self, cx: &mut Context<Self>) {
        let a = self.app();
        let (Page::Details(m), Some(data)) = (&a.page, a.data.clone()) else {
            return;
        };
        let title = m.clone();
        let shown = title.clone();
        let (settled, history) = (title.clone(), data.clone());
        rt().spawn_blocking(move || history.tracking().settle_series(&settled));
        a.details_ui.later = Some(cx.spawn(async move |this, cx| {
            let collection = title.collection_items.iter();
            let collection: Vec<_> = collection
                .map(|item| (item.id.clone(), item.kind.clone()))
                .collect();
            let backdrops = rt().spawn({
                let data = data.clone();
                async move { data.backdrops(collection).await }
            });
            let related = rt().spawn({
                let (data, title) = (data.clone(), title.as_ref().clone());
                async move { data.related_titles(title).await }
            });
            let episodes = rt().spawn({
                let (data, title) = (data.clone(), title.clone());
                async move { data.episode_ratings(&title).await }
            });
            let ratings = rt().spawn(async move { data.title_ratings(&title).await });
            cx.background_executor().timer(LATER).await;
            let here = |v: &mut Player| matches!(&v.app().page, Page::Details(m) if Arc::ptr_eq(m, &shown));
            let _ = this.update(cx, |v, cx| {
                if here(v) {
                    v.start_comments(cx);
                }
            });
            let backdrops = backdrops.await.unwrap_or_default();
            let _ = this.update(cx, |v, cx| {
                if here(v) && !backdrops.is_empty() {
                    v.app().details_ui.backdrops = backdrops;
                    cx.notify();
                }
            });
            let related = related.await.ok();
            let _ = this.update(cx, |v, cx| {
                if here(v) {
                    v.app().details_ui.related = related;
                    cx.notify();
                }
            });
            let ratings = ratings.await.ok();
            let _ = this.update(cx, |v, cx| {
                if here(v) {
                    v.app().details_ui.ratings = ratings;
                    cx.notify();
                }
            });
            let episodes = episodes.await.unwrap_or_default();
            let _ = this.update(cx, |v, cx| {
                if here(v) && !episodes.is_empty() {
                    v.app().details_ui.episode_ratings = episodes;
                    cx.notify();
                }
            });
        }));
    }
}

/// How many lines a text takes at this width.
pub(super) fn lines(text: &str, width: f32, size: f32, cx: &gpui::App) -> usize {
    let font = gpui::font(crate::assets::ui_font_family());
    let mut wrapper = cx.text_system().line_wrapper(font, px(size));
    text.lines()
        .map(|line| {
            let line = [gpui::LineFragment::text(line)];
            let breaks = wrapper.wrap_line(&line, px(width), Default::default());
            breaks.count() + 1
        })
        .sum()
}

/// `DesktopHeroMetaRow`.
fn meta_row(m: &Arc<MetaDetails>, a: &Desktop, cx: &Context<Player>) -> Div {
    let given = |value: Option<&String>| value.map(|v| v.trim().to_owned()).filter(|v| !v.is_empty());
    let settings = a.data.as_ref().map(|d| &d.meta_screen);
    let year = given(m.release_info.as_ref())
        .map(|date| date.chars().take(4).collect::<String>())
        .filter(|year| year.chars().count() == 4);
    let seasons: std::collections::HashSet<_> = m
        .videos
        .iter()
        .filter_map(|v| v.season)
        .filter(|n| *n > 0)
        .collect();
    let seasons = (!seasons.is_empty()).then(|| {
        crate::locale_format::plural(
            cx,
            ["details_season_count.one", "details_season_count.other"],
            ["%1$d Season", "%1$d Seasons"],
            seasons.len() as i32,
        )
    });
    let length = given(m.runtime.as_ref()).and_then(|raw| runtime(cx, &raw));
    let words = [year, seasons, length].into_iter().flatten().map(|word| {
        div()
            .flex_none()
            .lines(16. * SCALE, 20. * SCALE)
            .font_weight(FontWeight::BOLD)
            .child(word)
    });
    let age = given(m.age_rating.as_ref()).map(|age| {
        div()
            .flex_none()
            .border_1()
            .border_color(rgba(TEXT << 8 | 89))
            .rounded(px(6.))
            .px(px(8.))
            .py(px(2.))
            .one_line(13. * SCALE, 14. * SCALE)
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(MUTED))
            .child(age)
    });
    let elsewhere = a
        .details_ui
        .ratings
        .as_ref()
        .is_some_and(|ratings| ratings.active);
    let imdb = given(m.imdb_rating.as_ref())
        .filter(|raw| {
            raw.parse::<f32>()
                .is_ok_and(|value| value.is_finite() && value > 0.)
        })
        .filter(|_| settings.is_none_or(|s| s.show_overall_ratings) && !elsewhere);
    let imdb = imdb.map(|raw| {
        ratings::imdb(raw)
            .lines(14. * SCALE, 20. * SCALE)
            .font_weight(FontWeight::BOLD)
    });
    div()
        .flex()
        .items_center()
        .gap(px(16.))
        .children(words)
        .children(age)
        .children(imdb)
        .children(rating_sheet::chip(m, a, cx))
}

/// `ExpandableDescription`: four lines, and all of it after a click.
fn about(text: &str, width: f32, a: &Desktop, cx: &Context<Player>) -> Div {
    let more = lines(text, width, 16. * SCALE, cx) > 4;
    let open = a.description_expanded && more;
    let label = if open {
        tr(cx, "details_show_less", "Show Less")
    } else {
        // The arrow at the end of the text is drawn as an icon.
        tr(cx, "details_show_more", "Show More").trim_end_matches(['\u{25be}', ' '])
    };
    let toggle = |v: &mut Player, cx: &mut Context<Player>| {
        v.app().description_expanded = !v.app().description_expanded;
        cx.notify()
    };
    let words = div().id("synopsis").w_full().flex().flex_col().gap(px(4.)).child(
        div()
            .w_full()
            .lines(16. * SCALE, 22. * SCALE)
            .when(!open, |words| words.line_clamp(4).text_ellipsis())
            .child(text.to_owned()),
    );
    if !more {
        return div().w_full().child(words);
    }
    let words = words
        .role(Role::Button)
        .aria_label(label)
        .cursor_pointer()
        .rounded(px(8.))
        .on_click(cx.listener(move |v, _, _, cx| toggle(v, cx)))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(5.))
                .min_h(px(32.))
                .px(px(12.))
                .text_size(px(14. * SCALE))
                .line_height(px(20. * SCALE))
                .text_color(rgb(MUTED))
                .child(label)
                .child(
                    gpui::svg()
                        .path(if open {
                            "material:keyboardArrowUp"
                        } else {
                            "material:keyboardArrowDown"
                        })
                        .size(px(20.))
                        .text_color(rgb(MUTED)),
                ),
        );
    div()
        .w_full()
        .child(spatial::target(words, "details:about".into(), a, cx, toggle))
}

fn title(m: &MetaDetails, a: &Desktop) -> Div {
    let name = || {
        div()
            .w_full()
            .lines(48. * SCALE, 52. * SCALE)
            .font_weight(FontWeight::EXTRA_BOLD)
            .line_clamp(3)
            .text_ellipsis()
            .child(m.name.clone())
    };
    let cache = a.data.as_ref().and_then(|d| d.images.as_ref());
    let logo = m.logo.as_ref().filter(|url| !url.trim().is_empty());
    let Some((cache, url)) = cache.zip(logo) else {
        return name();
    };
    // The name is for a title whose logo cannot be shown. While one is on its way its place is empty.
    if a.artwork.variant_outcome(url, 704) == Some(false) {
        return name();
    }
    div().relative().w_full().max_w(px(560.)).h(px(120.)).child(
        a.artwork
            .logo(cache.clone(), url.clone(), 704)
            .absolute()
            .inset_0()
            .size_full(),
    )
}

/// `DesktopDetailHero`.
fn hero(
    m: &Arc<MetaDetails>,
    a: &Desktop,
    width: f32,
    pad: f32,
    window: &Window,
    cx: &Context<Player>,
) -> Div {
    let ui = &a.details_ui;
    let (stretch, _) = ui.stretch.now();
    let inner = (width.min(760.) - pad - 32.).max(100.);
    let info = div()
        .w_full()
        .max_w(px(760.))
        .pl(px(pad))
        .pr(px(32.))
        .pb(px(40.))
        .flex()
        .flex_col()
        .items_start()
        .text_color(rgb(TEXT))
        .child(title(m, a))
        .child(meta_row(m, a, cx).mt(px(20.)));
    let ratings = ui.ratings.as_ref().filter(|ratings| ratings.active);
    let ratings = ratings.map(|found| &found.ratings).filter(|all| !all.is_empty());
    let genres = m.genres.iter().take(4).cloned().collect::<Vec<_>>().join(" • ");
    let description = m
        .description
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty());
    let info = info
        .children(ratings.map(|all| super::ratings::row(all, cx).mt(px(12.)).max_w(px(520.))))
        .when(!genres.is_empty(), |info| {
            info.child(
                div()
                    .w_full()
                    .truncate()
                    .lines(14. * SCALE, 20. * SCALE)
                    .down(12.)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(MUTED))
                    .child(genres),
            )
        })
        .children(description.map(|text| about(text, inner, a, cx).mt(px(16.))))
        .child(actions::row(m, a, cx).mt(px(28.)));
    let (label, icon) = if window.is_fullscreen() {
        (
            tr(cx, "action_exit_fullscreen", "Exit fullscreen"),
            "icon-fullscreen-exit",
        )
    } else {
        (tr(cx, "action_fullscreen", "Fullscreen"), "icon-fullscreen")
    };
    // Its height without the stretch, which the picture behind it goes by.
    let player = cx.weak_entity();
    let measure = canvas(
        move |bounds, _, cx| {
            let height = f32::from(bounds.size.height) - stretch;
            let _ = player.update(cx, |v, cx| {
                let known = &v.app().details_ui.hero;
                if (known.replace(height) - height).abs() > 0.5 {
                    cx.notify();
                }
            });
        },
        |_, (), _, _| {},
    );
    div()
        .relative()
        .w_full()
        .min_h(px(SHORTEST + stretch))
        .flex()
        .flex_col()
        .justify_end()
        .child(measure.absolute().inset_0())
        .child(info)
        .children(trailer::sound_button(
            a,
            pad,
            a.home.trailer_preview.share(cx).0,
            cx,
        ))
        .child(
            home::round_button("details-fullscreen", label, icon, a)
                .reach(cx)
                .right(px(pad))
                .on_click(|_, window, _| window.toggle_fullscreen()),
        )
}

pub(super) fn screen(
    m: &Arc<MetaDetails>,
    a: &Desktop,
    width: f32,
    window: &Window,
    cx: &Context<Player>,
) -> Div {
    let pad = home::padding(width);
    div()
        .w_full()
        .flex()
        .flex_col()
        .pb(px(52.))
        .child(hero(m, a, width, pad, window, cx))
        .child(sections::all(m, a, width, pad, cx))
}

/// The way back, which stays while the page scrolls.
pub(super) fn overlay(pad: f32, cx: &Context<Player>) -> Div {
    div().absolute().top(px(32.)).left(px(pad)).child(
        div()
            .id("details-back")
            .role(Role::Button)
            // What is under it is not pressed with it.
            .occlude()
            .aria_label(tr(cx, "action_back", "Back"))
            .reach(cx)
            .cursor_pointer()
            .size(px(48.))
            .rounded_full()
            .bg(rgba(0x00000057))
            .flex()
            .items_center()
            .justify_center()
            .focus_visible(|s| s.border_2().border_color(rgb(TEXT)))
            .child(gpui::svg().path("nav-back").size(px(24.)).text_color(rgb(TEXT)))
            .on_click(cx.listener(|v, _, _, cx| v.back_screen(cx))),
    )
}
