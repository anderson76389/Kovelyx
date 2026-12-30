//! Collections models and JSON codec mirroring `CollectionModels.kt` in `NuvioDesktop`.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CollectionCatalogSource {
    pub addon_id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub catalog_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub genre: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CollectionSource {
    #[serde(default = "default_provider")]
    pub provider: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub addon_id: Option<String>,
    #[serde(default, rename = "type", skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catalog_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub genre: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tmdb_source_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tmdb_id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trakt_list_id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sort_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sort_how: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filters: Option<Value>,
}

fn default_provider() -> String {
    "addon".to_string()
}

fn default_true() -> bool {
    true
}

fn default_tile_shape() -> String {
    "poster".to_string()
}

fn default_view_mode() -> String {
    "TABBED_GRID".to_string()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CollectionFolder {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover_image_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focus_gif_url: Option<String>,
    #[serde(default = "default_true")]
    pub focus_gif_enabled: bool,
    /// `@Transient mobileFocusGifEnabled`: this device's "Show GIF when configured" override from
    /// [`CollectionMobileSettings`]. It reaches the UI with the collections and comes back from the
    /// editor, but `encode_folder` never writes it into the collections JSON.
    #[serde(default = "default_true")]
    pub mobile_focus_gif_enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover_emoji: Option<String>,
    #[serde(default = "default_tile_shape")]
    pub tile_shape: String,
    #[serde(default)]
    pub hide_title: bool,
    #[serde(default)]
    pub sources: Vec<CollectionSource>,
    #[serde(default)]
    pub catalog_sources: Vec<CollectionCatalogSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hero_backdrop_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hero_video_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title_logo_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Collection {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backdrop_image_url: Option<String>,
    #[serde(default)]
    pub pin_to_top: bool,
    #[serde(default = "default_view_mode")]
    pub view_mode: String,
    #[serde(default = "default_true")]
    pub show_all_tab: bool,
    #[serde(default)]
    pub folders: Vec<CollectionFolder>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CollectionValidationResult {
    pub valid: bool,
    pub error: Option<String>,
    pub collection_count: usize,
    pub folder_count: usize,
}

pub fn decode_collections(raw: &str) -> Result<Vec<Collection>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    serde_json::from_str::<Vec<Collection>>(trimmed).map_err(|e| e.to_string())
}

pub fn encode_collections(collections: &[Collection]) -> Result<String, String> {
    serde_json::to_string(collections).map_err(|e| e.to_string())
}

/// `List<Collection>.deduplicatedById`: one collection per id, at the first id's position with
/// the last one's value.
pub fn deduplicated_by_id(collections: Vec<Collection>) -> Vec<Collection> {
    let mut out: Vec<Collection> = Vec::with_capacity(collections.len());
    for collection in collections {
        match out.iter_mut().find(|existing| existing.id == collection.id) {
            Some(existing) => *existing = collection,
            None => out.push(collection),
        }
    }
    out
}

impl CollectionFolder {
    /// `CollectionFolder.withSources` (`CollectionEditorRepository.kt:884-887`): these sources and
    /// the addon catalog sources derived from them.
    pub fn set_sources(&mut self, sources: Vec<CollectionSource>) {
        self.catalog_sources = sources
            .iter()
            .filter_map(CollectionSource::addon_catalog_source)
            .collect();
        self.sources = sources;
    }
}

/// The collections as the editor reads them: every folder as `withSources(resolvedSources)`, so an
/// edit starts from the resolved list like `CollectionEditorRepository` (`:255-300`, `saveFolderEdit`
/// `:484`) and a folder with only legacy `catalogSources` keeps them (review finding RCS-01).
pub fn collections_for_editor(mut collections: Vec<Collection>) -> Vec<Collection> {
    for folder in collections
        .iter_mut()
        .flat_map(|collection| collection.folders.iter_mut())
    {
        let sources = folder.resolved_sources();
        folder.set_sources(sources);
    }
    collections
}

/// The collections the editor saves: every folder's `catalogSources` rebuilt from its `sources`
/// (`withSources`), so a removed source never comes back from the legacy list through
/// `resolvedSources` (review finding RCS-01).
pub fn collections_from_editor(mut collections: Vec<Collection>) -> Vec<Collection> {
    for folder in collections
        .iter_mut()
        .flat_map(|collection| collection.folders.iter_mut())
    {
        let sources = std::mem::take(&mut folder.sources);
        folder.set_sources(sources);
    }
    collections
}

/// `String?.normalizedOptionalGenre`: trimmed, `None` when blank or "none".
fn normalized_optional_genre(genre: Option<&str>) -> Option<String> {
    genre
        .map(str::trim)
        .filter(|genre| !genre.is_empty() && !genre.eq_ignore_ascii_case("none"))
        .map(str::to_owned)
}

/// `TmdbCollectionSourceType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TmdbCollectionSourceType {
    List,
    Collection,
    Company,
    Network,
    Discover,
    Person,
    Director,
}

impl TmdbCollectionSourceType {
    /// `valueOf(raw.uppercase())`, `None` for anything else.
    pub fn parse(raw: &str) -> Option<Self> {
        Some(match raw.to_uppercase().as_str() {
            "LIST" => Self::List,
            "COLLECTION" => Self::Collection,
            "COMPANY" => Self::Company,
            "NETWORK" => Self::Network,
            "DISCOVER" => Self::Discover,
            "PERSON" => Self::Person,
            "DIRECTOR" => Self::Director,
            _ => return None,
        })
    }
}

/// `TmdbCollectionMediaType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TmdbCollectionMediaType {
    Movie,
    Tv,
}

