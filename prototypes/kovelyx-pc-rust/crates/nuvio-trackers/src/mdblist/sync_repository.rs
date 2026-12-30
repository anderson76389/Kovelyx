//! `MdbListSyncRepository.kt`, `MdbListSyncState.kt`, `MdbListSyncStorage.kt`,
//! `MdbListWriteReconciliation.kt` and `TrackingRefreshGate.kt` at `upstream/Dev` @ `3bc13a527`:
//! the published snapshot and progress projection of the current account, its durable copy, the
//! refresh cadence and the serialized mutations.

use super::api::MdbListApiClient;
use super::auth::{MdbListAuthScope, MdbListAuthStore};
use super::http::{MdbListAuthError, MdbListError, MdbListHttpEngine, MdbListSyncError, NowFn};
use super::projection::MdbListProgressProjection;
use super::sync::{
    MdbListHttpSyncRemote, MdbListSyncBucket, MdbListSyncRemote, MdbListSyncSnapshot, synchronize,
};
use crate::tracking_media::TrackingRefreshIntent;
use std::collections::BTreeSet;
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};

/// `AUTOMATIC_INTERVAL_MS`.
pub const AUTOMATIC_INTERVAL_MS: i64 = 15 * 60 * 1_000;
/// `ERROR_RETRY_MS`.
pub const ERROR_RETRY_MS: i64 = 60_000;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `TrackingRefreshGateOutcome`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrackingRefreshGateOutcome {
    Coalesced,
    Executed,
    FreshnessSkipped,
}

/// `TrackingRefreshGate`: refreshes run one at a time, and a refresh that waited for another of
/// the same account generation is folded into it.
#[derive(Default)]
pub struct TrackingRefreshGate {
    mutex: tokio::sync::Mutex<Option<i64>>,
    completion_sequence: AtomicU64,
}

impl TrackingRefreshGate {
    pub async fn run_if_needed<F, Fut, T>(
        &self,
        profile_generation: i64,
        should_run: impl FnOnce() -> bool,
        block: F,
    ) -> Result<TrackingRefreshGateOutcome, T>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<(), T>>,
    {
        let observed = self.completion_sequence.load(Ordering::SeqCst);
        let mut last_completed = self.mutex.lock().await;
        if self.completion_sequence.load(Ordering::SeqCst) != observed
            && *last_completed == Some(profile_generation)
        {
            return Ok(TrackingRefreshGateOutcome::Coalesced);
        }
        if !should_run() {
            return Ok(TrackingRefreshGateOutcome::FreshnessSkipped);
        }
        let result = block().await;
        *last_completed = Some(profile_generation);
        self.completion_sequence.fetch_add(1, Ordering::SeqCst);
        result.map(|_| TrackingRefreshGateOutcome::Executed)
    }
}

/// `MdbListSyncStorage`: one payload per profile.
pub trait MdbListSyncStorage: Send + Sync {
    fn load(&self, profile_id: i32) -> Result<Option<String>, MdbListError>;
    fn save(&self, profile_id: i32, payload: &str) -> Result<(), MdbListError>;
    fn remove(&self, profile_id: i32) -> Result<(), MdbListError>;
}

/// `MdbListSyncState`.
#[derive(Debug, Clone, Default)]
pub struct MdbListSyncState {
    pub scope: Option<MdbListAuthScope>,
    pub snapshot: Option<Arc<MdbListSyncSnapshot>>,
    pub is_loading: bool,
    pub error: Option<MdbListSyncError>,
    pub retry_at_epoch_ms: Option<i64>,
    pub attempted_at_epoch_ms: Option<i64>,
}

impl MdbListSyncState {
    fn of(scope: MdbListAuthScope, snapshot: Arc<MdbListSyncSnapshot>) -> Self {
        Self {
            scope: Some(scope),
            snapshot: Some(snapshot),
            ..Self::default()
        }
    }

    pub fn has_loaded(&self) -> bool {
        self.snapshot
            .as_ref()
            .is_some_and(|snapshot| snapshot.is_initialized)
    }
}

/// `MdbListProgressState`.
#[derive(Clone)]
struct ProgressState {
    scope: Option<MdbListAuthScope>,
    projection: Arc<MdbListProgressProjection>,
}

static EMPTY_PROJECTION: LazyLock<Arc<MdbListProgressProjection>> =
    LazyLock::new(|| Arc::new(MdbListProgressProjection::empty()));

