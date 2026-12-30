//! The sections under a title, in the order and the tabs the profile chose (`ConfiguredMetaSections`).
use super::{TEXT as INK, is_series, numbered};
use crate::desktop::{home_scroll::ShelfKey, *};
use crate::locale::tr;
use crate::locale_format::{media_status, release_date, runtime};
use gpui::{Animation, AnimationExt, Div, FontWeight, ObjectFit, Role, div, px, rgb, rgba};
use nuvio_core::meta::{MetaCompany, MetaPerson, MoreLikeThisSource};
use nuvio_core::meta_screen::MetaScreenSectionKey as Key;
use nuvio_metadata::tmdb::metadata::TmdbEntityKind;

const TEXT: f32 = 1.08;
const MUTED: u32 = 0x969ca3;

/// `DetailSectionTitle`.
pub(in crate::desktop) fn heading(title: impl Into<gpui::SharedString>, inner: f32) -> Div {
    div()
        .lines(if inner >= 720. { 22. } else { 20. } * TEXT, 24. * TEXT)
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(INK))
        .child(title.into())
}

/// Sections that show together, one of them at a time when there is more than one.
#[derive(Debug, PartialEq)]
struct Unit {
    group: Option<i32>,
    keys: Vec<Key>,
}

/// `configuredMetaSectionItems`. `shown` tells which sections have something in them.
fn units(settings: &nuvio_core::meta_screen::MetaScreenSettings, shown: impl Fn(Key) -> bool) -> Vec<Unit> {
    let items: Vec<_> = settings
        .items
        .iter()
        .filter(|item| item.enabled && !item.key.is_desktop_hero_owned() && shown(item.key))
        .collect();
    let group_of = |item: &nuvio_core::meta_screen::MetaScreenSectionItem| {
        let group = item.tab_group_for_rendering(settings.episode_card_style);
        group.filter(|_| settings.tab_layout)
    };
    let mut units: Vec<Unit> = Vec::new();
    for item in &items {
        match group_of(item) {
            Some(group) => {
                if let Some(unit) = units.iter_mut().find(|unit| unit.group == Some(group)) {
                    unit.keys.push(item.key);
                } else {
                    units.push(Unit {
                        group: Some(group),
                        keys: vec![item.key],
                    });
                }
            }
            None => units.push(Unit {
                group: None,
                keys: vec![item.key],
            }),
        }
    }
    units
}

fn tab_title(key: Key, cx: &gpui::App) -> &'static str {
    match key {
        Key::Episodes => tr(cx, "settings_meta_episodes", "Episodes"),
        Key::Production => tr(cx, "meta_section_production_title", "Production"),
        Key::Cast => tr(cx, "settings_meta_cast", "Cast"),
        Key::Comments => tr(cx, "detail_comments_title", "Comments"),
        Key::Trailers => tr(cx, "detail_trailers_title", "Trailers"),
        Key::Collection => tr(cx, "meta_section_collection_title", "Collection"),
        Key::MoreLikeThis => tr(cx, "meta_section_more_like_this_title", "More Like This"),
        _ => tr(cx, "meta_section_details_title", "Details"),
    }
}

/// Where the sections are: the page's width and the room left at its sides.
#[derive(Clone, Copy)]
struct Place {
    width: f32,
    pad: f32,
}
impl Place {
    fn inner(self) -> f32 {
        (self.width - self.pad * 2.).max(1.)
    }
}

