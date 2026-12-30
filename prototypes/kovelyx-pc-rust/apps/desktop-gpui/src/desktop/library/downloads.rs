//! The downloads of the profile that is open: what the screens know of them, and what the user can
//! do with them (`downloads.svelte.ts`).
use super::*;
use crate::{
    locale::tr,
    services::{
        self, Data, Result,
        downloads::{self, Downloads, Seen, Torrent},
    },
};
use gpui::FocusHandle;
use nuvio_core::{
    downloads::{DownloadEnqueueResult as Added, DownloadItem},
    streams::StreamItem,
};
use std::collections::HashMap;

/// How fast a download was going, and how far it was when that was last worked out.
struct Speed {
    bytes: i64,
    at: i64,
    per_second: Option<i64>,
}

#[derive(Default)]
pub(in crate::desktop) struct DownloadQueue {
    open: Option<Downloads>,
    pub(in crate::desktop) items: Vec<DownloadItem>,
    /// Whether the list was read.
    pub(super) loaded: bool,
    seen: HashMap<String, Seen>,
    speeds: HashMap<String, Speed>,
    torrents: HashMap<String, Torrent>,
    /// A download finished since the downloads were looked at.
    pub(super) unseen: bool,
    /// The one whose actions are open, and the one that is about to be deleted.
    pub(super) actions: Option<(String, FocusHandle)>,
    pub(super) deleting: Option<(String, FocusHandle)>,
}
impl Drop for DownloadQueue {
    fn drop(&mut self) {
        if let Some(open) = self.open.take() {
            rt().spawn(async move { open.close().await });
        }
    }
}
impl DownloadQueue {
    pub(super) fn running(&self) -> bool {
        let mut items = self.items.iter();
        items.any(|item| item.status == DownloadStatus::Downloading)
    }
    pub(super) fn item(&self, id: &str) -> Option<&DownloadItem> {
        self.items.iter().find(|item| item.id == id)
    }
    pub(super) fn seen(&self, item: &DownloadItem) -> Seen {
        self.seen.get(&item.id).copied().unwrap_or_default()
    }
    pub(super) fn speed(&self, item: &DownloadItem) -> Option<i64> {
        let speed = self.speeds.get(&item.id)?.per_second;
        speed.filter(|speed| *speed > 0)
    }

    pub(super) fn torrent(&self, item: &DownloadItem) -> Option<Torrent> {
        self.torrents.get(&item.id).copied()
    }

    /// `applyItems`.
    fn show(&mut self, items: Vec<DownloadItem>, seen: Option<HashMap<String, Seen>>, open: bool) {
        let finished = |item: &DownloadItem| {
            let before = self.items.iter().find(|before| before.id == item.id);
            item.status == DownloadStatus::Completed
                && before.is_some_and(|before| before.status != DownloadStatus::Completed)
        };
        self.unseen = !open && (self.unseen || items.iter().any(finished));
        self.speeds.retain(|id, _| {
            let mut items = items.iter();
            items.any(|item| item.id == *id && item.status == DownloadStatus::Downloading)
        });
        for item in items.iter().filter(|i| i.status == DownloadStatus::Downloading) {
            let (bytes, at) = (item.downloaded_bytes, item.updated_at_epoch_ms);
            let known = self.speeds.get(&item.id);
            let per_second = known.and_then(|known| {
                let (time, received) = (at - known.at, bytes - known.bytes);
                if time <= 0 || received < 0 {
                    return known.per_second;
                }
                let now = received * 1_000 / time;
                Some(known.per_second.map_or(now, |last| (last * 7 + now * 3) / 10))
            });
            let speed = Speed {
                bytes,
                at,
                per_second,
            };
            self.speeds.insert(item.id.clone(), speed);
        }
        (self.items, self.loaded) = (items, true);
        if let Some(seen) = seen {
            self.seen = seen;
        }
    }

    /// Ends the transfers where they are, before the app closes.
    pub(in crate::desktop) fn end(&mut self) -> impl Future<Output = ()> + Send + 'static {
        let open = self.open.take();
        async move {
            if let Some(open) = open {
                open.close().await;
            }
        }
    }
}

fn shown_on(page: &Page) -> bool {
    matches!(page, Page::LibraryExtras(Screen::Downloads(_)))
}

