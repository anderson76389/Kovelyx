//! Layer 2 audio sync: recognises English words and pins subtitles to them (`AsrSyncEngine.kt`).

use std::collections::HashMap;
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use crate::audiosync::aligner::{Estimate, SubtitleAudioAligner};
use crate::audiosync::asr::{AnchorFit, BridgeFit, HeardWord, SubtitleBridge, Votes, WordAnchorMatcher};
use crate::audiosync::silero::CHUNK_SAMPLES;
use crate::audiosync::timeline::{DEFAULT_JOIN_GAP_FRAMES, FRAME_DURATION_MS, SpeechTimeline};
use crate::audiosync::track::SubtitleSpeechTrack;
use crate::audiosync::tracker::{AudioSyncTracker, SubtitleSyncSegment};

/// Speech recogniser returning (seconds from segment start, word) pairs.
pub type SpeechToText = Arc<dyn Fn(&[f32]) -> Result<Vec<(f64, String)>, String> + Send + Sync>;

const MAX_QUEUED_SAMPLES: i64 = 16_000 * 60 * 8;
const BEHIND_GRACE_FRAMES: i32 = 94;
const SPREAD_PRIORITY: i64 = -2_000_000;
const SPREAD_RADIUS_FRAMES: i32 = 2_813;
const FINE_TUNE_MAX_FRAMES: usize = (10.0 * 60.0 * 1_000.0 / FRAME_DURATION_MS) as usize;
const FINE_TUNE_WINDOW_MS: f64 = 3_000.0;

#[cfg(test)]
static FAIL_NEXT_WORKER_SPAWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
const FINE_TUNE_MAX_MOVE_MS: f64 = 1_200.0;
const FINE_TUNE_MIN_CUES: usize = 5;
const FINE_TUNE_FREE_MOVE_MS: f64 = 500.0;
const FINE_TUNE_MIN_PROMINENCE: f64 = 0.05;
const FINAL_SPAN_SEC: f64 = 180.0;
const OTHER_RATE_MARGIN: f64 = 0.04;
const EARLY_RATE_VETO_MARGIN: f64 = OTHER_RATE_MARGIN;
const BRIDGE_STRETCH_MIN: f64 = 0.002;
const FINAL_MOVE_REPEAT_MS: f64 = 500.0;
const BRIDGE_AGREE_MS: f64 = 600.0;
const SAME_BRIDGE_SEC: f64 = 0.1;
const NEAR_RATE: f64 = 24_000.0 / 23_976.0;
const NEIGHBOUR_RATE_MARGIN: f64 = 0.005;
const STRETCH_MIN_PROMINENCE: f64 = 0.16;
const STRETCH_RECHECK_FRAMES: usize = (30.0 * 1_000.0 / FRAME_DURATION_MS) as usize;
const STRETCH_MIN_KNOWN_FRAMES: usize = (5.0 * 60.0 * 1_000.0 / FRAME_DURATION_MS) as usize;
const UPDATE_MIN_MS: f64 = 150.0;
const SETTLED_UPDATE_MIN_MS: f64 = 300.0;
const STEP_TOLERANCE_MS: f64 = 600.0;
const MIN_PART_SEGMENTS: usize = 4;
const PART_CONTEXT_SEC: f64 = 150.0;
const SPREAD_MIN_SPAN_SEC: f64 = 180.0;
const CHANGE_POINT_TOLERANCE_MS: f64 = 5_000.0;
const MAINTAIN_AHEAD_FRAMES: i32 = 5_625;
const LOCAL_STEP_SEC: f64 = 5.0;

fn round_to_int(value: f64) -> i32 {
    (value + 0.5).floor() as i32
}

static NEXT_REFERENCE_ID: AtomicU64 = AtomicU64::new(1);

type LocalShifts = Arc<Mutex<HashMap<(u64, i32), Option<f64>>>>;

/// A same-language (English) subtitle the heard words can be matched against.
#[derive(Clone)]
pub struct ReferenceSubtitle {
    id: u64,
    pub key: String,
    pub bridge: Option<BridgeFit>,
    matcher: Arc<WordAnchorMatcher>,
    track: Arc<SubtitleSpeechTrack>,
    local_shifts: LocalShifts,
}

impl ReferenceSubtitle {
    pub fn new(key: impl Into<String>, cues: &[(i64, i64, String)], bridge: Option<BridgeFit>) -> Self {
        Self {
            id: NEXT_REFERENCE_ID.fetch_add(1, Ordering::Relaxed),
            key: key.into(),
            bridge,
            matcher: Arc::new(WordAnchorMatcher::new(cues)),
            track: Arc::new(SubtitleSpeechTrack::from_cues(cues)),
            local_shifts: Arc::new(Mutex::new(HashMap::new())),
        }
    }
    fn bridge_shift_sec_at(&self, target: &SubtitleSpeechTrack, reference_sec: f64) -> f64 {
        let Some(bridge) = self.bridge.as_ref() else {
            return 0.0;
        };
        let step = round_to_int(reference_sec / LOCAL_STEP_SEC);
        let key = (target.id(), step);
        let existing = self
            .local_shifts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&key)
            .copied();
        let local = match existing {
            Some(value) => value,
            None => {
                let value = SubtitleBridge::local_shift_sec(
                    target,
                    &self.track,
                    bridge,
                    step as f64 * LOCAL_STEP_SEC,
                );
                self.local_shifts
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(key, value);
                value
            }
        };
        local.unwrap_or(bridge.shift_sec)
    }
}

/// Target subtitle mapping found from recognised words.
#[derive(Debug, Clone, PartialEq)]
pub struct AsrLock {
    pub scale: f64,
    pub shift_ms: f64,
    pub reference_key: String,
    pub anchor_score: f64,
    pub fine_tuned: bool,
    /// False while the frame rate is still assumed (short span, no bridge); an update may follow.
    pub is_final: bool,
    pub segments: Vec<SubtitleSyncSegment>,
}

impl AsrLock {
    pub fn new(
        scale: f64,
        shift_ms: f64,
        reference_key: String,
        anchor_score: f64,
        fine_tuned: bool,
        is_final: bool,
        segments: Vec<SubtitleSyncSegment>,
    ) -> Self {
        Self {
            scale,
            shift_ms,
            reference_key,
            anchor_score,
            fine_tuned,
            is_final,
            segments,
        }
    }
}

#[derive(Clone)]
struct Segment {
    start_frame: i32,
    samples: Vec<f32>,
    spread: bool,
}
impl Segment {
    fn end_frame(&self) -> i32 {
        self.start_frame + (self.samples.len() / CHUNK_SAMPLES) as i32
    }
}

#[derive(Clone)]
struct ChosenRate {
    situation: String,
    words: usize,
    rate: f64,
}

struct State {
    queue: Vec<Segment>,
    queued_samples: i64,
    expecting_until: Option<Instant>,
    covered: Vec<(i32, i32)>,
    heard: Vec<HeardWord>,
    segment_counter: i32,
    heard_generation: u64,
    target: Option<Arc<SubtitleSpeechTrack>>,
    references: Vec<ReferenceSubtitle>,
    locked: bool,
    chosen_rate: Option<ChosenRate>,
    provisional: Option<AsrLock>,
    pending_move: Option<AsrLock>,
    stt: Option<SpeechToText>,
    released: bool,
    worker_started: bool,
    listening: bool,
    wake_pending: bool,
}

struct Inner {
    timeline: Arc<SpeechTimeline>,
    on_lock: Box<dyn Fn(AsrLock) + Send + Sync>,
    log: Box<dyn Fn(&str) + Send + Sync>,
    worker_setup: Box<dyn Fn() + Send + Sync>,
    state: Mutex<State>,
    wakeups: Condvar,
    playhead_frame: AtomicI64,
}

#[derive(Clone)]
pub struct AsrSyncEngine {
    inner: Arc<Inner>,
}

fn lock_state(inner: &Inner) -> MutexGuard<'_, State> {
    inner.state.lock().unwrap_or_else(|e| e.into_inner())
}