impl TmdbCollectionMediaType {
    /// `fromString`: `tv` / `series` (any case, trimmed) are TV, anything else a movie.
    pub fn from_value(value: Option<&str>) -> Self {
        match value.map(|value| value.trim().to_lowercase()).as_deref() {
            Some("tv" | "series") => Self::Tv,
            _ => Self::Movie,
        }
    }

    /// The catalog item type: `series` or `movie`.
    pub fn content_type(self) -> &'static str {
        match self {
            Self::Movie => "movie",
            Self::Tv => "series",
        }
    }
}

/// `TmdbCollectionSort` values.
pub mod tmdb_sort {
    pub const ORIGINAL: &str = "original";
    pub const POPULAR_DESC: &str = "popularity.desc";
    pub const VOTE_AVERAGE_DESC: &str = "vote_average.desc";
    pub const VOTE_COUNT_DESC: &str = "vote_count.desc";
    pub const RELEASE_DATE_DESC: &str = "primary_release_date.desc";
    pub const FIRST_AIR_DATE_DESC: &str = "first_air_date.desc";
}

/// `TraktListSort` values, in declaration order.
pub const TRAKT_LIST_SORTS: [&str; 8] = [
    "rank",
    "added",
    "title",
    "released",
    "runtime",
    "popularity",
    "percentage",
    "votes",
];

/// `TraktListSort.normalize`: a known value (trimmed, lower-cased), else `rank`.
pub fn normalize_trakt_list_sort(value: Option<&str>) -> &'static str {
    let raw = value.map(|value| value.trim().to_lowercase()).unwrap_or_default();
    TRAKT_LIST_SORTS
        .iter()
        .find(|sort| **sort == raw)
        .copied()
        .unwrap_or(TRAKT_LIST_SORTS[0])
}

/// `TraktSortHow.normalize`: `asc` or `desc`, else `asc`.
pub fn normalize_trakt_sort_how(value: Option<&str>) -> &'static str {
    match value.map(|value| value.trim().to_lowercase()).as_deref() {
        Some("desc") => "desc",
        _ => "asc",
    }
}

/// `TmdbCollectionFilters`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TmdbCollectionFilters {
    pub with_genres: Option<String>,
    pub without_genres: Option<String>,
    pub release_date_gte: Option<String>,
    pub release_date_lte: Option<String>,
    pub vote_average_gte: Option<f64>,
    pub vote_average_lte: Option<f64>,
    pub vote_count_gte: Option<i32>,
    pub with_original_language: Option<String>,
    pub with_origin_country: Option<String>,
    pub with_keywords: Option<String>,
    pub without_keywords: Option<String>,
    pub with_companies: Option<String>,
    pub without_companies: Option<String>,
    pub with_networks: Option<String>,
    pub year: Option<i32>,
    pub watch_region: Option<String>,
    pub with_watch_providers: Option<String>,
    pub without_watch_providers: Option<String>,
}

/// A page of a TMDB or Trakt collection source (`CatalogPage`): `next_skip` is the next page
/// number, as the folder screen and the catalog screen pass it back as `page`.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CollectionSourcePage {
    pub items: Vec<crate::meta::MetaPreview>,
    pub raw_item_count: usize,
    pub next_skip: Option<usize>,
}

/// A failed TMDB or Trakt collection source request, as the string resource upstream throws:
/// `key` is the message, `collections_trakt_error_with_code` also carries `fallback_key` and
/// `code`. `message` is a transport failure's own text (upstream shows the exception message).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CollectionSourceError {
    pub key: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fallback_key: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

impl CollectionSourceError {
    pub fn key(key: &'static str) -> Self {
        Self {
            key,
            fallback_key: None,
            code: None,
            message: None,
        }
    }

    /// A transport failure: its text, shown as is.
    pub fn message(message: impl Into<String>) -> Self {
        Self {
            key: "",
            fallback_key: None,
            code: None,
            message: Some(message.into()),
        }
    }
}

impl std::fmt::Display for CollectionSourceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match (&self.message, self.code) {
            (Some(message), _) => f.write_str(message),
            (None, Some(code)) => write!(f, "{} ({code})", self.key),
            (None, None) => f.write_str(self.key),
        }
    }
}

/// `Double.toString()` for the values TMDB filters and ratings use: a whole number keeps `.0`.
pub fn kotlin_double_string(value: f64) -> String {
    if value.is_finite() && value.fract() == 0.0 && value.abs() < 1e7 {
        format!("{value:.1}")
    } else {
        value.to_string()
    }
}

