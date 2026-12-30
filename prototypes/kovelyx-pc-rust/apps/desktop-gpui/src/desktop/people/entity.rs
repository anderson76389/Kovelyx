//! The page of a production company or network (`EntityBrowseView.svelte`): who it is beside its
//! titles, or above them in a narrow window.
use super::super::{
    details::{Row, rail},
    home_scroll::HomeScroll,
    *,
};
use super::{BrowsePage, Query, Status};
use crate::locale::tr;
use crate::locale_format::{Arg, text};
use gpui::{Div, FontWeight, ObjectFit, Role, ScrollHandle, canvas, div, px, rgb, rgba};
use nuvio_metadata::tmdb::metadata::{
    TmdbEntityBrowseData, TmdbEntityHeader, TmdbEntityKind, TmdbEntityMediaType, TmdbEntityRail,
    TmdbEntityRailType,
};

const TEXT: f32 = 1.08;
const INK: u32 = 0xf5f7f8;
const MUTED: u32 = 0x969ca3;
const OUTLINE: u32 = 0x252a2a;
const WIDE: f32 = 900.;

/// Where the page and its rows were left.
#[derive(Default)]
pub(super) struct State {
    aside: ScrollHandle,
    page: ScrollHandle,
    rows: HomeScroll,
    mover: drag_scroll::Mover,
    /// The pages of each row that were asked for.
    asked: std::cell::RefCell<std::collections::HashSet<(usize, u32)>>,
}
impl State {
    pub(super) fn asks(&self, row: usize, page: u32) -> bool {
        self.asked.borrow_mut().insert((row, page))
    }
}

fn words(size: f32, line: f32) -> Div {
    div().lines(size * TEXT, line * TEXT)
}

fn given(value: Option<&String>) -> Option<&str> {
    value.map(|value| value.trim()).filter(|value| !value.is_empty())
}

/// `entityRailTitle`.
fn title(rail: &TmdbEntityRail, cx: &gpui::App) -> String {
    let media = match rail.media_type {
        TmdbEntityMediaType::Movie => tr(cx, "media_movies", "Movies"),
        TmdbEntityMediaType::Tv => tr(cx, "media_series", "Series"),
    };
    let kind = match rail.rail_type {
        TmdbEntityRailType::Popular => tr(cx, "details_browse_rail_popular", "Popular"),
        TmdbEntityRailType::TopRated => tr(cx, "details_browse_rail_top_rated", "Top Rated"),
        TmdbEntityRailType::Recent => tr(cx, "details_browse_rail_recent", "Recent"),
    };
    let args = [media, kind].map(Arg::Text);
    text(cx, "details_browse_rail_title", "%1$s • %2$s", &args)
}

fn kind(header: &TmdbEntityHeader, cx: &gpui::App) -> &'static str {
    match header.kind {
        TmdbEntityKind::Network => tr(cx, "details_browse_kind_network", "Network"),
        TmdbEntityKind::Company => tr(cx, "details_browse_kind_company", "Production Company"),
    }
}

fn initials(name: &str) -> String {
    let letters: String = name
        .split_whitespace()
        .take(2)
        .filter_map(|word| word.chars().next())
        .flat_map(char::to_uppercase)
        .collect();
    if letters.is_empty() { "?".into() } else { letters }
}

/// The first title of the kind the page was opened from, whose poster is very faint behind it.
fn behind(data: &TmdbEntityBrowseData, source: &str) -> Option<MetaPreview> {
    let films = source.trim().eq_ignore_ascii_case("movie");
    let wanted = if films {
        TmdbEntityMediaType::Movie
    } else {
        TmdbEntityMediaType::Tv
    };
    let of = |rail: &TmdbEntityRail| rail.items.first().cloned();
    let own = data
        .rails
        .iter()
        .find(|rail| rail.media_type == wanted)
        .and_then(of);
    own.or_else(|| data.rails.first().and_then(of))
}

fn logo(url: &str, a: &Desktop, w: f32, h: f32) -> Option<Div> {
    let cache = a.data.as_ref()?.images.as_ref()?;
    Some(
        div().w(px(w)).h(px(h)).child(
            a.artwork
                .fitted(cache.clone(), url.to_owned(), 384, 0., ObjectFit::Contain)
                .size_full(),
        ),
    )
}

