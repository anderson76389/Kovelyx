//! `DesktopPlaybackUserAgent` (NuvioDesktop `9419c682c`): the User-Agent the desktop player
//! sends. A stream without one plays with a browser UA; a host that answers HTTP 403/428 to it
//! is retried once with `NuvioPlayer/1.0`, and hosts that needed the fallback are remembered for
//! the rest of the run.

use std::collections::HashSet;
use std::sync::{Mutex, PoisonError};

/// `DEFAULT_USER_AGENT`.
pub const DEFAULT_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/133.0.0.0 Safari/537.36";
/// `FALLBACK_USER_AGENT`.
pub const FALLBACK_USER_AGENT: &str = "NuvioPlayer/1.0";
/// `UA_REJECTION_CODES`.
const UA_REJECTION_CODES: [i32; 2] = [428, 403];
/// `FALLBACK_UA_HOSTS_MAX`.
const FALLBACK_UA_HOSTS_MAX: usize = 64;

/// Header pairs in request order (`Map<String, String>` upstream).
pub type Headers = Vec<(String, String)>;

static FALLBACK_UA_HOSTS: Mutex<Option<HashSet<String>>> = Mutex::new(None);

/// `isBrowserUserAgent`.
pub fn is_browser_user_agent(user_agent: Option<&str>) -> bool {
    user_agent.is_some_and(|value| {
        value
            .trim()
            .get(..8)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("Mozilla/"))
    })
}

/// `userAgent`: the first non-blank `User-Agent` value, in any case.
pub fn user_agent(headers: &[(String, String)]) -> Option<&str> {
    headers
        .iter()
        .find(|(key, value)| key.trim().eq_ignore_ascii_case("User-Agent") && !value.trim().is_empty())
        .map(|(_, value)| value.trim())
}

/// `withDefaultUserAgent`.
pub fn with_default_user_agent(headers: &[(String, String)]) -> Headers {
    let mut headers = headers.to_vec();
    if user_agent(&headers).is_none() {
        headers.push(("User-Agent".into(), DEFAULT_USER_AGENT.into()));
    }
    headers
}

/// `withFallbackUserAgent`: every other header kept, the User-Agent replaced last.
pub fn with_fallback_user_agent(headers: &[(String, String)]) -> Headers {
    let mut updated: Headers = headers
        .iter()
        .filter(|(key, _)| !key.trim().eq_ignore_ascii_case("User-Agent"))
        .cloned()
        .collect();
    updated.push(("User-Agent".into(), FALLBACK_USER_AGENT.into()));
    updated
}

/// `usesFallbackForHost`.
pub fn uses_fallback_for_host(url: &str, headers: &[(String, String)]) -> bool {
    is_fallback_user_agent_host(url) && is_browser_user_agent(user_agent(headers))
}

/// `retryHeaders`: the headers of the one retry after `http_status`, if any.
pub fn retry_headers(
    http_status: Option<i32>,
    sent: &[(String, String)],
    requested: &[(String, String)],
    fallback_from_host_cache: bool,
    already_retried: bool,
) -> Option<Headers> {
    if already_retried || !http_status.is_some_and(|status| UA_REJECTION_CODES.contains(&status)) {
        return None;
    }
    if fallback_from_host_cache {
        return Some(requested.to_vec());
    }
    if !is_browser_user_agent(user_agent(sent)) {
        return None;
    }
    Some(with_fallback_user_agent(requested))
}

/// `isFallbackUserAgentHost`.
pub fn is_fallback_user_agent_host(url: &str) -> bool {
    let Some(host) = host_of(url) else { return false };
    FALLBACK_UA_HOSTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .is_some_and(|hosts| hosts.contains(&host))
}

/// `rememberFallbackUserAgentHost`.
pub fn remember_fallback_user_agent_host(url: &str) {
    let Some(host) = host_of(url) else { return };
    if is_loopback_host(&host) {
        return;
    }
    let mut guard = FALLBACK_UA_HOSTS.lock().unwrap_or_else(PoisonError::into_inner);
    let hosts = guard.get_or_insert_with(HashSet::new);
    if hosts.len() >= FALLBACK_UA_HOSTS_MAX {
        hosts.clear();
    }
    hosts.insert(host);
}

