//! What stands near the window. Home, Search and Library can have dozens of rows with hundreds of
//! cards each, of which only those are drawn; room of the same size stands for the others.
use gpui::{Canvas, Div, ScrollHandle, canvas, div, prelude::*, px};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    ops::Range,
    rc::Rc,
};

/// How far beyond the window's edge cards and rows are drawn: about four posters, or two rows. The
/// release keeps 360 dp ahead of the page (`LazyLayoutCacheWindow`); the arrows need the next row too.
const BEYOND: f32 = 750.;
/// The cards of a row that are drawn, and the room before and after them.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Part {
    pub(super) cards: Range<usize>,
    pub(super) before: f32,
    pub(super) after: f32,
}

/// Which cards of these widths, `gap` apart after `pad`, stand near a window that is `width` wide,
/// for a row scrolled by `offset`.
pub(super) fn cards(
    offset: f32,
    width: f32,
    (pad, gap): (f32, f32),
    widths: impl IntoIterator<Item = f32>,
) -> Part {
    let (from, to) = (offset - BEYOND, offset + width + BEYOND);
    let mut part = Part {
        cards: 0..0,
        before: 0.,
        after: 0.,
    };
    let mut left = pad;
    for (i, card) in widths.into_iter().enumerate() {
        let next = left + card + gap;
        if left + card < from {
            part.cards = i + 1..i + 1;
            part.before = next - pad;
        } else if left <= to {
            part.cards.end = i + 1;
        } else {
            part.after += card + gap;
        }
        left = next;
    }
    part
}

/// A row, by where its content is kept: other content has another place.
pub(super) type RowKey = (usize, usize);

/// What the height of every row depends on: the width of the posters, whether they are wide and whether
/// they have no names.
pub(super) type Look = (i32, bool, bool);

#[derive(Default)]
struct Known {
    /// Where the first row begins on the page.
    top: f32,
    positions: HashMap<RowKey, f32>,
    /// What the heights below were measured with.
    look: Look,
    heights: HashMap<RowKey, f32>,
}

/// How tall the rows of a page are, once they were drawn.
#[derive(Clone, Default)]
pub(super) struct Rows(Rc<RefCell<Known>>);

/// Goes down the rows of a frame.
pub(super) struct Walk {
    rows: Rows,
    page: ScrollHandle,
    /// Where the next row begins, and the room between two.
    at: f32,
    gap: f32,
    first: bool,
    /// The part of the page that is drawn.
    near: Range<f32>,
    /// The heights of the rows in this frame.
    heights: HashMap<RowKey, f32>,
}

impl Rows {
    /// Keep the content being read in place when a row above it disappears.
    pub(super) fn remove(&self, page: &ScrollHandle, key: RowKey, gap: f32) {
        let mut known = self.0.borrow_mut();
        let (Some(top), Some(height)) = (known.positions.remove(&key), known.heights.remove(&key)) else {
            return;
        };
        let mut offset = page.offset();
        let extent = height + gap;
        if top + height <= -f32::from(offset.y) {
            offset.y = (offset.y + px(extent)).min(px(0.));
            page.set_offset(offset);
        }
        // Several addons can finish before the next layout.
        for y in known.positions.values_mut() {
            if *y > top {
                *y -= extent;
            }
        }
    }

    /// Unknown bounds are treated as visible until the first layout.
    pub(super) fn visible(&self, page: &ScrollHandle, key: RowKey) -> bool {
        let known = self.0.borrow();
        let Some((&top, &height)) = known.positions.get(&key).zip(known.heights.get(&key)) else {
            return true;
        };
        let y = top + f32::from(page.offset().y);
        y + height > 0. && y < f32::from(page.bounds().size.height)
    }

    /// Goes down the rows of a page that are `gap` apart. `ahead` is where the page is on its way to:
    /// the arrows go on from there, faster than it scrolls.
    pub(super) fn walk(&self, page: &ScrollHandle, ahead: Option<f32>, look: Look, gap: f32) -> Walk {
        let mut known = self.0.borrow_mut();
        known.positions.clear();
        if known.look != look {
            known.look = look;
            known.heights.clear();
        }
        Walk {
            rows: self.clone(),
            page: page.clone(),
            at: known.top,
            gap,
            first: true,
            near: near(page, ahead),
            heights: std::mem::take(&mut known.heights),
        }
    }
}

