//! `SimklSyncRepository.kt`, `SimklRefreshPolicy.kt`, `SimklSyncStorage.desktop.kt` and
//! `SimklWatchDiagnostics.kt` (`SimklRefreshOrigin`) at `upstream/Dev` @ `3bc13a527`: the stored
//! snapshot of the current profile, refreshed at most every 15 minutes (any time when asked or
//! after an error), one refresh at a time per profile generation.

use std::convert::Infallible;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tokio::sync::watch;

use super::api::SimklNowFn;
use super::models::{SimklAnimeIdPreference, SimklLibraryEntry, SimklSyncSnapshot, SimklSyncState};
use super::mutations::{SimklMutationReceipt, SimklScrobbleResult};
use super::rewatch_runs::{derive_rewatch_runs, merge_rewatch_sessions};
use super::sync::{RewatchSettings, SimklSyncRemote, synchronize};
use crate::mdblist::sync_repository::TrackingRefreshGate;
use crate::tracking::SimklRewatchMode;
use crate::tracking_media::TrackingRefreshIntent;

/// `SimklSyncStorage` key (profile scoped).
pub const SYNC_PAYLOAD_KEY: &str = "simkl_sync_snapshot";
/// `SIMKL_AUTOMATIC_REFRESH_INTERVAL_MINUTES`.
pub const AUTOMATIC_REFRESH_INTERVAL_MINUTES: i64 = 15;
/// `SIMKL_AUTOMATIC_REFRESH_INTERVAL_MS`.
pub const AUTOMATIC_REFRESH_INTERVAL_MS: i64 = AUTOMATIC_REFRESH_INTERVAL_MINUTES * 60 * 1_000;

/// `SimklRefreshOrigin` (diagnostics only).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SimklRefreshOrigin {
    Authorization,
    Library,
    ManualSync,
    Mutation,
    PlaybackRemoval,
    Progress,
    Unknown,
    WatchedItems,
    WatchedSeries,
}

/// `shouldRunSimklRefresh`.
pub fn should_run_simkl_refresh(
    intent: TrackingRefreshIntent,
    last_checked_at_epoch_ms: Option<i64>,
    now_epoch_ms: i64,
    has_error: bool,
) -> bool {
    if intent != TrackingRefreshIntent::Automatic {
        return true;
    }
    let Some(last_checked) = last_checked_at_epoch_ms else {
        return true;
    };
    if has_error {
        return true;
    }
    let elapsed = now_epoch_ms - last_checked;
    !(0..AUTOMATIC_REFRESH_INTERVAL_MS).contains(&elapsed)
}

/// `SimklSyncStorage`.
pub trait SimklSyncStorage: Send + Sync {
    fn load(&self, profile_id: i32) -> Option<String>;
    fn save(&self, profile_id: i32, payload: &str);
    fn remove(&self, profile_id: i32);
}

pub type SimklUserSettingsSync =
    Arc<dyn Fn(Option<String>) -> Pin<Box<dyn Future<Output = ()> + Send>> + Send + Sync>;

/// What the repository reads from the account.
#[derive(Clone)]
pub struct SimklSyncAccount {
    /// `SimklAuthRepository.isAuthenticated`.
    pub is_authenticated: Arc<dyn Fn() -> bool + Send + Sync>,
    /// `SimklAuthRepository.synchronizeUserSettings`.
    pub synchronize_user_settings: SimklUserSettingsSync,
    /// `TrackingSettingsRepository.simklAnimeIdPreference`.
    pub anime_id_preference: Arc<dyn Fn() -> SimklAnimeIdPreference + Send + Sync>,
    /// `TrackingSettingsRepository.simklRewatchMode` and `SimklAuthRepository.accountType`.
    pub rewatch: Arc<dyn Fn() -> RewatchSettings + Send + Sync>,
    /// `SimklAuthRepository.ensurePlanLoaded`.
    pub ensure_plan_loaded: Arc<dyn Fn() -> Pin<Box<dyn Future<Output = ()> + Send>> + Send + Sync>,
}

