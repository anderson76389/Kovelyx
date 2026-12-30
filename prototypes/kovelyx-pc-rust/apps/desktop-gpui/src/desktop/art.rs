//! Viewport-driven artwork. Only visible rectangles request data; fetch and decode never run
//! on the GPUI thread. A profile owns the resulting atlas entries. A failure is kept too, and asked for
//! again after a while.
use super::{backdrop::Piece, exact, rt};
use gpui::{
    App, Bounds, Canvas, DevicePixels, ObjectFit, Pixels, Point, RenderImage, Size, Window, canvas, point,
    prelude::*, px, size,
};
use kept::{Entry, Key, MAX_RGBA, PLACE, State, Used, WIDE_EDGE, after_failure};
use nuvio_metadata::tmdb::images::original_tmdb_image_url;
use nuvio_net::ImageCache;
use std::{
    cell::RefCell,
    io::Cursor,
    rc::Rc,
    sync::{Arc, LazyLock},
    time::{Duration, Instant},
};
use tokio::sync::Semaphore;

mod kept;
mod moving;
mod scale;
mod vector;

/// How large the blurred picture behind a panel of glass is, and how much it is blurred: 33 dp of a
/// picture about 1,400 dp wide, which is `blurRadius = 56.dp` as Skia counts it.
const GLASS_EDGE: u32 = 256;
const GLASS_BLUR: f32 = 6.;
/// How many pictures are on their way at a time, which is mostly waiting for servers, and how many while
/// one is asked for that is not on screen yet.
const PENDING: usize = 24;
const AHEAD: usize = 8;
/// How far from the window a picture is made ready, in the window's own pixels: about four posters, or
/// two rows (`prefetchDesktopPosterItems`: six posters and two rows).
const NEAR: f32 = 750.;
/// How many are decoded at a time, which takes a processor core and the whole picture's memory
/// (`DesktopSkiaDecodeDispatcher`).
static DECODERS: LazyLock<Semaphore> = LazyLock::new(|| {
    let cores = std::thread::available_parallelism().map_or(4, usize::from);
    Semaphore::new(cores.saturating_sub(2).clamp(2, 8))
});
/// The logos of titles and the backdrops do not stand behind the posters: there are few, and the page is
/// empty where they go.
static FIRST: Semaphore = Semaphore::const_new(2);
/// The place these bounds are on a screen of this scale.
fn place_of(bounds: Bounds<Pixels>, scale: f32) -> u32 {
    let side = |length: Pixels, most: f32| (f32::from(length) * scale).floor().clamp(1., most) as u32;
    PLACE | side(bounds.size.width, 32_767.) << 16 | side(bounds.size.height, 65_535.)
}
fn room_of(edge: u32) -> (u32, u32) {
    if edge & PLACE == 0 {
        return (edge, edge);
    }
    ((edge ^ PLACE) >> 16, edge & 0xffff)
}
/// A picture that was made for its place, moved by less than a pixel so that it is on whole ones.
fn on_pixels(placed: Bounds<Pixels>, picture: Size<DevicePixels>, scale: f32) -> Bounds<Pixels> {
    let whole = |at: Pixels| px((f32::from(at) * scale).round() / scale);
    let side = |side: DevicePixels| px(i32::from(side) as f32 / scale);
    Bounds::new(
        point(whole(placed.origin.x), whole(placed.origin.y)),
        size(side(picture.width), side(picture.height)),
    )
}
/// `NuvioDesktopAnimation`: when a picture that moves does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Plays {
    #[default]
    Never,
    /// While the pointer is over it.
    Under,
    Always,
}
#[derive(Clone, Default)]
pub(super) struct Artwork(Rc<RefCell<State>>, Plays);

/// How a banner's picture moves with its page and its pager.
#[derive(Clone, Copy)]
pub(super) struct Pan {
    pub x: f32,
    pub y: f32,
    pub zoom: f32,
    /// It grows from its top edge, and otherwise from its middle.
    pub from_top: bool,
}
impl Pan {
    /// Where a picture of this size covers `frame`: centered, and at a fifth of the height it has
    /// too much (`object-position: center 20%`), then moved.
    pub(super) fn cover(self, frame: Bounds<Pixels>, picture: Size<DevicePixels>) -> Bounds<Pixels> {
        let (w, h) = (f32::from(frame.size.width), f32::from(frame.size.height));
        let (pw, ph) = (
            i32::from(picture.width).max(1) as f32,
            i32::from(picture.height).max(1) as f32,
        );
        let scale = (w / pw).max(h / ph);
        let (sw, sh) = (pw * scale, ph * scale);
        let middle = if self.from_top { 0. } else { h / 2. };
        let x = w / 2. - sw * self.zoom / 2. + self.x;
        let y = middle + ((h - sh) * 0.2 - middle) * self.zoom + self.y;
        Bounds::new(
            frame.origin + point(px(x), px(y)),
            size(px(sw * self.zoom), px(sh * self.zoom)),
        )
    }
}

/// `object-fit: contain` with `object-position: 47.5% 20%`.
fn contain_high(frame: Bounds<Pixels>, picture: Size<DevicePixels>) -> Bounds<Pixels> {
    let mut placed = ObjectFit::Contain.get_bounds(frame, picture);
    placed.origin.x = frame.origin.x + (frame.size.width - placed.size.width) * 0.475;
    placed.origin.y = frame.origin.y + (frame.size.height - placed.size.height) * 0.2;
    placed
}
/// `object-fit: contain` at the left edge.
fn contain_left(frame: Bounds<Pixels>, picture: Size<DevicePixels>) -> Bounds<Pixels> {
    let mut placed = ObjectFit::Contain.get_bounds(frame, picture);
    placed.origin.x = frame.origin.x;
    placed
}
impl Artwork {
    pub(super) fn memory_budget(&self, mib: u32, cx: &mut App) {
        let mut state = self.0.borrow_mut();
        state.budget = Some(mib as usize * 1024 * 1024);
        let gone = state.make_room(0);
        drop(state);
        for image in gone {
            cx.drop_image(image, None);
        }
    }

