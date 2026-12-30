//! Offline downloads (`DownloadsRepository`). The database keeps each profile's list; what is
//! transferred now lasts as long as the profile is open.
use super::{
    Data, Result,
    engine::{Peers, torrent_source},
    err,
    media_servers::{Access, OriginalDownload},
    now,
};
use nuvio_core::{
    downloads::{
        DownloadEnqueueResult as Added, DownloadItem, DownloadStatus, DownloadTorrentSource,
        StoredDownloadsPayload, build_file_name, next_download_id, sanitize_request_headers,
        sanitize_response_headers, validate_download_stream,
    },
    meta::MetaDetails,
    streams::StreamItem,
};
use nuvio_engines::p2p::build_p2p_magnet_uri;
use nuvio_net::{
    media_download::{
        ProgressCallback, TransferError, TransferOptions, TransferPause, TransferResult, guarded_client,
        is_safe_file_name, partial_length, transfer_item_controlled,
    },
    target_guard::LocalTargetGuard,
};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{sync::watch, task::JoinHandle};

/// How often the engine is asked who a torrent comes from.
const PEERS: Duration = Duration::from_secs(1);
/// `MAX_DOWNLOAD_ATTEMPTS`.
const ATTEMPTS: u32 = 3;
const NO_LINK: &str = "The link of this download was not kept. Download the title again to replace it.";
const IN_USE: &str = "The downloaded file could not be removed. Close whatever is using it and try again.";

/// The folder of the downloads on this device.
pub(crate) fn folder() -> Result<PathBuf> {
    Ok(super::app_data_root()?.join("downloads"))
}

const NO_TORRENTS: &str = "Turn on P2P streaming in settings to download torrents";

/// The link of a source that can be downloaded.
fn link(row: &StreamItem) -> std::result::Result<String, Added> {
    let link = validate_download_stream(
        row.playable_direct_url(),
        row.behavior_hints.clear_keys.as_deref(),
    )?;
    let plain = url::Url::parse(&link)
        .is_ok_and(|url| url.host_str().is_some() && url.username().is_empty() && url.password().is_none());
    plain.then_some(link).ok_or(Added::UnsupportedFormat)
}

/// How far a downloaded title was watched (`DownloadWatchStatus`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Seen {
    pub(crate) watched: bool,
    pub(crate) progress: f32,
    pub(crate) left_ms: i64,
}

/// What the engine says of a torrent that downloads (`DownloadTorrentStatsStore`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Torrent {
    /// Another file of it goes first.
    Waiting,
    /// It is being watched, and goes on when that is over.
    Playing,
    From(Peers),
}

struct Running {
    task: JoinHandle<()>,
    pause: TransferPause,
}

struct Shared {
    data: Data,
    root: PathBuf,
    running: Mutex<HashMap<String, Running>>,
    /// The originals of media servers that were opened. Their address is not stored: it is only
    /// good for as long as the app runs.
    originals: Mutex<HashMap<String, OriginalDownload>>,
    torrents: Mutex<HashMap<String, Torrent>>,
    /// Files of the same torrent are downloaded one after the other.
    turns: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    news: watch::Sender<()>,
}

/// The downloads of the open profile. Its methods run on the app's runtime.
#[derive(Clone)]
pub(crate) struct Downloads(Arc<Shared>);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Deletes a file of the downloads folder. One that is not there anymore is deleted already.
fn delete_file(root: &Path, name: &str) -> Result<()> {
    let path = root.join(name);
    match path.symlink_metadata() {
        Err(why) if why.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Ok(meta) if meta.is_file() => std::fs::remove_file(&path).map_err(|_| IN_USE.into()),
        _ => Err(IN_USE.into()),
    }
}

impl Downloads {
    pub(crate) fn open(data: Data, root: PathBuf) -> Self {
        Self(Arc::new(Shared {
            data,
            root,
            running: Default::default(),
            originals: Default::default(),
            torrents: Default::default(),
            turns: Default::default(),
            news: watch::channel(()).0,
        }))
    }

