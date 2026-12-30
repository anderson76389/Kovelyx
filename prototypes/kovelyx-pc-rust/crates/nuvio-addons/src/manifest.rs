//! Addon manifest parser, ported 1:1 from `AddonManifestParser.kt`.

use nuvio_core::addons::{
    AddonBehaviorHints, AddonCatalog, AddonExtraProperty, AddonManifest, AddonResource,
};

use crate::AddonError;
use crate::json::{array, boolean, int, string, string_list};
use crate::transport::resolve_against_manifest;

/// `AddonManifestParser.parse`: builds a manifest from the addon's JSON, attaching the URL it was
/// fetched from as `transportUrl`.
pub fn parse_manifest(manifest_url: &str, payload: &str) -> Result<AddonManifest, AddonError> {
    let value: serde_json::Value =
        serde_json::from_str(payload).map_err(|error| AddonError::Json(error.to_string()))?;
    let root = value
        .as_object()
        .ok_or_else(|| AddonError::Manifest("Expected a JSON object".into()))?;

    let types = string_list(root, "types");
    let id_prefixes = string_list(root, "idPrefixes");

    Ok(AddonManifest {
        id: required_string(root, "id")?,
        name: required_string(root, "name")?,
        description: string(root, "description").unwrap_or_default(),
        version: required_string(root, "version")?,
        logo_url: string(root, "logo").map(|logo| {
            if logo.trim().is_empty() {
                logo
            } else {
                resolve_against_manifest(logo.trim(), manifest_url)
            }
        }),
        resources: resources(root, &types, &id_prefixes),
        types,
        id_prefixes,
        catalogs: catalogs(root)?,
        behavior_hints: behavior_hints(root),
        transport_url: manifest_url.to_string(),
    })
}

fn resources(
    root: &serde_json::Map<String, serde_json::Value>,
    default_types: &[String],
    default_prefixes: &[String],
) -> Vec<AddonResource> {
    array(root, "resources")
        .iter()
        .filter_map(|resource| match resource {
            serde_json::Value::Object(object) => Some(AddonResource {
                name: required_string(object, "name").ok()?,
                types: non_empty(string_list(object, "types")).unwrap_or_else(|| default_types.to_vec()),
                id_prefixes: non_empty(string_list(object, "idPrefixes"))
                    .unwrap_or_else(|| default_prefixes.to_vec()),
            }),
            other => primitive_text(other).map(|name| AddonResource {
                name,
                types: default_types.to_vec(),
                id_prefixes: default_prefixes.to_vec(),
            }),
        })
        .filter(|resource| !resource.name.trim().is_empty())
        .collect()
}

/// `jsonPrimitive.contentOrNull` for a bare array entry.
fn primitive_text(value: &serde_json::Value) -> Option<String> {
    match value {
        serde_json::Value::String(value) => Some(value.clone()),
        serde_json::Value::Number(value) => Some(value.to_string()),
        serde_json::Value::Bool(value) => Some(value.to_string()),
        _ => None,
    }
}

fn catalogs(root: &serde_json::Map<String, serde_json::Value>) -> Result<Vec<AddonCatalog>, AddonError> {
    array(root, "catalogs")
        .iter()
        .filter_map(serde_json::Value::as_object)
        .map(|catalog| {
            let id = required_string(catalog, "id")?;
            Ok(AddonCatalog {
                kind: required_string(catalog, "type")?,
                name: string(catalog, "name")
                    .filter(|name| !name.trim().is_empty())
                    .unwrap_or_else(|| id.clone()),
                id,
                extra: array(catalog, "extra")
                    .iter()
                    .filter_map(serde_json::Value::as_object)
                    .filter_map(|extra| {
                        let name = string(extra, "name").filter(|name| !name.trim().is_empty())?;
                        Some(AddonExtraProperty {
                            name,
                            is_required: boolean(extra, "isRequired").unwrap_or(false),
                            options: string_list(extra, "options"),
                            options_limit: int(extra, "optionsLimit")
                                .and_then(|limit| u32::try_from(limit).ok()),
                            default_value: extra_default(extra),
                        })
                    })
                    .collect(),
                extra_required: array(catalog, "extraRequired")
                    .iter()
                    .filter_map(serde_json::Value::as_str)
                    .filter(|value| !value.trim().is_empty())
                    .map(str::to_owned)
                    .collect(),
                show_in_home: boolean(catalog, "showInHome"),
            })
        })
        .collect()
}

/// `primitiveContent("default")`: a string or number; booleans, null and non-primitives give
/// none.
fn extra_default(extra: &serde_json::Map<String, serde_json::Value>) -> Option<String> {
    let value = match extra.get("default")? {
        serde_json::Value::String(value) => value.clone(),
        serde_json::Value::Number(value) => value.to_string(),
        _ => return None,
    };
    Some(value.trim().to_owned()).filter(|value| !value.is_empty())
}

fn behavior_hints(root: &serde_json::Map<String, serde_json::Value>) -> AddonBehaviorHints {
    let Some(hints) = root.get("behaviorHints").and_then(serde_json::Value::as_object) else {
        return AddonBehaviorHints::default();
    };
    AddonBehaviorHints {
        configurable: boolean(hints, "configurable").unwrap_or(false),
        configuration_required: boolean(hints, "configurationRequired").unwrap_or(false),
        adult: boolean(hints, "adult").unwrap_or(false),
        p2p: boolean(hints, "p2p").unwrap_or(false),
    }
}

fn required_string(
    object: &serde_json::Map<String, serde_json::Value>,
    name: &str,
) -> Result<String, AddonError> {
    match string(object, name).filter(|value| !value.trim().is_empty()) {
        Some(value) => Ok(value),
        None => Err(AddonError::Manifest(format!(
            "Manifest is missing the field {name}"
        ))),
    }
}