impl CollectionSource {
    /// `isTmdb`.
    pub fn is_tmdb(&self) -> bool {
        self.provider.eq_ignore_ascii_case("tmdb")
    }

    /// `isTrakt`.
    pub fn is_trakt(&self) -> bool {
        self.provider.eq_ignore_ascii_case("trakt")
    }

    /// `tmdbType()`: the stored source type, `DISCOVER` when missing or unknown.
    pub fn tmdb_type(&self) -> TmdbCollectionSourceType {
        self.tmdb_source_type
            .as_deref()
            .and_then(TmdbCollectionSourceType::parse)
            .unwrap_or(TmdbCollectionSourceType::Discover)
    }

    /// `TmdbCollectionMediaType.fromString(mediaType)`.
    pub fn tmdb_media_type(&self) -> TmdbCollectionMediaType {
        TmdbCollectionMediaType::from_value(self.media_type.as_deref())
    }

    /// `filters` as `TmdbCollectionFilters`; a value that does not decode counts as none.
    pub fn tmdb_filters(&self) -> Option<TmdbCollectionFilters> {
        self.filters
            .as_ref()
            .filter(|value| value.is_object())
            .and_then(|value| serde_json::from_value(value.clone()).ok())
    }

    /// `CollectionSource.addonCatalogSource`.
    pub fn addon_catalog_source(&self) -> Option<CollectionCatalogSource> {
        if self.is_tmdb() || self.is_trakt() {
            return None;
        }
        let present = |value: &Option<String>| value.clone().filter(|value| !value.trim().is_empty());
        Some(CollectionCatalogSource {
            addon_id: present(&self.addon_id)?,
            kind: present(&self.kind)?,
            catalog_id: present(&self.catalog_id)?,
            genre: normalized_optional_genre(self.genre.as_deref()),
        })
    }
}

impl CollectionFolder {
    /// `CollectionFolder.resolvedSources`: the folder's sources, else its legacy catalog sources.
    pub fn resolved_sources(&self) -> Vec<CollectionSource> {
        if !self.sources.is_empty() {
            return self.sources.clone();
        }
        self.catalog_sources
            .iter()
            .map(|source| CollectionSource {
                provider: default_provider(),
                addon_id: Some(source.addon_id.clone()),
                kind: Some(source.kind.clone()),
                catalog_id: Some(source.catalog_id.clone()),
                genre: normalized_optional_genre(source.genre.as_deref()),
                tmdb_source_type: None,
                title: None,
                tmdb_id: None,
                trakt_list_id: None,
                media_type: None,
                sort_by: None,
                sort_how: None,
                filters: None,
            })
            .collect()
    }

    /// `CollectionFolder.resolvedCatalogSources`.
    pub fn resolved_catalog_sources(&self) -> Vec<CollectionCatalogSource> {
        self.resolved_sources()
            .iter()
            .filter_map(CollectionSource::addon_catalog_source)
            .collect()
    }
}

/// `TmdbCollectionFilters` properties, in declaration order.
const TMDB_FILTER_KEYS: [&str; 18] = [
    "withGenres",
    "withoutGenres",
    "releaseDateGte",
    "releaseDateLte",
    "voteAverageGte",
    "voteAverageLte",
    "voteCountGte",
    "withOriginalLanguage",
    "withOriginCountry",
    "withKeywords",
    "withoutKeywords",
    "withCompanies",
    "withoutCompanies",
    "withNetworks",
    "year",
    "watchRegion",
    "withWatchProviders",
    "withoutWatchProviders",
];

fn opt<T: Serialize>(value: &Option<T>) -> Value {
    serde_json::to_value(value).unwrap_or(Value::Null)
}

/// The `Json { encodeDefaults = true }` encoding of a `CollectionCatalogSource`: every property,
/// nulls included.
fn encode_catalog_source(source: &CollectionCatalogSource) -> Map<String, Value> {
    let mut object = Map::new();
    object.insert("addonId".into(), json!(source.addon_id));
    object.insert("type".into(), json!(source.kind));
    object.insert("catalogId".into(), json!(source.catalog_id));
    object.insert("genre".into(), opt(&source.genre));
    object
}

/// The encoding of a `CollectionSource`. `filters` is a `TmdbCollectionFilters`: its 18
/// properties, so keys it does not declare are dropped like upstream.
fn encode_source(source: &CollectionSource) -> Map<String, Value> {
    let mut object = Map::new();
    object.insert("provider".into(), json!(source.provider));
    object.insert("addonId".into(), opt(&source.addon_id));
    object.insert("type".into(), opt(&source.kind));
    object.insert("catalogId".into(), opt(&source.catalog_id));
    object.insert("genre".into(), opt(&source.genre));
    object.insert("tmdbSourceType".into(), opt(&source.tmdb_source_type));
    object.insert("title".into(), opt(&source.title));
    object.insert("tmdbId".into(), opt(&source.tmdb_id));
    object.insert("traktListId".into(), opt(&source.trakt_list_id));
    object.insert("mediaType".into(), opt(&source.media_type));
    object.insert("sortBy".into(), opt(&source.sort_by));
    object.insert("sortHow".into(), opt(&source.sort_how));
    let filters = match &source.filters {
        Some(Value::Object(filters)) => Value::Object(
            TMDB_FILTER_KEYS
                .iter()
                .map(|key| {
                    let value = filters.get(*key).cloned().unwrap_or(Value::Null);
                    // `voteAverageGte` / `voteAverageLte` are `Double`s: `7` is written `7.0`.
                    let value = match (*key, &value) {
                        ("voteAverageGte" | "voteAverageLte", Value::Number(number)) => number
                            .as_f64()
                            .and_then(serde_json::Number::from_f64)
                            .map_or(value, Value::Number),
                        _ => value,
                    };
                    ((*key).to_owned(), value)
                })
                .collect(),
        ),
        _ => Value::Null,
    };
    object.insert("filters".into(), filters);
    object
}

