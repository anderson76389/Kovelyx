//! Reference ranking, delay preflight and the candidate search, from `AutomaticSubtitleSync`
//! (`rankReferenceCandidates`, `cheapReferenceAffinity`, `referenceSuitabilityScore`,
//! `isBetterMatch`, `directTimelineQualityScore`, timing families, the pair scheduler, the stop
//! checkpoints and the forced-reference fallback), `AutoSyncNoFitTracker` and
//! `AutoSyncDelayPreflight` at `3bc13a527`.

use super::Span;
use super::activity::{self, DelayOnly};
use super::cancel;
use super::consistency;
use super::reference::{self, Track};
use super::retime::{self, Retimed};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

const EXCEPTIONAL_MATCH_QUALITY: f64 = 0.95;
const EXCEPTIONAL_MATCH_TARGET_COVERAGE: f64 = 0.99;
const EXCEPTIONAL_MATCH_REFERENCE_COVERAGE: f64 = 0.97;
const EXCEPTIONAL_MATCH_SIMPLE_RATIO: f64 = 0.98;
const REFERENCE_SEARCH_CHECKPOINT: usize = 2;
const STRONG_CHECKPOINT_QUALITY: f64 = 0.92;
const STRONG_CHECKPOINT_TARGET_COVERAGE: f64 = 0.98;
const STRONG_CHECKPOINT_REFERENCE_COVERAGE: f64 = 0.90;
const PASSIVE_CHECKPOINT_QUALITY: f64 = 0.88;
const PASSIVE_CHECKPOINT_TARGET_COVERAGE: f64 = 0.96;
const PASSIVE_CHECKPOINT_REFERENCE_COVERAGE: f64 = 0.85;
const ASYMMETRIC_CHECKPOINT_QUALITY: f64 = 0.94;
const ASYMMETRIC_CHECKPOINT_TARGET_COVERAGE: f64 = 0.995;
const ASYMMETRIC_CHECKPOINT_REFERENCE_COVERAGE: f64 = 0.84;
const ASYMMETRIC_CHECKPOINT_SIMPLE_RATIO: f64 = 0.97;
const ASYMMETRIC_CHECKPOINT_MAX_GROUP_COST: f64 = 0.20;
const ASYMMETRIC_CHECKPOINT_MIN_REFERENCE_RATIO: f64 = 1.15;
const ASYMMETRIC_CHECKPOINT_MAX_TARGET_SKIP_RUN: usize = 2;
const CHEAP_REFERENCE_SAMPLE_CUES: usize = 24;
const CHEAP_TARGET_SAMPLE_CUES: usize = 32;
const CHEAP_REFERENCE_OFFSET_CANDIDATES: usize = 4;
const CHEAP_REFERENCE_MATCH_TOLERANCE_MS: i64 = 1_800;
const MAX_UNMATCHED_PREFLIGHT_REFERENCES: usize = 4;
const FAST_DELAY_MIN_SCORE: f64 = 0.90;
const FAST_DELAY_MIN_MARGIN: f64 = 0.04;
const FAST_DELAY_REQUIRED_SEGMENTS: usize = 3;
const MIN_PROBED_BEFORE_FAST_STOP: usize = 2;
const TRANSFORM_DISAGREEMENT_MS: f64 = 300.0;
const NO_FIT_STOP_AFTER_SOURCES: usize = 3;
const NO_FIT_MAX_ACTIVITY_MARGIN: f64 = 0.01;

/// Port of `evenlySampleCueStarts`.
fn sample_starts(cues: &[Span], max: usize) -> Vec<i64> {
    if cues.len() <= max {
        return cues.iter().map(|cue| cue.0).collect();
    }
    if max <= 1 {
        return vec![cues[0].0];
    }
    let mut out: Vec<i64> = Vec::with_capacity(max);
    for index in 0..max {
        let start = cues[index * (cues.len() - 1) / (max - 1)].0;
        if !out.contains(&start) {
            out.push(start);
        }
    }
    out
}

