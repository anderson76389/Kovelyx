//! Bounded, opt-in telemetry for the portable presenter. A prepared CPU frame
//! is not a GPU upload or an on-screen present. Never record the media source.
use std::time::Duration;

#[derive(Default)]
pub(super) struct RenderMetrics {
    pub frames: u64,
    pub bytes: u64,
    pub slowest: Duration,
    pub busy: Duration,
    // Render + opaque BGRA preparation <=4, <=8, <=16.67, <=33.33, >33.33 ms.
    pub buckets: [u64; 5],
}

impl RenderMetrics {
    pub fn record(&mut self, length: usize, elapsed: Duration) {
        self.frames += 1;
        self.bytes = self.bytes.saturating_add(length as u64);
        self.busy += elapsed;
        self.slowest = self.slowest.max(elapsed);
        let bucket = [4_000, 8_000, 16_667, 33_333].partition_point(|&limit| elapsed.as_micros() > limit);
        self.buckets[bucket] += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_histogram_counts_every_frame_at_budget_edges() {
        let mut stats = RenderMetrics::default();
        for us in [4_000, 4_001, 8_000, 16_667, 33_333, 33_334] {
            stats.record(40, Duration::from_micros(us));
        }
        assert_eq!(stats.frames, 6);
        assert_eq!(stats.bytes, 240);
        assert_eq!(stats.buckets, [1, 2, 1, 1, 1]);
        assert_eq!(stats.slowest, Duration::from_micros(33_334));
    }
}
