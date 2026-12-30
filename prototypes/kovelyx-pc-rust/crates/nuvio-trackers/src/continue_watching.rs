//! The Home Continue Watching row for in-progress rows (`ContinueWatchingItem`,
//! `toContinueWatchingItem`, `buildHomeContinueWatchingItems`) and the metadata enrichment of
//! sparse rows (`WatchProgressMetadataProjection`).

use crate::progress::{SOURCE_LOCAL, WatchProgressEntry, continue_watching_entries};
use crate::tracking::WatchProgressSource;
use nuvio_core::watch_progress::build_watch_progress_key;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

/// `HomeContinueWatchingMaxRecentProgressItems`.
pub const HOME_MAX_RECENT_PROGRESS_ITEMS: usize = 300;
/// `WATCH_PROGRESS_METADATA_RESOLUTION_LIMIT`.
pub const METADATA_RESOLUTION_LIMIT: usize = 64;
/// `WATCH_PROGRESS_METADATA_RESOLUTION_CONCURRENCY`.
pub const METADATA_RESOLUTION_CONCURRENCY: usize = 4;
/// `WATCH_PROGRESS_METADATA_FETCH_ATTEMPTS`.
pub const METADATA_FETCH_ATTEMPTS: u32 = 3;
/// `WATCH_PROGRESS_METADATA_ENRICHMENT_MAX_ATTEMPTS`.
pub const METADATA_ENRICHMENT_MAX_ATTEMPTS: u32 = 3;
/// `WATCH_PROGRESS_METADATA_RETRY_BASE_DELAY_MS`.
pub const METADATA_RETRY_BASE_DELAY_MS: u64 = 750;

/// `ContinueWatchingItem` for a progress row (next-up fields stay at their defaults).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContinueWatchingItem {
    pub parent_meta_id: String,
    pub parent_meta_type: String,
    pub video_id: String,
    pub title: String,
    pub subtitle: String,
    pub image_url: Option<String>,
    pub logo: Option<String>,
    pub poster: Option<String>,
    pub background: Option<String>,
    pub season_number: Option<i32>,
    pub episode_number: Option<i32>,
    pub episode_title: Option<String>,
    pub episode_thumbnail: Option<String>,
    pub pause_description: Option<String>,
    pub released: Option<String>,
    pub is_next_up: bool,
    /// The watched episode a next-up card follows.
    pub next_up_seed_season_number: Option<i32>,
    pub next_up_seed_episode_number: Option<i32>,
    pub is_release_alert: bool,
    pub is_new_season_release: bool,
    pub resume_position_ms: i64,
    pub resume_progress_fraction: Option<f32>,
    pub duration_ms: i64,
    pub progress_fraction: f32,
    pub shuffle_playback: bool,
    pub is_watched: bool,
    pub is_premiere: bool,
}

fn non_blank(value: &Option<String>) -> Option<String> {
    value.as_ref().filter(|text| !text.trim().is_empty()).cloned()
}

/// `localizedSeasonEpisodeCode` in English.
fn season_episode_code(season: Option<i32>, episode: Option<i32>) -> Option<String> {
    match (season, episode) {
        (Some(season), Some(episode)) => Some(format!("S{season} E{episode}")),
        (None, Some(episode)) => Some(format!("E{episode}")),
        _ => None,
    }
}

/// `buildContinueWatchingEpisodeSubtitle`: the code and the episode title, " • " apart.
pub fn episode_subtitle(season: Option<i32>, episode: Option<i32>, title: Option<&str>) -> String {
    let title = title.map(str::trim).filter(|title| !title.is_empty());
    [season_episode_code(season, episode).as_deref(), title]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" • ")
}

/// `CloudLibraryContentType`.
pub const CLOUD_LIBRARY_CONTENT_TYPE: &str = "cloud";

/// The provider posters of `CloudLibraryModels.kt:55-56`, by provider id.
const CLOUD_LIBRARY_PROVIDER_POSTERS: [(&str, &str); 2] = [
    ("torbox", "https://torbox.app/assets/logo-bb7a9579.svg"),
    ("premiumize", "https://www.premiumize.me/icon_normal.svg"),
];

/// `cloudLibraryProviderId` (`CloudLibraryModels.kt:78-83`): the provider id of a provider id or
/// a `cloud:` content id.
pub fn cloud_library_provider_id(provider_id_or_content_id: Option<&str>) -> String {
    let value = provider_id_or_content_id.unwrap_or_default().trim();
    let value = value
        .strip_prefix(&format!("{CLOUD_LIBRARY_CONTENT_TYPE}:"))
        .unwrap_or(value);
    value.split(':').next().unwrap_or_default().to_lowercase()
}

/// `cloudLibraryProviderPosterUrl` (`CloudLibraryModels.kt:66-71`): the provider poster.
pub fn cloud_library_provider_poster_url(provider_id_or_content_id: Option<&str>) -> Option<&'static str> {
    let provider = cloud_library_provider_id(provider_id_or_content_id);
    CLOUD_LIBRARY_PROVIDER_POSTERS
        .iter()
        .find(|(id, _)| *id == provider)
        .map(|(_, url)| *url)
}

impl WatchProgressEntry {
    /// `cloudLibraryPosterFallbackUrl` (`WatchProgressModels.kt:307-315`): a cloud row's provider
    /// poster, from its content id or its provider id.
    fn cloud_library_poster_fallback_url(&self) -> Option<String> {
        if !self.content_type.eq_ignore_ascii_case(CLOUD_LIBRARY_CONTENT_TYPE)
            && !self
                .parent_meta_type
                .eq_ignore_ascii_case(CLOUD_LIBRARY_CONTENT_TYPE)
        {
            return None;
        }
        cloud_library_provider_poster_url(Some(&self.parent_meta_id))
            .or_else(|| cloud_library_provider_poster_url(self.provider_addon_id.as_deref()))
            .map(str::to_owned)
    }