fn label(name: &'static str) -> Div {
    words(11., 16.)
        .font_weight(FontWeight::BOLD)
        .text_color(rgba(MUTED << 8 | 179))
        .truncate()
        .child(name.to_uppercase())
}

/// `EntityIdentitySidebar`.
fn aside(data: &TmdbEntityBrowseData, a: &Desktop, cx: &gpui::App) -> Div {
    let header = &data.header;
    let palette = shell::colors(a);
    let accent = palette.secondary.to_rgb_u32();
    let sign = given(header.logo.as_ref()).and_then(|url| logo(url, a, 148., 68.));
    let sign = match sign {
        Some(logo) => div()
            .flex_none()
            .w(px(184.))
            .h(px(104.))
            .p(px(18.))
            .rounded(px(18.))
            .bg(rgb(0xffffff))
            .child(logo),
        None => div()
            .flex_none()
            .size(px(144.))
            .rounded(px(28.))
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(accent << 8 | 36))
            .child(
                words(28., 36.)
                    .boxed()
                    .size(px(120.))
                    .rounded(px(24.))
                    .border_1()
                    .border_color(rgba(OUTLINE << 8 | 102))
                    .bg(rgb(palette.background_card.to_rgb_u32()))
                    .flex()
                    .items_center()
                    .justify_center()
                    .font_weight(FontWeight::EXTRA_BOLD)
                    .child(initials(&header.name)),
            ),
    };
    let country = given(header.origin_country.as_ref());
    let other = given(header.secondary_label.as_ref());
    let line = [other, country]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
    let titles: usize = data.rails.iter().map(|rail| rail.items.len()).sum();
    let titles = (titles > 0).then(|| {
        crate::locale_format::plural(
            cx,
            ["entity_browse_title_count_one", "entity_browse_title_count_other"],
            ["%1$d title", "%1$d titles"],
            titles as i32,
        )
    });
    let facts = [
        (
            tr(cx, "entity_browse_country", "Country"),
            country.map(str::to_owned),
        ),
        (tr(cx, "entity_browse_type", "Type"), other.map(str::to_owned)),
        (tr(cx, "entity_browse_catalogue", "Catalogue"), titles),
    ];
    let facts = facts.into_iter().filter_map(|(name, value)| {
        let value = words(14., 20.).text_color(rgb(MUTED)).line_clamp(3).child(value?);
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(label(name))
                .child(value),
        )
    });
    let about = given(header.description.as_ref()).map(|about| {
        div()
            .flex()
            .flex_col()
            .gap(px(22.))
            .child(div().h(px(1.)).bg(rgba(OUTLINE << 8 | 77)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(9.))
                    .child(label(tr(cx, "entity_browse_about", "About")))
                    .child(
                        words(14., 22.)
                            .text_color(rgb(MUTED))
                            .line_clamp(12)
                            .text_ellipsis()
                            .child(about.to_owned()),
                    ),
            )
    });
    div()
        .flex()
        .flex_col()
        .gap(px(22.))
        .pt(px(72.))
        .pr(px(36.))
        .pb(px(42.))
        .pl(px(40.))
        .child(
            words(11., 16.)
                .font_weight(FontWeight::EXTRA_BOLD)
                .text_color(rgb(accent))
                .truncate()
                .child(kind(header, cx).to_uppercase()),
        )
        .child(sign)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(9.))
                .child(
                    words(28., 34.)
                        .font_weight(FontWeight::EXTRA_BOLD)
                        .line_clamp(3)
                        .text_ellipsis()
                        .child(header.name.clone()),
                )
                .when(!line.is_empty(), |name| {
                    name.child(words(14., 20.).text_color(rgb(MUTED)).line_clamp(2).child(line))
                }),
        )
        .child(div().flex().flex_col().gap(px(15.)).children(facts))
        .children(about)
}

