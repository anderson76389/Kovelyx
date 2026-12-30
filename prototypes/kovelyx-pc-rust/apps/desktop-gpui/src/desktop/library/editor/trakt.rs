//! The page that adds public Trakt lists to a folder (`TraktSourcePickerScreen`).
use super::{
    parts::{chip, chips, field, labelled, note, option, panel, say, section},
    picker::{Media, titled},
    *,
};
use crate::desktop::Lines;
use crate::services::library::editor::source;
use nuvio_core::collections::{
    CollectionSourceError as Failure, TRAKT_LIST_SORTS, normalize_trakt_list_sort, normalize_trakt_sort_how,
};
use nuvio_trackers::trakt_public_list::TraktPublicListSearchResult;

const INPUT: Field = Field::Form(9);
const NAME: Field = Field::Form(10);

/// `TraktListResult`.
#[derive(Clone)]
struct Found {
    id: i64,
    name: String,
    about: String,
    cover: Option<String>,
}
#[derive(Default)]
pub(super) struct Trakt {
    /// The source of the folder that is being changed.
    pub(super) editing: Option<usize>,
    media: Media,
    sort: Option<&'static str>,
    descending: bool,
    found: Vec<Found>,
    trending: Vec<Found>,
    popular: Vec<Found>,
    /// What went wrong, and the text it was about.
    error: Option<(String, String)>,
    run: u64,
}
impl Trakt {
    fn sort(&self) -> &'static str {
        self.sort.unwrap_or(TRAKT_LIST_SORTS[0])
    }
}

/// `toPublicListResult`.
fn found(raw: TraktPublicListSearchResult, cx: &gpui::App) -> Found {
    let items = raw.item_count.map(|count| {
        let count = [Arg::Number(count as i32)];
        text(cx, "collections_trakt_list_items_count", "%1$d items", &count)
    });
    let likes = raw.like_count.map(|count| {
        let count = [Arg::Number(count as i32)];
        text(cx, "collections_trakt_list_likes_count", "%1$d likes", &count)
    });
    let owner = raw.owner.filter(|owner| !owner.is_empty());
    let about: Vec<String> = [owner, items, likes].into_iter().flatten().collect();
    let nameless = || {
        let number = [Arg::Number(raw.trakt_list_id as i32)];
        text(
            cx,
            "collections_editor_trakt_fallback_title",
            "Trakt List %1$d",
            &number,
        )
    };
    Found {
        id: raw.trakt_list_id,
        name: raw.name.unwrap_or_else(nameless),
        about: if about.is_empty() {
            say(cx, "collections_trakt_public_list").into()
        } else {
            about.join(" • ")
        },
        cover: raw.cover_image_url,
    }
}

/// `isTraktListIdentifierInput`: a number, an address or an `id=` in one.
fn names_a_list(input: &str) -> bool {
    let has = |mark: &str| {
        let rest = input.split_once(mark).map(|(_, rest)| rest);
        rest.is_some_and(|rest| !rest.is_empty() && !rest.starts_with(['&', '#', '/']))
    };
    input.parse::<i64>().is_ok() || input.to_lowercase().contains("trakt.tv/") || has("?id=") || has("&id=")
}

fn sort_name(sort: &str, cx: &gpui::App) -> &'static str {
    let key = match sort {
        "added" => "collections_editor_trakt_sort_recently_added",
        "title" => "collections_editor_trakt_sort_title",
        "released" => "collections_editor_trakt_sort_released",
        "runtime" => "collections_editor_trakt_sort_runtime",
        "popularity" => "collections_editor_trakt_sort_popular",
        "percentage" => "collections_editor_trakt_sort_percentage",
        "votes" => "collections_editor_trakt_sort_votes",
        _ => "collections_editor_trakt_sort_list_order",
    };
    say(cx, key)
}

/// `traktSourceSubtitle`.
pub(super) fn about(source: &CollectionSource, cx: &gpui::App) -> String {
    let id = source.trakt_list_id.map(|id| id.to_string()).unwrap_or_default();
    let key = "collections_editor_trakt_list_id_format";
    let id = text(cx, key, "ID %1$s", &[Arg::Text(&id)]);
    let way = match normalize_trakt_sort_how(source.sort_how.as_deref()) {
        "desc" => say(cx, "collections_editor_trakt_descending"),
        _ => say(cx, "collections_editor_trakt_ascending"),
    };
    let sort = sort_name(normalize_trakt_list_sort(source.sort_by.as_deref()), cx);
    [Media::of(source).name(cx), sort, way, &id].join(" • ")
}

