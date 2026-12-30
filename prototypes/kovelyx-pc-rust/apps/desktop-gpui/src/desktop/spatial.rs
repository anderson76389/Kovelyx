//! Arrow keys and the gamepad move the focus by where things are on screen, as
//! `desktopSpatialNav.ts` does after `ControllerFocusEngine.kt`.
//!
//! Whatever can be reached says so while it is drawn, with [`Reach`] or [`target`]; so do the rows
//! and pages that scroll, and a dialog, which keeps the focus to what is drawn after it. An arrow
//! then picks from what the last frame showed, scrolls to it and gives it GPUI's own focus.
use super::{drag_scroll::Mover, scrollbar::Target, *};
use gpui::{
    App, Axis, Bounds, Div, ElementId, FocusHandle, MouseDownEvent, MouseMoveEvent, Pixels, ScrollEvent,
    ScrollHandle, Stateful, canvas, point, px, rgb,
};
use std::{
    cell::RefCell,
    collections::{HashMap, VecDeque},
    rc::Rc,
};

mod draw;
mod engine;
pub(super) mod hints;
mod input;
pub(super) use draw::*;
use engine::{Item, Rect, Strip};
pub(super) use input::Pad;

/// `rowState.animateScrollBy(delta, tween(170, easing = SnappyEaseOut))`.
const ROW_GLIDE: Duration = Duration::from_millis(170);
/// `HOME_ROW_REVEAL_DURATION_MS`.
const PAGE_GLIDE: Duration = Duration::from_millis(200);
/// `scrollPage` of the triggers.
const TRIGGER_GLIDE: Duration = Duration::from_millis(220);
const TRIGGER: f32 = 520.;
/// A page that opens while the arrows are used shows where they begin after this long.
const SETTLE: Duration = Duration::from_millis(180);
/// How long a page that is returned to may take to show what had the focus.
const RETURN: Duration = Duration::from_millis(1_500);

fn snappy(x: f32) -> f32 {
    motion::bezier(0.16, 1., 0.3, 1., x)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Direction {
    Up,
    Down,
    Left,
    Right,
}
impl Direction {
    pub(super) fn key(self) -> &'static str {
        match self {
            Self::Up => "up",
            Self::Down => "down",
            Self::Left => "left",
            Self::Right => "right",
        }
    }
    fn parse(key: &str) -> Option<Self> {
        Some(match key {
            "up" => Self::Up,
            "down" => Self::Down,
            "left" => Self::Left,
            "right" => Self::Right,
            _ => return None,
        })
    }
    fn is_upright(self) -> bool {
        matches!(self, Self::Up | Self::Down)
    }
}

/// What part of the window something belongs to.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum Place {
    #[default]
    Page,
    /// Tab leads to it and the arrows do not (`data-nav-skip`).
    Aside,
    /// The sidebar or the top bar, with the tab that is open.
    Rail { chosen: bool },
    /// The categories beside a page of Settings: one column, which leads on to that page.
    Column,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Key {
    Named(String),
    /// By its id, and how many had the same one before it in the frame.
    Drawn(ElementId, u32),
}

#[derive(Clone)]
struct Stop {
    key: Key,
    focus: FocusHandle,
    rect: Rect,
    /// Part of it is on screen.
    shown: bool,
    place: Place,
    /// Its place in its row, when its id tells.
    ordinal: Option<u64>,
}
impl Stop {
    fn on_rail(&self) -> bool {
        matches!(self.place, Place::Rail { .. })
    }
}

#[derive(Clone)]
enum Pane {
    Row(ScrollHandle),
    Page(Target),
}
impl Pane {
    fn at(&self) -> f32 {
        match self {
            Self::Row(handle) => -f32::from(handle.offset().x),
            Self::Page(target) => target.scrolled(),
        }
    }
    fn most(&self) -> f32 {
        match self {
            Self::Row(handle) => f32::from(handle.max_offset().x).max(0.),
            Self::Page(target) => target.most(),
        }
    }
    fn go(&self, to: f32) {
        match self {
            Self::Row(handle) => handle.set_offset(point(px(-to.clamp(0., self.most())), handle.offset().y)),
            Self::Page(target) => target.scroll_to(to),
        }
    }
    fn is_row(&self) -> bool {
        matches!(self, Self::Row(_))
    }
    fn is_lazy(&self) -> bool {
        matches!(self, Self::Page(target) if target.is_lazy())
    }
}

#[derive(Clone)]
struct Area {
    pane: Pane,
    view: Rect,
}

/// Where a list is on screen, which tells it from the others.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct List(Rect);
impl List {
    /// How much of its content it shows.
    pub(super) fn shows(&self, row: bool) -> f32 {
        let List(view) = self;
        if row {
            view.right - view.left
        } else {
            view.bottom - view.top
        }
    }
}

struct Glide {
    pane: Pane,
    from: f32,
    to: f32,
    since: Instant,
    length: Duration,
    curve: fn(f32) -> f32,
}

/// What waits for a list that is still scrolling.
enum Then {
    /// On from this item, which moved along with its list.
    Step(Direction, Item, Option<Key>),
    /// `spatialTriggerPage`: the first or the last item on screen.
    Edge { up: bool },
}

/// How a page scrolls to what gets the focus.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Follow {
    /// The row it is in comes to the middle.
    #[default]
    Middle,
    /// `data-compose-route`: only as far as needed.
    Edge,
}