    /// `toContinueWatchingItem` (`WatchProgressModels.kt:265-305`): a cloud row without a poster
    /// takes its provider poster.
    pub fn to_continue_watching_item(&self) -> ContinueWatchingItem {
        let entry = self.normalized_completion();
        let poster = non_blank(&entry.poster).or_else(|| entry.cloud_library_poster_fallback_url());
        let background = non_blank(&entry.background);
        let episode_thumbnail = non_blank(&entry.episode_thumbnail);
        let explicit_fraction = entry
            .normalized_progress_percent()
            .filter(|percent| self.duration_ms <= 0 && *percent > 0.0)
            .map(|percent| (percent / 100.0).clamp(0.0, 1.0));
        ContinueWatchingItem {
            parent_meta_id: entry.parent_meta_id.clone(),
            parent_meta_type: entry.parent_meta_type.clone(),
            video_id: entry.video_id.clone(),
            title: entry.title.clone(),
            subtitle: episode_subtitle(
                entry.season_number,
                entry.episode_number,
                entry.episode_title.as_deref(),
            ),
            image_url: episode_thumbnail
                .clone()
                .or_else(|| background.clone())
                .or_else(|| poster.clone()),
            logo: non_blank(&entry.logo),
            poster,
            background,
            season_number: entry.season_number,
            episode_number: entry.episode_number,
            episode_title: non_blank(&entry.episode_title),
            episode_thumbnail,
            pause_description: non_blank(&entry.pause_description),
            released: None,
            is_next_up: false,
            next_up_seed_season_number: None,
            next_up_seed_episode_number: None,
            is_release_alert: false,
            is_new_season_release: false,
            resume_position_ms: if explicit_fraction.is_some() {
                0
            } else {
                entry.last_position_ms
            },
            resume_progress_fraction: explicit_fraction,
            duration_ms: entry.duration_ms,
            progress_fraction: entry.progress_fraction(),
            shuffle_playback: false,
            is_watched: false,
            is_premiere: false,
        }
    }

    /// `toUpNextContinueWatchingItem`: an upcoming episode card built from this entry's metadata.
    pub fn to_up_next_continue_watching_item(
        &self,
        next_episode: &nuvio_core::meta::MetaVideo,
    ) -> ContinueWatchingItem {
        let poster = non_blank(&self.poster);
        let background = non_blank(&self.background);
        let current_thumbnail = non_blank(&self.episode_thumbnail);
        let next_thumbnail = non_blank(&next_episode.thumbnail);
        let video_id = if next_episode.id.trim().is_empty() {
            crate::progress::build_playback_video_id(
                &self.parent_meta_id,
                next_episode.season,
                next_episode.episode,
                None,
            )
        } else {
            next_episode.id.clone()
        };
        let mut item = ContinueWatchingItem {
            parent_meta_id: self.parent_meta_id.clone(),
            parent_meta_type: self.parent_meta_type.clone(),
            video_id,
            title: self.title.clone(),
            subtitle: episode_subtitle(
                next_episode.season,
                next_episode.episode,
                Some(&next_episode.title),
            ),
            image_url: next_thumbnail
                .clone()
                .or(current_thumbnail)
                .or_else(|| background.clone())
                .or_else(|| poster.clone()),
            logo: non_blank(&self.logo),
            poster,
            background,
            season_number: next_episode.season,
            episode_number: next_episode.episode,
            episode_title: non_blank(&Some(next_episode.title.clone())),
            episode_thumbnail: next_thumbnail,
            pause_description: non_blank(&next_episode.overview),
            released: non_blank(&next_episode.released),
            is_next_up: true,
            next_up_seed_season_number: self.season_number,
            next_up_seed_episode_number: self.episode_number,
            is_release_alert: false,
            is_new_season_release: false,
            resume_position_ms: 0,
            resume_progress_fraction: None,
            duration_ms: 0,
            progress_fraction: 0.0,
            shuffle_playback: false,
            is_watched: false,
            is_premiere: false,
        };
        if let Some(seed) = crate::next_up::Seed::from_entry(self) {
            seed.update_alert(&mut item, nuvio_core::release_date::now_epoch_ms());
        }
        item
    }

    /// `needsRemoteMetadataEnrichment`.
    pub fn needs_remote_metadata_enrichment(&self) -> bool {
        self.title.trim().is_empty()
            || self.title.to_lowercase() == self.parent_meta_id.to_lowercase()
            || non_blank(&self.poster).is_none()
            || non_blank(&self.background).is_none()
    }

    /// `metadataKey`: the title id and type metadata is fetched for.
    pub fn metadata_key(&self) -> (String, String) {
        let kind = if self.parent_meta_type.trim().is_empty() {
            self.content_type.clone()
        } else {
            self.parent_meta_type.clone()
        };
        (self.parent_meta_id.clone(), kind)
    }
}

/// `shouldDisplayInContinueWatching` for a progress item.
fn should_display(item: &ContinueWatchingItem) -> bool {
    item.is_next_up || item.progress_fraction < 0.995
}

pub fn merge_home_items(
    entries: &[WatchProgressEntry],
    next_up: &[(i64, ContinueWatchingItem)],
) -> Vec<ContinueWatchingItem> {
    merge_home_items_with_cache(entries, &HashMap::new(), next_up)
}