/// Port of `cheapReferenceAffinity`: sampled start hits within 1.8 s for a few anchor offsets
/// per FPS ratio (scheduling only).
fn cheap_affinity(reference: &[Span], target: &[Span]) -> f64 {
    if reference.len() < 4 || target.len() < 4 {
        return 0.0;
    }
    let reference_sample = sample_starts(reference, CHEAP_REFERENCE_SAMPLE_CUES);
    let target_sample = sample_starts(target, CHEAP_TARGET_SAMPLE_CUES);
    let mut scales = vec![
        1.0,
        25.0 / 23.976,
        23.976 / 25.0,
        25.0 / 24.0,
        24.0 / 25.0,
        24.0 / 23.976,
        23.976 / 24.0,
    ];
    let reference_span = reference[reference.len() - 1].0 - reference[0].0;
    let target_span = target[target.len() - 1].0 - target[0].0;
    if reference_span > 0 && target_span > 0 {
        let observed = reference_span as f64 / target_span as f64;
        if observed.is_finite()
            && (0.94..=1.06).contains(&observed)
            && scales.iter().all(|it| (it - observed).abs() >= 0.00035)
        {
            scales.push(observed);
        }
    }
    let mut best = 0.0f64;
    for scale in scales {
        let mut offsets: Vec<i64> = Vec::new();
        for anchor in 0..CHEAP_REFERENCE_OFFSET_CANDIDATES {
            let reference_index =
                anchor * (reference_sample.len() - 1) / (CHEAP_REFERENCE_OFFSET_CANDIDATES - 1);
            let target_index = anchor * (target_sample.len() - 1) / (CHEAP_REFERENCE_OFFSET_CANDIDATES - 1);
            let offset = reference_sample[reference_index]
                - (target_sample[target_index] as f64 * scale).round() as i64;
            if !offsets.contains(&offset) {
                offsets.push(offset);
            }
        }
        for offset in offsets {
            let (mut hits, mut residual) = (0usize, 0i64);
            for start in &target_sample {
                let shifted = (*start as f64 * scale).round() as i64 + offset;
                let insertion = reference.partition_point(|cue| cue.0 < shifted);
                let mut nearest = i64::MAX;
                if insertion < reference.len() {
                    nearest = (reference[insertion].0 - shifted).abs();
                }
                if insertion > 0 {
                    nearest = nearest.min((reference[insertion - 1].0 - shifted).abs());
                }
                if nearest <= CHEAP_REFERENCE_MATCH_TOLERANCE_MS {
                    hits += 1;
                    residual += nearest;
                }
            }
            if hits == 0 {
                continue;
            }
            let participation = hits as f64 / target_sample.len() as f64;
            let residual_score = (-(residual as f64 / hits as f64) / 900.0).exp();
            best = best.max(participation * 0.80 + residual_score * 0.20);
        }
    }
    best.clamp(0.0, 1.0)
}

/// Port of `referenceSuitabilityScore`.
fn suitability(track: &Track, target: &[Span]) -> f64 {
    if track.cues.is_empty() || target.is_empty() {
        return 0.0;
    }
    let (count, other) = (track.cues.len() as f64, target.len() as f64);
    let cue_ratio = count.min(other) / count.max(other);
    let reference_span = reference::span_ms(&track.cues).max(1) as f64;
    let target_span = reference::span_ms(target).max(1) as f64;
    let span_ratio = reference_span.min(target_span) / reference_span.max(target_span);
    cue_ratio * 0.60 + span_ratio * 0.32 + if track.is_sdh() { 0.0 } else { 0.08 }
}

#[derive(Clone, Copy)]
struct Ranked<'a> {
    track: &'a Track,
    affinity: f64,
    suitability: f64,
}

/// Port of `rankReferenceCandidates` (preferred key first, then affinity, suitability, non-SDH,
/// key).
fn rank<'a>(target: &[Span], tracks: &[&'a Track], preferred: Option<&str>) -> Vec<Ranked<'a>> {
    let mut ranked: Vec<Ranked<'a>> = tracks
        .iter()
        .map(|track| Ranked {
            track,
            affinity: cheap_affinity(&track.cues, target),
            suitability: suitability(track, target),
        })
        .collect();
    ranked.sort_by(|left, right| {
        let preferred_of = |it: &Ranked<'_>| Some(it.track.key.as_str()) == preferred;
        preferred_of(right)
            .cmp(&preferred_of(left))
            .then(right.affinity.total_cmp(&left.affinity))
            .then(right.suitability.total_cmp(&left.suitability))
            .then(left.track.is_sdh().cmp(&right.track.is_sdh()))
            .then(left.track.key.cmp(&right.track.key))
    });
    ranked
}