struct Inner {
    profile_id: i32,
    generation: i64,
    loaded: bool,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `SimklSyncRepository` for one account database.
pub struct SimklSyncRepository<R> {
    remote: R,
    storage: Arc<dyn SimklSyncStorage>,
    account: SimklSyncAccount,
    now: SimklNowFn,
    gate: TrackingRefreshGate,
    snapshot_mutex: tokio::sync::Mutex<()>,
    inner: Mutex<Inner>,
    state: watch::Sender<SimklSyncState>,
}

impl<R: SimklSyncRemote> SimklSyncRepository<R> {
    pub fn new(
        remote: R,
        storage: Arc<dyn SimklSyncStorage>,
        account: SimklSyncAccount,
        profile_id: i32,
        now: SimklNowFn,
    ) -> Self {
        Self {
            remote,
            storage,
            account,
            now,
            gate: TrackingRefreshGate::default(),
            snapshot_mutex: tokio::sync::Mutex::new(()),
            inner: Mutex::new(Inner {
                profile_id,
                generation: 0,
                loaded: false,
            }),
            state: watch::channel(SimklSyncState::default()).0,
        }
    }

    /// Publishes a new state; every publication gets the next snapshot revision, so readers can
    /// cache what they derive from it (the upstream compares snapshot identities).
    fn publish(&self, mut next: SimklSyncState) {
        let revision = self.state.borrow().revision + 1;
        next.revision = revision;
        self.state.send_replace(next);
    }

    pub fn subscribe(&self) -> watch::Receiver<SimklSyncState> {
        self.state.subscribe()
    }

    pub fn state(&self) -> SimklSyncState {
        self.ensure_loaded();
        self.state.borrow().clone()
    }

    pub fn snapshot(&self) -> SimklSyncSnapshot {
        self.state().snapshot
    }

    /// Reads the snapshot in place: a large library is expensive to copy.
    pub fn read<T>(&self, read: impl FnOnce(&SimklSyncSnapshot) -> T) -> T {
        self.ensure_loaded();
        read(&self.state.borrow().snapshot)
    }

    pub fn profile_id(&self) -> i32 {
        lock(&self.inner).profile_id
    }

    fn generation(&self) -> i64 {
        lock(&self.inner).generation
    }

    fn is_current(&self, generation: i64, profile_id: i32) -> bool {
        let inner = lock(&self.inner);
        inner.generation == generation && inner.profile_id == profile_id
    }

    /// `ensureLoaded`: the stored snapshot of the profile, once.
    pub fn ensure_loaded(&self) {
        let mut inner = lock(&self.inner);
        if inner.loaded {
            return;
        }
        inner.loaded = true;
        let snapshot = self
            .storage
            .load(inner.profile_id)
            .map(|payload| payload.trim().to_string())
            .filter(|payload| !payload.is_empty())
            .and_then(
                |payload| match serde_json::from_str::<SimklSyncSnapshot>(&payload) {
                    Ok(snapshot) => Some(snapshot),
                    Err(error) => {
                        log::warn!("Failed to parse Simkl sync snapshot: {error}");
                        None
                    }
                },
            )
            .unwrap_or_default();
        self.publish(SimklSyncState {
            snapshot,
            has_loaded: true,
            ..SimklSyncState::default()
        });
    }

    /// `refresh`: whether the refresh left this profile loaded, connected and without error.
    pub async fn refresh(&self, intent: TrackingRefreshIntent, origin: SimklRefreshOrigin) -> bool {
        self.ensure_loaded();
        let (generation, profile_id) = {
            let inner = lock(&self.inner);
            (inner.generation, inner.profile_id)
        };
        log::debug!("Simkl refresh requested origin={origin:?} intent={intent:?}");
        let outcome: Result<_, Infallible> = self
            .gate
            .run_if_needed(
                generation,
                || {
                    let current = self.state.borrow().clone();
                    self.generation() == generation
                        && (self.account.is_authenticated)()
                        && should_run_simkl_refresh(
                            intent,
                            current.snapshot.last_checked_at_epoch_ms,
                            (self.now)(),
                            current.error_message.is_some(),
                        )
                },
                || async {
                    let force_rewatch_read = intent == TrackingRefreshIntent::UserInitiated;
                    self.refresh_snapshot(generation, force_rewatch_read).await;
                    Ok(())
                },
            )
            .await;
        log::debug!("Simkl refresh outcome={outcome:?}");
        let completed = self.state.borrow().clone();
        self.is_current(generation, profile_id)
            && (self.account.is_authenticated)()
            && completed.has_loaded
            && completed.error_message.is_none()
    }

