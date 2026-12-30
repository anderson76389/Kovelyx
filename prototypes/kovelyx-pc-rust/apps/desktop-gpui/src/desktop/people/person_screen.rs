//! Native responsive Person presentation. Data and credit targets remain owned
//! by the existing metadata route and selected profile.
use super::super::home_scroll::{HomeScroll, ShelfKey};
use super::super::{Lines, Reach, scrollbar};
use super::credits::{Credit, CreditProjection};
use super::{BrowsePage, Data, Desktop, MetaPreview, PersonDetail, Player, Status};
use gpui::{
    Context, Div, FocusHandle, FontWeight, Role, ScrollHandle, Window, div, prelude::*, px, rgb, rgba,
};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
    sync::{Arc, Weak},
};

pub(super) struct State {
    db: Weak<nuvio_storage::Database>,
    profile: i32,
    pub(super) initial_photo: Option<String>,
    pub(super) projection: RefCell<CreditProjection>,
    expanded: Cell<bool>,
    bio_overflow: Cell<Option<(u32, bool)>>,
    sidebar: ScrollHandle,
    results: ScrollHandle,
    compact: ScrollHandle,
    shelves: HomeScroll,
    focus: RefCell<HashMap<(usize, usize), FocusHandle>>,
}
impl State {
    pub(super) fn new(data: &Data, initial_photo: Option<String>) -> Self {
        Self {
            db: Arc::downgrade(&data.db),
            profile: data.profile,
            initial_photo,
            projection: Default::default(),
            expanded: Default::default(),
            bio_overflow: Default::default(),
            sidebar: ScrollHandle::new(),
            results: ScrollHandle::new(),
            compact: ScrollHandle::new(),
            shelves: Default::default(),
            focus: Default::default(),
        }
    }
    #[cfg(test)]
    #[allow(dead_code)] // Read by the isolated renderer verification adapter.
    pub(super) fn first_focus(&self) -> Option<FocusHandle> {
        self.focus.borrow().get(&(0, 0)).cloned()
    }
    #[cfg(test)]
    #[allow(dead_code)]
    pub(super) fn scroll_offsets(&self) -> (gpui::Point<gpui::Pixels>, gpui::Point<gpui::Pixels>) {
        (self.sidebar.offset(), self.results.offset())
    }
    pub(super) fn toggle(&self) {
        self.expanded.set(!self.expanded.get());
    }
    pub(super) fn owns(&self, data: &Data) -> bool {
        self.profile == data.profile && self.db.ptr_eq(&Arc::downgrade(&data.db))
    }
}
pub(super) fn project(p: &PersonDetail) -> CreditProjection {
    CreditProjection::project(
        p.movie_credits.iter().chain(&p.tv_credits).map(|p| Credit {
            id: &p.id,
            date: p.raw_release_date.as_deref(),
            popularity: p.popularity,
        }),
        &nuvio_core::release_date::today_iso_date(),
    )
}
pub(super) fn credit(p: &PersonDetail, index: usize) -> Option<&MetaPreview> {
    if index < p.movie_credits.len() {
        p.movie_credits.get(index)
    } else {
        p.tv_credits.get(index - p.movie_credits.len())
    }
}
fn column() -> Div {
    div().flex().flex_col().min_w_0()
}
fn line() -> Div {
    div().flex().items_center().min_w_0()
}
fn label(s: impl Into<gpui::SharedString>) -> Div {
    div()
        .text_size(px(11.))
        .font_weight(FontWeight::BOLD)
        .text_color(rgba(0xffffff99))
        .child(s.into())
}
fn fact(name: &str, value: &str) -> Div {
    column()
        .gap(px(3.))
        .child(label(name.to_uppercase()))
        .child(div().text_size(px(15.)).line_clamp(3).child(value.to_owned()))
}
fn date_parts(value: &str) -> Option<(i32, u32, u32)> {
    let (year, rest) = value.split_once('-')?;
    let (month, day) = rest.split_once('-')?;
    if year.len() != 4
        || month.len() != 2
        || day.len() != 2
        || !value.bytes().all(|b| b.is_ascii_digit() || b == b'-')
    {
        return None;
    }
    let y: i32 = year.parse().ok()?;
    let m: u32 = month.parse().ok()?;
    let d: u32 = day.parse().ok()?;
    let max = match m {
        2 if y % 4 == 0 && (y % 100 != 0 || y % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        _ => return None,
    };
    (y > 0 && d > 0 && d <= max).then_some((y, m, d))
}
fn age(birthday: &str, end: &str) -> Option<i32> {
    let (y, m, d) = date_parts(birthday)?;
    let (ey, em, ed) = date_parts(end)?;
    let years = ey - y - i32::from((em, ed) < (m, d));
    (years >= 0).then_some(years)
}
fn date_label(value: &str, cx: &Context<Player>) -> String {
    let Some((y, m, d)) = date_parts(value) else {
        return value.to_owned();
    };
    let (key, fallback) = [
        ("date_month_short_jan", "Jan"),
        ("date_month_short_feb", "Feb"),
        ("date_month_short_mar", "Mar"),
        ("date_month_short_apr", "Apr"),
        ("date_month_short_may", "May"),
        ("date_month_short_jun", "Jun"),
        ("date_month_short_jul", "Jul"),
        ("date_month_short_aug", "Aug"),
        ("date_month_short_sep", "Sep"),
        ("date_month_short_oct", "Oct"),
        ("date_month_short_nov", "Nov"),
        ("date_month_short_dec", "Dec"),
    ][m as usize - 1];
    format!("{} {d}, {y}", crate::locale::tr(cx, key, fallback))
}
fn nonempty(v: Option<&str>) -> Option<&str> {
    v.filter(|v| !v.trim().is_empty())
}
fn image(
    a: &Desktop,
    url: Option<&str>,
    width: f32,
    height: f32,
    radius: f32,
    placeholder: Option<String>,
) -> Div {
    div()
        .relative()
        .flex_none()
        .w(px(width))
        .h(px(height))
        .rounded(px(radius))
        .overflow_hidden()
        .bg(rgb(super::super::shell::colors(a).background_card.to_rgb_u32()))
        .flex()
        .items_center()
        .justify_center()
        .when_some(placeholder, |e, s| {
            e.child(
                div()
                    .text_size(px(width * 0.28))
                    .font_weight(FontWeight::BOLD)
                    .child(s),
            )
        })
        .when_some(
            a.data.as_ref().and_then(|d| d.images.as_ref()).zip(nonempty(url)),
            |e, (cache, url)| {
                e.child(
                    div().absolute().inset_0().child(
                        a.card_art()
                            .panel(cache.clone(), url.into(), 384, radius)
                            .size_full(),
                    ),
                )
            },
        )
}
#[cfg(test)]
thread_local! { static ANCHORS: RefCell<HashMap<&'static str,gpui::Bounds<gpui::Pixels>>> = Default::default(); }
#[cfg(test)]
#[allow(dead_code)] // Read by the isolated renderer verification adapter.
pub(super) fn anchor(name: &'static str) -> Option<gpui::Bounds<gpui::Pixels>> {
    ANCHORS.with(|a| a.borrow().get(name).copied())
}
fn trace(e: Div, name: &'static str) -> Div {
    #[cfg(test)]
    {
        e.relative().child(
            gpui::canvas(
                move |b, _, _| {
                    ANCHORS.with(|a| {
                        a.borrow_mut().insert(name, b);
                    })
                },
                |_, _, _, _| (),
            )
            .absolute()
            .inset_0(),
        )
    }
    #[cfg(not(test))]
    {
        let _ = name;
        e
    }
}
fn collapse(state: &State) -> f32 {
    (-f32::from(state.compact.offset().y) / 220.).clamp(0., 1.)
}
fn avatar(a: &Desktop, name: &str, photo: Option<&str>, state: &State, wide: bool, loading: bool) -> Div {
    let edge = if wide {
        162.
    } else {
        140. - if loading { 0. } else { 68. * collapse(state) }
    };
    let inner = if wide { 148. } else { edge };
    let initials: String = if wide {
        name.split_whitespace()
            .take(2)
            .filter_map(|s| s.chars().next())
            .flat_map(char::to_uppercase)
            .collect()
    } else {
        name.chars().next().unwrap_or('?').to_uppercase().collect()
    };
    trace(
        div()
            .flex()
            .items_center()
            .justify_center()
            .flex_none()
            .size(px(edge))
            .rounded_full()
            .when(wide, |e| {
                e.bg(
                    gpui::Hsla::from(rgb(super::super::shell::colors(a).secondary.to_rgb_u32()))
                        .opacity(0.14),
                )
            })
            .child(
                image(
                    a,
                    nonempty(photo).or(state.initial_photo.as_deref()),
                    inner,
                    inner,
                    inner / 2.,
                    Some(initials),
                )
                .when(wide, |e| e.border_1().border_color(rgba(0xffffff30))),
            ),
        "avatar",
    )
}
fn action(
    id: impl Into<gpui::ElementId>,
    title: &str,
    cx: &Context<Player>,
    f: impl Fn(&mut Player, &mut Context<Player>) + Clone + 'static,
) -> gpui::Stateful<Div> {
    let key = f.clone();
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(title.to_owned())
        .reach(cx)
        .cursor_pointer()
        .hover(|e| e.bg(rgba(0xffffff18)))
        .focus_visible(|e| e.bg(rgba(0xffffff28)))
        .on_click(cx.listener(move |v, _, _, cx| f(v, cx)))
        .on_key_down(cx.listener(move |v, event: &gpui::KeyDownEvent, _, cx| {
            if !event.is_held && matches!(event.keystroke.key.as_str(), "enter" | "space") {
                key(v, cx);
                cx.stop_propagation();
            }
        }))
}
fn biography(
    p: &PersonDetail,
    state: &Rc<State>,
    wide: bool,
    width: f32,
    window: &mut Window,
    cx: &Context<Player>,
) -> Div {
    let Some(text) = nonempty(p.biography.as_deref()) else {
        return div();
    };
    let max = if wide { 12 } else { 8 };
    let font = 15.;
    let expanded = state.expanded.get();
    // Shape with the actual application font and current width, rather than a
    // character-count estimate. Limit shaping work to the visible line budget.
    let runs = [gpui::TextRun {
        len: text.len(),
        font: gpui::font(crate::assets::ui_font_family()),
        color: rgb(0xffffff).into(),
        background_color: None,
        underline: None,
        strikethrough: None,
    }];
    let key = width.to_bits() ^ ((max as u32) << 16);
    let overflow = if let Some((_, value)) = state.bio_overflow.get().filter(|(old, _)| *old == key) {
        value
    } else {
        let overflow = window
            .text_system()
            .shape_text(
                text.to_owned().into(),
                px(font),
                &runs,
                Some(px(width.max(1.))),
                Some(max + 1),
            )
            .is_ok_and(|lines| lines.iter().map(|l| l.wrap_boundaries().len() + 1).sum::<usize>() > max);
        state.bio_overflow.set(Some((key, overflow)));
        overflow
    };
    let st = state.clone();
    column()
        .gap(px(9.))
        .w_full()
        .when(wide, |e| {
            e.child(div().h(px(1.)).bg(rgba(0xffffff20))).child(label(
                crate::locale::tr(cx, "person_detail_biography", "Biography").to_uppercase(),
            ))
        })
        .child(
            div()
                .lines(font, if wide { 22. } else { 20. })
                .when(!expanded, |e| e.line_clamp(max))
                .child(text.to_owned()),
        )
        .when(overflow || expanded, |e| {
            let title = if expanded {
                crate::locale::tr(cx, "details_show_less", "Show Less")
            } else {
                crate::locale::tr(cx, "details_show_more", "Show More").trim_end_matches(['\u{25be}', ' '])
            };
            e.child(trace(
                div().child(
                    action("person-bio-toggle", title, cx, move |v, cx| {
                        v.toggle_person_bio(&st, cx)
                    })
                    .py(px(8.))
                    .text_size(px(13.))
                    .font_weight(FontWeight::BOLD)
                    .child(title),
                ),
                "bio-toggle",
            ))
        })
}
fn identity(
    p: &PersonDetail,
    state: &Rc<State>,
    a: &Desktop,
    wide: bool,
    width: f32,
    window: &mut Window,
    cx: &Context<Player>,
) -> Div {
    let born = nonempty(p.birthday.as_deref());
    let died = nonempty(p.deathday.as_deref());
    let today = nuvio_core::release_date::today_iso_date();
    let years = born.and_then(|b| age(b, died.unwrap_or(&today)));
    let mut facts = column()
        .gap(px(if wide { 15. } else { 2. }))
        .when(!wide, |e| e.items_center().text_center());
    if let Some(b) = born {
        let display = date_label(b, cx);
        let mut value = if wide {
            display.clone()
        } else {
            let age_str = years.map_or_else(String::new, |y| {
                let age = crate::locale::tr(cx, "person_age", "(age %1$d)");
                format!(" {}", age.trim_start().replace("%1$d", &y.to_string()))
            });
            let mut value = crate::locale::tr(cx, "person_born", "Born %1$s%2$s")
                .replace("%1$s", &display)
                .replace("%2$s", if died.is_none() { &age_str } else { "" });
            if let Some(d) = died {
                value.push_str(" — ");
                value.push_str(
                    &crate::locale::tr(cx, "person_died", "Died %1$s").replace("%1$s", &date_label(d, cx)),
                );
                value.push_str(&age_str);
            }
            value
        };
        if wide {
            if let Some(d) = died {
                value.push_str(&format!(" · died {}", date_label(d, cx)));
            }
            if let Some(y) = years {
                value.push_str(&format!(" · {y} years"));
            }
        }
        facts = facts.child(if wide {
            fact(crate::locale::tr(cx, "person_detail_born", "Born"), &value)
        } else {
            div().lines(14., 20.).line_clamp(2).child(value)
        });
    }
    if let Some(place) = nonempty(p.place_of_birth.as_deref()) {
        facts = facts.child(if wide {
            fact(
                crate::locale::tr(cx, "person_detail_place_of_birth", "Place of birth"),
                place,
            )
        } else {
            div().lines(14., 20.).line_clamp(2).child(place.to_owned())
        });
    }
    if !wide && let Some(known) = nonempty(p.known_for.as_deref()) {
        facts = facts.child(
            div()
                .lines(14., 20.)
                .line_clamp(2)
                .child(crate::locale::tr(cx, "person_known_for", "Known for: %1$s").replace("%1$s", known)),
        );
    }
    let projection = state.projection.borrow();
    if wide && projection.unique != 0 {
        let mut value = format!(
            "{} {}",
            projection.unique,
            if projection.unique == 1 { "title" } else { "titles" }
        );
        if let Some(y) = projection.since_year {
            value.push_str(&format!(" · since {y}"));
        }
        facts = facts.child(fact(
            crate::locale::tr(cx, "person_detail_credits", "Credits"),
            &value,
        ));
    }
    column()
        .gap(px(if wide { 22. } else { 12. }))
        .w_full()
        .child(
            column()
                .gap(px(if wide { 22. } else { 0. }))
                .when(!wide, |e| e.items_center().text_center())
                .child(avatar(a, &p.name, p.profile_photo.as_deref(), state, wide, false))
                .child(
                    div()
                        .lines(if wide { 28. } else { 24. }, if wide { 34. } else { 30. })
                        .font_weight(if wide {
                            FontWeight::EXTRA_BOLD
                        } else {
                            FontWeight::BOLD
                        })
                        .line_clamp(if wide { 3 } else { 2 })
                        .when(!wide, |e| e.mt(px(16.)))
                        .child(p.name.clone()),
                )
                .child(facts.when(!wide, |e| e.mt(px(8.)))),
        )
        .child(biography(p, state, wide, width, window, cx))
        .when(!wide, |e| e.opacity(1. - 0.35 * collapse(state)))
}
fn dimensions(a: &Desktop, scaled: bool) -> (f32, f32, f32, bool, bool) {
    let style = a.data.as_ref().map(|d| &d.poster);
    let landscape = style.is_some_and(|s| s.catalog_landscape_mode_enabled);
    let base = style.map_or(126., |s| s.width_dp as f32).clamp(80., 200.);
    let base = if scaled { (base * 1.4).round() } else { base };
    let w = if landscape { base * 180. / 110. } else { base };
    (
        w,
        if landscape {
            w / 1.77
        } else if scaled {
            (w / 0.675).round()
        } else {
            style.map_or(189., |s| s.height_dp as f32)
        },
        style.map_or(12., |s| s.corner_radius_dp as f32).clamp(0., 32.),
        landscape,
        style.is_some_and(|s| s.hide_labels_enabled),
    )
}
fn visible_range(
    count: usize,
    offset: f32,
    viewport: f32,
    stride: f32,
    inset: f32,
) -> std::ops::Range<usize> {
    let start = (((offset - inset).max(0.) / stride).floor() as usize)
        .saturating_sub(2)
        .min(count);
    let end = ((((offset + viewport).max(0.) / stride).ceil() as usize) + 2).min(count);
    start..end.max(start)
}
fn rails(
    p: &PersonDetail,
    state: &Rc<State>,
    a: &Desktop,
    parent: &ScrollHandle,
    width: f32,
    wide: bool,
    cx: &Context<Player>,
) -> Div {
    let projection = state.projection.borrow();
    let (w, h, radius, landscape, hide) = dimensions(a, true);
    let stride = w + 10.;
    let mut result = column().gap(px(if wide { 34. } else { 24. })).w_full();
    for (bucket, key, title, rows) in [
        (0, "person_popular", "Popular", &projection.popular),
        (1, "person_latest", "Latest", &projection.latest),
        (2, "person_upcoming", "Upcoming", &projection.upcoming),
    ] {
        if rows.is_empty() {
            continue;
        }
        let shelf_key = ShelfKey::Collection(format!("person-{bucket}"));
        let handle = state.shelves.handle(shelf_key.clone());
        let viewport = f32::from(handle.bounds().size.width);
        let inset = if wide { 0. } else { 20. };
        let range = visible_range(
            rows.len(),
            (-f32::from(handle.offset().x)).max(0.),
            if viewport > 1. { viewport } else { width },
            stride,
            inset,
        );
        state
            .focus
            .borrow_mut()
            .retain(|(b, i), _| *b != bucket || range.contains(i));
        let mut cards = line()
            .items_start()
            .flex_none()
            .child(div().w(px(inset + range.start as f32 * stride)).flex_none());
        for pos in range.clone() {
            let index = rows[pos];
            let Some(m) = credit(p, index) else {
                continue;
            };
            let focus = state
                .focus
                .borrow_mut()
                .entry((bucket, pos))
                .or_insert_with(|| cx.focus_handle())
                .clone();
            let st = state.clone();
            let keyboard = state.clone();
            let scroll = handle.clone();
            let count = rows.len();
            let title = m.name.clone();
            let own = a.own_title(m);
            let poster = a.own_or(own.as_ref(), m, 384, |m| {
                let wide = m.landscape_poster.as_deref().or(m.banner.as_deref());
                wide.filter(|_| landscape).or(m.poster.as_deref())
            });
            cards = cards.child(
                column().flex_none().w(px(stride)).child(
                    action(
                        ("person-credit", bucket * 1_000_000 + pos),
                        &title,
                        cx,
                        move |v, cx| v.open_person_credit(&st, index, cx),
                    )
                    .track_focus(&focus)
                    .on_key_down(move |event: &gpui::KeyDownEvent, window, cx| {
                        let next = match event.keystroke.key.as_str() {
                            "left" => pos.checked_sub(1),
                            "right" => (pos + 1 < count).then_some(pos + 1),
                            _ => return,
                        };
                        if let Some(next) = next {
                            let viewport = f32::from(scroll.bounds().size.width);
                            if viewport > 0. {
                                let left = inset + next as f32 * stride;
                                let current = -f32::from(scroll.offset().x);
                                let desired = if left < current {
                                    left - inset
                                } else if left + w > current + viewport {
                                    left + w + inset - viewport
                                } else {
                                    current
                                };
                                let mut offset = scroll.offset();
                                offset.x = px(-desired.max(0.)).clamp(-scroll.max_offset().x, px(0.));
                                scroll.set_offset(offset);
                            }
                            let focus = keyboard
                                .focus
                                .borrow_mut()
                                .entry((bucket, next))
                                .or_insert_with(|| cx.focus_handle())
                                .clone();
                            focus.focus(window, cx);
                            window.refresh();
                        }
                        cx.stop_propagation();
                    })
                    .w(px(w))
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        image(a, poster, w, h, radius, None)
                            .bg(rgb(super::super::shell::colors(a)
                                .background_elevated
                                .to_rgb_u32()))
                            .when(nonempty(poster).is_none(), |e| {
                                e.child(
                                    div()
                                        .px(px(14.))
                                        .text_center()
                                        .text_color(rgba(0xffffffaa))
                                        .text_size(px(16.))
                                        .font_weight(FontWeight::MEDIUM)
                                        .line_height(px(22.))
                                        .line_clamp(3)
                                        .child(title.clone()),
                                )
                            }),
                    )
                    .when(!hide, |e| {
                        e.child(div().lines(15.15, 20.).truncate().child(title.clone()))
                            .child(
                                if let Some(detail) = (!landscape)
                                    .then(|| nonempty(m.release_info.as_deref()))
                                    .flatten()
                                {
                                    div()
                                        .lines(12., 16.)
                                        .text_color(rgba(0xffffff99))
                                        .truncate()
                                        .child(detail.to_owned())
                                } else {
                                    div().h(px(0.))
                                },
                            )
                    }),
                ),
            );
        }
        cards = cards.child(
            div()
                .w(px(
                    (inset + (rows.len() - range.end) as f32 * stride - 10.).max(0.)
                ))
                .flex_none(),
        );
        result = result.child(
            column()
                .w_full()
                .gap(px(10.))
                .child(trace(
                    div()
                        .px(px(if wide { 0. } else { 20. }))
                        .h(px(40.))
                        .flex()
                        .items_center()
                        .text_size(px(22.))
                        .line_height(px(28.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(crate::locale::tr(cx, key, title)),
                    match bucket {
                        0 => "popular",
                        1 => "latest",
                        _ => "upcoming",
                    },
                ))
                .child(state.shelves.shelf(
                    ("person-rail", bucket),
                    shelf_key,
                    cards,
                    parent,
                    0.,
                    super::super::shell::colors(a).background_card.to_rgb_u32(),
                    |_, w, _| w.refresh(),
                )),
        );
    }
    result
}
fn block(w: f32, h: f32) -> Div {
    div()
        .w(px(w))
        .h(px(h))
        .rounded(px(7.))
        .bg(rgba(0xffffff14))
        .flex_none()
}
fn loading(a: &Desktop, name: &str, state: &State, wide: bool, width: f32) -> Div {
    let mut facts = column()
        .gap(px(if wide { 15. } else { 6. }))
        .when(!wide, |e| e.items_center());
    if wide {
        for fraction in [0.58, 0.88, 0.58] {
            facts = facts.child(
                column()
                    .gap(px(3.))
                    .child(block(width * 0.34, 10.))
                    .child(block(width * fraction, 14.)),
            );
        }
    } else {
        for fraction in [0.58, 0.42, 0.34] {
            facts = facts.child(block(width * fraction, 14.));
        }
    }
    let mut bio = column().gap(px(8.));
    if wide {
        bio = bio.child(block(width * 0.32, 10.));
    }
    let widths: &[f32] = if wide {
        &[0.96, 1., 0.92, 0.98, 0.84, 0.90]
    } else {
        &[1., 0.96, 0.92, 0.98, 0.88, 0.94, 0.82, 0.74]
    };
    for fraction in widths {
        bio = bio.child(block(width * fraction, 16.));
    }
    column()
        .gap(px(if wide { 22. } else { 12. }))
        .when(!wide, |e| e.items_center())
        .child(avatar(a, name, None, state, wide, true))
        .child(
            div()
                .lines(if wide { 28. } else { 24. }, if wide { 34. } else { 30. })
                .font_weight(if wide {
                    FontWeight::EXTRA_BOLD
                } else {
                    FontWeight::BOLD
                })
                .line_clamp(if wide { 3 } else { 1 })
                .child(name.to_owned()),
        )
        .child(facts)
        .when(wide, |e| e.child(div().h(px(1.)).bg(rgba(0xffffff20))))
        .child(bio)
}
fn loading_rails(a: &Desktop, wide: bool, width: f32) -> Div {
    let (w, h, radius, landscape, hide) = dimensions(a, false);
    let count = (width / (w + 10.)).ceil().clamp(1., 24.) as usize + 1;
    let mut out = column().gap(px(34.)).w_full();
    for _ in 0..if wide { 3 } else { 1 } {
        let mut cards = line().gap(px(10.)).overflow_hidden().px(px(20.));
        for _ in 0..count {
            cards = cards.child(
                column()
                    .flex_none()
                    .w(px(w))
                    .gap(px(6.))
                    .child(block(w, h).rounded(px(radius)))
                    .when(!landscape && !hide, |e| e.child(block(w * 0.75, 12.))),
            );
        }
        out = out.child(
            column()
                .gap(px(12.))
                .child(div().px(px(if wide { 0. } else { 20. })).child(block(120., 18.)))
                .child(cards),
        );
    }
    out
}
pub(super) fn render(
    view: &BrowsePage,
    state: &Rc<State>,
    a: &Desktop,
    width: f32,
    window: &mut Window,
    cx: &Context<Player>,
) -> Div {
    let wide = width >= 900.;
    let accent = gpui::Hsla::from(rgb(super::super::shell::colors(a).secondary.to_rgb_u32()));
    let mut base = div().relative().size_full().overflow_hidden();
    // GPUI 0.3 supports two stops per gradient; segment the exact reference
    // gradient into the three normalized intervals without layering opacity.
    for (top, height, from, to) in [
        (0., 0.15, 0.18, 0.10),
        (0.15, 0.15, 0.10, 0.04),
        (0.30, 0.20, 0.04, 0.),
    ] {
        base = base.child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .top(gpui::relative(top))
                .h(gpui::relative(height))
                .bg(gpui::linear_gradient(
                    180.,
                    gpui::linear_color_stop(accent.opacity(from), 0.),
                    gpui::linear_color_stop(accent.opacity(to), 1.),
                )),
        );
    }
    // Transparent back overlay; the page owns its scroll surfaces, not the
    // generic desktop shell. Sidebar and rail content scroll independently.
    base = base.child(match &view.status {
        Status::Unavailable(reason) => {
            let st = state.clone();
            let settings = state.clone();
            let needs_settings = matches!(
                reason.as_str(),
                "Turn on TMDB Enrichment in Settings to use this feature."
                    | "Add a TMDB API key in Settings to use this feature."
                    | "Replace the invalid TMDB API key in Settings."
            );
            column()
                .size_full()
                .items_center()
                .justify_center()
                .gap(px(18.))
                .child(
                    div()
                        .text_size(px(24.))
                        .font_weight(FontWeight::BOLD)
                        .child(crate::locale::tr(
                            cx,
                            "person_something_wrong",
                            "Something went wrong",
                        )),
                )
                .child(
                    div().max_w(px(560.)).text_center().child(
                        crate::locale::tr(cx, "person_load_failed", "Could not load details for %1$s")
                            .replace("%1$s", view.query.label()),
                    ),
                )
                .when(needs_settings, |e| {
                    e.child(
                        div()
                            .max_w(px(560.))
                            .text_center()
                            .text_size(px(14.))
                            .child(reason.clone()),
                    )
                })
                .child(
                    action(
                        "person-retry",
                        crate::locale::tr(cx, "action_retry", "Retry"),
                        cx,
                        move |v, cx| v.retry_person(&st, cx),
                    )
                    .px(px(20.))
                    .py(px(10.))
                    .rounded(px(8.))
                    .bg(accent)
                    .text_color(rgb(super::super::shell::colors(a).on_secondary.to_rgb_u32()))
                    .child(crate::locale::tr(cx, "action_retry", "Retry")),
                )
                .when(needs_settings, |e| {
                    e.child(
                        action("person-settings", "TMDB settings", cx, move |v, cx| {
                            v.person_settings(&settings, cx)
                        })
                        .px(px(20.))
                        .py(px(10.))
                        .child("TMDB settings"),
                    )
                })
        }
        status => {
            let ready = match status {
                Status::Person(p) => Some(p.as_ref()),
                _ => None,
            };
            if wide {
                let ident = ready.map_or_else(
                    || loading(a, view.query.label(), state, true, 316.),
                    |p| identity(p, state, a, true, 316., window, cx),
                );
                let results = ready.map_or_else(
                    || loading_rails(a, wide, width),
                    |p| rails(p, state, a, &state.results, width - 433., true, cx),
                );
                let sidebar = bar("person-sidebar-scrollbar", &state.sidebar, a);
                let results_bar = bar("person-results-scrollbar", &state.results, a);
                div()
                    .flex()
                    .size_full()
                    .pt(px(34.))
                    .child(
                        div()
                            .relative()
                            .flex_none()
                            .w(px(392.))
                            .h_full()
                            .child(
                                div()
                                    .id("person-sidebar")
                                    .size_full()
                                    .overflow_y_scroll()
                                    .restrict_scroll_to_axis()
                                    .track_scroll(&state.sidebar)
                                    .child(
                                        column()
                                            .pl(px(40.))
                                            .pr(px(36.))
                                            .pt(px(if ready.is_some() { 72. } else { 40. }))
                                            .pb(px(42.))
                                            .child(ident),
                                    ),
                            )
                            .child(sidebar),
                    )
                    .child(div().flex_none().w(px(1.)).h_full().bg(rgba(0xffffff20)))
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .child(
                                div()
                                    .id("person-results")
                                    .size_full()
                                    .overflow_y_scroll()
                                    .restrict_scroll_to_axis()
                                    .track_scroll(&state.results)
                                    .on_scroll({
                                        let st = state.clone();
                                        move |e, w, _| {
                                            st.shelves.observe_page_scroll(e);
                                            w.refresh();
                                        }
                                    })
                                    .child(column().pl(px(40.)).pb(px(40.)).child(results)),
                            )
                            .child(results_bar),
                    )
            } else {
                let ident = ready.map_or_else(
                    || loading(a, view.query.label(), state, false, (width - 40.).max(1.)),
                    |p| identity(p, state, a, false, (width - 40.).max(1.), window, cx),
                );
                let results = ready.map_or_else(
                    || loading_rails(a, wide, width),
                    |p| rails(p, state, a, &state.compact, width, false, cx),
                );
                let compact = bar("person-compact-scrollbar", &state.compact, a);
                div()
                    .relative()
                    .size_full()
                    .child(
                        div()
                            .id("person-compact")
                            .size_full()
                            .overflow_y_scroll()
                            .restrict_scroll_to_axis()
                            .track_scroll(&state.compact)
                            .on_scroll({
                                let st = state.clone();
                                move |e, w, _| {
                                    st.shelves.observe_page_scroll(e);
                                    w.refresh();
                                }
                            })
                            .child(
                                column()
                                    .pt(px(48.))
                                    .pb(px(40.))
                                    .gap(px(24.))
                                    .child(ident.px(px(20.)))
                                    .child(results),
                            ),
                    )
                    .child(compact)
            }
        }
    });
    let st = state.clone();
    let inset = if width >= 1440. {
        32.
    } else if width >= 1024. {
        28.
    } else if width >= 768. {
        24.
    } else {
        16.
    };
    base.child(
        action(
            "person-back",
            crate::locale::tr(cx, "action_back", "Back"),
            cx,
            move |v, cx| v.back_person(&st, cx),
        )
        .absolute()
        .left(px(inset))
        .top(px(32.))
        .size(px(48.))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .child(
            gpui::svg()
                .path("nav-back")
                .size(px(24.))
                .text_color(rgb(0xf5f5f5)),
        ),
    )
}

fn bar(id: &'static str, scroll: &ScrollHandle, a: &Desktop) -> scrollbar::Scrollbar {
    scrollbar::vertical(id, scroll, scrollbar::Tone::themed(a))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn age_and_leap_dates() {
        assert_eq!(age("2000-02-29", "2026-02-28"), Some(25));
        assert_eq!(age("2000-02-29", "2026-03-01"), Some(26));
        assert_eq!(age("1900-02-29", "2026-03-01"), None);
        assert_eq!(age("2030-01-01", "2026-01-01"), None);
    }
    #[test]
    fn bounded_virtual_rows() {
        assert_eq!(visible_range(10_000, 0., 640., 130., 20.), 0..7);
        assert_eq!(visible_range(10_000, 130_000., 640., 130., 20.), 997..1007);
        assert_eq!(visible_range(2, 0., 640., 130., 20.), 0..2);
    }
}
