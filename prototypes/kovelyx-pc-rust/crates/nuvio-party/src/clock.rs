//! `PartyClock` (`PartyClock.kt`): server-time anchoring from the fastest round trip.

use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// Monotonic time mark returned by [`PartyClock::mark`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PartyTimeMark {
    at_ms: i64,
}

pub struct PartyClock {
    monotonic_now: Box<dyn Fn() -> i64 + Send + Sync>,
    wall_clock_ms: Box<dyn Fn() -> i64 + Send + Sync>,
    anchor_server_ms: Option<i64>,
    anchor_mark_ms: Option<i64>,
    best_round_trip_ms: i64,
}

impl PartyClock {
    pub fn new<M, W>(monotonic_now: M, wall_clock_ms: W) -> Self
    where
        M: Fn() -> i64 + Send + Sync + 'static,
        W: Fn() -> i64 + Send + Sync + 'static,
    {
        Self {
            monotonic_now: Box::new(monotonic_now),
            wall_clock_ms: Box::new(wall_clock_ms),
            anchor_server_ms: None,
            anchor_mark_ms: None,
            best_round_trip_ms: i64::MAX,
        }
    }

    pub fn system() -> Self {
        let start = Arc::new(Instant::now());
        let monotonic = Arc::clone(&start);
        Self::new(
            move || monotonic.elapsed().as_millis() as i64,
            || {
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|elapsed| elapsed.as_millis() as i64)
                    .unwrap_or_default()
            },
        )
    }

    pub fn is_synced(&self) -> bool {
        self.anchor_server_ms.is_some()
    }

    pub fn mark(&self) -> PartyTimeMark {
        PartyTimeMark {
            at_ms: (self.monotonic_now)(),
        }
    }

    pub fn now_ms(&self) -> i64 {
        let (Some(server), Some(anchor)) = (self.anchor_server_ms, self.anchor_mark_ms) else {
            return (self.wall_clock_ms)();
        };
        server + ((self.monotonic_now)() - anchor)
    }

    pub fn add_sample(&mut self, server_ms: i64, sent_at: PartyTimeMark) {
        let now = (self.monotonic_now)();
        let round_trip_ms = (now - sent_at.at_ms).max(0);
        if round_trip_ms > self.best_round_trip_ms {
            return;
        }
        self.best_round_trip_ms = round_trip_ms;
        self.anchor_server_ms = Some(server_ms + round_trip_ms / 2);
        self.anchor_mark_ms = Some(now);
    }

    pub fn reset(&mut self) {
        self.anchor_server_ms = None;
        self.anchor_mark_ms = None;
        self.best_round_trip_ms = i64::MAX;
    }
}