fn non_empty(values: Vec<String>) -> Option<Vec<String>> {
    (!values.is_empty()).then_some(values)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MANIFEST: &str = r#"{
        "id": "org.example.addon",
        "version": "1.2.0",
        "name": "Example",
        "description": "A fixture addon",
        "logo": "logo.png",
        "types": ["movie", "series"],
        "idPrefixes": ["tt"],
        "resources": [
            "catalog",
            {"name": "meta", "types": ["series"], "idPrefixes": ["tt"]},
            {"name": "stream"}
        ],
        "catalogs": [
            {"type": "movie", "id": "top", "name": "Top movies",
             "extra": [
                {"name": "genre", "options": ["Action"]},
                {"name": "skip", "isRequired": false}
             ]},
            {"type": "series", "id": "shows"}
        ],
        "behaviorHints": {"configurable": true, "p2p": false}
    }"#;

    #[test]
    fn parses_the_documented_manifest_shape() {
        let manifest = parse_manifest("https://addon.invalid/conf/manifest.json?x=1", MANIFEST).unwrap();
        assert_eq!(manifest.id, "org.example.addon");
        assert_eq!(manifest.name, "Example");
        assert_eq!(manifest.version, "1.2.0");
        assert_eq!(
            manifest.transport_url,
            "https://addon.invalid/conf/manifest.json?x=1"
        );
        assert_eq!(
            manifest.logo_url.as_deref(),
            Some("https://addon.invalid/conf/logo.png")
        );
        assert_eq!(manifest.resources.len(), 3);
        // A bare resource string inherits the manifest-level types and prefixes.
        assert_eq!(manifest.resources[0].name, "catalog");
        assert_eq!(manifest.resources[0].types, vec!["movie", "series"]);
        assert_eq!(manifest.resources[1].types, vec!["series"]);
        assert_eq!(manifest.resources[2].types, vec!["movie", "series"]);
        assert_eq!(manifest.catalogs.len(), 2);
        assert_eq!(manifest.catalogs[1].name, "shows");
        assert_eq!(manifest.catalogs[0].extra.len(), 2);
        assert!(manifest.catalogs[0].supports_extra("genre"));
        assert_eq!(manifest.catalogs[0].extra[0].options, vec!["Action"]);
        assert!(manifest.behavior_hints.configurable);
    }

    #[test]
    fn missing_required_fields_are_errors() {
        let error =
            parse_manifest("https://addon.invalid/manifest.json", r#"{"id":"x","name":""}"#).unwrap_err();
        assert!(matches!(error, AddonError::Manifest(_)));
        assert!(error.to_string().ends_with("Manifest is missing the field name"));
        let error = parse_manifest("https://addon.invalid/manifest.json", "not json").unwrap_err();
        assert!(matches!(error, AddonError::Json(_)));
        let error = parse_manifest("https://addon.invalid/manifest.json", "[]").unwrap_err();
        assert!(error.to_string().contains("JSON object"));
    }

    #[test]
    fn defaults_are_lenient() {
        let manifest = parse_manifest(
            "https://addon.invalid/manifest.json",
            r#"{"id":"x","name":"X","version":"1","resources":[],"catalogs":[{"type":"movie","id":"m"}]}"#,
        )
        .unwrap();
        assert_eq!(manifest.description, "");
        assert_eq!(manifest.logo_url, None);
        assert!(manifest.types.is_empty());
        assert_eq!(manifest.behavior_hints, AddonBehaviorHints::default());
        assert_eq!(manifest.catalogs[0].name, "m");
    }

    // `AddonManifestParserCatalogTest.kt` (upstream PR #3069).
    #[test]
    fn parses_show_in_home_extra_required_and_extra_defaults() {
        let manifest = parse_manifest(
            "https://example.invalid/manifest.json",
            r#"{"id":"test.addon","name":"Test","version":"1.0.0","resources":["catalog"],
                "types":["movie"],"catalogs":[
                  {"type":"movie","id":"by-genre","name":"By genre","showInHome":true,
                   "extra":[{"name":"genre","options":["Action"],"isRequired":true,"default":"Action"}],
                   "extraRequired":["genre"]},
                  {"type":"movie","id":"by-year","name":"By year","showInHome":false,
                   "extra":[{"name":"year","isRequired":true,"default":2025}]},
                  {"type":"movie","id":"plain","name":"Plain","extra":[
                    {"name":"genre","default":" "},{"name":"skip","default":{"x":1}},
                    {"name":"year","default":false},{"name":"rating","default":null}]},
                  {"type":"movie","id":"odd","name":"Odd",
                   "extraRequired":[{"name":"genre"},true,1,null,"genre"," "]}
                ]}"#,
        )
        .unwrap();
        let [by_genre, by_year, plain, odd] = &manifest.catalogs[..] else {
            panic!("{:?}", manifest.catalogs);
        };
        assert_eq!(by_genre.show_in_home, Some(true));
        assert_eq!(by_genre.extra_required, ["genre"]);
        assert_eq!(by_genre.extra[0].default_value.as_deref(), Some("Action"));
        assert_eq!(by_year.show_in_home, Some(false));
        assert!(by_year.extra_required.is_empty());
        assert_eq!(by_year.extra[0].default_value.as_deref(), Some("2025"));
        assert_eq!(plain.show_in_home, None);
        assert!(plain.extra.iter().all(|extra| extra.default_value.is_none()));
        assert_eq!(odd.extra_required, ["genre"]);
    }
}