/// `EntityHeroSection`.
fn header(header: &TmdbEntityHeader, a: &Desktop, cx: &gpui::App) -> Div {
    let parts = [header.origin_country.as_ref(), header.secondary_label.as_ref()];
    let line = parts
        .into_iter()
        .filter_map(given)
        .collect::<Vec<_>>()
        .join(" • ");
    let sign = given(header.logo.as_ref()).and_then(|url| logo(url, a, 120., 44.));
    div()
        .flex()
        .flex_col()
        .items_start()
        .px(px(20.))
        .pb(px(16.))
        .child(
            words(14., 18.)
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(MUTED))
                .child(kind(header, cx)),
        )
        .children(sign.map(|logo| {
            div()
                .mt(px(8.))
                .px(px(16.))
                .py(px(8.))
                .rounded(px(8.))
                .bg(rgb(0xffffff))
                .child(logo)
        }))
        .child(
            words(26., 30.)
                .down(12.)
                .font_weight(FontWeight::EXTRA_BOLD)
                .line_clamp(2)
                .child(header.name.clone()),
        )
        .when(!line.is_empty(), |part| {
            part.child(words(14., 20.).down(6.).text_color(rgb(MUTED)).child(line))
        })
        .children(given(header.description.as_ref()).map(|about| {
            words(14., 20.)
                .down(10.)
                .text_color(rgb(MUTED))
                .line_clamp(4)
                .text_ellipsis()
                .child(about.to_owned())
        }))
}

/// The rows, each of which asks for its next titles towards its end.
fn rows(data: &TmdbEntityBrowseData, state: &State, pad: f32, a: &Desktop, cx: &Context<Player>) -> Vec<Div> {
    let step = poster_shelf::poster_look(a).width + 10.;
    let rails = data.rails.iter().enumerate();
    rails
        .filter(|(_, rail)| !rail.items.is_empty())
        .map(|(n, one)| {
            let place = Row {
                name: ("entity-rail", n),
                rows: &state.rows,
                page: &state.page,
                pad,
            };
            let handle = state.rows.handle(place.key());
            let (count, player) = (one.items.len(), cx.weak_entity());
            let more = (one.has_more && one.current_page < 10).then(|| {
                canvas(
                    |_, _, _| (),
                    move |_, (), _, cx| {
                        let seen = -f32::from(handle.offset().x) + f32::from(handle.bounds().size.width);
                        // Rows that never moved keep the titles they came with.
                        if handle.offset().x < px(0.) && seen >= count.saturating_sub(4) as f32 * step {
                            let player = player.clone();
                            cx.defer(move |cx| {
                                let _ = player.update(cx, |v, cx| v.next_entity_page(n, cx));
                            });
                        }
                    },
                )
                .absolute()
                .size_0()
            });
            div()
                .children(more)
                .child(rail(place, Some(title(one, cx)), &one.items, None, a, cx))
        })
        .collect()
}

fn failed(message: String, view: &BrowsePage, a: &Desktop, cx: &Context<Player>) -> Div {
    let palette = shell::colors(a);
    let retry = tr(cx, "action_retry", "Retry");
    let query = view.query.clone();
    let button = |id: &'static str, label: &'static str| {
        words(14., 20.)
            .boxed()
            .id(id)
            .role(Role::Button)
            .aria_label(label)
            .reach(cx)
            .cursor_pointer()
            .min_h(px(40.))
            .px(px(24.))
            .flex()
            .items_center()
            .rounded_full()
            .font_weight(FontWeight::SEMIBOLD)
            .focus_visible(|s| s.border_2().border_color(rgb(palette.focus_ring.to_rgb_u32())))
            .child(label)
    };
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(16.))
        .child(words(15., 22.).text_color(rgb(MUTED)).child(message))
        .child(
            button("metadata-retry", retry)
                .bg(rgb(palette.secondary.to_rgb_u32()))
                .text_color(rgb(palette.on_secondary.to_rgb_u32()))
                .on_click(cx.listener(move |v, _, _, cx| v.start_people(query.clone(), false, cx))),
        )
        .child(
            button("metadata-configure", "TMDB settings")
                .text_color(rgb(MUTED))
                .on_click(cx.listener(|v, _, _, cx| v.open_metadata_preferences(cx))),
        )
}

fn waiting(a: &Desktop, width: f32, cx: &Context<Player>) -> Div {
    let since = a.home.skeleton_since.get();
    let started = since.unwrap_or_else(|| cx.background_executor().now());
    let bone = |w: f32, h: f32, radius: f32| {
        div()
            .w(px(w))
            .h(px(h))
            .child(hero_placeholder::skeleton(radius, started, true))
    };
    let rows = (0..3).map(|_| home::skeleton_row(a, width, 20., cx).pb(px(20.)));
    div()
        .size_full()
        .overflow_hidden()
        .pt(px(56.))
        .flex()
        .flex_col()
        .child(
            div()
                .px(px(20.))
                .mb(px(28.))
                .flex()
                .flex_col()
                .gap(px(12.))
                .child(bone(120., 14., 4.))
                .child(bone(200., 28., 6.))
                .child(bone(140., 14., 4.)),
        )
        .children(rows)
}

