use super::*;
use crate::autosync::activity::tests::dialogue;

fn shift(cues: &[Span], offset: i64) -> Vec<Span> {
    cues.iter()
        .map(|&(start, end)| (start + offset, end + offset))
        .collect()
}

#[test]
fn dp_matches_one_to_one_and_merged_lines() {
    let reference = dialogue(60, 3);
    let mut target = shift(&reference, 0);
    // Split cue 10 into two target lines (1:2) and drop cue 30 from the target.
    let (start, end) = target[10];
    let middle = (start + end) / 2;
    target.splice(10..11, [(start, middle - 50), (middle, end)]);
    target.remove(31);
    let result = retime_with_seed(&reference, &target, 1.0, 0.0, &BTreeSet::new()).unwrap();
    assert!(result.confident, "{:?}", result.reject);
    assert_eq!(result.counts[1], 1, "{:?}", result.counts);
    assert_eq!(result.skipped_target, 0);
    assert!(result.reference_coverage < 1.0);
    assert_eq!(result.cues[0], target[0]);
}

/// `cancellationCheck` (`AutoSyncTimelineRetime.kt`): a cancelled run stops in the DP and the
/// searches and returns nothing.
#[test]
fn retime_returns_nothing_once_the_run_is_cancelled() {
    use crate::autosync::cancel::{self, CancelToken};
    let reference = dialogue(400, 11);
    let target = shift(&reference, -2_340);
    let live = CancelToken::new();
    assert!(
        cancel::with(&live, || retime(
            &reference,
            &target,
            &BTreeSet::new(),
            false,
            None,
            false
        ))
        .is_some()
    );
    let cancelled = CancelToken::new();
    cancelled.cancel();
    cancel::with(&cancelled, || {
        assert!(retime(&reference, &target, &BTreeSet::new(), false, None, false).is_none());
        assert!(retime_with_seed(&reference, &target, 1.0, 2_340.0, &BTreeSet::new()).is_none());
    });
}

#[test]
fn local_shift_outliers_take_the_window_median() {
    let shifts = [0, 10, -10, 900, 5, 0, 10, 0];
    assert_eq!(reject_local_shift_outliers(&shifts)[3], 5);
    assert_eq!(reject_local_shift_outliers(&shifts[..6]), shifts[..6]);
}

#[test]
fn delay_applies_the_refined_median_offset_on_both_paths() {
    let reference = dialogue(400, 11);
    let target = shift(&reference, -2_340);
    let result = retime(&reference, &target, &BTreeSet::new(), false, None, false).unwrap();
    assert!(result.confident);
    assert_eq!(result.alignment_intercept_ms, 2_340.0);
    assert_eq!(result.cues[5], reference[5]);
    assert_eq!(result.max_alignment_shift_ms(&target), 2_340.0);
    let relaxed = retime(&reference, &target, &BTreeSet::new(), true, None, false).unwrap();
    assert_eq!(relaxed.alignment_intercept_ms, 2_340.0);
    let unrelated = retime(
        &reference,
        &dialogue(400, 12),
        &BTreeSet::new(),
        false,
        None,
        false,
    );
    assert!(unrelated.is_none_or(|it| !it.confident));
}

#[test]
fn dp_weights_starts_for_estimated_reference_ends() {
    let reference = dialogue(300, 5);
    let estimated: BTreeSet<i64> = reference.iter().map(|cue| cue.0).collect();
    let coarse: Vec<Span> = reference
        .iter()
        .map(|&(start, _)| (start, start + 2_000))
        .collect();
    let target = shift(&reference, 4_100);
    let result = retime_with_seed(&coarse, &target, 1.0, -4_100.0, &estimated).unwrap();
    assert!(result.confident, "{:?}", result.reject);
    assert_eq!(result.skipped_target, 0, "{:?}", result.counts);
    assert_eq!(result.cues[7], reference[7]);
    let strict = retime_with_seed(&coarse, &target, 1.0, -4_100.0, &BTreeSet::new()).unwrap();
    assert!(strict.average_group_cost > result.average_group_cost);
}

#[test]
fn sparse_forced_target_aligns_against_full_dialogue() {
    let reference = dialogue(400, 41);
    let forced: Vec<Span> = reference
        .iter()
        .step_by(5)
        .map(|&(start, end)| (start + 2_600, end + 2_600))
        .collect();
    let starts: Vec<i64> = reference.iter().map(|cue| cue.0).collect();
    let direct = sparse(&reference, &forced, &starts).expect("sparse fit");
    assert_eq!(direct.alignment_intercept_ms, -2_600.0);
    assert_eq!(direct.cues[3], reference[15]);
    let result = retime(&reference, &forced, &BTreeSet::new(), false, None, false).expect("fallback");
    assert_eq!(result.alignment_intercept_ms, -2_600.0);
    let unrelated: Vec<Span> = dialogue(400, 42).into_iter().step_by(5).collect();
    assert!(sparse(&reference, &unrelated, &starts).is_none());
    assert!(sparse(&reference, &forced[..7], &starts).is_none());
}