    /// A frame begins, which draws all that is on screen again. `cards` are the longest sides of a
    /// poster and of a card of Continue Watching.
    pub(super) fn begin(&self, cards: [f32; 2], cinematic: bool, window: &Window) {
        let scale = window.scale_factor();
        let mut state = self.0.borrow_mut();
        state.frame += 1;
        state.window = (f32::from(window.viewport_size().width) * scale).round() as u32;
        state.cards = cards.map(|side| (side * scale).round() as u32);
        state.cinematic = cinematic;
    }
    /// Asks again for what failed and has something else in its place, which nothing else does. What the
    /// pages before left goes if it is too much.
    pub(super) fn look_again(&self, cache: &ImageCache, cx: &mut App) {
        let mut state = self.0.borrow_mut();
        let due = state.missed(Instant::now());
        let gone = if state.bytes > state.budget.unwrap_or(MAX_RGBA) {
            state.make_room(0)
        } else {
            Vec::new()
        };
        drop(state);
        for image in gone {
            cx.drop_image(image, None);
        }
        for key in due {
            self.lookup(key, cache, cx);
        }
    }
    /// The connection is back: what failed is asked for as soon as it is drawn.
    pub(super) fn try_again(&self) {
        let now = Instant::now();
        for entry in self.0.borrow_mut().ready.values_mut() {
            if let Some((again, _)) = &mut entry.again {
                *again = now;
            }
        }
    }
    /// The same pictures, of which the ones that can move do.
    pub(super) fn playing(&self, plays: Plays) -> Self {
        Self(self.0.clone(), plays)
    }

    #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
    pub(super) fn has_image(&self) -> bool {
        self.0.borrow().ready.values().any(|e| e.image.is_some())
    }
    #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
    pub(super) fn has_variant(&self, url: &str, edge: u32) -> bool {
        self.there(&(url.to_owned(), edge, false))
    }

    #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
    pub(super) fn has_blurred_variant(&self, url: &str, edge: u32) -> bool {
        self.there(&(url.to_owned(), edge, true))
    }

    pub(super) fn has_cinematic_backdrop(&self, url: &str) -> bool {
        self.0
            .borrow()
            .ready
            .get(&(url.to_owned(), WIDE_EDGE, false))
            .is_some_and(|entry| entry.blurred.is_some())
    }
    #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
    pub(super) fn resource_counts(&self) -> (usize, usize, usize) {
        let state = self.0.borrow();
        (state.ready.len(), state.pending.len(), state.bytes)
    }

