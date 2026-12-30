//! Activity timelines and the delay-only search from `AutoSyncTimelineRetimer` at
//! `3bc13a527` (`buildActivityTimeline`, `scoreActivityOffset`, `fineActivitySearch`,
//! `startAgreement`, `findDelayOnlyAlignmentPrepared` and helpers).

use super::Span;
use super::cancel;

pub(super) const MIN_CUES: usize = 4;
pub(super) const COARSE_BIN_MS: i64 = 500;
pub(super) const FINE_BIN_MS: i64 = 100;
pub(super) const MAX_OFFSET_MS: i64 = 180_000;
const FINE_RADIUS_MS: i64 = 750;
pub(super) const TIE_SCORE_EPSILON: f64 = 0.002;
const TIE_MAX_SPREAD_MS: i64 = 3_000;
const START_AGREEMENT_TOLERANCE_MS: i64 = 200;
const MAX_CUE_DURATION_MS: i64 = 20_000;
const MAX_TIMELINE_MS: i64 = 8 * 60 * 60 * 1_000;
pub(super) const MIN_SCALE: f64 = 0.94;
pub(super) const MAX_SCALE: f64 = 1.06;
const PARTIAL_TARGET_SPAN_RATIO: f64 = 0.75;
const DELAY_ONLY_MIN_CUES: usize = 4;
const DELAY_ONLY_MIN_SCORE: f64 = 0.78;
const DELAY_ONLY_MIN_MARGIN: f64 = 0.02;
const DELAY_ONLY_STABLE_OVERRIDE_MIN_MARGIN: f64 = 0.01;
const DELAY_ONLY_MIN_SEGMENT_SCORE: f64 = 0.68;
const DELAY_ONLY_SEGMENT_SEARCH_RADIUS_MS: i64 = 1_000;
const DELAY_ONLY_MAX_SEGMENT_OFFSET_DELTA_MS: i64 = 500;
const DELAY_ONLY_DISTINCT_OFFSET_MS: i64 = 3_000;
const SMALL_SAMPLE_CUE_LIMIT: usize = 8;

/// Bins covered by at least one cue, packed 64 per word, with per-word prefix counts.
#[derive(Clone, Debug)]
pub(super) struct Timeline {
    bins: i32,
    packed: Vec<u64>,
    prefix: Vec<i32>,
    pub active: i32,
    pub first: i32,
    pub last: i32,
}

impl Timeline {
    fn last_index(&self) -> i32 {
        self.bins - 1
    }

    fn prefix_count(&self, exclusive: i32) -> i32 {
        let word = (exclusive >> 6) as usize;
        let bit = exclusive & 63;
        let base = self.prefix[word];
        if bit == 0 {
            return base;
        }
        base + (self.packed[word] & ((1u64 << bit) - 1)).count_ones() as i32
    }

    fn word(&self, index: i32) -> u64 {
        usize::try_from(index)
            .ok()
            .and_then(|index| self.packed.get(index))
            .copied()
            .unwrap_or(0)
    }

    /// 64 bins starting at `start` (may be negative or past the end, reading zeros).
    fn window(&self, start: i32) -> u64 {
        let word = start >> 6;
        let offset = start & 63;
        let low = self.word(word);
        if offset == 0 {
            return low;
        }
        (low >> offset) | (self.word(word + 1) << (64 - offset))
    }
}

fn scaled(start: i64, end: i64, scale: f64) -> (i64, i64) {
    let start = start.max(0);
    let end = end.max(start + 1).min(start + MAX_CUE_DURATION_MS);
    if scale == 1.0 {
        return (start, end);
    }
    let first = ((start as f64 * scale).round() as i64).max(0);
    (first, ((end as f64 * scale).round() as i64).max(first + 1))
}

fn range_mask(first: i32, last: i32) -> u64 {
    let lower = u64::MAX << first;
    let upper = if last == 63 {
        u64::MAX
    } else {
        (1u64 << (last + 1)) - 1
    };
    lower & upper
}

