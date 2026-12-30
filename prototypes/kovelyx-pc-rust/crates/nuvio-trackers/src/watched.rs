//! Watched history (`features/watched`): the model and keys (`WatchedModels`), one profile's
//! stored payload (`StoredWatchedPayload`) and the local half of `WatchedRepository` for the
//! Nuvio source: marks, unmarks, snapshot merges, delta events and push acknowledgements.

use crate::continue_watching::ContinueWatchingItem;
use crate::progress::{WatchProgressEntry, is_series_like};
use indexmap::IndexMap;
use nuvio_core::watched::{WatchedDeleteKey, WatchedDeltaEvent, WatchedSyncRecord};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// `watchedItemsPageSize`.
pub const WATCHED_PAGE_SIZE: usize = 900;
/// `watchedItemsDeltaPageSize`.
pub const WATCHED_DELTA_PAGE_SIZE: usize = 900;
/// `maxRestorableWatchedPayloadChars`: larger payloads are dropped rather than parsed.
const MAX_RESTORABLE_PAYLOAD_CHARS: usize = 4 * 1024 * 1024;
const OPERATION_UPSERT: &str = "upsert";
const OPERATION_DELETE: &str = "delete";
/// `CloudLibraryContentType`: cloud files have no catalog entry to track.
const CLOUD_LIBRARY_CONTENT_TYPE: &str = "cloud";
const COMPACT_TIMESTAMP_MIN: i64 = 19_000_101_000_000;
const COMPACT_TIMESTAMP_MAX: i64 = 29_991_231_235_959;

/// `WatchedItem`, serialized with the upstream field names so stored payloads match.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchedItem {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poster: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_info: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub season: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub episode: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tracking_provider_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tracking_provider_item_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tracking_source_url: Option<String>,
    pub marked_at_epoch_ms: i64,
}

impl WatchedItem {
    /// A bare item; the optional fields stay empty.
    pub fn new(id: &str, kind: &str, name: &str, season: Option<i32>, episode: Option<i32>) -> Self {
        Self {
            id: id.to_owned(),
            kind: kind.to_owned(),
            name: name.to_owned(),
            poster: None,
            release_info: None,
            season,
            episode,
            video_id: None,
            tracking_provider_id: None,
            tracking_provider_item_id: None,
            tracking_source_url: None,
            marked_at_epoch_ms: 0,
        }
    }

    /// `isEpisode`.
    pub fn is_episode(&self) -> bool {
        self.season.is_some() && self.episode.is_some()
    }

    pub fn key(&self) -> String {
        watched_item_key(&self.kind, &self.id, self.season, self.episode)
    }

    /// `normalizedMarkedAt`.
    pub fn normalized_marked_at(&self) -> Self {
        let normalized = normalize_watched_marked_at_epoch_ms(self.marked_at_epoch_ms);
        Self {
            marked_at_epoch_ms: normalized,
            ..self.clone()
        }
    }

    /// The row `SupabaseWatchedSyncAdapter.push` sends.
    pub fn to_sync_record(&self) -> WatchedSyncRecord {
        WatchedSyncRecord {
            content_id: self.id.clone(),
            content_type: self.kind.clone(),
            title: self.name.clone(),
            season: self.season,
            episode: self.episode,
            watched_at: normalize_watched_marked_at_epoch_ms(self.marked_at_epoch_ms),
        }
    }

    /// The key `SupabaseWatchedSyncAdapter.delete` sends.
    pub fn to_delete_key(&self) -> WatchedDeleteKey {
        WatchedDeleteKey {
            content_id: self.id.clone(),
            season: self.season,
            episode: self.episode,
        }
    }

    /// `SupabaseWatchedSyncAdapter.pull`: a server row.
    pub fn from_sync_record(record: &WatchedSyncRecord) -> Self {
        Self {
            marked_at_epoch_ms: normalize_watched_marked_at_epoch_ms(record.watched_at),
            ..Self::new(
                &record.content_id,
                &record.content_type,
                &record.title,
                record.season,
                record.episode,
            )
        }
    }
}

/// `watchedKey`: `<type>:<id>:<season or -1>:<episode or -1>`.
pub fn watched_item_key(kind: &str, id: &str, season: Option<i32>, episode: Option<i32>) -> String {
    format!(
        "{}:{}:{}:{}",
        kind.trim(),
        id.trim(),
        season.unwrap_or(-1),
        episode.unwrap_or(-1)
    )
}

/// `watchedItemTypeAliases`.
pub fn watched_item_type_aliases(kind: &str) -> Vec<String> {
    let aliases: &[&str] = match kind.trim().to_lowercase().as_str() {
        "movie" | "film" => &["movie", "film"],
        "series" | "show" | "tv" | "tvshow" | "anime" => &["series", "show", "tv", "tvshow", "anime"],
        _ => return vec![kind.trim().to_owned()],
    };
    aliases.iter().map(|alias| (*alias).to_owned()).collect()
}

/// `watchedItemKeys`: the key under every alias of the type.
pub fn watched_item_keys(kind: &str, id: &str, season: Option<i32>, episode: Option<i32>) -> Vec<String> {
    watched_item_type_aliases(kind)
        .iter()
        .map(|alias| watched_item_key(alias, id, season, episode))
        .collect()
}

/// `normalizeWatchedMarkedAtEpochMs`: a compact `yyyyMMddHHmmss` UTC timestamp becomes epoch
/// milliseconds; any other value is kept.
pub fn normalize_watched_marked_at_epoch_ms(value: i64) -> i64 {
    if !(COMPACT_TIMESTAMP_MIN..=COMPACT_TIMESTAMP_MAX).contains(&value) {
        return value;
    }
    let raw = format!("{value:014}");
    let iso = format!(
        "{}-{}-{}T{}:{}:{}Z",
        &raw[0..4],
        &raw[4..6],
        &raw[6..8],
        &raw[8..10],
        &raw[10..12],
        &raw[12..14]
    );
    nuvio_core::release_date::parse_zoned_iso_date_time_to_epoch_ms(&iso).unwrap_or(value)
}

