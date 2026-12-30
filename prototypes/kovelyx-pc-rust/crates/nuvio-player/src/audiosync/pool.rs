//! Alternative subtitle candidates tested against the same audio evidence
//! (`SubtitleCandidatePool.kt`).

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use super::aligner::{Estimate, JointMatch, JointStarts, PreparedSpeech, SubtitleAudioAligner};
use super::asr::{AnchorFit, HeardWord, WordAnchorMatcher};
use super::timeline::{DEFAULT_JOIN_GAP_FRAMES, FRAME_DURATION_MS, SpeechSegment, SpeechTimeline};
use super::track::SubtitleSpeechTrack;
use super::tracker::{
    AudioSyncTracker, HALF_AGREEMENT_MS, MAX_SHIFT_MS, NEAR_SHIFT_MS, START_MIN_KNOWN_FRAMES,
    SubtitleSyncModel, SubtitleSyncSegment, is_standard_rate,
};

const MIN_CUES: usize = 20;
const UPDATE_INTERVAL_MS: i64 = 8_000;
const FRAMES_PER_SECOND: f64 = 1_000.0 / FRAME_DURATION_MS;
const MIN_SCORING_FRAMES: usize = (60.0 * FRAMES_PER_SECOND) as usize;
const WINDOW_FRAMES: usize = (10.0 * 60.0 * FRAMES_PER_SECOND) as usize;
const BATCH_SIZE: usize = 4;
const MAX_INTERIOR_SHIFT_MS: f64 = MAX_SHIFT_MS - SubtitleAudioAligner::EDGE_MARGIN_MS;
const MIN_LENGTH_COVERAGE: f64 = 0.5;
const PINNED_WINDOW_MS: f64 = 20.0 * 60_000.0;
const RATE_SPAN_SEC: f64 = 180.0;
const PINNED_MIN_PEAK: f64 = 0.35;
const PINNED_MIN_PROMINENCE: f64 = 0.15;
const MIN_PINNED_STRETCH: f64 = 0.01;

#[derive(Debug, Clone, PartialEq)]
pub struct Winner {
    pub key: String,
    pub model: SubtitleSyncModel,
    pub method: String,
    pub chosen: bool,
}

#[derive(Clone)]
struct Candidate {
    key: String,
    track: Arc<SubtitleSpeechTrack>,
    scales: Option<Vec<f64>>,
    /// Known frames at the last joint search, shared with the copies scored outside the lock.
    last_joint_frames: Arc<AtomicUsize>,
}

#[derive(Clone)]
struct Reference {
    key: String,
    track: Arc<SubtitleSpeechTrack>,
    matcher: Arc<WordAnchorMatcher>,
}

struct PoolInner {
    active: Vec<Candidate>,
    references: Vec<Reference>,
    fingerprints: HashSet<i64>,
    arrived: usize,
    ruled_out: usize,
    dirty: bool,
    last_update_at_ms: Option<i64>,
    last_version: Option<u64>,
    last_word_count: i64,
    last_pin: Option<String>,
    cursor: usize,
    scored_in_pass: usize,
}

type LogFn = dyn Fn(&str) + Send + Sync;

pub struct SubtitleCandidatePool {
    target: SubtitleSpeechTrack,
    log: Box<LogFn>,
    inner: Mutex<PoolInner>,
    finished: AtomicBool,
    media_duration_ms: AtomicI64,
}

fn lock_inner(inner: &Mutex<PoolInner>) -> MutexGuard<'_, PoolInner> {
    inner.lock().unwrap_or_else(|error| error.into_inner())
}

fn round_to_int(value: f64) -> i32 {
    (value + 0.5).floor() as i32
}

