//! Native people, credits, production companies, networks and related collections.
use super::*;
use gpui::Div;
use std::rc::Rc;
mod credits;
mod entity;
mod person_screen;
use nuvio_metadata::tmdb::metadata::{PersonDetail, TmdbEntityBrowseData, TmdbEntityKind};

#[derive(Clone)]
pub(super) enum Query {
    Person {
        id: i64,
        label: String,
        prefer_crew: bool,
    },
    Entity {
        id: i64,
        label: String,
        kind: TmdbEntityKind,
        source: String,
    },
}
impl Query {
    pub(super) fn entity(id: i64, label: String, kind: TmdbEntityKind, source: &str) -> Self {
        Self::Entity {
            id,
            label,
            kind,
            source: source.to_owned(),
        }
    }
    fn label(&self) -> &str {
        match self {
            Self::Person { label, .. } | Self::Entity { label, .. } => label,
        }
    }
}

#[derive(Clone)]
enum Status {
    Loading,
    Person(Box<PersonDetail>),
    Entity(TmdbEntityBrowseData),
    Unavailable(String),
}

#[derive(Clone)]
pub(super) struct BrowsePage {
    query: Query,
    status: Status,
    person: Option<Rc<person_screen::State>>,
    entity: Rc<entity::State>,
}

/// Who or what a page is about.
pub(super) fn subject(page: &BrowsePage) -> i64 {
    match &page.query {
        Query::Person { id, .. } | Query::Entity { id, .. } => *id,
    }
}

impl Player {
    pub(super) fn open_people(&mut self, query: Query, cx: &mut Context<Self>) {
        self.start_people(query, true, cx)
    }
    // BrowsePage is retained in the existing UI-only Arc back stack. Person's
    // native scroll/focus handles are UI-thread objects, not worker-job data.
    #[allow(clippy::arc_with_non_send_sync)]
    fn start_people(&mut self, query: Query, push: bool, cx: &mut Context<Self>) {
        let Some(data) = self.app().data.clone() else {
            return;
        };
        let person = if let Query::Person { id, .. } = &query {
            let photo = match &self.app().page {
                Page::Details(meta) => meta
                    .cast
                    .iter()
                    .find(|p| p.tmdb_id == Some(*id))
                    .and_then(|p| p.photo.clone()),
                Page::People(old)
                    if matches!(&old.query, Query::Person { id: old_id, .. } if old_id == id) =>
                {
                    old.person
                        .as_ref()
                        .filter(|state| state.owns(&data))
                        .and_then(|state| state.initial_photo.clone())
                }
                _ => None,
            };
            Some(Rc::new(person_screen::State::new(&data, photo)))
        } else {
            None
        };
        let entity = Rc::new(entity::State::default());
        self.app().navigate(
            Page::People(Arc::new(BrowsePage {
                query: query.clone(),
                status: Status::Loading,
                person: person.clone(),
                entity: entity.clone(),
            })),
            push,
        );
        let job = query.clone();
        self.job(
            async move {
                let result = match &job {
                    Query::Person { id, prefer_crew, .. } => data
                        .person_metadata(*id, *prefer_crew)
                        .await
                        .map(|p| Status::Person(Box::new(p))),
                    Query::Entity {
                        id,
                        label,
                        kind,
                        source,
                    } => data
                        .entity_metadata(*kind, *id, source, label)
                        .await
                        .map(Status::Entity),
                };
                let status = result.unwrap_or_else(Status::Unavailable);
                let projection = match &status {
                    Status::Person(p) => Some(person_screen::project(p)),
                    _ => None,
                };
                Ok((status, projection))
            },
            cx,
            move |v, (status, projection), cx| {
                if person.as_ref().is_some_and(|state| {
                    !v.app().data.as_ref().is_some_and(|data| state.owns(data))
                }) {
                    return;
                }
                if let Some((state, projection)) = person.as_ref().zip(projection) {
                    *state.projection.borrow_mut() = projection;
                }
                v.app().page = Page::People(Arc::new(BrowsePage {
                    query,
                    status,
                    person,
                    entity,
                }));
                cx.notify()
            },
        );
    }