pub(super) fn render(
    view: &BrowsePage,
    state: &State,
    a: &Desktop,
    (width, height): (f32, f32),
    cx: &Context<Player>,
) -> Div {
    let page = div()
        .relative()
        .w_full()
        .h(px(height))
        .overflow_hidden()
        .text_color(rgb(INK));
    let back = details::overlay(home::padding(width), cx);
    let data = match &view.status {
        Status::Loading => return page.child(waiting(a, width, cx)).child(back),
        Status::Unavailable(reason) => {
            return page.child(failed(reason.clone(), view, a, cx)).child(back);
        }
        Status::Person(_) => return page.child(back),
        Status::Entity(data) => data,
    };
    let source = match &view.query {
        Query::Entity { source, .. } => source.as_str(),
        Query::Person { .. } => "",
    };
    let ground = shell::colors(a).background.to_rgb_u32();
    let cache = a.data.as_ref().and_then(|d| d.images.as_ref());
    let first = behind(data, source);
    let own = first.as_ref().and_then(|title| a.own_title(title));
    let poster = first
        .as_ref()
        .and_then(|title| a.own_or(own.as_ref(), title, 768, |title| title.poster.as_deref()));
    let faint = cache.zip(poster.map(str::to_owned)).map(|(cache, url)| {
        let picture = a.artwork.panel(cache.clone(), url, 768, 0.).size_full();
        div().absolute().inset_0().opacity(0.1).child(picture)
    });
    let page = page
        .children(faint)
        .child(shade::down(ground, &[(0., 0.7), (0.3, 0.95), (1., 1.)], 0.));
    let tone = || scrollbar::Tone::themed(a);
    let empty = || {
        words(15., 22.)
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .text_color(rgb(MUTED))
            .child(tr(cx, "catalog_empty_title", "No titles found"))
    };
    let mover = state.mover.area(&state.page, gpui::Axis::Vertical, |_, _| {});
    let list = |content: Div| {
        div()
            .relative()
            .size_full()
            .child(mover)
            .child(
                div()
                    .id("entity-page")
                    .size_full()
                    .overflow_y_scroll()
                    .restrict_scroll_to_axis()
                    .track_scroll(&state.page)
                    .child(content),
            )
            .child(scrollbar::vertical("entity-page-bar", &state.page, tone()))
    };
    if width < WIDE {
        let content = if data.rails.is_empty() {
            empty()
        } else {
            div()
                .pt(px(56.))
                .pb(px(32.))
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(header(&data.header, a, cx))
                .children(rows(data, state, 20., a, cx))
        };
        return page.child(list(content)).child(back);
    }
    let side = div()
        .relative()
        .flex_none()
        .w(px(392.))
        .h_full()
        .child(
            div()
                .id("entity-aside")
                .size_full()
                .overflow_y_scroll()
                .steer_by(&state.aside, gpui::Axis::Vertical)
                .child(aside(data, a, cx)),
        )
        .child(scrollbar::vertical("entity-aside-bar", &state.aside, tone()));
    let titles = if data.rails.is_empty() {
        empty()
    } else {
        list(
            div()
                .pb(px(40.))
                .flex()
                .flex_col()
                .gap(px(34.))
                .children(rows(data, state, 40., a, cx)),
        )
    };
    page.child(
        div()
            .relative()
            .size_full()
            .pt(px(34.))
            .flex()
            .child(side)
            .child(div().flex_none().w(px(1.)).h_full().bg(rgba(OUTLINE << 8 | 77)))
            .child(div().flex_1().min_w_0().h_full().child(titles)),
    )
    .child(back)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_company_without_a_logo_has_the_letters_of_its_first_words() {
        assert_eq!(initials("made up pictures"), "MU");
        assert_eq!(initials("Net"), "N");
        assert_eq!(initials(" "), "?");
    }
}
