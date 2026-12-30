//! Home's rows: where they come from, loading them, and what stays when the layout changes.
use super::*;
use crate::desktop::home_index;
use nuvio_core::collections::Collection;
use services::home::{Definition, HeroCache, HomeEvent, HomeSpec, Loaded, Request};
use std::collections::HashMap;

/// Prioritize poster downloads for the first few available catalogs.
const FRONT_SHELVES: usize = 4;

pub(super) struct Row {
    loaded: Loaded,
    /// The same titles as the profile's layout shows them.
    shown: Arc<Rail>,
    /// The refreshed content is already available to the hero. Keep the old
    /// row under the user's pointer until they scroll away or revisit Home.
    deferred: bool,
}
impl Row {
    /// The row as it came.
    fn first(&self, settings: &HomeCatalogSettings) -> Arc<Rail> {
        let whole = &self.loaded.rail;
        if self.loaded.first >= whole.items.len() {
            return if self.deferred {
                presented(whole, settings)
            } else {
                self.shown.clone()
            };
        }
        let items = whole.items[..self.loaded.first].to_vec();
        let first = Rail {
            query: whole.query.clone(),
            genre: whole.genre.clone(),
            catalog: whole.catalog.clone(),
            items,
            more: whole.more,
            skip: whole.skip,
        };
        presented(&Arc::new(first), settings)
    }
}

#[derive(Default)]
pub(in crate::desktop) struct Feed {
    /// The addons in use, with their versions.
    addons: Vec<(String, String)>,
    pub(super) definitions: Vec<Definition>,
    pub(super) loaded: HashMap<Arc<str>, Row>,
    pub(super) failed: HashSet<Arc<str>>,
    pending: HashSet<Arc<str>>,
    refreshing: bool,
    revisit: bool,
    /// Some catalog has not answered yet.
    pub(in crate::desktop) loading: bool,
    /// The newest reading of the profile's layout, and the load that came of the last one used.
    reading: u64,
    load: u64,
    worker: Option<tokio::task::AbortHandle>,
    cache: Option<HeroCache>,
    saving: Option<tokio::task::JoinHandle<()>>,
    saved: Option<(Vec<MetaPreview>, usize)>,
    images: Option<nuvio_net::ImageCache>,
    front: Vec<String>,
    collection_sources: Vec<nuvio_core::collections::CollectionSource>,
    /// The featured titles taken from collections, with what they were chosen for.
    from_collections: Option<(String, Option<Vec<MetaPreview>>)>,
}
impl Drop for Feed {
    fn drop(&mut self) {
        if let Some(worker) = self.worker.take() {
            worker.abort();
        }
    }
}

fn presented(rail: &Arc<Rail>, settings: &HomeCatalogSettings) -> Arc<Rail> {
    if !settings.hide_unreleased_content {
        return rail.clone();
    }
    let mut shown = (**rail).clone();
    services::home::release_filter(&mut shown.items, settings);
    Arc::new(shown)
}

/// Appending another page is safe while the row is on screen.
fn row_replaced(old: &Rail, fresh: &Rail) -> bool {
    old.items.len() > fresh.items.len()
        || old.items.iter().zip(&fresh.items).any(|(a, b)| {
            a.id != b.id
                || a.kind != b.kind
                || a.poster != b.poster
                || a.landscape_poster != b.landscape_poster
        })
}

