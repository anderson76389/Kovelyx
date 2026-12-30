//! Profile-isolated collections and managed offline media for the native frontend.
use super::{Catalog, Data, Result, err};
use nuvio_core::{
    collections::{
        Collection, CollectionCatalogSource, CollectionSource, CollectionSourceError as Failure,
        decode_collections, deduplicated_by_id,
    },
    downloads::DownloadStatus,
    meta::MetaPreview,
};
use std::path::{Path, PathBuf};

pub(crate) const COLLECTIONS_KEY: &str = "collections_json";

/// One page of a folder's source, and where the next one begins.
pub(crate) struct SourceTitles {
    pub(crate) items: Vec<MetaPreview>,
    pub(crate) next: Option<u32>,
}
/// What a source says whose catalog no addon has.
pub(crate) const NO_ADDON: &str = "collections_folder_addon_not_found";

/// `findCollectionCatalog`: the addon the source names first, then any that has the catalog.
pub(crate) fn source_catalog<'a>(
    catalogs: &'a [Catalog],
    source: &CollectionCatalogSource,
) -> Option<&'a Catalog> {
    let has = |catalog: &Catalog, id: &str| catalog.entry.id == id && catalog.entry.kind == source.kind;
    let named = |id: &str| {
        let own = |catalog: &&Catalog| catalog.manifest.id == source.addon_id && has(catalog, id);
        catalogs.iter().find(own)
    };
    let first = source.catalog_id.split(',').next().unwrap_or_default();
    named(&source.catalog_id)
        .or_else(|| named(first))
        .or_else(|| catalogs.iter().find(|catalog| has(catalog, &source.catalog_id)))
}

impl Data {
    pub(crate) fn collections(&self) -> Result<Vec<Collection>> {
        let key = nuvio_storage::profile_setting_key(COLLECTIONS_KEY, self.profile);
        let Some(raw) = self.db.get_setting(&key).map_err(err)? else {
            return Ok(Vec::new());
        };
        decode_collections(&raw)
            .map(deduplicated_by_id)
            .map(|list| self.with_folder_settings(list))
            .map_err(|_| "The saved collections could not be read.".into())
    }

    pub(crate) fn check_folder_snapshot(
        &self,
        collection: &str,
        folder: &str,
        expected: &[CollectionSource],
    ) -> Result<()> {
        let saved = self
            .collections()?
            .into_iter()
            .find(|c| c.id == collection)
            .and_then(|c| c.folders.into_iter().find(|f| f.id == folder));
        if saved.is_none_or(|f| f.resolved_sources() != expected) {
            return Err("This collection folder changed. Go back and reopen it.".into());
        }
        Ok(())
    }

    pub(crate) fn check_tmdb_folder_item(
        &self,
        collection: &str,
        folder: &str,
        expected: &[CollectionSource],
    ) -> Result<()> {
        self.check_folder_snapshot(collection, folder, expected)?;
        self.tmdb_lists().map(|_| ())
    }

    /// Titles of a source of a folder that is open.
    pub(crate) async fn folder_source(
        &self,
        collection: &str,
        folder: &str,
        expected: &[CollectionSource],
        source: &CollectionSource,
        skip: u32,
    ) -> std::result::Result<SourceTitles, Failure> {
        let unchanged = || {
            self.check_folder_snapshot(collection, folder, expected)
                .map_err(Failure::message)
        };
        unchanged()?;
        if !expected.contains(source) {
            return Err(Failure::message(
                "This source does not belong to the selected folder.",
            ));
        }
        let mut page = if source.is_tmdb() || source.is_trakt() {
            let number = skip.max(1);
            let found = self.source_page(source, number).await?;
            let next = found.next_skip.and_then(|next| u32::try_from(next).ok());
            SourceTitles {
                items: found.items,
                next: next.filter(|next| *next > number),
            }
        } else {
            self.catalog_source(source, skip).await?
        };
        unchanged()?;
        // Folders follow the profile's Home setting. Where the next page begins never depends on
        // how many titles that left.
        let settings = self.native_home_settings().map_err(Failure::message)?;
        super::home::release_filter(&mut page.items, &settings);
        Ok(page)
    }

    /// Titles of a source that an addon has.
    pub(crate) async fn catalog_source(
        &self,
        source: &CollectionSource,
        skip: u32,
    ) -> std::result::Result<SourceTitles, Failure> {
        let missing = || Failure::key(NO_ADDON);
        let wanted = source.addon_catalog_source().ok_or_else(missing)?;
        let catalogs = self.catalogs().map_err(Failure::message)?;
        let catalog = source_catalog(&catalogs, &wanted).cloned().ok_or_else(missing)?;
        let rail = self.page(catalog, "", wanted.genre, skip).await;
        let rail = rail.map_err(Failure::message)?;
        Ok(SourceTitles {
            next: (rail.more && rail.skip > skip).then_some(rail.skip),
            items: rail.items,
        })
    }

