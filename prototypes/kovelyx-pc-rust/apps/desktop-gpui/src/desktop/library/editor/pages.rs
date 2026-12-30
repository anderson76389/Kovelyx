//! The list of the collections, and the pages of a collection and of its folders.
use super::{
    parts::{
        ERROR, accent, card, chip, chips, drag_handle, drop_target, field, icon, large_note, note, option,
        panel, press, primary, say, section, small_icon, switch, text_button, title, words,
    },
    *,
};
use crate::desktop::{Lines, Reach};
use crate::desktop::{home, shell};
use gpui::{FontWeight, Stateful, rgba};

fn gap(space: f32) -> Div {
    div().flex().flex_col().gap(px(space))
}

/// `CollectionManagementScreen`.
pub(super) fn list(list: &Arc<Vec<Collection>>, a: &Desktop, cx: &Context<Player>) -> Div {
    let folders: usize = list.iter().map(|collection| collection.folders.len()).sum();
    let count = [Arg::Number(list.len() as i32), Arg::Number(folders as i32)];
    let count = text(
        cx,
        "collections_count_summary",
        "%1$d collection(s), %2$d folder(s)",
        &count,
    );
    let new = primary(
        "collection-create",
        say(cx, "collections_new"),
        true,
        a,
        cx,
        |v, cx| v.open_collection(None, cx),
    );
    let page = gap(12.)
        .child(card(a).p(px(18.)).child(large_note(count)))
        .child(new);
    if list.is_empty() {
        if a.loading {
            return page;
        }
        let empty = card(a)
            .p(px(20.))
            .gap(px(8.))
            .items_start()
            .child(icon("material:folder", 40., dialog::MUTED).opacity(0.5))
            .child(
                words(22., 28.)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(dialog::TEXT))
                    .child(say(cx, "collections_empty_title")),
            )
            .child(large_note(say(cx, "collections_empty_subtitle")));
        return page.child(empty);
    }
    let own = section(say(cx, "collections_your_collections"));
    let cards = list.iter().enumerate().map(|(n, collection)| {
        let folders = [Arg::Number(collection.folders.len() as i32)];
        let mut about = text(cx, "collections_folder_count", "%1$d folder(s)", &folders);
        if collection.pin_to_top {
            about = format!("{about} · {}", say(cx, "collections_pinned"));
        }
        let edited = collection.id.clone();
        let (deleted, moved) = (list.clone(), list.clone());
        let row = card(a)
            .p(px(18.))
            .gap(px(10.))
            .child(
                gap(2.)
                    .min_w_0()
                    .child(title(collection.title.clone()).truncate())
                    .child(note(about)),
            )
            .child(actions(
                ("collections", n),
                &collection.title,
                a,
                cx,
                move |v, cx| v.open_collection(Some(edited.clone()), cx),
                move |v, cx| v.confirm_delete_collection(deleted[n].clone(), cx),
            ));
        drop_target(row, "collections", n, a, cx, move |v, from, to, cx| {
            v.change_collections(CollectionChange::Move(moved[from].id.clone(), to), cx)
        })
    });
    page.child(own).children(cards)
}