/// Where the parts behind a dialog end.
#[derive(Clone, Copy, PartialEq)]
struct Fence {
    stops: usize,
    areas: usize,
}

#[derive(Default)]
struct State {
    epoch: u64,
    scope: String,
    follow: Follow,
    home: bool,
    /// The categories of Settings are on the right.
    rtl: bool,
    /// The page itself, which takes the keys while nothing on it has the focus.
    root: Option<FocusHandle>,
    held: HashMap<Key, (FocusHandle, u64)>,
    steered: HashMap<ElementId, (ScrollHandle, Mover, u64)>,
    repeated: HashMap<ElementId, u32>,
    stops: Vec<Stop>,
    areas: Vec<Area>,
    /// Whole shelves with their titles.
    shelves: Vec<Rect>,
    fence: Option<Fence>,
    /// What had the focus on the pages before.
    before: VecDeque<(String, Key)>,
    restore: Option<(Key, Instant)>,
    /// It was asked to go there, so it leaves what has the focus now.
    asked: bool,
    seed: Option<Instant>,
    /// Last focused first, for the rows they are in.
    recent: VecDeque<Key>,
    content: Option<Key>,
    rail: Option<Key>,
    /// What had the focus in the last frame without a dialog.
    chosen: Option<Key>,
    fenced: bool,
    glides: Vec<Glide>,
    then: Option<Then>,
    /// `isNavigationActive`: the arrows were used last, not the pointer.
    moving: bool,
    /// `isControllerActive`.
    pad: bool,
    pointer: Option<gpui::Point<Pixels>>,
}

#[derive(Default, Clone)]
pub(super) struct Spatial(Rc<RefCell<State>>);

/// The one the page being drawn belongs to.
struct Current(Spatial);
impl gpui::Global for Current {}

enum Plan {
    Focus(Stop),
    /// The first one on a page, which does not scroll for it.
    Enter(Stop),
    /// The list goes on by this much first.
    Turn(Pane, f32, Item),
    Stay,
    Nothing,
}

impl State {
    /// What an arrow can lead to: with a dialog open, only what is in it.
    fn open(&self) -> (&[Stop], &[Area]) {
        let from = self.fence.unwrap_or(Fence { stops: 0, areas: 0 });
        (&self.stops[from.stops..], &self.areas[from.areas..])
    }

    /// The row an item is in: one at its height that scrolls sideways.
    fn row(&self, stop: &Stop, areas: &[Area]) -> Option<usize> {
        if stop.place != Place::Page {
            return None;
        }
        let (_, y) = stop.rect.center();
        areas.iter().position(|area| {
            let view = area.view;
            // The edge can cut off most of a card, which is the next one all the same.
            let inside = stop.rect.left < view.right && stop.rect.right > view.left;
            area.pane.is_row() && (view.top..view.bottom).contains(&y) && (!stop.shown || inside)
        })
    }