/// `watchedDeleteTypesCompatible`.
fn delete_types_compatible(remote: &str, local: &str) -> bool {
    remote.to_lowercase() == local.to_lowercase()
        || (is_series_like(remote, true) && is_series_like(local, true))
}

/// `WatchingActions.onProgressEntryUpdated`: the watched item a completed progress row
/// cascades to.
pub fn watched_item_from_progress(entry: &WatchProgressEntry) -> Option<WatchedItem> {
    if !entry.is_completed {
        return None;
    }
    Some(WatchedItem {
        poster: entry.poster.clone(),
        marked_at_epoch_ms: entry.last_updated_epoch_ms,
        ..WatchedItem::new(
            &entry.parent_meta_id,
            &entry.parent_meta_type,
            &entry.title,
            entry.season_number,
            entry.episode_number,
        )
    })
}

/// `ContinueWatchingItem.canMarkWatched`: not for cloud files, nor for a next-up episode that
/// has not aired (`is_released` judges its release date).
pub fn can_mark_continue_watching_watched(
    item: &ContinueWatchingItem,
    is_released: impl FnOnce(Option<&str>) -> bool,
) -> bool {
    !item
        .parent_meta_type
        .eq_ignore_ascii_case(CLOUD_LIBRARY_CONTENT_TYPE)
        && (!item.is_next_up || is_released(item.released.as_deref()))
}

/// `ContinueWatchingItem.toWatchedItem`: the same shape the details screen builds.
pub fn continue_watching_watched_item(item: &ContinueWatchingItem) -> WatchedItem {
    let name = item
        .episode_title
        .as_deref()
        .filter(|title| !title.trim().is_empty())
        .unwrap_or(&item.title);
    WatchedItem {
        poster: item
            .episode_thumbnail
            .clone()
            .or_else(|| item.background.clone())
            .or_else(|| item.poster.clone()),
        video_id: Some(item.video_id.clone()),
        ..WatchedItem::new(
            &item.parent_meta_id,
            &item.parent_meta_type,
            name,
            item.season_number,
            item.episode_number,
        )
    }
}

/// `StoredWatchedItemEntry`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct StoredItemEntry {
    #[serde(skip_serializing_if = "Option::is_none")]
    season: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    episode: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    video_id: Option<String>,
    #[serde(skip_serializing_if = "is_zero")]
    marked_at_epoch_ms: i64,
}

/// `StoredWatchedItemGroup`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct StoredItemGroup {
    id: String,
    #[serde(rename = "type")]
    kind: String,
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    poster: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    release_info: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tracking_provider_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tracking_provider_item_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tracking_source_url: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    entries: Vec<StoredItemEntry>,
}

/// `StoredWatchedAliasGroup`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct StoredAliasGroup {
    #[serde(rename = "type")]
    kind: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    ids: Vec<String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    seasons: BTreeMap<i32, Vec<i32>>,
}

/// `StoredProviderWatchedPayload`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct StoredProviderPayload {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    items: Vec<WatchedItem>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    item_groups: Vec<StoredItemGroup>,
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    fully_watched_series_keys: BTreeSet<String>,
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    extra_watched_keys: BTreeSet<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    extra_watched_key_groups: Vec<StoredAliasGroup>,
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    dirty_watched_keys: BTreeSet<String>,
}

/// `StoredWatchedPayload`.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct StoredPayload {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    items: Vec<WatchedItem>,
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    fully_watched_series_keys: BTreeSet<String>,
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    expanded_sibling_keys: BTreeSet<String>,
    #[serde(skip_serializing_if = "is_zero")]
    last_successful_push_epoch_ms: i64,
    #[serde(skip_serializing_if = "is_zero")]
    delta_cursor_event_id: i64,
    #[serde(skip_serializing_if = "is_false")]
    delta_initialized: bool,
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    dirty_watched_keys: BTreeSet<String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    provider_payloads: BTreeMap<String, StoredProviderPayload>,
}