    fn current_person(&mut self, state: &Rc<person_screen::State>) -> Option<Arc<BrowsePage>> {
        let a = self.app();
        let data = a.data.as_ref()?;
        let Page::People(page) = &a.page else {
            return None;
        };
        (page.person.as_ref().is_some_and(|p| Rc::ptr_eq(p, state)) && state.owns(data))
            .then(|| page.clone())
    }
    fn open_person_credit(&mut self, state: &Rc<person_screen::State>, index: usize, cx: &mut Context<Self>) {
        let Some(page) = self.current_person(state) else {
            return;
        };
        let Status::Person(p) = &page.status else {
            return;
        };
        let Some(item) = person_screen::credit(p, index) else {
            return;
        };
        if !item.id.is_empty() && matches!(item.kind.as_str(), "movie" | "series") {
            self.open_details(item.kind.clone(), item.id.clone(), cx);
        }
    }
    fn toggle_person_bio(&mut self, state: &Rc<person_screen::State>, cx: &mut Context<Self>) {
        if self.current_person(state).is_some() {
            state.toggle();
            cx.notify();
        }
    }
    fn back_person(&mut self, state: &Rc<person_screen::State>, cx: &mut Context<Self>) {
        if self.current_person(state).is_some() {
            self.back_screen(cx);
        }
    }
    fn retry_person(&mut self, state: &Rc<person_screen::State>, cx: &mut Context<Self>) {
        if let Some(page) = self.current_person(state) {
            self.start_people(page.query.clone(), false, cx);
        }
    }
    fn person_settings(&mut self, state: &Rc<person_screen::State>, cx: &mut Context<Self>) {
        if self.current_person(state).is_some() {
            self.open_metadata_preferences(cx);
        }
    }

    /// Adds the next titles of a row, once: what does not answer leaves the row as it is.
    pub(super) fn next_entity_page(&mut self, index: usize, cx: &mut Context<Self>) {
        let a = self.app();
        let Some(data) = a.data.clone() else { return };
        let Page::People(view) = a.page.clone() else {
            return;
        };
        let Query::Entity { id, kind, .. } = view.query else {
            return;
        };
        let Status::Entity(ref current) = view.status else {
            return;
        };
        let Some(rail) = current.rails.get(index) else {
            return;
        };
        let (media, rail_type, page) = (rail.media_type, rail.rail_type, rail.current_page + 1);
        if !rail.has_more || page > 10 || !view.entity.asks(index, page) {
            return;
        }
        let state = view.entity.clone();
        cx.spawn(async move |this, cx| {
            let work = async move { data.entity_rail_page(kind, id, media, rail_type, page).await };
            let Ok(Ok(next)) = rt().spawn(work).await else {
                return;
            };
            let _ = this.update(cx, |v, cx| {
                let Page::People(ref mut page_data) = v.app().page else {
                    return;
                };
                if !Rc::ptr_eq(&page_data.entity, &state) {
                    return;
                }
                let Status::Entity(ref mut view) = Arc::make_mut(page_data).status else {
                    return;
                };
                let Some(rail) = view.rails.get_mut(index) else {
                    return;
                };
                let mut ids = rail
                    .items
                    .iter()
                    .map(|p| (p.kind.clone(), p.id.clone()))
                    .collect::<std::collections::BTreeSet<_>>();
                let before = rail.items.len();
                rail.items.extend(
                    next.items
                        .into_iter()
                        .filter(|p| ids.insert((p.kind.clone(), p.id.clone()))),
                );
                rail.current_page = page;
                rail.has_more = next.has_more && page < 10 && rail.items.len() > before;
                cx.notify()
            });
        })
        .detach();
    }

    pub(super) fn open_metadata_preferences(&mut self, cx: &mut Context<Self>) {
        self.open_setting("TMDB", cx);
    }
}

pub(super) fn render(
    view: &BrowsePage,
    a: &Desktop,
    (width, height): (f32, f32),
    window: &mut Window,
    cx: &Context<Player>,
) -> Div {
    match &view.person {
        Some(state) => person_screen::render(view, state, a, width, window, cx),
        None => entity::render(view, &view.entity, a, (width, height), cx),
    }
}

#[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
impl BrowsePage {
    pub(super) fn test_unavailable(&self) -> bool {
        matches!(&self.status, Status::Unavailable(reason) if reason.contains("Turn on"))
    }
    pub(super) fn test_entity(&self, label: &str, page: u32) -> bool {
        matches!(&self.status, Status::Entity(entity) if entity.header.name == label
            && entity.rails.len() == 1
            && entity.rails[0].current_page == page
            && entity.rails[0].items.len() == page as usize
            && entity.rails[0].has_more == (page == 1))
    }
    pub(super) fn test_credit(&self, id: &str) -> bool {
        matches!(&self.status, Status::Person(p) if p.name == "Fixture actor"
            && p.biography.as_deref() == Some("A loopback-only biography.")
            && p.movie_credits.iter().any(|m| m.id == id))
    }
}