impl SubtitleCandidatePool {
    pub fn new(target: SubtitleSpeechTrack) -> Self {
        Self::with_log(target, |_| {})
    }
    pub fn with_log(target: SubtitleSpeechTrack, log: impl Fn(&str) + Send + Sync + 'static) -> Self {
        let mut fingerprints = HashSet::new();
        fingerprints.insert(fingerprint(&target));
        Self {
            target,
            log: Box::new(log),
            inner: Mutex::new(PoolInner {
                active: Vec::new(),
                references: Vec::new(),
                fingerprints,
                arrived: 0,
                ruled_out: 0,
                dirty: false,
                last_update_at_ms: None,
                last_version: None,
                last_word_count: -1,
                last_pin: None,
                cursor: 0,
                scored_in_pass: 0,
            }),
            finished: AtomicBool::new(false),
            media_duration_ms: AtomicI64::new(0),
        }
    }
    pub fn media_duration_ms(&self) -> i64 {
        self.media_duration_ms.load(Ordering::Relaxed)
    }
    pub fn set_media_duration_ms(&self, value: i64) {
        self.media_duration_ms.store(value, Ordering::Relaxed);
    }
    pub fn finished(&self) -> bool {
        self.finished.load(Ordering::Relaxed)
    }
    pub fn summary(&self) -> String {
        let inner = lock_inner(&self.inner);
        if inner.arrived == 0 {
            String::new()
        } else if inner.active.is_empty() {
            format!("none of {} fit the audio", inner.arrived)
        } else {
            let mut text = format!("testing {}", inner.active.len());
            if inner.ruled_out > 0 {
                text.push_str(&format!(" · {} ruled out", inner.ruled_out));
            }
            text
        }
    }
    pub fn add_candidate(&self, key: &str, cues: &[(i64, i64, String)]) -> bool {
        let track = SubtitleSpeechTrack::from_cues(cues);
        let mut inner = lock_inner(&self.inner);
        if self.finished() {
            return false;
        }
        inner.arrived += 1;
        let accepted = track.size() >= MIN_CUES && inner.fingerprints.insert(fingerprint(&track));
        if !accepted {
            inner.ruled_out += 1;
            return false;
        }
        inner.active.push(Candidate {
            key: key.to_string(),
            track: Arc::new(track),
            scales: None,
            last_joint_frames: Arc::new(AtomicUsize::new(0)),
        });
        inner.dirty = true;
        true
    }
    pub fn add_reference(&self, key: &str, cues: &[(i64, i64, String)]) {
        let track = SubtitleSpeechTrack::from_cues(cues);
        let matcher = WordAnchorMatcher::new(cues);
        if matcher.is_empty() {
            return;
        }
        let mut inner = lock_inner(&self.inner);
        if inner.references.iter().all(|reference| reference.key != key) {
            inner.references.push(Reference {
                key: key.to_string(),
                track: Arc::new(track),
                matcher: Arc::new(matcher),
            });
            inner.dirty = true;
        }
    }
    pub fn has_pending_work(&self, timeline_version: u64, word_count: usize) -> bool {
        if self.finished() {
            return false;
        }
        let inner = lock_inner(&self.inner);
        !inner.active.is_empty()
            && (inner.last_version != Some(timeline_version)
                || inner.last_word_count != word_count as i64
                || inner.dirty
                || inner.scored_in_pass < inner.active.len())
    }
    pub fn update(
        &self,
        timeline: &SpeechTimeline,
        words: Option<&[HeardWord]>,
        now_ms: i64,
    ) -> Option<Winner> {
        if self.finished() {
            return None;
        }
        let version = timeline.version();
        let word_count = words.map_or(0, |words| words.len());
        if !self.has_pending_work(version, word_count) {
            return None;
        }
        if let Some(last) = lock_inner(&self.inner).last_update_at_ms
            && now_ms - last < UPDATE_INTERVAL_MS
        {
            return None;
        }
        let mut logs: Vec<String> = Vec::new();
        let (version_changed, new_words, was_dirty, candidates) = {
            let mut inner = lock_inner(&self.inner);
            apply_shape_check(&mut inner, self.media_duration_ms(), &mut logs);
            let list = inner.active.clone();
            if list.is_empty() {
                return None;
            }
            let version_changed = inner.last_version != Some(version);
            let new_words = inner.last_word_count != word_count as i64;
            let was_dirty = inner.dirty;
            inner.dirty = false;
            inner.last_version = Some(version);
            inner.last_word_count = word_count as i64;
            if version_changed || was_dirty {
                inner.scored_in_pass = 0;
            }
            inner.last_update_at_ms = Some(now_ms);
            (version_changed, new_words, was_dirty, list)
        };
        let _ = version_changed;
        for line in &logs {
            (self.log)(line);
        }
        if (new_words || was_dirty)
            && let Some(words) = words
            && !words.is_empty()
        {
            if let Some(outcome) = self.from_recognition(words, &candidates, &mut logs) {
                for line in &logs {
                    (self.log)(line);
                }
                return Some(outcome);
            }
            if self.finished() {
                for line in &logs {
                    (self.log)(line);
                }
                return None;
            }
        }
        let outcome = self.from_speech(timeline, &candidates, &mut logs);
        for line in &logs {
            (self.log)(line);
        }
        outcome
    }
    #[allow(clippy::wrong_self_convention)]
    fn from_speech(
        &self,
        timeline: &SpeechTimeline,
        candidates: &[Candidate],
        logs: &mut Vec<String>,
    ) -> Option<Winner> {
        let segments = timeline.segments(0, None, DEFAULT_JOIN_GAP_FRAMES, Some(WINDOW_FRAMES));
        let known_frames: usize = segments.iter().map(SpeechSegment::known_frames).sum();
        if known_frames < MIN_SCORING_FRAMES {
            lock_inner(&self.inner).scored_in_pass = candidates.len();
            return None;
        }
        let speech = match SubtitleAudioAligner::prepare(
            &segments,
            -MAX_SHIFT_MS,
            MAX_SHIFT_MS,
            SubtitleAudioAligner::DETECTOR_BIAS_MS,
        ) {
            Some(speech) => speech,
            None => {
                lock_inner(&self.inner).scored_in_pass = candidates.len();
                return None;
            }
        };
        let mut best: Option<(Candidate, Estimate)> = None;
        let batch_size = BATCH_SIZE.min(candidates.len());
        let batch = {
            let mut inner = lock_inner(&self.inner);
            let cursor = inner.cursor;
            let batch: Vec<Candidate> = (0..batch_size)
                .map(|offset| candidates[(cursor + offset) % candidates.len()].clone())
                .collect();
            inner.cursor = (cursor + batch_size) % candidates.len();
            inner.scored_in_pass += batch_size;
            batch
        };
        let mut inconclusive: Vec<Candidate> = Vec::new();
        for candidate in batch {
            let scales: &[f64] = candidate
                .scales
                .as_deref()
                .unwrap_or(&SubtitleAudioAligner::CANDIDATE_SCALES);
            let Some(estimate) = speech.estimate(&candidate.track, scales, None, None) else {
                continue;
            };
            let rival = AudioSyncTracker::rival_rate(&speech, &candidate.track, &estimate, scales);
            if AudioSyncTracker::is_lockable(
                &estimate,
                &segments,
                known_frames,
                &candidate.track,
                rival.as_ref(),
            ) {
                // A switch is final. Ask for support from line starts before acting on weak
                // coverage or a small rate change early in the search.
                let small_drift = estimate.scale != 1.0 && is_standard_rate(estimate.scale);
                let weak_shift = estimate.scale == 1.0
                    && estimate.shift_ms.abs() > HALF_AGREEMENT_MS
                    && estimate.peak < 0.65;
                if known_frames < START_MIN_KNOWN_FRAMES && (small_drift || weak_shift) {
                    let support = AudioSyncTracker::start_support(
                        &SubtitleAudioAligner::smooth_starts(&segments),
                        &candidate.track,
                        estimate.scale,
                        estimate.shift_ms,
                    );
                    // A tiny drift can imitate a constant offset in one scene.
                    if small_drift && support.strong_scenes < 3 {
                        continue;
                    }
                    if weak_shift && support.scenes < 2 && support.score < 2.5 {
                        continue;
                    }
                }
                if best
                    .as_ref()
                    .is_none_or(|(_, other)| estimate.prominence > other.prominence)
                {
                    best = Some((candidate, estimate));
                }
            } else if segments.len() >= 2
                && AudioSyncTracker::joint_search_due(
                    &estimate,
                    known_frames,
                    candidate.last_joint_frames.load(Ordering::Relaxed),
                )
            {
                inconclusive.push(candidate);
            }
            // VAD is probabilistic. Music, sparse dialogue, or a different opening can make a
            // correct file look weak now; a later sampled scene may confirm it. Keep every
            // inconclusive candidate and rotate through the bounded batch on future updates.
        }
        if let Some((candidate, estimate)) = best {
            logs.push(format!(
                "candidate {} locked by speech detection: {:?}",
                candidate.key, estimate
            ));
            return Some(self.win(&candidate, estimate.scale, estimate.shift_ms, "speech detection"));
        }
        // A switch needs a wider lead than keeping the viewer's selected file.
        if inconclusive.is_empty() {
            return None;
        }
        let starts = AudioSyncTracker::prepare_joint_starts(&segments)?;
        let mut alternatives: Vec<(Candidate, JointMatch)> = Vec::new();
        let mut rescue: Option<(Candidate, JointMatch)> = None;
        for candidate in inconclusive {
            candidate.last_joint_frames.store(known_frames, Ordering::Relaxed);
            let fit = AudioSyncTracker::joint_lock_prepared(&speech, &starts, &candidate.track);
            // Score both rankings while this file's onset correlations are still cached.
            if rescue.is_none()
                && let Some(alternative) = speech.joint_match(&candidate.track, &starts, true)
                && candidate
                    .scales
                    .as_ref()
                    .is_none_or(|scales| scales.contains(&alternative.scale))
            {
                alternatives.push((candidate.clone(), alternative));
            }
            let Some(fit) = fit else { continue };
            if fit.margin < 0.07
                || candidate
                    .scales
                    .as_ref()
                    .is_some_and(|scales| !scales.contains(&fit.scale))
            {
                continue;
            }
            if rescue.as_ref().is_none_or(|(_, other)| fit.margin > other.margin) {
                rescue = Some((candidate, fit));
            }
        }
        if let Some((candidate, fit)) = rescue {
            let timing = speech.joint_estimate(&candidate.track, &fit, false)?;
            return Some(self.win(
                &candidate,
                timing.scale,
                timing.shift_ms,
                "speech and line starts",
            ));
        }
        if alternatives.is_empty() {
            return None;
        }
        self.corroborated_timing(&speech, &starts, &alternatives, logs)
    }
    fn corroborated_timing(
        &self,
        speech: &PreparedSpeech,
        starts: &JointStarts,
        alternatives: &[(Candidate, JointMatch)],
        logs: &mut Vec<String>,
    ) -> Option<Winner> {
        let preferred = speech.joint_match(&self.target, starts, true)?;
        let selected = speech.joint_match(&self.target, starts, false)?;
        let primary = speech.estimate(&self.target, &SubtitleAudioAligner::CANDIDATE_SCALES, None, None)?;
        // Keep the selected file when overlap and line starts place it together and a second file
        // independently maps to the same dialogue pattern.
        let coherent = (NEAR_SHIFT_MS..=MAX_INTERIOR_SHIFT_MS).contains(&selected.shift_ms.abs())
            && primary.scale == selected.scale
            && (primary.shift_ms - selected.shift_ms).abs() < HALF_AGREEMENT_MS
            && selected.overlap >= 0.5
            && selected.onset >= 0.14
            && primary.cue_count >= 12;
        let mut paired: Option<(&Candidate, JointMatch)> = None;
        for (candidate, fit) in alternatives {
            let fit = *fit;
            if fit.shift_ms.abs() > MAX_INTERIOR_SHIFT_MS {
                continue;
            }
            // Different frame rates provide a cross-check on ambiguous nearby offsets. Require
            // agreement over the film as well as starts in separate scenes.
            if preferred.scale != fit.scale
                && preferred.shift_ms.abs() <= NEAR_SHIFT_MS
                && fit.shift_ms.abs() <= NEAR_SHIFT_MS
                && preferred.overlap.min(fit.overlap) >= 0.7
                && preferred.onset.min(fit.onset) >= 0.15
                && Self::agreement(&self.target, &preferred, &candidate.track, &fit) >= 0.7
            {
                let support = AudioSyncTracker::start_support(
                    &starts.rises,
                    &self.target,
                    preferred.scale,
                    preferred.shift_ms,
                );
                if support.scenes >= 3 && support.hits >= 8 && support.score >= 3.0 {
                    let Some(timing) = speech.joint_estimate(&self.target, &preferred, true) else {
                        continue;
                    };
                    return Some(self.confirm_chosen(&timing, logs));
                }
            }
            // Two copies with the same timing can both match the same unrelated scene.
            let same_timing =
                selected.scale == fit.scale && (selected.shift_ms - fit.shift_ms).abs() <= HALF_AGREEMENT_MS;
            if coherent
                && !same_timing
                && fit.onset >= 0.15
                && fit.overlap > 0.4
                && fit.shift_ms.abs() > NEAR_SHIFT_MS
                && (fit.shift_ms - selected.shift_ms).abs() < 10_000.0
                && Self::agreement(&self.target, &selected, &candidate.track, &fit) > 0.40
            {
                return Some(self.confirm_chosen(&primary, logs));
            }
            if fit.overlap < 0.4 || fit.family_margin < 0.04 || fit.margin < 0.01 || fit.overlap_loss > 0.04 {
                continue;
            }
            let support =
                AudioSyncTracker::start_support(&starts.rises, &candidate.track, fit.scale, fit.shift_ms);
            if support.scenes < 2 || support.hits < 6 || support.cues < 12 {
                continue;
            }
            let clear = fit.overlap >= 0.6
                && fit.family_margin >= 0.08
                && fit.margin >= 0.05
                && fit.onset >= 0.18
                && support.score >= 3.5
                && support.hits >= 8;
            let correlation = Self::agreement(&self.target, &preferred, &candidate.track, &fit);
            // Two versions with essentially the same timing add little evidence. Leave the
            // selected file to its tracker instead of switching on a tie.
            if preferred.scale == fit.scale
                && correlation >= 0.85
                && (preferred.shift_ms - fit.shift_ms).abs() <= HALF_AGREEMENT_MS
            {
                continue;
            }
            let corroborated = preferred.overlap >= 0.4
                && correlation >= 0.5
                && fit.shift_ms.abs() <= NEAR_SHIFT_MS
                && fit.family_margin >= 0.06;
            if !clear && !corroborated {
                continue;
            }
            if paired.as_ref().is_none_or(|(_, other)| fit.margin > other.margin) {
                paired = Some((candidate, fit));
            }
        }
        let (candidate, fit) = paired?;
        let timing = speech.joint_estimate(&candidate.track, &fit, true)?;
        Some(self.win(candidate, timing.scale, timing.shift_ms, "corroborated speech"))
    }
    fn confirm_chosen(&self, timing: &Estimate, logs: &mut Vec<String>) -> Winner {
        let model = SubtitleSyncModel::new(vec![SubtitleSyncSegment::new(0, timing.scale, timing.shift_ms)]);
        self.finish("the chosen subtitle agrees with independent speech timing", logs);
        Winner {
            key: String::new(),
            model,
            method: "speech agreement".to_string(),
            chosen: true,
        }
    }
    /// Pearson correlation of projected dialogue coverage over the common duration. Sweeps the
    /// sorted starts, merging overlapping cues without rendering either film.
    pub(crate) fn agreement(
        a: &SubtitleSpeechTrack,
        first: &JointMatch,
        b: &SubtitleSpeechTrack,
        second: &JointMatch,
    ) -> f64 {
        let (Some(&end_a), Some(&end_b)) = (a.ends_ms.iter().max(), b.ends_ms.iter().max()) else {
            return 0.0;
        };
        let map = |value: i64, fit: &JointMatch| value as f64 * fit.scale + fit.shift_ms;
        let end = map(end_a, first).min(map(end_b, second));
        if end < 60_000.0 {
            return 0.0;
        }
        let mut x = 0.0;
        let mut y = 0.0;
        let mut xy = 0.0;
        let mut i = 0;
        let mut j = 0;
        let mut t = 0.0;
        let mut until_a = 0.0f64;
        let mut until_b = 0.0f64;
        while t < end {
            while i < a.size() && map(a.starts_ms[i], first) <= t {
                until_a = until_a.max(map(a.ends_ms[i], first));
                i += 1;
            }
            while j < b.size() && map(b.starts_ms[j], second) <= t {
                until_b = until_b.max(map(b.ends_ms[j], second));
                j += 1;
            }
            let next_a = if i < a.size() {
                map(a.starts_ms[i], first)
            } else {
                end
            };
            let next_b = if j < b.size() {
                map(b.starts_ms[j], second)
            } else {
                end
            };
            let next = end.min(next_a).min(next_b);
            let u = (until_a.min(next) - t).max(0.0);
            let v = (until_b.min(next) - t).max(0.0);
            x += u;
            y += v;
            xy += u.min(v);
            t = next;
        }
        let norm = (x * (end - x) * y * (end - y)).sqrt();
        if norm > 0.0 {
            (end * xy - x * y) / norm
        } else {
            0.0
        }
    }
    #[allow(clippy::wrong_self_convention)]
    fn from_recognition(
        &self,
        words: &[HeardWord],
        candidates: &[Candidate],
        logs: &mut Vec<String>,
    ) -> Option<Winner> {
        let refs = lock_inner(&self.inner).references.clone();
        let mut pinned: Option<(Reference, AnchorFit)> = None;
        for reference in refs {
            let Some(fit) = reference.matcher.fit_default(words) else {
                continue;
            };
            if !fit.is_confident() || (fit.scale == 1.0 && fit.span_sec < RATE_SPAN_SEC) {
                continue;
            }
            if pinned.is_none() || fit.score > pinned.as_ref().expect("pinned").1.score {
                pinned = Some((reference, fit));
            }
        }
        let (reference, fit) = pinned?;
        let pin = format!(
            "{}|{}|{}|{}",
            reference.key,
            fit.scale,
            round_to_int(fit.shift_sec * 10.0),
            candidates.len()
        );
        {
            let mut inner = lock_inner(&self.inner);
            if inner.last_pin.as_deref() == Some(pin.as_str()) {
                return None;
            }
            inner.last_pin = Some(pin);
        }
        let frame_ms = FRAME_DURATION_MS;
        let centre_sec = words[words.len() / 2].time_sec;
        let from = (((centre_sec * 1_000.0 - PINNED_WINDOW_MS / 2.0).max(0.0)) / frame_ms) as usize;
        let to = from + (PINNED_WINDOW_MS / frame_ms) as usize;
        let shift_frames = round_to_int(fit.shift_sec * 1_000.0 / frame_ms);
        let coverage = reference.track.render(
            from as i64 - shift_frames as i64,
            to as i64 - shift_frames as i64,
            fit.scale,
        );
        let probabilities: Vec<f32> = coverage.iter().map(|value| *value as f32).collect();
        let segment = SpeechSegment {
            from_frame: from,
            probabilities,
        };
        let pinned_speech = SubtitleAudioAligner::prepare(&[segment], -MAX_SHIFT_MS, MAX_SHIFT_MS, 0.0)?;
        let fits = |track: &SubtitleSpeechTrack, scales: &[f64]| -> Option<Estimate> {
            pinned_speech
                .estimate(track, scales, None, None)
                .filter(|estimate| {
                    !estimate.at_search_edge
                        && estimate.peak >= PINNED_MIN_PEAK
                        && estimate.prominence >= PINNED_MIN_PROMINENCE
                        && estimate.cue_count >= MIN_CUES
                })
        };
        if let Some(estimate) =
            fits(&self.target, &[1.0]).or_else(|| fits(&self.target, &measurable_scales(None)))
        {
            self.finish(
                &format!(
                    "the chosen subtitle matches the recognised reference: {:?}",
                    estimate
                ),
                logs,
            );
            let model = SubtitleSyncModel::new(vec![SubtitleSyncSegment::new(
                0,
                estimate.scale,
                estimate.shift_ms,
            )]);
            return Some(Winner {
                key: String::new(),
                model,
                method: "speech recognition".to_string(),
                chosen: true,
            });
        }
        let mut best: Option<(Candidate, Estimate)> = None;
        for candidate in candidates {
            let scales = measurable_scales(candidate.scales.as_deref());
            let Some(estimate) = fits(&candidate.track, &scales) else {
                continue;
            };
            if best.is_none() || estimate.peak > best.as_ref().expect("best").1.peak {
                best = Some((candidate.clone(), estimate));
            }
        }
        let (candidate, estimate) = best?;
        logs.push(format!(
            "candidate {} locked through reference {}: fit={:?} {:?}",
            candidate.key, reference.key, fit, estimate
        ));
        Some(self.win(
            &candidate,
            estimate.scale,
            estimate.shift_ms,
            "speech recognition",
        ))
    }
    fn win(&self, candidate: &Candidate, scale: f64, shift_ms: f64, method: &str) -> Winner {
        self.finished.store(true, Ordering::Relaxed);
        Winner {
            key: candidate.key.clone(),
            model: SubtitleSyncModel::new(vec![SubtitleSyncSegment::new(0, scale, shift_ms)]),
            method: method.to_string(),
            chosen: false,
        }
    }
    fn finish(&self, reason: &str, logs: &mut Vec<String>) {
        self.finished.store(true, Ordering::Relaxed);
        logs.push(format!("candidate search stopped: {reason}"));
    }
    pub fn language_key(language: Option<&str>) -> Option<String> {
        let value = language?.trim().to_lowercase();
        if value.is_empty() {
            return None;
        }
        let words: Vec<&str> = value
            .split(['-', '_', ' ', '(', ')', ',', '/'])
            .filter(|word| !word.is_empty())
            .collect();
        let Some(code) = words.first().copied() else {
            return Some(value);
        };
        if let Some(variant) = variant_code(code) {
            return Some(variant.to_string());
        }
        let base = base_language_key(&value, code);
        let variant = match base.as_str() {
            "por" if words.iter().any(|word| BRAZILIAN.contains(word)) => Some("BR"),
            "spa" if words.iter().any(|word| LATIN_AMERICAN.contains(word)) => Some("419"),
            "zho"
                if words.iter().any(|word| TRADITIONAL_CHINESE.contains(word))
                    && !words.iter().any(|word| SIMPLIFIED_CHINESE.contains(word)) =>
            {
                Some("Hant")
            }
            _ => None,
        };
        Some(match variant {
            Some(variant) => format!("{base}-{variant}"),
            None => base,
        })
    }
}

