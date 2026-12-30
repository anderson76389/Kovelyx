//! Reference track classification, ordering and deduplication from `AutomaticSubtitleSync`
//! (`buildReferenceProfile`, `orderReferenceProfiles`, `deduplicateReferenceTracks`,
//! `isSparseTarget`) at `3bc13a527`.

use super::Span;
use std::cmp::Ordering;
use std::collections::BTreeSet;

const MIN_FULL_DIALOGUE_CUES: usize = 8;
const MIN_FULL_DIALOGUE_CLASSIFICATION_SPAN_MS: i64 = 30_000;
const MIN_FULL_DIALOGUE_DENSITY_PER_MINUTE: f64 = 2.0;
const MIN_LOW_DENSITY_DIALOGUE_CUES: usize = 20;
const MIN_LOW_DENSITY_DENSITY_PER_MINUTE: f64 = 0.4;
const MIN_INDEXED_REFERENCE_SPAN_MS: i64 = 45_000;
/// Indexed timelines carry no text, so the upstream dialogue ratio falls back to 0.5.
const INDEXED_DIALOGUE_RATIO: f64 = 0.5;

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Track {
    pub key: String,
    pub label: String,
    pub forced: bool,
    pub commentary: bool,
    pub hearing_impaired: bool,
    pub describes_video: bool,
    /// `ReferenceTrack.roleFlags` (`AutoSyncTrackFlags`): commentary, describes video/music,
    /// transcribes dialog and subtitle flags.
    pub role_flags: u32,
    /// `ReferenceTrack.sampled`: a live reference covering only the played minutes.
    pub sampled: bool,
    pub cues: Vec<Span>,
    /// Starts whose end was estimated because the index had no duration.
    pub estimated: BTreeSet<i64>,
}

impl Track {
    fn label_contains(&self, needles: &[&str]) -> bool {
        let label = self.label.to_lowercase();
        needles.iter().any(|needle| label.contains(needle))
    }

    fn is_forced(&self) -> bool {
        self.forced || self.label_contains(&["forced", "foreign only", "signs only", "songs only"])
    }

    fn is_commentary(&self) -> bool {
        self.commentary || self.label_contains(&["commentary"])
    }

    fn is_descriptive(&self) -> bool {
        self.describes_video || self.label_contains(&["audio description", "descriptive subtitle"])
    }

    pub fn is_sdh(&self) -> bool {
        self.hearing_impaired
            || self.label_contains(&[
                "sdh",
                "shd",
                "hoh",
                "hearing impaired",
                "hearing-impaired",
                "closed caption",
            ])
    }
}

pub(super) fn span_ms(cues: &[Span]) -> i64 {
    match (cues.first(), cues.last()) {
        (Some(first), Some(last)) if cues.len() >= 2 => last.1 - first.0,
        _ => 0,
    }
}

struct Profile {
    track: Track,
    span: i64,
    full_dialogue: bool,
    forced_candidate: bool,
    low_density: bool,
    unflagged_sparse: bool,
    score: f64,
}

fn profile(track: Track) -> Profile {
    let count = track.cues.len();
    let span = span_ms(&track.cues);
    let density = if span <= 0 {
        0.0
    } else {
        count as f64 * 60_000.0 / span as f64
    };
    let eligible = count >= MIN_FULL_DIALOGUE_CUES
        && span >= MIN_FULL_DIALOGUE_CLASSIFICATION_SPAN_MS
        && !track.is_commentary()
        && !track.is_descriptive();
    let forced = track.is_forced();
    // Indexed MKV/MP4 timelines carry no text cues, so the dialogue ratio stays 0.5; live
    // text cues are not produced by the desktop loaders.
    let full_dialogue_candidate =
        eligible && (track.sampled || density >= MIN_FULL_DIALOGUE_DENSITY_PER_MINUTE);
    let full_dialogue = full_dialogue_candidate && !forced;
    let low_density = eligible
        && !forced
        && !full_dialogue
        && count >= MIN_LOW_DENSITY_DIALOGUE_CUES
        && density >= MIN_LOW_DENSITY_DENSITY_PER_MINUTE;
    let dialogue_role_bonus = if track.role_flags & 0x1000 != 0 { 8.0 } else { 0.0 };
    let subtitle_role_bonus = if track.role_flags & 0x80 != 0 { 4.0 } else { 0.0 };
    let score = count as f64 * 2.0
        + density.min(20.0) * 1.5
        + INDEXED_DIALOGUE_RATIO * 20.0
        + dialogue_role_bonus
        + subtitle_role_bonus
        - if track.is_sdh() { 5.0 } else { 0.0 };
    Profile {
        span,
        full_dialogue,
        forced_candidate: eligible && forced,
        low_density,
        unflagged_sparse: eligible && !forced && !full_dialogue,
        score,
        track,
    }
}

fn ordered(mut profiles: Vec<&Profile>) -> Vec<Track> {
    profiles.sort_by(|left, right| {
        right
            .full_dialogue
            .cmp(&left.full_dialogue)
            .then(right.score.partial_cmp(&left.score).unwrap_or(Ordering::Equal))
            .then(left.track.is_sdh().cmp(&right.track.is_sdh()))
            .then(left.track.key.cmp(&right.track.key))
    });
    profiles
        .into_iter()
        .map(|profile| profile.track.clone())
        .collect()
}

/// Keeps one track per identical timing, preferring non-SDH and then the lowest key.
fn deduplicate(tracks: Vec<Track>) -> Vec<Track> {
    let mut groups: Vec<Track> = Vec::new();
    for track in tracks {
        match groups.iter_mut().find(|kept| kept.cues == track.cues) {
            Some(kept) => {
                if (track.is_sdh(), &track.key) < (kept.is_sdh(), &kept.key) {
                    *kept = track;
                }
            }
            None => groups.push(track),
        }
    }
    groups
}