    /// The list that scrolls an item up and down: the narrowest at its place, or at that of its row,
    /// which can have the card far beyond the window's edge.
    fn page<'a>(&self, rect: Rect, row: Option<usize>, areas: &'a [Area]) -> Option<&'a Area> {
        let row = row.and_then(|row| areas.get(row));
        let (x, _) = row.map_or(rect, |row| row.view).center();
        areas
            .iter()
            .filter(|area| !area.pane.is_row() && (area.view.left..area.view.right).contains(&x))
            .min_by(|a, b| a.view.width().total_cmp(&b.view.width()))
    }

    /// Whether the middle of an item is out of sight, above or below what its page shows.
    fn is_cut(&self, stop: &Stop) -> bool {
        let (_, areas) = self.open();
        let page = self.page(stop.rect, self.row(stop, areas), areas);
        let (_, y) = stop.rect.center();
        !stop.on_rail() && page.is_some_and(|page| !(page.view.top..page.view.bottom).contains(&y))
    }

    fn items(&self) -> Vec<(Stop, Item)> {
        let (stops, areas) = self.open();
        let mut items: Vec<(Stop, Item)> = stops
            .iter()
            .filter(|stop| stop.rect.width() >= 2. && stop.rect.height() >= 2.)
            .filter(|stop| stop.place != Place::Aside)
            .filter_map(|stop| {
                let row = self.row(stop, areas);
                let there = stop.shown || row.is_some() || self.page(stop.rect, row, areas).is_some();
                let item = Item {
                    rect: stop.rect,
                    row,
                    ordinal: stop.ordinal.unwrap_or(0),
                };
                there.then(|| (stop.clone(), item))
            })
            .collect();
        // What has no number of its own is counted.
        let places: Vec<(Option<usize>, f32)> =
            items.iter().map(|(_, item)| (item.row, item.rect.left)).collect();
        for (stop, item) in &mut items {
            if stop.ordinal.is_none() && item.row.is_some() {
                let before = |(row, left): &&(Option<usize>, f32)| *row == item.row && *left < item.rect.left;
                item.ordinal = places.iter().filter(before).count() as u64;
            }
        }
        items
    }

    /// Where the keyboard starts on a page. On Home that is a row, not the banner.
    fn entry(&self, items: &[(Stop, Item)]) -> Option<Stop> {
        let modal = self.fence.is_some();
        let page: Vec<_> = items
            .iter()
            .filter(|(stop, _)| modal || !stop.on_rail())
            .collect();
        if page.is_empty() {
            return items.first().map(|(stop, _)| stop.clone());
        }
        let on_screen: Vec<_> = page.iter().filter(|(stop, _)| stop.shown).copied().collect();
        let mut pool = if on_screen.is_empty() { page } else { on_screen };
        if self.home && !modal && pool.iter().any(|(_, item)| item.row.is_some()) {
            pool.retain(|(_, item)| item.row.is_some());
        }
        let places: Vec<Item> = pool.iter().map(|(_, item)| *item).collect();
        engine::first(&places).map(|n| pool[n].0.clone())
    }

    /// `navigationEntry`: the open tab, else the one nearest along `across`.
    fn rail_entry(&self, near: Option<Rect>, across: bool) -> Option<Stop> {
        let rail = || self.stops.iter().filter(|stop| stop.on_rail() && stop.shown);
        if let Some(open) = rail().find(|stop| stop.place == Place::Rail { chosen: true }) {
            return Some(open.clone());
        }
        let Some(near) = near else {
            return rail().next().cloned();
        };
        let along = |rect: Rect| {
            let (x, y) = rect.center();
            if across { x } else { y }
        };
        let far = |stop: &Stop| (along(stop.rect) - along(near)).abs();
        rail().min_by(|a, b| far(a).total_cmp(&far(b))).cloned()
    }

    /// `contentEntryFromNavigation`: what had the focus last, else the first on top.
    fn content_entry(&self, items: &[(Stop, Item)]) -> Option<Stop> {
        let page = || items.iter().map(|(stop, _)| stop).filter(|stop| !stop.on_rail());
        let first = || {
            page().min_by(|a, b| {
                let (a, b) = (a.rect, b.rect);
                a.top.total_cmp(&b.top).then(a.left.total_cmp(&b.left))
            })
        };
        let last = page().find(|stop| Some(&stop.key) == self.content.as_ref());
        last.or_else(first).cloned()
    }

    /// `spatialNavigate`, from `current` or else from where an item was.
    fn plan(&self, way: Direction, current: Option<&Key>, was: Option<Item>) -> Plan {
        let items = self.items();
        let here = items.iter().find(|(stop, _)| Some(&stop.key) == current);
        let aside = || {
            let mut stops = self.open().0.iter();
            let stop = stops.find(|stop| Some(&stop.key) == current)?;
            let (rect, row, ordinal) = (stop.rect, None, 0);
            Some(Item { rect, row, ordinal })
        };
        let (place, from) = match (here, was.or_else(aside)) {
            (Some((stop, item)), _) => (stop.place, *item),
            (None, Some(from)) => (Place::Page, from),
            (None, None) => return self.entry(&items).map_or(Plan::Nothing, Plan::Enter),
        };
        let modal = self.fence.is_some();
        let pick = |keep: &dyn Fn(&Stop) -> bool| -> Option<Stop> {
            let pool: Vec<&(Stop, Item)> = items
                .iter()
                .filter(|(stop, _)| Some(&stop.key) != current && keep(stop))
                .collect();
            let places: Vec<Item> = pool.iter().map(|(_, item)| *item).collect();
            let n = match way {
                Direction::Left => engine::sideways(from, &places, false),
                Direction::Right => engine::sideways(from, &places, true),
                Direction::Up | Direction::Down => {
                    engine::upright(from, &places, way == Direction::Down, |row| {
                        self.recent.iter().find_map(|key| {
                            pool.iter()
                                .position(|(stop, item)| item.row == Some(row) && stop.key == *key)
                        })
                    })
                }
            }?;
            Some(pool[n].0.clone())
        };

        if !modal && matches!(place, Place::Rail { .. }) {
            if let Some(next) = pick(&|stop| stop.on_rail()) {
                return Plan::Focus(next);
            }
            // The tabs are under one another in the sidebar, side by side in the top bar.
            let mut rail = items.iter().filter(|(stop, _)| stop.on_rail());
            let left = rail.next().map_or(0., |(stop, _)| stop.rect.left);
            let side = rail.all(|(stop, _)| (stop.rect.left - left).abs() < 40.);
            if way == Direction::Down || way == Direction::Right && side {
                return self.content_entry(&items).map_or(Plan::Stay, Plan::Enter);
            }
            return Plan::Stay;
        }
        if place == Place::Column {
            if way.is_upright() {
                return pick(&|stop| stop.place == Place::Column).map_or(Plan::Stay, Plan::Focus);
            }
            let mut page = items.iter().map(|(stop, _)| stop);
            let on = if self.rtl {
                Direction::Left
            } else {
                Direction::Right
            };
            if way == on
                && let Some(first) = page.find(|stop| stop.place == Place::Page)
            {
                return Plan::Focus(first.clone());
            }
        }
        // The categories beside a page are not above or below what is on it.
        let beside = way.is_upright();
        if let Some(next) = pick(&|stop| modal || !stop.on_rail() && !(beside && stop.place == Place::Column))
        {
            return Plan::Focus(next);
        }
        let (_, areas) = self.open();
        if way.is_upright() {
            let down = way == Direction::Down;
            let page = self.page(from.rect, from.row, areas);
            let at = page.map_or(0., |page| page.pane.at());
            if !down && !modal && at <= 0. {
                let rail = self.rail_entry(Some(from.rect), true);
                return rail.map_or(Plan::Nothing, Plan::Focus);
            }
            // A list that draws only what is on screen has the next line ready a little later.
            if let Some(page) = page.filter(|page| page.pane.is_lazy())
                && (down && at < page.pane.most() - 1. || !down && at > 0.)
            {
                let by = from.rect.height() + 32.;
                return Plan::Turn(page.pane.clone(), if down { by } else { -by }, from);
            }
            return Plan::Nothing;
        }
        let forward = way == Direction::Right;
        if let Some(row) = from.row.and_then(|row| areas.get(row)) {
            let (at, most) = (row.pane.at(), row.pane.most());
            if forward && at < most - 1. || !forward && at > 0. {
                let strip = Strip {
                    view: row.view,
                    before: at,
                    after: most - at,
                };
                let by = if !forward && from.ordinal == 0 {
                    -at
                } else {
                    strip.turn(from.rect, forward)
                };
                return Plan::Turn(row.pane.clone(), by, from);
            }
        }
        if !forward && !modal {
            let rail = self.rail_entry(Some(from.rect), false);
            return rail.map_or(Plan::Nothing, Plan::Focus);
        }
        Plan::Nothing
    }

    fn glide(&mut self, pane: Pane, by: f32, length: Duration, curve: fn(f32) -> f32, still: bool) {
        let from = pane.at();
        let to = (from + by).clamp(0., pane.most());
        self.glides.retain(|glide| glide.pane.is_row() != pane.is_row());
        if still || (to - from).abs() < 1. {
            pane.go(to);
            return;
        }
        self.glides.push(Glide {
            pane,
            from,
            to,
            since: frame_clock::now(),
            length,
            curve,
        });
    }

    /// Scrolls to an item: its row, and its page after `way` led up or down.
    fn reveal(&mut self, stop: &Stop, way: Option<Direction>, still: bool) {
        if stop.on_rail() {
            return;
        }
        let items = self.items();
        let Some((_, item)) = items.iter().find(|(other, _)| other.key == stop.key) else {
            return;
        };
        let (_, areas) = self.open();
        let row = item.row.map(|row| areas[row].clone());
        let page = self.page(stop.rect, item.row, areas).cloned();
        if self.follow == Follow::Edge || self.fence.is_some() {
            if let Some(row) = row {
                let left = stop.rect.left - row.view.left;
                let by = engine::into_view(left, stop.rect.width(), row.view.width());
                self.glide(row.pane, by, ROW_GLIDE, snappy, still);
            }
            if let Some(page) = page {
                let top = stop.rect.top - page.view.top;
                let by = engine::into_view(top, stop.rect.height(), page.view.height());
                self.glide(page.pane, by, PAGE_GLIDE, motion::standard, still);
            }
            return;
        }
        let in_row = row.is_some();
        if let Some(row) = row {
            let at = row.pane.at();
            let strip = Strip {
                view: row.view,
                before: at,
                after: row.pane.most() - at,
            };
            let by = strip.reveal(stop.rect, item.ordinal == 0, way);
            self.glide(row.pane, by, ROW_GLIDE, snappy, still);
        }
        if let Some(page) = page
            && way.is_some_and(Direction::is_upright)
        {
            let (_, y) = stop.rect.center();
            let mut shelves = self.shelves.iter();
            let shelf = shelves.find(|shelf| (shelf.top..shelf.bottom).contains(&y));
            let whole = shelf.copied().unwrap_or(stop.rect);
            let room = ((page.view.height() - whole.height()) / 2.).max(48.);
            let by = if self.home && !in_row {
                // The banner.
                -page.pane.at()
            } else {
                whole.top - page.view.top - room
            };
            self.glide(page.pane, by, PAGE_GLIDE, motion::standard, still);
        }
    }

    fn remember(&mut self, stop: &Stop) {
        self.recent.retain(|key| *key != stop.key);
        self.recent.push_front(stop.key.clone());
        self.recent.truncate(64);
        if self.fence.is_none() {
            let last = if stop.on_rail() {
                &mut self.rail
            } else {
                &mut self.content
            };
            *last = Some(stop.key.clone());
        }
    }

    /// Something in reach has the focus.
    fn chosen(&self, window: &Window) -> Option<&Stop> {
        self.open().0.iter().find(|stop| stop.focus.is_focused(window))
    }
}