fn apply_shape_check(inner: &mut PoolInner, duration_ms: i64, logs: &mut Vec<String>) {
    if duration_ms <= 0 {
        return;
    }
    let mut kept = Vec::with_capacity(inner.active.len());
    for mut candidate in inner.active.drain(..) {
        if candidate.scales.is_none() {
            let last_end_ms = candidate.track.ends_ms.iter().copied().max().unwrap_or(0);
            let scales: Vec<f64> = SubtitleAudioAligner::CANDIDATE_SCALES
                .iter()
                .copied()
                .filter(|scale| {
                    let mapped = last_end_ms as f64 * scale;
                    mapped <= duration_ms as f64 + MAX_SHIFT_MS
                        && mapped >= duration_ms as f64 * MIN_LENGTH_COVERAGE
                })
                .collect();
            if scales.is_empty() {
                inner.ruled_out += 1;
                logs.push(format!(
                    "candidate {} ruled out: ends at {}s, video {}s",
                    candidate.key,
                    last_end_ms / 1_000,
                    duration_ms / 1_000
                ));
                continue;
            }
            candidate.scales = Some(scales);
        }
        kept.push(candidate);
    }
    inner.active = kept;
}

fn measurable_scales(scales: Option<&[f64]>) -> Vec<f64> {
    scales
        .unwrap_or(&SubtitleAudioAligner::CANDIDATE_SCALES)
        .iter()
        .copied()
        .filter(|scale| *scale == 1.0 || (*scale - 1.0).abs() > MIN_PINNED_STRETCH)
        .collect()
}

