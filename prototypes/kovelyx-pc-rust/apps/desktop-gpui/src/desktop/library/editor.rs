//! The collections of the profile: their list, and the pages that change one of them
//! (`CollectionManagementScreen`, `CollectionEditorScreen`).
use super::*;
use crate::{
    desktop::{Field, dialog, parts, scrollbar},
    locale::tr,
    locale_format::{Arg, text},
    services::library::editor::{CatalogChoice, CollectionChange, CollectionDraft},
};
use nuvio_core::collections::CollectionSource;

mod pages;
mod picker;
mod trakt;
pub(in crate::desktop) use pages::delete_dialog;

const TITLE: Field = Field::Form(1);
const BACKDROP: Field = Field::Form(2);
const FOLDER: Field = Field::Form(3);
const EMOJI: Field = Field::Form(4);
const COVER: Field = Field::Form(5);
const GIF: Field = Field::Form(6);

#[derive(Clone)]
pub(in crate::desktop) enum Editor {
    List(Arc<Vec<Collection>>),
    /// The collection that is open for changes, in `Desktop::collection_draft`.
    Open,
}

/// Which of the editor's pages is shown.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Sheet {
    #[default]
    Collection,
    Folder,
    Catalogs,
    Tmdb,
    Trakt,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Cover {
    #[default]
    None,
    Emoji,
    Picture,
}

/// A folder while its page is open. Its texts are in the fields.
struct Folder {
    folder: CollectionFolder,
    cover: Cover,
}

pub(in crate::desktop) struct Session {
    draft: CollectionDraft,
    collection: Collection,
    sheet: Sheet,
    folder: Option<Folder>,
    catalogs: Vec<CatalogChoice>,
    /// The source whose genre is being chosen.
    genre: Option<usize>,
    tmdb: picker::Tmdb,
    trakt: trakt::Trakt,
    scrolls: [ScrollHandle; 5],
    genre_scroll: ScrollHandle,
    saving: bool,
}
impl Session {
    fn show(&mut self, sheet: Sheet) {
        self.sheet = sheet;
        self.scrolls[sheet as usize].set_offset(Default::default());
    }
    fn folder_id(&self) -> Option<String> {
        self.folder.as_ref().map(|open| open.folder.id.clone())
    }
}

/// Puts the saved collections on the pages to come back to.
fn refresh_return_routes(back: &mut [Page], list: &Arc<Vec<Collection>>) {
    for page in back {
        if let Page::LibraryExtras(Screen::Editor(Editor::List(known))) = page {
            *known = list.clone();
        }
    }
}

pub(in crate::desktop) fn is_list(page: &Page) -> bool {
    matches!(page, Page::LibraryExtras(Screen::Editor(Editor::List(_))))
}

impl Desktop {
    fn editing(&mut self) -> Option<&mut Session> {
        self.collection_draft.as_mut()
    }
}

impl Player {
    pub(super) fn show_editor(&mut self, e: Editor, push: bool, cx: &mut Context<Self>) {
        self.app().navigate(Page::LibraryExtras(Screen::Editor(e)), push);
        cx.notify();
    }

    /// One page back in the editor. False once the editor itself is to close.
    pub(in crate::desktop) fn editor_back(&mut self, cx: &mut Context<Self>) -> bool {
        let a = self.app();
        if !matches!(a.page, Page::LibraryExtras(Screen::Editor(Editor::Open))) {
            return false;
        }
        let Some(session) = a.collection_draft.as_mut() else {
            return false;
        };
        if session.genre.take().is_some() {
            cx.notify();
            return true;
        }
        session.sheet = match session.sheet {
            Sheet::Collection => return false,
            Sheet::Folder => {
                session.folder = None;
                Sheet::Collection
            }
            Sheet::Catalogs | Sheet::Tmdb => Sheet::Folder,
            Sheet::Trakt => {
                session.trakt.editing = None;
                Sheet::Folder
            }
        };
        a.fields.focus = None;
        cx.notify();
        true
    }