fn encode_folder(folder: &CollectionFolder) -> Map<String, Value> {
    let mut object = Map::new();
    object.insert("id".into(), json!(folder.id));
    object.insert("title".into(), json!(folder.title));
    object.insert("coverImageUrl".into(), opt(&folder.cover_image_url));
    object.insert("focusGifUrl".into(), opt(&folder.focus_gif_url));
    object.insert("focusGifEnabled".into(), json!(folder.focus_gif_enabled));
    object.insert("coverEmoji".into(), opt(&folder.cover_emoji));
    object.insert("tileShape".into(), json!(folder.tile_shape));
    object.insert("hideTitle".into(), json!(folder.hide_title));
    object.insert(
        "sources".into(),
        Value::Array(
            folder
                .sources
                .iter()
                .map(|source| Value::Object(encode_source(source)))
                .collect(),
        ),
    );
    object.insert(
        "catalogSources".into(),
        Value::Array(
            folder
                .catalog_sources
                .iter()
                .map(|source| Value::Object(encode_catalog_source(source)))
                .collect(),
        ),
    );
    object.insert("heroBackdropUrl".into(), opt(&folder.hero_backdrop_url));
    object.insert("heroVideoUrl".into(), opt(&folder.hero_video_url));
    object.insert("titleLogoUrl".into(), opt(&folder.title_logo_url));
    object
}

fn encode_collection(collection: &Collection) -> Map<String, Value> {
    let mut object = Map::new();
    object.insert("id".into(), json!(collection.id));
    object.insert("title".into(), json!(collection.title));
    object.insert("backdropImageUrl".into(), opt(&collection.backdrop_image_url));
    object.insert("pinToTop".into(), json!(collection.pin_to_top));
    object.insert("viewMode".into(), json!(collection.view_mode));
    object.insert("showAllTab".into(), json!(collection.show_all_tab));
    object.insert(
        "folders".into(),
        Value::Array(
            collection
                .folders
                .iter()
                .map(|folder| Value::Object(encode_folder(folder)))
                .collect(),
        ),
    );
    object
}

/// `JsonPrimitive.contentOrNull`: a primitive's text, `None` for null or a non-primitive.
fn content(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(flag.to_string()),
        _ => None,
    }
}

/// `asObjectArrayByKey`: the objects of an array by key (the last one wins).
fn objects_by_key(
    value: Option<&Value>,
    key: impl Fn(&Map<String, Value>) -> Option<String>,
) -> HashMap<String, &Map<String, Value>> {
    let mut objects = HashMap::new();
    if let Some(Value::Array(items)) = value {
        for item in items {
            if let Value::Object(object) = item
                && let Some(key) = key(object)
            {
                objects.insert(key, object);
            }
        }
    }
    objects
}

/// `CollectionJsonPreserver.sourceKey`.
fn source_key(object: &Map<String, Value>) -> Option<String> {
    Some(format!(
        "{}|{}|{}",
        content(object.get("addonId"))?,
        content(object.get("type"))?,
        content(object.get("catalogId"))?
    ))
}

/// `CollectionJsonPreserver.unifiedSourceKey`.
fn unified_source_key(object: &Map<String, Value>) -> Option<String> {
    let provider = content(object.get("provider")).unwrap_or_else(|| "addon".into());
    let text = |key: &str| content(object.get(key)).unwrap_or_default();
    if provider.eq_ignore_ascii_case("tmdb") {
        let source_type = content(object.get("tmdbSourceType"))?;
        Some(format!(
            "{provider}|{source_type}|{}|{}|{}",
            text("tmdbId"),
            text("mediaType"),
            text("sortBy")
        ))
    } else if provider.eq_ignore_ascii_case("trakt") {
        let list_id = content(object.get("traktListId"))?;
        Some(format!(
            "{provider}|{list_id}|{}|{}|{}",
            text("mediaType"),
            text("sortBy"),
            text("sortHow")
        ))
    } else {
        Some(format!(
            "{provider}|{}|{}|{}",
            content(object.get("addonId"))?,
            content(object.get("type"))?,
            content(object.get("catalogId"))?
        ))
    }
}