    pub(crate) fn downloaded_playback(
        &self,
        id: &str,
        root: &Path,
    ) -> Result<(PathBuf, nuvio_trackers::WatchProgressPlaybackSession)> {
        let item = self
            .stored_downloads()?
            .items
            .into_iter()
            .find(|i| i.id == id && i.status == DownloadStatus::Completed)
            .ok_or("This download is not complete or is no longer available.")?;
        // Never follow a stored URI: only the recorded final file inside the managed download
        // directory is eligible. Stale paths survive moving the application data directory.
        let path =
            managed_file(root, &item.file_name).ok_or("The downloaded media is missing from this device.")?;
        Ok((
            path,
            nuvio_trackers::WatchProgressPlaybackSession {
                profile_id: self.profile,
                content_type: item.content_type,
                parent_meta_type: item.parent_meta_type,
                parent_meta_id: item.parent_meta_id,
                video_id: item.video_id,
                title: item.title,
                poster: item.poster,
                logo: item.logo,
                background: item.background,
                episode_title: item.episode_title,
                season_number: item.season_number,
                episode_number: item.episode_number,
                provider_name: Some(item.provider_name),
                provider_addon_id: item.provider_addon_id,
                ..Default::default()
            },
        ))
    }
}

pub(crate) fn download_config(
    path: &Path,
    root: &Path,
    resume: nuvio_trackers::StreamResumeState,
) -> Result<nuvio_core::PlayerInitConfig> {
    let source_url = url::Url::from_file_path(path)
        .map_err(|_| "The downloaded file path is invalid.")?
        .to_string();
    let trusted_unc_roots = root
        .to_str()
        .and_then(nuvio_core::media_source::unc_root)
        .into_iter()
        .collect::<Vec<_>>();
    if !nuvio_core::media_source::is_allowed_player_source_in(&source_url, &trusted_unc_roots) {
        return Err("The downloaded file is not in a trusted local folder.".into());
    }
    Ok(nuvio_core::PlayerInitConfig {
        source_url,
        trusted_unc_roots,
        initial_position_ms: resume.position_ms.unwrap_or_default(),
        initial_progress_fraction: resume.progress_fraction,
        lavf_options: Some("protocol_whitelist=file".into()),
        ..Default::default()
    })
}

