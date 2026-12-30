//! Rewatch runs in Continue Watching (`RewatchRunPosition.kt`, `ContinueWatchingRewatchMarks.kt`
//! and the run rules of `HomeScreen.kt` at `upstream/Dev` @ `7ecfd69ec`).
//!
//! A tracker keeps a rewatch in its own session and never moves the canonical watch position. A run
//! turns the series into a next-up card that follows the rewatch instead: a run at S01E02 offers
//! S01E03 next. The runs are read from the account, so they are the same on every device.

use std::collections::{BTreeSet, HashMap};

use nuvio_core::meta::{MetaDetails, MetaVideo};
use nuvio_core::release_date::{SystemZone, days_until_episode_release_in};
use serde::{Deserialize, Serialize};

use crate::ContinueWatchingItem;
use crate::next_up::Seed;

/// `OPTIMISTIC_RUN_HOLD_MS`.
pub const OPTIMISTIC_RUN_HOLD_MS: u64 = 30_000;
/// `RUN_STEP_NEW_SEASON_WINDOW_DAYS`: how far a dated step into the next season may be.
const RUN_STEP_NEW_SEASON_WINDOW_DAYS: i64 = 7;

/// `RewatchRunPosition`: the last episode of a series the user rewatched.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RewatchRunPosition {
    pub content_id: String,
    /// Every id form of the series: a card carries whichever id its playback had.
    #[serde(default)]
    pub match_keys: Vec<String>,
    pub season_number: i32,
    pub episode_number: i32,
    /// When that episode was rewatched.
    pub marked_at_epoch_ms: i64,
}

impl RewatchRunPosition {
    /// `matches`.
    pub fn matches(&self, content_id: Option<&str>) -> bool {
        let candidate = content_id.unwrap_or_default().trim().to_lowercase();
        !candidate.is_empty()
            && (candidate == self.content_id.to_lowercase()
                || self.match_keys.iter().any(|key| key.to_lowercase() == candidate))
    }

    fn position(&self) -> (i32, i32) {
        (self.season_number, self.episode_number)
    }

    /// `isAtOrPast`, across seasons.
    fn is_at_or_past(&self, other: &Self) -> bool {
        self.position() >= other.position()
    }
}

/// The run of a title.
pub fn run_of<'a>(runs: &'a [RewatchRunPosition], content_id: &str) -> Option<&'a RewatchRunPosition> {
    runs.iter().find(|run| run.matches(Some(content_id)))
}

/// `applyRewatchRunPositions`: moves the seed of a series onto its run while the run is the newer of
/// the two, and adds the series only a run puts in the row.
pub fn apply_rewatch_run_positions(mut seeds: Vec<Seed>, runs: &[RewatchRunPosition]) -> Vec<Seed> {
    if runs.is_empty() {
        return seeds;
    }
    for seed in &mut seeds {
        let newest = runs
            .iter()
            .filter(|run| run.matches(Some(&seed.id)))
            .reduce(|best, run| {
                if run.marked_at_epoch_ms > best.marked_at_epoch_ms {
                    run
                } else {
                    best
                }
            });
        if let Some(run) = newest
            && run.marked_at_epoch_ms >= seed.timestamp
            && run.position() != (seed.season, seed.episode)
        {
            (seed.season, seed.episode) = run.position();
            seed.timestamp = run.marked_at_epoch_ms;
        }
    }
    let mut added: Vec<Seed> = Vec::new();
    for run in runs {
        let known = |seed: &Seed| run.matches(Some(&seed.id));
        if !seeds.iter().any(known) && !added.iter().any(|seed| seed.id == run.content_id) {
            added.push(Seed::of_run(run));
        }
    }
    if !added.is_empty() {
        seeds.extend(added);
        seeds.sort_by_key(|seed| std::cmp::Reverse((seed.timestamp, seed.season, seed.episode)));
    }
    // `resolveHomeNextUpCandidate(rewatchRun = …)`: only the run the seed stands on decides a card.
    for seed in &mut seeds {
        seed.is_rewatch_run = runs
            .iter()
            .any(|run| run.matches(Some(&seed.id)) && run.position() == (seed.season, seed.episode));
    }
    seeds
}

/// `withoutLiveRewatchDismissals` with `runsLeadingTheirSeries`: whether the dismissal of a title
/// still holds. A run whose card is on screen outranks it; the dismissal of a canonical card newer
/// than the run holds.
pub fn is_dismissal_overridden(seeds: &[Seed], runs: &[RewatchRunPosition], dismissed_id: &str) -> bool {
    runs.iter()
        .filter(|run| run.matches(Some(dismissed_id)))
        .any(|run| {
            seeds
                .iter()
                .any(|seed| run.matches(Some(&seed.id)) && run.position() == (seed.season, seed.episode))
        })
}

/// `isRewatchRunCard`: a next-up card stands for the run of its series when its seed is the run's
/// own position.
pub fn is_rewatch_run_card(
    runs: &[RewatchRunPosition],
    content_id: &str,
    seed_season: Option<i32>,
    seed_episode: Option<i32>,
) -> bool {
    run_of(runs, content_id)
        .is_some_and(|run| (seed_season, seed_episode) == (Some(run.season_number), Some(run.episode_number)))
}

/// `(season, episode)` of a video.
fn number(video: &MetaVideo) -> Option<(i32, i32)> {
    video.season.zip(video.episode)
}

