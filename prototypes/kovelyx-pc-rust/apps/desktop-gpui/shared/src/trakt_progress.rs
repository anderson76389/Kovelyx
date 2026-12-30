//! `TraktTrackingProgressProvider` (at `upstream/Dev` @ `7ecfd69ec`): the Trakt watch progress
//! Home and the details screen read while Trakt is the effective progress source, projected from
//! the snapshot of `trakt_sync`. The rules live in `nuvio_trackers::trakt_progress`.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use nuvio_trackers::WatchProgressEntry;
use nuvio_trackers::tracking::{TrackingProviderId, WatchProgressSource, effective_watch_progress_source};
use nuvio_trackers::tracking_media::TrackingRefreshIntent;
use nuvio_trackers::trakt_episode_mapping::{AddonEpisodeResolution, EpisodeMappingEntry};
use nuvio_trackers::trakt_ids;
use nuvio_trackers::trakt_progress::{self as rules, TraktRemovals};
use tauri::{AppHandle, Manager};

use crate::api::ApiState;
use crate::auth::Shell;
use crate::trakt_sync::Bound;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn now_ms() -> i64 {
    nuvio_core::release_date::now_epoch_ms()
}

/// `addonEpisodeKey`: profile, show, season and episode.
type EpisodeKey = (i32, String, i32, i32);

/// What the provider keeps beside the snapshot, for one profile.
#[derive(Default)]
struct Inner {
    profile: i32,
    removals: TraktRemovals,
    resolving: HashSet<EpisodeKey>,
}

#[derive(Default)]
pub struct TraktProgress {
    inner: Mutex<Inner>,
}

/// `TrackingProgressSnapshot` with the provider policies `HomeScreen` applies.
pub struct ProviderProgressView {
    pub entries: Vec<WatchProgressEntry>,
    pub hidden: HashSet<String>,
    pub cutoff_epoch_ms: Option<i64>,
    pub has_loaded_remote: bool,
}

/// `effectiveWatchProgressSource` with the stored settings and the Trakt session.
pub fn is_active(api: &ApiState) -> bool {
    let settings = crate::tracking::load_settings(api);
    effective_watch_progress_source(settings.watch_progress_source, |provider| {
        provider == TrackingProviderId::Trakt && crate::trakt::is_connected(api)
    }) == WatchProgressSource::Trakt
}

/// The provider's `changes`: the views that read it update and the watched history follows the
/// extra keys (`TraktWatchedSyncAdapter.observeExtraWatchedKeys`).
pub(crate) fn on_sync_changed(app: &AppHandle) {
    let Some(api) = app.state::<Shell>().active() else {
        return;
    };
    if is_active(&api) {
        crate::watch_progress::on_provider_changed(app, &api);
        crate::watched::spawn_extra_keys_check(app);
    }
}

