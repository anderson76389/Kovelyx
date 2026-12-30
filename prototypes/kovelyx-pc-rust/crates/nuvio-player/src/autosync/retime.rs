//! Structural DP and confidence gates from `AutoSyncTimelineRetimer` at `3bc13a527`
//! (`retimeWithSeed`, `fillBandedDp`, `backtrackDpGroups`, `buildRetimeResultFromGroups`,
//! `finalizeDiscoveredResult`, `refineValidatedDelayOffset`, coverage helpers) and the
//! proven-delay fast path of `retime`.

use super::Span;
use super::activity::{self, DelayOnly, Prepared};
use super::cancel;
use std::collections::BTreeSet;

const MIN_CUES: usize = 4;
const BAND_RADIUS_CUES: usize = 28;
const DP_MAX_GAP_BRIDGE_CUES: usize = 250;
const SKIP_REFERENCE_COST: f64 = 1.35;
const SKIP_TARGET_COST: f64 = 1.85;
const GROUP_COMPLEXITY_COST: f64 = 0.10;
const INV_START_END_TOLERANCE_MS: f64 = 1.0 / 1_250.0;
const INV_MIDPOINT_TOLERANCE_MS: f64 = 1.0 / 1_500.0;
const INV_DURATION_TOLERANCE_MS: f64 = 1.0 / 2_000.0;
const MAX_GROUP_COST: f64 = 8.0;
const MIN_TARGET_COVERAGE: f64 = 0.84;
const MIN_MATCHED_TARGET_CUES: usize = 20;
const MAX_AVERAGE_GROUP_COST: f64 = 2.35;
const MAX_LONGEST_TARGET_SKIP_RUN: usize = 12;
const LOCAL_SHIFT_RADIUS_GROUPS: usize = 3;
const LOCAL_SHIFT_MAX_DEVIATION_MS: i64 = 250;
const ACTIVITY_MIN_SCORE: f64 = 0.55;
const ACTIVITY_MIN_MARGIN: f64 = 0.02;
const DELAY_REFINEMENT_MIN_GROUPS: usize = 8;
const DELAY_REFINEMENT_MAX_DELTA_MS: f64 = 500.0;
const DELAY_ONLY_FAST_PATH_MIN_SCORE: f64 = 0.90;
const DELAY_ONLY_FAST_PATH_MIN_MARGIN: f64 = 0.04;
const DELAY_ONLY_FAST_PATH_REQUIRED_SEGMENTS: usize = 3;
const ACTIVITY_TIE_SCORE_EPSILON: f64 = 0.002;
const SMALL_SAMPLE_CUE_LIMIT: usize = 8;
const SMALL_SAMPLE_ACTIVITY_MIN_SCORE: f64 = 0.72;
const SMALL_SAMPLE_ACTIVITY_MIN_MARGIN: f64 = 0.03;
const SMALL_SAMPLE_REQUIRED_COVERAGE_SEGMENTS: usize = 2;
const DISCOVERED_MIN_TARGET_COVERAGE: f64 = 0.90;
const DISCOVERED_MAX_AVERAGE_GROUP_COST: f64 = 1.10;
const DISCOVERED_MIN_SIMPLE_GROUP_RATIO: f64 = 0.55;
const SEGMENTATION_IMBALANCE_RATIO: f64 = 1.60;
const SEGMENTATION_MIN_TIMELINE_COVERAGE: f64 = 0.80;
const COVERAGE_SEGMENT_MIN_COVERAGE: f64 = 0.72;
const COVERAGE_SEGMENT_MAX_AVERAGE_COST: f64 = 1.35;
const COVERAGE_SEGMENT_MIN_GROUPS: usize = 4;
const ASYMMETRIC_EXTRA_TARGET_MIN_CUES: usize = 20;
const ASYMMETRIC_EXTRA_TARGET_MIN_REF_COVERAGE: f64 = 0.90;
const ASYMMETRIC_EXTRA_TARGET_MIN_TARGET_COVERAGE: f64 = 0.65;
const ASYMMETRIC_EXTRA_TARGET_MAX_AVERAGE_GROUP_COST: f64 = 0.85;
const REF_COVERAGE_SEGMENT_MIN_COVERAGE: f64 = 0.78;
const REF_COVERAGE_SEGMENT_MAX_AVERAGE_COST: f64 = 1.15;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Code {
    Unreachable,
    Start,
    SkipRef,
    SkipTgt,
    Group(usize, usize),
}

/// Port of `AutoSyncCueGroup`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Group {
    pub reference_start: usize,
    pub reference_count: usize,
    pub target_start: usize,
    pub target_count: usize,
    pub cost: f64,
}

/// Port of `AutoSyncTimelineRetimeResult` (fields used so far).
#[derive(Clone, Debug, Default)]
pub(super) struct Retimed {
    /// New (start, end) per target cue, in target order.
    pub cues: Vec<Span>,
    pub groups: Vec<Group>,
    pub target_coverage: f64,
    pub reference_coverage: f64,
    pub skipped_target: usize,
    pub longest_target_skip_run: usize,
    pub average_group_cost: f64,
    /// 1:1, 1:2, 2:1, 1:3, 3:1, 2:2.
    pub counts: [usize; 6],
    pub confident: bool,
    pub alignment_scale: f64,
    pub alignment_intercept_ms: f64,
    pub median_group_residual_ms: f64,
    pub simple_group_ratio: f64,
    /// Activity peak margin of the alignment (`activityMargin`), read by the no-fit tracker.
    pub activity_margin: f64,
    pub reject: Vec<String>,
}

impl Retimed {
    /// Port of `maxAlignmentShiftMs`.
    pub fn max_alignment_shift_ms(&self, target: &[Span]) -> f64 {
        let shift =
            |time: i64| ((self.alignment_scale - 1.0) * time as f64 + self.alignment_intercept_ms).abs();
        match (target.first(), target.last()) {
            (Some(first), Some(last)) => shift(first.0).max(shift(last.0)),
            _ => self.alignment_intercept_ms.abs(),
        }
    }
}

fn group_cost_terms(start_error: f64, reference: (f64, f64), target: (f64, f64), estimated: bool) -> f64 {
    let (reference_start, reference_end) = reference;
    let (target_start, target_end) = target;
    let end_error = (reference_end - target_end).abs() * INV_START_END_TOLERANCE_MS;
    let midpoint_error = ((reference_start + reference_end) * 0.5 - (target_start + target_end) * 0.5).abs()
        * INV_MIDPOINT_TOLERANCE_MS;
    let duration_error = ((reference_end - reference_start).max(1.0) - (target_end - target_start).max(1.0))
        .abs()
        * INV_DURATION_TOLERANCE_MS;
    if estimated {
        start_error * 0.58 + end_error * 0.16 + midpoint_error * 0.16 + duration_error * 0.10
    } else {
        start_error * 0.34 + end_error * 0.34 + midpoint_error * 0.18 + duration_error * 0.14
    }
}

struct Dp<'a> {
    reference: &'a [Span],
    starts: Vec<f64>,
    ends: Vec<f64>,
    estimated_prefix: Vec<usize>,
    target_starts: Vec<f64>,
    target_ends: Vec<f64>,
    row_start: Vec<usize>,
    row_end: Vec<usize>,
    row_offset: Vec<usize>,
}

