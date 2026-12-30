//! `MdbListScrobbleService.kt` and `MdbListHistoryService.kt` at `upstream/Dev` @ `7ecfd69ec`:
//! the scrobble, playback clear and watched-history writes, each a mutation of the snapshot under
//! the sync lock.
//!
//! A failed write marks its buckets stale; where upstream then calls `refreshAsync(INVALIDATED)`,
//! the error carries `true` and the shell starts that refresh.

use super::auth::MdbListAuthScope;
use super::http::{MdbListError, MdbListHttpEngine};
use super::projection::to_mdblist_ids;
use super::sync::{
    MdbListItemType, MdbListSyncBucket, flag, instant_string, normalize_media, response_element, text,
};
use super::sync_repository::MdbListSyncRepository;
use super::writes::{
    MdbListHistoryChange, MdbListMutationTarget, MdbListScrobbleReceipt, apply_scrobble,
    decode_history_receipt, decode_scrobble_receipt, history_payload, mutation_target,
};
use crate::completion::{MIN_PROGRESS_QUERY_KEY, completion_threshold_percent, playback_had_session};
use crate::tracking_media::{
    TrackingHistoryItem, TrackingMutationResult, TrackingScrobbleAction, TrackingScrobbleEvent,
};
use crate::trakt_sync::history::should_sync_to_trakt_history;
use crate::watched::WatchedItem;
use indexmap::IndexMap;
use std::collections::{BTreeSet, HashSet};
use std::sync::atomic::{AtomicI64, Ordering};

/// A failed write, and whether its stale buckets are to be refreshed.
pub type MdbListWriteError = (MdbListError, bool);

/// `MdbListHistoryService.BATCH_SIZE`.
const HISTORY_BATCH_SIZE: usize = 100;

/// `MDBLIST_SCROBBLE_APP_NAME`: the name every upstream client sends, the desktop app included.
pub const SCROBBLE_APP_NAME: &str = "NuvioMobile";

/// `MdbListTrackingWrites.scrobble`: which events go to MDBList, and the completion threshold each
/// one carries.
#[derive(Default)]
pub struct MdbListScrobbleGate {
    last_completed_playback_id: AtomicI64,
}

impl MdbListScrobbleGate {
    /// The threshold of the call, or `None` when nothing is sent: a playback that began past the
    /// threshold was counted before, and one playback completes once.
    pub fn threshold(
        &self,
        action: TrackingScrobbleAction,
        event: &TrackingScrobbleEvent,
        user_threshold_percent: i32,
    ) -> Option<i32> {
        let threshold = completion_threshold_percent(user_threshold_percent, event.content_end_percent);
        if event.sessionless
            && !playback_had_session(
                event.has_playback_session,
                event.start_progress_percent,
                f64::from(threshold),
            )
        {
            return None;
        }
        if completes_playback(action, event, threshold)
            && event.playback_id == self.last_completed_playback_id.load(Ordering::SeqCst)
        {
            return None;
        }
        Some(threshold)
    }

    /// Records the completion a sent event reported.
    pub fn sent(&self, action: TrackingScrobbleAction, event: &TrackingScrobbleEvent, threshold: i32) {
        if completes_playback(action, event, threshold) {
            self.last_completed_playback_id
                .store(event.playback_id, Ordering::SeqCst);
        }
    }
}

fn completes_playback(action: TrackingScrobbleAction, event: &TrackingScrobbleEvent, threshold: i32) -> bool {
    action == TrackingScrobbleAction::Stop
        && event.progress_percent >= f64::from(threshold)
        && event.playback_id != 0
}

