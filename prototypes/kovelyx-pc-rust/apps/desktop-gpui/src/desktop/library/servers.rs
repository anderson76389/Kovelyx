//! The Servers tab of the Library: a shelf for each library the profile chose on its media servers.
use super::saved::PAD;
use crate::{
    desktop::{
        poster_shelf::{self, Room, Shelf},
        *,
    },
    locale::tr,
    locale_format::{Arg, text},
    services::media_servers::failure_key,
};
use gpui::{Div, div, prelude::*, px};

/// `serversLibraryShelves(18)`.
const SHOWN: usize = 18;

#[derive(Default)]
pub(super) struct Servers {
    /// Whether the profile has a server that is on, which is when the tab is there.
    pub(super) any: bool,
    /// None while they are asked for the first time.
    shelves: Option<Vec<(String, Result<Arc<Rail>>)>>,
    run: u64,
}

impl Player {
    /// `loadServerShelves`. The shelves on screen stay unless they are to be read `afresh`.
    pub(super) fn load_server_shelves(&mut self, afresh: bool, cx: &mut Context<Self>) {
        let a = self.app();
        let Some(data) = a.data.clone() else { return };
        let servers = &mut a.library_display.servers;
        if afresh {
            servers.shelves = None;
        }
        servers.run += 1;
        let run = servers.run;
        let work = rt().spawn(async move {
            let libraries = data.server_libraries()?;
            let asked = libraries.into_iter().map(|library| async {
                let name = library.entry.name.clone();
                (name, data.server_page(library, 0).await.map(Arc::new))
            });
            Result::Ok(futures::future::join_all(asked).await)
        });
        cx.spawn(async move |this, cx| {
            let done = work.await;
            let _ = this.update(cx, |v, cx| {
                let Some(a) = v.desktop.as_mut() else { return };
                let servers = &mut a.library_display.servers;
                if servers.run == run {
                    servers.shelves = Some(done.unwrap_or(Ok(Vec::new())).unwrap_or_default());
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }
}

pub(super) fn shelves(a: &Desktop, width: f32, cx: &Context<Player>) -> Vec<Div> {
    let card = |card: Div| div().px(px(PAD)).child(card);
    let Some(shelves) = &a.library_display.servers.shelves else {
        return (0..3).map(|_| home::skeleton_row(a, width, PAD, cx)).collect();
    };
    if !a.home.feed.loading {
        a.home.skeleton_since.set(None);
    }
    if shelves.is_empty() {
        let message =
            "Choose which libraries to show in Settings, under Content & Discovery, then Media servers.";
        return vec![card(state_card::card(
            tr(cx, "library_servers_empty_title", "No libraries selected"),
            tr(cx, "library_servers_empty_message", message),
            a,
        ))];
    }
    let mut page = Vec::new();
    for (index, (name, rail)) in shelves.iter().enumerate() {
        match rail {
            Ok(rail) if rail.items.is_empty() => {}
            Ok(rail) => {
                let shelf = Shelf {
                    items: &rail.items[..rail.items.len().min(SHOWN)],
                    ..poster_shelf::of(rail, index)
                };
                let more = rail.more || rail.items.len() > SHOWN;
                let all = rail.clone();
                let all = move |v: &mut Player, cx: &mut Context<Player>| v.open_catalog(all.clone(), cx);
                let room = Room {
                    width,
                    pad: home::padding(width),
                    scrolls: &a.library_display.scrolls,
                    page: &a.library_scroll,
                };
                let all = more.then_some(all);
                page.push(poster_shelf::listed(shelf, name.clone(), all, room, a, cx));
            }
            Err(error) => {
                let title = text(
                    cx,
                    "library_server_load_failed",
                    "Couldn't load %1$s",
                    &[Arg::Text(name)],
                );
                let failed = state_card::card(title, settings::trackers::message(failure_key(error), cx), a);
                let again = |v: &mut Player, cx: &mut Context<Player>| v.load_server_shelves(true, cx);
                let failed = state_card::with_retry(failed, ("library-server-retry", index), a, cx, again);
                page.push(card(failed));
            }
        }
    }
    page
}