impl Feed {
    pub(in crate::desktop) fn current_rows(&self) -> Vec<(Definition, Loaded)> {
        self.definitions
            .iter()
            .filter_map(|d| Some((d.clone(), self.loaded.get(&d.id)?.loaded.clone())))
            .collect()
    }
    /// Keep a place for each outstanding catalog, but only expose usable rails
    /// to navigation, artwork prefetching and the rest of the app.
    fn shelves(&self, order: &[String], collections: &[Collection]) -> (Vec<Arc<Rail>>, Vec<Shelf>) {
        let mut rails = Vec::new();
        let catalogs = self.definitions.iter().enumerate().filter_map(|(source, d)| {
            if !d.shelf {
                return None;
            }
            let shelf = match self.loaded.get(&d.id) {
                Some(row) if !row.shown.items.is_empty() => {
                    let index = rails.len();
                    rails.push(row.shown.clone());
                    Shelf::Rail { index, source }
                }
                _ if self.loading && self.pending.contains(&d.id) => Shelf::Pending(source),
                _ => return None,
            };
            Some((services::settings::catalog_key(&d.catalog), shelf))
        });
        let collections = collections.iter().map(|c| {
            (
                format!("collection_{}", c.id),
                c.pin_to_top,
                !c.folders.is_empty(),
            )
        });
        let shelves = home_index::project(order, catalogs, collections);
        (rails, shelves)
    }
    fn hero_settled(&self) -> bool {
        self.definitions.iter().filter(|d| d.hero).all(|d| {
            !self.pending.contains(&d.id) && (self.loaded.contains_key(&d.id) || self.failed.contains(&d.id))
        })
    }
}

impl Player {
    pub(in crate::desktop) fn revisit_home(&mut self) {
        self.app().home.feed.revisit = true;
        self.reveal_refreshes(true);
    }

    pub(in crate::desktop) fn reveal_refreshes(&mut self, all: bool) {
        let a = self.app();
        if !matches!(a.page, Page::Section(Section::Home)) {
            return;
        }
        let home = &mut a.home;
        let mut changed = false;
        for row in home.feed.loaded.values_mut().filter(|r| r.deferred) {
            let key = (Arc::as_ptr(&row.shown) as usize, usize::MAX);
            if all || !home.rows.visible(&home.scroll, key) {
                row.shown = presented(&row.loaded.rail, &home.settings);
                row.deferred = false;
                changed = true;
            }
        }
        if changed {
            self.publish_home_rows();
        }
    }

