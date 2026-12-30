//! `TraktIdUtils.kt`: Trakt external ids and the content id forms Nuvio uses for them.

use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

/// `TraktExternalIds`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TraktExternalIds {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trakt: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub imdb: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tmdb: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slug: Option<String>,
}

impl TraktExternalIds {
    /// `hasAnyId`.
    pub fn has_any(&self) -> bool {
        self.trakt.is_some()
            || self.imdb.as_deref().is_some_and(|imdb| !imdb.trim().is_empty())
            || self.tmdb.is_some()
            || self.slug.as_deref().is_some_and(|slug| !slug.trim().is_empty())
    }
}

fn strip_prefix_ci<'a>(value: &'a str, prefix: &str) -> Option<&'a str> {
    value
        .get(..prefix.len())
        .filter(|head| head.eq_ignore_ascii_case(prefix))
        .map(|_| &value[prefix.len()..])
}

/// `parseTraktContentIds`.
pub fn parse_trakt_content_ids(content_id: &str) -> TraktExternalIds {
    let raw = content_id.trim();
    if raw.is_empty() {
        return TraktExternalIds::default();
    }
    if raw.starts_with("tt") {
        return TraktExternalIds {
            imdb: Some(raw.split(':').next().unwrap_or(raw).to_owned()),
            ..Default::default()
        };
    }
    // `substringAfter(':').toIntOrNull()`: the whole rest must be a number.
    if let Some(rest) = strip_prefix_ci(raw, "tmdb:") {
        return TraktExternalIds {
            tmdb: rest.parse().ok(),
            ..Default::default()
        };
    }
    if let Some(rest) = strip_prefix_ci(raw, "trakt:") {
        return TraktExternalIds {
            trakt: rest.parse().ok(),
            ..Default::default()
        };
    }
    TraktExternalIds {
        trakt: raw.split(':').next().and_then(|head| head.parse().ok()),
        ..Default::default()
    }
}

/// `normalizeTraktContentId`: imdb, then `tmdb:`, then `trakt:`, then the fallback.
pub fn normalize_trakt_content_id(ids: Option<&TraktExternalIds>, fallback: Option<&str>) -> String {
    if let Some(imdb) = ids
        .and_then(|ids| ids.imdb.as_deref())
        .filter(|imdb| !imdb.trim().is_empty())
    {
        return imdb.to_owned();
    }
    if let Some(tmdb) = ids.and_then(|ids| ids.tmdb) {
        return format!("tmdb:{tmdb}");
    }
    if let Some(trakt) = ids.and_then(|ids| ids.trakt) {
        return format!("trakt:{trakt}");
    }
    fallback
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_default()
        .to_owned()
}

static YEAR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(\d{4})").unwrap());

/// `extractTraktYear`.
pub fn extract_trakt_year(value: Option<&str>) -> Option<i32> {
    YEAR.captures(value.filter(|value| !value.trim().is_empty())?)?
        .get(1)?
        .as_str()
        .parse()
        .ok()
}

/// `isTraktCompatibleId`: imdb, `tmdb:`, `trakt:` or a numeric Trakt id.
pub fn is_trakt_compatible_id(content_id: Option<&str>) -> bool {
    let Some(raw) = content_id.map(str::trim).filter(|raw| !raw.is_empty()) else {
        return false;
    };
    raw.starts_with("tt")
        || strip_prefix_ci(raw, "tmdb:").is_some()
        || strip_prefix_ci(raw, "trakt:").is_some()
        || raw
            .split(':')
            .next()
            .is_some_and(|head| head.parse::<i32>().is_ok())
}

/// `resolveEffectiveContentId`: an id the video id wraps when the content id has none.
pub fn resolve_effective_content_id(content_id: &str, video_id: Option<&str>) -> String {
    if parse_trakt_content_ids(content_id).has_any() {
        return content_id.to_owned();
    }
    let Some(video_id) = video_id.filter(|video| !video.trim().is_empty() && *video != content_id) else {
        return content_id.to_owned();
    };
    let parsed = parse_trakt_content_ids(video_id);
    if !parsed.has_any() {
        return content_id.to_owned();
    }
    if let Some(imdb) = parsed.imdb.filter(|imdb| !imdb.trim().is_empty()) {
        imdb
    } else if let Some(tmdb) = parsed.tmdb {
        format!("tmdb:{tmdb}")
    } else if let Some(trakt) = parsed.trakt {
        trakt.to_string()
    } else {
        content_id.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(trakt: Option<i64>, imdb: Option<&str>, tmdb: Option<i64>) -> TraktExternalIds {
        TraktExternalIds {
            trakt,
            imdb: imdb.map(str::to_owned),
            tmdb,
            slug: None,
        }
    }

    #[test]
    fn parse_content_ids_supports_imdb_tmdb_trakt_and_numeric_aliases() {
        assert_eq!(
            parse_trakt_content_ids("tt1234567:movie"),
            ids(None, Some("tt1234567"), None)
        );
        assert_eq!(parse_trakt_content_ids("tmdb:42"), ids(None, None, Some(42)));
        assert_eq!(parse_trakt_content_ids("trakt:99"), ids(Some(99), None, None));
        assert_eq!(parse_trakt_content_ids("77:show"), ids(Some(77), None, None));
    }

    #[test]
    fn normalize_content_id_prefers_imdb_then_tmdb_then_trakt_then_fallback() {
        assert_eq!(
            normalize_trakt_content_id(
                Some(&ids(Some(99), Some("tt1234567"), Some(42))),
                Some("fallback")
            ),
            "tt1234567"
        );
        assert_eq!(
            normalize_trakt_content_id(Some(&ids(Some(99), None, Some(42))), None),
            "tmdb:42"
        );
        assert_eq!(
            normalize_trakt_content_id(Some(&ids(Some(99), None, None)), None),
            "trakt:99"
        );
        assert_eq!(
            normalize_trakt_content_id(Some(&TraktExternalIds::default()), Some("fallback")),
            "fallback"
        );
    }

    #[test]
    fn external_ids_report_slug_only_identifiers_as_present() {
        assert!(
            TraktExternalIds {
                slug: Some("favorites".into()),
                ..Default::default()
            }
            .has_any()
        );
        assert!(ids(None, None, Some(42)).has_any());
        assert!(!TraktExternalIds::default().has_any());
    }

    #[test]
    fn wrapped_ids_resolve_from_the_video_id() {
        assert_eq!(
            resolve_effective_content_id("tun_tt7821582", Some("tt7821582:3:7")),
            "tt7821582"
        );
        assert_eq!(resolve_effective_content_id("tt1", Some("tt2")), "tt1");
        assert!(!is_trakt_compatible_id(Some("kitsu:1")));
        assert!(is_trakt_compatible_id(Some("tmdb:5")));
        assert_eq!(extract_trakt_year(Some("2019-05-01")), Some(2019));
    }
}
