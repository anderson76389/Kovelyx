//! `AppUrlBridge.kt`: the application URL parser (`nuvio://` / `stremio://`).

use percent_encoding::percent_decode_str;
use serde::Serialize;
use url::Url;

const PARTY_CODE_LENGTH: usize = 6;
const PARTY_CODE_ALPHABET: &str = "ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

/// `AppDeepLink`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum AppDeepLink {
    Meta {
        #[serde(rename = "type")]
        media_type: String,
        id: String,
    },
    AddonInstall {
        #[serde(rename = "manifestUrl")]
        manifest_url: String,
    },
    Downloads,
    Party {
        code: String,
    },
}

/// `buildMetaDeepLinkUrl`.
pub fn build_meta_deep_link_url(media_type: &str, id: &str) -> String {
    format!(
        "nuvio://meta?type={}&id={}",
        encode_url_parameter(media_type.trim()),
        encode_url_parameter(id.trim())
    )
}

/// `buildDownloadsDeepLinkUrl`.
pub fn build_downloads_deep_link_url() -> String {
    "nuvio://downloads".to_owned()
}

/// `parseAppDeepLink`.
pub fn parse_app_deep_link(url: &str) -> Option<AppDeepLink> {
    let parsed = Url::parse(url).ok()?;
    let scheme = parsed.scheme().to_lowercase();
    if scheme == "stremio" {
        return if looks_like_addon_host(&parsed.host_str().unwrap_or_default().to_lowercase()) {
            custom_scheme_to_https_url(url, &scheme)
                .map(|manifest_url| AppDeepLink::AddonInstall { manifest_url })
        } else {
            None
        };
    }
    let host = parsed.host_str().unwrap_or_default().to_lowercase();
    let path_segments: Vec<String> = parsed
        .path_segments()
        .map(|segments| {
            segments
                .map(|segment| percent_decode_str(segment).decode_utf8_lossy().into_owned())
                .map(|segment| segment.trim().to_owned())
                .filter(|segment| !segment.is_empty())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    if scheme == "https" {
        return if host == "nuvio.tv" && path_segments.first().map(String::as_str) == Some("party") {
            party_deep_link(path_segments.get(1).map(String::as_str))
        } else {
            None
        };
    }
    if scheme != "nuvio" {
        return None;
    }
    match host.as_str() {
        "meta" => parse_meta_from_parameters(&parsed).or_else(|| parse_meta_from_path(&path_segments)),
        "detail" | "details" | "open" | "watch" => parse_meta_from_path(&path_segments),
        "movie" | "movies" | "series" | "show" | "shows" | "tv" => {
            let media_type = normalize_deep_link_media_type(&host);
            let id = path_segments
                .first()
                .map(|segment| normalize_deep_link_id(segment))
                .unwrap_or_default();
            if media_type.is_empty() || id.is_empty() {
                None
            } else {
                Some(AppDeepLink::Meta { media_type, id })
            }
        }
        "imdb" | "tmdb" => parse_provider_meta_deep_link(&host, &path_segments, &parsed),
        "downloads" => Some(AppDeepLink::Downloads),
        "party" => {
            let code = path_segments
                .first()
                .cloned()
                .or_else(|| first_parameter(&parsed, &["code"]));
            party_deep_link(code.as_deref())
        }
        "auth" => None,
        _ => {
            if looks_like_addon_host(&host) {
                custom_scheme_to_https_url(url, &scheme)
                    .map(|manifest_url| AppDeepLink::AddonInstall { manifest_url })
            } else {
                None
            }
        }
    }
}

fn party_deep_link(code: Option<&str>) -> Option<AppDeepLink> {
    code.map(normalize_party_code)
        .filter(|code| code.chars().count() == PARTY_CODE_LENGTH)
        .map(|code| AppDeepLink::Party { code })
}

/// `normalizePartyCode` (`PartyRepository.kt`).
pub fn normalize_party_code(input: &str) -> String {
    input
        .to_uppercase()
        .chars()
        .filter(|character| PARTY_CODE_ALPHABET.contains(*character))
        .collect()
}

fn parse_meta_from_parameters(parsed: &Url) -> Option<AppDeepLink> {
    let media_type = first_parameter(parsed, &["type", "mediaType", "media_type"])
        .map(|value| normalize_deep_link_media_type(&value))
        .unwrap_or_default();
    let id = first_parameter(parsed, &["id", "imdb", "imdbId", "imdb_id"])
        .map(|value| normalize_deep_link_id(&value))
        .or_else(|| {
            first_parameter(parsed, &["tmdb", "tmdbId", "tmdb_id"])
                .map(|value| format!("tmdb:{}", value.strip_prefix("tmdb:").unwrap_or(&value).trim()))
        })
        .unwrap_or_default();
    if media_type.is_empty() || id.is_empty() {
        None
    } else {
        Some(AppDeepLink::Meta { media_type, id })
    }
}

fn parse_meta_from_path(path_segments: &[String]) -> Option<AppDeepLink> {
    if path_segments.len() < 2 {
        return None;
    }
    let media_type = normalize_deep_link_media_type(&path_segments[0]);
    let id = normalize_deep_link_id(&path_segments[1]);
    if media_type.is_empty() || id.is_empty() {
        None
    } else {
        Some(AppDeepLink::Meta { media_type, id })
    }
}

fn parse_provider_meta_deep_link(
    provider: &str,
    path_segments: &[String],
    parsed: &Url,
) -> Option<AppDeepLink> {
    let first = path_segments.first().map(String::as_str).unwrap_or_default();
    let second = path_segments.get(1).map(String::as_str).unwrap_or_default();
    let first_as_type = normalize_deep_link_media_type(first);
    let query_type = first_parameter(parsed, &["type", "mediaType", "media_type"])
        .map(|value| normalize_deep_link_media_type(&value))
        .unwrap_or_default();
    let media_type = if first_as_type.is_empty() {
        query_type
    } else {
        first_as_type.clone()
    };
    let raw_id = if first_as_type.is_empty() { first } else { second };
    let id = match provider {
        "tmdb" => {
            let value = raw_id.strip_prefix("tmdb:").unwrap_or(raw_id).trim();
            if value.is_empty() {
                String::new()
            } else {
                format!("tmdb:{value}")
            }
        }
        _ => normalize_deep_link_id(raw_id),
    };
    if media_type.is_empty() || id.is_empty() {
        None
    } else {
        Some(AppDeepLink::Meta { media_type, id })
    }
}

fn first_parameter(parsed: &Url, keys: &[&str]) -> Option<String> {
    for key in keys {
        if let Some((_, value)) = parsed.query_pairs().find(|(name, _)| name.as_ref() == *key) {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_owned());
            }
        }
    }
    None
}

