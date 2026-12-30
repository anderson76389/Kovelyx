//! Native library subroutes. No account data is retained outside the active view stack.
use super::view::col;
use super::{ActivePlayback, Context, Desktop, Page, Player, rt};
mod arrange;
mod cloud;
mod downloads;
mod downloads_button;
mod downloads_view;
pub(in crate::desktop) mod editor;
pub(super) use downloads::{DownloadQueue, stream_download_offered};
pub(super) use downloads_view::overlay as downloads_overlay;
pub(super) mod exchange;
mod folder;
use folder::source_failure;
pub(super) mod folder_card;
pub(super) mod manage;
mod servers;
mod sheet;
use crate::services::{self, library::download_config};
use gpui::{Div, Role, ScrollHandle, div, prelude::*, px, rgb};
use nuvio_core::{
    collections::{Collection, CollectionFolder},
    downloads::DownloadStatus,
};
use std::sync::Arc;
use std::time::Instant;

#[derive(Clone)]
pub(super) enum Screen {
    Editor(editor::Editor),
    Folder(std::rc::Rc<folder::Folder>),
    /// All the downloads, or the ones of the series with this id.
    Downloads(Option<String>),
}

/// The title in the header of a page here, for the ones that have none of their own.
pub(super) fn page_title(page: &Page, cx: &Context<Player>) -> Option<String> {
    let Page::LibraryExtras(screen) = page else {
        return None;
    };
    match screen {
        Screen::Editor(editor::Editor::List(_)) => {
            Some(crate::locale::tr(cx, "collections_header", "Collections").to_owned())
        }
        _ => None,
    }
}

pub(super) fn view(
    screen: &Screen,
    a: &Desktop,
    width: f32,
    window: &gpui::Window,
    cx: &Context<Player>,
) -> Div {
    match screen {
        Screen::Editor(e) => editor::view(e, a, window, cx),
        Screen::Folder(folder) => folder::view(folder, a, width, cx),
        Screen::Downloads(series) => downloads_view::view(series.as_deref(), a, window, cx),
    }
}

/// Whether the page has the window for itself: its own header, scroll and sign of loading.
pub(super) fn own_page(page: &Page) -> bool {
    let Page::LibraryExtras(screen) = page else {
        return false;
    };
    matches!(
        screen,
        Screen::Editor(editor::Editor::Open) | Screen::Folder(_) | Screen::Downloads(_)
    )
}
/// The header of a page of its own, with what the page adds at its end.
pub(super) fn screen_header(
    title: impl Into<gpui::SharedString>,
    end: Option<gpui::Stateful<Div>>,
    a: &Desktop,
    window: &gpui::Window,
    cx: &Context<Player>,
) -> Div {
    use crate::{desktop::dialog, locale::tr};
    use saved::{icon, icon_button};
    let glyph = icon("nav-back", dialog::TEXT);
    let back = tr(cx, "action_back", "Back");
    let back = icon_button("screen-back", back, glyph, a, cx, Player::back_screen);
    let (label, glyph) = if window.is_fullscreen() {
        let label = tr(cx, "action_exit_fullscreen", "Exit fullscreen");
        (label, "icon-fullscreen-exit")
    } else {
        (tr(cx, "action_fullscreen", "Fullscreen"), "icon-fullscreen")
    };
    let glyph = icon(glyph, dialog::TEXT);
    let fullscreen = icon_button("screen-fullscreen", label, glyph, a, cx, |v, cx| {
        let window = v.main_window;
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, window, _| window.toggle_fullscreen());
        });
    });
    let title = super::parts::words(38., 42.)
        .flex_1()
        .min_w_0()
        .truncate()
        .font_weight(gpui::FontWeight::BOLD)
        .text_color(rgb(dialog::TEXT))
        .child(title.into());
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(8.))
        .px(px(16.))
        .pt(px(10.))
        .pb(px(4.))
        .child(back)
        .child(title)
        .child(fullscreen)
        .children(end)
}

/// `HomeCollectionRowSection`: its title leads nowhere, only its folders open.
/// The row of one of the collections on Home.
pub(super) fn home_collection_row(
    list: &Arc<Vec<Collection>>,
    i: usize,
    (width, pad): (f32, f32),
    a: &Desktop,
    cx: &Context<Player>,
) -> Option<Div> {
    let c = list.get(i)?;
    let title = Some(c.title.trim()).filter(|title| !title.is_empty());
    let leads = None::<fn(&mut Player, &mut Context<Player>)>;
    let row = col()
        .gap(px(10.))
        .pb(px(12.))
        .children(title.map(|title| {
            super::poster_shelf::header(("collection-head", i), title.to_owned(), pad, leads, a, cx)
        }))
        .child(folder_card::cards(list, i, (width, pad), a, cx));
    Some(row)
}

impl Player {
    pub(super) fn open_collections(&mut self, cx: &mut Context<Self>) {
        let Some(d) = self.app().data.clone() else { return };
        self.app().navigate(
            Page::LibraryExtras(Screen::Editor(editor::Editor::List(Arc::default()))),
            true,
        );
        self.job(async move { d.collections() }, cx, |v, collections, _| {
            v.app().page = Page::LibraryExtras(Screen::Editor(editor::Editor::List(Arc::new(collections))))
        });
    }
}

pub(super) mod saved;

#[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
thread_local! {
    static TMDB_FIXTURE_BOUNDS: std::cell::RefCell<std::collections::BTreeMap<String, gpui::Bounds<gpui::Pixels>>> =
        const { std::cell::RefCell::new(std::collections::BTreeMap::new()) };
}

#[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
pub(super) fn tmdb_fixture_probe(control: gpui::Stateful<Div>, label: &str) -> gpui::Stateful<Div> {
    let label = label.to_owned();
    control.relative().child(
        gpui::canvas(
            |_, _, _| (),
            move |bounds, _, _, _| {
                TMDB_FIXTURE_BOUNDS.with_borrow_mut(|seen| seen.insert(label.clone(), bounds));
            },
        )
        .absolute()
        .inset_0(),
    )
}

#[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
pub(super) fn tmdb_fixture_position(label: &str) -> gpui::Point<gpui::Pixels> {
    TMDB_FIXTURE_BOUNDS
        .with_borrow(|seen| *seen.get(label).expect(label))
        .center()
}

#[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
mod folder_browse_fixture;
