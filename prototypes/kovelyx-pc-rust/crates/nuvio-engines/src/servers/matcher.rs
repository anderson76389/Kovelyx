//! Pure parts of `ServerMatcher.kt`: external id catalog keys, conflict checks, library
//! index lookup, verified title matches and air-date compatibility.

use chrono::Datelike;
use nuvio_trackers::tracking_media::TrackingExternalIds;

use super::models::{ServerIndexEntry, ServerTitleQuery};

pub const MAX_AIR_DATE_DRIFT_DAYS: i64 = 2;

/// `TrackingExternalIds.catalogIds()`.
pub fn catalog_ids(ids: &TrackingExternalIds) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(imdb) = ids.imdb.as_deref() {
        out.push(imdb.to_string());
    }
    if let Some(tmdb) = ids.tmdb {
        out.push(format!("tmdb:{tmdb}"));
    }
    if let Some(tvdb) = ids.tvdb.as_deref() {
        out.push(format!("tvdb:{tvdb}"));
    }
    if let Some(kitsu) = ids.kitsu {
        out.push(format!("kitsu:{kitsu}"));
    }
    if let Some(mal) = ids.mal {
        out.push(format!("mal:{mal}"));
    }
    if let Some(anilist) = ids.anilist {
        out.push(format!("anilist:{anilist}"));
    }
    if let Some(anidb) = ids.anidb {
        out.push(format!("anidb:{anidb}"));
    }
    if let Some(trakt) = ids.trakt {
        out.push(format!("trakt:{trakt}"));
    }
    if let Some(simkl) = ids.simkl {
        out.push(format!("simkl:{simkl}"));
    }
    out
}

fn catalog_id_keys(ids: &TrackingExternalIds) -> Vec<String> {
    catalog_ids(ids)
        .into_iter()
        .map(|value| value.to_ascii_lowercase())
        .collect()
}

fn id_namespace(value: &str) -> &str {
    value.split_once(':').map(|(prefix, _)| prefix).unwrap_or("imdb")
}

/// `TrackingExternalIds.conflictsWith(other)`.
pub fn conflicts_with(mine: &TrackingExternalIds, other: &TrackingExternalIds) -> bool {
    let mut by_namespace: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    for id in catalog_ids(mine) {
        let key = id.to_ascii_lowercase();
        by_namespace
            .entry(namespace_owned(&key).to_string())
            .or_insert(id);
    }
    catalog_ids(other).into_iter().any(|id| {
        let key = id.to_ascii_lowercase();
        by_namespace
            .get(namespace_owned(&key))
            .is_some_and(|existing| !existing.eq_ignore_ascii_case(&id))
    })
}

fn namespace_owned(value: &str) -> &str {
    id_namespace(value)
}

/// `LibraryIndex`: indexes external ids across one server library.
#[derive(Debug, Clone, Default)]
pub struct LibraryIndex {
    ids_by_item: std::collections::HashMap<String, TrackingExternalIds>,
    items_by_key: std::collections::HashMap<String, Vec<String>>,
}

impl LibraryIndex {
    pub fn new(entries: &[ServerIndexEntry]) -> Self {
        let mut ids_by_item = std::collections::HashMap::new();
        let mut items_by_key: std::collections::HashMap<String, Vec<String>> =
            std::collections::HashMap::new();
        for entry in entries {
            ids_by_item.insert(entry.item_id.clone(), entry.ids.clone());
            for key in catalog_id_keys(&entry.ids) {
                let bucket = items_by_key.entry(key).or_default();
                if !bucket.contains(&entry.item_id) {
                    bucket.push(entry.item_id.clone());
                }
            }
        }
        Self {
            ids_by_item,
            items_by_key,
        }
    }

    pub fn lookup(&self, ids: &TrackingExternalIds) -> Vec<String> {
        let mut seen = Vec::new();
        for key in catalog_id_keys(ids) {
            if let Some(items) = self.items_by_key.get(&key) {
                for item_id in items {
                    if !seen.contains(item_id) {
                        seen.push(item_id.clone());
                    }
                }
            }
        }
        seen.into_iter()
            .filter(|item_id| {
                self.ids_by_item
                    .get(item_id)
                    .is_none_or(|entry_ids| !conflicts_with(entry_ids, ids))
            })
            .collect()
    }
}

/// `verifiedTitleMatches`: filters provider search results by ids/year before using them.
pub fn verified_title_matches(entries: &[ServerIndexEntry], query: &ServerTitleQuery) -> Vec<String> {
    let by_item: std::collections::HashMap<&str, &ServerIndexEntry> = entries
        .iter()
        .map(|entry| (entry.item_id.as_str(), entry))
        .collect();
    LibraryIndex::new(entries)
        .lookup(&query.ids)
        .into_iter()
        .filter(|item_id| {
            let Some(entry) = by_item.get(item_id.as_str()) else {
                return false;
            };
            let imdb_match = entry.ids.imdb.is_some() && query.ids.imdb.is_some();
            imdb_match
                || query.year.is_none()
                || entry.year.is_none()
                || query.year.is_some_and(|year| {
                    entry
                        .year
                        .is_some_and(|entry_year| (year - entry_year).abs() <= 1)
                })
        })
        .collect()
}

