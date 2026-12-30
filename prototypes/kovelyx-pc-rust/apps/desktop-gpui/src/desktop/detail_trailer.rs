//! The trailers of a title (`DetailTrailersSection`): their kinds in a menu, and those of the
//! chosen one in a row. Each plays in a sheet over the page.
use super::*;
use crate::locale::tr;
use crate::locale_format::{Arg, text};
use gpui::{
    Bounds, Div, FontWeight, KeyDownEvent, Pixels, Role, Stateful, anchored, deferred, div, px, rgb, rgba,
    svg,
};
use nuvio_core::meta::MetaTrailer;
use std::{
    cell::{Cell, OnceCell},
    rc::Rc,
};

mod sheet;
pub(super) use sheet::overlay;

const INK: u32 = 0xf5f7f8;
const MUTED: u32 = 0x969ca3;
const SCALE: f32 = 1.08;
/// The arrow keys' step (`SEEK_STEP_MS`).
const STEP: i64 = 10_000;

/// The sheet of a trailer.
pub(super) struct Modal {
    title: Arc<MetaDetails>,
    selected: MetaTrailer,
    pub(super) failed: bool,
    fullscreen: bool,
    /// What the window was before the trailer filled it.
    window_fullscreen: bool,
    /// The controls are asked for, and since when.
    controls: bool,
    touched: Instant,
    veil: Cell<Option<motion::Glide>>,
    /// Where the pointer holds the seek bar, from 0 to 1.
    scrub: Option<f32>,
    track: Rc<Cell<Option<Bounds<Pixels>>>>,
    focus: OnceCell<gpui::FocusHandle>,
}

impl Modal {
    pub(super) fn matches(&self, page: &Page) -> bool {
        matches!(page, Page::Details(m) if Arc::ptr_eq(m, &self.title))
    }
}

fn label(t: &MetaTrailer, cx: &gpui::App) -> String {
    let named = [t.display_name.as_deref(), Some(t.name.as_str())];
    let named = named.into_iter().flatten().find(|name| !name.trim().is_empty());
    named.map_or_else(|| tr(cx, "detail_tab_trailer", "Trailer").into(), str::to_owned)
}

/// What the trailer is, by its own word for it.
fn kind_of<'a>(t: &'a MetaTrailer, trailer: &'a str) -> &'a str {
    if t.kind.trim().is_empty() {
        trailer
    } else {
        &t.kind
    }
}

