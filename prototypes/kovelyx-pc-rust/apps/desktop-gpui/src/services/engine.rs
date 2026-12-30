//! GPUI adapter for playback engines. Raw URLs and protected playback stay on their original
//! acceptance boundary; a torrent's backend lease must be retained for its route to work.
use super::{Data, Result, err, network_source};
use nuvio_core::{
    downloads::DownloadTorrentSource,
    paths::{HostOs, app_dir},
    streams::{StreamItem, sanitize_playback_headers},
    ui_text::marker_with,
};
use nuvio_engines::p2p::{
    P2pSettings, P2pStreamRequest, canonical_p2p_info_hash,
    playback::{self, PlaybackLease},
};
use nuvio_storage::{Database, profile_setting_key};
pub(crate) use playback::{Activity, Peers};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Clone, Default)]
pub struct EngineAccess {
    library: Option<PathBuf>,
    enabled: bool,
    /// What the torrent engine does.
    pub(crate) torrents: playback::Told,
    pub(crate) usenet: super::usenet::Access,
    pub(crate) servers: super::media_servers::Access,
    #[cfg(test)]
    pub(crate) made_up_torrents: Option<MadeUp>,
}
#[cfg(test)]
pub(crate) type MadeUp = Arc<dyn Fn(&DownloadTorrentSource) -> Result<Arc<dyn TorrentFile>> + Send + Sync>;

/// The file of a torrent that a download reads, for as long as this is held.
pub(crate) trait TorrentFile: Send + Sync {
    fn url(&self) -> &str;
    fn peers(&self) -> Option<Peers>;
    /// The engine that serves it is still the one in use.
    fn is_open(&self) -> bool {
        true
    }
    /// The same torrent is being watched, which goes first.
    fn plays(&self) -> bool {
        false
    }
}
impl TorrentFile for playback::Download {
    fn url(&self) -> &str {
        self.url()
    }
    fn peers(&self) -> Option<Peers> {
        self.peers()
    }
    fn is_open(&self) -> bool {
        self.is_open()
    }
    fn plays(&self) -> bool {
        self.plays()
    }
}
impl EngineAccess {
    pub fn load(db: &Database, profile: i32) -> Self {
        Self {
            library: engine_library(),
            enabled: stored(db, profile).p2p_enabled,
            torrents: Default::default(),
            usenet: super::usenet::Access::detect(db, profile),
            servers: Default::default(),
            #[cfg(test)]
            made_up_torrents: None,
        }
    }

    pub fn torrent_available(&self) -> bool {
        self.library.is_some()
    }
    /// The profile's choice, which is stored by who changes it.
    pub(crate) fn allow_torrents(&mut self, allow: bool) {
        self.enabled = allow;
    }
    pub fn torrent_enabled(&self) -> bool {
        self.enabled && self.torrent_available()
    }
    /// A torrent that would play if the profile allowed P2P.
    pub fn needs_consent(&self, row: &StreamItem) -> bool {
        !self.enabled && self.torrent_available() && request(row).is_some()
    }
    pub fn can_torrent(&self, row: &StreamItem) -> bool {
        self.torrent_enabled() && request(row).is_some()
    }
    pub fn can_play(&self, row: &StreamItem) -> bool {
        // libmpv decrypts what it opens by its address (ClearKey), and nothing else.
        network_source(row).is_some()
            || row.behavior_hints.clear_keys.is_none()
                && (self.can_torrent(row) || self.usenet.can_play(row) || self.servers.can_play(row))
    }
}

pub struct Prepared {
    pub url: String,
    /// What a file of the user's own needs besides, to be opened as nothing but that.
    pub file: Option<nuvio_core::PlayerInitConfig>,
    pub headers: Vec<String>,
    pub torrent: Option<PlaybackLease>,
    pub usenet: Option<super::usenet::Lease>,
    pub server: Option<super::media_servers::ServerPlayback>,
    /// What Reuse Last Link keeps of it.
    pub link: Option<nuvio_core::stream_auto_play::cache::CachedStreamLink>,
}

fn stored(db: &Database, profile: i32) -> P2pSettings {
    P2pSettings::from_storage(|key| db.get_setting(&profile_setting_key(key, profile)).ok().flatten())
}

impl Data {
    pub(crate) fn set_torrent_enabled(&mut self, enabled: bool) -> Result<()> {
        if enabled && self.engines.library.is_none() {
            return Err("The torrent engine is not installed.".into());
        }
        self.db
            .set_setting(
                &profile_setting_key("p2p_enabled", self.profile),
                if enabled { "true" } else { "false" },
            )
            .map_err(err)?;
        self.engines.enabled = enabled;
        Ok(())
    }

