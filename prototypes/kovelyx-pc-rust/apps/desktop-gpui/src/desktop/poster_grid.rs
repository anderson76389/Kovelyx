//! Posters in rows on a page that scrolls (`PosterGrid`). Only the rows near the window are drawn;
//! the others leave the room they took when they were.
use super::{
    poster_card::{self, Look},
    *,
};
use gpui::{Div, ScrollHandle, canvas, div, prelude::*, px, relative};
use nuvio_core::meta::PosterShape;
use std::{
    cell::{Cell, RefCell},
    ops::Range,
    rc::Rc,
};

/// Between posters, and between rows.
pub(super) const GAP: f32 = 12.;
/// Rows drawn on either side of the window.
const BEYOND: usize = 2;
/// The height of a page that was not laid out yet.
const UNKNOWN: f32 = 1_200.;

/// `posterGridColumnCountForCatalogWidth`, for a page of this width.
pub(super) fn columns(width: f32, poster: f32) -> usize {
    let room = (width - 32.).max(0.);
    3.max(((room + GAP) / (poster + GAP)) as usize)
}

/// `posterGridColumnCountForViewport`: as many as the window's width and shape ask for.
pub(super) fn viewport_columns(width: f32, height: f32, poster: f32) -> usize {
    let by_width = |width: f32| match width {
        w if w >= 1400. => 7,
        w if w >= 1200. => 6,
        w if w >= 1000. => 5,
        w if w >= 840. => 4,
        _ => 3,
    };
    let own = by_width(width);
    let wide = ((width / height.max(1.) - 16. / 9.) / (32. / 9. - 16. / 9.)).clamp(0., 1.);
    if wide <= 0. {
        return own;
    }
    let reference = width.min(height * 16. / 9.);
    let part = edge(reference, by_width(reference));
    let target = part + (poster - part) * wide;
    let room = (width - 32.).max(0.);
    own.max(((room + GAP) / (target + GAP)).round() as usize)
}

/// How wide each of these columns is on a page of this width.
pub(super) fn edge(width: f32, columns: usize) -> f32 {
    let room = (width - 32.).max(0.);
    (room - GAP * (columns - 1) as f32) / columns as f32
}

/// `posterGridAspectRatio`.
pub(super) fn look(width: f32, shape: PosterShape) -> Look {
    let aspect = match shape {
        PosterShape::Square => 1.,
        PosterShape::Landscape => 1.78,
        PosterShape::Poster => 0.68,
    };
    Look {
        width,
        height: (width / aspect).round(),
        landscape: false,
        tile: true,
        plain: false,
    }
}

/// Where a grid is on its page and how tall its rows were.
#[derive(Default)]
pub(super) struct Rows {
    top: Cell<f32>,
    width: Cell<f32>,
    heights: RefCell<Vec<Option<f32>>>,
}

pub(super) struct Grid<'a> {
    pub(super) id: &'static str,
    pub(super) count: usize,
    pub(super) columns: usize,
    pub(super) width: f32,
    /// How tall a row is likely to be.
    pub(super) estimate: f32,
    pub(super) page: &'a ScrollHandle,
}

/// A grid of titles on a page of this width.
pub(super) struct Place<'a> {
    pub(super) id: &'static str,
    pub(super) columns: usize,
    pub(super) width: f32,
    pub(super) page: &'a ScrollHandle,
}

/// The rows to draw when the window shows `view` of a grid whose rows have these heights, and the
/// room that the ones before and after them take.
fn near(heights: &[f32], view: Range<f32>) -> (Range<usize>, f32, f32) {
    let rows = heights.len();
    let mut tops = Vec::with_capacity(rows + 1);
    let mut top = 0.;
    for height in heights {
        tops.push(top);
        top += height + GAP;
    }
    let end = (top - GAP).max(0.);
    let first = tops
        .iter()
        .zip(heights)
        .position(|(top, height)| top + height > view.start)
        .unwrap_or(rows);
    let last = tops.iter().take_while(|top| **top < view.end).count();
    let from = first.saturating_sub(BEYOND);
    let to = (last.max(first) + BEYOND).min(rows);
    if from >= to {
        return (0..0, end, 0.);
    }
    let bottom = tops[to - 1] + heights[to - 1];
    (from..to, tops[from], end - bottom)
}

impl Rows {
    /// Draws the titles as cards. `list` is the library's list a title is shown in.
    pub(super) fn titles(
        self: &Rc<Self>,
        place: Place<'_>,
        items: &[MetaPreview],
        list: impl Fn(&MetaPreview) -> Option<Arc<str>>,
        a: &Desktop,
        cx: &Context<Player>,
    ) -> (Div, usize) {
        let edge = edge(place.width, place.columns);
        let labels = !a.data.as_ref().is_some_and(|d| d.poster.hide_labels_enabled);
        let words = 16. + lines::height(17.28, 21.6) + lines::height(15.12, 21.6);
        let words = if labels { words } else { 0. };
        let grid = Grid {
            id: place.id,
            count: items.len(),
            columns: place.columns,
            width: place.width,
            estimate: look(edge, PosterShape::Poster).height + words,
            page: place.page,
        };
        let cell = |n: usize| {
            let item = &items[n];
            let look = look(edge, item.poster_shape);
            poster_card::listed(("grid-card", n), item, look, list(item), a, cx).into_any_element()
        };
        self.draw(grid, cell, cx)
    }

