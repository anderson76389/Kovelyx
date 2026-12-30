//! Media servers on Home (`ServerCatalog.kt`): what was started on each of them, then the libraries
//! the profile chose, every one a catalog with its own place, title and visibility.
use super::*;
use crate::services::{Catalog, Rail, catalog_settings::Definition, settings::catalog_key};
use nuvio_core::addons::{AddonBehaviorHints, AddonCatalog, AddonExtraProperty, AddonManifest};
use nuvio_engines::servers::{PLEX_ID, matcher::catalog_ids, plex::artwork};

/// No addon has such an address, so it tells a server's catalog from an addon's.
const SCHEME: &str = "server:";
const RESUME: &str = "resume";
const COLLECTION: &str = "collection:";
const PAGE: usize = 50;
/// How many titles that rows showed can still be opened.
const LISTED: usize = 4_096;

/// The connection a catalog comes from, unless it is an addon's.
pub(crate) fn connection(catalog: &Catalog) -> Option<&str> {
    catalog.manifest.transport_url.strip_prefix(SCHEME)
}

/// The server's name when the catalog holds what was started on it.
pub(crate) fn resumed(catalog: &Catalog) -> Option<&str> {
    connection(catalog)?;
    (catalog.entry.id == RESUME).then_some(catalog.entry.name.as_str())
}

fn blank(address: &str) -> AddonManifest {
    AddonManifest {
        id: "server".into(),
        name: String::new(),
        description: String::new(),
        version: String::new(),
        logo_url: None,
        resources: Vec::new(),
        types: Vec::new(),
        id_prefixes: Vec::new(),
        catalogs: Vec::new(),
        behavior_hints: AddonBehaviorHints::default(),
        transport_url: address.into(),
    }
}

/// The catalog's key is `server:<connection>:<library>`, as the release saves it.
fn catalog(server: &ServerConnection, id: &str, name: String, pages: bool) -> Catalog {
    let skip = AddonExtraProperty {
        name: "skip".into(),
        is_required: false,
        options: Vec::new(),
        options_limit: None,
        default_value: None,
    };
    Catalog {
        manifest: Arc::new(AddonManifest {
            name: provider_name(&server.provider_id).into(),
            ..blank(&format!("{SCHEME}{}", server.id))
        }),
        entry: AddonCatalog {
            kind: server.id.clone(),
            id: id.into(),
            name,
            extra: pages.then_some(skip).into_iter().collect(),
            extra_required: Vec::new(),
            show_in_home: None,
        },
    }
}

/// A picture on the server itself that needs no sign-in, or an unsigned Plex artwork link whose
/// `#nuvio-plex=<connection_id>` marker lets `ImageCache` sign the request ephemerally.
pub(super) fn picture(url: Option<String>, session: &ServerSession) -> Option<String> {
    url.filter(|url| {
        if !session.token.is_empty() && url.contains(&session.token) {
            return false;
        }
        if let Some((base, _)) = url.split_once('#') {
            return session.connection.provider_id == PLEX_ID
                && artwork::connection_id(url).as_deref() == Some(&session.connection.id)
                && is_same_server_origin(&session.connection.address, base)
                && artwork::request_url(url, &session.connection.address).is_some();
        }
        is_same_server_origin(&session.connection.address, url)
    })
}

/// Resolves an ephemeral signed Plex artwork request when `url` carries `#nuvio-plex=<id>`.
pub(crate) fn plex_artwork_request(
    db: &nuvio_storage::Database,
    profile: i32,
    url: &str,
) -> Option<nuvio_net::ImageFetchRequest> {
    let connection_id = artwork::connection_id(url)?;
    if !db.provider_credentials_available() {
        return None;
    }
    let server = enabled_servers(db, profile)
        .find(|server| server.id == connection_id && server.provider_id == PLEX_ID)?;
    let target = artwork::request_url(url, &server.address)?;
    let token = db
        .get_setting(&format!("{PREFIX}credential.{}", server.credential_ref))
        .ok()
        .flatten()
        .filter(|token| !token.trim().is_empty())?;
    Some(nuvio_net::ImageFetchRequest {
        url: target.into(),
        headers: vec![("X-Plex-Token".to_string(), token)],
    })
}