    /// Wakes whenever the list may show something else.
    pub(crate) fn news(&self) -> watch::Receiver<()> {
        self.0.news.subscribe()
    }
    /// Lets the screens look again.
    pub(crate) fn tell(&self) {
        self.0.news.send_replace(());
    }
    pub(crate) fn is(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    /// The list, newest first. What says that it downloads but does not was left behind when the
    /// app closed (`restoreItem`).
    pub(crate) fn items(&self) -> Result<Vec<DownloadItem>> {
        let mut items = self.0.data.stored_downloads()?.items;
        let running = lock(&self.0.running);
        for item in &mut items {
            if item.status == DownloadStatus::Downloading && !running.contains_key(&item.id) {
                item.status = DownloadStatus::Paused;
                item.error_message = None;
            }
        }
        Ok(items)
    }
    pub(crate) fn torrents(&self) -> HashMap<String, Torrent> {
        lock(&self.0.torrents).clone()
    }
    fn torrent_is(&self, id: &str, now: Option<Torrent>) {
        let mut torrents = lock(&self.0.torrents);
        let before = match now {
            Some(now) => torrents.insert(id.into(), now),
            None => torrents.remove(id),
        };
        drop(torrents);
        if before != now {
            self.tell();
        }
    }
    fn item(&self, id: &str) -> Option<DownloadItem> {
        self.items().ok()?.into_iter().find(|item| item.id == id)
    }

    /// `downloads_watch_statuses`.
    pub(crate) fn seen(&self, items: &[DownloadItem]) -> HashMap<String, Seen> {
        let tracking = self.0.data.tracking();
        let (progress, watched) = (tracking.progress(), tracking.watched());
        // Only a finished one says how far it was watched.
        let items = items
            .iter()
            .filter(|item| item.status == DownloadStatus::Completed);
        let seen = items.map(|item| {
            let entry = nuvio_trackers::progress::progress_for_video(
                &progress,
                &item.video_id,
                Some(&item.parent_meta_id),
                item.season_number,
                item.episode_number,
            );
            let seen = match entry {
                Some(entry) if entry.is_effectively_completed() => Seen {
                    watched: true,
                    ..Seen::default()
                },
                Some(entry) if entry.progress_fraction() > 0. => Seen {
                    watched: false,
                    progress: entry.progress_fraction(),
                    left_ms: match entry.duration_ms {
                        whole if whole > 0 => (whole - entry.last_position_ms).max(0),
                        _ => 0,
                    },
                },
                _ => Seen {
                    watched: watched.is_watched(
                        &item.parent_meta_id,
                        &item.parent_meta_type,
                        item.season_number,
                        item.episode_number,
                    ),
                    ..Seen::default()
                },
            };
            (item.id.clone(), seen)
        });
        seen.collect()
    }

    fn change(&self, id: &str, change: impl FnOnce(&mut DownloadItem)) -> Result<DownloadItem> {
        let changed = self.0.data.change_downloads(|items| {
            let item = items.iter_mut().find(|item| item.id == id)?;
            change(item);
            item.updated_at_epoch_ms = now();
            Some(item.clone())
        });
        self.tell();
        changed
    }

    /// `enqueue`: downloads a source, in the place of what was downloaded for the title before.
    pub(crate) async fn add(&self, title: &MetaDetails, video: &str, row: &StreamItem) -> Result<Added> {
        let data = &self.0.data;
        let original = if Access::recognizes(row) {
            Some(data.prepare_server_download(row, &title.id, video).await?)
        } else {
            None
        };
        // A torrent of a debrid account is a file there.
        let resolved = match original {
            Some(_) => row.clone(),
            None => {
                let episode = title.videos.iter().find(|episode| episode.id == video);
                let (season, number) = (episode.and_then(|e| e.season), episode.and_then(|e| e.episode));
                data.resolve_debrid(row, season, number).await?
            }
        };
        let row = &resolved;
        // What the server's file is opened with is good for this run only, and is not stored.
        let (link, torrent) = match (&original, link(row)) {
            (Some(_), _) => (String::new(), None),
            (None, Ok(link)) => (link, None),
            (None, Err(refused)) => match torrent_source(row) {
                Some(_) if !data.allows_torrents() => return Ok(Added::P2pDisabled),
                Some(torrent) => {
                    let magnet = build_p2p_magnet_uri(&torrent.info_hash, &torrent.trackers);
                    (magnet.map_err(err)?, Some(torrent))
                }
                None => return Ok(refused),
            },
        };
        if original.is_none() && torrent.is_none() {
            check(&data.download_guard(), &link)?;
        }
        static ORDINAL: AtomicU64 = AtomicU64::new(1);
        let started = now();
        let id = next_download_id(started, ORDINAL.fetch_add(1, Ordering::Relaxed));
        let source = Source {
            link,
            original: original.as_ref(),
            torrent,
        };
        let item = new_item(id, started, title, video, row, source);
        let key = item.logical_content_key();
        let earlier = self
            .items()?
            .into_iter()
            .filter(|old| old.logical_content_key() == key);
        let earlier: Vec<String> = earlier.map(|old| old.id).collect();
        for id in &earlier {
            self.remove(id).await?;
        }
        data.change_downloads(|items| {
            items.insert(0, item.clone());
            Some(())
        })?;
        self.start(item, original);
        Ok(if earlier.is_empty() {
            Added::Started
        } else {
            Added::Replaced
        })
    }

    fn start(&self, item: DownloadItem, original: Option<OriginalDownload>) {
        let pause = TransferPause::default();
        let (me, control, id) = (self.clone(), pause.clone(), item.id.clone());
        let mut running = lock(&self.0.running);
        if let Some(original) = &original {
            lock(&self.0.originals).insert(id.clone(), original.clone());
        }
        let task = tokio::spawn(async move { me.run(item, original, control).await });
        running.insert(id, Running { task, pause });
        drop(running);
        self.tell();
    }

    /// One transfer, from where its partial file ends to the finished video.
    async fn run(&self, item: DownloadItem, original: Option<OriginalDownload>, pause: TransferPause) {
        let id = &item.id;
        let mut attempt = 1;
        let ended = loop {
            let ended = match &item.torrent_source {
                Some(torrent) => self.fetch_torrent(&item, torrent, &pause).await,
                None => self.fetch(&item, original.as_ref(), &pause).await,
            };
            match ended {
                Err(TransferError::Fatal(_) | TransferError::Transient(_)) if attempt < ATTEMPTS => {
                    attempt += 1;
                }
                ended => break ended,
            }
        };
        let partial = self.0.root.join(format!("{}.part", item.file_name));
        let saved = self.change(id, |item| match ended {
            Ok(done) => {
                item.status = DownloadStatus::Completed;
                item.local_file_uri = Some(done.local_file_uri);
                let total = done.total_bytes.and_then(|total| i64::try_from(total).ok());
                if let Some(total) = total.filter(|total| *total > 0) {
                    item.downloaded_bytes = total;
                    item.total_bytes = Some(total);
                }
                item.error_message = None;
            }
            Err(TransferError::Paused) => {
                item.status = DownloadStatus::Paused;
                item.downloaded_bytes = i64::try_from(partial_length(&partial)).unwrap_or(i64::MAX);
            }
            Err(TransferError::Fatal(why) | TransferError::Transient(why)) => {
                item.status = DownloadStatus::Failed;
                item.error_message = Some(why).filter(|why| !why.trim().is_empty());
            }
        });
        if saved.is_ok_and(|item| item.status == DownloadStatus::Completed)
            && let Some(original) = lock(&self.0.originals).remove(id)
        {
            original.lease.revoke();
        }
        lock(&self.0.running).remove(id);
        self.tell();
    }

    /// `transferFromTorrentStream`: goes on for as long as the torrent brings something.
    async fn fetch_torrent(
        &self,
        item: &DownloadItem,
        torrent: &DownloadTorrentSource,
        pause: &TransferPause,
    ) -> std::result::Result<TransferResult, TransferError> {
        /// Nothing is said of it anymore when it ends, however that happens.
        struct Said<'a>(&'a Downloads, &'a str);
        impl Drop for Said<'_> {
            fn drop(&mut self) {
                self.0.torrent_is(self.1, None);
            }
        }
        let _said = Said(self, &item.id);
        let turn = lock(&self.0.turns)
            .entry(torrent.info_hash.clone())
            .or_default()
            .clone();
        let _turn = match turn.clone().try_lock_owned() {
            Ok(turn) => turn,
            Err(_) => {
                self.torrent_is(&item.id, Some(Torrent::Waiting));
                let turn = tokio::select! {
                    biased;
                    () = pause.requested() => return Err(TransferError::Paused),
                    turn = turn.lock_owned() => turn,
                };
                self.torrent_is(&item.id, None);
                turn
            }
        };
        let partial = self.0.root.join(format!("{}.part", item.file_name));
        loop {
            let before = partial_length(&partial);
            let waits = async {
                loop {
                    if nuvio_engines::p2p::playback::plays(&torrent.info_hash) {
                        self.torrent_is(&item.id, Some(Torrent::Playing));
                    }
                    tokio::time::sleep(PEERS).await;
                }
            };
            let file = tokio::select! {
                biased;
                () = pause.requested() => return Err(TransferError::Paused),
                file = self.0.data.open_torrent(torrent) => file.map_err(TransferError::Fatal)?,
                () = waits => unreachable!(),
            };
            // Until its engine is no longer the one in use.
            let looks = async {
                while file.is_open() {
                    let asked = file.clone();
                    if file.plays() {
                        self.torrent_is(&item.id, Some(Torrent::Playing));
                    } else if let Ok(Some(peers)) = tokio::task::spawn_blocking(move || asked.peers()).await {
                        self.torrent_is(&item.id, Some(Torrent::From(peers)));
                    }
                    tokio::time::sleep(PEERS).await;
                }
            };
            let ended = tokio::select! {
                ended = self.transfer(item, Some(file.url()), pause) => ended,
                () = looks => {
                    self.torrent_is(&item.id, None);
                    continue;
                }
            };
            match ended {
                Err(TransferError::Paused) => return Err(TransferError::Paused),
                Err(why) if partial_length(&partial) <= before => return Err(why),
                Err(_) => {}
                done => return done,
            }
        }
    }