impl Spatial {
    /// The list that the wheel moves with the pointer there: a row, or what goes up and down.
    pub(super) fn list_under(&self, at: gpui::Point<gpui::Pixels>, row: bool) -> Option<List> {
        let (x, y) = (f32::from(at.x), f32::from(at.y));
        let state = self.0.borrow();
        let (_, areas) = state.open();
        areas
            .iter()
            .filter(|area| area.pane.is_row() == row)
            .map(|area| List(area.view))
            .filter(|List(view)| (view.left..view.right).contains(&x) && (view.top..view.bottom).contains(&y))
            .min_by(|a, b| a.shows(row).total_cmp(&b.shows(row)))
    }

    /// A rounded frame just inside its parent while the target has the keyboard's focus
    /// (`nuvioFocusBorder`).
    pub(super) fn ring(&self, id: String, radius: f32, color: u32) -> gpui::Canvas<()> {
        let spatial = self.clone();
        canvas(
            |_, _, _| (),
            move |bounds, (), window, _| {
                let focused = window.last_input_was_keyboard()
                    && spatial
                        .held(&Key::Named(id))
                        .is_some_and(|focus| focus.is_focused(window));
                if focused {
                    window.paint_quad(gpui::quad(
                        bounds,
                        px(radius),
                        gpui::rgba(0),
                        px(3.),
                        rgb(color),
                        Default::default(),
                    ));
                }
            },
        )
        .absolute()
        .inset_0()
    }

