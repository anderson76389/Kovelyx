//! `TraktAddonEpisodeCache.kt` and `TraktWatchedEpisodeMappings.kt`: the addon numbers of the
//! Trakt episodes the app shows, kept between launches, and the watched history they renumber.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde::{Deserialize, Serialize};
use tokio::sync::Semaphore;

use super::projection::{AddonNumbers, EpisodeNumber, RemappedShows, TraktSnapshotProjection};
use crate::mdblist::http::NowFn;
use crate::trakt_episode_mapping::{AddonEpisodeResolution, EpisodeMappingEntry};

/// `TraktSyncStorage.saveEpisodeMappings` key (profile scoped).
pub const EPISODE_MAPPINGS_KEY: &str = "trakt_episode_mappings";
/// `SAVE_DELAY_MS`: mappings resolved together are stored together.
pub const SAVE_DELAY_MS: u64 = 1_000;
const STORAGE_VERSION: i32 = 1;
const MAX_AGE_MS: i64 = 30 * 24 * 60 * 60 * 1_000;
const MAX_STORED_EPISODES: usize = 5_000;
const MAPPING_CONCURRENCY: usize = 4;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `TraktEpisodeMappingPayloadStore`.
pub trait TraktEpisodeMappingStorage: Send + Sync {
    fn load(&self, profile_id: i32) -> Option<String>;
    fn save(&self, profile_id: i32, payload: &str);
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct StoredEpisodes {
    version: i32,
    episodes: Vec<StoredEpisode>,
}

/// `StoredAddonEpisode`: no addon number means the same number as Trakt's.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredEpisode {
    content_id: String,
    season: i32,
    episode: i32,
    resolved_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    addon_season: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    addon_episode: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    video_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    aired_at_ms: Option<i64>,
}

impl StoredEpisode {
    fn resolution(&self) -> AddonEpisodeResolution {
        match self.addon_season.zip(self.addon_episode) {
            Some((season, episode)) => AddonEpisodeResolution::Mapped(EpisodeMappingEntry {
                season,
                episode,
                title: self.title.clone(),
                video_id: self.video_id.clone(),
                aired_at_ms: self.aired_at_ms,
            }),
            None => AddonEpisodeResolution::Unchanged,
        }
    }
}

type CacheKey = (i32, String, i32, i32);

#[derive(Default)]
struct CacheInner {
    episodes: HashMap<CacheKey, StoredEpisode>,
    loaded: HashSet<i32>,
    pending_saves: HashSet<i32>,
    generation: u64,
}

/// `TraktAddonEpisodeCache`.
pub struct TraktAddonEpisodeCache {
    storage: Arc<dyn TraktEpisodeMappingStorage>,
    now: NowFn,
    inner: Mutex<CacheInner>,
}

fn cache_key(profile_id: i32, content_id: &str, season: i32, episode: i32) -> CacheKey {
    (profile_id, content_id.trim().to_owned(), season, episode)
}

impl TraktAddonEpisodeCache {
    pub fn new(storage: Arc<dyn TraktEpisodeMappingStorage>, now: NowFn) -> Self {
        Self {
            storage,
            now,
            inner: Mutex::new(CacheInner::default()),
        }
    }