    async fn fetch(
        &self,
        item: &DownloadItem,
        original: Option<&OriginalDownload>,
        pause: &TransferPause,
    ) -> std::result::Result<TransferResult, TransferError> {
        let mut revoked = original.map(|original| original.revoked.clone());
        let gone = async {
            match &mut revoked {
                Some(revoked) => drop(revoked.changed().await),
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            biased;
            () = gone => Err(TransferError::Paused),
            ended = self.transfer(item, original.map(|original| original.lease.url()), pause) => ended,
        }
    }

    /// `own` is where the app itself serves the file.
    async fn transfer(
        &self,
        item: &DownloadItem,
        own: Option<&str>,
        pause: &TransferPause,
    ) -> std::result::Result<TransferResult, TransferError> {
        let mut item = item.clone();
        let guard = match own {
            // The only address on this device that may be read is the one of this very file.
            Some(own) => {
                item.source_url = own.into();
                item.source_headers = Default::default();
                let own = own.to_owned();
                LocalTargetGuard::with_source(Arc::new(move || vec![own.clone()]))
            }
            None => self.0.data.download_guard(),
        };
        check(&guard, &item.source_url).map_err(TransferError::Fatal)?;
        let client = guarded_client(&guard, own.is_some())?;
        let (me, id) = (self.clone(), item.id.clone());
        let progress: ProgressCallback = Arc::new(move |bytes, total| {
            let _ = me.change(&id, |item| {
                if item.status == DownloadStatus::Downloading {
                    item.downloaded_bytes = bytes.max(0);
                    item.total_bytes = total.filter(|total| *total > 0);
                    item.error_message = None;
                }
            });
        });
        let options = TransferOptions::default();
        transfer_item_controlled(
            &client,
            &self.0.root,
            &item,
            Some(&progress),
            options,
            Some(pause),
        )
        .await
    }

    /// Ends a transfer and waits until it has let go of its file.
    async fn stop(&self, id: &str) {
        let Some(running) = lock(&self.0.running).remove(id) else {
            return;
        };
        running.pause.request();
        let _ = running.task.await;
    }

    pub(crate) async fn pause(&self, id: &str) {
        if !lock(&self.0.running).contains_key(id) {
            return;
        }
        // The list says so at once; the transfer may take a moment to end.
        let _ = self.change(id, |item| {
            item.status = DownloadStatus::Paused;
            item.error_message = None;
        });
        self.stop(id).await;
        self.tell();
    }

    /// `resume_one`, which is also how a failed download is tried again.
    pub(crate) async fn resume(&self, id: &str) -> Result<()> {
        let item = self.item(id);
        let Some(item) =
            item.filter(|item| matches!(item.status, DownloadStatus::Paused | DownloadStatus::Failed))
        else {
            return Ok(());
        };
        self.stop(id).await;
        let original = if nuvio_core::library::is_server_item_id(Some(&item.parent_meta_id)) {
            Some(self.original(&item).await?)
        } else if item.torrent_source.is_some() && !self.0.data.allows_torrents() {
            return Err(NO_TORRENTS.into());
        } else if item.source_url.is_empty() && item.torrent_source.is_none() {
            return Err(NO_LINK.into());
        } else {
            None
        };
        let item = self.change(id, |item| {
            item.status = DownloadStatus::Downloading;
            item.error_message = None;
            item.local_file_uri = None;
        })?;
        self.start(item, original);
        Ok(())
    }

    /// The original file of a media server, asked for again when the last address is gone.
    async fn original(&self, item: &DownloadItem) -> Result<OriginalDownload> {
        let known = lock(&self.0.originals).get(&item.id).cloned();
        let known = known.filter(|known| known.revoked.has_changed().is_ok_and(|changed| !changed));
        if let Some(known) = known {
            return Ok(known);
        }
        let data = &self.0.data;
        let title = data.meta(&item.parent_meta_type, &item.parent_meta_id).await?;
        let title = Arc::new(title);
        let (rows, _) = data.streams(&title, &item.video_id).await?;
        let mut rows = rows.iter().filter(|row| Access::recognizes(row));
        let same = rows.clone().find(|row| row.label() == item.stream_title);
        let row = same.or_else(|| rows.next()).ok_or(NO_LINK)?;
        data.prepare_server_download(row, &title.id, &item.video_id).await
    }

    pub(crate) async fn pause_all(&self) {
        let ids: Vec<String> = lock(&self.0.running).keys().cloned().collect();
        for id in ids {
            self.pause(&id).await;
        }
    }
    /// Goes on with the paused ones. The failed ones are left as they are.
    pub(crate) async fn resume_all(&self) -> Result<()> {
        let mut failed = None;
        for item in self.items()? {
            if item.status == DownloadStatus::Paused
                && let Err(why) = self.resume(&item.id).await
            {
                failed.get_or_insert(why);
            }
        }
        failed.map_or(Ok(()), Err)
    }

    /// `downloads_cancel`: ends the transfer and deletes what there is of the video.
    pub(crate) async fn remove(&self, id: &str) -> Result<()> {
        self.stop(id).await;
        let Some(item) = self.item(id) else {
            return Ok(());
        };
        if is_safe_file_name(&item.file_name) {
            let (root, name) = (self.0.root.clone(), item.file_name);
            let deleted = tokio::task::spawn_blocking(move || {
                delete_file(&root, &name)?;
                delete_file(&root, &format!("{name}.part"))
            });
            deleted.await.map_err(err)??;
        }
        if let Some(original) = lock(&self.0.originals).remove(id) {
            original.lease.revoke();
        }
        self.0.data.change_downloads(|items| {
            items.retain(|item| item.id != id);
            Some(())
        })?;
        self.tell();
        Ok(())
    }

    /// The profile closes. The transfers end where they are, and go on when the user says so.
    pub(crate) async fn close(&self) {
        let running: Vec<Running> = lock(&self.0.running)
            .drain()
            .map(|(_, running)| running)
            .collect();
        for running in &running {
            running.pause.request();
        }
        for running in running {
            let _ = running.task.await;
        }
        self.tell();
    }

    /// The video of a finished download, and what its playback is about.
    pub(crate) fn playback(
        &self,
        id: &str,
    ) -> Result<(PathBuf, nuvio_trackers::WatchProgressPlaybackSession)> {
        self.0.data.downloaded_playback(id, &self.0.root)
    }
}

fn check(guard: &LocalTargetGuard, link: &str) -> Result<()> {
    let link = url::Url::parse(link).map_err(|_| "Invalid download address.")?;
    let checked = guard.check_url(&link);
    checked.map_err(|_| "The download target is not trusted.".into())
}

/// Where a download comes from.
struct Source<'a> {
    link: String,
    original: Option<&'a OriginalDownload>,
    torrent: Option<DownloadTorrentSource>,
}