/// The addresses pictures may come from, although they are in the home network.
pub(crate) fn addresses(db: &nuvio_storage::Database, profile: i32) -> Vec<String> {
    enabled_servers(db, profile)
        .map(|server| server.address)
        .collect()
}

fn enabled_servers(db: &nuvio_storage::Database, profile: i32) -> impl Iterator<Item = ServerConnection> {
    db.get_setting(&format!("{PREFIX}{}", connection_key(profile)))
        .ok()
        .flatten()
        .and_then(|raw| serde_json::from_str::<Vec<ServerConnection>>(&raw).ok())
        .unwrap_or_default()
        .into_iter()
        .filter(|server| server.enabled)
}

impl Access {
    fn list(&self, ids: impl Iterator<Item = String>) {
        let mut state = self.state();
        for id in ids {
            if !state.listed.contains(&id) {
                state.listed.push_back(id);
            }
        }
        while state.listed.len() > LISTED {
            state.listed.pop_front();
        }
    }
    /// Whether one of the profile's own servers named this title.
    pub(crate) fn lists(&self, id: &str) -> bool {
        self.state().listed.iter().any(|listed| listed == id)
    }
}

impl Data {
    /// `homeDefinitions`.
    pub(crate) fn server_catalogs(&self) -> Result<Vec<Catalog>> {
        let (mut rows, mut libraries) = (Vec::new(), Vec::new());
        for server in self.server_records()? {
            if !server.enabled || server_provider_by_id(&server.provider_id).is_none() {
                continue;
            }
            let name = text(&server.name, "");
            let chosen = server.selected_libraries();
            if !chosen.is_empty() {
                rows.push(catalog(&server, RESUME, name.clone(), false));
            }
            for library in chosen {
                let title = format!("{name} · {}", text(&library.name, ""));
                libraries.push(catalog(&server, &library.id, title, true));
            }
        }
        rows.append(&mut libraries);
        Ok(rows)
    }

    /// The same rows for the list where the profile orders them. `group` is the first free one.
    pub(crate) fn server_definitions(&self, group: usize) -> Result<Vec<Definition>> {
        let mut servers = Vec::new();
        let rows = self.server_catalogs()?.into_iter().map(|row| {
            let own = servers.iter().position(|server| *server == row.entry.kind);
            let own = own.unwrap_or_else(|| {
                servers.push(row.entry.kind.clone());
                servers.len() - 1
            });
            Definition {
                key: catalog_key(&row),
                name: match resumed(&row) {
                    Some(server) => format!("{server} · Continue watching"),
                    None => row.entry.name,
                },
                media_type: None,
                addon_name: row.manifest.name.clone(),
                addon_group: Some(group + own),
                collection_folders: None,
                pinned: false,
            }
        });
        Ok(rows.collect())
    }

    /// The titles of a collection that a server's row showed.
    pub(crate) fn server_collection(&self, id: &str, name: &str) -> Option<Catalog> {
        let item = ServerItemRef::parse(Some(id)).filter(|_| self.engines.servers.lists(id))?;
        let servers = self.server_records().ok()?;
        let server = servers
            .into_iter()
            .find(|server| server.enabled && server.id == item.connection_id)?;
        let id = format!("{COLLECTION}{}", item.item_id);
        Some(catalog(&server, &id, name.into(), true))
    }

    /// `libraries`: a catalog for each library the profile chose, whether its server answers or not.
    pub(crate) fn server_libraries(&self) -> Result<Vec<Catalog>> {
        let mut rows = self.server_catalogs()?;
        rows.retain(|row| row.entry.id != RESUME);
        Ok(rows)
    }
    pub(crate) fn has_servers(&self) -> bool {
        self.server_records()
            .is_ok_and(|servers| servers.iter().any(|server| server.enabled))
    }