/// `CollectionJsonPreserver.mergeObjects`: the raw keys first, then the encoded ones (an
/// override replaces the encoded value).
fn merge_objects(
    raw: Option<&Map<String, Value>>,
    encoded: Map<String, Value>,
    overrides: &mut HashMap<&'static str, Value>,
) -> Value {
    let mut merged = raw.cloned().unwrap_or_default();
    for (key, value) in encoded {
        let value = overrides.remove(key.as_str()).unwrap_or(value);
        merged.insert(key, value);
    }
    Value::Object(merged)
}

fn merge_folder(raw: Option<&Map<String, Value>>, folder: &CollectionFolder) -> Value {
    let raw_sources = objects_by_key(raw.and_then(|raw| raw.get("sources")), unified_source_key);
    let sources: Vec<Value> = folder
        .resolved_sources()
        .iter()
        .map(|source| {
            let encoded = encode_source(source);
            let raw = unified_source_key(&encoded).and_then(|key| raw_sources.get(&key).copied());
            merge_objects(raw, encoded, &mut HashMap::new())
        })
        .collect();
    let raw_catalog_sources = objects_by_key(raw.and_then(|raw| raw.get("catalogSources")), source_key);
    let catalog_sources: Vec<Value> = folder
        .resolved_catalog_sources()
        .iter()
        .map(|source| {
            let encoded = encode_catalog_source(source);
            let raw = source_key(&encoded).and_then(|key| raw_catalog_sources.get(&key).copied());
            merge_objects(raw, encoded, &mut HashMap::new())
        })
        .collect();
    let mut overrides = HashMap::from([
        ("sources", Value::Array(sources)),
        ("catalogSources", Value::Array(catalog_sources)),
    ]);
    merge_objects(raw, encode_folder(folder), &mut overrides)
}

/// `CollectionJsonPreserver.merge`: the collections as upstream encodes them
/// (`encodeDefaults = true`), over the last stored or pulled JSON, so keys other clients wrote
/// survive at collection, folder, source and catalog-source level. Folders match by `id`,
/// sources by `unifiedSourceKey`, catalog sources by `sourceKey`; a folder's `sources` and
/// `catalogSources` are its resolved lists.
pub fn merge_collections_json(raw: &Value, collections: &[Collection]) -> Value {
    let id = |object: &Map<String, Value>| content(object.get("id"));
    let raw_collections = objects_by_key(Some(raw), id);
    Value::Array(
        collections
            .iter()
            .map(|collection| {
                let raw = raw_collections.get(&collection.id).copied();
                let raw_folders = objects_by_key(raw.and_then(|raw| raw.get("folders")), id);
                let folders: Vec<Value> = collection
                    .folders
                    .iter()
                    .map(|folder| merge_folder(raw_folders.get(&folder.id).copied(), folder))
                    .collect();
                let mut overrides = HashMap::from([("folders", Value::Array(folders))]);
                merge_objects(raw, encode_collection(collection), &mut overrides)
            })
            .collect(),
    )
}