impl Player {
    /// `showTraktSourcePicker`, or `editTraktSource` for a source of the folder.
    pub(super) fn open_trakt_picker(&mut self, editing: Option<usize>, cx: &mut Context<Self>) {
        let a = self.app();
        let Some(session) = a.collection_draft.as_mut() else {
            return;
        };
        let known = editing.and_then(|n| session.folder.as_ref()?.folder.sources.get(n));
        let known = known.filter(|source| source.is_trakt()).cloned();
        let last = std::mem::take(&mut session.trakt);
        let trakt = &mut session.trakt;
        trakt.media = Media::Both;
        trakt.run = last.run + 1;
        (trakt.trending, trakt.popular) = (last.trending, last.popular);
        let (mut input, mut name) = (String::new(), String::new());
        if let Some(source) = known {
            trakt.editing = editing;
            trakt.media = Media::of(&source);
            trakt.sort = Some(normalize_trakt_list_sort(source.sort_by.as_deref()));
            trakt.descending = normalize_trakt_sort_how(source.sort_how.as_deref()) == "desc";
            input = source.trakt_list_id.map(|id| id.to_string()).unwrap_or_default();
            name = source.title.unwrap_or_default();
        }
        session.show(Sheet::Trakt);
        *a.fields.get_mut(INPUT) = input;
        *a.fields.get_mut(NAME) = name;
        a.fields.focus_on(INPUT);
        self.read_featured_lists(cx);
        cx.notify();
    }

    /// The Trakt page, unless it asked for something else since.
    fn trakt_page(&mut self, run: u64) -> Option<&mut Trakt> {
        let session = self.desktop.as_mut()?.editing()?;
        Some(&mut session.trakt).filter(|trakt| trakt.run == run)
    }

