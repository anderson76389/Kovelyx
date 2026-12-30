//! The account sync of the open profile (`services/sync.rs`). It starts and ends with the profile,
//! and what it brings appears on the page that is open. The other pages read their data again
//! when they are opened.
use super::*;
use crate::services::addon_manifests::Installed;
use futures::future::{Either, join_all, select};
use nuvio_storage::Database;
use services::{
    sync::{Pulled, Sync},
    tracking::Event,
};
use std::{
    pin::pin,
    sync::{Mutex, PoisonError, Weak},
};

/// How long the last changes may take to leave when a profile or the app is closed.
const LAST_SEND: Duration = Duration::from_secs(3);
/// What arrives within this time is shown at once.
const SETTLE: Duration = Duration::from_millis(250);

/// What the services outside still have to be told, after a profile or a player was left.
static LEAVING: Mutex<Vec<tokio::task::JoinHandle<()>>> = Mutex::new(Vec::new());

/// Work that goes on by itself, and that closing the app waits for a little.
pub(super) fn before_exit(work: impl Future<Output = ()> + Send + 'static) {
    let mut left = LEAVING.lock().unwrap_or_else(PoisonError::into_inner);
    left.retain(|task| !task.is_finished());
    left.push(rt().spawn(work));
}

/// Waits for the last changes to be sent. The window is already gone by then.
pub(crate) fn settle_accounts() {
    let left = std::mem::take(&mut *LEAVING.lock().unwrap_or_else(PoisonError::into_inner));
    if !left.is_empty() {
        let _ = rt().block_on(async { tokio::time::timeout(LAST_SEND, join_all(left)).await });
    }
}

impl Desktop {
    /// Ends the sync of this profile once the writes that are finishing are stored and sent.
    pub(super) fn last_send(&mut self) -> Option<impl Future<Output = ()> + Send + 'static + use<>> {
        let writes = join_all(self.finishing.clone()).map(|_| ());
        Some(self.sync.take()?.finish(writes, LAST_SEND))
    }

    pub(super) fn leave_account(&mut self) {
        if let Some(last) = self.last_send() {
            before_exit(last);
        }
    }
}

/// What is about one moment: it is shown in the order it comes and never waits for the rest to settle.
fn told_at_once(event: &Event) -> bool {
    matches!(
        event,
        Event::Step(_) | Event::Speech | Event::Rewatch(_) | Event::Attempt | Event::Tuning | Event::Toast(_)
    )
}

impl Player {
    /// A guest and a local profile have nothing to keep in step.
    pub(super) fn start_sync(&mut self, cx: &mut Context<Self>) {
        let Some(accounts) = self.cloud() else { return };
        let a = self.app();
        a.leave_account();
        let Some(data) = a.data.clone() else { return };
        // Every opening of a profile has a handle of its own.
        let opening = Arc::downgrade(&data.db);
        let account = accounts.clone();
        let (sync, work, mut pulled) = Sync::new(accounts, data);
        a.sync = Some(sync);
        rt().spawn(work);
        cx.spawn(async move |this, cx| {
            while let Some(mut news) = pulled.recv().await {
                cx.background_executor().timer(SETTLE).await;
                while let Ok(more) = pulled.try_recv() {
                    news = news.and(more);
                }
                if !this
                    .update(cx, |v, cx| v.synced(&opening, news, cx))
                    .unwrap_or(false)
                {
                    return;
                }
            }
            // It ended with the profile, or because the account is gone.
            let lost = rt().spawn(async move { account.signed_out_notice().await });
            if lost.await.unwrap_or(false) {
                let _ = this.update(cx, |v, cx| v.session_lost(cx));
            }
        })
        .detach();
    }

    /// Starts the tracking services of the open profile and shows what they change.
    pub(super) fn start_tracking(&mut self, cx: &mut Context<Self>) {
        let Some(data) = self.app().data.clone() else {
            return;
        };
        self.follow_torrents(cx);
        // The sync ends at once for somebody who goes on without an account.
        let guest = self
            .cloud()
            .is_none_or(|accounts| !accounts.has_registered_session());
        let opening = Arc::downgrade(&data.db);
        let mut events = data.tracking_events();
        rt().spawn(async move {
            if guest {
                data.tracking().history_read();
                data.tracking().library_read();
            }
            rt().spawn(data.read_all_manifests());
            // Old plugin repositories are updated once for a profile.
            let _ = data.plugin_repositories().open().await;
            data.tracking().start().await
        });
        cx.spawn(async move |this, cx| {
            while let Some(event) = events.recv().await {
                let mut news = Vec::new();
                let mut settled = None;
                let mut next = Some(event);
                loop {
                    match next.take() {
                        Some(event) if told_at_once(&event) => {
                            let told = this.update(cx, |v, cx| v.told(&opening, event, cx));
                            if !told.unwrap_or(false) {
                                return;
                            }
                        }
                        Some(event) => {
                            news.push(event);
                            settled.get_or_insert_with(|| cx.background_executor().timer(SETTLE));
                        }
                        None => {}
                    }
                    let Some(rest) = settled.as_mut() else { break };
                    match select(pin!(events.recv()), rest).await {
                        Either::Left((Some(event), _)) => next = Some(event),
                        Either::Left((None, _)) | Either::Right(_) => break,
                    }
                }
                if !news.is_empty()
                    && !this
                        .update(cx, |v, cx| v.tracked(&opening, &news, cx))
                        .unwrap_or(false)
                {
                    return;
                }
            }
        })
        .detach();
    }