/// Port of `buildActivityTimeline`.
pub(super) fn timeline(cues: &[Span], scale: f64, bin: i64) -> Option<Timeline> {
    if !scale.is_finite() || !(MIN_SCALE..=MAX_SCALE).contains(&scale) || cues.is_empty() || bin <= 0 {
        return None;
    }
    let mut max_end = 0;
    for &(start, end) in cues {
        let (_, end) = scaled(start, end, scale);
        if end > MAX_TIMELINE_MS {
            return None;
        }
        max_end = max_end.max(end);
    }
    let bins = ((max_end + bin) / bin).max(1) as i32;
    let words = ((bins + 63) >> 6) as usize;
    let mut packed = vec![0u64; words];
    for &(start, end) in cues {
        let (start, end) = scaled(start, end, scale);
        let first = ((start / bin) as i32).clamp(0, bins - 1);
        let last = (((end + bin - 1) / bin) as i32).clamp(first + 1, bins) - 1;
        let (first_word, last_word) = ((first >> 6) as usize, (last >> 6) as usize);
        if first_word == last_word {
            packed[first_word] |= range_mask(first & 63, last & 63);
        } else {
            packed[first_word] |= u64::MAX << (first & 63);
            for word in &mut packed[first_word + 1..last_word] {
                *word = u64::MAX;
            }
            packed[last_word] |= range_mask(0, last & 63);
        }
    }
    let mut prefix = vec![0; words + 1];
    let (mut active, mut first, mut last) = (0, -1, -1);
    for (index, &word) in packed.iter().enumerate() {
        if word != 0 {
            if first < 0 {
                first = ((index as i32) << 6) + word.trailing_zeros() as i32;
            }
            last = ((index as i32) << 6) + 63 - word.leading_zeros() as i32;
            active += word.count_ones() as i32;
        }
        prefix[index + 1] = active;
    }
    (active > 0).then_some(Timeline {
        bins,
        packed,
        prefix,
        active,
        first,
        last,
    })
}

/// Port of `countShiftedActivityIntersection` (bit-window form).
fn intersection(reference: &Timeline, target: &Timeline, offset: i32, from: i32, to: i32) -> i32 {
    let start = from.max(target.first).max(reference.first - offset);
    let end = to.min(target.last).min(reference.last - offset);
    if end < start {
        return 0;
    }
    let (first_word, last_word) = (start >> 6, end >> 6);
    if first_word == last_word {
        let mask = range_mask(start & 63, end & 63);
        return (target.word(first_word) & reference.window((first_word << 6) + offset) & mask).count_ones()
            as i32;
    }
    let mut total =
        (target.word(first_word) & reference.window((first_word << 6) + offset) & (u64::MAX << (start & 63)))
            .count_ones() as i32;
    for word in first_word + 1..last_word {
        total += (target.word(word) & reference.window((word << 6) + offset)).count_ones() as i32;
    }
    total
        + (target.word(last_word) & reference.window((last_word << 6) + offset) & range_mask(0, end & 63))
            .count_ones() as i32
}

/// Port of `scoreActivityOffset`: 72 % target precision + 28 % reference recall.
pub(super) fn score_offset(reference: &Timeline, target: &Timeline, offset: i32) -> Option<f64> {
    score(reference, target, offset)
}

fn score(reference: &Timeline, target: &Timeline, offset: i32) -> Option<f64> {
    let from = (-offset).max(0);
    let to = target.last_index().min(reference.last_index() - offset);
    if to < from {
        return None;
    }
    let full = from <= target.first && to >= target.last;
    let visible = if full {
        target.active
    } else {
        target.prefix_count(to + 1) - target.prefix_count(from)
    };
    if visible <= 0 {
        return None;
    }
    let shared = intersection(reference, target, offset, from, to);
    let window_start = (target.first + offset).max(0);
    let window_end = reference.last_index().min(target.last + offset);
    if window_end < window_start {
        return None;
    }
    let in_window = reference.prefix_count(window_end + 1) - reference.prefix_count(window_start);
    if in_window <= 0 {
        return None;
    }
    let base =
        f64::from(shared) / f64::from(visible) * 0.72 + f64::from(shared) / f64::from(in_window) * 0.28;
    if full {
        return Some(base);
    }
    let visibility = (f64::from(visible) / f64::from(target.active)).clamp(0.0, 1.0);
    Some(base * (0.85 + 0.15 * visibility))
}

