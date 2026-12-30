//! At most one prepared CPU image awaiting the application consumer. mpv
//! still advances with its documented skip-rendering call when the consumer lags.
use super::Output;
use gpui::ImageId;
use std::sync::{Arc, Mutex};
use tokio::sync::{mpsc, watch};

#[derive(Clone, Copy)]
pub(super) enum Policy {
    Bounded,
    #[cfg(test)]
    Eager,
}

#[derive(Default)]
struct State {
    unread: Option<ImageId>,
    needs_redraw: bool,
}

pub(super) struct Delivery {
    policy: Policy,
    state: Mutex<State>,
    wake: mpsc::Sender<()>,
    #[cfg(test)]
    pub(super) prepared: std::sync::atomic::AtomicU64,
    #[cfg(test)]
    pub(super) skipped: std::sync::atomic::AtomicU64,
}

impl Delivery {
    pub(super) fn new(policy: Policy, wake: mpsc::Sender<()>) -> Self {
        Self {
            policy,
            state: Mutex::default(),
            wake,
            #[cfg(test)]
            prepared: Default::default(),
            #[cfg(test)]
            skipped: Default::default(),
        }
    }

    pub(super) fn should_draw(&self) -> bool {
        if matches!(self.policy, Policy::Bounded) {
            let mut state = self.state.lock().unwrap();
            state.needs_redraw = state.unread.is_some();
            if state.needs_redraw {
                #[cfg(test)]
                self.skipped.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                return false;
            }
        }
        true
    }

    pub(super) fn published(&self, id: ImageId) {
        if matches!(self.policy, Policy::Bounded) {
            self.state.lock().unwrap().unread = Some(id);
        }
        #[cfg(test)]
        self.prepared.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }

    /// The pictures so far are of no use, so nobody will take the last one.
    #[cfg(target_os = "linux")]
    pub(super) fn forget(&self) {
        *self.state.lock().unwrap() = State::default();
    }

    fn consumed(&self, id: ImageId) {
        if !matches!(self.policy, Policy::Bounded) {
            return;
        }
        let needs_redraw = {
            let mut state = self.state.lock().unwrap();
            if state.unread != Some(id) {
                return;
            }
            state.unread = None;
            std::mem::take(&mut state.needs_redraw)
        };
        if needs_redraw {
            let _ = self.wake.try_send(());
        }
    }
}

/// Acknowledges only an image actually taken by the output receiver. An
/// unrelated watch notification (position/audio/caption metadata) never drops it.
/// This is an application read, not presentation feedback from a compositor.
///
/// The delivery mutex is never held while querying mpv or writing to the watch
/// channel. The producer marks the new ID *before* it publishes the watch value.
pub struct Receiver {
    pub(super) output: watch::Receiver<Output>,
    pub(super) delivery: Arc<Delivery>,
}

impl Receiver {
    #[cfg(test)]
    pub fn borrow(&self) -> watch::Ref<'_, Output> {
        let view = self.output.borrow();
        if let Some(frame) = &view.frame {
            self.delivery.consumed(frame.id);
        }
        view
    }

    pub fn borrow_and_update(&mut self) -> watch::Ref<'_, Output> {
        let view = self.output.borrow_and_update();
        if let Some(frame) = &view.frame {
            self.delivery.consumed(frame.id);
        }
        view
    }

    pub async fn changed(&mut self) -> Result<(), watch::error::RecvError> {
        self.output.changed().await
    }

    #[cfg(test)]
    pub async fn wait_for(
        &mut self,
        mut condition: impl FnMut(&Output) -> bool,
    ) -> Result<watch::Ref<'_, Output>, watch::error::RecvError> {
        let delivery = &self.delivery;
        self.output
            .wait_for(|view| {
                if let Some(frame) = &view.frame {
                    delivery.consumed(frame.id);
                }
                condition(view)
            })
            .await
    }

    #[cfg(test)]
    pub fn has_changed(&self) -> Result<bool, watch::error::RecvError> {
        self.output.has_changed()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stalls_only_the_cpu_draw_and_retry_uses_the_matching_ack() {
        let (wake, mut pending) = mpsc::channel(1);
        let gate = Delivery::new(Policy::Bounded, wake);
        assert!(gate.should_draw());
        gate.published(ImageId(2));
        assert!(!gate.should_draw());
        assert!(!gate.should_draw());
        gate.consumed(ImageId(1));
        assert!(pending.try_recv().is_err(), "old reads cannot grant delivery");
        gate.consumed(ImageId(2));
        assert!(pending.try_recv().is_ok(), "skipped resize/frame is woken once");
        assert!(pending.try_recv().is_err());
        assert!(gate.should_draw());
        gate.published(ImageId(3));
        gate.consumed(ImageId(3));
        assert!(
            pending.try_recv().is_err(),
            "normal consumption does not spin a paused renderer"
        );
    }
}
