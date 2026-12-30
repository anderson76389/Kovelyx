//! Which item an arrow leads to, and how far a list scrolls to show it. Only numbers, taken from
//! `desktopSpatialNav.ts` (`ControllerFocusEngine.kt`).
use super::Direction;

/// `EdgeMarginBringIntoViewSpec`.
const EDGE_MARGIN: f32 = 48.;
/// Items this much further away than the nearest one still count as the same line.
const BAND: f32 = 48.;
/// How far from its ends a row keeps the chosen card.
const SAFE: f32 = 64.;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Rect {
    pub(super) left: f32,
    pub(super) top: f32,
    pub(super) right: f32,
    pub(super) bottom: f32,
}
impl From<gpui::Bounds<gpui::Pixels>> for Rect {
    fn from(at: gpui::Bounds<gpui::Pixels>) -> Self {
        Self {
            left: at.left().into(),
            top: at.top().into(),
            right: at.right().into(),
            bottom: at.bottom().into(),
        }
    }
}
impl Rect {
    pub(super) fn width(self) -> f32 {
        self.right - self.left
    }
    pub(super) fn height(self) -> f32 {
        self.bottom - self.top
    }
    pub(super) fn center(self) -> (f32, f32) {
        ((self.left + self.right) / 2., (self.top + self.bottom) / 2.)
    }
    pub(super) fn moved(self, x: f32, y: f32) -> Self {
        Self {
            left: self.left + x,
            top: self.top + y,
            right: self.right + x,
            bottom: self.bottom + y,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Item {
    pub(super) rect: Rect,
    /// The row that scrolls sideways with it.
    pub(super) row: Option<usize>,
    /// Its place in that row.
    pub(super) ordinal: u64,
}

/// The nearest of two scores, the first one on a tie.
fn least<T>(rows: impl Iterator<Item = (T, f32)>) -> Option<T> {
    let nearer = |best: Option<(T, f32)>, next: (T, f32)| match best {
        Some(best) if best.1 <= next.1 => Some(best),
        _ => Some(next),
    };
    rows.fold(None, nearer).map(|(item, _)| item)
}

/// Left or right, on the same line. An item of a row only leads to the others of that row.
pub(super) fn sideways(from: Item, items: &[Item], forward: bool) -> Option<usize> {
    let (x, y) = from.rect.center();
    least(items.iter().enumerate().filter_map(|(n, item)| {
        let to = item.rect;
        let (cx, cy) = to.center();
        if forward && cx <= x + 4. || !forward && cx >= x - 4. {
            return None;
        }
        if from.row.is_some() && item.row != from.row {
            return None;
        }
        let aside = (cy - y).abs();
        if aside > from.rect.height().max(to.height()) * 0.9 {
            return None;
        }
        let away = if forward {
            (to.left - from.rect.right).max(0.) + (cx - x) * 0.25
        } else {
            (from.rect.left - to.right).max(0.) + (x - cx) * 0.25
        };
        Some((n, away + aside * 1.5))
    }))
}

/// Up or down: the nearest line, and in it what is nearest across. Another row is entered at
/// `remembered`, or at the same place as in the row before.
pub(super) fn upright(
    from: Item,
    items: &[Item],
    down: bool,
    remembered: impl Fn(usize) -> Option<usize>,
) -> Option<usize> {
    let (x, y) = from.rect.center();
    let ahead: Vec<(usize, f32, f32)> = items
        .iter()
        .enumerate()
        .filter_map(|(n, item)| {
            if from.row.is_some() && item.row == from.row {
                return None;
            }
            let to = item.rect;
            let (cx, cy) = to.center();
            let gap = if down {
                if to.top < from.rect.bottom - 12. && cy <= y + 12. {
                    return None;
                }
                to.top - from.rect.bottom
            } else {
                if to.bottom > from.rect.top + 12. && cy >= y - 12. {
                    return None;
                }
                from.rect.top - to.bottom
            };
            Some((n, gap.max(0.), cx))
        })
        .collect();
    let nearest = ahead.iter().map(|(_, gap, _)| *gap).min_by(f32::total_cmp)?;
    let line = ahead.iter().filter(|(_, gap, _)| *gap <= nearest + BAND);
    let best = least(line.map(|(n, gap, cx)| (*n, (cx - x).abs() + (gap - nearest) * 0.5)))?;
    let Some(row) = items[best].row else {
        return Some(best);
    };
    if let Some(there) = remembered(row) {
        return Some(there);
    }
    let in_row = || items.iter().enumerate().filter(|(_, item)| item.row == Some(row));
    let same = from
        .row
        .and_then(|_| in_row().find(|(_, item)| item.ordinal == from.ordinal));
    if let Some((same, _)) = same {
        return Some(same);
    }
    least(in_row().map(|(n, item)| (n, (item.rect.center().0 - x).abs())))
}

/// Where to begin: the first item of the first line.
pub(super) fn first(items: &[Item]) -> Option<usize> {
    let place = |rect: Rect| ((rect.top / 32.).trunc(), rect.left);
    let order = |a: &(usize, &Item), b: &(usize, &Item)| {
        let (a, b) = (place(a.1.rect), place(b.1.rect));
        a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1))
    };
    items.iter().enumerate().min_by(order).map(|(n, _)| n)
}

/// `EdgeMarginBringIntoViewSpec`: the smallest scroll that shows `size` pixels at `offset`, with
/// some room to the edges when there is any.
pub(super) fn into_view(offset: f32, size: f32, view: f32) -> f32 {
    let edge = if size + EDGE_MARGIN * 2. <= view {
        EDGE_MARGIN
    } else {
        0.
    };
    let leading = offset - edge;
    let trailing = leading + size + edge * 2. - view;
    if leading >= 0. && trailing <= 0. || leading < 0. && trailing > 0. {
        0.
    } else if leading.abs() < trailing.abs() {
        leading
    } else {
        trailing
    }
}

/// A row of cards that scrolls: its place, and what lies beyond its two ends.
#[derive(Clone, Copy)]
pub(super) struct Strip {
    pub(super) view: Rect,
    pub(super) before: f32,
    pub(super) after: f32,
}
impl Strip {
    fn safe(self) -> (f32, f32) {
        let left = self.view.left + SAFE;
        (left, (self.view.right - SAFE).max(left + 120.))
    }
    /// `scrollHorizontalContainerToNode`: the scroll that keeps the chosen card off the edges.
    pub(super) fn reveal(self, card: Rect, first: bool, way: Option<Direction>) -> f32 {
        let (left, right) = self.safe();
        let on = if card.right > right && self.after > 1. {
            (card.right - right + 24.).max(0.)
        } else {
            0.
        };
        let back = if first {
            -self.before
        } else if card.left < left && self.before > 0. {
            (card.left - left - 24.).min(0.)
        } else {
            0.
        };
        let by = match way {
            Some(Direction::Left) => back,
            Some(Direction::Right) => on,
            _ if card.left >= left && card.right <= right => 0.,
            _ if on > 0. => on,
            _ if card.left < left => back,
            _ => 0.,
        };
        if by.abs() > 2. { by } else { 0. }
    }
    /// `scrollRowAtEdge`: on by one card, when the next one is not there yet.
    pub(super) fn turn(self, card: Rect, forward: bool) -> f32 {
        let (left, right) = self.safe();
        let width = if card.width() > 50. { card.width() } else { 240. };
        let step = width + 16. + 24.;
        if forward {
            (card.right.max(right) - right) + step
        } else {
            -((left - card.left.min(left)) + step)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(left: f32, top: f32, row: Option<usize>, ordinal: u64) -> Item {
        let rect = Rect {
            left,
            top,
            right: left + 100.,
            bottom: top + 150.,
        };
        Item { rect, row, ordinal }
    }
    fn none(_: usize) -> Option<usize> {
        None
    }

    #[test]
    fn a_row_leads_along_itself_only() {
        let items = [
            card(0., 0., Some(0), 0),
            card(110., 0., Some(0), 1),
            card(220., 0., Some(0), 2),
            card(330., 10., None, 0),
        ];
        assert_eq!(sideways(items[0], &items, true), Some(1));
        assert_eq!(sideways(items[1], &items, false), Some(0));
        assert_eq!(sideways(items[2], &items, true), None, "the row ends here");
        assert_eq!(sideways(items[3], &items, false), Some(2));
        let below = [card(110., 200., None, 0)];
        assert_eq!(sideways(items[3], &below, false), None, "another line");
    }

    #[test]
    fn another_row_is_entered_where_it_was_left_or_at_the_same_place() {
        let items = [
            card(0., 0., Some(0), 0),
            card(110., 0., Some(0), 1),
            // This row is scrolled by one card.
            card(-110., 200., Some(1), 0),
            card(0., 200., Some(1), 1),
            card(110., 200., Some(1), 2),
            card(0., 400., None, 0),
            card(110., 400., None, 0),
        ];
        assert_eq!(upright(items[0], &items, true, none), Some(2));
        assert_eq!(upright(items[1], &items, true, none), Some(3));
        assert_eq!(
            upright(items[1], &items, true, |row| (row == 1).then_some(4)),
            Some(4)
        );
        assert_eq!(upright(items[4], &items, true, none), Some(6));
        assert_eq!(
            upright(items[6], &items, false, none),
            Some(4),
            "nearest, from no row"
        );
        assert_eq!(upright(items[6], &items, true, none), None);
    }

    #[test]
    fn the_first_item_is_the_leftmost_of_the_first_line() {
        let items = [
            card(200., 60., None, 0),
            card(20., 40., None, 0),
            card(0., 300., None, 0),
        ];
        assert_eq!(first(&items), Some(1));
        assert_eq!(first(&[]), None);
    }

    #[test]
    fn an_item_scrolls_into_view_with_room_to_the_edge() {
        assert_eq!(into_view(100., 100., 600.), 0.);
        assert_eq!(into_view(20., 100., 600.), -28.);
        assert_eq!(into_view(550., 100., 600.), 98.);
        assert_eq!(into_view(-40., 560., 600.), -40., "no room for the margins");
        assert_eq!(into_view(-100., 900., 600.), 0., "larger than the view");
    }

    #[test]
    fn a_row_keeps_the_chosen_card_off_its_ends() {
        let view = Rect {
            left: 0.,
            top: 0.,
            right: 1_000.,
            bottom: 200.,
        };
        let strip = Strip {
            view,
            before: 300.,
            after: 500.,
        };
        let at = |left: f32| card(left, 0., Some(0), 1).rect;
        assert_eq!(strip.reveal(at(400.), false, Some(Direction::Right)), 0.);
        assert_eq!(strip.reveal(at(900.), false, Some(Direction::Right)), 88.);
        assert_eq!(strip.reveal(at(10.), false, Some(Direction::Left)), -78.);
        assert_eq!(
            strip.reveal(at(70.), true, Some(Direction::Left)),
            -300.,
            "all the way back"
        );
        assert_eq!(strip.reveal(at(900.), false, None), 88.);
        assert_eq!(strip.turn(at(900.), true), 204.);
        assert_eq!(strip.turn(at(0.), false), -204.);
        let end = Strip { after: 0., ..strip };
        assert_eq!(end.reveal(at(950.), false, Some(Direction::Right)), 0.);
    }
}