/// Port of `scoreOrCoverageActivityOffsetSegment` for target thirds 0..=2.
fn segment_score(
    reference: &Timeline,
    target: &Timeline,
    offset: i32,
    segment: i32,
    coverage_only: bool,
) -> Option<f64> {
    let span = target.last - target.first + 1;
    if span <= 0 {
        return None;
    }
    let start = target.first + span * segment / 3;
    let end = if segment == 2 {
        target.last
    } else {
        target.first + span * (segment + 1) / 3 - 1
    };
    if end < start {
        return None;
    }
    let visible = target.prefix_count(end + 1) - target.prefix_count(start);
    if visible <= 0 {
        return None;
    }
    let shared = intersection(reference, target, offset, start, end);
    let precision = f64::from(shared) / f64::from(visible);
    if coverage_only {
        return Some(precision);
    }
    let window_start = (start + offset).max(0);
    let window_end = reference.last_index().min(end + offset);
    if window_end < window_start {
        return None;
    }
    let in_window = reference.prefix_count(window_end + 1) - reference.prefix_count(window_start);
    (in_window > 0).then(|| precision * 0.72 + f64::from(shared) / f64::from(in_window) * 0.28)
}

/// Jaccard overlap of two timelines' bins at zero offset (`fineActivityOverlap`).
pub(super) fn fine_overlap(first: &Timeline, second: &Timeline) -> f64 {
    let (mut intersection, mut union) = (0u32, 0u32);
    for word in 0..first.packed.len().max(second.packed.len()) {
        let left = first.packed.get(word).copied().unwrap_or(0);
        let right = second.packed.get(word).copied().unwrap_or(0);
        intersection += (left & right).count_ones();
        union += (left | right).count_ones();
    }
    if union == 0 {
        0.0
    } else {
        f64::from(intersection) / f64::from(union)
    }
}

/// Coarse and fine activity plus sorted starts for one cue list (`PreparedActivity`).
#[derive(Clone, Debug)]
pub(super) struct Prepared {
    pub coarse: Timeline,
    pub fine: Timeline,
    pub starts: Vec<i64>,
}

