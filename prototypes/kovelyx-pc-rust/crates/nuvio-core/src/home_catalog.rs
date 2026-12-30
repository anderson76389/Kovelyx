//! Home catalog settings (`HomeCatalogSettingsRepository.kt` payload).
//!
//! The Compose repository persists one JSON payload under
//! `nuvio_home_catalog_settings` → `home_catalog_settings_<profile>`:
//! `heroEnabled`, `showCatalogType`, `hideUnreleasedContent`, `followAddonsOrder` and one
//! preference per catalog key (`<manifest id>:<type>:<catalog id>`).

use serde::{Deserialize, Serialize};

/// At most two catalogs feed the hero carousel.
pub const HERO_SOURCE_SELECTION_LIMIT: usize = 2;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct HomeCatalogPreference {
    pub key: String,
    pub custom_title: String,
    pub enabled: bool,
    pub hero_source_enabled: bool,
    pub order: i32,
}

impl Default for HomeCatalogPreference {
    fn default() -> Self {
        Self {
            key: String::new(),
            custom_title: String::new(),
            enabled: true,
            hero_source_enabled: true,
            order: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct HomeCatalogSettings {
    pub hero_enabled: bool,
    pub show_catalog_type: bool,
    pub hide_unreleased_content: bool,
    pub follow_addons_order: bool,
    pub items: Vec<HomeCatalogPreference>,
}

impl Default for HomeCatalogSettings {
    fn default() -> Self {
        Self {
            hero_enabled: true,
            show_catalog_type: true,
            hide_unreleased_content: false,
            follow_addons_order: false,
            items: Vec::new(),
        }
    }
}

impl HomeCatalogSettings {
    /// `HomeCatalogSettingsRepository.normalizePreferences`: unique keys, enabled items with a
    /// disabled hero source, and at most two hero sources (the first by order).
    pub fn normalized(mut self) -> Self {
        let mut unique: Vec<HomeCatalogPreference> = Vec::new();
        for item in self.items.drain(..) {
            if item.key.trim().is_empty() {
                continue;
            }
            if let Some(existing) = unique.iter_mut().find(|existing| existing.key == item.key) {
                *existing = item;
            } else {
                unique.push(item);
            }
        }
        unique.sort_by_key(|item| item.order);
        let mut hero_sources = 0;
        for item in &mut unique {
            if item.key.starts_with("collection_") {
                item.hero_source_enabled = false;
            }
            if item.hero_source_enabled {
                hero_sources += 1;
                if hero_sources > HERO_SOURCE_SELECTION_LIMIT {
                    item.hero_source_enabled = false;
                }
            }
        }
        self.items = unique;
        self
    }

    /// Decodes the stored payload; blank/malformed JSON falls back to the upstream defaults.
    pub fn decode(payload: Option<&str>) -> Self {
        let Some(payload) = payload.map(str::trim).filter(|payload| !payload.is_empty()) else {
            return Self::default();
        };
        serde_json::from_str::<Self>(payload)
            .map(Self::normalized)
            .unwrap_or_default()
    }

    pub fn encode(&self) -> String {
        serde_json::to_string(&self.clone().normalized()).unwrap_or_else(|_| "{}".to_string())
    }
}

/// `SyncCatalogItem` (`HomeCatalogSettingsSyncService.kt`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SyncCatalogItem {
    pub addon_id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub catalog_id: String,
    pub enabled: bool,
    pub order: i32,
    pub custom_title: String,
    pub is_collection: bool,
    pub collection_id: String,
    pub key: String,
}

impl Default for SyncCatalogItem {
    fn default() -> Self {
        Self {
            addon_id: String::new(),
            kind: String::new(),
            catalog_id: String::new(),
            enabled: true,
            order: 0,
            custom_title: String::new(),
            is_collection: false,
            collection_id: String::new(),
            key: String::new(),
        }
    }
}

impl SyncCatalogItem {
    /// `SyncCatalogItem.preferenceKey`.
    pub fn preference_key(&self) -> String {
        if !self.key.trim().is_empty() {
            return self.key.clone();
        }
        if self.is_collection {
            format!("collection_{}", self.collection_id)
        } else {
            format!("{}:{}:{}", self.addon_id, self.kind, self.catalog_id)
        }
    }
}

/// `SyncHomeCatalogPayload`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SyncHomeCatalogPayload {
    pub show_catalog_type: bool,
    pub hide_unreleased_content: bool,
    pub items: Vec<SyncCatalogItem>,
}

impl Default for SyncHomeCatalogPayload {
    fn default() -> Self {
        Self {
            show_catalog_type: true,
            hide_unreleased_content: false,
            items: Vec::new(),
        }
    }
}

/// A Home catalog the enabled addons offer (`HomeCatalogDefinition`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HomeCatalogDefinition {
    pub addon_id: String,
    pub kind: String,
    pub catalog_id: String,
}