    pub async fn prepare_playback(
        &self,
        row: &StreamItem,
        media: &str,
        video: &str,
        season: Option<i32>,
        episode: Option<i32>,
        force_transcode: bool,
    ) -> Result<Prepared> {
        if let Some(file) = self.local_playback(row) {
            let file = file?;
            return Ok(Prepared {
                url: file.source_url.clone(),
                file: Some(file),
                headers: vec![],
                torrent: None,
                usenet: None,
                server: None,
                link: None,
            });
        }
        let resolved = self.resolve_debrid(row, season, episode).await?;
        let row = &resolved;
        let link = super::last_link::entry(row);
        if let Some(url) = network_source(row) {
            return Ok(Prepared {
                url: url.to_owned(),
                file: None,
                headers: sanitize_playback_headers(row.request_headers())
                    .into_iter()
                    .map(|(k, v)| format!("{k}: {v}"))
                    .collect(),
                torrent: None,
                usenet: None,
                server: None,
                link,
            });
        }
        if super::usenet::Access::is_private_row(row) {
            let mut lease = self.prepare_usenet(row, media, video, season, episode).await?;
            let link = lease.kept.take();
            return Ok(Prepared {
                url: lease.url.clone(),
                file: None,
                headers: vec![],
                torrent: None,
                usenet: Some(lease),
                server: None,
                link,
            });
        }
        if super::media_servers::Access::recognizes(row) {
            let server = self
                .prepare_media_server(row, media, video, force_transcode)
                .await?;
            return Ok(Prepared {
                url: server.lease.url().to_owned(),
                file: None,
                headers: vec![],
                torrent: None,
                usenet: None,
                server: Some(server),
                link: None,
            });
        }
        let request =
            request(row).ok_or("This source requires an engine not available in this frontend yet.")?;
        let library = self
            .engines
            .library
            .clone()
            .ok_or("The torrent engine is not installed.")?;
        // Reread the opted-in setting at the point of use; a stale UI never starts an engine
        // after opt-out. The scoped database also rejects access after account revocation.
        let settings = stored(&self.db, self.profile);
        if !settings.p2p_enabled {
            return Err("Torrent playback is disabled for this profile.".into());
        }
        let paths = self.torrent_paths(library)?;
        let lease = playback::start(paths, settings, request, self.engines.torrents.clone())
            .await
            .map_err(|error| marker_with("player_error_failed_start_torrent", &[&error.to_string()]))?;
        // Never attach an addon's request headers to an engine capability URL.
        Ok(Prepared {
            url: lease.url().to_owned(),
            file: None,
            headers: vec![],
            torrent: Some(lease),
            usenet: None,
            server: None,
            link,
        })
    }
}

/// What is kept of a torrent that is downloaded.
pub(super) fn torrent_source(row: &StreamItem) -> Option<DownloadTorrentSource> {
    let request = request(row)?;
    Some(DownloadTorrentSource {
        info_hash: request.info_hash,
        file_idx: request.file_idx.and_then(|index| i32::try_from(index).ok()),
        filename: request.filename,
        trackers: row.p2p_trackers(),
    })
}

