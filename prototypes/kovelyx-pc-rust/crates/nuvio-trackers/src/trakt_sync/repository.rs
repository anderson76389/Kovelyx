//! `TraktSyncRepository.kt`: the published snapshot and projection of the current profile, the
//! stored copy, the refresh cadence and the receipts of the writes.

use std::convert::Infallible;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tokio::sync::watch;

use super::engine::{should_run_trakt_refresh, synchronize};
use super::models::{TraktStoredPlayback, TraktSyncSnapshot, TraktSyncState};
use super::projection::TraktSnapshotProjection;
use super::receipt::TraktMutationReceipt;
use super::remote::TraktSyncRemote;
use crate::mdblist::http::NowFn;
use crate::mdblist::sync_repository::TrackingRefreshGate;
use crate::tracking_media::TrackingRefreshIntent;

/// `TraktSyncStorage` keys (profile scoped).
pub const SNAPSHOT_KEY: &str = "trakt_sync_snapshot";
pub const PLAYBACK_KEY: &str = "trakt_sync_playback";

/// `TraktSyncPayloadStore`. Saving a snapshot removes the playback stored for the older one.
pub trait TraktSyncStorage: Send + Sync {
    fn load(&self, profile_id: i32) -> Option<String>;
    fn save(&self, profile_id: i32, payload: &str);
    fn load_playback(&self, profile_id: i32) -> Option<String>;
    fn save_playback(&self, profile_id: i32, payload: &str);
}

/// `state` and `projection`, published together.
#[derive(Debug, Clone, Default)]
pub struct TraktPublished {
    pub state: TraktSyncState,
    pub projection: Arc<TraktSnapshotProjection>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Scope {
    profile_id: i32,
    generation: i64,
}

struct Inner {
    scope: Scope,
    /// `hasLoaded` of the current generation: its stored snapshot was read.
    loaded: bool,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `TraktSyncRepository` for one account database.
pub struct TraktSyncRepository<R> {
    remote: R,
    storage: Arc<dyn TraktSyncStorage>,
    is_authenticated: Arc<dyn Fn() -> bool + Send + Sync>,
    now: NowFn,
    gate: TrackingRefreshGate,
    snapshot_mutex: tokio::sync::Mutex<()>,
    inner: Mutex<Inner>,
    published: watch::Sender<TraktPublished>,
    revisions: AtomicU64,
}

impl<R: TraktSyncRemote> TraktSyncRepository<R> {
    pub fn new(
        remote: R,
        storage: Arc<dyn TraktSyncStorage>,
        is_authenticated: Arc<dyn Fn() -> bool + Send + Sync>,
        profile_id: i32,
        now: NowFn,
    ) -> Self {
        Self {
            remote,
            storage,
            is_authenticated,
            now,
            gate: TrackingRefreshGate::default(),
            snapshot_mutex: tokio::sync::Mutex::new(()),
            inner: Mutex::new(Inner {
                scope: Scope {
                    profile_id,
                    generation: 0,
                },
                loaded: false,
            }),
            published: watch::channel(TraktPublished::default()).0,
            revisions: AtomicU64::new(0),
        }
    }

    pub fn remote(&self) -> &R {
        &self.remote
    }

    pub fn now(&self) -> i64 {
        (self.now)()
    }

    pub fn subscribe(&self) -> watch::Receiver<TraktPublished> {
        self.published.subscribe()
    }

    /// `state.value` and `projection.value`.
    pub fn published(&self) -> TraktPublished {
        self.published.borrow().clone()
    }

    pub fn state(&self) -> TraktSyncState {
        self.published.borrow().state.clone()
    }

    pub fn projection(&self) -> Arc<TraktSnapshotProjection> {
        Arc::clone(&self.published.borrow().projection)
    }

    pub fn profile_id(&self) -> i32 {
        self.scope().profile_id
    }

    fn scope(&self) -> Scope {
        lock(&self.inner).scope
    }

    /// `isCurrent`.
    fn is_current(&self, scope: Scope) -> bool {
        self.scope() == scope
    }

    /// Whether the stored snapshot of the current profile still has to be read.
    pub fn needs_load(&self) -> bool {
        !lock(&self.inner).loaded
    }