/// `MdbListScrobbleService.scrobble`: the v2 endpoints, where a pause never records a watch, a stop
/// does from `min_progress` up, and a repeated stop answers 409: that one is the watch MDBList
/// already recorded.
pub async fn scrobble<E: MdbListHttpEngine>(
    sync: &MdbListSyncRepository<E>,
    scope: MdbListAuthScope,
    action: TrackingScrobbleAction,
    event: &TrackingScrobbleEvent,
    completion_threshold_percent: i32,
    app_version: &str,
    now_epoch_ms: i64,
) -> Result<(), MdbListWriteError> {
    if !event.progress_percent.is_finite() || to_mdblist_ids(&event.media.ids).is_none() {
        return Ok(());
    }
    let buckets = BTreeSet::from([MdbListSyncBucket::Watched, MdbListSyncBucket::Playback]);
    sync.write(scope, &buckets, |snapshot| async move {
        let Some(target) = mutation_target(&snapshot, &event.media) else {
            return Ok(((*snapshot).clone(), ()));
        };
        if target.kind == MdbListItemType::Show || !target.scrobble_coordinates_resolved {
            return Ok(((*snapshot).clone(), ()));
        }
        let progress = event.progress_percent.clamp(0.0, 100.0);
        let mut body = target.scrobble_body(Some(progress));
        body["app_name"] = SCROBBLE_APP_NAME.into();
        body["app_version"] = if app_version.trim().is_empty() {
            "dev".into()
        } else {
            app_version.into()
        };
        let response = sync
            .api()
            .post(
                &format!("/v2/scrobble/{}", action.wire_value()),
                body.to_string(),
                scope,
                IndexMap::from([(
                    MIN_PROGRESS_QUERY_KEY.to_string(),
                    completion_threshold_percent.to_string(),
                )]),
            )
            .await;
        let receipt = match response {
            Ok(response) => decode_scrobble_receipt(
                &response,
                &target,
                action,
                now_epoch_ms,
                completion_threshold_percent as f32,
            )?,
            Err(error) if error.status() == Some(409) && action == TrackingScrobbleAction::Stop => {
                MdbListScrobbleReceipt {
                    target,
                    action,
                    progress: progress as f32,
                    timestamp: instant_string(now_epoch_ms),
                    playback_id: None,
                    completion_percent: completion_threshold_percent as f32,
                    server_action: Some("scrobble".into()),
                }
            }
            Err(error) => return Err(error),
        };
        Ok((apply_scrobble(&snapshot, &receipt)?, ()))
    })
    .await
}

/// `MdbListScrobbleService.clear`: removes the matching playback sessions (404 counts as removed).
pub async fn clear_playback<E: MdbListHttpEngine>(
    sync: &MdbListSyncRepository<E>,
    scope: MdbListAuthScope,
    content_id: &str,
    season: Option<i32>,
    episode: Option<i32>,
) -> Result<(), MdbListWriteError> {
    let _ = sync.ensure_loaded().await;
    let sessions: Vec<_> = sync
        .current_snapshot()
        .map(|snapshot| snapshot.playback.clone())
        .unwrap_or_default()
        .into_iter()
        .filter(|session| {
            session.media.ids.aliases().contains(content_id)
                && (season.is_none()
                    || episode.is_none()
                    || (session.season == season && session.episode == episode))
        })
        .collect();
    let buckets = BTreeSet::from([MdbListSyncBucket::Playback]);
    for session in sessions {
        sync.write(scope, &buckets, |snapshot| async move {
            let target =
                MdbListMutationTarget::new(session.kind, session.media, session.season, session.episode);
            let response = sync
                .api()
                .post(
                    "/scrobble/clear",
                    target.scrobble_body(None).to_string(),
                    scope,
                    IndexMap::new(),
                )
                .await;
            match response {
                Ok(response) => {
                    let element = response_element(&response.body)?;
                    let body = element.as_object().ok_or(MdbListError::Decoding)?;
                    if text(body, &["action"]).as_deref() != Some("clear") || flag(body, "deleted").is_none()
                    {
                        return Err(MdbListError::Decoding);
                    }
                }
                Err(error) if error.status() == Some(404) => {}
                Err(error) => return Err(error),
            }
            let mut next = (*snapshot).clone();
            next.playback.retain(|record| !target.matches_playback(record));
            Ok((next, ()))
        })
        .await?;
    }
    Ok(())
}

/// What may travel to MDBList as a watched mark: films and episodes. The mark that says a whole series
/// is finished belongs to this app. Upstream sends it too, and once a single episode is taken off, it
/// asks MDBList to forget them all.
pub fn history_items(items: &[WatchedItem]) -> Vec<WatchedItem> {
    let own = |item: &&WatchedItem| should_sync_to_trakt_history(item);
    items.iter().filter(own).cloned().collect()
}