/// Returns the ordered references and the forced/sparse fallback references.
pub(super) fn prepare(tracks: Vec<Track>) -> (Vec<Track>, Vec<Track>) {
    let profiles: Vec<Profile> = tracks.into_iter().map(profile).collect();
    let preferred: Vec<&Profile> = profiles
        .iter()
        .filter(|it| {
            it.full_dialogue
                && it.track.cues.len() >= MIN_FULL_DIALOGUE_CUES
                && it.span >= MIN_INDEXED_REFERENCE_SPAN_MS
        })
        .collect();
    let low_density: Vec<&Profile> = profiles
        .iter()
        .filter(|it| it.low_density && it.span >= MIN_INDEXED_REFERENCE_SPAN_MS)
        .collect();
    let sparse: Vec<&Profile> = profiles
        .iter()
        .filter(|it| (it.forced_candidate || it.unflagged_sparse) && it.span >= MIN_INDEXED_REFERENCE_SPAN_MS)
        .collect();
    let (references, fallback) = if !preferred.is_empty() {
        (ordered(preferred), ordered(sparse))
    } else if !low_density.is_empty() {
        let keys: Vec<&str> = low_density.iter().map(|it| it.track.key.as_str()).collect();
        let rest = sparse
            .into_iter()
            .filter(|it| !keys.contains(&it.track.key.as_str()))
            .collect();
        (ordered(low_density), ordered(rest))
    } else {
        (ordered(sparse), Vec::new())
    };
    (deduplicate(without_outliers(references)), deduplicate(fallback))
}

/// `filterOutliersAndDeduplicate`: with three or more references, drop the ones no other
/// independent source confirms (first `MAX_CHECKED_REFERENCES` checked).
fn without_outliers(references: Vec<Track>) -> Vec<Track> {
    if references.len() < 3 {
        return references;
    }
    let checked: Vec<super::consistency::Reference<'_>> = references
        .iter()
        .take(super::consistency::MAX_CHECKED_REFERENCES)
        .filter_map(|track| {
            Some(super::consistency::Reference {
                key: &track.key,
                activity: super::activity::prepare(&track.cues)?,
                cue_count: track.cues.len(),
            })
        })
        .collect();
    let dropped = super::consistency::outliers(&checked);
    if dropped.is_empty() {
        return references;
    }
    references
        .into_iter()
        .filter(|track| !dropped.contains(&track.key))
        .collect()
}

pub(super) fn is_sparse_target(target: &[Span], references: &[Track]) -> bool {
    if target.len() < MIN_FULL_DIALOGUE_CUES {
        return false;
    }
    let span = span_ms(target);
    if span >= 60_000 && (target.len() as f64 * 60_000.0 / span as f64) < MIN_FULL_DIALOGUE_DENSITY_PER_MINUTE
    {
        return true;
    }
    let mut sizes: Vec<usize> = references.iter().map(|track| track.cues.len()).collect();
    if sizes.is_empty() {
        return false;
    }
    sizes.sort_unstable();
    sizes[sizes.len() / 2] >= target.len() * 3
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(key: &str, label: &str, count: i64, gap: i64) -> Track {
        Track {
            key: key.into(),
            label: label.into(),
            cues: (0..count)
                .map(|index| (index * gap, index * gap + 1000))
                .collect(),
            ..Track::default()
        }
    }

    #[test]
    fn role_flags_bonus_ranks_dialogue_and_subtitle_tracks() {
        let mut plain = track("mkv-cues:1", "eng", 20, 5000);
        plain.role_flags = 0;
        let mut flagged = track("mkv-cues:2", "eng", 20, 5000);
        flagged.role_flags = 0x1000 | 0x80;
        plain.key = "plain".into();
        flagged.key = "flagged".into();
        let (preferred, _) = prepare(vec![plain, flagged]);
        assert_eq!(preferred[0].key, "flagged");
        let mut sampled = track("mkv-cues:3", "eng", 20, 600_000);
        sampled.sampled = true;
        let (preferred, _) = prepare(vec![sampled]);
        assert_eq!(preferred.len(), 1);
    }

    #[test]
    fn full_dialogue_outranks_forced_and_commentary_is_dropped() {
        let mut forced = track("mkv-cues:3", "eng [Forced]", 12, 6000);
        forced.forced = true;
        let commentary = track("mkv-cues:4", "Director commentary", 400, 5000);
        let (references, fallback) = prepare(vec![
            forced.clone(),
            commentary,
            track("mkv-cues:2", "English", 300, 5000),
        ]);
        assert_eq!(
            references.iter().map(|it| it.key.as_str()).collect::<Vec<_>>(),
            ["mkv-cues:2"]
        );
        assert_eq!(fallback, vec![forced]);
    }

    #[test]
    fn identical_timelines_keep_the_non_sdh_copy() {
        let mut sdh = track("mkv-cues:2", "English", 50, 5000);
        sdh.hearing_impaired = true;
        let plain = track("mkv-cues:5", "English", 50, 5000);
        let (references, _) = prepare(vec![sdh, plain]);
        assert_eq!(references.len(), 1);
        assert_eq!(references[0].key, "mkv-cues:5");
    }

    #[test]
    fn short_spans_and_sparse_targets() {
        assert!(prepare(vec![track("a", "", 8, 5000)]).0.is_empty());
        let references = [track("a", "", 90, 5000)];
        assert!(is_sparse_target(&track("t", "", 10, 20_000).cues, &references));
        assert!(!is_sparse_target(&track("t", "", 90, 5000).cues, &references));
    }
}
