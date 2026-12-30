//! Local library items (`LibraryModels.kt`).

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Deserializer, Serialize};

use crate::meta::{MetaDetails, MetaPreview, PosterShape};

fn poster_shape_lenient<'de, D: Deserializer<'de>>(deserializer: D) -> Result<PosterShape, D::Error> {
    // NuvioDesktop stores the Kotlin constant (`Poster`, `Landscape`); accept any case.
    let value = Option::<String>::deserialize(deserializer)?;
    Ok(PosterShape::from_addon(value.as_deref()))
}

/// `ServerItemRef.PREFIX`: video/library ids owned by a media server connection.
pub const SERVER_ITEM_PREFIX: &str = "srv1:";

/// `ServerItemRef.isServerId`.
pub fn is_server_item_id(id: Option<&str>) -> bool {
    id.is_some_and(|id| id.starts_with(SERVER_ITEM_PREFIX))
}

/// `TrackingListStatus` (upstream PR #3021 also keeps it on every Nuvio library item). Stored as
/// the Kotlin constant; the sync and list keys use [`TrackingListStatus::wire_value`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum TrackingListStatus {
    Watching,
    PlanToWatch,
    OnHold,
    Completed,
    Dropped,
}

impl TrackingListStatus {
    pub const ALL: [TrackingListStatus; 5] = [
        Self::Watching,
        Self::PlanToWatch,
        Self::OnHold,
        Self::Completed,
        Self::Dropped,
    ];

    pub fn wire_value(self) -> &'static str {
        match self {
            Self::Watching => "watching",
            Self::PlanToWatch => "plantowatch",
            Self::OnHold => "hold",
            Self::Completed => "completed",
            Self::Dropped => "dropped",
        }
    }

    /// `fromWireValue`: case-insensitive.
    pub fn from_wire_value(value: Option<&str>) -> Option<TrackingListStatus> {
        let value = value?;
        Self::ALL
            .into_iter()
            .find(|status| status.wire_value().eq_ignore_ascii_case(value))
    }
}

/// `LibraryStatusChange`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryStatusChange {
    pub content_id: String,
    pub content_type: String,
    pub status: TrackingListStatus,
    pub status_updated_at: i64,
}

/// A status another version wrote that this one does not know reads as none.
fn status_lenient<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<TrackingListStatus>, D::Error> {
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    Ok(value.and_then(|value| serde_json::from_value(value).ok()))
}

fn is_zero(value: &i64) -> bool {
    *value == 0
}

/// A saved title. Field names match NuvioDesktop's `LibraryItem` JSON so its `library_<id>`
/// payload can be imported as is.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LibraryItem {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub name: String,
    pub poster: Option<String>,
    pub banner: Option<String>,
    pub logo: Option<String>,
    pub description: Option<String>,
    pub release_info: Option<String>,
    pub imdb_rating: Option<String>,
    pub genres: Vec<String>,
    #[serde(deserialize_with = "poster_shape_lenient")]
    pub poster_shape: PosterShape,
    pub addon_base_url: Option<String>,
    /// The provider lists holding the item (`listKeys`).
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub list_keys: BTreeSet<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trakt_rank: Option<i32>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub list_ranks: BTreeMap<String, i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub imdb_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tmdb_id: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trakt_id: Option<i64>,
    /// The provider's media category (e.g. "anime") while `type` stays movie/series.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub media_category: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub raw_poster_url: Option<String>,
    pub landscape_poster: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tracking_provider_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tracking_provider_item_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tracking_source_url: Option<String>,
    pub saved_at_epoch_ms: i64,
    /// The Nuvio library status; `None` on items saved before statuses and on provider items.
    #[serde(deserialize_with = "status_lenient", skip_serializing_if = "Option::is_none")]
    pub status: Option<TrackingListStatus>,
    #[serde(skip_serializing_if = "is_zero")]
    pub status_updated_at: i64,
}

impl LibraryItem {
    pub fn key(&self) -> String {
        format!("{}:{}", self.kind, self.id)
    }

    /// `effectiveStatus`: an item without a status is planned.
    pub fn effective_status(&self) -> TrackingListStatus {
        self.status.unwrap_or(TrackingListStatus::PlanToWatch)
    }

    /// `LibraryLocalState.upsert` / `toggle` (`withLocalStatus`): a write without a status keeps
    /// the saved item's; a new item (or a status without a time) is dated when it was saved.
    pub fn with_local_status(mut self, existing: Option<&LibraryItem>) -> Self {
        match existing {
            Some(existing) if self.status.is_none() => {
                self.status = existing.status;
                self.status_updated_at = existing.status_updated_at;
            }
            _ if self.status.is_none() || self.status_updated_at == 0 => {
                self.status = Some(self.effective_status());
                self.status_updated_at = self.saved_at_epoch_ms;
            }
            _ => {}
        }
        self
    }

    /// `withPreservedLocalStatus`: a server item without a status keeps the local one.
    pub fn with_preserved_local_status(mut self, local: Option<&LibraryItem>) -> Self {
        if self.status.is_none()
            && let Some(local) = local
            && local.status.is_some()
        {
            self.status = local.status;
            self.status_updated_at = local.status_updated_at;
        }
        self
    }

    /// `withNewerStatusFrom`: a status set later elsewhere wins over the local one.
    pub fn with_newer_status_from(mut self, remote: Option<&LibraryItem>) -> Self {
        if let Some(remote) = remote
            && remote.status.is_some()
            && remote.status_updated_at > self.status_updated_at
        {
            self.status = remote.status;
            self.status_updated_at = remote.status_updated_at;
        }
        self
    }

