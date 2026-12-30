//! Home-owned nested scroll adapter. Keeps native row clipping/layout and handles.
use super::drag_scroll::Mover;
use super::home_scroll_router::{Phase, Router};
use gpui::{
    App, Div, ElementId, ScrollDelta, ScrollEvent, ScrollHandle, Stateful, TouchPhase, Window, div,
    prelude::*, px,
};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
    time::Instant,
};

const MAX_SHELVES: usize = 128;
/// `nuvioShelfHoverOverdraw`: room above and below the cards for one that grows under the pointer.
const OVERDRAW: f32 = 14.;

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum ShelfKey {
    Catalog {
        provider: String,
        kind: String,
        id: String,
    },
    ContinueWatching,
    Upcoming,
    Collection(String),
}

struct Entry {
    handle: ScrollHandle,
    mover: Mover,
    used: u64,
}

/// Create with each Home instance. Call reset when the profile/session or Home
/// generation is replaced. Do not retain across a revoked profile.
pub struct HomeScroll {
    entries: RefCell<HashMap<ShelfKey, Entry>>,
    clock: Cell<u64>,
    generation: Rc<Cell<u64>>,
    router: Rc<RefCell<Router>>,
    started: Instant,
}
impl Default for HomeScroll {
    fn default() -> Self {
        Self {
            entries: Default::default(),
            clock: Cell::new(0),
            generation: Default::default(),
            router: Default::default(),
            started: Instant::now(),
        }
    }
}
impl HomeScroll {
    pub fn reset(&self) {
        self.entries.borrow_mut().clear();
        self.clock.set(0);
        self.generation.set(self.generation.get().wrapping_add(1));
        *self.router.borrow_mut() = Router::default();
    }

    /// Keep a distinct native handle per stable logical shelf; bounded LRU.
    pub fn handle(&self, key: ShelfKey) -> ScrollHandle {
        self.row(key).0
    }

    fn row(&self, key: ShelfKey) -> (ScrollHandle, Mover) {
        let mut entries = self.entries.borrow_mut();
        let used = self.clock.get().saturating_add(1);
        self.clock.set(used);
        if let Some(old) = entries.get_mut(&key) {
            old.used = used;
            return (old.handle.clone(), old.mover.clone());
        }
        if entries.len() >= MAX_SHELVES
            && let Some(victim) = entries
                .iter()
                .min_by_key(|(_, entry)| entry.used)
                .map(|(key, _)| key.clone())
        {
            entries.remove(&victim);
        }
        let (handle, mover) = (ScrollHandle::new(), Mover::default());
        entries.insert(
            key,
            Entry {
                handle: handle.clone(),
                mover: mover.clone(),
                used,
            },
        );
        (handle, mover)
    }

    /// Call from existing page on_scroll (after ordinary bubbling). This
    /// keeps vertical-wheel history even when the pointer entered a shelf
    /// from a non-shelf page region. No routing/offset changes here.
    pub fn observe_page_scroll(&self, event: &ScrollEvent) {
        if let ScrollDelta::Lines(d) = event.delta
            && d.x == 0.
            && d.y != 0.
            && event.touch_phase == TouchPhase::Moved
        {
            self.router.borrow_mut().route(
                0.,
                d.y,
                false,
                event.modifiers.shift,
                Phase::Moved,
                self.started.elapsed().as_millis() as u64,
            );
        }
    }

