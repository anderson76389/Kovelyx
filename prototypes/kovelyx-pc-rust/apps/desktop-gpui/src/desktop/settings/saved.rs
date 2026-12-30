//! The saved settings behind the open page. A change is shown at once and stored behind the ones
//! before it, so a switch never waits for the disk and the last change is always the one that stays.
use super::*;
use crate::services::setting_values::Write;

impl Desktop {
    /// What is saved for the open profile, once it is read.
    pub(super) fn setting_values(&self) -> Option<&Values> {
        let profile = self.data.as_ref()?.profile;
        self.native_settings
            .values
            .as_ref()
            .filter(|values| values.profile == profile)
    }

    /// Runs `work` after the changes that are being saved.
    pub(super) fn after_saving<T: Send + 'static>(
        &mut self,
        work: impl FnOnce() -> T + Send + 'static,
    ) -> tokio::sync::oneshot::Receiver<T> {
        let before = self.native_settings.saving.take();
        let (done, result) = tokio::sync::oneshot::channel();
        self.native_settings.saving = Some(rt().spawn(async move {
            if let Some(before) = before {
                let _ = before.await;
            }
            let _ = tokio::task::spawn_blocking(move || done.send(work())).await;
        }));
        result
    }
}

impl Player {
    pub(super) fn load_setting_values<T: Send + 'static>(
        &mut self,
        read: impl FnOnce(&Data) -> Result<(Values, T)> + Send + 'static,
        show: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let a = self.app();
        let Some(data) = a.data.clone() else { return };
        let (profile, database) = (data.profile, Arc::downgrade(&data.db));
        let saved = a.native_settings.changes;
        let reading = a.after_saving(move || read(&data));
        cx.spawn(async move |this, cx| {
            let Ok(found) = reading.await else { return };
            let _ = this.update(cx, |v, cx| {
                let Some(a) = v.desktop.as_mut() else { return };
                let open = a.data.as_ref().is_some_and(|data| {
                    data.profile == profile && std::sync::Weak::ptr_eq(&Arc::downgrade(&data.db), &database)
                });
                if !open {
                    return;
                }
                match found {
                    Ok((values, more)) => {
                        // A change made meanwhile is newer than what was read.
                        if a.native_settings.changes == saved || a.setting_values().is_none() {
                            a.native_settings.values = Some(values);
                        }
                        show(v, more, cx);
                    }
                    Err(error) => a.notice = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Saves settings that the open page does not show from its values.
    pub(super) fn save_unread_settings(&mut self, writes: Vec<Write>, cx: &mut Context<Self>) {
        let a = self.app();
        let Some(data) = a.data.clone() else { return };
        let saving = a.after_saving(move || data.write_settings(&writes));
        cx.spawn(async move |this, cx| {
            if let Ok(Err(error)) = saving.await {
                let _ = this.update(cx, |v, cx| {
                    v.app().notice = Some(error);
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    /// Changes saved settings. Without the page's values there is nothing on screen to change.
    pub(super) fn save_settings(&mut self, writes: Vec<Write>, cx: &mut Context<Self>) {
        let a = self.app();
        let Some(data) = a.data.clone() else { return };
        if a.setting_values().is_none() {
            return;
        }
        a.native_settings.changes += 1;
        if let Some(values) = a.native_settings.values.as_mut() {
            values.apply(&writes);
        }
        // What the rest of the app keeps in memory.
        for (key, value) in &writes {
            if *key == playback::P2P
                && let Some(open) = a.data.as_mut()
            {
                open.engines.allow_torrents(value.as_deref() == Some("true"));
            }
        }
        let saving = a.after_saving(move || data.write_settings(&writes));
        cx.spawn(async move |this, cx| {
            let Ok(Err(error)) = saving.await else { return };
            let _ = this.update(cx, |v, cx| {
                if let Some(a) = v.desktop.as_mut() {
                    a.notice = Some(error);
                    // What is on screen was not saved.
                    if let Page::Setting(page) = &a.page {
                        let page = page.clone();
                        reread(v, &page, cx);
                    }
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }
}