pub fn validate_collections_json(raw: &str) -> CollectionValidationResult {
    match decode_collections(raw) {
        Ok(list) => {
            let folder_count = list.iter().map(|c| c.folders.len()).sum();
            CollectionValidationResult {
                valid: true,
                error: None,
                collection_count: list.len(),
                folder_count,
            }
        }
        Err(err) => CollectionValidationResult {
            valid: false,
            error: Some(err),
            collection_count: 0,
            folder_count: 0,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_upstream_collection_json() {
        let json = r#"[
            {
                "id": "col-1",
                "title": "Streaming Services",
                "pinToTop": true,
                "viewMode": "TABBED_GRID",
                "showAllTab": true,
                "folders": [
                    {
                        "id": "f-1",
                        "title": "Top Picks",
                        "coverEmoji": "🎬",
                        "tileShape": "landscape",
                        "sources": [
                            {
                                "provider": "addon",
                                "addonId": "cinemeta",
                                "type": "movie",
                                "catalogId": "top"
                            }
                        ]
                    }
                ]
            }
        ]"#;
        let parsed = decode_collections(json).unwrap();
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].title, "Streaming Services");
        assert!(parsed[0].pin_to_top);
        assert_eq!(parsed[0].folders.len(), 1);
        assert_eq!(parsed[0].folders[0].tile_shape, "landscape");
        let reencoded = encode_collections(&parsed).unwrap();
        let reparsed = decode_collections(&reencoded).unwrap();
        assert_eq!(parsed, reparsed);
    }

    /// Cloud sync audit CS-03 (`CollectionJsonPreserver.merge`): keys other clients wrote
    /// survive a push at collection, folder, source and catalog-source level.
    #[test]
    fn collections_push_keeps_fields_other_clients_wrote() {
        let remote: Value = serde_json::from_str(
            r#"[{"id":"c1","title":"C","otherClientFlag":true,
            "folders":[{"id":"f1","title":"F","otherClientLayout":"wide",
                "sources":[{"provider":"addon","addonId":"a","type":"movie","catalogId":"x","otherClientSource":1}],
                "catalogSources":[{"addonId":"a","type":"movie","catalogId":"x","otherClientCatalog":"y"}]}]}]"#,
        )
        .unwrap();
        let local = decode_collections(&remote.to_string()).unwrap();
        let pushed = merge_collections_json(&remote, &local);
        assert_eq!(pushed[0]["otherClientFlag"], true);
        assert_eq!(pushed[0]["folders"][0]["otherClientLayout"], "wide");
        assert_eq!(pushed[0]["folders"][0]["sources"][0]["otherClientSource"], 1);
        assert_eq!(
            pushed[0]["folders"][0]["catalogSources"][0]["otherClientCatalog"],
            "y"
        );
        // Merging again is stable, and decoding the merged JSON gives the same collections.
        assert_eq!(merge_collections_json(&pushed, &local), pushed);
        assert_eq!(decode_collections(&pushed.to_string()).unwrap(), local);
    }

    /// Known properties always come from the model, nulls included (`encodeDefaults = true`), so
    /// clearing a field locally clears it in the pushed JSON.
    #[test]
    fn collections_push_encodes_every_property_and_clears_removed_values() {
        let raw = json!([{"id": "c1", "title": "Old", "backdropImageUrl": "https://img.invalid/a.jpg",
            "folders": [{"id": "f1", "title": "F", "coverEmoji": "x"}]}]);
        let mut local = decode_collections(&raw.to_string()).unwrap();
        local[0].title = "New".into();
        local[0].backdrop_image_url = None;
        local[0].folders[0].cover_emoji = None;
        let pushed = merge_collections_json(&raw, &local);
        assert_eq!(pushed[0]["title"], "New");
        assert_eq!(pushed[0]["backdropImageUrl"], Value::Null);
        assert_eq!(pushed[0]["pinToTop"], false);
        assert_eq!(pushed[0]["viewMode"], "TABBED_GRID");
        assert_eq!(pushed[0]["showAllTab"], true);
        let folder = &pushed[0]["folders"][0];
        assert_eq!(folder["coverEmoji"], Value::Null);
        assert_eq!(folder["focusGifEnabled"], true);
        assert_eq!(folder["tileShape"], "poster");
        assert_eq!(folder["hideTitle"], false);
        assert_eq!(folder["heroVideoUrl"], Value::Null);
        // A removed folder or collection is not resurrected from the raw JSON.
        local[0].folders.clear();
        assert_eq!(merge_collections_json(&raw, &local)[0]["folders"], json!([]));
        assert_eq!(merge_collections_json(&raw, &[]), json!([]));
    }

    /// `resolvedSources` / `resolvedCatalogSources`: legacy catalog sources are pushed in both
    /// lists; TMDB and Trakt sources are never catalog sources.
    #[test]
    fn collections_push_writes_the_resolved_source_lists() {
        let raw = json!([{"id": "c1", "title": "C", "folders": [{"id": "f1", "title": "F",
            "catalogSources": [{"addonId": "a", "type": "movie", "catalogId": "x", "genre": " None "}]},
            {"id": "f2", "title": "G", "sources": [
                {"provider": "tmdb", "tmdbSourceType": "LIST", "tmdbId": 7, "keep": true,
                 "filters": {"withGenres": "18", "unknownFilter": 1}},
                {"provider": "trakt", "traktListId": 9},
                {"addonId": "b", "type": "series", "catalogId": "y", "genre": "Drama"}]}]}]);
        let local = decode_collections(&raw.to_string()).unwrap();
        let pushed = merge_collections_json(&raw, &local);
        let legacy = &pushed[0]["folders"][0];
        assert_eq!(
            legacy["sources"],
            json!([{"provider": "addon", "addonId": "a", "type": "movie", "catalogId": "x",
                "genre": null, "tmdbSourceType": null, "title": null, "tmdbId": null,
                "traktListId": null, "mediaType": null, "sortBy": null, "sortHow": null,
                "filters": null}])
        );
        assert_eq!(
            legacy["catalogSources"],
            json!([{"addonId": "a", "type": "movie", "catalogId": "x", "genre": null}])
        );
        let unified = &pushed[0]["folders"][1];
        assert_eq!(unified["sources"][0]["keep"], true);
        assert_eq!(unified["sources"][0]["filters"]["withGenres"], "18");
        assert!(unified["sources"][0]["filters"].get("unknownFilter").is_none());
        assert_eq!(unified["sources"][0]["filters"]["year"], Value::Null);
        assert_eq!(unified["sources"][1]["traktListId"], 9);
        assert_eq!(
            unified["catalogSources"],
            json!([{"addonId": "b", "type": "series", "catalogId": "y", "genre": "Drama"}])
        );
    }

    /// `CollectionSourceSerializationTest`: TMDB and Trakt sources written by the official app
    /// decode, keep every field through a local save, and encode in its exact shape.
    #[test]
    fn upstream_tmdb_and_trakt_sources_round_trip() {
        let upstream: Value = serde_json::from_str(
            r#"[{"id": "collection-1", "title": "Favorites", "backdropImageUrl": null,
            "pinToTop": false, "viewMode": "TABBED_GRID", "showAllTab": true, "folders": [{
            "id": "folder-1", "title": "Lists", "coverImageUrl": "https://image.tmdb.org/t/p/w500/c.jpg",
            "focusGifUrl": null, "focusGifEnabled": true, "coverEmoji": null, "tileShape": "poster",
            "hideTitle": false, "sources": [
                {"provider": "trakt", "addonId": null, "type": null, "catalogId": null, "genre": null,
                 "tmdbSourceType": null, "title": "Criterion Movies", "tmdbId": null,
                 "traktListId": 123456, "mediaType": "MOVIE", "sortBy": "added", "sortHow": "desc",
                 "filters": null},
                {"provider": "tmdb", "addonId": null, "type": null, "catalogId": null, "genre": null,
                 "tmdbSourceType": "DISCOVER", "title": "Without Animation", "tmdbId": null,
                 "traktListId": null, "mediaType": "MOVIE", "sortBy": "popularity.desc", "sortHow": null,
                 "filters": {"withGenres": "28,12", "withoutGenres": "16", "releaseDateGte": "2020-01-01",
                    "releaseDateLte": null, "voteAverageGte": 7.0, "voteAverageLte": null,
                    "voteCountGte": 100, "withOriginalLanguage": "en", "withOriginCountry": null,
                    "withKeywords": null, "withoutKeywords": "9715|818", "withCompanies": null,
                    "withoutCompanies": "420", "withNetworks": null, "year": 2024,
                    "watchRegion": null, "withWatchProviders": null, "withoutWatchProviders": "8|337"}},
                {"provider": "tmdb", "addonId": null, "type": null, "catalogId": null, "genre": null,
                 "tmdbSourceType": "NETWORK", "title": "Netflix", "tmdbId": 213, "traktListId": null,
                 "mediaType": "TV", "sortBy": "popularity.desc", "sortHow": null, "filters": null}],
            "catalogSources": [], "heroBackdropUrl": null, "heroVideoUrl": null, "titleLogoUrl": null}]}]"#,
        )
        .unwrap();
        let decoded = decode_collections(&upstream.to_string()).unwrap();
        let sources = decoded[0].folders[0].resolved_sources();
        assert!(sources[0].is_trakt());
        assert_eq!(sources[0].trakt_list_id, Some(123456));
        assert_eq!(normalize_trakt_list_sort(sources[0].sort_by.as_deref()), "added");
        assert_eq!(normalize_trakt_sort_how(sources[0].sort_how.as_deref()), "desc");
        assert_eq!(sources[1].tmdb_type(), TmdbCollectionSourceType::Discover);
        let filters = sources[1].tmdb_filters().unwrap();
        assert_eq!(filters.without_keywords.as_deref(), Some("9715|818"));
        assert_eq!(filters.vote_average_gte, Some(7.0));
        assert_eq!((filters.vote_count_gte, filters.year), (Some(100), Some(2024)));
        assert_eq!(sources[2].tmdb_media_type(), TmdbCollectionMediaType::Tv);
        assert!(decoded[0].folders[0].resolved_catalog_sources().is_empty());
        // A local save over the pulled JSON writes back exactly what the official app wrote.
        assert_eq!(merge_collections_json(&upstream, &decoded), upstream);
        // Without the raw JSON (a collection made here), the encoding is the same.
        assert_eq!(merge_collections_json(&json!([]), &decoded), upstream);
        // The editor sends JSON numbers as JS writes them: a whole rating is still a Double.
        let mut edited = decoded.clone();
        edited[0].folders[0].sources[1].filters.as_mut().unwrap()["voteAverageGte"] = json!(8);
        let pushed = merge_collections_json(&upstream, &edited);
        assert_eq!(
            pushed[0]["folders"][0]["sources"][1]["filters"]["voteAverageGte"].to_string(),
            "8.0"
        );
    }

    #[test]
    fn source_helpers_follow_the_upstream_enums() {
        assert_eq!(
            TmdbCollectionMediaType::from_value(Some(" Series ")),
            TmdbCollectionMediaType::Tv
        );
        assert_eq!(
            TmdbCollectionMediaType::from_value(Some("TV")),
            TmdbCollectionMediaType::Tv
        );
        assert_eq!(
            TmdbCollectionMediaType::from_value(None),
            TmdbCollectionMediaType::Movie
        );
        assert_eq!(
            TmdbCollectionSourceType::parse("person"),
            Some(TmdbCollectionSourceType::Person)
        );
        assert_eq!(TmdbCollectionSourceType::parse("unknown"), None);
        assert_eq!(normalize_trakt_list_sort(Some(" Votes ")), "votes");
        assert_eq!(normalize_trakt_list_sort(Some("best")), "rank");
        assert_eq!(normalize_trakt_sort_how(None), "asc");
        assert_eq!(kotlin_double_string(7.0), "7.0");
        assert_eq!(kotlin_double_string(6.5), "6.5");
    }

    #[test]
    fn duplicate_collection_ids_keep_the_first_position_and_the_last_value() {
        let raw = r#"[{"id":"a","title":"1"},{"id":"b","title":"2"},{"id":"a","title":"3"}]"#;
        let collections = deduplicated_by_id(decode_collections(raw).unwrap());
        let titles: Vec<&str> = collections.iter().map(|c| c.title.as_str()).collect();
        assert_eq!(titles, ["3", "2"]);
    }
}

