//! `MdbListLibraryModels.kt` (tabs), `MdbListLibraryDecoder.kt`, `MdbListLibraryRemote.kt`,
//! `MdbListLibraryProjection.kt`, `MdbListLibraryMutation.kt`, `MdbListLibraryWriter.kt` and
//! `MdbListLibraryService.kt` at `upstream/Dev` @ `3bc13a527`: the watchlist and lists of the
//! account as the library source, kept in the sync snapshot.

use super::api::MdbListApiClient;
use super::auth::MdbListAuthScope;
use super::http::{MdbListError, MdbListHttpEngine, NowFn};
use super::library_models::*;
use super::projection::source_url;
use super::sync::{
    MdbListItemType, MdbListMedia, MdbListMediaIndex, MdbListPage, MdbListSyncSnapshot, array_value,
    child_object, decode_ids, flag, image_url, integer, mdblist_timestamp, number, object_value, page,
    response_element, text,
};
use super::sync_repository::{
    AUTOMATIC_INTERVAL_MS, ERROR_RETRY_MS, MdbListSyncRepository, TrackingRefreshGate,
};
use crate::tracking_media::{
    LibraryListPrivacy, TrackingLibraryTab, TrackingLibraryTabKind, TrackingRefreshIntent,
    extract_tracking_year,
};
use indexmap::{IndexMap, IndexSet};
use nuvio_core::library::LibraryItem;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

const MOVIE_CONTENT_TYPES: &[&str] = &["movie"];
const SHOW_CONTENT_TYPES: &[&str] = &["series", "show", "tv", "anime"];

fn supported_content_types(media_type: Option<MdbListItemType>) -> Option<Vec<String>> {
    let types: Vec<&str> = match media_type {
        Some(MdbListItemType::Movie) => MOVIE_CONTENT_TYPES.to_vec(),
        Some(MdbListItemType::Show) => SHOW_CONTENT_TYPES.to_vec(),
        _ => MOVIE_CONTENT_TYPES
            .iter()
            .chain(SHOW_CONTENT_TYPES)
            .copied()
            .collect(),
    };
    Some(types.into_iter().map(str::to_string).collect())
}

fn read_only_tab(
    key: String,
    title: &str,
    description: Option<String>,
    media_type: Option<MdbListItemType>,
) -> TrackingLibraryTab {
    TrackingLibraryTab {
        key,
        title: title.to_string(),
        kind: TrackingLibraryTabKind::External,
        supported_content_types: supported_content_types(media_type),
        is_membership_destination: false,
        description,
        privacy: None,
    }
}

impl MdbListLibraryList {
    pub fn tab(&self) -> TrackingLibraryTab {
        TrackingLibraryTab {
            key: self.key(),
            title: self.name.clone(),
            kind: TrackingLibraryTabKind::Personal,
            supported_content_types: supported_content_types(self.media_type),
            is_membership_destination: true,
            description: self.description.clone(),
            privacy: Some(if self.private {
                LibraryListPrivacy::Private
            } else {
                LibraryListPrivacy::Public
            }),
        }
    }
}

impl MdbListDynamicList {
    /// Filled by its filters on MDBList: items cannot be added or removed.
    pub fn tab(&self) -> TrackingLibraryTab {
        read_only_tab(self.key(), &self.name, self.description.clone(), self.media_type)
    }
}

impl MdbListExternalList {
    /// Mirrors another service: MDBList only allows reading it.
    pub fn tab(&self) -> TrackingLibraryTab {
        read_only_tab(self.key(), &self.name, self.source.clone(), self.media_type)
    }
}

impl MdbListLikedList {
    /// Belongs to another user: it can only be read.
    pub fn tab(&self) -> TrackingLibraryTab {
        read_only_tab(self.key(), &self.name, self.description.clone(), self.media_type)
    }
}

/// `MdbListLibraryListOption`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct MdbListLibraryListOption {
    pub key: String,
    pub name: String,
    pub visible: bool,
}

impl MdbListLibrarySnapshot {
    /// `tabs`.
    pub fn tabs(&self) -> Vec<TrackingLibraryTab> {
        let mut tabs = vec![TrackingLibraryTab {
            key: MDBLIST_WATCHLIST_KEY.into(),
            title: "Watchlist".into(),
            kind: TrackingLibraryTabKind::Watchlist,
            supported_content_types: supported_content_types(None),
            is_membership_destination: true,
            description: None,
            privacy: None,
        }];
        tabs.extend(self.lists.iter().map(MdbListLibraryList::tab));
        tabs.extend(self.dynamic_lists.iter().map(MdbListDynamicList::tab));
        tabs.extend(self.external_lists.iter().map(MdbListExternalList::tab));
        tabs.extend(self.liked_lists.iter().map(MdbListLikedList::tab));
        tabs
    }

    /// `visibleTabs`: lists hidden in the MDBList settings are left out.
    pub fn visible_tabs(&self) -> Vec<TrackingLibraryTab> {
        self.tabs()
            .into_iter()
            .filter(|tab| !self.hidden_list_keys.contains(&tab.key))
            .collect()
    }

    /// `visible`: the items of the visible lists only.
    pub fn visible(&self) -> MdbListLibrarySnapshot {
        if self.hidden_list_keys.is_empty() {
            return self.clone();
        }
        let mut visible = self.clone();
        visible
            .items_by_list
            .retain(|key, _| !self.hidden_list_keys.contains(key));
        visible
    }

    /// `listOptions`: every list except the Watchlist can be hidden.
    pub fn list_options(&self) -> Vec<MdbListLibraryListOption> {
        self.tabs()
            .into_iter()
            .filter(|tab| tab.kind != TrackingLibraryTabKind::Watchlist)
            .map(|tab| MdbListLibraryListOption {
                visible: !self.hidden_list_keys.contains(&tab.key),
                key: tab.key,
                name: tab.title,
            })
            .collect()
    }
}

// ---- `MdbListLibraryDecoder` ----

/// `mdbListLibraryType`.
pub fn library_type(kind: &str) -> Option<MdbListItemType> {
    match kind.to_lowercase().as_str() {
        "movie" => Some(MdbListItemType::Movie),
        "show" | "series" | "tv" | "anime" => Some(MdbListItemType::Show),
        _ => None,
    }
}

fn array_root(body: &str) -> Result<Vec<Value>, MdbListError> {
    match response_element(body)? {
        Value::Array(rows) => Ok(rows),
        _ => Err(MdbListError::Decoding),
    }
}

/// The declared media type, or `None` to skip a row with an unsupported one.
fn list_media_type(row: &Map<String, Value>) -> Option<Option<MdbListItemType>> {
    match text(row, &["mediatype"]) {
        None => Some(None),
        Some(declared) => library_type(&declared).map(Some),
    }
}

fn user_list_id(row: &Map<String, Value>) -> Result<i64, MdbListError> {
    let id = number(row, &["id"]).or_else(|| {
        let ids = array_value(row, "ids").ok()?;
        if ids.len() != 1 {
            return None;
        }
        match &ids[0] {
            Value::String(text) => text.parse().ok(),
            Value::Number(number) => number.to_string().parse().ok(),
            _ => None,
        }
    });
    id.filter(|id| *id > 0).ok_or(MdbListError::Decoding)
}

fn unique_ids<T>(lists: Vec<T>, id: impl Fn(&T) -> i64) -> Result<Vec<T>, MdbListError> {
    let unique: HashSet<i64> = lists.iter().map(&id).collect();
    if unique.len() != lists.len() {
        return Err(MdbListError::Decoding);
    }
    Ok(lists)
}

fn updated_at(row: &Map<String, Value>) -> Option<String> {
    text(row, &["last_updated_at", "updated_at", "updated"])
}

fn owned_by_other(row: &Map<String, Value>, account_id: i64) -> bool {
    number(row, &["user_id"]).is_some_and(|owner| owner != account_id)
}

/// `decodeMdbListLibraryLists`: the account's explicitly static lists.
pub fn decode_library_lists(body: &str, account_id: i64) -> Result<Vec<MdbListLibraryList>, MdbListError> {
    let mut lists = Vec::new();
    for element in array_root(body)? {
        let row = object_value(&element)?;
        if text(row, &["type"]).as_deref() != Some("static")
            || flag(row, "dynamic") == Some(true)
            || owned_by_other(row, account_id)
        {
            continue;
        }
        let Some(media_type) = list_media_type(row) else {
            continue;
        };
        lists.push(MdbListLibraryList {
            id: user_list_id(row)?,
            name: text(row, &["name"]).ok_or(MdbListError::Decoding)?,
            private: flag(row, "private").ok_or(MdbListError::Decoding)?,
            description: text(row, &["description"]),
            media_type,
            updated_at: updated_at(row),
        });
    }
    unique_ids(lists, |list| list.id)
}

/// `decodeMdbListDynamicLists`: owned lists filled by MDBList filters.
pub fn decode_dynamic_lists(body: &str, account_id: i64) -> Result<Vec<MdbListDynamicList>, MdbListError> {
    let mut lists = Vec::new();
    for element in array_root(body)? {
        let row = object_value(&element)?;
        if (flag(row, "dynamic") != Some(true) && text(row, &["type"]).as_deref() != Some("dynamic"))
            || owned_by_other(row, account_id)
        {
            continue;
        }
        let Some(media_type) = list_media_type(row) else {
            continue;
        };
        lists.push(MdbListDynamicList {
            id: user_list_id(row)?,
            name: text(row, &["name"]).ok_or(MdbListError::Decoding)?,
            description: text(row, &["description"]),
            media_type,
            updated_at: updated_at(row),
        });
    }
    unique_ids(lists, |list| list.id)
}

/// `decodeMdbListLikedLists`: other users' lists the account liked.
pub fn decode_liked_lists(
    body: &str,
    account_id: i64,
) -> Result<MdbListPage<MdbListLikedList>, MdbListError> {
    let element = response_element(body)?;
    let value = object_value(&element)?;
    let Some(Value::Array(rows)) = value.get("lists") else {
        return Err(MdbListError::Decoding);
    };
    let mut lists = Vec::new();
    for element in rows {
        let row = object_value(element)?;
        if number(row, &["user_id"]) == Some(account_id) {
            continue;
        }
        let Some(media_type) = list_media_type(row) else {
            continue;
        };
        lists.push(MdbListLikedList {
            id: number(row, &["id"])
                .filter(|id| *id > 0)
                .ok_or(MdbListError::Decoding)?,
            name: text(row, &["name"]).ok_or(MdbListError::Decoding)?,
            description: text(row, &["description"]),
            media_type,
            updated_at: updated_at(row),
        });
    }
    page(value, lists)
}

/// `decodeMdbListExternalLists`.
pub fn decode_external_lists(body: &str) -> Result<Vec<MdbListExternalList>, MdbListError> {
    let mut lists = Vec::new();
    for element in array_root(body)? {
        let row = object_value(&element)?;
        let Some(media_type) = list_media_type(row) else {
            continue;
        };
        lists.push(MdbListExternalList {
            id: number(row, &["id"])
                .filter(|id| *id > 0)
                .ok_or(MdbListError::Decoding)?,
            name: text(row, &["name"]).ok_or(MdbListError::Decoding)?,
            source: text(row, &["source"]),
            media_type,
            updated_at: updated_at(row),
        });
    }
    unique_ids(lists, |list| list.id)
}