/// `buildHomeContinueWatchingItems`: the visible progress rows (each completed from the cached
/// in-progress card with the same progress key, `preserveFallbackPlaybackIdentity`) and the
/// next-up cards, newest first (progress first on a tie), one per title.
pub fn merge_home_items_with_cache(
    entries: &[WatchProgressEntry],
    cached_in_progress: &HashMap<String, ContinueWatchingItem>,
    next_up: &[(i64, ContinueWatchingItem)],
) -> Vec<ContinueWatchingItem> {
    let mut visible: Vec<_> = continue_watching_entries(entries, HOME_MAX_RECENT_PROGRESS_ITEMS)
        .into_iter()
        .map(|entry| {
            let fallback = cached_in_progress.get(&entry.resolved_progress_key());
            let item = entry
                .to_continue_watching_item()
                .with_fallback_metadata(fallback, true);
            (entry.last_updated_epoch_ms, item)
        })
        .chain(next_up.iter().cloned())
        .collect();
    visible.sort_by_key(|(timestamp, _)| std::cmp::Reverse(*timestamp));
    let mut seen = HashSet::new();
    visible
        .into_iter()
        .map(|(_, item)| item)
        .filter(should_display)
        .filter(|item| {
            let key = if item.parent_meta_id.trim().is_empty() {
                item.video_id.clone()
            } else {
                item.parent_meta_id.clone()
            };
            seen.insert(key)
        })
        .collect()
}

impl ContinueWatchingItem {
    /// `hasPlaceholderHomeTitle`.
    fn has_placeholder_title(&self) -> bool {
        let normalized = self.title.trim().to_lowercase();
        normalized == self.parent_meta_id.trim().to_lowercase()
            || (self.parent_meta_type.eq_ignore_ascii_case("cloud")
                && normalized == self.video_id.trim().to_lowercase())
    }

    /// `withFallbackMetadata`: blank (or placeholder) fields take the fallback's; with
    /// `preserve_playback_identity` the fallback's subtitle and video id win when present.
    pub fn with_fallback_metadata(
        &self,
        fallback: Option<&ContinueWatchingItem>,
        preserve_playback_identity: bool,
    ) -> Self {
        let fallback_title = fallback
            .map(|item| item.title.clone())
            .filter(|title| !title.trim().is_empty());
        let fallback_is_placeholder = fallback.is_some_and(ContinueWatchingItem::has_placeholder_title);
        let fallback_subtitle = fallback
            .map(|item| item.subtitle.clone())
            .filter(|subtitle| !subtitle.trim().is_empty());
        let or = |own: &Option<String>, other: Option<&Option<String>>| {
            non_blank(own).or_else(|| other.and_then(non_blank))
        };
        let mut item = self.clone();
        let blank = self.title.trim().is_empty();
        let replaces_placeholder = self.has_placeholder_title() && !fallback_is_placeholder;
        item.title = match fallback_title {
            Some(title) if blank || replaces_placeholder => title,
            _ => self.title.clone(),
        };
        item.subtitle = if self.subtitle.trim().is_empty() {
            fallback_subtitle.unwrap_or_default()
        } else if preserve_playback_identity && let Some(subtitle) = fallback_subtitle {
            subtitle
        } else {
            self.subtitle.clone()
        };
        item.image_url = or(&self.image_url, fallback.map(|item| &item.image_url));
        item.logo = or(&self.logo, fallback.map(|item| &item.logo));
        item.poster = or(&self.poster, fallback.map(|item| &item.poster));
        item.background = or(&self.background, fallback.map(|item| &item.background));
        if preserve_playback_identity
            && let Some(video_id) = fallback
                .map(|item| item.video_id.clone())
                .filter(|id| !id.trim().is_empty())
        {
            item.video_id = video_id;
        }
        item.episode_title = or(&self.episode_title, fallback.map(|item| &item.episode_title));
        item.episode_thumbnail = or(
            &self.episode_thumbnail,
            fallback.map(|item| &item.episode_thumbnail),
        );
        item.pause_description = or(
            &self.pause_description,
            fallback.map(|item| &item.pause_description),
        );
        item.released = or(&self.released, fallback.map(|item| &item.released));
        item
    }
}

/// `CachedInProgressItem`: one in-progress card of the `cw_enrichment_cache` payload, kept so a
/// row whose own metadata is sparse (a fresh sync) still shows its last title and artwork.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CachedInProgressItem {
    pub content_id: String,
    pub content_type: String,
    pub name: String,
    #[serde(default)]
    pub poster: Option<String>,
    #[serde(default)]
    pub backdrop: Option<String>,
    #[serde(default)]
    pub logo: Option<String>,
    pub video_id: String,
    #[serde(default)]
    pub season: Option<i32>,
    #[serde(default)]
    pub episode: Option<i32>,
    #[serde(default)]
    pub episode_title: Option<String>,
    #[serde(default)]
    pub episode_thumbnail: Option<String>,
    #[serde(default)]
    pub pause_description: Option<String>,
    pub position: i64,
    pub duration: i64,
    pub last_watched: i64,
    #[serde(default)]
    pub progress_percent: Option<f32>,
    #[serde(default)]
    pub progress_key: Option<String>,
}

impl CachedInProgressItem {
    /// `resolvedProgressKey`.
    pub fn resolved_progress_key(&self) -> String {
        match self.progress_key.as_deref() {
            Some(key) if !key.trim().is_empty() => key.to_owned(),
            _ => build_watch_progress_key(&self.content_id, self.season, self.episode),
        }
    }

