//! The bar under a row that tells where in it one is, and moves it (`DesktopHorizontalScrollbar`).
use super::{Desktop, shell};
use gpui::{
    App, Bounds, CursorStyle, ElementId, HitboxBehavior, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, Rgba, ScrollHandle, Window, canvas, fill, point, prelude::*, px, rgb, size,
};

const THICKNESS: f32 = 6.;
const SHORTEST: f32 = 48.;
const MUTED: u32 = 0x969ca3;

/// Where the thumb begins on a track and how long it is, for a row that shows `view` of itself and is
/// this far along of `most`.
fn thumb(at: f32, most: f32, view: f32, track: f32) -> Option<(f32, f32)> {
    (most > 0. && track > 0.).then(|| {
        let length = (track * view / (view + most)).clamp(SHORTEST.min(track), track);
        ((track - length) * (at / most).clamp(0., 1.), length)
    })
}
/// How far along the row is with its thumb there.
fn along(left: f32, length: f32, most: f32, track: f32) -> f32 {
    let room = track - length;
    if room <= 0. {
        return 0.;
    }
    (left / room).clamp(0., 1.) * most
}

#[derive(Default)]
struct State {
    hovered: bool,
    /// Where the pointer and the thumb were when the drag began.
    drag: Option<(f32, f32)>,
}

#[derive(IntoElement)]
pub(super) struct RowBar {
    id: ElementId,
    row: ScrollHandle,
    accent: u32,
}
pub(super) fn under(id: impl Into<ElementId>, row: &ScrollHandle, a: &Desktop) -> RowBar {
    RowBar {
        id: id.into(),
        row: row.clone(),
        accent: shell::colors(a).secondary.to_rgb_u32(),
    }
}

impl RenderOnce for RowBar {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(self.id, cx, |_, _| State::default());
        let (row, accent) = (self.row, self.accent);
        canvas(
            |track: Bounds<Pixels>, window, _| {
                window.insert_hitbox(track, HitboxBehavior::BlockMouseExceptScroll)
            },
            move |track, hitbox, window, cx| {
                let (from, width) = (f32::from(track.left()), f32::from(track.size.width));
                let place = move |row: &ScrollHandle| {
                    let view = f32::from(row.bounds().size.width);
                    thumb(
                        -f32::from(row.offset().x),
                        f32::from(row.max_offset().x),
                        view,
                        width,
                    )
                };
                let Some((left, length)) = place(&row) else { return };
                let (hovered, dragged) = {
                    let state = state.read(cx);
                    (state.hovered, state.drag.is_some())
                };
                let (color, share) = if hovered || dragged {
                    (accent, 0.78)
                } else {
                    (MUTED, 0.34)
                };
                let bounds = Bounds {
                    origin: point(track.left() + px(left), track.top()),
                    size: size(px(length), track.size.height),
                };
                let color = Rgba {
                    a: share,
                    ..rgb(color)
                };
                window.paint_quad(fill(bounds, color).corner_radii(px(THICKNESS / 2.)));
                window.set_cursor_style(CursorStyle::PointingHand, &hitbox);
                let view = window.current_view();

                let to = move |row: &ScrollHandle, left: f32, length: f32| {
                    let at = along(left, length, f32::from(row.max_offset().x), width);
                    row.set_offset(point(px(-at), row.offset().y));
                };
                let (held, moved, over) = (state.clone(), row.clone(), hitbox.clone());
                window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                    if !phase.bubble() || event.button != MouseButton::Left || !over.is_hovered(window) {
                        return;
                    }
                    window.prevent_default();
                    cx.stop_propagation();
                    let press = f32::from(event.position.x) - from;
                    let Some((mut left, length)) = place(&moved) else {
                        return;
                    };
                    if !(left..=left + length).contains(&press) {
                        to(&moved, press - length / 2., length);
                        left = place(&moved).map_or(left, |(left, _)| left);
                    }
                    held.update(cx, |state, _| state.drag = Some((press, left)));
                    cx.notify(view);
                });
                let (held, moved, over) = (state.clone(), row.clone(), hitbox);
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if !phase.bubble() {
                        return;
                    }
                    let drag = held.read(cx).drag;
                    let pressed = event.pressed_button == Some(MouseButton::Left);
                    if let Some((press, left)) = drag.filter(|_| pressed) {
                        if let Some((_, length)) = place(&moved) {
                            to(&moved, left + f32::from(event.position.x) - from - press, length);
                        }
                        cx.stop_propagation();
                        cx.notify(view);
                        return;
                    }
                    let hovered = over.is_hovered(window);
                    let state = held.read(cx);
                    if state.hovered != hovered || state.drag.is_some() {
                        held.update(cx, |state, _| {
                            state.hovered = hovered;
                            state.drag = None;
                        });
                        cx.notify(view);
                    }
                });
                window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                    if phase.capture()
                        && event.button == MouseButton::Left
                        && state.update(cx, |state, _| state.drag.take()).is_some()
                    {
                        cx.stop_propagation();
                        cx.notify(view);
                    }
                });
            },
        )
        .w_full()
        .h(px(THICKNESS))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_thumb_is_the_shown_part_of_the_row_and_moves_it() {
        assert_eq!(thumb(0., 0., 1000., 1000.), None);
        assert_eq!(thumb(0., 3000., 1000., 1000.), Some((0., 250.)));
        assert_eq!(thumb(3000., 3000., 1000., 1000.), Some((750., 250.)));
        assert_eq!(along(375., 250., 3000., 1000.), 1500.);
        assert_eq!(along(5000., 250., 3000., 1000.), 3000.);
        // A long row keeps a thumb that can be held.
        assert_eq!(thumb(0., 100_000., 1000., 1000.).unwrap().1, SHORTEST);
    }
}