fn new_item(
    id: String,
    started: i64,
    title: &MetaDetails,
    video: &str,
    row: &StreamItem,
    source: Source,
) -> DownloadItem {
    let Source {
        link,
        original,
        torrent,
    } = source;
    let episode = title.videos.iter().find(|episode| episode.id == video);
    let headers = row.behavior_hints.proxy_headers.as_ref();
    let season = episode.and_then(|episode| episode.season);
    let number = episode.and_then(|episode| episode.episode);
    let name = episode.map(|episode| episode.title.clone());
    let extension = original.and_then(|original| original.extension.as_ref());
    let hint = match extension {
        Some(extension) => Some(format!("media.{extension}")),
        None => row.behavior_hints.filename.clone(),
    };
    let label = row.label().to_owned();
    let about = row.description.clone().or_else(|| row.title.clone());
    let file_name = build_file_name(
        &title.name,
        season,
        number,
        name.as_deref(),
        &label,
        torrent
            .as_ref()
            .and_then(|torrent| torrent.filename.as_deref())
            .unwrap_or(&link),
        hint.as_deref(),
        &id,
    );
    DownloadItem {
        id,
        content_type: title.kind.clone(),
        parent_meta_id: title.id.clone(),
        parent_meta_type: title.kind.clone(),
        video_id: video.into(),
        title: title.name.clone(),
        logo: title.logo.clone(),
        poster: title.poster.clone(),
        background: title.background.clone(),
        season_number: season,
        episode_number: number,
        episode_title: name,
        episode_thumbnail: episode.and_then(|episode| episode.thumbnail.clone()),
        stream_title: label,
        stream_subtitle: about.filter(|about| !about.trim().is_empty()),
        provider_name: row.addon_name.clone(),
        provider_addon_id: Some(row.addon_id.clone()),
        source_headers: match original {
            Some(_) => Default::default(),
            None => sanitize_request_headers(headers.and_then(|headers| headers.request.as_ref())),
        },
        source_response_headers: sanitize_response_headers(
            headers.and_then(|headers| headers.response.as_ref()),
        ),
        source_url: link,
        torrent_source: torrent,
        source_subtitles: row.external_subtitles.clone(),
        file_name,
        status: DownloadStatus::Downloading,
        created_at_epoch_ms: started,
        updated_at_epoch_ms: started,
        ..DownloadItem::default()
    }
}