    /// `CachedInProgressItem.toContinueWatchingItem`.
    pub fn to_continue_watching_item(&self) -> ContinueWatchingItem {
        let explicit_fraction = self
            .progress_percent
            .filter(|percent| self.duration <= 0 && *percent > 0.0)
            .map(|percent| (percent / 100.0).clamp(0.0, 1.0));
        let progress_fraction = match self.progress_percent {
            Some(percent) => (percent / 100.0).clamp(0.0, 1.0),
            None if self.duration > 0 => (self.position as f32 / self.duration as f32).clamp(0.0, 1.0),
            None => 0.0,
        };
        let poster = non_blank(&self.poster);
        let background = non_blank(&self.backdrop);
        let episode_thumbnail = non_blank(&self.episode_thumbnail);
        ContinueWatchingItem {
            parent_meta_id: self.content_id.clone(),
            parent_meta_type: self.content_type.clone(),
            video_id: self.video_id.clone(),
            title: self.name.clone(),
            subtitle: episode_subtitle(self.season, self.episode, self.episode_title.as_deref()),
            image_url: episode_thumbnail
                .clone()
                .or_else(|| background.clone())
                .or_else(|| poster.clone()),
            logo: non_blank(&self.logo),
            poster,
            background,
            season_number: self.season,
            episode_number: self.episode,
            episode_title: non_blank(&self.episode_title),
            episode_thumbnail,
            pause_description: non_blank(&self.pause_description),
            released: None,
            is_next_up: false,
            next_up_seed_season_number: None,
            next_up_seed_episode_number: None,
            is_release_alert: false,
            is_new_season_release: false,
            resume_position_ms: if explicit_fraction.is_some() {
                0
            } else {
                self.position
            },
            resume_progress_fraction: explicit_fraction,
            duration_ms: self.duration,
            progress_fraction,
            shuffle_playback: false,
            is_watched: false,
            is_premiere: false,
        }
    }
}

/// The cached in-progress cards by progress key (`cachedInProgressItems`; the provider's
/// hidden and dropped titles do not exist for the Nuvio source).
pub fn cached_in_progress_by_key(cached: &[CachedInProgressItem]) -> HashMap<String, ContinueWatchingItem> {
    cached
        .iter()
        .map(|item| (item.resolved_progress_key(), item.to_continue_watching_item()))
        .collect()
}

/// `buildHomeInProgressCacheSnapshot`: the visible progress rows as cached cards, each completed
/// from its previous cached card.
pub fn build_in_progress_snapshot(
    entries: &[WatchProgressEntry],
    cached: &[CachedInProgressItem],
) -> Vec<CachedInProgressItem> {
    let cached_by_key = cached_in_progress_by_key(cached);
    continue_watching_entries(entries, HOME_MAX_RECENT_PROGRESS_ITEMS)
        .into_iter()
        .map(|entry| {
            let key = entry.resolved_progress_key();
            let item = entry
                .to_continue_watching_item()
                .with_fallback_metadata(cached_by_key.get(&key), true);
            CachedInProgressItem {
                content_id: entry.parent_meta_id.clone(),
                content_type: entry.content_type.clone(),
                name: item.title,
                poster: item.poster,
                backdrop: item.background,
                logo: item.logo,
                video_id: entry.video_id.clone(),
                season: entry.season_number,
                episode: entry.episode_number,
                episode_title: item.episode_title,
                episode_thumbnail: item.episode_thumbnail,
                pause_description: item.pause_description,
                position: entry.last_position_ms,
                duration: entry.duration_ms,
                last_watched: entry.last_updated_epoch_ms,
                progress_percent: entry.progress_percent,
                progress_key: Some(key),
            }
        })
        .collect()
}

/// The fields of a title's metadata the enrichment reads (`MetaDetails`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MetadataEnrichment {
    pub name: String,
    pub poster: Option<String>,
    pub background: Option<String>,
    pub logo: Option<String>,
    pub description: Option<String>,
    pub videos: Vec<EnrichmentVideo>,
}

/// One `MetaVideo` of [`MetadataEnrichment`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EnrichmentVideo {
    pub id: String,
    pub title: String,
    pub season: Option<i32>,
    pub episode: Option<i32>,
    pub thumbnail: Option<String>,
    pub overview: Option<String>,
}

impl From<&nuvio_core::meta::MetaDetails> for MetadataEnrichment {
    fn from(meta: &nuvio_core::meta::MetaDetails) -> Self {
        Self {
            name: meta.name.clone(),
            poster: meta.poster.clone(),
            background: meta.background.clone(),
            logo: meta.logo.clone(),
            description: meta.description.clone(),
            videos: meta
                .videos
                .iter()
                .map(|video| EnrichmentVideo {
                    id: video.id.clone(),
                    title: video.title.clone(),
                    season: video.season,
                    episode: video.episode,
                    thumbnail: video.thumbnail.clone(),
                    overview: video.overview.clone(),
                })
                .collect(),
        }
    }
}

/// `enrichWatchProgressEntry`: fills title, artwork and episode fields from the metadata.
pub fn enrich_entry(current: &WatchProgressEntry, meta: &MetadataEnrichment) -> WatchProgressEntry {
    let episode_video = match (current.season_number, current.episode_number) {
        (Some(season), Some(episode)) => meta
            .videos
            .iter()
            .find(|video| video.season == Some(season) && video.episode == Some(episode)),
        _ => None,
    };
    let mut enriched = current.clone();
    if current.source != SOURCE_LOCAL
        && let Some(video) = episode_video
        && !video.id.trim().is_empty()
    {
        enriched.video_id = video.id.clone();
    }
    if !meta.name.trim().is_empty() {
        enriched.title = meta.name.clone();
    }
    enriched.poster = non_blank(&meta.poster).or_else(|| current.poster.clone());
    enriched.background = non_blank(&meta.background).or_else(|| current.background.clone());
    enriched.logo = non_blank(&meta.logo).or_else(|| current.logo.clone());
    if let Some(video) = episode_video {
        if !video.title.trim().is_empty() {
            enriched.episode_title = Some(video.title.clone());
        }
        if let Some(thumbnail) = non_blank(&video.thumbnail) {
            enriched.episode_thumbnail = Some(thumbnail);
        }
    }
    enriched.pause_description = episode_video
        .and_then(|video| non_blank(&video.overview))
        .or_else(|| non_blank(&meta.description))
        .or_else(|| current.pause_description.clone());
    enriched
}