    /// `awaitLoaded` (`ensureLoaded` is this in the background): the stored snapshot of the
    /// profile, once.
    pub async fn await_loaded(&self) {
        while self.needs_load() {
            let _guard = self.snapshot_mutex.lock().await;
            if !self.needs_load() {
                return;
            }
            let scope = self.scope();
            let snapshot = self.stored_snapshot(scope.profile_id);
            let projection = Arc::new(TraktSnapshotProjection::create(&snapshot));
            let mut inner = lock(&self.inner);
            if inner.scope == scope {
                inner.loaded = true;
                self.published.send_replace(TraktPublished {
                    state: TraktSyncState {
                        snapshot,
                        has_loaded: true,
                        ..TraktSyncState::default()
                    },
                    projection,
                });
            }
        }
    }

    /// `load`: the stored lists, with the playback stored since when it belongs to them.
    fn stored_snapshot(&self, profile_id: i32) -> TraktSyncSnapshot {
        fn parse<T: serde::de::DeserializeOwned>(payload: Option<String>, what: &str) -> Option<T> {
            let payload = payload?;
            let payload = payload.trim();
            if payload.is_empty() {
                return None;
            }
            serde_json::from_str(payload)
                .map_err(|error| log::warn!("Failed to parse the Trakt {what}: {error}"))
                .ok()
        }
        let Some(stored) = parse::<TraktSyncSnapshot>(self.storage.load(profile_id), "sync snapshot") else {
            return TraktSyncSnapshot::default();
        };
        match parse::<TraktStoredPlayback>(self.storage.load_playback(profile_id), "playback") {
            Some(playback) if playback.storage_revision == stored.storage_revision => TraktSyncSnapshot {
                playback: playback.playback,
                activities: playback.activities,
                last_synced_at_epoch_ms: playback.last_synced_at_epoch_ms,
                last_checked_at_epoch_ms: playback.last_checked_at_epoch_ms,
                ..stored
            },
            _ => stored,
        }
    }

    /// `refresh`: one at a time; `AUTOMATIC` waits for the interval.
    pub async fn refresh(&self, intent: TrackingRefreshIntent) {
        self.await_loaded().await;
        let scope = self.scope();
        let outcome: Result<_, Infallible> = self
            .gate
            .run_if_needed(
                scope.generation,
                || {
                    let current = self.published.borrow().state.clone();
                    (self.is_authenticated)()
                        && self.is_current(scope)
                        && should_run_trakt_refresh(
                            intent,
                            current.snapshot.last_checked_at_epoch_ms,
                            (self.now)(),
                            current.failed_at_epoch_ms,
                        )
                },
                || async {
                    self.refresh_snapshot(scope).await;
                    Ok(())
                },
            )
            .await;
        log::debug!("Trakt refresh intent={intent:?} outcome={outcome:?}");
    }

    async fn refresh_snapshot(&self, scope: Scope) {
        let _guard = self.snapshot_mutex.lock().await;
        if !self.is_current(scope) {
            return;
        }
        let previous = self.published();
        self.publish(scope, |published| published.state.is_loading = true);
        let next = match synchronize(&self.remote, &previous.state.snapshot, &*self.now).await {
            Ok(next) => next,
            Err(error) => {
                log::warn!("Trakt sync failed: {error}");
                let failed_at = (self.now)();
                self.publish(scope, |published| {
                    published.state = TraktSyncState {
                        is_loading: false,
                        has_loaded: true,
                        error_message: Some(if error.is_empty() {
                            "Unable to sync Trakt".to_owned()
                        } else {
                            error
                        }),
                        failed_at_epoch_ms: Some(failed_at),
                        ..previous.state
                    };
                });
                return;
            }
        };
        if !self.is_current(scope) {
            return;
        }
        let projection = projection_for(&previous, &next);
        let stored = self.store(scope.profile_id, &previous.state.snapshot, next);
        self.publish(scope, |published| {
            *published = TraktPublished {
                state: TraktSyncState {
                    snapshot: stored,
                    has_loaded: true,
                    ..TraktSyncState::default()
                },
                projection,
            };
        });
    }

    /// Publishes a change while `scope` is still the current profile and generation.
    fn publish(&self, scope: Scope, change: impl FnOnce(&mut TraktPublished)) {
        let inner = lock(&self.inner);
        if inner.scope == scope {
            self.published.send_modify(change);
        }
    }