/// The `Empty` projection.
pub fn empty_projection() -> Arc<MdbListProgressProjection> {
    Arc::clone(&EMPTY_PROJECTION)
}

/// `MdbListSyncRepository`.
pub struct MdbListSyncRepository<E> {
    storage: Arc<dyn MdbListSyncStorage>,
    store: Arc<MdbListAuthStore>,
    api: Arc<MdbListApiClient<E>>,
    now: NowFn,
    ratings_enabled: Arc<dyn Fn() -> bool + Send + Sync>,
    mutex: tokio::sync::Mutex<()>,
    gate: TrackingRefreshGate,
    state: Mutex<MdbListSyncState>,
    projection: Mutex<ProgressState>,
    changes: tokio::sync::watch::Sender<u64>,
}

impl<E: MdbListHttpEngine> MdbListSyncRepository<E> {
    pub fn new(
        storage: Arc<dyn MdbListSyncStorage>,
        store: Arc<MdbListAuthStore>,
        api: Arc<MdbListApiClient<E>>,
        now: NowFn,
        ratings_enabled: Arc<dyn Fn() -> bool + Send + Sync>,
    ) -> Self {
        Self {
            storage,
            store,
            api,
            now,
            ratings_enabled,
            mutex: tokio::sync::Mutex::new(()),
            gate: TrackingRefreshGate::default(),
            state: Mutex::new(MdbListSyncState::default()),
            projection: Mutex::new(ProgressState {
                scope: None,
                projection: empty_projection(),
            }),
            changes: tokio::sync::watch::Sender::new(0),
        }
    }

    pub fn store(&self) -> &Arc<MdbListAuthStore> {
        &self.store
    }

    pub fn api(&self) -> &Arc<MdbListApiClient<E>> {
        &self.api
    }

    /// `state`.
    pub fn state(&self) -> MdbListSyncState {
        lock(&self.state).clone()
    }

    /// A counter bumped by every published state or projection.
    pub fn subscribe(&self) -> tokio::sync::watch::Receiver<u64> {
        self.changes.subscribe()
    }

    /// `currentScope`.
    pub fn current_scope(&self) -> Result<MdbListAuthScope, MdbListError> {
        let scope = self.store.scope();
        self.check_scope(scope, true)?;
        Ok(scope)
    }

    /// `currentSnapshot`.
    pub fn current_snapshot(&self) -> Option<Arc<MdbListSyncSnapshot>> {
        let state = lock(&self.state);
        if self.matches_current(state.scope) {
            state.snapshot.clone()
        } else {
            None
        }
    }

    /// `currentProjection`.
    pub fn current_projection(&self) -> Arc<MdbListProgressProjection> {
        let progress = lock(&self.projection).clone();
        if self.matches_current(progress.scope) && self.store.state().is_authenticated {
            progress.projection
        } else {
            empty_projection()
        }
    }

    /// The `init` collector: an account or profile change drops the published state of the
    /// previous one and loads the current one.
    pub async fn on_account_changed(&self) {
        if !self.matches_current(lock(&self.state).scope) {
            self.clear_published();
        }
        if let Err(error) = self.ensure_loaded().await
            && !error.is_cancelled()
        {
            let scope = self.store.scope();
            if self.matches_current(Some(scope)) {
                self.publish_state(MdbListSyncState {
                    scope: Some(scope),
                    error: Some(error.to_sync_error()),
                    ..MdbListSyncState::default()
                });
            }
        }
    }

    /// `ensureLoaded`.
    pub async fn ensure_loaded(&self) -> Result<Option<Arc<MdbListSyncSnapshot>>, MdbListError> {
        let _guard = self.mutex.lock().await;
        self.load_current()
    }

    /// `refresh` against the MDBList API.
    pub async fn refresh(&self, intent: TrackingRefreshIntent) -> Result<(), MdbListError> {
        let scope = self.store.scope();
        let remote = MdbListHttpSyncRemote::new(&self.api, scope);
        self.refresh_with(intent, scope, &remote).await
    }

