//! Addon transport URLs, ported 1:1 from `AddonTransportUrls.kt`, `AddonRepository.kt`
//! (`normalizeManifestUrl`, `ensureManifestSuffix`) and `CatalogData.kt` (`buildCatalogUrl`).

const HEX: &[u8; 16] = b"0123456789ABCDEF";

/// `encodeAddonPathSegment`: keeps RFC 3986 unreserved characters, percent-encodes every
/// other UTF-8 byte.
pub fn encode_path_segment(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(byte));
        } else {
            out.push('%');
            out.push(char::from(HEX[usize::from(byte >> 4)]));
            out.push(char::from(HEX[usize::from(byte & 0x0F)]));
        }
    }
    out
}

/// `encodeUnsafeHttpUrlCharacters`: escapes characters that are never valid in a URL while
/// leaving existing escapes and structure (`/ ? & = %`) intact.
pub fn encode_unsafe_url_characters(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            ' ' => out.push_str("%20"),
            '"' => out.push_str("%22"),
            '<' => out.push_str("%3C"),
            '>' => out.push_str("%3E"),
            '\\' => out.push_str("%5C"),
            '^' => out.push_str("%5E"),
            '`' => out.push_str("%60"),
            '{' => out.push_str("%7B"),
            '|' => out.push_str("%7C"),
            '}' => out.push_str("%7D"),
            c if (c as u32) <= 0x1F || c as u32 == 0x7F => {
                let mut buffer = [0u8; 4];
                for byte in c.encode_utf8(&mut buffer).bytes() {
                    out.push('%');
                    out.push(char::from(HEX[usize::from(byte >> 4)]));
                    out.push(char::from(HEX[usize::from(byte & 0x0F)]));
                }
            }
            c => out.push(c),
        }
    }
    out
}

fn split_query(url: &str) -> (&str, &str) {
    match url.split_once('?') {
        Some((path, query)) => (path, query),
        None => (url, ""),
    }
}

/// `addonTransportBaseUrl`: the manifest URL without query and `/manifest.json`.
pub fn transport_base_url(manifest_url: &str) -> String {
    let (path, _) = split_query(manifest_url);
    encode_unsafe_url_characters(path.strip_suffix("/manifest.json").unwrap_or(path))
}

/// `buildAddonResourceUrl`: `{base}/{resource}/{type}/{id}[/{extra}].json[?query]`.
pub fn resource_url(
    manifest_url: &str,
    resource: &str,
    kind: &str,
    id: &str,
    extra_path_segment: Option<&str>,
) -> String {
    let base = transport_base_url(manifest_url);
    let encoded_id = encode_path_segment(id);
    let (_, query) = split_query(manifest_url);
    let query = if query.trim().is_empty() {
        String::new()
    } else {
        format!("?{query}")
    };
    let url = match extra_path_segment.filter(|extra| !extra.is_empty()) {
        Some(extra) => format!("{base}/{resource}/{kind}/{encoded_id}/{extra}.json"),
        None => format!("{base}/{resource}/{kind}/{encoded_id}.json"),
    };
    encode_unsafe_url_characters(&(url + &query))
}

/// `buildCatalogUrl`: `search`, `genre` and `skip` extras, in that order.
pub fn catalog_url(
    manifest_url: &str,
    kind: &str,
    catalog_id: &str,
    genre: Option<&str>,
    search: Option<&str>,
    skip: Option<u32>,
) -> String {
    let mut extra = Vec::new();
    if let Some(search) = search.filter(|s| !s.trim().is_empty()) {
        extra.push(format!("search={}", encode_path_segment(search)));
    }
    if let Some(genre) = genre.filter(|g| !g.trim().is_empty()) {
        extra.push(format!("genre={}", encode_path_segment(genre)));
    }
    if let Some(skip) = skip.filter(|skip| *skip > 0) {
        extra.push(format!("skip={skip}"));
    }
    let extra = extra.join("&");
    resource_url(
        manifest_url,
        "catalog",
        kind,
        catalog_id,
        Some(extra.as_str()).filter(|e| !e.is_empty()),
    )
}

/// `ensureManifestSuffix`: appends `/manifest.json` to the path, keeping the query.
pub fn ensure_manifest_suffix(url: &str) -> String {
    let (path, query) = split_query(url);
    let path = path.trim_end_matches('/');
    let with_suffix = if path.ends_with("/manifest.json") {
        path.to_string()
    } else {
        format!("{path}/manifest.json")
    };
    let manifest_url = if query.is_empty() {
        with_suffix
    } else {
        format!("{with_suffix}?{query}")
    };
    encode_unsafe_url_characters(&manifest_url)
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ManifestUrlError {
    #[error("Enter an addon URL")]
    Empty,
}

/// `normalizeManifestUrl`: accepts `https://`, `http://`, `stremio://` or a bare host,
/// drops the fragment and ensures `/manifest.json`.
pub fn normalize_manifest_url(raw: &str) -> Result<String, ManifestUrlError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ManifestUrlError::Empty);
    }
    let with_scheme = if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        trimmed.to_string()
    } else if let Some(rest) = trimmed.strip_prefix("stremio://") {
        format!("https://{rest}")
    } else {
        format!("https://{trimmed}")
    };
    let without_fragment = with_scheme.split('#').next().unwrap_or_default();
    let (path, query) = split_query(without_fragment);
    let path = path.trim_end_matches('/');
    let manifest_path = if path.ends_with("/manifest.json") {
        path.to_string()
    } else {
        format!("{path}/manifest.json")
    };
    let manifest_url = if query.is_empty() {
        manifest_path
    } else {
        format!("{manifest_path}?{query}")
    };
    Ok(encode_unsafe_url_characters(&manifest_url))
}