fn normalize_deep_link_media_type(value: &str) -> String {
    match value.trim().to_lowercase().as_str() {
        "movie" | "movies" | "film" | "films" => "movie".to_owned(),
        "series" | "show" | "shows" | "tv" | "tvshow" | "tvshows" => "series".to_owned(),
        _ => String::new(),
    }
}

fn normalize_deep_link_id(value: &str) -> String {
    let trimmed = value.trim();
    let normalized = trimmed.strip_prefix("imdb:").unwrap_or(trimmed);
    if normalized.trim().is_empty() {
        String::new()
    } else {
        normalized.to_owned()
    }
}

fn looks_like_addon_host(host: &str) -> bool {
    host.contains('.') || host.eq_ignore_ascii_case("localhost") || host.chars().any(|c| c.is_ascii_digit())
}

fn custom_scheme_to_https_url(url: &str, scheme: &str) -> Option<String> {
    let trimmed = url.trim();
    let prefix = format!("{scheme}://");
    if trimmed.len() < prefix.len() || !trimmed[..prefix.len()].eq_ignore_ascii_case(&prefix) {
        return None;
    }
    let rest = &trimmed[prefix.len()..];
    if rest.trim().is_empty() || rest.starts_with('/') {
        return None;
    }
    Some(format!("https://{rest}"))
}

