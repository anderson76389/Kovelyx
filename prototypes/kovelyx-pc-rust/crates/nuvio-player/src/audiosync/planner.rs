//! Chooses where to sample a film's audio ahead of playback (`DialogueSpotPlanner.kt`).

use super::track::SubtitleSpeechTrack;

const TIMING_SLACK_MS: i64 = 10_000;
const STEP_MS: i64 = 5_000;
const OPENING_MS: i64 = 8_000;
const OPENING_SLACK_MS: i64 = 20_000;
const SKIP_START_MS: i64 = 3 * 60_000;
const SKIP_END_MS: i64 = 6 * 60_000;

pub struct DialogueSpotPlanner;

impl DialogueSpotPlanner {
    /// Up to `count` spot start times (media ms) of `spot_ms` each within `duration_ms`,
    /// after `not_before_ms`, most widely spread first.
    pub fn plan(
        tracks: &[SubtitleSpeechTrack],
        duration_ms: i64,
        count: usize,
        spot_ms: i64,
        not_before_ms: i64,
    ) -> Vec<i64> {
        let from = SKIP_START_MS.max(not_before_ms);
        let to = duration_ms - SKIP_END_MS - spot_ms;
        if count == 0 || to <= from {
            return Vec::new();
        }
        let sections = count.min(((to - from) / (2 * spot_ms)) as usize).max(1);
        let section_ms = (to - from) / sections as i64;
        let usable: Vec<&SubtitleSpeechTrack> = tracks.iter().filter(|track| track.size() > 0).collect();
        let spots: Vec<i64> = (0..sections)
            .map(|index| {
                let section_start = from + index as i64 * section_ms;
                let section_end = section_start + section_ms;
                if usable.is_empty() {
                    section_start + section_ms / 2
                } else {
                    let mut best = section_start + section_ms / 2;
                    let mut best_score = 0.0;
                    let mut start = section_start;
                    while start <= section_end {
                        let score = usable
                            .iter()
                            .map(|track| {
                                score(track, start, start + spot_ms) * (0.5 + opening_share(track, start))
                            })
                            .sum::<f64>()
                            / usable.len() as f64;
                        if score > best_score {
                            best_score = score;
                            best = start;
                        }
                        start += STEP_MS;
                    }
                    best
                }
            })
            .collect();
        spread_order(spots)
    }
}

fn lower_bound(values: &[i64], target: i64) -> usize {
    values.partition_point(|value| *value < target)
}

fn overlap(a: i64, b: i64, from: i64, to: i64) -> f64 {
    (b.min(to) - a.max(from)).max(0) as f64
}

fn score(track: &SubtitleSpeechTrack, from_ms: i64, to_ms: i64) -> f64 {
    let starts = &track.starts_ms;
    let ends = &track.ends_ms;
    let outer_from = from_ms - TIMING_SLACK_MS;
    let outer_to = to_ms + TIMING_SLACK_MS;
    let mut index = lower_bound(starts, outer_from);
    while index > 0 && ends[index - 1] > outer_from {
        index -= 1;
    }
    let mut covered = 0.0;
    let mut lines = 0usize;
    let mut sum = 0.0;
    let mut squares = 0.0;
    let mut previous_start: Option<i64> = None;
    while index < starts.len() && starts[index] < outer_to {
        let a = starts[index];
        let b = ends[index];
        let inner = overlap(a, b, from_ms, to_ms);
        covered += inner + 0.5 * (overlap(a, b, outer_from, outer_to) - inner);
        if let Some(previous) = previous_start {
            let gap = (a - previous) as f64;
            sum += gap;
            squares += gap * gap;
        }
        previous_start = Some(a);
        lines += 1;
        index += 1;
    }
    if lines < 3 {
        return covered;
    }
    let mean = sum / (lines - 1) as f64;
    let variation = if mean > 0.0 {
        ((squares / (lines - 1) as f64 - mean * mean).max(0.0)).sqrt() / mean
    } else {
        0.0
    };
    covered * (1.0 + variation.min(1.0))
}

fn opening_share(track: &SubtitleSpeechTrack, start_ms: i64) -> f64 {
    let from_ms = start_ms - OPENING_SLACK_MS;
    let to_ms = start_ms + OPENING_MS + OPENING_SLACK_MS;
    let starts = &track.starts_ms;
    let ends = &track.ends_ms;
    let mut index = lower_bound(starts, from_ms);
    while index > 0 && ends[index - 1] > from_ms {
        index -= 1;
    }
    let mut covered = 0.0;
    while index < starts.len() && starts[index] < to_ms {
        covered += overlap(starts[index], ends[index], from_ms, to_ms);
        index += 1;
    }
    (covered / (to_ms - from_ms) as f64).min(1.0)
}

