//! A text of several lines (`<textarea>`): it wraps, scrolls inside its box and takes Enter as a new
//! line. What is typed and selected in it is kept by `edit.rs`, as for the one-line fields.
use super::{
    edit::normalized,
    text_field::{self, input_focus},
    *,
};
use gpui::{
    Bounds, Div, MouseButton, Pixels, Point, ScrollHandle, SharedString, Stateful, StyledText, TextLayout,
    canvas, div, fill, point, px, rgb, size,
};
use std::{cell::Cell, ops::Range, rc::Rc};

/// Where the lines are, and the text they were made of.
#[derive(Clone)]
pub(super) struct Lines {
    lines: TextLayout,
    text: SharedString,
}
impl Lines {
    fn place(&self, unit: usize) -> Option<Point<Pixels>> {
        let byte = normalized(&self.text, unit..unit).0.start;
        self.lines.position_for_index(byte)
    }
    pub(super) fn range(&self, range: Range<usize>) -> Option<Bounds<Pixels>> {
        let (from, to) = (self.place(range.start)?, self.place(range.end)?);
        let end = if from.y == to.y {
            to.x
        } else {
            self.lines.bounds().right()
        };
        let width = (end - from.x).max(px(1.));
        Some(Bounds::new(from, size(width, self.lines.line_height())))
    }
    pub(super) fn index(&self, at: Point<Pixels>) -> usize {
        let near = self.lines.index_for_position(at);
        let mut byte = near.unwrap_or_else(|near| near).min(self.text.len());
        while !self.text.is_char_boundary(byte) {
            byte -= 1;
        }
        // The caret goes to the nearer side of the letter.
        if near.is_ok()
            && let Some(letter) = self.text[byte..].chars().next().filter(|letter| *letter != '\n')
            && let (Some(left), Some(right)) = (
                self.lines.position_for_index(byte),
                self.lines.position_for_index(byte + letter.len_utf8()),
            )
            && left.y == right.y
            && at.x > left.x + (right.x - left.x) / 2.
        {
            byte += letter.len_utf8();
        }
        self.text[..byte].encode_utf16().count()
    }
    /// The place over or under `from`, or the first or the last when there is no such line.
    pub(super) fn beside(&self, from: usize, up: bool) -> Option<usize> {
        let (place, bounds) = (self.place(from)?, self.lines.bounds());
        let line = self.lines.line_height();
        let y = place.y + line * if up { -0.5 } else { 1.5 };
        Some(if y < bounds.top() {
            0
        } else if y > bounds.bottom() {
            self.text.encode_utf16().count()
        } else {
            self.index(point(place.x, y))
        })
    }
    /// The boxes behind the selected letters, one for each line.
    fn selected(&self, range: Range<usize>) -> Vec<Bounds<Pixels>> {
        let (Some(from), Some(to)) = (self.place(range.start), self.place(range.end)) else {
            return vec![];
        };
        let (bounds, line) = (self.lines.bounds(), self.lines.line_height());
        let mut boxes = vec![];
        let mut y = from.y;
        while y <= to.y {
            let left = if y == from.y { from.x } else { bounds.left() };
            let right = if y == to.y { to.x } else { bounds.right() };
            boxes.push(Bounds::new(point(left, y), size(right - left, line)));
            y += line;
        }
        boxes
    }
}

/// How far the open text is scrolled, and the caret it was scrolled for.
#[derive(Clone, Default)]
pub(super) struct Scroll {
    handle: ScrollHandle,
    followed: Rc<Cell<Option<usize>>>,
}
impl Scroll {
    pub(super) fn reset(&self) {
        self.handle.set_offset(point(px(0.), px(0.)));
        self.followed.set(None);
    }
    /// Keeps the caret in sight once it has moved.
    fn follow(&self, caret: usize, place: Bounds<Pixels>, window: &mut Window) {
        if self.followed.replace(Some(caret)) == Some(caret) {
            return;
        }
        let frame = self.handle.bounds();
        let by = if place.top() < frame.top() {
            frame.top() - place.top()
        } else if place.bottom() > frame.bottom() {
            frame.bottom() - place.bottom()
        } else {
            return;
        };
        let offset = self.handle.offset();
        self.handle.set_offset(point(offset.x, offset.y + by));
        window.refresh();
    }
}