    /// `commit`: the receipt of a confirmed write goes into the snapshot at once.
    pub async fn commit(&self, receipt: &TraktMutationReceipt) {
        self.await_loaded().await;
        let scope = self.scope();
        let _guard = self.snapshot_mutex.lock().await;
        if !self.is_current(scope) {
            return;
        }
        let previous = self.published();
        let next = previous.state.snapshot.apply_receipt(receipt);
        if next == previous.state.snapshot {
            return;
        }
        let projection = projection_for(&previous, &next);
        let stored = self.store(scope.profile_id, &previous.state.snapshot, next);
        self.publish(scope, |published| {
            published.state.snapshot = stored;
            published.projection = projection;
        });
    }

    /// `store`: the whole snapshot when a list changed, only the playback otherwise, nothing
    /// when neither did.
    fn store(
        &self,
        profile_id: i32,
        previous: &TraktSyncSnapshot,
        next: TraktSyncSnapshot,
    ) -> TraktSyncSnapshot {
        if !next.has_same_lists_as(previous) {
            let stored = TraktSyncSnapshot {
                storage_revision: Some(self.next_revision()),
                ..next
            };
            if let Some(payload) = encode(&stored) {
                self.storage.save(profile_id, &payload);
            }
            return stored;
        }
        let stored = TraktSyncSnapshot {
            storage_revision: previous.storage_revision.clone(),
            ..next
        };
        if stored.playback == previous.playback && stored.activities == previous.activities {
            return stored;
        }
        let playback = TraktStoredPlayback {
            storage_revision: stored.storage_revision.clone(),
            playback: stored.playback.clone(),
            activities: stored.activities.clone(),
            last_synced_at_epoch_ms: stored.last_synced_at_epoch_ms,
            last_checked_at_epoch_ms: stored.last_checked_at_epoch_ms,
        };
        if let Some(payload) = encode(&playback) {
            self.storage.save_playback(profile_id, &payload);
        }
        stored
    }

    /// Tells this stored snapshot apart from every other one (a random UUID upstream).
    fn next_revision(&self) -> String {
        let count = self.revisions.fetch_add(1, Ordering::Relaxed);
        format!("{:x}-{count:x}", (self.now)())
    }

    /// `clearCurrentProfile`: a sign-in or sign-out of the current profile.
    pub async fn clear_current_profile(&self) {
        self.await_loaded().await;
        let scope = {
            let mut inner = lock(&self.inner);
            inner.scope.generation += 1;
            inner.scope
        };
        let _guard = self.snapshot_mutex.lock().await;
        self.storage.save(scope.profile_id, "");
        self.publish(scope, |published| {
            *published = TraktPublished {
                state: TraktSyncState {
                    has_loaded: true,
                    ..TraktSyncState::default()
                },
                ..TraktPublished::default()
            };
        });
    }

    /// `onProfileChanged`: the new profile starts from its stored snapshot.
    pub fn on_profile_changed(&self, profile_id: i32) {
        self.reset(profile_id);
    }

    /// `clearLocalState` (the account wipe): nothing in memory and no running sync outlives it. The
    /// stored payloads go with the rest of the account's rows.
    pub fn clear_local_state(&self) {
        self.reset(self.profile_id());
    }

    fn reset(&self, profile_id: i32) {
        let mut inner = lock(&self.inner);
        inner.scope.generation += 1;
        inner.scope.profile_id = profile_id;
        inner.loaded = false;
        self.published.send_replace(TraktPublished::default());
    }
}

/// `projectionFor`: rebuilt when a list changed, only merged again when the playback did.
fn projection_for(previous: &TraktPublished, next: &TraktSyncSnapshot) -> Arc<TraktSnapshotProjection> {
    let before = &previous.state.snapshot;
    if !next.has_same_lists_as(before) {
        Arc::new(TraktSnapshotProjection::create(next))
    } else if next.playback.is_same(&before.playback) {
        Arc::clone(&previous.projection)
    } else {
        Arc::new(previous.projection.with_updated_playback(next))
    }
}

fn encode<T: serde::Serialize>(value: &T) -> Option<String> {
    serde_json::to_string(value)
        .map_err(|error| log::warn!("Failed to encode the Trakt snapshot: {error}"))
        .ok()
}

#[cfg(test)]
#[path = "repository_tests.rs"]
mod tests;