impl Dp<'_> {
    fn estimated(&self, from: usize, to: usize) -> bool {
        !self.estimated_prefix.is_empty() && self.estimated_prefix[to] != self.estimated_prefix[from]
    }

    fn cell(&self, row: usize, reference: usize) -> Option<usize> {
        (row < self.row_start.len() && (self.row_start[row]..=self.row_end[row]).contains(&reference))
            .then(|| self.row_offset[row] + reference - self.row_start[row])
    }

    /// Port of `groupCost`.
    fn group_cost(
        &self,
        reference: usize,
        reference_count: usize,
        target: usize,
        target_count: usize,
    ) -> f64 {
        let reference_start = self.starts[reference];
        let target_start = self.target_starts[target];
        group_cost_terms(
            (reference_start - target_start).abs() * INV_START_END_TOLERANCE_MS,
            (reference_start, self.ends[reference + reference_count - 1]),
            (target_start, self.target_ends[target + target_count - 1]),
            self.estimated(reference, reference + reference_count),
        )
    }

    /// Port of `fillBandedDp` (dense band storage, same visiting order and tie rule).
    fn fill(&self, costs: &mut [f64], codes: &mut [Code]) -> Option<usize> {
        let reference_size = self.reference.len();
        let target_size = self.target_starts.len();
        costs[0] = 0.0;
        codes[0] = Code::Start;
        let relax =
            |costs: &mut [f64], codes: &mut [Code], cell: Option<usize>, candidate: f64, code: Code| {
                if let Some(cell) = cell
                    && candidate + 1e-9 < costs[cell]
                {
                    costs[cell] = candidate;
                    codes[cell] = code;
                }
            };
        for t in 0..=target_size {
            if t & 15 == 0 && cancel::requested() {
                return None;
            }
            for r in self.row_start[t]..=self.row_end[t] {
                let here = self.row_offset[t] + r - self.row_start[t];
                let cost = costs[here];
                if cost.is_infinite() {
                    continue;
                }
                if r < self.row_end[t] {
                    relax(
                        costs,
                        codes,
                        Some(here + 1),
                        cost + SKIP_REFERENCE_COST,
                        Code::SkipRef,
                    );
                }
                if t < target_size {
                    relax(
                        costs,
                        codes,
                        self.cell(t + 1, r),
                        cost + SKIP_TARGET_COST,
                        Code::SkipTgt,
                    );
                }
                if t >= target_size || r >= reference_size {
                    continue;
                }
                let start_error = (self.starts[r] - self.target_starts[t]).abs() * INV_START_END_TOLERANCE_MS;
                if start_error * 0.34 > MAX_GROUP_COST {
                    continue;
                }
                // Upstream order: 1:1, 1:2, 1:3, 2:1, 2:2, 3:1.
                for (rc, tc, complexity) in [
                    (1, 1, 0.0),
                    (1, 2, GROUP_COMPLEXITY_COST),
                    (1, 3, GROUP_COMPLEXITY_COST * 2.0),
                    (2, 1, GROUP_COMPLEXITY_COST),
                    (2, 2, GROUP_COMPLEXITY_COST * 2.0),
                    (3, 1, GROUP_COMPLEXITY_COST * 2.0),
                ] {
                    if r + rc > reference_size || t + tc > target_size {
                        continue;
                    }
                    let Some(cell) = self.cell(t + tc, r + rc) else {
                        continue;
                    };
                    let estimated = self.estimated(r, r + rc);
                    let lower = cost + start_error * if estimated { 0.58 } else { 0.34 } + complexity;
                    if lower + 1e-9 >= costs[cell] {
                        continue;
                    }
                    let group = group_cost_terms(
                        start_error,
                        (self.starts[r], self.ends[r + rc - 1]),
                        (self.target_starts[t], self.target_ends[t + tc - 1]),
                        estimated,
                    );
                    if group <= MAX_GROUP_COST {
                        relax(
                            costs,
                            codes,
                            Some(cell),
                            cost + group + complexity,
                            Code::Group(rc, tc),
                        );
                    }
                }
            }
        }
        let mut best: Option<(usize, f64)> = None;
        for r in self.row_start[target_size]..=self.row_end[target_size] {
            let cost = costs[self.row_offset[target_size] + r - self.row_start[target_size]];
            if cost < best.map_or(f64::INFINITY, |it| it.1) {
                best = Some((r, cost));
            }
        }
        best.map(|it| it.0)
    }

    /// Port of `backtrackDpGroups`.
    fn backtrack(&self, codes: &[Code], best: usize) -> Option<(Vec<Group>, f64, [usize; 6])> {
        let target_size = self.target_starts.len();
        let (mut r, mut t) = (best, target_size);
        let limit = (target_size + 1) * 8 + best * 2 + 32;
        let mut groups = Vec::new();
        let mut counts = [0; 6];
        let mut sum = 0.0;
        let mut guard = 0;
        while r != 0 || t != 0 {
            guard += 1;
            if guard > limit {
                return None;
            }
            match codes[self.cell(t, r)?] {
                Code::SkipRef => r = r.checked_sub(1)?,
                Code::SkipTgt => t = t.checked_sub(1)?,
                Code::Group(rc, tc) => {
                    let slot = match (rc, tc) {
                        (1, 1) => 0,
                        (1, 2) => 1,
                        (2, 1) => 2,
                        (1, 3) => 3,
                        (3, 1) => 4,
                        _ => 5,
                    };
                    counts[slot] += 1;
                    let (from_r, from_t) = (r.checked_sub(rc)?, t.checked_sub(tc)?);
                    let cost = self.group_cost(from_r, rc, from_t, tc);
                    sum += cost;
                    groups.push(Group {
                        reference_start: from_r,
                        reference_count: rc,
                        target_start: from_t,
                        target_count: tc,
                        cost,
                    });
                    (r, t) = (from_r, from_t);
                }
                Code::Start | Code::Unreachable => return None,
            }
        }
        if groups.is_empty() {
            return None;
        }
        groups.reverse();
        Some((groups, sum, counts))
    }
}

/// Port of `rejectLocalShiftOutliers`.
fn reject_local_shift_outliers(shifts: &[i64]) -> Vec<i64> {
    let window = LOCAL_SHIFT_RADIUS_GROUPS * 2 + 1;
    if shifts.len() < window {
        return shifts.to_vec();
    }
    (0..shifts.len())
        .map(|index| {
            let from = index.saturating_sub(LOCAL_SHIFT_RADIUS_GROUPS);
            let to = (shifts.len() - 1).min(index + LOCAL_SHIFT_RADIUS_GROUPS);
            let mut local = shifts[from..=to].to_vec();
            local.sort_unstable();
            let median = local[local.len() / 2];
            if (shifts[index] - median).abs() <= LOCAL_SHIFT_MAX_DEVIATION_MS {
                shifts[index]
            } else {
                median
            }
        })
        .collect()
}

fn longest_false_run(values: &[bool]) -> usize {
    let (mut longest, mut current) = (0, 0);
    for &value in values {
        current = if value { 0 } else { current + 1 };
        longest = longest.max(current);
    }
    longest
}

/// Port of `retimeWithSeed` + `buildRetimeResultFromGroups`.
pub(super) fn retime_with_seed(
    reference: &[Span],
    target: &[Span],
    scale: f64,
    intercept_ms: f64,
    estimated: &BTreeSet<i64>,
) -> Option<Retimed> {
    let (reference_size, target_size) = (reference.len(), target.len());
    if reference_size < MIN_CUES
        || target_size < MIN_CUES
        || !scale.is_finite()
        || !(0.85..=1.15).contains(&scale)
        || !intercept_ms.is_finite()
    {
        return None;
    }
    let mut estimated_prefix = Vec::new();
    if !estimated.is_empty() {
        estimated_prefix.push(0);
    }
    for (index, cue) in reference.iter().enumerate() {
        if index & 0xFF == 0 && cancel::requested() {
            return None;
        }
        if !estimated.is_empty() {
            estimated_prefix.push(estimated_prefix.last().unwrap() + usize::from(estimated.contains(&cue.0)));
        }
    }
    let mut target_starts: Vec<f64> = Vec::with_capacity(target_size);
    let mut target_ends: Vec<f64> = Vec::with_capacity(target_size);
    for (index, cue) in target.iter().enumerate() {
        if index & 0xFF == 0 && cancel::requested() {
            return None;
        }
        target_starts.push(cue.0 as f64 * scale + intercept_ms);
        target_ends.push(cue.1 as f64 * scale + intercept_ms);
    }
    let lower_bound = |time: i64| reference.partition_point(|cue| cue.0 < time);
    let mut centers: Vec<usize> = target_starts
        .iter()
        .map(|start| lower_bound((start.round() as i64).max(0)))
        .collect();
    centers.push(lower_bound((target_ends[target_size - 1].round() as i64).max(0)));
    let (mut row_start, mut row_end, mut row_offset) = (Vec::new(), Vec::new(), Vec::new());
    let mut total = 0;
    for t in 0..=target_size {
        let mut start = if t == 0 {
            0
        } else {
            centers[t].saturating_sub(BAND_RADIUS_CUES)
        };
        let end = reference_size.min(centers[t] + BAND_RADIUS_CUES);
        if t > 0
            && (BAND_RADIUS_CUES + 1..=DP_MAX_GAP_BRIDGE_CUES)
                .contains(&centers[t].wrapping_sub(centers[t - 1]))
        {
            start = start.min(centers[t - 1].saturating_sub(BAND_RADIUS_CUES));
        }
        row_start.push(start);
        row_end.push(end);
        row_offset.push(total);
        total += end - start + 1;
    }
    let dp = Dp {
        reference,
        starts: reference.iter().map(|cue| cue.0 as f64).collect(),
        ends: reference.iter().map(|cue| cue.1 as f64).collect(),
        estimated_prefix,
        target_starts,
        target_ends,
        row_start,
        row_end,
        row_offset,
    };
    let mut costs = vec![f64::INFINITY; total];
    let mut codes = vec![Code::Unreachable; total];
    let best = dp.fill(&mut costs, &mut codes)?;
    let (groups, sum, counts) = dp.backtrack(&codes, best)?;

    let mut matched_target = vec![false; target_size];
    let mut matched_reference = vec![false; reference_size];
    for group in &groups {
        matched_target[group.target_start..group.target_start + group.target_count].fill(true);
        matched_reference[group.reference_start..group.reference_start + group.reference_count].fill(true);
    }
    let matched_target_count = matched_target.iter().filter(|it| **it).count();
    let matched_reference_count = matched_reference.iter().filter(|it| **it).count();

    let mut cues: Vec<Span> = (0..target_size)
        .map(|index| {
            let start = (dp.target_starts[index].round() as i64).max(0);
            (start, (dp.target_ends[index].round() as i64).max(start + 1))
        })
        .collect();
    let raw: Vec<i64> = groups
        .iter()
        .map(|group| reference[group.reference_start].0 - cues[group.target_start].0)
        .collect();
    for (group, shift) in groups.iter().zip(reject_local_shift_outliers(&raw)) {
        for cue in &mut cues[group.target_start..group.target_start + group.target_count] {
            let duration = (cue.1 - cue.0).max(1);
            cue.0 = (cue.0 + shift).max(0);
            cue.1 = cue.0 + duration;
        }
    }
    let mut previous = i64::MIN;
    for cue in &mut cues {
        cue.0 = cue.0.max(previous);
        cue.1 = cue.1.max(cue.0 + 1);
        previous = cue.0;
    }
    for index in 0..target_size.saturating_sub(1) {
        if target[index].1 > target[index + 1].0 {
            continue;
        }
        let next = cues[index + 1].0;
        if cues[index].1 > next && next > cues[index].0 {
            cues[index].1 = next;
        }
    }

    let target_coverage = matched_target_count as f64 / target_size as f64;
    let average_group_cost = sum / groups.len() as f64;
    let longest_target_skip_run = longest_false_run(&matched_target);
    let mut residuals: Vec<f64> = groups
        .iter()
        .map(|group| (dp.starts[group.reference_start] - dp.target_starts[group.target_start]).abs())
        .collect();
    residuals.sort_by(f64::total_cmp);
    let min_matched = MIN_MATCHED_TARGET_CUES.min(target_size);
    let mut reject = Vec::new();
    if matched_target_count < min_matched {
        reject.push(format!("matchedTarget={matched_target_count}<{min_matched}"));
    }
    if target_coverage < MIN_TARGET_COVERAGE {
        reject.push(format!(
            "targetCoverage={target_coverage:.3}<{MIN_TARGET_COVERAGE}"
        ));
    }
    if average_group_cost > MAX_AVERAGE_GROUP_COST {
        reject.push(format!(
            "avgGroupCost={average_group_cost:.3}>{MAX_AVERAGE_GROUP_COST}"
        ));
    }
    if longest_target_skip_run > MAX_LONGEST_TARGET_SKIP_RUN {
        reject.push(format!(
            "targetSkipRun={longest_target_skip_run}>{MAX_LONGEST_TARGET_SKIP_RUN}"
        ));
    }
    Some(Retimed {
        cues,
        median_group_residual_ms: residuals[residuals.len() / 2],
        groups,
        target_coverage,
        reference_coverage: matched_reference_count as f64 / reference_size as f64,
        skipped_target: target_size - matched_target_count,
        longest_target_skip_run,
        average_group_cost,
        counts,
        confident: reject.is_empty(),
        alignment_scale: scale,
        alignment_intercept_ms: intercept_ms,
        simple_group_ratio: 0.0,
        activity_margin: 0.0,
        reject,
    })
}

