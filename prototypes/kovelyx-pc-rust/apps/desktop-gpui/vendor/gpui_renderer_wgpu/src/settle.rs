//! Nuvio: the end of the thread on which the atlas gives back the memory of pictures.
//!
//! It has the device until it ends, and looks at it again after up to a quarter of a second. When the process
//! ended in the meantime, the graphics driver was gone by then and the app crashed as it closed.
use std::{
    sync::{Condvar, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

struct State {
    threads: usize,
    ending: bool,
}

static STATE: Mutex<State> = Mutex::new(State {
    threads: 0,
    ending: false,
});
static CHANGED: Condvar = Condvar::new();

fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A thread that has the device. It has to let go of the device before this.
pub(crate) struct Reclaiming(());

impl Reclaiming {
    /// `None` once the app ends.
    pub(crate) fn begin() -> Option<Self> {
        let mut state = state();
        if state.ending {
            return None;
        }
        state.threads += 1;
        Some(Self(()))
    }

    /// Sleeps for that long. Returns early, and `false`, when the app ends.
    pub(crate) fn rest(&self, time: Duration) -> bool {
        let slept = CHANGED.wait_timeout_while(state(), time, |state| !state.ending);
        !slept.unwrap_or_else(PoisonError::into_inner).0.ending
    }
}

impl Drop for Reclaiming {
    fn drop(&mut self) {
        state().threads -= 1;
        CHANGED.notify_all();
    }
}

/// For the end of the app, when nothing is drawn any more: waits until no thread has the device.
pub fn settle(limit: Duration) {
    let mut state = state();
    state.ending = true;
    CHANGED.notify_all();
    let _ = CHANGED.wait_timeout_while(state, limit, |state| state.threads > 0);
}
