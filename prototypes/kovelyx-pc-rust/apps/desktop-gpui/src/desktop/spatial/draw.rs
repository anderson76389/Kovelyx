//! What says, while it is drawn, that it can be reached, that it scrolls or that it is a dialog.
use super::*;

fn current(cx: &App) -> Option<Spatial> {
    cx.try_global::<Current>().map(|current| current.0.clone())
}

/// A row that scrolls sideways was drawn.
pub(in crate::desktop) fn note_row(handle: &ScrollHandle, cx: &App) {
    note_area(Pane::Row(handle.clone()), handle.bounds(), cx);
}
/// A page or a list that scrolls was drawn.
pub(in crate::desktop) fn note_page(target: &Target, cx: &App) {
    note_area(Pane::Page(target.clone()), target.view(), cx);
}
fn note_area(pane: Pane, view: Bounds<Pixels>, cx: &App) {
    if let Some(spatial) = current(cx) {
        let view = view.into();
        spatial.0.borrow_mut().areas.push(Area { pane, view });
    }
}
/// In a scroll container that has neither arrows nor a bar.
fn noted(handle: ScrollHandle, axis: Axis) -> gpui::Canvas<()> {
    let note = move |_, (), _: &mut Window, cx: &mut App| match axis {
        Axis::Horizontal => note_row(&handle, cx),
        Axis::Vertical => note_page(&Target::from(&handle), cx),
    };
    canvas(|_, _, _| (), note).absolute().size_0()
}

/// In a shelf with its title, which comes into view as a whole.
pub(in crate::desktop) fn shelf() -> gpui::Canvas<()> {
    canvas(
        |_, _, _| (),
        |bounds, (), _, cx| {
            if let Some(spatial) = current(cx) {
                spatial.0.borrow_mut().shelves.push(bounds.into());
            }
        },
    )
    .absolute()
    .inset_0()
}

/// Goes before a dialog: what was drawn until here is out of reach.
fn fence() -> gpui::Canvas<()> {
    canvas(
        |_, _, _| (),
        |_, (), _, cx| {
            if let Some(spatial) = current(cx) {
                let mut state = spatial.0.borrow_mut();
                state.fence = Some(Fence {
                    stops: state.stops.len(),
                    areas: state.areas.len(),
                });
            }
        },
    )
    .absolute()
    .size_0()
}
/// An overlay with what has to go before it.
pub(in crate::desktop) fn modal<E: IntoElement>(
    overlay: impl IntoIterator<Item = E>,
) -> impl Iterator<Item = gpui::AnyElement> {
    let with_fence = |overlay: E| [fence().into_any_element(), overlay.into_any_element()];
    overlay.into_iter().flat_map(with_fence)
}

