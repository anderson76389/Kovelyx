//! Release-style season selection and the native episode shelf.
use super::{
    spatial,
    view::{col, row},
    *,
};
use gpui::{Div, FontWeight, KeyDownEvent, Role, ScrollHandle, Stateful, div, point, px, rgb, rgba};
use nuvio_core::meta::MetaVideo;
use std::collections::BTreeSet;

#[path = "season_actions.rs"]
pub(super) mod season_actions;

#[derive(Default)]
pub(super) struct Ui {
    pub(super) page_scroll: ScrollHandle,
    pub(super) rail: ScrollHandle,
    pub(super) reveal_target: std::cell::Cell<bool>,
    pub(super) season_menu: Option<season_actions::Open>,
    lines: super::near::Lines,
    mover: super::drag_scroll::Mover,
    chips: ScrollHandle,
    chips_mover: super::drag_scroll::Mover,
    /// The title and the season that the row of seasons was moved to.
    chips_shown: std::cell::RefCell<Option<(String, i32)>>,
}

/// The desktop release's text scale.
const SP: f32 = 1.08;

fn normalized(season: Option<i32>) -> i32 {
    nuvio_trackers::series::normalize_details_season(season)
}

fn order(season: i32) -> i32 {
    if season == 0 { i32::MAX } else { season }
}
fn seasons(m: &MetaDetails) -> Vec<i32> {
    let mut result = m
        .videos
        .iter()
        .filter(|v| v.season.is_some() || v.episode.is_some())
        .map(|v| normalized(v.season))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    if result.is_empty() && m.kind != "series" && !m.videos.is_empty() {
        result.push(0)
    }
    result.sort_unstable_by_key(|&s| order(s));
    result
}
fn episodes(m: &MetaDetails, season: i32) -> Vec<&MetaVideo> {
    let episodes = nuvio_trackers::series::sorted_playable_episodes(m);
    if episodes.is_empty() && m.kind != "series" && season == 0 {
        return m.videos.iter().collect();
    }
    episodes
        .into_iter()
        .filter(|v| normalized(v.season) == season)
        .collect()
}

pub(super) fn initial_season(m: &MetaDetails, target: Option<&str>) -> Option<i32> {
    let available = seasons(m);
    target
        .and_then(|id| m.videos.iter().find(|e| e.id == id))
        .map(|e| normalized(e.season))
        .filter(|n| available.contains(n))
        .or_else(|| available.first().copied())
}

pub(super) fn available(ep: &MetaVideo) -> bool {
    nuvio_trackers::series::is_released_by(ep.released.as_deref(), ep.available, services::now())
}

fn label(season: i32, cx: &Context<Player>) -> String {
    if season == 0 {
        crate::locale::tr(cx, "episodes_specials", "Specials").into()
    } else {
        crate::locale_format::text(
            cx,
            "episodes_season",
            "Season %1$d",
            &[crate::locale_format::Arg::Number(season)],
        )
    }
}
/// `resolveSeasonPoster`.
fn season_image(m: &MetaDetails, season: i32) -> Option<&str> {
    let given = |url: &'_ Option<String>| url.as_deref().is_some_and(|url| !url.trim().is_empty());
    let own = episodes(m, season)
        .into_iter()
        .find(|video| given(&video.season_poster));
    own.and_then(|video| video.season_poster.as_deref()).or_else(|| {
        let poster = m.season_posters.iter().find(|(number, _)| *number == season);
        poster
            .map(|(_, url)| url.as_str())
            .filter(|url| !url.trim().is_empty())
    })
}

/// `SeriesContentSizing`, what it says of the choice of a season.
struct Sizes {
    title: f32,
    mode: f32,
    gap: f32,
    corner: f32,
    pad: (f32, f32),
    text: f32,
    poster: (f32, f32),
    poster_corner: f32,
}
fn sizes(width: f32) -> Sizes {
    let (title, mode, gap, corner, pad, text, poster, poster_corner) = if width >= 1440. {
        (28., 16., 20., 16., (20., 16.), 16., (140., 210.), 16.)
    } else if width >= 1024. {
        (26., 15., 18., 14., (18., 14.), 15., (130., 195.), 14.)
    } else if width >= 768. {
        (24., 14., 16., 12., (16., 12.), 17., (120., 180.), 12.)
    } else {
        (18., 12., 16., 12., (16., 12.), 15., (100., 150.), 8.)
    };
    Sizes {
        title,
        mode,
        gap,
        corner,
        pad,
        text,
        poster,
        poster_corner,
    }
}

