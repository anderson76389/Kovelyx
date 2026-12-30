//! Keeps the display and the computer on while a video or a trailer plays.
//!
//! The crate this comes from also needs GTK on Linux, which the native app does not use, so only
//! its self-contained module is compiled here.
use std::sync::{
    OnceLock,
    atomic::{AtomicBool, Ordering},
    mpsc::{Sender, channel},
};

#[allow(dead_code)]
#[path = "../../../crates/nuvio-platform/src/sleep.rs"]
mod sleep;

static WANTED: AtomicBool = AtomicBool::new(false);

/// Idempotent and safe on the interface thread: releasing can wait for the session bus, so one
/// worker applies the latest request. The system drops the request when the process ends.
pub(crate) fn set(awake: bool) {
    if cfg!(test) || WANTED.swap(awake, Ordering::SeqCst) == awake {
        return;
    }
    static WORKER: OnceLock<Option<Sender<()>>> = OnceLock::new();
    let worker = WORKER.get_or_init(|| {
        let (changed, changes) = channel::<()>();
        std::thread::Builder::new()
            .name("nuvio-keep-awake".into())
            .spawn(move || {
                while changes.recv().is_ok() {
                    sleep::set_display_sleep_inhibited(WANTED.load(Ordering::SeqCst));
                }
            })
            .is_ok()
            .then_some(changed)
    });
    if let Some(worker) = worker {
        let _ = worker.send(());
    }
}
