//! Cooperative cancellation of an AutoSync run (`cancellationCheck` / `ensureActive` in
//! `AutoSyncTimelineRetime.kt` and `AutomaticSubtitleSync.kt`, cancelled by
//! `AutoSyncMpvCoordinator.cancel`, `AutoSyncMpvCoordinator.kt:87-92`) and the shared
//! analysis/matching parallelism (`autoSyncCpuDispatcher`, `AutomaticSubtitleSync.kt:26`).
//!
//! The matcher's loops ask [`requested`] at the points where upstream calls
//! `cancellationCheck`; the token is the one the running thread was given with [`with`].

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};

/// Cancels one AutoSync run; clones share the flag.
#[derive(Clone, Debug, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

thread_local! {
    static CURRENT: RefCell<Option<CancelToken>> = const { RefCell::new(None) };
}

/// Runs `body` with `token` as this thread's `cancellationCheck`.
pub(super) fn with<T>(token: &CancelToken, body: impl FnOnce() -> T) -> T {
    struct Restore(Option<CancelToken>);
    impl Drop for Restore {
        fn drop(&mut self) {
            let previous = self.0.take();
            CURRENT.with(|current| *current.borrow_mut() = previous);
        }
    }
    let previous = CURRENT.with(|current| current.replace(Some(token.clone())));
    let _restore = Restore(previous);
    body()
}

/// `cancellationCheck?.invoke()`: whether the run this thread works for was cancelled.
pub(super) fn requested() -> bool {
    CURRENT.with(|current| current.borrow().as_ref().is_some_and(CancelToken::is_cancelled))
}

/// `Dispatchers.Default.limitedParallelism(2)`.
const CPU_PARALLELISM: usize = 2;
static CPU: (Mutex<usize>, Condvar) = (Mutex::new(0), Condvar::new());

/// Runs CPU-bound AutoSync work on one of the two shared slots (`withContext(autoSyncCpuDispatcher)`).
/// `body` must not take a slot itself.
pub(super) fn cpu<T>(body: impl FnOnce() -> T) -> T {
    struct Release;
    impl Drop for Release {
        fn drop(&mut self) {
            *CPU.0.lock().unwrap_or_else(PoisonError::into_inner) -= 1;
            CPU.1.notify_one();
        }
    }
    {
        let mut busy = CPU.0.lock().unwrap_or_else(PoisonError::into_inner);
        while *busy >= CPU_PARALLELISM {
            busy = CPU.1.wait(busy).unwrap_or_else(PoisonError::into_inner);
        }
        *busy += 1;
    }
    let _release = Release;
    body()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_follow_the_token_of_the_running_thread() {
        assert!(!requested());
        let token = CancelToken::new();
        with(&token, || {
            assert!(!requested());
            token.cancel();
            assert!(requested());
            let other = CancelToken::new();
            with(&other, || assert!(!requested()));
            assert!(requested());
        });
        assert!(!requested());
    }

    #[test]
    fn at_most_two_cpu_slots_run_at_once() {
        use std::sync::atomic::AtomicUsize;
        let running = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let workers: Vec<_> = (0..6)
            .map(|_| {
                let (running, peak) = (running.clone(), peak.clone());
                std::thread::spawn(move || {
                    cpu(|| {
                        let now = running.fetch_add(1, Ordering::SeqCst) + 1;
                        peak.fetch_max(now, Ordering::SeqCst);
                        std::thread::sleep(std::time::Duration::from_millis(30));
                        running.fetch_sub(1, Ordering::SeqCst);
                    })
                })
            })
            .collect();
        for worker in workers {
            worker.join().unwrap();
        }
        assert!(peak.load(Ordering::SeqCst) <= CPU_PARALLELISM);
    }
}