/// The episode in its row or list, which opens its streams.
fn card(
    a: &Desktop,
    m: &Arc<MetaDetails>,
    ep: &MetaVideo,
    shape: episode_card::Shape,
    i: usize,
    cx: &Context<Player>,
) -> Div {
    let shown = episode_card::Card::new(a, m, ep, shape, available(ep), cx);
    let (width, height) = shape.size();
    let title = m.clone();
    let video = ep.id.clone();
    let action = move |v: &mut Player, cx: &mut Context<Player>| v.streams(title.clone(), video.clone(), cx);
    let pointer = action.clone();
    let key = format!("episode:{}", ep.id);
    let bounds: std::rc::Rc<std::cell::Cell<Option<gpui::Bounds<gpui::Pixels>>>> = Default::default();
    let item = div()
        .id(("episode", i))
        .relative()
        .w(px(width))
        .h(px(height))
        .flex_none()
        .rounded(px(shown.radius))
        .overflow_hidden()
        .children(shown.draw(1.))
        .role(Role::Button)
        .aria_label(ep.title.clone())
        .cursor_pointer()
        .when(a.zoom.as_ref().is_some_and(|menu| menu.lifts(&key)), |item| {
            item.opacity(0.)
        })
        .child(a.spatial.ring(
            key.clone(),
            shown.radius,
            shell::colors(a).focus_ring.to_rgb_u32(),
        ))
        .child(zoom_menu::measure(bounds.clone()))
        .on_click(cx.listener(move |v, _, _, cx| {
            // The release of a press that opened the menu is no click.
            if v.app().zoom.is_none() {
                pointer(v, cx)
            }
        }));
    let (episode, source) = (ep.id.clone(), key.clone());
    let item = zoom_menu::opens(
        item,
        bounds,
        move |v, bounds, cx| {
            let shown = shown.clone();
            let source = zoom_menu::Source {
                key: source.clone(),
                bounds,
                radius: shown.radius,
                art: None,
                fills: false,
                cover: std::rc::Rc::new(move |now, _| shown.draw(now / width)),
            };
            v.open_episode_actions(&episode, source, cx);
        },
        cx,
    );
    #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
    let item = item.child(episode_action_fixture::marker(format!("episode-card:{}", ep.id)));
    div()
        .flex_none()
        .w(px(width))
        .child(spatial::bare_target(item, key, a, cx, action))
}

/// `SeasonViewModeToggle`: it says which of the two is shown.
fn mode(posters: bool, size: f32, a: &Desktop, cx: &Context<Player>) -> Stateful<Div> {
    let label = if posters {
        crate::locale::tr(cx, "details_season_view_posters", "Posters")
    } else {
        crate::locale::tr(cx, "details_season_view_text", "Text")
    };
    let change = move |v: &mut Player, cx: &mut Context<Player>| {
        let Some(data) = v.app().data.clone() else { return };
        v.job(
            async move { data.set_season_text_mode(posters) },
            cx,
            move |v, _, cx| {
                v.app().details.season_text_mode = posters;
                cx.notify();
            },
        );
    };
    let button = div()
        .id("series-mode")
        .role(Role::Button)
        .aria_label(label)
        .cursor_pointer()
        .flex_none()
        .px(px(9.))
        .py(px(5.))
        .rounded(px(8.))
        .border_1()
        .border_color(rgba(0xffffff33))
        .bg(rgba(shell::colors(a).background_card.to_rgb_u32() << 8 | 0x59))
        .text_color(rgb(0x969ca3))
        .one_line(size * SP, 18. * SP)
        .font_weight(FontWeight::SEMIBOLD)
        .on_click(cx.listener(move |v, _, _, cx| change(v, cx)))
        .child(label);
    spatial::target(button, "series-mode".into(), a, cx, change)
}