/// Port of `AutoSyncDelayPreflight.evaluate`: the best validated delay per reference, with an
/// early stop once a fast-eligible delay exists after two probes.
fn preflight(
    ranked: &[Ranked<'_>],
    target: &[Span],
    early_stop: bool,
    max_unmatched: usize,
) -> (Option<String>, HashMap<String, DelayOnly>) {
    let mut hints = HashMap::new();
    let Some(target_activity) = activity::prepare(target) else {
        return (None, hints);
    };
    let mut best: Option<(String, DelayOnly)> = None;
    let mut fast = false;
    let mut probed = 0;
    for entry in ranked {
        // `AutoSyncDelayPreflight.evaluate(cancellationCheck)`.
        if cancel::requested() {
            break;
        }
        let track = entry.track;
        let Some(reference_activity) = activity::prepare(&track.cues) else {
            continue;
        };
        let Some(seed) = activity::delay_seed(&reference_activity, &target_activity) else {
            continue;
        };
        probed += 1;
        let relax = retime::should_relax_delay_only_margin(track.is_sdh(), track.cues.len(), target.len());
        if let Some(alignment) = activity::find_delay_only_prepared(
            &reference_activity,
            &target_activity,
            target.len(),
            relax,
            false,
            Some(seed),
        ) {
            hints.insert(track.key.clone(), alignment);
            let eligible = !relax
                && alignment.score >= FAST_DELAY_MIN_SCORE
                && alignment.margin >= FAST_DELAY_MIN_MARGIN
                && alignment.segments_passed >= FAST_DELAY_REQUIRED_SEGMENTS;
            let better = best.as_ref().is_none_or(|(_, current)| {
                alignment.score > current.score
                    || (alignment.score == current.score && alignment.margin > current.margin)
                    || (alignment.score == current.score
                        && alignment.margin == current.margin
                        && alignment.segments_passed > current.segments_passed)
            });
            if better {
                best = Some((track.key.clone(), alignment));
                fast |= eligible;
            }
        }
        if early_stop && fast && probed >= MIN_PROBED_BEFORE_FAST_STOP {
            break;
        }
        if best.is_none() && probed >= max_unmatched {
            break;
        }
    }
    (best.map(|it| it.0), hints)
}

/// A retimed match against one reference track.
pub(super) struct Match<'a> {
    pub track: &'a Track,
    pub timeline: Retimed,
}

/// Port of `directTimelineQualityScore`.
fn quality(candidate: &Match<'_>) -> f64 {
    let result = &candidate.timeline;
    let cost = 1.0 / (1.0 + result.average_group_cost.max(0.0));
    result.target_coverage * 0.42
        + result.reference_coverage * 0.15
        + cost * 0.23
        + result.simple_group_ratio * 0.20
        - result.longest_target_skip_run.min(20) as f64 * 0.004
        - if candidate.track.is_sdh() { 0.010 } else { 0.0 }
}

/// Port of `preferTighterFitOnDisagreement`.
fn prefer_tighter(candidate: &Retimed, current: &Retimed, target: &[Span]) -> Option<bool> {
    if !candidate.confident || !current.confident {
        return None;
    }
    let (first, last) = (target.first()?.0 as f64, target.last()?.0 as f64);
    let gap = |time: f64| {
        ((candidate.alignment_scale - current.alignment_scale) * time + candidate.alignment_intercept_ms
            - current.alignment_intercept_ms)
            .abs()
    };
    if gap(first).max(gap(last)) <= TRANSFORM_DISAGREEMENT_MS
        || candidate.median_group_residual_ms == current.median_group_residual_ms
    {
        return None;
    }
    Some(candidate.median_group_residual_ms < current.median_group_residual_ms)
}

