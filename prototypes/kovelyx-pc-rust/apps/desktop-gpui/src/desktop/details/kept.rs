//! The page of a title that another page was opened from, as it was left.
use super::Ui;
use crate::desktop::*;

pub(in crate::desktop) struct Kept {
    title: Arc<MetaDetails>,
    ui: Ui,
    series: series::Ui,
    comments: comments::Comments,
    state: services::details::DetailsState,
    season: Option<i32>,
    saved: bool,
    expanded: bool,
}

impl Desktop {
    /// Another page opens from the one of a title.
    pub(in crate::desktop) fn keep_title(&mut self) {
        let Page::Details(title) = &self.page else { return };
        self.titles.push(Kept {
            title: title.clone(),
            ui: std::mem::take(&mut self.details_ui),
            series: std::mem::take(&mut self.series_ui),
            comments: std::mem::take(&mut self.comments),
            state: self.details.clone(),
            season: self.season,
            saved: self.saved,
            expanded: self.description_expanded,
        });
    }

    pub(in crate::desktop) fn kept_title(&mut self, title: &Arc<MetaDetails>) -> Option<Kept> {
        let last = self
            .titles
            .iter()
            .rposition(|kept| Arc::ptr_eq(&kept.title, title))?;
        Some(self.titles.remove(last))
    }

    /// Forgets the pages that can no longer be gone back to.
    pub(in crate::desktop) fn forget_titles(&mut self) {
        let back = &self.back;
        let known = |title: &Arc<MetaDetails>| {
            back.iter()
                .any(|page| matches!(page, Page::Details(m) if Arc::ptr_eq(m, title)))
        };
        self.titles.retain(|kept| known(&kept.title));
    }
}

impl Player {
    /// The page of a title is open again.
    pub(in crate::desktop) fn restore_title(&mut self, kept: Option<Kept>, cx: &mut Context<Self>) {
        if let Some(kept) = kept {
            let a = self.app();
            a.details_ui = kept.ui;
            a.series_ui = kept.series;
            a.comments = kept.comments;
            a.details = kept.state;
            a.season = kept.season;
            a.saved = kept.saved;
            a.description_expanded = kept.expanded;
            a.comments.resume();
            a.series_ui.season_menu = None;
        }
        if self.app().details_ui.ratings.is_none() {
            self.title_shown(cx);
        } else {
            self.start_comments(cx);
        }
    }
}