/// The rows `resolveRemoteMetadata` fetches, grouped by [`WatchProgressEntry::metadata_key`]
/// in first-seen order: the sparse rows among the newest in-progress ones.
pub fn metadata_resolution_groups(
    entries: &[WatchProgressEntry],
    backed_off: impl Fn(&WatchProgressEntry) -> bool,
) -> Vec<((String, String), Vec<WatchProgressEntry>)> {
    let missing: Vec<WatchProgressEntry> = entries
        .iter()
        .filter(|entry| entry.needs_remote_metadata_enrichment() && !backed_off(entry))
        .cloned()
        .collect();
    let mut groups: Vec<((String, String), Vec<WatchProgressEntry>)> = Vec::new();
    for entry in continue_watching_entries(&missing, METADATA_RESOLUTION_LIMIT) {
        let key = entry.metadata_key();
        match groups.iter_mut().find(|(existing, _)| *existing == key) {
            Some((_, group)) => group.push(entry),
            None => groups.push((key, vec![entry])),
        }
    }
    groups
}

/// `ProviderProgressMetadataOverlay` (`WatchProgressMetadataProjection.kt:53-91`): the metadata
/// resolved for the sparse rows of a progress provider that does not provide complete metadata.
/// The provider's rows stay as they are; the metadata is laid over them while the same source is
/// active.
#[derive(Debug, Default)]
pub struct ProviderMetadataOverlay {
    source: Option<WatchProgressSource>,
    metadata_by_key: HashMap<(String, String), MetadataEnrichment>,
}

impl ProviderMetadataOverlay {
    pub fn clear(&mut self) {
        self.source = None;
        self.metadata_by_key.clear();
    }

    /// `put`: stores a title's metadata for `source` (another source's metadata goes first);
    /// whether it changed.
    pub fn put(
        &mut self,
        source: WatchProgressSource,
        key: (String, String),
        metadata: MetadataEnrichment,
    ) -> bool {
        if self.source != Some(source) {
            self.source = Some(source);
            self.metadata_by_key.clear();
        }
        let changed = self.metadata_by_key.get(&key) != Some(&metadata);
        self.metadata_by_key.insert(key, metadata);
        changed
    }

    /// `project`: the rows enriched with the stored metadata when it belongs to `source`.
    pub fn project(
        &self,
        source: WatchProgressSource,
        entries: Vec<WatchProgressEntry>,
    ) -> Vec<WatchProgressEntry> {
        if self.source != Some(source) || self.metadata_by_key.is_empty() {
            return entries;
        }
        entries
            .into_iter()
            .map(|entry| match self.metadata_by_key.get(&entry.metadata_key()) {
                Some(meta) => enrich_entry(&entry, meta),
                None => entry,
            })
            .collect()
    }
}

/// `AddonsUiState.metadataProviderReadiness().fingerprint` (`WatchProgressRepository.kt:81-89,
/// 1829-1841`): the transport URLs of the enabled add-ons whose manifest has a `meta` resource,
/// sorted and joined by `|`; `None` while there is none (`isReady` false).
pub fn metadata_provider_fingerprint(addons: &[nuvio_core::addons::ManagedAddon]) -> Option<String> {
    let mut urls: Vec<&str> = addons
        .iter()
        .filter(|addon| addon.enabled)
        .filter_map(|addon| addon.manifest.as_ref())
        .filter(|manifest| manifest.resources.iter().any(|resource| resource.name == "meta"))
        .map(|manifest| manifest.transport_url.as_str())
        .collect();
    if urls.is_empty() {
        return None;
    }
    urls.sort_unstable();
    Some(urls.join("|"))
}

/// `MetadataResolutionRetryCoordinator` (`WatchProgressRepository.kt:91-170`): which metadata
/// resolution is the running one (a new one replaces it, `metadataResolutionJob?.cancel()`), and
/// whether add-on metadata providers that became ready since a resolution started call for another
/// one (`retryMetadataResolutionWhenAddonMetaProvidersReady`).
#[derive(Debug, Default)]
pub struct MetadataResolutionRetryCoordinator {
    generation: u64,
    active_generation: Option<u64>,
    active_provider_fingerprint: Option<String>,
    last_requested_provider_fingerprint: Option<String>,
    pending_provider_fingerprint: Option<String>,
}

impl MetadataResolutionRetryCoordinator {
    /// `reset`: a new profile or account (`cancelMetadataResolution(resetProviderHistory = true)`).
    pub fn reset(&mut self) {
        self.generation += 1;
        self.active_generation = None;
        self.active_provider_fingerprint = None;
        self.last_requested_provider_fingerprint = None;
        self.pending_provider_fingerprint = None;
    }

    /// `invalidateActiveResolution`: another progress source (`activateSource`).
    pub fn invalidate_active_resolution(&mut self) {
        self.generation += 1;
        self.active_generation = None;
        self.active_provider_fingerprint = None;
        self.pending_provider_fingerprint = None;
    }

    /// `requestForProviders`: whether ready providers with this fingerprint call for a resolution
    /// now; while one runs, a new fingerprint is kept for its end.
    pub fn request_for_providers(&mut self, provider_fingerprint: &str) -> bool {
        if self.active_generation.is_some() {
            if self.active_provider_fingerprint.as_deref() != Some(provider_fingerprint) {
                self.pending_provider_fingerprint = Some(provider_fingerprint.to_owned());
            }
            return false;
        }
        if self.last_requested_provider_fingerprint.as_deref() == Some(provider_fingerprint) {
            return false;
        }
        self.last_requested_provider_fingerprint = Some(provider_fingerprint.to_owned());
        true
    }

    /// `beginResolution`: the new resolution's generation; the previous one is no longer active.
    pub fn begin_resolution(&mut self, provider_fingerprint: Option<&str>) -> u64 {
        self.generation += 1;
        self.active_generation = Some(self.generation);
        self.active_provider_fingerprint = provider_fingerprint.map(str::to_owned);
        self.pending_provider_fingerprint = None;
        if let Some(fingerprint) = provider_fingerprint {
            self.last_requested_provider_fingerprint = Some(fingerprint.to_owned());
        }
        self.generation
    }