    pub(super) fn clear(&mut self, cx: &mut App) {
        // Old in-flight fetches can never populate a replacement profile's atlas, even if it
        // opens the same URL immediately. A visible old canvas may briefly retain the old Rc.
        let previous = std::mem::take(&mut self.0);
        let old = std::mem::take(&mut *previous.borrow_mut());
        for e in old.ready.into_values() {
            if let Some(i) = e.image {
                cx.drop_image(i, None);
            }
            if let Some(b) = e.blurred {
                cx.drop_image(b, None);
            }
        }
        for (_, player) in old.players {
            player.drop_frame(cx);
        }
    }
    /// The frame that is due of a picture that moves, or `still`.
    fn frame(&self, key: &Key, still: Arc<RenderImage>, plays: bool, cx: &mut App) -> Arc<RenderImage> {
        let now = Instant::now();
        let mut state = self.0.borrow_mut();
        let entry = state.ready.get(key);
        let Some(file) = entry.and_then(|entry| entry.moving.clone()).filter(|_| plays) else {
            return still;
        };
        let known = state.players.iter().position(|(playing, _)| playing == key);
        let at = known.unwrap_or_else(|| {
            // Those that are over only keep their last frame.
            let over = state.players.iter().position(|(_, player)| player.over());
            if state.players.len() >= moving::PLAYERS
                && let Some(over) = over
            {
                let (_, player) = state.players.remove(over);
                cx.defer(move |cx| player.drop_frame(cx));
            }
            state.players.len()
        });
        if known.is_none() {
            let started = (at < moving::PLAYERS).then(|| moving::Player::start(file, key.1, now));
            let Some(player) = started.flatten() else {
                return still;
            };
            state.players.push((key.clone(), player));
            self.watch(key.clone(), cx);
        }
        let player = &mut state.players[at].1;
        player.advance(now, cx);
        let (shown, next) = (player.shown().unwrap_or(still), player.next(now));
        drop(state);
        if let Some(next) = next {
            self.wake(next, now, cx);
        }
        shown
    }
    /// Draws the windows again when the next frame is due.
    fn wake(&self, at: Instant, now: Instant, cx: &mut App) {
        let mut state = self.0.borrow_mut();
        let near = Duration::from_millis(2);
        if state.alarm.is_some_and(|alarm| alarm <= at + near) {
            return;
        }
        state.alarm = Some(at);
        let weak = Rc::downgrade(&self.0);
        cx.spawn(async move |cx| {
            cx.background_executor().timer(at - now).await;
            let Some(state) = weak.upgrade() else { return };
            let mine = state.borrow().alarm == Some(at);
            if mine {
                state.borrow_mut().alarm = None;
                cx.update(|cx| cx.refresh_windows());
            }
        })
        .detach();
    }
    /// Stops the picture once it is out of sight.
    fn watch(&self, key: Key, cx: &mut App) {
        let weak = Rc::downgrade(&self.0);
        cx.spawn(async move |cx| {
            loop {
                cx.background_executor().timer(moving::AWAY).await;
                let Some(state) = weak.upgrade() else { return };
                let mut state = state.borrow_mut();
                let known = state.players.iter().position(|(playing, _)| *playing == key);
                let Some(at) = known else { return };
                if state.players[at].1.over() {
                    return;
                }
                if state.players[at].1.away(Instant::now()) {
                    let (_, player) = state.players.remove(at);
                    drop(state);
                    return cx.update(|cx| player.drop_frame(cx));
                }
            }
        })
        .detach();
    }
    /// Observe this profile's existing decoded variant without starting I/O or changing LRU order.
    /// None denotes an unattempted/queued/in-flight variant, Some(false) a cached failure, which is
    /// asked for again as if it was drawn.
    pub(super) fn variant_outcome(&self, url: &str, edge: u32) -> Option<bool> {
        let mut state = self.0.borrow_mut();
        let frame = state.frame;
        let entry = state.ready.get_mut(&(url.to_owned(), edge, false))?;
        if entry.image.is_none() {
            entry.used = Used(frame, true);
        }
        Some(entry.image.is_some())
    }
    /// The address of a logo, unless it is known that it cannot be shown: the name stands there then.
    pub(super) fn logo_url<'a>(&self, url: Option<&'a String>, edge: u32) -> Option<&'a String> {
        url.filter(|url| !url.trim().is_empty() && self.variant_outcome(url, edge) != Some(false))
    }
    /// Details uses an artwork swatch computed by the same guarded image
    /// decode that paints its backdrop. Reading it cannot start a second request.
    pub(super) fn detail_swatch(&self, url: &str) -> Option<u32> {
        let state = self.0.borrow();
        state.ready.get(&(url.to_owned(), WIDE_EDGE, false))?.dominant_rgb
    }
    /// The best image of this artwork already decoded for the profile. Starts no request.
    pub(super) fn decoded(&self, url: &str) -> Option<Arc<RenderImage>> {
        let state = self.0.borrow();
        let images = state.ready.iter();
        let images = images.filter(|(key, _)| !key.2 && key.1 & PLACE == 0 && key.0 == url);
        images
            .filter_map(|(key, e)| Some((key.1, e.image.clone()?)))
            .max_by_key(|(edge, _)| *edge)
            .map(|(_, image)| image)
    }
    /// Width over height of an image already decoded for this profile.
    pub(super) fn aspect(&self, url: &str, edge: u32) -> Option<f32> {
        let state = self.0.borrow();
        let image = state.ready.get(&(url.to_owned(), edge, false))?.image.as_ref()?;
        let size = image.size(0);
        Some(i32::from(size.width) as f32 / i32::from(size.height).max(1) as f32)
    }
    /// Whether that picture is there.
    fn there(&self, key: &Key) -> bool {
        let state = self.0.borrow();
        state.ready.get(key).is_some_and(|entry| entry.image.is_some())
    }
    fn lookup(&self, key: Key, cache: &ImageCache, cx: &mut App) -> Option<Arc<RenderImage>> {
        self.look_for(key, Need::Drawn, 0, cache, cx)
    }
    /// The picture as it is now. One that is not there, or smaller than its place needs it, is asked for;
    /// `side` is the longest one of that place, in pixels of the screen.
    fn look_for(
        &self,
        key: Key,
        need: Need,
        side: u32,
        cache: &ImageCache,
        cx: &mut App,
    ) -> Option<Arc<RenderImage>> {
        let mut guard = self.0.borrow_mut();
        let state = &mut *guard;
        let used = Used(state.frame, need != Need::Ahead);
        let room = if key.2 { key.1 } else { state.room(key.1, side) };
        let need_blur = state.cinematic && key.1 == WIDE_EDGE && !key.2;
        let mut still = None;
        if let Some(entry) = state.ready.get_mut(&key) {
            entry.used = entry.used.max(used);
            let due = entry.again.is_none_or(|(again, _)| again <= Instant::now());
            // The window is wider than it was, or on a finer screen.
            let small = entry.rough || !key.2 && entry.room.is_some_and(|had| had < room);
            let missing_blur = need_blur && entry.blurred.is_none();
            if !due || entry.image.is_some() && !small && !missing_blur {
                return entry.image.clone();
            }
            still = entry.image.clone();
        }
        let first = need == Need::First || key.1 == WIDE_EDGE;
        let most = match need {
            Need::Ahead if !first => AHEAD,
            _ if first => usize::MAX,
            _ => PENDING,
        };
        if state.pending.len() >= most || !state.pending.insert(key.clone()) {
            return still;
        }
        let weak = Rc::downgrade(&self.0);
        let job = rt().spawn(made(
            cache.clone(),
            key.clone(),
            room,
            first,
            still.is_some(),
            need_blur,
        ));
        cx.spawn(async move |cx| {
            let made = job.await.ok().flatten();
            let Some(cache) = weak.upgrade() else { return };
            cx.update(|cx| {
                if cache.borrow_mut().arrived(key, room, made, cx) {
                    cx.refresh_windows();
                }
            });
        })
        .detach();
        still
    }
    /// Paint only the current profile's already decoded artwork. No new request or LRU mutation.
    pub(super) fn cached_panel(&self, url: String, radius: f32) -> Canvas<()> {
        let state = self.clone();
        let corners = px(radius).into();
        canvas(
            |_, _, _| (),
            move |bounds, _, window: &mut Window, _| {
                if !window.content_mask().bounds.intersects(&bounds) {
                    return;
                }
                let image = state
                    .0
                    .borrow()
                    .ready
                    .iter()
                    .filter(|(key, entry)| key.0 == url && !key.2 && entry.image.is_some())
                    .filter(|(key, _)| key.1 & PLACE == 0)
                    .max_by_key(|(key, _)| key.1)
                    .and_then(|(_, entry)| entry.image.clone());
                if let Some(image) = image {
                    let placement = ObjectFit::Cover.get_bounds(bounds, image.size(0));
                    let _ = window.paint_image(bounds, placement, corners, image, 0, false);
                }
            },
        )
    }

    pub(super) fn warm_background(&self, cache: &ImageCache, url: String, cx: &mut App) {
        self.look_for((url, 1920, false), Need::First, 0, cache, cx);
    }

    pub(super) fn panel(&self, cache: ImageCache, url: String, edge: u32, radius: f32) -> Canvas<()> {
        self.fitted(cache, url, edge, radius, ObjectFit::Cover)
    }
    pub(super) fn fitted(
        &self,
        cache: ImageCache,
        url: String,
        edge: u32,
        radius: f32,
        fit: ObjectFit,
    ) -> Canvas<()> {
        self.fitted_corners(cache, url, edge, px(radius).into(), fit)
    }
    pub(super) fn fitted_corners(
        &self,
        cache: ImageCache,
        url: String,
        edge: u32,
        corners: gpui::Corners<gpui::Pixels>,
        fit: ObjectFit,
    ) -> Canvas<()> {
        self.fitted_variant(cache, url, edge, corners, fit, false)
    }

    pub(super) fn spoiler_panel(&self, cache: ImageCache, url: String, edge: u32, radius: f32) -> Canvas<()> {
        self.spoiler_corners(cache, url, edge, px(radius).into())
    }
    /// The blurred Cinematic backdrop derived from the same `WIDE_EDGE` decode as the hero banner.
    pub(super) fn cinematic_backdrop(&self, cache: ImageCache, url: String) -> Canvas<()> {
        let state = self.clone();
        canvas(
            |_, _, _| (),
            move |bounds, _, window: &mut Window, cx| {
                if !window.content_mask().bounds.intersects(&bounds) {
                    return;
                }
                let key: Key = (url.clone(), WIDE_EDGE, false);
                if state.look_for(key.clone(), Need::Drawn, 0, &cache, cx).is_none() {
                    return;
                }
                let image = state
                    .0
                    .borrow()
                    .ready
                    .get(&key)
                    .and_then(|entry| entry.blurred.clone());
                if let Some(image) = image {
                    let placement = ObjectFit::Cover.get_bounds(bounds, image.size(0));
                    let _ = window.paint_image(bounds, placement, px(0.).into(), image, 0, false);
                }
            },
        )
    }
    pub(super) fn spoiler_corners(
        &self,
        cache: ImageCache,
        url: String,
        edge: u32,
        corners: gpui::Corners<gpui::Pixels>,
    ) -> Canvas<()> {
        self.fitted_variant(cache, url, edge, corners, ObjectFit::Cover, true)
    }

    fn fitted_variant(
        &self,
        cache: ImageCache,
        url: String,
        edge: u32,
        corners: gpui::Corners<gpui::Pixels>,
        fit: ObjectFit,
        blur: bool,
    ) -> Canvas<()> {
        self.placed(cache, (url, edge, blur), corners, move |bounds, picture| {
            fit.get_bounds(bounds, picture)
        })
    }

    /// The piece of a banner's picture that this canvas shows.
    pub(super) fn banner(&self, cache: ImageCache, url: String, pan: Pan, piece: Piece) -> Canvas<()> {
        let state = self.clone();
        let key: Key = (url, WIDE_EDGE, false);
        canvas(
            |_, _, _| (),
            move |bounds, _, window: &mut Window, cx| {
                if !window.content_mask().bounds.intersects(&bounds) {
                    return;
                }
                let top = bounds.top() - px(piece.above);
                let frame = Bounds::new(
                    point(bounds.left(), top),
                    size(bounds.size.width, px(piece.height)),
                );
                // As large as it covers the frame, before it moves.
                let still = Pan { zoom: 1., ..pan };
                let covers = |picture: Size<DevicePixels>| still.cover(frame, picture);
                if let Some(picture) = state.sized(&key, frame, covers, &cache, window, cx) {
                    let place = pan.cover(frame, picture.size(0));
                    let fade = piece.fade.map(|(from, to)| (top + px(from), top + px(to)));
                    exact::paint(picture, place, bounds, fade, window);
                }
            },
        )
    }

    /// All of a backdrop.
    pub(super) fn whole(&self, cache: ImageCache, url: String) -> Canvas<()> {
        self.placed(cache, (url, WIDE_EDGE, false), px(0.).into(), contain_high)
    }

    /// The part of a backdrop behind a panel of glass, blurred: `whole` or covering a frame of this
    /// `size`, of which the panel begins at `from`.
    pub(super) fn glass(
        &self,
        cache: ImageCache,
        url: String,
        (from, frame): (Point<f32>, Size<f32>),
        whole: bool,
        radius: f32,
    ) -> Canvas<()> {
        self.placed(
            cache,
            (url, GLASS_EDGE, true),
            px(radius).into(),
            move |panel, picture| {
                let frame = Bounds::new(
                    panel.origin - point(px(from.x), px(from.y)),
                    size(px(frame.width), px(frame.height)),
                );
                if whole {
                    return contain_high(frame, picture);
                }
                let still = Pan {
                    x: 0.,
                    y: 0.,
                    zoom: 1.,
                    from_top: false,
                };
                still.cover(frame, picture)
            },
        )
    }
    /// Whether that picture is there.
    pub(super) fn has_glass(&self, url: &str) -> bool {
        self.there(&(url.to_owned(), GLASS_EDGE, true))
    }

    /// A title's logo, against the left edge.
    pub(super) fn logo(&self, cache: ImageCache, url: String, edge: u32) -> Canvas<()> {
        self.sharp(cache, url, edge, contain_left)
    }

    /// A title's logo, in the middle of its place.
    pub(super) fn middle_logo(&self, cache: ImageCache, url: String, edge: u32) -> Canvas<()> {
        self.sharp(cache, url, edge, |bounds, picture| {
            ObjectFit::Contain.get_bounds(bounds, picture)
        })
    }

    /// A picture with fine lines: made for exactly the place it has. Until it is, and while that
    /// changes, the one that fits in `edge` stands for it.
    fn sharp(
        &self,
        cache: ImageCache,
        url: String,
        edge: u32,
        place: impl Fn(Bounds<Pixels>, Size<DevicePixels>) -> Bounds<Pixels> + 'static,
    ) -> Canvas<()> {
        let state = self.clone();
        canvas(
            |_, _, _| (),
            move |bounds, _, window: &mut Window, cx| {
                if !window.content_mask().bounds.intersects(&bounds) {
                    return;
                }
                let key = (url.clone(), edge, false);
                let Some(still) = state.look_for(key.clone(), Need::First, 0, &cache, cx) else {
                    return;
                };
                let scale = window.scale_factor();
                let own = state.made_for(&url, place_of(bounds, scale), &cache, cx);
                let (data, exact) = match own.filter(|_| !state.moves(&key)) {
                    Some((data, exact)) => (data, exact),
                    None => (still, false),
                };
                let mut placement = place(bounds, data.size(0));
                if exact {
                    placement = on_pixels(placement, data.size(0), scale);
                }
                let _ = window.paint_image(bounds, placement, px(0.).into(), data, 0, false);
            },
        )
    }

    fn moves(&self, key: &Key) -> bool {
        let state = self.0.borrow();
        state.ready.get(key).is_some_and(|e| e.moving.is_some())
    }

    /// The picture made for this place and whether it is that one, not one for a place of another
    /// size. One is made at a time: a window that is made larger asks for many.
    fn made_for(
        &self,
        url: &str,
        place: u32,
        cache: &ImageCache,
        cx: &mut App,
    ) -> Option<(Arc<RenderImage>, bool)> {
        let key = (url.to_owned(), place, false);
        let ask = {
            let state = self.0.borrow();
            let busy = || state.pending.iter().any(|key| key.0 == url && key.1 & PLACE != 0);
            state.ready.contains_key(&key) || !busy()
        };
        if ask && let Some(image) = self.look_for(key, Need::First, 0, cache, cx) {
            return Some((image, true));
        }
        let mut state = self.0.borrow_mut();
        let frame = state.frame;
        let others = state.ready.iter_mut();
        let others = others.filter(|(key, e)| key.0 == url && key.1 & PLACE != 0 && e.image.is_some());
        let (_, other) = others.max_by_key(|(_, e)| e.used)?;
        other.used = Used(frame, true);
        Some((other.image.clone()?, false))
    }

    /// Gets a picture ready that is not on screen yet.
    pub(super) fn prepare(&self, cache: ImageCache, url: String, edge: u32) -> Canvas<()> {
        let state = self.clone();
        canvas(
            |_, _, _| (),
            move |_, (), _, cx| {
                state.look_for((url, edge, false), Need::Ahead, 0, &cache, cx);
            },
        )
        .absolute()
        .size_0()
    }
    /// The same for the logo of a title.
    pub(super) fn prepare_logo(&self, cache: ImageCache, url: String, edge: u32) -> Canvas<()> {
        let state = self.clone();
        canvas(
            |_, _, _| (),
            move |_, (), _, cx| {
                state.look_for((url, edge, false), Need::First, 0, &cache, cx);
            },
        )
        .absolute()
        .size_0()
    }

    /// The picture for this frame, where `place` says how large it is drawn: that can be more than the
    /// frame, which cuts what does not fit.
    fn sized(
        &self,
        key: &Key,
        frame: Bounds<Pixels>,
        place: impl Fn(Size<DevicePixels>) -> Bounds<Pixels>,
        cache: &ImageCache,
        window: &Window,
        cx: &mut App,
    ) -> Option<Arc<RenderImage>> {
        let scale = window.scale_factor();
        let side = longest(frame, scale);
        let picture = self.look_for(key.clone(), Need::Drawn, side, cache, cx)?;
        let drawn = longest(place(picture.size(0)), scale);
        if drawn > side && !key.2 {
            return self.look_for(key.clone(), Need::Drawn, drawn, cache, cx);
        }
        Some(picture)
    }

    fn placed(
        &self,
        cache: ImageCache,
        key: Key,
        corners: gpui::Corners<gpui::Pixels>,
        place: impl Fn(Bounds<Pixels>, Size<DevicePixels>) -> Bounds<Pixels> + 'static,
    ) -> Canvas<()> {
        let state = self.clone();
        canvas(
            |_, _, _| (),
            move |bounds, _, window: &mut Window, cx| {
                if !window.content_mask().bounds.intersects(&bounds) {
                    let shown = Bounds::new(Point::default(), window.viewport_size());
                    if shown.dilate(px(NEAR)).intersects(&bounds) {
                        let side = longest(bounds, window.scale_factor());
                        state.look_for(key.clone(), Need::Ahead, side, &cache, cx);
                    }
                    return;
                }
                let fits = |picture| place(bounds, picture);
                if let Some(still) = state.sized(&key, bounds, fits, &cache, window, cx) {
                    let plays = match state.1 {
                        Plays::Never => false,
                        Plays::Under => bounds.contains(&window.mouse_position()),
                        Plays::Always => true,
                    };
                    let data = state.frame(&key, still, plays && window.is_window_active(), cx);
                    let placement = place(bounds, data.size(0));
                    let _ = window.paint_image(bounds, placement, corners, data, 0, false);
                }
            },
        )
    }
}
thread_local! {
    /// What `bundled` made: each for a place of its own size.
    static BUNDLED: RefCell<std::collections::HashMap<(&'static str, u32), Arc<RenderImage>>> = RefCell::default();
}
/// A picture that comes with the app, in the middle of its place and made for its size.
pub(super) fn bundled(path: &'static str) -> Canvas<()> {
    canvas(
        |_, _, _| (),
        move |bounds, _, window: &mut Window, cx| {
            let scale = window.scale_factor();
            let place = place_of(bounds, scale);
            let known = BUNDLED.with_borrow(|made| made.get(&(path, place)).cloned());
            let made = || {
                let file = cx.asset_source().load(path).ok()??;
                let picture = image::load_from_memory(&file).ok()?;
                let to = scale::fit((picture.width(), picture.height()), room_of(place));
                let made = drawable(scale::scaled(picture, to)?);
                BUNDLED.with_borrow_mut(|all| all.insert((path, place), made.clone()));
                Some(made)
            };
            if let Some(data) = known.or_else(made) {
                let placement = ObjectFit::Contain.get_bounds(bounds, data.size(0));
                let placement = on_pixels(placement, data.size(0), scale);
                let _ = window.paint_image(placement, placement, px(0.).into(), data, 0, false);
            }
        },
    )
}
/// GPUI takes blue first.
fn drawable(mut picture: image::RgbaImage) -> Arc<RenderImage> {
    for p in picture.pixels_mut() {
        p.0.swap(0, 2)
    }
    Arc::new(RenderImage::new([image::Frame::new(picture)]))
}
/// The longest side of a place on a screen of this scale, in the screen's pixels.
fn longest(place: Bounds<Pixels>, scale: f32) -> u32 {
    let side = place.size.width.max(place.size.height);
    (f32::from(side) * scale).round().max(0.) as u32
}
/// What a picture is asked for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Need {
    Drawn,
    /// The page is empty where it goes.
    First,
    /// It is not on screen yet.
    Ahead,
}
/// Gets the picture and makes it, as large as `room` and not larger than it came.
///
/// A backdrop comes from TMDB in 1280 x 720 or as it is (`originalTmdbImageUrl`), which is ten times the
/// file. Until that is there the small one shows, unless one is there already.
async fn made(
    cache: ImageCache,
    key: Key,
    room: u32,
    first: bool,
    known: bool,
    cinematic: bool,
) -> Option<Decoded> {
    let (address, edge, blur) = key;
    let whole = original_tmdb_image_url(&address);
    let has_whole = whole != address && cache.has(&whole);
    let wide = edge == WIDE_EDGE && whole != address;
    let rough = wide && !known && !has_whole;
    let from = if wide && !rough || blur && has_whole && !cache.has(&address) {
        whole
    } else {
        if rough {
            let cache = cache.clone();
            tokio::spawn(async move { cache.get(&whole).await.is_ok() });
        }
        address
    };
    let file = cache.get(&from).await.ok()?;
    let turns = if first { &FIRST } else { &*DECODERS };
    let turn = turns.acquire().await.ok()?;
    let (stored, bytes) = (file.from_cache, file.bytes);
    let decoded = tokio::task::spawn_blocking(move || decode(bytes, edge, room, blur, cinematic));
    let decoded = decoded.await.ok().flatten();
    drop(turn);
    if decoded.is_none() && stored {
        cache.forget(&from);
    }
    decoded.map(|decoded| Decoded { rough, ..decoded })
}
impl State {
    /// Takes in a picture that was asked for, or that there is none. Returns whether the page is another
    /// one with it.
    fn arrived(&mut self, key: Key, room: u32, made: Option<Decoded>, cx: &mut App) -> bool {
        if !self.pending.remove(&key) {
            return false;
        }
        let before = self.ready.remove(&key);
        let used = before.as_ref().map_or(Used(self.frame, false), |old| old.used);
        let failures = before
            .as_ref()
            .and_then(|old| old.again)
            .map_or(0, |(_, times)| times);
        let Some(made) = made else {
            let again = Some(after_failure(failures));
            let (news, entry) = match before {
                // It stays as it was.
                Some(old) if old.image.is_some() => (false, Entry { again, ..old }),
                _ => (failures == 0, Entry::missing(used, again)),
            };
            self.ready.insert(key, entry);
            return news;
        };
        // The page keeps the color it took from the small file.
        let dominant_rgb = before
            .as_ref()
            .and_then(|old| old.dominant_rgb)
            .or(made.dominant_rgb);
        if let Some(old) = before {
            self.bytes = self.bytes.saturating_sub(old.bytes);
            if let Some(image) = old.image {
                cx.drop_image(image, None);
            }
            if let Some(blurred) = old.blurred {
                cx.drop_image(blurred, None);
            }
        }
        for old in self.make_room(made.bytes) {
            cx.drop_image(old, None);
        }
        self.bytes += made.bytes;
        let entry = Entry {
            used,
            image: Some(made.image),
            blurred: made.blurred,
            bytes: made.bytes,
            dominant_rgb,
            moving: made.moving,
            again: None,
            room: made.larger.then_some(room),
            rough: made.rough,
        };
        self.ready.insert(key, entry);
        true
    }
}
struct Decoded {
    bytes: usize,
    /// It is made from the small file of a larger picture.
    rough: bool,
    /// It came larger than it was made.
    larger: bool,
    moving: Option<Arc<[u8]>>,
    image: Arc<RenderImage>,
    blurred: Option<Arc<RenderImage>>,
    dominant_rgb: Option<u32>,
}
/// `rememberPainterDominantColorState`: the color most of the picture has, as the release counts it.
fn detail_swatch(image: &impl image::GenericImageView<Pixel = image::Rgba<u8>>) -> Option<u32> {
    let color = |x, y| {
        let [r, g, b, a] = image.get_pixel(x, y).0;
        u32::from_be_bytes([a, r, g, b])
    };
    let dominant = nuvio_core::palette::dominant_color_of(color, image.width(), image.height());
    dominant.map(|color| color & 0x00ff_ffff)
}
/// The picture as it is meant to be seen: a camera writes its pictures lying down, and says so.
fn upright(file: &Arc<[u8]>) -> Option<image::DynamicImage> {
    use image::ImageDecoder;
    // One of 7680 x 4320.
    const MOST: u64 = 128 * 1024 * 1024;
    let mut reader = image::ImageReader::new(Cursor::new(file.clone()))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(16_384);
    limits.max_image_height = Some(16_384);
    limits.max_alloc = Some(MOST);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().ok()?;
    if decoder.total_bytes() > MOST {
        return None;
    }
    let turned = decoder.orientation().ok();
    let mut picture = image::DynamicImage::from_decoder(decoder).ok()?;
    if let Some(turned) = turned {
        picture.apply_orientation(turned);
    }
    Some(picture)
}
/// `edge` is what the picture is for, and `room` how large it may be.
fn decode(bytes: Vec<u8>, edge: u32, room: u32, blur: bool, cinematic: bool) -> Option<Decoded> {
    if bytes.len() > 24 * 1024 * 1024 {
        return None;
    }
    let counts = edge == WIDE_EDGE && !blur;
    let backdrop = |image: &image::RgbaImage| (counts && cinematic).then(|| blur_backdrop(image));
    if vector::is_svg(&bytes) {
        let image = vector::draw(&bytes, room_of(room))?;
        let blurred = backdrop(&image);
        let bytes = image.as_raw().len() + blurred.as_ref().map_or(0, |b| b.as_raw().len());
        return Some(Decoded {
            bytes,
            rough: false,
            larger: true,
            moving: None,
            image: drawable(if blur {
                image::imageops::blur(&image, 18.)
            } else {
                image
            }),
            blurred: blurred.map(drawable),
            dominant_rgb: None,
        });
    }
    let file: Arc<[u8]> = bytes.into();
    let original = upright(&file)?;
    let from = (original.width(), original.height());
    let mut to = scale::fit(from, room_of(room));
    if edge & PLACE == 0 && to.0 > from.0 {
        // More pixels than it came with only help up to the usual size.
        let usual = scale::fit(from, room_of(edge));
        to = if usual.0 > from.0 { usual } else { from };
    }
    let larger = !blur && from.0 > to.0;
    // The color is that of the picture as it came, unless it is larger than it is needed.
    let own = (counts && to.0 >= from.0).then(|| detail_swatch(&original));
    let mut image = if blur {
        original.thumbnail(edge, edge).into_rgba8()
    } else {
        scale::scaled(original, to)?
    };
    let dominant_rgb = own.or_else(|| counts.then(|| detail_swatch(&image))).flatten();
    if blur {
        let scale = image.width().max(image.height()) as f32 / 384.;
        let strength = if edge == GLASS_EDGE {
            GLASS_BLUR
        } else {
            (18. * scale).clamp(5., 36.)
        };
        image = image::imageops::blur(&image, strength);
    }
    let blurred = backdrop(&image);
    // A page's backdrop and a hidden picture stay still.
    let moving = (edge < WIDE_EDGE && !blur && moving::moves(&file)).then_some(file);
    let bytes = image.as_raw().len()
        + blurred.as_ref().map_or(0, |b| b.as_raw().len())
        + moving.as_ref().map_or(0, |file| file.len());
    Some(Decoded {
        bytes,
        rough: false,
        larger,
        moving,
        image: drawable(image),
        blurred: blurred.map(drawable),
        dominant_rgb,
    })
}