pub(super) fn all(m: &Arc<MetaDetails>, a: &Desktop, width: f32, pad: f32, cx: &Context<Player>) -> Div {
    let place = Place { width, pad };
    let fallback = Default::default();
    let settings = a.data.as_ref().map_or(&fallback, |d| &d.meta_screen);
    let filled = |key| match key {
        Key::Episodes => numbered(m) || m.kind != "series" && m.kind != "movie" && !m.videos.is_empty(),
        Key::Production => !companies(m).0.is_empty(),
        Key::Cast => !m.cast.is_empty(),
        Key::Comments => comments::shown(m, a),
        Key::Trailers => detail_trailer::any(m),
        Key::Details => !facts(m, cx).is_empty(),
        Key::Collection => !numbered(m) && m.collection_name.is_some() && !m.collection_items.is_empty(),
        Key::MoreLikeThis => !related(m, a).0.is_empty(),
        _ => false,
    };
    let mut page = div().w_full().flex().flex_col().gap(px(20.));
    for unit in units(settings, filled) {
        let part = match unit.keys.as_slice() {
            [key] => one(*key, m, a, place, true, cx),
            keys => {
                let group = unit.group.unwrap_or_default();
                let chosen = a.details_ui.tabs.get(&group).copied();
                let chosen = chosen.filter(|key| keys.contains(key)).unwrap_or(keys[0]);
                let body = one(chosen, m, a, place, false, cx).with_animation(
                    gpui::SharedString::from(format!("tab-{group}-{}", chosen.name())),
                    Animation::new(Duration::from_millis(200)),
                    |body, t| body.opacity(t),
                );
                div()
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .child(tabs(group, keys, chosen, a, place, cx))
                    .child(body)
            }
        };
        page = page.child(part);
    }
    page
}

/// `TabbedSectionGroup`: the names of the sections, with the one shown in full color.
fn tabs(group: i32, keys: &[Key], chosen: Key, a: &Desktop, place: Place, cx: &Context<Player>) -> Div {
    let mut names = heading("", place.inner()).flex().items_center().px(px(place.pad));
    for (n, key) in keys.iter().copied().enumerate() {
        if n > 0 {
            let line = div().px(px(10.)).text_color(rgba(INK << 8 | 115)).child("|");
            names = names.child(line);
        }
        let choose = move |v: &mut Player, cx: &mut Context<Player>| {
            v.app().details_ui.tabs.insert(group, key);
            cx.notify();
        };
        let tab = div()
            .id((gpui::SharedString::from(format!("title-tab-{group}")), n))
            .role(Role::Tab)
            .aria_label(tab_title(key, cx))
            .aria_selected(key == chosen)
            .cursor_pointer()
            .rounded(px(6.))
            .text_color(if key == chosen {
                rgb(INK)
            } else {
                rgba(INK << 8 | 140)
            })
            .child(tab_title(key, cx))
            .on_click(cx.listener(move |v, _, _, cx| choose(v, cx)));
        names = names.child(spatial::target(
            tab,
            format!("title-tab:{group}:{}", key.name()),
            a,
            cx,
            choose,
        ));
    }
    names
}

fn one(key: Key, m: &Arc<MetaDetails>, a: &Desktop, place: Place, header: bool, cx: &Context<Player>) -> Div {
    let titled = |title: String, body: Div| {
        div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .when(header, |part| {
                part.child(heading(title, place.inner()).px(px(place.pad)))
            })
            .child(body)
    };
    let posters = |n| Row {
        name: ("title-posters", n),
        rows: &a.details_ui.rows,
        page: &a.series_ui.page_scroll,
        pad: place.pad,
    };
    match key {
        Key::Episodes => series::render(a, m, place.width, place.pad, cx),
        Key::Production => {
            let title = if is_series(m) {
                tr(cx, "details_networks", "Networks")
            } else {
                tr(cx, "meta_section_production_title", "Production")
            };
            titled(title.into(), production(m, place, a, cx))
        }
        Key::Cast => titled(tr(cx, "settings_meta_cast", "Cast").into(), cast(m, a, place, cx)),
        Key::Comments => titled(
            tr(cx, "detail_comments_title", "Comments").into(),
            comments::section(a, place.pad, cx),
        ),
        Key::Trailers => {
            let title = tr(cx, "detail_trailers_title", "Trailers");
            let title = header.then(|| heading(title, place.inner()));
            detail_trailer::section(m, a, place.width, place.pad, title, cx)
        }
        Key::Details => {
            let title = if is_series(m) {
                tr(cx, "details_show_details", "Show Details")
            } else {
                tr(cx, "details_movie_details", "Movie Details")
            };
            titled(title.into(), rows(facts(m, cx)).px(px(place.pad)))
        }
        Key::Collection => {
            let title = m.collection_name.clone().filter(|_| header);
            let titles: Vec<_> = m
                .collection_items
                .iter()
                .cloned()
                .map(|mut item| {
                    let backdrop = a.details_ui.backdrops.get(&item.id).cloned();
                    item.banner = backdrop.or(item.banner);
                    item
                })
                .collect();
            rail(posters(0), title, &titles, None, a, cx)
        }
        Key::MoreLikeThis => {
            let title = tr(cx, "details_more_like_this", "More Like This").to_owned();
            let (titles, source) = related(m, a);
            let source = source.map(|source| match source {
                MoreLikeThisSource::Tmdb => {
                    tr(cx, "detail_more_like_this_powered_by_tmdb", "Powered by TMDB")
                }
                MoreLikeThisSource::Trakt => {
                    tr(cx, "detail_more_like_this_powered_by_trakt", "Powered by Trakt")
                }
                MoreLikeThisSource::Simkl => {
                    tr(cx, "detail_more_like_this_powered_by_simkl", "Powered by Simkl")
                }
            });
            let title = header.then_some(title);
            rail(posters(1), title, titles, source, a, cx)
        }
        _ => div(),
    }
}

