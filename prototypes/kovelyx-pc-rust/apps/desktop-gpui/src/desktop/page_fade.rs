//! The list of streams fades in and out, as in the release: the page before it goes at the pace the list
//! comes, both over the colour of the window. Any other page takes the place of the one before at once:
//! `NavDisplay` has no transition of its own on a desktop.
use super::{Page, library, motion::standard, people};
use gpui::Window;
use std::time::{Duration, Instant};

/// What the release gives the list of streams.
const STREAMS: Duration = Duration::from_millis(160);

/// What makes a page another one. What is on it may change without that.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Place {
    /// The start, signing in and the profiles, which have transitions of their own.
    Gate,
    Tabs,
    /// A title, and whether there is anything of it yet.
    Title(String, bool),
    Streams,
    People(i64),
    Catalog,
    Calendar,
    Party,
    Editor,
    Folder,
    Downloads(Option<String>),
}

impl Place {
    fn of(page: &Page) -> Self {
        match page {
            Page::Starting | Page::Auth | Page::Profiles(_) | Page::EditProfile(_) => Self::Gate,
            Page::Section(_) | Page::Setting(_) => Self::Tabs,
            Page::Opening(opening) => Self::Title(opening.id().to_owned(), false),
            Page::Details(meta) => Self::Title(meta.id.clone(), true),
            Page::Streams { .. } => Self::Streams,
            Page::People(page) => Self::People(people::subject(page)),
            Page::Catalog(_) => Self::Catalog,
            Page::Calendar => Self::Calendar,
            Page::Party => Self::Party,
            Page::LibraryExtras(library::Screen::Editor(_)) => Self::Editor,
            Page::LibraryExtras(library::Screen::Folder(_)) => Self::Folder,
            Page::LibraryExtras(library::Screen::Downloads(series)) => Self::Downloads(series.clone()),
        }
    }

    /// How long this place takes to give way to `next`.
    fn length(&self, next: &Self) -> Option<Duration> {
        match (self, next) {
            (old, new) if old == new => None,
            (Self::Gate, _) | (_, Self::Gate) => None,
            // The title has come: its page was already there.
            (Self::Title(..), Self::Title(_, true)) if self.same_title(next) => Some(STREAMS),
            (Self::Streams, _) | (_, Self::Streams) => Some(STREAMS),
            _ => None,
        }
    }

    fn same_title(&self, other: &Self) -> bool {
        matches!((self, other), (Self::Title(a, _), Self::Title(b, _)) if a == b)
    }
}

#[derive(Default)]
pub(crate) struct PageFade {
    place: Option<Place>,
    fade: Option<Fade>,
}

struct Fade {
    length: Duration,
    /// From when the new page was seen first: drawing it for the first time can take a while.
    since: Option<Instant>,
}

impl PageFade {
    /// The window showed something else than these pages: there is nothing to fade from.
    pub(crate) fn forget(&mut self) {
        *self = Self::default();
    }

    /// Called for every frame, with the page that is on it and the colour of the window.
    pub(super) fn draw(&mut self, page: &Page, ground: u32, window: &Window, still: bool) {
        keep(!still);
        let place = Place::of(page);
        let old = self.place.replace(place.clone());
        let begins = old.and_then(|old| old.length(&place)).filter(|_| !still);
        if let Some(length) = begins {
            self.fade = Some(Fade { length, since: None });
        }
        let Some(fade) = &mut self.fade else { return };
        let gone = match fade.since {
            Some(since) => since.elapsed(),
            None => Duration::ZERO,
        };
        if begins.is_none() && fade.since.is_none() {
            fade.since = Some(Instant::now());
        }
        if gone >= fade.length {
            self.fade = None;
            return;
        }
        let shown = standard(gone.as_secs_f32() / fade.length.as_secs_f32());
        lay(begins.is_some(), shown, ground);
        window.request_animation_frame();
    }
}

#[cfg(any(windows, target_os = "linux"))]
fn lay(take: bool, shown: f32, ground: u32) {
    #[cfg(windows)]
    use gpui_renderer_d3d11::{LastFrame, lay_last_frame};
    #[cfg(target_os = "linux")]
    use gpui_renderer_wgpu::last_frame::{LastFrame, lay_last_frame};
    let part = |at: u32| (ground >> at & 0xff) as f32 / 255.;
    lay_last_frame(LastFrame {
        take,
        shown,
        ground: [part(16), part(8), part(0)],
    });
}
/// GPUI's own renderer draws on macOS, which cannot do this.
#[cfg(not(any(windows, target_os = "linux")))]
fn lay(_: bool, _: f32, _: u32) {}

/// Windows can be asked for the picture on screen. On Linux it has to be kept in time, and any frame
/// can be the last one of its page: a key, or a press on what covers the page, changes it at once.
fn keep(_fades: bool) {
    #[cfg(target_os = "linux")]
    gpui_renderer_wgpu::last_frame::keep_frame(_fades);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_takes_the_place_of_another_at_once() {
        let title = |id: &str, there| Place::Title(id.to_owned(), there);
        assert_eq!(Place::Tabs.length(&title("a", true)), None);
        assert_eq!(title("a", true).length(&Place::Tabs), None);
        assert_eq!(title("a", true).length(&title("b", true)), None);
        assert_eq!(Place::Tabs.length(&Place::Tabs), None);
        assert_eq!(Place::Gate.length(&Place::Tabs), None);
    }

    #[test]
    fn streams_and_a_title_that_has_come_are_quick() {
        let title = |there| Place::Title("a".to_owned(), there);
        assert_eq!(title(true).length(&Place::Streams), Some(STREAMS));
        assert_eq!(Place::Streams.length(&title(true)), Some(STREAMS));
        assert_eq!(title(false).length(&title(true)), Some(STREAMS));
    }
}
