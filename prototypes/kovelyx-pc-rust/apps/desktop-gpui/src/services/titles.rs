//! The details of titles that were read before (`MetaDetailsRepository.cachedMetaByRequestKey`). The
//! banner and the previews ask for them ahead, so most pages open without a wait.
use nuvio_core::meta::MetaDetails;
use std::{
    collections::HashMap,
    hash::{DefaultHasher, Hash, Hasher},
    sync::{Arc, Mutex, PoisonError, Weak},
    time::{Duration, Instant},
};

/// The release keeps them until it ends. This app can stay open for days in the notification area.
const KEPT: Duration = Duration::from_secs(30 * 60);
const MOST: usize = 80;

struct Title {
    details: MetaDetails,
    read: Instant,
    used: Instant,
    stamp: u64,
}

type Turn = tokio::sync::Mutex<()>;
#[derive(Default)]
pub(super) struct Titles(
    Mutex<HashMap<(String, String), Title>>,
    Mutex<HashMap<(String, String), Weak<Turn>>>,
);
impl Titles {
    pub(super) fn clear(&self) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).clear();
    }

    /// What the details depend on besides the title.
    pub(super) fn stamp(parts: impl Hash) -> u64 {
        let mut hasher = DefaultHasher::new();
        parts.hash(&mut hasher);
        hasher.finish()
    }

    /// Held while a title is read. The banner, a preview and its page can want one at once: the others
    /// wait, and then find it here (`MetaDetailsRepository`: "Request already in flight").
    pub(super) fn turn(&self, kind: &str, id: &str) -> Arc<Turn> {
        let mut turns = self.1.lock().unwrap_or_else(PoisonError::into_inner);
        let key = (kind.to_owned(), id.to_owned());
        if let Some(turn) = turns.get(&key).and_then(Weak::upgrade) {
            return turn;
        }
        turns.retain(|_, turn| turn.strong_count() > 0);
        let turn = Arc::new(Turn::default());
        turns.insert(key, Arc::downgrade(&turn));
        turn
    }

    pub(super) fn get(&self, kind: &str, id: &str, stamp: u64) -> Option<MetaDetails> {
        let mut titles = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let key = (kind.to_owned(), id.to_owned());
        let title = titles.get_mut(&key)?;
        if title.stamp != stamp || title.read.elapsed() > KEPT {
            titles.remove(&key);
            return None;
        }
        title.used = Instant::now();
        Some(title.details.clone())
    }

    pub(super) fn keep(&self, kind: &str, id: &str, stamp: u64, details: &MetaDetails) {
        let mut titles = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let now = Instant::now();
        let title = Title {
            details: details.clone(),
            read: now,
            used: now,
            stamp,
        };
        titles.insert((kind.to_owned(), id.to_owned()), title);
        if titles.len() > MOST {
            let oldest = titles.iter().min_by_key(|(_, title)| title.used);
            if let Some(oldest) = oldest.map(|(key, _)| key.clone()) {
                titles.remove(&oldest);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_title_is_kept_until_what_it_depends_on_changes() {
        let titles = Titles::default();
        let details = MetaDetails {
            name: "Title".into(),
            ..Default::default()
        };
        let addons = Titles::stamp(("https://addon.example/manifest.json", "en"));
        titles.keep("movie", "tt1", addons, &details);
        assert_eq!(titles.get("movie", "tt1", addons).unwrap().name, "Title");
        assert!(titles.get("series", "tt1", addons).is_none());
        let others = Titles::stamp(("https://addon.example/manifest.json", "pt"));
        assert!(titles.get("movie", "tt1", others).is_none());
        // It is gone for good: the page would show what the old settings gave.
        assert!(titles.get("movie", "tt1", addons).is_none());
    }

    #[tokio::test]
    async fn a_title_that_is_wanted_twice_at_once_is_read_once() {
        let titles = Titles::default();
        let reads = std::sync::atomic::AtomicUsize::new(0);
        let read = async || {
            let turn = titles.turn("movie", "tt1");
            let _turn = turn.lock().await;
            if titles.get("movie", "tt1", 1).is_none() {
                reads.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                tokio::time::sleep(Duration::from_millis(20)).await;
                titles.keep("movie", "tt1", 1, &MetaDetails::default());
            }
        };
        tokio::join!(read(), read(), read());
        assert_eq!(reads.into_inner(), 1);
        let (one, other) = (titles.turn("movie", "tt1"), titles.turn("movie", "tt2"));
        assert!(!Arc::ptr_eq(&one, &other) && Arc::ptr_eq(&one, &titles.turn("movie", "tt1")));
    }

    #[test]
    fn the_title_that_was_not_used_for_longest_makes_room() {
        let titles = Titles::default();
        for n in 0..=MOST {
            if n == MOST {
                assert!(titles.get("movie", "tt0", 1).is_some());
            }
            titles.keep("movie", &format!("tt{n}"), 1, &MetaDetails::default());
        }
        assert!(titles.get("movie", "tt0", 1).is_some());
        assert!(titles.get("movie", "tt1", 1).is_none());
    }
}