/// Local key of the [`CollectionMobileSettings`] payload (`ProfileScopedKey.of("collection_mobile_settings")`,
/// `CollectionMobileSettingsStorage.desktop.kt`), carried by the profile settings blob as
/// `collection_mobile_settings_payload` (`ProfileSettingsSync.kt:272,348`).
pub const COLLECTION_MOBILE_SETTINGS_KEY: &str = "collection_mobile_settings";

/// `FolderKeySeparator`.
const FOLDER_KEY_SEPARATOR: char = '\u{1f}';

/// `CollectionMobileSettingsRepository`: the per-profile "Show GIF when configured" overrides,
/// `collectionId␟folderId` → enabled. Only disabled folders are kept.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CollectionMobileSettings {
    folder_gif_overrides: HashMap<String, bool>,
}

#[derive(Serialize, Deserialize)]
struct StoredCollectionMobileSettingsPayload {
    #[serde(rename = "folder_gif_overrides", default)]
    folder_gif_overrides: Vec<StoredFolderGifOverride>,
}

#[derive(Serialize, Deserialize)]
struct StoredFolderGifOverride {
    collection_id: String,
    folder_id: String,
    #[serde(default = "default_true")]
    enabled: bool,
}

fn folder_key(collection_id: &str, folder_id: &str) -> String {
    format!(
        "{}{FOLDER_KEY_SEPARATOR}{}",
        collection_id.trim(),
        folder_id.trim()
    )
}

