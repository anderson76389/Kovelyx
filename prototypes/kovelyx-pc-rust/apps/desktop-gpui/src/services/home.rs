//! Shared profile-driven Home feed decisions, independent of the renderer.
use super::{Catalog, Data, Rail, Result, err, now, settings};
use futures::{StreamExt, stream};
use nuvio_core::{
    collections::{Collection, CollectionSource},
    home_catalog::HomeCatalogSettings,
    meta::MetaPreview,
    poster::PosterCardStyle,
};
use std::{collections::HashSet, hash::Hasher, sync::Arc};
use tokio::sync::mpsc::Sender;
mod hero_cache;
mod preload;
mod snapshot;
pub(crate) use hero_cache::HeroCache;
pub(super) use preload::Incoming;
pub(crate) use preload::Preload;
const COLLECTION_SOURCE_LIMIT: usize = 6;
const COLLECTION_ITEMS_PER_SOURCE: usize = 8;
const REQUESTS_AT_ONCE: usize = 4;
/// A Home row holds this many titles, from at most this many pages.
pub(crate) const ROW_ITEMS: usize = 64;
const ROW_PAGES: u8 = 4;

/// One catalog of Home, as a row, as a source of the featured titles or both.
#[derive(Clone)]
pub(crate) struct Definition {
    /// Changes with everything that changes what the catalog answers, so that a loaded row is
    /// reused exactly while it is still the same.
    pub(crate) id: Arc<str>,
    pub(crate) catalog: Catalog,
    pub(crate) shelf: bool,
    pub(crate) hero: bool,
}
pub(crate) struct HomeSpec {
    pub has_catalog_sources: bool,
    pub installed: super::addon_manifests::Installed,
    pub settings: HomeCatalogSettings,
    pub collections: Vec<Collection>,
    pub collection_sources: Vec<CollectionSource>,
    pub catalog_order: Vec<String>,
    pub collection_error: bool,
    pub trailers: bool,
    pub banner: super::ratings::BannerRatings,
    /// The addresses and versions of the addons in use.
    pub addons: Vec<(String, String)>,
    pub definitions: Vec<Definition>,
}
/// The part of a catalog that has loaded so far.
#[derive(Clone)]
pub(crate) struct Loaded {
    pub(crate) rail: Arc<Rail>,
    pages: u8,
    pub(crate) first: usize,
    pub(crate) at: i64,
}
impl Loaded {
    #[cfg(test)]
    pub(crate) fn of(rail: Arc<Rail>) -> Self {
        Self {
            first: rail.items.len(),
            at: now(),
            rail,
            pages: 1,
        }
    }
    fn unfinished(&self) -> bool {
        self.rail.more
            && !self.rail.items.is_empty()
            && self.rail.items.len() < ROW_ITEMS
            && self.pages < ROW_PAGES
    }
}
pub(crate) struct Request {
    pub(crate) definition: Definition,
    /// What an earlier load left; only the rest of it is asked for.
    pub(crate) loaded: Option<Loaded>,
}
pub(crate) enum HomeEvent {
    Loaded(Arc<str>, Loaded),
    Failed(Arc<str>),
    /// Every catalog has answered. What follows only makes the rows longer.
    Settled,
}
fn definition_id(catalog: &Catalog) -> Arc<str> {
    let mut hash = std::hash::DefaultHasher::new();
    let manifest = &catalog.manifest;
    for part in [
        manifest.transport_url.as_str(),
        &manifest.version,
        &serde_json::to_string(&catalog.entry).unwrap_or_default(),
    ] {
        hash.write(part.as_bytes());
        hash.write_u8(0xff);
    }
    format!("{}|{:x}", settings::catalog_key(catalog), hash.finish()).into()
}
fn configured(catalogs: Vec<Catalog>, s: &HomeCatalogSettings, hero: &[String]) -> Vec<Definition> {
    let mut seen = HashSet::new();
    catalogs
        .into_iter()
        .filter(|c| c.entry.shows_on_home())
        .filter_map(|catalog| {
            let key = settings::catalog_key(&catalog);
            let shelf = s.items.iter().find(|p| p.key == key).is_none_or(|p| p.enabled);
            let hero = s.hero_enabled && hero.contains(&key);
            (seen.insert(key) && (shelf || hero)).then(|| Definition {
                id: definition_id(&catalog),
                catalog,
                shelf,
                hero,
            })
        })
        .collect()
}
pub(crate) fn release_filter(rows: &mut Vec<MetaPreview>, s: &HomeCatalogSettings) {
    if !s.hide_unreleased_content {
        return;
    }
    let today = nuvio_core::release_date::today_iso_date();
    let stamp = now();
    rows.retain(|m| {
        !nuvio_core::release_date::is_unreleased(
            m.raw_release_date.as_deref(),
            m.release_info.as_deref(),
            &today,
            stamp,
        )
    });
}
/// The title the profile gave a row.
pub(crate) fn custom_title(catalog: &Catalog, s: &HomeCatalogSettings) -> Option<String> {
    let key = settings::catalog_key(catalog);
    let title = s.items.iter().find(|p| p.key == key)?.custom_title.trim();
    (!title.is_empty()).then(|| title.to_owned())
}
/// The first few sources of these collections, which the featured titles come from.
pub(crate) fn hero_sources<'a>(collections: impl Iterator<Item = &'a Collection>) -> Vec<CollectionSource> {
    collections
        .flat_map(|collection| &collection.folders)
        .flat_map(|folder| folder.resolved_sources())
        .take(COLLECTION_SOURCE_LIMIT)
        .collect()
}