    /// Opens a saved collection, or a new one.
    fn open_collection(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        let Some(data) = self.app().data.clone() else {
            return;
        };
        let opened = async move {
            let opened = data.begin_collection_draft(id.as_deref())?;
            Ok((opened, data.collection_choices()?))
        };
        self.job(opened, cx, |v, ((draft, collection), catalogs), cx| {
            let (title, backdrop) = (collection.title.clone(), collection.backdrop_image_url.clone());
            let is_new = draft.is_new();
            v.show_editor(Editor::Open, true, cx);
            let a = v.app();
            picker::clear(&mut a.fields);
            *a.fields.get_mut(TITLE) = title;
            *a.fields.get_mut(BACKDROP) = backdrop.unwrap_or_default();
            if is_new {
                a.fields.focus_on(TITLE);
            }
            a.collection_draft = Some(Session {
                draft,
                collection,
                sheet: Sheet::Collection,
                folder: None,
                catalogs,
                genre: None,
                tmdb: Default::default(),
                trakt: Default::default(),
                scrolls: Default::default(),
                genre_scroll: Default::default(),
                saving: false,
            });
        });
    }

    fn save_collection(&mut self, cx: &mut Context<Self>) {
        let a = self.app();
        let Some(data) = a.data.clone() else { return };
        let title = a.fields.get(TITLE).to_owned();
        let backdrop = a.fields.get(BACKDROP).trim().to_owned();
        let session = a.collection_draft.as_mut();
        let Some(session) = session.filter(|session| !session.saving) else {
            return;
        };
        if title.trim().is_empty() {
            return;
        }
        session.saving = true;
        session.collection.title = title;
        session.collection.backdrop_image_url = Some(backdrop).filter(|url| !url.is_empty());
        let (draft, collection) = (session.draft.clone(), session.collection.clone());
        let work = rt().spawn(async move { data.save_collection_draft(&draft, collection) });
        cx.spawn(async move |this, cx| {
            let saved = work.await;
            let interrupted = || Err("The operation was interrupted. Try again.".into());
            let saved = saved.unwrap_or_else(|_| interrupted());
            let _ = this.update(cx, |v, cx| {
                let Some(a) = v.desktop.as_mut() else { return };
                if let Some(session) = a.collection_draft.as_mut() {
                    session.saving = false;
                }
                match saved {
                    Ok(list) => {
                        v.show_collections(list, cx);
                        let a = v.app();
                        if matches!(a.page, Page::LibraryExtras(Screen::Editor(Editor::Open))) {
                            a.collection_draft = None;
                            v.back_screen(cx);
                        }
                    }
                    Err(why) => a.notify(why),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// What was saved is what Home and the list of the collections show from now on.
    pub(super) fn show_collections(&mut self, list: Vec<Collection>, cx: &mut Context<Self>) {
        let a = self.app();
        let list = Arc::new(list);
        a.home_collections = list.clone();
        refresh_return_routes(&mut a.back, &list);
        if let Page::LibraryExtras(Screen::Editor(Editor::List(known))) = &mut a.page {
            *known = list;
        }
        cx.notify();
    }

    /// Reads the list again, after the account brought other collections.
    pub(in crate::desktop) fn refresh_collections(&mut self, cx: &mut Context<Self>) {
        self.read_for_page(
            is_list,
            |data| data.collections(),
            |v, list, cx| v.show_collections(list, cx),
            cx,
        );
    }

    fn change_collections(&mut self, change: CollectionChange, cx: &mut Context<Self>) {
        let Some(data) = self.app().data.clone() else {
            return;
        };
        self.job(async move { data.edit_collections(change) }, cx, |v, list, cx| {
            v.show_collections(list, cx)
        });
    }

    /// `editFolder` and `addFolder`.
    fn open_folder_page(&mut self, folder: Option<usize>, cx: &mut Context<Self>) {
        let a = self.app();
        let Some(session) = a.collection_draft.as_mut() else {
            return;
        };
        let folder = match folder {
            Some(n) => session.collection.folders.get(n).cloned(),
            None => serde_json::from_value(serde_json::json!({
                "id": uuid::Uuid::new_v4().to_string(),
                "title": tr(cx, "collections_editor_new_folder", "New Folder"),
            }))
            .ok(),
        };
        let Some(folder) = folder else { return };
        let cover = match (&folder.cover_emoji, &folder.cover_image_url) {
            (Some(_), _) => Cover::Emoji,
            (None, Some(_)) => Cover::Picture,
            _ => Cover::None,
        };
        let known = |text: &Option<String>| text.clone().unwrap_or_default();
        *a.fields.get_mut(FOLDER) = folder.title.clone();
        *a.fields.get_mut(EMOJI) = known(&folder.cover_emoji);
        *a.fields.get_mut(COVER) = known(&folder.cover_image_url);
        *a.fields.get_mut(GIF) = known(&folder.focus_gif_url);
        a.fields.focus = None;
        session.folder = Some(Folder { folder, cover });
        session.show(Sheet::Folder);
        cx.notify();
    }

    /// `saveFolderEdit`: the folder's page ends, and the collection has the folder as it was left.
    fn save_folder(&mut self, cx: &mut Context<Self>) {
        let a = self.app();
        let given = |field: Field| {
            let text = a.fields.get(field).trim().to_owned();
            Some(text).filter(|text| !text.is_empty())
        };
        let (title, emoji, cover, gif) = (given(FOLDER), given(EMOJI), given(COVER), given(GIF));
        let (Some(title), Some(session)) = (title, a.collection_draft.as_mut()) else {
            return;
        };
        let Some(open) = session.folder.take() else {
            return;
        };
        let mut folder = open.folder;
        folder.title = title;
        folder.cover_emoji = emoji.filter(|_| open.cover == Cover::Emoji);
        folder.cover_image_url = cover.filter(|_| open.cover == Cover::Picture);
        folder.focus_gif_url = gif;
        let folders = &mut session.collection.folders;
        match folders.iter_mut().find(|known| known.id == folder.id) {
            Some(known) => *known = folder,
            None => folders.push(folder),
        }
        session.show(Sheet::Collection);
        a.fields.focus = None;
        cx.notify();
    }

    fn change_folder(&mut self, change: impl FnOnce(&mut CollectionFolder), cx: &mut Context<Self>) {
        let session = self.app().editing();
        if let Some(open) = session.and_then(|session| session.folder.as_mut()) {
            change(&mut open.folder);
            cx.notify();
        }
    }

    fn choose_cover(&mut self, cover: Cover, cx: &mut Context<Self>) {
        let a = self.app();
        let session = a.collection_draft.as_mut();
        let Some(open) = session.and_then(|session| session.folder.as_mut()) else {
            return;
        };
        if open.cover != cover {
            open.cover = cover;
            a.fields.get_mut(COVER).clear();
            let emoji = if cover == Cover::Emoji { "📁" } else { "" };
            *a.fields.get_mut(EMOJI) = emoji.into();
        }
        cx.notify();
    }

    fn toggle_catalog(&mut self, catalog: usize, cx: &mut Context<Self>) {
        let Some(session) = self.app().editing() else {
            return;
        };
        let (Some(catalog), Some(open)) = (session.catalogs.get(catalog), session.folder.as_mut()) else {
            return;
        };
        let sources = &mut open.folder.sources;
        let before = sources.len();
        sources.retain(|source| !catalog.is(source));
        if sources.len() == before {
            sources.push(catalog.source());
        }
        cx.notify();
    }

    /// Adds sources to the open folder, or puts them in the place of one (`mergeNewSources`). A
    /// `cover` becomes the folder's while it has none. False when they were all there.
    fn add_sources(
        &mut self,
        folder: &str,
        incoming: Vec<CollectionSource>,
        cover: Option<String>,
        replaced: Option<usize>,
    ) -> bool {
        let a = self.app();
        let session = a.collection_draft.as_mut();
        let open = session.and_then(|session| session.folder.as_mut());
        let Some(open) = open.filter(|open| open.folder.id == folder) else {
            return false;
        };
        let Some(merged) = merged(&open.folder.sources, incoming, replaced) else {
            return false;
        };
        open.folder.sources = merged;
        let cover = cover.filter(|url| !url.trim().is_empty());
        if let Some(cover) = cover
            && a.fields.get(COVER).trim().is_empty()
        {
            open.cover = Cover::Picture;
            *a.fields.get_mut(COVER) = cover;
            a.fields.get_mut(EMOJI).clear();
        }
        true
    }
}

/// `CollectionSource.catalogRouteKey`: what makes two sources the same.
fn source_key(source: &CollectionSource) -> String {
    use nuvio_core::collections::{normalize_trakt_list_sort, normalize_trakt_sort_how};
    if source.is_tmdb() {
        let filters = source.tmdb_filters().unwrap_or_default();
        let (kind, id) = (&source.tmdb_source_type, source.tmdb_id);
        let (media, sort) = (&source.media_type, &source.sort_by);
        format!("tmdb {kind:?} {id:?} {media:?} {sort:?} {filters:?}")
    } else if source.is_trakt() {
        let sort = normalize_trakt_list_sort(source.sort_by.as_deref());
        let how = normalize_trakt_sort_how(source.sort_how.as_deref());
        let (id, media) = (source.trakt_list_id, &source.media_type);
        format!("trakt {id:?} {media:?} {sort} {how}")
    } else {
        let (addon, kind, id) = (&source.addon_id, &source.kind, &source.catalog_id);
        let genre = source.genre.as_deref().unwrap_or_default();
        format!("addon {addon:?} {kind:?} {id:?} {genre}")
    }
}

fn merged(
    known: &[CollectionSource],
    incoming: Vec<CollectionSource>,
    replaced: Option<usize>,
) -> Option<Vec<CollectionSource>> {
    let others = known.iter().enumerate().filter(|(n, _)| Some(*n) != replaced);
    let mut keys: std::collections::HashSet<String> = others.map(|(_, source)| source_key(source)).collect();
    let added: Vec<_> = incoming
        .into_iter()
        .filter(|source| keys.insert(source_key(source)))
        .collect();
    if added.is_empty() {
        return None;
    }
    let mut sources = known.to_vec();
    match replaced.filter(|n| *n < sources.len()) {
        Some(n) => drop(sources.splice(n..=n, added)),
        None => sources.extend(added),
    }
    Some(sources)
}

pub(super) fn view(e: &Editor, a: &Desktop, window: &gpui::Window, cx: &Context<Player>) -> Div {
    match e {
        Editor::List(list) => pages::list(list, a, cx),
        Editor::Open => match &a.collection_draft {
            Some(session) => pages::open(session, a, window, cx),
            None => div(),
        },
    }
}
/// The genres of a catalog, over the folder's page.
pub(in crate::desktop) fn overlay(
    a: &Desktop,
    height: f32,
    cx: &Context<Player>,
) -> Option<gpui::Stateful<Div>> {
    if !matches!(a.page, Page::LibraryExtras(Screen::Editor(Editor::Open))) {
        return None;
    }
    pages::genres(a.collection_draft.as_ref()?, a, height, cx)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::library::editor::source;

    fn list(id: i64) -> CollectionSource {
        CollectionSource {
            trakt_list_id: Some(id),
            media_type: Some("MOVIE".into()),
            ..source("trakt")
        }
    }

    #[test]
    fn a_folder_has_each_source_once() {
        let known = [list(1), list(2)];
        assert!(merged(&known, vec![list(2), list(1)], None).is_none());
        let more = merged(&known, vec![list(2), list(3), list(3)], None).unwrap();
        assert_eq!(more, [list(1), list(2), list(3)]);
        let sorted = CollectionSource {
            sort_how: Some("desc".into()),
            ..list(1)
        };
        let changed = merged(&known, vec![sorted.clone(), list(1)], Some(0)).unwrap();
        assert_eq!(changed, [sorted, list(1), list(2)]);
        assert!(merged(&known, vec![list(2)], Some(0)).is_none());
    }
}
