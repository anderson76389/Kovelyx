//! Continue Watching while Home is open: reading the rows again, and what changes with time.
use super::*;
use services::continue_watching::Rows;

/// The rows are read again after this long at the latest when an episode is about to air.
const LONGEST: Duration = Duration::from_secs(6 * 60 * 60);

#[derive(Default)]
pub(in crate::desktop) struct Progress {
    reading: u64,
    release: Option<gpui::Task<()>>,
    /// Whether the window was in use when it was last drawn.
    in_use: Option<bool>,
}
impl Player {
    /// Reads the rows of Continue Watching again.
    pub(in crate::desktop) fn refresh_continue_watching(&mut self, cx: &mut Context<Self>) {
        self.read_continue_watching(false, cx);
    }

    pub(super) fn read_continue_watching(&mut self, force: bool, cx: &mut Context<Self>) {
        let a = self.app();
        let Some(data) = a.data.clone() else { return };
        let writes = a.finishing.clone();
        let token = preview_epoch();
        a.home.progress.reading = token;
        let read = rt().spawn(async move {
            futures::future::join_all(writes).await;
            data.continue_watching(force)
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(rows)) = read.await else { return };
            let _ = this.update(cx, |v, cx| {
                let current = |a: &&mut Desktop| a.home.progress.reading == token;
                if v.desktop.as_mut().filter(current).is_some() {
                    v.show_continue_rows(rows, cx);
                }
            });
        })
        .detach();
    }

    /// Shows rows that were just read.
    pub(in crate::desktop) fn show_continue_rows(&mut self, rows: Rows, cx: &mut Context<Self>) {
        let next_release = rows.next_release(services::now());
        let home = &mut self.app().home;
        home.continue_rows = rows;
        home.progress.reading = preview_epoch();
        home.progress.release = next_release.map(|at| {
            let wait = Duration::from_millis(at.saturating_sub(services::now()).max(0) as u64);
            let wait = (wait + Duration::from_secs(1)).min(LONGEST);
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                let _ = this.update(cx, |v, cx| v.refresh_continue_watching(cx));
            })
        });
        cx.notify();
    }

    /// Episodes may have aired while another window was in use.
    pub(in crate::desktop) fn follow_window(&mut self, window: &Window, cx: &mut Context<Self>) {
        let front = window.is_window_active();
        let Some(a) = self.desktop.as_mut() else { return };
        let before = a.home.progress.in_use.replace(front);
        if before == Some(false) && front && matches!(a.page, Page::Section(Section::Home)) {
            self.refresh_continue_watching(cx);
        }
    }
}