#[test]
fn grouped_reply_second_line_starts_with_its_reference() {
    let reference = [
        (0, 1000),
        (3000, 4000),
        (6000, 7000),
        (8000, 9500),
        (12_000, 13_000),
        (15_000, 16_000),
    ];
    let target = [
        (0, 1000),
        (3000, 4000),
        (6000, 7000),
        (7400, 9500),
        (12_000, 13_000),
        (15_000, 16_000),
    ];
    let group = |reference_start, count, target_start| Group {
        reference_start,
        reference_count: count,
        target_start,
        target_count: count,
        cost: 0.1,
    };
    let result = Retimed {
        cues: target.to_vec(),
        groups: vec![
            group(0, 1, 0),
            group(1, 1, 1),
            group(2, 2, 2),
            group(4, 1, 4),
            group(5, 1, 5),
        ],
        counts: [4, 0, 0, 0, 0, 1],
        confident: true,
        alignment_scale: 1.0,
        ..Retimed::default()
    };
    let refined = refine_grouped_replies(&reference, &target, result.clone(), &BTreeSet::new());
    assert_eq!(refined.cues[3], (8000, 9500));
    assert_eq!(refined.cues[2], (6000, 7000));
    let estimated = BTreeSet::from([8000]);
    assert_eq!(
        refine_grouped_replies(&reference, &target, result.clone(), &estimated).cues[3],
        (7400, 9500)
    );
    let mut lonely = result;
    lonely.groups[4] = Group {
        reference_count: 2,
        ..lonely.groups[4]
    };
    lonely.groups[3] = Group {
        reference_count: 2,
        ..lonely.groups[3]
    };
    assert_eq!(
        refine_grouped_replies(&reference, &target, lonely, &BTreeSet::new()).cues[3],
        (7400, 9500)
    );
}

// kotlin.random.Random(seed) = XorWowRandom(seed, seed shr 31), six warm-up draws.
struct KotlinRandom {
    x: i32,
    y: i32,
    z: i32,
    w: i32,
    v: i32,
    add: i32,
}

impl KotlinRandom {
    fn new(seed: i32) -> Self {
        let mut r = Self {
            x: seed,
            y: seed >> 31,
            z: 0,
            w: 0,
            v: !seed,
            add: 0,
        };
        for _ in 0..6 {
            r.next_int();
        }
        r
    }

    fn next_int(&mut self) -> i32 {
        let mut t = self.x;
        t ^= (t as u32 >> 2) as i32;
        self.x = self.y;
        self.y = self.z;
        self.z = self.w;
        let v0 = self.v;
        self.w = v0;
        t = t ^ t.wrapping_shl(1) ^ v0 ^ v0.wrapping_shl(4);
        self.v = t;
        self.add = self.add.wrapping_add(362437);
        t.wrapping_add(self.add)
    }

    fn next_bits(&mut self, bit_count: u32) -> i32 {
        if bit_count == 0 {
            return 0;
        }
        ((self.next_int() as u32) >> (32 - bit_count)) as i32
    }

    fn next_int_until(&mut self, until: i32) -> i32 {
        assert!(until > 0);
        if (until & -until) == until {
            let bit_count = until.trailing_zeros();
            return self.next_bits(bit_count);
        }
        loop {
            let bits = (self.next_int() as u32 >> 1) as i32;
            let value = bits % until;
            if bits.wrapping_sub(value).wrapping_add(until - 1) >= 0 {
                return value;
            }
        }
    }
}

#[test]
fn retime_recovers_unit_scale_when_dense_estimated_end_sdh_saturates() {
    let mut random = KotlinRandom::new(42);
    let mut reference = Vec::with_capacity(1020);
    let mut target = Vec::with_capacity(900);
    let mut t = 4_000i64;
    for i in 0..1_020i64 {
        let gap = if i > 0 && i % 35 == 0 {
            6_500 + random.next_int_until(4_500) as i64
        } else {
            1_400 + random.next_int_until(1_900) as i64
        };
        let next_start = t + gap;
        let real_duration = (gap - 100).min(1_100 + random.next_int_until(1_300) as i64);
        let estimated_end = next_start.min(t + 4_000).max(t + 100);
        let sdh_only = i % 8 == 3;
        reference.push((t, estimated_end));
        if !sdh_only {
            target.push((t, t + real_duration));
        }
        t = next_start;
    }
    let estimated: BTreeSet<i64> = reference.iter().map(|cue| cue.0).collect();
    let result = retime(&reference, &target, &estimated, true, None, false)
        .expect("dense estimated-end SDH pair returned null");
    assert!(
        result.confident,
        "reject={:?} scale={} margin={}",
        result.reject, result.alignment_scale, result.activity_margin
    );
    assert!(
        (result.alignment_scale - 1.0).abs() < 1e-6,
        "scale={}",
        result.alignment_scale
    );
    let shift = result.cues[0].0 - target[0].0;
    assert!(shift.abs() <= 100, "unexpected shift {shift}");
}

#[test]
fn dense_estimated_end_sdh_fallback_rejects_unrelated_timing() {
    let mut random = KotlinRandom::new(99);
    let mut reference = Vec::with_capacity(1020);
    let mut decoy = Vec::with_capacity(900);
    let mut t_ref = 4_000i64;
    let mut t_decoy = 4_000i64;
    for i in 0..1_020i64 {
        let ref_gap = if i > 0 && i % 35 == 0 {
            7_000 + random.next_int_until(4_000) as i64
        } else {
            1_400 + random.next_int_until(1_900) as i64
        };
        let est_end = (t_ref + ref_gap).min(t_ref + 4_000).max(t_ref + 100);
        reference.push((t_ref, est_end));
        t_ref += ref_gap;
        if i < 880 {
            let decoy_gap = if i > 0 && i % 29 == 0 {
                8_000 + random.next_int_until(5_000) as i64
            } else {
                1_600 + random.next_int_until(2_200) as i64
            };
            let duration = (decoy_gap - 100).min(1_100 + random.next_int_until(1_400) as i64);
            decoy.push((t_decoy, t_decoy + duration));
            t_decoy += decoy_gap;
        }
    }
    let estimated: BTreeSet<i64> = reference.iter().map(|cue| cue.0).collect();
    let result = retime(&reference, &decoy, &estimated, true, None, false);
    assert!(result.is_none() || !result.unwrap().confident);
}