fn related<'a>(m: &'a MetaDetails, a: &'a Desktop) -> (&'a [MetaPreview], Option<MoreLikeThisSource>) {
    match &a.details_ui.related {
        Some((titles, source)) => (titles, *source),
        None => (&m.more_like_this, m.more_like_this_source),
    }
}

/// `DetailAdditionalInfoSection`'s rows.
fn facts(m: &MetaDetails, cx: &gpui::App) -> Vec<(&'static str, String)> {
    let given = |value: Option<&String>| value.map(|v| v.trim().to_owned()).filter(|v| !v.is_empty());
    [
        (
            tr(cx, "details_status", "Status"),
            given(m.status.as_ref()).map(|raw| media_status(cx, &raw, is_series(m))),
        ),
        (
            tr(cx, "details_release_info", "Release Info"),
            given(m.release_info.as_ref()).map(|raw| release_date(cx, &raw)),
        ),
        (
            tr(cx, "details_runtime", "Runtime"),
            given(m.runtime.as_ref()).and_then(|raw| runtime(cx, &raw)),
        ),
        (
            tr(cx, "details_certification", "Certification"),
            given(m.age_rating.as_ref()),
        ),
        (
            tr(cx, "details_origin_country", "Origin Country"),
            given(m.country.as_ref()),
        ),
        (
            tr(cx, "details_original_language", "Original Language"),
            given(m.language.as_ref()).map(|raw| raw.to_uppercase()),
        ),
    ]
    .into_iter()
    .filter_map(|(label, value)| Some((label, value?)))
    .collect()
}

fn rows(facts: Vec<(&'static str, String)>) -> Div {
    let last = facts.len().saturating_sub(1);
    let mut table = div().w_full().max_w(px(720.)).flex().flex_col();
    for (n, (label, value)) in facts.into_iter().enumerate() {
        table = table.child(
            div()
                .flex()
                .items_center()
                .py(px(10.))
                .child(
                    div()
                        .flex_none()
                        .w(px(176.))
                        .lines(14. * TEXT, 20. * TEXT)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgba(INK << 8 | 204))
                        .child(label),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .pl(px(16.))
                        .lines(14. * TEXT, 20. * TEXT)
                        .font_weight(FontWeight::MEDIUM)
                        .line_clamp(2)
                        .text_ellipsis()
                        .child(value),
                )
                .when(n < last, |row| row.border_b_1().border_color(rgba(INK << 8 | 26))),
        );
    }
    table
}

