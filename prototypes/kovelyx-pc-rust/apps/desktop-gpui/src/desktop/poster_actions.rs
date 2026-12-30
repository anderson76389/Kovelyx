//! The actions of a poster anywhere in the app (`PosterActionsHost`).
use super::{zoom_menu::Row, *};
use crate::{locale::tr, services::tracking::library::Change};

impl Player {
    /// `list` is the list of the library the title is shown in.
    pub(super) fn open_poster_actions(
        &mut self,
        item: MetaPreview,
        list: Option<Arc<str>>,
        source: zoom_menu::Source,
        cx: &mut Context<Self>,
    ) {
        let Some(data) = self.app().data.clone() else {
            return;
        };
        let saved = data.is_saved(&item.kind, &item.id).unwrap_or_default();
        let watched = data.poster_watched(&item.kind, &item.id);
        let subtitle = match item
            .release_info
            .as_deref()
            .map(str::trim)
            .filter(|raw| !raw.is_empty())
        {
            Some(raw) => crate::locale_format::release_date(cx, raw),
            None => {
                let mut letters = item.kind.chars();
                letters
                    .next()
                    .map(|first| first.to_uppercase().chain(letters).collect())
                    .unwrap_or_default()
            }
        };
        let seen = item.clone();
        let entry = &self.app().library_display;
        let entry = entry.entry(&item.kind, &item.id).filter(|_| list.is_some());
        let kept = entry
            .cloned()
            .unwrap_or_else(|| LibraryItem::from_preview(&item, services::now()));
        let listed = kept.clone();
        let library = if saved || list.is_some() {
            let row = Row::new(
                "material:deleteOutline",
                tr(cx, "hero_remove_from_library", "Remove from library"),
                move |v, cx| match &list {
                    Some(list) => {
                        let leave = Change::Leave(Box::new(kept.clone()), list.to_string());
                        v.change_library(leave, Vec::new(), cx)
                    }
                    None => v.toggle_library(kept.clone(), true, cx),
                },
            );
            // A service may still ask before it lets go of the title.
            if data.keeps_library() {
                row.burning()
            } else {
                row.danger()
            }
        } else {
            Row::new(
                "material:add",
                tr(cx, "hero_add_to_library", "Add to library"),
                move |v, cx| v.toggle_library(kept.clone(), false, cx),
            )
        };
        let lists = Row::new(
            "material:playlistAdd",
            tr(cx, "library_manage_lists", "Manage Lists"),
            move |v, cx| v.choose_lists(listed.clone(), cx),
        );
        let history = if watched {
            (
                "material:checkCircle",
                tr(cx, "hero_mark_unwatched", "Mark as unwatched"),
            )
        } else {
            (
                "material:checkCircleOutline",
                tr(cx, "hero_mark_watched", "Mark as watched"),
            )
        };
        let rows = vec![
            library,
            lists,
            Row::new(history.0, history.1, move |v, cx| {
                v.watch_poster(seen.clone(), cx)
            }),
        ];
        self.open_zoom_menu(source, item.name, subtitle, rows, cx);
    }

    fn watch_poster(&mut self, item: MetaPreview, cx: &mut Context<Self>) {
        let Some(data) = self.app().data.clone() else {
            return;
        };
        let work = rt().spawn(async move { data.toggle_poster_watched(&item).await });
        cx.spawn(async move |this, cx| {
            let done = work.await;
            let _ = this.update(cx, |v, cx| {
                match done {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => v.app().notify(error),
                    Err(_) => v.app().notify("The operation was interrupted. Try again.".into()),
                }
                v.poster_changed(cx);
            });
        })
        .detach();
    }

    /// The page on screen may list what the action changed.
    pub(super) fn poster_changed(&mut self, cx: &mut Context<Self>) {
        match self.app().page {
            Page::Section(Section::Home) => self.refresh_home(false, cx),
            ref page if library::saved::shown_on(page) => self.refresh_library(cx),
            _ => cx.notify(),
        }
    }
}
