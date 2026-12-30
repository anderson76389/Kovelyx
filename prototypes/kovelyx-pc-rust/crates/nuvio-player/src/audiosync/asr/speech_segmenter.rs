//! Cuts analysed 16 kHz audio into speech segments from Silero probabilities
//! (`SpeechSegmenter.kt`).

use std::collections::VecDeque;
use std::sync::Mutex;

use crate::audiosync::analyzer::ChunkListener;
use crate::audiosync::silero::CHUNK_SAMPLES;

const SPEECH_THRESHOLD: f32 = 0.5;
const PREROLL_FRAMES: usize = 3;
const TAIL_FRAMES: i32 = 4;
const HANGOVER_FRAMES: i32 = 8;
const MIN_SPEECH_FRAMES: i32 = 6;
/// 12 s.
const MAX_SEGMENT_FRAMES: usize = 375;

struct State {
    preroll: VecDeque<Vec<f32>>,
    buffer: Vec<f32>,
    buffer_frames: usize,
    in_speech: bool,
    start_frame: i32,
    last_speech_frame: i32,
    expected_frame: i32,
}

type SegmentCallback = Box<dyn Fn(i32, &[f32]) + Send + Sync>;

pub struct SpeechSegmenter {
    chunk: usize,
    on_segment: SegmentCallback,
    state: Mutex<State>,
}

impl SpeechSegmenter {
    pub fn new(on_segment: impl Fn(i32, &[f32]) + Send + Sync + 'static) -> Self {
        Self {
            chunk: CHUNK_SAMPLES,
            on_segment: Box::new(on_segment),
            state: Mutex::new(State {
                preroll: VecDeque::new(),
                buffer: Vec::new(),
                buffer_frames: 0,
                in_speech: false,
                start_frame: 0,
                last_speech_frame: 0,
                expected_frame: i32::MIN,
            }),
        }
    }

    pub fn on_chunk(&self, frame: usize, chunk: &[f32], probability: f32) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        self.on_chunk_locked(&mut state, frame as i32, chunk, probability);
    }

    pub fn on_reset(&self) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        self.flush_pending(&mut state);
    }

    pub fn flush(&self) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        self.flush_pending(&mut state);
    }

    fn on_chunk_locked(&self, state: &mut State, frame: i32, chunk: &[f32], probability: f32) {
        if frame != state.expected_frame {
            self.flush_pending(state);
        }
        state.expected_frame = frame.saturating_add(1);
        let speech = probability >= SPEECH_THRESHOLD;
        if !state.in_speech {
            if speech {
                state.in_speech = true;
                state.start_frame = frame - state.preroll.len() as i32;
                state.last_speech_frame = frame;
                state.buffer_frames = 0;
                let preroll: Vec<Vec<f32>> = state.preroll.drain(..).collect();
                for samples in &preroll {
                    self.append(state, samples);
                }
                self.append(state, chunk);
            } else {
                state.preroll.push_back(chunk.to_vec());
                if state.preroll.len() > PREROLL_FRAMES {
                    state.preroll.pop_front();
                }
            }
            return;
        }
        self.append(state, chunk);
        if speech {
            state.last_speech_frame = frame;
        }
        if frame - state.last_speech_frame > HANGOVER_FRAMES || state.buffer_frames >= MAX_SEGMENT_FRAMES {
            self.finish(state);
        }
    }

    fn flush_pending(&self, state: &mut State) {
        if state.in_speech {
            self.finish(state);
        }
        self.discard(state);
    }

    fn finish(&self, state: &mut State) {
        let keep_frames = (state.last_speech_frame - state.start_frame + 1 + TAIL_FRAMES)
            .min(state.buffer_frames as i32)
            .max(0) as usize;
        let speech_frames = state.last_speech_frame - state.start_frame + 1 - PREROLL_FRAMES as i32;
        if speech_frames >= MIN_SPEECH_FRAMES {
            let end = keep_frames * self.chunk;
            (self.on_segment)(state.start_frame, &state.buffer[..end.min(state.buffer.len())]);
        }
        state.in_speech = false;
        state.buffer_frames = 0;
        state.preroll.clear();
    }

    fn discard(&self, state: &mut State) {
        state.in_speech = false;
        state.buffer_frames = 0;
        state.preroll.clear();
        state.expected_frame = i32::MIN;
    }

    fn append(&self, state: &mut State, samples: &[f32]) {
        let required = (state.buffer_frames + 1) * self.chunk;
        if state.buffer.len() < required {
            let new_len = required.max(state.buffer.len() * 2);
            state.buffer.resize(new_len, 0.0);
        }
        let start = state.buffer_frames * self.chunk;
        state.buffer[start..start + self.chunk].copy_from_slice(&samples[..self.chunk]);
        state.buffer_frames += 1;
    }
}

impl ChunkListener for SpeechSegmenter {
    fn on_chunk(&self, frame: usize, chunk: &[f32], probability: f32) {
        SpeechSegmenter::on_chunk(self, frame, chunk, probability);
    }

    fn on_reset(&self) {
        SpeechSegmenter::on_reset(self);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    fn feed(segmenter: &SpeechSegmenter, from: i32, count: i32, probability: f32) {
        let chunk = vec![0.0f32; CHUNK_SAMPLES];
        for frame in from..from + count {
            segmenter.on_chunk(frame as usize, &chunk, probability);
        }
    }

    #[test]
    fn speech_cut_off_by_the_end_of_a_sampled_spot_is_kept() {
        let segments = Arc::new(Mutex::new(Vec::<(i32, usize)>::new()));
        let out = segments.clone();
        let segmenter = SpeechSegmenter::new(move |start, samples| {
            out.lock().unwrap().push((start, samples.len() / CHUNK_SAMPLES));
        });
        feed(&segmenter, 0, 5, 0.1);
        feed(&segmenter, 5, 40, 0.9);
        feed(&segmenter, 10_000, 5, 0.1);
        assert_eq!(*segments.lock().unwrap(), vec![(2, 43)]);
    }

    #[test]
    fn speech_running_when_sampling_ends_is_kept_and_too_little_is_not() {
        let segments = Arc::new(Mutex::new(Vec::<i32>::new()));
        let out = segments.clone();
        let segmenter = SpeechSegmenter::new(move |start, _| {
            out.lock().unwrap().push(start);
        });
        feed(&segmenter, 0, 3, 0.1);
        feed(&segmenter, 3, 30, 0.9);
        segmenter.flush();
        feed(&segmenter, 500, 3, 0.1);
        feed(&segmenter, 503, 2, 0.9);
        segmenter.on_reset();
        segmenter.flush();
        assert_eq!(*segments.lock().unwrap(), vec![0]);
    }
}
