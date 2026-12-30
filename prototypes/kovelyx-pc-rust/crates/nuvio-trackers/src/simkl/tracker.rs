//! `SimklMutationRepository.kt` (the object) at `upstream/Dev` @ `7ecfd69ec`: the history marks, the
//! rewatch writes and the scrobbles of the connected account, and what each one leaves in the stored
//! snapshot. The requests themselves are in [`super::mutations`], the rewatch rules in
//! [`super::rewatch`].

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use indexmap::IndexMap;

use super::api::{SimklApiClient, SimklHttpEngine, SimklNowFn, SimklSleepFn};
use super::auth::SimklAuthRepository;
use super::models::{SimklAnimeIdPreference, SimklLibraryEntry, SimklSyncSnapshot};
use super::mutations::{
    SimklMutationReceipt, SimklMutationService, SimklRewatchStatus, receipt_result, to_simkl_media,
};
use super::projections::resolve_anime_episode_for_simkl;
use super::rewatch::{
    QUESTION_SHOW_TIMEOUT, RewatchConsent, SESSION_READ_DELAYS_MS, StoppedPlayback,
    history_rewatch_was_recorded, should_ask_to_start_rewatch, should_record_rewatch_on_mark,
    should_record_rewatch_on_stop,
};
use super::rewatch_runs::{
    active_rewatch_session_id, active_rewatch_session_id_for_removal, flat_anime_write_holds,
    rewatch_session_ended, rewatch_session_holds,
};
use super::sync::{SimklApiSyncRemote, SimklSyncRemote};
use super::sync_repository::{SimklRefreshOrigin, SimklSyncRepository};
use crate::completion::{completion_threshold_percent, playback_had_session};
use crate::tracking::SimklRewatchMode;
use crate::tracking_media::{
    TrackingHistoryItem, TrackingMediaKind, TrackingMediaReference, TrackingMutationResult,
    TrackingRefreshIntent, TrackingScrobbleAction, TrackingScrobbleEvent,
};

/// The tracking settings a write reads (`TrackingSettingsRepository`).
#[derive(Debug, Clone, Copy, Default)]
pub struct SimklTrackerSettings {
    pub anime_id_preference: SimklAnimeIdPreference,
    pub rewatch_mode: SimklRewatchMode,
    pub watched_threshold_percent: i32,
}

/// Work nobody waits for: a refresh, or the read of the sessions after a write.
pub type SimklTask = Pin<Box<dyn Future<Output = ()> + Send>>;

pub struct SimklTrackerParts<E: SimklHttpEngine> {
    pub api: Arc<SimklApiClient<E>>,
    pub sync: Arc<SimklSyncRepository<SimklApiSyncRemote<E>>>,
    pub auth: Arc<SimklAuthRepository>,
    pub consent: Arc<RewatchConsent>,
    pub settings: Arc<dyn Fn() -> SimklTrackerSettings + Send + Sync>,
    pub now: SimklNowFn,
    pub sleep: SimklSleepFn,
    /// Runs a task in the background (`scope.launch`).
    pub spawn: Arc<dyn Fn(SimklTask) + Send + Sync>,
}

/// `SimklMutationRepository` for one account database.
pub struct SimklTracker<E: SimklHttpEngine> {
    parts: SimklTrackerParts<E>,
    remote: SimklApiSyncRemote<E>,
}