/// `MdbListHistoryService.change` (`add` / `remove`): batches of 100 on the known coordinates. A whole
/// series is never removed, whoever asks for it.
pub async fn change_history<E: MdbListHttpEngine>(
    sync: &MdbListSyncRepository<E>,
    scope: MdbListAuthScope,
    items: Vec<TrackingHistoryItem>,
    remove: bool,
    now: &(dyn Fn() -> i64 + Send + Sync),
) -> Result<TrackingMutationResult, MdbListWriteError> {
    let total = items.len();
    let resolvable: Vec<TrackingHistoryItem> = items
        .into_iter()
        .filter(|item| to_mdblist_ids(&item.media.ids).is_some())
        .collect();
    let mut failed = total - resolvable.len();
    let buckets = BTreeSet::from([MdbListSyncBucket::Watched]);
    for batch in resolvable.chunks(HISTORY_BATCH_SIZE) {
        let result = sync
            .write(scope, &buckets, |snapshot| async move {
                let now = now();
                let mapped: Vec<MdbListHistoryChange> = batch
                    .iter()
                    .filter_map(|item| {
                        let target = mutation_target(&snapshot, &item.media)?;
                        (!remove || target.kind != MdbListItemType::Show).then(|| MdbListHistoryChange {
                            target,
                            watched_at: (!remove)
                                .then(|| instant_string(item.watched_at_epoch_ms.unwrap_or(now))),
                        })
                    })
                    .collect();
                let mut seen = HashSet::new();
                let changes: Vec<MdbListHistoryChange> = mapped
                    .iter()
                    .filter(|change| seen.insert(change.target.key()))
                    .cloned()
                    .collect();
                if changes.is_empty() {
                    return Ok((
                        (*snapshot).clone(),
                        TrackingMutationResult {
                            attempted_count: batch.len(),
                            not_found_count: batch.len(),
                            ..TrackingMutationResult::default()
                        },
                    ));
                }
                let query = if remove {
                    IndexMap::new()
                } else {
                    IndexMap::from([("report_added".to_string(), "true".to_string())])
                };
                let response = sync
                    .api()
                    .post(
                        if remove {
                            "/sync/watched/remove"
                        } else {
                            "/sync/watched"
                        },
                        history_payload(&changes),
                        scope,
                        query,
                    )
                    .await?;
                let receipt = decode_history_receipt(&response.body, &changes, remove)?;
                let watched = if remove && receipt.complete {
                    snapshot
                        .watched
                        .iter()
                        .filter(|record| {
                            !changes.iter().any(|change| {
                                change.target.matches_watched(record)
                                    || (change.target.kind == MdbListItemType::Show
                                        && record.kind != MdbListItemType::Movie
                                        && change.target.media.ids.matches(&record.media.ids))
                            })
                        })
                        .cloned()
                        .collect()
                } else {
                    let confirmed_targets: Vec<MdbListMutationTarget> = receipt
                        .confirmed
                        .iter()
                        .map(|record| MdbListMutationTarget {
                            episode_title: record.episode_title.clone(),
                            episode_tmdb_id: record.episode_tmdb_id,
                            episode_tvdb_id: record.episode_tvdb_id,
                            ..MdbListMutationTarget::new(
                                record.kind,
                                record.media.clone(),
                                record.season,
                                record.episode,
                            )
                        })
                        .collect();
                    let mut kept: Vec<_> = snapshot
                        .watched
                        .iter()
                        .filter(|record| {
                            !confirmed_targets
                                .iter()
                                .any(|target| target.matches_watched(record))
                        })
                        .cloned()
                        .collect();
                    kept.extend(receipt.confirmed.iter().cloned());
                    kept
                };
                let mut next = (*snapshot).clone();
                next.watched = watched;
                // MDBList deletes the resume point of an item marked watched.
                if !remove {
                    next.playback
                        .retain(|session| !changes.iter().any(|change| change.target.covers(session)));
                }
                if receipt.needs_snapshot {
                    next.invalidated_buckets.insert(MdbListSyncBucket::Watched);
                }
                if next.playback.len() != snapshot.playback.len() {
                    next.invalidated_buckets.insert(MdbListSyncBucket::Playback);
                }
                Ok((
                    normalize_media(next)?,
                    TrackingMutationResult {
                        attempted_count: batch.len(),
                        not_found_count: (batch.len() - mapped.len() + receipt.not_found_count)
                            .min(batch.len()),
                        ..TrackingMutationResult::default()
                    },
                ))
            })
            .await?;
        failed += result.not_found_count;
    }
    Ok(TrackingMutationResult {
        attempted_count: total,
        not_found_count: failed,
        ..TrackingMutationResult::default()
    })
}