/// `decodeMdbListLibraryPage`.
pub fn decode_library_page(body: &str) -> Result<MdbListPage<MdbListLibraryItem>, MdbListError> {
    let root = response_element(body)?;
    if let Value::Array(rows) = &root {
        let mut items = Vec::new();
        for row in rows {
            if let Some(item) = decode_library_item(object_value(row)?, None)? {
                items.push(item);
            }
        }
        return Ok(MdbListPage::of(items));
    }
    let value = object_value(&root)?;
    let mut items = Vec::new();
    if matches!(value.get("items"), Some(Value::Array(_))) {
        for row in array_value(value, "items")? {
            if let Some(item) = decode_library_item(object_value(row)?, None)? {
                items.push(item);
            }
        }
    } else {
        if !["movies", "shows", "seasons", "episodes"]
            .iter()
            .any(|key| value.contains_key(*key))
        {
            return Err(MdbListError::Decoding);
        }
        for (bucket, kind) in [
            ("movies", MdbListItemType::Movie),
            ("shows", MdbListItemType::Show),
        ] {
            for row in array_value(value, bucket)? {
                if let Some(item) = decode_library_item(object_value(row)?, Some(kind))? {
                    items.push(item);
                }
            }
        }
    }
    page(value, items)
}

fn decode_library_item(
    row: &Map<String, Value>,
    bucket: Option<MdbListItemType>,
) -> Result<Option<MdbListLibraryItem>, MdbListError> {
    let declared = text(row, &["mediatype", "type"]);
    let kind = declared.as_deref().and_then(library_type).or(bucket);
    if matches!(declared.as_deref(), Some("season" | "episode")) {
        return Ok(None);
    }
    let Some(kind) = kind else {
        return Err(MdbListError::Decoding);
    };
    if declared
        .as_deref()
        .is_some_and(|declared| library_type(declared).is_none())
        || bucket.is_some_and(|bucket| bucket != kind)
    {
        return Err(MdbListError::Decoding);
    }
    let mut ids = Map::new();
    if let Some(tmdb) = number(row, &["id"]) {
        ids.insert("tmdb".into(), json!(tmdb));
    }
    if let Some(imdb) = text(row, &["imdb_id"]) {
        ids.insert("imdb".into(), json!(imdb));
    }
    if let Some(tvdb) = number(row, &["tvdb_id"]) {
        ids.insert("tvdb".into(), json!(tvdb));
    }
    if let Some(nested) = child_object(row, "ids")? {
        for (key, value) in nested {
            if !value.is_null() {
                ids.insert(key.clone(), value.clone());
            }
        }
    }
    let genres: Vec<String> = array_value(row, "genres")?
        .iter()
        .filter_map(|genre| match genre {
            Value::String(name) => Some(name.clone()),
            Value::Number(number) => Some(number.to_string()),
            Value::Bool(flag) => Some(flag.to_string()),
            Value::Object(object) => text(object, &["name", "slug"]),
            _ => None,
        })
        .collect::<IndexSet<_>>()
        .into_iter()
        .collect();
    Ok(Some(MdbListLibraryItem {
        kind,
        media: MdbListMedia {
            ids: decode_ids(&ids)?,
            title: text(row, &["title", "name"]),
            year: integer(row, &["release_year", "year"]),
            poster: image_url(text(row, &["poster"]).as_deref(), "w500"),
            backdrop: image_url(text(row, &["backdrop", "background"]).as_deref(), "w1280"),
            runtime_minutes: None,
        },
        description: text(row, &["description", "overview"]),
        genres,
        listed_at: text(row, &["listed_at", "added_at", "watchlist_at"])
            .map(|value| listed_at(&value))
            .unwrap_or(0),
        rank: integer(row, &["rank"]).filter(|rank| *rank >= 0),
        release_date: text(row, &["release_date", "released"]),
    }))
}

/// `mdbListListedAt`: only used to sort by recently added, so an unusual date falls back to its
/// day, then to 0.
fn listed_at(value: &str) -> i64 {
    mdblist_timestamp(value)
        .ok()
        .or_else(|| {
            let day: String = value.chars().take(10).collect();
            nuvio_core::release_date::parse_zoned_iso_date_time_to_epoch_ms(&format!("{day}T00:00:00Z"))
        })
        .unwrap_or(0)
}

// ---- `MdbListLibraryRemote` ----

fn prefixed_list_id(key: &str, prefix: &str) -> Result<i64, MdbListError> {
    key.strip_prefix(prefix)
        .and_then(|id| id.parse::<i64>().ok())
        .filter(|id| *id > 0)
        .ok_or_else(|| MdbListError::Other("Invalid MDBList list".into()))
}

/// `mdbListPersonalListId`.
pub fn personal_list_id(key: &str) -> Result<i64, MdbListError> {
    prefixed_list_id(key, MDBLIST_LIST_KEY_PREFIX)
}

/// `mdbListLibraryItemsPath`.
pub fn items_path(key: &str) -> Result<String, MdbListError> {
    Ok(if key == MDBLIST_WATCHLIST_KEY {
        "/watchlist/items".into()
    } else if key.starts_with(MDBLIST_EXTERNAL_LIST_KEY_PREFIX) {
        format!(
            "/external/lists/{}/items",
            prefixed_list_id(key, MDBLIST_EXTERNAL_LIST_KEY_PREFIX)?
        )
    } else if key.starts_with(MDBLIST_DYNAMIC_LIST_KEY_PREFIX) {
        format!(
            "/lists/{}/items",
            prefixed_list_id(key, MDBLIST_DYNAMIC_LIST_KEY_PREFIX)?
        )
    } else if key.starts_with(MDBLIST_LIKED_LIST_KEY_PREFIX) {
        format!(
            "/lists/{}/items",
            prefixed_list_id(key, MDBLIST_LIKED_LIST_KEY_PREFIX)?
        )
    } else {
        format!("/lists/{}/items", personal_list_id(key)?)
    })
}

/// `isMdbListReadOnlyListKey`.
pub fn is_read_only_list_key(key: &str) -> bool {
    key.starts_with(MDBLIST_EXTERNAL_LIST_KEY_PREFIX)
        || key.starts_with(MDBLIST_DYNAMIC_LIST_KEY_PREFIX)
        || key.starts_with(MDBLIST_LIKED_LIST_KEY_PREFIX)
}

/// `MdbListLibrarySorter.RELEASED_ORDER_KEY`: the cached oldest-first release order.
pub const RELEASED_ORDER_KEY: &str = "released_oldest";

/// Which provider order `MdbListLibrarySorter` reads (`observeAddedOrder`/`observeReleaseOrder`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MdbListLibraryOrder {
    Added,
    Released,
}

/// `MdbListLibrarySorter.oldestFirst`: the direction of MDBList's release order is
/// undocumented, so it is checked against the returned release dates (or years).
fn oldest_first(mut items: Vec<MdbListLibraryItem>) -> Vec<MdbListLibraryItem> {
    let dates: Vec<String> = items
        .iter()
        .filter_map(|item| {
            item.release_date
                .clone()
                .or_else(|| item.media.year.map(|year| year.to_string()))
        })
        .collect();
    if let (Some(first), Some(last)) = (dates.first(), dates.last())
        && first > last
    {
        items.reverse();
    }
    items
}

impl MdbListLibrarySnapshot {
    /// `MdbListLibrarySorter.orderKeys`: the library card keys (`type:contentId`) of `order`,
    /// resolved through the aliases of the list items as the cards are.
    pub fn order_keys(&self, order: &[MdbListLibraryOrderItem], reversed: bool) -> Vec<String> {
        let mut index = MdbListMediaIndex::new(&MdbListSyncSnapshot::new(0));
        for item in self.items_by_list.values().flatten() {
            index.add(item.kind, &item.media);
        }
        let mut keys: HashMap<(bool, String), String> = HashMap::new();
        for item in self.items_by_list.values().flatten() {
            let movie = item.kind == MdbListItemType::Movie;
            let type_key = if movie { "movie" } else { "series" };
            let media = index.resolve(item.kind, &item.media.ids);
            for alias in media.ids.aliases() {
                keys.insert((movie, alias), format!("{type_key}:{}", media.ids.content_id()));
            }
        }
        let ordered: Vec<&MdbListLibraryOrderItem> = if reversed {
            order.iter().rev().collect()
        } else {
            order.iter().collect()
        };
        ordered
            .into_iter()
            .map(|item| {
                let movie = item.kind == MdbListItemType::Movie;
                let type_key = if movie { "movie" } else { "series" };
                item.ids
                    .aliases()
                    .iter()
                    .find_map(|alias| keys.get(&(movie, alias.clone())).cloned())
                    .unwrap_or_else(|| format!("{type_key}:{}", item.ids.content_id()))
            })
            .collect()
    }
}

type AddedOrders = IndexMap<String, IndexMap<String, Vec<MdbListLibraryOrderItem>>>;

/// `MdbListLibraryRemote`.
pub struct MdbListLibraryRemote<'a, E> {
    api: &'a MdbListApiClient<E>,
    scope: MdbListAuthScope,
}

impl<'a, E: MdbListHttpEngine> MdbListLibraryRemote<'a, E> {
    pub fn new(api: &'a MdbListApiClient<E>, scope: MdbListAuthScope) -> Self {
        Self { api, scope }
    }

    /// `synchronize`: `reload_items` downloads unchanged lists too (a changed saved sort order
    /// does not change a list's update time).
    pub async fn synchronize(
        &self,
        previous: Option<&MdbListLibrarySnapshot>,
        account_id: i64,
        now: i64,
        reload_items: bool,
    ) -> Result<MdbListLibrarySnapshot, MdbListError> {
        let query = IndexMap::from([
            ("unified".to_string(), "false".to_string()),
            ("sort".to_string(), "ranked".to_string()),
        ]);
        let user_lists = self.api.get("/lists/user", query, self.scope, &[]).await?.body;
        let lists = decode_library_lists(&user_lists, account_id)?;
        let dynamic_lists = decode_dynamic_lists(&user_lists, account_id)?;
        let mut items: IndexMap<String, Vec<MdbListLibraryItem>> = IndexMap::new();
        items.insert(
            MDBLIST_WATCHLIST_KEY.into(),
            self.items(MDBLIST_WATCHLIST_KEY, None, "asc").await?,
        );
        let reuse_items =
            !reload_items && previous.is_some_and(|previous| previous.items_order == MDBLIST_ITEMS_ORDER);
        let mut previous_updated_at: HashMap<String, Option<String>> = HashMap::new();
        if let Some(previous) = previous {
            for list in &previous.lists {
                previous_updated_at.insert(list.key(), list.updated_at.clone());
            }
            for list in &previous.dynamic_lists {
                previous_updated_at.insert(list.key(), list.updated_at.clone());
            }
        }
        let mut added_orders: AddedOrders = previous
            .map(|previous| previous.added_orders.clone())
            .unwrap_or_default();
        added_orders.shift_remove(MDBLIST_WATCHLIST_KEY);
        let hidden: BTreeSet<String> = previous
            .map(|previous| previous.hidden_list_keys.clone())
            .unwrap_or_default();
        let keyed: Vec<(String, Option<String>)> = lists
            .iter()
            .map(|list| (list.key(), list.updated_at.clone()))
            .chain(
                dynamic_lists
                    .iter()
                    .map(|list| (list.key(), list.updated_at.clone())),
            )
            .collect();
        for (key, updated_at) in keyed {
            // Hidden lists are not shown anywhere, so their items are not downloaded.
            if hidden.contains(&key) {
                added_orders.shift_remove(&key);
                continue;
            }
            let previous_at = previous_updated_at.get(&key).cloned().flatten();
            let fetched = self
                .cached_or_fetched(
                    previous,
                    &key,
                    updated_at.as_deref(),
                    previous_at.as_deref(),
                    reuse_items,
                    &mut added_orders,
                )
                .await?;
            items.insert(key, fetched);
        }
        let external_lists = match self.external_lists().await {
            Ok(lists) => {
                self.synchronize_optional(
                    previous,
                    lists,
                    &hidden,
                    reuse_items,
                    &mut items,
                    &mut added_orders,
                    |list| (list.key(), list.updated_at.clone()),
                    previous
                        .map(|previous| previous.external_lists.clone())
                        .unwrap_or_default(),
                )
                .await?
            }
            Err(error) => optional_failure(
                error,
                previous,
                previous.map(|p| p.external_lists.clone()).unwrap_or_default(),
                &hidden,
                &mut items,
                MdbListExternalList::key,
            )?,
        };
        let liked_lists = match self.liked_lists(account_id).await {
            Ok(lists) => {
                self.synchronize_optional(
                    previous,
                    lists,
                    &hidden,
                    reuse_items,
                    &mut items,
                    &mut added_orders,
                    |list| (list.key(), list.updated_at.clone()),
                    previous
                        .map(|previous| previous.liked_lists.clone())
                        .unwrap_or_default(),
                )
                .await?
            }
            Err(error) => optional_failure(
                error,
                previous,
                previous.map(|p| p.liked_lists.clone()).unwrap_or_default(),
                &hidden,
                &mut items,
                MdbListLikedList::key,
            )?,
        };
        added_orders.retain(|key, _| items.contains_key(key));
        let mut snapshot = MdbListLibrarySnapshot {
            lists,
            items_by_list: items,
            checked_at_epoch_ms: Some(now),
            invalidated: false,
            added_orders,
            external_lists,
            hidden_list_keys: BTreeSet::new(),
            items_order: MDBLIST_ITEMS_ORDER,
            dynamic_lists,
            liked_lists,
        };
        // Hidden keys of lists deleted in MDBList are dropped.
        let keys: HashSet<String> = snapshot.tabs().into_iter().map(|tab| tab.key).collect();
        snapshot.hidden_list_keys = hidden.into_iter().filter(|key| keys.contains(key)).collect();
        Ok(snapshot)
    }

