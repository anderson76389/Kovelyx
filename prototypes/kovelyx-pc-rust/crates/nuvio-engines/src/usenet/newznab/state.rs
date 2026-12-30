//! `NewznabIndexerState.kt`: capabilities and limit cooldowns per indexer, kept across restarts so
//! neither costs API hits again. Keyed by a hash of the endpoint and key: no secret is stored, and
//! an edited indexer starts fresh.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde::{Deserialize, Serialize};

use super::protocol::NewznabCapabilities;
use crate::usenet::model::UsenetIndexer;

/// `UsenetIndexerProblem`: why the last request to an indexer failed. Categories only: raw
/// errors could echo keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum UsenetIndexerProblem {
    Auth,
    Unreachable,
    Response,
}

/// `UsenetIndexerStatus`: what settings show for an indexer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsenetIndexerStatus {
    pub paused_until: i64,
    pub problem: Option<UsenetIndexerProblem>,
    pub api_hits_left: Option<i32>,
    pub grabs_left: Option<i32>,
    /// When the indexer reported what is left.
    pub left_at: i64,
}

/// `NewznabStateStorage`: where the states persist.
pub trait NewznabStateStorage: Send + Sync {
    fn load(&self) -> Option<String>;
    fn save(&self, value: &str);
    /// Changes when the stored state is cleared from outside, so a loaded copy is dropped.
    fn generation(&self) -> u64 {
        0
    }
}

/// `NewznabIndexerState`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct NewznabIndexerState {
    pub caps: Option<NewznabCapabilities>,
    pub caps_fetched_at: i64,
    pub blocked_until: i64,
    pub touched_at: i64,
    pub problem: Option<UsenetIndexerProblem>,
    pub api_hits_left: Option<i32>,
    pub grabs_left: Option<i32>,
    /// When the indexer last reported what is left.
    pub left_at: i64,
}

const RETENTION_MS: i64 = 30 * 24 * 3600 * 1000;
const MAX_ENTRIES: usize = 100;

struct Loaded {
    states: Option<HashMap<String, NewznabIndexerState>>,
    generation: u64,
}

/// `NewznabIndexerStates`.
pub struct NewznabIndexerStates {
    storage: Arc<dyn NewznabStateStorage>,
    now: Arc<dyn Fn() -> i64 + Send + Sync>,
    loaded: Mutex<Loaded>,
    revision: AtomicU64,
}

impl NewznabIndexerStates {
    pub fn new(storage: Arc<dyn NewznabStateStorage>, now: Arc<dyn Fn() -> i64 + Send + Sync>) -> Self {
        Self {
            storage,
            now,
            loaded: Mutex::new(Loaded {
                states: None,
                generation: 0,
            }),
            revision: AtomicU64::new(0),
        }
    }

    /// Increments on every change, so settings can show statuses that searches update.
    pub fn revision(&self) -> u64 {
        self.revision.load(Ordering::Acquire)
    }

    fn lock(&self) -> MutexGuard<'_, Loaded> {
        self.loaded.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Loaded on first use, and again after an account reset cleared the storage.
    fn states<'a>(&self, loaded: &'a mut Loaded) -> &'a mut HashMap<String, NewznabIndexerState> {
        let generation = self.storage.generation();
        if loaded.states.is_none() || loaded.generation != generation {
            loaded.generation = generation;
            loaded.states = Some(
                self.storage
                    .load()
                    .and_then(|json| serde_json::from_str(&json).ok())
                    .unwrap_or_default(),
            );
        }
        loaded.states.as_mut().expect("loaded above")
    }

    pub fn get(&self, indexer: &UsenetIndexer) -> Option<NewznabIndexerState> {
        let mut loaded = self.lock();
        self.states(&mut loaded).get(&indexer.state_key()).cloned()
    }

    pub fn update(
        &self,
        indexer: &UsenetIndexer,
        change: impl FnOnce(NewznabIndexerState) -> NewznabIndexerState,
    ) {
        let now = (self.now)();
        let mut loaded = self.lock();
        let states = self.states(&mut loaded);
        let key = indexer.state_key();
        let current = states.get(&key).cloned().unwrap_or_default();
        states.insert(
            key,
            NewznabIndexerState {
                touched_at: now,
                ..change(current)
            },
        );
        // Deleted or edited indexers stop being touched; forget them and bound the size.
        states.retain(|_, state| now - state.touched_at <= RETENTION_MS);
        while states.len() > MAX_ENTRIES {
            let oldest = states
                .iter()
                .min_by_key(|(_, state)| state.touched_at)
                .map(|(key, _)| key.clone())
                .expect("not empty");
            states.remove(&oldest);
        }
        if let Ok(json) = serde_json::to_string(states) {
            self.storage.save(&json);
        }
        drop(loaded);
        self.revision.fetch_add(1, Ordering::AcqRel);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    pub(crate) struct MemoryStorage {
        pub(crate) value: Mutex<Option<String>>,
        pub(crate) generation: std::sync::atomic::AtomicU64,
    }

    impl NewznabStateStorage for MemoryStorage {
        fn load(&self) -> Option<String> {
            self.value.lock().unwrap().clone()
        }
        fn save(&self, value: &str) {
            *self.value.lock().unwrap() = Some(value.to_owned());
        }
        fn generation(&self) -> u64 {
            self.generation.load(Ordering::Acquire)
        }
    }

    fn indexer(key: &str) -> UsenetIndexer {
        UsenetIndexer {
            api_url: "https://indexer.example".into(),
            api_key: key.into(),
            api_path: "/api".into(),
            ..Default::default()
        }
    }

    #[test]
    fn states_persist_by_hash_and_reload_after_a_reset() {
        let storage = Arc::new(MemoryStorage::default());
        let states = NewznabIndexerStates::new(storage.clone(), Arc::new(|| 1_000));
        states.update(&indexer("a"), |state| NewznabIndexerState {
            blocked_until: 5_000,
            ..state
        });
        assert_eq!(states.get(&indexer("a")).unwrap().blocked_until, 5_000);
        assert!(states.get(&indexer("b")).is_none());
        assert_eq!(states.revision(), 1);
        let stored = storage.value.lock().unwrap().clone().unwrap();
        assert!(!stored.contains("indexer.example") && !stored.contains("\"a\""));
        // An account reset clears the storage and bumps its generation.
        *storage.value.lock().unwrap() = None;
        storage.generation.fetch_add(1, Ordering::AcqRel);
        assert!(states.get(&indexer("a")).is_none());
    }

    #[test]
    fn untouched_states_expire() {
        let storage = Arc::new(MemoryStorage::default());
        let clock = Arc::new(std::sync::atomic::AtomicI64::new(0));
        let time = clock.clone();
        let states = NewznabIndexerStates::new(storage, Arc::new(move || time.load(Ordering::Acquire)));
        states.update(&indexer("a"), |state| state);
        clock.store(RETENTION_MS + 1, Ordering::Release);
        states.update(&indexer("b"), |state| state);
        assert!(states.get(&indexer("a")).is_none());
        assert!(states.get(&indexer("b")).is_some());
    }
}