fn is_zero(value: &i64) -> bool {
    *value == 0
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// `compactProviderWatchedItems`: items grouped by title, entries sorted.
fn compact_provider_items(items: &[WatchedItem]) -> Vec<StoredItemGroup> {
    let mut groups: Vec<StoredItemGroup> = Vec::new();
    for item in items {
        let entry = StoredItemEntry {
            season: item.season,
            episode: item.episode,
            video_id: item.video_id.clone(),
            marked_at_epoch_ms: item.marked_at_epoch_ms,
        };
        let existing = groups.iter_mut().find(|group| {
            group.id == item.id
                && group.kind == item.kind
                && group.name == item.name
                && group.poster == item.poster
                && group.release_info == item.release_info
                && group.tracking_provider_id == item.tracking_provider_id
                && group.tracking_provider_item_id == item.tracking_provider_item_id
                && group.tracking_source_url == item.tracking_source_url
        });
        match existing {
            Some(group) => group.entries.push(entry),
            None => groups.push(StoredItemGroup {
                id: item.id.clone(),
                kind: item.kind.clone(),
                name: item.name.clone(),
                poster: item.poster.clone(),
                release_info: item.release_info.clone(),
                tracking_provider_id: item.tracking_provider_id.clone(),
                tracking_provider_item_id: item.tracking_provider_item_id.clone(),
                tracking_source_url: item.tracking_source_url.clone(),
                entries: vec![entry],
            }),
        }
    }
    for group in &mut groups {
        group.entries.sort_by(|a, b| {
            (
                a.season.unwrap_or(-1),
                a.episode.unwrap_or(-1),
                a.video_id.clone().unwrap_or_default(),
                a.marked_at_epoch_ms,
            )
                .cmp(&(
                    b.season.unwrap_or(-1),
                    b.episode.unwrap_or(-1),
                    b.video_id.clone().unwrap_or_default(),
                    b.marked_at_epoch_ms,
                ))
        });
    }
    groups.sort_by(|a, b| (&a.kind, &a.id, &a.name).cmp(&(&b.kind, &b.id, &b.name)));
    groups
}

/// `expandProviderWatchedItems`.
fn expand_provider_items(groups: &[StoredItemGroup]) -> Vec<WatchedItem> {
    groups
        .iter()
        .flat_map(|group| {
            group.entries.iter().map(move |entry| WatchedItem {
                id: group.id.clone(),
                kind: group.kind.clone(),
                name: group.name.clone(),
                poster: group.poster.clone(),
                release_info: group.release_info.clone(),
                season: entry.season,
                episode: entry.episode,
                video_id: entry.video_id.clone(),
                tracking_provider_id: group.tracking_provider_id.clone(),
                tracking_provider_item_id: group.tracking_provider_item_id.clone(),
                tracking_source_url: group.tracking_source_url.clone(),
                marked_at_epoch_ms: entry.marked_at_epoch_ms,
            })
        })
        .collect()
}

/// `parseStoredWatchedKey`: `type:id:season:episode` (the id may hold `:`).
fn parse_stored_watched_key(key: &str) -> Option<(String, String, i32, i32)> {
    let episode_separator = key.rfind(':').filter(|index| *index > 0)?;
    let season_separator = key[..episode_separator].rfind(':').filter(|index| *index > 0)?;
    let type_separator = key
        .find(':')
        .filter(|index| *index > 0 && *index < season_separator)?;
    let kind = key[..type_separator].to_string();
    let id = key[type_separator + 1..season_separator].to_string();
    let season = key[season_separator + 1..episode_separator].parse().ok()?;
    let episode = key[episode_separator + 1..].parse().ok()?;
    if id.trim().is_empty() {
        return None;
    }
    Some((kind, id, season, episode))
}

/// `WatchedAliasSignature.seasons`.
type AliasSeasons = BTreeMap<i32, Vec<i32>>;

/// `compactExtraWatchedKeys`: ids sharing the same episodes share one group.
fn compact_extra_watched_keys(keys: &BTreeSet<String>) -> Vec<StoredAliasGroup> {
    let mut seasons_by_content: IndexMap<(String, String), BTreeMap<i32, BTreeSet<i32>>> = IndexMap::new();
    for key in keys {
        let Some((kind, id, season, episode)) = parse_stored_watched_key(key) else {
            continue;
        };
        seasons_by_content
            .entry((kind, id))
            .or_default()
            .entry(season)
            .or_default()
            .insert(episode);
    }
    let mut ids_by_signature: IndexMap<(String, AliasSeasons), BTreeSet<String>> = IndexMap::new();
    for ((kind, id), seasons) in seasons_by_content {
        let seasons: BTreeMap<i32, Vec<i32>> = seasons
            .into_iter()
            .map(|(season, episodes)| (season, episodes.into_iter().collect()))
            .collect();
        ids_by_signature.entry((kind, seasons)).or_default().insert(id);
    }
    let mut groups: Vec<StoredAliasGroup> = ids_by_signature
        .into_iter()
        .map(|((kind, seasons), ids)| StoredAliasGroup {
            kind,
            ids: ids.into_iter().collect(),
            seasons,
        })
        .collect();
    groups.sort_by(|a, b| {
        (&a.kind, a.ids.first().cloned().unwrap_or_default())
            .cmp(&(&b.kind, b.ids.first().cloned().unwrap_or_default()))
    });
    groups
}

/// `expandExtraWatchedKeys`.
fn expand_extra_watched_keys(groups: &[StoredAliasGroup]) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for group in groups {
        for id in &group.ids {
            for (season, episodes) in &group.seasons {
                for episode in episodes {
                    out.insert(watched_item_key(
                        &group.kind,
                        id,
                        (*season != -1).then_some(*season),
                        (*episode != -1).then_some(*episode),
                    ));
                }
            }
        }
    }
    out
}

/// The items of one source (Nuvio Sync or a tracking provider).
#[derive(Debug, Clone, Default, PartialEq)]
struct Section {
    items: IndexMap<String, WatchedItem>,
    dirty: BTreeSet<String>,
    fully_watched_series_keys: BTreeSet<String>,
    /// Provider aliases watched without an item of their own (`providerExtraWatchedKeys`).
    extra_watched_keys: BTreeSet<String>,
}

fn keyed(items: impl IntoIterator<Item = WatchedItem>) -> IndexMap<String, WatchedItem> {
    items
        .into_iter()
        .map(|item| {
            let item = item.normalized_marked_at();
            (item.key(), item)
        })
        .collect()
}

/// The watched history of one profile: the Nuvio items and each provider's items, read through
/// the active source (`WatchedRepository.activeSource`, not persisted).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WatchedState {
    nuvio: Section,
    providers: BTreeMap<String, Section>,
    expanded_sibling_keys: BTreeSet<String>,
    /// The active source's provider storage id; `None` is Nuvio Sync.
    active: Option<String>,
    pub last_successful_push_epoch_ms: i64,
    pub delta_cursor_event_id: i64,
    pub delta_initialized: bool,
}

/// `TrackingProviderId.fromStorage`.
fn known_provider(storage_id: &str) -> bool {
    matches!(storage_id, "trakt" | "simkl" | "mdblist")
}