pub(in crate::desktop) fn stream_download_offered(stream: &StreamItem, a: &Desktop) -> bool {
    if crate::services::media_servers::Access::recognizes(stream) {
        let servers = a.data.as_ref().map(|data| &data.engines.servers);
        return stream.behavior_hints.clear_keys.is_none()
            && servers.is_some_and(|servers| servers.can_play(stream));
    }
    // One that cannot be downloaded says why.
    true
}

impl Player {
    /// The downloads of the open profile, whose list is followed from here on.
    fn downloads(&mut self, cx: &mut Context<Self>) -> Option<Downloads> {
        let a = self.app();
        if let Some(open) = &a.download_queue.open {
            return Some(open.clone());
        }
        let data = a.data.clone()?;
        let open = match downloads::folder() {
            Ok(folder) => Downloads::open(data, folder),
            Err(why) => {
                a.notify(why);
                cx.notify();
                return None;
            }
        };
        a.download_queue.open = Some(open.clone());
        let followed = open.clone();
        cx.spawn(async move |this, cx| {
            let mut news = followed.news();
            loop {
                let shown = this.update(cx, |v, _| v.desktop.as_ref().is_some_and(|a| shown_on(&a.page)));
                let Ok(shown) = shown else { return };
                let source = followed.clone();
                let read = rt().spawn(async move {
                    let items = source.items()?;
                    // Nothing else shows how far they were watched.
                    let seen = shown.then(|| source.seen(&items));
                    services::Result::Ok((items, seen))
                });
                let read = read.await;
                let open = this.update(cx, |v, cx| {
                    let Some(a) = v.desktop.as_mut() else { return false };
                    let queue = &mut a.download_queue;
                    if !queue.open.as_ref().is_some_and(|open| open.is(&followed)) {
                        return false;
                    }
                    if let Ok(Ok((items, seen))) = read {
                        queue.show(items, seen, shown);
                        queue.torrents = followed.torrents();
                        cx.notify();
                    }
                    true
                });
                if !open.unwrap_or(false) || news.changed().await.is_err() {
                    return;
                }
            }
        })
        .detach();
        Some(open)
    }

