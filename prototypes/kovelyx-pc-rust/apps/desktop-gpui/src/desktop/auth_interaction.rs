//! Auth-only interaction bookkeeping: no credential copy, provider calls, or persistence.
use super::{Desktop, Field, Page, Player};
use gpui::{Context, Window};

pub(super) const EMAIL_CONFIRM_NOTICE: &str = "Check your email to confirm your new account.";

/// Record only effective accepted edits, not typed contents, focus moves or no-op keys.
#[derive(Default)]
pub(super) struct EditEpoch(u64);
impl EditEpoch {
    pub(super) fn snapshot(&self) -> u64 {
        self.0
    }
    pub(super) fn note_replacement(&mut self, field: Field, changed: bool) {
        if changed && matches!(field, Field::Email | Field::Password) {
            self.0 = self.0.wrapping_add(1);
        }
    }
}

impl Desktop {
    /// Original AuthScreen clears stale auth errors on effective email/password edits.
    /// Keep a still-running request's status and the successful confirmation notice.
    pub(super) fn clear_auth_error_after_edit(&mut self, previous_epoch: u64) {
        if matches!(self.page, Page::Auth)
            && !self.loading
            && self.fields.auth_edit_epoch.snapshot() != previous_epoch
            && self.notice.as_deref() != Some(EMAIL_CONFIRM_NOTICE)
        {
            self.notice = None;
        }
    }

    /// A canvas-deferred auth field focus request must not outlive submission
    /// or navigation. Non-auth field behavior remains unchanged.
    pub(super) fn focus_request_is_current(&self, field: Field) -> bool {
        !matches!(field, Field::Email | Field::Password)
            || (matches!(self.page, Page::Auth) && self.fields.focus == Some(field))
    }

    /// Logical focus and all input-composition state must be cleared together.
    /// Actual window focus is moved on the next render through the root handle;
    /// callers without a Window (login/device-link) use the same path.
    pub(super) fn request_auth_blur(&mut self) {
        self.fields.focus = None;
        if matches!(self.page, Page::Auth) {
            self.fields.pending_focus.set(false);
            self.fields.marked = None;
            *self.fields.layout.borrow_mut() = None;
            self.fields.selection = 0..0;
            self.fields.reversed = false;
            self.auth_ui.blur_pending = true;
        }
    }
}

impl Player {
    /// Apply only once and only while the matching auth page is still current.
    /// A fast navigation away must not steal focus in any later screen.
    pub(super) fn apply_auth_blur(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let a = self.app();
        if std::mem::take(&mut a.auth_ui.blur_pending) && matches!(a.page, Page::Auth) {
            self.focus.focus(window, cx);
        }
    }
}