/// A row that goes on to the edge of the window under the room at its side.
fn shelf(
    name: &'static str,
    contents: Div,
    a: &Desktop,
    place: Place,
    cx: &Context<Player>,
) -> gpui::Stateful<Div> {
    a.details_ui.rows.shelf(
        name,
        ShelfKey::Collection(name.into()),
        contents,
        &a.series_ui.page_scroll,
        place.pad,
        shell::colors(a).background_card.to_rgb_u32(),
        cx.listener(|v, _, _, cx| {
            v.app().hold = None;
            cx.notify();
        }),
    )
}

/// `castSectionSizing`: portrait, room, gap, name and role.
fn cast_size(inner: f32) -> [f32; 5] {
    match inner {
        w if w >= 1200. => [100., 112., 20., 16., 14.],
        w if w >= 840. => [90., 102., 18., 15., 13.],
        w if w >= 600. => [85., 98., 16., 14., 12.],
        _ => [80., 92., 16., 14., 12.],
    }
}

fn initials(name: &str) -> String {
    let parts: Vec<_> = name.split_whitespace().collect();
    match parts.as_slice() {
        [] => String::new(),
        [only] => only.chars().take(2).collect::<String>().to_uppercase(),
        [first, .., last] => {
            let letters = first.chars().take(1).chain(last.chars().take(1));
            letters.collect::<String>().to_uppercase()
        }
    }
}

fn cast(m: &MetaDetails, a: &Desktop, place: Place, cx: &Context<Player>) -> Div {
    let sizes = cast_size(place.inner());
    let mut people = div().flex().items_start().gap(px(sizes[2])).px(px(place.pad));
    for (n, person) in m.cast.iter().enumerate() {
        people = people.child(portrait(person, n, sizes, a, cx));
    }
    div().child(shelf("title-cast", people, a, place, cx))
}

fn portrait(
    person: &MetaPerson,
    n: usize,
    [avatar, room, _, name_size, role_size]: [f32; 5],
    a: &Desktop,
    cx: &Context<Player>,
) -> gpui::AnyElement {
    let cache = a.data.as_ref().and_then(|d| d.images.as_ref());
    let photo = person.photo.as_ref().filter(|url| !url.trim().is_empty());
    let missing = photo.is_none_or(|url| a.artwork.variant_outcome(url, 384) == Some(false));
    let radius = avatar / 2.;
    let mut face = div()
        .relative()
        .size(px(avatar))
        .rounded_full()
        .overflow_hidden()
        .flex()
        .items_center()
        .justify_center()
        .bg(rgb(shell::colors(a).background_card.to_rgb_u32()));
    if let Some((cache, url)) = cache.zip(photo).filter(|_| !missing) {
        face = face.child(
            a.artwork
                .panel(cache.clone(), url.clone(), 384, radius)
                .size_full(),
        );
    } else {
        face = face.child(
            div()
                .text_size(px(16. * TEXT))
                .line_height(px(20. * TEXT))
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(MUTED))
                .child(initials(&person.name)),
        );
    }
    let key = format!("person:{n}");
    let item = div()
        .id(("person-credit", n))
        .flex_none()
        .w(px(room))
        .flex()
        .flex_col()
        .items_center()
        .gap(px(8.))
        .child(
            face.child(
                a.spatial
                    .ring(key.clone(), radius, shell::colors(a).focus_ring.to_rgb_u32()),
            ),
        )
        .child(
            div()
                .w_full()
                .text_center()
                .truncate()
                .lines(name_size * TEXT, 20. * TEXT)
                .child(person.name.clone()),
        )
        .children(
            person
                .role
                .as_ref()
                .filter(|role| !role.trim().is_empty())
                .map(|role| {
                    div()
                        .w_full()
                        .text_center()
                        .truncate()
                        .lines(role_size * TEXT, 16. * TEXT)
                        .text_color(rgb(MUTED))
                        .child(role.clone())
                }),
        );
    let Some(id) = person.tmdb_id.filter(|id| *id > 0) else {
        return item.into_any_element();
    };
    let role = person.role.as_deref().unwrap_or_default().to_lowercase();
    let query = people::Query::Person {
        id,
        label: person.name.clone(),
        prefer_crew: matches!(role.as_str(), "director" | "writer" | "creator"),
    };
    let open = move |v: &mut Player, cx: &mut Context<Player>| v.open_people(query.clone(), cx);
    let clicked = open.clone();
    let item = item
        .role(Role::Button)
        .aria_label(person.name.clone())
        .cursor_pointer()
        .on_click(cx.listener(move |v, _, _, cx| clicked(v, cx)));
    spatial::bare_target(item, key, a, cx, open).into_any_element()
}