/// Match upstream `sampleArtwork` + `blurBackdropPixels`: downsample to ~12,544 px and run a
/// 3-pass separable clamped-edge box blur.
fn blur_backdrop(original: &image::RgbaImage) -> image::RgbaImage {
    let area = f64::from(original.width()) * f64::from(original.height());
    let scale = (12_544.0_f64 / area).sqrt().min(1.0);
    let width = ((f64::from(original.width()) * scale).ceil() as u32).max(1);
    let height = ((f64::from(original.height()) * scale).ceil() as u32).max(1);
    // A missing blur would cause another decode on every redraw.
    let mut image = scale::bilinear_rgba(original, (width, height))
        .unwrap_or_else(|| image::imageops::thumbnail(original, width, height));
    let (w, h) = (width as usize, height as usize);
    let radius = (w.min(h) / 12).max(2);
    let count = (radius * 2 + 1) as u32;
    let pixels = image.as_mut();
    let mut scratch = vec![0u8; pixels.len()];
    for _ in 0..3 {
        box_blur_pass(pixels, &mut scratch, w, h, radius, count, true);
        box_blur_pass(&scratch, pixels, w, h, radius, count, false);
    }
    image
}

fn box_blur_pass(
    source: &[u8],
    target: &mut [u8],
    width: usize,
    height: usize,
    radius: usize,
    count: u32,
    horizontal: bool,
) {
    let (len, lines, step, line_step) = if horizontal {
        (width, height, 4, width * 4)
    } else {
        (height, width, width * 4, 4)
    };
    let last = len - 1;
    for line in 0..lines {
        let base = line * line_step;
        let mut sums = [0u32; 4];
        for offset in -(radius as isize)..=(radius as isize) {
            let idx = base + offset.clamp(0, last as isize) as usize * step;
            for c in 0..4 {
                sums[c] += u32::from(source[idx + c]);
            }
        }
        for pos in 0..len {
            let dst = base + pos * step;
            let leaving = base + pos.saturating_sub(radius) * step;
            let entering = base + (pos + radius + 1).min(last) * step;
            for c in 0..4 {
                target[dst + c] = (sums[c] / count) as u8;
                sums[c] = sums[c] + u32::from(source[entering + c]) - u32::from(source[leaving + c]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_what_the_page_misses_is_asked_for_again() {
        let art = Artwork::default();
        let now = Instant::now();
        let later = now + Duration::from_secs(60);
        {
            let mut state = art.0.borrow_mut();
            state.frame = 8;
            for (url, frame, again) in [("shown", 7, now), ("elsewhere", 3, now), ("soon", 7, later)] {
                let entry = Entry::missing(Used(frame, true), Some((again, 1)));
                state.ready.insert((url.into(), 640, false), entry);
            }
        }
        let missed = |now| -> Vec<_> {
            let missed = art.0.borrow().missed(now);
            let mut missed: Vec<_> = missed.into_iter().map(|key| key.0).collect();
            missed.sort();
            missed
        };
        assert_eq!(missed(now), ["shown"]);
        // The name in the place of a logo asks whether it is there, and that keeps it wanted.
        let url = "elsewhere".to_owned();
        assert_eq!(art.logo_url(Some(&url), 640), None);
        assert_eq!(missed(now), ["elsewhere", "shown"]);
        assert_eq!(missed(later), ["elsewhere", "shown", "soon"]);
        art.0.borrow_mut().frame = 20;
        assert!(missed(later).is_empty());
    }
    #[test]
    fn a_banner_covers_its_frame_and_moves_with_the_page() {
        let frame = Bounds::new(point(px(10.), px(20.)), size(px(1000.), px(500.)));
        let still = Pan {
            x: 0.,
            y: 0.,
            zoom: 1.,
            from_top: false,
        };
        // 16:9 over 2:1 is 62.5 px too tall, a fifth of which goes above.
        let picture = size(DevicePixels(1600), DevicePixels(900));
        let placed = still.cover(frame, picture);
        assert_eq!(placed.origin, point(px(10.), px(7.5)));
        assert_eq!(placed.size, size(px(1000.), px(562.5)));
        let moved = Pan {
            x: -30.,
            y: 40.,
            zoom: 1.1,
            from_top: false,
        }
        .cover(frame, picture);
        assert!((f32::from(moved.center().x) - 480.).abs() < 0.01);
        // Its middle line stays where it was, but for the way it moved.
        let line = |b: Bounds<Pixels>| (270. - f32::from(b.top())) / f32::from(b.size.height);
        let pushed = |b: Bounds<Pixels>| (310. - f32::from(b.top())) / f32::from(b.size.height);
        assert!((line(placed) - pushed(moved)).abs() < 1e-4);
    }
    #[test]
    fn a_picture_of_a_camera_stands_upright() {
        use image::{ExtendedColorType, ImageEncoder, codecs::jpeg::JpegEncoder};
        // Twice as wide as high, with its left half red.
        let lying = image::RgbImage::from_fn(64, 32, |x, _| {
            image::Rgb(if x < 32 { [250, 0, 0] } else { [0, 0, 250] })
        });
        let written = |turned: u8| {
            let mut file = Vec::new();
            let mut encoder = JpegEncoder::new_with_quality(&mut file, 95);
            let exif = [
                b"MM\0*\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0".as_slice(),
                &[turned],
                b"\0\0\0\0\0\0",
            ];
            encoder.set_exif_metadata(exif.concat()).unwrap();
            encoder
                .write_image(&lying, 64, 32, ExtendedColorType::Rgb8)
                .unwrap();
            upright(&file.into()).unwrap().into_rgb8()
        };
        assert_eq!(written(1).dimensions(), (64, 32));
        // Turned to the right, what was on the left is on top.
        let turned = written(6);
        assert_eq!(turned.dimensions(), (32, 64));
        assert!(turned.get_pixel(16, 8).0[0] > 200 && turned.get_pixel(16, 56).0[2] > 200);
    }
    #[test]
    fn episode_spoiler_decode_blurs_without_mutating_the_original() {
        let image = image::RgbaImage::from_fn(64, 24, |x, _| {
            let value = if x < 32 { 0 } else { 255 };
            image::Rgba([value, value, value, 255])
        });
        let mut bytes = Cursor::new(Vec::new());
        image.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
        let original = decode(bytes.get_ref().clone(), 64, 64, false, false).unwrap();
        let obscured = decode(bytes.into_inner(), 64, 64, true, false).unwrap();
        let index = (12 * 64 + 31) * 4;
        assert_eq!(original.image.as_bytes(0).unwrap()[index], 0);
        let obscured = obscured.image.as_bytes(0).unwrap();
        assert!(obscured[index] > 80 && obscured[index + 4] < 180);
        assert_eq!(obscured[index + 3], 255);
    }
    #[test]
    fn cinematic_backdrop_uses_upstream_area_and_box_blur() {
        let image = image::RgbaImage::from_fn(1600, 900, |x, _| {
            let value = if x < 800 { 0 } else { 255 };
            image::Rgba([value, value, value, 255])
        });
        let mut bytes = Cursor::new(Vec::new());
        image.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
        assert!(
            decode(bytes.get_ref().clone(), WIDE_EDGE, WIDE_EDGE, false, false)
                .unwrap()
                .blurred
                .is_none()
        );
        let backdrop = decode(bytes.into_inner(), WIDE_EDGE, WIDE_EDGE, false, true).unwrap();
        let hero_size = backdrop.image.size(0);
        assert_eq!((hero_size.width.0, hero_size.height.0), (1920, 1080));
        let blurred = backdrop.blurred.expect("wide backdrop includes blur");
        let size = blurred.size(0);
        assert_eq!((size.width.0, size.height.0), (150, 84));
        let raw = blurred.as_bytes(0).unwrap();
        let seam = (42 * 150 + 74) * 4;
        assert!(raw[seam] > 80 && raw[seam + 4] < 180);
        assert_eq!(raw[3], 255);
        assert_eq!(raw[(83 * 150 + 149) * 4 + 3], 255);
    }
}