    /// Whether this resolution is still the running one (a newer one or a reset replaced it
    /// otherwise: the job was cancelled).
    pub fn is_active(&self, resolution_generation: u64) -> bool {
        self.active_generation == Some(resolution_generation)
    }

    /// `providersObservedBeforeFetch`.
    pub fn providers_observed_before_fetch(
        &mut self,
        resolution_generation: u64,
        provider_fingerprint: &str,
    ) {
        if self.active_generation != Some(resolution_generation) {
            return;
        }
        self.active_provider_fingerprint = Some(provider_fingerprint.to_owned());
        self.last_requested_provider_fingerprint = Some(provider_fingerprint.to_owned());
        if self.pending_provider_fingerprint.as_deref() == Some(provider_fingerprint) {
            self.pending_provider_fingerprint = None;
        }
    }

    /// `finishResolution`: whether the providers changed during the resolution and call for
    /// another one.
    pub fn finish_resolution(
        &mut self,
        resolution_generation: u64,
        current_provider_fingerprint: Option<&str>,
    ) -> bool {
        if self.active_generation != Some(resolution_generation) {
            return false;
        }
        self.active_generation = None;
        let should_retry = current_provider_fingerprint.is_some_and(|current| {
            Some(current) != self.active_provider_fingerprint.as_deref()
                && (self.pending_provider_fingerprint.is_some()
                    || Some(current) != self.last_requested_provider_fingerprint.as_deref())
        });
        self.active_provider_fingerprint = None;
        self.pending_provider_fingerprint = None;
        if should_retry {
            self.last_requested_provider_fingerprint = current_provider_fingerprint.map(str::to_owned);
        }
        should_retry
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str, kind: &str, position: i64, updated: i64) -> WatchProgressEntry {
        let mut entry = WatchProgressEntry::new(kind, id, kind, id, &format!("Title {id}"));
        entry.last_position_ms = position;
        entry.duration_ms = 7_200_000;
        entry.last_updated_epoch_ms = updated;
        entry
    }

    #[test]
    fn items_keep_the_newest_row_per_title_and_skip_completed_rows() {
        let mut first = entry("tt1", "series", 600_000, 10);
        first.season_number = Some(1);
        first.episode_number = Some(1);
        first.video_id = "tt1:1:1".into();
        let mut second = first.clone();
        second.episode_number = Some(2);
        second.video_id = "tt1:1:2".into();
        second.last_updated_epoch_ms = 20;
        let done = entry("tt2", "movie", 7_200_000, 30);
        let movie = entry("tt3", "movie", 300_000, 5);
        let items = merge_home_items(&[first, second, done, movie], &[]);
        let ids: Vec<_> = items.iter().map(|item| item.video_id.as_str()).collect();
        assert_eq!(ids, ["tt1:1:2", "tt3"]);
        assert_eq!(items[0].subtitle, "S1 E2");
        assert_eq!(items[0].resume_position_ms, 600_000);
    }

    #[test]
    fn items_prefer_the_episode_thumbnail_as_image() {
        let mut row = entry("tt1", "series", 600_000, 10);
        row.poster = Some("p".into());
        row.background = Some(" ".into());
        row.episode_thumbnail = Some("t".into());
        row.episode_title = Some("Pilot".into());
        row.season_number = Some(2);
        row.episode_number = Some(3);
        let item = row.to_continue_watching_item();
        assert_eq!(item.image_url.as_deref(), Some("t"));
        assert_eq!(item.background, None);
        assert_eq!(item.subtitle, "S2 E3 • Pilot");
    }

    #[test]
    fn sparse_rows_need_enrichment() {
        let mut row = entry("tt1", "movie", 600_000, 10);
        row.title = "TT1".into();
        row.poster = Some("p".into());
        row.background = Some("b".into());
        assert!(row.needs_remote_metadata_enrichment());
        row.title = "Film".into();
        assert!(!row.needs_remote_metadata_enrichment());
        row.background = None;
        assert!(row.needs_remote_metadata_enrichment());
    }

    #[test]
    fn enrichment_fills_artwork_and_the_episode() {
        let mut row = entry("tt1", "series", 600_000, 10);
        row.title = "tt1".into();
        row.season_number = Some(1);
        row.episode_number = Some(2);
        row.source = "nuvio_sync".into();
        row.logo = Some("old-logo".into());
        let meta = MetadataEnrichment {
            name: "Show".into(),
            poster: Some("poster".into()),
            background: Some("".into()),
            logo: None,
            description: Some("Show overview".into()),
            videos: vec![EnrichmentVideo {
                id: "tt1:1:2".into(),
                title: "Second".into(),
                season: Some(1),
                episode: Some(2),
                thumbnail: Some("thumb".into()),
                overview: None,
            }],
        };
        let enriched = enrich_entry(&row, &meta);
        assert_eq!(enriched.title, "Show");
        assert_eq!(enriched.video_id, "tt1:1:2");
        assert_eq!(enriched.poster.as_deref(), Some("poster"));
        assert_eq!(enriched.background, None);
        assert_eq!(enriched.logo.as_deref(), Some("old-logo"));
        assert_eq!(enriched.episode_title.as_deref(), Some("Second"));
        assert_eq!(enriched.episode_thumbnail.as_deref(), Some("thumb"));
        assert_eq!(enriched.pause_description.as_deref(), Some("Show overview"));
        // Local rows keep their playback id.
        row.source = SOURCE_LOCAL.into();
        assert_eq!(enrich_entry(&row, &meta).video_id, row.video_id);
    }