impl<E: SimklHttpEngine + 'static> SimklTracker<E> {
    pub fn new(parts: SimklTrackerParts<E>) -> Arc<Self> {
        Arc::new(Self {
            remote: SimklApiSyncRemote::new(Arc::clone(&parts.api)),
            parts,
        })
    }

    pub fn consent(&self) -> &Arc<RewatchConsent> {
        &self.parts.consent
    }

    fn service(&self) -> SimklMutationService<E> {
        SimklMutationService::new(Arc::clone(&self.parts.api))
    }

    fn refresh_later(&self, origin: SimklRefreshOrigin) {
        let sync = Arc::clone(&self.parts.sync);
        (self.parts.spawn)(Box::pin(async move {
            sync.refresh(TrackingRefreshIntent::Invalidated, origin).await;
        }));
    }

    /// `onMutationCommitted`: the receipt goes into the snapshot; a write Simkl may have expanded
    /// starts a sync.
    async fn commit(&self, receipt: Option<SimklMutationReceipt>) -> TrackingMutationResult {
        let Some(receipt) = receipt else {
            return TrackingMutationResult::default();
        };
        self.parts.sync.commit_mutation(&receipt).await;
        if receipt.requires_reconciliation {
            self.refresh_later(SimklRefreshOrigin::Mutation);
        }
        receipt_result(Some(&receipt))
    }

    /// `addToHistory`: the manual marks. A mark of something the account has already watched travels
    /// as a rewatch while the mode and the plan allow it, pinned to the run the account holds; Simkl
    /// records a plain add of it as nothing at all.
    pub async fn add_to_history(
        self: &Arc<Self>,
        items: Vec<TrackingHistoryItem>,
    ) -> Result<TrackingMutationResult, String> {
        let snapshot = self.parts.sync.snapshot();
        let settings = (self.parts.settings)();
        let preference = settings.anime_id_preference;
        let account_type = self.parts.auth.account_type();
        let mut groups: IndexMap<String, Vec<TrackingHistoryItem>> = IndexMap::new();
        for item in items {
            let catalogue = snapshot.enrich_media_reference(&item.media);
            let media = resolve_anime_episode_for_simkl(&catalogue);
            let is_repeat = snapshot.prior_watch_for_mark(&catalogue, &media).was_watched
                || snapshot.mark_continues_running_rewatch(&media, preference);
            let is_rewatch = should_record_rewatch_on_mark(
                settings.rewatch_mode,
                account_type.as_deref(),
                is_repeat,
                item.is_rewatch,
            );
            let rewatch_id = is_rewatch
                .then(|| {
                    active_rewatch_session_id(
                        &snapshot.rewatch_sessions,
                        &media,
                        &snapshot.entries,
                        preference,
                    )
                })
                .flatten();
            groups
                .entry(media.stable_key())
                .or_default()
                .push(TrackingHistoryItem {
                    media,
                    is_rewatch,
                    rewatch_id,
                    ..item
                });
        }
        // One show entry carries one answer: a group with a first watch travels as first watches.
        for group in groups.values_mut() {
            if !group.iter().all(|item| item.is_rewatch) {
                for item in group {
                    item.is_rewatch = false;
                    item.rewatch_id = None;
                }
            }
        }
        let writes: Vec<TrackingHistoryItem> = groups.into_values().flatten().collect();
        let receipt = self
            .service()
            .add_to_history(&writes)
            .await
            .map_err(|error| error.to_string())?;
        let result = self.commit(receipt).await;
        let recorded = result.is_complete()
            && result.resolutions.iter().any(|resolution| {
                history_rewatch_was_recorded(resolution.rewatch_status.as_deref(), result.added_count)
            });
        if recorded && let Some(target) = writes.into_iter().find(|item| item.is_rewatch) {
            self.read_back_mark(&snapshot, target, preference);
        }
        Ok(result)
    }

    /// Reads the sessions back until they hold the episode `target` wrote, or its session ended.
    fn read_back_mark(
        self: &Arc<Self>,
        snapshot: &SimklSyncSnapshot,
        target: TrackingHistoryItem,
        preference: SimklAnimeIdPreference,
    ) {
        let TrackingHistoryItem {
            media, rewatch_id, ..
        } = target;
        let Some(episode) = media.episode.clone() else {
            return;
        };
        let non_blank = |id: String| (!id.trim().is_empty()).then_some(id);
        let session_content_id = rewatch_id.and_then(|id| {
            snapshot
                .rewatch_sessions
                .iter()
                .find(|session| session.rewatch_id == Some(id) && session.is_running_rewatch_session())?
                .media()?
                .canonical_content_id(preference)
        });
        let Some(content_id) = session_content_id
            .and_then(non_blank)
            .or_else(|| {
                to_simkl_media(&media)
                    .canonical_content_id(preference)
                    .and_then(non_blank)
            })
            .or_else(|| {
                media
                    .catalog
                    .as_ref()
                    .and_then(|catalog| non_blank(catalog.content_id.clone()))
            })
        else {
            return;
        };
        let written_flat = media.kind == TrackingMediaKind::Anime && episode.season.is_none();
        self.read_sessions_back(move |sessions| {
            let holds = if written_flat {
                flat_anime_write_holds(sessions, &media, episode.number)
            } else {
                rewatch_session_holds(
                    sessions,
                    &content_id,
                    media.kind,
                    episode.season,
                    episode.number,
                    preference,
                )
            };
            holds || rewatch_id.is_some_and(|id| rewatch_session_ended(sessions, id))
        });
    }

    /// `removeFromHistory`.
    pub async fn remove_from_history(
        &self,
        items: &[TrackingMediaReference],
    ) -> Result<TrackingMutationResult, String> {
        let receipt = self
            .service()
            .remove_from_history(items)
            .await
            .map_err(|error| error.to_string())?;
        Ok(self.commit(receipt).await)
    }

    /// `removeRewatchFromHistory`: one viewing leaves the running session that holds it. `None`
    /// without such a session, and then nothing is sent.
    pub async fn remove_rewatch_from_history(
        &self,
        media: &TrackingMediaReference,
    ) -> Result<Option<TrackingMutationResult>, String> {
        let snapshot = self.parts.sync.snapshot();
        let enriched = snapshot.enrich_media_reference(media);
        let resolved = resolve_anime_episode_for_simkl(&enriched);
        let Some(episode) = &enriched.episode else {
            return Ok(None);
        };
        let Some(rewatch_id) = active_rewatch_session_id_for_removal(
            &snapshot.rewatch_sessions,
            &enriched,
            episode.season,
            episode.number,
            resolved.episode.as_ref().map(|episode| episode.number),
            &snapshot.entries,
            (self.parts.settings)().anime_id_preference,
        ) else {
            return Ok(None);
        };
        let receipt = self
            .service()
            .remove_rewatch_from_history(&[resolved], rewatch_id)
            .await
            .map_err(|error| error.to_string())?;
        Ok(Some(self.commit(receipt).await))
    }

    /// `closeRunningRewatchSession`: drops the run of an item. `false` when the account holds no
    /// session for it or the write did not land, so the caller leaves the card alone.
    pub async fn close_running_rewatch_session(self: &Arc<Self>, media: &TrackingMediaReference) -> bool {
        let snapshot = self.parts.sync.snapshot();
        let preference = (self.parts.settings)().anime_id_preference;
        let Some(session_id) = active_rewatch_session_id(&snapshot.rewatch_sessions, media, &[], preference)
        else {
            return false;
        };
        let closed = match self.service().close_rewatch_session(media, session_id).await {
            Ok(()) => true,
            Err(error) => {
                log::warn!("Failed to close the Simkl rewatch session: {error}");
                false
            }
        };
        if closed {
            // The run leaves the row at once; the read below brings what the account reports.
            self.parts.sync.drop_rewatch_session(session_id).await;
        }
        self.read_sessions_back(move |sessions| {
            !sessions
                .iter()
                .any(|session| session.rewatch_id == Some(session_id) && session.is_running_rewatch_session())
        });
        closed
    }

    /// `preparePlayback`: asks whether a playback of something finished starts a rewatch, and
    /// returns once the question is answered. At once when there is nothing to ask.
    pub async fn prepare_playback(&self, media: &TrackingMediaReference, progress_percent: f64) {
        if !self.parts.auth.is_authenticated() {
            return;
        }
        let snapshot = self.parts.sync.snapshot();
        let settings = (self.parts.settings)();
        let enriched = snapshot.enrich_media_reference(media);
        let resolved = resolve_anime_episode_for_simkl(&enriched);
        let running = active_rewatch_session_id(
            &snapshot.rewatch_sessions,
            &resolved,
            &snapshot.entries,
            settings.anime_id_preference,
        );
        if running.is_some() {
            self.parts.consent.release_grant(&resolved);
            return;
        }
        if should_ask_to_start_rewatch(
            settings.rewatch_mode,
            self.parts.auth.account_type().as_deref(),
            snapshot.prior_watch_for_mark(&enriched, &resolved),
            (self.parts.now)(),
            progress_percent,
        ) {
            self.parts
                .consent
                .ask_and_await(&resolved, QUESTION_SHOW_TIMEOUT)
                .await;
        }
    }

    /// `scrobble`. A stop goes out as it is, with the completion threshold the account judges it by.
    pub async fn scrobble(
        &self,
        action: TrackingScrobbleAction,
        event: TrackingScrobbleEvent,
    ) -> Result<(), String> {
        let snapshot = self.parts.sync.snapshot();
        let settings = (self.parts.settings)();
        let media = resolve_anime_episode_for_simkl(&snapshot.enrich_media_reference(&event.media));
        let consent = &self.parts.consent;
        let threshold =
            completion_threshold_percent(settings.watched_threshold_percent, event.content_end_percent);
        let has_running_session = active_rewatch_session_id(
            &snapshot.rewatch_sessions,
            &media,
            &snapshot.entries,
            settings.anime_id_preference,
        )
        .is_some();
        if has_running_session {
            // The answer was for the run it opened.
            consent.release_grant(&media);
        }
        let record_rewatch = should_record_rewatch_on_stop(
            settings.rewatch_mode,
            self.parts.auth.account_type().as_deref(),
            &StoppedPlayback {
                action,
                progress_percent: event.progress_percent,
                completion_threshold_percent: f64::from(threshold),
                has_running_session,
                consented: consent.granted_for(&media),
                has_playback_session: playback_had_session(
                    event.has_playback_session,
                    event.start_progress_percent,
                    f64::from(threshold),
                ),
            },
        );
        let event = TrackingScrobbleEvent { media, ..event };
        let result = self
            .service()
            .scrobble(action, &event, record_rewatch, threshold)
            .await
            .map_err(|error| error.to_string())?;
        if action != TrackingScrobbleAction::Start {
            self.parts.sync.commit_scrobble(&result).await;
        }
        if record_rewatch || result.rewatch_status.is_some() {
            log::info!(
                "Simkl rewatch action={} status={:?} rewatching={}",
                action.wire_value(),
                result.rewatch_status,
                result.rewatch_id.is_some()
            );
        }
        if result.rewatch_status == Some(SimklRewatchStatus::ProRequired) {
            self.parts.auth.mark_plan_as_free();
        }
        if action == TrackingScrobbleAction::Stop {
            consent.clear_dismissal(&event.media);
            if result.rewatch_id.is_some() {
                // A film session is never read, so this is the only release its answer gets. A show
                // keeps it until a running session is seen.
                if event.media.kind == TrackingMediaKind::Movie {
                    consent.release_grant(&event.media);
                }
                self.refresh_later(SimklRefreshOrigin::Unknown);
            }
        }
        Ok(())
    }

    /// `refreshRewatchSessions`: reads the sessions back until `settled`, because Simkl publishes a
    /// change some time after the write, and stores the last read.
    fn read_sessions_back(
        self: &Arc<Self>,
        settled: impl Fn(&[SimklLibraryEntry]) -> bool + Send + Sync + 'static,
    ) {
        let tracker = Arc::clone(self);
        let profile_id = self.parts.sync.profile_id();
        (self.parts.spawn)(Box::pin(async move {
            let date_from = tracker.parts.sync.snapshot().watermark;
            let (read, is_settled) = tracker
                .read_until_settled(profile_id, date_from.as_deref(), &settled)
                .await;
            // The token follows the active profile, so a read after a switch is of another account.
            if tracker.parts.sync.profile_id() != profile_id {
                return;
            }
            let Some(sessions) = read else {
                return;
            };
            if !is_settled {
                log::warn!("Simkl did not report the session change the write asked for");
            }
            tracker.parts.sync.adopt_rewatch_sessions(&sessions).await;
        }));
    }

    /// `readRewatchSessionsUntilSettled`: the changed items after each delay, then once every item.
    async fn read_until_settled(
        &self,
        profile_id: i32,
        date_from: Option<&str>,
        settled: &(dyn Fn(&[SimklLibraryEntry]) -> bool + Send + Sync),
    ) -> (Option<Vec<SimklLibraryEntry>>, bool) {
        let delayed = SESSION_READ_DELAYS_MS
            .into_iter()
            .map(|delay| (Some(delay), date_from));
        let whole = date_from.is_some().then_some((None, None));
        let mut last = None;
        for (delay, date_from) in delayed.chain(whole) {
            if let Some(delay) = delay {
                (self.parts.sleep)(delay).await;
            }
            if self.parts.sync.profile_id() != profile_id {
                return (None, false);
            }
            match self.remote.fetch_rewatch_sessions(date_from).await {
                Ok(sessions) if settled(&sessions) => return (Some(sessions), true),
                Ok(sessions) => last = Some(sessions),
                Err(error) => log::warn!("Could not read the rewatch sessions back: {error}"),
            }
        }
        (last, false)
    }
}

#[cfg(test)]
#[path = "tracker_tests.rs"]
mod tests;
