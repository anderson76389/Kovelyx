//! Streaming front-end: mono PCM at any rate -> 16 kHz -> 32 ms chunks aligned to the media
//! timeline -> Silero VAD -> `SpeechTimeline` (`SpeechAnalyzer.kt`).

use std::sync::{Arc, Mutex};

use super::silero::{CHUNK_SAMPLES, SileroVad, load_weights};
use super::timeline::{FRAME_DURATION_US, SpeechTimeline};

const CONTINUITY_TOLERANCE_US: i64 = 40_000;
const WARMUP_CHUNKS: i32 = 4;
const SAMPLE_RATE: i32 = 16_000;

pub trait ChunkListener: Send + Sync {
    fn on_chunk(&self, frame: usize, chunk: &[f32], probability: f32);
    /// Audio continuity was lost (seek, dropped input); partial state must be discarded.
    fn on_reset(&self);
}

pub struct SpeechAnalyzer {
    vad: SileroVad,
    timeline: Arc<SpeechTimeline>,
    chunk_listener: Mutex<Option<Arc<dyn ChunkListener>>>,
    source_rate: i32,
    kernel: Option<ResampleKernel>,
    history: Vec<f32>,
    history_length: usize,
    history_start: i64,
    run_start_time_us: i64,
    received_samples: i64,
    next_output_position: f64,
    output_step: f64,
    chunk: [f32; CHUNK_SAMPLES],
    chunk_fill: usize,
    next_frame: usize,
    warmup_chunks: i32,
    running: bool,
    starts: u64,
    last_start_reason: String,
}

impl SpeechAnalyzer {
    pub fn new(timeline: Arc<SpeechTimeline>) -> Self {
        Self {
            vad: SileroVad::new(load_weights()),
            timeline,
            chunk_listener: Mutex::new(None),
            source_rate: 0,
            kernel: None,
            history: Vec::new(),
            history_length: 0,
            history_start: 0,
            run_start_time_us: 0,
            received_samples: 0,
            next_output_position: 0.0,
            output_step: 1.0,
            chunk: [0.0; CHUNK_SAMPLES],
            chunk_fill: 0,
            next_frame: 0,
            warmup_chunks: 0,
            running: false,
            starts: 0,
            last_start_reason: "not started".into(),
        }
    }

    pub fn set_chunk_listener(&self, listener: Option<Arc<dyn ChunkListener>>) {
        *self.chunk_listener.lock().unwrap_or_else(|e| e.into_inner()) = listener;
    }

    pub fn starts(&self) -> u64 {
        self.starts
    }

    pub fn last_start_reason(&self) -> &str {
        &self.last_start_reason
    }

    fn emit_reset(&self) {
        if let Some(listener) = self
            .chunk_listener
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
        {
            listener.on_reset();
        }
    }

    pub fn reset(&mut self) {
        self.running = false;
        self.chunk_fill = 0;
        self.history_length = 0;
        self.vad.reset();
        self.emit_reset();
    }

    /// Feeds `count` mono samples starting at media time `time_us`.
    pub fn accept(&mut self, samples: &[f32], count: usize, sample_rate: i32, time_us: i64) {
        if count == 0 || sample_rate <= 0 {
            return;
        }
        let delta_us = if self.running {
            time_us - self.expected_next_time_us()
        } else {
            0
        };
        let reason = if !self.running {
            Some("initial or reset".to_string())
        } else if sample_rate != self.source_rate {
            Some(format!("rate {}->{}", self.source_rate, sample_rate))
        } else if delta_us.abs() > CONTINUITY_TOLERANCE_US {
            Some(format!(
                "timestamp delta={delta_us}us block={count}@{sample_rate} timeUs={time_us}"
            ))
        } else {
            None
        };
        if let Some(reason) = reason {
            self.last_start_reason = reason;
            self.start(sample_rate, time_us);
        }
        self.append_history(samples, count);
        self.received_samples += count as i64;
        self.produce_output();
    }

    fn expected_next_time_us(&self) -> i64 {
        self.run_start_time_us + self.received_samples * 1_000_000 / i64::from(self.source_rate.max(1))
    }