/// The kinds in the order their first trailers have, and the one that is shown.
fn kinds<'a>(
    trailers: &'a [MetaTrailer],
    chosen: Option<&str>,
    trailer: &'a str,
) -> (Vec<(&'a str, usize)>, &'a str) {
    let mut kinds: Vec<(&str, usize)> = Vec::new();
    for t in trailers {
        let kind = kind_of(t, trailer);
        match kinds.iter_mut().find(|(known, _)| *known == kind) {
            Some((_, count)) => *count += 1,
            None => kinds.push((kind, 1)),
        }
    }
    let find = |same: &dyn Fn(&str) -> bool| kinds.iter().map(|(kind, _)| *kind).find(|kind| same(kind));
    let shown = find(&|kind| Some(kind) == chosen)
        .or_else(|| find(&|kind| kind.to_lowercase() == trailer.to_lowercase()))
        .or_else(|| kinds.first().map(|(kind, _)| *kind));
    (kinds.clone(), shown.unwrap_or(trailer))
}

impl Player {
    pub(super) fn open_detail_trailer(&mut self, trailer: MetaTrailer, cx: &mut Context<Self>) {
        let a = self.app();
        let Page::Details(meta) = &a.page else { return };
        // Only accept a selection still present in the visible title.
        if !meta.trailers.contains(&trailer) || nuvio_core::library::is_server_item_id(Some(&meta.id)) {
            return;
        }
        let title = meta.clone();
        let again = a.home.detail_trailer.take();
        a.details_ui.trailer_menu = false;
        a.home.detail_trailer = Some(Modal {
            title: title.clone(),
            selected: trailer.clone(),
            failed: false,
            fullscreen: again.as_ref().is_some_and(|modal| modal.fullscreen),
            window_fullscreen: again.as_ref().is_some_and(|modal| modal.window_fullscreen),
            controls: true,
            touched: Instant::now(),
            veil: Cell::new(None),
            scrub: None,
            track: Default::default(),
            focus: again.map(|modal| modal.focus).unwrap_or_default(),
        });
        self.play_in_sheet(title, trailer, cx);
        cx.notify();
    }

    fn close_trailer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .app()
            .home
            .detail_trailer
            .as_ref()
            .is_some_and(|modal| modal.fullscreen)
        {
            self.trailer_fullscreen(window, cx);
        }
        self.end_home_preview(cx);
        self.focus.clone().focus(window, cx);
        cx.notify();
    }

    /// Fills the window with the trailer, and the screen with the window. Leaving gives the window
    /// back what it was.
    fn trailer_fullscreen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(modal) = self.app().home.detail_trailer.as_mut() else {
            return;
        };
        modal.fullscreen = !modal.fullscreen;
        modal.touched = Instant::now();
        let full = window.is_fullscreen();
        let wanted = if modal.fullscreen {
            modal.window_fullscreen = full;
            true
        } else {
            modal.window_fullscreen
        };
        if full != wanted {
            window.toggle_fullscreen();
        }
        cx.notify();
    }

    fn toggle_trailer(&mut self, cx: &mut Context<Self>) {
        let home = &mut self.app().home;
        if let Some(modal) = home.detail_trailer.as_mut() {
            modal.controls = true;
            modal.touched = Instant::now();
        }
        home.trailer_preview.send(crate::player::Command::Toggle);
        cx.notify();
    }

    fn seek_trailer(&mut self, position: i64, cx: &mut Context<Self>) {
        let preview = &mut self.app().home.trailer_preview;
        let position = position.clamp(0, preview.playback.duration_ms.max(0));
        if preview.send(crate::player::Command::SeekTo(position)) {
            // The bar stays where it was put until the player is there.
            Arc::make_mut(&mut preview.playback).position_ms = position;
            cx.notify();
        }
    }

    pub(super) fn detail_trailer_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let home = &self.app().home;
        let Some(modal) = home.detail_trailer.as_ref() else {
            return false;
        };
        let at = home.trailer_preview.playback.position_ms;
        let plain = !event.keystroke.modifiers.modified();
        match event.keystroke.key.as_str() {
            "escape" if modal.fullscreen => self.trailer_fullscreen(window, cx),
            "escape" => self.close_trailer(window, cx),
            "f11" => self.trailer_fullscreen(window, cx),
            "f" if plain => self.trailer_fullscreen(window, cx),
            "space" if plain && !event.is_held => self.toggle_trailer(cx),
            "left" if plain => self.seek_trailer(at - STEP, cx),
            "right" if plain => self.seek_trailer(at + STEP, cx),
            _ => return true, // the shell must not navigate underneath the trailer
        }
        cx.stop_propagation();
        cx.notify();
        true
    }
}

/// Whether the title has trailers to show.
pub(super) fn any(m: &MetaDetails) -> bool {
    !m.trailers.is_empty() && !nuvio_core::library::is_server_item_id(Some(&m.id))
}

/// `trailerSectionSizing`.
#[derive(Clone, Copy)]
struct Size {
    card: f32,
    gap: f32,
    corner: f32,
    pad: (f32, f32),
    icon: f32,
    title: f32,
    year: f32,
}
impl Size {
    fn new(width: f32) -> Self {
        let (card, gap, corner, pad, icon, title, year) = if width >= 1200. {
            (280., 16., 20., (14., 8.), 22., 16., 14.)
        } else if width >= 1024. {
            (260., 14., 18., (12., 6.), 20., 15., 13.)
        } else if width >= 768. {
            (240., 12., 16., (10., 5.), 18., 14., 12.)
        } else {
            (200., 12., 16., (10., 5.), 18., 12., 10.)
        };
        Self {
            card,
            gap,
            corner,
            pad,
            icon,
            title,
            year,
        }
    }
}