/// The address of the source that plays a download. It never leaves the app.
const LOCAL: &str = "nuvio-download:";
fn local_id(row: &StreamItem) -> Option<&str> {
    row.url.as_deref()?.strip_prefix(LOCAL)
}
pub(crate) fn is_local(row: &StreamItem) -> bool {
    local_id(row).is_some()
}

impl Data {
    /// `findPlayableDownload`: a finished download of this video, as a source that plays it.
    pub(crate) fn downloaded(&self, title: &MetaDetails, video: &str) -> Option<StreamItem> {
        self.downloaded_in(&folder().ok()?, title, video)
    }
    fn downloaded_in(&self, root: &Path, title: &MetaDetails, video: &str) -> Option<StreamItem> {
        let episode = title.videos.iter().find(|episode| episode.id == video);
        let place = (
            episode.and_then(|episode| episode.season),
            episode.and_then(|episode| episode.episode),
        );
        let items = self.stored_downloads().ok()?.items;
        let there = |item: &&DownloadItem| {
            item.status == DownloadStatus::Completed && self.downloaded_playback(&item.id, root).is_ok()
        };
        // The same episode may go by another id where it was downloaded.
        let same = |item: &&DownloadItem| {
            item.parent_meta_id == title.id && (item.season_number, item.episode_number) == place
        };
        let mut by_id = items.iter().filter(|item| item.video_id == video);
        let mut by_place = items.iter().filter(same);
        let item = by_id.find(there).or_else(|| by_place.find(there))?;
        let provider = item.provider_name.trim();
        Some(StreamItem {
            name: Some(item.stream_title.clone()),
            description: item.stream_subtitle.clone(),
            url: Some(format!("{LOCAL}{}", item.id)),
            addon_name: if provider.is_empty() {
                "Downloaded"
            } else {
                provider
            }
            .into(),
            addon_id: item.provider_addon_id.clone().unwrap_or_default(),
            ..Default::default()
        })
    }
    /// How the player opens the file of such a source.
    pub(super) fn local_playback(&self, row: &StreamItem) -> Option<Result<nuvio_core::PlayerInitConfig>> {
        let id = local_id(row)?;
        let open = || {
            let root = folder()?;
            let (path, _) = self.downloaded_playback(id, &root)?;
            super::library::download_config(&path, &root, Default::default())
        };
        Some(open())
    }

    pub(super) fn stored_downloads(&self) -> Result<StoredDownloadsPayload> {
        let key = nuvio_storage::profile_setting_key("downloads", self.profile);
        match self.db.get_setting(&key).map_err(err)? {
            Some(raw) if !raw.trim().is_empty() => {
                serde_json::from_str(&raw).map_err(|_| "The saved downloads could not be read.".into())
            }
            _ => Ok(StoredDownloadsPayload::default()),
        }
    }
    fn change_downloads<T>(&self, change: impl FnOnce(&mut Vec<DownloadItem>) -> Option<T>) -> Result<T> {
        let changed = self.db.update_downloads(self.profile, |payload| {
            change(&mut payload.items).ok_or(nuvio_storage::StorageError::SessionClosed)
        });
        changed.map_err(|_| "This download is no longer available for the active profile.".into())
    }

