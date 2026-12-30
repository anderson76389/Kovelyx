//! `SimklRewatchMode.kt` and `SimklRewatchConsentRepository.kt` at `upstream/Dev` @ `7ecfd69ec`:
//! when a write to Simkl asks for a rewatch, and what the user answered before a playback.
//!
//! Simkl records a repeat viewing only when the write says so (`allow_rewatch=yes`) and the plan is
//! Pro or VIP. `Automatic` says so on every finished playback; `SemiAutomatic` where a run of the
//! item is open on the account or the question before the playback was answered with yes.

use std::collections::HashSet;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde::Deserialize;
use tokio::sync::watch;

use super::models::{SimklLibraryEntry, SimklMediaType, SimklSyncSnapshot};
use super::mutations::{prior_episode_watch, to_simkl_media, to_simkl_media_type};
use super::projections::parse_simkl_utc_epoch_ms;
use crate::completion::TRACKING_COMPLETION_BAR_PERCENT;
use crate::tracking::SimklRewatchMode;
use crate::tracking_media::{TrackingMediaReference, TrackingScrobbleAction};

/// `SIMKL_REWATCH_MIN_GAP_MS`: Simkl merges two watches of the same item this close together.
const MIN_GAP_MS: i64 = 48 * 60 * 60 * 1_000;
/// `SIMKL_REWATCH_SESSION_READ_DELAYS_MS`: Simkl publishes a session some time after the write.
pub const SESSION_READ_DELAYS_MS: [i64; 3] = [3_000, 10_000, 25_000];
/// `SIMKL_FREE_PLAN`.
pub const FREE_PLAN: &str = "free";
/// `SIMKL_ALLOW_REWATCH_QUERY`.
pub const ALLOW_REWATCH_QUERY: (&str, &str) = ("allow_rewatch", "yes");
/// `askAndAwait(timeoutMs)`: how long a question may wait to be shown.
pub const QUESTION_SHOW_TIMEOUT: Duration = Duration::from_secs(10);

/// `isSimklRewatchPlanEligible`: an unknown plan is not.
pub fn is_rewatch_plan_eligible(account_type: Option<&str>) -> bool {
    account_type.is_some_and(|plan| matches!(plan.trim().to_lowercase().as_str(), "pro" | "vip"))
}

/// `isSimklRewatchModeSelectable`.
pub fn is_rewatch_mode_selectable(mode: SimklRewatchMode, account_type: Option<&str>) -> bool {
    mode == SimklRewatchMode::Off || is_rewatch_plan_eligible(account_type)
}

/// What a scrobble says about its playback, for [`should_record_rewatch_on_stop`].
#[derive(Debug, Clone, Copy)]
pub struct StoppedPlayback {
    pub action: TrackingScrobbleAction,
    pub progress_percent: f64,
    pub completion_threshold_percent: f64,
    /// A run of the item is open on the account.
    pub has_running_session: bool,
    /// The question before the playback was answered with yes.
    pub consented: bool,
    pub has_playback_session: bool,
}

/// `shouldRecordSimklRewatchOnStop`.
pub fn should_record_rewatch_on_stop(
    mode: SimklRewatchMode,
    account_type: Option<&str>,
    playback: &StoppedPlayback,
) -> bool {
    mode != SimklRewatchMode::Off
        && is_rewatch_plan_eligible(account_type)
        && playback.action == TrackingScrobbleAction::Stop
        && playback.has_playback_session
        && playback.progress_percent >= playback.completion_threshold_percent
        && (mode == SimklRewatchMode::Automatic || playback.has_running_session || playback.consented)
}

/// `shouldRecordSimklRewatchOnMark`: a mark of something already watched, or the explicit "Mark as
/// rewatched". A mark of a new episode stays a plain add, even while a run is open.
pub fn should_record_rewatch_on_mark(
    mode: SimklRewatchMode,
    account_type: Option<&str>,
    is_repeat_viewing: bool,
    explicit_rewatch: bool,
) -> bool {
    (explicit_rewatch || is_repeat_viewing)
        && mode != SimklRewatchMode::Off
        && is_rewatch_plan_eligible(account_type)
}

/// `simklHistoryRewatchWasRecorded`: the status alone can name a session the episode was not booked
/// into; the count says whether it was.
pub fn history_rewatch_was_recorded(status: Option<&str>, added_count: i32) -> bool {
    added_count > 0
        && status.is_some_and(|status| {
            matches!(
                status.trim().to_lowercase().as_str(),
                "active" | "completed" | "closed"
            )
        })
}

/// `SimklPriorWatch`: what the snapshot knew about an item before a playback or a mark.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SimklPriorWatch {
    pub was_watched: bool,
    pub watched_at_epoch_ms: Option<i64>,
}