/// `SeriesSeasonSelector`.
fn selector(
    a: &Desktop,
    m: &MetaDetails,
    (available_seasons, season): (Vec<i32>, i32),
    (width, pad): (f32, f32),
    cx: &Context<Player>,
) -> Div {
    let sizes = sizes(width - pad * 2.);
    let has_posters = available_seasons.iter().any(|n| season_image(m, *n).is_some());
    let posters = has_posters && !a.details.season_text_mode;
    let title = div()
        .px(px(pad))
        .flex()
        .items_center()
        .gap(px(12.))
        .child(
            div()
                .lines(sizes.title * SP, 24. * SP)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(0xf5f7f8))
                .child(crate::locale::tr(cx, "details_seasons", "Seasons")),
        )
        .when(has_posters, |title| title.child(mode(posters, sizes.mode, a, cx)));
    let chips_at = &a.series_ui.chips;
    let group = gpui::SharedString::from("detail-seasons-row");
    let mut chips = div()
        .flex()
        .id("detail-seasons")
        .w_full()
        .px(px(pad))
        .pb(px(4.))
        .gap(px(sizes.gap))
        .overflow_x_scroll()
        .restrict_scroll_to_axis()
        .drag_by(chips_at, &a.series_ui.chips_mover);
    let shown = (m.id.clone(), season);
    if a.series_ui.chips_shown.borrow().as_ref() != Some(&shown) {
        if let Some(index) = available_seasons.iter().position(|n| *n == season) {
            chips_at.scroll_to_item(index);
        }
        *a.series_ui.chips_shown.borrow_mut() = Some(shown);
    }
    let ground = shell::colors(a).background_card.to_rgb_u32();
    for (place, n) in available_seasons.into_iter().enumerate() {
        let active = n == season;
        let name = label(n, cx);
        let activate = move |v: &mut Player, cx: &mut Context<Player>| {
            let state = v.app();
            if state.season != Some(n) {
                state.season = Some(n);
                state.series_ui.rail.set_offset(point(px(0.), px(0.)));
                cx.notify();
            }
        };
        let ink = rgb(if active { 0xf5f7f8 } else { 0x969ca3 });
        let weight = if active {
            FontWeight::BOLD
        } else {
            FontWeight::SEMIBOLD
        };
        let item = div()
            // Its place in the row, which the arrows go by, and not the season's number.
            .id(("season", place))
            .role(Role::Button)
            .aria_label(name.clone())
            .aria_selected(active)
            .cursor_pointer()
            .flex_none()
            .relative()
            .text_color(ink)
            .on_click(cx.listener(move |v, _, _, cx| activate(v, cx)));
        let item = if posters {
            // `SeasonPosterButton`.
            let (w, h) = sizes.poster;
            let corner = sizes.poster_corner;
            let given = |url: &'_ Option<String>| url.clone().filter(|url| !url.trim().is_empty());
            let image = season_image(m, n)
                .map(str::to_owned)
                .or_else(|| given(&m.poster))
                .or_else(|| given(&m.background));
            let cache = a.data.as_ref().and_then(|d| d.images.clone());
            let art = cache
                .zip(image)
                .map(|(cache, url)| a.card_art().panel(cache, url, 384, corner));
            let edge = div().absolute().inset_0().rounded(px(corner));
            let edge = if active {
                edge.border_2()
                    .border_color(rgb(shell::colors(a).secondary.to_rgb_u32()))
            } else {
                edge.border_1().border_color(rgba(0xffffff1a))
            };
            let picture = div()
                .relative()
                .w(px(w))
                .h(px(h))
                .rounded(px(corner))
                .bg(rgba(ground << 8 | 0x80))
                .children(art.map(|art| art.absolute().inset_0()))
                .child(edge);
            item.w(px(w)).flex().flex_col().gap(px(8.)).child(picture).child(
                div()
                    .truncate()
                    .text_center()
                    .lines(sizes.text * SP, 20. * SP)
                    .font_weight(weight)
                    .child(name),
            )
        } else {
            // On a backdrop of its own color the chosen one is light, not a card.
            let chosen = if details::stage_is_plain(a) {
                rgba(ground << 8 | 0x99)
            } else {
                rgba(0xf5f7f814)
            };
            item.rounded(px(sizes.corner))
                .px(px(sizes.pad.0))
                .py(px(sizes.pad.1))
                .one_line(sizes.text * SP, 22. * SP)
                .whitespace_nowrap()
                .font_weight(weight)
                .when(active, |chip| chip.bg(chosen))
                .child(name)
        };
        let item = season_actions::chip(item, n, a, cx);
        chips = chips.child(spatial::target(item, format!("season:{n}"), a, cx, activate));
    }
    let arrows = a
        .series_ui
        .chips_mover
        .arrows(chips_at, group.clone(), pad, ground);
    let row = div().relative().group(group).child(chips).children(arrows);
    col().gap(px(12.)).child(title).child(row)
}

