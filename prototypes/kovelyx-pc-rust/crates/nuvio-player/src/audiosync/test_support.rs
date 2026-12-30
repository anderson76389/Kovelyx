//! Shared audiosync test support: exact `kotlin.random.Random(seed)` (XorWowRandom) and the
//! synthetic dialogue/speech helpers from `AudioSubtitleSyncTest.kt`.

use super::aligner::SubtitleAudioAligner;
use super::timeline::{FRAME_DURATION_MS, SpeechTimeline};

/// `kotlin.random.Random(seed)` / `XorWowRandom(seed.toInt(), seed.shr(32).toInt())`.
pub(crate) struct KotlinRandom {
    x: i32,
    y: i32,
    z: i32,
    w: i32,
    v: i32,
    addend: i32,
}

impl KotlinRandom {
    pub(crate) fn new(seed: i64) -> Self {
        let seed1 = seed as i32;
        let seed2 = (seed >> 32) as i32;
        let mut random = Self {
            x: seed1,
            y: seed2,
            z: 0,
            w: 0,
            v: !seed1,
            addend: seed1.wrapping_shl(10) ^ (((seed2 as u32) >> 4) as i32),
        };
        assert!(
            (random.x | random.y | random.z | random.w | random.v) != 0,
            "Initial state must have at least one non-zero element."
        );
        for _ in 0..64 {
            random.next_int();
        }
        random
    }

    /// `XorWowRandom.nextInt()`.
    pub(crate) fn next_int(&mut self) -> i32 {
        let mut t = self.x;
        t ^= ((t as u32) >> 2) as i32;
        self.x = self.y;
        self.y = self.z;
        self.z = self.w;
        let v = self.v;
        self.w = v;
        t = (t ^ t.wrapping_shl(1)) ^ v ^ v.wrapping_shl(4);
        self.v = t;
        self.addend = self.addend.wrapping_add(362_437);
        t.wrapping_add(self.addend)
    }

    /// `Random.takeUpperBits(nextInt(), bits)`.
    pub(crate) fn next_bits(&mut self, bits: i32) -> i32 {
        let value = self.next_int();
        if bits < 0 {
            value
        } else if bits == 0 {
            0
        } else {
            ((value as u32) >> (32 - bits)) as i32
        }
    }

    fn fast_log2(value: i32) -> i32 {
        31 - (value as u32).leading_zeros() as i32
    }

    /// `Random.nextInt(until)` (0 until bound).
    pub(crate) fn next_int_bound(&mut self, until: i32) -> i32 {
        assert!(until > 0);
        if (until & until.wrapping_neg()) == until {
            return self.next_bits(Self::fast_log2(until));
        }
        loop {
            let bits = ((self.next_int() as u32) >> 1) as i32;
            let value = bits % until;
            if bits.wrapping_sub(value).wrapping_add(until - 1) >= 0 {
                return value;
            }
        }
    }

    /// `Random.nextLong()`.
    pub(crate) fn next_long(&mut self) -> i64 {
        let high = self.next_int() as i64;
        let low = self.next_int() as i64;
        high.wrapping_shl(32).wrapping_add(low)
    }

    /// `Random.nextLong(until)` (0 until bound).
    pub(crate) fn next_long_bound(&mut self, until: i64) -> i64 {
        assert!(until > 0);
        let range = until;
        if (range & range.wrapping_neg()) == range {
            let low = range as u32 as i32;
            let high = (range as u64 >> 32) as u32 as i32;
            if low != 0 {
                return (self.next_bits(Self::fast_log2(low)) as i64) & 0xFFFF_FFFF;
            }
            if high == 1 {
                return (self.next_int() as i64) & 0xFFFF_FFFF;
            }
            let bit_count = Self::fast_log2(high);
            let upper = self.next_bits(bit_count) as i64;
            let lower = (self.next_int() as i64) & 0xFFFF_FFFF;
            return upper.wrapping_shl(32).wrapping_add(lower);
        }
        loop {
            let bits = ((self.next_long() as u64) >> 1) as i64;
            let value = (bits as u64 % range as u64) as i64;
            if bits.wrapping_sub(value).wrapping_add(range - 1) >= 0 {
                return value;
            }
        }
    }

    /// `Random.nextFloat()` = nextBits(24) / (1 << 24).
    pub(crate) fn next_float(&mut self) -> f32 {
        self.next_bits(24) as f32 / 16_777_216.0f32
    }

    pub(crate) fn next_double(&mut self) -> f64 {
        let high = self.next_bits(26) as i64;
        let low = self.next_bits(27) as i64;
        ((high << 27) + low) as f64 / (1u64 << 53) as f64
    }

    pub(crate) fn next_double_range(&mut self, from: f64, until: f64) -> f64 {
        from + (until - from) * self.next_double()
    }
}