/// Port of `isBetterMatch`; `same_target` carries the target when both matches share it.
fn better(candidate: &Match<'_>, current: Option<&Match<'_>>, same_target: Option<&[Span]>) -> bool {
    let Some(current) = current else {
        return true;
    };
    if candidate.timeline.confident != current.timeline.confident {
        return candidate.timeline.confident;
    }
    if let Some(prefer) =
        same_target.and_then(|target| prefer_tighter(&candidate.timeline, &current.timeline, target))
    {
        return prefer;
    }
    let (left, right) = (quality(candidate), quality(current));
    if left != right {
        return left > right;
    }
    candidate.track.key < current.track.key
}

fn exceptional(candidate: &Match<'_>) -> bool {
    let result = &candidate.timeline;
    result.confident
        && quality(candidate) >= EXCEPTIONAL_MATCH_QUALITY
        && result.target_coverage >= EXCEPTIONAL_MATCH_TARGET_COVERAGE
        && result.reference_coverage >= EXCEPTIONAL_MATCH_REFERENCE_COVERAGE
        && result.simple_group_ratio >= EXCEPTIONAL_MATCH_SIMPLE_RATIO
}

fn strong_checkpoint(candidate: &Match<'_>, aggressive: bool) -> bool {
    let result = &candidate.timeline;
    let (quality_min, target_min, reference_min) = if aggressive {
        (
            STRONG_CHECKPOINT_QUALITY,
            STRONG_CHECKPOINT_TARGET_COVERAGE,
            STRONG_CHECKPOINT_REFERENCE_COVERAGE,
        )
    } else {
        (
            PASSIVE_CHECKPOINT_QUALITY,
            PASSIVE_CHECKPOINT_TARGET_COVERAGE,
            PASSIVE_CHECKPOINT_REFERENCE_COVERAGE,
        )
    };
    result.confident
        && quality(candidate) >= quality_min
        && result.target_coverage >= target_min
        && result.reference_coverage >= reference_min
}

fn asymmetric_checkpoint(candidate: &Match<'_>, target_count: usize) -> bool {
    let result = &candidate.timeline;
    target_count > 0
        && result.confident
        && candidate.track.cues.len() as f64 / target_count as f64
            >= ASYMMETRIC_CHECKPOINT_MIN_REFERENCE_RATIO
        && quality(candidate) >= ASYMMETRIC_CHECKPOINT_QUALITY
        && result.target_coverage >= ASYMMETRIC_CHECKPOINT_TARGET_COVERAGE
        && result.reference_coverage >= ASYMMETRIC_CHECKPOINT_REFERENCE_COVERAGE
        && result.average_group_cost <= ASYMMETRIC_CHECKPOINT_MAX_GROUP_COST
        && result.simple_group_ratio >= ASYMMETRIC_CHECKPOINT_SIMPLE_RATIO
        && result.longest_target_skip_run <= ASYMMETRIC_CHECKPOINT_MAX_TARGET_SKIP_RUN
}

fn evaluate<'a>(
    ranked: &Ranked<'a>,
    target: &[Span],
    hints: &HashMap<String, DelayOnly>,
    fast_path: bool,
) -> Option<Match<'a>> {
    let track = ranked.track;
    let relax = retime::should_relax_delay_only_margin(track.is_sdh(), track.cues.len(), target.len());
    let hint = hints.get(&track.key).copied();
    retime::retime(
        &track.cues,
        target,
        &track.estimated,
        relax,
        hint,
        fast_path && hint.is_some(),
    )
    .map(|timeline| Match { track, timeline })
}

/// Port of `constantTimelineShiftMs`: candidates whose cues are all one constant shift apart
/// form one timing family and are evaluated once.
fn constant_shift(representative: &[Span], candidate: &[Span]) -> Option<i64> {
    if representative.len() < 4 || representative.len() != candidate.len() {
        return None;
    }
    let shift = candidate[0].0 - representative[0].0;
    representative
        .iter()
        .zip(candidate)
        .all(|(left, right)| right.0 - left.0 == shift && right.1 - left.1 == shift)
        .then_some(shift)
}

/// `AutoSyncNoFitTracker.isNoFit`: no result, or a rejected one with no competing alignment.
fn is_no_fit(result: Option<&Retimed>) -> bool {
    result.is_none_or(|it| !it.confident && it.activity_margin < NO_FIT_MAX_ACTIVITY_MARGIN)
}