pub(super) fn render(a: &Desktop, m: &Arc<MetaDetails>, width: f32, pad: f32, cx: &Context<Player>) -> Div {
    let available_seasons = seasons(m);
    let selected = a
        .season
        .filter(|s| available_seasons.contains(s))
        .or_else(|| initial_season(m, a.details.target.as_deref()));
    let Some(season) = selected else {
        return col()
            .px(px(pad))
            .child(crate::locale::tr(cx, "compose_player_episodes", "Episodes"))
            .child(crate::locale::resource(cx, "details_series_missing_numbers", ""));
    };
    let inner = width - pad * 2.;
    let list = a.data.as_ref().is_some_and(|d| {
        d.meta_screen.episode_card_style == nuvio_core::meta_screen::MetaEpisodeCardStyle::List
    });
    let several = available_seasons.len() > 1;
    let mut body = col()
        .id("series-seasons")
        .w_full()
        .gap(px(if several { 12. } else { 16. }));
    if several {
        body = body.child(selector(a, m, (available_seasons, season), (width, pad), cx));
    } else {
        let title = if m.kind != "series" && season == 0 {
            crate::locale::tr(cx, "details_videos", "Videos").into()
        } else {
            label(season, cx)
        };
        body = body.child(details::section_title(title, inner).px(px(pad)));
    }
    let episodes = episodes(m, season);
    if list {
        let page = (&a.series_ui.page_scroll, a.spatial.page_ahead());
        let size = episode_card::lying(inner);
        let shape = episode_card::Shape::Lying(size, inner);
        let line = |i: usize| card(a, m, episodes[i], shape, i, cx);
        let rows = a
            .series_ui
            .lines
            .draw(page, (size.side, 12.), episodes.len(), line);
        return div().child(body.child(rows.id("series-episode-list").w_full().px(px(pad))));
    }
    let size = episode_card::upright(inner);
    let count = episodes.len();
    let stride = size.width + size.gap;
    let total = 2. * pad + count as f32 * size.width + count.saturating_sub(1) as f32 * size.gap;
    if a.series_ui.reveal_target.replace(false)
        && let Some(index) = a
            .details
            .target
            .as_deref()
            .and_then(|id| episodes.iter().position(|v| v.id == id))
    {
        a.series_ui.rail.set_offset(point(
            px(-(index as f32 * stride).min((total - width).max(0.))),
            px(0.),
        ));
    }
    let offset = (-f32::from(a.series_ui.rail.offset().x)).max(0.);
    let first = ((offset / stride).floor() as usize).saturating_sub(2).min(count);
    let last = (((offset + width) / stride).ceil() as usize)
        .saturating_add(2)
        .min(count);
    let mut rail = row()
        .id("detail-episodes")
        .w_full()
        .pl(px(pad))
        .pr(px(pad))
        .gap_0()
        .overflow_x_scroll()
        .restrict_scroll_to_axis()
        .drag_by(&a.series_ui.rail, &a.series_ui.mover)
        .on_scroll(cx.listener(|_, _, _, cx| cx.notify()));
    if first > 0 {
        rail = rail.child(div().flex_none().w(px(first as f32 * stride)));
    }
    for (i, ep) in episodes.into_iter().enumerate().take(last).skip(first) {
        rail = rail.child(card(a, m, ep, episode_card::Shape::Upright(size), i, cx));
        if i + 1 < count {
            rail = rail.child(div().flex_none().w(px(size.gap)));
        }
    }
    if last < count {
        rail = rail.child(div().flex_none().w(px((count - last) as f32 * stride - size.gap)));
    }
    let group = gpui::SharedString::from("detail-episodes-row");
    let ground = shell::colors(a).background_card.to_rgb_u32();
    let (handle, mover) = (&a.series_ui.rail, &a.series_ui.mover);
    let arrows = mover.arrows(handle, group.clone(), pad, ground);
    let row = div().relative().group(group).child(rail).children(arrows);
    let shelf = col()
        .w_full()
        .gap(px(8.))
        .child(row)
        .when(total > width, |shelf| {
            shelf.child(
                div()
                    .px(px(pad))
                    .child(row_bar::under("series-scrollbar", handle, a)),
            )
        });
    div().child(body.child(shelf))
}

impl Player {
    fn set_episode_group_watched(
        &mut self,
        meta: Arc<MetaDetails>,
        target: String,
        scope: crate::services::details::EpisodeScope,
        expected: Vec<(String, bool)>,
        cx: &mut Context<Self>,
    ) {
        let a = self.app();
        if a.loading || !matches!(&a.page, Page::Details(m) if Arc::ptr_eq(m, &meta)) {
            return;
        }
        let Some(data) = a.data.clone() else { return };
        self.job(
            async move { data.toggle_episode_group(&meta, &target, scope, &expected) },
            cx,
            |v, state, _| {
                v.app().details = state;
            },
        );
    }

