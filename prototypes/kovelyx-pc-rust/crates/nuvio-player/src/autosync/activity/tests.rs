use super::*;

/// Irregular dialogue: gaps of 0.4-9 s and durations of 0.8-4.5 s from a fixed LCG.
pub(crate) fn dialogue(count: usize, seed: u64) -> Vec<Span> {
    let mut state = seed;
    let mut next = |modulo: i64| {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((state >> 33) as i64) % modulo
    };
    let mut time = 5_000;
    (0..count)
        .map(|_| {
            time += 400 + next(8_600);
            let span = (time, time + 800 + next(3_700));
            time = span.1;
            span
        })
        .collect()
}

fn shift(cues: &[Span], offset: i64) -> Vec<Span> {
    cues.iter()
        .map(|&(start, end)| (start + offset, end + offset))
        .collect()
}

#[test]
fn timeline_marks_bins_and_prefix_counts() {
    let line = timeline(&[(0, 450), (1_000, 1_050), (64_000, 64_100)], 1.0, 100).unwrap();
    assert_eq!((line.first, line.last, line.active), (0, 640, 5 + 1 + 1));
    assert_eq!(line.prefix_count(5), 5);
    assert_eq!(line.prefix_count(641), 7);
    assert!(timeline(&[(0, 1)], 1.2, 100).is_none());
}

#[test]
fn delay_only_finds_a_constant_offset_with_three_segments() {
    let reference = dialogue(300, 7);
    let target = shift(&reference, -2_300);
    let found = find_delay_only(&reference, &target, false).unwrap();
    assert_eq!(found.offset_ms, 2_300.0);
    assert_eq!(found.segments_passed, 3);
    assert!(found.score > 0.95 && found.margin > 0.3, "{found:?}");
    let late = find_delay_only(&reference, &shift(&reference, 41_700), false).unwrap();
    assert_eq!(late.offset_ms, -41_700.0);
}

#[test]
fn delay_only_rejects_drift_and_unrelated_timelines() {
    let reference = dialogue(300, 7);
    let drifted: Vec<Span> = reference
        .iter()
        .map(|&(start, end)| {
            (
                (start as f64 * 25.0 / 23.976) as i64,
                (end as f64 * 25.0 / 23.976) as i64,
            )
        })
        .collect();
    assert_eq!(find_delay_only(&reference, &drifted, false), None);
    assert_eq!(find_delay_only(&reference, &dialogue(300, 99), false), None);
    assert_eq!(find_delay_only(&reference, &reference[..3], false), None);
}

#[test]
fn start_agreement_breaks_ties_between_overlapping_delays() {
    assert_eq!(start_agreement(&[1_000, 5_000], &[900, 4_900], 1.0, 100), 1.0);
    assert!(start_agreement(&[1_000, 5_000], &[900, 4_900], 1.0, 0) < 0.6);
    assert_eq!(start_agreement(&[1_000], &[0], 1.0, 0), 0.0);
}