#[cfg(test)]
mod tests {
    use super::super::http::{MdbListHttpMethod, MdbListHttpRequest};
    use super::super::sync::test_support::*;
    use super::super::sync::{MdbListPlayback, MdbListSyncSnapshot};
    use super::super::sync_repository::test_support::SyncHarness;
    use super::*;
    use crate::tracking_media::{TrackingMediaReference, build_tracking_media_reference};
    use serde_json::{Value, json};

    fn movie_media(id: i64) -> TrackingMediaReference {
        build_tracking_media_reference(
            "movie",
            &format!("tt{id}"),
            None,
            Some("Movie"),
            None,
            None,
            None,
            None,
        )
    }

    fn show_media(season: Option<i32>, episode: Option<i32>) -> TrackingMediaReference {
        build_tracking_media_reference("series", "tt1", None, Some("Show 1"), None, season, episode, None)
    }

    fn event(progress: f64) -> TrackingScrobbleEvent {
        TrackingScrobbleEvent::new(movie_media(1), progress)
    }

    fn item(media: TrackingMediaReference) -> TrackingHistoryItem {
        TrackingHistoryItem::new(media, None)
    }

    async fn harness_with(playback: Vec<MdbListPlayback>) -> SyncHarness {
        let harness = SyncHarness::new();
        harness.seed(&MdbListSyncSnapshot {
            watched: Vec::new(),
            playback,
            ..harness.snapshot()
        });
        harness.repository.ensure_loaded().await.unwrap();
        harness
    }