fn fingerprint(track: &SubtitleSpeechTrack) -> i64 {
    let mut hash = track.size() as i64;
    for index in 0..track.size() {
        hash = hash.wrapping_mul(31).wrapping_add(track.starts_ms[index] / 100);
    }
    hash
}

fn variant_code(code: &str) -> Option<&'static str> {
    match code {
        "pob" | "pb" => Some("por-BR"),
        "spl" | "ea" => Some("spa-419"),
        "spn" | "sp" => Some("spa"),
        "zht" => Some("zho-Hant"),
        "zhs" => Some("zho"),
        _ => None,
    }
}

const BRAZILIAN: &[&str] = &["br", "bra", "brazil", "brasil", "brazilian", "brasileiro"];
const LATIN_AMERICAN: &[&str] = &[
    "419",
    "la",
    "lat",
    "latam",
    "latin",
    "latino",
    "latinoamericano",
    "mx",
];
const TRADITIONAL_CHINESE: &[&str] = &["hant", "tw", "hk", "mo", "taiwan", "hong", "traditional", "cht"];
const SIMPLIFIED_CHINESE: &[&str] = &["hans", "cn", "simplified"];

fn bibliographic(code: &str) -> Option<&'static str> {
    match code {
        "alb" => Some("sqi"),
        "arm" => Some("hye"),
        "baq" => Some("eus"),
        "bur" => Some("mya"),
        "chi" => Some("zho"),
        "cze" => Some("ces"),
        "dut" => Some("nld"),
        "fre" => Some("fra"),
        "geo" => Some("kat"),
        "ger" => Some("deu"),
        "gre" => Some("ell"),
        "ice" => Some("isl"),
        "mac" => Some("mkd"),
        "mao" => Some("mri"),
        "may" => Some("msa"),
        "per" => Some("fas"),
        "rum" | "mol" => Some("ron"),
        "slo" => Some("slk"),
        "tib" => Some("bod"),
        "wel" => Some("cym"),
        "scc" => Some("srp"),
        "scr" => Some("hrv"),
        _ => None,
    }
}