/// The field `f` over several lines, between `lowest` and `highest` pixels high.
pub(super) fn area(
    f: Field,
    id: &'static str,
    label: &str,
    (lowest, highest): (f32, f32),
    a: &Desktop,
    cx: &Context<Player>,
) -> Stateful<Div> {
    let text = SharedString::from(a.fields.get(f).to_owned());
    let styled = StyledText::new(text.clone());
    let lines = Lines {
        lines: styled.layout().clone(),
        text,
    };
    let active = a.fields.focus == Some(f);
    let (selected, reversed) = (a.fields.selection.clone(), a.fields.reversed);
    let caret = if reversed { selected.start } else { selected.end };
    let marked = a.fields.marked.clone().filter(|_| active);
    let (focus, asked) = input_focus(f, a);
    let (live, scroll) = (a.fields.layout.clone(), a.fields.area.clone());
    let entity = cx.entity();
    let behind = lines.clone();
    let shown = selected.clone();
    let selection = canvas(
        |_, _, _| (),
        move |_, (), window, _| {
            if active && !shown.is_empty() {
                for place in behind.selected(shown) {
                    window.paint_quad(fill(place, rgb(0x4c5369)));
                }
            }
        },
    );
    let drawn = lines.clone();
    let front = canvas(
        |_, _, _| (),
        move |bounds, (), window, cx| {
            if !active {
                return;
            }
            for place in marked.map(|marked| drawn.selected(marked)).unwrap_or_default() {
                let line = Bounds::new(
                    point(place.left(), place.bottom() - px(2.)),
                    size(place.size.width, px(1.)),
                );
                window.paint_quad(fill(line, rgb(0xf5f5f5)));
            }
            if let Some(place) = drawn.range(caret..caret) {
                if selected.is_empty() && focus.as_ref().is_some_and(|focus| focus.is_focused(window)) {
                    window.paint_quad(fill(place, rgb(0xf5f5f5)));
                }
                scroll.follow(caret, place, window);
            }
            text_field::take_focus(f, &asked, focus.as_ref(), &entity, window, cx);
            *live.borrow_mut() = Some(text_field::Layout::area(f, drawn));
            if let Some(focus) = &focus {
                window.handle_input(focus, gpui::ElementInputHandler::new(bounds, entity), cx);
            }
        },
    );
    let (pressed, moved) = (lines.clone(), lines);
    div()
        .id(id)
        .aria_label(label.to_owned())
        .when_some(input_focus(f, a).0, |s, focus| s.reach_with(spatial::field_name(f), &focus, cx))
        .w_full()
        .min_h(px(lowest))
        .max_h(px(highest))
        .overflow_y_scroll()
        .track_scroll(&a.fields.area.handle)
        .cursor_text()
        .child(
            div()
                .relative()
                .w_full()
                .child(selection.absolute().inset_0().size_full())
                .child(styled)
                .child(front.absolute().inset_0().size_full()),
        )
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |v, event: &gpui::MouseDownEvent, window, cx| {
                let at = pressed.index(event.position);
                let a = v.app();
                if a.fields.focus != Some(f) {
                    a.fields.focus_on(f);
                }
                a.fields.pointer(f, at, event.modifiers.shift);
                if let Some(focus) = input_focus(f, a).0 {
                    focus.focus(window, cx);
                }
                cx.notify();
            }),
        )
        .on_mouse_move(cx.listener(move |v, event: &gpui::MouseMoveEvent, _, cx| {
            if event.pressed_button == Some(MouseButton::Left) && v.app().fields.focus == Some(f) {
                let at = moved.index(event.position);
                v.app().fields.pointer(f, at, true);
                cx.notify();
            }
        }))
}