/// The handle to drag a card by, and what can be done with it.
fn actions(
    (list, n): (&'static str, usize),
    name: &str,
    a: &Desktop,
    cx: &Context<Player>,
    edit: impl Fn(&mut Player, &mut Context<Player>) + Clone + 'static,
    delete: impl Fn(&mut Player, &mut Context<Player>) + Clone + 'static,
) -> Div {
    let label = |key: &str| format!("{}: {name}", say(cx, key));
    let edit = small_icon(
        (list, n * 3 + 100_001),
        label("action_edit"),
        "material:edit",
        accent(a),
        cx,
        edit,
    );
    let delete = small_icon(
        (list, n * 3 + 100_002),
        label("action_delete"),
        "material:delete",
        ERROR,
        cx,
        delete,
    );
    div()
        .flex()
        .items_center()
        .gap(px(4.))
        .child(drag_handle(list, n, name.to_owned(), cx))
        .child(div().flex_1())
        .child(edit)
        .child(delete)
}

impl Player {
    fn confirm_delete_collection(&mut self, collection: Collection, cx: &mut Context<Self>) {
        let focus = cx.focus_handle();
        self.focus_soon(focus.clone(), cx);
        self.app().collection_delete = Some((collection, focus));
        cx.notify();
    }

    pub(in crate::desktop) fn close_collection_delete(
        &mut self,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let open = self.app().collection_delete.take().is_some();
        if open {
            self.focus.focus(window, cx);
            cx.notify();
        }
        open
    }
}

/// `NuvioStatusModal`: asks before a collection is deleted.
pub(in crate::desktop) fn delete_dialog(
    a: &Desktop,
    window: &gpui::Window,
    cx: &Context<Player>,
) -> Option<Stateful<Div>> {
    let (collection, focus) = a.collection_delete.as_ref()?;
    let message = text(
        cx,
        "collections_delete_message",
        "Delete \"%1$s\"? This cannot be undone.",
        &[Arg::Text(&collection.title)],
    );
    let close = |v: &mut Player, window: &mut gpui::Window, cx: &mut Context<Player>| {
        v.close_collection_delete(window, cx);
    };
    let id = collection.id.clone();
    let delete = move |v: &mut Player, window: &mut gpui::Window, cx: &mut Context<Player>| {
        v.close_collection_delete(window, cx);
        v.change_collections(CollectionChange::Delete(id.clone()), cx);
    };
    let panel = dialog::Panel {
        id: "collection-delete",
        title: say(cx, "collections_delete_title").into(),
        text: Some(message.into_any_element()),
        body: None,
        buttons: vec![
            dialog::Button::plain(tr(cx, "action_cancel", "Cancel"), close),
            dialog::Button::danger(tr(cx, "action_delete", "Delete"), delete),
        ],
    };
    Some(dialog::panel(panel, focus, close, a, window, cx))
}

/// The open page: its header, the part that scrolls and the bar under it.
pub(super) fn open(session: &Session, a: &Desktop, window: &gpui::Window, cx: &Context<Player>) -> Div {
    let new_folder = session.folder.as_ref().is_some_and(|open| {
        let mut known = session.collection.folders.iter();
        !known.any(|folder| folder.id == open.folder.id)
    });
    let name = match session.sheet {
        Sheet::Collection if session.draft.is_new() => "collections_new",
        Sheet::Collection => "collections_editor_edit_collection",
        Sheet::Folder if new_folder => "collections_editor_new_folder",
        Sheet::Folder => "collections_editor_edit_folder",
        Sheet::Catalogs => "collections_editor_select_catalogs",
        Sheet::Tmdb => "collections_editor_tmdb_sources",
        Sheet::Trakt if session.trakt.editing.is_some() => "collections_editor_edit_trakt_source",
        Sheet::Trakt => "collections_editor_trakt_sources",
    };
    let (content, bar) = match session.sheet {
        Sheet::Collection => collection(session, a, cx),
        Sheet::Folder => folder(session, a, cx),
        Sheet::Catalogs => (catalogs(session, a, cx), None),
        Sheet::Tmdb => picker::page(session, a, cx),
        Sheet::Trakt => {
            let (content, bar) = trakt::page(session, a, cx);
            (content, Some(bar))
        }
    };
    let scroll = &session.scrolls[session.sheet as usize];
    let list = div()
        .id("editor-page")
        .size_full()
        .overflow_y_scroll()
        .restrict_scroll_to_axis()
        .track_scroll(scroll)
        .child(content.px(px(16.)).pt(px(8.)).pb(px(24.)));
    let back = shell::colors(a).background.to_rgb_u32();
    let bar = bar.map(|bar| {
        div()
            .flex_none()
            .px(px(16.))
            .py(px(12.))
            .bg(rgb(back))
            .border_t_1()
            .border_color(rgba(0xffffff0f))
            .child(bar)
    });
    div()
        .size_full()
        .flex()
        .flex_col()
        .child(screen_header(say(cx, name), None, a, window, cx))
        .child(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(list)
                .child(scrollbar::vertical(
                    "editor-bar",
                    scroll,
                    scrollbar::Tone::themed(a),
                )),
        )
        .children(bar)
}

fn collection(session: &Session, a: &Desktop, cx: &Context<Player>) -> (Div, Option<Div>) {
    let edited = &session.collection;
    let pinned = edited.pin_to_top;
    let pin = switch(
        "collection-pin",
        say(cx, "collections_editor_pin_above"),
        say(cx, "collections_editor_pin_above_desc"),
        pinned,
        a,
        cx,
        move |v, cx| v.change_collection(|c| c.pin_to_top = !pinned, cx),
    );
    let modes = [
        ("TABBED_GRID", say(cx, "collections_editor_view_mode_tabs")),
        ("ROWS", say(cx, "collections_editor_view_mode_rows")),
    ];
    let modes = modes.into_iter().enumerate().map(|(n, (mode, name))| {
        let choose = move |v: &mut Player, cx: &mut Context<Player>| {
            v.change_collection(|c| c.view_mode = mode.into(), cx)
        };
        let chosen = edited.view_mode == mode;
        chip(("collection-mode", n), name, chosen, true, a, cx, choose)
    });
    let all = edited.show_all_tab;
    let all = switch(
        "collection-all",
        say(cx, "collections_editor_show_all_tab"),
        say(cx, "collections_editor_show_all_tab_desc"),
        all,
        a,
        cx,
        move |v, cx| v.change_collection(|c| c.show_all_tab = !all, cx),
    );
    let add = text_button(
        "folder-add",
        say(cx, "collections_editor_add_folder"),
        Some("material:roundedAdd"),
        a,
        cx,
        |v, cx| v.open_folder_page(None, cx),
    );
    let folders = div()
        .flex()
        .items_center()
        .justify_between()
        .child(section(say(cx, "collections_editor_folders")))
        .child(add);
    let name = say(cx, "collections_editor_placeholder_name");
    let backdrop = say(cx, "collections_editor_placeholder_backdrop");
    let page = gap(14.)
        .child(field(TITLE, "collection-title", name, a, cx))
        .child(field(BACKDROP, "collection-backdrop", backdrop, a, cx))
        .child(card(a).px(px(20.)).child(pin))
        .child(
            card(a)
                .child(title(say(cx, "collections_editor_view_mode")))
                .child(chips().children(modes)),
        )
        .child(card(a).px(px(20.)).child(all))
        .child(folders);
    let page = if edited.folders.is_empty() {
        page.child(
            card(a)
                .px(px(20.))
                .gap(px(8.))
                .child(title(say(cx, "collections_editor_folder_empty_title")))
                .child(large_note(say(cx, "collections_editor_folder_empty_subtitle"))),
        )
    } else {
        let cards = edited.folders.iter().enumerate();
        page.children(cards.map(|(n, folder)| folder_card(n, folder, a, cx)))
    };
    let label = if session.draft.is_new() {
        say(cx, "collections_editor_create_collection")
    } else {
        say(cx, "collections_editor_save_changes")
    };
    let ready = !session.saving && !a.fields.get(TITLE).trim().is_empty();
    let save = primary("collection-save", label, ready, a, cx, Player::save_collection);
    (page, Some(div().child(save)))
}

fn shape_name(shape: &str, cx: &gpui::App) -> String {
    match shape {
        "poster" => say(cx, "collections_editor_shape_poster").into(),
        "square" => say(cx, "collections_editor_shape_square").into(),
        "landscape" => say(cx, "collections_editor_shape_wide").into(),
        other => other.into(),
    }
}

fn folder_card(n: usize, folder: &CollectionFolder, a: &Desktop, cx: &Context<Player>) -> Div {
    let sources = match folder.sources.len() {
        0 => folder.catalog_sources.len(),
        own => own,
    } as i32;
    let shape = shape_name(&folder.tile_shape, cx);
    let about = text(
        cx,
        "collections_editor_source_count",
        "%1$d source(s) · %2$s",
        &[Arg::Number(sources), Arg::Text(&shape)],
    );
    let emoji = folder.cover_emoji.clone().map(|emoji| {
        words(22., 28.)
            .boxed()
            .flex_none()
            .size(px(40.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(8.))
            .bg(rgba(accent(a) << 8 | 0x1f))
            .child(emoji)
    });
    let head = div()
        .flex()
        .items_center()
        .gap(px(12.))
        .min_w_0()
        .children(emoji)
        .child(
            gap(2.)
                .flex_1()
                .min_w_0()
                .child(title(folder.title.clone()).truncate())
                .child(note(about)),
        );
    let id = folder.id.clone();
    let row = card(a).px(px(20.)).gap(px(8.)).child(head).child(actions(
        ("folders", n),
        &folder.title,
        a,
        cx,
        move |v, cx| v.open_folder_page(Some(n), cx),
        move |v, cx| v.change_collection(|c| c.folders.retain(|folder| folder.id != id), cx),
    ));
    drop_target(row, "folders", n, a, cx, |v, from, to, cx| {
        v.change_collection(
            |collection| {
                if from < collection.folders.len() {
                    let moved = collection.folders.remove(from);
                    let to = to.min(collection.folders.len());
                    collection.folders.insert(to, moved);
                }
            },
            cx,
        )
    })
}

impl Player {
    fn change_collection(&mut self, change: impl FnOnce(&mut Collection), cx: &mut Context<Self>) {
        if let Some(session) = self.app().editing() {
            change(&mut session.collection);
        }
        cx.notify();
    }
    fn open_catalogs_page(&mut self, cx: &mut Context<Self>) {
        if let Some(session) = self.app().editing() {
            session.show(Sheet::Catalogs);
        }
        cx.notify();
    }
    fn choose_genre(&mut self, genre: Option<String>, cx: &mut Context<Self>) {
        if let Some(session) = self.app().editing()
            && let Some(n) = session.genre.take()
            && let Some(source) = session
                .folder
                .as_mut()
                .and_then(|open| open.folder.sources.get_mut(n))
        {
            source.genre = genre;
        }
        cx.notify();
    }
}

fn appearance(open: &Folder, a: &Desktop, cx: &Context<Player>) -> [Div; 2] {
    let covers = [
        (Cover::None, say(cx, "collections_editor_cover_none")),
        (Cover::Emoji, say(cx, "collections_editor_cover_emoji")),
        (Cover::Picture, say(cx, "collections_editor_cover_image_url")),
    ];
    let covers = covers.into_iter().enumerate().map(|(n, (cover, name))| {
        let choose = move |v: &mut Player, cx: &mut Context<Player>| v.choose_cover(cover, cx);
        chip(
            ("folder-cover", n),
            name,
            open.cover == cover,
            false,
            a,
            cx,
            choose,
        )
    });
    let emoji = (open.cover == Cover::Emoji).then(|| {
        let name = say(cx, "collections_editor_cover_emoji");
        div().w(px(100.)).child(field(EMOJI, "folder-emoji", name, a, cx))
    });
    let picture = (open.cover == Cover::Picture).then(|| {
        let name = say(cx, "collections_editor_cover_image_url");
        field(COVER, "folder-cover-url", name, a, cx)
    });
    let gif = say(cx, "collections_editor_placeholder_gif");
    let cover = card(a)
        .child(
            gap(8.)
                .child(title(say(cx, "collections_editor_cover")))
                .child(chips().children(covers)),
        )
        .children(emoji)
        .children(picture)
        .child(field(GIF, "folder-gif", gif, a, cx));
    let shapes = ["poster", "square", "landscape"].into_iter().enumerate();
    let shapes = shapes.map(|(n, shape)| {
        let choose = move |v: &mut Player, cx: &mut Context<Player>| {
            v.change_folder(|folder| folder.tile_shape = shape.into(), cx)
        };
        let chosen = open.folder.tile_shape == shape;
        chip(
            ("folder-shape", n),
            shape_name(shape, cx),
            chosen,
            true,
            a,
            cx,
            choose,
        )
    });
    let (moves, hides) = (open.folder.mobile_focus_gif_enabled, open.folder.hide_title);
    let shape = card(a)
        .child(
            gap(8.)
                .child(title(say(cx, "collections_editor_tile_shape")))
                .child(chips().children(shapes)),
        )
        .child(switch(
            "folder-moves",
            say(cx, "collections_editor_show_gif_when_configured"),
            say(cx, "collections_editor_show_gif_when_configured_desc"),
            moves,
            a,
            cx,
            move |v, cx| v.change_folder(|folder| folder.mobile_focus_gif_enabled = !moves, cx),
        ))
        .child(switch(
            "folder-hides",
            say(cx, "collections_editor_hide_title"),
            say(cx, "collections_editor_hide_title_desc"),
            hides,
            a,
            cx,
            move |v, cx| v.change_folder(|folder| folder.hide_title = !hides, cx),
        ));
    [cover, shape]
}

fn folder(session: &Session, a: &Desktop, cx: &Context<Player>) -> (Div, Option<Div>) {
    let Some(open) = &session.folder else {
        return (div(), None);
    };
    let [cover, shape] = appearance(open, a, cx);
    let plus = Some("material:roundedAdd");
    let adds = div()
        .flex()
        .flex_wrap()
        .justify_end()
        .gap(px(4.))
        .child(text_button(
            "add-tmdb",
            say(cx, "source_tmdb"),
            plus,
            a,
            cx,
            Player::open_tmdb_picker,
        ))
        .child(text_button(
            "add-trakt",
            say(cx, "collections_editor_add_trakt_source"),
            plus,
            a,
            cx,
            |v, cx| v.open_trakt_picker(None, cx),
        ))
        .child(text_button(
            "add-catalog",
            say(cx, "collections_editor_add_catalog"),
            plus,
            a,
            cx,
            Player::open_catalogs_page,
        ));
    let sources = div()
        .flex()
        .items_center()
        .justify_between()
        .child(section(say(cx, "collections_editor_section_catalog_sources")))
        .child(adds);
    let name = say(cx, "collections_editor_placeholder_folder");
    let page = gap(14.)
        .child(card(a).child(note(say(cx, "collections_editor_folder_editor_help"))))
        .child(section(say(cx, "collections_editor_section_basics")))
        .child(card(a).child(field(FOLDER, "folder-title", name, a, cx)))
        .child(section(say(cx, "collections_editor_section_appearance")))
        .child(cover)
        .child(shape)
        .child(sources);
    let page = if open.folder.sources.is_empty() {
        page.child(
            card(a)
                .child(title(say(cx, "collections_editor_catalog_sources_empty_title")))
                .child(note(say(cx, "collections_editor_catalog_sources_empty_subtitle"))),
        )
    } else {
        let cards = open.folder.sources.iter().enumerate();
        page.child(gap(10.).children(cards.map(|(n, source)| source_card(n, source, session, a, cx))))
    };
    let ready = !a.fields.get(FOLDER).trim().is_empty();
    let label = say(cx, "collections_editor_save");
    let save = primary("folder-save", label, ready, a, cx, Player::save_folder);
    (page, Some(div().child(save)))
}

fn source_card(
    n: usize,
    source: &CollectionSource,
    session: &Session,
    a: &Desktop,
    cx: &Context<Player>,
) -> Div {
    let own = source.title.clone().filter(|title| !title.trim().is_empty());
    let catalog = session.catalogs.iter().find(|catalog| catalog.is(source));
    let (name, provider, about) = if source.is_tmdb() {
        let tmdb = say(cx, "source_tmdb").to_owned();
        (
            own.unwrap_or_else(|| tmdb.clone()),
            tmdb,
            picker::about(source, cx),
        )
    } else if source.is_trakt() {
        let trakt = say(cx, "source_trakt").to_owned();
        (
            own.unwrap_or_else(|| trakt.clone()),
            trakt,
            trakt::about(source, cx),
        )
    } else {
        let id = source.catalog_id.clone().unwrap_or_default();
        let kind = home::capitalized(source.kind.as_deref().unwrap_or_default());
        let about = format!("{kind} · {id}");
        match catalog {
            Some(catalog) => (catalog.title.clone(), catalog.addon_name.clone(), about),
            None => (
                own.unwrap_or(id),
                source.addon_id.clone().unwrap_or_default(),
                about,
            ),
        }
    };
    let edit = source.is_trakt().then(|| {
        let label = format!("{}: {name}", say(cx, "action_edit"));
        small_icon(
            ("source-edit", n),
            label,
            "material:roundedEdit",
            accent(a),
            cx,
            move |v, cx| v.open_trakt_picker(Some(n), cx),
        )
    });
    let label = format!("{}: {name}", say(cx, "action_remove"));
    let remove = small_icon(
        ("source-remove", n),
        label,
        "nav-close",
        ERROR,
        cx,
        move |v, cx| {
            v.change_folder(
                |folder| {
                    if n < folder.sources.len() {
                        folder.sources.remove(n);
                    }
                },
                cx,
            )
        },
    );
    let head = div()
        .flex()
        .items_center()
        .gap(px(12.))
        .child(
            gap(2.)
                .flex_1()
                .min_w_0()
                .child(title(name).truncate())
                .child(note(provider).truncate()),
        )
        .children(edit)
        .child(remove);
    let genres = catalog
        .filter(|catalog| !catalog.genres.is_empty())
        .map(|catalog| {
            let now = match &source.genre {
                Some(genre) => genre.clone(),
                None if catalog.requires_genre => say(cx, "collections_editor_select_genre").into(),
                None => say(cx, "collections_editor_all_genres").into(),
            };
            let open = move |v: &mut Player, cx: &mut Context<Player>| {
                let a = v.app();
                a.fields.focus = None;
                if let Some(session) = a.editing() {
                    session.genre = Some(n);
                    session.genre_scroll.set_offset(Default::default());
                }
                cx.notify();
            };
            let filter = say(cx, "collections_editor_genre_filter");
            press(("source-genre", n), format!("{filter}: {now}"), cx, open)
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .rounded(px(8.))
                .child(
                    gap(2.)
                        .flex_1()
                        .min_w_0()
                        .child(
                            note(filter)
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgb(dialog::TEXT)),
                        )
                        .child(note(now)),
                )
                .child(
                    words(14., 18.)
                        .px(px(8.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(accent(a)))
                        .child(say(cx, "collections_editor_choose_genre")),
                )
        });
    card(a)
        .px(px(20.))
        .gap(px(10.))
        .child(head)
        .child(note(about))
        .children(genres)
}

fn catalogs(session: &Session, a: &Desktop, cx: &Context<Player>) -> Div {
    let sources = session.folder.as_ref();
    let sources = sources
        .map(|open| open.folder.sources.as_slice())
        .unwrap_or_default();
    let has = |catalog: &CatalogChoice| sources.iter().any(|source| catalog.is(source));
    let addons = |source: &&CollectionSource| source.addon_catalog_source().is_some();
    let chosen = [Arg::Number(sources.iter().filter(addons).count() as i32)];
    let chosen = text(cx, "collections_editor_selected_count", "%1$d selected", &chosen);
    let head = card(a)
        .px(px(20.))
        .gap(px(6.))
        .child(large_note(say(
            cx,
            "collections_editor_select_catalogs_description",
        )))
        .child(
            note(chosen)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(accent(a))),
        );
    let mut names: Vec<&str> = Vec::new();
    for catalog in &session.catalogs {
        if !names.contains(&catalog.addon_name.as_str()) {
            names.push(&catalog.addon_name);
        }
    }
    let panels = names.into_iter().map(|name| {
        let own = || {
            let all = session.catalogs.iter().enumerate();
            all.filter(move |(_, catalog)| catalog.addon_name == name)
        };
        let chosen = own().filter(|(_, catalog)| has(catalog)).count() as i32;
        let about = if chosen > 0 {
            let chosen = [Arg::Number(chosen)];
            text(
                cx,
                "collections_editor_catalog_selected_count",
                "%1$d selected",
                &chosen,
            )
        } else {
            let all = [Arg::Number(own().count() as i32)];
            text(cx, "collections_editor_catalog_count", "%1$d catalogs", &all)
        };
        let rows = own().map(|(n, catalog)| {
            let toggle = move |v: &mut Player, cx: &mut Context<Player>| v.toggle_catalog(n, cx);
            let kind = Some(home::capitalized(&catalog.kind));
            option(
                ("folder-catalog", n),
                catalog.title.clone(),
                kind,
                has(catalog),
                a,
                cx,
                toggle,
            )
        });
        panel(name.to_owned(), Some(about), a).child(gap(4.).children(rows))
    });
    gap(14.).child(head).children(panels)
}

/// `CollectionGenrePickerSheet`.
pub(super) fn genres(
    session: &Session,
    a: &Desktop,
    height: f32,
    cx: &Context<Player>,
) -> Option<Stateful<Div>> {
    let source = session.folder.as_ref()?.folder.sources.get(session.genre?)?;
    let catalog = session.catalogs.iter().find(|catalog| catalog.is(source))?;
    let every = (!catalog.requires_genre).then_some(None);
    let choices = every.into_iter().chain(catalog.genres.iter().cloned().map(Some));
    let rows = choices.enumerate().map(|(n, genre)| {
        let every = say(cx, "collections_editor_all_genres");
        let name = genre.clone().unwrap_or_else(|| every.into());
        let chosen = source.genre == genre;
        let choose = move |v: &mut Player, cx: &mut Context<Player>| v.choose_genre(genre.clone(), cx);
        option(("genre-option", n), name, None, chosen, a, cx, choose)
    });
    let head = gap(4.)
        .flex_none()
        .child(
            words(22., 28.)
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(dialog::TEXT))
                .child(say(cx, "collections_editor_genre_filter")),
        )
        .child(note(catalog.title.clone()));
    let list = gap(8.)
        .id("genre-list")
        .min_h_0()
        .overflow_y_scroll()
        .steer_by(&session.genre_scroll, gpui::Axis::Vertical)
        .children(rows);
    let content = gap(12.).px(px(20.)).pb(px(20.)).child(head).child(list);
    let close = |v: &mut Player, cx: &mut Context<Player>| {
        if let Some(session) = v.app().editing() {
            session.genre = None;
        }
        cx.notify();
    };
    let label = say(cx, "collections_editor_genre_filter");
    Some(sheet::sheet("genre-sheet", label, height, close, content, a, cx))
}
