//! Port of `AutoSyncReferenceConsistency` at `3bc13a527`: embedded tracks share one video, so
//! a track no other independent source confirms at a near-zero delay, while two others confirm
//! each other, is mistimed and dropped as a reference.

use super::activity::{self, Prepared};

pub(super) const MAX_CHECKED_REFERENCES: usize = 8;
const MAX_CHECKED_SOURCES: usize = 6;
const SAME_SOURCE_MIN_OVERLAP: f64 = 0.90;
const MAX_AGREEING_OFFSET_MS: f64 = 1_000.0;

pub(super) struct Reference<'a> {
    pub key: &'a str,
    pub activity: Prepared,
    pub cue_count: usize,
}

fn agree(reference: &Reference<'_>, target: &Reference<'_>) -> bool {
    activity::find_delay_only_prepared(
        &reference.activity,
        &target.activity,
        target.cue_count,
        false,
        false,
        None,
    )
    .is_some_and(|alignment| alignment.offset_ms.abs() <= MAX_AGREEING_OFFSET_MS)
}

/// Port of `isSameSource`: near-identical 100 ms activity (one source in several variants).
pub(super) fn is_same_source(first: &Prepared, second: &Prepared) -> bool {
    activity::fine_overlap(&first.fine, &second.fine) >= SAME_SOURCE_MIN_OVERLAP
}

/// Keys to drop; empty with fewer than three independent sources.
pub(super) fn outliers(references: &[Reference<'_>]) -> Vec<String> {
    let mut sources: Vec<Vec<&Reference<'_>>> = Vec::new();
    for reference in references.iter().take(MAX_CHECKED_REFERENCES) {
        match sources.iter_mut().find(|source| {
            activity::fine_overlap(&source[0].activity.fine, &reference.activity.fine)
                >= SAME_SOURCE_MIN_OVERLAP
        }) {
            Some(source) => source.push(reference),
            None => sources.push(vec![reference]),
        }
    }
    sources.truncate(MAX_CHECKED_SOURCES);
    let count = sources.len();
    if count < 3 {
        return Vec::new();
    }
    let mut agrees = vec![vec![false; count]; count];
    let mut has = vec![false; count];
    for first in 0..count {
        for second in first + 1..count {
            if has[first] && has[second] {
                continue;
            }
            if agree(sources[first][0], sources[second][0]) {
                agrees[first][second] = true;
                agrees[second][first] = true;
                has[first] = true;
                has[second] = true;
            }
        }
    }
    let mut dropped = Vec::new();
    for candidate in 0..count {
        if agrees[candidate].iter().any(|it| *it) {
            continue;
        }
        let others_confirm = (0..count).any(|first| {
            first != candidate
                && (0..count).any(|second| second != candidate && second != first && agrees[first][second])
        });
        if others_confirm {
            dropped.extend(sources[candidate].iter().map(|it| it.key.to_owned()));
        }
    }
    dropped
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::autosync::activity::tests::dialogue;

    fn reference<'a>(key: &'a str, cues: &[(i64, i64)]) -> Reference<'a> {
        Reference {
            key,
            activity: activity::prepare(cues).unwrap(),
            cue_count: cues.len(),
        }
    }

    #[test]
    fn a_mistimed_track_is_dropped_when_two_others_agree() {
        let english = dialogue(300, 51);
        // Independent sources: different line splits of the same timing.
        let spanish: Vec<(i64, i64)> = english
            .iter()
            .map(|&(start, end)| (start + 120, end - 80))
            .collect();
        let french: Vec<(i64, i64)> = english
            .iter()
            .map(|&(start, end)| (start - 150, end + 200))
            .collect();
        let shifted: Vec<(i64, i64)> = english
            .iter()
            .map(|&(start, end)| (start + 7_000, end + 7_000))
            .collect();
        let references = [
            reference("en", &english),
            reference("es", &spanish),
            reference("fr", &french),
            reference("late", &shifted),
        ];
        assert_eq!(outliers(&references), ["late"]);
        assert!(outliers(&references[..2]).is_empty());
    }

    #[test]
    fn near_identical_copies_count_as_one_source() {
        let english = dialogue(300, 51);
        let shifted: Vec<(i64, i64)> = english
            .iter()
            .map(|&(start, end)| (start + 7_000, end + 7_000))
            .collect();
        let references = [
            reference("chs", &english),
            reference("cht", &english),
            reference("late", &shifted),
        ];
        assert!(outliers(&references).is_empty());
    }
}