impl WatchedState {
    /// `readStoredPayload` + `loadFromDisk`: an oversized or corrupt payload is an empty state.
    pub fn decode(payload: Option<&str>) -> Self {
        let stored: StoredPayload = payload
            .map(str::trim)
            .filter(|payload| !payload.is_empty())
            .filter(|payload| payload.encode_utf16().count() <= MAX_RESTORABLE_PAYLOAD_CHARS)
            .and_then(|payload| serde_json::from_str(payload).ok())
            .unwrap_or_default();
        let items = keyed(stored.items);
        let dirty = stored
            .dirty_watched_keys
            .into_iter()
            .filter(|key| items.contains_key(key))
            .collect();
        let providers = stored
            .provider_payloads
            .into_iter()
            .filter(|(storage_id, _)| known_provider(storage_id))
            .map(|(storage_id, payload)| {
                let items = keyed(
                    payload
                        .items
                        .into_iter()
                        .chain(expand_provider_items(&payload.item_groups)),
                );
                let dirty = payload
                    .dirty_watched_keys
                    .into_iter()
                    .filter(|key| items.contains_key(key))
                    .collect();
                let mut extra = payload.extra_watched_keys;
                extra.extend(expand_extra_watched_keys(&payload.extra_watched_key_groups));
                (
                    storage_id,
                    Section {
                        items,
                        dirty,
                        fully_watched_series_keys: payload.fully_watched_series_keys,
                        extra_watched_keys: extra,
                    },
                )
            })
            .collect();
        Self {
            nuvio: Section {
                items,
                dirty,
                fully_watched_series_keys: stored.fully_watched_series_keys,
                extra_watched_keys: BTreeSet::new(),
            },
            providers,
            expanded_sibling_keys: stored.expanded_sibling_keys,
            active: None,
            last_successful_push_epoch_ms: stored.last_successful_push_epoch_ms,
            delta_cursor_event_id: stored.delta_cursor_event_id,
            delta_initialized: stored.delta_initialized,
        }
    }

    /// `persist`: the Nuvio items newest mark first, each provider compacted.
    pub fn encode(&self) -> String {
        let payload = StoredPayload {
            items: sorted_items(&self.nuvio.items),
            fully_watched_series_keys: self.nuvio.fully_watched_series_keys.clone(),
            expanded_sibling_keys: self.expanded_sibling_keys.clone(),
            last_successful_push_epoch_ms: self.last_successful_push_epoch_ms,
            delta_cursor_event_id: self.delta_cursor_event_id,
            delta_initialized: self.delta_initialized,
            dirty_watched_keys: self.nuvio.dirty.clone(),
            provider_payloads: self
                .providers
                .iter()
                .map(|(storage_id, section)| {
                    let items: Vec<WatchedItem> = section
                        .items
                        .values()
                        .map(WatchedItem::normalized_marked_at)
                        .collect();
                    (
                        storage_id.clone(),
                        StoredProviderPayload {
                            item_groups: compact_provider_items(&items),
                            fully_watched_series_keys: section.fully_watched_series_keys.clone(),
                            extra_watched_key_groups: compact_extra_watched_keys(&section.extra_watched_keys),
                            dirty_watched_keys: section.dirty.clone(),
                            ..StoredProviderPayload::default()
                        },
                    )
                })
                .collect(),
        };
        serde_json::to_string(&payload).unwrap_or_default()
    }

    /// `activateEffectiveSource`: `None` reads Nuvio Sync, `Some(storage id)` that provider.
    pub fn set_active_source(&mut self, provider: Option<&str>) {
        self.active = provider.map(str::to_string);
    }

    pub fn active_source(&self) -> Option<&str> {
        self.active.as_deref()
    }

    /// `hasLoadedSource`: Nuvio always, a provider once a snapshot was stored.
    pub fn has_loaded_active_source(&self) -> bool {
        self.active
            .as_ref()
            .is_none_or(|provider| self.providers.contains_key(provider))
    }

    fn section(&self) -> Option<&Section> {
        match &self.active {
            None => Some(&self.nuvio),
            Some(provider) => self.providers.get(provider),
        }
    }

    fn section_mut(&mut self) -> &mut Section {
        match self.active.clone() {
            None => &mut self.nuvio,
            Some(provider) => self.providers.entry(provider).or_default(),
        }
    }

    /// The active source's items, newest mark first (`publish`).
    pub fn items(&self) -> Vec<WatchedItem> {
        self.section()
            .map(|section| sorted_items(&section.items))
            .unwrap_or_default()
    }

    /// `WatchedUiState.watchedKeys`: the items plus a provider's extra keys.
    pub fn watched_keys(&self) -> Vec<String> {
        let mut keys: Vec<String> = self.items().iter().map(WatchedItem::key).collect();
        if self.active.is_some()
            && let Some(section) = self.section()
        {
            for key in &section.extra_watched_keys {
                if !keys.contains(key) {
                    keys.push(key.clone());
                }
            }
        }
        keys
    }

    /// The Nuvio items' dirty keys.
    pub fn dirty_keys(&self) -> &BTreeSet<String> {
        &self.nuvio.dirty
    }

    /// `providerExtraWatchedKeys[providerId]`.
    pub fn provider_extra_watched_keys(&self, provider: &str) -> BTreeSet<String> {
        self.providers
            .get(provider)
            .map(|section| section.extra_watched_keys.clone())
            .unwrap_or_default()
    }

    /// `isWatched`: under any alias of the type, then a provider's extra keys.
    pub fn is_watched(&self, id: &str, kind: &str, season: Option<i32>, episode: Option<i32>) -> bool {
        let Some(section) = self.section() else {
            return false;
        };
        let keys = watched_item_keys(kind, id, season, episode);
        if keys.iter().any(|key| section.items.contains_key(key)) {
            return true;
        }
        self.active.is_some() && keys.iter().any(|key| section.extra_watched_keys.contains(key))
    }

    /// `isFullyWatchedSeries`: the source's keys plus the expanded sibling keys.
    pub fn is_fully_watched_series(&self, id: &str, kind: &str) -> bool {
        let series = self.section().map(|section| &section.fully_watched_series_keys);
        watched_item_keys(kind, id, None, None).iter().any(|key| {
            series.is_some_and(|series| series.contains(key)) || self.expanded_sibling_keys.contains(key)
        })
    }