impl Walk {
    /// A placeholder has a known size even on its first frame. Avoid building
    /// dozens of offscreen sets of animated posters just to measure them.
    pub(super) fn reserved(&mut self, key: RowKey, height: f32, draw: impl FnOnce() -> Div) -> Option<Div> {
        self.heights.insert(key, height);
        self.row(key, || Some(draw().h(px(height))))
    }

    /// The row, or its room while it is far from the window. One that was never drawn is.
    pub(super) fn row(&mut self, key: RowKey, draw: impl FnOnce() -> Option<Div>) -> Option<Div> {
        let known = self.heights.get(&key).copied();
        let far = known.filter(|height| self.at + height < self.near.start || self.at > self.near.end);
        let row = match far {
            Some(height) => {
                self.rows.0.borrow_mut().heights.insert(key, height);
                div().flex_none().w_full().h(px(height))
            }
            None => draw()?.child(self.rows.measure(key, known)),
        };
        self.rows.0.borrow_mut().positions.insert(key, self.at);
        self.at += known.unwrap_or(0.) + self.gap;
        if std::mem::take(&mut self.first) {
            return Some(row.relative().child(self.rows.begin(self.page.clone())));
        }
        Some(row.relative())
    }
}

impl Rows {
    fn measure(&self, key: RowKey, known: Option<f32>) -> Canvas<()> {
        let rows = self.clone();
        // It stays known when the frame is given up before it is painted.
        if let Some(height) = known {
            rows.0.borrow_mut().heights.insert(key, height);
        }
        canvas(
            |_, _, _| (),
            move |bounds, (), _, _| {
                let height = f32::from(bounds.size.height);
                rows.0.borrow_mut().heights.insert(key, height);
            },
        )
        .absolute()
        .inset_0()
    }
    fn begin(&self, page: ScrollHandle) -> Canvas<()> {
        let rows = self.clone();
        begin(page, move |top| {
            std::mem::replace(&mut rows.0.borrow_mut().top, top)
        })
    }
}

/// The part of a page that is drawn.
fn near(page: &ScrollHandle, ahead: Option<f32>) -> Range<f32> {
    let height = f32::from(page.bounds().size.height);
    let at = -f32::from(page.offset().y);
    let ahead = ahead.unwrap_or(at);
    at.min(ahead) - BEYOND..at.max(ahead) + height + BEYOND
}

/// Learns where the element it fills begins on its page, and draws again with that when it is
/// somewhere else. `learn` gives back what was known.
fn begin(page: ScrollHandle, learn: impl Fn(f32) -> f32 + 'static) -> Canvas<()> {
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let top = f32::from(bounds.origin.y - page.bounds().origin.y - page.offset().y);
            if (learn(top) - top).abs() > 1. {
                window.request_animation_frame();
            }
        },
    )
    .absolute()
    .inset_0()
}

/// Lines of one height under each other, by where the first one begins on the page.
#[derive(Clone, Default)]
pub(super) struct Lines(Rc<Cell<f32>>);

