//! The stored data of `MdbListLibraryModels.kt` at `upstream/Dev` @ `3bc13a527`: the library
//! snapshot the sync snapshot carries. The tabs and list options come with the library port.

use super::sync::{MdbListIds, MdbListItemType, MdbListMedia};
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const MDBLIST_WATCHLIST_KEY: &str = "mdblist:watchlist";
pub const MDBLIST_LIST_KEY_PREFIX: &str = "mdblist:list:";
pub const MDBLIST_EXTERNAL_LIST_KEY_PREFIX: &str = "mdblist:external:";
pub const MDBLIST_DYNAMIC_LIST_KEY_PREFIX: &str = "mdblist:dynamic:";
pub const MDBLIST_LIKED_LIST_KEY_PREFIX: &str = "mdblist:liked:";
/// `MDBLIST_ITEMS_ORDER`: bumped when list items are requested in a different order.
pub const MDBLIST_ITEMS_ORDER: i32 = 1;

/// `MdbListLibraryList`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MdbListLibraryList {
    pub id: i64,
    pub name: String,
    pub private: bool,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub media_type: Option<MdbListItemType>,
    #[serde(default)]
    pub updated_at: Option<String>,
}

impl MdbListLibraryList {
    pub fn key(&self) -> String {
        format!("{MDBLIST_LIST_KEY_PREFIX}{}", self.id)
    }
}

/// `MdbListDynamicList`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MdbListDynamicList {
    pub id: i64,
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub media_type: Option<MdbListItemType>,
    #[serde(default)]
    pub updated_at: Option<String>,
}

impl MdbListDynamicList {
    pub fn key(&self) -> String {
        format!("{MDBLIST_DYNAMIC_LIST_KEY_PREFIX}{}", self.id)
    }
}

/// `MdbListExternalList`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MdbListExternalList {
    pub id: i64,
    pub name: String,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub media_type: Option<MdbListItemType>,
    #[serde(default)]
    pub updated_at: Option<String>,
}

impl MdbListExternalList {
    pub fn key(&self) -> String {
        format!("{MDBLIST_EXTERNAL_LIST_KEY_PREFIX}{}", self.id)
    }
}

/// `MdbListLikedList`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MdbListLikedList {
    pub id: i64,
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub media_type: Option<MdbListItemType>,
    #[serde(default)]
    pub updated_at: Option<String>,
}

impl MdbListLikedList {
    pub fn key(&self) -> String {
        format!("{MDBLIST_LIKED_LIST_KEY_PREFIX}{}", self.id)
    }
}

/// `MdbListLibraryItem`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MdbListLibraryItem {
    #[serde(rename = "type")]
    pub kind: MdbListItemType,
    pub media: MdbListMedia,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub genres: Vec<String>,
    #[serde(default)]
    pub listed_at: i64,
    #[serde(default)]
    pub rank: Option<i32>,
    #[serde(default)]
    pub release_date: Option<String>,
}

impl MdbListLibraryItem {
    pub fn key(&self) -> String {
        format!("{}:{}", self.kind.name(), self.media.ids.key())
    }

    pub fn matches(&self, other: &MdbListLibraryItem) -> bool {
        self.kind == other.kind && self.media.ids.matches(&other.media.ids)
    }
}

/// `MdbListLibraryOrderItem`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MdbListLibraryOrderItem {
    #[serde(rename = "type")]
    pub kind: MdbListItemType,
    pub ids: MdbListIds,
}

/// `MdbListLibrarySnapshot`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MdbListLibrarySnapshot {
    pub lists: Vec<MdbListLibraryList>,
    pub items_by_list: IndexMap<String, Vec<MdbListLibraryItem>>,
    pub checked_at_epoch_ms: Option<i64>,
    pub invalidated: bool,
    pub added_orders: IndexMap<String, IndexMap<String, Vec<MdbListLibraryOrderItem>>>,
    pub external_lists: Vec<MdbListExternalList>,
    pub hidden_list_keys: BTreeSet<String>,
    pub items_order: i32,
    pub dynamic_lists: Vec<MdbListDynamicList>,
    pub liked_lists: Vec<MdbListLikedList>,
}
