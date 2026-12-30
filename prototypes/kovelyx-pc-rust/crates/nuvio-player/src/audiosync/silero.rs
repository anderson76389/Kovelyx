//! Pure-Rust inference for the 16 kHz branch of Silero VAD v5 (`SileroVad.kt`).
//! Weights (`assets/silero_vad_v5_16k.bin`, float16) match the upstream bundled file.

use std::sync::OnceLock;

use super::fft::Fft;

const SAMPLE_RATE: i32 = 16_000;
pub const CHUNK_SAMPLES: usize = 512;
pub const CHUNK_DURATION_US: i64 = CHUNK_SAMPLES as i64 * 1_000_000 / SAMPLE_RATE as i64;
const CONTEXT_SAMPLES: usize = 64;
const REFLECT_PAD: usize = 64;
const PADDED_SAMPLES: usize = CONTEXT_SAMPLES + CHUNK_SAMPLES + REFLECT_PAD;
const STFT_SIZE: usize = 256;
const STFT_HOP: usize = 128;
const STFT_BINS: usize = STFT_SIZE / 2 + 1;
const STFT_FRAMES: usize = (PADDED_SAMPLES - STFT_SIZE) / STFT_HOP + 1;
const LSTM_INPUT: usize = 128;
const LSTM_HIDDEN: usize = 128;

fn hann_window() -> &'static [f32; STFT_SIZE] {
    static WINDOW: OnceLock<[f32; STFT_SIZE]> = OnceLock::new();
    WINDOW.get_or_init(|| {
        std::array::from_fn(|i| {
            (0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / STFT_SIZE as f64).cos()) as f32
        })
    })
}

pub struct SileroVadWeights {
    enc0_weight: Vec<f32>,
    enc0_bias: Vec<f32>,
    enc1_weight: Vec<f32>,
    enc1_bias: Vec<f32>,
    enc2_weight: Vec<f32>,
    enc2_bias: Vec<f32>,
    enc3_weight: Vec<f32>,
    enc3_bias: Vec<f32>,
    lstm_weight: Vec<f32>,
    lstm_bias: Vec<f32>,
    decoder_weight: Vec<f32>,
    decoder_bias: f32,
}

impl SileroVadWeights {
    pub fn read(bytes: &[u8]) -> Result<Self, String> {
        const MAGIC: &[u8; 8] = b"NSVAD16\0";
        let mut position = 0usize;
        let read = |position: &mut usize, count: usize| -> Result<&[u8], String> {
            if *position + count > bytes.len() {
                return Err("Silero VAD weight file is truncated".into());
            }
            let slice = &bytes[*position..*position + count];
            *position += count;
            Ok(slice)
        };
        let magic = read(&mut position, MAGIC.len())?;
        if magic != MAGIC {
            return Err("Unexpected Silero VAD weight file".into());
        }
        let count = i32::from_le_bytes(read(&mut position, 4)?.try_into().unwrap());
        if count != 14 {
            return Err(format!("Unexpected Silero VAD tensor count {count}"));
        }
        let mut tensors: Vec<Vec<f32>> = Vec::with_capacity(14);
        for _ in 0..14 {
            let size = i32::from_le_bytes(read(&mut position, 4)?.try_into().unwrap());
            if size < 0 {
                return Err("Unexpected Silero VAD tensor size".into());
            }
            let mut tensor = Vec::with_capacity(size as usize);
            for _ in 0..size {
                let half = u16::from_le_bytes(read(&mut position, 2)?.try_into().unwrap());
                tensor.push(half_to_float(half));
            }
            tensors.push(tensor);
        }
        let take = |index: usize, expected: usize| -> Result<Vec<f32>, String> {
            let tensor = &tensors[index];
            if tensor.len() != expected {
                return Err(format!(
                    "Unexpected Silero VAD tensor size {} (expected {expected})",
                    tensor.len()
                ));
            }
            Ok(tensor.clone())
        };
        let weight_ih = &tensors[8];
        let weight_hh = &tensors[9];
        if weight_ih.len() != 512 * 128 || weight_hh.len() != 512 * 128 {
            return Err("Unexpected LSTM shape".into());
        }
        let mut lstm_weight = vec![0.0; 512 * 256];
        for g in 0..512 {
            lstm_weight[g * 256..g * 256 + 128].copy_from_slice(&weight_ih[g * 128..g * 128 + 128]);
            lstm_weight[g * 256 + 128..g * 256 + 256].copy_from_slice(&weight_hh[g * 128..g * 128 + 128]);
        }
        let lstm_bias: Vec<f32> = (0..512).map(|i| tensors[10][i] + tensors[11][i]).collect();
        Ok(Self {
            enc0_weight: take(0, 128 * 129 * 3)?,
            enc0_bias: take(1, 128)?,
            enc1_weight: take(2, 64 * 128 * 3)?,
            enc1_bias: take(3, 64)?,
            enc2_weight: take(4, 64 * 64 * 3)?,
            enc2_bias: take(5, 64)?,
            enc3_weight: take(6, 128 * 64 * 3)?,
            enc3_bias: take(7, 128)?,
            lstm_weight,
            lstm_bias,
            decoder_weight: take(12, 128)?,
            decoder_bias: take(13, 1)?[0],
        })
    }
}

