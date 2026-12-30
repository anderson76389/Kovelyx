//! What the connected accounts keep in the cloud, for one profile, and the files to play from it.
use super::{Data, Result, err};
use nuvio_engines::{
    cloud_library::{
        CloudLibraryFile, CloudLibraryItem, CloudLibraryItemType, CloudLibraryPlaybackResult,
        CloudListingOrigins, refresh_cloud_library_from, resolve_cloud_library_playback_from,
    },
    debrid::{
        PREMIUMIZE_ID, TORBOX_ID,
        settings::{DebridSettings, keys},
    },
};
use nuvio_net::{HttpClient, NetConfig, target_guard::LocalTargetGuard};
use nuvio_trackers::WatchProgressPlaybackSession;
use std::{
    sync::{Arc, Weak},
    time::Duration,
};

/// What an account may list at most, and an entry of it.
const MAX_ITEMS: usize = 20_000;
const MAX_FILES: usize = 2_000;
/// `CLOUD_LIBRARY_CONTENT_TYPE`.
pub(crate) const CONTENT_TYPE: &str = "cloud";
pub(crate) const TORBOX_POSTER: &str = "https://torbox.app/assets/logo-bb7a9579.svg";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Availability {
    Disabled,
    Disconnected,
    Locked,
    Connected,
}

#[derive(Clone)]
pub struct Inventory {
    pub providers: Vec<Provider>,
}

#[derive(Clone)]
pub struct Provider {
    pub name: &'static str,
    pub unavailable: bool,
    pub items: Vec<Item>,
}

#[derive(Clone)]
pub struct Item {
    pub kind: CloudLibraryItemType,
    pub name: String,
    pub status: Option<String>,
    pub progress_percent: Option<u8>,
    pub size: Option<u64>,
    pub files: Vec<String>,
    /// How large each of them is, in the same order.
    pub sizes: Vec<Option<u64>>,
    tickets: Vec<Option<Arc<CloudFileTicket>>>,
}

impl Item {
    pub fn playback_ticket(&self, index: usize) -> Option<Arc<CloudFileTicket>> {
        self.tickets.get(index)?.clone()
    }
}

// These types intentionally implement neither Debug nor Serialize. Only display-safe strings and
// Arc identity leave this module; remote IDs, credentials and links never cross the renderer.
struct CloudOwner {
    db: Weak<nuvio_storage::Database>,
    profile: i32,
    key: String,
    origins: CloudListingOrigins,
}
pub(crate) struct CloudFileTicket {
    owner: Arc<CloudOwner>,
    item: Arc<CloudLibraryItem>,
    file: CloudLibraryFile,
}

/// A cloud file's link, and what is kept of watching it.
pub(crate) struct CloudPlayback {
    pub(crate) url: String,
    pub(crate) session: WatchProgressPlaybackSession,
}

/// `CloudLibraryPlaybackTargetLookupResult`.
pub(crate) enum CloudTarget {
    Found(Arc<CloudFileTicket>),
    Disabled,
    NotConnected(Option<&'static str>),
    Missing,
}

/// The service a kept title belongs to: `torbox` of `torbox:Torrent:11`.
fn provider_of(content: &str) -> &str {
    let content = content.trim();
    let content = content.strip_prefix("cloud:").unwrap_or(content);
    content.split(':').next().unwrap_or_default()
}

/// `cloudLibraryProviderPosterUrl`.
fn poster(provider: &str) -> Option<String> {
    let url = match provider {
        TORBOX_ID => TORBOX_POSTER,
        PREMIUMIZE_ID => "https://www.premiumize.me/icon_normal.svg",
        _ => return None,
    };
    Some(url.into())
}

impl CloudFileTicket {
    fn credentials(&self, data: &Data) -> Option<DebridSettings> {
        if self.owner.profile != data.profile || !self.owner.db.ptr_eq(&Arc::downgrade(&data.db)) {
            return None;
        }
        let (availability, settings) = data.cloud_credentials().ok()?;
        let key = settings.provider_api_keys.get(&self.item.provider_id);
        (availability == Availability::Connected && key == Some(&self.owner.key)).then_some(settings)
    }

