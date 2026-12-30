//! `TraktAddonEpisodeCacheTest.kt` and `TraktWatchedEpisodeMappingsTest.kt`.

use std::sync::atomic::{AtomicI32, AtomicI64, AtomicUsize, Ordering::SeqCst};

use super::super::test_support::*;
use super::*;
use crate::watched::watched_item_key;

#[derive(Default)]
struct MemoryMappings(Mutex<HashMap<i32, String>>);

impl TraktEpisodeMappingStorage for MemoryMappings {
    fn load(&self, profile_id: i32) -> Option<String> {
        self.0.lock().unwrap().get(&profile_id).cloned()
    }

    fn save(&self, profile_id: i32, payload: &str) {
        self.0.lock().unwrap().insert(profile_id, payload.to_owned());
    }
}

struct Cache {
    cache: TraktAddonEpisodeCache,
    clock: Arc<AtomicI64>,
    requests: AtomicUsize,
}

fn addon(season: i32, episode: i32, video_id: Option<&str>) -> AddonEpisodeResolution {
    AddonEpisodeResolution::Mapped(EpisodeMappingEntry {
        season,
        episode,
        video_id: video_id.map(str::to_owned),
        ..EpisodeMappingEntry::default()
    })
}

impl Cache {
    fn new() -> Self {
        let clock = Arc::new(AtomicI64::new(1_800_000_000_000));
        let now = Arc::clone(&clock);
        Self {
            cache: TraktAddonEpisodeCache::new(
                Arc::new(MemoryMappings::default()),
                Arc::new(move || now.load(SeqCst)),
            ),
            clock,
            requests: AtomicUsize::new(0),
        }
    }

    async fn resolve(&self, episode: i32, answer: AddonEpisodeResolution) -> AddonEpisodeResolution {
        let (resolution, save) = self
            .cache
            .resolve(1, "tt1", 1, episode, || async {
                self.requests.fetch_add(1, SeqCst);
                answer
            })
            .await;
        if save {
            self.cache.save_pending(1);
        }
        resolution
    }
}

#[tokio::test]
async fn mappings_resolved_before_a_restart_are_not_resolved_again() {
    let cache = Cache::new();
    let mapped = addon(2, 2, Some("kitsu:1:2"));
    cache.resolve(26, mapped.clone()).await;
    cache.resolve(24, AddonEpisodeResolution::Unchanged).await;

    cache.cache.clear();
    assert!(cache.cache.is_empty());
    let never = AddonEpisodeResolution::Unavailable;
    assert_eq!(cache.resolve(26, never.clone()).await, mapped);
    assert_eq!(cache.resolve(24, never).await, AddonEpisodeResolution::Unchanged);
    assert_eq!(cache.requests.load(SeqCst), 2);
    assert_eq!(cache.cache.known(1, "tt1", 1, 26), Some(mapped));
    assert_eq!(cache.cache.known(2, "tt1", 1, 26), None);
}

#[tokio::test]
async fn mappings_older_than_thirty_days_are_resolved_again() {
    let cache = Cache::new();
    cache.resolve(26, addon(2, 2, None)).await;
    cache.cache.clear();
    cache.clock.fetch_add(31 * 24 * 60 * 60 * 1_000, SeqCst);
    cache.resolve(26, addon(2, 2, None)).await;
    assert_eq!(cache.requests.load(SeqCst), 2);
}

#[tokio::test]
async fn an_unavailable_addon_list_is_not_remembered() {
    let cache = Cache::new();
    let unavailable = AddonEpisodeResolution::Unavailable;
    assert_eq!(cache.resolve(26, unavailable.clone()).await, unavailable);
    assert_eq!(cache.cache.known(1, "tt1", 1, 26), None);
    cache.resolve(26, addon(2, 2, None)).await;
    assert_eq!(cache.requests.load(SeqCst), 2);
    assert!(cache.cache.known(1, "tt1", 1, 26).is_some());
}