fn managed_file(root: &Path, name: &str) -> Option<PathBuf> {
    if name.is_empty()
        || name.trim() != name
        || name.ends_with('.')
        || name.contains(['/', '\\', ':', '\0'])
        || Path::new(name).file_name()?.to_str()? != name
        || name.to_ascii_lowercase().ends_with(".part")
    {
        return None;
    }
    let root = root.canonicalize().ok()?;
    let path = root.join(name);
    let meta = path.symlink_metadata().ok()?;
    if !meta.file_type().is_file() || meta.len() == 0 {
        return None;
    }
    let path = path.canonicalize().ok()?;
    (path.parent()? == root).then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(target_os = "linux")]
    use crate::services::downloads::Downloads;
    use nuvio_core::downloads::{DownloadItem, StoredDownloadsPayload};
    use std::sync::Arc;

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "run tools/verify-desktop.sh with generated media and libmpv"]
    fn real_desktop_download_file_decodes() {
        fixture_download_decodes(false);
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "run tools/verify-desktop.sh with generated media and libmpv"]
    fn real_desktop_download_file_decodes_series() {
        fixture_download_decodes(true);
    }

    #[cfg(target_os = "linux")]
    fn fixture_download_decodes(series: bool) {
        let root =
            PathBuf::from(std::env::var_os("NUVIO_APP_SMOKE_DIR").expect("Use tools/verify-desktop.sh"));
        nuvio_player::mpv_ffi::init_linux_locale();
        use std::{
            io::{BufRead, BufReader, Write},
            net::TcpListener,
            time::Duration,
        };
        let original = std::fs::read(root.join("clip.mp4")).unwrap();
        let body = original.clone();
        let download_dir = root.join(format!("actual-download-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&download_dir).unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let _dir = Cleanup(download_dir.clone());
        let provider = TcpListener::bind("127.0.0.1:0").unwrap();
        provider.set_nonblocking(true).unwrap();
        let base = format!("http://{}", provider.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            for (route,content_type,bytes) in [
                ("/manifest.json","application/json", br#"{"id":"fixture.download","name":"Downloads","version":"1.0.0","resources":["stream"],"types":["movie"]}"#.as_slice()),
                ("/clip.mp4?sig=temporary-download-token","video/mp4",body.as_slice()),
            ] {
                let deadline=std::time::Instant::now()+Duration::from_secs(8);
                let mut conn=loop {
                    match provider.accept() {
                        Ok((c,_))=>break c,
                        Err(e) if e.kind()==std::io::ErrorKind::WouldBlock && std::time::Instant::now()<deadline
                            => std::thread::sleep(Duration::from_millis(5)),
                        Err(e)=>panic!("missing transfer request: {e}")
                    }
                };
                conn.set_nonblocking(false).unwrap();
                conn.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
                let mut line=String::new();
                BufReader::new(&conn).read_line(&mut line).unwrap();
                assert_eq!(line.split_whitespace().next(), Some("GET"));
                assert_eq!(line.split_whitespace().nth(1),Some(route));
                write!(conn,"HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",bytes.len()).unwrap();
                conn.write_all(bytes).unwrap();
            }
        });
        let db = Arc::new(nuvio_storage::Database::open_in_memory().unwrap());
        let d = Data::new(db.clone(), 1, 1).unwrap();
        let id = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                d.addons()
                    .install(&d.client, &format!("{base}/manifest.json"), true)
                    .await
                    .unwrap();
                let parent = if series {
                    "series:download"
                } else {
                    "movie:download"
                };
                let video = if series { "series:download:2:7" } else { parent };
                let m = nuvio_core::meta::MetaDetails {
                    id: parent.into(),
                    kind: if series { "series".into() } else { "movie".into() },
                    name: "Managed clip".into(),
                    videos: if series {
                        vec![nuvio_core::meta::MetaVideo {
                            id: video.into(),
                            title: "Episode seven".into(),
                            season: Some(2),
                            episode: Some(7),
                            ..Default::default()
                        }]
                    } else {
                        Vec::new()
                    },
                    ..Default::default()
                };
                let r = nuvio_core::streams::StreamItem {
                    url: Some(format!("{base}/clip.mp4?sig=temporary-download-token")),
                    ..Default::default()
                };
                let downloads = Downloads::open(d.clone(), download_dir.clone());
                let mut news = downloads.news();
                downloads.add(&m, video, &r).await.unwrap();
                let finished = |items: &[DownloadItem]| items[0].status == DownloadStatus::Completed;
                while !finished(&downloads.items().unwrap()) {
                    news.changed().await.unwrap();
                }
                let rows = downloads.items().unwrap();
                if series {
                    let item = &rows[0];
                    assert_eq!(
                        (
                            &*item.parent_meta_id,
                            item.season_number,
                            item.episode_number,
                            item.episode_title.as_deref()
                        ),
                        ("series:download", Some(2), Some(7), Some("Episode seven"))
                    );
                    let other = Data::new(db.clone(), 2, 1).unwrap();
                    assert!(other.stored_downloads().unwrap().items.is_empty());
                }
                rows[0].id.clone()
            });
        server.join().unwrap();
        let (path, s) = d.downloaded_playback(&id, &download_dir).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), original);
        let cfg = download_config(&path, &download_dir, d.resume(&s).unwrap()).unwrap();
        let (_connection, updates) = crate::player::open_config(cfg).unwrap();
        let started = std::time::Instant::now();
        loop {
            let frame = updates.borrow();
            assert!(
                frame.error.is_none(),
                "Managed file playback failed: {:?}",
                frame.error
            );
            if frame.frame.is_some() && frame.playback.position_ms > 1000 {
                break;
            }
            assert!(
                started.elapsed() < std::time::Duration::from_secs(8),
                "No decoded frame for managed file"
            );
            drop(frame);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    #[test]
    fn legacy_addon_sources_send_genre_and_paginate() {
        use std::{
            io::{BufRead, BufReader, Write},
            net::TcpListener,
            time::Duration,
        };
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        let responses = [
            (
                "/manifest.json",
                r#"{"id":"fixture.collection","name":"Fixture","version":"1.0.0","resources":["catalog"],"types":["movie"],"catalogs":[{"type":"movie","id":"titles","extra":[{"name":"genre","isRequired":true,"options":["Science Fiction"]},{"name":"skip"}]}]}"#,
            ),
            (
                "/catalog/movie/titles/genre=Science%20Fiction.json",
                r#"{"metas":[{"id":"one","type":"movie","name":"First"}]}"#,
            ),
            (
                "/catalog/movie/titles/genre=Science%20Fiction&skip=1.json",
                r#"{"metas":[{"id":"two","type":"movie","name":"Second"}]}"#,
            ),
            (
                "/catalog/movie/titles/genre=Science%20Fiction&skip=2.json",
                r#"{"metas":[]}"#,
            ),
        ];
        let server = std::thread::spawn(move || {
            for (expected, body) in responses {
                let deadline = std::time::Instant::now() + Duration::from_secs(8);
                let mut conn = loop {
                    match listener.accept() {
                        Ok((c, _)) => break c,
                        Err(e)
                            if e.kind() == std::io::ErrorKind::WouldBlock
                                && std::time::Instant::now() < deadline =>
                        {
                            std::thread::sleep(Duration::from_millis(5))
                        }
                        Err(e) => panic!("missing collection request {expected}: {e}"),
                    }
                };
                // Windows hands the listener's non-blocking mode to accepted connections.
                conn.set_nonblocking(false).unwrap();
                conn.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
                let mut line = String::new();
                BufReader::new(&conn).read_line(&mut line).unwrap();
                assert_eq!(line.split_whitespace().nth(1), Some(expected));
                write!(conn,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
            }
        });
        let db = Arc::new(nuvio_storage::Database::open_in_memory().unwrap());
        let d = Data::new(db.clone(), 1, 1).unwrap();
        db.set_setting(&nuvio_storage::profile_setting_key(COLLECTIONS_KEY,1),r#"[{"id":"c","title":"Collection","folders":[{"id":"f","title":"Folder","catalogSources":[{"addonId":"fixture.collection","type":"movie","catalogId":"titles","genre":"Science Fiction"}]}]}]"#).unwrap();
        let source = d.collections().unwrap()[0].folders[0]
            .resolved_sources()
            .remove(0);
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                d.addons()
                    .install(&d.client, &format!("{base}/manifest.json"), true)
                    .await
                    .unwrap();
                let expected = std::slice::from_ref(&source);
                let page = |skip| d.folder_source("c", "f", expected, &source, skip);
                let first = page(0).await.unwrap();
                assert_eq!(first.items[0].id, "one");
                let second = page(first.next.unwrap()).await.unwrap();
                assert_eq!(second.items[0].id, "two");
                let end = page(second.next.unwrap()).await.unwrap();
                assert!(end.items.is_empty() && end.next.is_none());
                assert!(d.folder_source("c", "f", &[], &source, 0).await.is_err());
            });
        server.join().unwrap();
    }

    #[test]
    fn stored_data_is_profile_scoped_and_untrusted_paths_are_ignored() {
        let db = Arc::new(nuvio_storage::Database::open_in_memory().unwrap());
        let one = Data::new(db.clone(), 1, 1).unwrap();
        let two = Data::new(db.clone(), 2, 1).unwrap();
        let root = std::env::temp_dir().join(format!("nuvio-download-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let _dir = Cleanup(root.clone());
        std::fs::write(root.join("movie.mp4"), b"fixture movie").unwrap();
        db.set_setting(
            &nuvio_storage::profile_setting_key(COLLECTIONS_KEY, 1),
            r#"[{"id":"sample","title":"Test","folders":[]}]"#,
        )
        .unwrap();
        let items = StoredDownloadsPayload {
            items: vec![DownloadItem {
                id: "owned".into(),
                status: DownloadStatus::Completed,
                title: "Sample".into(),
                file_name: "movie.mp4".into(),
                local_file_uri: Some("file:///private/other.mp4".into()),
                ..Default::default()
            }],
        };
        db.set_setting(
            &nuvio_storage::profile_setting_key("downloads", 1),
            &serde_json::to_string(&items).unwrap(),
        )
        .unwrap();
        assert_eq!(one.collections().unwrap()[0].title, "Test");
        assert!(two.collections().unwrap().is_empty());
        assert_eq!(one.stored_downloads().unwrap().items.len(), 1);
        assert!(two.stored_downloads().unwrap().items.is_empty());
        assert!(two.downloaded_playback("owned", &root).is_err());
        let (playback, s) = one.downloaded_playback("owned", &root).unwrap();
        assert_eq!(playback, root.join("movie.mp4").canonicalize().unwrap());
        assert_eq!(s.profile_id, 1);
        let scoped = Data::new(Arc::new(db.session_handle()), 1, 1).unwrap();
        db.replace_session("another-account", true).unwrap();
        assert!(scoped.collections().is_err());
        assert!(scoped.downloaded_playback("owned", &root).is_err());
        for bad in [
            "../movie.mp4",
            "/movie.mp4",
            "other\\movie.mp4",
            "movie.mp4:other",
            "movie.mp4.",
            "movie.mp4.part",
        ] {
            assert!(managed_file(&root, bad).is_none());
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(root.join("movie.mp4"), root.join("link.mp4")).unwrap();
            assert!(managed_file(&root, "link.mp4").is_none());
        }
    }
}

pub(crate) mod editor;
pub(crate) mod sources;

#[cfg(test)]
pub(crate) fn test_profile_data(db: std::sync::Arc<nuvio_storage::Database>, profile: i32) -> Result<Data> {
    Data::new(db, profile, profile)
}

pub(crate) mod archive;

