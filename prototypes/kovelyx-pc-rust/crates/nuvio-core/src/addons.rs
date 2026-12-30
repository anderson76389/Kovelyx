//! Stremio addon models (`AddonModels.kt`).

use serde::{Deserialize, Serialize};

pub const ADDON_PLAYER_RESOURCE: &str = "player";
pub const ADDON_LIBRARY_RESOURCE: &str = "library";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddonManifest {
    pub id: String,
    pub name: String,
    pub description: String,
    pub version: String,
    pub logo_url: Option<String>,
    pub resources: Vec<AddonResource>,
    pub types: Vec<String>,
    pub id_prefixes: Vec<String>,
    pub catalogs: Vec<AddonCatalog>,
    pub behavior_hints: AddonBehaviorHints,
    pub transport_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddonResource {
    pub name: String,
    pub types: Vec<String>,
    pub id_prefixes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddonCatalog {
    #[serde(rename = "type")]
    pub kind: String,
    pub id: String,
    pub name: String,
    pub extra: Vec<AddonExtraProperty>,
    /// Short-form `extraRequired` names from the manifest.
    #[serde(default)]
    pub extra_required: Vec<String>,
    /// The manifest's `showInHome` flag, or `None` when the catalog doesn't declare one.
    #[serde(default)]
    pub show_in_home: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddonExtraProperty {
    pub name: String,
    pub is_required: bool,
    pub options: Vec<String>,
    pub options_limit: Option<u32>,
    /// The manifest's `default` value for this extra, if any.
    #[serde(default)]
    pub default_value: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddonBehaviorHints {
    pub configurable: bool,
    pub configuration_required: bool,
    pub adult: bool,
    pub p2p: bool,
}

impl AddonManifest {
    /// `supportsResource(name, type, id)`.
    pub fn supports_resource(&self, name: &str, kind: &str, id: &str) -> bool {
        self.resources.iter().any(|resource| {
            resource.name == name
                && resource.types.iter().any(|t| t == kind)
                && (resource.id_prefixes.is_empty()
                    || resource
                        .id_prefixes
                        .iter()
                        .any(|prefix| id.starts_with(prefix.as_str())))
        })
    }

    /// Tracking addons (player/library resources) need explicit consent before install.
    pub fn is_tracking_addon(&self) -> bool {
        self.resources
            .iter()
            .any(|r| r.name == ADDON_PLAYER_RESOURCE || r.name == ADDON_LIBRARY_RESOURCE)
    }
}

impl AddonCatalog {
    pub fn extra(&self, name: &str) -> Option<&AddonExtraProperty> {
        self.extra.iter().find(|extra| extra.name == name)
    }

    /// `requiredExtraNames` (`AddonCatalogRequirements.kt`): the catalog's required extras, from
    /// both `extra[].isRequired` and `extraRequired`.
    pub fn required_extra_names(&self) -> Vec<&str> {
        self.extra
            .iter()
            .filter(|extra| extra.is_required)
            .map(|extra| extra.name.as_str())
            .chain(self.extra_required.iter().map(String::as_str))
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .collect()
    }

    /// `requiresExtra`: in either the full or the short manifest form.
    pub fn requires_extra(&self, name: &str) -> bool {
        self.required_extra_names()
            .iter()
            .any(|required| required.eq_ignore_ascii_case(name))
    }

    /// `isSearchOnlyCatalog`: it requires a `search` extra.
    pub fn is_search_only(&self) -> bool {
        self.requires_extra("search")
    }

    /// `requiredGenreDefault`: the manifest `default` of the required `genre`, so the catalog can
    /// be requested without the user picking one.
    pub fn required_genre_default(&self) -> Option<String> {
        if !self.requires_extra("genre") {
            return None;
        }
        let with_default: Vec<&AddonExtraProperty> = self
            .extra
            .iter()
            .filter(|extra| {
                extra.name.trim().eq_ignore_ascii_case("genre")
                    && extra
                        .default_value
                        .as_deref()
                        .is_some_and(|value| !value.trim().is_empty())
            })
            .collect();
        with_default
            .iter()
            .find(|extra| extra.is_required)
            .or_else(|| with_default.first())
            .and_then(|extra| extra.default_value.as_deref())
            .map(|value| value.trim().to_owned())
    }

    /// `canBeRequestedWith`: a request that sends only `genre` satisfies every required extra.
    pub fn can_be_requested_with(&self, genre: Option<&str>) -> bool {
        self.required_extra_names().iter().all(|name| {
            name.eq_ignore_ascii_case("genre") && genre.is_some_and(|genre| !genre.trim().is_empty())
        })
    }

    /// `shouldShowOnHome` (`HomeCatalogEligibility.kt`): search-only catalogs never; an explicit
    /// `showInHome` is honoured; otherwise only catalogs Home can request without user input.
    pub fn shows_on_home(&self) -> bool {
        if self.is_search_only() {
            return false;
        }
        self.show_in_home
            .unwrap_or_else(|| self.can_be_requested_with(self.required_genre_default().as_deref()))
    }

    pub fn supports_extra(&self, name: &str) -> bool {
        self.extra(name).is_some()
    }
}

/// An installed addon (`ManagedAddon`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManagedAddon {
    pub manifest_url: String,
    pub manifest: Option<AddonManifest>,
    pub user_set_name: Option<String>,
    pub enabled: bool,
    pub is_refreshing: bool,
    pub error_message: Option<String>,
}

impl ManagedAddon {
    pub fn pending(manifest_url: impl Into<String>, enabled: bool) -> Self {
        Self {
            manifest_url: manifest_url.into(),
            manifest: None,
            user_set_name: None,
            enabled,
            is_refreshing: false,
            error_message: None,
        }
    }

    pub fn is_active(&self) -> bool {
        self.enabled && self.manifest.is_some()
    }

    /// `displayTitle`: user name, then manifest name, then the last URL path segment.
    pub fn display_title(&self) -> String {
        let manifest_name = self.manifest.as_ref().map(|m| m.name.as_str());
        if let Some(name) = self
            .user_set_name
            .as_deref()
            .filter(|name| !name.trim().is_empty() && Some(*name) != manifest_name)
        {
            return name.to_string();
        }
        if let Some(name) = manifest_name {
            return name.to_string();
        }
        let path = self.manifest_url.split('?').next().unwrap_or_default();
        match path.rsplit('/').next() {
            Some(last) if !last.is_empty() => last.to_string(),
            _ => "Addon".to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest() -> AddonManifest {
        AddonManifest {
            id: "org.example".into(),
            name: "Example".into(),
            description: String::new(),
            version: "1.0.0".into(),
            logo_url: None,
            resources: vec![
                AddonResource {
                    name: "meta".into(),
                    types: vec!["movie".into(), "series".into()],
                    id_prefixes: vec!["tt".into()],
                },
                AddonResource {
                    name: "stream".into(),
                    types: vec!["movie".into()],
                    id_prefixes: Vec::new(),
                },
            ],
            types: vec!["movie".into(), "series".into()],
            id_prefixes: vec!["tt".into()],
            catalogs: Vec::new(),
            behavior_hints: AddonBehaviorHints::default(),
            transport_url: "https://example.invalid/manifest.json".into(),
        }
    }

    #[test]
    fn resource_support_checks_type_and_prefix() {
        let m = manifest();
        assert!(m.supports_resource("meta", "series", "tt123"));
        assert!(!m.supports_resource("meta", "series", "kitsu:1"));
        assert!(m.supports_resource("stream", "movie", "anything"));
        assert!(!m.supports_resource("stream", "series", "tt1"));
        assert!(!m.is_tracking_addon());
    }

    #[test]
    fn display_title_prefers_user_name_then_manifest_then_url() {
        let mut addon = ManagedAddon::pending("https://host.invalid/path/manifest.json?x=1", true);
        assert_eq!(addon.display_title(), "manifest.json");
        addon.manifest = Some(manifest());
        assert_eq!(addon.display_title(), "Example");
        addon.user_set_name = Some("Mine".into());
        assert_eq!(addon.display_title(), "Mine");
        addon.user_set_name = Some("Example".into());
        assert_eq!(addon.display_title(), "Example");
        assert!(addon.is_active());
    }

    // `HomeCatalogEligibilityTest.kt` (upstream PR #3069).
    fn catalog(
        extra: Vec<AddonExtraProperty>,
        required: &[&str],
        show_in_home: Option<bool>,
    ) -> AddonCatalog {
        AddonCatalog {
            kind: "movie".into(),
            id: "catalog".into(),
            name: "Catalog".into(),
            extra,
            extra_required: required.iter().map(|name| (*name).into()).collect(),
            show_in_home,
        }
    }

    fn extra(name: &str, required: bool, default: Option<&str>) -> AddonExtraProperty {
        AddonExtraProperty {
            name: name.into(),
            is_required: required,
            options: Vec::new(),
            options_limit: None,
            default_value: default.map(str::to_owned),
        }
    }

    #[test]
    fn home_shows_only_catalogs_it_can_request() {
        let required_genre = extra("genre", true, None);
        assert!(catalog(vec![extra("skip", false, None)], &[], None).shows_on_home());
        assert!(!catalog(vec![required_genre.clone()], &[], None).shows_on_home());
        assert!(!catalog(Vec::new(), &["genre"], None).shows_on_home());
        assert!(!catalog(Vec::new(), &["calendarVideosIds"], None).shows_on_home());
        assert!(catalog(vec![required_genre.clone()], &[], Some(true)).shows_on_home());
        assert!(!catalog(Vec::new(), &[], Some(false)).shows_on_home());
        // Search-only catalogs stay hidden even with `showInHome`.
        let search = extra("search", true, None);
        assert!(!catalog(vec![search], &[], Some(true)).shows_on_home());
        assert!(!catalog(Vec::new(), &[" Search "], Some(true)).shows_on_home());
    }

    #[test]
    fn a_required_genre_default_is_requested() {
        let with_default = catalog(vec![extra("genre", true, Some(" Action "))], &[], None);
        assert!(with_default.shows_on_home());
        assert_eq!(with_default.required_genre_default().as_deref(), Some("Action"));
        let mixed = catalog(vec![extra("Genre", false, Some("Drama"))], &[" genre "], None);
        assert!(mixed.shows_on_home());
        assert_eq!(mixed.required_genre_default().as_deref(), Some("Drama"));
        let duplicated = catalog(
            vec![
                extra("genre", false, Some("Drama")),
                extra("genre", true, Some("Action")),
            ],
            &[],
            None,
        );
        assert_eq!(duplicated.required_genre_default().as_deref(), Some("Action"));
        let genre_and_year = catalog(
            vec![extra("genre", false, Some("Action"))],
            &["genre", "year"],
            None,
        );
        assert!(!genre_and_year.shows_on_home());
        assert!(!genre_and_year.can_be_requested_with(Some("Action")));
        assert!(!with_default.can_be_requested_with(Some("   ")));
        assert!(catalog(Vec::new(), &[], None).can_be_requested_with(None));
    }
}