impl AsrSyncEngine {
    pub fn new(
        timeline: Arc<SpeechTimeline>,
        on_lock: impl Fn(AsrLock) + Send + Sync + 'static,
        log: impl Fn(&str) + Send + Sync + 'static,
        worker_setup: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                timeline,
                on_lock: Box::new(on_lock),
                log: Box::new(log),
                worker_setup: Box::new(worker_setup),
                state: Mutex::new(State {
                    queue: Vec::new(),
                    queued_samples: 0,
                    expecting_until: None,
                    covered: Vec::new(),
                    heard: Vec::new(),
                    segment_counter: 0,
                    heard_generation: 0,
                    target: None,
                    references: Vec::new(),
                    locked: false,
                    chosen_rate: None,
                    provisional: None,
                    pending_move: None,
                    stt: None,
                    released: false,
                    worker_started: false,
                    listening: true,
                    wake_pending: false,
                }),
                wakeups: Condvar::new(),
                playhead_frame: AtomicI64::new(0),
            }),
        }
    }
    fn wake_locked(&self, state: &mut State) {
        state.wake_pending = true;
        self.inner.wakeups.notify_all();
    }
    pub fn heard_word_count(&self) -> usize {
        lock_state(&self.inner).heard.len()
    }
    pub fn heard_words(&self) -> Vec<HeardWord> {
        lock_state(&self.inner).heard.clone()
    }
    pub fn set_recognizer(&self, recognizer: Option<SpeechToText>) {
        let mut state = lock_state(&self.inner);
        state.stt = recognizer;
        self.wake_locked(&mut state);
    }
    pub fn set_listening(&self, on: bool) {
        let mut state = lock_state(&self.inner);
        if state.listening == on {
            return;
        }
        state.listening = on;
        if !on {
            state.queue.clear();
            state.queued_samples = 0;
        }
        self.wake_locked(&mut state);
    }
    pub fn on_playhead(&self, position_ms: i64) {
        self.inner
            .playhead_frame
            .store((position_ms as f64 / FRAME_DURATION_MS) as i64, Ordering::Relaxed);
    }
    pub fn offer_segment(&self, start_frame: i32, samples: Vec<f32>, spread: bool) {
        let segment = Segment {
            start_frame,
            samples,
            spread,
        };
        let mut state = lock_state(&self.inner);
        if state.released || !state.listening {
            return;
        }
        let range_len = (segment.end_frame() - segment.start_frame).max(0);
        let overlap: i32 = state
            .covered
            .iter()
            .map(|(from, to)| overlap(*from, *to, segment.start_frame, segment.end_frame()))
            .sum::<i32>()
            + state
                .queue
                .iter()
                .map(|queued| {
                    overlap(
                        queued.start_frame,
                        queued.end_frame(),
                        segment.start_frame,
                        segment.end_frame(),
                    )
                })
                .sum::<i32>();
        if overlap * 2 > range_len {
            return;
        }
        while state.queued_samples + segment.samples.len() as i64 > MAX_QUEUED_SAMPLES
            && !state.queue.is_empty()
        {
            let mut dropped_index = 0usize;
            let mut dropped_priority = Self::segment_priority(&self.inner, &state.queue[0]);
            for (index, queued) in state.queue.iter().enumerate().skip(1) {
                let priority = Self::segment_priority(&self.inner, queued);
                if priority > dropped_priority {
                    dropped_priority = priority;
                    dropped_index = index;
                }
            }
            let dropped = state.queue.remove(dropped_index);
            state.queued_samples -= dropped.samples.len() as i64;
        }
        state.queued_samples += segment.samples.len() as i64;
        state.queue.push(segment);
        self.ensure_worker(&mut state);
        self.wake_locked(&mut state);
    }
    pub fn start_session(&self, target: SubtitleSpeechTrack, references: Vec<ReferenceSubtitle>) {
        {
            let mut state = lock_state(&self.inner);
            state.target = Some(Arc::new(target));
            state.references = references;
            state.expecting_until = None;
            state.locked = false;
            state.provisional = None;
            state.pending_move = None;
            self.wake_locked(&mut state);
        }
        self.evaluate();
    }
    pub fn expect_references(&self, for_ms: i64) {
        let mut state = lock_state(&self.inner);
        state.expecting_until = if for_ms > 0 {
            Some(Instant::now() + Duration::from_millis(for_ms as u64))
        } else {
            None
        };
        self.wake_locked(&mut state);
    }
    fn expecting_references(&self, state: &State) -> bool {
        state.expecting_until.is_some_and(|until| Instant::now() < until)
    }
    pub fn add_reference(&self, reference: ReferenceSubtitle) {
        {
            let mut state = lock_state(&self.inner);
            if state.references.iter().any(|other| other.key == reference.key) {
                return;
            }
            state.references.push(reference);
            self.wake_locked(&mut state);
        }
        self.evaluate();
    }
    pub fn stop_session(&self) {
        let mut state = lock_state(&self.inner);
        state.target = None;
        state.references.clear();
        state.expecting_until = None;
        state.locked = false;
        state.provisional = None;
        state.pending_move = None;
        state.queue.clear();
        state.queued_samples = 0;
    }
    pub fn forget_heard(&self) {
        let mut state = lock_state(&self.inner);
        state.queue.clear();
        state.queued_samples = 0;
        state.covered.clear();
        state.heard.clear();
        state.heard_generation += 1;
    }
    pub fn clear(&self) {
        let mut state = lock_state(&self.inner);
        state.queue.clear();
        state.queued_samples = 0;
        state.covered.clear();
        state.heard.clear();
        state.heard_generation += 1;
        state.locked = false;
        state.provisional = None;
        state.pending_move = None;
    }
    pub fn release(&self) {
        let mut state = lock_state(&self.inner);
        state.released = true;
        state.queue.clear();
        self.wake_locked(&mut state);
    }
    fn ensure_worker(&self, state: &mut State) {
        if state.worker_started {
            return;
        }
        state.worker_started = true;
        let engine = self.clone();
        let forced_failure = {
            #[cfg(test)]
            {
                FAIL_NEXT_WORKER_SPAWN.swap(false, Ordering::SeqCst)
            }
            #[cfg(not(test))]
            {
                false
            }
        };
        let result = if forced_failure {
            Err(std::io::Error::other("forced worker spawn failure"))
        } else {
            thread::Builder::new()
                .name("NuvioAsrSync".to_string())
                .spawn(move || engine.run_worker())
                .map(|_| ())
        };
        if let Err(error) = result {
            state.worker_started = false;
            log::warn!("AudioSync speech worker could not start; retrying on next segment: {error}");
        }
    }
    fn segment_priority(inner: &Inner, segment: &Segment) -> i64 {
        if segment.spread {
            return SPREAD_PRIORITY;
        }
        let distance = segment.start_frame - inner.playhead_frame.load(Ordering::Relaxed) as i32;
        if distance >= -BEHIND_GRACE_FRAMES {
            distance as i64
        } else {
            1_000_000i64 - distance as i64
        }
    }
    fn next_segment(&self, state: &mut State) -> Segment {
        let mut head_index = 0usize;
        let mut head_priority = Self::segment_priority(&self.inner, &state.queue[0]);
        for (index, segment) in state.queue.iter().enumerate().skip(1) {
            let priority = Self::segment_priority(&self.inner, segment);
            if priority < head_priority {
                head_priority = priority;
                head_index = index;
            }
        }
        if !state.queue[head_index].spread {
            return state.queue.remove(head_index);
        }
        let mut best_index = state
            .queue
            .iter()
            .position(|segment| segment.spread)
            .expect("spread segment");
        let mut best_key = (
            state
                .covered
                .iter()
                .filter(|(from, _)| {
                    (from - state.queue[best_index].start_frame).abs() <= SPREAD_RADIUS_FRAMES
                })
                .count(),
            state.queue[best_index].start_frame,
        );
        for (index, segment) in state.queue.iter().enumerate() {
            if !segment.spread {
                continue;
            }
            let key = (
                state
                    .covered
                    .iter()
                    .filter(|(from, _)| (from - segment.start_frame).abs() <= SPREAD_RADIUS_FRAMES)
                    .count(),
                segment.start_frame,
            );
            if key < best_key {
                best_key = key;
                best_index = index;
            }
        }
        state.queue.remove(best_index)
    }
    fn run_worker(self) {
        let _ = std::panic::catch_unwind(AssertUnwindSafe(|| (self.inner.worker_setup)()));
        loop {
            let next = {
                let mut state = lock_state(&self.inner);
                loop {
                    if state.released {
                        return;
                    }
                    let ready = !state.queue.is_empty()
                        && state.stt.is_some()
                        && state.target.is_some()
                        && (!state.references.is_empty() || self.expecting_references(&state));
                    if ready {
                        let generation = state.heard_generation;
                        let segment = self.next_segment(&mut state);
                        state.queued_samples -= segment.samples.len() as i64;
                        break Some((segment, state.stt.clone().expect("stt"), generation));
                    }
                    while !state.wake_pending && !state.released {
                        state = self.inner.wakeups.wait(state).unwrap_or_else(|e| e.into_inner());
                    }
                    if state.released {
                        return;
                    }
                    state.wake_pending = false;
                }
            };
            let Some((segment, recognizer, generation)) = next else {
                continue;
            };
            // Once synced, keep listening just ahead of the playhead: a scene the release adds or
            // cuts shows up as a new offset there before it is on screen.
            if lock_state(&self.inner).locked && !segment.spread && !self.near_playhead(&segment) {
                continue;
            }
            let words = match std::panic::catch_unwind(AssertUnwindSafe(|| recognizer(&segment.samples))) {
                Ok(Ok(words)) => words,
                Ok(Err(message)) => {
                    (self.inner.log)(&format!("recognition failed: {message}"));
                    Vec::new()
                }
                Err(_) => {
                    (self.inner.log)("recognition failed");
                    Vec::new()
                }
            };
            let start_sec = segment.start_frame as f64 * FRAME_DURATION_MS / 1_000.0;
            {
                let mut state = lock_state(&self.inner);
                if state.heard_generation == generation {
                    state.covered.push((segment.start_frame, segment.end_frame()));
                    let id = state.segment_counter;
                    state.segment_counter += 1;
                    for (offset_sec, text) in words {
                        state.heard.push(HeardWord::new(start_sec + offset_sec, text, id));
                    }
                    state.heard.sort_by(|a, b| a.time_sec.total_cmp(&b.time_sec));
                }
            }
            self.evaluate();
        }
    }
    fn near_playhead(&self, segment: &Segment) -> bool {
        let distance = segment.start_frame - self.inner.playhead_frame.load(Ordering::Relaxed) as i32;
        (-BEHIND_GRACE_FRAMES..=MAINTAIN_AHEAD_FRAMES).contains(&distance)
    }
    fn evaluate(&self) {
        let (words, refs, target_track) = {
            let state = lock_state(&self.inner);
            let Some(target) = state.target.clone() else {
                return;
            };
            (state.heard.clone(), state.references.clone(), target)
        };
        if words.is_empty() {
            return;
        }
        let mut best: Option<(ReferenceSubtitle, AnchorFit)> = None;
        let mut best_locals: Vec<AnchorFit> = Vec::new();
        let mut best_votes: Option<Votes> = None;
        let mut confident: Vec<(ReferenceSubtitle, AnchorFit)> = Vec::new();
        for reference in refs {
            let votes = reference.matcher.votes(&words);
            let Some(fit) = reference.matcher.fit_votes_default(&votes) else {
                continue;
            };
            let locals = reference.matcher.local_fits_default(&votes, fit.scale);
            if !fit.is_confident() && !explains_steps(&locals) {
                continue;
            }
            confident.push((reference.clone(), fit.clone()));
            if best
                .as_ref()
                .is_none_or(|(_, best_fit)| fit.score > best_fit.score)
            {
                best = Some((reference.clone(), fit.clone()));
                best_locals = locals;
                best_votes = Some(votes);
            }
        }
        let Some((reference, fit)) = best else {
            return;
        };
        let bridge = reference.bridge.clone();
        let local_span_sec = if best_locals.len() >= 3 {
            best_locals.last().expect("last").anchor_sec - best_locals.first().expect("first").anchor_sec
        } else {
            0.0
        };
        let rate_known =
            fit.span_sec >= FINAL_SPAN_SEC || fit.scale != 1.0 || local_span_sec >= FINAL_SPAN_SEC;
        let (scale, coarse_shift_ms, fine) = if rate_known {
            let scale = fit.scale * bridge.as_ref().map_or(1.0, |bridge| bridge.scale);
            let coarse_shift_ms = (fit.scale * bridge.as_ref().map_or(0.0, |bridge| bridge.shift_sec)
                + fit.shift_sec)
                * 1_000.0;
            let chosen = (
                scale,
                coarse_shift_ms,
                self.fine_tune(&target_track, scale, coarse_shift_ms, None, None),
            );
            if fit.scale != 1.0 {
                self.neighbouring_rate(&target_track, &fit, bridge.as_ref(), chosen)
            } else {
                chosen
            }
        } else {
            let Some(chosen) = self.most_likely_rate(&target_track, &words, &fit, bridge.as_ref()) else {
                return;
            };
            chosen
        };
        let trusted_fine = fine
            .as_ref()
            .filter(|estimate| is_trusted_move(estimate, coarse_shift_ms));
        let shift_ms = trusted_fine.map_or(coarse_shift_ms, |estimate| estimate.shift_ms);
        let segments = self
            .piecewise(
                &target_track,
                best_votes.as_ref().expect("votes"),
                &best_locals,
                &reference,
                &fit,
                scale,
                shift_ms,
            )
            .unwrap_or_else(|| vec![SubtitleSyncSegment::new(0, scale, shift_ms)]);
        let corroborated = bridge.is_none()
            || trusted_fine.is_some()
            || confident.iter().any(|(other, other_fit)| {
                self.agrees_through_own_bridge(other, other_fit, &reference, scale, coarse_shift_ms, &words)
            });
        {
            let state = lock_state(&self.inner);
            if state.locked && !corroborated {
                (self.inner.log)(&format!(
                    "words={} reference={} bridge={:?}: move not corroborated, kept",
                    words.len(),
                    reference.key,
                    bridge
                ));
                return;
            }
        }
        let result = AsrLock::new(
            scale,
            segments[0].shift_ms,
            reference.key.clone(),
            fit.score,
            trusted_fine.is_some(),
            (rate_known || lock_state(&self.inner).locked) && corroborated,
            segments,
        );
        {
            let mut state = lock_state(&self.inner);
            if !state
                .target
                .as_ref()
                .is_some_and(|target| Arc::ptr_eq(target, &target_track))
            {
                return;
            }
            let previous = state.provisional.clone();
            let tolerance = if previous.as_ref().is_some_and(|previous| previous.is_final) {
                SETTLED_UPDATE_MIN_MS
            } else {
                UPDATE_MIN_MS
            };
            if let Some(previous) = previous.as_ref()
                && previous.is_final == result.is_final
                && same_mapping(previous, &result, tolerance)
            {
                state.pending_move = None;
                return;
            }
            if previous.as_ref().is_some_and(|previous| previous.is_final) && result.is_final {
                let again = state
                    .pending_move
                    .as_ref()
                    .is_some_and(|pending| same_mapping(pending, &result, FINAL_MOVE_REPEAT_MS));
                if !again {
                    state.pending_move = Some(result);
                    return;
                }
            }
            state.pending_move = None;
            if result.is_final {
                state.locked = true;
            }
            state.provisional = Some(result.clone());
        }
        (self.inner.log)(&format!(
            "words={} reference={} fit={:?} bridge={:?} coarse={}ms fine={:?} rateKnown={}",
            words.len(),
            reference.key,
            fit,
            bridge,
            coarse_shift_ms as i64,
            fine.as_ref().map(|estimate| estimate.shift_ms as i64),
            rate_known
        ));
        (self.inner.on_lock)(result);
    }
    fn agrees_through_own_bridge(
        &self,
        other: &ReferenceSubtitle,
        other_fit: &AnchorFit,
        chosen: &ReferenceSubtitle,
        scale: f64,
        shift_ms: f64,
        words: &[HeardWord],
    ) -> bool {
        if other.id == chosen.id {
            return false;
        }
        let Some(other_bridge) = other.bridge.as_ref() else {
            return false;
        };
        let Some(chosen_bridge) = chosen.bridge.as_ref() else {
            return false;
        };
        if other_bridge.scale == chosen_bridge.scale
            && (other_bridge.shift_sec - chosen_bridge.shift_sec).abs() < SAME_BRIDGE_SEC
        {
            return false;
        }
        let other_scale = other_fit.scale * other_bridge.scale;
        let other_shift_ms = (other_fit.scale * other_bridge.shift_sec + other_fit.shift_sec) * 1_000.0;
        [
            words.first().expect("words").time_sec,
            words.last().expect("words").time_sec,
        ]
        .into_iter()
        .all(|media_sec| {
            let target_ms = (media_sec * 1_000.0 - shift_ms) / scale;
            (target_ms * other_scale + other_shift_ms - media_sec * 1_000.0).abs() <= BRIDGE_AGREE_MS
        })
    }
    #[allow(clippy::too_many_arguments)]
    fn piecewise(
        &self,
        track: &SubtitleSpeechTrack,
        votes: &Votes,
        confident_locals: &[AnchorFit],
        reference: &ReferenceSubtitle,
        fit: &AnchorFit,
        scale: f64,
        shift_ms: f64,
    ) -> Option<Vec<SubtitleSyncSegment>> {
        if confident_locals.is_empty() {
            return None;
        }
        let bridge_scale = reference.bridge.as_ref().map_or(1.0, |bridge| bridge.scale);
        let implied_shift_ms = |local: &AnchorFit| -> f64 {
            let reference_sec = (local.anchor_sec - local.shift_sec) / local.scale;
            let target_sec =
                (reference_sec - reference.bridge_shift_sec_at(track, reference_sec)) / bridge_scale;
            (local.anchor_sec - scale * target_sec) * 1_000.0
        };
        let spread = reference
            .matcher
            .fit_by_place_votes(votes, fit.scale)
            .filter(|spread| {
                let shift = implied_shift_ms(spread);
                spread.segments >= MIN_PART_SEGMENTS
                    && spread.span_sec >= SPREAD_MIN_SPAN_SEC
                    && confident_locals.iter().all(|local| {
                        !((spread.first_sec..=spread.last_sec).contains(&local.anchor_sec)
                            && (implied_shift_ms(local) - shift).abs() > STEP_TOLERANCE_MS)
                    })
            });
        let mut locals: Vec<(AnchorFit, bool)> = match spread {
            None => confident_locals
                .iter()
                .map(|local| (local.clone(), false))
                .collect(),
            Some(spread) => {
                let mut list: Vec<(AnchorFit, bool)> = confident_locals
                    .iter()
                    .filter(|local| !(spread.first_sec..=spread.last_sec).contains(&local.anchor_sec))
                    .map(|local| (local.clone(), false))
                    .collect();
                list.push((spread, true));
                list.sort_by(|a, b| a.0.anchor_sec.total_cmp(&b.0.anchor_sec));
                list
            }
        };
        let start_sec = |local: &AnchorFit, is_spread: bool| -> f64 {
            if is_spread {
                local.first_sec
            } else {
                local.anchor_sec
            }
        };
        let end_sec = |local: &AnchorFit, is_spread: bool| -> f64 {
            if is_spread {
                local.last_sec
            } else {
                local.anchor_sec
            }
        };
        struct Part {
            fits: Vec<(AnchorFit, bool)>,
            shift_ms: f64,
        }
        let mut parts: Vec<Part> = Vec::new();
        for (local, is_spread) in locals.drain(..) {
            let shift = implied_shift_ms(&local);
            if let Some(last) = parts.last_mut()
                && (last.shift_ms - shift).abs() <= STEP_TOLERANCE_MS
            {
                last.fits.push((local, is_spread));
                let num: f64 = last
                    .fits
                    .iter()
                    .map(|(fit, _)| implied_shift_ms(fit) * fit.score)
                    .sum();
                let den: f64 = last.fits.iter().map(|(fit, _)| fit.score).sum();
                last.shift_ms = num / den;
                continue;
            }
            parts.push(Part {
                fits: vec![(local, is_spread)],
                shift_ms: shift,
            });
        }
        parts
            .retain(|part| part.fits.iter().map(|(fit, _)| fit.segments).sum::<usize>() >= MIN_PART_SEGMENTS);
        if parts.is_empty() {
            return None;
        }
        if parts.len() == 1 && (parts[0].shift_ms - shift_ms).abs() <= STEP_TOLERANCE_MS {
            return None;
        }
        let frame_ms = FRAME_DURATION_MS;
        let tuned: Vec<f64> = parts
            .iter()
            .map(|part| {
                let first = part.fits.first().expect("first");
                let last = part.fits.last().expect("last");
                let from_frame =
                    (((start_sec(&first.0, first.1) - PART_CONTEXT_SEC) * 1_000.0 / frame_ms) as i32).max(0);
                let to_frame = ((end_sec(&last.0, last.1) + PART_CONTEXT_SEC) * 1_000.0 / frame_ms) as i32;
                self.fine_tune(
                    track,
                    scale,
                    part.shift_ms,
                    Some(from_frame.max(0) as usize),
                    Some(to_frame.max(0) as usize),
                )
                .filter(|estimate| is_trusted_move(estimate, part.shift_ms))
                .map_or(part.shift_ms, |estimate| estimate.shift_ms)
            })
            .collect();
        let mut segments = vec![SubtitleSyncSegment::new(0, scale, tuned[0])];
        for index in 1..parts.len() {
            if (tuned[index] - segments.last().expect("last").shift_ms).abs() <= STEP_TOLERANCE_MS {
                continue;
            }
            let previous_last = parts[index - 1].fits.last().expect("last");
            let current_first = parts[index].fits.first().expect("first");
            let after_ms = end_sec(&previous_last.0, previous_last.1) * 1_000.0;
            let before_ms = start_sec(&current_first.0, current_first.1) * 1_000.0;
            let split = AudioSyncTracker::change_point(
                &self.inner.timeline,
                track,
                (after_ms / frame_ms).max(0.0) as usize,
                (before_ms / frame_ms).max(0.0) as usize,
                scale,
                segments.last().expect("last").shift_ms,
                tuned[index],
            )
            .unwrap_or_else(|| ((after_ms + before_ms) / 2.0) as i64);
            let from_ms = segments.last().expect("last").from_media_ms;
            segments.push(SubtitleSyncSegment::new(
                split.max(from_ms + 1),
                scale,
                tuned[index],
            ));
        }
        if segments.len() >= 2 || (segments[0].shift_ms - shift_ms).abs() > STEP_TOLERANCE_MS {
            Some(segments)
        } else {
            None
        }
    }
    fn most_likely_rate(
        &self,
        track: &SubtitleSpeechTrack,
        words: &[HeardWord],
        fit: &AnchorFit,
        bridge: Option<&BridgeFit>,
    ) -> Option<(f64, f64, Option<Estimate>)> {
        let anchor_ms = fit.anchor_sec * 1_000.0;
        let reference_at_anchor_ms = anchor_ms - fit.shift_sec * 1_000.0;
        let bridge_scale = bridge.map_or(1.0, |bridge| bridge.scale);
        let hypothesis = |rate: f64| -> (f64, f64, Option<Estimate>) {
            let reference_shift_ms = anchor_ms - rate * reference_at_anchor_ms;
            let scale = rate * bridge_scale;
            let coarse_shift_ms =
                rate * bridge.map_or(0.0, |bridge| bridge.shift_sec) * 1_000.0 + reference_shift_ms;
            (
                scale,
                coarse_shift_ms,
                self.fine_tune(track, scale, coarse_shift_ms, None, None),
            )
        };
        let unstretched = hypothesis(1.0 / bridge_scale);
        let known_frames: usize = self
            .inner
            .timeline
            .segments(0, None, DEFAULT_JOIN_GAP_FRAMES, Some(FINE_TUNE_MAX_FRAMES))
            .iter()
            .map(|segment| segment.known_frames())
            .sum();
        if known_frames < STRETCH_MIN_KNOWN_FRAMES {
            let unstretched_peak = unstretched.2.as_ref().map(|estimate| estimate.peak);
            let rival = SubtitleAudioAligner::CANDIDATE_SCALES
                .iter()
                .map(|rate| hypothesis(*rate))
                .filter(|(scale, _, _)| (scale - unstretched.0).abs() > 1e-9)
                .filter_map(|(_, _, fine)| fine)
                .filter(|estimate| !estimate.at_search_edge)
                .map(|estimate| estimate.peak)
                .fold(None, |best: Option<f64>, peak| {
                    Some(best.map_or(peak, |value| value.max(peak)))
                });
            let bridge_stretches =
                bridge.is_some_and(|bridge| (bridge.scale - 1.0).abs() > BRIDGE_STRETCH_MIN);
            if bridge_stretches {
                return if unstretched_peak.is_some()
                    && rival.is_some()
                    && unstretched_peak.expect("peak") >= rival.expect("rival") + EARLY_RATE_VETO_MARGIN
                {
                    Some(unstretched)
                } else {
                    None
                };
            }
            if unstretched_peak.is_some()
                && rival.is_some()
                && rival.expect("rival") >= unstretched_peak.expect("peak") + EARLY_RATE_VETO_MARGIN
            {
                return None;
            }
            return Some(unstretched);
        }
        let situation = format!(
            "{}|{:?}|{}",
            track.id(),
            bridge.map(|bridge| bridge.shift_sec),
            known_frames / STRETCH_RECHECK_FRAMES
        );
        {
            let state = lock_state(&self.inner);
            if let Some(last) = state.chosen_rate.as_ref()
                && last.situation == situation
                && words.len() < (last.words * 5) / 4
            {
                return Some(hypothesis(last.rate));
            }
        }
        let floor = unstretched
            .2
            .as_ref()
            .map_or(f64::NEG_INFINITY, |estimate| estimate.peak + OTHER_RATE_MARGIN);
        let mut best = unstretched.clone();
        let mut best_peak = floor;
        for rate in SubtitleAudioAligner::CANDIDATE_SCALES {
            let candidate = hypothesis(rate);
            if (candidate.0 - 1.0).abs() < 1e-9 {
                continue;
            }
            let Some(fine) = candidate.2.as_ref() else {
                continue;
            };
            if fine.at_search_edge || fine.prominence < STRETCH_MIN_PROMINENCE {
                continue;
            }
            if fine.peak > best_peak {
                best_peak = fine.peak;
                best = candidate;
            }
        }
        lock_state(&self.inner).chosen_rate = Some(ChosenRate {
            situation,
            words: words.len(),
            rate: best.0 / bridge_scale,
        });
        Some(best)
    }
    fn neighbouring_rate(
        &self,
        track: &SubtitleSpeechTrack,
        fit: &AnchorFit,
        bridge: Option<&BridgeFit>,
        chosen: (f64, f64, Option<Estimate>),
    ) -> (f64, f64, Option<Estimate>) {
        let Some(chosen_peak) = chosen.2.as_ref().map(|estimate| estimate.peak) else {
            return chosen;
        };
        let anchor_ms = fit.anchor_sec * 1_000.0;
        let reference_at_anchor_ms = (fit.anchor_sec - fit.shift_sec) / fit.scale * 1_000.0;
        let mut best = chosen.clone();
        let mut best_peak = chosen_peak + NEIGHBOUR_RATE_MARGIN;
        for rate in [fit.scale * NEAR_RATE, fit.scale / NEAR_RATE] {
            let reference_shift_ms = anchor_ms - rate * reference_at_anchor_ms;
            let scale = rate * bridge.map_or(1.0, |bridge| bridge.scale);
            let coarse_shift_ms =
                rate * bridge.map_or(0.0, |bridge| bridge.shift_sec) * 1_000.0 + reference_shift_ms;
            let Some(fine) = self.fine_tune(track, scale, coarse_shift_ms, None, None) else {
                continue;
            };
            if fine.at_search_edge || fine.peak < best_peak {
                continue;
            }
            best = (scale, coarse_shift_ms, Some(fine.clone()));
            best_peak = fine.peak;
        }
        best
    }
    fn fine_tune(
        &self,
        track: &SubtitleSpeechTrack,
        scale: f64,
        coarse_shift_ms: f64,
        from_frame: Option<usize>,
        to_frame: Option<usize>,
    ) -> Option<Estimate> {
        let segments = self.inner.timeline.segments(
            from_frame.unwrap_or(0),
            to_frame,
            DEFAULT_JOIN_GAP_FRAMES,
            Some(FINE_TUNE_MAX_FRAMES),
        );
        if segments.is_empty() {
            return None;
        }
        let estimate = SubtitleAudioAligner::estimate(
            &segments,
            track,
            &[scale],
            coarse_shift_ms - FINE_TUNE_WINDOW_MS,
            coarse_shift_ms + FINE_TUNE_WINDOW_MS,
            SubtitleAudioAligner::DETECTOR_BIAS_MS,
        )?;
        if estimate.at_search_edge || estimate.cue_count < FINE_TUNE_MIN_CUES {
            return None;
        }
        if (estimate.shift_ms - coarse_shift_ms).abs() > FINE_TUNE_MAX_MOVE_MS {
            return None;
        }
        Some(estimate)
    }
}