fn menu(kinds: &[(&str, usize)], shown: &str, a: &Desktop, cx: &Context<Player>) -> Stateful<Div> {
    let palette = shell::colors(a);
    let accent = palette.secondary.to_rgb_u32();
    let mut list = div()
        .id("trailer-kinds")
        .role(Role::Menu)
        .occlude()
        .min_w(px(180.))
        .py(px(8.))
        .rounded(px(20.))
        .border_1()
        .border_color(rgba(0xffffff1a))
        .bg(rgb(palette.background_card.to_rgb_u32()))
        .on_mouse_down_out(cx.listener(|v, _, _, cx| {
            v.app().details_ui.trailer_menu = false;
            cx.stop_propagation();
            cx.notify();
        }));
    for (n, (kind, count)) in kinds.iter().enumerate() {
        let selected = *kind == shown;
        let name = text(
            cx,
            "detail_trailer_category_count",
            "%1$s (%2$d)",
            &[Arg::Text(kind), Arg::Number(*count as i32)],
        );
        let kind = (*kind).to_owned();
        list = list.child(
            div()
                .id(("trailer-kind", n))
                .role(Role::MenuItem)
                .aria_label(name.clone())
                .aria_selected(selected)
                .cursor_pointer()
                .mx(px(8.))
                .p(px(12.))
                .rounded(px(12.))
                .flex()
                .items_center()
                .gap(px(12.))
                .one_line(15. * SCALE, 22. * SCALE)
                .whitespace_nowrap()
                .text_color(rgb(INK))
                .hover(|s| s.bg(rgba(INK << 8 | 20)))
                .when(selected, |item| {
                    item.bg(rgba(accent << 8 | 20)).font_weight(FontWeight::SEMIBOLD)
                })
                .child(div().flex_1().child(name))
                .when(selected, |item| {
                    item.child(svg().path("icon-check").size(px(20.)).text_color(rgb(accent)))
                })
                .on_click(cx.listener(move |v, _, _, cx| {
                    let ui = &mut v.app().details_ui;
                    ui.trailer_kind = Some(kind.clone());
                    ui.trailer_menu = false;
                    cx.notify();
                })),
        );
    }
    list
}

/// The heading, when the section has one, and the button that lists the kinds.
fn header(
    kinds: &[(&str, usize)],
    shown: &str,
    size: Size,
    title: Option<Div>,
    a: &Desktop,
    cx: &Context<Player>,
) -> Div {
    let toggle = |v: &mut Player, cx: &mut Context<Player>| {
        let open = &mut v.app().details_ui.trailer_menu;
        *open = !*open;
        cx.notify();
    };
    let button = div()
        .id("trailer-kind-menu")
        .role(Role::Button)
        .aria_label(shown.to_owned())
        .aria_expanded(a.details_ui.trailer_menu)
        .cursor_pointer()
        .px(px(size.pad.0))
        .py(px(size.pad.1))
        .rounded(px(size.corner))
        .flex()
        .items_center()
        .gap(px(6.))
        .bg(rgba(INK << 8 | 20))
        .hover(|s| s.bg(rgba(INK << 8 | 40)))
        .one_line(14. * SCALE, 18. * SCALE)
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(INK))
        .child(shown.to_owned())
        .child(
            svg()
                .path("dropdown-chevron")
                .size(px(size.icon))
                .text_color(rgb(MUTED)),
        )
        .on_click(cx.listener(move |v, _, _, cx| toggle(v, cx)));
    let button = spatial::target(button, "trailer-kind-menu".into(), a, cx, toggle);
    let mut anchor = div().relative().flex_none().child(button);
    if a.details_ui.trailer_menu {
        let list = anchored()
            .snap_to_window_with_margin(crate::title_bar::menu_margin())
            .child(menu(kinds, shown, a, cx));
        anchor = anchor.child(deferred(
            div()
                .absolute()
                .left_0()
                .top(px(18. * SCALE + size.pad.1 * 2. + 6.))
                .child(list),
        ));
    }
    div()
        .flex()
        .items_center()
        .gap(px(10.))
        .children(title)
        .child(anchor)
}