/// Port of `computeCoverageSegmentsPassed`.
fn coverage_segments(
    result: &Retimed,
    size: usize,
    use_reference: bool,
    min_coverage: f64,
    max_cost: f64,
) -> usize {
    if size < MIN_CUES || result.groups.is_empty() {
        return 0;
    }
    let mut matched = vec![false; size];
    let (mut sums, mut counts) = ([0.0; 3], [0usize; 3]);
    for group in &result.groups {
        let (start, count) = if use_reference {
            (group.reference_start, group.reference_count)
        } else {
            (group.target_start, group.target_count)
        };
        matched[start..(start + count).min(size)].fill(true);
        let segment = ((start + (count - 1) / 2) * 3 / size.max(1)).min(2);
        sums[segment] += group.cost;
        counts[segment] += 1;
    }
    (0..3)
        .filter(|&segment| {
            let start = segment * size / 3;
            let end = if segment == 2 {
                size
            } else {
                (segment + 1) * size / 3
            };
            let length = (end - start).max(1);
            let hits = matched[start..end].iter().filter(|it| **it).count();
            let average = if counts[segment] == 0 {
                f64::INFINITY
            } else {
                sums[segment] / counts[segment] as f64
            };
            hits as f64 / length as f64 >= min_coverage
                && average <= max_cost
                && counts[segment] >= COVERAGE_SEGMENT_MIN_GROUPS.min(length)
        })
        .count()
}

/// Port of `structuralGroupRatio`.
fn structural_ratio(result: &Retimed, reference_size: usize, target_size: usize) -> f64 {
    if result.groups.is_empty() {
        return 0.0;
    }
    let [one_one, one_two, two_one, one_three, three_one, two_two] = result.counts;
    let mut compatible = one_one + one_two + two_one + two_two;
    if result.target_coverage >= SEGMENTATION_MIN_TIMELINE_COVERAGE
        && result.reference_coverage >= SEGMENTATION_MIN_TIMELINE_COVERAGE
    {
        if reference_size as f64 / target_size.max(1) as f64 >= SEGMENTATION_IMBALANCE_RATIO {
            compatible += three_one;
        }
        if target_size as f64 / reference_size.max(1) as f64 >= SEGMENTATION_IMBALANCE_RATIO {
            compatible += one_three;
        }
    }
    compatible as f64 / result.groups.len() as f64
}

/// Port of `finalizeDiscoveredResult`.
#[allow(clippy::too_many_arguments)]
fn finalize_discovered(
    mut result: Retimed,
    reference_size: usize,
    target_size: usize,
    scale: f64,
    intercept_ms: f64,
    activity_score: f64,
    activity_margin: f64,
    delay_only: bool,
    allow_ambiguous_delay_only_margin: bool,
) -> Retimed {
    let segments = coverage_segments(
        &result,
        target_size,
        false,
        COVERAGE_SEGMENT_MIN_COVERAGE,
        COVERAGE_SEGMENT_MAX_AVERAGE_COST,
    );
    let simple = structural_ratio(&result, reference_size, target_size);
    let small = target_size < SMALL_SAMPLE_CUE_LIMIT;
    let required_score = if small {
        SMALL_SAMPLE_ACTIVITY_MIN_SCORE
    } else {
        ACTIVITY_MIN_SCORE
    };
    let required_margin = if small {
        SMALL_SAMPLE_ACTIVITY_MIN_MARGIN
    } else {
        ACTIVITY_MIN_MARGIN
    };
    let required_segments = if small {
        SMALL_SAMPLE_REQUIRED_COVERAGE_SEGMENTS
    } else {
        3
    };
    let margin_accepted =
        activity_margin >= required_margin || (delay_only && allow_ambiguous_delay_only_margin);
    let matched = target_size - result.skipped_target;
    let min_matched = MIN_MATCHED_TARGET_CUES.min(target_size);
    let skip_run_only = !result.confident
        && result.longest_target_skip_run > MAX_LONGEST_TARGET_SKIP_RUN
        && matched >= min_matched
        && result.target_coverage >= MIN_TARGET_COVERAGE
        && result.average_group_cost <= MAX_AVERAGE_GROUP_COST;
    let needs_asymmetric = result.target_coverage < DISCOVERED_MIN_TARGET_COVERAGE
        || segments < required_segments
        || !result.confident;
    let asymmetric = needs_asymmetric
        && reference_size >= ASYMMETRIC_EXTRA_TARGET_MIN_CUES
        && target_size >= ASYMMETRIC_EXTRA_TARGET_MIN_CUES
        && matched >= min_matched
        && result.reference_coverage >= ASYMMETRIC_EXTRA_TARGET_MIN_REF_COVERAGE
        && result.target_coverage >= ASYMMETRIC_EXTRA_TARGET_MIN_TARGET_COVERAGE
        && result.average_group_cost <= ASYMMETRIC_EXTRA_TARGET_MAX_AVERAGE_GROUP_COST
        && simple >= DISCOVERED_MIN_SIMPLE_GROUP_RATIO
        && activity_score >= required_score
        && margin_accepted
        && coverage_segments(
            &result,
            reference_size,
            true,
            REF_COVERAGE_SEGMENT_MIN_COVERAGE,
            REF_COVERAGE_SEGMENT_MAX_AVERAGE_COST,
        ) >= 3;
    let mut reject = Vec::new();
    if !skip_run_only && !asymmetric {
        reject.append(&mut result.reject);
    }
    if activity_score < required_score {
        reject.push(format!("activityScore={activity_score:.3}<{required_score}"));
    }
    if !margin_accepted {
        reject.push(format!("activityMargin={activity_margin:.3}<{required_margin}"));
    }
    if !asymmetric && segments < required_segments {
        reject.push(format!("coverageSegments={segments}<{required_segments}"));
    }
    if !asymmetric && result.target_coverage < DISCOVERED_MIN_TARGET_COVERAGE {
        reject.push(format!(
            "targetCoverage={:.3}<{DISCOVERED_MIN_TARGET_COVERAGE}",
            result.target_coverage
        ));
    }
    if result.average_group_cost > DISCOVERED_MAX_AVERAGE_GROUP_COST {
        reject.push(format!(
            "avgGroupCost={:.3}>{DISCOVERED_MAX_AVERAGE_GROUP_COST}",
            result.average_group_cost
        ));
    }
    if simple < DISCOVERED_MIN_SIMPLE_GROUP_RATIO {
        reject.push(format!(
            "simpleRatio={simple:.3}<{DISCOVERED_MIN_SIMPLE_GROUP_RATIO}"
        ));
    }
    let mut unique = Vec::new();
    for reason in reject {
        if !unique.contains(&reason) {
            unique.push(reason);
        }
    }
    result.confident = unique.is_empty();
    result.reject = unique;
    result.alignment_scale = scale;
    result.alignment_intercept_ms = intercept_ms;
    result.simple_group_ratio = simple;
    result.activity_margin = activity_margin;
    result
}