    /// Does something with the downloads, and says what went wrong.
    fn with_downloads<F: Future<Output = services::Result<()>> + Send + 'static>(
        &mut self,
        work: impl FnOnce(Downloads) -> F,
        cx: &mut Context<Self>,
    ) {
        let Some(open) = self.downloads(cx) else { return };
        let work = rt().spawn(work(open));
        cx.spawn(async move |this, cx| {
            if let Ok(Err(why)) = work.await {
                let _ = this.update(cx, |v, cx| {
                    v.app().notify(why);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// The progress or the marks of the titles are others now.
    pub(in crate::desktop) fn refresh_downloads(&mut self) {
        if let Some(open) = &self.app().download_queue.open {
            open.tell();
        }
    }

    pub(in crate::desktop) fn open_downloads(&mut self, cx: &mut Context<Self>) {
        self.show_downloads(None, cx);
    }
    /// All of them, or the ones of a series.
    pub(super) fn show_downloads(&mut self, series: Option<String>, cx: &mut Context<Self>) {
        let Some(open) = self.downloads(cx) else { return };
        let a = self.app();
        a.download_queue.unseen = false;
        // A link to the page that is open leads nowhere else.
        let open_already =
            matches!(&a.page, Page::LibraryExtras(Screen::Downloads(shown)) if *shown == series);
        if !open_already {
            a.navigate(Page::LibraryExtras(Screen::Downloads(series)), true);
        }
        open.tell();
        cx.notify();
    }

    pub(in crate::desktop) fn download_listed_stream(
        &mut self,
        binding: &crate::desktop::streams::BoundRow,
        cx: &mut Context<Self>,
    ) {
        let a = self.app();
        let row = binding.current(a, false);
        let Some((title, video, stream)) = row.filter(|(_, _, stream)| stream_download_offered(stream, a))
        else {
            return;
        };
        let (title, video, stream) = (title.clone(), video.to_owned(), stream.clone());
        let Some(open) = self.downloads(cx) else { return };
        let work = rt().spawn(async move { open.add(&title, &video, &stream).await });
        cx.spawn(async move |this, cx| {
            let Ok(added) = work.await else { return };
            let _ = this.update(cx, |v, cx| {
                let said = match added {
                    Ok(added) => said(added, cx).to_owned(),
                    Err(why) => crate::locale_format::message(cx, &why),
                };
                v.app().notify(said);
                cx.notify();
            });
        })
        .detach();
    }

    /// `toggleDownloadTransfer`.
    pub(super) fn toggle_download(&mut self, id: &str, cx: &mut Context<Self>) {
        let queue = &self.app().download_queue;
        let Some(status) = queue.item(id).map(|item| item.status) else {
            return;
        };
        let id = id.to_owned();
        let turn = move |open: Downloads| async move {
            match status {
                DownloadStatus::Downloading => open.pause(&id).await,
                DownloadStatus::Paused | DownloadStatus::Failed => open.resume(&id).await?,
                DownloadStatus::Completed => {}
            }
            Ok(())
        };
        self.with_downloads(turn, cx);
    }
    pub(super) fn toggle_all_downloads(&mut self, cx: &mut Context<Self>) {
        let running = self.app().download_queue.running();
        let turn = move |open: Downloads| async move {
            if running {
                open.pause_all().await;
                return Ok(());
            }
            open.resume_all().await
        };
        self.with_downloads(turn, cx);
    }

    pub(super) fn open_download_actions(&mut self, id: &str, cx: &mut Context<Self>) {
        let focus = cx.focus_handle();
        self.focus_soon(focus.clone(), cx);
        self.app().download_queue.actions = Some((id.to_owned(), focus));
        cx.notify();
    }
    pub(super) fn ask_to_delete_download(&mut self, id: &str, cx: &mut Context<Self>) {
        let focus = cx.focus_handle();
        self.focus_soon(focus.clone(), cx);
        let queue = &mut self.app().download_queue;
        (queue.actions, queue.deleting) = (None, Some((id.to_owned(), focus)));
        cx.notify();
    }
    pub(super) fn delete_download(&mut self, id: String, cx: &mut Context<Self>) {
        self.with_downloads(|open| async move { open.remove(&id).await }, cx);
    }
    pub(super) fn close_download_actions(&mut self, cx: &mut Context<Self>) {
        self.app().download_queue.actions = None;
        cx.notify();
    }
    /// Closes what is open over the downloads.
    pub(in crate::desktop) fn dismiss_download_modal(
        &mut self,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let queue = &mut self.app().download_queue;
        let open = queue.deleting.take().is_some() || queue.actions.take().is_some();
        if open {
            self.focus.focus(window, cx);
            cx.notify();
        }
        open
    }

    pub(super) fn open_download_folder(&mut self, cx: &mut Context<Self>) {
        let made = downloads::folder().and_then(|folder| {
            std::fs::create_dir_all(&folder).map_err(|why| why.to_string())?;
            Ok(folder)
        });
        match made {
            Ok(folder) => cx.open_with_system(&folder),
            Err(_) => {
                let failed = "Couldn't open downloads folder";
                let failed = tr(cx, "downloads_open_directory_failed", failed);
                self.app().notify(failed.into());
                cx.notify();
            }
        }
    }

    pub(super) fn play_download(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(open) = self.downloads(cx) else { return };
        let Some(d) = self.app().data.clone() else { return };
        let writes = self.app().finishing.clone();
        self.job(
            async move {
                futures::future::join_all(writes).await;
                let (path, session) = open.playback(&id)?;
                let cfg = download_config(&path, &downloads::folder()?, d.resume(&session)?)?;
                if let Some(opened) = d.download_outside(&cfg, &session).await {
                    return Ok(Err(opened));
                }
                Ready::new(d, session, cfg).map(Ok)
            },
            cx,
            |v, ready, cx| match ready {
                Ok(ready) => v.play_ready(ready, cx),
                Err(opened) => v.opened_outside(opened, None, cx),
            },
        );
    }

    pub(super) fn play_ready(&mut self, ready: Ready, cx: &mut Context<Self>) {
        let Ready {
            data,
            session,
            cfg,
            prefs,
            tracking,
        } = ready;
        let navigation = crate::desktop::playback_navigation::Preferences::from(&prefs);
        let (interface, resize_mode) = (prefs.interface, prefs.resize_mode);
        let start = (cfg.initial_position_ms, cfg.initial_progress_fraction);
        let title = crate::desktop::party::title(&session, None, &cfg.source_url, &[]);
        let subtitles = data.play_subtitles(&cfg, Some((&session, &StreamItem::default())));
        let tracks = crate::player::TrackPreferences::from_profile(prefs)
            .with_subtitles(subtitles)
            .with_video_delay(data.db.clone(), data.profile, &session.video_id);
        self.open_config_with_tracks(cfg, session.title.clone(), tracks, resize_mode, cx);
        self.interface = interface;
        self.app().playback_navigation.preferences = navigation;
        if self.commands.is_none() {
            return;
        }
        self.set_party_title(title, cx);
        self.find_segments(&session, start.0, start.1, cx);
        self.find_warnings(&session, cx);
        let (sink, mut samples) = tokio::sync::watch::channel(None);
        let writer = rt().spawn(async move {
            while samples.changed().await.is_ok() {
                let sample = samples.borrow_and_update().clone();
                if let Some(progress) = sample
                    && data.record(&session, &progress).is_err()
                {
                    eprintln!("Nuvio could not save the playback progress.");
                }
            }
        });
        self.app().active = Some(ActivePlayback {
            writer,
            sink,
            tracking: Some(tracking),
            last: Instant::now(),
            paused: false,
            _torrent: None,
            usenet: None,
            usenet_started: false,
            elsewhere: None,
            server: None,
        });
    }
}

/// A file with no addon behind it, ready to play: a download, or one from the cloud.
pub(super) struct Ready {
    data: Data,
    session: nuvio_trackers::WatchProgressPlaybackSession,
    cfg: nuvio_core::PlayerInitConfig,
    prefs: crate::services::settings::PlaybackPreferences,
    tracking: services::tracking::Watching,
}
impl Ready {
    pub(super) fn new(
        data: Data,
        session: nuvio_trackers::WatchProgressPlaybackSession,
        mut cfg: nuvio_core::PlayerInitConfig,
    ) -> Result<Self> {
        let prefs = data.native_playback_settings()?;
        prefs.configure(&mut cfg);
        let tracking = data.watch_playback(&session);
        Ok(Self {
            data,
            session,
            cfg,
            prefs,
            tracking,
        })
    }
}

fn said(added: Added, cx: &gpui::App) -> &'static str {
    let english = match added {
        Added::Started => "Download started",
        Added::Replaced => "Replaced previous download",
        Added::MissingUrl => "No direct stream link available",
        Added::UnsupportedFormat => "Unsupported stream format for downloads",
        Added::P2pDisabled => "Turn on P2P streaming in settings to download torrents",
    };
    tr(cx, added.toast_key(), english)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str, status: DownloadStatus, bytes: i64, at: i64) -> DownloadItem {
        DownloadItem {
            id: id.into(),
            status,
            downloaded_bytes: bytes,
            updated_at_epoch_ms: at,
            ..Default::default()
        }
    }

    #[test]
    fn a_finished_download_is_news_until_the_downloads_are_open() {
        use DownloadStatus::{Completed, Downloading};
        let mut queue = DownloadQueue::default();
        let show =
            |queue: &mut DownloadQueue, status, open| queue.show(vec![item("a", status, 0, 0)], None, open);
        show(&mut queue, Completed, false);
        assert!(!queue.unseen, "it was there before");
        show(&mut queue, Downloading, false);
        assert!(queue.running());
        show(&mut queue, Completed, false);
        assert!(queue.unseen && !queue.running());
        show(&mut queue, Completed, false);
        assert!(queue.unseen);
        show(&mut queue, Completed, true);
        assert!(!queue.unseen);
    }

    #[test]
    fn the_speed_follows_what_arrives() {
        use DownloadStatus::{Downloading, Paused};
        let mut queue = DownloadQueue::default();
        let show = |queue: &mut DownloadQueue, status, bytes, at| {
            queue.show(vec![item("a", status, bytes, at)], None, false);
            queue.speed(&queue.items[0])
        };
        assert_eq!(show(&mut queue, Downloading, 1_000, 0), None);
        assert_eq!(show(&mut queue, Downloading, 3_000, 1_000), Some(2_000));
        // The same news twice is no reason to slow down.
        assert_eq!(show(&mut queue, Downloading, 3_000, 1_000), Some(2_000));
        assert_eq!(show(&mut queue, Downloading, 7_000, 2_000), Some(2_600));
        assert_eq!(show(&mut queue, Paused, 7_000, 3_000), None);
        assert_eq!(show(&mut queue, Downloading, 7_000, 4_000), None);
    }
}