impl Data {
    pub(crate) fn home_trailer_links(&self) -> Result<bool> {
        let v = self
            .db
            .get_setting(&nuvio_storage::profile_setting_key(
                "poster_card_style",
                self.profile,
            ))
            .map_err(err)?;
        Ok(PosterCardStyle::decode(v.as_deref()).home_hero_trailer_enabled)
    }

    #[cfg(test)]
    pub(crate) fn set_home_trailer_links(&self, enabled: bool) -> Result<bool> {
        self.edit_poster(super::poster::Edit::HeroLink(enabled))
            .map(|prefs| prefs.home_hero_trailer_enabled)
    }

    pub(crate) fn native_home_spec(&self) -> Result<HomeSpec> {
        let settings = self.native_home_settings()?;
        let mut catalogs = self.home_sources()?;
        let hero = self.native_home_hero_sources(&catalogs)?;
        let (mut collections, collection_error) = match self.collections() {
            Ok(rows) => (rows, false),
            Err(_) => (vec![], true),
        };
        // Rank full real definitions before applying visibility/title filters. A malformed
        // or ambiguous saved ordering must not prevent the existing Home feed from loading.
        let catalog_order =
            super::catalog_settings::home_order(&settings, &catalogs, &collections).unwrap_or_default();
        settings::order_catalogs(&settings, &mut catalogs);
        let addons = self.addons().active_manifests().map_err(err)?;
        let has_catalog_sources = !catalogs.is_empty() || !addons.is_empty();
        let definitions = configured(catalogs, &settings, &hero);
        collections.retain(|c| {
            settings
                .items
                .iter()
                .find(|p| p.key == format!("collection_{}", c.id))
                .is_none_or(|p| p.enabled)
        });
        for collection in &mut collections {
            if let Some(title) = settings
                .items
                .iter()
                .find(|p| p.key == format!("collection_{}", collection.id))
                .map(|p| p.custom_title.trim())
                .filter(|t| !t.is_empty())
            {
                collection.title = title.into();
            }
        }
        let mut filled: Vec<_> = collections.iter().filter(|c| !c.folders.is_empty()).collect();
        filled.sort_by_cached_key(|c| {
            let key = format!("collection_{}", c.id);
            catalog_order.iter().position(|k| *k == key).unwrap_or(usize::MAX)
        });
        let collection_sources = hero_sources(filled.into_iter());
        Ok(HomeSpec {
            collection_sources,
            has_catalog_sources,
            installed: self.installed_addons()?,
            settings,
            collections,
            catalog_order,
            collection_error,
            trailers: self.home_trailer_links()?,
            banner: self.banner_ratings()?,
            addons: addons
                .into_iter()
                .map(|addon| (addon.transport_url, addon.version))
                .collect(),
            definitions,
        })
    }