fn half_to_float(half: u16) -> f32 {
    let sign = ((half & 0x8000) as u32) << 16;
    let exponent = ((half >> 10) & 0x1F) as u32;
    let mantissa = (half & 0x3FF) as u32;
    if exponent == 0 {
        let magnitude = mantissa as f32 * 5.9604645e-8;
        return if sign != 0 { -magnitude } else { magnitude };
    }
    let bits = if exponent == 0x1F {
        sign | 0x7F80_0000 | (mantissa << 13)
    } else {
        sign | (((exponent as i32 - 15 + 127) as u32) << 23) | (mantissa << 13)
    };
    f32::from_bits(bits)
}

pub struct SileroVad {
    weights: &'static SileroVadWeights,
    context: Vec<f32>,
    padded: Vec<f32>,
    magnitude: Vec<f32>,
    enc0: Vec<f32>,
    enc1: Vec<f32>,
    enc2: Vec<f32>,
    enc3: Vec<f32>,
    lstm_input: Vec<f32>,
    gates: Vec<f32>,
    cell: Vec<f32>,
    column: Vec<f32>,
    fft: Fft,
    fft_re: Vec<f64>,
    fft_im: Vec<f64>,
}

impl SileroVad {
    pub fn new(weights: &'static SileroVadWeights) -> Self {
        Self {
            weights,
            context: vec![0.0; CONTEXT_SAMPLES],
            padded: vec![0.0; PADDED_SAMPLES],
            magnitude: vec![0.0; STFT_BINS * STFT_FRAMES],
            enc0: vec![0.0; 128 * 4],
            enc1: vec![0.0; 64 * 2],
            enc2: vec![0.0; 64],
            enc3: vec![0.0; 128],
            lstm_input: vec![0.0; LSTM_INPUT + LSTM_HIDDEN],
            gates: vec![0.0; 4 * LSTM_HIDDEN],
            cell: vec![0.0; LSTM_HIDDEN],
            column: vec![0.0; STFT_BINS * 3],
            fft: Fft::new(STFT_SIZE),
            fft_re: vec![0.0; STFT_SIZE],
            fft_im: vec![0.0; STFT_SIZE],
        }
    }

    pub fn reset(&mut self) {
        self.context.fill(0.0);
        self.lstm_input.fill(0.0);
        self.cell.fill(0.0);
    }

    /// Returns the speech probability of `chunk` (exactly `CHUNK_SAMPLES` mono samples at 16 kHz).
    pub fn process(&mut self, chunk: &[f32], offset: usize) -> f32 {
        assert!(offset + CHUNK_SAMPLES <= chunk.len());
        self.padded[..CONTEXT_SAMPLES].copy_from_slice(&self.context);
        self.padded[CONTEXT_SAMPLES..CONTEXT_SAMPLES + CHUNK_SAMPLES]
            .copy_from_slice(&chunk[offset..offset + CHUNK_SAMPLES]);
        let input_length = CONTEXT_SAMPLES + CHUNK_SAMPLES;
        for j in 0..REFLECT_PAD {
            self.padded[input_length + j] = self.padded[input_length - 2 - j];
        }
        self.context
            .copy_from_slice(&chunk[offset + CHUNK_SAMPLES - CONTEXT_SAMPLES..offset + CHUNK_SAMPLES]);
        self.compute_stft_magnitude();
        conv1d(
            &self.magnitude,
            STFT_BINS,
            STFT_FRAMES,
            &self.weights.enc0_weight,
            &self.weights.enc0_bias,
            128,
            1,
            &mut self.enc0,
            &mut self.column,
        );
        conv1d(
            &self.enc0,
            128,
            4,
            &self.weights.enc1_weight,
            &self.weights.enc1_bias,
            64,
            2,
            &mut self.enc1,
            &mut self.column,
        );
        conv1d(
            &self.enc1,
            64,
            2,
            &self.weights.enc2_weight,
            &self.weights.enc2_bias,
            64,
            2,
            &mut self.enc2,
            &mut self.column,
        );
        conv1d(
            &self.enc2,
            64,
            1,
            &self.weights.enc3_weight,
            &self.weights.enc3_bias,
            128,
            1,
            &mut self.enc3,
            &mut self.column,
        );
        self.lstm_step()
    }