fn spread_order(spots: Vec<i64>) -> Vec<i64> {
    let mut remaining = spots;
    let mut ordered = Vec::with_capacity(remaining.len());
    if remaining.is_empty() {
        return ordered;
    }
    ordered.push(remaining.remove(remaining.len() / 2));
    while !remaining.is_empty() {
        let mut best_index = 0;
        let mut best_distance = -1;
        for (index, spot) in remaining.iter().enumerate() {
            let distance = ordered
                .iter()
                .map(|taken| (taken - spot).abs())
                .min()
                .unwrap_or(0);
            if distance > best_distance {
                best_distance = distance;
                best_index = index;
            }
        }
        ordered.push(remaining.remove(best_index));
    }
    ordered
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn cues(seed: u64, from_ms: i64, to_ms: i64) -> Vec<(i64, i64, String)> {
        let state = AtomicU64::new(seed);
        let random = |bound: u64| -> i64 {
            let mut value = state.load(Ordering::Relaxed);
            value = value
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            state.store(value, Ordering::Relaxed);
            ((value >> 33) % bound) as i64
        };
        let mut cursor = from_ms;
        let mut result = Vec::new();
        while cursor < to_ms {
            let duration = 800 + random(1_200);
            let gap = if random(5) == 0 {
                200 + random(3_000)
            } else {
                200 + random(800)
            };
            if cursor + duration > to_ms {
                break;
            }
            result.push((cursor, cursor + duration, "Dialogue line".to_string()));
            cursor += duration + gap;
        }
        result
    }

    fn overlap_cues(cues: &[(i64, i64, String)], from: i64, to: i64) -> i64 {
        cues.iter()
            .map(|(a, b, _)| ((*b).min(to) - (*a).max(from)).max(0))
            .sum()
    }

    #[test]
    fn spots_land_on_dialogue_even_with_off_timing() {
        let film_ms = 100 * 60_000;
        let scenes: Vec<i64> = [12, 31, 47, 66, 83]
            .into_iter()
            .map(|minute| minute * 60_000)
            .collect();
        let spoken: Vec<_> = scenes
            .iter()
            .flat_map(|scene| cues(*scene as u64, *scene, scene + 90_000))
            .collect();
        let late: Vec<_> = spoken
            .iter()
            .map(|(a, b, text)| (a + 8_000, b + 8_000, text.clone()))
            .collect();
        let track = SubtitleSpeechTrack::from_cues(&late);
        let spots = DialogueSpotPlanner::plan(&[track], film_ms, 4, 30_000, 0);
        assert_eq!(spots.len(), 4);
        for spot in &spots {
            assert!(overlap_cues(&spoken, *spot, *spot + 30_000) > 10_000);
        }
        assert!((spots[0] - spots[1]).abs() > 20 * 60_000);
    }

    #[test]
    fn spot_openings_find_speech_when_subtitle_off() {
        let film_ms = 100 * 60_000;
        let mut spoken = Vec::new();
        for (index, _) in (0..4).enumerate() {
            let base = (8 + index as i64 * 22) * 60_000;
            spoken.extend(cues(70 + index as u64, base, base + 25_000));
            spoken.extend(cues(80 + index as u64, base + 9 * 60_000, base + 12 * 60_000));
        }
        let early: Vec<_> = spoken
            .iter()
            .map(|(a, b, text)| (a - 15_000, b - 15_000, text.clone()))
            .collect();
        let track = SubtitleSpeechTrack::from_cues(&early);
        let spots = DialogueSpotPlanner::plan(&[track], film_ms, 4, 30_000, 0);
        assert_eq!(spots.len(), 4);
        for spot in &spots {
            assert!(overlap_cues(&spoken, *spot, *spot + 8_000) > 4_000);
        }
    }

    #[test]
    fn spots_are_evenly_spread_without_subtitles() {
        let film_ms = 100 * 60_000;
        let spots = DialogueSpotPlanner::plan(&[], film_ms, 4, 30_000, 5 * 60_000);
        assert_eq!(spots.len(), 4);
        assert!(
            spots
                .iter()
                .all(|spot| *spot >= 5 * 60_000 && *spot <= film_ms - 6 * 60_000)
        );
        let mut sorted = spots.clone();
        sorted.sort();
        for pair in sorted.windows(2) {
            assert!(pair[1] - pair[0] > 15 * 60_000);
        }
    }
}