    /// Loads the first page of every catalog, four at a time, then the rest of the rows shown.
    pub(crate) async fn home_feed(self, requests: Vec<Request>, tx: Sender<HomeEvent>) {
        // Start both featured sources in the first batch, even when their shelves
        // are far down the page. A shared shelf still has just one request.
        let mut pending: Vec<_> = requests.iter().filter(|r| r.loaded.is_none()).collect();
        pending.sort_by_key(|r| !r.definition.hero);
        // Capture the generation before any request starts. Clearing a cache
        // invalidates writers even if the network finishes later.
        let files: std::collections::HashMap<_, _> = pending
            .iter()
            .filter_map(|r| Some((r.definition.id.clone(), self.snapshot_file(&r.definition)?)))
            .collect();
        let mut incoming = self.incoming.take();
        let first = pending.into_iter().map(|r| {
            let (d, catalog, id) = (
                self.clone(),
                r.definition.catalog.clone(),
                r.definition.id.clone(),
            );
            let started = incoming.remove(&id);
            async move {
                if let Some(page) = started
                    && let Some(rail) = page.await
                {
                    let mut rail = Arc::unwrap_or_clone(rail);
                    rail.catalog = catalog;
                    return (id, Ok(rail));
                }
                (id, d.page(catalog, "", None, 0).await)
            }
        });
        let mut rows: Vec<_> = requests
            .iter()
            .filter(|r| r.loaded.is_none())
            .map(|r| (r.definition.id.clone(), r.definition.shelf, None))
            .collect();
        let mut answers = stream::iter(first.collect::<Vec<_>>()).buffer_unordered(REQUESTS_AT_ONCE);
        while let Some((id, answer)) = answers.next().await {
            let event = match answer {
                Ok(rail) => {
                    // A server's row has one page.
                    let server = super::media_servers::home::connection(&rail.catalog).is_some();
                    let loaded = Loaded {
                        first: rail.items.len(),
                        at: now(),
                        rail: Arc::new(rail),
                        pages: if server { ROW_PAGES } else { 1 },
                    };
                    if let Some(row) = rows.iter_mut().find(|(row, ..)| *row == id) {
                        if (!row.1 || !loaded.unfinished())
                            && let Some(file) = files.get(&id).cloned()
                        {
                            let save = loaded.clone();
                            tokio::task::spawn_blocking(move || save.persist(&file));
                        }
                        row.2 = Some(loaded.clone());
                    }
                    HomeEvent::Loaded(id, loaded)
                }
                Err(_) => HomeEvent::Failed(id),
            };
            if tx.send(event).await.is_err() {
                return;
            }
        }
        if tx.send(HomeEvent::Settled).await.is_err() {
            return;
        }
        // Pages within a shelf are sequential. Shelves can finish in any order
        // because Home applies updates by id and keeps the configured order.
        let rest = rows.into_iter().filter_map(|(id, shelf, loaded)| {
            let mut row = loaded.filter(|row| shelf && row.unfinished())?;
            let data = &self;
            Some(async move {
                let extended = data.rest_of_row(&mut row).await;
                (id, row, extended)
            })
        });
        let mut extensions = stream::iter(rest).buffer_unordered(REQUESTS_AT_ONCE);
        while let Some((id, row, extended)) = extensions.next().await {
            if let Some(file) = files.get(&id).cloned() {
                let save = row.clone();
                tokio::task::spawn_blocking(move || save.persist(&file));
            }
            if extended && tx.send(HomeEvent::Loaded(id, row)).await.is_err() {
                return;
            }
        }
    }

    /// Append the next pages and report whether any loaded successfully.
    async fn rest_of_row(&self, row: &mut Loaded) -> bool {
        let before = row.pages;
        while row.unfinished() {
            let rail = &row.rail;
            let Ok(page) = self
                .page(rail.catalog.clone(), "", rail.genre.clone(), rail.skip)
                .await
            else {
                break;
            };
            Arc::make_mut(&mut row.rail).append(page);
            row.pages += 1;
        }
        row.pages > before
    }

