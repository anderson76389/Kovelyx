//! `TmdbSettings`, `TmdbSettingsRepository` and `TmdbSettingsStorage.desktop.kt`.
//!
//! Every value is stored per profile under the upstream key (`ProfileScopedKey.of`). Booleans are
//! stored as `"true"` / `"false"`, the way the profile settings blob reads them back. The personal
//! API key is a credential: it is stored like the rest but never synced.

use serde::{Deserialize, Serialize};

pub const ENABLED_KEY: &str = "tmdb_enabled";
pub const API_KEY_KEY: &str = "tmdb_api_key";
pub const LANGUAGE_KEY: &str = "tmdb_language";
pub const USE_TRAILERS_KEY: &str = "tmdb_use_trailers";
pub const USE_ARTWORK_KEY: &str = "tmdb_use_artwork";
pub const USE_BASIC_INFO_KEY: &str = "tmdb_use_basic_info";
pub const USE_DETAILS_KEY: &str = "tmdb_use_details";
pub const USE_CREDITS_KEY: &str = "tmdb_use_credits";
pub const USE_PRODUCTIONS_KEY: &str = "tmdb_use_productions";
pub const USE_NETWORKS_KEY: &str = "tmdb_use_networks";
pub const USE_EPISODES_KEY: &str = "tmdb_use_episodes";
pub const USE_SEASON_POSTERS_KEY: &str = "tmdb_use_season_posters";
pub const USE_MORE_LIKE_THIS_KEY: &str = "tmdb_use_more_like_this";
pub const USE_COLLECTIONS_KEY: &str = "tmdb_use_collections";

/// `syncKeys`: the boolean keys of the `tmdb_settings` blob section.
pub const SYNC_BOOLEAN_KEYS: [&str; 12] = [
    ENABLED_KEY,
    USE_TRAILERS_KEY,
    USE_ARTWORK_KEY,
    USE_BASIC_INFO_KEY,
    USE_DETAILS_KEY,
    USE_CREDITS_KEY,
    USE_PRODUCTIONS_KEY,
    USE_NETWORKS_KEY,
    USE_EPISODES_KEY,
    USE_SEASON_POSTERS_KEY,
    USE_MORE_LIKE_THIS_KEY,
    USE_COLLECTIONS_KEY,
];

/// `TmdbSettings`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TmdbSettings {
    pub enabled: bool,
    pub api_key: String,
    pub language: String,
    pub use_trailers: bool,
    pub use_artwork: bool,
    pub use_basic_info: bool,
    pub use_details: bool,
    pub use_credits: bool,
    pub use_productions: bool,
    pub use_networks: bool,
    pub use_episodes: bool,
    pub use_season_posters: bool,
    pub use_more_like_this: bool,
    pub use_collections: bool,
}

impl Default for TmdbSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            api_key: String::new(),
            language: "fr".into(),
            use_trailers: true,
            use_artwork: true,
            use_basic_info: true,
            use_details: true,
            use_credits: true,
            use_productions: true,
            use_networks: true,
            use_episodes: true,
            use_season_posters: true,
            use_more_like_this: true,
            use_collections: true,
        }
    }
}

impl TmdbSettings {
    /// `loadFromDisk`: missing or unreadable values take the defaults; a stored language is
    /// normalized (and may be blank), a missing one is `"fr"`: Kovelyx is in French.
    pub fn load(get: impl Fn(&str) -> Option<String>) -> Self {
        let boolean = |key: &str, default: bool| {
            get(key)
                .and_then(|value| value.trim().parse::<bool>().ok())
                .unwrap_or(default)
        };
        Self {
            enabled: boolean(ENABLED_KEY, false),
            api_key: get(API_KEY_KEY)
                .map(|key| key.trim().to_owned())
                .unwrap_or_default(),
            language: match get(LANGUAGE_KEY) {
                Some(stored) => normalize_language(&stored),
                None => "fr".into(),
            },
            use_trailers: boolean(USE_TRAILERS_KEY, true),
            use_artwork: boolean(USE_ARTWORK_KEY, true),
            use_basic_info: boolean(USE_BASIC_INFO_KEY, true),
            use_details: boolean(USE_DETAILS_KEY, true),
            use_credits: boolean(USE_CREDITS_KEY, true),
            use_productions: boolean(USE_PRODUCTIONS_KEY, true),
            use_networks: boolean(USE_NETWORKS_KEY, true),
            use_episodes: boolean(USE_EPISODES_KEY, true),
            use_season_posters: boolean(USE_SEASON_POSTERS_KEY, true),
            use_more_like_this: boolean(USE_MORE_LIKE_THIS_KEY, true),
            use_collections: boolean(USE_COLLECTIONS_KEY, true),
        }
    }