    /// `loadTraktFeaturedLists`: a failure keeps the lists that were there.
    fn read_featured_lists(&mut self, cx: &mut Context<Self>) {
        let a = self.app();
        let Some(data) = a.data.clone() else { return };
        let Some(run) = a.editing().map(|session| session.trakt.run) else {
            return;
        };
        let work = rt().spawn(async move {
            futures::join!(data.trakt_featured_lists(true), data.trakt_featured_lists(false))
        });
        cx.spawn(async move |this, cx| {
            let Ok((trending, popular)) = work.await else {
                return;
            };
            let _ = this.update(cx, |v, cx| {
                let Some(trakt) = v.trakt_page(run) else { return };
                let mut error = None;
                for (lists, place) in [(trending, &mut trakt.trending), (popular, &mut trakt.popular)] {
                    match lists {
                        Ok(lists) => *place = lists.into_iter().map(|list| found(list, cx)).collect(),
                        Err(why) => {
                            error.get_or_insert(why);
                        }
                    }
                }
                if let (None, Some(why)) = (&trakt.error, error) {
                    let why = source_failure(&why, "collections_trakt_request_failed", cx);
                    trakt.error = Some((why, String::new()));
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn trakt_failed(&mut self, why: String, cx: &mut Context<Self>) {
        let a = self.app();
        let about = a.fields.get(INPUT).to_owned();
        if let Some(session) = a.editing() {
            session.trakt.error = Some((why, about));
        }
        cx.notify();
    }

    /// `searchTraktLists`.
    fn search_trakt_lists(&mut self, cx: &mut Context<Self>) {
        let a = self.app();
        let Some(data) = a.data.clone() else { return };
        let query = a.fields.get(INPUT).trim().to_owned();
        if query.is_empty() {
            let why = say(cx, "collections_editor_trakt_input_required");
            return self.trakt_failed(why.into(), cx);
        }
        let Some(session) = a.editing() else { return };
        session.trakt.run += 1;
        let run = session.trakt.run;
        let work = rt().spawn(async move {
            if !names_a_list(&query) {
                return data.trakt_lists(&query).await;
            }
            let about = data.trakt_list_about(&query).await?;
            let missing = || Failure::key("collections_editor_trakt_load_error");
            Ok(vec![TraktPublicListSearchResult {
                trakt_list_id: about.trakt_list_id.ok_or_else(missing)?,
                name: about.title,
                owner: None,
                item_count: None,
                like_count: None,
                cover_image_url: about.cover_image_url,
                sort_by: None,
                sort_how: None,
            }])
        });
        cx.spawn(async move |this, cx| {
            let Ok(lists) = work.await else { return };
            let _ = this.update(cx, |v, cx| {
                let Some(trakt) = v.trakt_page(run) else { return };
                trakt.error = None;
                trakt.found.clear();
                let why = match lists {
                    Ok(lists) if lists.is_empty() => {
                        say(cx, "collections_editor_trakt_no_lists_found").to_owned()
                    }
                    Ok(lists) => {
                        trakt.found = lists.into_iter().map(|list| found(list, cx)).collect();
                        return cx.notify();
                    }
                    Err(why) => source_failure(&why, "collections_editor_trakt_load_error", cx),
                };
                v.trakt_failed(why, cx);
            });
        })
        .detach();
        cx.notify();
    }

    /// `addTraktSourceFromInput`: the list is looked up first.
    fn add_typed_trakt_list(&mut self, cx: &mut Context<Self>) {
        let a = self.app();
        let Some(data) = a.data.clone() else { return };
        let input = a.fields.get(INPUT).trim().to_owned();
        if input.is_empty() {
            let why = say(cx, "collections_editor_trakt_id_url_required");
            return self.trakt_failed(why.into(), cx);
        }
        let Some(session) = a.editing() else { return };
        session.trakt.run += 1;
        let run = session.trakt.run;
        let work = rt().spawn(async move { data.trakt_list_about(&input).await });
        cx.spawn(async move |this, cx| {
            let Ok(about) = work.await else { return };
            let _ = this.update(cx, |v, cx| {
                if v.trakt_page(run).is_none() {
                    return;
                }
                let about = about.and_then(|about| {
                    let missing = || Failure::key("collections_editor_trakt_load_error");
                    Ok((about.trakt_list_id.ok_or_else(missing)?, about))
                });
                match about {
                    Ok((id, about)) => {
                        let nameless = || {
                            let (key, id) = ("collections_editor_trakt_list_title_format", id.to_string());
                            text(cx, key, "Trakt List %1$s", &[Arg::Text(&id)])
                        };
                        let name = about.title.unwrap_or_else(nameless);
                        v.add_trakt_list(id, name, about.cover_image_url, cx);
                    }
                    Err(why) => {
                        let why = source_failure(&why, "collections_editor_trakt_load_error", cx);
                        v.trakt_failed(why, cx);
                    }
                }
            });
        })
        .detach();
    }

    fn add_trakt_list(&mut self, id: i64, name: String, cover: Option<String>, cx: &mut Context<Self>) {
        let a = self.app();
        let own = a.fields.get(NAME).to_owned();
        let name = if own.trim().is_empty() { name } else { own };
        let Some(session) = a.collection_draft.as_mut() else {
            return;
        };
        let Some(folder) = session.folder_id() else {
            return;
        };
        let trakt = &session.trakt;
        let suffixes = [
            say(cx, "collections_editor_media_movies_suffix"),
            say(cx, "collections_editor_media_series_suffix"),
        ];
        let several = trakt.media == Media::Both;
        let sources = trakt.media.each().iter().map(|media| CollectionSource {
            title: Some(titled(&name, *media, several, suffixes)),
            trakt_list_id: Some(id),
            media_type: Some(media.key().into()),
            sort_by: Some(trakt.sort().into()),
            sort_how: Some(if trakt.descending { "desc" } else { "asc" }.into()),
            ..source("trakt")
        });
        let (sources, replaced) = (sources.collect(), trakt.editing);
        if self.add_sources(&folder, sources, cover, replaced) {
            self.editor_back(cx);
        }
    }

    fn change_trakt(&mut self, change: impl FnOnce(&mut Trakt), cx: &mut Context<Self>) {
        if let Some(session) = self.app().editing() {
            change(&mut session.trakt);
        }
        cx.notify();
    }
}

fn texts(trakt: &Trakt, a: &Desktop, cx: &Context<Player>) -> Div {
    let error = trakt.error.as_ref();
    let error = error.filter(|(_, about)| about.is_empty() || about == a.fields.get(INPUT));
    let error = error.map(|(why, _)| note(why.clone()).text_color(rgb(parts::ERROR)));
    let placeholder = say(cx, "collections_editor_trakt_input_placeholder");
    let input = field(INPUT, "trakt-input", placeholder, a, cx);
    let placeholder = say(cx, "collections_editor_trakt_title_placeholder");
    let name = field(NAME, "trakt-title", placeholder, a, cx);
    parts::card(a)
        .child(labelled(
            say(cx, "collections_editor_trakt_list"),
            input,
            say(cx, "collections_editor_trakt_input_helper"),
        ))
        .child(labelled(
            say(cx, "collections_editor_tmdb_display_title"),
            name,
            say(cx, "collections_editor_tmdb_title_helper"),
        ))
        .children(error)
}

fn sorting(trakt: &Trakt, a: &Desktop, cx: &Context<Player>) -> Div {
    let sorts = TRAKT_LIST_SORTS.into_iter().enumerate().map(|(n, sort)| {
        let (id, chosen) = (("trakt-sort", n), trakt.sort() == sort);
        let choose = move |v: &mut Player, cx: &mut Context<Player>| {
            v.change_trakt(|trakt| trakt.sort = Some(sort), cx)
        };
        chip(id, sort_name(sort, cx), chosen, false, a, cx, choose)
    });
    let ways = [
        say(cx, "collections_editor_trakt_ascending"),
        say(cx, "collections_editor_trakt_descending"),
    ];
    let ways = ways.into_iter().enumerate().map(|(n, name)| {
        let descending = n == 1;
        let choose = move |v: &mut Player, cx: &mut Context<Player>| {
            v.change_trakt(|trakt| trakt.descending = descending, cx)
        };
        chip(
            ("trakt-way", n),
            name,
            trakt.descending == descending,
            false,
            a,
            cx,
            choose,
        )
    });
    let direction = div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(note(say(cx, "collections_editor_trakt_direction")))
        .child(chips().children(ways));
    panel(say(cx, "collections_editor_tmdb_sort"), None, a)
        .child(chips().children(sorts))
        .child(direction)
}

/// The page, and the bar under it.
pub(super) fn page(session: &Session, a: &Desktop, cx: &Context<Player>) -> (Div, Div) {
    let trakt = &session.trakt;
    let media = picker::media_chips("trakt-media", trakt.media, a, cx, |v, media, cx| {
        v.change_trakt(|trakt| trakt.media = media, cx)
    });
    let mut content = div()
        .flex()
        .flex_col()
        .gap(px(14.))
        .child(texts(trakt, a, cx))
        .child(panel(say(cx, "collections_editor_tmdb_type"), None, a).child(media))
        .child(sorting(trakt, a, cx));
    let results = [
        (
            say(cx, "collections_editor_trakt_search_results"),
            "trakt-found",
            &trakt.found,
        ),
        (
            say(cx, "collections_editor_trakt_trending"),
            "trakt-trending",
            &trakt.trending,
        ),
        (
            say(cx, "collections_editor_trakt_popular"),
            "trakt-popular",
            &trakt.popular,
        ),
    ];
    for (title, id, lists) in results.into_iter().filter(|(_, _, lists)| !lists.is_empty()) {
        content = content.child(section(title.to_uppercase()).down(4.).under(2.));
        for (n, list) in lists.iter().enumerate() {
            let chosen = list.clone();
            let add = move |v: &mut Player, cx: &mut Context<Player>| {
                v.add_trakt_list(chosen.id, chosen.name.clone(), chosen.cover.clone(), cx)
            };
            let about = Some(list.about.clone());
            content = content.child(option((id, n), list.name.clone(), about, false, a, cx, add));
        }
    }
    let label = if trakt.editing.is_some() {
        say(cx, "collections_editor_save")
    } else {
        say(cx, "collections_editor_add_source")
    };
    let typed = !a.fields.get(INPUT).trim().is_empty();
    let add = parts::primary("source-add", label, typed, a, cx, Player::add_typed_trakt_list);
    let bar = picker::action_bar(Some(Player::search_trakt_lists), add, a, cx);
    (content, bar)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_is_named_by_its_number_or_address() {
        assert!(names_a_list("123") && names_a_list("https://Trakt.tv/lists/9"));
        assert!(names_a_list("https://x.invalid/?a=1&id=7"));
        assert!(!names_a_list("rainy days") && !names_a_list("https://x.invalid/?id=&b=1"));
    }
}