    /// Featured titles from the collections, for a Home whose own catalogs offer none.
    pub(crate) async fn collection_hero(
        self,
        sources: Vec<CollectionSource>,
        settings: HomeCatalogSettings,
    ) -> Vec<MetaPreview> {
        let results = stream::iter(sources.into_iter().map(|source| {
            let (d, settings) = (&self, &settings);
            async move {
                let mut rows = d
                    .catalog_source(&source, 0)
                    .await
                    .map(|p| p.items)
                    .unwrap_or_default();
                rows.truncate(COLLECTION_ITEMS_PER_SOURCE);
                release_filter(&mut rows, settings);
                rows
            }
        }))
        .buffered(REQUESTS_AT_ONCE)
        .collect::<Vec<_>>()
        .await;
        let mut merged = Vec::new();
        let mut seen = HashSet::new();
        for i in 0..COLLECTION_ITEMS_PER_SOURCE {
            for items in &results {
                if let Some(item) = items.get(i)
                    && seen.insert(item.stable_key())
                {
                    merged.push(item.clone());
                }
            }
        }
        merged.truncate(8);
        merged
    }
}

#[cfg(test)]
pub(crate) mod fixture {
    use super::*;
    use std::{
        io::{BufRead, BufReader, Write},
        net::{TcpListener, TcpStream},
        sync::{Arc, mpsc},
        time::{Duration, Instant},
    };
    pub(crate) fn source(
        data: &Data,
        id: &str,
        label: &str,
        slow: Option<mpsc::Receiver<()>>,
    ) -> std::thread::JoinHandle<()> {
        serve_catalog(data, id, label, None, slow)
    }