    /// `openEpisodeOverlay`: the watched actions of the episode, of the ones before it and of its
    /// season, and the choice of a source while the profile chooses by itself.
    fn open_episode_actions(&mut self, id: &str, source: zoom_menu::Source, cx: &mut Context<Self>) {
        use crate::{
            locale::tr,
            locale_format::{Arg, text},
            services::details::{EpisodeScope, scoped_episodes},
        };
        use zoom_menu::Row;
        let a = self.app();
        let Page::Details(meta) = &a.page else { return };
        let meta = meta.clone();
        let Some(ep) = meta.videos.iter().find(|e| e.id == id).cloned() else {
            return;
        };
        let seen = &a.details.watched_episodes;
        let caption = if seen.contains(id) {
            tr(cx, "episode_mark_unwatched", "Mark as unwatched")
        } else {
            tr(cx, "episode_mark_watched", "Mark as watched")
        };
        let mut rows = Vec::new();
        let again = a.details.rewatched_episodes.contains(id);
        if seen.contains(id) && a.details.rewatching {
            let label = if again {
                tr(cx, "episode_mark_not_rewatched", "Mark as not rewatched")
            } else {
                tr(cx, "episode_mark_rewatched", "Mark as rewatched")
            };
            let (title, video) = (meta.clone(), ep.id.clone());
            rows.push(Row::new("material:refresh", label, move |v, cx| {
                v.set_episode_rewatched(title.clone(), video.clone(), !again, cx)
            }));
        }
        // The original watch can go once its rewatch is gone.
        if !again {
            let (title, video) = (meta.clone(), ep.id.clone());
            rows.push(Row::new("material:checkCircle", caption, move |v, cx| {
                v.set_title_watched(title.clone(), Some(video.clone()), cx)
            }));
        }
        let season = label(normalized(ep.season), cx);
        let stamp = services::now();
        for (scope, icon) in [
            (EpisodeScope::Previous, "material:doneAll"),
            (EpisodeScope::Season, "material:playlistAddCheckCircle"),
        ] {
            let Ok(group) = scoped_episodes(&meta, id, scope, stamp) else {
                continue;
            };
            if group.is_empty() {
                continue;
            }
            let expected: Vec<_> = group
                .iter()
                .map(|ep| (ep.id.clone(), seen.contains(&ep.id)))
                .collect();
            let all_seen = expected.iter().all(|(_, seen)| *seen);
            let caption = match (scope, all_seen) {
                (EpisodeScope::Previous, false) => {
                    tr(cx, "episode_mark_previous_watched", "Mark previous as watched").into()
                }
                (EpisodeScope::Previous, true) => tr(
                    cx,
                    "episode_mark_previous_unwatched",
                    "Mark previous as unwatched",
                )
                .into(),
                (EpisodeScope::Season, false) => text(
                    cx,
                    "episode_mark_season_watched",
                    "Mark %1$s as watched",
                    &[Arg::Text(&season)],
                ),
                (EpisodeScope::Season, true) => text(
                    cx,
                    "episode_mark_season_unwatched",
                    "Mark %1$s as unwatched",
                    &[Arg::Text(&season)],
                ),
            };
            let (meta, target) = (meta.clone(), ep.id.clone());
            rows.push(Row::new(icon, caption, move |v, cx| {
                v.set_episode_group_watched(meta.clone(), target.clone(), scope, expected.clone(), cx)
            }));
        }
        if a.data.as_ref().is_some_and(|data| data.chooses_sources()) {
            let (title, video) = (meta.clone(), ep.id.clone());
            rows.push(Row::new(
                "material:playArrow",
                tr(cx, "play_manually", "Play manually"),
                move |v, cx| {
                    v.streams_by_hand(title.clone(), video.clone(), cx);
                },
            ));
        }
        let subtitle = match ep.season.zip(ep.episode) {
            Some((season, episode)) => text(
                cx,
                "streams_episode_badge",
                "S%1$d E%2$d",
                &[Arg::Number(season), Arg::Number(episode)],
            ),
            None => season,
        };
        self.open_zoom_menu(source, ep.title, subtitle, rows, cx);
    }
}

#[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
#[path = "episode_action_fixture.rs"]
mod episode_action_fixture;