/// Resolves a manifest-relative URL (`logo`) like `resolveAgainstManifest`.
pub fn resolve_against_manifest(value: &str, manifest_url: &str) -> String {
    if value.starts_with("http://") || value.starts_with("https://") || value.starts_with("data:") {
        return value.to_string();
    }
    if let Some(rest) = value.strip_prefix("//") {
        return format!("https://{rest}");
    }
    let (path, _) = split_query(manifest_url);
    let manifest_base = path.rsplit_once('/').map(|(base, _)| base).unwrap_or("");
    if value.starts_with('/') {
        let scheme_and_host = match manifest_base.split_once("://") {
            Some((scheme, rest)) => format!("{scheme}://{}", rest.split('/').next().unwrap_or(rest)),
            None => manifest_base.to_string(),
        };
        format!("{scheme_and_host}{value}")
    } else {
        format!("{manifest_base}/{value}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_segments_are_strictly_encoded() {
        assert_eq!(encode_path_segment("tt0816692"), "tt0816692");
        assert_eq!(encode_path_segment("tt1:1:2"), "tt1%3A1%3A2");
        assert_eq!(encode_path_segment("a b/é"), "a%20b%2F%C3%A9");
        assert_eq!(encode_path_segment("x-y_z.~"), "x-y_z.~");
    }

    #[test]
    fn unsafe_characters_are_escaped_but_structure_is_kept() {
        assert_eq!(
            encode_unsafe_url_characters("https://h.invalid/a b/{c}|d?x=%20&y"),
            "https://h.invalid/a%20b/%7Bc%7D%7Cd?x=%20&y"
        );
        assert_eq!(encode_unsafe_url_characters("a\u{1}b"), "a%01b");
    }

    #[test]
    fn resource_urls_keep_manifest_query() {
        let manifest = "https://addon.invalid/conf%7Bx%7D/manifest.json?token=abc";
        assert_eq!(transport_base_url(manifest), "https://addon.invalid/conf%7Bx%7D");
        assert_eq!(
            resource_url(manifest, "stream", "series", "tt1:1:2", None),
            "https://addon.invalid/conf%7Bx%7D/stream/series/tt1%3A1%3A2.json?token=abc"
        );
        assert_eq!(
            resource_url(
                "https://a.invalid/manifest.json",
                "meta",
                "movie",
                "tt1",
                Some("x=1")
            ),
            "https://a.invalid/meta/movie/tt1/x=1.json"
        );
    }

    #[test]
    fn catalog_urls_order_extras_like_upstream() {
        let manifest = "https://a.invalid/manifest.json";
        assert_eq!(
            catalog_url(manifest, "movie", "top", None, None, None),
            "https://a.invalid/catalog/movie/top.json"
        );
        assert_eq!(
            catalog_url(
                manifest,
                "movie",
                "top",
                Some("Sci-Fi & Fantasy"),
                Some("star wars"),
                Some(100)
            ),
            "https://a.invalid/catalog/movie/top/search=star%20wars&genre=Sci-Fi%20%26%20Fantasy&skip=100.json"
        );
        assert_eq!(
            catalog_url(manifest, "movie", "top", Some(" "), None, Some(0)),
            "https://a.invalid/catalog/movie/top.json"
        );
    }

    #[test]
    fn manifest_urls_are_normalized() {
        assert_eq!(
            normalize_manifest_url(" stremio://addon.invalid/path/ ").unwrap(),
            "https://addon.invalid/path/manifest.json"
        );
        assert_eq!(
            normalize_manifest_url("addon.invalid").unwrap(),
            "https://addon.invalid/manifest.json"
        );
        assert_eq!(
            normalize_manifest_url("http://addon.invalid/manifest.json?a=1#frag").unwrap(),
            "http://addon.invalid/manifest.json?a=1"
        );
        assert_eq!(normalize_manifest_url("   "), Err(ManifestUrlError::Empty));
        assert_eq!(
            ensure_manifest_suffix("https://addon.invalid/x/?q=1"),
            "https://addon.invalid/x/manifest.json?q=1"
        );
        assert_eq!(
            ensure_manifest_suffix("https://addon.invalid/manifest.json"),
            "https://addon.invalid/manifest.json"
        );
    }

    #[test]
    fn logos_resolve_against_the_manifest() {
        let manifest = "https://addon.invalid/conf/manifest.json?x=1";
        assert_eq!(
            resolve_against_manifest("https://cdn.invalid/l.png", manifest),
            "https://cdn.invalid/l.png"
        );
        assert_eq!(
            resolve_against_manifest("//cdn.invalid/l.png", manifest),
            "https://cdn.invalid/l.png"
        );
        assert_eq!(
            resolve_against_manifest("/logo.png", manifest),
            "https://addon.invalid/logo.png"
        );
        assert_eq!(
            resolve_against_manifest("logo.png", manifest),
            "https://addon.invalid/conf/logo.png"
        );
    }
}