/// Dialogue-like cues: 0.8-4.5 s lines separated by 0.2-9 s gaps (`syntheticCues`).
pub(crate) fn synthetic_cues(random: &mut KotlinRandom, duration_ms: i64) -> Vec<(i64, i64, String)> {
    let mut cues = Vec::new();
    let mut t = 5_000 + random.next_long_bound(20_000);
    while t < duration_ms {
        let length = 800 + random.next_long_bound(3_700);
        cues.push((t, t + length, format!("line {}", cues.len())));
        let gap = if random.next_int_bound(5) == 0 {
            random.next_long_bound(9_000)
        } else {
            random.next_long_bound(2_500)
        };
        t += length + 200 + gap;
    }
    cues
}

/// Noisy detector output for speech under `media = subtitle * scale + shift` (`speechFor`).
pub(crate) fn speech_for(
    cues: &[(i64, i64, String)],
    scale: f64,
    shift_ms: f64,
    random: &mut KotlinRandom,
) -> SpeechTimeline {
    let frame_ms = FRAME_DURATION_MS;
    let last = cues.iter().map(|(_, stop, _)| *stop).max().unwrap_or(0);
    let end = last as f64 * scale + shift_ms + 30_000.0;
    let frames = (end / frame_ms) as i64;
    let frames = frames.max(0) as usize;
    let mut speaking = vec![false; frames];
    let latency_ms = SubtitleAudioAligner::DETECTOR_BIAS_MS;
    for (start, stop, _) in cues {
        let from = round_to_int((*start as f64 * scale + shift_ms + latency_ms) / frame_ms)
            .clamp(0, frames as i32) as usize;
        let to = round_to_int((*stop as f64 * scale + shift_ms + latency_ms) / frame_ms)
            .clamp(0, frames as i32) as usize;
        for slot in &mut speaking[from..to] {
            *slot = true;
        }
    }
    let timeline = SpeechTimeline::new();
    for (frame, &is_speaking) in speaking.iter().enumerate() {
        let p = if is_speaking {
            if random.next_float() < 0.25 {
                random.next_float() * 0.3
            } else {
                0.7 + random.next_float() * 0.3
            }
        } else if random.next_float() < 0.08 {
            0.4 + random.next_float() * 0.5
        } else {
            random.next_float() * 0.1
        };
        timeline.record(frame as i64, p);
    }
    timeline
}

pub(crate) fn round_to_int(value: f64) -> i32 {
    (value + 0.5).floor() as i32
}

pub(crate) fn asr_vocabulary() -> Vec<String> {
    const SYLLABLES: [&str; 10] = ["ka", "lo", "mir", "den", "sa", "tor", "vel", "ni", "ra", "bex"];
    (0..600)
        .map(|index| {
            format!(
                "{}{}{}",
                SYLLABLES[index % 10],
                SYLLABLES[(index / 10) % 10],
                SYLLABLES[(index / 100) % 10]
            )
        })
        .collect()
}

pub(crate) fn asr_script(random: &mut KotlinRandom, lines: usize) -> Vec<(i64, i64, String)> {
    let vocabulary = asr_vocabulary();
    let mut t = 20_000i64;
    (0..lines)
        .map(|_| {
            let count = 3 + random.next_int_bound(5);
            let words: Vec<&str> = (0..count)
                .map(|_| vocabulary[random.next_int_bound(vocabulary.len() as i32) as usize].as_str())
                .collect();
            let length = 1_200 + random.next_long_bound(2_500);
            let line = (t, t + length, words.join(" "));
            t += length + 500 + random.next_long_bound(3_000);
            line
        })
        .collect()
}

pub(crate) fn asr_hear(
    cues: &[(i64, i64, String)],
    shift_sec: f64,
    random: &mut KotlinRandom,
    up_to_line: usize,
) -> Vec<super::asr::HeardWord> {
    let mut heard = Vec::new();
    for (line, (start, end, text)) in cues.iter().take(up_to_line).enumerate() {
        let words: Vec<&str> = text.split(' ').collect();
        for (k, word) in words.iter().enumerate() {
            if random.next_float() < 0.3 {
                continue;
            }
            let time = (*start as f64 + (*end - *start) as f64 * k as f64 / words.len() as f64) / 1_000.0
                + shift_sec
                + random.next_double_range(-0.15, 0.15);
            heard.push(super::asr::HeardWord::new(time, *word, line as i32));
        }
    }
    heard
}

