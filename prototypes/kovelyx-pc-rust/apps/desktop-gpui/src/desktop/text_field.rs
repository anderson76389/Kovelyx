//! A shaped native line handles pointer selection, IME placement, marked text and caret.
//! Only masked text ever reaches the operating system or glyph layout for protected fields.
use super::auth_semantics::AuthFieldKind;
use super::edit::normalized;
use super::*;
use gpui::{
    Bounds, ContentMask, Div, MouseButton, Pixels, Point, ShapedLine, Stateful, TextAlign, TextRun,
    UnderlineStyle, canvas, div, fill, point, px, rgb, size,
};
use std::{cell::RefCell, ops::Range, rc::Rc};
/// Where the letters of the field that is written in are.
#[derive(Clone)]
pub(super) struct Layout {
    field: Field,
    shape: Shape,
}
#[derive(Clone)]
enum Shape {
    Line(Rc<Line>),
    Area(text_area::Lines),
}
impl Layout {
    pub(super) fn area(field: Field, lines: text_area::Lines) -> Self {
        let shape = Shape::Area(lines);
        Self { field, shape }
    }
    pub(super) fn range(&self, f: Field, r: Range<usize>) -> Option<Bounds<Pixels>> {
        if self.field != f {
            return None;
        }
        match &self.shape {
            Shape::Line(line) => Some(line.range(r)),
            Shape::Area(lines) => lines.range(r),
        }
    }
    pub(super) fn index(&self, f: Field, p: Point<Pixels>) -> Option<usize> {
        if self.field != f {
            return None;
        }
        Some(match &self.shape {
            Shape::Line(line) => line.index(p),
            Shape::Area(lines) => lines.index(p),
        })
    }
    /// The place a line over or under `from`.
    pub(super) fn beside(&self, f: Field, from: usize, up: bool) -> Option<usize> {
        match &self.shape {
            Shape::Area(lines) if self.field == f => lines.beside(from, up),
            _ => None,
        }
    }
}
#[derive(Clone)]
struct Line {
    line: ShapedLine,
    origin: Point<Pixels>,
    height: Pixels,
    empty: bool,
}
impl Line {
    fn byte(&self, u: usize) -> usize {
        if self.empty {
            0
        } else {
            normalized(self.line.text.as_ref(), u..u).0.start
        }
    }
    fn range(&self, r: Range<usize>) -> Bounds<Pixels> {
        let (x1, x2) = (
            self.line.x_for_index(self.byte(r.start)),
            self.line.x_for_index(self.byte(r.end)),
        );
        Bounds::new(
            point(self.origin.x + x1.min(x2), self.origin.y),
            size((x2 - x1).abs().max(px(1.)), self.height),
        )
    }
    fn index(&self, p: Point<Pixels>) -> usize {
        if self.empty {
            return 0;
        }
        let i = self.line.closest_index_for_x(p.x - self.origin.x);
        self.line.text[..i].encode_utf16().count()
    }
}
/// The focus of a field, and whether it is asked for.
pub(super) fn input_focus(f: Field, a: &Desktop) -> (Option<gpui::FocusHandle>, Rc<std::cell::Cell<bool>>) {
    let own = a.input_handles.as_ref().and_then(|handles| handles.handle(f));
    (
        own.or_else(|| a.input_focus.clone()),
        a.fields.pending_focus.clone(),
    )
}
/// Gives the focus to the field once it was asked for and is on screen.
pub(super) fn take_focus(
    f: Field,
    asked: &std::cell::Cell<bool>,
    focus: Option<&gpui::FocusHandle>,
    entity: &gpui::Entity<Player>,
    window: &mut Window,
    cx: &mut gpui::App,
) {
    if asked.replace(false)
        && let Some(focus) = focus.filter(|focus| !focus.is_focused(window)).cloned()
    {
        let entity = entity.clone();
        window.defer(cx, move |window, cx| {
            let wanted = |a: &Desktop| a.focus_request_is_current(f);
            if entity.read(cx).desktop.as_ref().is_some_and(wanted) {
                focus.focus(window, cx);
            }
        });
    }
}
pub(super) fn input(
    f: Field,
    id: &'static str,
    label: &str,
    a: &Desktop,
    cx: &Context<Player>,
) -> Stateful<Div> {
    styled_input(f, id, label, a, None, cx)
}
pub(super) fn auth_input(
    f: Field,
    id: &'static str,
    label: &'static str,
    a: &Desktop,
    scale: f32,
    cx: &Context<Player>,
) -> Stateful<Div> {
    styled_input(f, id, label, a, Some(scale), cx)
}
fn styled_input(
    f: Field,
    id: &'static str,
    label: &str,
    a: &Desktop,
    auth: Option<f32>,
    cx: &Context<Player>,
) -> Stateful<Div> {
    let raw = a.fields.get(f);
    let empty = raw.is_empty();
    let shown = matches!(
        f,
        Field::SettingSecret | Field::MetadataKey | Field::ServerPassword
    ) && a.native_settings.controls.reveal;
    let protected = Fields::protected(f) && !shown;
    let text = if empty {
        label.to_owned()
    } else if protected && !(auth.is_some() && f == Field::Password && a.auth_ui.revealed) {
        "•".repeat(raw.encode_utf16().count())
    } else {
        // Something long that was pasted is not all drawn, and it is on one line.
        const SHOWN: usize = 4_000;
        let line = |letter: char| if letter.is_control() { ' ' } else { letter };
        raw.chars().take(SHOWN).map(line).collect()
    };
    let selected = a.fields.selection.clone();
    let marked = a.fields.marked.clone();
    let active = a.fields.focus == Some(f);
    let cursor = if a.fields.reversed {
        selected.start
    } else {
        selected.end
    };
    let entity = cx.entity();
    let input_handle = a.input_handles.as_ref().and_then(|h| h.handle(f));
    let (focus, request_focus) = input_focus(f, a);
    let live = a.fields.layout.clone();
    let local = Rc::new(RefCell::new(None::<Line>));
    let draw = local.clone();
    let mouse = local.clone();
    let line = canvas(
        |_, _, _| (),
        move |bounds, _, w, cx| {
            let style = w.text_style();
            let line_height = w.line_height();
            let base = TextRun {
                len: text.len(),
                font: style.font(),
                color: if empty {
                    rgb(if auth.is_some() { 0x6e7178 } else { 0x9a9a9a }).into()
                } else {
                    style.color
                },
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let runs = if let Some(r) = marked.as_ref().filter(|_| active && !empty) {
                let b = normalized(&text, r.clone()).0;
                [
                    TextRun {
                        len: b.start,
                        ..base.clone()
                    },
                    TextRun {
                        len: b.len(),
                        underline: Some(UnderlineStyle {
                            color: Some(base.color),
                            thickness: px(1.),
                            wavy: false,
                        }),
                        ..base.clone()
                    },
                    TextRun {
                        len: text.len() - b.end,
                        ..base
                    },
                ]
                .into_iter()
                .filter(|r| r.len > 0)
                .collect()
            } else {
                vec![base]
            };
            let line = w.text_system().shape_line(
                text.clone().into(),
                style.font_size.to_pixels(w.rem_size()),
                &runs,
                None,
            );
            let cursorbyte = if empty {
                0
            } else {
                normalized(&text, cursor..cursor).0.start
            };
            let scroll = if active {
                (line.x_for_index(cursorbyte) - bounds.size.width + px(3.)).max(px(0.))
            } else {
                px(0.)
            };
            let layout = Line {
                origin: point(
                    bounds.left() - scroll,
                    bounds.top() + (bounds.size.height - line_height) * 0.5,
                ),
                height: line_height,
                line,
                empty,
            };
            w.with_content_mask(Some(ContentMask { bounds }), |w| {
                if active && !selected.is_empty() {
                    w.paint_quad(fill(layout.range(selected.clone()), rgb(0x4c5369)))
                }
                let _ = layout
                    .line
                    .paint(layout.origin, line_height, TextAlign::Left, None, w, cx);
                if active
                    && selected.is_empty()
                    && let Some(handle) = &focus
                    && handle.is_focused(w)
                {
                    w.paint_quad(fill(layout.range(cursor..cursor), rgb(0xf5f5f5)))
                }
            });
            if active {
                take_focus(f, &request_focus, focus.as_ref(), &entity, w, cx);
                *live.borrow_mut() = Some(Layout {
                    field: f,
                    shape: Shape::Line(Rc::new(layout.clone())),
                });
                if let Some(handle) = &focus {
                    w.handle_input(handle, gpui::ElementInputHandler::new(bounds, entity.clone()), cx)
                }
            }
            *draw.borrow_mut() = Some(layout);
        },
    )
    .w_full()
    .h(px(24.));
    let node = div().id(id).aria_label(label.to_owned()).tab_index(0);
    let node = match (auth.is_some(), f) {
        (true, Field::Email) => auth_semantics::input(node, AuthFieldKind::Email),
        (true, Field::Password) => auth_semantics::input(node, AuthFieldKind::Password),
        _ => node,
    };
    node.when_some(input_handle, |b, h| b.reach_with(field_name(f), &h, cx))
        .cursor_text()
        .w_full()
        .when(auth.is_none(), |s| {
            s.max_w(px(440.))
                .px_4()
                .py_3()
                .bg(rgb(shell::colors(a).background_elevated.to_rgb_u32()))
                .rounded(px(12.))
                .border_1()
                .border_color(rgb(if active { 0xf5f5f5 } else { 0x3c3c3c }))
        })
        .when_some(auth, |s, scale| {
            s.max_w_full()
                .h_full()
                .flex()
                .items_center()
                .text_size(px(17.28 * scale))
                .line_height(px(23.76 * scale))
                .text_color(rgb(0xf5f7f8))
        })
        .overflow_hidden()
        .child(line)
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |v, e: &gpui::MouseDownEvent, w, cx| {
                let new = mouse.borrow().as_ref().map_or(0, |l| l.index(e.position));
                let fields = &mut v.app().fields;
                if fields.focus != Some(f) {
                    fields.focus_on(f)
                }
                fields.press(f, new, e.modifiers.shift, e.click_count);
                if let Some(h) = v.app().input_handles.as_ref().and_then(|i| i.handle(f)) {
                    h.focus(w, cx)
                } else {
                    v.focus.focus(w, cx)
                }
                cx.notify()
            }),
        )
        .on_mouse_move(cx.listener(move |v, e: &gpui::MouseMoveEvent, _, cx| {
            if e.pressed_button == Some(MouseButton::Left)
                && v.app().fields.focus == Some(f)
                && let Some(i) = local.borrow().as_ref().map(|l| l.index(e.position))
            {
                v.app().fields.pointer(f, i, true);
                cx.notify()
            }
        }))
}