/// `hasEpisodeAfterRun`: offerable or not.
pub fn has_episode_after_run(meta: &MetaDetails, run: (i32, i32)) -> bool {
    meta.videos.iter().filter_map(number).any(|number| number > run)
}

/// `offerableEpisodeAfterRun`: the first step after the run that may be offered. An aired one
/// always; an unaired one only while the user allows them, in the run's season or within a week in
/// the next. A dated step past that window is skipped instead of ending the run.
pub fn offerable_episode_after_run<'a>(
    meta: &'a MetaDetails,
    run: (i32, i32),
    show_unaired: bool,
    today: &str,
) -> Option<&'a MetaVideo> {
    let mut steps: Vec<((i32, i32), &MetaVideo)> = meta
        .videos
        .iter()
        .filter_map(|video| Some((number(video)?, video)))
        .filter(|(number, _)| *number > run)
        .collect();
    steps.sort_by_key(|(number, _)| *number);
    steps
        .into_iter()
        .find(|((season, _), video)| {
            let days = days_until_episode_release_in(today, video.released.as_deref(), &SystemZone);
            if days.is_some_and(|days| days <= 0) {
                return true;
            }
            show_unaired
                && (*season == run.0 || days.is_none_or(|days| days <= RUN_STEP_NEW_SEASON_WINDOW_DAYS))
        })
        .map(|(_, video)| video)
}

/// `OptimisticRewatchRuns` / `ContinueWatchingRewatchMarks`: the runs a Continue Watching mark
/// advanced here, kept over the account's until its read reports the same or a later episode.
#[derive(Debug, Clone, Default)]
pub struct OptimisticRewatchRuns {
    profile_id: i32,
    runs: HashMap<String, RewatchRunPosition>,
}

impl OptimisticRewatchRuns {
    /// `rowRuns` (`mergeOptimisticRewatchRuns`): the runs the row shows.
    pub fn row_runs(&self, profile_id: i32, account_runs: &[RewatchRunPosition]) -> Vec<RewatchRunPosition> {
        if self.profile_id != profile_id || self.runs.is_empty() {
            return account_runs.to_vec();
        }
        let account_ids: BTreeSet<&str> = account_runs.iter().map(|run| run.content_id.as_str()).collect();
        let mut runs: Vec<RewatchRunPosition> = account_runs
            .iter()
            .map(|run| self.runs.get(&run.content_id).unwrap_or(run))
            .chain(
                self.runs
                    .values()
                    .filter(|run| !account_ids.contains(run.content_id.as_str())),
            )
            .cloned()
            .collect();
        runs.sort_by_key(|run| std::cmp::Reverse(run.marked_at_epoch_ms));
        runs
    }

    /// `recordMark`: advances the run a mark of its own card asks for; the new position, held until
    /// [`account_caught_up`] or [`OPTIMISTIC_RUN_HOLD_MS`].
    pub fn record_mark(
        &mut self,
        profile_id: i32,
        item: &ContinueWatchingItem,
        account_runs: &[RewatchRunPosition],
        now_epoch_ms: i64,
    ) -> Option<RewatchRunPosition> {
        if self.profile_id != profile_id {
            *self = Self {
                profile_id,
                ..Self::default()
            };
        }
        let run = advanced_run(item, account_runs, &self.runs, now_epoch_ms)?;
        self.runs.insert(run.content_id.clone(), run.clone());
        Some(run)
    }

    /// Ends the hold of `run`, unless a later mark replaced it; `true` when something changed.
    pub fn release(&mut self, profile_id: i32, run: &RewatchRunPosition) -> bool {
        let held = self.profile_id == profile_id && self.runs.get(&run.content_id) == Some(run);
        if held {
            self.runs.remove(&run.content_id);
        }
        held
    }
}

/// `optimisticRewatchRunFor`: only the card the run itself offered may advance it. A flat anime
/// session has no season, so its next step is the next number.
fn advanced_run(
    item: &ContinueWatchingItem,
    account_runs: &[RewatchRunPosition],
    optimistic_runs: &HashMap<String, RewatchRunPosition>,
    now_epoch_ms: i64,
) -> Option<RewatchRunPosition> {
    let account_run = run_of(account_runs, &item.parent_meta_id)?;
    let run = optimistic_runs
        .get(&account_run.content_id)
        .filter(|optimistic| optimistic.is_at_or_past(account_run))
        .unwrap_or(account_run);
    let marked_episode = item.episode_number?;
    if item.is_next_up {
        let seed = (item.next_up_seed_season_number, item.next_up_seed_episode_number);
        if seed != (Some(run.season_number), Some(run.episode_number)) {
            return None;
        }
    } else if item.season_number? != run.season_number
        || ![run.episode_number, run.episode_number + 1].contains(&marked_episode)
    {
        return None;
    }
    let (season_number, episode_number) = if run.season_number == 0 {
        (0, run.episode_number + 1)
    } else {
        (item.season_number.unwrap_or(run.season_number), marked_episode)
    };
    Some(RewatchRunPosition {
        season_number,
        episode_number,
        marked_at_epoch_ms: now_epoch_ms,
        ..run.clone()
    })
}

/// `accountCaughtUpWithOptimisticRun`: the account's run reached the marked episode, or the account
/// runs the series no more.
pub fn account_caught_up(account_runs: &[RewatchRunPosition], optimistic: &RewatchRunPosition) -> bool {
    run_of(account_runs, &optimistic.content_id).is_none_or(|run| run.is_at_or_past(optimistic))
}

#[cfg(test)]
mod tests;