    /// `WatchingState.isPosterWatched`: the title's own mark, or a fully watched series.
    pub fn is_poster_watched(&self, kind: &str, id: &str) -> bool {
        self.is_watched(id, kind, None, None)
            || (is_series_like(kind, true) && self.is_fully_watched_series(id, kind))
    }

    /// What the poster rails read (`WatchingState.isPosterWatched`): the title-level
    /// `watchedKeys` (episode keys never match a poster, so they are left out) and the
    /// published `fullyWatchedSeriesKeys` (`publish`: the source's keys plus the expanded siblings).
    pub fn poster_keys(&self) -> (Vec<String>, Vec<String>) {
        let Some(section) = self.section() else {
            return (Vec::new(), self.expanded_sibling_keys.iter().cloned().collect());
        };
        let mut watched: Vec<String> = section
            .items
            .iter()
            .filter(|(_, item)| !item.is_episode())
            .map(|(key, _)| key.clone())
            .collect();
        if self.active.is_some() {
            watched.extend(
                section
                    .extra_watched_keys
                    .iter()
                    .filter(|key| {
                        parse_stored_watched_key(key)
                            .is_some_and(|(_, _, season, episode)| season == -1 && episode == -1)
                    })
                    .cloned(),
            );
        }
        let series = section
            .fully_watched_series_keys
            .union(&self.expanded_sibling_keys)
            .cloned()
            .collect();
        (watched, series)
    }

    /// `updateFullyWatchedSeriesStates` for one series key. Returns whether it changed.
    pub fn set_fully_watched_series(&mut self, kind: &str, id: &str, fully_watched: bool) -> bool {
        let key = watched_item_key(kind, id, None, None);
        let series = &mut self.section_mut().fully_watched_series_keys;
        if fully_watched {
            series.insert(key)
        } else {
            series.remove(&key)
        }
    }

    /// `markWatched`: stamps the items with `now`, stores them dirty in the active source and
    /// returns what to push.
    pub fn mark(&mut self, items: &[WatchedItem], now_ms: i64) -> Vec<WatchedItem> {
        let stamped: Vec<WatchedItem> = items
            .iter()
            .map(|item| WatchedItem {
                marked_at_epoch_ms: now_ms,
                ..item.clone()
            })
            .collect();
        let section = self.section_mut();
        for item in &stamped {
            let key = item.key();
            section.items.insert(key.clone(), item.clone());
            section.dirty.insert(key);
        }
        stamped
    }

    /// `unmarkWatched`: removes each item under the first alias stored in the active source and
    /// returns the removed items (keeping the caller's video id when the stored one has none),
    /// plus whether a provider's extra keys changed.
    pub fn unmark(&mut self, items: &[WatchedItem]) -> (Vec<WatchedItem>, bool) {
        let is_provider = self.active.is_some();
        let section = self.section_mut();
        let mut removed = Vec::new();
        let mut extra_changed = false;
        for item in items {
            let keys = watched_item_keys(&item.kind, &item.id, item.season, item.episode);
            if is_provider {
                for key in &keys {
                    extra_changed |= section.extra_watched_keys.remove(key);
                }
            }
            let Some(key) = keys.into_iter().find(|key| section.items.contains_key(key)) else {
                continue;
            };
            let Some(mut stored) = section.items.shift_remove(&key) else {
                continue;
            };
            if item.video_id.is_some() && stored.video_id.is_none() {
                stored.video_id = item.video_id.clone();
            }
            section.dirty.remove(&key);
            removed.push(stored);
        }
        (removed, extra_changed)
    }

    /// `pullSnapshotFromAdapter` for a provider: a dirty item counts as acknowledged once the
    /// provider has it. Returns whether the stored items changed.
    pub fn apply_provider_snapshot(
        &mut self,
        provider: &str,
        server: &[WatchedItem],
        fully_watched_series_keys: Option<BTreeSet<String>>,
        extra_watched_keys: BTreeSet<String>,
    ) -> bool {
        let section = self.providers.entry(provider.to_string()).or_default();
        let before = section.clone();
        let local: Vec<WatchedItem> = section.items.values().cloned().collect();
        let (items, dirty) = merge_watched_snapshot(server, &local, &section.dirty, true);
        section.items = items;
        section.dirty = dirty;
        if let Some(keys) = fully_watched_series_keys {
            section.fully_watched_series_keys = keys;
        }
        section.extra_watched_keys = extra_watched_keys;
        *section != before
    }

    /// `pullSnapshotFromAdapter` (Nuvio): merges the snapshot over the local items, keeping
    /// dirty items the server lacks or holds older. Returns whether the items changed.
    pub fn apply_snapshot(&mut self, server: &[WatchedSyncRecord], reset_delta_state: bool) -> bool {
        let server: Vec<WatchedItem> = server.iter().map(WatchedItem::from_sync_record).collect();
        let local: Vec<WatchedItem> = self.nuvio.items.values().cloned().collect();
        let (items, dirty) = merge_watched_snapshot(&server, &local, &self.nuvio.dirty, false);
        let changed = items != self.nuvio.items;
        self.nuvio.items = items;
        self.nuvio.dirty = dirty;
        if reset_delta_state {
            self.delta_cursor_event_id = 0;
            self.delta_initialized = false;
        }
        changed
    }