fn card(
    n: usize,
    t: &MetaTrailer,
    m: &MetaDetails,
    size: Size,
    a: &Desktop,
    cx: &Context<Player>,
) -> Stateful<Div> {
    let name = label(t, cx);
    let data = a.data.as_ref();
    let radius = data.map_or(12., |d| d.poster.corner_radius_dp.clamp(0, 32) as f32);
    let own = services::trailer::thumbnail(t);
    let picture = own.or_else(|| m.background.clone().or_else(|| m.poster.clone()));
    let cache = data.and_then(|d| d.images.clone());
    let (clicked, chosen) = (t.clone(), t.clone());
    let key = format!("detail-trailer:{n}");
    let ring = shell::colors(a).focus_ring.to_rgb_u32();
    let edged = data.is_some_and(|d| d.card_depth.trailers_enabled);
    let thumb = div()
        .relative()
        .w_full()
        .h(px((size.card * 9. / 16.).round()))
        .rounded(px(radius))
        .overflow_hidden()
        .bg(rgb(shell::colors(a).background_card.to_rgb_u32()))
        .children(
            cache
                .zip(picture)
                .map(|(cache, url)| a.artwork.panel(cache, url, 480, radius).size_full()),
        )
        .child(
            div()
                .absolute()
                .inset_0()
                .rounded(px(radius))
                .bg(rgba(0x00000033)),
        )
        .children(poster_card::depth(a, radius, edged))
        .child(a.spatial.ring(key.clone(), radius, ring));
    let year = t.published_at.as_deref().and_then(|date| date.get(..4));
    let year = year.filter(|year| !year.trim().is_empty());
    let card = div()
        .id(("detail-trailer", n))
        .role(Role::Button)
        .aria_label(name.clone())
        .cursor_pointer()
        .flex_none()
        .w(px(size.card))
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(thumb)
        .child(
            div()
                .lines(size.title * SCALE, 20. * SCALE)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(INK))
                .line_clamp(2)
                .text_ellipsis()
                .child(name),
        )
        .children(year.map(|year| {
            div()
                .lines(size.year * SCALE, 16. * SCALE)
                .text_color(rgb(MUTED))
                .child(year.to_owned())
        }))
        .on_click(cx.listener(move |v, _, _, cx| v.open_detail_trailer(clicked.clone(), cx)));
    spatial::bare_target(card, key, a, cx, move |v, cx| {
        v.open_detail_trailer(chosen.clone(), cx)
    })
}

/// `width` is the page's, and `title` the section's heading unless a tab names it.
pub(super) fn section(
    m: &MetaDetails,
    a: &Desktop,
    width: f32,
    pad: f32,
    title: Option<Div>,
    cx: &Context<Player>,
) -> Div {
    let size = Size::new(width - pad * 2.);
    let trailer = tr(cx, "detail_tab_trailer", "Trailer");
    let (kinds, shown) = kinds(&m.trailers, a.details_ui.trailer_kind.as_deref(), trailer);
    let chosen = m.trailers.iter().filter(|t| kind_of(t, trailer) == shown);
    let cards = chosen.enumerate().map(|(n, t)| card(n, t, m, size, a, cx));
    let row = div()
        .flex()
        .items_start()
        .gap(px(size.gap))
        .px(px(pad))
        .children(cards);
    let shelf = a.details_ui.rows.shelf(
        "detail-trailers",
        home_scroll::ShelfKey::Collection(format!("title-trailers-{shown}")),
        row,
        &a.series_ui.page_scroll,
        pad,
        shell::colors(a).background_card.to_rgb_u32(),
        cx.listener(|_, _, _, cx| cx.notify()),
    );
    div()
        .flex()
        .flex_col()
        .gap(px(14.))
        .child(header(&kinds, shown, size, title, a, cx).px(px(pad)))
        .child(shelf)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn trailer(kind: &str) -> MetaTrailer {
        MetaTrailer {
            kind: kind.into(),
            ..Default::default()
        }
    }

    #[test]
    fn trailers_come_first_and_the_other_kinds_keep_their_order() {
        let all = [trailer("Clip"), trailer("Trailer"), trailer(""), trailer("Clip")];
        let (list, shown) = kinds(&all, None, "Trailer");
        assert_eq!(list, [("Clip", 2), ("Trailer", 2)]);
        assert_eq!(shown, "Trailer");
        assert_eq!(kinds(&all, Some("Clip"), "Trailer").1, "Clip");
        assert_eq!(kinds(&all, Some("Gone"), "Trailer").1, "Trailer");
        assert_eq!(kinds(&all[..1], None, "Trailer").1, "Clip");
    }
}
