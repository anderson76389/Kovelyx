//! Iterative radix-2 complex FFT (`Fft.kt`).

use std::collections::HashMap;
use std::f64::consts::PI;
use std::sync::{Mutex, OnceLock};

pub struct Fft {
    size: usize,
    cos_table: Vec<f64>,
    sin_table: Vec<f64>,
    bit_reversed: Vec<usize>,
}

impl Fft {
    pub fn new(size: usize) -> Self {
        assert!(
            size >= 2 && size.is_power_of_two(),
            "FFT size must be a power of two: {size}"
        );
        let half = size / 2;
        let cos_table = (0..half)
            .map(|i| (2.0 * PI * i as f64 / size as f64).cos())
            .collect();
        let sin_table = (0..half)
            .map(|i| (2.0 * PI * i as f64 / size as f64).sin())
            .collect();
        let bits = size.trailing_zeros();
        let bit_reversed = (0..size)
            .map(|mut value| {
                let mut reversed = 0usize;
                for _ in 0..bits {
                    reversed = (reversed << 1) | (value & 1);
                    value >>= 1;
                }
                reversed
            })
            .collect();
        Self {
            size,
            cos_table,
            sin_table,
            bit_reversed,
        }
    }

    /// Forward transform when `inverse` is false. The inverse is unnormalized.
    pub fn transform(&self, re: &mut [f64], im: &mut [f64], inverse: bool) {
        let size = self.size;
        for i in 0..size {
            let j = self.bit_reversed[i];
            if j > i {
                re.swap(i, j);
                im.swap(i, j);
            }
        }
        let sign = if inverse { 1.0 } else { -1.0 };
        let mut half = 1usize;
        while half < size {
            let step = size / (half * 2);
            let mut start = 0usize;
            while start < size {
                let mut k = 0usize;
                for j in start..start + half {
                    let wr = self.cos_table[k];
                    let wi = sign * self.sin_table[k];
                    let l = j + half;
                    let xr = re[l] * wr - im[l] * wi;
                    let xi = re[l] * wi + im[l] * wr;
                    re[l] = re[j] - xr;
                    im[l] = im[j] - xi;
                    re[j] += xr;
                    im[j] += xi;
                    k += step;
                }
                start += half * 2;
            }
            half *= 2;
        }
    }
}

/// Shared tables for the four most recent sizes (`Fft.of` cache).
type FftCache = Mutex<(Vec<usize>, HashMap<usize, std::sync::Arc<Fft>>)>;

pub fn fft_for(size: usize) -> std::sync::Arc<Fft> {
    static CACHE: OnceLock<FftCache> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new((Vec::new(), HashMap::new())));
    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(fft) = guard.1.get(&size) {
        let fft = std::sync::Arc::clone(fft);
        if let Some(index) = guard.0.iter().position(|entry| *entry == size) {
            guard.0.remove(index);
        }
        guard.0.push(size);
        return fft;
    }
    let fft = std::sync::Arc::new(Fft::new(size));
    guard.0.push(size);
    guard.1.insert(size, std::sync::Arc::clone(&fft));
    if guard.0.len() > 4 {
        let oldest = guard.0.remove(0);
        guard.1.remove(&oldest);
    }
    fft
}

pub fn fft_size_for(minimum: usize) -> usize {
    let mut n = 2usize;
    while n < minimum {
        n <<= 1;
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_impulse() {
        let size = 8;
        let fft = Fft::new(size);
        let mut re = vec![1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
        let mut im = vec![0.0; size];
        fft.transform(&mut re, &mut im, false);
        assert!(re.iter().all(|v| (*v - 1.0).abs() < 1e-12));
        assert!(im.iter().all(|v| v.abs() < 1e-12));
        let mut signal_re = vec![0.25, -0.5, 0.75, 1.0, 0.0, -0.25, 0.5, -0.75];
        let original = signal_re.clone();
        let mut signal_im = vec![0.0; size];
        fft.transform(&mut signal_re, &mut signal_im, false);
        fft.transform(&mut signal_re, &mut signal_im, true);
        for (index, value) in signal_re.iter().enumerate() {
            assert!((value / size as f64 - original[index]).abs() < 1e-12);
        }
    }

    #[test]
    fn cached_sizes_power_of_two() {
        assert_eq!(fft_size_for(1), 2);
        assert_eq!(fft_size_for(3), 4);
        assert_eq!(fft_size_for(512), 512);
        assert_eq!(fft_for(16).size, 16);
    }
}
