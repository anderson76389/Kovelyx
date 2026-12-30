//! What Search asks and what Discover lists (`SearchRepository`): the catalogs of addons, then the
//! libraries of media servers.
use super::{Catalog, Data, Rail, Result, err, home::release_filter, settings::catalog_key};
use nuvio_storage::profile_setting_key;

const DISCOVER_CATALOG: &str = "discover_catalog_key";

/// A catalog that Discover can show by itself.
#[derive(Clone)]
pub(crate) struct Source {
    pub(crate) key: String,
    pub(crate) catalog: Catalog,
    /// What it holds and who has it. A server's catalog says neither.
    pub(crate) kind: String,
    pub(crate) provider: String,
}

/// Everything one search asks.
pub(crate) struct Search {
    pub(crate) query: String,
    pub(crate) catalogs: Vec<Catalog>,
    servers: Vec<String>,
    unreleased_hidden: bool,
}
impl Search {
    /// Searches with the same key have the same results.
    pub(crate) fn key(&self) -> String {
        let mut key = format!("{}|{}", self.query.to_lowercase(), self.unreleased_hidden);
        for catalog in &self.catalogs {
            key.push('|');
            key.push_str(&catalog.manifest.transport_url);
            key.push_str(&catalog_key(catalog));
        }
        for server in &self.servers {
            key.push('|');
            key.push_str(server);
        }
        key
    }
    pub(crate) fn asks_nothing(&self) -> bool {
        self.catalogs.is_empty() && self.servers.is_empty()
    }
}

/// `AddonCatalog.supportsSearch`.
fn searchable(catalog: &Catalog) -> bool {
    let entry = &catalog.entry;
    entry.supports_extra("search")
        && !entry
            .extra
            .iter()
            .any(|extra| extra.is_required && extra.name != "search")
}

/// `AddonCatalog.supportsDiscover`.
fn browsable(catalog: &Catalog) -> bool {
    !catalog.entry.extra.iter().any(|extra| {
        extra.is_required
            && match extra.name.as_str() {
                "skip" => false,
                "genre" => extra.options.is_empty(),
                _ => true,
            }
    })
}

impl Data {
    pub(crate) fn plan_search(&self, query: &str) -> Result<Search> {
        let catalogs = self.catalogs()?.into_iter().filter(searchable).collect();
        let servers = self.server_catalogs()?;
        Ok(Search {
            query: query.to_owned(),
            catalogs,
            servers: servers.iter().map(catalog_key).collect(),
            unreleased_hidden: self.native_home_settings()?.hide_unreleased_content,
        })
    }

    /// The results of one catalog, which may be none.
    pub(crate) async fn search_catalog(&self, catalog: Catalog, query: &str) -> Result<Rail> {
        let mut rail = self.page(catalog, query, None, 0).await?;
        release_filter(&mut rail.items, &self.native_home_settings()?);
        Ok(rail)
    }

    pub(crate) fn discover_sources(&self) -> Result<Vec<Source>> {
        let own = self
            .catalogs()?
            .into_iter()
            .filter(browsable)
            .map(|catalog| Source {
                key: catalog_key(&catalog),
                kind: catalog.entry.kind.clone(),
                provider: catalog.manifest.name.clone(),
                catalog,
            });
        let mut sources: Vec<_> = own.collect();
        sources.append(&mut self.server_sources()?);
        Ok(sources)
    }

    /// The catalog the user chose last, on this computer.
    pub(crate) fn discover_choice(&self) -> Result<Option<String>> {
        let saved = self.preference(DISCOVER_CATALOG)?;
        Ok(saved
            .map(|key| key.trim().to_owned())
            .filter(|key| !key.is_empty()))
    }
    pub(crate) fn choose_discover(&self, key: &str) -> Result<()> {
        self.db
            .set_setting(&profile_setting_key(DISCOVER_CATALOG, self.profile), key)
            .map_err(err)
    }

    pub(crate) async fn discover_page(
        &self,
        catalog: Catalog,
        genre: Option<String>,
        skip: u32,
    ) -> Result<Rail> {
        let mut rail = self.page(catalog, "", genre, skip).await?;
        release_filter(&mut rail.items, &self.native_home_settings()?);
        Ok(rail)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn data() -> Data {
        let db = Arc::new(nuvio_storage::Database::open_in_memory().unwrap());
        let data = Data::new(db, 1, 1).unwrap();
        let manifest = nuvio_addons::parse_manifest(
            "http://127.0.0.1:9/manifest.json",
            r#"{"id":"a","name":"Addon","version":"1.0.0","resources":["catalog"],"types":["movie"],"catalogs":[
                {"type":"movie","id":"both","name":"Both","extra":[{"name":"search"},{"name":"skip"}]},
                {"type":"movie","id":"only","name":"Only search","extra":[{"name":"search","isRequired":true}]},
                {"type":"movie","id":"genre","name":"By genre","extra":[{"name":"genre","isRequired":true,"options":["Drama"]}]},
                {"type":"movie","id":"blank","name":"No genre","extra":[{"name":"genre","isRequired":true}]}
            ]}"#,
        )
        .unwrap();
        data.addons().install_inspected(manifest, true).unwrap();
        data
    }

    #[test]
    fn catalogs_are_searched_or_browsed_as_their_addon_says() {
        let data = data();
        let ids = |catalogs: Vec<Catalog>| catalogs.into_iter().map(|c| c.entry.id).collect::<Vec<_>>();
        let search = data.plan_search("Owl").unwrap();
        assert!(search.key().starts_with("owl|false|"));
        assert_eq!(ids(search.catalogs), ["both", "only"]);
        let sources = data.discover_sources().unwrap();
        assert_eq!(sources[0].key, "a:movie:both");
        assert_eq!(sources[0].provider, "Addon");
        assert_eq!(
            ids(sources.into_iter().map(|s| s.catalog).collect()),
            ["both", "genre"]
        );
    }

    #[test]
    fn the_chosen_catalog_is_kept_for_the_profile() {
        let data = data();
        assert_eq!(data.discover_choice().unwrap(), None);
        data.choose_discover("a:movie:both").unwrap();
        assert_eq!(data.discover_choice().unwrap().as_deref(), Some("a:movie:both"));
    }
}
