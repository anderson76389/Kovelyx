//! The pictures that are decoded: which stay, and which are asked for again.
use super::moving;
use gpui::RenderImage;
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::{Duration, Instant},
};

/// How much stays of what is out of sight. What is on screen always does: a page with more pictures
/// than this would otherwise load them again and again.
pub(super) const MAX_ITEMS: usize = 640;
/// About as many posters as the release keeps (`ImageMemoryCacheBytes`), which come in the size of
/// their card here.
pub(super) const MAX_RGBA: usize = 160 * 1024 * 1024;
/// How much of that are pictures as wide as the window, once they are out of sight: one takes 8 MB in
/// a usual window and 33 MB on a 4K screen. Home's banner has three, and is shown again after a title.
const WIDE_RGBA: usize = 56 * 1024 * 1024;
/// How large a picture as wide as the window is, in a window that is not wider than that. In a wider
/// one it is as large as the window needs it, but not larger than it came.
pub(super) const WIDE_EDGE: u32 = 1920;
/// How large the picture of a card is where the usual ones are too small for it
/// (`NuvioImageSize.Card`).
const CARD_EDGE: u32 = 640;
/// Instead of an edge: the picture is made for one place on screen, as wide and as tall as the rest of
/// it says, so that it is drawn pixel by pixel.
pub(super) const PLACE: u32 = 1 << 31;

/// An address, the edge of the square its picture fits in, and whether it is blurred.
pub(super) type Key = (String, u32, bool);

pub(super) struct Entry {
    pub(super) used: Used,
    pub(super) image: Option<Arc<RenderImage>>,
    pub(super) blurred: Option<Arc<RenderImage>>,
    pub(super) bytes: usize,
    pub(super) dominant_rgb: Option<u32>,
    /// The file of a picture that moves.
    pub(super) moving: Option<Arc<[u8]>>,
    /// When one that failed is asked for again if it is still drawn, and how often it failed. One with a
    /// picture failed to come larger.
    pub(super) again: Option<(Instant, u32)>,
    /// The room it was made for, when it came larger than that.
    pub(super) room: Option<u32>,
    /// It is a small file that stands in for the one that is meant.
    pub(super) rough: bool,
}
impl Entry {
    /// What stands for a picture that could not be shown.
    pub(super) fn missing(used: Used, again: Option<(Instant, u32)>) -> Self {
        Self {
            used,
            image: None,
            blurred: None,
            bytes: 0,
            dominant_rgb: None,
            moving: None,
            again,
            room: None,
            rough: false,
        }
    }
}
/// The last frame a picture was drawn or missed in, and whether that was on screen: of what only stood
/// ready, less is lost.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Used(pub(super) u64, pub(super) bool);

/// A server that was away may be back soon. An address without a picture is seldom asked again.
pub(super) fn after_failure(times: u32) -> (Instant, u32) {
    let wait = Duration::from_secs(15) * 4_u32.pow(times.min(4));
    (Instant::now() + wait, times + 1)
}

#[derive(Default)]
pub(super) struct State {
    pub(super) budget: Option<usize>,
    pub(super) ready: HashMap<Key, Entry>,
    pub(super) pending: HashSet<Key>,
    pub(super) bytes: usize,
    pub(super) frame: u64,
    /// How wide a picture is that fills the window, and the longest sides of a poster and of a card of
    /// Continue Watching, in pixels of the screen.
    pub(super) window: u32,
    pub(super) cards: [u32; 2],
    pub(super) cinematic: bool,
    pub(super) players: Vec<(Key, moving::Player)>,
    /// When the next frame of one of them is due.
    pub(super) alarm: Option<Instant>,
}

impl State {
    /// Whether the frame that is drawn or the one before it shows this, or would.
    fn seen(&self, entry: &Entry) -> bool {
        entry.used.0 + 1 >= self.frame
    }

    /// Makes room for a picture, but not of one that is on screen: what was not used for longest goes
    /// first.
    pub(super) fn make_room(&mut self, bytes: usize) -> Vec<Arc<RenderImage>> {
        let unseen = |state: &Self, wide: bool| {
            let entries = state.ready.iter().filter(|(_, entry)| !state.seen(entry));
            let entries = entries.filter(|(key, _)| !wide || key.1 == WIDE_EDGE);
            let mut entries: Vec<_> = entries
                .map(|(key, entry)| ((entry.used.1, entry.used.0), key.clone()))
                .collect();
            entries.sort_unstable();
            entries.into_iter().map(|(_, key)| key)
        };
        let mut gone = Vec::new();
        let wide = self
            .ready
            .iter()
            .filter(|(key, entry)| key.1 == WIDE_EDGE && !self.seen(entry));
        let mut wide: usize = wide.map(|(_, entry)| entry.bytes).sum();
        if wide > WIDE_RGBA {
            for key in unseen(self, true) {
                if wide <= WIDE_RGBA {
                    break;
                }
                let old = self.ready.remove(&key);
                wide -= old.as_ref().map_or(0, |old| old.bytes);
                gone.extend(old);
            }
        }
        let freed: usize = gone.iter().map(|old| old.bytes).sum();
        self.bytes = self.bytes.saturating_sub(freed);
        let full = |state: &Self| {
            state.ready.len() >= MAX_ITEMS || state.bytes + bytes > state.budget.unwrap_or(MAX_RGBA)
        };
        if full(self) {
            for key in unseen(self, false) {
                if !full(self) {
                    break;
                }
                if let Some(old) = self.ready.remove(&key) {
                    self.bytes = self.bytes.saturating_sub(old.bytes);
                    gone.push(old);
                }
            }
        }
        gone.into_iter()
            .flat_map(|old| old.image.into_iter().chain(old.blurred))
            .collect()
    }