    /// `launchCloudLibraryFile`: asks the service for the file's link.
    pub(crate) async fn open(self: Arc<Self>, data: Data) -> Option<CloudPlayback> {
        let settings = self.credentials(&data)?;
        let guard = if let Some(origin) = self.owner.origins.fixture_origin() {
            let fixed = origin.origin().ascii_serialization();
            LocalTargetGuard::with_source(Arc::new(move || vec![fixed.clone()]))
        } else {
            LocalTargetGuard::new()
        };
        let http = HttpClient::guarded_direct_no_redirect(NetConfig::default(), &guard).ok()?;
        let origins = &self.owner.origins;
        let asked = resolve_cloud_library_playback_from(&http, &settings, &self.item, &self.file, origins);
        let answer = tokio::time::timeout(Duration::from_secs(12), asked).await.ok()?;
        let CloudLibraryPlaybackResult::Success { url, filename, .. } = answer else {
            return None;
        };
        // The account may have been changed or signed out meanwhile.
        self.credentials(&data)?;
        let named = [filename.as_deref(), Some(&self.file.name), Some(&self.item.name)];
        let named = named.into_iter().flatten().map(str::trim);
        let title = named
            .into_iter()
            .find(|name| !name.is_empty())
            .unwrap_or_default();
        let title = private_display(title, &self.owner.key);
        let session = WatchProgressPlaybackSession {
            profile_id: data.profile,
            content_type: CONTENT_TYPE.into(),
            parent_meta_id: self.item.stable_key(),
            parent_meta_type: CONTENT_TYPE.into(),
            video_id: self.item.playback_video_id(&self.file),
            poster: poster(&self.item.provider_id),
            provider_name: Some(self.item.provider_name.clone()),
            provider_addon_id: Some(format!("cloud:{}", self.item.provider_id)),
            last_stream_title: Some(title.clone()),
            last_stream_subtitle: Some(private_display(&self.item.name, &self.owner.key))
                .filter(|name| *name != title),
            last_source_url: Some(url.clone()),
            title,
            ..Default::default()
        };
        Some(CloudPlayback { url, session })
    }
}

impl Inventory {
    /// `findCloudPlaybackTargetForProgress`: the file that was watched, or the only one there is.
    fn target(&self, content: &str, video: &str) -> Option<Arc<CloudFileTicket>> {
        let items = self.providers.iter().flat_map(|provider| &provider.items);
        let files: Vec<_> = items
            .flat_map(|item| item.tickets.iter().flatten())
            .filter(|ticket| ticket.item.stable_key() == content.trim())
            .collect();
        let exact = files
            .iter()
            .find(|ticket| ticket.item.playback_video_id(&ticket.file) == video.trim());
        let only = || files.first().filter(|_| files.len() == 1);
        exact.or_else(only).map(|ticket| Arc::clone(ticket))
    }
}

fn private_display(raw: &str, credential: &str) -> String {
    let value = raw.replace(credential, "[hidden]");
    let clean: String = value
        .trim()
        .chars()
        .filter(|ch| !ch.is_control())
        .take(512)
        .collect();
    let lower = clean.to_ascii_lowercase();
    let cutoff = ["https://", "http://", "ftp://", "magnet:", "file://"]
        .into_iter()
        .filter_map(|marker| lower.find(marker))
        .min();
    let rendered = match cutoff {
        Some(i) => format!("{}[private address]", &clean[..i]),
        None => clean,
    };
    rendered.chars().take(256).collect()
}

fn label(id: &str) -> Option<&'static str> {
    match id {
        TORBOX_ID => Some("TorBox"),
        PREMIUMIZE_ID => Some("Premiumize"),
        _ => None,
    }
}

