//! A row of titles (`HomeCatalogRowSection`): its name, the way to all of them and the posters,
//! of which only the ones near the window are drawn.
use super::{
    home_scroll::{HomeScroll, ShelfKey},
    poster_card::{self, Look},
    *,
};
use gpui::{Div, FontWeight, Role, ScrollHandle, Stateful, div, prelude::*, px, rgb, svg};

/// `NuvioShelfSection(itemSpacing = 10.dp)`.
pub(super) const GAP: f32 = 10.;

/// `desktopCatalogShelfPosterBaseWidthDp`, and `landscapePosterWidth` for wide artwork.
pub(super) fn look(a: &Desktop) -> Look {
    let style = a.data.as_ref().map(|d| &d.poster);
    let width = (style.map_or(126, |s| s.width_dp).clamp(64, 320) as f32 * 1.4).round();
    if style.is_some_and(|s| s.catalog_landscape_mode_enabled) {
        Look::shelf((width * 180. / 110.).round(), true)
    } else {
        Look::shelf(width, false)
    }
}

/// What the height of a row depends on.
pub(super) fn measures(a: &Desktop) -> near::Look {
    a.data.as_ref().map_or((0, false, false), |data| {
        let style = &data.poster;
        let landscape = style.catalog_landscape_mode_enabled;
        (style.width_dp, landscape, style.hide_labels_enabled)
    })
}

/// The same width with the posters' own shape, for grids, which never use wide artwork.
pub(super) fn poster_look(a: &Desktop) -> Look {
    let width = a.data.as_ref().map_or(126, |d| d.poster.width_dp).clamp(64, 320) as f32 * 1.4;
    Look::shelf(width.round(), false)
}

/// In a rail of a title's page: wide where the profile wants that, or for a title whose artwork is.
/// The picture has nothing over it there (`showLandscapeOverlay = false`).
pub(super) fn own_look(m: &MetaPreview, a: &Desktop) -> Look {
    let wide = a
        .data
        .as_ref()
        .is_some_and(|d| d.poster.catalog_landscape_mode_enabled);
    let look = poster_look(a);
    if wide || m.poster_shape == nuvio_core::meta::PosterShape::Landscape {
        Look {
            plain: true,
            ..Look::shelf((look.width * 180. / 110.).round(), true)
        }
    } else {
        look
    }
}

/// `homeCatalogPreviewLimitForWidth`: a row leads on to its catalog when it has more than this.
fn preview_limit(width: f32, pad: f32, card: f32) -> usize {
    let visible = (((width - pad * 2.).max(0.) + GAP) / (card + GAP)).ceil();
    18.max(visible as usize)
}

/// `canOpenHomeCatalog`.
pub(super) fn leads_on(titles: usize, more: bool, room: Room<'_>, a: &Desktop) -> bool {
    more || titles > preview_limit(room.width, room.pad, look(a).width)
}

/// The same with the shape that a title's own poster has, which wide artwork does not ask for
/// (`posterShape.toNuvioPosterShape`).
fn shaped(look: Look, m: &MetaPreview) -> Look {
    use nuvio_core::meta::PosterShape;
    match m.poster_shape {
        _ if look.landscape => look,
        PosterShape::Poster => look,
        PosterShape::Square => Look {
            height: look.width,
            ..look
        },
        PosterShape::Landscape => Look {
            landscape: false,
            ..Look::shelf((look.width * 180. / 110.).round(), true)
        },
    }
}

/// The title of a row and, when it leads somewhere, the round arrow.
pub(super) fn header(
    id: impl Into<gpui::ElementId>,
    title: String,
    pad: f32,
    open: Option<impl Fn(&mut Player, &mut Context<Player>) + Clone + 'static>,
    a: &Desktop,
    cx: &Context<Player>,
) -> Stateful<Div> {
    head(id, title, pad, open, true, a, cx)
}

/// `leads` is whether the title leads there as well as the arrow.
fn head(
    id: impl Into<gpui::ElementId>,
    title: String,
    pad: f32,
    open: Option<impl Fn(&mut Player, &mut Context<Player>) + Clone + 'static>,
    leads: bool,
    a: &Desktop,
    cx: &Context<Player>,
) -> Stateful<Div> {
    let label = div()
        .id("shelf-title")
        .flex_1()
        .min_w_0()
        .truncate()
        .text_size(px(19.44))
        .line_height(px(25.92))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(0xf5f7f8))
        .child(title.clone());
    let head = div()
        .id(id)
        .h(px(32.))
        .flex()
        .flex_none()
        .items_center()
        .gap(px(8.))
        .px(px(pad));
    let Some(open) = open else {
        return head.child(label);
    };
    let ring = |s: gpui::StyleRefinement| s.border_2().border_color(rgb(0xf5f7f8));
    let from_title = open.clone();
    let label = if leads {
        label
            .role(Role::Button)
            .aria_label(title.clone())
            .reach_in(super::spatial::Place::Aside, cx)
            .cursor_pointer()
            .rounded(px(8.))
            .focus_visible(ring)
            .on_click(cx.listener(move |v, _, _, cx| from_title(v, cx)))
    } else {
        label
    };
    head.child(label).child(
        div()
            .id("shelf-all")
            .role(Role::Button)
            .aria_label(format!(
                "{}: {title}",
                crate::locale::tr(cx, "home_view_all", "View All")
            ))
            .reach_in(super::spatial::Place::Aside, cx)
            .cursor_pointer()
            .flex_none()
            .size(px(32.))
            .rounded(px(16.))
            .flex()
            .items_center()
            .justify_center()
            .bg(rgb(shell::colors(a).background_elevated.to_rgb_u32()))
            .hover(|s| s.bg(rgb(0x313131)))
            .focus_visible(ring)
            .on_click(cx.listener(move |v, _, _, cx| open(v, cx)))
            .child(
                svg()
                    .path("material:keyboardArrowRight")
                    .size(px(16.))
                    .text_color(rgb(0x969ca3)),
            ),
    )
}