/// A show Trakt lists as 1x24, 1x25 and a special; the addon splits it.
fn anime() -> TraktSnapshotProjection {
    let episodes = vec![
        watched_episode(1, 24, "2026-12-01T20:00:00Z"),
        watched_episode(1, 25, "2026-12-02T20:00:00Z"),
        watched_episode(0, 1, "2026-12-03T20:00:00Z"),
    ];
    let show = trakt_show(Some("tt1"), 95, 17, "An Anime", None, episodes);
    TraktSnapshotProjection::create(&synced_snapshot(Vec::new(), vec![show]))
}

fn numbering(season: i32, episode: i32) -> AddonEpisodeResolution {
    match (season, episode) {
        (1, 25) => addon(2, 1, Some("kitsu:42203:1")),
        (0, 1) => addon(0, 2, None),
        _ => AddonEpisodeResolution::Unchanged,
    }
}

#[tokio::test]
async fn watched_episodes_of_a_resolved_show_are_listed_in_the_addon_numbering() {
    let projection = anime();
    let mappings = TraktWatchedEpisodeMappings::default();
    let requests = AtomicUsize::new(0);
    let resolve = |season, episode| {
        requests.fetch_add(1, SeqCst);
        async move { numbering(season, episode) }
    };
    assert!(mappings.resolve("tmdb:95", &projection, &|| 1, resolve).await);
    // Any id of the show resolves it once, specials included.
    assert!(!mappings.resolve("tt1", &projection, &|| 1, resolve).await);
    assert_eq!(requests.load(SeqCst), 3);
    let remapped = mappings.remapped();
    let mut keys: Vec<&str> = remapped.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, ["tmdb:95", "trakt:17", "tt1"]);

    let watched = projection.watched_in_addon_numbering(&remapped);
    let mut episodes: Vec<(Option<i32>, Option<i32>, Option<&str>)> = watched
        .items
        .iter()
        .map(|item| (item.season, item.episode, item.video_id.as_deref()))
        .collect();
    episodes.sort_unstable();
    assert_eq!(
        episodes,
        [
            (Some(0), Some(2), Some("tt1:0:2")),
            (Some(1), Some(24), None),
            (Some(2), Some(1), Some("kitsu:42203:1")),
        ]
    );
    let key = |id: &str, season, episode| watched_item_key("series", id, Some(season), Some(episode));
    assert!(watched.extra_watched_keys.contains(&key("tt1", 2, 1)));
    assert!(watched.extra_watched_keys.contains(&key("tmdb:95", 2, 1)));
    assert!(!watched.extra_watched_keys.contains(&key("tt1", 1, 25)));

    mappings.clear();
    assert!(mappings.remapped().is_empty());
}

#[tokio::test]
async fn a_show_the_addon_cannot_list_is_retried_and_keeps_the_trakt_numbering() {
    let projection = anime();
    let mappings = TraktWatchedEpisodeMappings::default();
    let requests = AtomicUsize::new(0);
    for _ in 0..2 {
        let changed = mappings
            .resolve("tt1", &projection, &|| 1, |_, _| {
                requests.fetch_add(1, SeqCst);
                async { AddonEpisodeResolution::Unavailable }
            })
            .await;
        assert!(!changed);
    }
    assert_eq!(requests.load(SeqCst), 2);
    let watched = projection.watched_in_addon_numbering(&mappings.remapped());
    assert_eq!(watched.items, projection.watched_items);
}

#[tokio::test]
async fn a_mapping_resolved_for_another_profile_is_dropped() {
    let projection = anime();
    let mappings = TraktWatchedEpisodeMappings::default();
    let profile = AtomicI32::new(1);
    let active = || profile.load(SeqCst);
    let changed = mappings
        .resolve("tt1", &projection, &active, |season, episode| {
            profile.store(2, SeqCst);
            async move { numbering(season, episode) }
        })
        .await;
    assert!(!changed);
    assert!(mappings.remapped().is_empty());
}

#[tokio::test]
async fn an_unknown_show_is_not_looked_up() {
    let mappings = TraktWatchedEpisodeMappings::default();
    let requests = AtomicUsize::new(0);
    let changed = mappings
        .resolve("tt404", &anime(), &|| 1, |season, episode| {
            requests.fetch_add(1, SeqCst);
            async move { numbering(season, episode) }
        })
        .await;
    assert!(!changed);
    assert_eq!(requests.load(SeqCst), 0);
}