fn audio_sync_iso3_language(code: &str) -> Option<String> {
    let utf16_len = code.encode_utf16().count();
    if utf16_len == 2 {
        return iso3_for_code(code).map(str::to_string);
    }
    if utf16_len == 3 {
        return Some(code.to_string());
    }
    None
}

/// Generated from Java 21 `Locale.getISOLanguages()` + `Locale.forLanguageTag(code).getISO3Language()`
/// (188 ISO 639-1 codes, including legacy iw/in/ji -> heb/ind/yid).
fn iso3_for_code(code: &str) -> Option<&'static str> {
    match code {
        "aa" => Some("aar"),
        "ab" => Some("abk"),
        "ae" => Some("ave"),
        "af" => Some("afr"),
        "ak" => Some("aka"),
        "am" => Some("amh"),
        "an" => Some("arg"),
        "ar" => Some("ara"),
        "as" => Some("asm"),
        "av" => Some("ava"),
        "ay" => Some("aym"),
        "az" => Some("aze"),
        "ba" => Some("bak"),
        "be" => Some("bel"),
        "bg" => Some("bul"),
        "bh" => Some("bih"),
        "bi" => Some("bis"),
        "bm" => Some("bam"),
        "bn" => Some("ben"),
        "bo" => Some("bod"),
        "br" => Some("bre"),
        "bs" => Some("bos"),
        "ca" => Some("cat"),
        "ce" => Some("che"),
        "ch" => Some("cha"),
        "co" => Some("cos"),
        "cr" => Some("cre"),
        "cs" => Some("ces"),
        "cu" => Some("chu"),
        "cv" => Some("chv"),
        "cy" => Some("cym"),
        "da" => Some("dan"),
        "de" => Some("deu"),
        "dv" => Some("div"),
        "dz" => Some("dzo"),
        "ee" => Some("ewe"),
        "el" => Some("ell"),
        "en" => Some("eng"),
        "eo" => Some("epo"),
        "es" => Some("spa"),
        "et" => Some("est"),
        "eu" => Some("eus"),
        "fa" => Some("fas"),
        "ff" => Some("ful"),
        "fi" => Some("fin"),
        "fj" => Some("fij"),
        "fo" => Some("fao"),
        "fr" => Some("fra"),
        "fy" => Some("fry"),
        "ga" => Some("gle"),
        "gd" => Some("gla"),
        "gl" => Some("glg"),
        "gn" => Some("grn"),
        "gu" => Some("guj"),
        "gv" => Some("glv"),
        "ha" => Some("hau"),
        "he" => Some("heb"),
        "hi" => Some("hin"),
        "ho" => Some("hmo"),
        "hr" => Some("hrv"),
        "ht" => Some("hat"),
        "hu" => Some("hun"),
        "hy" => Some("hye"),
        "hz" => Some("her"),
        "ia" => Some("ina"),
        "id" => Some("ind"),
        "ie" => Some("ile"),
        "ig" => Some("ibo"),
        "ii" => Some("iii"),
        "ik" => Some("ipk"),
        "in" => Some("ind"),
        "io" => Some("ido"),
        "is" => Some("isl"),
        "it" => Some("ita"),
        "iu" => Some("iku"),
        "iw" => Some("heb"),
        "ja" => Some("jpn"),
        "ji" => Some("yid"),
        "jv" => Some("jav"),
        "ka" => Some("kat"),
        "kg" => Some("kon"),
        "ki" => Some("kik"),
        "kj" => Some("kua"),
        "kk" => Some("kaz"),
        "kl" => Some("kal"),
        "km" => Some("khm"),
        "kn" => Some("kan"),
        "ko" => Some("kor"),
        "kr" => Some("kau"),
        "ks" => Some("kas"),
        "ku" => Some("kur"),
        "kv" => Some("kom"),
        "kw" => Some("cor"),
        "ky" => Some("kir"),
        "la" => Some("lat"),
        "lb" => Some("ltz"),
        "lg" => Some("lug"),
        "li" => Some("lim"),
        "ln" => Some("lin"),
        "lo" => Some("lao"),
        "lt" => Some("lit"),
        "lu" => Some("lub"),
        "lv" => Some("lav"),
        "mg" => Some("mlg"),
        "mh" => Some("mah"),
        "mi" => Some("mri"),
        "mk" => Some("mkd"),
        "ml" => Some("mal"),
        "mn" => Some("mon"),
        "mo" => Some("mol"),
        "mr" => Some("mar"),
        "ms" => Some("msa"),
        "mt" => Some("mlt"),
        "my" => Some("mya"),
        "na" => Some("nau"),
        "nb" => Some("nob"),
        "nd" => Some("nde"),
        "ne" => Some("nep"),
        "ng" => Some("ndo"),
        "nl" => Some("nld"),
        "nn" => Some("nno"),
        "no" => Some("nor"),
        "nr" => Some("nbl"),
        "nv" => Some("nav"),
        "ny" => Some("nya"),
        "oc" => Some("oci"),
        "oj" => Some("oji"),
        "om" => Some("orm"),
        "or" => Some("ori"),
        "os" => Some("oss"),
        "pa" => Some("pan"),
        "pi" => Some("pli"),
        "pl" => Some("pol"),
        "ps" => Some("pus"),
        "pt" => Some("por"),
        "qu" => Some("que"),
        "rm" => Some("roh"),
        "rn" => Some("run"),
        "ro" => Some("ron"),
        "ru" => Some("rus"),
        "rw" => Some("kin"),
        "sa" => Some("san"),
        "sc" => Some("srd"),
        "sd" => Some("snd"),
        "se" => Some("sme"),
        "sg" => Some("sag"),
        "si" => Some("sin"),
        "sk" => Some("slk"),
        "sl" => Some("slv"),
        "sm" => Some("smo"),
        "sn" => Some("sna"),
        "so" => Some("som"),
        "sq" => Some("sqi"),
        "sr" => Some("srp"),
        "ss" => Some("ssw"),
        "st" => Some("sot"),
        "su" => Some("sun"),
        "sv" => Some("swe"),
        "sw" => Some("swa"),
        "ta" => Some("tam"),
        "te" => Some("tel"),
        "tg" => Some("tgk"),
        "th" => Some("tha"),
        "ti" => Some("tir"),
        "tk" => Some("tuk"),
        "tl" => Some("tgl"),
        "tn" => Some("tsn"),
        "to" => Some("ton"),
        "tr" => Some("tur"),
        "ts" => Some("tso"),
        "tt" => Some("tat"),
        "tw" => Some("twi"),
        "ty" => Some("tah"),
        "ug" => Some("uig"),
        "uk" => Some("ukr"),
        "ur" => Some("urd"),
        "uz" => Some("uzb"),
        "ve" => Some("ven"),
        "vi" => Some("vie"),
        "vo" => Some("vol"),
        "wa" => Some("wln"),
        "wo" => Some("wol"),
        "xh" => Some("xho"),
        "yi" => Some("yid"),
        "yo" => Some("yor"),
        "za" => Some("zha"),
        "zh" => Some("zho"),
        "zu" => Some("zul"),
        _ => None,
    }
}