    /// `applyWatchedDeltaEvents` (Nuvio). Returns whether the items changed.
    pub fn apply_delta(&mut self, events: &[WatchedDeltaEvent]) -> bool {
        let before = self.nuvio.items.clone();
        for event in events {
            let key = watched_item_key(
                &event.content_type,
                &event.content_id,
                event.season,
                event.episode,
            );
            match event.operation.to_lowercase().as_str() {
                OPERATION_UPSERT => {
                    let remote = WatchedItem {
                        marked_at_epoch_ms: normalize_watched_marked_at_epoch_ms(event.watched_at),
                        ..WatchedItem::new(
                            &event.content_id,
                            &event.content_type,
                            &event.title,
                            event.season,
                            event.episode,
                        )
                    };
                    let local_newer = self.nuvio.dirty.contains(&key)
                        && self.nuvio.items.get(&key).is_some_and(|local| {
                            remote.marked_at_epoch_ms < local.normalized_marked_at().marked_at_epoch_ms
                        });
                    if !local_newer {
                        self.nuvio.items.insert(key.clone(), remote);
                        self.nuvio.dirty.remove(&key);
                    }
                }
                OPERATION_DELETE => {
                    let matching = if self.nuvio.items.contains_key(&key) {
                        Some(key)
                    } else {
                        self.stable_delete_key(event)
                    };
                    let Some(matching) = matching else {
                        continue;
                    };
                    if self.nuvio.dirty.contains(&matching) {
                        continue;
                    }
                    self.nuvio.items.shift_remove(&matching);
                }
                _ => {}
            }
        }
        self.nuvio.items != before
    }

    /// `findWatchedItemStableDeleteKey`.
    fn stable_delete_key(&self, event: &WatchedDeltaEvent) -> Option<String> {
        self.nuvio
            .items
            .iter()
            .find(|(_, item)| {
                item.id == event.content_id
                    && delete_types_compatible(&event.content_type, &item.kind)
                    && item.season == event.season
                    && item.episode == event.episode
            })
            .map(|(key, _)| key.clone())
    }

    /// `recordSuccessfulPush` (Nuvio). Returns whether the state changed.
    pub fn acknowledge_push(&mut self, pushed: &[WatchedItem]) -> bool {
        let Some(latest) = pushed
            .iter()
            .map(|item| normalize_watched_marked_at_epoch_ms(item.marked_at_epoch_ms))
            .max()
        else {
            return false;
        };
        let dirty = acknowledge_successful_watched_push(&self.nuvio.items, &self.nuvio.dirty, pushed);
        let last = self.last_successful_push_epoch_ms.max(latest);
        if dirty == self.nuvio.dirty && last == self.last_successful_push_epoch_ms {
            return false;
        }
        self.nuvio.dirty = dirty;
        self.last_successful_push_epoch_ms = last;
        true
    }
}

fn sorted_items(items: &IndexMap<String, WatchedItem>) -> Vec<WatchedItem> {
    let mut items: Vec<WatchedItem> = items.values().map(WatchedItem::normalized_marked_at).collect();
    items.sort_by_key(|item| std::cmp::Reverse(item.marked_at_epoch_ms));
    items
}

/// `mergeWatchedSnapshot`: a dirty item is acknowledged by an equal or newer server mark, or
/// (`acknowledgeDirtyByPresence`, providers) by the server having it at all.
fn merge_watched_snapshot(
    server: &[WatchedItem],
    local: &[WatchedItem],
    dirty: &BTreeSet<String>,
    acknowledge_dirty_by_presence: bool,
) -> (IndexMap<String, WatchedItem>, BTreeSet<String>) {
    let mut remote: IndexMap<String, WatchedItem> = server
        .iter()
        .map(|item| {
            let item = item.normalized_marked_at();
            (item.key(), item)
        })
        .collect();
    let local: IndexMap<String, WatchedItem> = local
        .iter()
        .map(|item| {
            let item = item.normalized_marked_at();
            (item.key(), item)
        })
        .collect();
    let mut remaining: BTreeSet<String> = dirty
        .iter()
        .filter(|key| local.contains_key(*key))
        .cloned()
        .collect();
    for key in remaining.clone() {
        let local_item = &local[&key];
        match remote.get(&key) {
            None => {
                remote.insert(key.clone(), local_item.clone());
            }
            Some(remote_item)
                if acknowledge_dirty_by_presence
                    || remote_item.marked_at_epoch_ms >= local_item.marked_at_epoch_ms =>
            {
                remaining.remove(&key);
            }
            Some(_) => {
                remote.insert(key.clone(), local_item.clone());
            }
        }
    }
    (remote, remaining)
}

