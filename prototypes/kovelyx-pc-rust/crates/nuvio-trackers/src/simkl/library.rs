//! `SimklLibraryProjection.kt` and the rules of `SimklLibraryAdapter.kt`
//! (`SimklLibraryRepository`, `SimklTrackingLibraryProvider`, `membershipRemovalConfirmation`) at
//! `upstream/Dev` @ `3bc13a527`: the Simkl list statuses as library sections and how a title
//! moves between them.

use std::collections::BTreeSet;

use indexmap::IndexMap;
use nuvio_core::library::LibraryItem;
use nuvio_core::meta::PosterShape;

use super::models::{
    SimklAnimeIdPreference, SimklLibraryEntry, SimklListStatus, SimklMediaType, SimklSyncSnapshot,
};
use super::projections::{build_simkl_source_url, parse_simkl_utc_epoch_ms};
use crate::tracking::TrackingProviderId;
use crate::tracking_media::TrackingListStatus;

/// `SIMKL_STATUS_SELECTION_GROUP`: a title is in one status at a time.
pub const SIMKL_STATUS_SELECTION_GROUP: &str = "simkl:status";

/// `SimklLibraryStatusDefinition`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SimklLibraryStatusDefinition {
    pub status: SimklListStatus,
    pub key: &'static str,
    pub title: &'static str,
    pub tracking_status: TrackingListStatus,
    pub supported_content_types: &'static [&'static str],
    pub is_membership_destination: bool,
}

/// `simklLibraryStatusDefinitions`.
pub const SIMKL_LIBRARY_STATUS_DEFINITIONS: [SimklLibraryStatusDefinition; 5] = [
    SimklLibraryStatusDefinition {
        status: SimklListStatus::Watching,
        key: "simkl:status:watching",
        title: "Watching",
        tracking_status: TrackingListStatus::Watching,
        supported_content_types: &["series", "anime"],
        is_membership_destination: true,
    },
    SimklLibraryStatusDefinition {
        status: SimklListStatus::PlanToWatch,
        key: "simkl:status:plantowatch",
        title: "Plan to Watch",
        tracking_status: TrackingListStatus::PlanToWatch,
        supported_content_types: &["movie", "series", "anime"],
        is_membership_destination: true,
    },
    SimklLibraryStatusDefinition {
        status: SimklListStatus::OnHold,
        key: "simkl:status:hold",
        title: "On Hold",
        tracking_status: TrackingListStatus::OnHold,
        supported_content_types: &["series", "anime"],
        is_membership_destination: true,
    },
    SimklLibraryStatusDefinition {
        status: SimklListStatus::Completed,
        key: "simkl:status:completed",
        title: "Completed",
        tracking_status: TrackingListStatus::Completed,
        supported_content_types: &["movie", "series", "anime"],
        is_membership_destination: false,
    },
    SimklLibraryStatusDefinition {
        status: SimklListStatus::Dropped,
        key: "simkl:status:dropped",
        title: "Dropped",
        tracking_status: TrackingListStatus::Dropped,
        supported_content_types: &["movie", "series", "anime"],
        is_membership_destination: true,
    },
];

pub fn destinations(kind: &str) -> impl Iterator<Item = &'static SimklLibraryStatusDefinition> + '_ {
    SIMKL_LIBRARY_STATUS_DEFINITIONS.iter().filter(move |definition| {
        definition.is_membership_destination
            && definition
                .supported_content_types
                .iter()
                .any(|value| value.eq_ignore_ascii_case(kind))
    })
}

/// `simklLibraryStatusDefinition(key)`.
pub fn status_definition_for_key(key: &str) -> Option<&'static SimklLibraryStatusDefinition> {
    SIMKL_LIBRARY_STATUS_DEFINITIONS
        .iter()
        .find(|definition| definition.key == key)
}

/// `simklLibraryStatusDefinition(status)`.
pub fn status_definition_for_status(
    status: TrackingListStatus,
) -> Option<&'static SimklLibraryStatusDefinition> {
    SIMKL_LIBRARY_STATUS_DEFINITIONS
        .iter()
        .find(|definition| definition.tracking_status == status)
}

/// A non-empty status section (`LibrarySection`).
#[derive(Debug, Clone, PartialEq)]
pub struct SimklLibrarySection {
    pub key: String,
    pub title: String,
    pub items: Vec<LibraryItem>,
}

/// `SimklLibraryProjection`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SimklLibraryProjection {
    pub items: Vec<LibraryItem>,
    pub sections: Vec<SimklLibrarySection>,
}