    /// Method, path, query and JSON body of a request.
    type Sent = (&'static str, String, Vec<(String, String)>, Value);

    fn sent(harness: &SyncHarness) -> Vec<Sent> {
        harness
            .http
            .requests()
            .into_iter()
            .map(|request: MdbListHttpRequest| {
                assert_eq!(request.method, MdbListHttpMethod::Post);
                (
                    request.method.as_str(),
                    request.path,
                    request.query.into_iter().collect(),
                    serde_json::from_str(&request.body).unwrap(),
                )
            })
            .collect()
    }

    async fn send(
        harness: &SyncHarness,
        action: TrackingScrobbleAction,
        progress: f64,
        threshold: i32,
    ) -> Result<(), MdbListWriteError> {
        scrobble(
            &harness.repository,
            harness.http.store.scope(),
            action,
            &event(progress),
            threshold,
            "1.2.3",
            harness.http.clock.get(),
        )
        .await
    }

    /// `MdbListTrackingWrites.scrobble`.
    async fn write(
        harness: &SyncHarness,
        gate: &MdbListScrobbleGate,
        action: TrackingScrobbleAction,
        event: &TrackingScrobbleEvent,
        user_threshold: i32,
    ) {
        let Some(threshold) = gate.threshold(action, event, user_threshold) else {
            return;
        };
        scrobble(
            &harness.repository,
            harness.http.store.scope(),
            action,
            event,
            threshold,
            "1.2.3",
            harness.http.clock.get(),
        )
        .await
        .unwrap();
        gate.sent(action, event, threshold);
    }

    fn thresholds(harness: &SyncHarness) -> Vec<String> {
        sent(harness)
            .into_iter()
            .map(|(_, _, query, _)| {
                assert_eq!(query[0].0, "min_progress");
                query[0].1.clone()
            })
            .collect()
    }

    #[tokio::test]
    async fn scrobbles_go_to_the_v2_endpoints_with_the_app_and_the_threshold() {
        for (action, body, watched, playback_rows) in [
            (
                TrackingScrobbleAction::Start,
                r#"{"action":"start","progress":45}"#,
                0,
                0,
            ),
            (
                TrackingScrobbleAction::Pause,
                r#"{"action":"pause","progress":45}"#,
                0,
                1,
            ),
            (
                TrackingScrobbleAction::Stop,
                r#"{"action":"scrobble","progress":45}"#,
                1,
                0,
            ),
        ] {
            let harness = harness_with(vec![playback(40.0, TEST_TIME)]).await;
            harness.http.reply(200, body);

            send(&harness, action, 45.678, 80).await.unwrap();

            assert_eq!(
                sent(&harness),
                vec![(
                    "POST",
                    format!("/v2/scrobble/{}", action.wire_value()),
                    vec![("min_progress".to_string(), "80".to_string())],
                    json!({
                        "movie": {"ids": {"imdb": "tt1", "tmdb": 1}},
                        "progress": 45.67,
                        "app_name": "NuvioMobile",
                        "app_version": "1.2.3",
                    }),
                )]
            );
            let snapshot = harness.repository.current_snapshot().unwrap();
            assert_eq!(snapshot.watched.len(), watched, "{action:?}");
            assert_eq!(snapshot.playback.len(), playback_rows, "{action:?}");
        }
    }

    #[tokio::test]
    async fn a_stop_below_the_threshold_stays_paused_progress() {
        let harness = harness_with(Vec::new()).await;
        harness.http.reply(
            200,
            r#"{"id":7,"action":"pause","progress":85,"paused_at":"2026-09-06T01:00:00Z"}"#,
        );

        send(&harness, TrackingScrobbleAction::Stop, 85.0, 90)
            .await
            .unwrap();

        assert_eq!(thresholds(&harness), ["90"]);
        let snapshot = harness.repository.current_snapshot().unwrap();
        assert!(snapshot.watched.is_empty());
        assert_eq!(snapshot.playback[0].progress, 85.0);
        let projection = harness.repository.current_projection();
        assert!(projection.progress[0].is_resumable());
    }

    #[tokio::test]
    async fn the_users_threshold_or_an_earlier_credits_marker_is_sent() {
        let harness = harness_with(Vec::new()).await;
        let gate = MdbListScrobbleGate::default();
        harness.http.reply(200, r#"{"action":"pause","progress":92}"#);
        write(&harness, &gate, TrackingScrobbleAction::Stop, &event(92.0), 95).await;
        harness.http.reply(200, r#"{"action":"scrobble","progress":92}"#);
        let credits = TrackingScrobbleEvent {
            content_end_percent: Some(91.6),
            ..event(92.0)
        };
        write(&harness, &gate, TrackingScrobbleAction::Stop, &credits, 95).await;

        assert_eq!(thresholds(&harness), ["95", "91"]);
        assert_eq!(harness.repository.current_snapshot().unwrap().watched.len(), 1);
    }

    #[tokio::test]
    async fn a_sessionless_playback_is_sent_only_when_it_resumed_below_the_threshold() {
        let harness = harness_with(Vec::new()).await;
        let gate = MdbListScrobbleGate::default();
        let tail = |start_progress_percent, content_end_percent| TrackingScrobbleEvent {
            sessionless: true,
            start_progress_percent,
            content_end_percent,
            ..event(100.0)
        };
        write(
            &harness,
            &gate,
            TrackingScrobbleAction::Stop,
            &tail(Some(85.0), None),
            80,
        )
        .await;
        write(
            &harness,
            &gate,
            TrackingScrobbleAction::Stop,
            &tail(None, None),
            80,
        )
        .await;
        assert!(sent(&harness).is_empty());

        harness.http.reply(200, r#"{"action":"scrobble","progress":100}"#);
        write(
            &harness,
            &gate,
            TrackingScrobbleAction::Stop,
            &tail(Some(86.0), Some(94.0)),
            80,
        )
        .await;
        assert_eq!(thresholds(&harness), ["94"]);
    }

    #[tokio::test]
    async fn one_playback_completes_once_and_the_next_one_again() {
        let harness = harness_with(Vec::new()).await;
        let gate = MdbListScrobbleGate::default();
        let playback = |playback_id| TrackingScrobbleEvent {
            has_playback_session: true,
            playback_id,
            ..event(96.0)
        };
        harness.http.reply(200, r#"{"action":"scrobble","progress":96}"#);
        write(&harness, &gate, TrackingScrobbleAction::Stop, &playback(5), 80).await;
        write(&harness, &gate, TrackingScrobbleAction::Stop, &playback(5), 80).await;
        assert_eq!(sent(&harness).len(), 1);
        harness.http.reply(200, r#"{"action":"scrobble","progress":96}"#);
        write(&harness, &gate, TrackingScrobbleAction::Stop, &playback(6), 80).await;
        assert_eq!(sent(&harness).len(), 2);
        // A pause at the same place is no completion.
        harness.http.reply(200, r#"{"action":"pause","progress":96}"#);
        write(&harness, &gate, TrackingScrobbleAction::Pause, &playback(6), 80).await;
        assert_eq!(sent(&harness).len(), 3);
    }

    async fn history(harness: &SyncHarness, items: Vec<TrackingHistoryItem>, remove: bool) {
        change_history(
            &harness.repository,
            harness.http.store.scope(),
            items,
            remove,
            &|| 1_788_652_800_000,
        )
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn conflict_on_a_repeated_stop_counts_as_the_recorded_watch() {
        let harness = harness_with(vec![playback(40.0, TEST_TIME)]).await;
        harness.http.reply(409, r#"{"error":"Item already scrobbled"}"#);

        send(&harness, TrackingScrobbleAction::Stop, 95.0, 80)
            .await
            .unwrap();

        let snapshot = harness.repository.current_snapshot().unwrap();
        assert_eq!(snapshot.watched.len(), 1);
        assert!(snapshot.playback.is_empty());
        assert!(snapshot.invalidated_buckets.is_empty());
        assert_eq!(sent(&harness).len(), 1);
    }

    #[tokio::test]
    async fn conflict_on_a_pause_is_still_an_error() {
        let harness = harness_with(Vec::new()).await;
        harness.http.reply(409, r#"{"error":"conflict"}"#);

        let (error, refresh) = send(&harness, TrackingScrobbleAction::Pause, 95.0, 80)
            .await
            .unwrap_err();

        assert_eq!(error.status(), Some(409));
        assert!(refresh);
        assert!(harness.repository.current_snapshot().unwrap().watched.is_empty());
    }

    #[tokio::test]
    async fn marking_watched_drops_the_paused_playback_it_covers() {
        let other = MdbListPlayback {
            id: Some(8),
            media: movie(2).media,
            ..playback(40.0, TEST_TIME)
        };
        let harness = harness_with(vec![playback(40.0, TEST_TIME), other]).await;
        harness.http.reply(200, r#"{"updated":{"movies":1}}"#);
        harness
            .http
            .reply(200, r#"{"deleted":{"movies":1},"not_found":{}}"#);

        history(&harness, vec![item(movie_media(1))], false).await;
        history(&harness, vec![item(movie_media(1))], true).await;

        let snapshot = harness.repository.current_snapshot().unwrap();
        assert_eq!(
            snapshot
                .playback
                .iter()
                .map(|session| session.id)
                .collect::<Vec<_>>(),
            vec![Some(8)]
        );
        assert!(
            snapshot
                .invalidated_buckets
                .contains(&MdbListSyncBucket::Playback)
        );
        // Only the two history writes go out: the resume point is not cleared by a request.
        assert_eq!(
            sent(&harness),
            vec![
                (
                    "POST",
                    "/sync/watched".to_string(),
                    vec![("report_added".to_string(), "true".to_string())],
                    json!({"movies": [{"ids": {"imdb": "tt1", "tmdb": 1}, "watched_at": "2026-09-06T00:00:00Z"}]}),
                ),
                (
                    "POST",
                    "/sync/watched/remove".to_string(),
                    Vec::new(),
                    json!({"movies": [{"ids": {"imdb": "tt1", "tmdb": 1}}]}),
                ),
            ]
        );
    }

    #[tokio::test]
    async fn marking_a_show_watched_drops_the_paused_playback_of_its_episodes() {
        let harness = harness_with(vec![MdbListPlayback {
            kind: MdbListItemType::Episode,
            season: Some(1),
            episode: Some(2),
            ..playback(40.0, TEST_TIME)
        }])
        .await;
        harness.http.reply(200, r#"{"updated":{"shows":1}}"#);

        history(&harness, vec![item(show_media(None, None))], false).await;

        assert!(harness.repository.current_snapshot().unwrap().playback.is_empty());
    }

    #[tokio::test]
    async fn removing_history_keeps_paused_playback() {
        let harness = harness_with(vec![playback(40.0, TEST_TIME)]).await;
        harness
            .http
            .reply(200, r#"{"deleted":{"movies":1},"not_found":{}}"#);

        history(&harness, vec![item(movie_media(1))], true).await;

        let snapshot = harness.repository.current_snapshot().unwrap();
        assert_eq!(snapshot.playback.len(), 1);
        assert!(snapshot.invalidated_buckets.is_empty());
        assert_eq!(sent(&harness)[0].1, "/sync/watched/remove");
    }

    /// GAW-01 (`docs/archive/audits/2026-12-23-account-writes.md`). Taking one episode off a finished
    /// series also takes the mark of the series off, and `watched.rs` sends both here.
    #[tokio::test]
    async fn one_unmarked_episode_leaves_the_rest_of_its_series_on_mdblist() {
        let harness = SyncHarness::new();
        harness.seed(&MdbListSyncSnapshot {
            watched: (1..=3).map(|number| episode(1, number, TEST_TIME)).collect(),
            ..harness.snapshot()
        });
        harness.repository.ensure_loaded().await.unwrap();
        for (marked, counts) in [
            (show_media(Some(1), Some(3)), r#"{"deleted":{"episodes":1}}"#),
            // `reconcile_series`: the series is no longer finished.
            (show_media(None, None), r#"{"deleted":{"shows":1}}"#),
        ] {
            harness.http.reply(200, counts);
            let _ = change_history(
                &harness.repository,
                harness.http.store.scope(),
                vec![item(marked)],
                true,
                &|| 0,
            )
            .await;
        }

        let whole_shows: Vec<Value> = sent(&harness)
            .into_iter()
            .filter(|(_, path, ..)| path == "/sync/watched/remove")
            .flat_map(|(.., body)| body["shows"].as_array().cloned().unwrap_or_default())
            .filter(|show| show.get("seasons").is_none())
            .collect();
        let kept = harness.repository.current_snapshot().unwrap().watched.len();
        // Nothing asks MDBList to forget the series, and the other two episodes stay watched.
        assert_eq!((whole_shows, kept), (Vec::new(), 2));
    }

    #[test]
    fn only_films_and_episodes_travel_as_marks() {
        let mark = |kind, season, episode| WatchedItem::new("tt1", kind, "Title", season, episode);
        let items = [
            mark("movie", None, None),
            mark("series", Some(1), Some(2)),
            mark("series", None, None),
            mark("anime", None, None),
        ];
        assert_eq!(history_items(&items), items[..2]);
    }

    #[test]
    fn an_episode_covers_the_playback_with_its_ids_or_its_number() {
        let media = movie(1).media;
        let session = MdbListPlayback {
            kind: MdbListItemType::Episode,
            season: Some(1),
            episode: Some(12),
            episode_tmdb_id: Some(500),
            ..playback(40.0, TEST_TIME)
        };
        let episode = |season, number, tmdb| MdbListMutationTarget {
            episode_tmdb_id: tmdb,
            ..MdbListMutationTarget::new(
                MdbListItemType::Episode,
                media.clone(),
                Some(season),
                Some(number),
            )
        };
        assert!(episode(1, 12, None).covers(&session));
        assert!(episode(2, 1, Some(500)).covers(&session));
        assert!(!episode(2, 1, None).covers(&session));
        let season = |season| MdbListMutationTarget::new(MdbListItemType::Show, media.clone(), season, None);
        assert!(season(None).covers(&session));
        assert!(season(Some(1)).covers(&session));
        assert!(!season(Some(2)).covers(&session));
        assert!(!season(None).covers(&playback(40.0, TEST_TIME)));
    }

    #[tokio::test]
    async fn clearing_playback_posts_only_the_clear_of_the_matching_session() {
        let harness = harness_with(vec![playback(40.0, TEST_TIME)]).await;
        harness.http.reply(200, r#"{"action":"clear","deleted":true}"#);

        clear_playback(&harness.repository, harness.http.store.scope(), "tt1", None, None)
            .await
            .unwrap();
        clear_playback(&harness.repository, harness.http.store.scope(), "tt9", None, None)
            .await
            .unwrap();

        assert!(harness.repository.current_snapshot().unwrap().playback.is_empty());
        assert_eq!(
            sent(&harness),
            vec![(
                "POST",
                "/scrobble/clear".to_string(),
                Vec::new(),
                json!({"movie": {"ids": {"imdb": "tt1", "tmdb": 1}}}),
            )]
        );
    }
}