/// `forgetFallbackUserAgentHost`.
pub fn forget_fallback_user_agent_host(url: &str) {
    let Some(host) = host_of(url) else { return };
    if let Some(hosts) = FALLBACK_UA_HOSTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_mut()
    {
        hosts.remove(&host);
    }
}

/// `URI(url.trim()).host`, lowercased; `None` when blank or unparsable.
fn host_of(url: &str) -> Option<String> {
    let parsed = url::Url::parse(url.trim()).ok()?;
    let host = match parsed.host()? {
        url::Host::Ipv6(address) => format!("[{address}]"),
        other => other.to_string(),
    };
    let host = host.to_lowercase();
    (!host.trim().is_empty()).then_some(host)
}

/// `isLoopbackHost`.
fn is_loopback_host(host: &str) -> bool {
    matches!(host, "localhost" | "127.0.0.1" | "::1" | "[::1]")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pairs(values: &[(&str, &str)]) -> Headers {
        values.iter().map(|(k, v)| ((*k).into(), (*v).into())).collect()
    }

    fn get<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
        headers
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    // `DesktopPlaybackUserAgentTest`.
    #[test]
    fn adds_browser_user_agent_when_addon_sends_none() {
        let headers = with_default_user_agent(&pairs(&[("Referer", "https://example.com/")]));
        assert_eq!(get(&headers, "User-Agent"), Some(DEFAULT_USER_AGENT));
        assert_eq!(get(&headers, "Referer"), Some("https://example.com/"));
    }

    #[test]
    fn keeps_addon_user_agent_in_any_case() {
        let headers = with_default_user_agent(&pairs(&[("user-agent", "AddonAgent/1.0")]));
        assert_eq!(headers, pairs(&[("user-agent", "AddonAgent/1.0")]));
    }

    #[test]
    fn retries_browser_user_agent_once_with_fallback_on_403_and_428() {
        let requested = with_default_user_agent(&pairs(&[("Referer", "https://example.com/")]));
        for status in [403, 428] {
            let retry = retry_headers(Some(status), &requested, &requested, false, false).unwrap();
            assert_eq!(get(&retry, "User-Agent"), Some(FALLBACK_USER_AGENT));
            assert_eq!(get(&retry, "Referer"), Some("https://example.com/"));
        }
        assert!(retry_headers(Some(403), &requested, &requested, false, true).is_none());
        assert!(retry_headers(Some(404), &requested, &requested, false, false).is_none());
        assert!(retry_headers(None, &requested, &requested, false, false).is_none());
    }

    #[test]
    fn does_not_retry_non_browser_user_agent() {
        let requested = pairs(&[("User-Agent", "Lavf/60.3.100")]);
        assert!(retry_headers(Some(403), &requested, &requested, false, false).is_none());
    }

    #[test]
    fn cached_host_rejecting_fallback_retries_with_requested_headers() {
        let requested = with_default_user_agent(&[]);
        let sent = with_fallback_user_agent(&requested);
        assert_eq!(
            retry_headers(Some(428), &sent, &requested, true, false),
            Some(requested)
        );
    }

    #[test]
    fn remembers_forgets_and_skips_loopback_hosts() {
        let url = "https://CDN.uatest.invalid/video/master.m3u8?token=abc";
        let requested = with_default_user_agent(&[]);
        assert!(!uses_fallback_for_host(url, &requested));
        remember_fallback_user_agent_host(url);
        assert!(uses_fallback_for_host(
            "https://cdn.uatest.invalid/other.mp4",
            &requested
        ));
        assert!(!uses_fallback_for_host(
            url,
            &pairs(&[("User-Agent", "Lavf/60.3.100")])
        ));
        forget_fallback_user_agent_host(url);
        assert!(!uses_fallback_for_host(url, &requested));
        remember_fallback_user_agent_host("http://127.0.0.1:11470/stream");
        assert!(!is_fallback_user_agent_host("http://127.0.0.1:11470/stream"));
    }
}
