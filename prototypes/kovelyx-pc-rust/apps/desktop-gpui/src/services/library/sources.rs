//! TMDB and Trakt lists as the sources of a collection's folders (`TmdbCollectionSourceResolver`,
//! `TraktPublicListSourceResolver`): their pages, and what the editor looks up about them.
use crate::services::{Data, Result};
use nuvio_core::collections::{
    COLLECTION_MOBILE_SETTINGS_KEY, Collection, CollectionMobileSettings, CollectionSource,
    CollectionSourceError as Failure, CollectionSourcePage, TmdbCollectionSourceType,
};
use nuvio_metadata::tmdb::collection_source::{
    TmdbCollectionSearchResult, TmdbCollectionSourceResolver, TmdbCompanySearchResult,
    TmdbSourceImportMetadata,
};
use nuvio_storage::profile_setting_key;
use nuvio_trackers::trakt_public_list::{
    TraktPublicListImportMetadata, TraktPublicListResolver, TraktPublicListSearchResult,
};

impl Data {
    async fn with_tmdb<T>(&self, run: impl AsyncFnOnce(&TmdbCollectionSourceResolver<'_>) -> T) -> Result<T> {
        let (key, language) = self.tmdb_lists()?;
        let resolver = TmdbCollectionSourceResolver {
            service: self.metadata.tmdb(),
            api_key: &key,
            language: &language,
        };
        Ok(run(&resolver).await)
    }
    async fn with_trakt<T>(&self, run: impl AsyncFnOnce(&TraktPublicListResolver<'_>) -> T) -> T {
        let (address, mut client) = nuvio_gpui_tracking::trakt_api();
        if client.trim().is_empty() {
            client = nuvio_core::private_media::trakt_lists().unwrap_or_default();
        }
        let resolver = TraktPublicListResolver {
            http: self.client.http(),
            base_url: &address,
            client_id: &client,
        };
        run(&resolver).await
    }

    /// `fetchCollectionSourcePage`, for a source that no addon has.
    pub(super) async fn source_page(
        &self,
        source: &CollectionSource,
        page: u32,
    ) -> std::result::Result<CollectionSourcePage, Failure> {
        let page = page.max(1);
        if source.is_trakt() {
            self.with_trakt(async |lists| lists.resolve(source, page).await)
                .await
        } else {
            self.with_tmdb(async |lists| lists.resolve(source, page).await)
                .await
                .unwrap_or_else(|why| Err(Failure::message(why)))
        }
    }

    pub(crate) async fn tmdb_source_about(
        &self,
        kind: TmdbCollectionSourceType,
        id: i64,
    ) -> std::result::Result<TmdbSourceImportMetadata, Failure> {
        self.with_tmdb(async |lists| lists.import_metadata(kind, id).await)
            .await
            .unwrap_or_else(|why| Err(Failure::message(why)))
    }
    pub(crate) async fn tmdb_companies(&self, query: &str) -> Result<Vec<TmdbCompanySearchResult>> {
        self.with_tmdb(async |lists| lists.search_companies(query).await)
            .await
    }
    pub(crate) async fn tmdb_collections(&self, query: &str) -> Result<Vec<TmdbCollectionSearchResult>> {
        self.with_tmdb(async |lists| lists.search_collections(query).await)
            .await
    }

    pub(crate) async fn trakt_list_about(
        &self,
        input: &str,
    ) -> std::result::Result<TraktPublicListImportMetadata, Failure> {
        self.with_trakt(async |lists| lists.list_import_metadata(input).await)
            .await
    }
    pub(crate) async fn trakt_lists(
        &self,
        query: &str,
    ) -> std::result::Result<Vec<TraktPublicListSearchResult>, Failure> {
        self.with_trakt(async |lists| lists.search_public_lists(query).await)
            .await
    }
    pub(crate) async fn trakt_featured_lists(
        &self,
        trending: bool,
    ) -> std::result::Result<Vec<TraktPublicListSearchResult>, Failure> {
        self.with_trakt(async |lists| lists.prominent_lists(trending).await)
            .await
    }

    /// Whether the moving pictures of the folders play here (`CollectionMobileSettings`), which is
    /// not part of the collections.
    pub(super) fn with_folder_settings(&self, collections: Vec<Collection>) -> Vec<Collection> {
        self.folder_settings().apply_to_collections(collections)
    }
    fn folder_settings(&self) -> CollectionMobileSettings {
        let saved = self
            .db
            .get_setting(&profile_setting_key(COLLECTION_MOBILE_SETTINGS_KEY, self.profile));
        CollectionMobileSettings::decode(saved.ok().flatten().as_deref())
    }
    pub(super) fn keep_folder_settings(&self, collection: &Collection) -> Result<()> {
        let before = self.folder_settings();
        let mut after = before.clone();
        after.replace_collection_folder_gif_settings(&collection.id, &collection.folders);
        if after == before {
            return Ok(());
        }
        let key = profile_setting_key(COLLECTION_MOBILE_SETTINGS_KEY, self.profile);
        self.db
            .set_setting(&key, &after.encode())
            .map_err(|e| e.to_string())
    }
}