    fn serve_catalog(
        data: &Data,
        id: &str,
        label: &str,
        second_page: Option<String>,
        slow: Option<mpsc::Receiver<()>>,
    ) -> std::thread::JoinHandle<()> {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        l.set_nonblocking(true).unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        let mut catalog = serde_json::json!({"type":"movie","id":"featured","name":label});
        if second_page.is_some() {
            catalog["extra"] = serde_json::json!([{"name":"skip"}]);
        }
        let manifest = serde_json::json!({"id":id,"name":label,"version":"1.0.0","types":["movie"],
            "resources":["catalog"],"catalogs":[catalog]})
        .to_string();
        data.addons()
            .install_inspected(
                nuvio_addons::parse_manifest(&format!("{base}/manifest.json"), &manifest).unwrap(),
                true,
            )
            .unwrap();
        let name = label.to_owned();
        std::thread::spawn(move || {
            let start = Instant::now();
            let first_page = serde_json::json!({"metas":[
                {"id":format!("tt-{name}"),"type":"movie","name":name},
                {"id":"tomorrow","type":"movie","name":"Unreleased","released":"2099-12-01T12:00:00Z"}
            ]})
            .to_string();
            let client = loop {
                let client = match l.accept() {
                    Ok((client, _)) => client,
                    Err(_) if start.elapsed() < Duration::from_secs(8) => {
                        std::thread::sleep(Duration::from_millis(8));
                        continue;
                    }
                    Err(_) => return,
                };
                client.set_nonblocking(false).unwrap();
                client.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
                let mut reader = BufReader::new(&client);
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    return;
                }
                let asked = line.clone();
                loop {
                    line.clear();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line.trim().is_empty() {
                        break;
                    }
                }
                // The profile reads its addons again when it opens, which can come first.
                if asked.starts_with("GET /manifest.json") {
                    answer(&client, &manifest);
                    continue;
                }
                if second_page.is_some() && asked.starts_with("GET /catalog/movie/featured.json") {
                    answer(&client, &first_page);
                    continue;
                }
                let path = if second_page.is_some() {
                    "GET /catalog/movie/featured/skip=2.json"
                } else {
                    "GET /catalog/movie/featured.json"
                };
                assert!(asked.starts_with(path), "{asked}");
                break client;
            };
            if let Some(wait) = slow {
                let _ = wait.recv_timeout(Duration::from_secs(8));
            }
            answer(&client, second_page.as_deref().unwrap_or(&first_page));
        })
    }

    fn answer(mut client: &TcpStream, body: &str) {
        let _ = write!(
            client,
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
    }

    fn requests(plan: HomeSpec) -> Vec<Request> {
        let request = |definition| Request {
            definition,
            loaded: None,
        };
        plan.definitions.into_iter().map(request).collect()
    }

    #[tokio::test]
    async fn home_feed_extends_queued_shelves_while_one_second_page_is_blocked() {
        let data = Data::new(Arc::new(nuvio_storage::Database::open_in_memory().unwrap()), 1, 1).unwrap();
        let items: Vec<_> = (2..ROW_ITEMS)
            .map(|n| serde_json::json!({"id":format!("tt{n}"),"type":"movie","name":format!("Movie {n}")}))
            .collect();
        let page = serde_json::json!({"metas":items}).to_string();
        let (release, gate) = mpsc::channel();
        let mut servers = vec![serve_catalog(
            &data,
            "fixture.slow",
            "Slow",
            Some(page.clone()),
            Some(gate),
        )];
        for n in 0..REQUESTS_AT_ONCE {
            let id = format!("fixture.paged{n}");
            servers.push(serve_catalog(&data, &id, &id, Some(page.clone()), None));
        }
        let mut plan = data.native_home_spec().unwrap();
        plan.definitions
            .sort_by_key(|row| row.catalog.manifest.id != "fixture.slow");
        let slow = plan.definitions[0].id.clone();
        let mut pending: HashSet<_> = plan.definitions.iter().map(|row| row.id.clone()).collect();
        assert_eq!(pending.len(), REQUESTS_AT_ONCE + 1);
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        let work = tokio::spawn(data.home_feed(requests(plan), tx));
        let mut first = pending.clone();
        while !first.is_empty() {
            let Some(HomeEvent::Loaded(id, row)) = rx.recv().await else {
                panic!("expected a first page")
            };
            assert!(first.remove(&id));
            assert_eq!(row.rail.items.len(), 2);
        }
        assert!(matches!(rx.recv().await, Some(HomeEvent::Settled)));
        // Even the shelf queued behind the first four must finish before we release the slow one.
        while let Some(event) = tokio::time::timeout(Duration::from_secs(3), rx.recv())
            .await
            .expect("shelf extensions stalled behind a slow second page")
        {
            let HomeEvent::Loaded(id, row) = event else {
                panic!("expected an extended shelf")
            };
            assert!(pending.remove(&id));
            assert_eq!(row.first, 2);
            assert_eq!(row.rail.items.len(), ROW_ITEMS);
            if pending.len() == 1 {
                assert!(pending.contains(&slow));
                release.send(()).unwrap();
            }
        }
        assert!(pending.is_empty());
        work.await.unwrap();
        for server in servers {
            server.join().unwrap();
        }
    }

    #[tokio::test]
    async fn featured_shelf_starts_even_behind_four_blocked_rows() {
        let data = Data::new(Arc::new(nuvio_storage::Database::open_in_memory().unwrap()), 1, 1).unwrap();
        let mut releases = Vec::new();
        let mut servers = Vec::new();
        for n in 0..REQUESTS_AT_ONCE {
            let (release, gate) = mpsc::channel();
            releases.push(release);
            servers.push(source(&data, &format!("fixture.slow{n}"), "Slow", Some(gate)));
        }
        servers.push(source(&data, "fixture.fast", "Fast", None));
        let mut plan = data.native_home_spec().unwrap();
        for row in &mut plan.definitions {
            row.hero = row.catalog.manifest.id == "fixture.fast";
        }
        plan.definitions.sort_by_key(|row| row.hero);
        assert_eq!(plan.definitions.len(), REQUESTS_AT_ONCE + 1);
        let hero = plan.definitions.last().unwrap().id.clone();
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        let work = tokio::spawn(data.home_feed(requests(plan), tx));
        let first = tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await
            .unwrap();
        assert!(matches!(first, Some(HomeEvent::Loaded(id, _)) if id == hero));
        drop(releases);
        let mut other = 0;
        while let Some(event) = rx.recv().await {
            match event {
                HomeEvent::Loaded(id, _) => {
                    assert_ne!(id, hero);
                    other += 1;
                }
                HomeEvent::Failed(_) => panic!("unexpected catalog request"),
                HomeEvent::Settled => break,
            }
        }
        assert_eq!(other, REQUESTS_AT_ONCE);
        work.await.unwrap();
        for server in servers {
            server.join().unwrap();
        }
    }

    #[tokio::test]
    async fn home_feed_publishes_fast_shelf_while_slow_hidden_hero_is_pending() {
        let data = Data::new(Arc::new(nuvio_storage::Database::open_in_memory().unwrap()), 1, 1).unwrap();
        let (release, gate) = mpsc::channel();
        let slow = source(&data, "fixture.slow", "Slow", Some(gate));
        let fast = source(&data, "fixture.fast", "Fast", None);
        data.db.set_setting(&nuvio_storage::profile_setting_key("home_catalog_settings",1),
            r#"{"hideUnreleasedContent":true,"items":[{"key":"fixture.slow:movie:featured","enabled":false,"heroSourceEnabled":true,"order":0},{"key":"fixture.fast:movie:featured","enabled":true,"heroSourceEnabled":false,"order":1,"customTitle":"A custom title"}]}"#).unwrap();
        let plan = data.native_home_spec().unwrap();
        let pref = plan.settings.clone();
        let rows = plan.definitions.clone();
        assert!(!rows[0].shelf && rows[0].hero && rows[1].shelf && !rows[1].hero);
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        let work = tokio::spawn(data.home_feed(requests(plan), tx));
        let first = tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await
            .unwrap()
            .unwrap();
        let HomeEvent::Loaded(id, row) = first else {
            panic!("Fast shelf was not first")
        };
        assert_eq!(id, rows[1].id);
        let mut items = row.rail.items.clone();
        release_filter(&mut items, &pref);
        assert_eq!(items.len(), 1);
        assert_eq!(
            custom_title(&row.rail.catalog, &pref).as_deref(),
            Some("A custom title")
        );
        release.send(()).unwrap();
        let second = tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await
            .unwrap()
            .unwrap();
        let HomeEvent::Loaded(id, row) = second else {
            panic!("Hidden hero was discarded")
        };
        assert_eq!(id, rows[0].id);
        assert_eq!(row.rail.items[0].name, "Slow");
        assert!(matches!(rx.recv().await, Some(HomeEvent::Settled)));
        assert!(rx.recv().await.is_none());
        work.await.unwrap();
        slow.join().unwrap();
        fast.join().unwrap();
    }
    #[tokio::test]
    async fn home_collection_fallback_uses_enabled_collections_without_resurrecting_hidden_shelves() {
        let data = Data::new(Arc::new(nuvio_storage::Database::open_in_memory().unwrap()), 1, 1).unwrap();
        let reply = source(&data, "fixture.collect", "Collection artwork", None);
        data.db.set_setting(&nuvio_storage::profile_setting_key("collections_json",1),
          r#"[{"id":"c","title":"Collection","folders":[{"id":"f","title":"Folder","catalogSources":[{"addonId":"fixture.collect","type":"movie","catalogId":"featured"}]}]}]"#).unwrap();
        data.db.set_setting(&nuvio_storage::profile_setting_key("home_catalog_settings",1),
          r#"{"hideUnreleasedContent":true,"items":[{"key":"fixture.collect:movie:featured","enabled":false,"heroSourceEnabled":false,"order":0}]}"#).unwrap();
        let spec = data.native_home_spec().unwrap();
        assert!(spec.definitions.is_empty());
        assert_eq!(spec.collections.len(), 1);
        let sources = hero_sources(spec.collections.iter());
        let items = data.collection_hero(sources, spec.settings).await;
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].name, "Collection artwork");
        reply.join().unwrap();
    }
    #[test]
    fn the_switch_of_home_trailers_keeps_the_rest_of_the_poster_style() {
        let data = Data::new(Arc::new(nuvio_storage::Database::open_in_memory().unwrap()), 2, 1).unwrap();
        let key = nuvio_storage::profile_setting_key("poster_card_style", 2);
        data.db
            .set_setting(
                &key,
                r#"{"homeHeroTrailerEnabled":false,"futureSettings":{"keep":true}}"#,
            )
            .unwrap();
        assert!(!data.home_trailer_links().unwrap());
        data.set_home_trailer_links(true).unwrap();
        assert!(data.home_trailer_links().unwrap());
        assert!(
            data.db
                .get_setting(&key)
                .unwrap()
                .unwrap()
                .contains("futureSettings")
        );
    }
}