/// `DetailProductionSection`: networks of a series and companies of a film, or what there is.
fn companies(m: &MetaDetails) -> (Vec<&MetaCompany>, TmdbEntityKind) {
    let series = is_series(m);
    let networks = series && !m.networks.is_empty() || !series && m.production_companies.is_empty();
    let source = if networks {
        &m.networks
    } else {
        &m.production_companies
    };
    let with_logo = |company: &&MetaCompany| company.logo.as_ref().is_some_and(|url| !url.trim().is_empty());
    let mut chosen: Vec<_> = source.iter().collect();
    if !series && source.iter().any(|company| with_logo(&company)) {
        chosen.retain(with_logo);
    }
    chosen.truncate(6);
    // Only a series with networks of its own leads to a network.
    let kind = if series && !m.networks.is_empty() {
        TmdbEntityKind::Network
    } else {
        TmdbEntityKind::Company
    };
    (chosen, kind)
}

fn production(m: &MetaDetails, place: Place, a: &Desktop, cx: &Context<Player>) -> Div {
    let (height, logo_w, logo_h) = match place.inner() {
        w if w >= 1024. => (44., 72., 26.),
        w if w >= 720. => (40., 68., 24.),
        _ => (36., 64., 22.),
    };
    let (companies, kind) = companies(m);
    let cache = a.data.as_ref().and_then(|d| d.images.as_ref());
    let mut chips = div().flex().flex_wrap().gap(px(8.)).px(px(place.pad));
    for (n, company) in companies.into_iter().enumerate() {
        let logo = company.logo.as_ref().filter(|url| !url.trim().is_empty());
        let chip = div()
            .id(("title-company", n))
            .h(px(height + 16.))
            .px(px(12.))
            .py(px(8.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(12.))
            .bg(rgba(0xf5f5f5e6));
        let chip = match cache.zip(logo) {
            Some((cache, url)) => chip.child(
                a.artwork
                    .fitted(cache.clone(), url.clone(), 384, 0., ObjectFit::Contain)
                    .w(px(logo_w))
                    .h(px(logo_h)),
            ),
            None => chip.child(
                div()
                    .text_size(px(12. * TEXT))
                    .line_height(px(16. * TEXT))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(0x333333))
                    .whitespace_nowrap()
                    .child(company.name.clone()),
            ),
        };
        let Some(id) = company.tmdb_id.filter(|id| *id > 0) else {
            chips = chips.child(chip);
            continue;
        };
        let query = people::Query::entity(id, company.name.clone(), kind, &m.kind);
        let open = move |v: &mut Player, cx: &mut Context<Player>| v.open_people(query.clone(), cx);
        let clicked = open.clone();
        let chip = chip
            .role(Role::Button)
            .aria_label(company.name.clone())
            .cursor_pointer()
            .on_click(cx.listener(move |v, _, _, cx| clicked(v, cx)));
        chips = chips.child(spatial::target(chip, format!("title-company:{n}"), a, cx, open));
    }
    chips
}

/// A row of posters: its name, where it keeps its position and the page it is on.
pub(in crate::desktop) struct Row<'a> {
    pub(in crate::desktop) name: (&'static str, usize),
    pub(in crate::desktop) rows: &'a home_scroll::HomeScroll,
    pub(in crate::desktop) page: &'a gpui::ScrollHandle,
    pub(in crate::desktop) pad: f32,
}
impl Row<'_> {
    pub(in crate::desktop) fn key(&self) -> ShelfKey {
        ShelfKey::Collection(format!("{}-{}", self.name.0, self.name.1))
    }
}