impl HomeCatalogDefinition {
    pub fn key(&self) -> String {
        format!("{}:{}:{}", self.addon_id, self.kind, self.catalog_id)
    }
}

impl HomeCatalogSettings {
    /// `HomeCatalogSettingsRepository.exportToSyncPayload`. Keys of known catalogs export their
    /// definition's parts; others split as `addon:type:catalog`.
    pub fn to_sync_payload(&self, definitions: &[HomeCatalogDefinition]) -> SyncHomeCatalogPayload {
        let mut preferences = self.clone().normalized().items;
        preferences.sort_by_key(|item| item.order);
        let items = preferences
            .into_iter()
            // Server rows are device-local (`ServerCatalog.isServerKey`); never export them.
            .filter(|preference| !preference.key.starts_with("server:"))
            .map(|preference| {
                if preference.key.starts_with("collection_") {
                    return SyncCatalogItem {
                        enabled: preference.enabled,
                        order: preference.order,
                        custom_title: preference.custom_title,
                        is_collection: true,
                        collection_id: preference.key.trim_start_matches("collection_").to_owned(),
                        key: preference.key,
                        ..SyncCatalogItem::default()
                    };
                }
                let (addon_id, kind, catalog_id) = match definitions
                    .iter()
                    .find(|definition| definition.key() == preference.key)
                {
                    Some(definition) => (
                        definition.addon_id.clone(),
                        definition.kind.clone(),
                        definition.catalog_id.clone(),
                    ),
                    None => {
                        let mut parts = preference.key.splitn(3, ':');
                        (
                            parts.next().unwrap_or_default().to_owned(),
                            parts.next().unwrap_or_default().to_owned(),
                            parts.next().unwrap_or_default().to_owned(),
                        )
                    }
                };
                SyncCatalogItem {
                    addon_id,
                    kind,
                    catalog_id,
                    enabled: preference.enabled,
                    order: preference.order,
                    custom_title: preference.custom_title,
                    is_collection: false,
                    collection_id: String::new(),
                    key: preference.key,
                }
            })
            .collect();
        SyncHomeCatalogPayload {
            show_catalog_type: self.show_catalog_type,
            hide_unreleased_content: self.hide_unreleased_content,
            items,
        }
    }