    fn start(&mut self, sample_rate: i32, time_us: i64) {
        self.starts += 1;
        if sample_rate != self.source_rate || self.kernel.is_none() {
            self.source_rate = sample_rate;
            self.kernel = Some(ResampleKernel::create(sample_rate, SAMPLE_RATE));
        }
        self.running = true;
        self.vad.reset();
        self.emit_reset();
        self.chunk_fill = 0;
        self.history_length = 0;
        self.history_start = 0;
        self.received_samples = 0;
        self.run_start_time_us = time_us;
        self.output_step = f64::from(sample_rate) / f64::from(SAMPLE_RATE);
        let first_frame = (time_us + FRAME_DURATION_US - 1).div_euclid(FRAME_DURATION_US);
        self.next_frame = first_frame as usize;
        let first_output_time_us = first_frame * FRAME_DURATION_US;
        self.next_output_position =
            (first_output_time_us - time_us) as f64 * f64::from(sample_rate) / 1_000_000.0;
        self.warmup_chunks = WARMUP_CHUNKS;
    }

    fn append_history(&mut self, samples: &[f32], count: usize) {
        let required = self.history_length + count;
        if self.history.len() < required {
            let size = required.max(self.history.len() * 2).max(4_096);
            self.history.resize(size, 0.0);
        }
        self.history[self.history_length..self.history_length + count].copy_from_slice(&samples[..count]);
        self.history_length += count;
    }

    fn produce_output(&mut self) {
        let Some(kernel) = self.kernel.as_ref() else {
            return;
        };
        let available = self.history_start + self.history_length as i64;
        while self.next_output_position.floor() as i64 + (kernel.half_width as i64) < available {
            let sample = kernel.interpolate(
                &self.history,
                self.history_start,
                self.history_length,
                self.next_output_position,
            );
            self.next_output_position += self.output_step;
            self.chunk[self.chunk_fill] = sample;
            self.chunk_fill += 1;
            if self.chunk_fill == CHUNK_SAMPLES {
                self.chunk_fill = 0;
                let probability = self.vad.process(&self.chunk, 0);
                let frame = self.next_frame;
                self.next_frame += 1;
                if self.warmup_chunks > 0 {
                    self.warmup_chunks -= 1;
                } else {
                    self.timeline.record(frame as i64, probability);
                    if let Some(listener) = self
                        .chunk_listener
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .clone()
                    {
                        listener.on_chunk(frame, &self.chunk, probability);
                    }
                }
            }
        }
        let keep_from = self.next_output_position.floor() as i64 - kernel.half_width as i64 - 1;
        let drop = (keep_from - self.history_start).clamp(0, self.history_length as i64) as usize;
        if drop > 0 {
            self.history.copy_within(drop..self.history_length, 0);
            self.history_length -= drop;
            self.history_start += drop as i64;
        }
    }
}

#[derive(Clone)]
struct ResampleKernel {
    half_width: usize,
    bank: Vec<f32>,
}

impl ResampleKernel {
    fn interpolate(&self, history: &[f32], history_start: i64, history_length: usize, position: f64) -> f32 {
        if self.half_width == 0 {
            let index = position as i64 - history_start;
            return if index >= 0 && (index as usize) < history_length {
                history[index as usize]
            } else {
                0.0
            };
        }
        const PHASES: f64 = 64.0;
        let base = position.floor() as i64;
        let mut phase = ((position - base as f64) * PHASES + 0.5) as i32 as usize;
        let mut first = base - self.half_width as i64 + 1;
        if phase == 64 {
            phase = 0;
            first += 1;
        }
        let start = first - history_start;
        let taps = 2 * self.half_width;
        let offset = phase * taps;
        let mut acc = 0.0f32;
        if start >= 0 && (start as usize) + taps <= history_length {
            let start = start as usize;
            for k in 0..taps {
                acc += history[start + k] * self.bank[offset + k];
            }
        } else {
            for k in 0..taps {
                let index = start + k as i64;
                if index >= 0 && (index as usize) < history_length {
                    acc += history[index as usize] * self.bank[offset + k];
                }
            }
        }
        acc
    }