    /// `catalogPage`.
    pub(crate) async fn server_page(&self, catalog: Catalog, skip: u32) -> Result<Rail> {
        let id = connection(&catalog).unwrap_or_default().to_owned();
        let start = skip as usize;
        let list = catalog.entry.id.as_str();
        let asked = self.on_server(&id, |api, session| async move {
            if list == RESUME {
                let items = if start == 0 {
                    api.resume_items(&session, PAGE).await?
                } else {
                    Vec::new()
                };
                return Ok(nuvio_engines::servers::models::ServerPage {
                    total_count: Some(items.len() as _),
                    items,
                });
            }
            if let Some(collection) = list.strip_prefix(COLLECTION) {
                return api.collection_page(&session, collection, start, PAGE).await;
            }
            let mut libraries = session.connection.libraries.iter();
            let library = libraries.find(|library| library.id == list && library.selected);
            let library = library.ok_or(ServerError::Failure(ServerFailure::NotFound))?;
            api.library_page(&session, library, start, PAGE).await
        });
        let (page, session) = asked.await?;
        let loaded = page.items.len();
        let next = start + loaded;
        let more = loaded > 0
            && page
                .total_count
                .map_or(loaded >= PAGE, |total| next < total.max(0) as usize);
        let manifests = self.manifests_for(&session)?;
        let items: Vec<_> = page
            .items
            .into_iter()
            .filter_map(|title| preview(title, &session, &manifests))
            .collect();
        self.list_server_titles(&items);
        Ok(Rail {
            query: String::new(),
            genre: None,
            catalog,
            items,
            more,
            skip: u32::try_from(next).unwrap_or(u32::MAX),
        })
    }
}

impl Data {
    /// The addons that may know the titles of this server, where the profile wants their details.
    pub(super) fn manifests_for(&self, session: &ServerSession) -> Result<Vec<AddonManifest>> {
        if !session.connection.use_catalog_metadata {
            return Ok(Vec::new());
        }
        self.addons().active_manifests().map_err(err)
    }

    /// Titles that were shown can be opened.
    pub(super) fn list_server_titles(&self, items: &[MetaPreview]) {
        let own = items
            .iter()
            .map(|item| &item.id)
            .filter(|id| ServerItemRef::is_server_id(Some(id)));
        self.engines.servers.list(own.cloned());
    }

    /// `titleLibraries` as Discover lists them.
    pub(crate) fn server_sources(&self) -> Result<Vec<crate::services::search::Source>> {
        let servers = self.server_records()?;
        let sources = self.server_catalogs()?.into_iter().filter_map(|row| {
            let server = servers
                .iter()
                .find(|server| Some(server.id.as_str()) == connection(&row))?;
            let library = server
                .libraries
                .iter()
                .find(|library| library.id == row.entry.id)?;
            let titles = matches!(library.kind, ServerMediaKind::Movie | ServerMediaKind::Series);
            titles.then(|| crate::services::search::Source {
                key: catalog_key(&row),
                kind: library.kind.content_type().to_owned(),
                provider: format!("{} · {}", row.manifest.name, text(&server.name, "")),
                catalog: row,
            })
        });
        Ok(sources.collect())
    }
}

/// The row of what a server found.
pub(crate) fn found(section: super::SearchSection, title: String) -> Rail {
    let kind = section.kind.content_type();
    let mut manifest = blank(SCHEME);
    manifest.transport_url.push_str(&section.connection);
    Rail {
        query: String::new(),
        genre: None,
        skip: 0,
        more: false,
        items: section.items,
        catalog: Catalog {
            manifest: manifest.into(),
            entry: AddonCatalog {
                kind: section.connection,
                id: format!("search:{kind}"),
                name: title,
                extra: Vec::new(),
                extra_required: Vec::new(),
                show_in_home: None,
            },
        },
    }
}

