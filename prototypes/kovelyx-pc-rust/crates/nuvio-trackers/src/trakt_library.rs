//! `TraktLibraryRepository` rules: the watchlist and personal list tabs, the list items as
//! library items, the membership index, optimistic membership changes, the stored snapshot
//! and the `/sync/watchlist` and `/users/me/lists/{id}/items` mutation bodies. The requests,
//! caches and storage live in the desktop shell.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

use indexmap::IndexMap;
use nuvio_core::library::LibraryItem;
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::trakt_ids::{TraktExternalIds, normalize_trakt_content_id, parse_trakt_content_ids};

pub const WATCHLIST_KEY: &str = "trakt:watchlist";
pub const PERSONAL_LIST_PREFIX: &str = "trakt:list:";
pub const LIST_FETCH_CONCURRENCY: usize = 3;
pub const TRAKT_PAGE_LIMIT: usize = 1_000;
pub const SNAPSHOT_CACHE_TTL_MS: i64 = 60_000;
pub const LIST_TABS_CACHE_TTL_MS: i64 = 60_000;
pub const FORCE_REFRESH_DEDUP_MS: i64 = 10_000;
pub const MAX_VISIBLE_ERROR_MESSAGE_LENGTH: usize = 240;
/// `TraktLibraryStorage` (`ProfileScopedKey.of("trakt_library")`).
pub const TRAKT_LIBRARY_STORAGE_KEY: &str = "trakt_library";