impl Data {
    /// `findCloudPlaybackTargetForProgressResult`: the file a kept title stands for. `known` is what
    /// was listed last.
    pub(crate) async fn cloud_target(
        &self,
        content: &str,
        video: &str,
        known: Option<Inventory>,
    ) -> Result<CloudTarget> {
        let (availability, settings) = self.cloud_credentials()?;
        let provider = [content, video]
            .map(provider_of)
            .into_iter()
            .find(|id| !id.is_empty());
        let provider = provider.unwrap_or_default().to_ascii_lowercase();
        let has_key = settings.provider_api_keys.contains_key(&provider);
        match availability {
            Availability::Disabled => return Ok(CloudTarget::Disabled),
            Availability::Connected if provider.is_empty() || has_key => {}
            _ => return Ok(CloudTarget::NotConnected(label(&provider))),
        }
        if let Some(found) = known.and_then(|known| known.target(content, video)) {
            return Ok(CloudTarget::Found(found));
        }
        let asked = self.cloud_inventory(CloudListingOrigins::default(), LocalTargetGuard::new());
        let found = asked.await?.target(content, video);
        Ok(found.map_or(CloudTarget::Missing, CloudTarget::Found))
    }

    fn cloud_credentials(&self) -> Result<(Availability, DebridSettings)> {
        self.db.library_sync_state(self.profile).map_err(err)?;
        let mut settings = DebridSettings {
            cloud_library_enabled: self
                .preference(keys::CLOUD_LIBRARY_ENABLED)?
                .is_none_or(|value| value.trim().eq_ignore_ascii_case("true")),
            ..Default::default()
        };
        if !settings.cloud_library_enabled {
            return Ok((Availability::Disabled, settings));
        }
        if !self.db.provider_credentials_available() {
            return Ok((Availability::Locked, settings));
        }
        for id in [TORBOX_ID, PREMIUMIZE_ID] {
            if let Some(value) = self.preference(&keys::provider_api_key(id))? {
                let key = value.trim();
                if !key.is_empty() && key.len() <= 4096 && !key.chars().any(|ch| ch.is_control()) {
                    settings.provider_api_keys.insert(id.into(), key.into());
                }
            }
        }
        let status = if settings.provider_api_keys.is_empty() {
            Availability::Disconnected
        } else {
            Availability::Connected
        };
        Ok((status, settings))
    }

    #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
    pub fn cloud_inventory_availability(&self) -> Result<Availability> {
        self.cloud_credentials().map(|(availability, _)| availability)
    }

    /// Whether files can be listed, with a number that changes when other accounts are connected.
    pub fn cloud_accounts(&self) -> Result<(Availability, u64)> {
        use std::hash::{Hash, Hasher};
        let (availability, settings) = self.cloud_credentials()?;
        let mut accounts = std::hash::DefaultHasher::new();
        for id in [TORBOX_ID, PREMIUMIZE_ID] {
            settings.provider_api_keys.get(id).hash(&mut accounts);
        }
        Ok((availability, accounts.finish()))
    }

