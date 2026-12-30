//! Caches of the embedded reference index (`EmbeddedSubtitleTimelineLoader.load` /
//! `prefetch`, `EmbeddedSubtitleTimelineLoader.kt:62-63, 110-215`) and of the references prepared
//! from it (`AutomaticSubtitleSync.prepareIndexedReferences`, `AutomaticSubtitleSync.kt:90-195`).

use super::activity;
use super::cancel;
use super::pipeline::load_reference;
use super::reference::{self, Track};
use std::collections::HashMap;
use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// `MAX_CACHE_ENTRIES`, `NEGATIVE_CACHE_TTL_MS` and `TOTAL_TIMEOUT_MS`.
const MAX_CACHE_ENTRIES: usize = 2;
const NEGATIVE_CACHE_TTL: Duration = Duration::from_millis(120_000);
const TOTAL_TIMEOUT: Duration = Duration::from_millis(7_000);
/// `preparedIndexedRefCache` keeps two prepared timelines.
const MAX_PREPARED_ENTRIES: usize = 2;

/// An indexed timeline (`IndexedEmbeddedTimeline`); the empty list is a file without subtitle
/// tracks. Shared, so the prepared-reference cache can key on its identity.
pub(super) type IndexedTimeline = Arc<Vec<Track>>;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

struct CachedLoad {
    timeline: Option<IndexedTimeline>,
    created: Instant,
}

type Waiter = Arc<(Mutex<Option<Option<IndexedTimeline>>>, Condvar)>;

#[derive(Default)]
struct Loader {
    /// Least recently used first (`AutoSyncLruCache`).
    cache: Vec<(String, CachedLoad)>,
    in_flight: HashMap<String, Waiter>,
}

static LOADER: LazyLock<Mutex<Loader>> = LazyLock::new(|| Mutex::new(Loader::default()));

