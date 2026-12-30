//! What the user chose for the pictures of cards: posters of their own, with the title's where one did
//! not load (`CustomPosterFallbackInterceptor`), and whether the ones that can move do.
use super::{
    art::{Artwork, Plays},
    *,
};
use nuvio_core::poster::AnimatedArtworkMode;
use services::own_posters::Screen;

impl Desktop {
    /// The pictures of cards (`rememberAnimatedArtworkAnimation`).
    pub(super) fn card_art(&self) -> Artwork {
        let mode = self.data.as_ref().map(|data| data.poster.animated_artwork_mode);
        self.artwork.playing(match mode.unwrap_or_default() {
            AnimatedArtworkMode::Always => Plays::Always,
            AnimatedArtworkMode::OnHover => Plays::Under,
            AnimatedArtworkMode::Off => Plays::Never,
        })
    }
    /// The screen whose cards are drawn now.
    fn poster_screen(&self) -> Option<Screen> {
        Some(match &self.page {
            Page::Section(Section::Home) => Screen::Home,
            Page::Section(Section::Search) => Screen::Search,
            Page::Section(Section::Library) => Screen::Library,
            Page::Catalog(rail) if library::saved::list_of(rail).is_some() => Screen::Library,
            Page::Catalog(_) => Screen::Home,
            Page::LibraryExtras(library::Screen::Folder(_)) => Screen::Collections,
            Page::Details(_) | Page::People(_) => Screen::Details,
            _ => return None,
        })
    }
    /// The pictures its card shows here, and nothing else of the title, when they are the user's own.
    pub(super) fn own_title(&self, m: &MetaPreview) -> Option<MetaPreview> {
        let own = &self.data.as_ref()?.own_posters;
        if own.pattern().is_empty() {
            return None;
        }
        let screen = self.poster_screen()?;
        // The library may know a title that has another name here.
        let known = (screen == Screen::Library && !m.id.starts_with("tt"))
            .then(|| self.library_display.entry(&m.kind, &m.id))
            .flatten();
        own.title(m, known.and_then(|item| item.imdb_id.as_deref()), screen)
    }
    /// What `pick` finds in the user's own version of something, or in the usual one when that has
    /// nothing or its picture did not load.
    pub(super) fn own_or<'a, T, P>(
        &self,
        own: Option<&'a T>,
        usual: &'a T,
        edge: u32,
        pick: impl Fn(&'a T) -> P,
    ) -> P
    where
        P: Pictured,
    {
        let loads = |url: &str| self.artwork.variant_outcome(url, edge) != Some(false);
        let found = own.map(&pick).filter(|found| found.picture().is_some_and(loads));
        found.unwrap_or_else(|| pick(usual))
    }
}
/// Something with the address of a picture.
pub(super) trait Pictured {
    fn picture(&self) -> Option<&str>;
}
impl Pictured for Option<&str> {
    fn picture(&self) -> Option<&str> {
        *self
    }
}
impl<T> Pictured for (Option<&str>, T) {
    fn picture(&self) -> Option<&str> {
        self.0
    }
}