/// `acknowledgeSuccessfulWatchedPush`: a pushed item clears its dirty key unless the stored
/// item was marked again since.
fn acknowledge_successful_watched_push(
    current: &IndexMap<String, WatchedItem>,
    dirty: &BTreeSet<String>,
    pushed: &[WatchedItem],
) -> BTreeSet<String> {
    let mut remaining = dirty.clone();
    for item in pushed {
        let item = item.normalized_marked_at();
        let key = item.key();
        let acknowledged = current
            .get(&key)
            .is_none_or(|stored| stored.normalized_marked_at().marked_at_epoch_ms <= item.marked_at_epoch_ms);
        if acknowledged {
            remaining.remove(&key);
        }
    }
    remaining
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn record(id: &str, kind: &str, season: Option<i32>, episode: Option<i32>, at: i64) -> WatchedSyncRecord {
        WatchedSyncRecord {
            content_id: id.into(),
            content_type: kind.into(),
            title: String::new(),
            season,
            episode,
            watched_at: at,
        }
    }

    fn event(id: u8, operation: &str, record: WatchedSyncRecord) -> WatchedDeltaEvent {
        WatchedDeltaEvent {
            event_id: i64::from(id),
            operation: operation.into(),
            content_id: record.content_id,
            content_type: record.content_type,
            title: record.title,
            season: record.season,
            episode: record.episode,
            watched_at: record.watched_at,
        }
    }

    #[test]
    fn poster_keys_keep_titles_and_publish_the_series_with_their_siblings() {
        let mut state = WatchedState::default();
        state.mark(
            &[
                WatchedItem::new("tt1", "movie", "Film", None, None),
                WatchedItem::new("tt2", "series", "Show", Some(1), Some(1)),
            ],
            1_000,
        );
        state.set_fully_watched_series("tv", "tt3", true);
        state.expanded_sibling_keys.insert("series:tt4:-1:-1".into());
        let (watched, series) = state.poster_keys();
        assert_eq!(watched, vec!["movie:tt1:-1:-1".to_owned()]);
        assert_eq!(
            series,
            vec!["series:tt4:-1:-1".to_owned(), "tv:tt3:-1:-1".to_owned()]
        );
        assert!(state.is_poster_watched("tv", "tt4"));
        assert!(!state.is_poster_watched("series", "tt2"));
    }

    #[test]
    fn keys_and_aliases_follow_the_upstream_shape() {
        assert_eq!(
            watched_item_key(" series ", " tt1 ", Some(1), Some(2)),
            "series:tt1:1:2"
        );
        assert_eq!(watched_item_key("movie", "tt2", None, None), "movie:tt2:-1:-1");
        assert_eq!(watched_item_type_aliases("Film"), ["movie", "film"]);
        assert_eq!(watched_item_type_aliases("TV").len(), 5);
        assert_eq!(watched_item_type_aliases(" channel "), ["channel"]);
        let mut state = WatchedState::default();
        state.mark(&[WatchedItem::new("tt3", "show", "Show", Some(1), Some(1))], 5);
        assert!(state.is_watched("tt3", "series", Some(1), Some(1)));
        assert!(!state.is_watched("tt3", "series", None, None));
    }

    #[test]
    fn compact_timestamps_become_epoch_milliseconds() {
        assert_eq!(
            normalize_watched_marked_at_epoch_ms(20_240_102_030_405),
            1_704_164_645_000
        );
        assert_eq!(normalize_watched_marked_at_epoch_ms(19_700_101_000_000), 0);
        assert_eq!(
            normalize_watched_marked_at_epoch_ms(20_240_230_000_000),
            20_240_230_000_000
        );
        assert_eq!(
            normalize_watched_marked_at_epoch_ms(20_240_229_000_000),
            1_709_164_800_000
        );
        assert_eq!(
            normalize_watched_marked_at_epoch_ms(1_700_000_000_000),
            1_700_000_000_000
        );
    }

    #[test]
    fn payload_round_trips_with_the_upstream_field_names() {
        let payload = r#"{"items":[{"id":"tt1","type":"movie","name":"A","markedAtEpochMs":20240102030405},
            {"id":"tt2","type":"series","name":"B","season":1,"episode":2,"videoId":"tt2:1:2","markedAtEpochMs":9}],
            "dirtyWatchedKeys":["series:tt2:1:2","movie:gone:-1:-1"],"deltaCursorEventId":4,"deltaInitialized":true,
            "providerPayloads":{"trakt":{"fullyWatchedSeriesKeys":["series:x:-1:-1"]}}}"#;
        let state = WatchedState::decode(Some(payload));
        assert_eq!(state.items()[0].marked_at_epoch_ms, 1_704_164_645_000);
        assert_eq!(state.dirty_keys().iter().collect::<Vec<_>>(), ["series:tt2:1:2"]);
        let encoded: Value = serde_json::from_str(&state.encode()).unwrap();
        assert_eq!(encoded["items"][1]["videoId"], "tt2:1:2");
        assert!(encoded["items"][0].get("poster").is_none());
        assert_eq!(encoded["deltaCursorEventId"], 4);
        assert!(encoded.get("lastSuccessfulPushEpochMs").is_none());
        assert_eq!(
            encoded["providerPayloads"]["trakt"]["fullyWatchedSeriesKeys"][0],
            "series:x:-1:-1"
        );
        assert_eq!(WatchedState::decode(Some("{broken")), WatchedState::default());
    }

    #[test]
    fn mark_stamps_and_unmark_keeps_the_callers_video_id() {
        let mut state = WatchedState::default();
        let pushed = state.mark(&[WatchedItem::new("tt1", "series", "Ep", Some(1), Some(1))], 77);
        assert_eq!(pushed[0].marked_at_epoch_ms, 77);
        assert!(state.dirty_keys().contains("series:tt1:1:1"));
        let mut request = WatchedItem::new("tt1", "tv", "", Some(1), Some(1));
        request.video_id = Some("tt1:1:1".into());
        let (removed, _) = state.unmark(&[request]);
        assert_eq!(removed[0].video_id.as_deref(), Some("tt1:1:1"));
        assert!(state.items().is_empty() && state.dirty_keys().is_empty());
        assert!(
            state
                .unmark(&[WatchedItem::new("tt1", "series", "", None, None)])
                .0
                .is_empty()
        );
    }

    #[test]
    fn snapshot_keeps_newer_dirty_items_and_acknowledges_the_rest() {
        let mut state = WatchedState::default();
        state.mark(&[WatchedItem::new("kept", "movie", "K", None, None)], 50);
        state.mark(&[WatchedItem::new("acked", "movie", "A", None, None)], 50);
        state.mark(&[WatchedItem::new("missing", "movie", "M", None, None)], 50);
        let changed = state.apply_snapshot(
            &[
                record("kept", "movie", None, None, 10),
                record("acked", "movie", None, None, 60),
            ],
            false,
        );
        assert!(changed);
        let items = state.items();
        assert_eq!(items.len(), 3);
        assert_eq!(
            items
                .iter()
                .find(|item| item.id == "kept")
                .unwrap()
                .marked_at_epoch_ms,
            50
        );
        assert_eq!(
            state.dirty_keys().iter().cloned().collect::<Vec<_>>(),
            ["movie:kept:-1:-1", "movie:missing:-1:-1"]
        );
        state.delta_cursor_event_id = 9;
        state.delta_initialized = true;
        state.apply_snapshot(&[], true);
        assert_eq!((state.delta_cursor_event_id, state.delta_initialized), (0, false));
        assert_eq!(state.items().len(), 2);
    }

    #[test]
    fn delta_preserves_dirty_items_and_deletes_by_stable_key() {
        let mut state = WatchedState::default();
        state.mark(&[WatchedItem::new("dirty", "movie", "D", None, None)], 100);
        state.apply_snapshot(&[record("show", "series", Some(1), Some(1), 5)], false);
        let changed = state.apply_delta(&[
            event(1, "upsert", record("dirty", "movie", None, None, 50)),
            event(
                2,
                "UPSERT",
                record("new", "movie", None, None, 20_240_102_030_405),
            ),
            event(3, "delete", record("show", "tv", Some(1), Some(1), 0)),
            event(4, "delete", record("dirty", "movie", None, None, 0)),
            event(5, "rename", record("x", "movie", None, None, 0)),
        ]);
        assert!(changed);
        let ids: Vec<String> = state.items().into_iter().map(|item| item.id).collect();
        assert_eq!(ids, ["new", "dirty"]);
        assert!(state.dirty_keys().contains("movie:dirty:-1:-1"));
        state.apply_delta(&[event(6, "upsert", record("dirty", "movie", None, None, 200))]);
        assert!(state.dirty_keys().is_empty());
    }

    #[test]
    fn push_acknowledgement_skips_items_marked_again() {
        let mut state = WatchedState::default();
        let first = state.mark(&[WatchedItem::new("a", "movie", "A", None, None)], 10);
        state.mark(&[WatchedItem::new("b", "movie", "B", None, None)], 10);
        let stale = state.mark(&[WatchedItem::new("b", "movie", "B", None, None)], 5);
        state.mark(&[WatchedItem::new("b", "movie", "B", None, None)], 30);
        assert!(state.acknowledge_push(&[first[0].clone(), stale[0].clone()]));
        assert_eq!(state.dirty_keys().iter().collect::<Vec<_>>(), ["movie:b:-1:-1"]);
        assert_eq!(state.last_successful_push_epoch_ms, 10);
        assert!(!state.acknowledge_push(&[]));
    }

    #[test]
    fn completed_progress_and_continue_watching_items_become_watched_items() {
        let mut entry = WatchProgressEntry::new("series", "tt9", "series", "tt9:2:3", "Show");
        entry.season_number = Some(2);
        entry.episode_number = Some(3);
        entry.poster = Some("p".into());
        entry.last_updated_epoch_ms = 44;
        assert!(watched_item_from_progress(&entry).is_none());
        entry.is_completed = true;
        let item = watched_item_from_progress(&entry).unwrap();
        assert_eq!(
            (item.key(), item.marked_at_epoch_ms),
            ("series:tt9:2:3".to_owned(), 44)
        );
        assert_eq!(item.poster.as_deref(), Some("p"));
    }

    #[test]
    fn provider_payloads_compact_and_expand_like_upstream() {
        let mut state = WatchedState::default();
        state.set_active_source(Some("trakt"));
        let extra: BTreeSet<String> = ["series:tmdb:5:1:2", "series:tvdb:9:1:2", "movie:tmdb:7:-1:-1"]
            .into_iter()
            .map(String::from)
            .collect();
        let server = vec![
            WatchedItem {
                marked_at_epoch_ms: 1_700_000_000_000,
                ..WatchedItem::new("tt5", "series", "Show", Some(1), Some(2))
            },
            WatchedItem {
                marked_at_epoch_ms: 1_700_000_000_001,
                ..WatchedItem::new("tt5", "series", "Show", Some(1), Some(1))
            },
        ];
        assert!(state.apply_provider_snapshot("trakt", &server, None, extra.clone()));
        assert_eq!(state.provider_extra_watched_keys("trakt"), extra);
        assert!(state.provider_extra_watched_keys("simkl").is_empty());
        let encoded: Value = serde_json::from_str(&state.encode()).unwrap();
        let trakt = &encoded["providerPayloads"]["trakt"];
        assert!(trakt.get("items").is_none());
        assert_eq!(trakt["itemGroups"][0]["entries"][0]["episode"], 1);
        assert_eq!(trakt["itemGroups"][0]["entries"][1]["episode"], 2);
        assert_eq!(trakt["extraWatchedKeyGroups"][0]["type"], "movie");
        assert_eq!(
            trakt["extraWatchedKeyGroups"][1]["ids"],
            serde_json::json!(["tmdb:5", "tvdb:9"])
        );
        assert_eq!(
            trakt["extraWatchedKeyGroups"][1]["seasons"]["1"],
            serde_json::json!([2])
        );
        let mut decoded = WatchedState::decode(Some(&state.encode()));
        decoded.set_active_source(Some("trakt"));
        assert_eq!(decoded, state);
        assert!(decoded.is_watched("tvdb:9", "series", Some(1), Some(2)));
        assert!(
            decoded
                .poster_keys()
                .0
                .contains(&"movie:tmdb:7:-1:-1".to_string())
        );
        decoded.set_active_source(None);
        assert!(decoded.items().is_empty());
        let unknown = WatchedState::decode(Some(r#"{"providerPayloads":{"other":{"items":[]}}}"#));
        assert!(!unknown.encode().contains("other"));
    }

    #[test]
    fn provider_snapshot_acknowledges_dirty_items_by_presence() {
        let mut state = WatchedState::default();
        state.set_active_source(Some("trakt"));
        state.mark(
            &[WatchedItem::new("tt1", "movie", "A", None, None)],
            1_800_000_000_000,
        );
        state.mark(
            &[WatchedItem::new("tt2", "movie", "B", None, None)],
            1_800_000_000_000,
        );
        let server = vec![WatchedItem {
            marked_at_epoch_ms: 1_700_000_000_000,
            ..WatchedItem::new("tt1", "movie", "A", None, None)
        }];
        state.apply_provider_snapshot("trakt", &server, None, BTreeSet::new());
        let items = state.items();
        assert_eq!(items.len(), 2);
        let tt1 = items.iter().find(|item| item.id == "tt1").unwrap();
        assert_eq!(tt1.marked_at_epoch_ms, 1_700_000_000_000);
        let (removed, extra_changed) = state.unmark(&[WatchedItem::new("tt2", "movie", "", None, None)]);
        assert_eq!(removed.len(), 1);
        assert!(!extra_changed);
    }
}
