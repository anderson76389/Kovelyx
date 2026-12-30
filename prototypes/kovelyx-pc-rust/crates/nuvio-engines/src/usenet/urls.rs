//! `UsenetUrls.kt`: strict http(s) URL checks for indexer endpoints and NZB links, and the
//! canonical form outcomes are stored under.

use std::sync::LazyLock;

use regex::Regex;
use url::Url;

static HTTP_AUTHORITY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(?i)https?://([^/?#\s]+)").expect("authority"));
static HOST_LABEL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[\p{L}\p{N}_-]+$").expect("host label"));
static IPV6: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[0-9A-Fa-f:.]+(%[\w.]+)?$").expect("ipv6"));
static URL_PARTS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^([A-Za-z][A-Za-z0-9+.-]*)://([^/\\?#]*)([^?#]*)(?:\?([^#]*))?(?:#([\s\S]*))?$")
        .expect("url parts")
});
static SCHEME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z][A-Za-z0-9+.-]*:").expect("scheme"));
static URL_IN_TEXT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(https?|nntps?)://(?:[^@\s/"]*@)?([^/\s"?]+)[^\s"]*"#).expect("url in text")
});

const PATH_ENCODED: &str = " \"<>^`{}|";
const QUERY_ENCODED: &str = " \"'<>";
const HEX: &[u8; 16] = b"0123456789ABCDEF";

/// `httpUrlOrNull`: `value` as an http or https URL with a valid host and port, as indexer
/// endpoints and NZB links must be; `None` otherwise.
pub fn http_url_or_none(value: &str) -> Option<Url> {
    let text = http_link_or_none(value)?;
    let url = Url::parse(&text).ok()?;
    if url.scheme() != "http" && url.scheme() != "https" {
        return None;
    }
    if !is_valid_host(url.host_str()?) || url.port_or_known_default().is_none_or(|port| port == 0) {
        return None;
    }
    Some(url)
}

/// `httpLinkOrNull`: `value` as an http or https URL with a valid host and port, written as
/// [`canonical_url`] writes it; `None` otherwise. Text, so a link keeps its parameters' order and
/// escapes as the indexer wrote them.
pub fn http_link_or_none(value: &str) -> Option<String> {
    let text = canonical_url(value.trim())?;
    // Credentials are accepted here and rejected where an endpoint is validated.
    let authority = HTTP_AUTHORITY.captures(&text)?.get(1)?.as_str().to_owned();
    let host_and_port = authority.rsplit('@').next().unwrap_or(&authority);
    let host = if host_and_port.starts_with('[') {
        match host_and_port.find(']') {
            Some(end) => format!("{}]", &host_and_port[..end]),
            None => format!("{host_and_port}]"),
        }
    } else {
        host_and_port.split(':').next().unwrap_or_default().to_owned()
    };
    let rest = host_and_port.strip_prefix(host.as_str()).unwrap_or(host_and_port);
    let port = rest.strip_prefix(':').unwrap_or(rest);
    if !is_valid_host(&host)
        || (!port.is_empty() && !port.parse::<u32>().is_ok_and(|p| (1..=65535).contains(&p)))
    {
        return None;
    }
    Some(text)
}

/// `isValidHost`: a host name, an IPv4 address or an IPv6 address, bracketed or not.
pub fn is_valid_host(host: &str) -> bool {
    let bare = host
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
        .unwrap_or(host);
    let length = bare.chars().count();
    if bare.is_empty() || length > 253 {
        return false;
    }
    if bare.contains(':') {
        return IPV6.is_match(bare);
    }
    // A fully qualified name may end with a dot, as java.net.URI and OkHttp accept.
    bare.strip_suffix('.')
        .unwrap_or(bare)
        .split('.')
        .all(|label| !label.is_empty() && label.chars().count() <= 63 && HOST_LABEL.is_match(label))
}