    /// `HomeCatalogSettingsRepository.applyFromRemote`: the remote flags win; with remote items,
    /// they replace the matching preferences (keeping each local hero choice) and the local
    /// ones the remote lacks survive only when their catalog is still offered or their key
    /// needs an explicit sync key.
    pub fn apply_sync_payload(mut self, payload: &SyncHomeCatalogPayload, known_keys: &[String]) -> Self {
        self.show_catalog_type = payload.show_catalog_type;
        self.hide_unreleased_content = payload.hide_unreleased_content;
        if payload.items.is_empty() {
            return self.normalized();
        }
        let remote: Vec<HomeCatalogPreference> = payload
            .items
            .iter()
            .map(|item| {
                let key = item.preference_key();
                let hero = self
                    .items
                    .iter()
                    .find(|existing| existing.key == key)
                    .is_none_or(|existing| existing.hero_source_enabled);
                HomeCatalogPreference {
                    key,
                    custom_title: item.custom_title.clone(),
                    enabled: item.enabled,
                    hero_source_enabled: hero,
                    order: item.order,
                }
            })
            .collect();
        let preserved: Vec<HomeCatalogPreference> = self
            .items
            .iter()
            .filter(|local| {
                !remote.iter().any(|item| item.key == local.key)
                    && (known_keys.contains(&local.key)
                        || (!local.key.starts_with("collection_") && local.key.matches(':').count() > 2))
            })
            .cloned()
            .collect();
        self.items = preserved.into_iter().chain(remote).collect();
        self.normalized()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kotlin_payload_round_trips_and_normalizes() {
        let payload = r##"{
            "heroEnabled": false,
            "showCatalogType": true,
            "hideUnreleasedContent": true,
            "followAddonsOrder": true,
            "items": [
                {"key": "a:movie:p1", "customTitle": "Picks", "enabled": true, "heroSourceEnabled": true, "order": 2},
                {"key": "b:series:p2", "enabled": false, "heroSourceEnabled": true, "order": 1},
                {"key": "c:movie:p3", "heroSourceEnabled": true, "order": 0},
                {"key": "d:movie:p4", "heroSourceEnabled": true, "order": 3},
                {"key": "", "order": 9}
            ]
        }"##;
        let settings = HomeCatalogSettings::decode(Some(payload));
        assert!(!settings.hero_enabled);
        assert!(settings.hide_unreleased_content);
        assert!(settings.follow_addons_order);
        assert_eq!(settings.items.len(), 4);
        // Sorted by order and the blank key is gone.
        assert_eq!(settings.items[0].key, "c:movie:p3");
        assert_eq!(settings.items[1].key, "b:series:p2");
        // Disabling a catalog keeps its hero choice; the limit still counts it by order.
        assert!(settings.items[1].hero_source_enabled);
        // Only two sources survive, by order (c and b; a and d are over the limit).
        assert_eq!(
            settings
                .items
                .iter()
                .filter(|item| item.hero_source_enabled)
                .count(),
            HERO_SOURCE_SELECTION_LIMIT
        );
        assert!(
            settings
                .items
                .iter()
                .find(|item| item.key == "a:movie:p1")
                .is_some_and(|item| !item.hero_source_enabled)
        );
        assert!(
            settings
                .items
                .iter()
                .find(|item| item.key == "d:movie:p4")
                .is_some_and(|item| !item.hero_source_enabled)
        );
        // The encoded payload uses the Kotlin field names and can be read back.
        let encoded = settings.encode();
        assert!(encoded.contains("\"heroEnabled\":false"), "{encoded}");
        assert!(encoded.contains("\"heroSourceEnabled\""), "{encoded}");
        assert_eq!(HomeCatalogSettings::decode(Some(&encoded)), settings);
        assert_eq!(
            HomeCatalogSettings::decode(Some("not json")),
            HomeCatalogSettings::default()
        );
    }

    #[test]
    fn defaults_match_the_repository() {
        let settings = HomeCatalogSettings::default();
        assert!(settings.hero_enabled);
        assert!(settings.show_catalog_type);
        assert!(!settings.hide_unreleased_content);
        assert!(!settings.follow_addons_order);
        assert!(settings.items.is_empty());
    }

    #[test]
    fn sync_payload_exports_definitions_and_applies_remote_order() {
        let local = HomeCatalogSettings {
            items: vec![
                HomeCatalogPreference {
                    key: "org.a:movie:top".into(),
                    order: 1,
                    hero_source_enabled: false,
                    ..Default::default()
                },
                HomeCatalogPreference {
                    key: "org.b:series:new:x".into(),
                    order: 0,
                    ..Default::default()
                },
                HomeCatalogPreference {
                    key: "gone:movie:old".into(),
                    order: 2,
                    ..Default::default()
                },
                HomeCatalogPreference {
                    key: "collection_42".into(),
                    order: 3,
                    ..Default::default()
                },
            ],
            ..HomeCatalogSettings::default()
        };
        let definitions = [HomeCatalogDefinition {
            addon_id: "org.b".into(),
            kind: "series".into(),
            catalog_id: "new:x".into(),
        }];
        let payload = local.to_sync_payload(&definitions);
        let json = serde_json::to_value(&payload).unwrap();
        assert_eq!(json["items"][0]["catalog_id"], "new:x");
        assert_eq!(json["items"][0]["type"], "series");
        assert_eq!(json["items"][3]["is_collection"], true);
        assert_eq!(json["items"][3]["collection_id"], "42");

        let remote = SyncHomeCatalogPayload {
            show_catalog_type: false,
            hide_unreleased_content: true,
            items: vec![
                SyncCatalogItem {
                    addon_id: "org.a".into(),
                    kind: "movie".into(),
                    catalog_id: "top".into(),
                    order: 0,
                    ..Default::default()
                },
                SyncCatalogItem {
                    key: "org.c:movie:new".into(),
                    order: 1,
                    enabled: false,
                    ..Default::default()
                },
            ],
        };
        let known = vec!["org.a:movie:top".to_owned(), "org.b:series:new:x".to_owned()];
        let applied = local.clone().apply_sync_payload(&remote, &known);
        assert!(!applied.show_catalog_type && applied.hide_unreleased_content);
        let keys: Vec<&str> = applied.items.iter().map(|item| item.key.as_str()).collect();
        // The remote items, the still-offered local catalog; the unknown one is dropped.
        assert!(keys.contains(&"org.a:movie:top") && keys.contains(&"org.c:movie:new"));
        assert!(keys.contains(&"org.b:series:new:x"));
        assert!(!keys.contains(&"gone:movie:old") && !keys.contains(&"collection_42"));
        // The local hero choice survives the remote replacement.
        let top = applied
            .items
            .iter()
            .find(|item| item.key == "org.a:movie:top")
            .unwrap();
        assert!(!top.hero_source_enabled);
        // Empty remote items only update the flags.
        let flags = local
            .clone()
            .apply_sync_payload(&SyncHomeCatalogPayload::default(), &known);
        assert_eq!(flags.items.len(), 4);
    }