fn encode_url_parameter(value: &str) -> String {
    let mut encoded = String::new();
    for byte in value.as_bytes() {
        let character = *byte as char;
        if character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.' | '~') {
            encoded.push(character);
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta(media_type: &str, id: &str) -> AppDeepLink {
        AppDeepLink::Meta {
            media_type: media_type.into(),
            id: id.into(),
        }
    }

    #[test]
    fn parses_party_invites_from_the_app_and_the_website() {
        assert_eq!(
            parse_app_deep_link("nuvio://party/k7m-2qx"),
            Some(AppDeepLink::Party {
                code: "K7M2QX".into()
            })
        );
        assert_eq!(
            parse_app_deep_link("https://nuvio.tv/party/K7M2QX"),
            Some(AppDeepLink::Party {
                code: "K7M2QX".into()
            })
        );
        assert_eq!(
            parse_app_deep_link("https://NUVIO.tv/party/K7M2QX/"),
            Some(AppDeepLink::Party {
                code: "K7M2QX".into()
            })
        );
        assert_eq!(parse_app_deep_link("https://nuvio.tv/party/K7M2Q"), None);
        assert_eq!(parse_app_deep_link("https://nuvio.tv/link?code=K7M2QX"), None);
        assert_eq!(parse_app_deep_link("https://evil.example/party/K7M2QX"), None);
        assert_eq!(parse_app_deep_link("http://nuvio.tv/party/K7M2QX"), None);
    }

    #[test]
    fn parses_existing_notification_meta_deeplink() {
        assert_eq!(
            parse_app_deep_link("nuvio://meta?type=series&id=tt0944947"),
            Some(meta("series", "tt0944947"))
        );
    }

    #[test]
    fn parses_direct_nuvio_addon_install_deeplink() {
        assert_eq!(
            parse_app_deep_link("nuvio://addon.example/sports/i/free/manifest.json"),
            Some(AppDeepLink::AddonInstall {
                manifest_url: "https://addon.example/sports/i/free/manifest.json".into()
            })
        );
    }

    #[test]
    fn parses_stremio_addon_install_deeplink() {
        assert_eq!(
            parse_app_deep_link("stremio://addon.example/sports/i/free/manifest.json"),
            Some(AppDeepLink::AddonInstall {
                manifest_url: "https://addon.example/sports/i/free/manifest.json".into()
            })
        );
    }

    #[test]
    fn decodes_percent_encoded_path_segments() {
        assert_eq!(
            parse_app_deep_link("nuvio://series/tt%30944947"),
            Some(meta("series", "tt0944947"))
        );
        assert_eq!(
            parse_app_deep_link("nuvio://party/k7m%2D2qx"),
            Some(AppDeepLink::Party {
                code: "K7M2QX".into()
            })
        );
        assert_eq!(
            parse_app_deep_link("https://nuvio.tv/party/%4B%37%4D%32%51%58"),
            Some(AppDeepLink::Party {
                code: "K7M2QX".into()
            })
        );
    }

    #[test]
    fn parses_direct_imdb_detail_deeplink() {
        assert_eq!(
            parse_app_deep_link("nuvio://series/tt0944947"),
            Some(meta("series", "tt0944947"))
        );
    }

    #[test]
    fn parses_provider_imdb_detail_deeplink() {
        assert_eq!(
            parse_app_deep_link("nuvio://imdb/series/tt0944947"),
            Some(meta("series", "tt0944947"))
        );
    }

    #[test]
    fn parses_provider_tmdb_detail_deeplink() {
        assert_eq!(
            parse_app_deep_link("nuvio://tmdb/tv/1399"),
            Some(meta("series", "tmdb:1399"))
        );
    }

    #[test]
    fn does_not_treat_reserved_auth_link_as_addon_install() {
        assert_eq!(parse_app_deep_link("nuvio://auth/trakt?code=abc"), None);
    }

    #[test]
    fn does_not_treat_non_host_stremio_link_as_addon_install() {
        assert_eq!(parse_app_deep_link("stremio://detail/series/tt0944947"), None);
    }

    #[test]
    fn parses_downloads_and_builds_urls() {
        assert_eq!(
            parse_app_deep_link("nuvio://downloads"),
            Some(AppDeepLink::Downloads)
        );
        assert_eq!(
            build_meta_deep_link_url("series", "tt0944947"),
            "nuvio://meta?type=series&id=tt0944947"
        );
        assert_eq!(build_downloads_deep_link_url(), "nuvio://downloads");
    }
}