/// `CandidateTimingFamilyState`.
struct Family<'a> {
    /// Registration index of the first member that loaded; pairs run against its target.
    representative: usize,
    target: Arc<Vec<Span>>,
    /// (registration index, target) of every member, the representative included.
    members: Vec<(usize, Arc<Vec<Span>>)>,
    ranked: Vec<Ranked<'a>>,
    hints: HashMap<String, DelayOnly>,
    started: HashSet<String>,
    usable: usize,
    best: Option<Match<'a>>,
    best_score: f64,
    /// Keys of the independent reference sources that found no fit (`AutoSyncNoFitTracker`).
    no_fit_sources: Vec<&'a str>,
    abandoned: bool,
    evaluated: usize,
    no_fit_pairs: usize,
}

/// `PairHypothesis`.
struct Hypothesis {
    family: usize,
    ranked: usize,
    champion: bool,
    score: f64,
}

/// What the candidate search concluded (`AutoSyncAnalysisOutcome` for the failures).
pub(super) enum Outcome {
    /// Index of the chosen candidate and its timeline.
    Found(usize, Box<Retimed>),
    /// The selected subtitle was tried against its references and fit none.
    NoFit,
    Inconclusive,
}

fn can_stop(family: &Family<'_>, found: &Match<'_>, target: &[Span], aggressive: bool) -> bool {
    if exceptional(found) {
        return true;
    }
    if family.usable < REFERENCE_SEARCH_CHECKPOINT.min(family.ranked.len()) {
        return false;
    }
    strong_checkpoint(found, aggressive) || asymmetric_checkpoint(found, target.len())
}

/// Port of the candidate pool in `AutomaticSubtitleSync.findTimelineRetime` over candidates that
/// are all loaded: `targets` in registration order (empty = could not be loaded) and `selected`
/// the index of the subtitle the player chose. Pairs run one at a time, in the order the
/// scheduler starts them.
pub(super) fn best_candidate(
    targets: &[Vec<Span>],
    selected: usize,
    references: &[Track],
    fallback: &[Track],
    activities: &HashMap<String, activity::Prepared>,
    aggressive: bool,
) -> Outcome {
    let mut search = Search::new(references, fallback, activities, aggressive);
    for (index, target) in targets.iter().enumerate() {
        search.admit(index, target.clone());
    }
    while !search.should_stop() {
        let Some(job) = search.start_pair() else {
            break;
        };
        let result = job.evaluate();
        search.record(&job, result);
    }
    search.finish(Some(selected))
}

/// A pair (timing family, reference) started by the scheduler (`PairHypothesis` + job id).
#[derive(Clone)]
pub(super) struct PairJob<'a> {
    pub id: u64,
    family: usize,
    ranked: Ranked<'a>,
    target: Arc<Vec<Span>>,
    hints: HashMap<String, DelayOnly>,
}

impl PairJob<'_> {
    /// `evaluatePair` for the family representative (runs off the scheduler).
    pub fn evaluate(&self) -> Option<Retimed> {
        evaluate(&self.ranked, &self.target, &self.hints, true).map(|found| found.timeline)
    }
}

/// Port of the incremental candidate pool of `AutomaticSubtitleSync.findTimelineRetime`
/// (`AutomaticSubtitleSync.kt:657-1150`): candidates are admitted as they load (timing
/// families, ranking, preflight, queued pairs), pairs start best-first, completed pairs are
/// recorded, and `stop_family` is the early-stop rule. `index` is the candidate's order of
/// registration (`candidateOrder`).
pub(super) struct Search<'a> {
    references: &'a [Track],
    fallback: &'a [Track],
    aggressive: bool,
    activities: &'a HashMap<String, activity::Prepared>,
    families: Vec<Family<'a>>,
    queue: Vec<Hypothesis>,
    active: HashMap<u64, f64>,
    next_job: u64,
    best_family: Option<usize>,
}

impl<'a> Search<'a> {
    /// `activities` is the prepared activity of every reference (`referenceActivityCache`).
    pub fn new(
        references: &'a [Track],
        fallback: &'a [Track],
        activities: &'a HashMap<String, activity::Prepared>,
        aggressive: bool,
    ) -> Self {
        Self {
            references,
            fallback,
            aggressive,
            activities,
            families: Vec::new(),
            queue: Vec::new(),
            active: HashMap::new(),
            next_job: 0,
            best_family: None,
        }
    }