    async fn refresh_snapshot(&self, generation: i64, force_rewatch_read: bool) {
        let _guard = self.snapshot_mutex.lock().await;
        let profile_id = self.profile_id();
        let previous = self.state.borrow().clone();
        self.publish(SimklSyncState {
            is_loading: true,
            error_message: None,
            ..previous.clone()
        });
        // `shouldLoadSimklPlanForRewatches`: the plan was never read and the mode depends on it.
        let rewatch = (self.account.rewatch)();
        if rewatch.mode != SimklRewatchMode::Off && rewatch.account_type.is_none() {
            (self.account.ensure_plan_loaded)().await;
        }
        let preference = (self.account.anime_id_preference)();
        let result = synchronize(
            &self.remote,
            &previous.snapshot,
            preference,
            &*self.account.rewatch,
            force_rewatch_read,
            &*self.now,
        )
        .await;
        let snapshot = match result {
            Ok(snapshot) => snapshot,
            Err(error) => {
                log::warn!("Simkl sync failed: {error}");
                if self.is_current(generation, profile_id) {
                    self.publish(SimklSyncState {
                        is_loading: false,
                        has_loaded: true,
                        error_message: Some({
                            let message = error.to_string();
                            if message.is_empty() {
                                "Unable to sync Simkl".to_string()
                            } else {
                                message
                            }
                        }),
                        ..previous
                    });
                }
                return;
            }
        };
        if !self.is_current(generation, profile_id) {
            return;
        }
        let watermark = snapshot
            .activities
            .as_ref()
            .and_then(|activities| activities.settings.all.clone());
        (self.account.synchronize_user_settings)(watermark).await;
        if !self.is_current(generation, profile_id) {
            return;
        }
        self.save(profile_id, &snapshot);
        self.publish(SimklSyncState {
            snapshot,
            has_loaded: true,
            ..SimklSyncState::default()
        });
    }

    fn save(&self, profile_id: i32, snapshot: &SimklSyncSnapshot) {
        match serde_json::to_string(snapshot) {
            Ok(payload) => self.storage.save(profile_id, &payload),
            Err(error) => log::warn!("Failed to encode the Simkl snapshot: {error}"),
        }
    }

    /// `commitPlaybackRemoval`.
    pub async fn commit_playback_removal(&self, session_ids: &[i64]) {
        if session_ids.is_empty() {
            return;
        }
        self.ensure_loaded();
        let _guard = self.snapshot_mutex.lock().await;
        let current = self.state.borrow().clone();
        let playback: Vec<_> = current
            .snapshot
            .playback
            .iter()
            .filter(|session| session.id.is_none_or(|id| !session_ids.contains(&id)))
            .cloned()
            .collect();
        if playback.len() == current.snapshot.playback.len() {
            return;
        }
        let snapshot = SimklSyncSnapshot {
            playback,
            ..current.snapshot.clone()
        };
        self.save(self.profile_id(), &snapshot);
        self.publish(SimklSyncState { snapshot, ..current });
    }

    /// Applies a change to the stored snapshot of the current profile (the mutation, scrobble
    /// and rating commits); `false` when the profile changed meanwhile.
    pub async fn commit_with(
        &self,
        change: impl FnOnce(&SimklSyncSnapshot, i64) -> Option<SimklSyncSnapshot>,
    ) -> bool {
        self.ensure_loaded();
        let (generation, profile_id) = {
            let inner = lock(&self.inner);
            (inner.generation, inner.profile_id)
        };
        let _guard = self.snapshot_mutex.lock().await;
        if !self.is_current(generation, profile_id) {
            return false;
        }
        let current = self.state.borrow().clone();
        let Some(snapshot) = change(&current.snapshot, (self.now)()) else {
            return true;
        };
        if snapshot == current.snapshot {
            return true;
        }
        self.save(profile_id, &snapshot);
        if self.is_current(generation, profile_id) {
            self.publish(SimklSyncState { snapshot, ..current });
        }
        true
    }

    /// `commitMutation`: a write's receipt applied to the stored snapshot.
    pub async fn commit_mutation(&self, receipt: &SimklMutationReceipt) -> bool {
        let preference = (self.account.anime_id_preference)();
        self.commit_with(|snapshot, now| Some(snapshot.apply_mutation_receipt(receipt, now, preference)))
            .await
    }

    /// `commitScrobble`: a pause or stop answer applied to the stored snapshot.
    pub async fn commit_scrobble(&self, result: &SimklScrobbleResult) -> bool {
        let preference = (self.account.anime_id_preference)();
        self.commit_with(|snapshot, now| Some(snapshot.apply_scrobble_result(result, now, preference)))
            .await
    }

    /// `adoptRewatchSessions`: what a read after a write found, merged into the stored sessions.
    pub async fn adopt_rewatch_sessions(&self, read: &[SimklLibraryEntry]) {
        self.change_rewatch_sessions(|stored| merge_rewatch_sessions(read, stored))
            .await;
    }