/// Port of `refineValidatedDelayOffset`.
fn refine_validated_delay_offset(reference: &[Span], target: &[Span], groups: &[Group], current: f64) -> f64 {
    if groups.len() < DELAY_REFINEMENT_MIN_GROUPS {
        return current;
    }
    let one_to_one = groups
        .iter()
        .filter(|group| group.reference_count == 1 && group.target_count == 1)
        .count();
    let only_one_to_one = one_to_one >= DELAY_REFINEMENT_MIN_GROUPS;
    let mut diffs: Vec<f64> = groups
        .iter()
        .filter(|group| !only_one_to_one || (group.reference_count == 1 && group.target_count == 1))
        .map(|group| (reference[group.reference_start].0 - target[group.target_start].0) as f64)
        .collect();
    diffs.sort_by(f64::total_cmp);
    let count = diffs.len();
    let median = if count % 2 == 1 {
        diffs[count / 2]
    } else {
        (diffs[count / 2 - 1] + diffs[count / 2]) * 0.5
    };
    if median.is_finite() && (median - current).abs() <= DELAY_REFINEMENT_MAX_DELTA_MS {
        median
    } else {
        current
    }
}

/// Port of `shouldRelaxDelayOnlyMargin`.
pub(super) fn should_relax_delay_only_margin(
    sdh_reference: bool,
    reference_size: usize,
    target_size: usize,
) -> bool {
    sdh_reference || reference_size * 2 >= target_size * 3
}

const ACTIVITY_WIDE_MAX_OFFSET_MS: i64 = 600_000;
const ACTIVITY_DISTINCT_TRANSFORM_MS: f64 = 3_000.0;
const ACTIVITY_SCALE_DEDUP: f64 = 0.00035;
const PARTIAL_TARGET_SPAN_RATIO: f64 = 0.75;
const DELAY_ONLY_SCALE_TOLERANCE: f64 = 0.0015;
const DELAY_ONLY_MAX_DRIFT_MS: f64 = 600.0;
const DELAY_ONLY_CLOSE_SCORE_MAX_DRIFT_MS: f64 = 1_000.0;
const DELAY_ONLY_CLOSE_SCORE_EPSILON: f64 = 0.015;
const AFFINE_REFINE_MIN_GROUPS: usize = 30;
const AFFINE_REFINE_TRIGGER_RESIDUAL_MS: f64 = 250.0;
const ESTIMATED_END_UNIT_SCALE_MIN_START_AGREEMENT: f64 = 0.28;
const ESTIMATED_END_UNIT_SCALE_START_AGREEMENT_MARGIN: f64 = 0.10;
const AFFINE_REFINE_MIN_SCALE_DELTA: f64 = 0.00015;
const AFFINE_REFINE_MIN_INTERCEPT_DELTA_MS: f64 = 150.0;
const WIDE_PROBE_SCALES: [f64; 3] = [1.0, 25.0 / 23.976, 23.976 / 25.0];

/// Port of `ActivityAlignment`.
struct Alignment {
    scale: f64,
    intercept_ms: f64,
    score: f64,
    margin: f64,
    seed: Option<activity::Seed>,
}

/// Port of `activityScaleCandidates`: common FPS ratios plus the full and p10..p90 span ratios.
fn scale_candidates(reference: &[Span], target: &[Span]) -> Vec<f64> {
    let mut candidates = vec![
        1.0,
        25.0 / 23.976,
        23.976 / 25.0,
        25.0 / 24.0,
        24.0 / 25.0,
        24.0 / 23.976,
        23.976 / 24.0,
    ];
    let in_range = |value: f64| (activity::MIN_SCALE..=activity::MAX_SCALE).contains(&value);
    let reference_span = reference[reference.len() - 1].0 - reference[0].0;
    let target_span = target[target.len() - 1].0 - target[0].0;
    if reference_span > 0 && target_span > 0 {
        let ratio = reference_span as f64 / target_span as f64;
        if in_range(ratio) {
            candidates.push(ratio);
        }
    }
    if reference.len() >= 20 && target.len() >= 20 {
        let reference_trim = reference[reference.len() * 9 / 10].0 - reference[reference.len() / 10].0;
        let target_trim = target[target.len() * 9 / 10].0 - target[target.len() / 10].0;
        if reference_trim > 0 && target_trim > 0 {
            let ratio = reference_trim as f64 / target_trim as f64;
            if in_range(ratio) && candidates.iter().all(|it| (it - ratio).abs() >= 0.0012) {
                candidates.push(ratio);
            }
        }
    }
    let mut sorted: Vec<f64> = candidates
        .into_iter()
        .filter(|it| it.is_finite() && in_range(*it))
        .collect();
    sorted.sort_by(f64::total_cmp);
    let mut unique: Vec<f64> = Vec::new();
    for candidate in sorted {
        if unique
            .iter()
            .all(|it| (it - candidate).abs() >= ACTIVITY_SCALE_DEDUP)
        {
            unique.push(candidate);
        }
    }
    unique
}

fn scaled_coarse(target_activity: &Prepared, target: &[Span], scale: f64) -> Option<activity::Timeline> {
    if scale == 1.0 {
        Some(target_activity.coarse.clone())
    } else {
        activity::timeline(target, scale, activity::COARSE_BIN_MS)
    }
}

/// Port of `discoverActivityAlignment` (without preflight evidence).
fn discover(
    reference: &[Span],
    target: &[Span],
    reference_activity: &Prepared,
    target_activity: &Prepared,
    max_offset_ms: i64,
) -> Option<Alignment> {
    if reference.len() < MIN_CUES || target.len() < MIN_CUES {
        return None;
    }
    let scales = scale_candidates(reference, target);
    let mut per_scale: Vec<Option<(i32, Vec<Option<f64>>)>> = Vec::with_capacity(scales.len());
    let mut best: Option<(usize, usize, f64)> = None;
    let mut unit: Option<(usize, usize, f64)> = None;
    for (scale_index, &scale) in scales.iter().enumerate() {
        if cancel::requested() {
            return None;
        }
        let Some(target_coarse) = scaled_coarse(target_activity, target, scale) else {
            per_scale.push(None);
            continue;
        };
        let (first, scores, scale_best) =
            activity::coarse_scores(&reference_activity.coarse, &target_coarse, max_offset_ms);
        if let Some(index) = scale_best {
            let value = scores[index].unwrap_or(f64::NEG_INFINITY);
            if scale == 1.0 && unit.is_none_or(|it| value > it.2) {
                unit = Some((scale_index, index, value));
            }
            if best.is_none_or(|it| value > it.2) {
                best = Some((scale_index, index, value));
            }
        }
        per_scale.push(Some((first, scores)));
    }
    let (best_scale_index, best_offset_index, best_score) = best?;
    let best_scale = scales[best_scale_index];
    let (best_first, best_scores) = per_scale[best_scale_index].as_ref()?;
    let best_intercept = i64::from(best_first + best_offset_index as i32) * activity::COARSE_BIN_MS;
    let target_end = target.iter().map(|cue| cue.1).max()? as f64;
    let best_end = target_end * best_scale + best_intercept as f64;
    let mut second: Option<f64> = None;
    for (scale_index, entry) in per_scale.iter().enumerate() {
        let Some((first, scores)) = entry else {
            continue;
        };
        let scaled_end = target_end * scales[scale_index];
        for (index, value) in scores.iter().enumerate() {
            if scale_index == best_scale_index && index == best_offset_index {
                continue;
            }
            let Some(value) = *value else {
                continue;
            };
            if second.is_some_and(|second| value <= second) {
                continue;
            }
            let intercept = i64::from(first + index as i32) * activity::COARSE_BIN_MS;
            let start_diff = (best_intercept - intercept).abs() as f64;
            let end_diff = (best_end - (scaled_end + intercept as f64)).abs();
            if start_diff.max(end_diff) >= ACTIVITY_DISTINCT_TRANSFORM_MS {
                second = Some(value);
            }
        }
    }
    let margin = best_score - second.unwrap_or(0.0);
    let scaled_fine;
    let target_fine = if best_scale == 1.0 {
        &target_activity.fine
    } else {
        scaled_fine = activity::timeline(target, best_scale, activity::FINE_BIN_MS)?;
        &scaled_fine
    };
    let (tie_start_ms, tie_end_ms) = activity::tie_range(best_scores, *best_first, best_offset_index);
    let coarse = activity::Candidate {
        scale: best_scale,
        intercept_ms: best_intercept,
        score: best_score,
    };
    let seed = activity::Seed {
        coarse,
        margin,
        tie_start_ms,
        tie_end_ms,
    };
    let best = activity::fine_search(
        reference_activity,
        target_fine,
        &target_activity.starts,
        best_scale,
        &seed,
    )
    .unwrap_or(coarse);
    let unit_seed = unit.and_then(|(scale_index, index, _)| {
        let (first, scores) = per_scale[scale_index].as_ref()?;
        Some(activity::seed_from_scores(scores, *first, index))
    });
    Some(Alignment {
        scale: best.scale,
        intercept_ms: best.intercept_ms as f64,
        score: best.score,
        margin,
        seed: unit_seed,
    })
}