/// `DetailPosterRailSection`.
pub(in crate::desktop) fn rail(
    row: Row<'_>,
    title: Option<String>,
    items: &[MetaPreview],
    source: Option<&'static str>,
    a: &Desktop,
    cx: &Context<Player>,
) -> Div {
    let mut cards = div().flex().items_start().gap(px(10.)).px(px(row.pad));
    for (n, item) in items.iter().enumerate() {
        let look = poster_shelf::own_look(item, a);
        let id = (
            gpui::SharedString::from(format!("{}-{}", row.name.0, row.name.1)),
            n,
        );
        cards = cards.child(poster_card::card(id, item, look, a, cx));
    }
    let shelf = row.rows.shelf(
        row.name,
        row.key(),
        cards,
        row.page,
        row.pad,
        shell::colors(a).background_card.to_rgb_u32(),
        cx.listener(|v, _, _, cx| {
            v.app().hold = None;
            cx.notify();
        }),
    );
    div()
        .flex()
        .flex_col()
        .gap(px(10.))
        .children(title.map(|title| {
            div()
                .h(px(40.))
                .px(px(row.pad))
                .flex()
                .items_center()
                .text_size(px(18. * TEXT))
                .line_height(px(24. * TEXT))
                .font_weight(FontWeight::SEMIBOLD)
                .truncate()
                .child(title)
        }))
        .child(shelf)
        .children(source.map(|source| {
            div()
                .px(px(row.pad))
                .text_right()
                .lines(11. * TEXT, 16. * TEXT)
                .down(-6.)
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(MUTED))
                .child(source)
        }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use nuvio_core::meta_screen::MetaScreenSettings;

    fn company(name: &str, logo: Option<&str>) -> MetaCompany {
        MetaCompany {
            name: name.into(),
            logo: logo.map(str::to_owned),
            ..Default::default()
        }
    }

    #[test]
    fn sections_follow_the_profile_and_share_tabs_only_when_asked() {
        let mut settings = MetaScreenSettings::default();
        let shown = |key| matches!(key, Key::Episodes | Key::Cast | Key::Details | Key::MoreLikeThis);
        let keys = |units: &[Unit]| {
            units
                .iter()
                .flat_map(|unit| unit.keys.clone())
                .collect::<Vec<_>>()
        };
        let plain = units(&settings, shown);
        assert_eq!(
            keys(&plain),
            [Key::Episodes, Key::Cast, Key::Details, Key::MoreLikeThis]
        );
        assert!(plain.iter().all(|unit| unit.keys.len() == 1));
        settings.items.retain(|item| item.key != Key::Cast);
        let last = settings.items.len() - 1;
        settings.items.swap(0, last);
        assert_ne!(keys(&units(&settings, shown))[0], Key::Episodes);
        for item in &mut settings.items {
            item.tab_group = Some(1);
        }
        assert!(units(&settings, shown).iter().all(|unit| unit.keys.len() == 1));
        settings.tab_layout = true;
        assert_eq!(units(&settings, shown).len(), 1);
    }

    #[test]
    fn a_film_shows_the_companies_with_a_logo_and_a_series_its_networks() {
        let mut m = MetaDetails {
            kind: "movie".into(),
            production_companies: vec![company("One", None), company("Two", Some("logo"))],
            networks: vec![company("Net", None)],
            ..Default::default()
        };
        let names = |m: &MetaDetails| companies(m).0.iter().map(|c| c.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&m), ["Two"]);
        assert_eq!(companies(&m).1, TmdbEntityKind::Company);
        m.kind = "series".into();
        assert_eq!(names(&m), ["Net"]);
        assert_eq!(companies(&m).1, TmdbEntityKind::Network);
        m.networks.clear();
        assert_eq!(names(&m), ["One", "Two"]);
    }

    #[test]
    fn a_face_without_a_photo_has_the_first_and_last_letters() {
        assert_eq!(initials("Person de Teste"), "PT");
        assert_eq!(initials("mononym"), "MO");
        assert_eq!(initials(" "), "");
    }
}