/// Where a row is shown: `width` is the page's, up to the window's edge.
#[derive(Clone, Copy)]
pub(super) struct Room<'a> {
    pub(super) width: f32,
    pub(super) pad: f32,
    pub(super) scrolls: &'a HomeScroll,
    pub(super) page: &'a ScrollHandle,
}

/// Match a pending row to the profile's usual posters and label lines.
pub(super) fn home_height(a: &Desktop) -> f32 {
    let look = look(a);
    let mut height = 32. + 10. + look.height + 12.;
    if !a.data.as_ref().is_some_and(|d| d.poster.hide_labels_enabled) {
        height += 6. + lines::height(15.12, 21.6);
        if !look.landscape {
            height += 6. + lines::height(11.88, 17.28);
        }
    }
    height
}

pub(super) fn rail(
    rail: &Arc<Rail>,
    index: usize,
    title: String,
    room: Room<'_>,
    a: &Desktop,
    cx: &Context<Player>,
) -> Div {
    let leads_on = leads_on(rail.skip as usize, rail.more, room, a);
    let all = rail.clone();
    let open = leads_on.then_some(move |v: &mut Player, cx: &mut Context<Player>| {
        v.open_catalog(all.clone(), cx);
    });
    let head = header(("shelf-head", index), title, room.pad, open, a, cx);
    let shelf = Shelf {
        items: &rail.items[..rail.items.len().min(services::home::ROW_ITEMS)],
        ..of(rail, index)
    };
    // A missing release year should not move the shelf below this one.
    row(shelf, head, room, a, cx).min_h(px(home_height(a)))
}

/// A row with everything a search found, which leads nowhere else.
pub(super) fn found(
    rail: &Arc<Rail>,
    index: usize,
    title: String,
    room: Room<'_>,
    a: &Desktop,
    cx: &Context<Player>,
) -> Div {
    let open = None::<fn(&mut Player, &mut Context<Player>)>;
    let head = header(("shelf-head", index), title, room.pad, open, a, cx);
    row(of(rail, index), head, room, a, cx)
}

/// A row that only its arrow leads on from, without room under it.
pub(super) fn listed(
    shelf: Shelf<'_>,
    title: String,
    all: Option<impl Fn(&mut Player, &mut Context<Player>) + Clone + 'static>,
    room: Room<'_>,
    a: &Desktop,
    cx: &Context<Player>,
) -> Div {
    let head = head(("shelf-head", shelf.index), title, room.pad, all, false, a, cx);
    row(shelf, head, room, a, cx).pb(px(0.))
}

/// The titles of a row.
pub(super) struct Shelf<'a> {
    /// Remembers how far the row was scrolled.
    pub(super) key: ShelfKey,
    pub(super) index: usize,
    pub(super) items: &'a [MetaPreview],
    /// The list of the library this is.
    pub(super) list: Option<Arc<str>>,
}
/// The row of a catalog.
pub(super) fn of(rail: &Rail, index: usize) -> Shelf<'_> {
    Shelf {
        key: ShelfKey::Catalog {
            provider: rail.catalog.manifest.id.clone(),
            kind: rail.catalog.entry.kind.clone(),
            id: rail.catalog.entry.id.clone(),
        },
        index,
        items: &rail.items,
        list: None,
    }
}

fn row(shelf: Shelf<'_>, head: Stateful<Div>, room: Room<'_>, a: &Desktop, cx: &Context<Player>) -> Div {
    let look = look(a);
    let Shelf {
        key,
        index,
        items,
        list,
    } = shelf;
    let offset = -f32::from(room.scrolls.handle(key.clone()).offset().x);
    let widths = items.iter().map(|item| shaped(look, item).width);
    let near = near::cards(offset, room.width, (room.pad, GAP), widths);
    let mut posters = div()
        .flex()
        .items_start()
        .gap(px(GAP))
        .pl(px(room.pad + near.before))
        .pr(px(room.pad + near.after));
    for i in near.cards {
        let item = &items[i];
        posters = posters.child(poster_card::listed(
            (gpui::SharedString::from(format!("shelf-{index}")), i),
            item,
            shaped(look, item),
            list.clone(),
            a,
            cx,
        ));
    }
    div()
        .relative()
        .flex()
        .flex_col()
        .gap(px(10.))
        .pb(px(12.))
        .child(super::spatial::shelf())
        .child(head)
        .child(room.scrolls.shelf(
            ("shelf", index),
            key,
            posters,
            room.page,
            room.pad,
            shell::colors(a).background_card.to_rgb_u32(),
            cx.listener(|v, _, _, cx| {
                v.app().hold = None;
                cx.notify();
            }),
        ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_title_has_a_card_of_the_shape_of_its_poster() {
        use nuvio_core::meta::PosterShape;
        let size = |look: Look, poster_shape| {
            let m = MetaPreview {
                poster_shape,
                ..Default::default()
            };
            let look = shaped(look, &m);
            (look.width, look.height, look.landscape)
        };
        let posters = Look::shelf(176., false);
        assert_eq!(size(posters, PosterShape::Poster), (176., 261., false));
        assert_eq!(size(posters, PosterShape::Square), (176., 176., false));
        assert_eq!(size(posters, PosterShape::Landscape), (288., 163., false));
        let wide = Look::shelf(288., true);
        assert_eq!(size(wide, PosterShape::Square), (288., 163., true));
        assert_eq!(preview_limit(1200., 28., 176.), 18);
        assert_eq!(preview_limit(5000., 28., 176.), 27);
    }
}