    async fn external_lists(&self) -> Result<Vec<MdbListExternalList>, MdbListError> {
        let body = self
            .api
            .get("/external/lists/user", IndexMap::new(), self.scope, &[])
            .await?
            .body;
        decode_external_lists(&body)
    }

    /// `synchronizeOptional` after the lists were read.
    #[allow(clippy::too_many_arguments)]
    async fn synchronize_optional<T: Clone>(
        &self,
        previous: Option<&MdbListLibrarySnapshot>,
        lists: Vec<T>,
        hidden: &BTreeSet<String>,
        reuse_items: bool,
        items: &mut IndexMap<String, Vec<MdbListLibraryItem>>,
        added_orders: &mut AddedOrders,
        identity: impl Fn(&T) -> (String, Option<String>),
        previous_lists: Vec<T>,
    ) -> Result<Vec<T>, MdbListError> {
        let previous_updated_at: HashMap<String, Option<String>> =
            previous_lists.iter().map(&identity).collect();
        let mut fetched = IndexMap::new();
        for list in &lists {
            let (key, updated_at) = identity(list);
            if hidden.contains(&key) {
                added_orders.shift_remove(&key);
                continue;
            }
            let previous_at = previous_updated_at.get(&key).cloned().flatten();
            match self
                .cached_or_fetched(
                    previous,
                    &key,
                    updated_at.as_deref(),
                    previous_at.as_deref(),
                    reuse_items,
                    added_orders,
                )
                .await
            {
                Ok(list_items) => {
                    fetched.insert(key, list_items);
                }
                Err(error) => {
                    // An item failure of an optional list keeps its cached copy.
                    optional_failure(error, previous, previous_lists.clone(), hidden, items, |list| {
                        identity(list).0
                    })?;
                    return Ok(previous_lists
                        .into_iter()
                        .filter(|list| {
                            let key = identity(list).0;
                            previous.is_some_and(|previous| previous.items_by_list.contains_key(&key))
                                || hidden.contains(&key)
                        })
                        .collect());
                }
            }
        }
        items.extend(fetched);
        Ok(lists)
    }

    async fn liked_lists(&self, account_id: i64) -> Result<Vec<MdbListLikedList>, MdbListError> {
        let mut lists: Vec<MdbListLikedList> = Vec::new();
        let mut offset = 0;
        for _ in 0..100 {
            let query = IndexMap::from([
                ("limit".to_string(), "100".to_string()),
                ("offset".to_string(), offset.to_string()),
            ]);
            let body = self.api.get("/lists/liked", query, self.scope, &[]).await?.body;
            let page = decode_liked_lists(&body, account_id)?;
            lists.extend(page.items);
            match page.next_offset {
                Some(next) => offset = next,
                None => {
                    let mut seen = HashSet::new();
                    lists.retain(|list| seen.insert(list.id));
                    return Ok(lists);
                }
            }
        }
        Err(MdbListError::Decoding)
    }

    async fn cached_or_fetched(
        &self,
        previous: Option<&MdbListLibrarySnapshot>,
        key: &str,
        updated_at: Option<&str>,
        previous_updated_at: Option<&str>,
        reuse_items: bool,
        added_orders: &mut AddedOrders,
    ) -> Result<Vec<MdbListLibraryItem>, MdbListError> {
        let cached = previous.and_then(|previous| previous.items_by_list.get(key));
        let unchanged = !previous.is_some_and(|previous| previous.invalidated)
            && updated_at.is_some()
            && previous_updated_at == updated_at;
        if !unchanged || cached.is_none() {
            added_orders.shift_remove(key);
        }
        match cached {
            Some(cached) if unchanged && reuse_items => Ok(cached.clone()),
            _ => self.items(key, None, "asc").await,
        }
    }

    /// `items`: without a sort MDBList returns the list in its owner's saved order.
    pub async fn items(
        &self,
        key: &str,
        sort: Option<&str>,
        order: &str,
    ) -> Result<Vec<MdbListLibraryItem>, MdbListError> {
        let path = items_path(key)?;
        let mut initial = IndexMap::from([
            ("limit".to_string(), "1000".to_string()),
            ("unified".to_string(), "true".to_string()),
        ]);
        match sort {
            None => {
                initial.insert("append_to_response".into(), "poster,description,genres".into());
            }
            Some(sort) => {
                initial.insert("sort".into(), sort.into());
                initial.insert("order".into(), order.into());
            }
        }
        let mut query = initial.clone();
        let mut visited: Vec<IndexMap<String, String>> = Vec::new();
        let mut items = Vec::new();
        for _ in 0..1_000 {
            if visited.contains(&query) {
                return Err(MdbListError::Decoding);
            }
            visited.push(query.clone());
            let response = self.api.get(&path, query.clone(), self.scope, &[]).await?;
            let page = decode_library_page(&response.body)?;
            items.extend(page.items);
            let next_cursor = page.next_cursor.or_else(|| {
                response
                    .header("X-Next-Cursor")
                    .filter(|cursor| !cursor.trim().is_empty())
                    .map(str::to_string)
            });
            query = if let Some(cursor) = next_cursor {
                let mut next = initial.clone();
                next.insert("cursor".into(), cursor);
                next
            } else if let Some(offset) = page.next_offset {
                let mut next = initial.clone();
                next.insert("offset".into(), offset.to_string());
                next
            } else if response
                .header("X-Has-More")
                .is_some_and(|more| more.eq_ignore_ascii_case("true"))
            {
                return Err(MdbListError::Decoding);
            } else {
                let mut seen = HashSet::new();
                items.retain(|item: &MdbListLibraryItem| seen.insert(item.key()));
                return Ok(items);
            };
        }
        Err(MdbListError::Decoding)
    }
}

/// The `catch` of `synchronizeOptional`: a rate limit fails the whole sync; any other failure
/// keeps the cached lists (and the hidden ones, so they stay hidden).
fn optional_failure<T>(
    error: MdbListError,
    previous: Option<&MdbListLibrarySnapshot>,
    previous_lists: Vec<T>,
    hidden: &BTreeSet<String>,
    items: &mut IndexMap<String, Vec<MdbListLibraryItem>>,
    key: impl Fn(&T) -> String,
) -> Result<Vec<T>, MdbListError> {
    if error.is_cancelled() || error.retry_at_epoch_ms().is_some() {
        return Err(error);
    }
    let cached_items = previous
        .map(|previous| previous.items_by_list.clone())
        .unwrap_or_default();
    let kept: Vec<T> = previous_lists
        .into_iter()
        .filter(|list| {
            let key = key(list);
            cached_items.contains_key(&key) || hidden.contains(&key)
        })
        .collect();
    for list in &kept {
        if let Some(cached) = cached_items.get(&key(list)) {
            items.insert(key(list), cached.clone());
        }
    }
    Ok(kept)
}

// ---- `MdbListLibraryProjection` ----

/// `MdbListLibraryProjection`: one library item per title across the lists, with each list's
/// position as its provider rank.
pub struct MdbListLibraryProjection {
    pub entries: Vec<LibraryItem>,
    identities: HashMap<(MdbListItemType, String), String>,
    entries_by_identity: HashMap<String, LibraryItem>,
    memberships: HashMap<(MdbListItemType, String), BTreeSet<String>>,
}

impl MdbListLibraryProjection {
    pub fn new(snapshot: &MdbListLibrarySnapshot) -> Self {
        let mut index = MdbListMediaIndex::new(&MdbListSyncSnapshot::new(0));
        for item in snapshot.items_by_list.values().flatten() {
            index.add(item.kind, &item.media);
        }
        let mut combined: IndexMap<String, LibraryItem> = IndexMap::new();
        let mut identities = HashMap::new();
        let mut memberships = HashMap::new();
        for (list_key, items) in &snapshot.items_by_list {
            for (position, item) in items.iter().enumerate() {
                let media = index.resolve(item.kind, &item.media.ids);
                let key = format!("{}:{}", item.kind.name(), media.ids.key());
                let previous = combined.get(&key);
                let mut list_keys = previous
                    .map(|previous| previous.list_keys.clone())
                    .unwrap_or_default();
                list_keys.insert(list_key.clone());
                let mut ranks: BTreeMap<String, i32> = previous
                    .map(|previous| previous.list_ranks.clone())
                    .unwrap_or_default();
                ranks.insert(list_key.clone(), position as i32);
                let mut genres: IndexSet<String> = previous
                    .map(|previous| previous.genres.iter().cloned().collect())
                    .unwrap_or_default();
                genres.extend(item.genres.iter().cloned());
                let content_id = media.ids.content_id();
                let entry = LibraryItem {
                    id: content_id.clone(),
                    kind: if item.kind == MdbListItemType::Movie {
                        "movie"
                    } else {
                        "series"
                    }
                    .into(),
                    name: media.title.clone().unwrap_or_else(|| content_id.clone()),
                    poster: media.poster.clone(),
                    banner: media.backdrop.clone(),
                    logo: None,
                    description: previous
                        .and_then(|previous| previous.description.clone())
                        .or_else(|| item.description.clone()),
                    release_info: media.year.map(|year| year.to_string()),
                    imdb_rating: None,
                    genres: genres.into_iter().collect(),
                    addon_base_url: None,
                    list_keys: list_keys.clone(),
                    list_ranks: ranks,
                    saved_at_epoch_ms: previous
                        .map(|previous| previous.saved_at_epoch_ms)
                        .unwrap_or(0)
                        .max(item.listed_at),
                    imdb_id: media.ids.imdb.clone(),
                    tmdb_id: media.ids.tmdb.filter(|id| *id <= i64::from(i32::MAX)),
                    trakt_id: media.ids.trakt.filter(|id| *id <= i64::from(i32::MAX)),
                    tracking_provider_id: Some("mdblist".into()),
                    tracking_provider_item_id: media.ids.mdblist.clone(),
                    tracking_source_url: source_url(&media, item.kind),
                    ..LibraryItem::default()
                };
                combined.insert(key.clone(), entry);
                for alias in media.ids.aliases() {
                    memberships.insert((item.kind, alias.clone()), list_keys.clone());
                    identities.insert((item.kind, alias), key.clone());
                }
            }
        }
        Self {
            entries: combined.values().cloned().collect(),
            entries_by_identity: combined.into_iter().collect(),
            identities,
            memberships,
        }
    }