/// `Url.resolveLink`: `reference` resolved against `base` as RFC 3986 does, as a link on a page
/// is. Written as [`http_link_or_none`] writes it; `None` when the result is no valid http(s) URL.
pub fn resolve_link(base: &Url, reference: &str) -> Option<String> {
    let reference = reference.trim();
    if SCHEME.is_match(reference) {
        return http_link_or_none(reference);
    }
    let scheme = base.scheme();
    let host = base.host_str().unwrap_or_default();
    let mut origin = format!("{scheme}://");
    if host.contains(':') && !host.starts_with('[') {
        origin.push_str(&format!("[{host}]"));
    } else {
        origin.push_str(host);
    }
    if let Some(port) = base.port() {
        origin.push_str(&format!(":{port}"));
    }
    let path = if base.path().is_empty() { "/" } else { base.path() };
    let resolved = if reference.starts_with("//") {
        format!("{scheme}:{reference}")
    } else if reference.starts_with('/') {
        origin + &remove_dot_segments(reference)
    } else if reference.is_empty() || reference.starts_with('#') {
        let query = base
            .query()
            .filter(|query| !query.is_empty())
            .map(|query| format!("?{query}"));
        format!("{origin}{path}{}{reference}", query.unwrap_or_default())
    } else if reference.starts_with('?') {
        format!("{origin}{path}{reference}")
    } else {
        let directory = path.rfind('/').map_or("", |end| &path[..end]);
        origin + &remove_dot_segments(&format!("{directory}/{reference}"))
    };
    http_link_or_none(&resolved)
}

/// `canonicalUrl`: `value` as OkHttp writes a URL it reads, as Android wrote indexer endpoints
/// and NZB links; release outcomes are stored under those links. The scheme and host are
/// lowercase, a default port and dot segments are dropped, an empty path is "/", and what a
/// request line cannot carry is percent-encoded. Escapes stay as written. `None` for a value
/// that is no scheme://authority URL.
pub fn canonical_url(value: &str) -> Option<String> {
    let parts = URL_PARTS.captures(value)?;
    let scheme = parts[1].to_lowercase();
    let raw_path = parts[3].replace('\\', "/");
    let path = remove_dot_segments(if raw_path.is_empty() { "/" } else { &raw_path })
        .split('/')
        .map(|segment| encode_url_part(segment, PATH_ENCODED, false))
        .collect::<Vec<_>>()
        .join("/");
    let query = parts
        .get(4)
        .map(|query| format!("?{}", encode_url_part(query.as_str(), QUERY_ENCODED, false)))
        .unwrap_or_default();
    let fragment = parts
        .get(5)
        .map(|fragment| format!("#{}", encode_url_part(fragment.as_str(), "", true)))
        .unwrap_or_default();
    Some(format!(
        "{scheme}://{}{path}{query}{fragment}",
        canonical_authority(&parts[2], &scheme)
    ))
}

fn canonical_authority(authority: &str, scheme: &str) -> String {
    let at = authority.rfind('@');
    let host_and_port = at.map_or(authority, |at| &authority[at + 1..]);
    let port_colon = if host_and_port.starts_with('[') {
        host_and_port.find("]:").map(|index| index + 1)
    } else {
        host_and_port.rfind(':')
    };
    let host = port_colon
        .map_or(host_and_port, |colon| &host_and_port[..colon])
        .to_lowercase();
    let port = port_colon.map_or("", |colon| &host_and_port[colon + 1..]);
    let default_port = match scheme {
        "http" => Some("80"),
        "https" => Some("443"),
        _ => None,
    };
    let user_info = at.map_or("", |at| &authority[..=at]);
    if port.is_empty() || Some(port) == default_port {
        format!("{user_info}{host}")
    } else {
        format!("{user_info}{host}:{port}")
    }
}

/// `part` with controls, `encoded` characters and, unless `unicode`, non-ASCII percent-encoded
/// as UTF-8.
fn encode_url_part(part: &str, encoded: &str, unicode: bool) -> String {
    let needs = |c: char| c < ' ' || c == '\u{7f}' || (!unicode && c > '\u{7f}') || encoded.contains(c);
    if !part.chars().any(needs) {
        return part.to_owned();
    }
    let mut out = String::with_capacity(part.len() + 8);
    for c in part.chars() {
        if !needs(c) {
            out.push(c);
            continue;
        }
        let mut buffer = [0u8; 4];
        for byte in c.encode_utf8(&mut buffer).bytes() {
            out.push('%');
            out.push(HEX[(byte >> 4) as usize] as char);
            out.push(HEX[(byte & 15) as usize] as char);
        }
    }
    out
}