/// Plays [full] back with a 60 s look-ahead, updating [tracker] every 10 s (`replay`).
pub(crate) fn replay(full: &SpeechTimeline, tracker: &mut super::tracker::AudioSyncTracker) {
    let Some((_first, last)) = full.known_range() else {
        return;
    };
    let all = full.snapshot(0, last + 1);
    let live = SpeechTimeline::new();
    let mut copied = 0usize;
    let end_ms = ((last + 1) as f64 * FRAME_DURATION_MS) as i64;
    let mut position_ms = 0i64;
    while position_ms <= end_ms {
        let horizon = all
            .len()
            .min((((position_ms + 60_000) as f64) / FRAME_DURATION_MS).max(0.0) as usize);
        while copied < horizon {
            if !all[copied].is_nan() {
                live.record(copied as i64, all[copied]);
            }
            copied += 1;
        }
        tracker.update(&live, position_ms);
        position_ms += 10_000;
    }
}

/// `SubtitleCandidatePoolTest.cues`: lines end before `duration - 60 s`.
pub(crate) fn pool_cues(random: &mut KotlinRandom, duration_ms: i64) -> Vec<(i64, i64, String)> {
    let mut cues = Vec::new();
    let mut t = 5_000 + random.next_long_bound(20_000);
    while t < duration_ms - 60_000 {
        let length = 800 + random.next_long_bound(3_700);
        cues.push((t, t + length, format!("line {}", cues.len())));
        let gap = if random.next_int_bound(5) == 0 {
            random.next_long_bound(9_000)
        } else {
            random.next_long_bound(2_500)
        };
        t += length + 200 + gap;
    }
    cues
}

/// `SubtitleCandidatePoolTest.speechFor(cues, shiftMs, random)`.
pub(crate) fn pool_speech_for(
    cues: &[(i64, i64, String)],
    shift_ms: f64,
    random: &mut KotlinRandom,
) -> SpeechTimeline {
    let frame_ms = FRAME_DURATION_MS;
    let last = cues.iter().map(|(_, stop, _)| *stop).max().unwrap_or(0);
    let frames = (((last as f64 + shift_ms + 30_000.0) / frame_ms) as i64).max(0) as usize;
    let mut speaking = vec![false; frames];
    let latency_ms = SubtitleAudioAligner::DETECTOR_BIAS_MS;
    for (start, stop, _) in cues {
        let from =
            round_to_int((*start as f64 + shift_ms + latency_ms) / frame_ms).clamp(0, frames as i32) as usize;
        let to =
            round_to_int((*stop as f64 + shift_ms + latency_ms) / frame_ms).clamp(0, frames as i32) as usize;
        for slot in &mut speaking[from..to] {
            *slot = true;
        }
    }
    let timeline = SpeechTimeline::new();
    for (frame, &is_speaking) in speaking.iter().enumerate() {
        let p = if is_speaking {
            if random.next_float() < 0.25 {
                random.next_float() * 0.3
            } else {
                0.7 + random.next_float() * 0.3
            }
        } else if random.next_float() < 0.08 {
            0.4 + random.next_float() * 0.5
        } else {
            random.next_float() * 0.1
        };
        timeline.record(frame as i64, p);
    }
    timeline
}

/// `SubtitleCandidatePoolTest.replay`: 60 s look-ahead, updates every 10 s.
pub(crate) fn pool_replay(
    pool: &super::pool::SubtitleCandidatePool,
    full: &SpeechTimeline,
    mut tracker: Option<&mut super::tracker::AudioSyncTracker>,
) -> Option<(super::pool::Winner, i64)> {
    let range = full.known_range()?;
    let all = full.snapshot(0, range.1 + 1);
    let live = SpeechTimeline::new();
    let mut copied = 0usize;
    let end_ms = ((range.1 + 1) as f64 * FRAME_DURATION_MS) as i64;
    let mut position_ms = 0i64;
    while position_ms <= end_ms {
        let horizon = all
            .len()
            .min((((position_ms + 60_000) as f64) / FRAME_DURATION_MS).max(0.0) as usize);
        while copied < horizon {
            if !all[copied].is_nan() {
                live.record(copied as i64, all[copied]);
            }
            copied += 1;
        }
        if let Some(tracker) = tracker.as_deref_mut() {
            tracker.update(&live, position_ms);
            if tracker.model.is_some() {
                return None;
            }
        }
        if let Some(winner) = pool.update(&live, None, position_ms) {
            return Some((winner, position_ms));
        }
        position_ms += 10_000;
    }
    None
}
pub(crate) fn spot_cues(random: &mut KotlinRandom, from_ms: i64, to_ms: i64) -> Vec<(i64, i64, String)> {
    let mut cues = Vec::new();
    let mut t = from_ms;
    while t < to_ms {
        let length = 800 + random.next_long_bound(3_700);
        cues.push((t, t + length, format!("line {}", cues.len())));
        let gap = if random.next_int_bound(5) == 0 {
            random.next_long_bound(9_000)
        } else {
            random.next_long_bound(2_500)
        };
        t += length + 200 + gap;
    }
    cues
}