/// Port of `canTryWideOffsetFallback`.
fn can_try_wide(reference: &activity::Timeline, target: &activity::Timeline) -> bool {
    let reference_span = reference.last - reference.first;
    let target_span = target.last - target.first;
    if f64::from(target_span) < f64::from(reference_span) * PARTIAL_TARGET_SPAN_RATIO {
        return false;
    }
    i64::from(reference_span) * activity::COARSE_BIN_MS >= ACTIVITY_WIDE_MAX_OFFSET_MS
}

/// Port of `hasWideOuterWingCandidate`: stride-2 probe of the ±180..±600 s wings.
fn has_wide_outer_wing(
    reference: &activity::Timeline,
    target_activity: &Prepared,
    target: &[Span],
    required: f64,
    inner: f64,
) -> bool {
    let inner_bins = (activity::MAX_OFFSET_MS / activity::COARSE_BIN_MS) as i32;
    let outer_bins = (ACTIVITY_WIDE_MAX_OFFSET_MS / activity::COARSE_BIN_MS) as i32;
    let trigger = (required - 0.05).max(inner + ACTIVITY_MIN_MARGIN);
    WIDE_PROBE_SCALES.iter().any(|&scale| {
        if cancel::requested() {
            return false;
        }
        let Some(target_coarse) = scaled_coarse(target_activity, target, scale) else {
            return false;
        };
        (-outer_bins..-inner_bins)
            .step_by(2)
            .chain((inner_bins + 2..=outer_bins).step_by(2))
            .any(|offset| {
                activity::score_offset(reference, &target_coarse, offset)
                    .is_some_and(|value| value >= trigger)
            })
    })
}

/// Port of `estimateRefinedAffineTransform`: outer-tertile paired slopes, median intercept.
fn refined_affine(reference: &[Span], target: &[Span], groups: &[Group]) -> Option<(f64, f64)> {
    let one_to_one: Vec<&Group> = groups
        .iter()
        .filter(|it| it.reference_count == 1 && it.target_count == 1)
        .collect();
    let selected: Vec<&Group> = if one_to_one.len() >= 24 {
        one_to_one
    } else {
        groups.iter().collect()
    };
    let count = selected.len();
    if count < 18 {
        return None;
    }
    let third = count / 3;
    let mut slopes = Vec::with_capacity(third);
    for k in 0..third {
        let (low, high) = (selected[k], selected[count - third + k]);
        let dt = (target[high.target_start].0 - target[low.target_start].0) as f64;
        if dt < 60_000.0 {
            continue;
        }
        let slope = (reference[high.reference_start].0 - reference[low.reference_start].0) as f64 / dt;
        if slope.is_finite() && (activity::MIN_SCALE..=activity::MAX_SCALE).contains(&slope) {
            slopes.push(slope);
        }
    }
    if slopes.len() < 6 {
        return None;
    }
    let scale = median(&mut slopes);
    let mut intercepts: Vec<f64> = selected
        .iter()
        .map(|group| reference[group.reference_start].0 as f64 - target[group.target_start].0 as f64 * scale)
        .collect();
    let intercept = median(&mut intercepts);
    (scale.is_finite() && intercept.is_finite()).then_some((scale, intercept))
}

fn median(values: &mut [f64]) -> f64 {
    values.sort_by(f64::total_cmp);
    let count = values.len();
    if count % 2 == 1 {
        values[count / 2]
    } else {
        (values[count / 2 - 1] + values[count / 2]) * 0.5
    }
}

/// Port of `withValidatedDelayOnlyCues`.
fn with_validated_delay(mut result: Retimed, reference: &[Span], target: &[Span], offset: f64) -> Retimed {
    let mut residuals: Vec<f64> = result
        .groups
        .iter()
        .map(|group| {
            (reference[group.reference_start].0 as f64 - (target[group.target_start].0 as f64 + offset)).abs()
        })
        .collect();
    residuals.sort_by(f64::total_cmp);
    if let Some(value) = residuals.get(residuals.len() / 2) {
        result.median_group_residual_ms = *value;
    }
    let shift = offset.round() as i64;
    result.cues = target
        .iter()
        .map(|&(start, end)| {
            let start_ms = (start + shift).max(0);
            (start_ms, (end + shift).max(start_ms + 1))
        })
        .collect();
    result.alignment_scale = 1.0;
    result.alignment_intercept_ms = offset;
    result
}

const SPARSE_TARGET_MIN_CUES: usize = 8;
const SPARSE_TARGET_SMALL_LIMIT: usize = 15;
const SPARSE_TARGET_MIN_REF_RATIO: usize = 3;
const SPARSE_TARGET_BIN_MS: i64 = 250;
const SPARSE_TARGET_MATCH_TOLERANCE_MS: i64 = 450;
const SPARSE_TARGET_MIN_MATCH_RATIO: f64 = 0.78;
const SPARSE_TARGET_SMALL_MIN_MATCH_RATIO: f64 = 0.88;
const SPARSE_TARGET_MIN_ACTIVITY_COVERAGE: f64 = 0.68;
const SPARSE_TARGET_SMALL_MIN_ACTIVITY_COVERAGE: f64 = 0.76;
const SPARSE_TARGET_MIN_MARGIN: f64 = 0.15;
const SPARSE_TARGET_SMALL_MIN_MARGIN: f64 = 0.20;
const SPARSE_TARGET_DISTINCT_OFFSET_MS: i64 = 3_000;
const SPARSE_TARGET_MAX_MEDIAN_RESIDUAL_MS: f64 = 220.0;
const SPARSE_TARGET_SMALL_MAX_MEDIAN_RESIDUAL_MS: f64 = 160.0;
const SPARSE_TARGET_SEGMENT_MIN_MATCH_RATIO: f64 = 0.65;
const SPARSE_TARGET_SEGMENT_MAX_OFFSET_DELTA_MS: f64 = 400.0;
const MAX_CUE_DURATION_MS: i64 = 20_000;
const SPARSE_TARGET_SCALES: [f64; 7] = [
    1.0,
    25.0 / 23.976,
    23.976 / 25.0,
    25.0 / 24.0,
    24.0 / 25.0,
    24.0 / 23.976,
    23.976 / 24.0,
];

/// Port of `SparsePeakCandidate`.
struct SparsePeak {
    scale: f64,
    offset_ms: f64,
    score: f64,
    match_ratio: f64,
    activity_coverage: f64,
    matched: usize,
    median_residual_ms: f64,
    segments: usize,
    longest_skip_run: usize,
}

/// Port of `nearestRefIndex`.
fn nearest(starts: &[i64], expected: i64, min_exclusive: Option<usize>, max_distance: i64) -> Option<usize> {
    let insert = starts.partition_point(|start| *start < expected);
    let allowed = |index: usize| min_exclusive.is_none_or(|min| index > min);
    let mut best = None;
    let mut best_distance = max_distance + 1;
    if insert < starts.len() && allowed(insert) {
        let distance = (starts[insert] - expected).abs();
        if distance < best_distance {
            best_distance = distance;
            best = Some(insert);
        }
    }
    if insert > 0 && allowed(insert - 1) && (starts[insert - 1] - expected).abs() < best_distance {
        best = Some(insert - 1);
    }
    best
}

fn median_i64(values: &mut [i64]) -> f64 {
    values.sort_unstable();
    let count = values.len();
    if count % 2 == 1 {
        values[count / 2] as f64
    } else {
        (values[count / 2 - 1] + values[count / 2]) as f64 * 0.5
    }
}

