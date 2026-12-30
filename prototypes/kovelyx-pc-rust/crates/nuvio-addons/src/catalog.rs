//! Catalog parser, ported from `HomeCatalogParser.parseCatalogResponse`.

use nuvio_core::meta::{MetaPreview, PosterShape};
use serde::{Deserialize, Serialize};

use crate::AddonError;
use crate::json::{array, string};

/// `ParsedCatalogResponse`: the usable items plus the raw count, so the shell knows whether the
/// addon sent more pages.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogPage {
    pub items: Vec<MetaPreview>,
    /// Number of entries in `metas`, including the ones dropped as invalid or duplicates.
    pub raw_item_count: usize,
    /// Server catalogs only: computed next skip; `hasMore` disambiguates an explicit stop.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_skip: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub has_more: Option<bool>,
}

impl CatalogPage {
    /// `hasMore`: the addon filled the page it was asked for.
    pub fn has_more(&self, requested: u32) -> bool {
        self.raw_item_count >= requested as usize && !self.items.is_empty()
    }
}

/// `parseCatalog`: `{ "metas": [...] }` to deduplicated previews that have id, type and name.
pub fn parse_catalog(payload: &str) -> Result<CatalogPage, AddonError> {
    let value: serde_json::Value =
        serde_json::from_str(payload).map_err(|error| AddonError::Json(error.to_string()))?;
    let root = value
        .as_object()
        .ok_or_else(|| AddonError::Catalog("Expected a JSON object".into()))?;
    let metas = array(root, "metas");
    let mut items = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for element in metas {
        let Some(meta) = element.as_object() else {
            continue;
        };
        let (Some(id), Some(kind), Some(name)) =
            (string(meta, "id"), string(meta, "type"), string(meta, "name"))
        else {
            continue;
        };
        if id.trim().is_empty() || kind.trim().is_empty() || name.trim().is_empty() {
            continue;
        }
        let landscape_poster = string(meta, "landscapePoster").filter(|value| !value.trim().is_empty());
        let item = MetaPreview {
            id,
            kind,
            name,
            poster: string(meta, "poster"),
            banner: string(meta, "banner")
                .or_else(|| string(meta, "background"))
                .or_else(|| landscape_poster.clone()),
            logo: string(meta, "logo"),
            poster_shape: PosterShape::from_addon(string(meta, "posterShape").as_deref()),
            description: string(meta, "description"),
            release_info: string(meta, "releaseInfo"),
            raw_release_date: string(meta, "released"),
            imdb_rating: string(meta, "imdbRating"),
            genres: crate::json::string_list(meta, "genres"),
            landscape_poster,
            runtime: string(meta, "runtime").filter(|value| !value.trim().is_empty()),
            status: string(meta, "status").filter(|value| !value.trim().is_empty()),
            popularity: None,
        };
        if seen.insert(item.stable_key()) {
            items.push(item);
        }
    }
    Ok(CatalogPage {
        items,
        raw_item_count: metas.len(),
        next_skip: None,
        has_more: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_previews_and_deduplicates() {
        let payload = r#"{
            "metas": [
                {"id": "tt1", "type": "movie", "name": "One", "poster": "p.jpg",
                 "background": "b.jpg", "posterShape": "landscape", "genres": ["Action"],
                 "runtime": "105 min", "released": "2020-01-01"},
                {"id": "tt1", "type": "movie", "name": "Duplicate"},
                {"id": "", "type": "movie", "name": "No id"},
                {"id": "tt2", "type": "series", "name": "Two", "landscapePoster": "l.jpg"},
                {"id": "tt3", "name": "No type"}
            ]
        }"#;
        let page = parse_catalog(payload).unwrap();
        assert_eq!(page.raw_item_count, 5);
        assert_eq!(page.items.len(), 2);
        assert_eq!(page.items[0].banner.as_deref(), Some("b.jpg"));
        assert_eq!(page.items[0].poster_shape, PosterShape::Landscape);
        assert_eq!(page.items[0].genres, vec!["Action"]);
        // A landscape poster falls back into the banner slot.
        assert_eq!(page.items[1].banner.as_deref(), Some("l.jpg"));
        assert_eq!(page.items[1].poster_shape, PosterShape::Poster);
        assert!(page.has_more(2));
        assert!(!page.has_more(10));
    }

    #[test]
    fn tolerates_missing_metas() {
        let page = parse_catalog("{}").unwrap();
        assert!(page.items.is_empty());
        assert_eq!(page.raw_item_count, 0);
        assert!(!page.has_more(1));
        assert!(parse_catalog("{").is_err());
    }
}