/// Applies the "." and ".." segments of `reference`'s path; its query is left as it is.
fn remove_dot_segments(reference: &str) -> String {
    let query = reference.find(['?', '#']).unwrap_or(reference.len());
    let segments: Vec<&str> = reference[..query].split('/').collect();
    let last = segments.len() - 1;
    let mut output: Vec<&str> = Vec::new();
    for (index, segment) in segments.iter().enumerate() {
        // An escaped dot (%2e) is a dot here too, as OkHttp reads it.
        let unescaped = segment.replace("%2e", ".").replace("%2E", ".");
        match unescaped.as_str() {
            "." => {
                if index == last {
                    output.push("");
                }
            }
            ".." => {
                if output.len() > 1 {
                    output.pop();
                }
                if index == last {
                    output.push("");
                }
            }
            _ => output.push(segment),
        }
    }
    let joined = output.join("/");
    let path = if joined.starts_with('/') {
        joined
    } else {
        format!("/{joined}")
    };
    path + &reference[query..]
}

/// `redactUrls`: `message` with each URL cut to its scheme and host — no path, query, key or
/// login is kept — and at most 240 characters long.
pub fn redact_urls(message: &str) -> String {
    URL_IN_TEXT
        .replace_all(message, "$1://$2/…")
        .chars()
        .take(240)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    // `UsenetCommonToolsTest` / `UsenetIndexerEndpointTest` (URL parts).
    #[test]
    fn canonical_urls_follow_okhttp() {
        assert_eq!(
            canonical_url("HTTPS://Indexer.Example:443/a/./b/../api?t=search&q=a b").as_deref(),
            Some("https://indexer.example/a/api?t=search&q=a%20b")
        );
        assert_eq!(
            canonical_url("http://h.example").as_deref(),
            Some("http://h.example/")
        );
        assert_eq!(
            canonical_url("http://h.example:8080/é").as_deref(),
            Some("http://h.example:8080/%C3%A9")
        );
        assert_eq!(canonical_url("not a url"), None);
        assert_eq!(
            canonical_url("http://h.example/x#frag é").as_deref(),
            Some("http://h.example/x#frag é")
        );
    }

    #[test]
    fn links_need_a_valid_host_and_port() {
        assert!(http_link_or_none("https://indexer.example/api").is_some());
        assert!(http_link_or_none("https://user:pass@indexer.example/api").is_some());
        assert!(http_link_or_none("https://indexer.example:70000/api").is_none());
        // The authority check stops at the space, as upstream's does; the URL parser rejects it.
        assert!(http_link_or_none("https://bad host/api").is_some());
        assert!(http_url_or_none("https://bad host/api").is_none());
        assert!(http_link_or_none("ftp://indexer.example/api").is_none());
        assert!(http_link_or_none("http://[::1]:8080/api").is_some());
        assert!(http_url_or_none("http://127.0.0.1:9/api").is_some());
    }

    #[test]
    fn hosts() {
        assert!(is_valid_host("news.example"));
        assert!(is_valid_host("news.example."));
        assert!(is_valid_host("10.0.0.1"));
        assert!(is_valid_host("[::1]"));
        assert!(is_valid_host("fe80::1%eth0"));
        assert!(!is_valid_host(""));
        assert!(!is_valid_host("a..b"));
        assert!(!is_valid_host("bad host"));
        assert!(!is_valid_host(&format!("{}.example", "a".repeat(64))));
    }

    #[test]
    fn links_resolve_against_their_page() {
        let base = Url::parse("https://indexer.example/api/v1?t=search").unwrap();
        assert_eq!(
            resolve_link(&base, "getnzb?id=1").as_deref(),
            Some("https://indexer.example/api/getnzb?id=1")
        );
        assert_eq!(
            resolve_link(&base, "/getnzb/1.nzb").as_deref(),
            Some("https://indexer.example/getnzb/1.nzb")
        );
        assert_eq!(
            resolve_link(&base, "//cdn.example/x.nzb").as_deref(),
            Some("https://cdn.example/x.nzb")
        );
        assert_eq!(
            resolve_link(&base, "?t=get").as_deref(),
            Some("https://indexer.example/api/v1?t=get")
        );
        assert_eq!(
            resolve_link(&base, "http://other.example/a").as_deref(),
            Some("http://other.example/a")
        );
        assert_eq!(
            resolve_link(&base, "../x").as_deref(),
            Some("https://indexer.example/x")
        );
    }

    #[test]
    fn redaction_keeps_only_scheme_and_host() {
        assert_eq!(
            redact_urls("failed https://idx.example/api?apikey=SECRET and nntps://u:p@news.example:563/20"),
            "failed https://idx.example/… and nntps://news.example:563/…"
        );
    }
}