    /// `dropRewatchSession`: a session this app closed leaves at once.
    pub async fn drop_rewatch_session(&self, session_id: i64) {
        self.change_rewatch_sessions(|stored| {
            stored
                .iter()
                .filter(|session| session.rewatch_id != Some(session_id))
                .cloned()
                .collect()
        })
        .await;
    }

    /// `refreshRewatchRuns`: the runs follow a change of the mode without another read.
    pub async fn refresh_rewatch_runs(&self) {
        self.change_rewatch_sessions(<[SimklLibraryEntry]>::to_vec).await;
    }

    /// `persistRewatchSessions`.
    async fn change_rewatch_sessions(
        &self,
        change: impl FnOnce(&[SimklLibraryEntry]) -> Vec<SimklLibraryEntry>,
    ) {
        let preference = (self.account.anime_id_preference)();
        let offer_runs = (self.account.rewatch)().mode != SimklRewatchMode::Off;
        self.commit_with(|snapshot, _| {
            let rewatch_sessions = change(&snapshot.rewatch_sessions);
            Some(SimklSyncSnapshot {
                rewatch_runs: derive_rewatch_runs(&rewatch_sessions, offer_runs, preference),
                rewatch_sessions,
                ..snapshot.clone()
            })
        })
        .await;
    }

    /// `onProfileChanged`.
    pub fn on_profile_changed(&self, profile_id: i32) {
        {
            let mut inner = lock(&self.inner);
            inner.generation += 1;
            inner.profile_id = profile_id;
            inner.loaded = false;
        }
        self.publish(SimklSyncState::default());
        self.ensure_loaded();
    }

    /// `clearLocalState`: after a disconnect or a revoked connection.
    pub fn clear_local_state(&self) {
        let profile_id = {
            let mut inner = lock(&self.inner);
            inner.generation += 1;
            inner.loaded = false;
            inner.profile_id
        };
        self.publish(SimklSyncState::default());
        self.storage.save(profile_id, "");
    }

    /// `invalidateProjections`: a projection setting (the anime id preference) changed.
    pub fn invalidate_projections(&self) {
        self.state.send_modify(|state| state.projection_version += 1);
    }

    /// `removeStoredProfile`.
    pub fn remove_profile(&self, profile_id: i32) {
        self.storage.remove(profile_id);
    }
}

impl<R: SimklSyncRemote> SimklSyncRepository<R> {
    /// Diagnostics only: in-memory sync snapshot size.
    pub fn memory_stats(&self) -> Vec<(&'static str, usize, usize)> {
        let state = self.state.borrow();
        let snapshot = &state.snapshot;
        let entries = snapshot.entries.len() + snapshot.playback.len();
        let bytes = serde_json::to_vec(snapshot).map(|value| value.len()).unwrap_or(0);
        vec![("simkl.sync.snapshot", entries, bytes)]
    }
}

#[cfg(test)]
mod tests {
    use super::super::sync::test_support::{TestRemote, activities};
    use super::*;
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};

    #[derive(Default)]
    struct MemoryStorage {
        values: Mutex<HashMap<i32, String>>,
    }

    impl SimklSyncStorage for MemoryStorage {
        fn load(&self, profile_id: i32) -> Option<String> {
            lock(&self.values).get(&profile_id).cloned()
        }

        fn save(&self, profile_id: i32, payload: &str) {
            lock(&self.values).insert(profile_id, payload.to_string());
        }

        fn remove(&self, profile_id: i32) {
            lock(&self.values).remove(&profile_id);
        }
    }

    struct Harness {
        storage: Arc<MemoryStorage>,
        connected: Arc<AtomicBool>,
        watermarks: Arc<Mutex<Vec<Option<String>>>>,
        now: Arc<AtomicI64>,
        repository: SimklSyncRepository<TestRemote>,
    }

    fn harness() -> Harness {
        let storage = Arc::new(MemoryStorage::default());
        let connected = Arc::new(AtomicBool::new(true));
        let watermarks: Arc<Mutex<Vec<Option<String>>>> = Arc::default();
        let now = Arc::new(AtomicI64::new(1_000_000));
        let account = SimklSyncAccount {
            is_authenticated: {
                let connected = Arc::clone(&connected);
                Arc::new(move || connected.load(Ordering::SeqCst))
            },
            synchronize_user_settings: {
                let watermarks = Arc::clone(&watermarks);
                Arc::new(move |watermark| {
                    lock(&watermarks).push(watermark);
                    Box::pin(async {})
                })
            },
            anime_id_preference: Arc::new(|| SimklAnimeIdPreference::Imdb),
            rewatch: Arc::new(RewatchSettings::default),
            ensure_plan_loaded: Arc::new(|| Box::pin(async {})),
        };
        let clock = Arc::clone(&now);
        let repository = SimklSyncRepository::new(
            TestRemote::default(),
            storage.clone(),
            account,
            1,
            Arc::new(move || clock.load(Ordering::SeqCst)),
        );
        Harness {
            storage,
            connected,
            watermarks,
            now,
            repository,
        }
    }