    /// `effectiveApiKey`: the personal key, or the bundled one when it is blank.
    pub fn effective_api_key<'a>(&'a self, bundled: &'a str) -> &'a str {
        if self.api_key.trim().is_empty() {
            bundled
        } else {
            &self.api_key
        }
    }

    fn boolean(&self, key: &str) -> bool {
        match key {
            ENABLED_KEY => self.enabled,
            USE_TRAILERS_KEY => self.use_trailers,
            USE_ARTWORK_KEY => self.use_artwork,
            USE_BASIC_INFO_KEY => self.use_basic_info,
            USE_DETAILS_KEY => self.use_details,
            USE_CREDITS_KEY => self.use_credits,
            USE_PRODUCTIONS_KEY => self.use_productions,
            USE_NETWORKS_KEY => self.use_networks,
            USE_EPISODES_KEY => self.use_episodes,
            USE_SEASON_POSTERS_KEY => self.use_season_posters,
            USE_MORE_LIKE_THIS_KEY => self.use_more_like_this,
            USE_COLLECTIONS_KEY => self.use_collections,
            _ => false,
        }
    }
}

/// One or more `TmdbSettingsRepository.set*` calls from the settings page.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TmdbSettingsPatch {
    pub enabled: Option<bool>,
    pub api_key: Option<String>,
    pub language: Option<String>,
    pub use_trailers: Option<bool>,
    pub use_artwork: Option<bool>,
    pub use_basic_info: Option<bool>,
    pub use_details: Option<bool>,
    pub use_credits: Option<bool>,
    pub use_productions: Option<bool>,
    pub use_networks: Option<bool>,
    pub use_episodes: Option<bool>,
    pub use_season_posters: Option<bool>,
    pub use_more_like_this: Option<bool>,
    pub use_collections: Option<bool>,
}