    /// Brings Home up to date with the profile. The rows already loaded stay, and only catalogs
    /// that were not there before are asked for, unless `force` asks for all of them again.
    pub(in crate::desktop) fn refresh_home(&mut self, force: bool, cx: &mut Context<Self>) {
        self.read_continue_watching(force, cx);
        let a = self.app();
        let Some(data) = a.data.clone() else { return };
        let writes = a.finishing.clone();
        let token = preview_epoch();
        let feed = &mut a.home.feed;
        feed.reading = token;
        if force || (!a.home.complete && feed.definitions.is_empty()) {
            feed.loading = true;
            a.home.setup_failed = false;
        }
        let restore = !force && data.performance.instant && feed.loaded.is_empty();
        let read = rt().spawn(async move {
            futures::future::join_all(writes).await;
            let spec = data.native_home_spec().ok()?;
            let cache = HeroCache::for_home(&data, &spec);
            let saved = cache.as_ref().and_then(HeroCache::read);
            let rows = if restore {
                data.snapshots(&spec.definitions)
            } else {
                HashMap::new()
            };
            Some((spec, cache, saved, data, rows))
        });
        cx.spawn(async move |this, cx| {
            let read = read.await;
            let _ = this.update(cx, |v, cx| {
                let Some(a) = v.desktop.as_mut().filter(|a| a.home.feed.reading == token) else {
                    return;
                };
                match read {
                    Ok(Some((spec, cache, saved, data, rows))) => {
                        let home = &mut a.home;
                        if home.feed.cache != cache {
                            home.feed.cache = cache;
                            home.feed.saved = saved.clone();
                            let (slides, position) = saved.unwrap_or_default();
                            home.replacement = None;
                            home.slides = slides;
                            home.pager.place(position);
                        }
                        for (id, loaded) in rows {
                            home.feed.loaded.entry(id).or_insert_with(|| Row {
                                shown: presented(&loaded.rail, &spec.settings),
                                loaded,
                                deferred: false,
                            });
                        }
                        v.apply_home_spec(spec, data, force, cx);
                    }
                    _ => {
                        a.home.fail_setup();
                        v.publish_home_rows();
                    }
                }
                v.maybe_resume_launch(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn apply_home_spec(&mut self, mut spec: HomeSpec, data: Data, force: bool, cx: &mut Context<Self>) {
        let a = self.app();
        if spec.collection_error {
            a.notice = Some("Could not load your saved collections.".into());
        }
        a.home_collections = Arc::new(spec.collections);
        let home = &mut a.home;
        home.setup_failed = false;
        home.has_catalog_sources = spec.has_catalog_sources;
        home.installed = spec.installed;
        home.trailers = spec.trailers;
        home.hero_details.settings = Some(spec.banner);
        let filter_changed = home.settings.hide_unreleased_content != spec.settings.hide_unreleased_content;
        home.settings = spec.settings;
        home.catalog_order = std::mem::take(&mut spec.catalog_order);
        let first_load = home.feed.images.is_none();
        home.feed.images = data.images.clone();
        home.prioritize_art();
        let feed = &mut home.feed;
        feed.addons = spec.addons;
        feed.collection_sources = spec.collection_sources;
        let same = feed.definitions.len() == spec.definitions.len()
            && spec
                .definitions
                .iter()
                .all(|d| feed.definitions.iter().any(|old| old.id == d.id));
        feed.definitions = spec.definitions;
        let known: HashSet<_> = feed.definitions.iter().map(|d| d.id.clone()).collect();
        feed.loaded.retain(|id, _| known.contains(id));
        if filter_changed || force {
            for row in feed.loaded.values_mut() {
                row.shown = presented(&row.loaded.rail, &home.settings);
                row.deferred = false;
            }
        }
        let prefs = data.performance;
        let revisit = std::mem::take(&mut feed.revisit);
        let at = services::now();
        let due = |row: &Row| prefs.instant && prefs.due(at.saturating_sub(row.loaded.at));
        let recheck = revisit && feed.loaded.values().any(due);
        if same && !force && ((home.complete && !recheck) || feed.worker.is_some()) {
            // The same catalogs in another order, or with other settings.
            home.complete |= !feed.loading;
            self.publish_home_rows();
            self.publish_home_hero(cx);
            return;
        }
        if let Some(worker) = feed.worker.take() {
            worker.abort();
        }
        feed.failed.clear();
        let requests: Vec<_> = feed
            .definitions
            .iter()
            .map(|definition| Request {
                definition: definition.clone(),
                loaded: feed
                    .loaded
                    .get(&definition.id)
                    .filter(|row| !force && !due(row))
                    .map(|row| row.loaded.clone()),
            })
            .collect();
        feed.pending = requests
            .iter()
            .filter(|r| r.loaded.is_none())
            .map(|r| r.definition.id.clone())
            .collect();
        feed.refreshing = prefs.instant && !force;
        feed.loading = !feed.pending.is_empty();
        home.complete = !feed.loading;
        let token = preview_epoch();
        feed.load = token;
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        let worker = rt().spawn(data.home_feed(requests, tx));
        feed.worker = Some(worker.abort_handle());
        cx.spawn(async move |this, cx| {
            while let Some(event) = rx.recv().await {
                let current = this
                    .update(cx, |v, cx| v.home_event(token, event, cx))
                    .unwrap_or(false);
                if !current {
                    return;
                }
            }
            let _ = this.update(cx, |v, cx| {
                let Some(a) = v.desktop.as_mut().filter(|a| a.home.feed.load == token) else {
                    return;
                };
                a.home.feed.worker = None;
                if a.home.feed.loading {
                    a.home.fail_setup();
                    v.publish_home_rows();
                    cx.notify();
                }
            });
        })
        .detach();
        self.publish_home_rows();
        self.publish_home_hero(cx);
        if first_load && let Some(cache) = self.app().home.feed.images.clone() {
            rt().spawn_blocking(move || cache.maintain());
        }
    }

    /// Returns whether the load that sent it is still the current one.
    fn home_event(&mut self, token: u64, event: HomeEvent, cx: &mut Context<Self>) -> bool {
        let Some(a) = self.desktop.as_mut().filter(|a| a.home.feed.load == token) else {
            return false;
        };
        let home = &mut a.home;
        match event {
            HomeEvent::Loaded(id, loaded) => {
                let mut shown = presented(&loaded.rail, &home.settings);
                let loading = home.feed.pending.remove(&id);
                let hero = home.feed.definitions.iter().any(|d| d.hero && d.id == id);
                let mut deferred = false;
                if let Some(old) = home.feed.loaded.get(&id) {
                    let visible = || {
                        home.rows
                            .visible(&home.scroll, (Arc::as_ptr(&old.shown) as usize, usize::MAX))
                    };
                    if shown.items == old.shown.items {
                        shown = old.shown.clone();
                    } else if home.feed.refreshing
                        && !old.shown.items.is_empty()
                        && matches!(a.page, Page::Section(Section::Home))
                        && visible()
                        && (old.deferred || row_replaced(&old.shown, &shown))
                    {
                        deferred = true;
                        shown = old.shown.clone();
                    }
                }
                let empty_reply = loading && shown.items.is_empty();
                if empty_reply {
                    home.dismiss_placeholder(&id);
                }
                let changed = home
                    .feed
                    .loaded
                    .get(&id)
                    .is_none_or(|row| !Arc::ptr_eq(&row.shown, &shown));
                home.feed.loaded.insert(
                    id,
                    Row {
                        loaded,
                        shown,
                        deferred,
                    },
                );
                if changed || empty_reply {
                    self.publish_home_rows();
                }
                // A row that grows later must not change the featured titles.
                if loading && hero {
                    self.publish_home_hero(cx);
                }
            }
            HomeEvent::Failed(id) => {
                home.feed.pending.remove(&id);
                home.dismiss_placeholder(&id);
                home.feed.failed.insert(id);
                self.publish_home_rows();
                self.publish_home_hero(cx);
            }
            HomeEvent::Settled => {
                home.feed.loading = false;
                home.complete = true;
                self.publish_home_hero(cx);
                self.maybe_resume_launch(cx);
            }
        }
        cx.notify();
        true
    }

    pub(in crate::desktop) fn publish_home_rows(&mut self) {
        let a = self.app();
        (a.rails, a.home.shelves) = a.home.feed.shelves(&a.home.catalog_order, &a.home_collections);
        let instant = a.data.as_ref().is_some_and(|d| d.performance.instant);
        let front: Vec<_> = a
            .rails
            .iter()
            .take(if instant { FRONT_SHELVES } else { 0 })
            .flat_map(|rail| rail.items.iter().take(10).filter_map(|m| m.poster.clone()))
            .collect();
        if a.home.feed.front != front {
            a.home.feed.front = front;
            a.home.prioritize_art();
        }
    }

    fn publish_home_hero(&mut self, cx: &mut Context<Self>) {
        let home = &mut self.app().home;
        if !home.settings.hero_enabled {
            self.set_home_slides(Vec::new(), cx);
            return;
        }
        let Some(items) = home.catalog_slides() else {
            self.load_hero_details(cx);
            return;
        };
        if items.is_empty() {
            self.hero_from_collections(cx);
        } else {
            self.set_home_slides(items, cx);
        }
    }

    /// A Home whose catalogs offer no featured title takes them from the shown collections.
    fn hero_from_collections(&mut self, cx: &mut Context<Self>) {
        let a = self.app();
        let Some(data) = a.data.clone() else { return };
        let home = &mut a.home;
        let sources = &home.feed.collection_sources;
        if sources.is_empty() {
            home.feed.from_collections = None;
            self.set_home_slides(Vec::new(), cx);
            return;
        }
        let key = format!(
            "{}|{}",
            home.settings.hide_unreleased_content,
            serde_json::to_string(sources).unwrap_or_default()
        );
        if let Some((known, items)) = &home.feed.from_collections
            && *known == key
        {
            if let Some(items) = items {
                let items = items.clone();
                self.set_home_slides(items, cx);
            }
            return;
        }
        let sources = sources.clone();
        home.feed.from_collections = Some((key.clone(), None));
        let settings = home.settings.clone();
        let work = rt().spawn(data.collection_hero(sources, settings));
        cx.spawn(async move |this, cx| {
            let items = work.await.unwrap_or_default();
            let _ = this.update(cx, |v, cx| {
                if let Some((known, saved)) = v
                    .desktop
                    .as_mut()
                    .and_then(|a| a.home.feed.from_collections.as_mut())
                    && *known == key
                {
                    *saved = Some(items);
                    v.publish_home_hero(cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

impl Home {
    fn dismiss_placeholder(&self, id: &str) {
        for &shelf in &self.shelves {
            if let Shelf::Pending(source) = shelf
                && self.feed.definitions[source].id.as_ref() == id
            {
                self.rows.remove(&self.scroll, (0, source), ROWS_GAP);
                break;
            }
        }
    }

    /// None means the current banner is still waiting for its source.
    fn catalog_slides(&mut self) -> Option<Vec<MetaPreview>> {
        let (feed, settings) = (&self.feed, &self.settings);
        let rows = feed.definitions.iter().filter(|d| d.hero);
        let rails = rows.filter_map(|d| Some(feed.loaded.get(&d.id)?.first(settings)));
        self.hero_rails = rails.filter(|rail| !rail.items.is_empty()).collect();
        let items = slides(&self.hero_rails, &self.settings, self.featured());
        // A restored title can belong to the still-pending source. Keep it
        // until we know whether the current catalogs still offer it.
        if (!feed.hero_settled() && (items.is_empty() || !self.slides.is_empty()))
            || (items.is_empty()
                && !self.slides.is_empty()
                && feed
                    .definitions
                    .iter()
                    .any(|d| d.hero && feed.failed.contains(&d.id)))
        {
            return None;
        }
        Some(items)
    }

    fn prioritize_art(&self) {
        let Some(cache) = &self.feed.images else { return };
        let mut urls: Vec<_> = self.feed.front.iter().cloned().map(|url| (url, 1)).collect();
        let position = self.pager.index(self.slides.len());
        for (i, slide) in self.slides.iter().enumerate() {
            let rank = if i == position { 3 } else { 2 };
            if let Some(url) = slide.banner.as_ref().or(slide.poster.as_ref()) {
                urls.push((url.clone(), rank));
                urls.push((nuvio_metadata::tmdb::images::original_tmdb_image_url(url), rank));
            }
            if let Some(url) = &slide.logo {
                urls.push((url.clone(), rank));
            }
        }
        cache.prioritize(urls);
    }

    /// Serialize changes off the UI thread, including quick consecutive swipes.
    pub(super) fn remember_hero(&mut self) {
        let Some(cache) = self.feed.cache.clone() else {
            return;
        };
        let position = self.pager.index(self.slides.len());
        if self
            .feed
            .saved
            .as_ref()
            .is_some_and(|(slides, at)| slides == &self.slides && *at == position)
        {
            return;
        }
        self.prioritize_art();
        let slides = self.slides.clone();
        self.feed.saved = Some((slides.clone(), position));
        let before = self.feed.saving.take();
        self.feed.saving = Some(rt().spawn(async move {
            if let Some(before) = before {
                let _ = before.await;
            }
            let _ = tokio::task::spawn_blocking(move || cache.write(slides, position)).await;
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::Catalog;

    fn catalogs(names: &[&str]) -> Vec<Definition> {
        let one = |name: &&str| Definition {
            id: (*name).into(),
            catalog: Catalog::named("test", "Test", name, (*name).into()),
            shelf: !name.starts_with("hero"),
            hero: name.starts_with("hero"),
        };
        names.iter().map(one).collect()
    }
    fn feed(names: &[&str]) -> Feed {
        let mut feed = Feed::default();
        feed.definitions = catalogs(names);
        feed.pending = feed.definitions.iter().map(|d| d.id.clone()).collect();
        feed.loading = true;
        feed
    }
    fn answer(feed: &mut Feed, name: &str, titles: usize) {
        let titles = (0..titles).map(|n| MetaPreview {
            id: format!("{name}-{n}"),
            ..Default::default()
        });
        let rail = Arc::new(Rail {
            query: String::new(),
            genre: None,
            catalog: Catalog::named("test", "Test", name, name.into()),
            items: titles.collect(),
            more: false,
            skip: 0,
        });
        let row = Row {
            loaded: Loaded::of(rail.clone()),
            deferred: false,
            shown: rail,
        };
        feed.pending.remove(name);
        feed.loaded.insert(name.into(), row);
    }
    fn names(feed: &Feed) -> Vec<String> {
        let (shelves, _) = feed.shelves(&[], &[]);
        shelves.iter().map(|rail| rail.catalog.entry.id.clone()).collect()
    }

    #[test]
    fn first_hero_is_independent_and_survives_the_combined_shuffle() {
        let mut home = Home::default();
        home.feed = feed(&["a", "hero-slow", "hero-fast"]);
        assert!(home.catalog_slides().is_none());
        answer(&mut home.feed, "hero-fast", 32);
        home.slides = home.catalog_slides().unwrap();
        assert_eq!(home.slides.len(), 8);
        assert!(names(&home.feed).is_empty());
        let shown = home.featured().unwrap().clone();
        answer(&mut home.feed, "hero-slow", 32);
        let combined = home.catalog_slides().unwrap();
        assert_eq!(combined.len(), 8);
        assert!(combined.contains(&shown));
        assert!(combined.iter().any(|m| m.id.starts_with("hero-slow")));
        // Even a title outside the new first eight is kept.
        let outside = home.hero_rails[0]
            .items
            .iter()
            .find(|m| !combined.contains(m))
            .unwrap()
            .clone();
        home.slides = vec![outside.clone()];
        assert!(home.catalog_slides().unwrap().contains(&outside));
    }

    #[test]
    fn restored_hero_waits_for_its_own_source_but_expires_if_removed() {
        let mut home = Home::default();
        home.feed = feed(&["hero-a", "hero-b"]);
        home.slides = vec![MetaPreview {
            id: "yesterday".into(),
            ..Default::default()
        }];
        answer(&mut home.feed, "hero-a", 1);
        assert!(home.catalog_slides().is_none());
        home.feed.pending.remove("hero-b");
        home.feed.failed.insert("hero-b".into());
        assert_eq!(home.catalog_slides().unwrap()[0].id, "hero-a-0");
    }

    #[test]
    fn a_failed_refresh_keeps_the_restored_hero() {
        let mut home = Home::default();
        home.feed = feed(&["hero-a"]);
        home.slides = vec![MetaPreview {
            id: "old".into(),
            ..Default::default()
        }];
        home.feed.pending.remove("hero-a");
        home.feed.failed.insert("hero-a".into());
        assert!(home.catalog_slides().is_none());
        assert_eq!(home.featured().unwrap().id, "old");
    }

    #[test]
    fn adding_pages_is_safe_but_replacing_visible_titles_or_posters_waits() {
        let mut feed = feed(&["a"]);
        answer(&mut feed, "a", 3);
        let old = feed.loaded["a"].shown.clone();
        answer(&mut feed, "a", 6);
        let mut fresh = (*feed.loaded["a"].shown).clone();
        assert!(!row_replaced(&old, &fresh));
        fresh.items.swap(0, 1);
        assert!(row_replaced(&old, &fresh));
        fresh.items.swap(0, 1);
        fresh.items[0].poster = Some("different".into());
        assert!(row_replaced(&old, &fresh));
    }

    #[test]
    fn ready_shelves_appear_immediately_in_their_own_slots() {
        let mut feed = feed(&["a", "hero", "b", "c", "d", "e"]);
        answer(&mut feed, "e", 1);
        answer(&mut feed, "b", 1);
        assert_eq!(names(&feed), ["b", "e"]);
        let (_, shelves) = feed.shelves(&[], &[]);
        assert_eq!(
            shelves,
            [
                Shelf::Pending(0),
                Shelf::Rail { index: 0, source: 2 },
                Shelf::Pending(3),
                Shelf::Pending(4),
                Shelf::Rail { index: 1, source: 5 },
            ]
        );

        answer(&mut feed, "a", 1);
        answer(&mut feed, "d", 0);
        feed.pending.remove("c");
        feed.failed.insert("c".into());
        assert_eq!(names(&feed), ["a", "b", "e"]);
        let (_, shelves) = feed.shelves(&[], &[]);
        assert_eq!(
            shelves,
            [
                Shelf::Rail { index: 0, source: 0 },
                Shelf::Rail { index: 1, source: 2 },
                Shelf::Rail { index: 2, source: 5 },
            ]
        );
    }

    #[test]
    fn pending_shelves_keep_their_saved_place_among_collections() {
        let mut feed = feed(&["a", "b"]);
        answer(&mut feed, "b", 1);
        let collections: Vec<Collection> = serde_json::from_str(
            r#"[{"id":"c","title":"Collection","folders":[{"id":"f","title":"Folder","sources":[]}]}]"#,
        )
        .unwrap();
        let order = ["test::b".into(), "collection_c".into(), "test::a".into()];
        assert_eq!(
            feed.shelves(&order, &collections).1,
            [
                Shelf::Rail { index: 0, source: 1 },
                Shelf::Collection(0),
                Shelf::Pending(0)
            ]
        );
        answer(&mut feed, "a", 1);
        assert_eq!(
            feed.shelves(&order, &collections).1,
            [
                Shelf::Rail { index: 1, source: 1 },
                Shelf::Collection(0),
                Shelf::Rail { index: 0, source: 0 }
            ]
        );
    }

    #[test]
    fn refreshing_a_cached_shelf_keeps_it_usable() {
        let mut feed = feed(&["a", "b"]);
        answer(&mut feed, "b", 2);
        feed.pending.insert("b".into());
        let (rails, shelves) = feed.shelves(&[], &[]);
        assert_eq!(shelves, [Shelf::Pending(0), Shelf::Rail { index: 0, source: 1 }]);
        assert!(Arc::ptr_eq(&rails[0], &feed.loaded["b"].shown));
        feed.pending.remove("b");
        feed.failed.insert("b".into());
        let (after, slots) = feed.shelves(&[], &[]);
        assert_eq!(slots, shelves);
        assert!(Arc::ptr_eq(&after[0], &rails[0]));
    }

    #[test]
    fn a_row_that_grew_still_has_the_titles_it_came_with() {
        let mut feed = feed(&["a"]);
        answer(&mut feed, "a", 5);
        let settings = HomeCatalogSettings::default();
        let row = feed.loaded.get_mut("a").unwrap();
        assert!(Arc::ptr_eq(&row.first(&settings), &row.shown));
        row.loaded.first = 2;
        let ids = |rail: Arc<Rail>| rail.items.iter().map(|item| item.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(row.first(&settings)), ["a-0", "a-1"]);
    }

    #[test]
    fn rows_that_were_shown_stay_when_an_addon_comes_before_them() {
        let mut feed = feed(&["a", "b"]);
        assert!(names(&feed).is_empty());
        for name in ["b", "a"] {
            answer(&mut feed, name, 1);
        }
        assert_eq!(names(&feed), ["a", "b"]);
        feed.definitions = catalogs(&["new", "a", "b"]);
        feed.pending.insert("new".into());
        assert_eq!(names(&feed), ["a", "b"]);
        answer(&mut feed, "new", 1);
        assert_eq!(names(&feed), ["new", "a", "b"]);
    }

    #[test]
    fn stopping_a_load_removes_unanswered_placeholders() {
        let mut feed = feed(&["a", "b"]);
        answer(&mut feed, "b", 1);
        feed.loading = false;
        assert_eq!(feed.shelves(&[], &[]).1, [Shelf::Rail { index: 0, source: 1 }]);
    }
}