/// Port of `evaluateSparsePeakCandidate`.
fn sparse_peak(
    reference: &[Span],
    target: &[Span],
    starts: &[i64],
    scaled: &[i64],
    scale: f64,
    approx_offset_ms: i64,
) -> Option<SparsePeak> {
    let mut coarse: Vec<i64> = scaled
        .iter()
        .filter_map(|start| {
            nearest(starts, start + approx_offset_ms, None, 1_000).map(|index| starts[index] - start)
        })
        .collect();
    if coarse.len() < 4 {
        return None;
    }
    let offset = median_i64(&mut coarse);
    let rounded = offset.round() as i64;
    let count = scaled.len();
    let mut matched = vec![false; count];
    let mut signed = vec![0.0; count];
    let mut residuals = Vec::new();
    let mut last = None;
    for (index, start) in scaled.iter().enumerate() {
        if let Some(chosen) = nearest(starts, start + rounded, last, SPARSE_TARGET_MATCH_TOLERANCE_MS) {
            last = Some(chosen);
            matched[index] = true;
            signed[index] = (starts[chosen] - start) as f64;
            residuals.push((signed[index] - offset).abs());
        }
    }
    if residuals.is_empty() {
        return None;
    }
    let median_residual_ms = median(&mut residuals);
    let (mut total, mut overlapped) = (0i64, 0i64);
    for (index, start) in scaled.iter().enumerate() {
        let from = start + rounded;
        let raw_end = if scale == 1.0 {
            target[index].1 + rounded
        } else {
            (target[index].1 as f64 * scale).round() as i64 + rounded
        };
        let to = raw_end.max(from + 1).min(from + MAX_CUE_DURATION_MS);
        total += to - from;
        let mut r = starts.partition_point(|it| *it < from - MAX_CUE_DURATION_MS);
        let mut covered = from;
        while r < starts.len() && starts[r] < to {
            let reference_start = reference[r].0;
            let reference_end = reference[r]
                .1
                .max(reference_start + 1)
                .min(reference_start + MAX_CUE_DURATION_MS);
            if reference_end > covered {
                let (segment_start, segment_end) = (covered.max(reference_start), to.min(reference_end));
                if segment_end > segment_start {
                    overlapped += segment_end - segment_start;
                    covered = segment_end;
                    if covered >= to {
                        break;
                    }
                }
            }
            r += 1;
        }
    }
    let activity_coverage = if total <= 0 {
        0.0
    } else {
        overlapped as f64 / total as f64
    };
    let segment_count = if count < 12 { 2 } else { 3 };
    let mut segments = 0;
    for segment in 0..segment_count {
        let from = segment * count / segment_count;
        let to = if segment == segment_count - 1 {
            count
        } else {
            (segment + 1) * count / segment_count
        };
        let mut offsets: Vec<f64> = (from..to)
            .filter(|index| matched[*index])
            .map(|index| signed[index])
            .collect();
        if offsets.len() >= 2
            && offsets.len() as f64 / (to - from).max(1) as f64 >= SPARSE_TARGET_SEGMENT_MIN_MATCH_RATIO
        {
            offsets.sort_by(f64::total_cmp);
            if (offsets[offsets.len() / 2] - offset).abs() <= SPARSE_TARGET_SEGMENT_MAX_OFFSET_DELTA_MS {
                segments += 1;
            }
        }
    }
    let matched_count = matched.iter().filter(|it| **it).count();
    let match_ratio = matched_count as f64 / count as f64;
    Some(SparsePeak {
        scale,
        offset_ms: offset,
        score: match_ratio * 0.65 + activity_coverage * 0.35,
        match_ratio,
        activity_coverage,
        matched: matched_count,
        median_residual_ms,
        segments,
        longest_skip_run: longest_false_run(&matched),
    })
}

/// Port of `searchSparseTargetAtMaxOffset`: 250 ms start-vote peaks per FPS ratio, monotonic
/// 1:1 start matching, overlap coverage, distinct-peak margin and third stability.
fn sparse_at(reference: &[Span], target: &[Span], starts: &[i64], max_offset_ms: i64) -> Option<Retimed> {
    let (reference_size, target_size) = (starts.len(), target.len());
    if reference_size < target_size * SPARSE_TARGET_MIN_REF_RATIO || target_size < SPARSE_TARGET_MIN_CUES {
        return None;
    }
    let half = (max_offset_ms / SPARSE_TARGET_BIN_MS) as usize;
    let bins = half * 2 + 1;
    let distinct =
        ((SPARSE_TARGET_DISTINCT_OFFSET_MS + SPARSE_TARGET_BIN_MS - 1) / SPARSE_TARGET_BIN_MS) as usize;
    let mut candidates = Vec::new();
    for scale in SPARSE_TARGET_SCALES {
        if cancel::requested() {
            return None;
        }
        let mut votes = vec![0usize; bins];
        let scaled: Vec<i64> = target
            .iter()
            .map(|cue| {
                if scale == 1.0 {
                    cue.0
                } else {
                    (cue.0 as f64 * scale).round() as i64
                }
            })
            .collect();
        for start in &scaled {
            let mut r = starts.partition_point(|it| *it < start - max_offset_ms);
            let mut last_bin = None;
            while r < reference_size && starts[r] <= start + max_offset_ms {
                let bin =
                    (((starts[r] - start + max_offset_ms) / SPARSE_TARGET_BIN_MS) as usize).min(bins - 1);
                if last_bin != Some(bin) {
                    votes[bin] += 1;
                    last_bin = Some(bin);
                }
                r += 1;
            }
        }
        let mut peaks: Vec<usize> = Vec::new();
        while peaks.len() < 8 {
            let mut best = None;
            let mut best_sum = 3;
            for bin in 0..bins {
                let sum = votes[bin]
                    + if bin > 0 { votes[bin - 1] } else { 0 }
                    + votes.get(bin + 1).copied().unwrap_or(0);
                if sum <= best_sum {
                    continue;
                }
                if peaks.iter().all(|peak| peak.abs_diff(bin) >= distinct) {
                    best_sum = sum;
                    best = Some(bin);
                }
            }
            let Some(bin) = best else {
                break;
            };
            peaks.push(bin);
        }
        for peak in peaks {
            let offset = (peak as i64 - half as i64) * SPARSE_TARGET_BIN_MS;
            if let Some(candidate) = sparse_peak(reference, target, starts, &scaled, scale, offset) {
                candidates.push(candidate);
            }
        }
    }
    let mut best_index = None;
    for (index, candidate) in candidates.iter().enumerate() {
        if best_index.is_none_or(|best: usize| candidate.score > candidates[best].score) {
            best_index = Some(index);
        }
    }
    let best = &candidates[best_index?];
    let target_end = target.iter().map(|cue| cue.1).max()? as f64;
    let best_end = target_end * best.scale + best.offset_ms;
    let mut second = 0.0;
    for (index, other) in candidates.iter().enumerate() {
        if Some(index) == best_index {
            continue;
        }
        let difference = (best.offset_ms - other.offset_ms)
            .abs()
            .max((best_end - (target_end * other.scale + other.offset_ms)).abs());
        if difference >= SPARSE_TARGET_DISTINCT_OFFSET_MS as f64 && other.score > second {
            second = other.score;
        }
    }
    let margin = best.score - second;
    let small = target_size < SPARSE_TARGET_SMALL_LIMIT;
    let pick = |small_value: f64, value: f64| if small { small_value } else { value };
    if best.matched < SPARSE_TARGET_MIN_CUES
        || best.match_ratio < pick(SPARSE_TARGET_SMALL_MIN_MATCH_RATIO, SPARSE_TARGET_MIN_MATCH_RATIO)
        || best.activity_coverage
            < pick(
                SPARSE_TARGET_SMALL_MIN_ACTIVITY_COVERAGE,
                SPARSE_TARGET_MIN_ACTIVITY_COVERAGE,
            )
        || margin < pick(SPARSE_TARGET_SMALL_MIN_MARGIN, SPARSE_TARGET_MIN_MARGIN)
        || best.median_residual_ms
            > pick(
                SPARSE_TARGET_SMALL_MAX_MEDIAN_RESIDUAL_MS,
                SPARSE_TARGET_MAX_MEDIAN_RESIDUAL_MS,
            )
        || best.segments < if target_size < 12 { 2 } else { 3 }
    {
        return None;
    }
    let cues = target
        .iter()
        .map(|&(start, end)| {
            if best.scale == 1.0 {
                let shift = best.offset_ms.round() as i64;
                let start_ms = (start + shift).max(0);
                (start_ms, (end + shift).max(start_ms + 1))
            } else {
                let start_ms = ((start as f64 * best.scale + best.offset_ms).round() as i64).max(0);
                let end_ms = ((end as f64 * best.scale + best.offset_ms).round() as i64).max(0);
                (start_ms, end_ms.max(start_ms + 1))
            }
        })
        .collect();
    let mut counts = [0; 6];
    counts[0] = best.matched;
    Some(Retimed {
        cues,
        groups: Vec::new(),
        target_coverage: best.match_ratio,
        reference_coverage: best.matched as f64 / reference_size as f64,
        skipped_target: target_size - best.matched,
        longest_target_skip_run: best.longest_skip_run,
        average_group_cost: best.median_residual_ms * INV_START_END_TOLERANCE_MS,
        counts,
        confident: true,
        alignment_scale: best.scale,
        alignment_intercept_ms: best.offset_ms,
        median_group_residual_ms: best.median_residual_ms,
        simple_group_ratio: 1.0,
        activity_margin: margin,
        reject: Vec::new(),
    })
}