    /// Wrap the existing *unidentified* row containing all cards, gaps,
    /// padding and ordinary interactions. Move its old local scroll id here.
    /// The inner row owns mixed/ambiguous wheel events BEFORE the parent
    /// native listeners. Unambiguous ordinary vertical wheel bubbles intact.
    /// on_manual_scroll should preserve the existing Home page side-effects
    /// (cancel pending continue hold, notify). It also runs when a held pointer
    /// starts to drag the row. The row pads its own content by `pad`, so that it
    /// scrolls up to the window's edge, and `surface` colors its two arrows.
    #[allow(clippy::too_many_arguments)]
    pub fn shelf(
        &self,
        id: impl Into<ElementId>,
        key: ShelfKey,
        contents: Div,
        parent: &ScrollHandle,
        pad: f32,
        surface: u32,
        on_manual_scroll: impl Fn(&ScrollEvent, &mut Window, &mut App) + 'static,
    ) -> Stateful<Div> {
        let (shelf, mover) = self.row(key);
        let on_manual_scroll = Rc::new(on_manual_scroll);
        let on_drag = on_manual_scroll.clone();
        let id = id.into();
        let group = gpui::SharedString::from(format!("{id:?}"));
        let arrows = mover.arrows(&shelf, group.clone(), pad, surface);
        let area = mover.area(&shelf, gpui::Axis::Horizontal, move |window, cx| {
            on_drag(&ScrollEvent::default(), window, cx)
        });
        let shelf_event = shelf.clone();
        let parent = parent.clone();
        let router = self.router.clone();
        let generation = self.generation.clone();
        let drawn_generation = generation.get();
        let started = self.started;
        let inside = contents
            .flex_none()
            .min_w_full()
            .id("home-scroll-content")
            .on_scroll(move |event, w, cx| {
                if generation.get() != drawn_generation {
                    cx.stop_propagation();
                    return;
                }
                let precise = event.delta.precise();
                let raw = match event.delta {
                    ScrollDelta::Lines(d) => (d.x, d.y),
                    ScrollDelta::Pixels(d) => (d.x.into(), d.y.into()),
                };
                let phase = match event.touch_phase {
                    TouchPhase::Started => Phase::Started,
                    TouchPhase::Moved => Phase::Moved,
                    TouchPhase::Ended => Phase::Ended,
                    TouchPhase::Cancelled => Phase::Cancelled,
                };
                let (x, y) = router.borrow_mut().route(
                    raw.0,
                    raw.1,
                    precise,
                    event.modifiers.shift,
                    phase,
                    started.elapsed().as_millis() as u64,
                );
                // Axis-pure Windows/legacy vertical wheel needs no custom dispatch.
                // Both native surfaces are restricted to their respective axes,
                // so the original page listener still receives it exactly once.
                if !precise && phase == Phase::Moved && raw.0 == 0. && raw.1 != 0. && x == 0. && y == raw.1 {
                    return;
                }
                let scale = if precise { 1. } else { f32::from(w.line_height()) };
                let mut a = shelf_event.offset();
                let mut b = parent.offset();
                a.x = (a.x + px(x * scale)).clamp(-shelf_event.max_offset().x, px(0.));
                b.y = (b.y + px(y * scale)).clamp(-parent.max_offset().y, px(0.));
                shelf_event.set_offset(a);
                parent.set_offset(b);
                cx.stop_propagation();
                on_manual_scroll(event, w, cx);
                w.refresh();
            });
        div()
            .id(id)
            .group(group)
            .relative()
            .w_full()
            .min_w_0()
            .flex_none()
            .my(px(-OVERDRAW))
            .child(area)
            .child(
                div()
                    .id("home-scroll-row")
                    .w_full()
                    .min_w_0()
                    .py(px(OVERDRAW))
                    .flex()
                    .overflow_x_scroll()
                    .restrict_scroll_to_axis()
                    .track_scroll(&shelf)
                    .child(inside),
            )
            .children(arrows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::point;
    #[test]
    fn bounded_lru_and_session_reset() {
        let h = HomeScroll::default();
        for n in 0..MAX_SHELVES {
            h.handle(ShelfKey::Collection(n.to_string()))
                .set_offset(point(px(-(n as f32) - 1.), px(0.)));
        }
        let keep = h.handle(ShelfKey::Collection("0".into()));
        h.handle(ShelfKey::Collection("new".into()));
        assert_eq!(h.entries.borrow().len(), MAX_SHELVES);
        assert!(h.entries.borrow().contains_key(&ShelfKey::Collection("0".into())));
        assert!(!h.entries.borrow().contains_key(&ShelfKey::Collection("1".into())));
        assert_eq!(keep.offset().x, px(-1.));
        let generation = h.generation.get();
        h.reset();
        assert_eq!(h.entries.borrow().len(), 0);
        assert_ne!(h.generation.get(), generation);
        assert_eq!(h.handle(ShelfKey::Collection("0".into())).offset().x, px(0.));
    }
}