    /// `refresh` with `remote`.
    pub async fn refresh_with<R: MdbListSyncRemote>(
        &self,
        intent: TrackingRefreshIntent,
        scope: MdbListAuthScope,
        remote: &R,
    ) -> Result<(), MdbListError> {
        self.gate
            .run_if_needed(
                scope.generation,
                || {
                    self.store.state().is_authenticated
                        && self.matches_current(Some(scope))
                        && self.should_refresh(intent)
                },
                || async {
                    let _guard = self.mutex.lock().await;
                    self.check_scope(scope, true)?;
                    let attempted_at = (self.now)();
                    match self.synchronize_locked(scope, remote, attempted_at).await {
                        Ok(()) => Ok(()),
                        Err(MdbListError::Cancelled) => {
                            if self.matches_current(Some(scope)) {
                                self.update_state(|state| state.is_loading = false);
                            }
                            Err(MdbListError::Cancelled)
                        }
                        Err(error) => {
                            if self.matches_current(Some(scope)) {
                                self.update_state(|state| {
                                    state.scope = Some(scope);
                                    state.is_loading = false;
                                    state.error = Some(error.to_sync_error());
                                    state.retry_at_epoch_ms = error.retry_at_epoch_ms();
                                    state.attempted_at_epoch_ms = Some(attempted_at);
                                });
                            }
                            Ok(())
                        }
                    }
                },
            )
            .await
            .map(|_| ())
    }

    async fn synchronize_locked<R: MdbListSyncRemote>(
        &self,
        scope: MdbListAuthScope,
        remote: &R,
        attempted_at: i64,
    ) -> Result<(), MdbListError> {
        if self.store.state().user.and_then(|user| user.id).is_none() {
            self.api.refresh_user(scope).await?;
        }
        let Some(snapshot) = self.load_current()? else {
            return Ok(());
        };
        self.update_state(|state| {
            state.is_loading = true;
            state.error = None;
            state.attempted_at_epoch_ms = Some(attempted_at);
        });
        let now = Arc::clone(&self.now);
        let result = synchronize(remote, &snapshot, (self.ratings_enabled)(), &move || now()).await?;
        self.commit(scope, result)?;
        self.update_state(|state| state.attempted_at_epoch_ms = Some(attempted_at));
        Ok(())
    }

    /// `mutate`: `block` runs on the current snapshot under the sync lock; a changed snapshot is
    /// committed.
    pub async fn mutate<T, F, Fut>(&self, scope: MdbListAuthScope, block: F) -> Result<T, MdbListError>
    where
        F: FnOnce(Arc<MdbListSyncSnapshot>) -> Fut,
        Fut: Future<Output = Result<(MdbListSyncSnapshot, T), MdbListError>>,
    {
        let _guard = self.mutex.lock().await;
        self.check_scope(scope, true)?;
        if self.store.state().user.and_then(|user| user.id).is_none() {
            self.api.refresh_user(scope).await?;
        }
        let previous = self
            .load_current()?
            .ok_or(MdbListError::Auth(MdbListAuthError::AuthorizationRevoked))?;
        let (next, result) = block(Arc::clone(&previous)).await?;
        if next != *previous {
            self.commit(scope, next)?;
        }
        self.check_scope(scope, true)?;
        Ok(result)
    }

    /// `invalidate`.
    pub async fn invalidate(
        &self,
        scope: MdbListAuthScope,
        buckets: &BTreeSet<MdbListSyncBucket>,
    ) -> Result<(), MdbListError> {
        self.mutate(scope, |previous| async move {
            let mut next = (*previous).clone();
            next.invalidated_buckets.extend(buckets.iter().copied());
            Ok((next, ()))
        })
        .await
    }

    /// `MdbListSyncRepository.write`: a failed write marks `buckets` stale; outside a
    /// cancellation the caller refreshes them (`refreshAsync(INVALIDATED)`), which this returns
    /// as `true` alongside the error.
    pub async fn write<T, F, Fut>(
        &self,
        scope: MdbListAuthScope,
        buckets: &BTreeSet<MdbListSyncBucket>,
        block: F,
    ) -> Result<T, (MdbListError, bool)>
    where
        F: FnOnce(Arc<MdbListSyncSnapshot>) -> Fut,
        Fut: Future<Output = Result<(MdbListSyncSnapshot, T), MdbListError>>,
    {
        match self.mutate(scope, block).await {
            Ok(result) => Ok(result),
            Err(MdbListError::Cancelled) => {
                let _ = self.invalidate(scope, buckets).await;
                Err((MdbListError::Cancelled, false))
            }
            Err(error) => {
                let refresh = self.invalidate(scope, buckets).await.is_ok();
                Err((error, refresh))
            }
        }
    }