/// Port of `findSparseTargetAlignment` (`canTrySparseTarget`, ±180 s then ±600 s).
fn sparse(reference: &[Span], target: &[Span], starts: &[i64]) -> Option<Retimed> {
    if target.len() < SPARSE_TARGET_MIN_CUES || reference.len() < target.len() * SPARSE_TARGET_MIN_REF_RATIO {
        return None;
    }
    if let Some(result) = sparse_at(reference, target, starts, activity::MAX_OFFSET_MS) {
        return Some(result);
    }
    let span = (reference[reference.len() - 1].0 - reference[0].0).max(0);
    if span < ACTIVITY_WIDE_MAX_OFFSET_MS {
        return None;
    }
    sparse_at(reference, target, starts, ACTIVITY_WIDE_MAX_OFFSET_MS)
}

const GROUPED_REPLY_MIN_REFERENCE_GAP_MS: i64 = 500;
const GROUPED_REPLY_MIN_EARLY_START_MS: i64 = 250;
const GROUPED_REPLY_MAX_START_ADJUSTMENT_MS: i64 = 1_250;
const GROUPED_REPLY_ENDPOINT_TOLERANCE_MS: i64 = 200;
const GROUPED_REPLY_CONTEXT_SHIFT_TOLERANCE_MS: i64 = 500;
const GROUPED_REPLY_MIN_RESULT_DURATION_MS: i64 = 800;
const GROUPED_REPLY_CONTEXT_GROUP_RADIUS: usize = 2;
const GROUPED_REPLY_REFERENCE_NEIGHBOR_RADIUS: usize = 2;

fn valid(cue: Span) -> bool {
    cue.0 >= 0 && cue.1 > cue.0
}

fn transform(time: i64, scale: f64, intercept_ms: f64) -> i64 {
    ((time as f64 * scale + intercept_ms).round() as i64).max(0)
}

/// Port of `hasSupportingSimpleGroup`: the nearest 1:1 neighbour (within two groups) on one
/// side must need the same local shift.
fn supporting_simple_group(
    reference: &[Span],
    target: &[Span],
    result: &Retimed,
    group_index: usize,
    forward: bool,
    expected: i64,
) -> bool {
    for distance in 1..=GROUPED_REPLY_CONTEXT_GROUP_RADIUS {
        let Some(index) = (if forward {
            group_index
                .checked_add(distance)
                .filter(|it| *it < result.groups.len())
        } else {
            group_index.checked_sub(distance)
        }) else {
            break;
        };
        let neighbour = result.groups[index];
        if neighbour.reference_count != 1 || neighbour.target_count != 1 {
            continue;
        }
        let (Some(&reference_cue), Some(&target_cue)) = (
            reference.get(neighbour.reference_start),
            target.get(neighbour.target_start),
        ) else {
            continue;
        };
        if !valid(reference_cue) || !valid(target_cue) {
            continue;
        }
        let shift = reference_cue.0
            - transform(
                target_cue.0,
                result.alignment_scale,
                result.alignment_intercept_ms,
            );
        return (shift - expected).abs() <= GROUPED_REPLY_CONTEXT_SHIFT_TOLERANCE_MS;
    }
    false
}

/// Port of `hasAmbiguousReferenceGap`.
fn ambiguous_reference_gap(reference: &[Span], first: usize, second: usize) -> bool {
    let (gap_start, gap_end) = (reference[first].1, reference[second].0);
    let from = first.saturating_sub(GROUPED_REPLY_REFERENCE_NEIGHBOR_RADIUS);
    let to = (reference.len() - 1).min(second + GROUPED_REPLY_REFERENCE_NEIGHBOR_RADIUS);
    (from..=to)
        .filter(|index| *index != first && *index != second)
        .any(|index| {
            let cue = reference[index];
            !valid(cue)
                || (cue.0 < gap_end && cue.1 > gap_start)
                || (cue.0 - reference[second].0).abs() <= GROUPED_REPLY_ENDPOINT_TOLERANCE_MS
        })
}

/// Port of `refineGroupedReplyTiming`: in a 2:2 group whose reference has a clear gap, the second
/// target line starts with the second reference line when its neighbours agree.
fn refine_grouped_replies(
    reference: &[Span],
    target: &[Span],
    mut result: Retimed,
    estimated: &BTreeSet<i64>,
) -> Retimed {
    if !result.confident || result.counts[5] == 0 || result.cues.len() != target.len() {
        return result;
    }
    for group_index in 0..result.groups.len() {
        if group_index & 0xFF == 0 && cancel::requested() {
            break;
        }
        let group = result.groups[group_index];
        if group.reference_count != 2 || group.target_count != 2 {
            continue;
        }
        let (first_r, second_r, first_t, second_t) = (
            group.reference_start,
            group.reference_start + 1,
            group.target_start,
            group.target_start + 1,
        );
        if second_r >= reference.len() || second_t >= target.len() {
            continue;
        }
        let (reference_one, reference_two) = (reference[first_r], reference[second_r]);
        let (target_one, target_two) = (target[first_t], target[second_t]);
        if ![reference_one, reference_two, target_one, target_two]
            .into_iter()
            .all(valid)
            || estimated.contains(&reference_one.0)
            || estimated.contains(&reference_two.0)
        {
            continue;
        }
        if reference_one.0 >= reference_two.0
            || reference_two.0 - reference_one.1 < GROUPED_REPLY_MIN_REFERENCE_GAP_MS
            || ambiguous_reference_gap(reference, first_r, second_r)
        {
            continue;
        }
        if target_one.0 >= target_two.0
            || target_one.1 > target_two.0
            || (first_t > 0 && target[first_t - 1].1 > target_one.0)
            || (second_t + 1 < target.len() && target_two.1 > target[second_t + 1].0)
        {
            continue;
        }
        let (output_one, output_two) = (result.cues[first_t], result.cues[second_t]);
        if !valid(output_one) || !valid(output_two) || output_one.1 > output_two.0 {
            continue;
        }
        if (output_one.0 - reference_one.0).abs() > GROUPED_REPLY_ENDPOINT_TOLERANCE_MS
            || (output_two.1 - reference_two.1).abs() > GROUPED_REPLY_ENDPOINT_TOLERANCE_MS
        {
            continue;
        }
        let adjustment = reference_two.0 - output_two.0;
        if !(GROUPED_REPLY_MIN_EARLY_START_MS..=GROUPED_REPLY_MAX_START_ADJUSTMENT_MS).contains(&adjustment) {
            continue;
        }
        let local = reference_one.0
            - transform(
                target_one.0,
                result.alignment_scale,
                result.alignment_intercept_ms,
            );
        if !supporting_simple_group(reference, target, &result, group_index, false, local)
            || !supporting_simple_group(reference, target, &result, group_index, true, local)
        {
            continue;
        }
        let proposed = reference_two.0;
        if proposed < output_one.1
            || proposed >= output_two.1
            || (second_t + 1 < result.cues.len() && proposed >= result.cues[second_t + 1].0)
        {
            continue;
        }
        let (current, next) = (output_two.1 - output_two.0, output_two.1 - proposed);
        if next < GROUPED_REPLY_MIN_RESULT_DURATION_MS || next * 2 < current {
            continue;
        }
        result.cues[second_t].0 = proposed;
    }
    result
}

/// Port of `retime(discoverAlignment = true)`. The preflight delay hint is computed here
/// (`AutoSyncDelayPreflight` is not ported). Sparse-target fallback and grouped-reply refinement
/// are not ported yet. Returns only confident results.
pub(super) fn retime(
    reference: &[Span],
    target: &[Span],
    estimated: &BTreeSet<i64>,
    relax: bool,
    hint: Option<DelayOnly>,
    allow_fast_path: bool,
) -> Option<Retimed> {
    let result = retime_unchecked(reference, target, estimated, relax, hint, allow_fast_path);
    // A cancelled run yields nothing, as `ensureActive` throws upstream.
    if cancel::requested() { None } else { result }
}

