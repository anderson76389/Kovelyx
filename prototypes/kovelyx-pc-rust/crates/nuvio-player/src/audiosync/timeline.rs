//! Speech probability per 32 ms frame on the media timeline (`SpeechTimeline.kt`).
//! Reads on the hot paths are lock-free (atomic bytes/ends), as upstream's `@Volatile` fields.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU8, AtomicU64, AtomicUsize, Ordering};

pub const FRAME_DURATION_US: i64 = 32_000;
pub const FRAME_DURATION_MS: f64 = FRAME_DURATION_US as f64 / 1_000.0;
const MAX_FRAMES: usize = (6 * 3_600_000_000i64 / FRAME_DURATION_US) as usize;
pub const DEFAULT_JOIN_GAP_FRAMES: usize = (120_000.0 / FRAME_DURATION_MS) as usize;

#[derive(Debug, Clone, PartialEq)]
pub struct Diagnostics {
    pub analysed_seconds: f64,
    pub speech_seconds: f64,
    pub last_media_ms: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct SpeechSegment {
    pub from_frame: usize,
    pub probabilities: Vec<f32>,
}

impl SpeechSegment {
    pub fn to_frame(&self) -> usize {
        self.from_frame + self.probabilities.len()
    }
    pub fn known_frames(&self) -> usize {
        self.probabilities.iter().filter(|value| !value.is_nan()).count()
    }
}

struct SumState {
    probability_sum: f64,
}

pub struct SpeechTimeline {
    values: Vec<AtomicU8>,
    known_frames: AtomicUsize,
    known_end: AtomicUsize,
    version: AtomicU64,
    sum: Mutex<SumState>,
}

impl Default for SpeechTimeline {
    fn default() -> Self {
        Self::new()
    }
}

fn probability_of(value: u8) -> f64 {
    if value == 0 {
        return 0.0;
    }
    let root = f64::from(value - 1) / 254.0;
    root * root
}

pub fn frame_for_time_us(time_us: i64) -> i64 {
    time_us.div_euclid(FRAME_DURATION_US)
}

impl SpeechTimeline {
    pub fn new() -> Self {
        Self {
            values: (0..MAX_FRAMES).map(|_| AtomicU8::new(0)).collect(),
            known_frames: AtomicUsize::new(0),
            known_end: AtomicUsize::new(0),
            version: AtomicU64::new(0),
            sum: Mutex::new(SumState { probability_sum: 0.0 }),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, SumState> {
        self.sum.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn diagnostics(&self) -> Diagnostics {
        let sum = self.lock();
        let known_frames = self.known_frames.load(Ordering::Relaxed);
        let known_end = self.known_end.load(Ordering::Relaxed);
        Diagnostics {
            analysed_seconds: known_frames as f64 * FRAME_DURATION_MS / 1_000.0,
            speech_seconds: sum.probability_sum * FRAME_DURATION_MS / 1_000.0,
            last_media_ms: (known_frames > 0).then_some((known_end as f64 * FRAME_DURATION_MS) as i64),
        }
    }

    pub fn version(&self) -> u64 {
        self.version.load(Ordering::Relaxed)
    }

    pub fn record(&self, frame: i64, probability: f32) {
        if frame < 0 || frame as usize >= MAX_FRAMES {
            return;
        }
        let frame = frame as usize;
        let mut sum = self.lock();
        let clamped = probability.clamp(0.0, 1.0);
        let quantized = (1.0 + ((clamped.sqrt() * 254.0) + 0.5).floor()) as u8;
        let current = self.values[frame].load(Ordering::Relaxed);
        if current == 0 {
            self.known_frames.fetch_add(1, Ordering::Relaxed);
        }
        sum.probability_sum += probability_of(quantized) - probability_of(current);
        self.values[frame].store(quantized, Ordering::Relaxed);
        self.known_end.fetch_max(frame + 1, Ordering::Relaxed);
        self.version.fetch_add(1, Ordering::Relaxed);
    }

    pub fn clear(&self) {
        let mut sum = self.lock();
        let end = self.known_end.load(Ordering::Relaxed).min(MAX_FRAMES);
        for value in &self.values[..end] {
            value.store(0, Ordering::Relaxed);
        }
        self.known_frames.store(0, Ordering::Relaxed);
        self.known_end.store(0, Ordering::Relaxed);
        sum.probability_sum = 0.0;
        self.version.fetch_add(1, Ordering::Relaxed);
    }

    pub fn known_frame_count(&self) -> usize {
        self.known_frames.load(Ordering::Relaxed)
    }

    /// Lock-free: a stale answer only decides whether a buffer gets analysed.
    pub fn needs_analysis(&self, time_us: i64, duration_us: i64) -> bool {
        if duration_us <= 0 {
            return false;
        }
        let from = frame_for_time_us(time_us);
        let to = frame_for_time_us(time_us + duration_us - 1) + 1;
        let count = self.known_frames_in(from.max(0) as usize, to.max(0) as usize);
        count < (to - from) as usize
    }

    /// Returns probabilities for `[from_frame, to_frame)`; unknown frames are NaN.
    pub fn snapshot(&self, from_frame: usize, to_frame: usize) -> Vec<f32> {
        let mut out = vec![f32::NAN; to_frame.saturating_sub(from_frame)];
        let raw = self.copy_range(from_frame, to_frame);
        for (index, value) in raw.iter().enumerate() {
            if *value != 0 {
                let root = f32::from(*value - 1) / 254.0;
                let target = from_frame + index;
                if target < to_frame {
                    out[target - from_frame] = root * root;
                }
            }
        }
        out
    }

    pub fn known_range(&self) -> Option<(usize, usize)> {
        if self.known_frame_count() == 0 {
            return None;
        }
        let raw = self.copy_range(0, MAX_FRAMES);
        let first = raw.iter().position(|value| *value != 0)?;
        let last = raw.iter().rposition(|value| *value != 0)?;
        Some((first, last))
    }

    /// Lock-free (see `values`): may miss frames being recorded concurrently.
    pub fn known_frames_in(&self, from_frame: usize, to_frame: usize) -> usize {
        let end = self.known_end.load(Ordering::Relaxed).min(MAX_FRAMES);
        let from = from_frame.min(end);
        let to = to_frame.min(end);
        (from..to)
            .filter(|frame| self.values[*frame].load(Ordering::Relaxed) != 0)
            .count()
    }

    /// Copies the raw bytes under the lock; scanning/conversion happens outside it.
    fn copy_range(&self, from_frame: usize, to_frame: usize) -> Vec<u8> {
        let _guard = self.lock();
        let end = to_frame
            .min(MAX_FRAMES)
            .min(self.known_end.load(Ordering::Relaxed));
        if end <= from_frame {
            return Vec::new();
        }
        self.values[from_frame..end]
            .iter()
            .map(|value| value.load(Ordering::Relaxed))
            .collect()
    }

    /// Lock-free: first stretch from `from_frame` (with no frame limit).
    pub fn first_stretch(&self, from_frame: usize, join_gap_frames: usize) -> Option<(usize, usize)> {
        if self.known_frame_count() == 0 {
            return None;
        }
        let end = self.known_end.load(Ordering::Relaxed).min(MAX_FRAMES);
        let mut run_start: Option<usize> = None;
        let mut last_known = 0usize;
        for frame in from_frame.min(end)..end {
            if self.values[frame].load(Ordering::Relaxed) == 0 {
                if run_start.is_some() && frame - last_known >= join_gap_frames {
                    break;
                }
                continue;
            }
            if run_start.is_none() {
                run_start = Some(frame);
            }
            last_known = frame;
        }
        run_start.map(|start| (start, last_known))
    }

    pub fn segments(
        &self,
        from_frame: usize,
        to_frame: Option<usize>,
        join_gap_frames: usize,
        max_frames: Option<usize>,
    ) -> Vec<SpeechSegment> {
        if self.known_frame_count() == 0 {
            return Vec::new();
        }
        let end = to_frame.unwrap_or(MAX_FRAMES);
        let raw = self.copy_range(from_frame, end);
        if raw.is_empty() {
            return Vec::new();
        }
        let start = from_frame;
        let mut runs: Vec<(usize, usize)> = Vec::new();
        let mut run_start: Option<usize> = None;
        let mut last_known = 0usize;
        for (index, value) in raw.iter().enumerate() {
            if *value == 0 {
                continue;
            }
            let frame = start + index;
            if run_start.is_some() && frame.saturating_sub(last_known + 1) >= join_gap_frames {
                runs.push((run_start.unwrap(), last_known));
                run_start = None;
            }
            if run_start.is_none() {
                run_start = Some(frame);
            }
            last_known = frame;
        }
        if let Some(first) = run_start {
            runs.push((first, last_known));
        }
        let mut budget = max_frames.unwrap_or(usize::MAX);
        let mut kept: Vec<SpeechSegment> = Vec::new();
        for (run_first, run_last) in runs.iter().rev() {
            if budget == 0 {
                break;
            }
            let first = (*run_first).max((run_last + 1).saturating_sub(budget));
            let probabilities = raw[first - start..=run_last - start]
                .iter()
                .map(|value| {
                    if *value == 0 {
                        f32::NAN
                    } else {
                        let root = f32::from(*value - 1) / 254.0;
                        root * root
                    }
                })
                .collect();
            kept.push(SpeechSegment {
                from_frame: first,
                probabilities,
            });
            budget = budget.saturating_sub(run_last + 1 - first);
        }
        kept.reverse();
        kept
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_stretch_matches_first_segment() {
        let mut seed = 7u64;
        let mut next = |bound: u64| {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((seed >> 33) % bound) as usize
        };
        for _ in 0..200 {
            let timeline = SpeechTimeline::new();
            let mut frame = next(2_000) as i64;
            for _ in 0..next(12) {
                let length = 1 + next(3_000) as i64;
                for f in frame..frame + length {
                    timeline.record(f, (next(1000) as f32) / 1000.0);
                }
                frame += length + 1 + next(8_000) as i64;
            }
            let join_gap = 1 + next(5_000);
            let from = next(frame as u64 + 1);
            let expected = timeline.segments(from, None, join_gap, None).into_iter().next();
            let actual = timeline.first_stretch(from, join_gap);
            assert_eq!(
                expected.map(|s| (s.from_frame, s.to_frame())),
                actual.map(|(a, b)| (a, b + 1))
            );
        }
    }

    #[test]
    fn diagnostics_and_ranges() {
        let timeline = SpeechTimeline::new();
        timeline.record(10, 0.25);
        timeline.record(12, 0.5);
        let diag = timeline.diagnostics();
        assert!((diag.analysed_seconds - 0.064).abs() < 1e-9);
        assert_eq!(diag.last_media_ms, Some(416));
        assert_eq!(timeline.known_range(), Some((10, 12)));
        assert!(!timeline.needs_analysis(10 * FRAME_DURATION_US, 32_000));
        assert!(timeline.needs_analysis(10 * FRAME_DURATION_US, 40_000));
        assert_eq!(timeline.segments(0, None, DEFAULT_JOIN_GAP_FRAMES, None).len(), 1);
        timeline.clear();
        assert_eq!(timeline.known_range(), None);
        assert_eq!(timeline.diagnostics().analysed_seconds, 0.0);
    }
}