    /// What the last frame would have shown, had it not failed, and is asked for again now.
    pub(super) fn missed(&self, now: Instant) -> Vec<Key> {
        let late = |entry: &Entry| entry.again.is_some_and(|(again, _)| again <= now);
        let missed = self.ready.iter();
        let missed = missed.filter(|(_, entry)| entry.image.is_none() && late(entry) && self.seen(entry));
        missed.map(|(key, _)| key.clone()).collect()
    }

    /// The edge of the square that such a picture is made for now. `side` is the longest one of its place
    /// on screen, for which the usual size can be too small on a fine screen.
    pub(super) fn room(&self, edge: u32, side: u32) -> u32 {
        /// Few sizes, so that a window or a card that grows does not ask for one after the other.
        const LARGER: [u32; 6] = [640, 960, 1280, 1920, 2560, 3840];
        if edge & PLACE != 0 {
            return edge;
        }
        let usual = match edge {
            WIDE_EDGE => edge.max(self.window),
            384 if self.cards[0] > edge => CARD_EDGE,
            512 if self.cards[1] > edge => CARD_EDGE,
            _ => edge,
        };
        let needed = usual.max(side);
        if needed <= edge || needed == CARD_EDGE {
            return needed;
        }
        let larger = LARGER.into_iter().find(|size| *size >= needed);
        larger.unwrap_or_else(|| needed.next_multiple_of(1280))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(used: u64, bytes: usize) -> Entry {
        let pixels = image::RgbaImage::new(2, 2);
        Entry {
            used: Used(used, true),
            image: Some(Arc::new(RenderImage::new([image::Frame::new(pixels)]))),
            blurred: None,
            bytes,
            dominant_rgb: None,
            moving: None,
            again: None,
            room: None,
            rough: false,
        }
    }
    fn add(state: &mut State, name: &str, edge: u32, entry: Entry) {
        state.bytes += entry.bytes;
        state.ready.insert((name.into(), edge, false), entry);
    }

    #[test]
    fn what_is_on_screen_is_not_loaded_again_and_again() {
        let mut state = State {
            frame: 10,
            ..State::default()
        };
        for n in 0..MAX_ITEMS + 50 {
            assert!(state.make_room(1024).is_empty());
            add(&mut state, &n.to_string(), 384, entry(10, 1024));
        }
        assert_eq!(state.ready.len(), MAX_ITEMS + 50);
        // Another page takes their place.
        state.frame = 12;
        assert_eq!(state.make_room(1024).len(), 51);
        assert_eq!(state.bytes, (MAX_ITEMS - 1) * 1024);
    }

    #[test]
    fn a_banner_and_its_neighbours_stay_while_a_title_is_open() {
        const FULL: usize = 1920 * 1080 * 4;
        let mut state = State {
            frame: 5,
            ..State::default()
        };
        // Those next to the one on screen only stand ready.
        for (name, shown) in [("next", false), ("shown", true), ("before", false)] {
            let mut wide = entry(5, FULL);
            wide.used.1 = shown;
            add(&mut state, name, WIDE_EDGE, wide);
        }
        add(&mut state, "poster", 384, entry(1, 1024));
        for (n, frame) in (0..8).zip(9..) {
            state.frame = frame;
            let gone = state.make_room(FULL).len();
            add(&mut state, &format!("title {n}"), WIDE_EDGE, entry(frame, FULL));
            // There is room for seven of them.
            assert_eq!(gone, usize::from(n >= 6), "{n}");
        }
        let there = |name: &str| state.ready.contains_key(&(name.into(), WIDE_EDGE, false));
        assert!(there("shown") && !there("next") && !there("before"));
        assert!(state.ready.contains_key(&("poster".into(), 384, false)));
    }

    #[test]
    fn a_picture_is_as_large_as_its_place_on_the_screen() {
        let mut state = State {
            window: 1_600,
            cards: [300, 480],
            ..State::default()
        };
        assert_eq!(state.room(WIDE_EDGE, 0), 1_920);
        assert_eq!((state.room(384, 243), state.room(512, 0)), (384, 512));
        // A photograph of 300 dp on a screen of 200 %, and a small mark, which is not made smaller.
        assert_eq!((state.room(384, 900), state.room(128, 20)), (960, 128));
        for (window, wide) in [(1_921, 2_560), (3_440, 3_840), (3_840, 3_840), (5_120, 5_120)] {
            state.window = window;
            assert_eq!(state.room(WIDE_EDGE, 0), wide);
        }
        state.cards = [600, 640];
        assert_eq!((state.room(384, 0), state.room(512, 600)), (640, 640));
        assert_eq!(state.room(PLACE | 7, 0), PLACE | 7);
    }
}
