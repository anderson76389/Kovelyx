//! Measured painted coordinates, never injected UI state. Only the test target retains them.
use super::*;
use std::cell::RefCell;
use std::collections::BTreeMap;
thread_local! {static BOUNDS:RefCell<BTreeMap<String,Bounds<Pixels>>>=const{RefCell::new(BTreeMap::new())};}
pub(super) fn record(k: &str, b: Bounds<Pixels>) {
    BOUNDS.with_borrow_mut(|m| {
        m.insert(k.to_owned(), b);
    });
}
pub(in crate::desktop) fn center(k: &str) -> (f32, f32) {
    BOUNDS.with_borrow(|m| {
        let b = m[k];
        (
            f32::from(b.left() + b.size.width / 2.),
            f32::from(b.top() + b.size.height / 2.),
        )
    })
}
pub(in crate::desktop) fn swatch(k: &str) -> (u32, u32) {
    BOUNDS.with_borrow(|m| {
        let b = m[k];
        (
            f32::from(b.left() + b.size.width * 0.75) as u32,
            f32::from(b.top() + b.size.height * 0.15) as u32,
        )
    })
}
impl Preview {
    pub(in crate::desktop) fn probe_state(&self) -> (u64, bool, bool, Option<bool>, Option<bool>) {
        (
            self.sequence,
            self.anchor_hovered,
            self.shown,
            self.saved,
            self.watched,
        )
    }
    pub(in crate::desktop) fn ready_for_input(&self) -> bool {
        self.shown && self.saved.is_some() && self.watched.is_some()
    }
}