    /// `toContinueWatchingItem` + `cloudLibraryPosterFallbackUrl` (`WatchProgressModels.kt:265-315`):
    /// a cloud row without stored artwork takes the provider poster (audit CW-10).
    #[test]
    fn cloud_row_without_poster_uses_provider_poster() {
        let mut entry = WatchProgressEntry::new(
            "cloud",
            "cloud:torbox:item-1",
            "cloud",
            "cloud:torbox:item-1:file-1",
            "file.mkv",
        );
        entry.last_position_ms = 60_000;
        entry.duration_ms = 3_600_000;
        entry.last_updated_epoch_ms = 1;
        let item = entry.to_continue_watching_item();
        let poster = cloud_library_provider_poster_url(Some("torbox"));
        assert!(poster.is_some());
        assert_eq!(item.poster.as_deref(), poster);
        assert_eq!(item.image_url.as_deref(), poster);
        // The provider id is the fallback when the content id names no provider.
        entry.parent_meta_id = "cloud:item-1".into();
        entry.provider_addon_id = Some("Premiumize".into());
        assert_eq!(
            entry.to_continue_watching_item().poster.as_deref(),
            cloud_library_provider_poster_url(Some("premiumize"))
        );
        // A stored poster wins, and other rows get no provider poster.
        entry.poster = Some("stored".into());
        assert_eq!(
            entry.to_continue_watching_item().poster.as_deref(),
            Some("stored")
        );
        let movie = WatchProgressEntry::new("movie", "cloud:torbox:x", "movie", "tt1", "Film");
        assert_eq!(movie.to_continue_watching_item().poster, None);
    }

    #[test]
    fn provider_overlay_enriches_only_the_source_it_was_filled_for() {
        let mut sparse = entry("tt1", "movie", 600_000, 10);
        sparse.title = "tt1".into();
        sparse.source = "simkl".into();
        let other = entry("tt2", "movie", 600_000, 20);
        let meta = MetadataEnrichment {
            name: "Film".into(),
            poster: Some("poster".into()),
            background: Some("backdrop".into()),
            ..MetadataEnrichment::default()
        };
        let mut overlay = ProviderMetadataOverlay::default();
        let rows = vec![sparse.clone(), other.clone()];
        assert_eq!(overlay.project(WatchProgressSource::Simkl, rows.clone()), rows);

        assert!(overlay.put(WatchProgressSource::Simkl, sparse.metadata_key(), meta.clone()));
        // The same metadata again changes nothing (no publish).
        assert!(!overlay.put(WatchProgressSource::Simkl, sparse.metadata_key(), meta.clone()));
        let projected = overlay.project(WatchProgressSource::Simkl, rows.clone());
        assert_eq!(projected[0].title, "Film");
        assert_eq!(projected[0].poster.as_deref(), Some("poster"));
        assert!(!projected[0].needs_remote_metadata_enrichment());
        assert_eq!(projected[1], other);
        // Another source never sees it, and filling another source drops it.
        assert_eq!(overlay.project(WatchProgressSource::MdbList, rows.clone()), rows);
        assert!(overlay.put(WatchProgressSource::MdbList, other.metadata_key(), meta.clone()));
        assert_eq!(overlay.project(WatchProgressSource::Simkl, rows.clone()), rows);
        overlay.clear();
        assert_eq!(overlay.project(WatchProgressSource::MdbList, rows.clone()), rows);
    }