    fn held(&self, key: &Key) -> Option<FocusHandle> {
        self.0.borrow().held.get(key).map(|(focus, _)| focus.clone())
    }

    fn focused(&self, window: &Window) -> Option<Key> {
        let state = self.0.borrow();
        let mut stops = state.stops.iter();
        stops
            .find(|stop| stop.focus.is_focused(window))
            .map(|stop| stop.key.clone())
    }

    /// Starts a frame of the open page, which gets its focus back when it is returned to.
    pub(super) fn begin(&self, a: &Desktop, window: &mut Window, cx: &mut App) {
        cx.set_global(Current(self.clone()));
        let focused = self.focused(window);
        let mut state = self.0.borrow_mut();
        let scope = scope(a);
        if state.scope != scope {
            let left = std::mem::replace(&mut state.scope, scope);
            // The tabs belong to no page.
            let on_page = |key: &Key| !state.stops.iter().any(|stop| stop.on_rail() && stop.key == *key);
            let last = if state.fenced {
                state.chosen.clone()
            } else {
                focused
            };
            let key = last.filter(on_page).or_else(|| state.content.clone());
            if let Some(key) = key {
                state.before.retain(|(page, _)| *page != left);
                state.before.push_front((left, key));
                state.before.truncate(24);
            }
            let kept = state.before.iter().find(|(page, _)| *page == state.scope);
            state.restore = kept.map(|(_, key)| (key.clone(), Instant::now()));
            state.asked = false;
            state.seed = Some(Instant::now());
            state.content = None;
            state.chosen = None;
            state.glides.clear();
            state.then = None;
        }
        state.root = a.input_focus.clone();
        state.home = matches!(a.page, Page::Section(Section::Home));
        state.rtl = crate::locale::is_rtl(cx);
        state.follow = match &a.page {
            Page::Section(Section::Home | Section::Search | Section::Library) | Page::Catalog(_) => {
                Follow::Middle
            }
            Page::LibraryExtras(library::Screen::Folder(_)) => Follow::Middle,
            _ => Follow::Edge,
        };
        state.epoch = state.epoch.wrapping_add(1);
        let epoch = state.epoch;
        state.held.retain(|_, (_, seen)| epoch.wrapping_sub(*seen) <= 2);
        state
            .steered
            .retain(|_, (_, _, seen)| epoch.wrapping_sub(*seen) <= 2);
        state.repeated.clear();
        state.stops.clear();
        state.areas.clear();
        state.shelves.clear();
        state.fence = None;

        // Lists on their way to what got the focus.
        let now = frame_clock::now();
        state.glides.retain(|glide| {
            let t = now.duration_since(glide.since).as_secs_f32() / glide.length.as_secs_f32();
            let moved = (glide.to - glide.from) * (glide.curve)(t.min(1.));
            glide.pane.go(glide.from + moved);
            t < 1.
        });
        if !state.moving {
            state.seed = None;
        }
        if !state.glides.is_empty() || state.then.is_some() || state.seed.is_some() {
            window.request_animation_frame();
        }
    }