fn base_language_key(value: &str, code: &str) -> String {
    if let Some(mapped) = bibliographic(code) {
        return mapped.to_string();
    }
    if let Some(iso3) = audio_sync_iso3_language(code) {
        if let Some(mapped) = bibliographic(&iso3) {
            return mapped.to_string();
        }
        return iso3;
    }
    value.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audiosync::test_support::{
        KotlinRandom, asr_hear, asr_script, pool_cues, pool_replay, pool_speech_for,
    };

    #[test]
    fn uncertain_early_speech_keeps_all_candidates_and_later_dialogue_can_recover() {
        let duration_ms = 20 * 60_000;
        let spoken = pool_cues(&mut KotlinRandom::new(950), duration_ms);
        let pool = SubtitleCandidatePool::new(SubtitleSpeechTrack::from_cues(&pool_cues(
            &mut KotlinRandom::new(951),
            duration_ms,
        )));
        pool.set_media_duration_ms(duration_ms);
        for i in 0..11 {
            pool.add_candidate(
                &format!("decoy{i}"),
                &pool_cues(&mut KotlinRandom::new(960 + i), duration_ms),
            );
        }
        pool.add_candidate(
            "good",
            &spoken
                .iter()
                .map(|(a, b, t)| (a - 3_000, b - 3_000, t.clone()))
                .collect::<Vec<_>>(),
        );
        let mut random = KotlinRandom::new(980);
        let live = SpeechTimeline::new();
        let early_frames = (4.0 * 60_000.0 / FRAME_DURATION_MS) as usize;
        for i in 0..early_frames {
            live.record(i as i64, random.next_float());
        }
        for pass in 0..6i64 {
            live.record(0, random.next_float());
            assert!(pool.update(&live, None, pass * 10_000).is_none());
        }
        assert_eq!(pool.summary(), "testing 12");
        let full = pool_speech_for(&spoken, 0.0, &mut KotlinRandom::new(981));
        let end = full.known_range().unwrap().1 + 1;
        let from = (9.0 * 60_000.0 / FRAME_DURATION_MS) as usize;
        for (index, probability) in full.snapshot(from, end).into_iter().enumerate() {
            live.record((from + index) as i64, probability);
        }
        let mut winner = None;
        for pass in 0..3i64 {
            live.record(0, random.next_float());
            winner = pool.update(&live, None, 60_000 + pass * 10_000);
            if winner.is_some() {
                break;
            }
        }
        assert_eq!(winner.expect("correct file must remain available").key, "good");
    }

    #[test]
    fn spot_only_scores_later_batches_when_timeline_version_stops_changing() {
        let duration_ms = 20 * 60_000;
        let spoken = pool_cues(&mut KotlinRandom::new(990), duration_ms);
        let speech = pool_speech_for(&spoken, 0.0, &mut KotlinRandom::new(991));
        let pool = SubtitleCandidatePool::new(SubtitleSpeechTrack::from_cues(&pool_cues(
            &mut KotlinRandom::new(992),
            duration_ms,
        )));
        pool.set_media_duration_ms(duration_ms);
        for i in 0..6 {
            pool.add_candidate(
                &format!("decoy{i}"),
                &pool_cues(&mut KotlinRandom::new(1000 + i), duration_ms),
            );
        }
        pool.add_candidate(
            "goodInBatch2",
            &spoken
                .iter()
                .map(|(a, b, t)| (a - 3_000, b - 3_000, t.clone()))
                .collect::<Vec<_>>(),
        );
        assert!(pool.has_pending_work(speech.version(), 0));
        assert!(pool.update(&speech, None, 0).is_none());
        assert!(pool.has_pending_work(speech.version(), 0));
        let winner = pool.update(&speech, None, 10_000).expect("winner in batch 2");
        assert_eq!(winner.key, "goodInBatch2");
        assert!(!pool.has_pending_work(speech.version(), 0));
        let delay_ms = winner.model.delay_us_at(600_000_000) as f64 / 1_000.0;
        assert!((delay_ms - 3_000.0).abs() < 80.0, "delay {delay_ms}");
        let unmatched = SubtitleCandidatePool::new(SubtitleSpeechTrack::from_cues(&pool_cues(
            &mut KotlinRandom::new(1020),
            duration_ms,
        )));
        unmatched.set_media_duration_ms(duration_ms);
        for i in 0..6 {
            unmatched.add_candidate(
                &format!("miss{i}"),
                &pool_cues(&mut KotlinRandom::new(1030 + i), duration_ms),
            );
        }
        assert!(unmatched.has_pending_work(speech.version(), 0));
        assert!(unmatched.update(&speech, None, 0).is_none());
        assert!(unmatched.has_pending_work(speech.version(), 0));
        assert!(unmatched.update(&speech, None, 10_000).is_none());
        assert!(!unmatched.has_pending_work(speech.version(), 0));
    }

    #[test]
    fn finds_the_file_that_fits_when_the_chosen_one_never_will() {
        let duration_ms = 20 * 60_000;
        let spoken = pool_cues(&mut KotlinRandom::new(500), duration_ms);
        let speech = pool_speech_for(&spoken, 0.0, &mut KotlinRandom::new(501));
        let chosen = pool_cues(&mut KotlinRandom::new(502), duration_ms);
        let pool = SubtitleCandidatePool::new(SubtitleSpeechTrack::from_cues(&chosen));
        pool.set_media_duration_ms(duration_ms);
        for i in 0..4 {
            pool.add_candidate(
                &format!("decoy{i}"),
                &pool_cues(&mut KotlinRandom::new(510 + i), duration_ms),
            );
        }
        assert!(!pool.add_candidate("copy", &chosen));
        pool.add_candidate("short", &pool_cues(&mut KotlinRandom::new(520), 8 * 60_000));
        pool.add_candidate(
            "good",
            &spoken
                .iter()
                .map(|(a, b, t)| (a - 3_000, b - 3_000, t.clone()))
                .collect::<Vec<_>>(),
        );
        let (winner, at_ms) = pool_replay(&pool, &speech, None).expect("no candidate found");
        assert_eq!(winner.key, "good");
        let delay_ms = winner.model.delay_us_at(600_000_000) as f64 / 1_000.0;
        assert!((delay_ms - 3_000.0).abs() < 80.0, "delay {delay_ms}");
        assert!(at_ms <= 5 * 60_000, "took until {}s", at_ms / 1_000);
        assert!(pool.summary().contains("ruled out"), "{}", pool.summary());
    }

    #[test]
    fn stays_quiet_when_the_chosen_file_fits() {
        let duration_ms = 20 * 60_000;
        let spoken = pool_cues(&mut KotlinRandom::new(600), duration_ms);
        let speech = pool_speech_for(&spoken, 1_500.0, &mut KotlinRandom::new(601));
        let pool = SubtitleCandidatePool::new(SubtitleSpeechTrack::from_cues(&spoken));
        pool.set_media_duration_ms(duration_ms);
        for i in 0..3 {
            pool.add_candidate(
                &format!("decoy{i}"),
                &pool_cues(&mut KotlinRandom::new(610 + i), duration_ms),
            );
        }
        pool.add_candidate(
            "alsoGood",
            &spoken
                .iter()
                .map(|(a, b, t)| (a + 700, b + 700, t.clone()))
                .collect::<Vec<_>>(),
        );
        let mut tracker = AudioSyncTracker::new(SubtitleSpeechTrack::from_cues(&spoken));
        assert!(pool_replay(&pool, &speech, Some(&mut tracker)).is_none());
        assert!(tracker.model.is_some(), "the chosen subtitle locks on its own");
    }

    #[test]
    fn never_picks_an_unrelated_file() {
        let duration_ms = 20 * 60_000;
        for seed in 0..3u64 {
            let speech = pool_speech_for(
                &pool_cues(&mut KotlinRandom::new(700 + seed as i64), duration_ms),
                0.0,
                &mut KotlinRandom::new(710 + seed as i64),
            );
            let pool = SubtitleCandidatePool::new(SubtitleSpeechTrack::from_cues(&pool_cues(
                &mut KotlinRandom::new(720 + seed as i64),
                duration_ms,
            )));
            pool.set_media_duration_ms(duration_ms);
            for i in 0..8 {
                pool.add_candidate(
                    &format!("decoy{i}"),
                    &pool_cues(
                        &mut KotlinRandom::new(730 + seed as i64 * 10 + i as i64),
                        duration_ms,
                    ),
                );
            }
            assert!(
                pool_replay(&pool, &speech, None).is_none(),
                "false switch with seed {seed}"
            );
        }
    }

    #[test]
    fn recognised_words_settle_a_translated_file_at_once() {
        let mut random = KotlinRandom::new(800);
        let english = asr_script(&mut random, 90);
        let words: Vec<HeardWord> = asr_hear(&english, 5.0, &mut random, 90)
            .into_iter()
            .filter(|word| word.segment < 6 || (40..=45).contains(&word.segment) || word.segment >= 84)
            .collect();
        let chosen: Vec<(i64, i64, String)> = asr_script(&mut KotlinRandom::new(801), 90)
            .into_iter()
            .map(|(a, b, _)| (a, b, "linie".to_string()))
            .collect();
        let pool = SubtitleCandidatePool::new(SubtitleSpeechTrack::from_cues(&chosen));
        pool.add_reference("english", &english);
        for i in 0..3 {
            let decoy = asr_script(&mut KotlinRandom::new(810 + i), 90)
                .into_iter()
                .map(|(a, b, _)| (a, b, "linie".to_string()))
                .collect::<Vec<_>>();
            pool.add_candidate(&format!("decoy{i}"), &decoy);
        }
        let good: Vec<(i64, i64, String)> = english
            .iter()
            .map(|(a, b, _)| (a - 4_200, b - 4_200, "linie tradusa".to_string()))
            .collect();
        pool.add_candidate("good", &good);
        let winner = pool
            .update(&SpeechTimeline::new(), Some(&words), 0)
            .expect("winner");
        assert_eq!(winner.key, "good");
        let shift_ms = winner.model.segments.first().unwrap().shift_ms;
        assert!((shift_ms - 9_200.0).abs() < 80.0, "shift {shift_ms}");
    }

    #[test]
    fn chosen_file_that_fits_the_recognised_reference_is_synced_directly() {
        let mut random = KotlinRandom::new(820);
        let english = asr_script(&mut random, 90);
        let words: Vec<HeardWord> = asr_hear(&english, 5.0, &mut random, 90)
            .into_iter()
            .filter(|word| word.segment < 6 || (40..=45).contains(&word.segment) || word.segment >= 84)
            .collect();
        let chosen: Vec<(i64, i64, String)> = english
            .iter()
            .map(|(a, b, _)| (a - 4_200, b - 4_200, "linie tradusa".to_string()))
            .collect();
        let pool = SubtitleCandidatePool::new(SubtitleSpeechTrack::from_cues(&chosen));
        pool.add_reference("english", &english);
        for i in 0..3 {
            let decoy = asr_script(&mut KotlinRandom::new(830 + i), 90)
                .into_iter()
                .map(|(a, b, _)| (a, b, "linie".to_string()))
                .collect::<Vec<_>>();
            pool.add_candidate(&format!("decoy{i}"), &decoy);
        }
        let winner = pool
            .update(&SpeechTimeline::new(), Some(&words), 0)
            .expect("winner");
        assert!(winner.chosen);
        let shift_ms = winner.model.segments.first().unwrap().shift_ms;
        assert!((shift_ms - 9_200.0).abs() < 80.0, "shift {shift_ms}");
        assert!(pool.finished());
    }

    #[test]
    fn chosen_file_is_never_stretched_by_a_tenth_of_a_percent() {
        let mut random = KotlinRandom::new(840);
        let vocabulary = crate::audiosync::test_support::asr_vocabulary();
        let mut t = 20_000i64;
        let mut english = Vec::new();
        for _ in 0..560 {
            let count = 2 + random.next_int_bound(3);
            let words: Vec<&str> = (0..count)
                .map(|_| vocabulary[random.next_int_bound(vocabulary.len() as i32) as usize].as_str())
                .collect();
            let length = 800 + random.next_long_bound(700);
            english.push((t, t + length, words.join(" ")));
            t += length + 300 + random.next_long_bound(700);
        }
        let words: Vec<HeardWord> = asr_hear(&english, 5.0, &mut random, 560)
            .into_iter()
            .filter(|word| word.segment < 20 || (270..=300).contains(&word.segment) || word.segment >= 540)
            .collect();
        let chosen: Vec<(i64, i64, String)> = english
            .iter()
            .map(|(a, b, _)| {
                (
                    (*a as f64 / 1.001) as i64 - 4_200,
                    (*b as f64 / 1.001) as i64 - 4_200,
                    "linie".to_string(),
                )
            })
            .collect();
        let pool = SubtitleCandidatePool::new(SubtitleSpeechTrack::from_cues(&chosen));
        pool.add_reference("english", &english);
        let decoy = asr_script(&mut KotlinRandom::new(850), 400)
            .into_iter()
            .map(|(a, b, _)| (a, b, "linie".to_string()))
            .collect::<Vec<_>>();
        pool.add_candidate("decoy", &decoy);
        if let Some(winner) = pool.update(&SpeechTimeline::new(), Some(&words), 0) {
            assert_eq!(winner.model.segments.first().unwrap().scale, 1.0);
        }
    }

    #[test]
    fn scoring_twelve_files_stays_cheap() {
        let duration_ms = 20 * 60_000;
        let spoken = pool_cues(&mut KotlinRandom::new(900), duration_ms);
        let speech = pool_speech_for(&spoken, 0.0, &mut KotlinRandom::new(901));
        let make = || {
            let pool = SubtitleCandidatePool::new(SubtitleSpeechTrack::from_cues(&pool_cues(
                &mut KotlinRandom::new(902),
                duration_ms,
            )));
            for i in 0..12 {
                pool.add_candidate(
                    &format!("decoy{i}"),
                    &pool_cues(&mut KotlinRandom::new(910 + i), duration_ms),
                );
            }
            pool
        };
        let warm = make();
        warm.update(&speech, None, 0);
        let measured = make();
        let started = std::time::Instant::now();
        measured.update(&speech, None, 0);
        let elapsed_ms = started.elapsed().as_millis();
        assert!(elapsed_ms < 5_000, "took {elapsed_ms}ms");
    }

    #[test]
    fn regional_variants_that_are_separate_translations_get_their_own_key() {
        let code_based: Vec<(&str, Vec<&str>)> = vec![
            ("por-BR", vec!["pt-BR", "pt_br", "PT-BR", "pob", "pb", "por-BR"]),
            ("por", vec!["pt", "pt-PT", "pt_PT", "por"]),
            ("spa-419", vec!["es-419", "es_419", "es-MX", "es-LA", "spl", "ea"]),
            ("spa", vec!["es", "es-ES", "spa", "spn", "sp"]),
            (
                "zho-Hant",
                vec!["zh-Hant", "zh-TW", "zh-HK", "zh-Hant-TW", "zht", "chi-tw"],
            ),
            (
                "zho",
                vec![
                    "zh",
                    "zh-Hans",
                    "zh-CN",
                    "zh-Hans-HK",
                    "chi",
                    "zho",
                    "zhs",
                    "chi-cn",
                ],
            ),
        ];
        for (key, labels) in code_based {
            for label in labels {
                assert_eq!(
                    SubtitleCandidatePool::language_key(Some(label)).as_deref(),
                    Some(key),
                    "\"{label}\""
                );
            }
        }
        // Upstream's expectations for English language names come from the Android actual
        // (audioSyncLanguageNames + prefix match). On desktop the actual is
        // AudioSyncPlatform.desktop.kt, which only resolves Locale.forLanguageTag(code) and
        // therefore leaves English names unresolved as the lowercased value.
        let name_based: Vec<(&str, &str)> = vec![
            ("Portuguese (Brazil)", "portuguese (brazil)"),
            ("Portuguese (Brazilian)", "portuguese (brazilian)"),
            ("Portuguese - Brazil", "portuguese - brazil"),
            ("Portuguese (BR)", "portuguese (br)"),
            ("Portuguese", "portuguese"),
            ("Portuguese (Portugal)", "portuguese (portugal)"),
            ("Portuguese (European)", "portuguese (european)"),
            ("Spanish (Latin America)", "spanish (latin america)"),
            ("Spanish (LA)", "spanish (la)"),
            ("Spanish (Latino)", "spanish (latino)"),
            ("Spanish", "spanish"),
            ("Spanish (Spain)", "spanish (spain)"),
            ("Spanish (EU)", "spanish (eu)"),
            ("Chinese (Traditional)", "chinese (traditional)"),
            ("Chinese (Taiwan)", "chinese (taiwan)"),
            ("Chinese (Hong Kong)", "chinese (hong kong)"),
            ("Chinese", "chinese"),
            ("Chinese (Simplified)", "chinese (simplified)"),
        ];
        for (label, expected) in name_based {
            assert_eq!(
                SubtitleCandidatePool::language_key(Some(label)).as_deref(),
                Some(expected),
                "\"{label}\""
            );
        }
    }

    #[test]
    fn other_regions_still_share_the_language() {
        let expected: Vec<(&str, Vec<&str>)> = vec![
            ("eng", vec!["en", "en-US", "en-GB", "eng"]),
            ("fra", vec!["fr", "fr-CA", "fre", "fra"]),
            ("ron", vec!["ro", "rum"]),
            ("deu", vec!["de", "de-AT", "ger"]),
        ];
        for (key, labels) in expected {
            for label in labels {
                assert_eq!(
                    SubtitleCandidatePool::language_key(Some(label)).as_deref(),
                    Some(key),
                    "\"{label}\""
                );
            }
        }
        // Names are only resolved by the Android actual; desktop returns the lowercased value.
        for (label, expected) in [
            ("English", "english"),
            ("English (SDH)", "english (sdh)"),
            ("French", "french"),
            ("Romanian", "romanian"),
            ("German", "german"),
        ] {
            assert_eq!(
                SubtitleCandidatePool::language_key(Some(label)).as_deref(),
                Some(expected),
                "\"{label}\""
            );
        }
        // Complete Java ISO table, including legacy codes and 3-letter pass-through.
        assert_eq!(
            SubtitleCandidatePool::language_key(Some("iw")).as_deref(),
            Some("heb")
        );
        assert_eq!(
            SubtitleCandidatePool::language_key(Some("in")).as_deref(),
            Some("ind")
        );
        assert_eq!(
            SubtitleCandidatePool::language_key(Some("ji")).as_deref(),
            Some("yid")
        );
        assert_eq!(
            SubtitleCandidatePool::language_key(Some("zzz")).as_deref(),
            Some("zzz")
        );
        assert_eq!(
            SubtitleCandidatePool::language_key(Some("zz")).as_deref(),
            Some("zz")
        );
        assert_eq!(
            SubtitleCandidatePool::language_key(Some("()")).as_deref(),
            Some("()")
        );
        assert!(SubtitleCandidatePool::language_key(None).is_none());
        assert!(SubtitleCandidatePool::language_key(Some("  ")).is_none());
    }
}