impl SimklLibraryProjection {
    /// `findItem`: the id case-insensitively, the type when given.
    pub fn find(&self, content_id: &str, content_type: Option<&str>) -> Option<&LibraryItem> {
        self.items.iter().find(|item| {
            item.id.eq_ignore_ascii_case(content_id)
                && content_type.is_none_or(|kind| item.kind.eq_ignore_ascii_case(kind))
        })
    }

    /// `statusMembership`: every status key with whether the title is in it.
    pub fn status_membership(&self, content_id: &str, content_type: Option<&str>) -> IndexMap<String, bool> {
        let list_keys = self
            .find(content_id, content_type)
            .map(|item| item.list_keys.clone())
            .unwrap_or_default();
        SIMKL_LIBRARY_STATUS_DEFINITIONS
            .iter()
            .map(|definition| (definition.key.to_string(), list_keys.contains(definition.key)))
            .collect()
    }
}

fn library_item(
    entry: &SimklLibraryEntry,
    list_key: &str,
    last_synced_at_epoch_ms: Option<i64>,
    preference: SimklAnimeIdPreference,
) -> Option<LibraryItem> {
    let media = entry.media()?;
    let content_id = media.canonical_content_id(preference)?;
    let simkl_id = media.simkl_id_value().and_then(|value| value.parse::<i64>().ok());
    let kind = match entry.media_type {
        SimklMediaType::Movies => "movie",
        SimklMediaType::Anime if entry.anime_type.as_deref() == Some("movie") => "movie",
        SimklMediaType::Anime | SimklMediaType::Shows => "series",
    };
    Some(LibraryItem {
        name: media
            .title
            .clone()
            .filter(|title| !title.trim().is_empty())
            .unwrap_or_else(|| content_id.clone()),
        id: content_id,
        kind: kind.to_string(),
        poster: entry.resolved_poster_url(),
        release_info: media.year.map(|year| year.to_string()),
        poster_shape: PosterShape::Poster,
        list_keys: BTreeSet::from([list_key.to_string()]),
        imdb_id: media.id_value("imdb"),
        tmdb_id: media
            .id_value("tmdb")
            .and_then(|value| value.parse::<i32>().ok())
            .map(i64::from),
        media_category: (entry.media_type == SimklMediaType::Anime).then(|| "anime".to_string()),
        tracking_provider_id: Some(TrackingProviderId::Simkl.storage_id().to_string()),
        tracking_provider_item_id: simkl_id.map(|id| format!("simkl:{id}")),
        tracking_source_url: build_simkl_source_url(entry.media_type, media),
        saved_at_epoch_ms: parse_simkl_utc_epoch_ms(entry.added_to_watchlist_at.as_deref())
            .or_else(|| parse_simkl_utc_epoch_ms(entry.last_watched_at.as_deref()))
            .or(last_synced_at_epoch_ms)
            .unwrap_or(0),
        ..LibraryItem::default()
    })
}

fn distinct_newest_first(items: impl Iterator<Item = LibraryItem>) -> Vec<LibraryItem> {
    let mut seen = std::collections::HashSet::new();
    let mut distinct: Vec<LibraryItem> = items
        .filter(|item| seen.insert(format!("{}:{}", item.kind, item.id)))
        .collect();
    // `sortedByDescending` is stable.
    distinct.sort_by_key(|item| std::cmp::Reverse(item.saved_at_epoch_ms));
    distinct
}

impl SimklSyncSnapshot {
    /// `toSimklLibraryProjection`: one section per non-empty status, newest first.
    pub fn library_projection(&self, preference: SimklAnimeIdPreference) -> SimklLibraryProjection {
        let sections: Vec<SimklLibrarySection> = SIMKL_LIBRARY_STATUS_DEFINITIONS
            .iter()
            .filter_map(|definition| {
                let items = distinct_newest_first(
                    self.entries
                        .iter()
                        .filter(|entry| entry.status == Some(definition.status))
                        .filter_map(|entry| {
                            library_item(entry, definition.key, self.last_synced_at_epoch_ms, preference)
                        }),
                );
                (!items.is_empty()).then(|| SimklLibrarySection {
                    key: definition.key.to_string(),
                    title: definition.title.to_string(),
                    items,
                })
            })
            .collect();
        SimklLibraryProjection {
            items: distinct_newest_first(sections.iter().flat_map(|section| section.items.iter().cloned())),
            sections,
        }
    }