    /// The last child of the window's content: what follows from the whole frame.
    pub(super) fn finish(&self) -> gpui::Canvas<()> {
        let spatial = self.clone();
        canvas(
            |_, _, _| (),
            move |_, (), window, cx| {
                let focused = spatial.focused(window);
                let (then, turned, seed) = {
                    let mut state = spatial.0.borrow_mut();
                    if state.moving {
                        crate::pointer::hide(window, cx);
                    }
                    let fenced = state.fence.is_some();
                    let turned = std::mem::replace(&mut state.fenced, fenced) != fenced;
                    if !fenced && !turned {
                        state.chosen = focused;
                    }
                    let state = &mut *state;
                    if let Some((_, since)) = &state.restore
                        && since.elapsed() > RETURN
                    {
                        state.restore = None;
                    }
                    let still = state.glides.is_empty();
                    let waits = state.restore.is_some();
                    let seed = state.seed.take_if(|since| !waits && since.elapsed() >= SETTLE);
                    let then = state.then.take_if(|_| still);
                    (then, turned.then_some(fenced), seed.is_some())
                };
                if then.is_some() || turned.is_some() || seed {
                    let spatial = spatial.clone();
                    window.defer(cx, move |window, cx| {
                        match turned {
                            Some(true) => spatial.enter_dialog(window, cx),
                            Some(false) => spatial.leave_dialog(window, cx),
                            None => {}
                        }
                        if turned.is_some() {
                            // What tells whether a dialog is open was drawn before this one.
                            window.refresh();
                        }
                        if let Some(then) = then {
                            spatial.go_on(then, window, cx);
                        }
                        if seed {
                            spatial.seed(window, cx);
                        }
                    });
                }
                // The pointer is used again.
                let moved = spatial.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, _| {
                    if phase.capture() && moved.pointer(event.position) {
                        window.refresh();
                    }
                });
                let pressed = spatial.clone();
                window.on_mouse_event(move |_: &MouseDownEvent, phase, window, _| {
                    if phase.capture() {
                        crate::pointer::note(true);
                    }
                    if phase.capture() && pressed.rest() {
                        window.refresh();
                    }
                });
                window.on_mouse_event(move |_: &ScrollEvent, phase, window, _| {
                    if phase.capture() {
                        // The wheel has the last word over a list on its way.
                        spatial.0.borrow_mut().glides.clear();
                        if spatial.rest() {
                            window.refresh();
                        }
                    }
                });
            },
        )
        .absolute()
        .size_0()
    }

    fn pointer(&self, at: gpui::Point<Pixels>) -> bool {
        let moved = self.0.borrow_mut().pointer.replace(at) != Some(at);
        crate::pointer::note(moved);
        moved && self.rest()
    }

    /// `modalFocus`: what is behind a dialog does not keep the focus, and gets it back.
    fn enter_dialog(&self, window: &mut Window, cx: &mut App) {
        let root = {
            let state = self.0.borrow();
            let behind = state.fence.map_or(0, |fence| fence.stops);
            let mut stops = state.stops[..behind].iter();
            let kept = stops.any(|stop| stop.focus.is_focused(window));
            state.root.clone().filter(|_| kept)
        };
        if let Some(root) = root {
            root.focus(window, cx);
        }
    }
    fn leave_dialog(&self, window: &mut Window, cx: &mut App) {
        let behind = {
            let state = self.0.borrow();
            let free = window
                .focused(cx)
                .is_none_or(|focus| Some(&focus) == state.root.as_ref());
            state.chosen.clone().filter(|_| free)
        };
        if let Some(focus) = behind.and_then(|key| self.held(&key)) {
            focus.focus(window, cx);
        }
    }

    fn go_on(&self, then: Then, window: &mut Window, cx: &mut App) {
        match then {
            Then::Step(way, from, had) => {
                let focused = self.focused(window);
                // Something else may have got the focus meanwhile.
                if focused.is_some() && focused != had {
                    return;
                }
                let plan = self.0.borrow().plan(way, focused.as_ref(), Some(from));
                if let Plan::Focus(next) = plan {
                    self.focus_stop(&next, Some(way), window, cx);
                }
            }
            Then::Edge { up } => {
                let next = {
                    let state = self.0.borrow();
                    let modal = state.fence.is_some();
                    let items = state.items();
                    let page = items
                        .iter()
                        .map(|(stop, _)| stop)
                        .filter(|stop| stop.shown && (modal || !stop.on_rail()));
                    if up {
                        page.min_by(|a, b| a.rect.top.total_cmp(&b.rect.top)).cloned()
                    } else {
                        page.max_by(|a, b| a.rect.bottom.total_cmp(&b.rect.bottom))
                            .cloned()
                    }
                };
                if let Some(next) = next {
                    next.focus.focus(window, cx);
                    self.0.borrow_mut().remember(&next);
                }
            }
        }
        window.refresh();
    }

    fn focus_stop(&self, stop: &Stop, way: Option<Direction>, window: &mut Window, cx: &mut App) {
        stop.focus.focus(window, cx);
        let still = cx.reduce_motion();
        let mut state = self.0.borrow_mut();
        state.remember(stop);
        state.restore = None;
        state.then = None;
        state.reveal(stop, way, still);
        window.refresh();
    }

    /// Moves the focus one step. Returns whether it is somewhere else now.
    pub(super) fn step(&self, way: Direction, window: &mut Window, cx: &mut App) -> bool {
        self.0.borrow_mut().moving = true;
        window.refresh();
        let current = self.focused(window);
        let plan = self.0.borrow().plan(way, current.as_ref(), None);
        match plan {
            Plan::Focus(next) => {
                self.focus_stop(&next, Some(way), window, cx);
                return current != Some(next.key);
            }
            Plan::Enter(next) => {
                // The page stays where it is, unless only an edge of the item can be seen.
                let cut = self.0.borrow().is_cut(&next);
                self.focus_stop(&next, cut.then_some(Direction::Down), window, cx);
                return true;
            }
            Plan::Turn(pane, by, from) => {
                let still = cx.reduce_motion();
                let mut state = self.0.borrow_mut();
                let at = pane.at();
                let moved = (at + by).clamp(0., pane.most()) - at;
                let rect = if pane.is_row() {
                    from.rect.moved(-moved, 0.)
                } else {
                    from.rect.moved(0., -moved)
                };
                state.glide(pane, by, ROW_GLIDE, snappy, still);
                state.then = Some(Then::Step(way, Item { rect, ..from }, current));
            }
            Plan::Stay => {}
            Plan::Nothing => {
                // `scrollActivePage`: the page goes on where nothing more can be chosen.
                if way.is_upright()
                    && let Some(area) = self.active_page(window)
                {
                    let by = if way == Direction::Down { 0.7 } else { -0.7 };
                    area.pane.go(area.pane.at() + area.view.height() * by);
                }
            }
        }
        false
    }

    /// The list around the focus, else the widest one.
    fn active_page(&self, window: &Window) -> Option<Area> {
        let state = self.0.borrow();
        let (_, areas) = state.open();
        let stop = state.chosen(window).filter(|stop| !stop.on_rail());
        let around = stop.and_then(|stop| state.page(stop.rect, state.row(stop, areas), areas));
        let widest = || {
            let pages = areas.iter().filter(|area| !area.pane.is_row());
            pages.max_by(|a, b| a.view.width().total_cmp(&b.view.width()))
        };
        around.or_else(widest).cloned()
    }

    /// `spatialTriggerPage`.
    pub(super) fn trigger_page(&self, up: bool, window: &mut Window, cx: &mut App) {
        let Some(area) = self.active_page(window) else {
            return;
        };
        let by = if up { -TRIGGER } else { TRIGGER };
        let mut state = self.0.borrow_mut();
        let still = cx.reduce_motion();
        state.glide(area.pane, by, TRIGGER_GLIDE, motion::standard, still);
        state.then = Some(Then::Edge { up });
        window.refresh();
    }

    /// `spatialAnalogScroll`: the stick scrolls the page, or the row the focus is in.
    pub(super) fn analog(&self, x: f32, y: f32, window: &mut Window) {
        if y.abs() > 0.05 {
            if let Some(area) = self.active_page(window) {
                area.pane.go(area.pane.at() + y * 32.);
            }
        } else if x.abs() > 0.1 {
            let state = self.0.borrow();
            let (_, areas) = state.open();
            if let Some(row) = state.chosen(window).and_then(|stop| state.row(stop, areas)) {
                areas[row].pane.go(areas[row].pane.at() + x * 24.);
            }
        }
        window.refresh();
    }

    /// `ensureValidFocus`.
    pub(super) fn ensure(&self, window: &mut Window, cx: &mut App) {
        let entry = {
            let state = self.0.borrow();
            if state.chosen(window).is_some() {
                return;
            }
            state.entry(&state.items())
        };
        if let Some(entry) = entry {
            self.focus_stop(&entry, None, window, cx);
        }
    }

    /// `seedRouteFocus`: a page that was led to with the arrows goes on in its content.
    fn seed(&self, window: &mut Window, cx: &mut App) {
        let entry = {
            let state = self.0.borrow();
            if state.chosen(window).is_some_and(|stop| !stop.on_rail()) {
                return;
            }
            state.entry(&state.items())
        };
        if let Some(entry) = entry {
            entry.focus.focus(window, cx);
            self.0.borrow_mut().remember(&entry);
            window.refresh();
        }
    }

    pub(super) fn on_rail(&self, window: &Window) -> bool {
        let state = self.0.borrow();
        state.fence.is_none() && state.chosen(window).is_some_and(Stop::on_rail)
    }

    /// `toggleNavigationZoneFocus`: between the tabs and the page.
    pub(super) fn toggle_rail(&self, window: &mut Window, cx: &mut App) {
        let next = {
            let mut state = self.0.borrow_mut();
            state.moving = true;
            let rail = || state.stops.iter().filter(|stop| stop.on_rail() && stop.shown);
            let there = state.fence.is_none() && rail().next().is_some();
            match state.chosen(window) {
                Some(stop) if there && stop.on_rail() => state.content_entry(&state.items()),
                Some(_) if there => rail()
                    .find(|stop| Some(&stop.key) == state.rail.as_ref())
                    .cloned()
                    .or_else(|| state.rail_entry(None, false)),
                _ => {
                    drop(state);
                    return self.ensure(window, cx);
                }
            }
        };
        if let Some(next) = next {
            self.focus_stop(&next, None, window, cx);
        }
    }

    /// `focusNavigationZone`: the open tab. Returns whether there is one.
    pub(super) fn focus_open_tab(&self, window: &mut Window, cx: &mut App) -> bool {
        let open = {
            let mut state = self.0.borrow_mut();
            state.moving = true;
            let mut stops = state.stops.iter();
            let open = |stop: &&Stop| stop.place == Place::Rail { chosen: true } && stop.shown;
            stops.find(open).filter(|_| state.fence.is_none()).cloned()
        };
        let Some(open) = open else { return false };
        self.focus_stop(&open, None, window, cx);
        true
    }

    /// Tab, which stays in an open dialog and goes round there. Returns whether one is open.
    pub(super) fn tab_in_dialog(&self, back: bool, window: &mut Window, cx: &mut App) -> bool {
        let next = {
            let mut state = self.0.borrow_mut();
            state.moving = true;
            let (stops, _) = state.open();
            if state.fence.is_none() || stops.is_empty() {
                return false;
            }
            let here = stops.iter().position(|stop| stop.focus.is_focused(window));
            let last = stops.len() - 1;
            let next = match (here, back) {
                (None, false) => 0,
                (None, true) => last,
                (Some(here), false) => (here + 1) % stops.len(),
                (Some(here), true) => here.checked_sub(1).unwrap_or(last),
            };
            stops[next].clone()
        };
        self.focus_stop(&next, None, window, cx);
        true
    }

    /// Where the page is on its way to, for what got the focus.
    pub(super) fn page_ahead(&self) -> Option<f32> {
        let state = self.0.borrow();
        let mut glides = state.glides.iter();
        glides.find(|glide| !glide.pane.is_row()).map(|glide| glide.to)
    }

    /// As if no row had been in use yet.
    #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
    pub(super) fn forget_rows(&self) {
        self.0.borrow_mut().recent.clear();
    }

    /// The middle of what has the focus.
    pub(super) fn focused_center(&self, window: &Window) -> Option<gpui::Point<Pixels>> {
        let state = self.0.borrow();
        let (x, y) = state.chosen(window)?.rect.center();
        Some(point(px(x), px(y)))
    }

    /// A dialog is open.
    pub(super) fn in_dialog(&self) -> bool {
        self.0.borrow().fenced
    }
    pub(super) fn is_pad(&self) -> bool {
        self.0.borrow().pad
    }
    /// `notifyControllerInput`. Returns whether the gamepad was not in use before.
    pub(super) fn wake_pad(&self) -> bool {
        let mut state = self.0.borrow_mut();
        state.moving = true;
        !std::mem::replace(&mut state.pad, true)
    }
    /// `notifyMouseOrKeyboardInput`. Returns whether that changes anything.
    pub(super) fn rest(&self) -> bool {
        let mut state = self.0.borrow_mut();
        std::mem::take(&mut state.moving) | std::mem::take(&mut state.pad)
    }

    pub(super) fn selected(&self, window: &Window) -> Option<String> {
        match self.focused(window)? {
            Key::Named(id) => Some(id),
            Key::Drawn(..) => None,
        }
    }
    /// The selection after the focus change still waiting for its element to be drawn, if any.
    pub(super) fn destination(&self, window: &Window) -> Option<String> {
        if let Some((Key::Named(id), _)) = &self.0.borrow().restore {
            return Some(id.clone());
        }
        self.selected(window)
    }

    pub(super) fn focus_named(&self, id: &str, window: &mut Window, cx: &mut App) -> bool {
        let focus = self.held(&Key::Named(id.to_owned()));
        if let Some(focus) = &focus {
            focus.focus(window, cx);
        }
        focus.is_some()
    }

    /// A page gives its focus to `id` when it is returned to.
    pub(super) fn remember_details_focus(&self, scope: String, id: String) {
        let mut state = self.0.borrow_mut();
        state.before.retain(|(page, _)| *page != scope);
        state.before.push_front((scope, Key::Named(id)));
    }

    /// Moves the focus to something that may only be drawn after this, like a row out of sight.
    pub(super) fn reveal_focus(&self, id: String) {
        let mut state = self.0.borrow_mut();
        state.restore = Some((Key::Named(id), Instant::now()));
        state.asked = true;
    }

    /// The focus of what is being drawn under `key`.
    fn hold(&self, key: &Key, cx: &App) -> FocusHandle {
        let mut state = self.0.borrow_mut();
        let epoch = state.epoch;
        let new = || (cx.focus_handle().tab_index(0).tab_stop(true), epoch);
        let (focus, seen) = state.held.entry(key.clone()).or_insert_with(new);
        *seen = epoch;
        focus.clone()
    }

    fn note(&self, key: Key, focus: FocusHandle, place: Place, ordinal: Option<u64>) -> gpui::Canvas<()> {
        let spatial = self.clone();
        canvas(
            |_, _, _| (),
            move |bounds: Bounds<Pixels>, (), window, cx| {
                let shown = window.content_mask().bounds.intersects(&bounds);
                let mut state = spatial.0.borrow_mut();
                let wanted = state.restore.as_ref().is_some_and(|(wanted, _)| *wanted == key);
                state.stops.push(Stop {
                    key,
                    focus: focus.clone(),
                    rect: bounds.into(),
                    shown,
                    place,
                    ordinal,
                });
                if !wanted || !shown {
                    return;
                }
                state.restore = None;
                let asked = std::mem::take(&mut state.asked);
                let (registry, scope) = (spatial.clone(), state.scope.clone());
                window.defer(cx, move |window, cx| {
                    let state = registry.0.borrow();
                    // Not over a dialog, nor over what took the focus meanwhile.
                    let free = state.scope == scope
                        && state.fence.is_none()
                        && (asked || state.chosen(window).is_none_or(Stop::on_rail));
                    drop(state);
                    if free && window.is_window_active() {
                        focus.focus(window, cx);
                        window.refresh();
                    }
                });
            },
        )
        .absolute()
        .inset_0()
    }
}