    /// Reads the service that keeps the progress, if another one did until now (`HomeScreen`,
    /// `TrackingSettingsPage`).
    pub(super) fn follow_tracking_source(&mut self) {
        if let Some(data) = self.app().data.clone() {
            rt().spawn(async move { data.tracking().follow_source().await });
        }
    }

    /// Shows what a service asks or says. Returns whether the profile it is about is still the open one.
    fn told(&mut self, opening: &Weak<Database>, event: Event, cx: &mut Context<Self>) -> bool {
        let playing = self.commands.is_some();
        let Some(a) = self.desktop.as_mut() else {
            return false;
        };
        let Some(data) = a
            .data
            .as_ref()
            .filter(|data| Weak::ptr_eq(&Arc::downgrade(&data.db), opening))
        else {
            return false;
        };
        match event {
            Event::Step(step) => a.stream_page.step = step,
            Event::Speech => self.show_speech_model(),
            Event::Rewatch(open) => self.ask_rewatch(open, cx),
            Event::Attempt => {
                let said = data.engines.usenet.attempt();
                match said {
                    Some(said) if playing => self.toast(said, None, cx),
                    Some(said) => a.notify(said),
                    None => {}
                }
            }
            Event::Toast(key) => {
                let text = crate::locale::resource(cx, key, "").to_owned();
                a.notify(text);
            }
            _ => {}
        }
        cx.notify();
        true
    }

    fn tracked(&mut self, opening: &Weak<Database>, news: &[Event], cx: &mut Context<Self>) -> bool {
        let mut changed = Pulled::default();
        for event in news {
            match event {
                Event::Changed(more) => changed = changed.and(*more),
                Event::Unreachable => {
                    let data = self.desktop.as_ref().and_then(|a| a.data.as_ref());
                    changed.addons |=
                        data.is_some_and(|data| data.installed_addons() == Ok(Installed::Unreachable));
                }
                Event::Accounts
                | Event::Attempt
                | Event::Plugins
                | Event::Tuning
                | Event::Usenet
                | Event::Outcomes
                | Event::Rewatch(_)
                | Event::Ratings
                | Event::Speech
                | Event::Debrid
                | Event::Step(_)
                | Event::Toast(_)
                | Event::Calendar(_) => {}
            }
        }
        if changed.library
            && let Some(data) = self.desktop.as_ref().and_then(|a| a.data.clone())
        {
            // A library can have thousands of titles.
            let shown = rt().spawn_blocking(move || data.show_saved_posters());
            cx.spawn(async move |this, cx| {
                if shown.await.is_ok() {
                    let _ = this.update(cx, |_, cx| cx.notify());
                }
            })
            .detach();
        }
        let open = self.synced(opening, changed, cx);
        if open {
            self.calendar_news(news, changed, cx);
        }
        if open && news.contains(&Event::Accounts) {
            self.read_trackers(cx);
        }
        if open && news.contains(&Event::Debrid) {
            self.read_debrid(cx);
        }
        if open && news.contains(&Event::Plugins) {
            self.plugin_news(cx);
        }
        if open && news.contains(&Event::Usenet) {
            self.usenet_news(cx);
        }
        if open && news.contains(&Event::Outcomes) {
            self.show_outcomes(cx);
        }
        if open && (news.contains(&Event::Accounts) || news.contains(&Event::Ratings)) {
            self.read_title_again(cx);
        }
        open
    }

    /// The window is in front again.
    pub(crate) fn window_returned(&mut self) {
        nuvio_gpui_tracking::usenet_in_front(true);
        if let Some(sync) = self.desktop.as_ref().and_then(|a| a.sync.as_ref()) {
            sync.foreground();
        }
    }

    /// Closing the app waits for the last writes, the account and the presence.
    pub(crate) fn finish_app(&mut self) {
        let Some(a) = self.desktop.as_mut() else { return };
        a.leave_account();
        before_exit(join_all(std::mem::take(&mut a.finishing)).map(|_| ()));
        before_exit(a.download_queue.end());
        before_exit(nuvio_gpui_tracking::end_usenet());
        if let Some(presence) = a.presence.release() {
            before_exit(async move {
                let _ = rt().spawn_blocking(move || presence.shutdown()).await;
            });
        }
    }

