//! Aligns a subtitle in any language to a reference subtitle by their timing patterns alone
//! (`SubtitleBridge.kt`).

use crate::audiosync::aligner::SubtitleAudioAligner;
use crate::audiosync::asr::MAX_SHIFT_SEC;
use crate::audiosync::timeline::FRAME_DURATION_MS;
use crate::audiosync::track::SubtitleSpeechTrack;

const MIN_PROMINENCE: f64 = 0.15;
const MIN_PEAK: f64 = 0.35;
const LOCAL_WINDOW_SEC: f64 = 150.0;
const LOCAL_SEARCH_SEC: f64 = 240.0;
const LOCAL_MIN_PEAK: f64 = 0.5;
const LOCAL_MIN_CUES: usize = 20;

#[derive(Debug, Clone, PartialEq)]
pub struct BridgeFit {
    pub scale: f64,
    pub shift_sec: f64,
    pub peak: f64,
    pub prominence: f64,
}

pub struct SubtitleBridge;

impl SubtitleBridge {
    pub fn align(target: &SubtitleSpeechTrack, reference: &SubtitleSpeechTrack) -> Option<BridgeFit> {
        if target.size() == 0 || reference.size() == 0 {
            return None;
        }
        let frame_ms = FRAME_DURATION_MS;
        let end_ms = reference.ends_ms.iter().copied().max().unwrap_or(0);
        let frames = (end_ms as f64 / frame_ms) as usize + 1;
        let coverage = reference.render(0, frames as i64, 1.0);
        let probabilities: Vec<f32> = coverage.iter().map(|value| *value as f32).collect();
        let estimate = SubtitleAudioAligner::estimate_probabilities(
            &probabilities,
            0,
            target,
            &SubtitleAudioAligner::CANDIDATE_SCALES,
            -MAX_SHIFT_SEC * 1_000.0,
            MAX_SHIFT_SEC * 1_000.0,
            0.0,
        )?;
        if estimate.at_search_edge || estimate.peak < MIN_PEAK || estimate.prominence < MIN_PROMINENCE {
            return None;
        }
        Some(BridgeFit {
            scale: estimate.scale,
            shift_sec: estimate.shift_ms / 1_000.0,
            peak: estimate.peak,
            prominence: estimate.prominence,
        })
    }
}
impl SubtitleBridge {
    pub fn local_shift_sec(
        target: &SubtitleSpeechTrack,
        reference: &SubtitleSpeechTrack,
        bridge: &BridgeFit,
        reference_sec: f64,
    ) -> Option<f64> {
        let frame_ms = FRAME_DURATION_MS;
        let from_frame = (((reference_sec - LOCAL_WINDOW_SEC) * 1_000.0 / frame_ms) as i64).max(0);
        let to_frame = ((reference_sec + LOCAL_WINDOW_SEC) * 1_000.0 / frame_ms) as i64;
        if to_frame <= from_frame {
            return None;
        }
        let coverage = reference.render(from_frame, to_frame, 1.0);
        let probabilities: Vec<f32> = coverage.iter().map(|value| *value as f32).collect();
        let estimate = SubtitleAudioAligner::estimate_probabilities(
            &probabilities,
            from_frame,
            target,
            &[bridge.scale],
            (bridge.shift_sec - LOCAL_SEARCH_SEC) * 1_000.0,
            (bridge.shift_sec + LOCAL_SEARCH_SEC) * 1_000.0,
            0.0,
        )?;
        if estimate.at_search_edge
            || estimate.peak < LOCAL_MIN_PEAK
            || estimate.prominence < MIN_PROMINENCE
            || estimate.cue_count < LOCAL_MIN_CUES
        {
            return None;
        }
        Some(estimate.shift_ms / 1_000.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audiosync::test_support::{KotlinRandom, asr_script};

    #[test]
    fn bridges_translation_to_reference() {
        let english = asr_script(&mut KotlinRandom::new(3), 80);
        let translated: Vec<(i64, i64, String)> = english
            .iter()
            .map(|(a, b, _)| (a - 4_200, b - 4_200, "linie tradusa aici".to_string()))
            .collect();
        let bridge = SubtitleBridge::align(
            &SubtitleSpeechTrack::from_cues(&translated),
            &SubtitleSpeechTrack::from_cues(&english),
        )
        .expect("bridge");
        assert!((bridge.shift_sec - 4.2).abs() < 0.05, "bridge {bridge:?}");
    }

    #[test]
    fn bridge_rejects_unrelated_files() {
        let a = asr_script(&mut KotlinRandom::new(4), 80);
        let b = asr_script(&mut KotlinRandom::new(5), 80);
        assert!(
            SubtitleBridge::align(
                &SubtitleSpeechTrack::from_cues(&a),
                &SubtitleSpeechTrack::from_cues(&b)
            )
            .is_none()
        );
    }
}