fn explains_steps(locals: &[AnchorFit]) -> bool {
    locals.len() >= 2 && locals.iter().map(|local| local.segments).sum::<usize>() >= 2 * MIN_PART_SEGMENTS
}
fn is_trusted_move(estimate: &Estimate, coarse_shift_ms: f64) -> bool {
    (estimate.shift_ms - coarse_shift_ms).abs() <= FINE_TUNE_FREE_MOVE_MS
        || estimate.prominence >= FINE_TUNE_MIN_PROMINENCE
}
fn same_mapping(a: &AsrLock, b: &AsrLock, tolerance_ms: f64) -> bool {
    if a.segments.len() != b.segments.len() {
        return false;
    }
    a.segments.iter().zip(b.segments.iter()).all(|(x, y)| {
        x.scale == y.scale
            && (x.shift_ms - y.shift_ms).abs() < tolerance_ms
            && (x.from_media_ms - y.from_media_ms).abs() < CHANGE_POINT_TOLERANCE_MS as i64
    })
}
fn overlap(a_from: i32, a_to: i32, b_from: i32, b_to: i32) -> i32 {
    (a_to.min(b_to) - a_from.max(b_from)).max(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audiosync::test_support::{KotlinRandom, asr_script};
    use std::sync::atomic::AtomicUsize;

    fn wait_until(timeout_ms: u64, mut condition: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
        while !condition() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn speech_timeline(cues: &[(i64, i64, String)], heard_ms: Option<i64>) -> Arc<SpeechTimeline> {
        let frame_ms = FRAME_DURATION_MS;
        let timeline = SpeechTimeline::new();
        let max_end = cues.iter().map(|(_, end, _)| *end).max().unwrap_or(0);
        let limit = heard_ms.map_or(max_end + 30_000, |heard| (max_end + 30_000).min(heard));
        let frames = (limit as f64 / frame_ms) as usize;
        let mut speaking = vec![false; frames];
        for (start, end, _) in cues {
            let from = ((*start as f64 + SubtitleAudioAligner::DETECTOR_BIAS_MS) / frame_ms) as i64;
            let to = ((*end as f64 + SubtitleAudioAligner::DETECTOR_BIAS_MS) / frame_ms) as i64;
            let from = from.clamp(0, frames as i64) as usize;
            let to = to.clamp(0, frames as i64) as usize;
            for slot in &mut speaking[from..to] {
                *slot = true;
            }
        }
        for (frame, is_speaking) in speaking.iter().enumerate() {
            timeline.record(frame as i64, if *is_speaking { 0.9 } else { 0.05 });
        }
        Arc::new(timeline)
    }

    fn engine_with_locks(timeline: Arc<SpeechTimeline>, locks: Arc<Mutex<Vec<AsrLock>>>) -> AsrSyncEngine {
        AsrSyncEngine::new(
            timeline,
            move |lock| locks.lock().unwrap().push(lock),
            |_| {},
            || {},
        )
    }

    fn segment_for(frame: i32) -> Vec<f32> {
        vec![frame as f32; CHUNK_SAMPLES * 10]
    }

    fn recognizer_for(
        media: Arc<Vec<(i64, i64, String)>>,
        random: Arc<Mutex<KotlinRandom>>,
        jitter: bool,
    ) -> SpeechToText {
        Arc::new(move |samples: &[f32]| {
            let line = samples[0] as usize;
            let (start, end, text) = &media[line];
            let segment_start_sec =
                ((*start as f64 / FRAME_DURATION_MS) as i64) as f64 * FRAME_DURATION_MS / 1_000.0;
            let words: Vec<&str> = text.split(' ').collect();
            let mut out = Vec::new();
            for (k, word) in words.iter().enumerate() {
                let base = (*start as f64 + (*end - *start) as f64 * k as f64 / words.len() as f64) / 1_000.0;
                let jitter_value = if jitter {
                    random.lock().unwrap().next_double_range(-0.1, 0.1)
                } else {
                    0.0
                };
                out.push((base + jitter_value - segment_start_sec, (*word).to_string()));
            }
            Ok(out)
        })
    }

    #[test]
    fn recognition_runs_ahead_of_expected_references_and_stops_listening_when_useless() {
        let cues = asr_script(&mut KotlinRandom::new(12), 30);
        let recognised = Arc::new(AtomicUsize::new(0));
        let engine = AsrSyncEngine::new(Arc::new(SpeechTimeline::new()), |_| {}, |_| {}, || {});
        let counter = recognised.clone();
        engine.set_recognizer(Some(Arc::new(move |_| {
            counter.fetch_add(1, Ordering::Relaxed);
            Ok(Vec::new())
        })));
        engine.start_session(SubtitleSpeechTrack::from_cues(&cues), Vec::new());
        engine.offer_segment(100, segment_for(100), false);
        thread::sleep(Duration::from_millis(300));
        assert_eq!(recognised.load(Ordering::Relaxed), 0);
        engine.expect_references(60_000);
        wait_until(5_000, || recognised.load(Ordering::Relaxed) >= 1);
        assert_eq!(recognised.load(Ordering::Relaxed), 1);
        engine.add_reference(ReferenceSubtitle::new("en", &cues, None));
        engine.set_listening(false);
        engine.offer_segment(200, segment_for(200), false);
        thread::sleep(Duration::from_millis(300));
        assert_eq!(recognised.load(Ordering::Relaxed), 1);
        engine.set_listening(true);
        engine.offer_segment(300, segment_for(300), false);
        wait_until(5_000, || recognised.load(Ordering::Relaxed) >= 2);
        engine.release();
        assert_eq!(recognised.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn words_heard_before_the_reference_arrives_lock_once_it_does() {
        let english = asr_script(&mut KotlinRandom::new(31), 250);
        let translation: Vec<(i64, i64, String)> = english
            .iter()
            .map(|(a, b, _)| (a + 2_000, b + 2_000, "linie".to_string()))
            .collect();
        let target = SubtitleSpeechTrack::from_cues(&translation);
        let bridge =
            SubtitleBridge::align(&target, &SubtitleSpeechTrack::from_cues(&english)).expect("bridge");
        let locks = Arc::new(Mutex::new(Vec::<AsrLock>::new()));
        let engine = engine_with_locks(speech_timeline(&english, None), locks.clone());
        engine.start_session(target, Vec::new());
        engine.expect_references(60_000);
        let heard_lines: Vec<usize> = english
            .iter()
            .enumerate()
            .filter(|(_, (start, _, _))| {
                let sec = *start / 1_000;
                (30..=150).contains(&sec) || (500..=700).contains(&sec)
            })
            .map(|(line, _)| line)
            .collect();
        for line in &heard_lines {
            engine.offer_segment(
                (english[*line].0 as f64 / FRAME_DURATION_MS) as i32,
                segment_for(*line as i32),
                true,
            );
        }
        let recognised = Arc::new(AtomicUsize::new(0));
        let counter = recognised.clone();
        let media = Arc::new(english.clone());
        let random = Arc::new(Mutex::new(KotlinRandom::new(0)));
        let base_recognizer = recognizer_for(media, random, false);
        engine.set_recognizer(Some(Arc::new(move |samples: &[f32]| {
            counter.fetch_add(1, Ordering::Relaxed);
            base_recognizer(samples)
        })));
        wait_until(30_000, || recognised.load(Ordering::Relaxed) >= heard_lines.len());
        assert_eq!(recognised.load(Ordering::Relaxed), heard_lines.len());
        assert!(locks.lock().unwrap().is_empty());
        let heard = engine.heard_word_count();
        engine.add_reference(ReferenceSubtitle::new("en", &english, Some(bridge)));
        wait_until(10_000, || locks.lock().unwrap().iter().any(|lock| lock.is_final));
        engine.release();
        let locks = locks.lock().unwrap();
        let final_lock = locks
            .iter()
            .rev()
            .find(|lock| lock.is_final)
            .expect("no lock from words heard earlier");
        assert_eq!(recognised.load(Ordering::Relaxed), heard_lines.len());
        assert!(heard > 100);
        assert!((final_lock.segments[0].shift_ms + 2_000.0).abs() < 300.0);
    }

    #[test]
    fn recognition_stops_when_expected_references_never_arrive() {
        let recognised = Arc::new(AtomicUsize::new(0));
        let engine = AsrSyncEngine::new(Arc::new(SpeechTimeline::new()), |_| {}, |_| {}, || {});
        let counter = recognised.clone();
        // Frame 60 parks the worker until the test releases it; any other frame counts.
        let (entered_tx, entered_rx) = std::sync::mpsc::channel::<()>();
        let (gate_tx, gate_rx) = std::sync::mpsc::channel::<()>();
        let gate_rx = Mutex::new(gate_rx);
        engine.set_recognizer(Some(Arc::new(move |samples: &[f32]| {
            if samples.first() == Some(&60.0) {
                let _ = entered_tx.send(());
                let _ = gate_rx.lock().unwrap().recv_timeout(Duration::from_secs(5));
            } else {
                counter.fetch_add(1, Ordering::Relaxed);
            }
            Ok(Vec::new())
        })));
        engine.start_session(
            SubtitleSpeechTrack::from_cues(&asr_script(&mut KotlinRandom::new(13), 30)),
            Vec::new(),
        );
        engine.expect_references(200);
        thread::sleep(Duration::from_millis(400));
        engine.offer_segment(100, segment_for(100), false);
        thread::sleep(Duration::from_millis(300));
        assert_eq!(recognised.load(Ordering::Relaxed), 0);
        // Every reference finished without a match: expectation withdrawn at once. The worker
        // wakes on the 60 s expectation and takes the nearest segment (60); the expectation is
        // withdrawn while it recognises that one, so the queued speech is not recognised after.
        engine.offer_segment(60, segment_for(60), false);
        engine.expect_references(60_000);
        entered_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("the worker woke on the expectation");
        engine.expect_references(0);
        gate_tx.send(()).unwrap();
        engine.offer_segment(200, segment_for(200), false);
        thread::sleep(Duration::from_millis(300));
        engine.release();
        assert_eq!(recognised.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn sampled_speech_is_recognised_first_across_places() {
        let order = Arc::new(Mutex::new(Vec::<i32>::new()));
        let engine = AsrSyncEngine::new(Arc::new(SpeechTimeline::new()), |_| {}, |_| {}, || {});
        let cues = asr_script(&mut KotlinRandom::new(6), 30);
        engine.start_session(
            SubtitleSpeechTrack::from_cues(&cues),
            vec![ReferenceSubtitle::new("en", &cues, None)],
        );
        engine.on_playhead(0);
        for frame in [100, 200, 300] {
            engine.offer_segment(frame, segment_for(frame), false);
        }
        for frame in [56_000, 56_100, 112_000] {
            engine.offer_segment(frame, segment_for(frame), true);
        }
        let out = order.clone();
        engine.set_recognizer(Some(Arc::new(move |samples: &[f32]| {
            out.lock().unwrap().push(samples[0] as i32);
            Ok(Vec::new())
        })));
        wait_until(5_000, || order.lock().unwrap().len() >= 6);
        engine.release();
        assert_eq!(
            *order.lock().unwrap(),
            vec![56_000, 112_000, 56_100, 100, 200, 300]
        );
    }

    fn lock_across_frame_rates(video_matches_english: bool, heard_ms: Option<i64>) -> Vec<AsrLock> {
        let rate = 25.0 / 23.976;
        let media = asr_script(&mut KotlinRandom::new(7), 160);
        let at25 = |cues: &[(i64, i64, String)]| -> Vec<(i64, i64, String)> {
            cues.iter()
                .map(|(a, b, t)| ((*a as f64 / rate) as i64, (*b as f64 / rate) as i64, t.clone()))
                .collect()
        };
        let english = if video_matches_english {
            media.clone()
        } else {
            at25(&media)
        };
        let translated_base = if video_matches_english {
            at25(&media)
        } else {
            media.clone()
        };
        let translated: Vec<(i64, i64, String)> = translated_base
            .iter()
            .map(|(a, b, _)| (*a, *b, "linie tradusa".to_string()))
            .collect();
        let target = SubtitleSpeechTrack::from_cues(&translated);
        let bridge =
            SubtitleBridge::align(&target, &SubtitleSpeechTrack::from_cues(&english)).expect("bridge");
        let locks = Arc::new(Mutex::new(Vec::<AsrLock>::new()));
        let timeline = speech_timeline(&media, heard_ms);
        let engine = engine_with_locks(timeline, locks.clone());
        engine.start_session(target, vec![ReferenceSubtitle::new("en", &english, Some(bridge))]);
        for (line, (start, _, _)) in media.iter().take(12).enumerate() {
            engine.offer_segment(
                (*start as f64 / FRAME_DURATION_MS) as i32,
                segment_for(line as i32),
                false,
            );
        }
        let recognised = Arc::new(AtomicUsize::new(0));
        let counter = recognised.clone();
        let media_arc = Arc::new(media.clone());
        let random = Arc::new(Mutex::new(KotlinRandom::new(8)));
        let base = recognizer_for(media_arc, random, true);
        engine.set_recognizer(Some(Arc::new(move |samples: &[f32]| {
            counter.fetch_add(1, Ordering::Relaxed);
            base(samples)
        })));
        wait_until(60_000, || recognised.load(Ordering::Relaxed) >= 12);
        let mut settled = locks.lock().unwrap().len();
        loop {
            thread::sleep(Duration::from_millis(1_000));
            let now = locks.lock().unwrap().len();
            let stable = now == settled;
            settled = now;
            if stable {
                break;
            }
        }
        engine.release();
        locks.lock().unwrap().clone()
    }

    #[test]
    fn english_reference_at_another_frame_rate_does_not_skew_the_lock() {
        let locks = lock_across_frame_rates(false, None);
        let lock = locks.last().expect("lock");
        assert!((lock.scale - 1.0).abs() < 0.002, "lock {lock:?}");
        assert!(lock.shift_ms.abs() < 150.0, "lock {lock:?}");
        assert!(
            !lock.is_final,
            "a rate chosen from a few lines stays open: {lock:?}"
        );
    }

    #[test]
    fn translation_at_another_frame_rate_is_corrected() {
        let locks = lock_across_frame_rates(true, None);
        let lock = locks.last().expect("lock");
        assert!((lock.scale - 25.0 / 23.976).abs() < 0.002, "lock {lock:?}");
    }

    fn locks_from_heard_words(
        media: &[(i64, i64, String)],
        target: SubtitleSpeechTrack,
        references: Vec<ReferenceSubtitle>,
        heard_sec: &[(i64, i64)],
        timeline: Arc<SpeechTimeline>,
        random_seed: u64,
    ) -> Vec<AsrLock> {
        let locks = Arc::new(Mutex::new(Vec::<AsrLock>::new()));
        let engine = engine_with_locks(timeline, locks.clone());
        engine.start_session(target, references);
        let heard_lines: Vec<usize> = media
            .iter()
            .enumerate()
            .filter(|(_, (start, _, _))| {
                let sec = *start / 1_000;
                heard_sec.iter().any(|(from, to)| (*from..=*to).contains(&sec))
            })
            .map(|(line, _)| line)
            .collect();
        for line in &heard_lines {
            engine.offer_segment(
                (media[*line].0 as f64 / FRAME_DURATION_MS) as i32,
                segment_for(*line as i32),
                true,
            );
        }
        let recognised = Arc::new(AtomicUsize::new(0));
        let counter = recognised.clone();
        let media_arc = Arc::new(media.to_vec());
        let random = Arc::new(Mutex::new(KotlinRandom::new(random_seed as i64)));
        let base = recognizer_for(media_arc, random, true);
        engine.set_recognizer(Some(Arc::new(move |samples: &[f32]| {
            counter.fetch_add(1, Ordering::Relaxed);
            base(samples)
        })));
        wait_until(60_000, || recognised.load(Ordering::Relaxed) >= heard_lines.len());
        thread::sleep(Duration::from_millis(1_500));
        engine.release();
        locks.lock().unwrap().clone()
    }

    #[test]
    fn scene_added_by_the_release_becomes_a_step() {
        let subtitle = asr_script(&mut KotlinRandom::new(9), 250);
        let media: Vec<(i64, i64, String)> = subtitle
            .iter()
            .map(|(a, b, t)| {
                let shift = if *a < 300_000 { 1_500 } else { 3_900 };
                (a + shift, b + shift, t.clone())
            })
            .collect();
        let translation: Vec<(i64, i64, String)> = subtitle
            .iter()
            .map(|(a, b, _)| (*a, *b, "linie".to_string()))
            .collect();
        let target = SubtitleSpeechTrack::from_cues(&translation);
        let bridge =
            SubtitleBridge::align(&target, &SubtitleSpeechTrack::from_cues(&subtitle)).expect("bridge");
        let locks = locks_from_heard_words(
            &media,
            target,
            vec![ReferenceSubtitle::new("en", &subtitle, Some(bridge))],
            &[(30, 150), (500, 700), (900, 1_000)],
            speech_timeline(&media, None),
            10,
        );
        let lock = locks.last().expect("lock");
        assert!(lock.is_final, "lock {lock:?}");
        assert_eq!(lock.segments.len(), 2, "segments {:?}", lock.segments);
        let (before, after) = (&lock.segments[0], &lock.segments[1]);
        assert!((before.shift_ms - 1_500.0).abs() < 150.0, "before {before:?}");
        assert!((after.shift_ms - 3_900.0).abs() < 150.0, "after {after:?}");
        assert!(
            (after.from_media_ms - 301_500).abs() < 20_000,
            "step at {}",
            after.from_media_ms
        );
        assert_eq!(before.scale, 1.0);
    }

    #[test]
    fn translation_with_a_scene_the_reference_lacks_becomes_a_step() {
        let english = asr_script(&mut KotlinRandom::new(11), 250);
        let translation: Vec<(i64, i64, String)> = english
            .iter()
            .map(|(a, b, _)| {
                let extra = if *a < 300_000 { 0 } else { 30_000 };
                (a + extra, b + extra, "linie".to_string())
            })
            .collect();
        let target = SubtitleSpeechTrack::from_cues(&translation);
        let bridge =
            SubtitleBridge::align(&target, &SubtitleSpeechTrack::from_cues(&english)).expect("bridge");
        let locks = locks_from_heard_words(
            &english,
            target,
            vec![ReferenceSubtitle::new("en", &english, Some(bridge))],
            &[(30, 150), (500, 700), (900, 1_000)],
            speech_timeline(&english, None),
            13,
        );
        let lock = locks.last().expect("lock");
        assert!(lock.is_final, "lock {lock:?}");
        assert_eq!(lock.segments.len(), 2, "segments {:?}", lock.segments);
        let (before, after) = (&lock.segments[0], &lock.segments[1]);
        assert!(before.shift_ms.abs() < 150.0, "before {before:?}");
        assert!((after.shift_ms + 30_000.0).abs() < 150.0, "after {after:?}");
        assert!(
            (after.from_media_ms - 300_000).abs() < 20_000,
            "step at {}",
            after.from_media_ms
        );
    }

    #[test]
    fn translation_offset_where_the_words_are_heard_wins() {
        let english = asr_script(&mut KotlinRandom::new(12), 250);
        let translation: Vec<(i64, i64, String)> = english
            .iter()
            .map(|(a, b, _)| {
                let extra = if *a < 780_000 { 0 } else { 30_000 };
                (a + extra, b + extra, "linie".to_string())
            })
            .collect();
        let target = SubtitleSpeechTrack::from_cues(&translation);
        let bridge =
            SubtitleBridge::align(&target, &SubtitleSpeechTrack::from_cues(&english)).expect("bridge");
        assert!(bridge.shift_sec.abs() < 1.0, "bridge {bridge:?}");
        let locks = locks_from_heard_words(
            &english,
            target,
            vec![ReferenceSubtitle::new("en", &english, Some(bridge))],
            &[(830, 1_050)],
            speech_timeline(&english, None),
            13,
        );
        let lock = locks.last().expect("lock");
        let delay_ms = lock.segments.last().expect("last").shift_ms;
        assert!((delay_ms + 30_000.0).abs() < 150.0, "lock {lock:?}");
    }

    #[test]
    fn ambiguous_bridge_is_not_confirmed_without_corroboration() {
        let english = asr_script(&mut KotlinRandom::new(21), 250);
        let translation: Vec<(i64, i64, String)> = english
            .iter()
            .map(|(a, b, _)| (*a, *b, "linie".to_string()))
            .collect();
        let target = SubtitleSpeechTrack::from_cues(&translation);
        let wrong_bridge = BridgeFit {
            scale: 1.0,
            shift_sec: 2.0,
            peak: 0.6,
            prominence: 0.2,
        };
        let locks = locks_from_heard_words(
            &english,
            target,
            vec![ReferenceSubtitle::new("en", &english, Some(wrong_bridge))],
            &[(30, 150), (500, 700)],
            Arc::new(SpeechTimeline::new()),
            23,
        );
        assert!(!locks.is_empty(), "no estimate at all");
        assert!(
            locks.iter().all(|lock| !lock.is_final),
            "confirmed through an uncorroborated bridge: {locks:?}"
        );
    }

    #[test]
    fn bridges_of_two_references_that_agree_confirm() {
        let english = asr_script(&mut KotlinRandom::new(22), 250);
        let later: Vec<(i64, i64, String)> = english
            .iter()
            .map(|(a, b, t)| (a + 5_000, b + 5_000, t.clone()))
            .collect();
        let translation: Vec<(i64, i64, String)> = english
            .iter()
            .map(|(a, b, _)| (*a, *b, "linie".to_string()))
            .collect();
        let target = SubtitleSpeechTrack::from_cues(&translation);
        let references: Vec<ReferenceSubtitle> = [&english, &later]
            .iter()
            .enumerate()
            .map(|(index, cues)| {
                let bridge =
                    SubtitleBridge::align(&target, &SubtitleSpeechTrack::from_cues(cues)).expect("bridge");
                ReferenceSubtitle::new(format!("en{index}"), cues, Some(bridge))
            })
            .collect();
        let locks = locks_from_heard_words(
            &english,
            target,
            references,
            &[(30, 150), (500, 700)],
            Arc::new(SpeechTimeline::new()),
            23,
        );
        let final_lock = locks
            .iter()
            .rev()
            .find(|lock| lock.is_final)
            .expect("not confirmed");
        assert!(
            final_lock.segments[0].shift_ms.abs() < 300.0,
            "lock {final_lock:?}"
        );
    }

    #[test]
    fn little_heard_audio_never_stretches() {
        let locks = lock_across_frame_rates(true, Some(70_000));
        assert!(
            locks.iter().all(|lock| (lock.scale - 1.0).abs() < 0.002),
            "stretched on little evidence: {locks:?}"
        );
        assert!(locks.is_empty(), "guessed a rate on little evidence: {locks:?}");
    }

    fn rate_script(seed: u64, until_ms: i64) -> Vec<(i64, i64, String)> {
        let syllables = ["ka", "lo", "mi", "ra", "te", "su", "no", "vi", "pe", "do"];
        let vocabulary: Vec<String> = (0..1_000)
            .map(|index| {
                format!(
                    "{}{}{}",
                    syllables[index % 10],
                    syllables[(index / 10) % 10],
                    syllables[(index / 100) % 10]
                )
            })
            .collect();
        let mut random = KotlinRandom::new(seed as i64);
        let mut out = Vec::new();
        let mut t = 20_000i64;
        while t < until_ms {
            let count = 3 + random.next_int_bound(5);
            let words: Vec<&str> = (0..count)
                .map(|_| vocabulary[random.next_int_bound(vocabulary.len() as i32) as usize].as_str())
                .collect();
            let length = 1_200 + random.next_long_bound(2_500);
            out.push((t, t + length, words.join(" ")));
            t += length + 500 + random.next_long_bound(3_000);
        }
        out
    }

    fn clean_speech(cues: &[(i64, i64, String)]) -> Arc<SpeechTimeline> {
        let timeline = SpeechTimeline::new();
        let max_end = cues.iter().map(|(_, end, _)| *end).max().unwrap_or(0);
        let frames = ((max_end + 30_000) as f64 / FRAME_DURATION_MS) as usize;
        let mut speaking = vec![false; frames];
        for (start, end, _) in cues {
            let from = ((*start as f64 + SubtitleAudioAligner::DETECTOR_BIAS_MS) / FRAME_DURATION_MS) as i64;
            let to = ((*end as f64 + SubtitleAudioAligner::DETECTOR_BIAS_MS) / FRAME_DURATION_MS) as i64;
            let from = from.clamp(0, frames as i64) as usize;
            let to = to.clamp(0, frames as i64) as usize;
            for slot in &mut speaking[from..to] {
                *slot = true;
            }
        }
        for (frame, is_speaking) in speaking.iter().enumerate() {
            timeline.record(frame as i64, if *is_speaking { 0.9 } else { 0.05 });
        }
        Arc::new(timeline)
    }

    fn rate_lock(
        cues: &[(i64, i64, String)],
        to_media: &dyn Fn(f64) -> f64,
        near_sec: (i64, i64),
        spots_sec: &[(i64, i64)],
        seed: u64,
    ) -> AsrLock {
        let media: Vec<(i64, i64, String)> = cues
            .iter()
            .map(|(a, b, t)| {
                (
                    (to_media(*a as f64 / 1_000.0) * 1_000.0) as i64,
                    (to_media(*b as f64 / 1_000.0) * 1_000.0) as i64,
                    t.clone(),
                )
            })
            .collect();
        let locks = Arc::new(Mutex::new(Vec::<AsrLock>::new()));
        let engine = engine_with_locks(clean_speech(&media), locks.clone());
        engine.start_session(
            SubtitleSpeechTrack::from_cues(cues),
            vec![ReferenceSubtitle::new("en", cues, None)],
        );
        let offer = |range: (i64, i64), spread: bool| -> usize {
            let lines: Vec<usize> = media
                .iter()
                .enumerate()
                .filter(|(_, (start, _, _))| {
                    let sec = *start / 1_000;
                    (range.0..=range.1).contains(&sec)
                })
                .map(|(line, _)| line)
                .collect();
            for line in &lines {
                engine.offer_segment(
                    (media[*line].0 as f64 / FRAME_DURATION_MS) as i32,
                    segment_for(*line as i32),
                    spread,
                );
            }
            lines.len()
        };
        let mut expected = 0;
        for range in spots_sec {
            expected += offer(*range, true);
        }
        expected += offer(near_sec, false);
        let recognised = Arc::new(AtomicUsize::new(0));
        let counter = recognised.clone();
        let random = Arc::new(Mutex::new(KotlinRandom::new(seed as i64)));
        let media_arc = Arc::new(media.clone());
        engine.on_playhead(near_sec.0 * 1_000);
        engine.set_recognizer(Some(Arc::new(move |samples: &[f32]| {
            counter.fetch_add(1, Ordering::Relaxed);
            let line = samples[0] as usize;
            let (start, end, text) = &media_arc[line];
            let segment_start_sec =
                (((*start as f64 / FRAME_DURATION_MS) as i64) as f64 * FRAME_DURATION_MS) / 1_000.0;
            let words: Vec<&str> = text.split(' ').collect();
            let mut random = random.lock().unwrap();
            let mut out = Vec::new();
            for (k, word) in words.iter().enumerate() {
                if random.next_float() < 0.3 {
                    continue;
                }
                let base = (*start as f64 + (*end - *start) as f64 * k as f64 / words.len() as f64) / 1_000.0
                    + random.next_double_range(-0.1, 0.1)
                    - segment_start_sec;
                out.push((base, (*word).to_string()));
            }
            Ok(out)
        })));
        wait_until(60_000, || recognised.load(Ordering::Relaxed) >= expected);
        thread::sleep(Duration::from_millis(1_500));
        engine.release();
        locks.lock().unwrap().last().cloned().expect("lock")
    }

    fn shown(lock: &AsrLock, sub_sec: f64) -> f64 {
        let mut result = f64::NAN;
        for segment in &lock.segments {
            let t = sub_sec * segment.scale + segment.shift_ms / 1_000.0;
            if t * 1_000.0 >= segment.from_media_ms as f64 {
                result = t;
            }
        }
        if result.is_nan() {
            sub_sec * lock.segments[0].scale + lock.segments[0].shift_ms / 1_000.0
        } else {
            result
        }
    }

    fn assert_placed_right(lock: &AsrLock, to_media: &dyn Fn(f64) -> f64, sub_secs: &[f64]) {
        for sub in sub_secs {
            let error = shown(lock, *sub) - to_media(*sub);
            assert!(
                error.abs() < 1.0,
                "line at {sub}s shown {error:.1}s off; lock {lock:?}"
            );
        }
    }

    const RATE_SPOTS: &[(i64, i64)] = &[(770, 778), (2_190, 2_198), (2_610, 2_618), (3_590, 3_598)];

    #[test]
    fn rate_with_a_step_near_the_start_is_placed_right_everywhere() {
        let cues = rate_script(21, 5_100_000);
        let to_media = |s: f64| {
            if s < 200.0 {
                0.95904 * s - 3.3
            } else {
                0.95904 * s + 13.8
            }
        };
        let lock = rate_lock(&cues, &to_media, (0, 120), RATE_SPOTS, 3);
        assert_placed_right(
            &lock,
            &to_media,
            &[60.0, 90.0, 800.0, 1_500.0, 2_300.0, 3_700.0, 4_500.0],
        );
    }

    #[test]
    fn rate_with_a_step_is_found_from_a_short_opening_too() {
        let cues = rate_script(25, 5_100_000);
        let to_media = |s: f64| {
            if s < 200.0 {
                0.95904 * s - 3.3
            } else {
                0.95904 * s + 13.8
            }
        };
        let lock = rate_lock(&cues, &to_media, (0, 70), RATE_SPOTS, 7);
        assert_placed_right(&lock, &to_media, &[800.0, 1_500.0, 2_300.0, 3_700.0, 4_500.0]);
    }

    #[test]
    fn plain_rate_is_placed_right_everywhere() {
        let cues = rate_script(22, 5_100_000);
        let to_media = |s: f64| 0.95904 * s + 5.0;
        let lock = rate_lock(&cues, &to_media, (0, 120), RATE_SPOTS, 4);
        assert_placed_right(&lock, &to_media, &[60.0, 800.0, 2_300.0, 3_700.0, 4_500.0]);
    }

    #[test]
    fn normal_rate_with_many_words_near_the_start_stays_normal() {
        let cues = rate_script(23, 5_100_000);
        let to_media = |s: f64| s - 2.5;
        let lock = rate_lock(&cues, &to_media, (0, 120), RATE_SPOTS, 5);
        assert_placed_right(&lock, &to_media, &[60.0, 800.0, 2_300.0, 3_700.0, 4_500.0]);
    }

    #[test]
    fn step_without_rate_is_placed_right() {
        let cues = rate_script(24, 5_100_000);
        let to_media = |s: f64| if s < 1_800.0 { s + 1.0 } else { s + 25.0 };
        let spots = [(770, 800), (2_190, 2_220), (2_610, 2_640), (3_590, 3_620)];
        let lock = rate_lock(&cues, &to_media, (0, 120), &spots, 6);
        assert_placed_right(&lock, &to_media, &[60.0, 800.0, 2_300.0, 3_700.0]);
    }

    #[test]
    fn idle_worker_never_misses_offered_segments() {
        let cues = asr_script(&mut KotlinRandom::new(14), 30);
        let recognised = Arc::new(AtomicUsize::new(0));
        let engine = AsrSyncEngine::new(Arc::new(SpeechTimeline::new()), |_| {}, |_| {}, || {});
        engine.start_session(
            SubtitleSpeechTrack::from_cues(&cues),
            vec![ReferenceSubtitle::new("en", &cues, None)],
        );
        let counter = recognised.clone();
        engine.set_recognizer(Some(Arc::new(move |_| {
            counter.fetch_add(1, Ordering::Relaxed);
            Ok(Vec::new())
        })));
        // Let the worker go idle between offers: a wake sent in the check/wait gap must stay
        // pending (CONFLATED channel semantics), not be lost.
        thread::sleep(Duration::from_millis(50));
        for index in 0..25 {
            engine.offer_segment(100 + index * 20, segment_for(index), false);
            let expected = index as usize + 1;
            wait_until(2_000, || recognised.load(Ordering::Relaxed) >= expected);
            assert_eq!(recognised.load(Ordering::Relaxed), expected);
            thread::sleep(Duration::from_millis(20));
        }
        engine.release();
        assert_eq!(recognised.load(Ordering::Relaxed), 25);
    }

    #[test]
    fn failed_worker_spawn_resets_and_retries_on_next_segment() {
        let engine = AsrSyncEngine::new(Arc::new(SpeechTimeline::new()), |_| {}, |_| {}, || {});
        FAIL_NEXT_WORKER_SPAWN.store(true, Ordering::SeqCst);
        engine.offer_segment(100, segment_for(0), false);
        assert!(!lock_state(&engine.inner).worker_started);
        engine.offer_segment(120, segment_for(1), false);
        assert!(lock_state(&engine.inner).worker_started);
        engine.release();
    }
}