    /// Returns whether the profile this is about is still the open one.
    fn synced(&mut self, opening: &Weak<Database>, news: Pulled, cx: &mut Context<Self>) -> bool {
        let Some(a) = self.desktop.as_mut() else {
            return false;
        };
        let Some(data) = a
            .data
            .clone()
            .filter(|data| Weak::ptr_eq(&Arc::downgrade(&data.db), opening))
        else {
            return false;
        };
        if news == Pulled::default() {
            cx.notify();
            return true;
        }
        if !news.settings {
            self.show_synced(news, cx);
            return true;
        }
        let opening = opening.clone();
        let read = rt().spawn(async move { data.reloaded() });
        cx.spawn(async move |this, cx| {
            let fresh = read.await.ok().and_then(Result::ok);
            let _ = this.update(cx, |v, cx| {
                let Some(a) = v.desktop.as_mut() else { return };
                let Some(data) = a
                    .data
                    .as_mut()
                    .filter(|data| Weak::ptr_eq(&Arc::downgrade(&data.db), &opening))
                else {
                    return;
                };
                // Without them the rest of what came is still news.
                if let Some(fresh) = fresh {
                    a.appearance = fresh.appearance;
                    *data = fresh;
                }
                v.show_synced(news, cx);
            });
        })
        .detach();
        true
    }

    fn show_synced(&mut self, news: Pulled, cx: &mut Context<Self>) {
        let titles = news.settings || news.library || news.progress || news.watched;
        if titles {
            self.refresh_downloads();
        }
        if news.servers {
            // The rows of the servers are on Home too.
            self.app().home.complete = false;
            self.read_servers(cx);
        }
        if news.addons {
            self.app().home.complete = false;
        }
        match self.app().page.clone() {
            Page::Section(Section::Home) => {
                self.refresh_home(false, cx);
                if titles {
                    self.check_premieres(Duration::from_millis(500), cx);
                }
            }
            Page::Calendar if titles => self.check_calendar(cx),
            Page::Section(Section::Search) if news.home || news.addons => self.resume_search(cx),
            Page::Section(Section::Addons) if news.addons => self.read_for_page(
                |page| matches!(page, Page::Section(Section::Addons)),
                Data::addon_list,
                |v, rows, _| v.app().addons = rows,
                cx,
            ),
            page if titles && library::saved::shown_on(&page) => {
                self.refresh_library(cx);
                self.refresh_list_manager();
            }
            Page::Details(_) if titles => self.read_title_again(cx),
            page if news.collections && library::editor::is_list(&page) => self.refresh_collections(cx),
            Page::Setting(page) if news.settings || news.home || news.collections || news.addons => {
                settings::reread(self, &page, cx)
            }
            _ => {}
        }
        cx.notify();
    }

    /// Shows what the library, the history and the ratings say now about the title on screen.
    pub(super) fn read_title_again(&mut self, cx: &mut Context<Self>) {
        let Page::Details(title) = &self.app().page else {
            return;
        };
        let (title, shown) = (title.clone(), title.clone());
        self.read_for_page(
            move |page| matches!(page, Page::Details(open) if Arc::ptr_eq(open, &shown)),
            move |data| {
                let saved = data.is_saved(&title.kind, &title.id)?;
                let state = data.details_state(&title)?;
                data.tracking().settle_series(&title);
                Ok((saved, state))
            },
            |v, (saved, state), _| {
                let a = v.app();
                a.saved = saved;
                a.details = state;
            },
            cx,
        );
    }

    /// Reads something again for the open page and shows it there, unless the page was left. What
    /// the user started goes first, and a read it overtook is done again.
    pub(super) fn read_for_page<T: Send + 'static>(
        &mut self,
        here: impl Fn(&Page) -> bool + 'static,
        read: impl Fn(&Data) -> Result<T> + Send + std::marker::Sync + 'static,
        show: impl Fn(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let read = Arc::new(read);
        cx.spawn(async move |this, cx| {
            loop {
                let turn = this.update(cx, |v, _| {
                    let a = v.desktop.as_ref().filter(|a| here(&a.page))?;
                    Some((a.loading, a.generation, a.data.clone()?))
                });
                let Ok(Some((loading, generation, data))) = turn else {
                    return;
                };
                if loading {
                    cx.background_executor().timer(SETTLE).await;
                    continue;
                }
                let read = read.clone();
                let Ok(Ok(found)) = rt().spawn(async move { read(&data) }).await else {
                    return;
                };
                let shown = this.update(cx, |v, cx| {
                    let fits = v
                        .desktop
                        .as_ref()
                        .is_some_and(|a| a.generation == generation && here(&a.page));
                    if fits {
                        show(v, found, cx);
                        cx.notify();
                    }
                    fits
                });
                if !matches!(shown, Ok(false)) {
                    return;
                }
            }
        })
        .detach();
    }
}