    #[test]
    fn collection_preferences_never_count_as_hero_sources() {
        let settings = HomeCatalogSettings {
            items: vec![
                HomeCatalogPreference {
                    key: "collection_1".to_owned(),
                    hero_source_enabled: true,
                    order: 0,
                    ..HomeCatalogPreference::default()
                },
                HomeCatalogPreference {
                    key: "a:movie:b".to_owned(),
                    hero_source_enabled: true,
                    order: 1,
                    ..HomeCatalogPreference::default()
                },
                HomeCatalogPreference {
                    key: "c:movie:d".to_owned(),
                    hero_source_enabled: true,
                    order: 2,
                    ..HomeCatalogPreference::default()
                },
                HomeCatalogPreference {
                    key: "e:movie:f".to_owned(),
                    hero_source_enabled: true,
                    order: 3,
                    ..HomeCatalogPreference::default()
                },
            ],
            ..HomeCatalogSettings::default()
        };
        let normalized = settings.normalized();
        let collection = normalized
            .items
            .iter()
            .find(|item| item.key == "collection_1")
            .unwrap();
        assert!(!collection.hero_source_enabled);
        let heroes: Vec<&str> = normalized
            .items
            .iter()
            .filter(|item| item.hero_source_enabled)
            .map(|item| item.key.as_str())
            .collect();
        assert_eq!(heroes, vec!["a:movie:b", "c:movie:d"]);
    }

    #[test]
    fn server_rows_are_not_exported_and_survive_remote_sync() {
        let local = HomeCatalogSettings {
            items: vec![
                HomeCatalogPreference {
                    key: "server:c1:10".into(),
                    order: 0,
                    ..Default::default()
                },
                HomeCatalogPreference {
                    key: "server:c1:resume".into(),
                    order: 1,
                    ..Default::default()
                },
                HomeCatalogPreference {
                    key: "org.a:movie:top".into(),
                    order: 2,
                    ..Default::default()
                },
            ],
            ..HomeCatalogSettings::default()
        };
        let payload = local.to_sync_payload(&[]);
        let keys: Vec<String> = payload.items.iter().map(|item| item.preference_key()).collect();
        assert_eq!(keys, vec!["org.a:movie:top".to_string()]);

        let remote = SyncHomeCatalogPayload {
            show_catalog_type: false,
            hide_unreleased_content: true,
            items: vec![SyncCatalogItem {
                addon_id: "org.a".into(),
                kind: "movie".into(),
                catalog_id: "top".into(),
                order: 0,
                ..Default::default()
            }],
        };
        let applied = local.apply_sync_payload(
            &remote,
            &["server:c1:10".to_owned(), "server:c1:resume".to_owned()],
        );
        let applied_keys: Vec<&str> = applied.items.iter().map(|item| item.key.as_str()).collect();
        assert!(applied_keys.contains(&"server:c1:10"));
        assert!(applied_keys.contains(&"server:c1:resume"));
        assert!(applied_keys.contains(&"org.a:movie:top"));
    }
}