    /// A source may be on this network only when an addon of the profile is there too.
    fn download_guard(&self) -> Arc<LocalTargetGuard> {
        let addons = self.addons();
        LocalTargetGuard::with_source(Arc::new(move || {
            let manifests = addons.active_manifests().unwrap_or_default();
            manifests.into_iter().map(|m| m.transport_url).collect()
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nuvio_core::streams::{StreamBehaviorHints, StreamProxyHeaders};
    use std::{
        io::{BufRead, BufReader, Write},
        net::{TcpListener, TcpStream},
        time::{Duration, Instant},
    };

    const VIDEO: &[u8] = b"0123456789abcdef";

    /// A provider that breaks off after `first` bytes, and then goes on where it is asked to.
    struct Provider {
        base: String,
        requests: Arc<Mutex<Vec<String>>>,
        open: tokio::sync::mpsc::UnboundedReceiver<TcpStream>,
    }
    impl Provider {
        fn serve(first: usize) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let base = format!("http://{}", listener.local_addr().unwrap());
            let requests = Arc::new(Mutex::new(Vec::new()));
            let seen = requests.clone();
            let (keep, open) = tokio::sync::mpsc::unbounded_channel();
            std::thread::spawn(move || {
                for stream in listener.incoming() {
                    let Ok(mut stream) = stream else { return };
                    let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
                    let mut head = String::new();
                    while let Some(Ok(line)) =
                        lines.next().filter(|l| l.as_ref().is_ok_and(|l| !l.is_empty()))
                    {
                        head.push_str(&line.to_ascii_lowercase());
                        head.push('\n');
                    }
                    let from = head.split_once("range: bytes=").map_or(0, |(_, rest)| {
                        rest.split('-').next().unwrap().parse::<usize>().unwrap()
                    });
                    let gone = from > 0 && head.starts_with("get /once ");
                    seen.lock().unwrap().push(head);
                    if gone {
                        let _ = write!(stream, "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n");
                        continue;
                    }
                    let size = VIDEO.len();
                    let range = match from {
                        0 => "HTTP/1.1 200 OK\r\n".to_owned(),
                        _ => format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {from}-{}/{size}\r\n",
                            size - 1
                        ),
                    };
                    let left = size - from;
                    write!(
                        stream,
                        "{range}Content-Length: {left}\r\nConnection: close\r\n\r\n"
                    )
                    .unwrap();
                    let end = if from == 0 { first } else { size };
                    stream.write_all(&VIDEO[from..end]).unwrap();
                    stream.flush().unwrap();
                    if end < size && keep.send(stream).is_err() {
                        return;
                    }
                }
            });
            Self { base, requests, open }
        }
        // The client can write the partial file before the server hands us the socket.
        // Wait for that specific response so the disconnect cannot be lost.
        async fn disconnect_next(&mut self) {
            let stream = tokio::time::timeout(Duration::from_secs(8), self.open.recv())
                .await
                .expect("timed out waiting for a partial response")
                .expect("provider stopped before sending a partial response");
            drop(stream);
        }
        fn row(&self) -> StreamItem {
            let headers = [("Authorization".to_owned(), "made-up".to_owned())];
            StreamItem {
                url: Some(format!("{}/video.mp4?sig=made-up", self.base)),
                behavior_hints: StreamBehaviorHints {
                    proxy_headers: Some(StreamProxyHeaders {
                        request: Some(headers.into_iter().collect()),
                        response: None,
                    }),
                    ..Default::default()
                },
                ..Default::default()
            }
        }
    }

    fn profile(db: &Arc<nuvio_storage::Database>, number: i32, provider: &Provider) -> Data {
        let data = Data::new(db.clone(), number, 1).unwrap();
        let manifest = nuvio_addons::parse_manifest(
            &format!("{}/manifest.json", provider.base),
            r#"{"id":"fixture","name":"Test","version":"1.0.0","types":["movie"],"resources":["stream"]}"#,
        );
        // The profiles share their addons, so the second one has it already.
        let _ = data.addons().install_inspected(manifest.unwrap(), true);
        data
    }
    fn film(id: &str) -> MetaDetails {
        MetaDetails {
            id: id.into(),
            kind: "movie".into(),
            name: "Film".into(),
            ..Default::default()
        }
    }
    async fn until(downloads: &Downloads, ready: impl Fn(&[DownloadItem]) -> bool) -> Vec<DownloadItem> {
        let started = Instant::now();
        loop {
            let items = downloads.items().unwrap();
            if ready(&items) {
                return items;
            }
            assert!(started.elapsed() < Duration::from_secs(8), "{items:?}");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_download_goes_on_after_a_restart_from_where_it_was() {
        let mut provider = Provider::serve(6);
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().join("downloads");
        let db = Arc::new(nuvio_storage::Database::open_in_memory().unwrap());
        let data = profile(&db, 1, &provider);
        let first = Downloads::open(data.clone(), root.clone());
        let added = first.add(&film("tt1"), "tt1", &provider.row()).await.unwrap();
        assert_eq!(added, Added::Started);
        let part = |name: &str| root.join(format!("{name}.part"));
        let items = until(&first, |items| partial_length(&part(&items[0].file_name)) == 6).await;
        let id = items[0].id.clone();
        assert_eq!(items[0].status, DownloadStatus::Downloading);
        // The app closes in the middle of it.
        let task = lock(&first.0.running).remove(&id).unwrap().task;
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        provider.disconnect_next().await;

        let second = Downloads::open(data.clone(), root.clone());
        assert_eq!(second.items().unwrap()[0].status, DownloadStatus::Paused);
        second.resume_all().await.unwrap();
        let items = until(&second, |items| items[0].status == DownloadStatus::Completed).await;
        assert_eq!(std::fs::read(root.join(&items[0].file_name)).unwrap(), VIDEO);
        assert_eq!(items[0].downloaded_bytes, VIDEO.len() as i64);
        let requests = provider.requests.lock().unwrap().clone();
        assert!(requests.last().unwrap().contains("range: bytes=6-"));
        assert!(
            requests
                .iter()
                .all(|head| head.contains("authorization: made-up"))
        );
        assert!(second.playback(&id).unwrap().0.ends_with(&items[0].file_name));

        // Another one of the same title takes its place, and deleting leaves nothing behind.
        let added = second.add(&film("tt1"), "tt1", &provider.row()).await.unwrap();
        assert_eq!(added, Added::Replaced);
        assert!(!root.join(&items[0].file_name).exists());
        let items = until(&second, |items| partial_length(&part(&items[0].file_name)) == 6).await;
        assert_eq!(items.len(), 1);
        second.remove(&items[0].id).await.unwrap();
        assert!(second.items().unwrap().is_empty());
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn several_download_at_once_and_belong_to_their_profile() {
        let provider = Provider::serve(4);
        let folder = tempfile::tempdir().unwrap();
        let db = Arc::new(nuvio_storage::Database::open_in_memory().unwrap());
        let downloads = Downloads::open(profile(&db, 1, &provider), folder.path().into());
        for id in ["tt1", "tt2"] {
            downloads.add(&film(id), id, &provider.row()).await.unwrap();
        }
        let status = |items: &[DownloadItem], status| items.iter().all(|item| item.status == status);
        // Both have what the server sends at first, which it does after the head of its answer.
        until(&downloads, |items| {
            let files = std::fs::read_dir(folder.path()).unwrap();
            // The folder of Windows learns how long a file is when it is closed, the file knows at once.
            let length = |file: std::io::Result<std::fs::DirEntry>| std::fs::metadata(file.unwrap().path());
            let begun = files
                .filter_map(|file| length(file).ok())
                .filter(|file| file.len() == 4);
            items.iter().all(|item| item.downloaded_bytes == 0) && begun.count() == 2
        })
        .await;
        let items = downloads.items().unwrap();
        assert!(items.len() == 2 && status(&items, DownloadStatus::Downloading));
        downloads.pause_all().await;
        let items = downloads.items().unwrap();
        assert!(status(&items, DownloadStatus::Paused), "{items:?}");
        assert!(items.iter().all(|item| item.downloaded_bytes == 4));
        downloads.resume_all().await.unwrap();
        until(&downloads, |items| status(items, DownloadStatus::Completed)).await;
        let other = Downloads::open(profile(&db, 2, &provider), folder.path().into());
        assert!(other.items().unwrap().is_empty());
        other.remove(&items[0].id).await.unwrap();
        assert_eq!(downloads.items().unwrap().len(), 2);
        assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 2);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_torrent_goes_on_where_it_broke_off_and_its_files_take_turns() {
        use super::super::engine::TorrentFile;
        /// What the engine serves, and how much of it is open.
        struct File(String, Arc<AtomicU64>);
        impl TorrentFile for File {
            fn url(&self) -> &str {
                &self.0
            }
            fn peers(&self) -> Option<Peers> {
                Some(Peers { peers: 3, seeds: 2 })
            }
        }
        impl Drop for File {
            fn drop(&mut self) {
                self.1.fetch_sub(1, Ordering::SeqCst);
            }
        }
        let mut provider = Provider::serve(6);
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let db = Arc::new(nuvio_storage::Database::open_in_memory().unwrap());
        let mut data = profile(&db, 1, &provider);
        let open = Arc::new(AtomicU64::new(0));
        let asked: Arc<Mutex<Vec<Option<i32>>>> = Default::default();
        let (counted, noted, base) = (open.clone(), asked.clone(), provider.base.clone());
        data.engines.made_up_torrents = Some(Arc::new(move |source| {
            assert_eq!(source.info_hash, "a".repeat(40));
            assert_eq!(counted.fetch_add(1, Ordering::SeqCst), 0, "one at a time");
            let mut asked = lock(&noted);
            // The first route is gone when it is asked for the rest.
            let route = if asked.is_empty() { "once" } else { "stream" };
            asked.push(source.file_idx);
            Ok(Arc::new(File(format!("{base}/{route}"), counted.clone())))
        }));
        let downloads = Downloads::open(data, root.into());
        let row = |file: i32| StreamItem {
            info_hash: Some("A".repeat(40)),
            file_idx: Some(file),
            behavior_hints: StreamBehaviorHints {
                filename: Some(format!("Film.{file}.mkv")),
                ..provider.row().behavior_hints
            },
            ..Default::default()
        };
        let add = async |id: &str, file| downloads.add(&film(id), id, &row(file)).await;
        assert_eq!(add("tt1", 0).await, Ok(Added::P2pDisabled));
        let choice = nuvio_storage::profile_setting_key("p2p_enabled", 1);
        db.set_setting(&choice, "true").unwrap();
        assert_eq!(add("tt1", 0).await, Ok(Added::Started));
        let first = downloads.items().unwrap()[0].clone();
        assert!(first.source_url.starts_with("magnet:?") && first.file_name.ends_with(".mkv"));
        let has = |item: &DownloadItem, bytes| {
            let partial = root.join(format!("{}.part", item.file_name));
            move |_: &[DownloadItem]| partial_length(&partial) == bytes
        };
        until(&downloads, has(&first, 6)).await;
        assert_eq!(add("tt2", 1).await, Ok(Added::Started));
        let second = downloads.items().unwrap()[0].clone();
        until(&downloads, |_| downloads.torrents().len() == 2).await;
        let from = Torrent::From(Peers { peers: 3, seeds: 2 });
        let torrents = downloads.torrents();
        assert_eq!(
            (torrents[&first.id], torrents[&second.id]),
            (from, Torrent::Waiting)
        );

        // The one that waits is stopped, and goes on when it is allowed to.
        downloads.pause(&second.id).await;
        assert_eq!(downloads.torrents().len(), 1);
        db.set_setting(&choice, "false").unwrap();
        assert_eq!(downloads.resume(&second.id).await, Err(NO_TORRENTS.into()));
        db.set_setting(&choice, "true").unwrap();
        downloads.resume(&second.id).await.unwrap();

        for item in [&first, &second] {
            until(&downloads, has(item, 6)).await;
            provider.disconnect_next().await;
            until(&downloads, |items| {
                items
                    .iter()
                    .any(|now| now.id == item.id && now.status == DownloadStatus::Completed)
            })
            .await;
            assert_eq!(std::fs::read(root.join(&item.file_name)).unwrap(), VIDEO);
        }
        until(&downloads, |_| downloads.torrents().is_empty()).await;
        assert_eq!(open.load(Ordering::SeqCst), 0);
        assert_eq!(*lock(&asked), [Some(0), Some(0), Some(1)]);
        // What an addon asks to be sent with its own links does not go to the engine.
        let requests = provider.requests.lock().unwrap().clone();
        assert!(requests.iter().all(|head| !head.contains("authorization")));
    }

    #[tokio::test]
    async fn what_cannot_be_downloaded_says_why() {
        let provider = Provider::serve(0);
        let folder = tempfile::tempdir().unwrap();
        let db = Arc::new(nuvio_storage::Database::open_in_memory().unwrap());
        let data = profile(&db, 1, &provider);
        let downloads = Downloads::open(data.clone(), folder.path().into());
        let row = |url: &str| StreamItem {
            url: Some(url.into()),
            ..Default::default()
        };
        let add = async |row: StreamItem| downloads.add(&film("tt1"), "tt1", &row).await;
        assert_eq!(add(StreamItem::default()).await, Ok(Added::MissingUrl));
        for list in ["http://a.invalid/list.m3u8", "https://name:word@a.invalid/a.mp4"] {
            assert_eq!(add(row(list)).await, Ok(Added::UnsupportedFormat));
        }
        assert!(add(row("http://192.168.0.7/a.mp4")).await.is_err());
        assert!(downloads.items().unwrap().is_empty());

        // One that an earlier version left behind has no link to go on with.
        data.change_downloads(|items| {
            items.push(DownloadItem {
                id: "old".into(),
                status: DownloadStatus::Paused,
                file_name: "../outside.mp4".into(),
                ..Default::default()
            });
            Some(())
        })
        .unwrap();
        assert_eq!(downloads.resume("old").await, Err(NO_LINK.into()));
        // Its name leads out of the folder, so nothing is deleted there.
        let outside = folder.path().parent().unwrap().join("outside.mp4");
        assert!(!outside.exists());
        downloads.remove("old").await.unwrap();
        assert!(downloads.items().unwrap().is_empty());
    }

    #[test]
    fn only_a_file_of_the_folder_is_deleted() {
        let folder = tempfile::tempdir().unwrap();
        std::fs::create_dir(folder.path().join("nested")).unwrap();
        assert!(delete_file(folder.path(), "nested").is_err());
        std::fs::write(folder.path().join("film.mp4"), VIDEO).unwrap();
        assert!(delete_file(folder.path(), "film.mp4").is_ok());
        assert!(delete_file(folder.path(), "film.mp4").is_ok());
        assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_finished_download_is_found_by_its_video_or_its_place() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let db = Arc::new(nuvio_storage::Database::open_in_memory().unwrap());
        let data = Data::new(db.clone(), 1, 1).unwrap();
        let item = |id: &str, video: &str, episode: i32, status| DownloadItem {
            id: id.into(),
            parent_meta_id: "show".into(),
            video_id: video.into(),
            season_number: Some(1),
            episode_number: Some(episode),
            stream_title: "Kept source".into(),
            file_name: format!("{id}.mkv"),
            status,
            ..Default::default()
        };
        let items = vec![
            item("one", "show:1:1", 1, DownloadStatus::Completed),
            item("two", "other:9", 2, DownloadStatus::Completed),
            item("three", "show:1:3", 3, DownloadStatus::Paused),
            item("four", "show:1:4", 4, DownloadStatus::Completed),
        ];
        let stored = StoredDownloadsPayload { items };
        let key = nuvio_storage::profile_setting_key("downloads", 1);
        db.set_setting(&key, &serde_json::to_string(&stored).unwrap())
            .unwrap();
        for file in ["one.mkv", "two.mkv", "three.mkv"] {
            std::fs::write(root.join(file), "video").unwrap();
        }
        let episode = |number: i32| nuvio_core::meta::MetaVideo {
            id: format!("show:1:{number}"),
            season: Some(1),
            episode: Some(number),
            ..Default::default()
        };
        let show = MetaDetails {
            id: "show".into(),
            kind: "series".into(),
            videos: (1..=4).map(episode).collect(),
            ..Default::default()
        };
        let found = |video: &str| {
            let row = data.downloaded_in(root, &show, video)?;
            assert!(is_local(&row) && data.can_play(&row));
            assert_eq!(super::super::network_source(&row), None);
            assert_eq!(row.addon_name, "Downloaded");
            local_id(&row).map(str::to_owned)
        };
        assert_eq!(found("show:1:1").as_deref(), Some("one"));
        assert_eq!(found("show:1:2").as_deref(), Some("two"), "by its place");
        assert_eq!(found("show:1:3"), None, "not finished");
        assert_eq!(found("show:1:4"), None, "its file is gone");
    }
}