impl CollectionMobileSettings {
    /// `loadFromDisk`: an empty or unreadable payload is no override; blank ids are dropped.
    pub fn decode(payload: Option<&str>) -> Self {
        let payload = payload.unwrap_or_default().trim();
        if payload.is_empty() {
            return Self::default();
        }
        let stored = serde_json::from_str::<StoredCollectionMobileSettingsPayload>(payload).ok();
        let folder_gif_overrides = stored
            .map(|stored| stored.folder_gif_overrides)
            .unwrap_or_default()
            .into_iter()
            .filter(|item| !item.collection_id.trim().is_empty() && !item.folder_id.trim().is_empty())
            .map(|item| (folder_key(&item.collection_id, &item.folder_id), item.enabled))
            .collect();
        Self { folder_gif_overrides }
    }

    /// `persist`: `""` without overrides, else the payload sorted by collection and folder id.
    pub fn encode(&self) -> String {
        if self.folder_gif_overrides.is_empty() {
            return String::new();
        }
        let mut folder_gif_overrides: Vec<StoredFolderGifOverride> = self
            .folder_gif_overrides
            .iter()
            .filter_map(|(key, enabled)| {
                let (collection_id, folder_id) = key.split_once(FOLDER_KEY_SEPARATOR)?;
                (!collection_id.trim().is_empty() && !folder_id.trim().is_empty()).then(|| {
                    StoredFolderGifOverride {
                        collection_id: collection_id.to_owned(),
                        folder_id: folder_id.to_owned(),
                        enabled: *enabled,
                    }
                })
            })
            .collect();
        folder_gif_overrides.sort_by(|a, b| {
            (a.collection_id.as_str(), a.folder_id.as_str())
                .cmp(&(b.collection_id.as_str(), b.folder_id.as_str()))
        });
        serde_json::to_string(&StoredCollectionMobileSettingsPayload { folder_gif_overrides })
            .unwrap_or_default()
    }

    /// `isFolderGifEnabled`.
    pub fn is_folder_gif_enabled(&self, collection_id: &str, folder_id: &str) -> bool {
        self.folder_gif_overrides
            .get(&folder_key(collection_id, folder_id))
            .copied()
            .unwrap_or(true)
    }

    /// `applyToCollections`: every folder's `mobileFocusGifEnabled` from the overrides.
    pub fn apply_to_collections(&self, mut collections: Vec<Collection>) -> Vec<Collection> {
        for collection in &mut collections {
            for folder in &mut collection.folders {
                folder.mobile_focus_gif_enabled = self.is_folder_gif_enabled(&collection.id, &folder.id);
            }
        }
        collections
    }

    /// `replaceCollectionFolderGifSettings`: the collection's overrides become its folders'
    /// `mobileFocusGifEnabled` (an enabled folder has no entry).
    pub fn replace_collection_folder_gif_settings(
        &mut self,
        collection_id: &str,
        folders: &[CollectionFolder],
    ) {
        let prefix = format!("{}{FOLDER_KEY_SEPARATOR}", collection_id.trim());
        self.folder_gif_overrides
            .retain(|key, _| !key.starts_with(&prefix));
        for folder in folders {
            if !folder.mobile_focus_gif_enabled {
                self.folder_gif_overrides
                    .insert(folder_key(collection_id, &folder.id), false);
            }
        }
    }
}

/// Round trips against upstream-shaped collections JSON (CS-03, review finding RCS-01).
#[cfg(test)]
mod upstream_round_trip_tests;