fn retime_unchecked(
    reference: &[Span],
    target: &[Span],
    estimated: &BTreeSet<i64>,
    relax: bool,
    hint: Option<DelayOnly>,
    allow_fast_path: bool,
) -> Option<Retimed> {
    let reference_activity = activity::prepare(reference)?;
    let target_activity = activity::prepare(target)?;
    if let Some(delay) = hint.filter(|delay| {
        allow_fast_path
            && !relax
            && delay.score >= DELAY_ONLY_FAST_PATH_MIN_SCORE
            && delay.margin >= DELAY_ONLY_FAST_PATH_MIN_MARGIN
            && delay.segments_passed >= DELAY_ONLY_FAST_PATH_REQUIRED_SEGMENTS
    }) && let Some(result) = retime_with_seed(reference, target, 1.0, delay.offset_ms, estimated)
    {
        let validated = finalize_discovered(
            result,
            reference.len(),
            target.len(),
            1.0,
            delay.offset_ms,
            delay.score,
            delay.margin,
            true,
            false,
        );
        if validated.confident {
            let offset = refine_validated_delay_offset(reference, target, &validated.groups, delay.offset_ms);
            return Some(with_validated_delay(validated, reference, target, offset));
        }
    }

    let target_span = (target[target.len() - 1].0 - target[0].0).max(0) as f64;
    let resolve = |alignment: &Alignment, reusable: Option<DelayOnly>| -> Option<DelayOnly> {
        if (alignment.scale - 1.0).abs() > DELAY_ONLY_SCALE_TOLERANCE {
            return None;
        }
        let drift = (alignment.scale - 1.0).abs() * target_span;
        if alignment.scale != 1.0 && drift > DELAY_ONLY_CLOSE_SCORE_MAX_DRIFT_MS {
            return None;
        }
        let found = match reusable {
            Some(found) => found,
            None => activity::find_delay_only_prepared(
                &reference_activity,
                &target_activity,
                target.len(),
                relax,
                !relax,
                alignment.seed.clone(),
            )?,
        };
        if alignment.scale != 1.0
            && drift > DELAY_ONLY_MAX_DRIFT_MS
            && found.score < alignment.score - DELAY_ONLY_CLOSE_SCORE_EPSILON
        {
            return None;
        }
        Some(found)
    };

    let Some(alignment) = discover(
        reference,
        target,
        &reference_activity,
        &target_activity,
        activity::MAX_OFFSET_MS,
    ) else {
        return sparse(reference, target, &reference_activity.starts);
    };
    let mut delay = resolve(&alignment, hint);
    let candidate = |alignment: &Alignment, delay: Option<DelayOnly>| match delay {
        Some(delay) => (1.0, delay.offset_ms, delay.score, delay.margin),
        None => (
            alignment.scale,
            alignment.intercept_ms,
            alignment.score,
            alignment.margin,
        ),
    };
    let (mut scale, mut intercept, mut score, mut margin) = candidate(&alignment, delay);
    let small = target.len() < SMALL_SAMPLE_CUE_LIMIT;
    let required_score = if small {
        SMALL_SAMPLE_ACTIVITY_MIN_SCORE
    } else {
        ACTIVITY_MIN_SCORE
    };
    let required_margin = if small {
        SMALL_SAMPLE_ACTIVITY_MIN_MARGIN
    } else {
        ACTIVITY_MIN_MARGIN
    };
    let ambiguous_for =
        |delay: Option<DelayOnly>| relax || delay.is_some_and(|it| it.stable_segment_margin_override);
    let mut ambiguous = ambiguous_for(delay);
    let mut margin_accepted = margin >= required_margin || (delay.is_some() && ambiguous);

    // d95758a9a: saturated estimated-end activity can leave a near-1.0 stretch without a
    // confident margin; let scale 1.0 win on cue start agreement when scores tie.
    if !margin_accepted
        && delay.is_none()
        && !estimated.is_empty()
        && alignment.scale != 1.0
        && (alignment.scale - 1.0).abs() <= DELAY_ONLY_SCALE_TOLERANCE
        && alignment.seed.is_some()
        && !reference_activity.starts.is_empty()
        && !target_activity.starts.is_empty()
    {
        let unit_delay = hint.or_else(|| {
            activity::find_delay_only_prepared(
                &reference_activity,
                &target_activity,
                target.len(),
                relax,
                !relax,
                alignment.seed.clone(),
            )
        });
        if let Some(unit) = unit_delay
            && alignment.score - unit.score <= ACTIVITY_TIE_SCORE_EPSILON
        {
            let unit_start = activity::start_agreement(
                &reference_activity.starts,
                &target_activity.starts,
                1.0,
                unit.offset_ms.round() as i64,
            );
            let stretched_start = activity::start_agreement(
                &reference_activity.starts,
                &target_activity.starts,
                alignment.scale,
                alignment.intercept_ms.round() as i64,
            );
            if unit_start >= ESTIMATED_END_UNIT_SCALE_MIN_START_AGREEMENT
                && unit_start >= stretched_start + ESTIMATED_END_UNIT_SCALE_START_AGREEMENT_MARGIN
            {
                delay = Some(unit);
                scale = 1.0;
                intercept = unit.offset_ms;
                score = unit.score;
                margin = unit.margin;
                ambiguous = relax || unit.stable_segment_margin_override;
                margin_accepted = margin >= required_margin || ambiguous;
            }
        }
    }

    if (score < required_score || !margin_accepted)
        && can_try_wide(&reference_activity.coarse, &target_activity.coarse)
        && has_wide_outer_wing(
            &reference_activity.coarse,
            &target_activity,
            target,
            required_score,
            score,
        )
        && let Some(wide) = discover(
            reference,
            target,
            &reference_activity,
            &target_activity,
            ACTIVITY_WIDE_MAX_OFFSET_MS,
        )
    {
        let wide_delay = resolve(&wide, None);
        let (wide_scale, wide_intercept, wide_score, wide_margin) = candidate(&wide, wide_delay);
        let wide_ambiguous = ambiguous_for(wide_delay);
        let wide_margin_accepted = wide_margin >= required_margin || (wide_delay.is_some() && wide_ambiguous);
        if (wide_score >= required_score && wide_margin_accepted) || wide_score > score {
            delay = wide_delay;
            (scale, intercept, score, margin) = (wide_scale, wide_intercept, wide_score, wide_margin);
            ambiguous = wide_ambiguous;
            margin_accepted = wide_margin_accepted;
        }
    }
    if score < required_score || !margin_accepted {
        // Upstream returns the activity-rejected result (a usable, non-confident attempt).
        return sparse(reference, target, &reference_activity.starts).or_else(|| {
            Some(Retimed {
                skipped_target: target.len(),
                longest_target_skip_run: target.len(),
                average_group_cost: f64::INFINITY,
                alignment_scale: scale,
                alignment_intercept_ms: intercept,
                activity_margin: margin,
                reject: vec![format!("activityScore={score:.3},activityMargin={margin:.3}")],
                ..Retimed::default()
            })
        });
    }
    let Some(result) = retime_with_seed(reference, target, scale, intercept, estimated) else {
        return sparse(reference, target, &reference_activity.starts);
    };
    let groups = result.groups.clone();
    let mut finalized = finalize_discovered(
        result,
        reference.len(),
        target.len(),
        scale,
        intercept,
        score,
        margin,
        delay.is_some(),
        ambiguous,
    );
    if delay.is_none()
        && (!finalized.confident || finalized.median_group_residual_ms > AFFINE_REFINE_TRIGGER_RESIDUAL_MS)
        && groups.len() >= AFFINE_REFINE_MIN_GROUPS
        && let Some((refined_scale, refined_intercept)) = refined_affine(reference, target, &groups)
        && ((refined_scale - scale).abs() >= AFFINE_REFINE_MIN_SCALE_DELTA
            || (refined_intercept - intercept).abs() >= AFFINE_REFINE_MIN_INTERCEPT_DELTA_MS)
        && let Some(raw) = retime_with_seed(reference, target, refined_scale, refined_intercept, estimated)
    {
        let refined = finalize_discovered(
            raw,
            reference.len(),
            target.len(),
            refined_scale,
            refined_intercept,
            score,
            margin,
            false,
            ambiguous,
        );
        let upgrades = refined.confident && !finalized.confident;
        let improves = refined.confident
            && finalized.confident
            && (refined.average_group_cost < finalized.average_group_cost - 0.02
                || refined.median_group_residual_ms < finalized.median_group_residual_ms - 20.0);
        if upgrades || improves {
            finalized = refined;
        }
    }
    if !finalized.confident {
        return sparse(reference, target, &reference_activity.starts).or(Some(finalized));
    }
    if delay.is_none() {
        finalized = refine_grouped_replies(reference, target, finalized, estimated);
    }
    Some(match delay {
        Some(delay) => {
            let offset = refine_validated_delay_offset(reference, target, &finalized.groups, delay.offset_ms);
            with_validated_delay(finalized, reference, target, offset)
        }
        None => finalized,
    })
}

#[cfg(test)]
mod tests;