// `nuvio_core::ui_text` markers of the upstream resources (`localizedString(...)` in
// `TraktLibraryRepository.kt`); the UI shows them in its language.
pub const TRAKT_LIBRARY_LOAD_FAILED: &str = "\u{2}trakt_library_load_failed\u{3}";
pub const TRAKT_WATCHLIST_TITLE: &str = "Watchlist";
pub const TRAKT_ERROR_REQUEST_FAILED: &str = "\u{2}trakt_error_request_failed\u{3}";
pub const TRAKT_ERROR_EMPTY_RESPONSE: &str = "\u{2}trakt_error_empty_response\u{3}";
pub const TRAKT_ERROR_ADD_WATCHLIST_FAILED: &str = "\u{2}trakt_error_add_watchlist_failed\u{3}";
pub const TRAKT_ERROR_ADD_LIST_FAILED: &str = "\u{2}trakt_error_add_list_failed\u{3}";
pub const TRAKT_ERROR_MISSING_IDS: &str = "\u{2}trakt_error_missing_ids\u{3}";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum TraktListType {
    Watchlist,
    Personal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum TraktListPrivacy {
    Private,
    Link,
    Friends,
    Public,
}

impl TraktListPrivacy {
    /// `TraktListPrivacy.fromApi`: unknown values are private.
    pub fn from_api(value: Option<&str>) -> Self {
        match value.map(str::to_ascii_lowercase).as_deref() {
            Some("link") => Self::Link,
            Some("friends") => Self::Friends,
            Some("public") => Self::Public,
            _ => Self::Private,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TraktListTab {
    pub key: String,
    pub title: String,
    #[serde(rename = "type")]
    pub kind: TraktListType,
    #[serde(default)]
    pub trakt_list_id: Option<i64>,
    #[serde(default)]
    pub slug: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub privacy: Option<TraktListPrivacy>,
    #[serde(default)]
    pub sort_by: Option<String>,
    #[serde(default)]
    pub sort_how: Option<String>,
}

impl TraktListTab {
    /// `traktListId?.toString() ?: slug.orEmpty()`.
    pub fn list_id(&self) -> String {
        self.trakt_list_id
            .map(|id| id.to_string())
            .or_else(|| self.slug.clone())
            .unwrap_or_default()
    }
}

/// `fetchListTabs`: the watchlist first.
pub fn watchlist_tab() -> TraktListTab {
    TraktListTab {
        key: WATCHLIST_KEY.into(),
        title: TRAKT_WATCHLIST_TITLE.into(),
        kind: TraktListType::Watchlist,
        trakt_list_id: None,
        slug: None,
        description: None,
        privacy: None,
        sort_by: Some("rank".into()),
        sort_how: Some("asc".into()),
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct TraktLibraryUiState {
    pub list_tabs: Vec<TraktListTab>,
    pub entries_by_list: IndexMap<String, Vec<LibraryItem>>,
    pub all_items: Vec<LibraryItem>,
    pub membership_by_content: BTreeMap<String, BTreeSet<String>>,
    pub is_loading: bool,
    pub has_loaded: bool,
    pub error_message: Option<String>,
}

/// `STORAGE_VERSION`: a payload of another version is read from Trakt again.
const STORAGE_VERSION: i32 = 1;

/// `StoredTraktLibraryPayload`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct StoredTraktLibraryPayload {
    pub version: i32,
    pub list_tabs: Vec<TraktListTab>,
    pub entries_by_list: IndexMap<String, Vec<LibraryItem>>,
}

impl StoredTraktLibraryPayload {
    pub fn from_state(state: &TraktLibraryUiState) -> Self {
        Self {
            version: STORAGE_VERSION,
            list_tabs: state.list_tabs.clone(),
            entries_by_list: state.entries_by_list.clone(),
        }
    }

    /// `loadSnapshotFromDisk`: the stored library, `None` when it is unreadable or older.
    pub fn decode(raw: &str) -> Option<Self> {
        let raw = raw.trim();
        if raw.is_empty() {
            return None;
        }
        match serde_json::from_str::<Self>(raw) {
            Ok(payload) => (payload.version == STORAGE_VERSION).then_some(payload),
            Err(error) => {
                log::warn!("Failed to parse cached Trakt library payload: {error}");
                None
            }
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct TraktListSummaryDto {
    name: Option<String>,
    description: Option<String>,
    privacy: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    sort_by: Option<String>,
    sort_how: Option<String>,
    ids: Option<TraktListIdsDto>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct TraktListIdsDto {
    trakt: Option<i64>,
    slug: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct TraktListItemDto {
    rank: Option<i32>,
    id: Option<i64>,
    listed_at: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    movie: Option<TraktMediaDto>,
    show: Option<TraktMediaDto>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct TraktMediaDto {
    title: Option<String>,
    year: Option<i32>,
    ids: Option<TraktIdsDto>,
    overview: Option<String>,
    rating: Option<f64>,
    genres: Option<Vec<String>>,
    images: Option<TraktImagesDto>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TraktIdsDto {
    pub trakt: Option<i64>,
    pub imdb: Option<String>,
    pub tmdb: Option<i64>,
}

impl TraktIdsDto {
    fn has_any_id(&self) -> bool {
        self.trakt.is_some()
            || self.imdb.as_deref().is_some_and(|imdb| !imdb.trim().is_empty())
            || self.tmdb.is_some()
    }
}

/// `TraktImagesDto` (`TraktImageUtils.kt`).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct TraktImagesDto {
    pub fanart: Option<Vec<String>>,
    pub poster: Option<Vec<String>>,
    pub logo: Option<Vec<String>>,
    pub clearart: Option<Vec<String>>,
    pub banner: Option<Vec<String>>,
    pub thumb: Option<Vec<String>>,
}

static TRAKT_HOST: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^[a-z0-9.-]*trakt\.tv/").unwrap());

/// `String.toTraktImageUrl`.
pub fn to_trakt_image_url(value: &str) -> String {
    let normalized = value.trim();
    let lower = normalized.to_ascii_lowercase();
    if lower.starts_with("https://") {
        normalized.to_owned()
    } else if lower.starts_with("http://") {
        format!("https://{}", &normalized["http://".len()..])
    } else if normalized.starts_with("//") {
        format!("https:{normalized}")
    } else if TRAKT_HOST.is_match(normalized) {
        format!("https://{normalized}")
    } else {
        normalized.to_owned()
    }
}

fn first_image(list: Option<&Vec<String>>) -> Option<String> {
    list?
        .iter()
        .find(|url| !url.trim().is_empty())
        .map(|url| to_trakt_image_url(url))
}

impl TraktImagesDto {
    /// `traktBestPosterUrl`.
    pub fn best_poster(&self) -> Option<String> {
        first_image(self.poster.as_ref()).or_else(|| first_image(self.fanart.as_ref()))
    }

    /// `traktBestBackdropUrl`.
    pub fn best_backdrop(&self) -> Option<String> {
        first_image(self.fanart.as_ref())
            .or_else(|| first_image(self.banner.as_ref()))
            .or_else(|| first_image(self.thumb.as_ref()))
            .or_else(|| first_image(self.poster.as_ref()))
    }

    /// `traktBestLogoUrl`.
    pub fn best_logo(&self) -> Option<String> {
        first_image(self.logo.as_ref()).or_else(|| first_image(self.clearart.as_ref()))
    }
}

/// `fetchPersonalLists`: the personal lists of `/users/me/lists` as tabs.
pub fn parse_personal_lists(body: &str) -> Result<Vec<TraktListTab>, String> {
    let lists: Vec<TraktListSummaryDto> = serde_json::from_str(body).map_err(|error| error.to_string())?;
    Ok(lists
        .into_iter()
        .filter(|list| {
            list.kind
                .as_deref()
                .is_some_and(|kind| kind.eq_ignore_ascii_case("personal"))
        })
        .filter_map(|list| {
            let ids = list.ids.unwrap_or_default();
            let trakt_id = ids.trakt;
            let list_id_path = trakt_id.map(|id| id.to_string()).or_else(|| ids.slug.clone())?;
            let fallback_title = match trakt_id {
                Some(id) => format!("List {id}"),
                None => format!("List {list_id_path}"),
            };
            Some(TraktListTab {
                key: format!("{PERSONAL_LIST_PREFIX}{list_id_path}"),
                title: list
                    .name
                    .filter(|name| !name.is_empty())
                    .unwrap_or(fallback_title),
                kind: TraktListType::Personal,
                trakt_list_id: trakt_id,
                slug: ids.slug,
                description: list.description,
                privacy: Some(TraktListPrivacy::from_api(list.privacy.as_deref())),
                sort_by: list.sort_by,
                sort_how: list.sort_how,
            })
        })
        .collect())
}

/// One page of list items.
pub fn parse_list_items(body: &str) -> Result<Vec<TraktListItemDto>, String> {
    serde_json::from_str(body).map_err(|error| error.to_string())
}

/// `fetchPagedListItems`: stop on the last page or a short page.
pub fn is_last_page(page: i32, page_count: Option<i32>, page_items: usize) -> bool {
    page >= page_count.unwrap_or(page) || page_items < TRAKT_PAGE_LIMIT
}

/// `buildSortQuery`.
pub fn build_sort_query(sort_by: Option<&str>, sort_how: Option<&str>) -> String {
    let mut query = String::new();
    if let Some(sort_by) = sort_by.filter(|value| !value.trim().is_empty()) {
        query.push_str("&sort_by=");
        query.push_str(sort_by);
    }
    if let Some(sort_how) = sort_how.filter(|value| !value.trim().is_empty()) {
        query.push_str("&sort_how=");
        query.push_str(sort_how);
    }
    query
}

pub fn watchlist_path(kind: &str, page: i32) -> String {
    format!("/users/me/watchlist/{kind}/rank?extended=full,images&page={page}&limit={TRAKT_PAGE_LIMIT}")
}

pub fn personal_list_path(list_id: &str, kind: &str, page: i32, sort_query: &str) -> String {
    format!(
        "/users/me/lists/{list_id}/items/{kind}?extended=full,images&page={page}&limit={TRAKT_PAGE_LIMIT}{sort_query}"
    )
}

/// `fetchWatchlistItems`: newest first.
pub fn watchlist_items(dtos: &[TraktListItemDto], now_ms: i64) -> Vec<LibraryItem> {
    let mut items: Vec<LibraryItem> = dtos
        .iter()
        .filter_map(|dto| map_to_library_item(dto, now_ms))
        .collect();
    items.sort_by_key(|item| std::cmp::Reverse(item.saved_at_epoch_ms));
    items
}

/// `fetchPersonalListItems`: by rank, then newest first.
pub fn personal_list_items(dtos: &[TraktListItemDto], now_ms: i64) -> Vec<LibraryItem> {
    let mut items: Vec<LibraryItem> = dtos
        .iter()
        .filter_map(|dto| map_to_library_item(dto, now_ms))
        .collect();
    items.sort_by(|left, right| {
        left.trakt_rank
            .unwrap_or(i32::MAX)
            .cmp(&right.trakt_rank.unwrap_or(i32::MAX))
            .then(right.saved_at_epoch_ms.cmp(&left.saved_at_epoch_ms))
    });
    items
}

/// `mapToLibraryItem`.
pub fn map_to_library_item(item: &TraktListItemDto, now_ms: i64) -> Option<LibraryItem> {
    let kind = match item.kind.as_deref().map(str::to_lowercase).as_deref() {
        Some("movie") => "movie",
        Some("show") => "series",
        _ => return None,
    };
    let media = if kind == "movie" {
        item.movie.as_ref()
    } else {
        item.show.as_ref()
    }?;
    let ids = media.ids.as_ref();
    let fallback_id = if let Some(trakt) = ids.and_then(|ids| ids.trakt) {
        format!("trakt:{trakt}")
    } else if let Some(id) = item.id {
        format!("trakt-item:{id}")
    } else {
        let title = media.title.as_deref().filter(|title| !title.trim().is_empty())?;
        format!("{kind}:{}:{}", title.to_lowercase(), media.year.unwrap_or(0))
    };
    let external = ids.map(|ids| TraktExternalIds {
        trakt: ids.trakt,
        imdb: ids.imdb.clone(),
        tmdb: ids.tmdb,
        slug: None,
    });
    let id = normalize_trakt_content_id(external.as_ref(), Some(&fallback_id));
    if id.trim().is_empty() {
        return None;
    }
    let images = media.images.clone().unwrap_or_default();
    let saved_at = item
        .listed_at
        .as_deref()
        .filter(|value| !value.trim().is_empty())
        .and_then(nuvio_core::release_date::parse_zoned_iso_date_time_to_epoch_ms)
        .unwrap_or(now_ms);
    Some(LibraryItem {
        name: media
            .title
            .clone()
            .filter(|title| !title.is_empty())
            .unwrap_or_else(|| id.clone()),
        id,
        kind: kind.into(),
        poster: if media.images.is_some() {
            images.best_poster()
        } else {
            None
        },
        banner: if media.images.is_some() {
            images.best_backdrop()
        } else {
            None
        },
        logo: if media.images.is_some() {
            images.best_logo()
        } else {
            None
        },
        description: media.overview.clone(),
        release_info: media.year.map(|year| year.to_string()),
        imdb_rating: media.rating.map(kotlin_double_text),
        genres: media.genres.clone().unwrap_or_default(),
        trakt_rank: item.rank,
        imdb_id: ids
            .and_then(|ids| ids.imdb.clone())
            .filter(|imdb| !imdb.trim().is_empty()),
        tmdb_id: ids.and_then(|ids| ids.tmdb),
        trakt_id: ids.and_then(|ids| ids.trakt),
        saved_at_epoch_ms: saved_at,
        ..LibraryItem::default()
    })
}

/// `Double.toString()`: integral values keep one decimal.
fn kotlin_double_text(value: f64) -> String {
    if value.is_finite() && value.fract() == 0.0 && value.abs() < 1e7 {
        format!("{value:.1}")
    } else {
        value.to_string()
    }
}

/// `normalizeType`.
pub fn normalize_type(kind: &str) -> String {
    let normalized = kind.trim().to_lowercase();
    match normalized.as_str() {
        "movie" | "film" => "movie".into(),
        "tv" | "show" | "series" | "tvshow" => "series".into(),
        _ => normalized,
    }
}

/// `contentKey`.
pub fn content_key(item_id: &str, item_type: &str) -> String {
    let parsed = parse_trakt_content_ids(item_id);
    let normalized = normalize_trakt_content_id(Some(&parsed), Some(item_id.trim()));
    let stable = if normalized.trim().is_empty() {
        item_id.trim().to_owned()
    } else {
        normalized
    };
    format!("{}:{stable}", normalize_type(item_type))
}

/// `allContentKeys`.
pub fn all_content_keys(entry: &LibraryItem) -> BTreeSet<String> {
    let kind = normalize_type(&entry.kind);
    let mut keys = BTreeSet::from([content_key(&entry.id, &entry.kind)]);
    if let Some(imdb) = entry.imdb_id.as_deref().filter(|imdb| !imdb.trim().is_empty()) {
        keys.insert(format!("{kind}:{imdb}"));
    }
    if let Some(tmdb) = entry.tmdb_id {
        keys.insert(format!("{kind}:tmdb:{tmdb}"));
    }
    if let Some(trakt) = entry.trakt_id {
        keys.insert(format!("{kind}:trakt:{trakt}"));
    }
    keys
}

/// `rebuildUiState`: entries per tab, the membership index, `listKeys` and the newest-first
/// union.
pub fn rebuild_ui_state(
    list_tabs: Vec<TraktListTab>,
    entries_by_list: &IndexMap<String, Vec<LibraryItem>>,
) -> TraktLibraryUiState {
    let mut normalized: IndexMap<String, Vec<LibraryItem>> = IndexMap::new();
    for tab in &list_tabs {
        normalized.insert(
            tab.key.clone(),
            entries_by_list.get(&tab.key).cloned().unwrap_or_default(),
        );
    }
    let mut membership: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (list_key, entries) in &normalized {
        for entry in entries {
            for key in all_content_keys(entry) {
                membership.entry(key).or_default().insert(list_key.clone());
            }
        }
    }
    let list_keys_of = |entry: &LibraryItem| {
        membership
            .get(&content_key(&entry.id, &entry.kind))
            .cloned()
            .unwrap_or_default()
    };
    let with_membership: IndexMap<String, Vec<LibraryItem>> = normalized
        .into_iter()
        .map(|(key, entries)| {
            let entries = entries
                .into_iter()
                .map(|mut entry| {
                    entry.list_keys = list_keys_of(&entry);
                    entry
                })
                .collect();
            (key, entries)
        })
        .collect();
    let mut flat: Vec<&LibraryItem> = with_membership.values().flatten().collect();
    flat.sort_by_key(|item| std::cmp::Reverse(item.saved_at_epoch_ms));
    let mut all_by_content: IndexMap<String, LibraryItem> = IndexMap::new();
    for entry in flat {
        let key = content_key(&entry.id, &entry.kind);
        let mut item = entry.clone();
        item.list_keys = membership.get(&key).cloned().unwrap_or_default();
        // `LinkedHashMap[key] = value` keeps the first insertion position.
        all_by_content.insert(key, item);
    }
    let mut all_items: Vec<LibraryItem> = all_by_content.into_values().collect();
    all_items.sort_by_key(|item| std::cmp::Reverse(item.saved_at_epoch_ms));
    TraktLibraryUiState {
        list_tabs,
        entries_by_list: with_membership,
        all_items,
        membership_by_content: membership,
        is_loading: false,
        has_loaded: true,
        error_message: None,
    }
}

impl TraktLibraryUiState {
    /// `isInAnyList`.
    pub fn is_in_any_list(&self, item_id: &str, item_type: &str) -> bool {
        self.membership_by_content
            .get(&content_key(item_id, item_type))
            .is_some_and(|lists| !lists.is_empty())
    }

    /// `getMembershipSnapshot`: one flag per tab.
    pub fn membership(&self, item: &LibraryItem) -> IndexMap<String, bool> {
        let lists = self.membership_by_content.get(&content_key(&item.id, &item.kind));
        self.list_tabs
            .iter()
            .map(|tab| {
                (
                    tab.key.clone(),
                    lists.is_some_and(|lists| lists.contains(&tab.key)),
                )
            })
            .collect()
    }

    /// `TraktTrackingLibraryProvider.find`.
    pub fn find(&self, content_id: &str) -> Option<&LibraryItem> {
        self.all_items.iter().find(|item| item.id == content_id)
    }

    /// `TraktTrackingLibraryProvider.contains`.
    pub fn contains(&self, content_id: &str, content_type: Option<&str>) -> bool {
        match content_type {
            Some(kind) => self.is_in_any_list(content_id, kind),
            None => self
                .find(content_id)
                .is_some_and(|item| self.is_in_any_list(&item.id, &item.kind)),
        }
    }
}

/// `toggledTraktWatchlistMembership`.
pub fn toggled_watchlist_membership(
    current: &IndexMap<String, bool>,
    watchlist_key: &str,
) -> IndexMap<String, bool> {
    let mut toggled = current.clone();
    let value = current.get(watchlist_key) != Some(&true);
    toggled.insert(watchlist_key.to_owned(), value);
    toggled
}

/// `applyOptimisticMembershipChanges`.
pub fn apply_optimistic_membership_changes(
    state: &TraktLibraryUiState,
    item: &LibraryItem,
    desired: &IndexMap<String, bool>,
    now_ms: i64,
) -> TraktLibraryUiState {
    if state.list_tabs.is_empty() {
        return state.clone();
    }
    let key = content_key(&item.id, &item.kind);
    let current = state.membership_by_content.get(&key).cloned().unwrap_or_default();
    let mut entries = state.entries_by_list.clone();
    let mut keys: Vec<String> = current.iter().cloned().collect();
    for list in desired.keys() {
        if !keys.contains(list) {
            keys.push(list.clone());
        }
    }
    for list in keys {
        let before = current.contains(&list);
        let after = desired.get(&list) == Some(&true);
        if before == after {
            continue;
        }
        let remaining: Vec<LibraryItem> = entries
            .get(&list)
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|entry| !all_content_keys(entry).contains(&key))
            .collect();
        if after {
            let mut updated = vec![resolve_optimistic_item(state, item, now_ms)];
            updated.extend(remaining);
            entries.insert(list, updated);
        } else {
            entries.insert(list, remaining);
        }
    }
    rebuild_ui_state(state.list_tabs.clone(), &entries)
}

/// `resolveOptimisticItem`.
fn resolve_optimistic_item(state: &TraktLibraryUiState, item: &LibraryItem, now_ms: i64) -> LibraryItem {
    let key = content_key(&item.id, &item.kind);
    let existing = state
        .all_items
        .iter()
        .find(|entry| all_content_keys(entry).contains(&key));
    let base = existing.unwrap_or(item);
    let saved_at = [base.saved_at_epoch_ms, item.saved_at_epoch_ms]
        .into_iter()
        .find(|value| *value > 0)
        .unwrap_or(now_ms);
    LibraryItem {
        saved_at_epoch_ms: saved_at,
        ..base.clone()
    }
}

#[derive(Debug, Serialize)]
struct MutationRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    movies: Option<Vec<MutationItem>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    shows: Option<Vec<MutationItem>>,
}

/// `encodeDefaults = true`: absent values are written as `null`.
#[derive(Debug, Serialize)]
struct MutationItem {
    title: Option<String>,
    year: Option<i32>,
    ids: TraktIdsDto,
}

static YEAR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(19|20)\d{2}").unwrap());

/// `extractYear`.
pub fn extract_year(release_info: Option<&str>) -> Option<i32> {
    let text = release_info.filter(|value| !value.trim().is_empty())?;
    YEAR.find(text)?.as_str().parse().ok()
}

/// `buildMutationBody`: the movie or show with its ids (`resolveIds`).
pub fn build_mutation_body(item: &LibraryItem) -> Result<String, String> {
    let parsed = parse_trakt_content_ids(&item.id);
    let ids = TraktIdsDto {
        imdb: item.imdb_id.clone().or(parsed.imdb),
        tmdb: item.tmdb_id.or(parsed.tmdb),
        trakt: item.trakt_id.or(parsed.trakt),
    };
    if !ids.has_any_id() {
        return Err(TRAKT_ERROR_MISSING_IDS.into());
    }
    let entry = MutationItem {
        title: Some(item.name.clone()),
        year: extract_year(item.release_info.as_deref()),
        ids,
    };
    let request = if normalize_type(&item.kind) == "movie" {
        MutationRequest {
            movies: Some(vec![entry]),
            shows: None,
        }
    } else {
        MutationRequest {
            movies: None,
            shows: Some(vec![entry]),
        }
    };
    serde_json::to_string(&request).map_err(|error| error.to_string())
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct MutationResponse {
    added: Option<MutationCount>,
    existing: Option<MutationCount>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct MutationCount {
    movies: Option<i64>,
    shows: Option<i64>,
    seasons: Option<i64>,
    episodes: Option<i64>,
}

impl MutationCount {
    fn total(&self) -> i64 {
        self.movies.unwrap_or(0)
            + self.shows.unwrap_or(0)
            + self.seasons.unwrap_or(0)
            + self.episodes.unwrap_or(0)
    }
}

/// `isSuccessfulAddResponse`.
pub fn is_successful_add_response(body: &str) -> bool {
    if body.trim().is_empty() {
        return false;
    }
    let Ok(parsed) = serde_json::from_str::<MutationResponse>(body) else {
        return false;
    };
    parsed.added.as_ref().map_or(0, MutationCount::total) > 0
        || parsed.existing.as_ref().map_or(0, MutationCount::total) > 0
}

/// `errorMessageForStatus`.
pub fn error_message_for_status(status: u16, default_message: &str) -> String {
    match status {
        401 | 403 => nuvio_core::ui_text::marker("trakt_error_authorization_expired"),
        404 => nuvio_core::ui_text::marker("trakt_error_list_not_found"),
        420 => nuvio_core::ui_text::marker("trakt_error_list_limit_reached"),
        429 => nuvio_core::ui_text::marker("trakt_error_rate_limit_reached"),
        _ => format!("{default_message} ({status})"),
    }
}

/// `traktLibraryLoadErrorMessage` with `userVisibleMessage`.
pub fn load_error_message(detail: &str) -> String {
    let first_line = detail.trim().lines().next().unwrap_or_default().trim();
    let visible = if first_line.chars().count() <= MAX_VISIBLE_ERROR_MESSAGE_LENGTH {
        first_line.to_owned()
    } else {
        let cut: String = first_line
            .chars()
            .take(MAX_VISIBLE_ERROR_MESSAGE_LENGTH)
            .collect();
        format!("{}...", cut.trim_end())
    };
    if visible.is_empty() || visible.eq_ignore_ascii_case(TRAKT_LIBRARY_LOAD_FAILED) {
        TRAKT_LIBRARY_LOAD_FAILED.into()
    } else {
        visible
    }
}

impl TraktLibraryUiState {
    /// Diagnostics only: entry count and approximate bytes of the in-memory library snapshot.
    pub fn memory_stats(&self) -> (usize, usize) {
        let entries = self.all_items.len() + self.entries_by_list.values().map(Vec::len).sum::<usize>();
        let bytes = serde_json::to_vec(&self.list_tabs)
            .map(|value| value.len())
            .unwrap_or(0)
            + serde_json::to_vec(&self.entries_by_list)
                .map(|value| value.len())
                .unwrap_or(0)
            + serde_json::to_vec(&self.all_items)
                .map(|value| value.len())
                .unwrap_or(0)
            + serde_json::to_vec(&self.membership_by_content)
                .map(|value| value.len())
                .unwrap_or(0);
        (entries, bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tab(key: &str, kind: TraktListType) -> TraktListTab {
        TraktListTab {
            key: key.into(),
            title: key.into(),
            kind,
            trakt_list_id: None,
            slug: None,
            description: None,
            privacy: None,
            sort_by: None,
            sort_how: None,
        }
    }

    fn item(id: &str, kind: &str, saved: i64) -> LibraryItem {
        LibraryItem {
            id: id.into(),
            kind: kind.into(),
            name: id.into(),
            imdb_id: id.starts_with("tt").then(|| id.to_owned()),
            saved_at_epoch_ms: saved,
            ..LibraryItem::default()
        }
    }

    #[test]
    fn maps_list_items_with_ids_images_and_fallbacks() {
        let page = parse_list_items(
            r#"[
              {"rank":2,"id":7,"listed_at":"2024-01-02T00:00:00.000Z","type":"movie",
               "movie":{"title":"Film","year":2020,"rating":8.0,"genres":["drama"],
                        "ids":{"trakt":10,"imdb":"tt1","tmdb":20},
                        "images":{"poster":["walter-r2.trakt.tv/p.jpg"],"fanart":["//f.jpg"],"clearart":["http://c.png"]}}},
              {"rank":1,"id":8,"type":"show","show":{"title":"Show","ids":{"trakt":11,"tmdb":21}}},
              {"id":9,"type":"episode"}
            ]"#,
        )
        .unwrap();
        let items = personal_list_items(&page, 5);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].id, "tmdb:21");
        assert_eq!(items[0].kind, "series");
        assert_eq!(items[0].saved_at_epoch_ms, 5);
        let film = &items[1];
        assert_eq!(film.id, "tt1");
        assert_eq!(film.poster.as_deref(), Some("https://walter-r2.trakt.tv/p.jpg"));
        assert_eq!(film.banner.as_deref(), Some("https://f.jpg"));
        assert_eq!(film.logo.as_deref(), Some("https://c.png"));
        assert_eq!(film.imdb_rating.as_deref(), Some("8.0"));
        assert_eq!(film.release_info.as_deref(), Some("2020"));
        assert_eq!(
            (film.tmdb_id, film.trakt_id, film.trakt_rank),
            (Some(20), Some(10), Some(2))
        );
    }

    #[test]
    fn personal_lists_become_tabs() {
        let tabs = parse_personal_lists(
            r#"[{"name":"","type":"personal","privacy":"public","ids":{"trakt":5,"slug":"mine"}},
                {"name":"Shared","type":"official","ids":{"trakt":6}},
                {"name":"Slug","type":"Personal","ids":{"slug":"s"}}]"#,
        )
        .unwrap();
        assert_eq!(tabs.len(), 2);
        assert_eq!(tabs[0].key, "trakt:list:5");
        assert_eq!(tabs[0].title, "List 5");
        assert_eq!(tabs[0].privacy, Some(TraktListPrivacy::Public));
        assert_eq!(tabs[1].key, "trakt:list:s");
        assert_eq!(tabs[1].list_id(), "s");
    }

    #[test]
    fn rebuild_indexes_membership_and_optimistic_changes_follow_it() {
        let tabs = vec![
            tab(WATCHLIST_KEY, TraktListType::Watchlist),
            tab("trakt:list:1", TraktListType::Personal),
        ];
        let mut entries = IndexMap::new();
        entries.insert(WATCHLIST_KEY.to_owned(), vec![item("tt1", "movie", 10)]);
        entries.insert(
            "trakt:list:1".to_owned(),
            vec![item("tt1", "movie", 20), item("tt2", "series", 5)],
        );
        let state = rebuild_ui_state(tabs, &entries);
        assert_eq!(state.all_items.len(), 2);
        // The later (older) entry replaces the value, as `LinkedHashMap[key] = value` does.
        assert_eq!(state.all_items[0].saved_at_epoch_ms, 10);
        assert_eq!(state.all_items[0].list_keys.len(), 2);
        assert!(state.contains("tt2", Some("tv")));
        assert!(state.contains("tt1", None));
        let membership = state.membership(&item("tt2", "series", 0));
        assert_eq!(membership.get(WATCHLIST_KEY), Some(&false));
        let desired = toggled_watchlist_membership(&membership, WATCHLIST_KEY);
        assert_eq!(desired.get(WATCHLIST_KEY), Some(&true));
        let updated = apply_optimistic_membership_changes(&state, &item("tt2", "series", 0), &desired, 99);
        assert_eq!(updated.entries_by_list[WATCHLIST_KEY][0].id, "tt2");
        assert_eq!(updated.entries_by_list[WATCHLIST_KEY][0].saved_at_epoch_ms, 5);
        let removed = apply_optimistic_membership_changes(
            &updated,
            &item("tt1", "movie", 0),
            &IndexMap::from([
                (WATCHLIST_KEY.to_owned(), false),
                ("trakt:list:1".to_owned(), false),
            ]),
            99,
        );
        assert!(!removed.contains("tt1", Some("movie")));
    }

    #[test]
    fn mutation_bodies_and_responses() {
        let mut movie = item("tmdb:5", "movie", 0);
        movie.release_info = Some("2019-2021".into());
        assert_eq!(
            build_mutation_body(&movie).unwrap(),
            r#"{"movies":[{"title":"tmdb:5","year":2019,"ids":{"trakt":null,"imdb":null,"tmdb":5}}]}"#
        );
        assert!(build_mutation_body(&item("custom", "series", 0)).is_err());
        assert!(is_successful_add_response(
            r#"{"added":{"movies":0},"existing":{"shows":1}}"#
        ));
        assert!(!is_successful_add_response(r#"{"added":{"movies":0}}"#));
        assert!(!is_successful_add_response(""));
        assert_eq!(
            error_message_for_status(500, TRAKT_ERROR_REQUEST_FAILED),
            "\u{2}trakt_error_request_failed\u{3} (500)"
        );
        assert_eq!(build_sort_query(Some("rank"), Some(" ")), "&sort_by=rank");
        assert!(is_last_page(1, None, 1_000));
        assert!(!is_last_page(1, Some(2), 1_000));
        assert_eq!(load_error_message(""), TRAKT_LIBRARY_LOAD_FAILED);
    }

    #[test]
    fn stored_payload_round_trips() {
        let tabs = vec![watchlist_tab()];
        let mut entries = IndexMap::new();
        entries.insert(WATCHLIST_KEY.to_owned(), vec![item("tt1", "movie", 1)]);
        let state = rebuild_ui_state(tabs, &entries);
        let raw = serde_json::to_string(&StoredTraktLibraryPayload::from_state(&state)).unwrap();
        assert!(raw.contains(r#""type":"WATCHLIST""#));
        let decoded = StoredTraktLibraryPayload::decode(&raw).unwrap();
        assert_eq!(
            rebuild_ui_state(decoded.list_tabs, &decoded.entries_by_list),
            state
        );
    }

    /// `TraktLibraryPersistenceTest`: only a readable payload of this version is restored.
    #[test]
    fn stored_libraries_without_the_current_version_are_ignored() {
        let payload = |version: &str| {
            format!(
                r#"{{{version}"listTabs":[{{"key":"trakt:watchlist","title":"Watchlist","type":"WATCHLIST"}},
                {{"key":"trakt:list:7","title":"Favourites","type":"PERSONAL","traktListId":7}}],
                "entriesByList":{{"trakt:watchlist":[{{"id":"tt1","type":"series","name":"Show","savedAtEpochMs":1}}]}}}}"#
            )
        };
        let stored = StoredTraktLibraryPayload::decode(&payload(r#""version":1,"#)).unwrap();
        let state = rebuild_ui_state(stored.list_tabs, &stored.entries_by_list);
        assert_eq!(state.list_tabs.len(), 2);
        assert!(state.contains("tt1", Some("series")));
        for ignored in [payload(""), "{not json".to_owned(), String::new()] {
            assert_eq!(StoredTraktLibraryPayload::decode(&ignored), None, "{ignored}");
        }
    }

    #[test]
    fn contains_resolves_alias_only_posters() {
        let entry = LibraryItem {
            id: "tmdb:1".into(),
            kind: "movie".into(),
            name: "Alias Test".into(),
            imdb_id: Some("tt1".into()),
            tmdb_id: Some(1),
            ..LibraryItem::default()
        };
        let mut entries = IndexMap::new();
        entries.insert("watchlist".to_string(), vec![entry]);
        let state = rebuild_ui_state(vec![tab("watchlist", TraktListType::Watchlist)], &entries);
        assert!(state.contains("tt1", Some("movie")));
        assert!(state.contains("tmdb:1", Some("movie")));
        assert!(!state.contains("tt2", Some("movie")));
    }
}