/// `shouldAskToStartSimklRewatch`: only the semi-automatic mode, and only before a playback of
/// something finished more than two days ago.
pub fn should_ask_to_start_rewatch(
    mode: SimklRewatchMode,
    account_type: Option<&str>,
    prior_watch: SimklPriorWatch,
    now_epoch_ms: i64,
    progress_percent: f64,
) -> bool {
    mode == SimklRewatchMode::SemiAutomatic
        && is_rewatch_plan_eligible(account_type)
        // The resume of a playback that was already past the bar is not a viewing that begins.
        && progress_percent < TRACKING_COMPLETION_BAR_PERCENT
        && prior_watch.was_watched
        && prior_watch
            .watched_at_epoch_ms
            .is_none_or(|watched_at| now_epoch_ms - watched_at >= MIN_GAP_MS)
}

impl SimklSyncSnapshot {
    /// `priorWatchForPlayback` (`priorWatchForScrobble`): the canonical watch of the item. A movie
    /// counts as watched unless the account only plans to watch it.
    fn prior_watch_for_playback(&self, media: &TrackingMediaReference) -> SimklPriorWatch {
        let media_type = to_simkl_media_type(media.kind);
        let Some(entry) = self.entry_of(media) else {
            return SimklPriorWatch::default();
        };
        let is_movie = media_type == SimklMediaType::Movies
            || (media_type == SimklMediaType::Anime
                && (entry.anime_type.as_deref() == Some("movie") || media.episode.is_none()));
        if is_movie {
            return if entry.status == Some(super::models::SimklListStatus::PlanToWatch) {
                SimklPriorWatch::default()
            } else {
                watched_at(entry.last_watched_at.as_deref())
            };
        }
        media
            .episode
            .as_ref()
            .and_then(|episode| prior_episode_watch(entry, media_type, episode.season, episode.number))
            .map_or_else(SimklPriorWatch::default, |at| watched_at(Some(at)))
    }

    /// `priorWatchForMark`: read from the Simkl-native reference, then from the catalogue's, and last
    /// from the summary markers of an account that returned no episode rows.
    pub fn prior_watch_for_mark(
        &self,
        catalogue: &TrackingMediaReference,
        resolved: &TrackingMediaReference,
    ) -> SimklPriorWatch {
        let same = catalogue == resolved;
        let reads: [fn(&Self, &TrackingMediaReference) -> SimklPriorWatch; 2] =
            [Self::prior_watch_for_playback, Self::summary_prior_watch];
        for read in reads {
            let native = read(self, resolved);
            if native.was_watched {
                return native;
            }
            if !same {
                let catalogue = read(self, catalogue);
                if catalogue.was_watched {
                    return catalogue;
                }
            }
        }
        SimklPriorWatch::default()
    }

    /// `summaryPriorWatchForMark`: everything before "next to watch", or up to "last watched", was
    /// watched. Only read when no watched episode rows exist at all, and never for a special.
    fn summary_prior_watch(&self, media: &TrackingMediaReference) -> SimklPriorWatch {
        let (Some(entry), Some(target)) = (self.entry_of(media), &media.episode) else {
            return SimklPriorWatch::default();
        };
        if entry.has_watched_episode_rows() || target.season.is_some_and(|season| season <= 0) {
            return SimklPriorWatch::default();
        }
        let compare = |marker: (Option<i32>, i32)| match (target.season, marker.0) {
            (None, None) => Some(target.number.cmp(&marker.1)),
            (Some(season), Some(marker_season)) => {
                Some((season, target.number).cmp(&(marker_season, marker.1)))
            }
            // A flat number and a seasoned one cannot be told apart.
            _ => None,
        };
        let watched = if let Some(next) = parse_summary_episode(entry.next_to_watch.as_deref()) {
            compare(next).is_some_and(std::cmp::Ordering::is_lt)
        } else if let Some(last) = parse_summary_episode(entry.last_watched.as_deref()) {
            compare(last).is_some_and(std::cmp::Ordering::is_le)
        } else {
            false
        };
        if watched {
            watched_at(entry.last_watched_at.as_deref())
        } else {
            SimklPriorWatch::default()
        }
    }

    /// `entries.matchingEntry`: of the same type first.
    fn entry_of(&self, media: &TrackingMediaReference) -> Option<&SimklLibraryEntry> {
        let target = to_simkl_media(media);
        let media_type = to_simkl_media_type(media.kind);
        let matches = |entry: &&SimklLibraryEntry| {
            entry
                .media()
                .is_some_and(|candidate| candidate.matches_target(&target))
        };
        self.entries
            .iter()
            .find(|entry| entry.media_type == media_type && matches(entry))
            .or_else(|| self.entries.iter().find(matches))
    }
}

fn watched_at(value: Option<&str>) -> SimklPriorWatch {
    SimklPriorWatch {
        was_watched: true,
        watched_at_epoch_ms: parse_simkl_utc_epoch_ms(value),
    }
}

/// `parseSummaryEpisode`: `S02E07` or `E7`.
fn parse_summary_episode(value: Option<&str>) -> Option<(Option<i32>, i32)> {
    let text = value?.trim().to_uppercase();
    let (season, episode) = match text.strip_prefix('S') {
        Some(rest) => {
            let (season, episode) = rest.split_once('E')?;
            (Some(season), episode)
        }
        None => (None, text.strip_prefix('E')?),
    };
    let number = |text: &str| {
        (!text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit()))
            .then(|| text.parse::<i32>().ok())
            .flatten()
    };
    let season = match season {
        Some(season) => Some(number(season)?),
        None => None,
    };
    Some((season, number(episode)?))
}