impl TraktProgress {
    /// The state of `profile`; another profile starts empty (`onProfileChanged`).
    fn state(&self, profile: i32) -> MutexGuard<'_, Inner> {
        let mut inner = lock(&self.inner);
        if inner.profile != profile {
            *inner = Inner {
                profile,
                ..Inner::default()
            };
        }
        inner
    }

    /// `snapshot`: the rows of the current snapshot. The addon numbers of the paused episodes and
    /// of the watched episodes of their shows are looked up in the background.
    pub fn view(&self, app: &AppHandle, api: &Arc<ApiState>) -> ProviderProgressView {
        let profile = api.profile();
        let bound = crate::trakt_sync::bound(app, api);
        let published = bound.sync.published();
        let projection = &published.projection;
        self.resolve_in_background(app, api, &bound, rules::in_progress_episodes(projection));
        let furthest = crate::watch_progress::load_preferences(api, profile).up_next_from_furthest_episode;
        let now = now_ms();
        let entries = rules::provider_entries(
            projection,
            furthest,
            &mut self.state(profile).removals,
            now,
            |content_id, season, episode| {
                known_addon_episode(bound.addon_episodes.known(profile, content_id, season, episode))
            },
        );
        ProviderProgressView {
            entries,
            hidden: projection.dropped_keys().clone(),
            cutoff_epoch_ms: rules::continue_watching_cutoff_epoch_ms(
                crate::tracking::load_settings(api).continue_watching_days_cap,
                now,
            ),
            has_loaded_remote: published.state.has_loaded && published.state.snapshot.is_initialized,
        }
    }

    /// `resolveInBackground` and `TraktWatchedEpisodeMappings.resolveAsync`.
    fn resolve_in_background(
        &self,
        app: &AppHandle,
        api: &Arc<ApiState>,
        bound: &Bound,
        paused: Vec<&WatchProgressEntry>,
    ) {
        if paused.is_empty() {
            return;
        }
        let profile = api.profile();
        let mut shows: Vec<String> = Vec::new();
        let mut pending: Vec<(EpisodeKey, Option<String>)> = Vec::new();
        {
            let mut inner = self.state(profile);
            for entry in paused {
                let (Some(season), Some(episode)) = (entry.season_number, entry.episode_number) else {
                    continue;
                };
                let show = entry.parent_meta_id.trim().to_owned();
                if !shows.contains(&show) {
                    shows.push(show.clone());
                }
                let key = (profile, show, season, episode);
                if bound
                    .addon_episodes
                    .known(profile, &key.1, season, episode)
                    .is_none()
                    && inner.resolving.insert(key.clone())
                {
                    pending.push((key, entry.episode_title.clone()));
                }
            }
        }
        let (app, api) = (app.clone(), Arc::clone(api));
        tauri::async_runtime::spawn(async move {
            let mut changed = false;
            for (key, title) in pending {
                let resolution = crate::trakt_sync::resolve_addon_episode(
                    &app,
                    &api,
                    &key.1,
                    key.2,
                    key.3,
                    title.as_deref(),
                )
                .await;
                changed |= matches!(resolution, AddonEpisodeResolution::Mapped(_));
                app.state::<TraktProgress>().state(profile).resolving.remove(&key);
            }
            if changed {
                on_sync_changed(&app);
            }
            for show in shows {
                crate::trakt_sync::resolve_watched_episodes(&app, &api, &show).await;
            }
        });
    }

    /// `showIdSiblings`: each watched show's other ids (`__ambiguous__` for ids two shows share).
    pub fn show_id_siblings(&self, app: &AppHandle, api: &Arc<ApiState>) -> HashMap<String, HashSet<String>> {
        crate::trakt_sync::bound(app, api)
            .sync
            .projection()
            .show_id_siblings
            .clone()
    }

    /// `isHiddenFromProgress`: a show dropped on Trakt.
    pub fn is_hidden(&self, app: &AppHandle, api: &Arc<ApiState>, content_id: &str) -> bool {
        crate::trakt_sync::bound(app, api)
            .sync
            .projection()
            .is_hidden(content_id)
    }

    /// `applyOptimisticRemoval`: the paused playbacks of the listed rows leave at once; the caller
    /// announces it before the deletes run (`WatchProgressRepository.kt`).
    pub(crate) fn apply_optimistic_removal_of(&self, profile: i32, entries: &[WatchProgressEntry]) {
        self.state(profile).removals.apply(entries, now_ms());
    }

    /// `clearLocalState` from the account wipe.
    pub fn clear_all(&self, app: &AppHandle) {
        *lock(&self.inner) = Inner::default();
        crate::trakt_sync::clear_local_state(app);
    }
}

fn known_addon_episode(resolution: Option<AddonEpisodeResolution>) -> Option<EpisodeMappingEntry> {
    match resolution {
        Some(AddonEpisodeResolution::Mapped(entry)) => Some(entry),
        _ => None,
    }
}

/// `refresh`: `USER_INITIATED` when forced, else at most every five minutes.
pub async fn refresh(app: &AppHandle, api: &Arc<ApiState>, force: bool) {
    crate::trakt_sync::bound(app, api)
        .sync
        .refresh(if force {
            TrackingRefreshIntent::UserInitiated
        } else {
            TrackingRefreshIntent::Automatic
        })
        .await;
}

/// `onActivated`: Trakt became the progress source (or a profile that uses it was opened).
pub(crate) fn on_activated(app: &AppHandle) {
    if let Some(api) = app.state::<Shell>().active() {
        crate::trakt_sync::spawn_refresh(
            &crate::trakt_sync::bound(app, &api).sync,
            TrackingRefreshIntent::Invalidated,
        );
    }
}

/// `refreshAsync(USER_INITIATED)` for a new progress source.
pub fn spawn_forced_refresh(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Some(api) = app.state::<Shell>().active() {
            refresh(&app, &api, true).await;
        }
    });
}

/// `removeProgress` for one row: the paused playbacks Trakt has of it are deleted there.
pub async fn remove_progress(
    app: &AppHandle,
    api: &Arc<ApiState>,
    content_id: &str,
    season: Option<i32>,
    episode: Option<i32>,
) {
    if trakt_ids::is_trakt_compatible_id(Some(content_id)) {
        crate::trakt_sync::remove_playback(app, api, content_id, season, episode).await;
    }
}