/// Port of `prepareUnitActivity`.
pub(super) fn prepare(cues: &[Span]) -> Option<Prepared> {
    if cues.len() < MIN_CUES {
        return None;
    }
    let mut starts: Vec<i64> = cues.iter().map(|cue| cue.0.max(0)).collect();
    starts.sort_unstable();
    Some(Prepared {
        coarse: timeline(cues, 1.0, COARSE_BIN_MS)?,
        fine: timeline(cues, 1.0, FINE_BIN_MS)?,
        starts,
    })
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Candidate {
    pub scale: f64,
    pub intercept_ms: i64,
    pub score: f64,
}

/// Port of `DelayOnlySearchSeed`.
#[derive(Clone, Debug)]
pub(super) struct Seed {
    pub coarse: Candidate,
    pub margin: f64,
    pub tie_start_ms: i64,
    pub tie_end_ms: i64,
}

/// Port of `coarseOffsetRange`: ±180 s, widened when the target covers part of the reference.
pub(super) fn coarse_range(reference: &Timeline, target: &Timeline, max_offset_ms: i64) -> (i32, i32) {
    let base = (max_offset_ms / COARSE_BIN_MS) as i32;
    let reference_span = reference.last - reference.first;
    let target_span = target.last - target.first;
    if f64::from(target_span) >= f64::from(reference_span) * PARTIAL_TARGET_SPAN_RATIO {
        return (-base, base);
    }
    (
        (-base).min(reference.first - target.first - base),
        base.max(reference.last - target.last + base),
    )
}

/// Coarse scores per offset from `first` (`scoreCoarseRangeInto`), with the best index.
pub(super) fn coarse_scores(
    reference: &Timeline,
    target: &Timeline,
    max_offset_ms: i64,
) -> (i32, Vec<Option<f64>>, Option<usize>) {
    let (first, last) = coarse_range(reference, target, max_offset_ms);
    let mut scores: Vec<Option<f64>> = Vec::new();
    // `scoreCoarseRangeInto`: checked every 64 offsets.
    for (index, offset) in (first..=last).enumerate() {
        if index & 63 == 0 && cancel::requested() {
            return (first, Vec::new(), None);
        }
        scores.push(score(reference, target, offset));
    }
    let mut best: Option<(usize, f64)> = None;
    for (index, value) in scores.iter().enumerate() {
        if let Some(value) = *value
            && best.is_none_or(|(_, best)| value > best)
        {
            best = Some((index, value));
        }
    }
    (first, scores, best.map(|it| it.0))
}

/// Port of `findCoarseTieRangeMs`.
pub(super) fn tie_range(scores: &[Option<f64>], first: i32, best_index: usize) -> (i64, i64) {
    let best_score = scores[best_index].unwrap_or(f64::NEG_INFINITY);
    let spread = (TIE_MAX_SPREAD_MS / COARSE_BIN_MS) as usize;
    let tie = best_score - TIE_SCORE_EPSILON;
    let ties = |index: usize| scores[index].is_some_and(|value| value >= tie);
    let mut start = best_index;
    while start > 0 && best_index - (start - 1) <= spread && ties(start - 1) {
        start -= 1;
    }
    let mut end = best_index;
    while end + 1 < scores.len() && end + 1 - best_index <= spread && ties(end + 1) {
        end += 1;
    }
    let to_ms = |index: usize| i64::from(first + index as i32) * COARSE_BIN_MS;
    (to_ms(start), to_ms(end))
}

/// Port of `buildDelayOnlySearchSeedFromScores`.
pub(super) fn seed_from_scores(scores: &[Option<f64>], first: i32, best_index: usize) -> Seed {
    let best_score = scores[best_index].unwrap_or(f64::NEG_INFINITY);
    let distinct = ((DELAY_ONLY_DISTINCT_OFFSET_MS + COARSE_BIN_MS - 1) / COARSE_BIN_MS) as usize;
    let second = scores
        .iter()
        .enumerate()
        .filter(|(index, _)| index.abs_diff(best_index) >= distinct)
        .filter_map(|(_, value)| *value)
        .fold(None, |acc: Option<f64>, value| {
            Some(acc.map_or(value, |acc| acc.max(value)))
        });
    let (tie_start_ms, tie_end_ms) = tie_range(scores, first, best_index);
    Seed {
        coarse: Candidate {
            scale: 1.0,
            intercept_ms: i64::from(first + best_index as i32) * COARSE_BIN_MS,
            score: best_score,
        },
        margin: best_score - second.unwrap_or(0.0),
        tie_start_ms,
        tie_end_ms,
    }
}

/// Port of `prepareDelayOnlySearchEvidence` (±180 s unit-scale seed).
pub(super) fn delay_seed(reference: &Prepared, target: &Prepared) -> Option<Seed> {
    let (first, scores, best) = coarse_scores(&reference.coarse, &target.coarse, MAX_OFFSET_MS);
    Some(seed_from_scores(&scores, first, best?))
}

/// Port of `startAgreement`.
pub(super) fn start_agreement(reference: &[i64], target: &[i64], scale: f64, intercept_ms: i64) -> f64 {
    let mut agreement = 0.0;
    let mut low = 0;
    let inverse = 1.0 / (START_AGREEMENT_TOLERANCE_MS + 1) as f64;
    for &start in target {
        let mapped = (start as f64 * scale).round() as i64 + intercept_ms;
        while low < reference.len() && reference[low] < mapped {
            low += 1;
        }
        let mut nearest = i64::MAX;
        if low < reference.len() {
            nearest = reference[low] - mapped;
        }
        if low > 0 {
            nearest = nearest.min(mapped - reference[low - 1]);
        }
        if nearest <= START_AGREEMENT_TOLERANCE_MS {
            agreement += 1.0 - nearest as f64 * inverse;
        }
    }
    agreement / target.len() as f64
}

/// Port of `fineActivitySearch`: 100 ms steps around the coarse tie range; ties go to the delay
/// whose starts land best on reference starts.
pub(super) fn fine_search(
    reference: &Prepared,
    target_fine: &Timeline,
    target_starts: &[i64],
    scale: f64,
    seed: &Seed,
) -> Option<Candidate> {
    let coarse = seed.coarse.intercept_ms;
    let from = (seed.tie_start_ms - FINE_RADIUS_MS).max(coarse - TIE_MAX_SPREAD_MS);
    let to = (seed.tie_end_ms + FINE_RADIUS_MS).min(coarse + TIE_MAX_SPREAD_MS);
    let mut scored = Vec::new();
    let mut offset = from;
    while offset <= to {
        if cancel::requested() {
            return None;
        }
        let bins = (offset as f64 / FINE_BIN_MS as f64).round() as i32;
        if let Some(value) = score(&reference.fine, target_fine, bins) {
            scored.push(Candidate {
                scale,
                intercept_ms: i64::from(bins) * FINE_BIN_MS,
                score: value,
            });
        }
        offset += FINE_BIN_MS;
    }
    let mut best = *scored.first()?;
    for candidate in &scored {
        if candidate.score > best.score {
            best = *candidate;
        }
    }
    if reference.starts.is_empty() || target_starts.is_empty() {
        return Some(best);
    }
    let tied: Vec<&Candidate> = scored
        .iter()
        .filter(|it| it.score >= best.score - TIE_SCORE_EPSILON)
        .collect();
    if tied.len() < 2 {
        return Some(best);
    }
    let mut chosen = best;
    let mut chosen_agreement = start_agreement(&reference.starts, target_starts, scale, best.intercept_ms);
    for candidate in tied {
        if *candidate == best {
            continue;
        }
        let agreement = start_agreement(&reference.starts, target_starts, scale, candidate.intercept_ms);
        if agreement > chosen_agreement {
            chosen = *candidate;
            chosen_agreement = agreement;
        }
    }
    Some(chosen)
}

/// Port of `AutoSyncDelayOnlyAlignment`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct DelayOnly {
    pub offset_ms: f64,
    pub score: f64,
    pub margin: f64,
    pub segments_passed: usize,
    pub stable_segment_margin_override: bool,
}