fn is_http(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

/// `"$sourceUrl#${sourceHeaders.hashCode()}"`: the URL and its headers.
fn cache_key(source_url: &str, headers: &[(String, String)]) -> String {
    let mut sorted: Vec<&(String, String)> = headers.iter().collect();
    sorted.sort();
    let mut key = format!("{source_url}#");
    for (name, value) in sorted {
        key.push_str(&format!("{}:{}\n", name.len(), name));
        key.push_str(&format!("{}:{}\n", value.len(), value));
    }
    key
}

/// Port of `EmbeddedSubtitleTimelineLoader.load` (blocking): a cached timeline, the result of
/// the load already running for the same source, or a new load. A failed load is remembered for
/// 120 s; one that hit the total deadline is not. Sources that are not HTTP are read directly
/// (the port's local-file input), without caching.
pub(super) fn load(
    source_url: &str,
    headers: &[(String, String)],
    runtime: &tokio::runtime::Handle,
) -> Option<IndexedTimeline> {
    if !is_http(source_url) {
        return load_reference(source_url, headers, runtime).map(Arc::new);
    }
    let key = cache_key(source_url, headers);
    let owned: Waiter = Arc::new((Mutex::new(None), Condvar::new()));
    let waiter = {
        let mut loader = lock(&LOADER);
        if let Some(position) = loader.cache.iter().position(|entry| entry.0 == key) {
            let entry = loader.cache.remove(position);
            match &entry.1.timeline {
                Some(timeline) => {
                    let timeline = timeline.clone();
                    loader.cache.push(entry);
                    return Some(timeline);
                }
                None if entry.1.created.elapsed() < NEGATIVE_CACHE_TTL => {
                    loader.cache.push(entry);
                    return None;
                }
                None => {}
            }
        }
        loader
            .in_flight
            .entry(key.clone())
            .or_insert_with(|| owned.clone())
            .clone()
    };
    if !Arc::ptr_eq(&waiter, &owned) {
        let (result, ready) = &*waiter;
        let mut result = lock(result);
        while result.is_none() {
            result = ready.wait(result).unwrap_or_else(PoisonError::into_inner);
        }
        return result.clone().flatten();
    }
    let started = Instant::now();
    let loaded = load_reference(source_url, headers, runtime).map(Arc::new);
    {
        let mut loader = lock(&LOADER);
        // A transient deadline is not evidence that the container is unsupported.
        if loaded.is_some() || started.elapsed() < TOTAL_TIMEOUT {
            loader.cache.retain(|entry| entry.0 != key);
            if loader.cache.len() >= MAX_CACHE_ENTRIES {
                loader.cache.remove(0);
            }
            loader.cache.push((
                key.clone(),
                CachedLoad {
                    timeline: loaded.clone(),
                    created: Instant::now(),
                },
            ));
        }
        if loader
            .in_flight
            .get(&key)
            .is_some_and(|it| Arc::ptr_eq(it, &owned))
        {
            loader.in_flight.remove(&key);
        }
    }
    let (result, ready) = &*owned;
    *lock(result) = Some(loaded.clone());
    ready.notify_all();
    loaded
}

/// Port of `EmbeddedSubtitleTimelineLoader.prefetch`: starts the load so a later [`load`] finds
/// it cached or joins it, and prepares the references of a timeline with tracks
/// (`warmIndexedReferences`).
pub fn prefetch(runtime: &tokio::runtime::Handle, source_url: &str, headers: &[(String, String)]) {
    let handle = runtime.clone();
    let source_url = source_url.to_string();
    let headers = headers.to_vec();
    runtime.spawn_blocking(move || {
        if let Some(timeline) = load(&source_url, &headers, &handle)
            && !timeline.is_empty()
        {
            prepared(&timeline);
        }
    });
}

/// `PreparedIndexedReferences`: the references, the forced fallback and their activities.
pub(super) struct Prepared {
    pub references: Vec<Track>,
    pub fallback: Vec<Track>,
    pub activities: HashMap<String, activity::Prepared>,
}

type PreparedWaiter = Arc<(Mutex<Option<Arc<Prepared>>>, Condvar)>;

#[derive(Default)]
struct PreparedCache {
    entries: Vec<(IndexedTimeline, Arc<Prepared>)>,
    in_flight: Vec<(IndexedTimeline, PreparedWaiter)>,
}

static PREPARED: LazyLock<Mutex<PreparedCache>> = LazyLock::new(|| Mutex::new(PreparedCache::default()));

/// Port of `prepareIndexedReferences`: one preparation per indexed timeline (by identity), the
/// last two kept, a running preparation joined.
pub(super) fn prepared(timeline: &IndexedTimeline) -> Arc<Prepared> {
    let owned: PreparedWaiter = Arc::new((Mutex::new(None), Condvar::new()));
    let waiter = {
        let mut cache = lock(&PREPARED);
        if let Some(position) = cache
            .entries
            .iter()
            .position(|entry| Arc::ptr_eq(&entry.0, timeline))
        {
            let entry = cache.entries.remove(position);
            let prepared = entry.1.clone();
            cache.entries.push(entry);
            return prepared;
        }
        match cache
            .in_flight
            .iter()
            .find(|entry| Arc::ptr_eq(&entry.0, timeline))
        {
            Some(entry) => entry.1.clone(),
            None => {
                cache.in_flight.push((timeline.clone(), owned.clone()));
                owned.clone()
            }
        }
    };
    if !Arc::ptr_eq(&waiter, &owned) {
        let (result, ready) = &*waiter;
        let mut result = lock(result);
        while result.is_none() {
            result = ready.wait(result).unwrap_or_else(PoisonError::into_inner);
        }
        return result.clone().expect("prepared references");
    }
    let (references, fallback, activities) = cancel::cpu(|| {
        let (references, fallback) = reference::prepare(timeline.as_ref().clone());
        let activities = activity_map(&references, &fallback);
        (references, fallback, activities)
    });
    let prepared = Arc::new(Prepared {
        references,
        fallback,
        activities,
    });
    {
        let mut cache = lock(&PREPARED);
        cache.entries.retain(|entry| !Arc::ptr_eq(&entry.0, timeline));
        if cache.entries.len() >= MAX_PREPARED_ENTRIES {
            cache.entries.remove(0);
        }
        cache.entries.push((timeline.clone(), prepared.clone()));
        cache.in_flight.retain(|entry| !Arc::ptr_eq(&entry.1, &owned));
    }
    let (result, ready) = &*owned;
    *lock(result) = Some(prepared.clone());
    ready.notify_all();
    prepared
}

/// `preparedReferenceActivity` for every reference (`activityCache`).
pub(super) fn activity_map(references: &[Track], fallback: &[Track]) -> HashMap<String, activity::Prepared> {
    references
        .iter()
        .chain(fallback)
        .filter_map(|track| Some((track.key.clone(), activity::prepare(&track.cues)?)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap()
    }

    /// A failed load is a negative cache entry (`NEGATIVE_CACHE_TTL_MS`): the same source is not
    /// requested again within 120 s.
    #[test]
    fn failed_index_load_is_remembered() {
        let socket = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/broken.mkv", socket.local_addr().unwrap());
        let count = Arc::new(AtomicUsize::new(0));
        let served = count.clone();
        std::thread::spawn(move || {
            for stream in socket.incoming() {
                let Ok(mut stream) = stream else { break };
                let mut buffer = [0u8; 2048];
                let _ = stream.read(&mut buffer);
                served.fetch_add(1, Ordering::SeqCst);
                let _ =
                    stream.write_all(b"HTTP/1.1 500 Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            }
        });
        let runtime = runtime();
        assert!(load(&url, &[], runtime.handle()).is_none());
        let after_first = count.load(Ordering::SeqCst);
        assert!(after_first >= 1);
        assert!(load(&url, &[], runtime.handle()).is_none());
        assert_eq!(count.load(Ordering::SeqCst), after_first);
    }

    /// `prepareIndexedReferences` prepares one timeline once and shares the result.
    #[test]
    fn prepared_references_are_shared_per_timeline() {
        let cues: Vec<(i64, i64)> = (0..40)
            .map(|index| (index * 7_000 + 13 * (index % 5), index * 7_000 + 2_000))
            .collect();
        let timeline: IndexedTimeline = Arc::new(vec![Track {
            key: "mkv-cues:2".into(),
            label: "English".into(),
            cues,
            ..Track::default()
        }]);
        let first = prepared(&timeline);
        let second = prepared(&timeline);
        assert!(Arc::ptr_eq(&first, &second));
        let other: IndexedTimeline = Arc::new(timeline.as_ref().clone());
        assert!(!Arc::ptr_eq(&prepared(&other), &first));
    }

    #[test]
    fn cache_key_separates_headers() {
        let plain = cache_key("http://a/b", &[]);
        let with = cache_key("http://a/b", &[("Referer".into(), "x".into())]);
        assert_ne!(plain, with);
        assert_eq!(
            cache_key(
                "http://a/b",
                &[("A".into(), "1".into()), ("B".into(), "2".into())]
            ),
            cache_key(
                "http://a/b",
                &[("B".into(), "2".into()), ("A".into(), "1".into())]
            )
        );
    }
}