    fn create(source_rate: i32, target_rate: i32) -> Self {
        if source_rate == target_rate {
            return Self {
                half_width: 0,
                bank: Vec::new(),
            };
        }
        const ZERO_CROSSINGS: f64 = 6.0;
        const PHASES: usize = 64;
        let cutoff = (f64::from(target_rate) / f64::from(source_rate)).min(1.0) * 0.92;
        let half_width = (ZERO_CROSSINGS / cutoff).ceil() as usize;
        let taps = 2 * half_width;
        let mut bank = vec![0.0f32; PHASES * taps];
        for phase in 0..PHASES {
            let fraction = phase as f64 / PHASES as f64;
            for k in 0..taps {
                let x = (k as f64 - half_width as f64 + 1.0) - fraction;
                let ax = x.abs();
                let sinc = if ax < 1e-9 {
                    1.0
                } else {
                    (std::f64::consts::PI * cutoff * x).sin() / (std::f64::consts::PI * cutoff * x)
                };
                let window = if ax >= half_width as f64 {
                    0.0
                } else {
                    0.5 + 0.5 * (std::f64::consts::PI * x / half_width as f64).cos()
                };
                bank[phase * taps + k] = (cutoff * sinc * window) as f32;
            }
        }
        Self { half_width, bank }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REFERENCE_PROBABILITIES: [f32; 40] = [
        0.5301, 0.7079, 0.7212, 0.6686, 0.5150, 0.5388, 0.9100, 0.9640, 0.8622, 0.8879, 0.8539, 0.7242,
        0.6466, 0.6541, 0.5937, 0.5775, 0.6165, 0.8755, 0.8050, 0.7650, 0.7258, 0.6130, 0.5258, 0.4998,
        0.4177, 0.3685, 0.2827, 0.3774, 0.2654, 0.3670, 0.4804, 0.3676, 0.1679, 0.0845, 0.0941, 0.0768,
        0.0639, 0.0839, 0.0938, 0.1370,
    ];

    fn reference_signal(length: usize) -> Vec<f32> {
        let mut state: i64 = 12_345;
        (0..length)
            .map(|n| {
                state = (state * 1_103_515_245 + 12_345) % (1i64 << 31);
                let noise = state as f64 / (1i64 << 31) as f64 - 0.5;
                let envelope = 0.5 + 0.5 * (2.0 * std::f64::consts::PI * 3.0 * n as f64 / 16_000.0).sin();
                let t = 2.0 * std::f64::consts::PI * n as f64 / 16_000.0;
                (0.25 * envelope * ((180.0 * t).sin() + 0.5 * (360.0 * t).sin() + 0.25 * (540.0 * t).sin())
                    + 0.02 * noise) as f32
            })
            .collect()
    }

    #[test]
    fn silero_port_matches_reference_model() {
        let mut vad = SileroVad::new(load_weights());
        let signal = reference_signal(REFERENCE_PROBABILITIES.len() * CHUNK_SAMPLES);
        for (index, expected) in REFERENCE_PROBABILITIES.iter().enumerate() {
            let actual = vad.process(&signal, index * CHUNK_SAMPLES);
            assert!(
                (actual - expected).abs() < 0.01,
                "chunk {index}: expected {expected}, got {actual}"
            );
        }
    }

    #[test]
    fn analyzer_aligns_frames_to_media_time() {
        let timeline = Arc::new(SpeechTimeline::new());
        let mut analyzer = SpeechAnalyzer::new(Arc::clone(&timeline));
        let rate = 48_000i32;
        let block: Vec<f32> = (0..1_024)
            .map(|i| (0.1 * (2.0 * std::f64::consts::PI * 220.0 * i as f64 / rate as f64).sin()) as f32)
            .collect();
        let mut time_us = 10_000_000i64;
        for _ in 0..200 {
            analyzer.accept(&block, block.len(), rate, time_us);
            time_us += block.len() as i64 * 1_000_000 / i64::from(rate);
        }
        let (first, last) = timeline.known_range().expect("known range");
        assert_eq!(first, 313 + 4);
        let expected_last = ((time_us - 1).div_euclid(FRAME_DURATION_US)) - 1;
        assert!(
            ((last as i64) - expected_last).abs() <= 1,
            "last frame {last} vs {expected_last}"
        );
    }
}