    /// `admitLoadedCandidate`.
    pub fn admit(&mut self, index: usize, target: Vec<Span>) {
        if target.is_empty() {
            return;
        }
        let target = Arc::new(target);
        if let Some(family) = self
            .families
            .iter_mut()
            .find(|family| constant_shift(&family.target, &target).is_some())
        {
            family.members.push((index, target));
            return;
        }
        let mut candidates: Vec<&'a Track> = self.references.iter().collect();
        if !self.fallback.is_empty() && reference::is_sparse_target(&target, self.references) {
            let mut first: Vec<&'a Track> = self.fallback.iter().collect();
            first.extend(
                candidates
                    .into_iter()
                    .filter(|track| !self.fallback.iter().any(|it| it.key == track.key)),
            );
            candidates = first;
        }
        let initial = rank(&target, &candidates, None);
        let (champion, hints) = preflight(&initial, &target, true, MAX_UNMATCHED_PREFLIGHT_REFERENCES);
        let ranked = rank(&target, &candidates, champion.as_deref());
        for (position, entry) in ranked.iter().enumerate() {
            self.queue.push(Hypothesis {
                family: self.families.len(),
                ranked: position,
                champion: champion.as_deref() == Some(entry.track.key.as_str()),
                score: entry.affinity.max(
                    hints
                        .get(&entry.track.key)
                        .map_or(f64::NEG_INFINITY, |hint| hint.score),
                ),
            });
        }
        self.families.push(Family {
            representative: index,
            target: target.clone(),
            members: vec![(index, target)],
            ranked,
            hints,
            started: HashSet::new(),
            usable: 0,
            best: None,
            best_score: f64::NEG_INFINITY,
            no_fit_sources: Vec::new(),
            abandoned: false,
            evaluated: 0,
            no_fit_pairs: 0,
        });
    }

    pub fn active_pairs(&self) -> usize {
        self.active.len()
    }

    pub fn has_queued_pairs(&self) -> bool {
        !self.queue.is_empty()
    }