    pub async fn cloud_inventory(
        &self,
        origins: CloudListingOrigins,
        guard: std::sync::Arc<LocalTargetGuard>,
    ) -> Result<Inventory> {
        let (availability, settings) = self.cloud_credentials()?;
        if availability != Availability::Connected {
            return Err("Cloud Library requires an enabled, connected profile.".into());
        }
        let http = HttpClient::guarded_direct_no_redirect(NetConfig::default(), &guard)
            .map_err(|_| "Could not initialize the private cloud connection.")?;
        let state = tokio::time::timeout(
            Duration::from_secs(30),
            refresh_cloud_library_from(&http, &settings, &origins),
        )
        .await
        .map_err(|_| "The cloud library request timed out.")?;
        let (current, latest) = self.cloud_credentials()?;
        if current != Availability::Connected || settings.provider_api_keys != latest.provider_api_keys {
            return Err("The cloud account changed. Reload the library.".into());
        }
        let providers = state
            .providers
            .into_iter()
            .filter_map(|provider| {
                let name = label(&provider.provider_id)?;
                let credential = settings.provider_api_keys.get(&provider.provider_id)?;
                let owner = Arc::new(CloudOwner {
                    db: Arc::downgrade(&self.db),
                    profile: self.profile,
                    key: credential.clone(),
                    origins: origins.clone(),
                });
                Some(Provider {
                    name,
                    unavailable: provider.error_message.is_some(),
                    items: provider
                        .items
                        .into_iter()
                        .take(MAX_ITEMS)
                        .map(|mut item| {
                            let raw_files = std::mem::take(&mut item.files);
                            let item = Arc::new(item);
                            let mut counts = std::collections::HashMap::new();
                            for file in &raw_files {
                                if let Some(id) = &file.id {
                                    *counts.entry(id.as_str()).or_insert(0_u32) += 1;
                                }
                            }
                            let (files, tickets) = raw_files
                                .iter()
                                .take(MAX_FILES)
                                .map(|file| {
                                    let name = private_display(&file.name, credential);
                                    let known = file.id.as_deref();
                                    let ticket = (file.playable
                                        && known.is_some_and(|id| counts.get(id) == Some(&1)))
                                    .then(|| {
                                        Arc::new(CloudFileTicket {
                                            owner: owner.clone(),
                                            item: item.clone(),
                                            file: file.clone(),
                                        })
                                    });
                                    (name, ticket)
                                })
                                .unzip();
                            Item {
                                kind: item.kind,
                                name: private_display(&item.name, credential),
                                status: item.status.as_deref().map(|raw| private_display(raw, credential)),
                                size: item.size_bytes,
                                progress_percent: item
                                    .progress_fraction
                                    .filter(|p| p.is_finite())
                                    .map(|p| (p.clamp(0., 1.) * 100.).round() as u8),
                                files,
                                sizes: raw_files
                                    .iter()
                                    .take(MAX_FILES)
                                    .map(|file| file.size_bytes)
                                    .collect(),
                                tickets,
                            }
                        })
                        .collect(),
                })
            })
            .collect();
        Ok(Inventory { providers })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kept_title_finds_its_file_or_the_only_one_there_is() {
        let owner = Arc::new(CloudOwner {
            db: Weak::new(),
            profile: 1,
            key: String::new(),
            origins: Default::default(),
        });
        let entry = |id: &str, files: &[&str]| {
            let item = Arc::new(CloudLibraryItem {
                provider_id: TORBOX_ID.into(),
                provider_name: "Torbox".into(),
                id: id.into(),
                kind: CloudLibraryItemType::Torrent,
                name: id.into(),
                status: None,
                size_bytes: None,
                progress_fraction: None,
                files: Vec::new(),
            });
            let ticket = |id: &&str| CloudFileTicket {
                owner: owner.clone(),
                item: item.clone(),
                file: CloudLibraryFile {
                    id: Some(id.to_string()),
                    name: format!("{id}.mkv"),
                    size_bytes: None,
                    mime_type: None,
                    playable: true,
                    playback_url: None,
                },
            };
            Item {
                kind: item.kind,
                name: item.name.clone(),
                status: None,
                progress_percent: None,
                size: None,
                files: files.iter().map(|file| file.to_string()).collect(),
                sizes: vec![None; files.len()],
                tickets: files.iter().map(|id| Some(Arc::new(ticket(id)))).collect(),
            }
        };
        let inventory = Inventory {
            providers: vec![Provider {
                name: "TorBox",
                unavailable: false,
                items: vec![entry("11", &["2", "3"]), entry("12", &["7"])],
            }],
        };
        let found = |content, video| {
            let ticket = inventory.target(content, video)?;
            ticket.file.id.clone()
        };
        assert_eq!(
            found("torbox:Torrent:11", "torbox:Torrent:11:3").as_deref(),
            Some("3")
        );
        assert_eq!(found("torbox:Torrent:11", "torbox:Torrent:11:9"), None);
        assert_eq!(
            found("torbox:Torrent:12", "torbox:Torrent:12:gone").as_deref(),
            Some("7")
        );
        assert_eq!(found("torbox:Torrent:13", "torbox:Torrent:13:1"), None);
        assert_eq!(provider_of("cloud:torbox"), "torbox");
        assert_eq!(provider_of("torbox:Torrent:11"), "torbox");
    }
}