/// `refreshEpisodeProgress` in the background (a series opens): an automatic refresh, then the
/// watched episodes of the show in the addon numbering.
pub fn spawn_episode_progress_refresh(app: &AppHandle, content_id: String) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Some(api) = app.state::<Shell>().active() {
            refresh(&app, &api, false).await;
            crate::trakt_sync::resolve_watched_episodes(&app, &api, &content_id).await;
        }
    });
}

/// Regression tests of the 2026-12-18 tracking reads audit,
/// on the snapshot engine.
#[cfg(test)]
mod tracking_reads_tests {
    use super::*;

    fn section<'a>(source: &'a str, start: &str, end: &str) -> &'a str {
        let from = source.find(start).unwrap_or_else(|| panic!("{start} not found"));
        let rest = &source[from + start.len()..];
        let to = rest.find(end).unwrap_or(rest.len());
        &source[from..from + start.len() + to]
    }

    /// CNT-02 (2026-12-18 audit): the calendar reads the Trakt show id siblings of the profile.
    #[test]
    fn the_calendar_reads_the_show_id_siblings() {
        let calendar = include_str!("calendar.rs");
        let branch = section(calendar, "if crate::trakt_progress::is_active(api)", "} else if");
        assert!(branch.contains("show_id_siblings(app, api)"), "{branch}");
    }

    /// RTW-04 (2026-12-18 review): the removals of one profile never hide the rows of another.
    #[test]
    fn removals_belong_to_their_profile() {
        let mut row = WatchProgressEntry::new("series", "tt1", "series", "tt1:1:1", "Show");
        (row.season_number, row.episode_number) = (Some(1), Some(1));
        row.source = rules::SOURCE_TRAKT_PLAYBACK.into();
        let mut projection = nuvio_trackers::trakt_sync::projection::TraktSnapshotProjection::default();
        projection.progress = vec![row.clone()];
        let progress = TraktProgress::default();
        let listed = |profile| {
            rules::provider_entries(
                &projection,
                false,
                &mut progress.state(profile).removals,
                now_ms(),
                |_, _, _| None,
            )
            .len()
        };
        progress.apply_optimistic_removal_of(1, &[row]);
        assert_eq!(listed(1), 0);
        assert_eq!(listed(2), 1);
    }

    /// TRR-02: Trakt is activated before it is read, a new connection and a sign-out clear the
    /// stored snapshot of their profile and the account wipe clears everything
    /// (`TraktAuthRepository.kt`, `WatchProgressRepository.kt:364`).
    #[test]
    fn trakt_activation_connection_and_wipe_never_show_an_earlier_session() {
        let progress = include_str!("watch_progress.rs");
        let activate = section(progress, "fn activate_source", "\n}\n");
        assert!(activate.contains("if source == WatchProgressSource::Trakt"));
        assert!(activate.contains("crate::trakt_progress::on_activated(app)"));
        let current = section(progress, "pub fn current_entries", "\n}\n");
        let trakt_arm = section(current, "WatchProgressSource::Trakt => {", ".view(app, api)");
        assert!(trakt_arm.contains("activate_source(app, profile, source);"));
        let home = section(progress, "fn home_items(", "\n}\n");
        let trakt_branch = section(
            home,
            "if scope.source == WatchProgressSource::Trakt {",
            ".view(app, api)",
        );
        assert!(trakt_branch.contains("activate_source(app, profile, scope.source);"));
        let trakt = include_str!("trakt.rs");
        for flow in ["async fn poll_device_token", "pub async fn trakt_disconnect"] {
            let flow = section(trakt, flow, "\n}\n");
            assert!(
                flow.contains("clear_provider_state(") && flow.contains("owner.profile)"),
                "{flow}"
            );
        }
    }

    /// Opening the app, browsing and syncing only read: every write of the module is behind a
    /// mark, an unmark, a removal, a rating or a scrobble.
    #[test]
    fn views_and_refreshes_never_write() {
        let source = include_str!("trakt_progress.rs");
        let production = &source[..source.find("\n#[cfg(test)]").unwrap()];
        let writes: Vec<&str> = production
            .lines()
            .filter(|line| {
                [
                    "remove_playback(",
                    "add_to_history(",
                    "remove_from_history(",
                    "rate(",
                ]
                .iter()
                .any(|write| line.contains(write))
            })
            .collect();
        assert_eq!(writes.len(), 1, "{writes:?}");
        let removal = section(production, "pub async fn remove_progress(", "\n}\n");
        assert!(removal.contains(writes[0].trim()));
        let watched = include_str!("trakt_watched.rs");
        let pull = section(watched, "pub async fn pull(", "\n}\n");
        assert!(!pull.contains("history("), "{pull}");
    }
}