    /// `find`.
    pub fn find(&self, id: &str, kind: Option<&str>) -> Option<&LibraryItem> {
        let kinds: Vec<MdbListItemType> = match kind {
            None => vec![MdbListItemType::Movie, MdbListItemType::Show],
            Some(kind) => library_type(kind).into_iter().collect(),
        };
        kinds.into_iter().find_map(|kind| {
            self.identities
                .get(&(kind, id.to_string()))
                .and_then(|key| self.entries_by_identity.get(key))
        })
    }

    /// `membership`.
    pub fn membership(&self, id: &str, kind: &str) -> BTreeSet<String> {
        library_type(kind)
            .and_then(|kind| self.memberships.get(&(kind, id.to_string())).cloned())
            .unwrap_or_default()
    }
}

/// `savedMembershipLookup`: saved means in the watchlist or one of the account's own lists.
pub fn saved_membership(snapshot: &MdbListLibrarySnapshot, id: &str, kind: &str) -> bool {
    let projection = MdbListLibraryProjection::new(&snapshot.visible());
    let mut saved: HashSet<String> = snapshot.lists.iter().map(MdbListLibraryList::key).collect();
    saved.insert(MDBLIST_WATCHLIST_KEY.into());
    projection
        .membership(id, kind)
        .iter()
        .any(|key| saved.contains(key))
}

// ---- `MdbListLibraryMutation` ----

/// `LibraryItem.mdbListLibraryItem`.
pub fn library_item_target(item: &LibraryItem) -> Result<MdbListLibraryItem, MdbListError> {
    let kind = library_type(&item.kind)
        .ok_or_else(|| MdbListError::Other("MDBList lists support movies and shows".into()))?;
    let mut ids = Map::new();
    let id = item.id.as_str();
    if id.starts_with("tt") {
        ids.insert("imdb".into(), json!(id));
    } else if let Some(imdb) = id.strip_prefix("imdb:") {
        ids.insert("imdb".into(), json!(imdb));
    } else if let Some(tmdb) = id.strip_prefix("tmdb:") {
        ids.insert("tmdb".into(), json!(tmdb));
    } else if let Some(tvdb) = id.strip_prefix("tvdb:") {
        ids.insert("tvdb".into(), json!(tvdb));
    } else if let Some(trakt) = id.strip_prefix("trakt:") {
        ids.insert("trakt".into(), json!(trakt));
    }
    if let Some(imdb) = &item.imdb_id {
        ids.insert("imdb".into(), json!(imdb));
    }
    if let Some(tmdb) = item.tmdb_id {
        ids.insert("tmdb".into(), json!(tmdb));
    }
    if let Some(trakt) = item.trakt_id {
        ids.insert("trakt".into(), json!(trakt));
    }
    Ok(MdbListLibraryItem {
        kind,
        media: MdbListMedia {
            ids: decode_ids(&ids)?,
            title: Some(item.name.clone()),
            year: extract_tracking_year(item.release_info.as_deref()),
            poster: item.poster.clone(),
            backdrop: item.banner.clone(),
            runtime_minutes: None,
        },
        description: item.description.clone(),
        genres: item.genres.clone(),
        listed_at: 0,
        rank: None,
        release_date: None,
    })
}

/// `MdbListLibraryItem.membershipBody`.
pub fn membership_body(item: &MdbListLibraryItem, watchlist: bool) -> Result<String, MdbListError> {
    let ids = &item.media.ids;
    let mut external = Map::new();
    if let Some(imdb) = &ids.imdb {
        external.insert("imdb".into(), json!(imdb));
    }
    if let Some(tmdb) = ids.tmdb {
        external.insert("tmdb".into(), json!(tmdb));
    }
    if let Some(tvdb) = ids.tvdb {
        external.insert("tvdb".into(), json!(tvdb));
    }
    if let Some(trakt) = ids.trakt {
        external.insert("trakt".into(), json!(trakt));
    }
    if external.is_empty() {
        return Err(MdbListError::Other(
            "An external movie or show ID is required".into(),
        ));
    }
    let row = if watchlist {
        json!({ "ids": Value::Object(external) })
    } else {
        Value::Object(external)
    };
    let bucket = if item.kind == MdbListItemType::Movie {
        "movies"
    } else {
        "shows"
    };
    Ok(json!({ bucket: [row] }).to_string())
}

/// `verifyMdbListMembershipResponse`: exactly the one item changed (or was already there).
pub fn verify_membership_response(
    body: &str,
    kind: MdbListItemType,
    adding: bool,
) -> Result<(), MdbListError> {
    let element = response_element(body)?;
    let value = object_value(&element)?;
    let bucket = if kind == MdbListItemType::Movie {
        "movies"
    } else {
        "shows"
    };
    let count = |key: &str| -> Option<i64> {
        match value.get(key) {
            Some(Value::Object(counts)) => number(counts, &[bucket]),
            _ => number(value, &[key]),
        }
    };
    let changed = count(if adding { "added" } else { "removed" }).ok_or(MdbListError::Decoding)?;
    let unchanged = count(if adding { "existing" } else { "not_found" }).unwrap_or(0);
    if changed < 0
        || unchanged < 0
        || changed + unchanged != 1
        || (adding && count("not_found").unwrap_or(0) != 0)
    {
        return Err(MdbListError::Decoding);
    }
    Ok(())
}

// ---- `MdbListLibraryService` + `MdbListLibraryWriter` ----

/// `LibraryLoadState`.
#[derive(Debug, Clone, Default)]
struct LoadState {
    scope: Option<MdbListAuthScope>,
    refreshing: bool,
    error: Option<MdbListError>,
    attempted_at: i64,
}

/// `TrackingLibrarySnapshot`.
#[derive(Debug, Clone, Default)]
pub struct MdbListLibraryUiSnapshot {
    pub items: Vec<LibraryItem>,
    pub tabs: Vec<TrackingLibraryTab>,
    pub sections: Vec<(TrackingLibraryTab, Vec<LibraryItem>)>,
    pub has_loaded: bool,
    pub is_loading: bool,
    pub error_message: Option<String>,
}

/// `MdbListLibraryService`.
pub struct MdbListLibraryService<E> {
    api: Arc<MdbListApiClient<E>>,
    sync: Arc<MdbListSyncRepository<E>>,
    now: NowFn,
    gate: TrackingRefreshGate,
    load_state: Mutex<LoadState>,
    projection_cache: Mutex<Option<Arc<CachedLibrary>>>,
    #[cfg(test)]
    projection_builds: std::sync::atomic::AtomicU64,
}

struct CachedLibrary {
    snapshot: Arc<MdbListSyncSnapshot>,
    projection: MdbListLibraryProjection,
    tabs: Vec<TrackingLibraryTab>,
    sections: Vec<(TrackingLibraryTab, Vec<LibraryItem>)>,
    saved_keys: HashSet<String>,
}

impl CachedLibrary {
    fn build(snapshot: &Arc<MdbListSyncSnapshot>, library: &MdbListLibrarySnapshot) -> Self {
        let visible = library.visible();
        let projection = MdbListLibraryProjection::new(&visible);
        let tabs = library.visible_tabs();
        let sections = tabs
            .iter()
            .filter_map(|tab| {
                let items: Vec<LibraryItem> = projection
                    .entries
                    .iter()
                    .filter(|item| item.list_keys.contains(&tab.key))
                    .cloned()
                    .collect();
                (!items.is_empty()).then(|| (tab.clone(), items))
            })
            .collect();
        let mut saved_keys: HashSet<String> = library.lists.iter().map(MdbListLibraryList::key).collect();
        saved_keys.insert(MDBLIST_WATCHLIST_KEY.into());
        Self {
            snapshot: Arc::clone(snapshot),
            projection,
            tabs,
            sections,
            saved_keys,
        }
    }
}

impl<E: MdbListHttpEngine> MdbListLibraryService<E> {
    pub fn new(api: Arc<MdbListApiClient<E>>, sync: Arc<MdbListSyncRepository<E>>, now: NowFn) -> Self {
        Self {
            api,
            sync,
            now,
            gate: TrackingRefreshGate::default(),
            load_state: Mutex::new(LoadState::default()),
            projection_cache: Mutex::new(None),
            #[cfg(test)]
            projection_builds: std::sync::atomic::AtomicU64::new(0),
        }
    }

    pub fn memory_stats(&self) -> Vec<(&'static str, usize, usize)> {
        let cache = lock(&self.projection_cache);
        let Some(cached) = cache.as_ref() else {
            return vec![
                ("mdblist.library.snapshot", 0, 0),
                ("mdblist.library.projection", 0, 0),
                ("mdblist.library.sections", 0, 0),
            ];
        };
        let snapshot_bytes = serde_json::to_vec(&cached.snapshot.library)
            .map(|value| value.len())
            .unwrap_or(0);
        let list_count = cached
            .snapshot
            .library
            .as_ref()
            .map_or(0, |library| library.lists.len());
        let sections_items: usize = cached.sections.iter().map(|(_, items)| items.len()).sum();
        let sections_bytes = serde_json::to_vec(&cached.sections)
            .map(|value| value.len())
            .unwrap_or(0);
        let projection_bytes = cached
            .projection
            .entries
            .len()
            .saturating_mul(std::mem::size_of::<LibraryItem>() + 128);
        vec![
            ("mdblist.library.snapshot", list_count, snapshot_bytes),
            (
                "mdblist.library.projection",
                cached.projection.entries.len(),
                projection_bytes,
            ),
            ("mdblist.library.sections", sections_items, sections_bytes),
            (
                "mdblist.library.cached",
                cached.projection.entries.len() + sections_items,
                snapshot_bytes + projection_bytes + sections_bytes,
            ),
        ]
    }

    fn cached_library(&self, snapshot: &Arc<MdbListSyncSnapshot>) -> Option<Arc<CachedLibrary>> {
        snapshot.library.as_ref()?;
        let mut cache = lock(&self.projection_cache);
        if let Some(existing) = cache.as_ref()
            && Arc::ptr_eq(&existing.snapshot, snapshot)
        {
            return Some(Arc::clone(existing));
        }
        let library = snapshot.library.as_ref()?;
        let built = Arc::new(CachedLibrary::build(snapshot, library));
        #[cfg(test)]
        self.projection_builds
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        *cache = Some(Arc::clone(&built));
        Some(built)
    }

