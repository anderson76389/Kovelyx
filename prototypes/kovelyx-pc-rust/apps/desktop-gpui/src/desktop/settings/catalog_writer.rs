//! Bounded serialized write lane for immediate committed Catalogs text edits.
//! The lane owns one exact local profile snapshot, never a global account.
use crate::services::{
    Data,
    catalog_settings::{Edit, Snapshot},
};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};
use tokio::sync::{oneshot, watch};

const MAX_PENDING: usize = 32;

#[derive(Clone)]
pub(in crate::desktop) struct WriteLane(Arc<Mutex<Queue>>);

struct Queue {
    latest: Snapshot,
    sequence: u64,
    epoch: u64,
    running: bool,
    failed: bool,
    in_flight: Option<Edit>,
    pending: VecDeque<Edit>,
}
#[derive(Clone)]
pub(in crate::desktop) struct State {
    pub snapshot: Snapshot,
    pub sequence: u64,
    pub running: bool,
    pub failed: bool,
}
#[derive(Clone)]
pub(super) struct Event {
    pub state: State,
    pub error: Option<String>,
}
type Result<T> = std::result::Result<T, String>;

impl Queue {
    fn state(&self) -> State {
        State {
            snapshot: self.latest.clone(),
            sequence: self.sequence,
            running: self.running,
            failed: self.failed,
        }
    }
    fn fail(&mut self, error: String) -> Event {
        self.in_flight = None;
        self.sequence = self.sequence.wrapping_add(1);
        self.failed = true;
        self.running = false;
        self.pending.clear();
        Event {
            state: self.state(),
            error: Some(error),
        }
    }
}
impl WriteLane {
    pub(super) fn new(snapshot: Snapshot) -> Self {
        Self(Arc::new(Mutex::new(Queue {
            latest: snapshot,
            sequence: 0,
            epoch: 0,
            running: false,
            failed: false,
            in_flight: None,
            pending: VecDeque::new(),
        })))
    }
    pub(super) fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
    pub(in crate::desktop) fn state(&self) -> Result<State> {
        self.0
            .lock()
            .map(|q| q.state())
            .map_err(|_| "Catalog write lane unavailable. Reopen Catalogs.".into())
    }

    /// Enqueue one already-authorized committed edit. Some(epoch) elects a new worker.
    /// Only adjacent title edits for the same key coalesce; Reset and other explicit
    /// operations remain strict barriers in the user's input order.
    pub(super) fn enqueue(&self, change: Edit) -> Result<Option<u64>> {
        let mut q = self
            .0
            .lock()
            .map_err(|_| "Catalog write lane unavailable. Reopen Catalogs.")?;
        if q.failed {
            return Err("Catalog settings changed. Reopen Catalogs before editing.".into());
        }
        if let Edit::Title(key, value) = &change {
            if let Some(Edit::Title(last_key, last_value)) = q.pending.back_mut()
                && last_key == key
            {
                *last_value = value.clone();
                return Ok(None);
            }
            if q.pending.is_empty() {
                if q.in_flight.as_ref() == Some(&change) {
                    return Ok(None);
                }
                if q.in_flight.is_none()
                    && q.latest
                        .projection
                        .rows
                        .iter()
                        .any(|r| r.definition.key == *key && r.custom_title == *value)
                {
                    return Ok(None);
                }
            }
        }
        if q.pending.len() >= MAX_PENDING {
            return Err("Catalog settings are busy. Try that change again.".into());
        }
        q.pending.push_back(change);
        if q.running {
            return Ok(None);
        }
        q.running = true;
        q.epoch = q.epoch.wrapping_add(1);
        Ok(Some(q.epoch))
    }

    fn take(&self, epoch: u64) -> Option<(Snapshot, Edit)> {
        let mut q = self.0.lock().ok()?;
        if q.failed || q.epoch != epoch || !q.running {
            return None;
        }
        if let Some(change) = q.pending.pop_front() {
            q.in_flight = Some(change.clone());
            Some((q.latest.clone(), change))
        } else {
            q.in_flight = None;
            q.running = false;
            None
        }
    }

    fn complete(&self, epoch: u64, outcome: Result<Snapshot>) -> Option<Event> {
        let mut q = self.0.lock().ok()?;
        if q.epoch != epoch || !q.running {
            return None;
        }
        q.in_flight = None;
        match outcome {
            Ok(snapshot) => {
                q.sequence = q.sequence.wrapping_add(1);
                q.latest = snapshot;
                Some(Event {
                    state: q.state(),
                    error: None,
                })
            }
            // Stale/revoked snapshots do not authorize replay against fresh data.
            Err(error) => Some(q.fail(error)),
        }
    }

    fn abort(&self, epoch: u64) -> Option<Event> {
        let mut q = self.0.lock().ok()?;
        if q.epoch != epoch || !q.running {
            return None;
        }
        Some(q.fail("Catalog write interrupted. Reopen Catalogs.".into()))
    }
}

// This guard owns the completion sender from the moment the blocking job is
// scheduled. Dropping it resolves the desktop's shared finishing barrier even
// if the task is canceled before starting, panics, or its view disappears.
pub(super) struct Work {
    lane: WriteLane,
    epoch: u64,
    events: watch::Sender<Option<Event>>,
    done: Option<oneshot::Sender<()>>,
}
impl Work {
    pub(super) fn new(
        lane: WriteLane,
        epoch: u64,
        events: watch::Sender<Option<Event>>,
        done: oneshot::Sender<()>,
    ) -> Self {
        Self {
            lane,
            epoch,
            events,
            done: Some(done),
        }
    }
    pub(super) fn run(self, data: Data) {
        while let Some((snapshot, edit)) = self.lane.take(self.epoch) {
            let result = data.edit_native_catalog_settings(&snapshot, edit);
            let Some(event) = self.lane.complete(self.epoch, result) else {
                break;
            };
            let failed = event.error.is_some();
            // The latest successful snapshot covers every preceding accepted edit.
            // Never wait on an acknowledgement from the UI or from a dropped view.
            let _ = self.events.send_replace(Some(event));
            if failed {
                break;
            }
        }
    }
}
impl Drop for Work {
    fn drop(&mut self) {
        if let Some(event) = self.lane.abort(self.epoch) {
            let _ = self.events.send_replace(Some(event));
        }
        if let Some(done) = self.done.take() {
            let _ = done.send(());
        }
    }
}