/// `datesCompatible`: server premiere date vs catalog air date, tolerating two days of drift.
pub fn dates_compatible(catalog_date: Option<&str>, server_date: Option<&str>) -> bool {
    let Some(catalog_day) = catalog_date.and_then(epoch_day) else {
        return true;
    };
    let Some(server_day) = server_date.and_then(epoch_day) else {
        return true;
    };
    (catalog_day - server_day).abs() <= MAX_AIR_DATE_DRIFT_DAYS
}

fn epoch_day(value: &str) -> Option<i64> {
    let head = value.get(..10)?;
    let date = chrono::NaiveDate::parse_from_str(head, "%Y-%m-%d").ok()?;
    Some(date.num_days_from_ce() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::servers::models::ServerItemRef;
    use nuvio_trackers::tracking_media::parse_tracking_external_ids;

    #[test]
    fn item_ref_round_trips_opaque_ids() {
        for item_id in ["5f1c0d2e9a8b4c3d", "12345", "a:b%c", "movie/42"] {
            let reference = ServerItemRef {
                connection_id: "c1a2b3".into(),
                item_id: item_id.into(),
            };
            assert_eq!(ServerItemRef::parse(Some(&reference.encode())), Some(reference));
        }
    }

    #[test]
    fn item_ref_does_not_collide_or_parse_non_server_ids() {
        let first = ServerItemRef {
            connection_id: "c111".into(),
            item_id: "42".into(),
        }
        .encode();
        let second = ServerItemRef {
            connection_id: "c222".into(),
            item_id: "42".into(),
        }
        .encode();
        assert_ne!(first, second);
        assert_eq!(ServerItemRef::parse(Some("tt0111161")), None);
        assert_eq!(ServerItemRef::parse(Some("tmdb:550")), None);
        assert_eq!(ServerItemRef::parse(Some("srv1:")), None);
        assert_eq!(ServerItemRef::parse(Some("srv1:c1:")), None);
        assert!(!ServerItemRef::is_server_id(Some("tt0111161")));
        assert!(ServerItemRef::is_server_id(Some(&first)));
        assert!(!parse_tracking_external_ids(Some(&first)).has_any());
        let encoded = ServerItemRef {
            connection_id: "c9f".into(),
            item_id: "7".into(),
        }
        .encode();
        let parts: Vec<&str> = encoded.split(':').collect();
        assert!(parts[parts.len() - 2].parse::<i32>().is_err());
    }

    #[test]
    fn profile_device_id_scopes_secondary_profiles() {
        assert_eq!(
            crate::servers::models::profile_scoped_device_id("device-1", 1),
            "device-1"
        );
        assert_eq!(
            crate::servers::models::profile_scoped_device_id("device-1", 2),
            "device-1-p2"
        );
        assert_eq!(
            crate::servers::models::profile_scoped_device_id("device-1", 3),
            "device-1-p3"
        );
    }

    #[test]
    fn rejects_wrong_ids_and_uses_year_only_without_an_imdb_match() {
        let ids = TrackingExternalIds {
            imdb: Some("tt0078788".into()),
            tmdb: Some(28),
            ..Default::default()
        };
        let entries = vec![
            ServerIndexEntry {
                item_id: "wrong".into(),
                ids: TrackingExternalIds {
                    imdb: Some("tt999".into()),
                    tmdb: Some(28),
                    ..Default::default()
                },
                year: Some(1979),
            },
            ServerIndexEntry {
                item_id: "empty".into(),
                ids: TrackingExternalIds::default(),
                year: Some(1979),
            },
            ServerIndexEntry {
                item_id: "right".into(),
                ids: TrackingExternalIds {
                    tmdb: Some(28),
                    ..Default::default()
                },
                year: Some(1979),
            },
            ServerIndexEntry {
                item_id: "remake".into(),
                ids: TrackingExternalIds {
                    tmdb: Some(28),
                    ..Default::default()
                },
                year: Some(1985),
            },
            ServerIndexEntry {
                item_id: "imdb".into(),
                ids: ids.clone(),
                year: Some(2001),
            },
            ServerIndexEntry {
                item_id: "unknown".into(),
                ids: TrackingExternalIds {
                    tmdb: Some(28),
                    ..Default::default()
                },
                year: None,
            },
            ServerIndexEntry {
                item_id: "near".into(),
                ids: TrackingExternalIds {
                    tmdb: Some(28),
                    ..Default::default()
                },
                year: Some(1980),
            },
        ];
        let query = ServerTitleQuery {
            ids,
            name: Some("Apocalypse Now".into()),
            year: Some(1979),
            original_name: None,
        };
        let mut matches = verified_title_matches(&entries, &query);
        matches.sort();
        assert_eq!(matches, vec!["imdb", "near", "right", "unknown"]);
    }

    #[test]
    fn date_compatibility_tolerates_two_days() {
        assert!(dates_compatible(Some("2025-01-10"), Some("2025-01-12")));
        assert!(dates_compatible(Some("2025-01-10"), Some("2025-01-08")));
        assert!(!dates_compatible(Some("2025-01-10"), Some("2025-01-13")));
        assert!(dates_compatible(None, Some("2025-01-13")));
        assert!(dates_compatible(Some("bad"), Some("bad")));
    }
}