    /// One step of `startPairJobs`: the best queued pair by `pairComparator`, skipping pairs
    /// whose reference the family already started.
    pub fn start_pair(&mut self) -> Option<PairJob<'a>> {
        loop {
            // `pairComparator`: a family with one usable attempt first (it needs a second for
            // the checkpoint), then scheduling score, affinity, suitability, preflight champion,
            // earlier candidate, key.
            let families = &self.families;
            let priority = |it: &Hypothesis| {
                let family = &families[it.family];
                let entry = &family.ranked[it.ranked];
                (
                    (1..REFERENCE_SEARCH_CHECKPOINT).contains(&family.usable),
                    it.score,
                    entry.affinity,
                    entry.suitability,
                    it.champion,
                    std::cmp::Reverse(family.representative),
                    entry.track.key.as_str(),
                )
            };
            let mut pick: Option<usize> = None;
            for (position, candidate) in self.queue.iter().enumerate() {
                let better_pick = pick.is_none_or(|current| {
                    let (left, right) = (priority(candidate), priority(&self.queue[current]));
                    left.0
                        .cmp(&right.0)
                        .then(left.1.total_cmp(&right.1))
                        .then(left.2.total_cmp(&right.2))
                        .then(left.3.total_cmp(&right.3))
                        .then(left.4.cmp(&right.4))
                        .then(left.5.cmp(&right.5))
                        .then(left.6.cmp(right.6))
                        .is_gt()
                });
                if better_pick {
                    pick = Some(position);
                }
            }
            let position = pick?;
            let hypothesis = self.queue.remove(position);
            let family = &mut self.families[hypothesis.family];
            let entry = family.ranked[hypothesis.ranked];
            if !family.started.insert(entry.track.key.clone()) {
                continue;
            }
            let id = self.next_job;
            self.next_job += 1;
            self.active.insert(id, hypothesis.score);
            return Some(PairJob {
                id,
                family: hypothesis.family,
                ranked: entry,
                target: family.target.clone(),
                hints: family.hints.clone(),
            });
        }
    }

    /// `recordCompletedPair`.
    pub fn record(&mut self, job: &PairJob<'a>, result: Option<Retimed>) {
        let score = self.active.remove(&job.id).unwrap_or(f64::NEG_INFINITY);
        let index = job.family;
        let entry = job.ranked;
        let found = result.map(|timeline| Match {
            track: entry.track,
            timeline,
        });
        let family = &mut self.families[index];
        let pair_no_fit = is_no_fit(found.as_ref().map(|it| &it.timeline));
        family.evaluated += 1;
        if found.is_some() && pair_no_fit {
            family.no_fit_pairs += 1;
        }
        if let Some(found) = found {
            family.usable += 1;
            if better(&found, family.best.as_ref(), Some(&family.target)) {
                family.best = Some(found);
                family.best_score = score;
            }
        }
        let family_confident = family.best.as_ref().is_some_and(|it| it.timeline.confident);
        if family_confident {
            let current = self.best_family.and_then(|it| self.families[it].best.as_ref());
            let same = self.best_family == Some(index);
            let family = &self.families[index];
            let candidate = family.best.as_ref().expect("confident best");
            let target = same.then_some(family.target.as_slice());
            if better(candidate, current, target) {
                self.best_family = Some(index);
            }
        }
        let family = &mut self.families[index];
        if !family.abandoned
            && !family_confident
            && pair_no_fit
            && let Some(activity) = self.activities.get(entry.track.key.as_str())
        {
            if !family.no_fit_sources.iter().any(|key| {
                self.activities
                    .get(*key)
                    .is_some_and(|other| consistency::is_same_source(other, activity))
            }) {
                family.no_fit_sources.push(entry.track.key.as_str());
            }
            if family.no_fit_sources.len() >= NO_FIT_STOP_AFTER_SOURCES {
                family.abandoned = true;
                self.queue.retain(|it| it.family != index);
            }
        }
    }

    /// `findStopFamily`: an exceptional family, or a confident one past its checkpoint with no
    /// queued or running pair of equal or higher priority (`hasEqualOrHigherPriorityOutstanding`).
    pub fn should_stop(&self) -> bool {
        self.families
            .iter()
            .any(|family| family.best.as_ref().is_some_and(exceptional))
            || self.families.iter().any(|family| {
                family.best.as_ref().is_some_and(|found| {
                    found.timeline.confident
                        && can_stop(family, found, &family.target, self.aggressive)
                        && family.best_score.is_finite()
                        && !self.queue.iter().any(|it| it.score >= family.best_score)
                        && !self.active.values().any(|score| *score >= family.best_score)
                })
            })
    }

    /// The end of `findTimelineRetime`: the best confident family, else the forced references;
    /// the winner is the family member registered first (`members.minByOrNull { it.index }`),
    /// with the match moved onto it when it is a shifted copy (`reuseShiftEquivalentMatch`).
    pub fn finish(mut self, selected: Option<usize>) -> Outcome {
        let mut winner = self.best_family.and_then(|index| {
            let found = self.families[index].best.take()?;
            found.timeline.confident.then_some((index, found))
        });
        if winner.is_none() && !self.fallback.is_empty() {
            winner = forced_fallback(&self.families, self.fallback);
        }
        let Some((index, found)) = winner else {
            // Only a selected subtitle that clearly fits none of the references it was tried
            // against is reported as out of sync; anything less certain stays inconclusive.
            let confirmed = selected.is_some_and(|selected| {
                self.families
                    .iter()
                    .find(|family| family.members.iter().any(|member| member.0 == selected))
                    .is_some_and(|family| {
                        family.evaluated > 0
                            && family.no_fit_pairs == family.evaluated
                            && (family.abandoned || family.evaluated >= family.ranked.len())
                    })
            });
            return if confirmed {
                Outcome::NoFit
            } else {
                Outcome::Inconclusive
            };
        };
        let family = &self.families[index];
        let member = family
            .members
            .iter()
            .min_by_key(|member| member.0)
            .expect("a family has its representative");
        let mut timeline = found.timeline;
        if member.0 != family.representative
            && let Some(shift) = constant_shift(&family.target, &member.1)
            && timeline.cues.len() == member.1.len()
        {
            timeline.alignment_intercept_ms -= timeline.alignment_scale * shift as f64;
        }
        Outcome::Found(member.0, Box::new(timeline))
    }
}