    /// The cache with the stored mappings of the profile (`loadAsync`), 30 days old at most.
    fn loaded(&self, profile_id: i32) -> MutexGuard<'_, CacheInner> {
        let mut inner = lock(&self.inner);
        if inner.loaded.insert(profile_id) {
            let stored = self
                .storage
                .load(profile_id)
                .and_then(|payload| serde_json::from_str::<StoredEpisodes>(&payload).ok())
                .filter(|stored| stored.version == STORAGE_VERSION)
                .unwrap_or_default();
            let cutoff = (self.now)() - MAX_AGE_MS;
            for episode in stored.episodes {
                if episode.resolved_at_ms >= cutoff {
                    let key = cache_key(profile_id, &episode.content_id, episode.season, episode.episode);
                    inner.episodes.entry(key).or_insert(episode);
                }
            }
        }
        inner
    }

    /// `known`: the mapping resolved before, without looking it up.
    pub fn known(
        &self,
        profile_id: i32,
        content_id: &str,
        season: i32,
        episode: i32,
    ) -> Option<AddonEpisodeResolution> {
        self.loaded(profile_id)
            .episodes
            .get(&cache_key(profile_id, content_id, season, episode))
            .map(StoredEpisode::resolution)
    }

    /// `resolve`: the known mapping, else what `resolver` finds, kept unless it could not tell.
    /// `true` asks the caller to run [`Self::save_pending`] after [`SAVE_DELAY_MS`].
    pub async fn resolve<F>(
        &self,
        profile_id: i32,
        content_id: &str,
        season: i32,
        episode: i32,
        resolver: impl FnOnce() -> F,
    ) -> (AddonEpisodeResolution, bool)
    where
        F: Future<Output = AddonEpisodeResolution>,
    {
        let key = cache_key(profile_id, content_id, season, episode);
        let generation = {
            let inner = self.loaded(profile_id);
            if let Some(stored) = inner.episodes.get(&key) {
                return (stored.resolution(), false);
            }
            inner.generation
        };
        let resolution = resolver().await;
        let mapped = match &resolution {
            AddonEpisodeResolution::Unavailable => return (resolution, false),
            AddonEpisodeResolution::Unchanged => None,
            AddonEpisodeResolution::Mapped(entry) => Some(entry.clone()),
        };
        let mut inner = lock(&self.inner);
        if inner.generation != generation {
            return (resolution, false);
        }
        inner.episodes.insert(
            key,
            StoredEpisode {
                content_id: content_id.trim().to_owned(),
                season,
                episode,
                resolved_at_ms: (self.now)(),
                addon_season: mapped.as_ref().map(|entry| entry.season),
                addon_episode: mapped.as_ref().map(|entry| entry.episode),
                aired_at_ms: mapped.as_ref().and_then(|entry| entry.aired_at_ms),
                title: mapped.as_ref().and_then(|entry| entry.title.clone()),
                video_id: mapped.and_then(|entry| entry.video_id),
            },
        );
        let schedule = inner.pending_saves.insert(profile_id);
        (resolution, schedule)
    }

    /// The delayed half of `scheduleSave`: the newest 5000 mappings of the profile.
    pub fn save_pending(&self, profile_id: i32) {
        let mut episodes: Vec<StoredEpisode> = {
            let mut inner = lock(&self.inner);
            if !inner.pending_saves.remove(&profile_id) {
                return;
            }
            inner
                .episodes
                .iter()
                .filter(|(key, _)| key.0 == profile_id)
                .map(|(_, episode)| episode.clone())
                .collect()
        };
        episodes.sort_by_key(|episode| std::cmp::Reverse(episode.resolved_at_ms));
        episodes.truncate(MAX_STORED_EPISODES);
        let stored = StoredEpisodes {
            version: STORAGE_VERSION,
            episodes,
        };
        match serde_json::to_string(&stored) {
            Ok(payload) => self.storage.save(profile_id, &payload),
            Err(error) => log::warn!("Failed to encode the episode mappings: {error}"),
        }
    }

    /// `clear`: forgets the mappings in memory; the stored ones are read again.
    pub fn clear(&self) {
        let mut inner = lock(&self.inner);
        *inner = CacheInner {
            generation: inner.generation + 1,
            ..CacheInner::default()
        };
    }

    /// Mappings held, for the diagnostics.
    pub fn len(&self) -> usize {
        lock(&self.inner).episodes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

struct MappingsInner {
    resolved: HashMap<(i32, String), BTreeSet<EpisodeNumber>>,
    remapped: Arc<RemappedShows>,
    generation: u64,
}

/// `TraktWatchedEpisodeMappings`: the watched episodes the addon numbers differently, by show.
pub struct TraktWatchedEpisodeMappings {
    inner: Mutex<MappingsInner>,
    permits: Semaphore,
}

impl Default for TraktWatchedEpisodeMappings {
    fn default() -> Self {
        Self {
            inner: Mutex::new(MappingsInner {
                resolved: HashMap::new(),
                remapped: Arc::default(),
                generation: 0,
            }),
            permits: Semaphore::new(MAPPING_CONCURRENCY),
        }
    }
}

impl TraktWatchedEpisodeMappings {
    /// `remapped.value`.
    pub fn remapped(&self) -> Arc<RemappedShows> {
        Arc::clone(&lock(&self.inner).remapped)
    }

    /// `resolve`: the addon numbers of every watched episode of a show, looked up again only
    /// when the watched episodes change. A show the addon cannot list keeps the Trakt numbers
    /// and is tried again next time. `true` when [`Self::remapped`] changed.
    pub async fn resolve<F>(
        &self,
        content_id: &str,
        projection: &TraktSnapshotProjection,
        active_profile_id: &(dyn Fn() -> i32 + Send + Sync),
        resolve_episode: impl Fn(i32, i32) -> F,
    ) -> bool
    where
        F: Future<Output = AddonEpisodeResolution>,
    {
        let Some((keys, pending)) = projection.watched_show_keys(content_id) else {
            return false;
        };
        if pending.is_empty() {
            return false;
        }
        let profile_id = active_profile_id();
        let request = (
            profile_id,
            keys.iter().map(String::as_str).collect::<Vec<_>>().join(","),
        );
        let started = {
            let mut inner = lock(&self.inner);
            if inner.resolved.get(&request) == Some(&pending) {
                return false;
            }
            inner.resolved.insert(request.clone(), pending.clone());
            inner.generation
        };
        let mut mapped = AddonNumbers::new();
        for (season, episode) in pending {
            let resolution = {
                let Ok(_permit) = self.permits.acquire().await else {
                    return false;
                };
                resolve_episode(season, episode).await
            };
            match resolution {
                AddonEpisodeResolution::Unavailable => {
                    lock(&self.inner).resolved.remove(&request);
                    return false;
                }
                AddonEpisodeResolution::Unchanged => {}
                AddonEpisodeResolution::Mapped(entry) => {
                    mapped.insert((season, episode), entry);
                }
            }
        }
        let mut inner = lock(&self.inner);
        if inner.generation != started || active_profile_id() != profile_id {
            return false;
        }
        let mut next: RemappedShows = inner
            .remapped
            .iter()
            .filter(|(id, _)| !keys.contains(*id))
            .map(|(id, numbers)| (id.clone(), Arc::clone(numbers)))
            .collect();
        if !mapped.is_empty() {
            let mapped = Arc::new(mapped);
            next.extend(keys.into_iter().map(|id| (id, Arc::clone(&mapped))));
        }
        if next == *inner.remapped {
            return false;
        }
        inner.remapped = Arc::new(next);
        true
    }

    /// `clear`.
    pub fn clear(&self) {
        let mut inner = lock(&self.inner);
        inner.generation += 1;
        inner.resolved.clear();
        inner.remapped = Arc::default();
    }
}

#[cfg(test)]
#[path = "episodes_tests.rs"]
mod tests;