    fn load_current(&self) -> Result<Option<Arc<MdbListSyncSnapshot>>, MdbListError> {
        let scope = self.store.scope();
        self.check_scope(scope, false)?;
        let authorization = self.store.state();
        if !authorization.is_authenticated {
            self.clear_published();
            self.check_scope(scope, false)?;
            self.storage.remove(scope.profile_id)?;
            return Ok(None);
        }
        let Some(account_id) = authorization.user.and_then(|user| user.id) else {
            return Ok(None);
        };
        {
            let current = lock(&self.state);
            if current.scope == Some(scope)
                && let Some(snapshot) = current
                    .snapshot
                    .as_ref()
                    .filter(|snapshot| snapshot.account_id == account_id)
            {
                return Ok(Some(Arc::clone(snapshot)));
            }
        }
        let payload = self.storage.load(scope.profile_id)?;
        let snapshot = payload
            .and_then(|payload| serde_json::from_str::<MdbListSyncSnapshot>(&payload).ok())
            .filter(|snapshot| snapshot.account_id == account_id)
            .unwrap_or_else(|| MdbListSyncSnapshot::new(account_id));
        self.check_scope(scope, true)?;
        let projection = MdbListProgressProjection::new(&snapshot).ok();
        let usable = Arc::new(if projection.is_some() {
            snapshot
        } else {
            MdbListSyncSnapshot::new(account_id)
        });
        *lock(&self.projection) = ProgressState {
            scope: Some(scope),
            projection: projection.map(Arc::new).unwrap_or_else(empty_projection),
        };
        self.publish_state(MdbListSyncState::of(scope, Arc::clone(&usable)));
        Ok(Some(usable))
    }

    fn commit(&self, scope: MdbListAuthScope, snapshot: MdbListSyncSnapshot) -> Result<(), MdbListError> {
        self.check_scope(scope, true)?;
        let previous = lock(&self.state).snapshot.clone();
        let reuse = previous.as_ref().is_some_and(|previous| {
            previous.watched == snapshot.watched
                && previous.playback == snapshot.playback
                && previous.dropped == snapshot.dropped
        });
        let projection = if reuse {
            lock(&self.projection).projection.clone()
        } else {
            Arc::new(MdbListProgressProjection::new(&snapshot)?)
        };
        let payload =
            serde_json::to_string(&snapshot).map_err(|error| MdbListError::Other(error.to_string()))?;
        self.check_scope(scope, true)?;
        self.storage.save(scope.profile_id, &payload)?;
        self.check_scope(scope, true)?;
        *lock(&self.projection) = ProgressState {
            scope: Some(scope),
            projection,
        };
        self.publish_state(MdbListSyncState::of(scope, Arc::new(snapshot)));
        Ok(())
    }

    fn should_refresh(&self, intent: TrackingRefreshIntent) -> bool {
        let current = lock(&self.state).clone();
        if !self.matches_current(current.scope) {
            return true;
        }
        let now = (self.now)();
        if current.retry_at_epoch_ms.is_some_and(|retry_at| retry_at > now) {
            return false;
        }
        if intent != TrackingRefreshIntent::Automatic {
            return true;
        }
        if current.error.is_some() {
            return current
                .attempted_at_epoch_ms
                .is_none_or(|attempted| !(0..ERROR_RETRY_MS).contains(&(now - attempted)));
        }
        if current
            .snapshot
            .as_ref()
            .is_some_and(|snapshot| !snapshot.invalidated_buckets.is_empty())
        {
            return true;
        }
        current
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.checked_at_epoch_ms)
            .is_none_or(|checked| !(0..AUTOMATIC_INTERVAL_MS).contains(&(now - checked)))
    }

    fn check_scope(&self, scope: MdbListAuthScope, require_authorization: bool) -> Result<(), MdbListError> {
        if !self.matches_current(Some(scope)) {
            return Err(MdbListError::Cancelled);
        }
        if require_authorization && !self.store.state().is_authenticated {
            return Err(MdbListError::Auth(MdbListAuthError::AuthorizationRevoked));
        }
        Ok(())
    }

    fn matches_current(&self, scope: Option<MdbListAuthScope>) -> bool {
        scope.is_some_and(|scope| self.store.is_current(scope))
    }

    fn clear_published(&self) {
        *lock(&self.projection) = ProgressState {
            scope: None,
            projection: empty_projection(),
        };
        self.publish_state(MdbListSyncState::default());
    }

    fn publish_state(&self, state: MdbListSyncState) {
        *lock(&self.state) = state;
        self.changes.send_modify(|version| *version += 1);
    }

    fn update_state(&self, update: impl FnOnce(&mut MdbListSyncState)) {
        update(&mut lock(&self.state));
        self.changes.send_modify(|version| *version += 1);
    }
}