/// `evaluateForcedReferenceFallback`: every family against every forced reference, fast path
/// for each family's preflight champion only.
fn forced_fallback<'a>(families: &[Family<'a>], fallback: &'a [Track]) -> Option<(usize, Match<'a>)> {
    let forced: Vec<&Track> = fallback.iter().collect();
    let mut best: Option<(usize, Match<'a>)> = None;
    for (index, family) in families.iter().enumerate() {
        let target = family.target.as_slice();
        let initial = rank(target, &forced, None);
        let (champion, hints) = preflight(&initial, target, false, usize::MAX);
        for entry in rank(target, &forced, champion.as_deref()) {
            let is_champion = champion.as_deref() == Some(entry.track.key.as_str());
            let Some(found) = evaluate(&entry, target, &hints, is_champion) else {
                continue;
            };
            let same = best.as_ref().is_some_and(|it| it.0 == index);
            if found.timeline.confident
                && better(&found, best.as_ref().map(|it| &it.1), same.then_some(target))
            {
                best = Some((index, found));
            }
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::autosync::activity::tests::dialogue;

    fn track(key: &str, label: &str, cues: Vec<Span>) -> Track {
        Track {
            key: key.into(),
            label: label.into(),
            cues,
            ..Track::default()
        }
    }

    #[test]
    fn affinity_prefers_the_matching_reference() {
        let reference = dialogue(300, 71);
        let target: Vec<Span> = reference
            .iter()
            .map(|&(start, end)| (start + 1_200, end + 1_200))
            .collect();
        assert!(cheap_affinity(&reference, &target) > 0.9);
        assert!(cheap_affinity(&dialogue(300, 72), &target) < cheap_affinity(&reference, &target));
    }

    /// `findTimelineRetime` picks the family member registered first
    /// (`AutomaticSubtitleSync.kt:1195-1197`) and moves the representative's match onto it
    /// (`reuseShiftEquivalentMatch`), whatever order the candidates loaded in.
    #[test]
    fn winner_is_the_first_registered_member_of_its_family() {
        let base = dialogue(300, 71);
        let target: Vec<Span> = base
            .iter()
            .map(|&(start, end)| (start + 1_200, end + 1_200))
            .collect();
        let shifted: Vec<Span> = target
            .iter()
            .map(|&(start, end)| (start + 500, end + 500))
            .collect();
        let references = vec![track("mkv-cues:2", "English", base.clone())];
        let activities = crate::autosync::index_cache::activity_map(&references, &[]);
        let mut search = Search::new(&references, &[], &activities, true);
        // Index 2 loads first and represents the family; index 0 joins it later.
        search.admit(2, target);
        search.admit(0, shifted);
        while !search.should_stop() {
            let Some(job) = search.start_pair() else { break };
            let result = job.evaluate();
            search.record(&job, result);
        }
        let Outcome::Found(index, timeline) = search.finish(Some(2)) else {
            panic!("match");
        };
        assert_eq!(index, 0);
        assert!(
            (timeline.alignment_intercept_ms + 1_700.0).abs() < 50.0,
            "{}",
            timeline.alignment_intercept_ms
        );
    }

    #[test]
    fn equal_fits_fall_back_to_the_lowest_key() {
        let base = dialogue(300, 71);
        let target: Vec<Span> = base
            .iter()
            .map(|&(start, end)| (start + 1_200, end + 1_200))
            .collect();
        let references = vec![
            track(
                "mkv-cues:3",
                "English",
                base.iter()
                    .map(|&(start, end)| (start + 4_000, end + 4_000))
                    .collect(),
            ),
            track("mkv-cues:2", "English", base.clone()),
        ];
        let activities = crate::autosync::index_cache::activity_map(&references, &[]);
        let Outcome::Found(index, timeline) =
            best_candidate(&[target], 0, &references, &[], &activities, true)
        else {
            panic!("match");
        };
        assert_eq!(index, 0);
        assert!(timeline.confident);
        assert_eq!(timeline.cues[0], base[0]);
    }
}