/// `catalogPreview`: a title as the server knows it or, where the profile wants that, by the id under
/// which its addons know it.
pub(super) fn preview(
    title: nuvio_engines::servers::models::ServerTitle,
    session: &ServerSession,
    manifests: &[AddonManifest],
) -> Option<MetaPreview> {
    let mut item = title.preview;
    if ServerItemRef::parse(Some(&item.id)).is_none_or(|own| own.connection_id != session.connection.id) {
        return None;
    }
    item.name = text(&item.name, &session.token);
    item.description = item.description.map(|about| text(&about, &session.token));
    item.poster = picture(item.poster, session);
    item.banner = picture(item.banner, session);
    item.logo = picture(item.logo, session);
    item.landscape_poster = picture(item.landscape_poster, session);
    if session.connection.use_catalog_metadata && item.kind != ServerMediaKind::Collection.content_type() {
        let ids = catalog_ids(&title.external_ids);
        let known = manifests.iter().find_map(|manifest| {
            ids.iter()
                .find(|id| manifest.supports_resource("meta", &item.kind, id))
        });
        if let Some(id) = known.or_else(|| ids.iter().find(|id| id.starts_with("tmdb:"))) {
            item.id = id.clone();
        }
    }
    Some(item)
}

#[cfg(test)]
mod tests {
    use super::*;
    use nuvio_engines::servers::JELLYFIN_ID;

    fn session(catalog_metadata: bool) -> ServerSession {
        let connection = serde_json::json!({
            "id": "c1", "providerId": JELLYFIN_ID, "name": "Home", "address": "http://192.168.1.2:8096",
            "remoteServerId": "s", "remoteUserId": "u", "userName": "u", "credentialRef": "k1",
            "useCatalogMetadata": catalog_metadata,
            "libraries": [
                {"id": "l1", "name": "Films", "kind": "movie"},
                {"id": "l2", "name": "Hidden", "kind": "movie", "selected": false},
            ],
        });
        ServerSession {
            connection: serde_json::from_value(connection).unwrap(),
            token: "secret".into(),
        }
    }

    #[test]
    fn the_rows_are_what_was_started_and_the_chosen_libraries() {
        let db = Arc::new(nuvio_storage::Database::open_in_memory().unwrap());
        let data = Data::new(db.clone(), 1, 1).unwrap();
        assert!(data.server_catalogs().unwrap().is_empty());
        data.seed_servers(&[session(false).connection], "secret");
        let rows = data.server_catalogs().unwrap();
        let keys: Vec<_> = rows.iter().map(catalog_key).collect();
        assert_eq!(keys, ["server:c1:resume", "server:c1:l1"]);
        assert_eq!(resumed(&rows[0]), Some("Home"));
        assert_eq!(resumed(&rows[1]), None);
        assert_eq!(rows[1].entry.name, "Home · Films");
        assert_eq!(connection(&rows[1]), Some("c1"));
        assert_eq!(addresses(&db, 1), ["http://192.168.1.2:8096"]);
        assert!(addresses(&db, 2).is_empty());
        let listed = data.server_definitions(3).unwrap();
        assert_eq!(listed[0].name, "Home · Continue watching");
        assert!(listed.iter().all(|row| row.addon_group == Some(3)));
        let settings = data.native_home_spec().unwrap();
        let shown: Vec<_> = settings
            .definitions
            .iter()
            .map(|d| d.catalog.entry.id.as_str())
            .collect();
        assert_eq!(shown, ["resume", "l1"]);
        let library = crate::services::settings::HomeSetting::HeroSource("server:c1:l1".into(), false);
        data.set_native_home(library).unwrap();
        let sources = data.home_sources().unwrap();
        assert_eq!(
            data.native_home_hero_sources(&sources).unwrap(),
            ["server:c1:resume"]
        );
        assert!(settings.has_catalog_sources);
    }