    fn queue_initial(remote: &TestRemote, watermark: &str) {
        let mut activities = activities(watermark, None, None, None);
        activities.settings.all = Some("settings-1".into());
        remote.activities.lock().unwrap().push(activities);
    }

    #[test]
    fn automatic_refreshes_wait_fifteen_minutes() {
        let automatic = TrackingRefreshIntent::Automatic;
        assert!(should_run_simkl_refresh(automatic, None, 0, false));
        assert!(!should_run_simkl_refresh(automatic, Some(0), 899_999, false));
        assert!(should_run_simkl_refresh(automatic, Some(0), 900_000, false));
        assert!(should_run_simkl_refresh(automatic, Some(10), 5, false));
        assert!(should_run_simkl_refresh(automatic, Some(0), 1, true));
        assert!(should_run_simkl_refresh(
            TrackingRefreshIntent::UserInitiated,
            Some(0),
            1,
            false
        ));
    }

    #[tokio::test]
    async fn a_refresh_stores_the_snapshot_and_syncs_the_settings() {
        let harness = harness();
        queue_initial(&harness.repository.remote, "w1");
        assert!(
            harness
                .repository
                .refresh(TrackingRefreshIntent::Automatic, SimklRefreshOrigin::Unknown)
                .await
        );
        let state = harness.repository.state();
        assert!(state.snapshot.is_initialized && state.has_loaded && !state.is_loading);
        assert_eq!(
            lock(&harness.watermarks).clone(),
            vec![Some("settings-1".to_string())]
        );
        let stored = harness.storage.load(1).unwrap();
        assert!(stored.contains("\"watermark\":\"w1\""));
        // A second automatic refresh within 15 minutes does nothing.
        harness.now.fetch_add(60_000, Ordering::SeqCst);
        assert!(
            harness
                .repository
                .refresh(TrackingRefreshIntent::Automatic, SimklRefreshOrigin::Unknown)
                .await
        );
        assert_eq!(harness.repository.remote.requests.lock().unwrap().len(), 5);
    }

    #[tokio::test]
    async fn failures_are_published_and_disconnected_accounts_skip() {
        let harness = harness();
        *harness.repository.remote.fail.lock().unwrap() = true;
        assert!(
            !harness
                .repository
                .refresh(
                    TrackingRefreshIntent::UserInitiated,
                    SimklRefreshOrigin::ManualSync
                )
                .await
        );
        let state = harness.repository.state();
        assert_eq!(
            state.error_message.as_deref(),
            Some("Simkl request failed with HTTP 503")
        );
        assert!(state.has_loaded && !state.is_loading);
        harness.connected.store(false, Ordering::SeqCst);
        *harness.repository.remote.fail.lock().unwrap() = false;
        assert!(
            !harness
                .repository
                .refresh(
                    TrackingRefreshIntent::UserInitiated,
                    SimklRefreshOrigin::ManualSync
                )
                .await
        );
        assert_eq!(harness.repository.remote.requests.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn profiles_load_their_own_snapshot_and_clearing_empties_it() {
        let harness = harness();
        harness.storage.save(
            2,
            r#"{"isInitialized":true,"watermark":"p2","entries":[],"playback":[{"id":7,"progress":10.0}]}"#,
        );
        harness.repository.on_profile_changed(2);
        assert_eq!(harness.repository.snapshot().watermark.as_deref(), Some("p2"));
        harness.repository.commit_playback_removal(&[7]).await;
        assert!(harness.repository.snapshot().playback.is_empty());
        assert!(!harness.storage.load(2).unwrap().contains("\"id\":7"));
        harness.repository.invalidate_projections();
        assert_eq!(harness.repository.state().projection_version, 1);
        harness.repository.clear_local_state();
        assert_eq!(harness.storage.load(2).as_deref(), Some(""));
        assert_eq!(harness.repository.snapshot(), SimklSyncSnapshot::default());
    }
}