    pub fn from_preview(item: &MetaPreview, saved_at_epoch_ms: i64) -> Self {
        Self {
            id: item.id.clone(),
            kind: item.kind.clone(),
            name: item.name.clone(),
            poster: item.poster.clone(),
            banner: item.banner.clone(),
            logo: item.logo.clone(),
            description: item.description.clone(),
            release_info: item.release_info.clone(),
            imdb_rating: item.imdb_rating.clone(),
            genres: item.genres.clone(),
            poster_shape: item.poster_shape,
            imdb_id: item.id.starts_with("tt").then(|| item.id.clone()),
            landscape_poster: item.landscape_poster.clone(),
            saved_at_epoch_ms,
            ..Self::default()
        }
    }

    pub fn from_details(meta: &MetaDetails, saved_at_epoch_ms: i64) -> Self {
        Self {
            id: meta.id.clone(),
            kind: meta.kind.clone(),
            name: meta.name.clone(),
            poster: meta.poster.clone(),
            banner: meta.background.clone(),
            logo: meta.logo.clone(),
            description: meta.description.clone(),
            release_info: meta.release_info.clone(),
            imdb_rating: meta.imdb_rating.clone(),
            genres: meta.genres.clone(),
            poster_shape: PosterShape::Poster,
            imdb_id: meta.id.starts_with("tt").then(|| meta.id.clone()),
            saved_at_epoch_ms,
            ..Self::default()
        }
    }

    pub fn to_preview(&self) -> MetaPreview {
        MetaPreview {
            id: self.id.clone(),
            kind: self.kind.clone(),
            name: self.name.clone(),
            poster: self.poster.clone(),
            banner: self.banner.clone(),
            logo: self.logo.clone(),
            poster_shape: self.poster_shape,
            description: self.description.clone(),
            release_info: self.release_info.clone(),
            imdb_rating: self.imdb_rating.clone(),
            genres: self.genres.clone(),
            landscape_poster: self.landscape_poster.clone(),

            ..MetaPreview::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_nuvio_desktop_library_json() {
        let json = r#"{"id":"tt1","type":"series","name":"Show","posterShape":"Landscape",
            "genres":["Drama"],"listKeys":["x"],"savedAtEpochMs":1700000000000,"unknown":1}"#;
        let item: LibraryItem = serde_json::from_str(json).unwrap();
        assert_eq!(item.key(), "series:tt1");
        assert_eq!(item.poster_shape, PosterShape::Landscape);
        assert_eq!(item.saved_at_epoch_ms, 1_700_000_000_000);
        assert_eq!(item.to_preview().genres, vec!["Drama"]);
        assert_eq!(item.status, None);
        assert_eq!(item.effective_status(), TrackingListStatus::PlanToWatch);
    }

    #[test]
    fn statuses_are_stored_by_their_kotlin_names() {
        let item: LibraryItem =
            serde_json::from_str(r#"{"id":"tt1","type":"series","status":"ON_HOLD","statusUpdatedAt":7}"#)
                .unwrap();
        assert_eq!(item.status, Some(TrackingListStatus::OnHold));
        assert_eq!(item.status_updated_at, 7);
        let json = serde_json::to_value(&item).unwrap();
        assert_eq!(json["status"], "ON_HOLD");
        assert_eq!(json["statusUpdatedAt"], 7);
        let unknown: LibraryItem =
            serde_json::from_str(r#"{"id":"tt1","type":"movie","status":"LATER"}"#).unwrap();
        assert_eq!(unknown.status, None);
        assert_eq!(
            TrackingListStatus::from_wire_value(Some("HOLD")),
            Some(TrackingListStatus::OnHold)
        );
    }

    #[test]
    fn local_writes_keep_or_date_the_status() {
        let saved = LibraryItem {
            id: "tt1".into(),
            saved_at_epoch_ms: 100,
            ..LibraryItem::default()
        };
        let new = saved.clone().with_local_status(None);
        assert_eq!(
            (new.status, new.status_updated_at),
            (Some(TrackingListStatus::PlanToWatch), 100)
        );
        let existing = LibraryItem {
            status: Some(TrackingListStatus::Dropped),
            status_updated_at: 50,
            ..saved.clone()
        };
        let resaved = saved.clone().with_local_status(Some(&existing));
        assert_eq!(
            (resaved.status, resaved.status_updated_at),
            (Some(TrackingListStatus::Dropped), 50)
        );
        let chosen = LibraryItem {
            status: Some(TrackingListStatus::Watching),
            ..saved.clone()
        };
        assert_eq!(chosen.with_local_status(Some(&existing)).status_updated_at, 100);
        // The server's status wins only when it is newer; a server without one keeps the local.
        let server = saved.clone().with_preserved_local_status(Some(&existing));
        assert_eq!(server.status, Some(TrackingListStatus::Dropped));
        let older = LibraryItem {
            status: Some(TrackingListStatus::Completed),
            status_updated_at: 40,
            ..saved.clone()
        };
        assert_eq!(
            existing.clone().with_newer_status_from(Some(&older)).status,
            Some(TrackingListStatus::Dropped)
        );
        let newer = LibraryItem {
            status_updated_at: 60,
            ..older
        };
        assert_eq!(
            existing.with_newer_status_from(Some(&newer)).status,
            Some(TrackingListStatus::Completed)
        );
    }
}