    /// Provider `contains` backed by `libraryMembershipLookup` (aliases + status rules).
    pub fn library_contains(&self, content_id: &str, content_type: Option<&str>) -> bool {
        let lookup = self.library_membership_lookup();
        let id = content_id.to_lowercase();
        match content_type {
            Some(kind) => lookup.contains(&format!("{}|{}", kind.to_lowercase(), id)),
            None => lookup.contains(&format!("movie|{id}")) || lookup.contains(&format!("series|{id}")),
        }
    }

    /// `libraryMembershipLookup`: keys `type|alias` for every active Simkl status (dropped excluded),
    /// including imdb/tmdb/tvdb/simkl/mal/anidb/anilist/kitsu aliases.
    pub fn library_membership_lookup(&self) -> std::collections::HashSet<String> {
        const ALIAS_KEYS: [&str; 8] = [
            "imdb", "tmdb", "tvdb", "simkl", "mal", "anidb", "anilist", "kitsu",
        ];
        let mut keys = std::collections::HashSet::new();
        for entry in &self.entries {
            let Some(status) = entry.status else { continue };
            if SIMKL_LIBRARY_STATUS_DEFINITIONS
                .iter()
                .all(|definition| definition.status != status)
            {
                continue;
            }
            if status == SimklListStatus::Dropped {
                continue;
            }
            let Some(media) = entry.media() else { continue };
            let kind = match entry.media_type {
                SimklMediaType::Movies => "movie",
                SimklMediaType::Anime if entry.anime_type.as_deref() == Some("movie") => "movie",
                SimklMediaType::Anime | SimklMediaType::Shows => "series",
            };
            for alias in ALIAS_KEYS {
                if let Some(value) = media.id_value(alias) {
                    keys.insert(format!("{kind}|{}", value.to_lowercase()));
                }
            }
            if let Some(stable) = media.simkl_id_value() {
                keys.insert(format!("{kind}|simkl:{stable}").to_lowercase());
            }
        }
        keys
    }

    /// `membershipRemovalConfirmation`: leaving every status removes the title from Simkl, which
    /// also clears its watched history and rating (nothing to lose for an untouched Plan to
    /// Watch entry).
    pub fn membership_removal_needs_confirmation(
        &self,
        content_id: &str,
        preference: SimklAnimeIdPreference,
    ) -> bool {
        self.entries
            .iter()
            .find(|entry| {
                entry
                    .media()
                    .and_then(|media| media.canonical_content_id(preference))
                    .is_some_and(|id| id.eq_ignore_ascii_case(content_id))
            })
            .is_some_and(|entry| {
                !(entry.status == Some(SimklListStatus::PlanToWatch)
                    && entry.last_watched_at.is_none()
                    && entry.user_rating.is_none()
                    && entry
                        .seasons
                        .iter()
                        .all(|season| season.episodes.iter().all(|episode| episode.watched_at.is_none())))
            })
    }
}

/// `toggledDefaultMembership`: everything off; Plan to Watch on when nothing was selected.
pub fn toggled_default_membership(current: &IndexMap<String, bool>) -> IndexMap<String, bool> {
    let mut next: IndexMap<String, bool> = current.keys().map(|key| (key.clone(), false)).collect();
    if !current.values().any(|selected| *selected) {
        let plan_to_watch = SIMKL_LIBRARY_STATUS_DEFINITIONS
            .iter()
            .find(|definition| definition.status == SimklListStatus::PlanToWatch)
            .expect("plan to watch status");
        next.insert(plan_to_watch.key.to_string(), true);
    }
    next
}

/// The change `applyStatusMembership` makes: the status to move to, or the removal of the
/// current one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SimklStatusChange {
    MoveTo(&'static SimklLibraryStatusDefinition),
    Remove,
}

/// `applyStatusMembership`'s checks: at most one status, a status that supports the type, and
/// nothing to do when the status does not change.
pub fn status_change(
    projection: &SimklLibraryProjection,
    item: &LibraryItem,
    desired_membership: &IndexMap<String, bool>,
) -> Result<Option<SimklStatusChange>, String> {
    let desired: Vec<&'static SimklLibraryStatusDefinition> = SIMKL_LIBRARY_STATUS_DEFINITIONS
        .iter()
        .filter(|definition| desired_membership.get(definition.key) == Some(&true))
        .collect();
    if desired.len() > 1 {
        return Err("A Simkl item can have only one list status".into());
    }
    let desired_status = desired.first().copied();
    if let Some(status) = desired_status
        && !status
            .supported_content_types
            .iter()
            .any(|supported| supported.eq_ignore_ascii_case(&item.kind))
    {
        return Err(format!("{} does not support {}", status.title, item.kind));
    }
    let current_status = projection.find(&item.id, Some(&item.kind)).and_then(|found| {
        found
            .list_keys
            .iter()
            .find_map(|key| status_definition_for_key(key))
    });
    if desired_status == current_status {
        return Ok(None);
    }
    Ok(match (desired_status, current_status) {
        (Some(status), _) => Some(SimklStatusChange::MoveTo(status)),
        (None, Some(_)) => Some(SimklStatusChange::Remove),
        (None, None) => None,
    })
}