/// Port of `findDelayOnlyAlignment`.
#[allow(dead_code)]
pub(super) fn find_delay_only(
    reference: &[Span],
    target: &[Span],
    allow_ambiguous_margin: bool,
) -> Option<DelayOnly> {
    if reference.len() < DELAY_ONLY_MIN_CUES || target.len() < DELAY_ONLY_MIN_CUES {
        return None;
    }
    find_delay_only_prepared(
        &prepare(reference)?,
        &prepare(target)?,
        target.len(),
        allow_ambiguous_margin,
        false,
        None,
    )
}

/// Port of `findDelayOnlyAlignmentPrepared` without an offset cap.
pub(super) fn find_delay_only_prepared(
    reference: &Prepared,
    target: &Prepared,
    target_size: usize,
    allow_ambiguous_margin: bool,
    allow_stable_segment_margin_override: bool,
    seed: Option<Seed>,
) -> Option<DelayOnly> {
    let seed = match seed {
        Some(seed) => seed,
        None => delay_seed(reference, target)?,
    };
    let margin = seed.margin;
    let margin_accepted = allow_ambiguous_margin || margin >= DELAY_ONLY_MIN_MARGIN;
    let stable_override = allow_stable_segment_margin_override
        && !allow_ambiguous_margin
        && margin >= DELAY_ONLY_STABLE_OVERRIDE_MIN_MARGIN;
    if !margin_accepted && !stable_override {
        return None;
    }
    let best = fine_search(reference, &target.fine, &target.starts, 1.0, &seed).unwrap_or(seed.coarse);
    if best.score < DELAY_ONLY_MIN_SCORE {
        return None;
    }
    let global = (best.intercept_ms as f64 / FINE_BIN_MS as f64).round() as i32;
    let radius = (DELAY_ONLY_SEGMENT_SEARCH_RADIUS_MS / FINE_BIN_MS) as i32;
    let max_delta = (DELAY_ONLY_MAX_SEGMENT_OFFSET_DELTA_MS / FINE_BIN_MS) as i32;
    let (mut available, mut passed) = (0, 0);
    for segment in 0..=2 {
        if cancel::requested() {
            return None;
        }
        if allow_ambiguous_margin {
            let Some(coverage) = segment_score(&reference.fine, &target.fine, global, segment, true) else {
                continue;
            };
            available += 1;
            if coverage >= DELAY_ONLY_MIN_SEGMENT_SCORE {
                passed += 1;
            }
            continue;
        }
        let scores: Vec<Option<f64>> = (-radius..=radius)
            .map(|delta| segment_score(&reference.fine, &target.fine, global + delta, segment, false))
            .collect();
        let Some(segment_best) = scores.iter().flatten().copied().reduce(f64::max) else {
            continue;
        };
        // A tie with this third's best is agreement, not drift: the closest delay decides.
        let mut chosen = global;
        let mut closest = i32::MAX;
        for (delta, value) in (-radius..=radius).zip(&scores) {
            if value.is_some_and(|value| value >= segment_best - TIE_SCORE_EPSILON) && delta.abs() < closest {
                closest = delta.abs();
                chosen = global + delta;
            }
        }
        available += 1;
        if segment_best >= DELAY_ONLY_MIN_SEGMENT_SCORE && (chosen - global).abs() <= max_delta {
            passed += 1;
        }
    }
    let required = if target_size < SMALL_SAMPLE_CUE_LIMIT {
        2
    } else {
        3
    };
    if available < required || passed < required {
        return None;
    }
    Some(DelayOnly {
        offset_ms: best.intercept_ms as f64,
        score: best.score,
        margin,
        segments_passed: passed,
        stable_segment_margin_override: !margin_accepted && stable_override,
    })
}

#[cfg(test)]
pub(super) mod tests;