    #[test]
    fn resolution_groups_share_a_title_and_skip_backed_off_rows() {
        let mut a = entry("tt1", "series", 600_000, 10);
        a.season_number = Some(1);
        a.episode_number = Some(1);
        a.video_id = "tt1:1:1".into();
        let mut b = a.clone();
        b.episode_number = Some(2);
        b.video_id = "tt1:1:2".into();
        let c = entry("tt2", "movie", 600_000, 30);
        let groups = metadata_resolution_groups(&[a, b, c], |row| row.parent_meta_id == "tt2");
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].0, ("tt1".to_owned(), "series".to_owned()));
    }

    #[test]
    fn in_progress_snapshot_keeps_the_last_metadata_of_sparse_rows() {
        let mut row = entry("tt1", "series", 600_000, 10);
        row.season_number = Some(1);
        row.episode_number = Some(2);
        row.video_id = "tt1:1:2".into();
        row.title = "Show".into();
        row.poster = Some("poster".into());
        row.background = Some("backdrop".into());
        row.episode_title = Some("Second".into());
        let snapshot = build_in_progress_snapshot(std::slice::from_ref(&row), &[]);
        assert_eq!(snapshot.len(), 1);
        assert_eq!(snapshot[0].progress_key.as_deref(), Some("tt1_s1e2"));
        assert_eq!(snapshot[0].backdrop.as_deref(), Some("backdrop"));
        let raw = serde_json::to_value(&snapshot[0]).unwrap();
        for key in [
            "contentId",
            "contentType",
            "videoId",
            "lastWatched",
            "progressPercent",
            "episodeThumbnail",
        ] {
            assert!(raw.get(key).is_some(), "{key}");
        }

        // A fresh sync replaces the row with a placeholder title and no artwork.
        let mut sparse = row.clone();
        sparse.title = "TT1".into();
        sparse.poster = None;
        sparse.background = None;
        sparse.episode_title = None;
        sparse.last_position_ms = 900_000;
        sparse.last_updated_epoch_ms = 20;
        let cached = cached_in_progress_by_key(&snapshot);
        let items = merge_home_items_with_cache(std::slice::from_ref(&sparse), &cached, &[]);
        assert_eq!(items[0].title, "Show");
        assert_eq!(items[0].image_url.as_deref(), Some("backdrop"));
        assert_eq!(items[0].subtitle, "S1 E2 • Second");
        assert_eq!(items[0].resume_position_ms, 900_000);

        // The new snapshot keeps the fallback metadata with the new position.
        let next = build_in_progress_snapshot(std::slice::from_ref(&sparse), &snapshot);
        assert_eq!(next[0].name, "Show");
        assert_eq!(next[0].poster.as_deref(), Some("poster"));
        assert_eq!(next[0].position, 900_000);
        assert_eq!(next[0].last_watched, 20);
    }

    #[test]
    fn fallback_fills_blank_fields_and_keeps_real_titles() {
        let mut live = entry("tt1", "movie", 600_000, 10).to_continue_watching_item();
        live.title = "Real".into();
        live.logo = None;
        let mut fallback = live.clone();
        fallback.title = "Cached".into();
        fallback.logo = Some("logo".into());
        fallback.video_id = "tt1-alias".into();
        let merged = live.with_fallback_metadata(Some(&fallback), false);
        assert_eq!(merged.title, "Real");
        assert_eq!(merged.logo.as_deref(), Some("logo"));
        assert_eq!(merged.video_id, "tt1");
        assert_eq!(
            live.with_fallback_metadata(Some(&fallback), true).video_id,
            "tt1-alias"
        );
        live.title = "tt1".into();
        let mut placeholder = fallback.clone();
        placeholder.title = "TT1".into();
        assert_eq!(
            live.with_fallback_metadata(Some(&placeholder), false).title,
            "tt1"
        );
        assert_eq!(
            live.with_fallback_metadata(Some(&fallback), false).title,
            "Cached"
        );
    }

    #[test]
    fn cached_items_rebuild_progress_from_percent_or_position() {
        let mut cached: CachedInProgressItem = serde_json::from_value(serde_json::json!({
            "contentId": "tt1", "contentType": "movie", "name": "Film", "videoId": "tt1",
            "position": 30, "duration": 0, "lastWatched": 1, "progressPercent": 40.0
        }))
        .unwrap();
        let item = cached.to_continue_watching_item();
        assert_eq!(item.resume_progress_fraction, Some(0.4));
        assert_eq!(item.resume_position_ms, 0);
        assert_eq!(cached.resolved_progress_key(), "tt1");
        cached.progress_percent = None;
        cached.duration = 120;
        let item = cached.to_continue_watching_item();
        assert_eq!(item.progress_fraction, 0.25);
        assert_eq!(item.resume_position_ms, 30);
    }

    /// `WatchProgressIdentityTest.provider change during metadata batch schedules one follow up`.
    #[test]
    fn provider_change_during_metadata_batch_schedules_one_follow_up() {
        let mut coordinator = MetadataResolutionRetryCoordinator::default();
        assert!(coordinator.request_for_providers("provider-a"));
        let first = coordinator.begin_resolution(Some("provider-a"));
        assert!(!coordinator.request_for_providers("provider-b"));
        assert!(coordinator.finish_resolution(first, Some("provider-b")));
        assert!(!coordinator.request_for_providers("provider-b"));
        let follow_up = coordinator.begin_resolution(Some("provider-b"));
        assert!(!coordinator.finish_resolution(follow_up, Some("provider-b")));
    }

    /// `WatchProgressIdentityTest.provider observed before metadata fetch does not schedule
    /// redundant follow up`.
    #[test]
    fn provider_observed_before_metadata_fetch_does_not_schedule_redundant_follow_up() {
        let mut coordinator = MetadataResolutionRetryCoordinator::default();
        let resolution = coordinator.begin_resolution(None);
        assert!(!coordinator.request_for_providers("provider-a"));
        coordinator.providers_observed_before_fetch(resolution, "provider-a");
        assert!(!coordinator.finish_resolution(resolution, Some("provider-a")));
        assert!(!coordinator.request_for_providers("provider-a"));
    }

    /// `WatchProgressIdentityTest.completion from replaced metadata batch cannot schedule retry`;
    /// a replaced or reset resolution is no longer active (`metadataResolutionJob?.cancel()`).
    #[test]
    fn completion_from_replaced_metadata_batch_cannot_schedule_retry() {
        let mut coordinator = MetadataResolutionRetryCoordinator::default();
        let replaced = coordinator.begin_resolution(Some("provider-a"));
        let active = coordinator.begin_resolution(Some("provider-b"));
        assert!(!coordinator.is_active(replaced));
        assert!(coordinator.is_active(active));
        assert!(!coordinator.finish_resolution(replaced, Some("provider-c")));
        assert!(!coordinator.finish_resolution(active, Some("provider-b")));
        let running = coordinator.begin_resolution(None);
        coordinator.invalidate_active_resolution();
        assert!(!coordinator.is_active(running));
        // After a reset the same providers call for a resolution again.
        coordinator.reset();
        assert!(coordinator.request_for_providers("provider-b"));
    }

    /// `metadataProviderReadiness`: enabled add-ons with a `meta` resource, by transport URL.
    #[test]
    fn metadata_provider_fingerprint_lists_enabled_meta_addons() {
        use nuvio_core::addons::{AddonManifest, AddonResource, ManagedAddon};
        let addon = |url: &str, resource: &str, enabled: bool| {
            let mut managed = ManagedAddon::pending(url, enabled);
            managed.manifest = Some(AddonManifest {
                id: url.into(),
                name: url.into(),
                description: String::new(),
                version: "1.0.0".into(),
                logo_url: None,
                resources: vec![AddonResource {
                    name: resource.into(),
                    types: Vec::new(),
                    id_prefixes: Vec::new(),
                }],
                types: Vec::new(),
                id_prefixes: Vec::new(),
                catalogs: Vec::new(),
                behavior_hints: Default::default(),
                transport_url: url.into(),
            });
            managed
        };
        assert_eq!(metadata_provider_fingerprint(&[]), None);
        assert_eq!(
            metadata_provider_fingerprint(&[
                addon("https://b.invalid", "meta", true),
                addon("https://s.invalid", "stream", true)
            ]),
            Some("https://b.invalid".into())
        );
        assert_eq!(
            metadata_provider_fingerprint(&[
                addon("https://b.invalid", "meta", true),
                addon("https://a.invalid", "meta", true),
                addon("https://c.invalid", "meta", false),
                ManagedAddon::pending("https://d.invalid", true),
            ]),
            Some("https://a.invalid|https://b.invalid".into())
        );
    }
}