impl<E: MdbListHttpEngine> MdbListSyncRepository<E> {
    /// Diagnostics only: in-memory sync snapshot and progress projection sizes.
    pub fn memory_stats(&self) -> Vec<(&'static str, usize, usize)> {
        let mut stats = Vec::new();
        if let Ok(state) = self.state.lock()
            && let Some(snapshot) = state.snapshot.as_ref()
        {
            let bytes = serde_json::to_vec(snapshot.as_ref())
                .map(|value| value.len())
                .unwrap_or(0);
            let entries = snapshot.watched.len()
                + snapshot.playback.len()
                + snapshot.dropped.len()
                + snapshot.library.as_ref().map_or(0, |library| {
                    library.lists.len() + library.items_by_list.values().map(Vec::len).sum::<usize>()
                });
            stats.push(("mdblist.sync.snapshot", entries, bytes));
        }
        if let Ok(state) = self.projection.lock() {
            let (entries, bytes) = state.projection.memory_stats();
            stats.push(("mdblist.sync.projection", entries, bytes));
        }
        stats
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::super::auth::MdbListUser;
    use super::super::auth::test_support::Harness;
    use super::super::http::test_support::TestEngine;
    use super::super::sync::mdblist_timestamp;
    use super::super::sync::test_support::*;
    use super::*;
    use std::collections::HashMap;

    #[derive(Default)]
    pub struct TestStorage {
        pub profiles: Mutex<HashMap<i32, String>>,
    }

    impl MdbListSyncStorage for TestStorage {
        fn load(&self, profile_id: i32) -> Result<Option<String>, MdbListError> {
            Ok(lock(&self.profiles).get(&profile_id).cloned())
        }

        fn save(&self, profile_id: i32, payload: &str) -> Result<(), MdbListError> {
            lock(&self.profiles).insert(profile_id, payload.to_string());
            Ok(())
        }

        fn remove(&self, profile_id: i32) -> Result<(), MdbListError> {
            lock(&self.profiles).remove(&profile_id);
            Ok(())
        }
    }

    pub struct SyncHarness {
        pub http: Harness,
        pub storage: Arc<TestStorage>,
        pub remote: TestRemote,
        pub repository: MdbListSyncRepository<TestEngine>,
    }

    impl SyncHarness {
        pub fn new() -> Self {
            let http = Harness::new();
            http.clock
                .now
                .store(mdblist_timestamp(TEST_TIME).unwrap(), Ordering::SeqCst);
            http.connected_with("access-one", "refresh-one", 30 * 24 * 60 * 60 * 1_000)
                .unwrap();
            http.store
                .save_user(
                    MdbListUser {
                        id: Some(42),
                        username: Some("viewer".into()),
                        ..MdbListUser::default()
                    },
                    http.store.scope(),
                )
                .unwrap();
            let storage = Arc::new(TestStorage::default());
            let api = Arc::new(MdbListApiClient::new(
                Arc::clone(&http.http),
                Arc::clone(&http.auth),
                Arc::clone(&http.store),
            ));
            let repository = MdbListSyncRepository::new(
                storage.clone(),
                Arc::clone(&http.store),
                api,
                http.clock.now_fn(),
                Arc::new(|| false),
            );
            Self {
                http,
                storage,
                remote: TestRemote::default(),
                repository,
            }
        }

        pub fn seed(&self, snapshot: &MdbListSyncSnapshot) {
            lock(&self.storage.profiles).insert(1, serde_json::to_string(snapshot).unwrap());
        }

        pub fn snapshot(&self) -> MdbListSyncSnapshot {
            MdbListSyncSnapshot {
                watched: vec![movie(1)],
                activities: Some(self.remote.activities.lock().unwrap().clone()),
                watermark: Some(TEST_TIME.into()),
                checked_at_epoch_ms: Some(self.http.clock.get()),
                is_initialized: true,
                ..MdbListSyncSnapshot::new(42)
            }
        }

        pub async fn refresh(&self, intent: TrackingRefreshIntent) -> Result<(), MdbListError> {
            self.repository
                .refresh_with(intent, self.http.store.scope(), &self.remote)
                .await
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::sync::test_support::*;
    use super::test_support::*;
    use super::*;

    #[tokio::test]
    async fn persisted_snapshot_publishes_without_network() {
        let harness = SyncHarness::new();
        harness.seed(&harness.snapshot());

        harness.repository.ensure_loaded().await.unwrap();

        assert!(harness.repository.state().has_loaded());
        assert_eq!(harness.repository.current_projection().watched_items.len(), 1);
        assert!(harness.remote.calls().is_empty());
    }

    #[tokio::test]
    async fn automatic_refresh_respects_the_interval_and_user_refresh_does_not() {
        let harness = SyncHarness::new();
        harness.seed(&harness.snapshot());
        // The repository loads the stored snapshot as soon as the account is known (`init`).
        harness.repository.on_account_changed().await;

        harness.refresh(TrackingRefreshIntent::Automatic).await.unwrap();
        assert!(harness.remote.calls().is_empty());

        harness
            .refresh(TrackingRefreshIntent::UserInitiated)
            .await
            .unwrap();
        assert_eq!(harness.remote.calls(), vec!["activities"]);

        harness.http.clock.advance(AUTOMATIC_INTERVAL_MS);
        harness.refresh(TrackingRefreshIntent::Automatic).await.unwrap();
        assert_eq!(harness.remote.calls(), vec!["activities", "activities"]);
    }

    #[tokio::test]
    async fn failed_refresh_keeps_the_snapshot_and_waits_before_retrying() {
        let harness = SyncHarness::new();
        harness.seed(&harness.snapshot());
        harness.http.clock.advance(AUTOMATIC_INTERVAL_MS);
        *harness.remote.error.lock().unwrap() = Some(MdbListError::api(Some(503), None));

        harness.refresh(TrackingRefreshIntent::Automatic).await.unwrap();
        let state = harness.repository.state();
        assert_eq!(state.error, Some(MdbListSyncError::Unavailable));
        assert!(state.has_loaded());

        harness.refresh(TrackingRefreshIntent::Automatic).await.unwrap();
        assert_eq!(harness.remote.calls(), vec!["activities"]);
        harness.http.clock.advance(ERROR_RETRY_MS);
        harness.refresh(TrackingRefreshIntent::Automatic).await.unwrap();
        assert_eq!(harness.remote.calls(), vec!["activities", "activities"]);
    }

    #[tokio::test]
    async fn first_refresh_persists_the_initialized_snapshot() {
        let harness = SyncHarness::new();
        *harness.remote.watched.lock().unwrap() = vec![movie(1)];

        harness.refresh(TrackingRefreshIntent::Automatic).await.unwrap();

        assert!(harness.repository.state().has_loaded());
        let stored: MdbListSyncSnapshot = serde_json::from_str(&lock(&harness.storage.profiles)[&1]).unwrap();
        assert!(stored.is_initialized);
        assert_eq!(stored.watched.len(), 1);
    }

    #[tokio::test]
    async fn snapshot_of_another_account_is_not_published() {
        let harness = SyncHarness::new();
        let mut other = harness.snapshot();
        other.account_id = 7;
        harness.seed(&other);

        let loaded = harness.repository.ensure_loaded().await.unwrap().unwrap();

        assert_eq!(loaded.account_id, 42);
        assert!(loaded.watched.is_empty());
    }

    #[tokio::test]
    async fn disconnect_clears_the_published_and_stored_snapshot() {
        let harness = SyncHarness::new();
        harness.seed(&harness.snapshot());
        harness.repository.ensure_loaded().await.unwrap();

        harness.http.store.clear_auth(None, None, None).unwrap();
        harness.repository.on_account_changed().await;

        assert!(harness.repository.current_snapshot().is_none());
        assert!(harness.repository.current_projection().watched_items.is_empty());
        assert!(lock(&harness.storage.profiles).is_empty());
    }

    #[tokio::test]
    async fn failed_mutation_invalidates_its_buckets() {
        let harness = SyncHarness::new();
        harness.seed(&harness.snapshot());
        let scope = harness.http.store.scope();

        let result = harness
            .repository
            .write(scope, &BTreeSet::from([MdbListSyncBucket::Playback]), |_| async {
                Err::<(MdbListSyncSnapshot, ()), _>(MdbListError::api(Some(500), None))
            })
            .await;

        assert_eq!(result.unwrap_err(), (MdbListError::api(Some(500), None), true));
        assert!(
            harness
                .repository
                .current_snapshot()
                .unwrap()
                .invalidated_buckets
                .contains(&MdbListSyncBucket::Playback)
        );
    }
}