impl Lines {
    /// `count` lines that are `height` tall and `gap` apart, of which only those near the window are
    /// drawn.
    pub(super) fn draw(
        &self,
        (page, ahead): (&ScrollHandle, Option<f32>),
        (height, gap): (f32, f32),
        count: usize,
        line: impl FnMut(usize) -> Div,
    ) -> Div {
        let shown = self.shown(near(page, ahead), height + gap, count);
        let room = |lines: usize| div().flex_none().h(px(lines as f32 * (height + gap)));
        let top = self.0.clone();
        div()
            .relative()
            .flex()
            .flex_col()
            .child(room(shown.start))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(gap))
                    .children(shown.clone().map(line)),
            )
            // What follows the last line drawn has a gap before each, like the lines themselves.
            .child(room(count - shown.end))
            .child(begin(page.clone(), move |now| top.replace(now)))
    }
    fn shown(&self, near: Range<f32>, stride: f32, count: usize) -> Range<usize> {
        let line = |at: f32| ((at - self.0.get()) / stride).max(0.) as usize;
        let end = (line(near.end) + 1).min(count);
        line(near.start).min(end)..end
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_list_draws_the_lines_near_the_window_only() {
        let lines = Lines::default();
        lines.0.set(1_000.);
        let shown = |at: f32| lines.shown(at - BEYOND..at + 700. + BEYOND, 216., 1_200);
        // It begins below the window, is all around it, and ends above it.
        assert_eq!(shown(-5_000.), 0..1);
        assert_eq!(shown(0.), 0..3);
        assert_eq!(shown(100_000.), 454..466);
        let end = shown(1_000. + 1_200. * 216. - 700.);
        assert_eq!(end.end, 1_200);
        assert!(end.len() < 9);
        assert_eq!(lines.shown(0.0..1_450., 216., 0), 0..0);
        // A shorter season than the one that was scrolled to.
        assert_eq!(lines.shown(50_000.0..52_000., 216., 10), 10..10);
    }

    #[test]
    fn a_row_draws_the_cards_near_the_window_only() {
        let row = |offset| cards(offset, 1200., (28., 10.), std::iter::repeat_n(176., 255));
        let start = row(0.);
        assert_eq!((start.cards.clone(), start.before), (0..11, 0.));
        let all = 255. * 186.;
        for offset in [0., 1_888., 20_000., all] {
            let part = row(offset);
            let drawn = part.cards.len() as f32 * 186.;
            assert_eq!(part.before + drawn + part.after, all, "{offset}");
            assert!(part.cards.len() < 18);
            // All that is on screen is there.
            assert!(part.before + 28. <= offset.max(28.));
        }
        // Further than its end, as after a row has become shorter.
        let beyond = row(99_999.);
        assert_eq!((beyond.cards, beyond.before, beyond.after), (255..255, all, 0.));
        assert_eq!(cards(0., 1200., (28., 10.), [176.; 3]).cards, 0..3);
        assert_eq!(cards(0., 1200., (28., 10.), []).cards, 0..0);
    }

    #[test]
    fn cards_of_different_widths_keep_their_places() {
        let widths = [288., 176., 288., 176., 288., 176., 288., 176., 288., 176.];
        let part = cards(1_800., 400., (28., 10.), widths);
        let left = |n: usize| 28. + widths[..n].iter().map(|w| w + 10.).sum::<f32>();
        assert_eq!(part.before + 28., left(part.cards.start));
        assert!(left(part.cards.start) + widths[part.cards.start] >= 1_050.);
    }

    #[test]
    fn pending_rows_skip_offscreen_work_and_keep_the_scroll_position_when_removed() {
        let rows = Rows::default();
        let page = ScrollHandle::new();
        let mut walk = rows.walk(&page, None, (126, false, false), 12.);
        let mut drawn = Vec::new();
        for source in 0..50 {
            walk.reserved((0, source), 360., || {
                drawn.push(source);
                div()
            });
        }
        assert_eq!(drawn, [0, 1, 2]);
        page.set_offset(gpui::point(px(0.), px(-800.)));
        rows.remove(&page, (0, 12), 12.);
        assert_eq!(page.offset().y, px(-800.));
        rows.remove(&page, (0, 0), 12.);
        rows.remove(&page, (0, 1), 12.);
        assert_eq!(page.offset().y, px(-56.));
        rows.remove(&page, (0, 2), 12.);
        assert_eq!(page.offset().y, px(-56.));
    }

    #[test]
    fn a_row_far_from_the_window_is_only_room() {
        let rows = Rows::default();
        let page = ScrollHandle::new();
        let look = (126, false, true);
        rows.0.borrow_mut().look = look;
        rows.0.borrow_mut().top = 700.;
        rows.0.borrow_mut().heights = (0..10).map(|n| ((n, 0), 400.)).collect();
        let drawn = |ahead, look| {
            let mut walk = rows.walk(&page, ahead, look, 18.);
            let mut drawn = Vec::new();
            for n in 0..10 {
                walk.row((n, 0), || {
                    drawn.push(n);
                    Some(div())
                });
            }
            drawn
        };
        // The rows begin at 700 and are 418 apart; without a window only `BEYOND` counts.
        assert_eq!(drawn(None, look), [0]);
        assert_eq!(drawn(Some(1_000.), look), [0, 1, 2]);
        page.set_offset(gpui::point(px(0.), px(-2_000.)));
        assert_eq!(drawn(None, look), [1, 2, 3, 4]);
        // With another look they have other heights.
        assert_eq!(drawn(None, (200, false, true)).len(), 10);
    }
}