impl Data {
    /// The profile's choice as it is now.
    pub(super) fn allows_torrents(&self) -> bool {
        stored(&self.db, self.profile).p2p_enabled
    }
    pub(super) async fn open_torrent(&self, source: &DownloadTorrentSource) -> Result<Arc<dyn TorrentFile>> {
        #[cfg(test)]
        if let Some(open) = &self.engines.made_up_torrents {
            return open(source);
        }
        let library = self.engines.library.clone();
        let paths = self.torrent_paths(library.ok_or("The torrent engine is not installed.")?)?;
        let request = P2pStreamRequest {
            info_hash: source.info_hash.clone(),
            file_idx: source.file_idx.and_then(|index| u32::try_from(index).ok()),
            filename: source.filename.clone(),
            // As when it plays, see `request`.
            trackers: vec![],
        };
        let file = playback::download(paths, stored(&self.db, self.profile), request).await;
        file.map(|file| Arc::new(file) as Arc<dyn TorrentFile>)
            .map_err(err)
    }
    fn torrent_paths(&self, library: PathBuf) -> Result<playback::Paths> {
        let cache = dirs::cache_dir().ok_or("The app cache directory is unavailable.")?;
        let account = self
            .db
            .get_or_init_setting("account.cache_id", |old| {
                old.and_then(|id| uuid::Uuid::parse_str(id).ok())
                    .unwrap_or_else(uuid::Uuid::new_v4)
                    .to_string()
            })
            .map_err(err)?;
        let folder = app_dir(&cache, HostOs::current())
            .join("gpui-p2p")
            .join(account)
            .join(format!("profile-{}", self.profile));
        Ok(playback::Paths {
            library,
            state: folder.join("state"),
            cache: folder.join("cache"),
        })
    }
    /// `p2pClearCache`: how much the torrents' cache let go of.
    pub(crate) async fn clear_torrent_cache(&self) -> Result<u64> {
        let library = self.engines.library.clone();
        let paths = self.torrent_paths(library.ok_or("The torrent engine is not installed.")?)?;
        let settings = stored(&self.db, self.profile);
        playback::clear_cache(paths, settings, self.engines.torrents.clone())
            .await
            .map_err(|error| error.to_string())
    }
    /// The user does not want to see what torrents do.
    pub(crate) fn hides_torrent_stats(&self) -> bool {
        stored(&self.db, self.profile).hide_torrent_stats
    }
}

fn request(row: &StreamItem) -> Option<P2pStreamRequest> {
    if !row.needs_local_debrid_resolve()
        || row.behavior_hints.clear_keys.is_some()
        || row.client_resolve.is_some()
        || row.server_target.is_some()
        || row.nzb_url.is_some()
    {
        return None;
    }
    let raw = row.p2p_info_hash()?;
    let info_hash = canonical_p2p_info_hash(&raw).ok()?;
    Some(P2pStreamRequest {
        info_hash,
        file_idx: row.p2p_file_idx().and_then(|i| u32::try_from(i).ok()),
        filename: row
            .behavior_hints
            .filename
            .clone()
            .filter(|s| s.len() <= 255 && !s.chars().any(char::is_control)),
        // Addon-provided tracker hosts aren't authorized for the native engine, which has its
        // own DNS/network session. The app's established default trackers cover public sources.
        trackers: vec![],
    })
}

fn engine_library() -> Option<PathBuf> {
    let binary = if cfg!(windows) {
        "nuvio_engine.dll"
    } else if cfg!(target_os = "macos") {
        "libnuvio_engine.dylib"
    } else {
        "libnuvio_engine.so"
    };
    locate(
        std::env::current_exe().ok().as_deref().and_then(Path::parent),
        nuvio_player::mpv_ffi::path_override(
            nuvio_player::mpv_ffi::READS_PATH_OVERRIDES,
            "NUVIO_ENGINE_PATH",
        ),
        binary,
    )
}
fn locate(exe_folder: Option<&Path>, debug_override: Option<PathBuf>, binary: &str) -> Option<PathBuf> {
    let valid = |f: &Path| f.is_absolute() && f.to_str().is_some() && f.is_file();
    if let Some(path) = debug_override {
        return valid(&path).then_some(path);
    }
    let exe = exe_folder?;
    let candidates = [exe.join("binaries").join(binary), exe.join(binary)];
    #[cfg(target_os = "macos")]
    let candidates = exe
        .parent()
        .into_iter()
        .flat_map(|contents| {
            [
                contents.join("Resources/binaries").join(binary),
                contents.join("Resources").join(binary),
            ]
        })
        .chain(candidates);
    candidates.into_iter().find(|f| valid(f))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_valid_native_torrent_is_accepted() {
        let hash = "a".repeat(40);
        let mut row = StreamItem {
            info_hash: Some(hash.clone()),
            file_idx: Some(4),
            sources: vec!["tracker:http://localhost:80/".into()],
            ..Default::default()
        };
        let r = request(&row).unwrap();
        assert_eq!(r.info_hash, hash);
        assert_eq!(r.file_idx, Some(4));
        assert!(r.trackers.is_empty());
        row.nzb_url = Some("http://127.0.0.1/stale.nzb".into());
        assert!(request(&row).is_none());
        row.nzb_url = None;
        row.info_hash = Some("invalid hash".into());
        assert!(request(&row).is_none());
    }
    #[test]
    fn a_bad_developer_override_does_not_fall_back_to_another_engine() {
        assert!(
            locate(
                None,
                Some(PathBuf::from("invalid/relative-engine")),
                "nuvio_engine.test"
            )
            .is_none()
        );
    }
}