    #[test]
    fn a_title_keeps_only_pictures_that_need_no_sign_in() {
        let title = |id: &str| nuvio_engines::servers::models::ServerTitle {
            preview: MetaPreview {
                id: id.into(),
                kind: "movie".into(),
                name: "Film".into(),
                poster: Some("http://192.168.1.2:8096/Items/1/Images/Primary?tag=a".into()),
                banner: Some("http://192.168.1.2:8096/Items/1/Images/Backdrop?key=secret".into()),
                logo: Some("http://192.168.1.9/logo.png".into()),
                ..MetaPreview::default()
            },
            external_ids: nuvio_trackers::tracking_media::TrackingExternalIds {
                imdb: Some("tt1".into()),
                tmdb: Some(7),
                ..Default::default()
            },
        };
        let own = ServerItemRef {
            connection_id: "c1".into(),
            item_id: "1".into(),
        }
        .encode();
        let shown = preview(title(&own), &session(false), &[]).unwrap();
        assert_eq!(shown.id, own);
        assert!(shown.poster.is_some() && shown.banner.is_none() && shown.logo.is_none());
        assert_eq!(preview(title(&own), &session(true), &[]).unwrap().id, "tmdb:7");
        assert!(preview(title("tt1"), &session(false), &[]).is_none());
    }

    #[test]
    fn plex_artwork_markers_pass_picture_filter_and_sign_only_from_protected_store() {
        let address = "http://127.0.0.1:32400";
        let plex_conn: ServerConnection = serde_json::from_value(serde_json::json!({
            "id": "p1",
            "providerId": PLEX_ID,
            "name": "Home Plex",
            "address": address,
            "remoteServerId": "machine-1",
            "remoteUserId": "u1",
            "userName": "viewer",
            "credentialRef": "plex-key",
            "libraries": [{"id": "1", "name": "Movies", "kind": "movie"}]
        }))
        .unwrap();
        let plex_session = ServerSession {
            connection: plex_conn.clone(),
            token: "plex-secret".into(),
        };
        let link = artwork::picture(address, "p1", "/library/metadata/1/thumb/2", 400, 600).unwrap();
        assert_eq!(
            picture(Some(link.clone()), &plex_session).as_deref(),
            Some(link.as_str())
        );
        // Arbitrary fragments or foreign connections must still be rejected.
        assert!(picture(Some(format!("{link}&extra=1")), &plex_session).is_none());
        assert!(picture(Some(format!("{address}/photo/:/transcode#other")), &plex_session).is_none());
        assert!(
            picture(
                Some("http://127.0.0.1:32400/library/parts/1/file.mkv#nuvio-plex=p1".into()),
                &plex_session
            )
            .is_none()
        );

        let protection = nuvio_storage::secrets::SecretProtection::required(Some(Arc::new(
            nuvio_storage::secrets::AesGcmCipher::new(&[0x3b; 32]),
        )));
        let db = Arc::new(nuvio_storage::Database::open_in_memory_with_protection(protection).unwrap());
        let data = Data::new(db.clone(), 5, 5).unwrap();
        data.seed_servers(&[plex_conn], "plex-secret");
        let resolved = plex_artwork_request(&db, 5, &link).unwrap();
        assert!(!resolved.url.contains("plex-secret"));
        assert!(plex_artwork_request(&db, 5, &format!("{link}&extra=1")).is_none());
        let foreign = format!("{address}/photo/:/transcode?url=https://other.invalid/img#nuvio-plex=p1");
        assert!(plex_artwork_request(&db, 5, &foreign).is_none());
        assert!(
            resolved
                .headers
                .iter()
                .any(|(k, v)| k == "X-Plex-Token" && v == "plex-secret")
        );
        // Other profiles must not resolve this profile's Plex token.
        assert!(plex_artwork_request(&db, 6, &link).is_none());
        // Unsealed/locked stores must not resolve tokens.
        let locked_db = nuvio_storage::Database::open_in_memory().unwrap();
        assert!(plex_artwork_request(&locked_db, 5, &link).is_none());
    }
}