    fn compute_stft_magnitude(&mut self) {
        let window = hann_window();
        for frame in 0..STFT_FRAMES {
            let start = frame * STFT_HOP;
            for (i, window_value) in window.iter().enumerate() {
                self.fft_re[i] = f64::from(self.padded[start + i] * window_value);
                self.fft_im[i] = 0.0;
            }
            self.fft.transform(&mut self.fft_re, &mut self.fft_im, false);
            for bin in 0..STFT_BINS {
                let re = self.fft_re[bin];
                let im = self.fft_im[bin];
                self.magnitude[bin * STFT_FRAMES + frame] = (re * re + im * im).sqrt() as f32;
            }
        }
    }

    fn lstm_step(&mut self) -> f32 {
        let hidden = LSTM_HIDDEN;
        self.lstm_input[..LSTM_INPUT].copy_from_slice(&self.enc3[..LSTM_INPUT]);
        let weight = &self.weights.lstm_weight;
        let bias = &self.weights.lstm_bias;
        let width = LSTM_INPUT + hidden;
        for (g, bias_value) in bias.iter().enumerate().take(4 * hidden) {
            self.gates[g] = *bias_value + dot(weight, g * width, &self.lstm_input, width);
        }
        let mut logit = self.weights.decoder_bias;
        let decoder = &self.weights.decoder_weight;
        for (j, &decoder_value) in decoder.iter().enumerate().take(hidden) {
            let i = sigmoid(self.gates[j]);
            let f = sigmoid(self.gates[hidden + j]);
            let c = self.gates[2 * hidden + j].tanh();
            let o = sigmoid(self.gates[3 * hidden + j]);
            let next_cell = f * self.cell[j] + i * c;
            self.cell[j] = next_cell;
            let h = o * next_cell.tanh();
            self.lstm_input[LSTM_INPUT + j] = h;
            if h > 0.0 {
                logit += decoder_value * h;
            }
        }
        sigmoid(logit)
    }
}

fn dot(a: &[f32], a_offset: usize, b: &[f32], n: usize) -> f32 {
    let mut s0 = 0.0f32;
    let mut s1 = 0.0f32;
    let mut s2 = 0.0f32;
    let mut s3 = 0.0f32;
    let mut i = 0usize;
    let end = n.saturating_sub(3);
    while i < end {
        s0 += a[a_offset + i] * b[i];
        s1 += a[a_offset + i + 1] * b[i + 1];
        s2 += a[a_offset + i + 2] * b[i + 2];
        s3 += a[a_offset + i + 3] * b[i + 3];
        i += 4;
    }
    while i < n {
        s0 += a[a_offset + i] * b[i];
        i += 1;
    }
    (s0 + s1) + (s2 + s3)
}

fn sigmoid(x: f32) -> f32 {
    (1.0 / (1.0 + (-f64::from(x)).exp())) as f32
}

#[allow(clippy::too_many_arguments)]
fn conv1d(
    input: &[f32],
    in_channels: usize,
    in_length: usize,
    weight: &[f32],
    bias: &[f32],
    out_channels: usize,
    stride: usize,
    output: &mut [f32],
    column: &mut [f32],
) {
    let out_length = (in_length - 1) / stride + 1;
    let width = in_channels * 3;
    for t in 0..out_length {
        let center = t * stride;
        let mut j = 0usize;
        let mut row = 0usize;
        for _c in 0..in_channels {
            column[j] = if center > 0 { input[row + center - 1] } else { 0.0 };
            column[j + 1] = input[row + center];
            column[j + 2] = if center + 1 < in_length {
                input[row + center + 1]
            } else {
                0.0
            };
            j += 3;
            row += in_length;
        }
        for o in 0..out_channels {
            let acc = bias[o] + dot(weight, o * width, column, width);
            output[o * out_length + t] = if acc > 0.0 { acc } else { 0.0 };
        }
    }
}

/// `SileroVadBundle.load`: the bundled float16 weights, loaded once.
pub fn load_weights() -> &'static SileroVadWeights {
    static WEIGHTS: OnceLock<SileroVadWeights> = OnceLock::new();
    WEIGHTS.get_or_init(|| {
        SileroVadWeights::read(include_bytes!("../../assets/silero_vad_v5_16k.bin"))
            .expect("bundled Silero VAD weights")
    })
}