    #[cfg(test)]
    fn projection_builds(&self) -> u64 {
        self.projection_builds.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// `LibraryLoadState`: loaded/loading/error summary without building a projection.
    pub fn status(&self) -> (bool, bool, Option<String>) {
        let Ok(scope) = self.sync.current_scope() else {
            return (false, false, None);
        };
        let library_loaded = self
            .sync
            .current_snapshot()
            .is_some_and(|snapshot| snapshot.library.is_some());
        let status = Some(lock(&self.load_state).clone()).filter(|state| state.scope == Some(scope));
        (
            library_loaded || status.as_ref().is_some_and(|state| state.error.is_some()),
            status.as_ref().is_some_and(|state| state.refreshing),
            status
                .and_then(|state| state.error)
                .map(|error| error.message().to_string()),
        )
    }

    /// Whether an automatic/user refresh would do work right now (freshness/retry/loading gate).
    pub fn needs_refresh(&self, intent: TrackingRefreshIntent) -> bool {
        let Ok(scope) = self.sync.current_scope() else {
            return false;
        };
        self.should_refresh(scope, intent)
    }

    pub fn visible_tabs(&self) -> Vec<TrackingLibraryTab> {
        if self.sync.current_scope().is_err() {
            return Vec::new();
        }
        let Some(snapshot) = self.sync.current_snapshot() else {
            return Vec::new();
        };
        self.cached_library(&snapshot)
            .map(|cached| cached.tabs.clone())
            .unwrap_or_default()
    }

    /// `snapshot`.
    pub fn snapshot(&self) -> MdbListLibraryUiSnapshot {
        let Ok(scope) = self.sync.current_scope() else {
            return MdbListLibraryUiSnapshot::default();
        };
        let snapshot = self.sync.current_snapshot();
        let library_loaded = snapshot
            .as_ref()
            .is_some_and(|snapshot| snapshot.library.is_some());
        let status = Some(lock(&self.load_state).clone()).filter(|state| state.scope == Some(scope));
        let cached = snapshot
            .as_ref()
            .and_then(|snapshot| self.cached_library(snapshot));
        let (entries, tabs, sections) = match cached {
            Some(cached) => (
                cached.projection.entries.clone(),
                cached.tabs.clone(),
                cached.sections.clone(),
            ),
            None => (Vec::new(), Vec::new(), Vec::new()),
        };
        MdbListLibraryUiSnapshot {
            items: entries,
            tabs,
            sections,
            has_loaded: library_loaded || status.as_ref().is_some_and(|status| status.error.is_some()),
            is_loading: status.as_ref().is_some_and(|status| status.refreshing),
            error_message: status
                .and_then(|status| status.error)
                .map(|error| error.message().to_string()),
        }
    }

    /// `MdbListLibraryService.listOptions`: every list tab of the current snapshot with its
    /// visibility (`hiddenListKeys`).
    pub fn list_options(&self) -> Vec<MdbListLibraryListOption> {
        if self.sync.current_scope().is_err() {
            return Vec::new();
        }
        self.sync
            .current_snapshot()
            .and_then(|snapshot| {
                snapshot
                    .library
                    .as_ref()
                    .map(MdbListLibrarySnapshot::list_options)
            })
            .unwrap_or_default()
    }

    /// `find`.
    pub fn find(&self, content_id: &str, content_type: Option<&str>) -> Option<LibraryItem> {
        self.sync.current_scope().ok()?;
        let snapshot = self.sync.current_snapshot()?;
        self.cached_library(&snapshot)?
            .projection
            .find(content_id, content_type)
            .cloned()
    }

    /// `membershipLookup`.
    pub fn is_saved(&self, content_id: &str, content_type: &str) -> bool {
        if self.sync.current_scope().is_err() {
            return false;
        }
        let Some(snapshot) = self.sync.current_snapshot() else {
            return false;
        };
        let Some(cached) = self.cached_library(&snapshot) else {
            return false;
        };
        cached
            .projection
            .membership(content_id, content_type)
            .iter()
            .any(|key| cached.saved_keys.contains(key))
    }

    /// `getMembershipSnapshot`.
    pub async fn membership(&self, input: &LibraryItem) -> Result<IndexMap<String, bool>, MdbListError> {
        let scope = self.sync.current_scope()?;
        self.refresh(TrackingRefreshIntent::Automatic).await?;
        if self.sync.current_scope()? != scope {
            return Err(MdbListError::Cancelled);
        }
        let library = match self
            .sync
            .current_snapshot()
            .and_then(|snapshot| snapshot.library.clone())
        {
            Some(library) => library,
            None => {
                return Err(lock(&self.load_state)
                    .error
                    .clone()
                    .unwrap_or(MdbListError::Decoding));
            }
        };
        let target = library_item_target(input).ok();
        Ok(library
            .visible_tabs()
            .into_iter()
            .map(|tab| {
                let member = library.items_by_list.get(&tab.key).is_some_and(|items| {
                    items.iter().any(|item| {
                        target.as_ref().is_some_and(|target| target.matches(item))
                            || (Some(item.kind) == library_type(&input.kind)
                                && item.media.ids.aliases().contains(&input.id))
                    })
                });
                (tab.key, member)
            })
            .collect())
    }

    /// `applyMembershipChanges`.
    pub async fn apply_membership_changes(
        &self,
        input: &LibraryItem,
        changes: &IndexMap<String, bool>,
    ) -> Result<(), MdbListError> {
        let scope = self.sync.current_scope()?;
        self.refresh(TrackingRefreshIntent::Automatic).await?;
        let supplied = library_item_target(input).ok();
        for (key, desired) in changes {
            if is_read_only_list_key(key) {
                continue;
            }
            items_path(key)?;
            let key = key.clone();
            let desired = *desired;
            let supplied = supplied.clone();
            let now = (self.now)();
            let api = Arc::clone(&self.api);
            let input = input.clone();
            self.write(scope, move |library| async move {
                let tab = library
                    .tabs()
                    .into_iter()
                    .find(|tab| tab.key == key)
                    .ok_or_else(|| MdbListError::Other("This list is no longer available".into()))?;
                let content_type = library_type(&input.kind)
                    .map(|kind| kind.content_type().to_string())
                    .unwrap_or_else(|| input.kind.clone());
                if !desired && !tab.supports_content_type(&content_type) {
                    return Ok(library);
                }
                if !tab.supports_content_type(&content_type) {
                    return Err(MdbListError::Other("This list does not accept this item".into()));
                }
                let current = library.items_by_list.get(&key).cloned().unwrap_or_default();
                let resolved = supplied.or_else(|| {
                    current
                        .iter()
                        .find(|item| {
                            Some(item.kind) == library_type(&input.kind)
                                && item.media.ids.aliases().contains(&input.id)
                        })
                        .cloned()
                });
                let Some(target) = resolved else {
                    if !desired {
                        return Ok(library);
                    }
                    return Err(MdbListError::Other(
                        "An external movie or show ID is required".into(),
                    ));
                };
                if current.iter().any(|item| target.matches(item)) == desired {
                    return Ok(library);
                }
                let action = if desired { "add" } else { "remove" };
                let response = api
                    .post(
                        &format!("{}/{action}", items_path(&key)?),
                        membership_body(&target, key == MDBLIST_WATCHLIST_KEY)?,
                        scope,
                        IndexMap::new(),
                    )
                    .await?;
                verify_membership_response(&response.body, target.kind, desired)?;
                let mut items: Vec<MdbListLibraryItem> = current
                    .iter()
                    .filter(|item| !target.matches(item))
                    .cloned()
                    .collect();
                if desired {
                    let rank = current.iter().filter_map(|item| item.rank).max().unwrap_or(0) + 1;
                    items.push(MdbListLibraryItem {
                        listed_at: now,
                        rank: Some(rank),
                        ..target
                    });
                }
                let mut next = library;
                next.items_by_list.insert(key.clone(), items);
                next.added_orders.shift_remove(&key);
                Ok(next)
            })
            .await?;
        }
        Ok(())
    }

    /// `MdbListLibrarySorter`: the provider order keys of `list_key` for the added
    /// (`Added`, cached per direction as `asc`/`desc`) or released (`Released`,
    /// `RELEASED_ORDER_KEY`, oldest first and reversed for descending) sort, kept in the
    /// snapshot's `addedOrders` and fetched once.
    pub async fn library_order_keys(
        &self,
        list_key: &str,
        order: MdbListLibraryOrder,
        descending: bool,
    ) -> Result<Option<Vec<String>>, MdbListError> {
        let scope = self.sync.current_scope()?;
        let Some(library) = self
            .sync
            .current_snapshot()
            .and_then(|snapshot| snapshot.library.clone())
        else {
            return Ok(None);
        };
        if !library.items_by_list.contains_key(list_key) {
            return Ok(None);
        }
        let (cache_key, fetch_sort, fetch_order, reversed) = match order {
            // MDBList returns the newest additions for order=asc and the oldest for order=desc.
            MdbListLibraryOrder::Added => (
                if descending { "asc" } else { "desc" },
                "added",
                if descending { "asc" } else { "desc" },
                false,
            ),
            // Like added, the newest releases come for order=asc, so the oldest first order is
            // requested with order=desc.
            MdbListLibraryOrder::Released => (RELEASED_ORDER_KEY, "released", "desc", descending),
        };
        if let Some(cached) = library
            .added_orders
            .get(list_key)
            .and_then(|orders| orders.get(cache_key))
            && !library.invalidated
        {
            return Ok(Some(library.order_keys(cached, reversed)));
        }
        if library.invalidated {
            return Ok(None);
        }
        let api = Arc::clone(&self.api);
        self.sync
            .mutate(scope, |previous| async move {
                let current = previous.library.clone().ok_or(MdbListError::Decoding)?;
                if !current.items_by_list.contains_key(list_key) || current.invalidated {
                    return Ok(((*previous).clone(), None));
                }
                let order_items: Vec<MdbListLibraryOrderItem> = match current
                    .added_orders
                    .get(list_key)
                    .and_then(|orders| orders.get(cache_key))
                {
                    Some(cached) => cached.clone(),
                    None => {
                        let fetched = MdbListLibraryRemote::new(&api, scope)
                            .items(list_key, Some(fetch_sort), fetch_order)
                            .await?;
                        let fetched = if fetch_sort == "released" {
                            oldest_first(fetched)
                        } else {
                            fetched
                        };
                        fetched
                            .into_iter()
                            .map(|item| MdbListLibraryOrderItem {
                                kind: item.kind,
                                ids: item.media.ids,
                            })
                            .collect()
                    }
                };
                let mut updated = current;
                updated
                    .added_orders
                    .entry(list_key.to_string())
                    .or_default()
                    .insert(cache_key.to_string(), order_items.clone());
                let keys = updated.order_keys(&order_items, reversed);
                let mut next = (*previous).clone();
                next.library = Some(updated);
                Ok((next, Some(keys)))
            })
            .await
    }

    /// `setListVisible`: hidden lists are not synced, so showing one loads its items again.
    pub async fn set_list_visible(&self, key: &str, visible: bool) -> Result<(), MdbListError> {
        let scope = self.sync.current_scope()?;
        let api = Arc::clone(&self.api);
        self.sync
            .mutate(scope, |previous| async move {
                let library = previous.library.clone().ok_or(MdbListError::Decoding)?;
                if !library.list_options().iter().any(|option| option.key == key) {
                    return Err(MdbListError::Other("This list is no longer available".into()));
                }
                if library.hidden_list_keys.contains(key) != visible {
                    return Ok(((*previous).clone(), ()));
                }
                let mut updated = library;
                if visible {
                    updated.hidden_list_keys.remove(key);
                    let items = MdbListLibraryRemote::new(&api, scope)
                        .items(key, None, "asc")
                        .await?;
                    updated.items_by_list.insert(key.to_string(), items);
                } else {
                    updated.hidden_list_keys.insert(key.to_string());
                    updated.items_by_list.shift_remove(key);
                    updated.added_orders.shift_remove(key);
                }
                let mut next = (*previous).clone();
                next.library = Some(updated);
                Ok((next, ()))
            })
            .await
    }

    /// `refresh`: the library follows the sync cadence; a user refresh downloads every list.
    pub async fn refresh(&self, intent: TrackingRefreshIntent) -> Result<(), MdbListError> {
        let scope = match self.sync.current_scope() {
            Ok(scope) => scope,
            Err(error) if intent != TrackingRefreshIntent::Automatic => return Err(error),
            Err(_) => return Ok(()),
        };
        self.gate
            .run_if_needed(
                scope.generation,
                || self.should_refresh(scope, intent),
                || async {
                    let result: Result<(), MdbListError> = async {
                        self.sync.ensure_loaded().await?;
                        if !self.should_refresh(scope, intent) {
                            return Ok(());
                        }
                        *lock(&self.load_state) = LoadState {
                            scope: Some(scope),
                            refreshing: true,
                            error: None,
                            attempted_at: (self.now)(),
                        };
                        let api = Arc::clone(&self.api);
                        let now = (self.now)();
                        self.sync
                            .mutate(scope, |previous| async move {
                                let library = MdbListLibraryRemote::new(&api, scope)
                                    .synchronize(
                                        previous.library.as_ref(),
                                        previous.account_id,
                                        now,
                                        intent == TrackingRefreshIntent::UserInitiated,
                                    )
                                    .await?;
                                let mut next = (*previous).clone();
                                next.library = Some(library);
                                Ok((next, ()))
                            })
                            .await?;
                        *lock(&self.load_state) = LoadState {
                            scope: Some(scope),
                            ..LoadState::default()
                        };
                        Ok(())
                    }
                    .await;
                    match result {
                        Ok(()) => Ok(()),
                        Err(MdbListError::Cancelled) => {
                            *lock(&self.load_state) = LoadState {
                                scope: Some(scope),
                                ..LoadState::default()
                            };
                            Err(MdbListError::Cancelled)
                        }
                        Err(error) => {
                            *lock(&self.load_state) = LoadState {
                                scope: Some(scope),
                                refreshing: false,
                                error: Some(error),
                                attempted_at: (self.now)(),
                            };
                            Ok(())
                        }
                    }
                },
            )
            .await?;
        if intent != TrackingRefreshIntent::Automatic {
            let state = lock(&self.load_state).clone();
            if state.scope == Some(scope)
                && let Some(error) = state.error
            {
                return Err(error);
            }
        }
        Ok(())
    }

    fn should_refresh(&self, scope: MdbListAuthScope, intent: TrackingRefreshIntent) -> bool {
        if self.sync.current_scope().ok() != Some(scope) {
            return false;
        }
        let state = Some(lock(&self.load_state).clone()).filter(|state| state.scope == Some(scope));
        let time = (self.now)();
        if state
            .as_ref()
            .and_then(|state| state.error.as_ref())
            .and_then(MdbListError::retry_at_epoch_ms)
            .is_some_and(|retry_at| retry_at > time)
        {
            return false;
        }
        if intent != TrackingRefreshIntent::Automatic {
            return true;
        }
        if let Some(state) = &state
            && state.error.is_some()
            && (0..ERROR_RETRY_MS).contains(&(time - state.attempted_at))
        {
            return false;
        }
        let Some(snapshot) = self.sync.current_snapshot() else {
            return true;
        };
        let Some(library) = snapshot.library.as_ref() else {
            return true;
        };
        library.invalidated
            || library
                .checked_at_epoch_ms
                .is_none_or(|checked| !(0..AUTOMATIC_INTERVAL_MS).contains(&(time - checked)))
    }

    /// `MdbListLibraryWriter.createList`.
    pub async fn create_list(&self, name: &str, privacy: LibraryListPrivacy) -> Result<(), MdbListError> {
        let body = metadata_body(name, None, privacy)?;
        let scope = self.sync.current_scope()?;
        let api = Arc::clone(&self.api);
        let name = name.trim().to_string();
        self.write(scope, move |library| async move {
            let response = api.post("/lists/user/add", body, scope, IndexMap::new()).await?;
            let element = response_element(&response.body)?;
            let value = object_value(&element)?;
            let id = number(value, &["id"])
                .filter(|id| *id > 0)
                .ok_or(MdbListError::Decoding)?;
            let created = MdbListLibraryList {
                id,
                name: text(value, &["name"]).unwrap_or(name),
                private: privacy == LibraryListPrivacy::Private,
                description: None,
                media_type: None,
                updated_at: None,
            };
            let mut next = library;
            next.lists.retain(|list| list.id != id);
            next.items_by_list.insert(created.key(), Vec::new());
            next.lists.push(created);
            Ok(next)
        })
        .await
    }

    /// `MdbListLibraryWriter.updateList`.
    pub async fn update_list(
        &self,
        key: &str,
        name: &str,
        privacy: LibraryListPrivacy,
    ) -> Result<(), MdbListError> {
        let body = metadata_body(name, None, privacy)?;
        let id = personal_list_id(key)?;
        let scope = self.sync.current_scope()?;
        let api = Arc::clone(&self.api);
        let name = name.trim().to_string();
        self.write(scope, move |library| async move {
            if !library.lists.iter().any(|list| list.id == id) {
                return Err(MdbListError::Other(
                    "This static list is no longer available".into(),
                ));
            }
            let response = api.put(&format!("/lists/{id}"), body, scope).await?;
            let element = response_element(&response.body)?;
            let value = object_value(&element)?;
            if flag(value, "success") != Some(true) || number(value, &["id"]) != Some(id) {
                return Err(MdbListError::Decoding);
            }
            let mut next = library;
            for list in next.lists.iter_mut().filter(|list| list.id == id) {
                list.name = text(value, &["name"]).unwrap_or_else(|| name.clone());
                list.private = flag(value, "private").unwrap_or(privacy == LibraryListPrivacy::Private);
            }
            Ok(next)
        })
        .await
    }

    /// `MdbListLibraryWriter.deleteList`.
    pub async fn delete_list(&self, key: &str) -> Result<(), MdbListError> {
        let id = personal_list_id(key)?;
        let scope = self.sync.current_scope()?;
        let api = Arc::clone(&self.api);
        let key = key.to_string();
        self.write(scope, move |library| async move {
            if !library.lists.iter().any(|list| list.id == id) {
                return Err(MdbListError::Other(
                    "This static list is no longer available".into(),
                ));
            }
            let response = api.delete(&format!("/lists/{id}"), scope).await?;
            if response.status != 204 {
                let element = response_element(&response.body)?;
                let value = object_value(&element)?;
                if flag(value, "success") != Some(true) || number(value, &["id"]) != Some(id) {
                    return Err(MdbListError::Decoding);
                }
            }
            let mut next = library;
            next.lists.retain(|list| list.id != id);
            next.items_by_list.shift_remove(&key);
            next.added_orders.shift_remove(&key);
            Ok(next)
        })
        .await
    }

    /// `MdbListLibraryWriter.write`: a failed write marks the library stale.
    async fn write<F, Fut>(&self, scope: MdbListAuthScope, update: F) -> Result<(), MdbListError>
    where
        F: FnOnce(MdbListLibrarySnapshot) -> Fut,
        Fut: std::future::Future<Output = Result<MdbListLibrarySnapshot, MdbListError>>,
    {
        let api = Arc::clone(&self.api);
        let now = (self.now)();
        let result = self
            .sync
            .mutate(scope, |previous| async move {
                let library = match previous.library.clone() {
                    Some(library) => library,
                    None => {
                        MdbListLibraryRemote::new(&api, scope)
                            .synchronize(None, previous.account_id, now, false)
                            .await?
                    }
                };
                let mut next = (*previous).clone();
                next.library = Some(update(library).await?);
                Ok((next, ()))
            })
            .await;
        if result.is_err() {
            let _ = self
                .sync
                .mutate(scope, |previous| async move {
                    let mut next = (*previous).clone();
                    if let Some(library) = next.library.as_mut() {
                        library.invalidated = true;
                    }
                    Ok((next, ()))
                })
                .await;
        }
        result
    }
}

/// `metadataBody`: MDBList lists take a name and a private or public flag.
fn metadata_body(
    name: &str,
    description: Option<&str>,
    privacy: LibraryListPrivacy,
) -> Result<String, MdbListError> {
    if name.trim().is_empty() {
        return Err(MdbListError::Other("Enter a list name".into()));
    }
    if description.is_some_and(|description| !description.trim().is_empty()) {
        return Err(MdbListError::Other(
            "MDBList does not support editing list descriptions".into(),
        ));
    }
    if !matches!(privacy, LibraryListPrivacy::Private | LibraryListPrivacy::Public) {
        return Err(MdbListError::Other(
            "MDBList supports private and public lists".into(),
        ));
    }
    Ok(json!({ "name": name.trim(), "private": privacy == LibraryListPrivacy::Private }).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mdblist::auth::MdbListUser;
    use crate::mdblist::auth::test_support::Harness;
    use crate::mdblist::http::test_support::TestEngine;
    use crate::mdblist::sync::MdbListIds;
    use crate::mdblist::sync::mdblist_timestamp;
    use crate::mdblist::sync::test_support::TEST_TIME;
    use crate::mdblist::sync_repository::MdbListSyncStorage;
    use std::collections::HashMap;
    use std::sync::atomic::Ordering;

    fn rows(rows: &[&str]) -> String {
        format!("[{}]", rows.join(","))
    }

    #[test]
    fn only_owned_explicitly_static_movie_and_show_lists_become_editable_tabs() {
        let body = rows(&[
            r#"{"id":1,"user_id":42,"type":"static","private":false,"name":"Movies","mediatype":"movie"}"#,
            r#"{"ids":[2],"user_id":42,"type":"static","dynamic":false,"private":true,"name":"Mixed"}"#,
            r#"{"id":3,"user_id":43,"type":"static","private":false,"name":"Another user"}"#,
            r#"{"id":4,"type":"dynamic","dynamic":true,"name":"Rules"}"#,
            r#"{"id":5,"type":"feed","dynamic":false,"name":"Feed"}"#,
            r#"{"id":6,"type":"external","name":"External"}"#,
            r#"{"id":7,"type":"official","name":"Official"}"#,
            r#"{"id":8,"dynamic":false,"name":"Unknown"}"#,
            r#"{"id":9,"type":"static","mediatype":"episode","name":"Episodes"}"#,
            r#"{"id":10,"type":"static","dynamic":true,"name":"Inconsistent"}"#,
            r#"{"id":11,"user_id":43,"type":"dynamic","dynamic":true,"name":"Another user's rules"}"#,
        ]);
        let lists = decode_library_lists(&body, 42).unwrap();
        assert_eq!(lists.iter().map(|list| list.id).collect::<Vec<_>>(), vec![1, 2]);
        assert_eq!(
            lists[0].tab().supported_content_types,
            Some(vec!["movie".to_string()])
        );
        assert!(
            ["movie", "series", "show", "anime", "tv"]
                .iter()
                .all(|kind| lists[1].tab().supports_content_type(kind))
        );
        assert!(!lists[0].tab().supports_content_type("anime"));
        assert!(!lists[1].tab().supports_content_type("episode"));
        assert_eq!(lists[0].tab().privacy, Some(LibraryListPrivacy::Public));
        assert_eq!(lists[1].tab().privacy, Some(LibraryListPrivacy::Private));
        assert_eq!(
            decode_dynamic_lists(&body, 42)
                .unwrap()
                .iter()
                .map(|list| list.id)
                .collect::<Vec<_>>(),
            vec![4, 10]
        );
    }

    #[test]
    fn owned_dynamic_lists_become_read_only_tabs() {
        let lists = decode_dynamic_lists(
            r#"[
          {"id":12,"user_id":42,"type":"dynamic","dynamic":true,"private":false,"name":"Top Horror","mediatype":"movie",
           "description":"Rated above 7","last_updated_at":"2026-10-01T10:00:00Z"},
          {"ids":[13],"user_id":42,"dynamic":true,"name":"Mixed rules"},
          {"id":14,"user_id":42,"dynamic":true,"mediatype":"episode","name":"Episodes"}
        ]"#,
            42,
        )
        .unwrap();
        assert_eq!(lists.len(), 2);
        assert_eq!(lists[0].media_type, Some(MdbListItemType::Movie));
        let tab = lists[0].tab();
        assert_eq!(tab.key, "mdblist:dynamic:12");
        assert_eq!(tab.kind, TrackingLibraryTabKind::External);
        assert!(!tab.is_membership_destination);
        assert_eq!(items_path(&tab.key).unwrap(), "/lists/12/items");
        assert!(
            decode_dynamic_lists(r#"[{"type":"dynamic","dynamic":true,"name":"Missing ID"}]"#, 42).is_err()
        );
    }

    #[test]
    fn liked_lists_skip_the_accounts_own_lists_and_page_by_offset() {
        let page = decode_liked_lists(
            r#"{"lists":[
          {"id":79776,"user_id":41631,"name":"Best New Shows","description":"Rated over 60",
           "mediatype":"show","type":"static","dynamic":false,"last_updated_at":"2026-10-14T00:00:00Z"},
          {"id":5,"user_id":42,"name":"Mine"},
          {"id":6,"user_id":43,"name":"Episodes","mediatype":"episode"}
        ],"pagination":{"page":1,"limit":3,"offset":0,"total":5,"has_more":true}}"#,
            42,
        )
        .unwrap();
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.next_offset, Some(3));
        let tab = page.items[0].tab();
        assert_eq!(tab.key, "mdblist:liked:79776");
        assert!(tab.supports_content_type("series"));
        assert!(!tab.supports_content_type("movie"));
        for body in [
            "[]",
            r#"{"pagination":{}}"#,
            r#"{"lists":[{"user_id":43,"name":"Missing ID"}]}"#,
        ] {
            assert!(decode_liked_lists(body, 42).is_err());
        }
    }

    #[test]
    fn sparse_invalid_or_ambiguous_static_list_responses_fail() {
        for body in [
            "{}",
            "null",
            r#"[{"type":"static","private":true,"name":"Missing ID"}]"#,
            r#"[{"id":7,"type":"static","name":"Missing privacy"}]"#,
            r#"[{"ids":[7,8],"type":"static","private":true,"name":"Ambiguous"}]"#,
        ] {
            assert!(decode_library_lists(body, 42).is_err(), "{body}");
        }
        assert!(decode_library_lists("[]", 42).unwrap().is_empty());
    }

    #[test]
    fn list_payloads_merge_nested_and_legacy_external_ids_with_bundled_metadata() {
        let page = decode_library_page(
            r#"{
          "movies":[{"id":278,"imdb_id":"tt0111161","ids":{"mdblist":"a0","tvdb":190,"imdb":null},
          "title":"Shawshank","release_year":1994,"poster":"/poster.jpg","description":"Plot","genres":["crime",{"name":"Drama"}],"rank":2}],
          "shows":[{"id":1396,"imdb_id":"tt0903747","mediatype":"show","title":"Breaking Bad","rank":1}],
          "episodes":[{}],"seasons":[{}],"pagination":{"next_cursor":"cursor-one","has_more":true}
        }"#,
        )
        .unwrap();
        assert_eq!(page.items.len(), 2);
        let movie = &page.items[0];
        assert_eq!(
            movie.media.ids,
            MdbListIds {
                imdb: Some("tt0111161".into()),
                tmdb: Some(278),
                tvdb: Some(190),
                trakt: None,
                mdblist: Some("a0".into()),
            }
        );
        assert_eq!(
            movie.media.poster.as_deref(),
            Some("https://image.tmdb.org/t/p/w500/poster.jpg")
        );
        assert_eq!(movie.media.year, Some(1994));
        assert_eq!(movie.genres, vec!["crime".to_string(), "Drama".to_string()]);
        assert_eq!(page.items[1].kind, MdbListItemType::Show);
        assert_eq!(page.next_cursor.as_deref(), Some("cursor-one"));
    }

    #[test]
    fn watchlist_timestamps_use_the_provider_local_datetime() {
        let page = decode_library_page(
            r#"[{"id":1,"mediatype":"movie","watchlist_at":"2025-02-02 17:28:22.000000"}]"#,
        )
        .unwrap();
        assert_eq!(
            page.items[0].listed_at,
            mdblist_timestamp("2025-02-02T17:28:22Z").unwrap()
        );
    }

    fn library() -> MdbListLibrarySnapshot {
        let movie = decode_library_page(
            r#"[{"id":278,"imdb_id":"tt0111161","mediatype":"movie","title":"Shawshank"}]"#,
        )
        .unwrap()
        .items;
        MdbListLibrarySnapshot {
            lists: vec![MdbListLibraryList {
                id: 7,
                name: "Favourites".into(),
                private: true,
                description: None,
                media_type: None,
                updated_at: Some("v1".into()),
            }],
            items_by_list: IndexMap::from([
                (MDBLIST_WATCHLIST_KEY.to_string(), movie.clone()),
                ("mdblist:list:7".to_string(), movie),
            ]),
            items_order: MDBLIST_ITEMS_ORDER,
            ..MdbListLibrarySnapshot::default()
        }
    }

    #[test]
    fn projection_merges_lists_and_tracks_membership() {
        let projection = MdbListLibraryProjection::new(&library());
        assert_eq!(projection.entries.len(), 1);
        let entry = &projection.entries[0];
        assert_eq!(entry.id, "tt0111161");
        assert_eq!(entry.kind, "movie");
        assert_eq!(entry.list_keys.len(), 2);
        assert_eq!(entry.list_ranks.get(MDBLIST_WATCHLIST_KEY), Some(&0));
        assert!(projection.find("tmdb:278", Some("movie")).is_some());
        assert!(projection.find("tt0111161", Some("series")).is_none());
        assert!(saved_membership(&library(), "tt0111161", "movie"));
        let mut hidden = library();
        hidden.hidden_list_keys.insert("mdblist:list:7".into());
        assert_eq!(hidden.visible_tabs().len(), 1);
        assert!(!hidden.list_options()[0].visible);
    }

    #[test]
    fn membership_bodies_and_responses() {
        let target = library_item_target(&LibraryItem {
            id: "tt0111161".into(),
            kind: "movie".into(),
            name: "Shawshank".into(),
            tmdb_id: Some(278),
            ..LibraryItem::default()
        })
        .unwrap();
        let watchlist: Value = serde_json::from_str(&membership_body(&target, true).unwrap()).unwrap();
        assert_eq!(watchlist["movies"][0]["ids"]["imdb"], "tt0111161");
        let list: Value = serde_json::from_str(&membership_body(&target, false).unwrap()).unwrap();
        assert_eq!(list["movies"][0]["tmdb"], 278);
        assert!(
            verify_membership_response(r#"{"added":{"movies":1}}"#, MdbListItemType::Movie, true).is_ok()
        );
        assert!(
            verify_membership_response(
                r#"{"added":{"movies":0},"existing":{"movies":1}}"#,
                MdbListItemType::Movie,
                true
            )
            .is_ok()
        );
        assert!(
            verify_membership_response(r#"{"added":{"movies":2}}"#, MdbListItemType::Movie, true).is_err()
        );
        assert!(verify_membership_response(r#"{"removed":1}"#, MdbListItemType::Movie, false).is_ok());
        assert!(metadata_body(" ", None, LibraryListPrivacy::Private).is_err());
        assert!(metadata_body("List", None, LibraryListPrivacy::Friends).is_err());
    }

    const SORTER_LIST_KEY: &str = "mdblist:list:1";
    const SORTER_PAGE: &str = r#"[
        {"id":1,"mediatype":"movie","title":"Zulu","rank":0,"added_at":null},
        {"id":1,"mediatype":"show","title":"Alpha","rank":1,"added_at":null},
        {"id":2,"mediatype":"movie","title":"Bravo","rank":2,"added_at":null}
    ]"#;
    const SORTER_REVERSED_PAGE: &str = r#"[
        {"id":2,"mediatype":"movie"},
        {"id":1,"mediatype":"show"},
        {"id":1,"mediatype":"movie"}
    ]"#;

    #[derive(Default)]
    struct SorterStorage {
        profiles: Mutex<HashMap<i32, String>>,
    }

    impl MdbListSyncStorage for SorterStorage {
        fn load(&self, profile_id: i32) -> Result<Option<String>, MdbListError> {
            Ok(lock(&self.profiles).get(&profile_id).cloned())
        }

        fn save(&self, profile_id: i32, payload: &str) -> Result<(), MdbListError> {
            lock(&self.profiles).insert(profile_id, payload.to_string());
            Ok(())
        }

        fn remove(&self, profile_id: i32) -> Result<(), MdbListError> {
            lock(&self.profiles).remove(&profile_id);
            Ok(())
        }
    }

    struct SorterHarness {
        http: Harness,
        storage: Arc<SorterStorage>,
        sync: Arc<MdbListSyncRepository<TestEngine>>,
        library: MdbListLibraryService<TestEngine>,
    }

    impl SorterHarness {
        fn new() -> Self {
            let http = Harness::new();
            http.clock
                .now
                .store(mdblist_timestamp(TEST_TIME).unwrap(), Ordering::SeqCst);
            http.connected_with("access-one", "refresh-one", 30 * 24 * 60 * 60 * 1_000)
                .unwrap();
            http.store
                .save_user(
                    MdbListUser {
                        id: Some(42),
                        username: Some("viewer".into()),
                        ..MdbListUser::default()
                    },
                    http.store.scope(),
                )
                .unwrap();
            let storage = Arc::new(SorterStorage::default());
            let api = Arc::new(MdbListApiClient::new(
                Arc::clone(&http.http),
                Arc::clone(&http.auth),
                Arc::clone(&http.store),
            ));
            let sync = Arc::new(MdbListSyncRepository::new(
                storage.clone(),
                Arc::clone(&http.store),
                api.clone(),
                http.clock.now_fn(),
                Arc::new(|| false),
            ));
            let library = MdbListLibraryService::new(api, Arc::clone(&sync), http.clock.now_fn());
            Self {
                http,
                storage,
                sync,
                library,
            }
        }

        fn seed_snapshot(&self, snapshot: MdbListSyncSnapshot) {
            lock(&self.storage.profiles).insert(1, serde_json::to_string(&snapshot).unwrap());
        }

        fn seed(&self, library: MdbListLibrarySnapshot) {
            let mut snapshot = MdbListSyncSnapshot::new(42);
            snapshot.library = Some(library);
            self.seed_snapshot(snapshot);
        }
    }

    fn sorter_library(items: Vec<MdbListLibraryItem>) -> MdbListLibrarySnapshot {
        let mut library = MdbListLibrarySnapshot::default();
        library.items_by_list.insert(SORTER_LIST_KEY.into(), items);
        library
    }

    fn library_page_items() -> Vec<MdbListLibraryItem> {
        decode_library_page(SORTER_PAGE).unwrap().items
    }

    fn keys(entries: &[&str]) -> Vec<String> {
        entries.iter().map(|entry| entry.to_string()).collect()
    }

    #[tokio::test]
    async fn added_order_is_fetched_once_per_direction_and_survives_a_reload() {
        let h = SorterHarness::new();
        h.seed(sorter_library(library_page_items()));
        h.sync.ensure_loaded().await.unwrap();
        h.http.reply(200, SORTER_PAGE);
        h.http.reply(200, SORTER_REVERSED_PAGE);
        let expected = keys(&["movie:tmdb:1", "series:tmdb:1", "movie:tmdb:2"]);
        let reversed = keys(&["movie:tmdb:2", "series:tmdb:1", "movie:tmdb:1"]);
        assert_eq!(
            h.library
                .library_order_keys(SORTER_LIST_KEY, MdbListLibraryOrder::Added, false)
                .await
                .unwrap(),
            Some(expected.clone())
        );
        assert_eq!(
            h.library
                .library_order_keys(SORTER_LIST_KEY, MdbListLibraryOrder::Added, true)
                .await
                .unwrap(),
            Some(reversed.clone())
        );
        for _ in 0..3 {
            assert_eq!(
                h.library
                    .library_order_keys(SORTER_LIST_KEY, MdbListLibraryOrder::Added, false)
                    .await
                    .unwrap(),
                Some(expected.clone())
            );
            assert_eq!(
                h.library
                    .library_order_keys(SORTER_LIST_KEY, MdbListLibraryOrder::Added, true)
                    .await
                    .unwrap(),
                Some(reversed.clone())
            );
        }
        let requests = h.http.requests();
        assert_eq!(requests.len(), 2);
        assert!(requests.iter().all(|request| {
            request.query.get("sort").map(String::as_str) == Some("added")
                && request.query.get("unified").map(String::as_str) == Some("true")
        }));
        assert_eq!(
            requests
                .iter()
                .map(|request| request.query.get("order").cloned().unwrap_or_default())
                .collect::<Vec<_>>(),
            vec!["desc", "asc"]
        );
        let restored = SorterHarness::new();
        let snapshot: MdbListSyncSnapshot =
            serde_json::from_str(&lock(&h.storage.profiles).get(&1).cloned().unwrap()).unwrap();
        restored.seed_snapshot(snapshot);
        restored.sync.ensure_loaded().await.unwrap();
        assert_eq!(
            restored
                .library
                .library_order_keys(SORTER_LIST_KEY, MdbListLibraryOrder::Added, true)
                .await
                .unwrap(),
            Some(reversed)
        );
        assert!(restored.http.requests().is_empty());
    }

    #[tokio::test]
    async fn release_order_is_fetched_once_oldest_first_and_serves_both_directions() {
        let mut items = library_page_items();
        items[0].release_date = Some("2024-03-01".into());
        items[1].release_date = Some("2023-01-01".into());
        items[2].release_date = Some("2022-05-01".into());
        let h = SorterHarness::new();
        h.seed(sorter_library(items));
        h.sync.ensure_loaded().await.unwrap();
        // MDBList answers `order=asc` with the newest releases first.
        h.http.reply(
            200,
            r#"[
                {"id":1,"mediatype":"movie","release_date":"2024-03-01"},
                {"id":1,"mediatype":"show","release_date":"2023-01-01"},
                {"id":2,"mediatype":"movie","release_date":"2022-05-01"}
            ]"#,
        );
        let oldest_first = keys(&["movie:tmdb:2", "series:tmdb:1", "movie:tmdb:1"]);
        let newest_first = keys(&["movie:tmdb:1", "series:tmdb:1", "movie:tmdb:2"]);
        assert_eq!(
            h.library
                .library_order_keys(SORTER_LIST_KEY, MdbListLibraryOrder::Released, false)
                .await
                .unwrap(),
            Some(oldest_first.clone())
        );
        assert_eq!(
            h.library
                .library_order_keys(SORTER_LIST_KEY, MdbListLibraryOrder::Released, true)
                .await
                .unwrap(),
            Some(newest_first.clone())
        );
        let requests = h.http.requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(
            requests[0].query.get("sort").map(String::as_str),
            Some("released")
        );
        assert_eq!(requests[0].query.get("order").map(String::as_str), Some("desc"));
        let snapshot = h.sync.current_snapshot().unwrap();
        let cached = snapshot
            .library
            .as_ref()
            .unwrap()
            .added_orders
            .get(SORTER_LIST_KEY)
            .unwrap();
        assert!(cached.contains_key(RELEASED_ORDER_KEY));
        assert_eq!(
            h.library
                .library_order_keys(SORTER_LIST_KEY, MdbListLibraryOrder::Released, true)
                .await
                .unwrap(),
            Some(newest_first)
        );
        assert_eq!(h.http.requests().len(), 1);
    }

    #[tokio::test]
    async fn unified_paging_follows_the_cursor_and_a_failed_page_never_caches() {
        let h = SorterHarness::new();
        h.seed(sorter_library(library_page_items()));
        h.sync.ensure_loaded().await.unwrap();
        h.http.reply_with(
            200,
            r#"[{"id":2,"mediatype":"movie"}]"#,
            &[("X-Has-More", "true"), ("X-Next-Cursor", "next")],
        );
        h.http.reply(200, r#"[{"id":1,"mediatype":"movie"}]"#);
        assert_eq!(
            h.library
                .library_order_keys(SORTER_LIST_KEY, MdbListLibraryOrder::Added, true)
                .await
                .unwrap(),
            Some(keys(&["movie:tmdb:2", "movie:tmdb:1"]))
        );
        let requests = h.http.requests();
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[1].query.get("cursor").map(String::as_str), Some("next"));
        assert!(requests.iter().all(|request| {
            request.query.get("sort").map(String::as_str) == Some("added")
                && request.query.get("order").map(String::as_str) == Some("asc")
                && request.query.get("unified").map(String::as_str) == Some("true")
        }));

        let failing = SorterHarness::new();
        failing.seed(sorter_library(library_page_items()));
        failing.sync.ensure_loaded().await.unwrap();
        failing.http.reply_with(
            200,
            r#"[{"id":1,"mediatype":"movie"}]"#,
            &[("X-Has-More", "true"), ("X-Next-Cursor", "next")],
        );
        failing.http.reply(200, "{}");
        assert!(
            failing
                .library
                .library_order_keys(SORTER_LIST_KEY, MdbListLibraryOrder::Added, false)
                .await
                .is_err()
        );
        assert!(
            failing
                .sync
                .current_snapshot()
                .unwrap()
                .library
                .as_ref()
                .unwrap()
                .added_orders
                .is_empty()
        );
    }

    #[test]
    fn order_keys_resolve_aliases_used_by_library_cards() {
        let mut items = library_page_items();
        for item in &mut items {
            let tmdb = item.media.ids.tmdb.unwrap();
            item.media.ids.imdb = Some(format!("tt{tmdb}"));
        }
        let snapshot = sorter_library(items.clone());
        let order: Vec<MdbListLibraryOrderItem> = items
            .iter()
            .map(|item| MdbListLibraryOrderItem {
                kind: item.kind,
                ids: item.media.ids.clone(),
            })
            .collect();
        assert_eq!(
            snapshot.order_keys(&order, false),
            keys(&["movie:tt1", "series:tt1", "movie:tt2"])
        );
        let additional = decode_library_page(r#"[{"id":1,"imdb_id":"tt1","mediatype":"movie"}]"#)
            .unwrap()
            .items
            .into_iter()
            .map(|item| MdbListLibraryOrderItem {
                kind: item.kind,
                ids: item.media.ids,
            })
            .collect::<Vec<_>>();
        assert_eq!(snapshot.order_keys(&additional, false), keys(&["movie:tt1"]));
    }

    fn large_projection_library() -> MdbListLibrarySnapshot {
        let mut library = MdbListLibrarySnapshot::default();
        let mut items = Vec::with_capacity(1_000);
        for index in 0..1_000i64 {
            let id = 10_000 + index;
            let kind = if index % 2 == 0 {
                MdbListItemType::Movie
            } else {
                MdbListItemType::Show
            };
            let mut media = MdbListMedia::of(MdbListIds {
                imdb: None,
                tmdb: Some(id),
                tvdb: None,
                trakt: None,
                mdblist: Some(id.to_string()),
            });
            media.title = Some(format!("Title {id}"));
            items.push(MdbListLibraryItem {
                kind,
                media,
                description: None,
                genres: vec!["Drama".into()],
                listed_at: index,
                rank: None,
                release_date: None,
            });
        }
        for list_id in 1..=4i64 {
            let list = MdbListLibraryList {
                id: list_id,
                name: format!("List {list_id}"),
                private: false,
                description: None,
                media_type: None,
                updated_at: None,
            };
            library.lists.push(list.clone());
            library.items_by_list.insert(list.key(), items.clone());
        }
        library.items_order = MDBLIST_ITEMS_ORDER;
        library
    }

    #[tokio::test]
    async fn large_projection_is_built_once_per_snapshot_change() {
        let h = SorterHarness::new();
        h.seed(large_projection_library());
        h.sync.ensure_loaded().await.unwrap();

        let first_start = std::time::Instant::now();
        let first = h.library.snapshot();
        let first_build_ms = first_start.elapsed().as_secs_f64() * 1_000.0;
        assert_eq!(first.items.len(), 1_000);
        assert_eq!(first.items[0].list_keys.len(), 4);
        assert_eq!(h.library.projection_builds(), 1);

        let hits_start = std::time::Instant::now();
        for _ in 0..200 {
            assert_eq!(h.library.snapshot().items.len(), 1_000);
            assert!(h.library.find("tmdb:10000", Some("movie")).is_some());
            assert!(h.library.find("tmdb:10001", Some("series")).is_some());
            assert_eq!(h.library.visible_tabs().len(), 5);
            assert_eq!(h.library.list_options().len(), 4);
        }
        let hits_ms = hits_start.elapsed().as_secs_f64() * 1_000.0;
        assert_eq!(h.library.projection_builds(), 1);

        h.library.set_list_visible("mdblist:list:2", false).await.unwrap();
        let changed_start = std::time::Instant::now();
        let changed = h.library.snapshot();
        let changed_build_ms = changed_start.elapsed().as_secs_f64() * 1_000.0;
        assert_eq!(changed.items.len(), 1_000);
        assert_eq!(changed.items[0].list_keys.len(), 3);
        assert_eq!(h.library.projection_builds(), 2);
        for _ in 0..50 {
            let _ = h.library.snapshot();
            let _ = h.library.find("tmdb:10002", Some("movie"));
        }
        assert_eq!(h.library.projection_builds(), 2);
        eprintln!(
            "mdblist projection: 4000 list entries/1000 titles, first build {first_build_ms:.2} ms, 200 cached reads {hits_ms:.2} ms, rebuild {changed_build_ms:.2} ms"
        );
    }

    #[test]
    fn find_resolves_alias_only_posters() {
        let mut items = library_page_items();
        for item in &mut items {
            let tmdb = item.media.ids.tmdb.unwrap();
            item.media.ids.imdb = Some(format!("tt{tmdb}"));
        }
        let snapshot = sorter_library(items);
        let projection = MdbListLibraryProjection::new(&snapshot);
        let found = projection.find("tt1", Some("movie")).expect("alias lookup");
        assert_eq!(found.kind, "movie");
    }
}