    /// Draws the grid and says how many of its rows are below the window.
    pub(super) fn draw(
        self: &Rc<Self>,
        grid: Grid<'_>,
        mut cell: impl FnMut(usize) -> gpui::AnyElement,
        cx: &Context<Player>,
    ) -> (Div, usize) {
        let rows = grid.count.div_ceil(grid.columns.max(1));
        if (self.width.replace(grid.width) - grid.width).abs() > 0.5 {
            self.heights.borrow_mut().clear();
        }
        self.heights.borrow_mut().resize(rows, None);
        let heights: Vec<f32> = {
            let known = self.heights.borrow();
            known.iter().map(|h| h.unwrap_or(grid.estimate)).collect()
        };
        let tall = match f32::from(grid.page.bounds().size.height) {
            0. => UNKNOWN,
            tall => tall,
        };
        let from = -f32::from(grid.page.offset().y) - self.top.get();
        let (shown, lead, trail) = near(&heights, from..from + tall);
        let mut top = 0.;
        let mut below = 0;
        for height in &heights {
            if top >= from + tall {
                below += 1;
            }
            top += height + GAP;
        }
        let player = cx.weak_entity();
        let mut list = div().flex().flex_col().gap(px(GAP)).pt(px(lead)).pb(px(trail));
        for row in shown {
            let mut line = div().relative().flex().items_start().gap(px(GAP));
            for n in row * grid.columns..((row + 1) * grid.columns).min(grid.count) {
                line = line.child(cell(n));
            }
            let (known, player) = (self.clone(), player.clone());
            let measure = canvas(
                |_, _, _| (),
                move |bounds, (), _, cx| {
                    let tall = f32::from(bounds.size.height);
                    let mut heights = known.heights.borrow_mut();
                    let Some(height) = heights.get_mut(row) else {
                        return;
                    };
                    if height.is_none_or(|old| (old - tall).abs() > 0.5) {
                        *height = Some(tall);
                        let player = player.clone();
                        cx.defer(move |cx| {
                            let _ = player.update(cx, |_, cx| cx.notify());
                        });
                    }
                },
            );
            list = list.child(line.child(measure.absolute().inset_0()));
        }
        let (place, page) = (self.clone(), grid.page.clone());
        let measure = canvas(
            |_, _, _| (),
            move |bounds, (), _, cx| {
                let top = f32::from(bounds.top() - page.bounds().top() - page.offset().y);
                if (place.top.replace(top) - top).abs() > 0.5 {
                    let player = player.clone();
                    cx.defer(move |cx| {
                        let _ = player.update(cx, |_, cx| cx.notify());
                    });
                }
            },
        );
        let measure = measure.absolute().top_0().left_0().w_full().h(px(1.));
        let list = div().relative().w_full().child(measure).child(list.id(grid.id));
        (list, below)
    }
}

/// `PosterGridSkeletonRow`.
pub(super) fn skeleton(rows: usize, columns: usize, width: f32, a: &Desktop, cx: &Context<Player>) -> Div {
    let started = a.home.skeleton_since.get();
    let started = started.unwrap_or_else(|| cx.background_executor().now());
    a.home.skeleton_since.set(Some(started));
    let block = |radius| hero_placeholder::skeleton(radius, started, true);
    let style = a.data.as_ref().map(|d| &d.poster);
    let radius = style.map_or(12., |s| s.corner_radius_dp.clamp(0, 32) as f32);
    let labels = !style.is_some_and(|s| s.hide_labels_enabled);
    let tile = || {
        div()
            .flex_none()
            .w(px(width))
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(div().h(px((width / 0.68).round())).child(block(radius)))
            .when(labels, |tile| {
                tile.child(div().w(relative(0.82)).h(px(16.)).child(block(6.)))
                    .child(div().w(relative(0.46)).h(px(12.)).child(block(6.)))
            })
    };
    let row = || div().flex().gap(px(GAP)).children((0..columns).map(|_| tile()));
    div()
        .flex()
        .flex_col()
        .gap(px(GAP))
        .children((0..rows).map(|_| row()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn posters_keep_the_width_of_the_style_with_three_in_a_row_at_least() {
        assert_eq!(columns(1_400., 176.), 7);
        assert_eq!(columns(400., 176.), 3);
        assert_eq!(columns(3_000., 90.), 29);
    }

    #[test]
    fn a_very_wide_window_has_more_columns() {
        assert_eq!(viewport_columns(1_280., 720., 176.), 6);
        assert_eq!(viewport_columns(700., 900., 176.), 3);
        assert_eq!(viewport_columns(3_440., 1_440., 176.), 11);
    }

    #[test]
    fn rows_away_from_the_window_only_leave_their_room() {
        let heights = [100.; 20];
        let whole = 20. * 100. + 19. * GAP;
        assert_eq!(near(&heights, 0. ..300.), (0..5, 0., whole - 548.));
        assert_eq!(near(&heights, 560. ..800.).0, 3..10);
        // Above the grid nothing is on screen, and the first rows are ready.
        assert_eq!(near(&heights, -900. ..-400.).0, 0..2);
        assert_eq!(near(&heights, 9_000. ..9_300.), (18..20, 2_016., 0.));
        assert_eq!(near(&[], 0. ..300.), (0..0, 0., 0.));
        for start in [0., 560., 1_800.] {
            let (rows, lead, trail) = near(&heights, start..start + 300.);
            assert_eq!(lead + trail + rows.len() as f32 * 112. - GAP, whole);
        }
    }
}