impl SimklLibraryProjection {
    /// Diagnostics only: entry count and approximate bytes of the library projection.
    pub fn memory_stats(&self) -> (usize, usize) {
        let entries = self.items.len()
            + self
                .sections
                .iter()
                .map(|section| section.items.len())
                .sum::<usize>();
        let bytes = serde_json::to_vec(&self.items)
            .map(|value| value.len())
            .unwrap_or(0)
            + self
                .sections
                .iter()
                .map(|section| {
                    section.key.len()
                        + section.title.len()
                        + serde_json::to_vec(&section.items)
                            .map(|value| value.len())
                            .unwrap_or(0)
                })
                .sum::<usize>();
        (entries, bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::simkl::models::{SimklEpisode, SimklMedia, SimklSeason};
    use serde_json::json;

    const PREF: SimklAnimeIdPreference = SimklAnimeIdPreference::Imdb;

    fn movie_media() -> SimklMedia {
        SimklMedia {
            title: Some("Sample Film".into()),
            year: Some(2010),
            ids: json!({"simkl": 472214, "imdb": "tt1375666"})
                .as_object()
                .unwrap()
                .iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect(),
            ..SimklMedia::default()
        }
    }

    fn movie_entry(status: SimklListStatus, added: Option<&str>) -> SimklLibraryEntry {
        SimklLibraryEntry {
            media_type: SimklMediaType::Movies,
            status: Some(status),
            added_to_watchlist_at: added.map(str::to_string),
            local_poster_url: Some("https://catalog.example/poster.webp".into()),
            movie: Some(movie_media()),
            ..SimklLibraryEntry::default()
        }
    }

    #[test]
    fn projection_has_one_section_per_non_empty_status() {
        let snapshot = SimklSyncSnapshot {
            entries: vec![movie_entry(
                SimklListStatus::PlanToWatch,
                Some("2023-11-14T22:13:20Z"),
            )],
            ..SimklSyncSnapshot::default()
        };
        let projection = snapshot.library_projection(PREF);
        assert_eq!(projection.sections.len(), 1);
        assert_eq!(projection.sections[0].key, "simkl:status:plantowatch");
        let item = &projection.items[0];
        assert_eq!(item.id, "tt1375666");
        assert_eq!(item.kind, "movie");
        assert_eq!(
            item.list_keys,
            BTreeSet::from(["simkl:status:plantowatch".to_string()])
        );
        assert_eq!(
            item.poster.as_deref(),
            Some("https://catalog.example/poster.webp")
        );
        assert_eq!(item.saved_at_epoch_ms, 1_700_000_000_000);
        assert_eq!(item.tracking_provider_item_id.as_deref(), Some("simkl:472214"));
    }

    #[test]
    fn membership_and_default_toggle() {
        let snapshot = SimklSyncSnapshot {
            entries: vec![movie_entry(SimklListStatus::Completed, None)],
            ..SimklSyncSnapshot::default()
        };
        let projection = snapshot.library_projection(PREF);
        let membership = projection.status_membership("TT1375666", Some("movie"));
        assert_eq!(membership.get("simkl:status:completed"), Some(&true));
        let toggled = toggled_default_membership(&membership);
        assert!(toggled.values().all(|selected| !selected));

        let empty = SimklLibraryProjection::default().status_membership("tt1", None);
        let toggled = toggled_default_membership(&empty);
        assert_eq!(toggled.get("simkl:status:plantowatch"), Some(&true));
    }

    #[test]
    fn picker_filters_destinations_by_media_type() {
        let labels = |kind: &str| destinations(kind).map(|status| status.title).collect::<Vec<_>>();
        assert_eq!(labels("movie"), ["Plan to Watch", "Dropped"]);
        assert_eq!(
            labels("series"),
            ["Watching", "Plan to Watch", "On Hold", "Dropped"]
        );
        assert_eq!(labels("ANIME"), labels("series"));
        assert!(labels("other").is_empty());
    }

    #[test]
    fn status_change_rules() {
        let item = LibraryItem {
            id: "tt1375666".into(),
            kind: "movie".into(),
            ..LibraryItem::default()
        };
        let snapshot = SimklSyncSnapshot {
            entries: vec![movie_entry(SimklListStatus::PlanToWatch, None)],
            ..SimklSyncSnapshot::default()
        };
        let projection = snapshot.library_projection(PREF);
        let mut desired = projection.status_membership(&item.id, Some(&item.kind));
        assert_eq!(status_change(&projection, &item, &desired), Ok(None));
        desired.insert("simkl:status:watching".into(), true);
        assert!(status_change(&projection, &item, &desired).is_err());
        desired.insert("simkl:status:plantowatch".into(), false);
        assert!(
            status_change(&projection, &item, &desired)
                .unwrap_err()
                .contains("does not support")
        );
        let none: IndexMap<String, bool> = desired.keys().map(|key| (key.clone(), false)).collect();
        assert_eq!(
            status_change(&projection, &item, &none),
            Ok(Some(SimklStatusChange::Remove))
        );
    }

    #[test]
    fn removal_confirmation_only_when_history_or_rating_would_be_lost() {
        let untouched = SimklSyncSnapshot {
            entries: vec![movie_entry(SimklListStatus::PlanToWatch, None)],
            ..SimklSyncSnapshot::default()
        };
        assert!(!untouched.membership_removal_needs_confirmation("tt1375666", PREF));
        let watched = SimklSyncSnapshot {
            entries: vec![SimklLibraryEntry {
                seasons: vec![SimklSeason {
                    number: Some(1),
                    episodes: vec![SimklEpisode {
                        number: Some(1),
                        watched_at: Some("2023-11-14T22:13:20Z".into()),
                        ..SimklEpisode::default()
                    }],
                }],
                ..movie_entry(SimklListStatus::PlanToWatch, None)
            }],
            ..SimklSyncSnapshot::default()
        };
        assert!(watched.membership_removal_needs_confirmation("tt1375666", PREF));
        let completed = SimklSyncSnapshot {
            entries: vec![movie_entry(SimklListStatus::Completed, None)],
            ..SimklSyncSnapshot::default()
        };
        assert!(completed.membership_removal_needs_confirmation("tt1375666", PREF));
    }

    #[test]
    fn contains_resolves_alias_only_posters_and_excludes_dropped() {
        let mut media = movie_media();
        media.ids.insert("tmdb".into(), json!(27205));
        let mut dropped = movie_entry(SimklListStatus::Dropped, None);
        if let Some(m) = dropped.movie.as_mut() {
            m.ids.insert("imdb".into(), json!("tt9999999"));
        }
        let snapshot = SimklSyncSnapshot {
            entries: vec![
                SimklLibraryEntry {
                    media_type: SimklMediaType::Movies,
                    status: Some(SimklListStatus::Completed),
                    movie: Some(media),
                    ..SimklLibraryEntry::default()
                },
                dropped,
            ],
            ..SimklSyncSnapshot::default()
        };
        assert!(snapshot.library_contains("tt1375666", Some("movie")));
        assert!(snapshot.library_contains("27205", Some("movie")));
        assert!(!snapshot.library_contains("tt9999999", Some("movie")));
    }

    #[test]
    fn library_membership_lookup_includes_aliases_and_excludes_dropped() {
        let mut media = movie_media();
        media.ids.insert("tmdb".into(), json!(27205));
        media.ids.insert("tvdb".into(), json!(12345));
        media.ids.insert("mal".into(), json!(99));
        let mut dropped = movie_entry(SimklListStatus::Dropped, None);
        if let Some(m) = dropped.movie.as_mut() {
            m.ids.insert("imdb".into(), json!("tt9999999"));
        }
        let snapshot = SimklSyncSnapshot {
            entries: vec![
                SimklLibraryEntry {
                    media_type: SimklMediaType::Movies,
                    status: Some(SimklListStatus::Completed),
                    movie: Some(media),
                    ..SimklLibraryEntry::default()
                },
                dropped,
            ],
            ..SimklSyncSnapshot::default()
        };
        let lookup = snapshot.library_membership_lookup();
        for key in [
            "movie|tt1375666",
            "movie|27205",
            "movie|12345",
            "movie|472214",
            "movie|simkl:472214",
            "movie|99",
        ] {
            assert!(lookup.contains(key), "missing {key}");
        }
        assert!(!lookup.contains("movie|tt9999999"));
    }
}