/// The name a page keeps its focus under.
fn scope(a: &Desktop) -> String {
    match &a.page {
        Page::Section(tab) => format!("tab:{}", tab.label()),
        Page::Details(m) => format!("details:{}:{}", m.kind, m.id),
        Page::Streams { meta, video, .. } => format!("streams:{}:{}:{video}", meta.kind, meta.id),
        Page::Catalog(r) => format!("catalog:{}", services::settings::catalog_key(&r.catalog)),
        Page::Setting(name) => format!("setting:{name}"),
        other => format!("page:{:?}", std::mem::discriminant(other)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_card_beyond_the_edge_scrolls_the_page_of_its_row() {
        let rect = |left, top, right, bottom| Rect {
            left,
            top,
            right,
            bottom,
        };
        let page = Area {
            pane: Pane::Page(Target::from(&ScrollHandle::new())),
            view: rect(90., 0., 1920., 1111.),
        };
        let row = Area {
            pane: Pane::Row(ScrollHandle::new()),
            view: rect(90., 880., 1920., 1260.),
        };
        let areas = [page, row];
        let state = State::default();
        let found = |left, row| {
            let card = rect(left, 880., left + 240., 1240.);
            state
                .page(card, row, &areas)
                .is_some_and(|area| !area.pane.is_row())
        };
        // Its middle is on screen, then beyond the right edge and the left one.
        for left in [900., 1890., -200.] {
            assert!(found(left, Some(1)), "{left}");
        }
        assert!(found(900., None) && !found(1890., None));
    }
}