/// Tab, the arrows and the gamepad lead to it.
pub(in crate::desktop) trait Reach: Sized {
    fn reach(self, cx: &App) -> Self {
        self.reach_in(Place::Page, cx)
    }
    fn reach_in(self, place: Place, cx: &App) -> Self;
    /// With a focus of its own.
    fn reach_with(self, name: String, focus: &FocusHandle, cx: &App) -> Self {
        self.reach_as(name, focus, Place::Page, cx)
    }
    fn reach_as(self, name: String, focus: &FocusHandle, place: Place, cx: &App) -> Self;
    /// This scrolls, to what the focus moves to as well. It keeps its place while it is drawn. A row
    /// follows a held pointer, too.
    fn steer(self, axis: Axis, cx: &App) -> Self;
    /// The same for a row whose place is kept elsewhere.
    fn drag_by(self, handle: &ScrollHandle, mover: &Mover) -> Self;
    fn steer_by(self, handle: &ScrollHandle, axis: Axis) -> Self;
}
impl Reach for Stateful<Div> {
    fn reach_in(mut self, place: Place, cx: &App) -> Self {
        let (Some(spatial), Some(id)) = (current(cx), self.interactivity().element_id.clone()) else {
            return self.tab_index(0);
        };
        let nth = {
            let mut state = spatial.0.borrow_mut();
            let nth = state.repeated.entry(id.clone()).or_default();
            *nth += 1;
            *nth
        };
        let ordinal = ordinal(&id);
        let key = Key::Drawn(id, nth);
        let focus = spatial.hold(&key, cx);
        self.track_focus(&focus)
            .child(spatial.note(key, focus, place, ordinal))
    }
    fn reach_as(self, name: String, focus: &FocusHandle, place: Place, cx: &App) -> Self {
        let this = self.track_focus(focus);
        match current(cx) {
            Some(spatial) => this.child(spatial.note(Key::Named(name), focus.clone(), place, None)),
            None => this,
        }
    }
    fn steer(mut self, axis: Axis, cx: &App) -> Self {
        let (Some(spatial), Some(id)) = (current(cx), self.interactivity().element_id.clone()) else {
            return self;
        };
        let (handle, mover) = {
            let mut state = spatial.0.borrow_mut();
            let epoch = state.epoch;
            let (handle, mover, seen) = state.steered.entry(id).or_default();
            *seen = epoch;
            (handle.clone(), mover.clone())
        };
        match axis {
            Axis::Horizontal => self.drag_by(&handle, &mover),
            Axis::Vertical => self.steer_by(&handle, axis),
        }
    }
    fn drag_by(self, handle: &ScrollHandle, mover: &Mover) -> Self {
        self.track_scroll(handle).child(mover.inside(handle))
    }
    fn steer_by(self, handle: &ScrollHandle, axis: Axis) -> Self {
        self.track_scroll(handle).child(noted(handle.clone(), axis))
    }
}
/// The name a text field is reached under.
pub(in crate::desktop) fn field_name(field: Field) -> String {
    format!("field:{field:?}")
}
/// Its place in a row, for what has a numbered id.
fn ordinal(id: &ElementId) -> Option<u64> {
    match id {
        ElementId::NamedInteger(_, n) | ElementId::Integer(n) => Some(*n),
        _ => None,
    }
}

pub(in crate::desktop) fn target(
    view: Stateful<Div>,
    id: String,
    a: &Desktop,
    cx: &Context<Player>,
    action: impl Fn(&mut Player, &mut Context<Player>) + 'static,
) -> Stateful<Div> {
    framed(view, id, Place::Page, a, cx, action)
}
pub(in crate::desktop) fn framed(
    view: Stateful<Div>,
    id: String,
    place: Place,
    a: &Desktop,
    cx: &Context<Player>,
    action: impl Fn(&mut Player, &mut Context<Player>) + 'static,
) -> Stateful<Div> {
    let ring = super::shell::colors(a).focus_ring.to_rgb_u32();
    place_target(view, id, place, a, cx, action).focus_visible(|s| s.border_2().border_color(rgb(ring)))
}

/// A target that shows its focus itself, with `Spatial::ring` around a part of it.
pub(in crate::desktop) fn bare_target(
    view: Stateful<Div>,
    id: String,
    a: &Desktop,
    cx: &Context<Player>,
    action: impl Fn(&mut Player, &mut Context<Player>) + 'static,
) -> Stateful<Div> {
    place_target(view, id, Place::Page, a, cx, action)
}
pub(in crate::desktop) fn place_target(
    mut view: Stateful<Div>,
    id: String,
    place: Place,
    a: &Desktop,
    cx: &Context<Player>,
    action: impl Fn(&mut Player, &mut Context<Player>) + 'static,
) -> Stateful<Div> {
    let ordinal = view.interactivity().element_id.as_ref().and_then(ordinal);
    let key = Key::Named(id);
    let focus = a.spatial.hold(&key, cx);
    view.relative()
        .track_focus(&focus)
        .on_key_down(cx.listener(move |v, event: &KeyDownEvent, _, cx| {
            let mods = event.keystroke.modifiers;
            let plain = !mods.platform && !mods.control && !mods.alt && !mods.shift;
            if !event.is_held && plain && event.keystroke.key == "enter" {
                cx.stop_propagation();
                action(v, cx);
            }
        }))
        .child(a.spatial.note(key, focus, place, ordinal))
}