/// The question on screen, `None` when there is none.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RewatchQuestionState {
    /// The series the question is about.
    series: Option<String>,
    shown: bool,
}

impl RewatchQuestionState {
    pub fn is_open(&self) -> bool {
        self.series.is_some()
    }
}

/// The answer to a question.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RewatchAnswer {
    /// Yes, until the account runs a session for the series.
    Grant,
    /// No, for the rest of the app run.
    Decline,
    /// Closed without an answer, until the playback that raised it ends.
    Dismiss,
}

#[derive(Default)]
struct Answers {
    granted: HashSet<String>,
    declined: HashSet<String>,
    dismissed: HashSet<String>,
}

/// `SimklRewatchConsentRepository`: the answers of this app run, per series. Nothing reaches the
/// disk and nothing is sent until the playback ends.
pub struct RewatchConsent {
    question: watch::Sender<RewatchQuestionState>,
    answers: Mutex<Answers>,
}

impl Default for RewatchConsent {
    fn default() -> Self {
        Self {
            question: watch::channel(RewatchQuestionState::default()).0,
            answers: Mutex::default(),
        }
    }
}

/// `seriesKey`: an answer is about the series, whatever episode was asked about.
fn series_key(media: &TrackingMediaReference) -> String {
    TrackingMediaReference {
        episode: None,
        ..media.clone()
    }
    .stable_key()
}

impl RewatchConsent {
    fn answers(&self) -> MutexGuard<'_, Answers> {
        self.answers.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn is_question_open(&self) -> bool {
        self.question.borrow().is_open()
    }

    pub fn subscribe(&self) -> watch::Receiver<RewatchQuestionState> {
        self.question.subscribe()
    }

    /// `ask`: raises the question unless the series was answered in this app run.
    fn ask(&self, series: &str) {
        let answered = {
            let answers = self.answers();
            [&answers.granted, &answers.declined, &answers.dismissed]
                .iter()
                .any(|keys| keys.contains(series))
        };
        if answered || self.question.borrow().series.as_deref() == Some(series) {
            return;
        }
        self.question.send_replace(RewatchQuestionState {
            series: Some(series.to_owned()),
            shown: false,
        });
    }

    /// `askAndAwait`: returns once the question is answered, closed or replaced, at once when it is
    /// not asked. A question nothing shows within `show_timeout` counts as dismissed.
    pub async fn ask_and_await(&self, media: &TrackingMediaReference, show_timeout: Duration) {
        let series = series_key(media);
        let mut question = self.question.subscribe();
        self.ask(&series);
        let is_gone = |state: &RewatchQuestionState| state.series.as_deref() != Some(series.as_str());
        if is_gone(&question.borrow()) {
            return;
        }
        let shown = tokio::time::timeout(
            show_timeout,
            question.wait_for(|state| state.shown || is_gone(state)),
        )
        .await
        .is_ok();
        if shown {
            let _ = question.wait_for(is_gone).await;
        } else if self.question.send_if_modified(|state| {
            let open = !is_gone(state);
            if open {
                *state = RewatchQuestionState::default();
            }
            open
        }) {
            self.answers().dismissed.insert(series);
        }
    }

    /// `markQuestionShown`.
    pub fn mark_question_shown(&self) {
        self.question.send_if_modified(|state| {
            let changed = state.series.is_some() && !state.shown;
            state.shown |= changed;
            changed
        });
    }

    /// `grant`, `decline` and `dismiss`.
    pub fn answer(&self, answer: RewatchAnswer) {
        let state = self.question.send_replace(RewatchQuestionState::default());
        let Some(series) = state.series else {
            return;
        };
        let mut answers = self.answers();
        match answer {
            RewatchAnswer::Grant => &mut answers.granted,
            RewatchAnswer::Decline => &mut answers.declined,
            RewatchAnswer::Dismiss => &mut answers.dismissed,
        }
        .insert(series);
    }

    /// `clearDismissal`: the playback that raised the dismissed question ended.
    pub fn clear_dismissal(&self, media: &TrackingMediaReference) {
        self.answers().dismissed.remove(&series_key(media));
    }

    /// `grantedFor`.
    pub fn granted_for(&self, media: &TrackingMediaReference) -> bool {
        self.answers().granted.contains(&series_key(media))
    }

    /// `releaseGrant`: the account runs this series now, so its next run asks again.
    pub fn release_grant(&self, media: &TrackingMediaReference) {
        self.answers().granted.remove(&series_key(media));
    }

    /// `clear`: a sign-out, another profile, or rewatches turned off.
    pub fn clear(&self) {
        self.question.send_replace(RewatchQuestionState::default());
        *self.answers() = Answers::default();
    }
}

#[cfg(test)]
#[path = "rewatch_tests.rs"]
mod tests;