/// What a patch changes: the values to store and whether the personal key changed
/// (`invalidateMetadata`).
#[derive(Debug, Default, PartialEq, Eq)]
pub struct TmdbWrites {
    pub writes: Vec<(&'static str, String)>,
    pub api_key_changed: bool,
}

impl TmdbSettingsPatch {
    /// The setters skip values equal to the current ones; the key is trimmed and the language
    /// normalized first.
    pub fn writes(&self, current: &TmdbSettings) -> TmdbWrites {
        let mut out = TmdbWrites::default();
        let booleans = [
            (ENABLED_KEY, self.enabled),
            (USE_TRAILERS_KEY, self.use_trailers),
            (USE_ARTWORK_KEY, self.use_artwork),
            (USE_BASIC_INFO_KEY, self.use_basic_info),
            (USE_DETAILS_KEY, self.use_details),
            (USE_CREDITS_KEY, self.use_credits),
            (USE_PRODUCTIONS_KEY, self.use_productions),
            (USE_NETWORKS_KEY, self.use_networks),
            (USE_EPISODES_KEY, self.use_episodes),
            (USE_SEASON_POSTERS_KEY, self.use_season_posters),
            (USE_MORE_LIKE_THIS_KEY, self.use_more_like_this),
            (USE_COLLECTIONS_KEY, self.use_collections),
        ];
        for (key, value) in booleans {
            if let Some(value) = value
                && value != current.boolean(key)
            {
                out.writes.push((key, value.to_string()));
            }
        }
        if let Some(key) = &self.api_key {
            let normalized = key.trim();
            if normalized != current.api_key {
                out.writes.push((API_KEY_KEY, normalized.to_owned()));
                out.api_key_changed = true;
            }
        }
        if let Some(language) = &self.language {
            let normalized = normalize_language(language);
            if normalized != current.language {
                out.writes.push((LANGUAGE_KEY, normalized));
            }
        }
        out
    }
}

/// `normalizeLanguage`: trimmed, `_` → `-`; blank stays blank.
pub fn normalize_language(value: &str) -> String {
    value.trim().replace('_', "-")
}

/// `normalizeTmdbLanguage`: the language sent to TMDB (`en` when blank), with the region upper
/// case and `es-419` mapped to `es-MX`.
pub fn normalize_tmdb_language(language: Option<&str>) -> String {
    let Some(raw) = language
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| value.replace('_', "-"))
    else {
        return "en".into();
    };
    let parts: Vec<&str> = raw.split('-').collect();
    let normalized = if parts.len() == 2 {
        format!("{}-{}", parts[0].to_lowercase(), parts[1].to_uppercase())
    } else {
        raw.to_lowercase()
    };
    match normalized.as_str() {
        "es-419" => "es-MX".into(),
        _ => normalized,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn load(values: &[(&str, &str)]) -> TmdbSettings {
        let map: HashMap<String, String> = values
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
            .collect();
        TmdbSettings::load(|key| map.get(key).cloned())
    }

    #[test]
    fn defaults_match_upstream() {
        let settings = load(&[]);
        assert_eq!(settings, TmdbSettings::default());
        assert!(!settings.enabled);
        assert_eq!(settings.language, "fr");
        assert!(settings.use_collections);
    }

    #[test]
    fn stored_values_are_read_and_normalized() {
        let settings = load(&[
            (ENABLED_KEY, "true"),
            (API_KEY_KEY, "  personal-key  "),
            (LANGUAGE_KEY, " pt_PT "),
            (USE_TRAILERS_KEY, "false"),
            (USE_EPISODES_KEY, "not-a-boolean"),
        ]);
        assert!(settings.enabled);
        assert_eq!(settings.api_key, "personal-key");
        assert_eq!(settings.language, "pt-PT");
        assert!(!settings.use_trailers);
        assert!(settings.use_episodes);
        assert_eq!(load(&[(LANGUAGE_KEY, "  ")]).language, "");
    }

    #[test]
    fn personal_key_overrides_the_bundled_key() {
        let mut settings = TmdbSettings::default();
        assert_eq!(settings.effective_api_key("bundled"), "bundled");
        settings.api_key = "personal-key".into();
        assert_eq!(settings.effective_api_key("bundled"), "personal-key");
    }

    #[test]
    fn patches_write_only_changed_values() {
        let current = TmdbSettings::default();
        let patch = TmdbSettingsPatch {
            enabled: Some(true),
            use_trailers: Some(true),
            api_key: Some("  key  ".into()),
            language: Some("pt_BR".into()),
            ..Default::default()
        };
        let writes = patch.writes(&current);
        assert_eq!(
            writes.writes,
            vec![
                (ENABLED_KEY, "true".to_owned()),
                (API_KEY_KEY, "key".to_owned()),
                (LANGUAGE_KEY, "pt-BR".to_owned()),
            ]
        );
        assert!(writes.api_key_changed);

        let same = TmdbSettingsPatch {
            api_key: Some(" ".into()),
            language: Some("fr".into()),
            ..Default::default()
        };
        assert_eq!(same.writes(&current), TmdbWrites::default());
    }

    #[test]
    fn tmdb_language_is_normalized_for_requests() {
        assert_eq!(normalize_tmdb_language(None), "en");
        assert_eq!(normalize_tmdb_language(Some("  ")), "en");
        assert_eq!(normalize_tmdb_language(Some("PT_br")), "pt-BR");
        assert_eq!(normalize_tmdb_language(Some("es-419")), "es-MX");
        assert_eq!(normalize_tmdb_language(Some("ML")), "ml");
    }
}
